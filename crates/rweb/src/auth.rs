//! Single admin account: argon2id password hash, login rate limiting, server-side sessions with
//! idle and absolute timeouts, and a per-session CSRF token. Time is passed in (`Instant`) so all
//! of it is unit-testable.

use argon2::password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString};
use argon2::Argon2;
use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

pub fn hash_password(pw: &str) -> Result<String, String> {
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw).map_err(|e| format!("random salt: {e}"))?;
    let salt = SaltString::encode_b64(&raw).map_err(|e| format!("salt: {e}"))?;
    Argon2::default() // argon2id, v19, m=19 MiB, t=2, p=1 (OWASP minimum)
        .hash_password(pw.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(|e| format!("hashing failed: {e}"))
}

pub fn verify_password(phc: &str, pw: &str) -> bool {
    match PasswordHash::new(phc.trim()) {
        Ok(h) => Argon2::default().verify_password(pw.as_bytes(), &h).is_ok(),
        Err(_) => false,
    }
}

pub fn check_new_password(pw: &str) -> Result<(), String> {
    if pw.chars().count() < 10 {
        return Err("use at least 10 characters".into());
    }
    if pw.len() > 256 {
        return Err("at most 256 bytes".into());
    }
    Ok(())
}

/// 256 random bits as 64 hex characters.
pub fn random_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("OS random number generator failed");
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Constant-time comparison (tokens have a fixed, public length).
pub fn ct_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

// ------------------------------------------------------------------ login rate limiting

pub const WINDOW: Duration = Duration::from_secs(60);
pub const MAX_FAILS: usize = 5;
const MAX_TRACKED: usize = 4096;

#[derive(Default)]
struct Entry {
    fails: Vec<Instant>,
    strikes: u32,
    blocked_until: Option<Instant>,
    last: Option<Instant>,
}

/// 5 failed logins per minute per address, then a block that doubles each time:
/// 30 s, 60 s, 120 s ... capped at 15 minutes.
#[derive(Default)]
pub struct Limiter {
    map: HashMap<IpAddr, Entry>,
}

impl Limiter {
    /// Err(wait) while the address is blocked.
    pub fn check(&self, ip: IpAddr, now: Instant) -> Result<(), Duration> {
        match self.map.get(&ip).and_then(|e| e.blocked_until) {
            Some(until) if until > now => Err(until - now),
            _ => Ok(()),
        }
    }

    pub fn fail(&mut self, ip: IpAddr, now: Instant) {
        if self.map.len() >= MAX_TRACKED && !self.map.contains_key(&ip) {
            // drop the least recently seen address to bound memory
            if let Some(old) = self.map.iter().min_by_key(|(_, e)| e.last).map(|(k, _)| *k) {
                self.map.remove(&old);
            }
        }
        let e = self.map.entry(ip).or_default();
        e.last = Some(now);
        e.fails.retain(|t| now.duration_since(*t) < WINDOW);
        e.fails.push(now);
        if e.fails.len() >= MAX_FAILS {
            e.strikes += 1;
            let secs = 30u64.saturating_mul(1 << (e.strikes - 1).min(10)).min(900);
            e.blocked_until = Some(now + Duration::from_secs(secs));
            e.fails.clear();
        }
    }

    pub fn success(&mut self, ip: IpAddr) {
        self.map.remove(&ip);
    }
}

// ------------------------------------------------------------------ sessions

pub struct Session {
    pub csrf: String,
    created: Instant,
    last: Instant,
}

pub struct Sessions {
    map: HashMap<String, Session>,
    idle: Duration,
    max: Duration,
}

const MAX_SESSIONS: usize = 32;

impl Sessions {
    pub fn new(idle: Duration, max: Duration) -> Self {
        Sessions { map: HashMap::new(), idle, max }
    }

    /// New session: (cookie token, csrf token).
    pub fn create(&mut self, now: Instant) -> (String, String) {
        self.purge(now);
        if self.map.len() >= MAX_SESSIONS {
            if let Some(oldest) = self.map.iter().min_by_key(|(_, s)| s.last).map(|(k, _)| k.clone()) {
                self.map.remove(&oldest);
            }
        }
        let (token, csrf) = (random_token(), random_token());
        self.map.insert(token.clone(), Session { csrf: csrf.clone(), created: now, last: now });
        (token, csrf)
    }

    fn alive(&self, s: &Session, now: Instant) -> bool {
        now.duration_since(s.last) < self.idle && now.duration_since(s.created) < self.max
    }

    /// The session's CSRF token if the cookie token is valid; refreshes the idle timer.
    pub fn touch(&mut self, token: &str, now: Instant) -> Option<String> {
        if token.len() != 64 {
            return None;
        }
        let alive = self.map.get(token).map(|s| self.alive(s, now))?;
        if !alive {
            self.map.remove(token);
            return None;
        }
        let s = self.map.get_mut(token)?;
        s.last = now;
        Some(s.csrf.clone())
    }

    /// As `touch`, without refreshing the idle timer: for the overview's background polling, which
    /// must not keep an unattended page logged in.
    pub fn check(&self, token: &str, now: Instant) -> Option<String> {
        if token.len() != 64 {
            return None;
        }
        self.map.get(token).filter(|s| self.alive(s, now)).map(|s| s.csrf.clone())
    }

    pub fn remove(&mut self, token: &str) {
        self.map.remove(token);
    }

    pub fn purge(&mut self, now: Instant) {
        let (idle, max) = (self.idle, self.max);
        self.map.retain(|_, s| now.duration_since(s.last) < idle && now.duration_since(s.created) < max);
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.map.len()
    }
}

/// The value of cookie `name` in a Cookie header.
pub fn cookie<'a>(header: &'a str, name: &str) -> Option<&'a str> {
    header.split(';').map(str::trim).find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_and_verify() {
        let h = hash_password("correct horse battery").unwrap();
        assert!(h.starts_with("$argon2id$"));
        assert!(verify_password(&h, "correct horse battery"));
        assert!(!verify_password(&h, "wrong"));
        assert!(!verify_password("garbage", "x"));
        assert!(check_new_password("short").is_err());
        assert!(check_new_password("long enough pw").is_ok());
    }

    #[test]
    fn tokens_and_compare() {
        let (a, b) = (random_token(), random_token());
        assert_eq!(a.len(), 64);
        assert_ne!(a, b);
        assert!(ct_eq(&a, &a.clone()));
        assert!(!ct_eq(&a, &b));
        assert!(!ct_eq("ab", "abc"));
    }

    #[test]
    fn rate_limit_blocks_and_doubles() {
        let ip: IpAddr = "10.42.0.7".parse().unwrap();
        let t0 = Instant::now();
        let mut l = Limiter::default();
        for i in 0..4 {
            l.fail(ip, t0 + Duration::from_secs(i));
            assert!(l.check(ip, t0 + Duration::from_secs(i)).is_ok());
        }
        l.fail(ip, t0 + Duration::from_secs(4));
        let w = l.check(ip, t0 + Duration::from_secs(4)).unwrap_err();
        assert_eq!(w, Duration::from_secs(30));
        assert!(l.check(ip, t0 + Duration::from_secs(35)).is_ok());
        for i in 0..5 {
            l.fail(ip, t0 + Duration::from_secs(40 + i));
        }
        assert_eq!(l.check(ip, t0 + Duration::from_secs(44)).unwrap_err(), Duration::from_secs(60));
        // failures spread over more than a minute do not block
        let other: IpAddr = "10.42.0.8".parse().unwrap();
        for i in 0..10 {
            l.fail(other, t0 + Duration::from_secs(i * 20));
        }
        assert!(l.check(other, t0 + Duration::from_secs(200)).is_ok());
        l.success(ip);
        assert!(l.check(ip, t0 + Duration::from_secs(45)).is_ok());
    }

    #[test]
    fn sessions_expire() {
        let t0 = Instant::now();
        let mut s = Sessions::new(Duration::from_secs(60), Duration::from_secs(300));
        let (tok, csrf) = s.create(t0);
        assert_eq!(s.touch(&tok, t0 + Duration::from_secs(30)), Some(csrf.clone()));
        assert_eq!(s.touch(&tok, t0 + Duration::from_secs(80)), Some(csrf)); // idle reset at 30
        assert_eq!(s.touch(&tok, t0 + Duration::from_secs(200)), None); // idle > 60
        let (tok2, _) = s.create(t0);
        for i in 1..=6 {
            assert!(s.touch(&tok2, t0 + Duration::from_secs(i * 50)).is_some() || i * 50 >= 300);
        }
        assert_eq!(s.touch(&tok2, t0 + Duration::from_secs(301)), None); // absolute max
        assert_eq!(s.touch("x", t0), None);
        assert_eq!(s.touch(&"0".repeat(64), t0), None);
    }

    #[test]
    fn background_checks_do_not_keep_a_session_alive() {
        let t0 = Instant::now();
        let mut s = Sessions::new(Duration::from_secs(60), Duration::from_secs(300));
        let (tok, csrf) = s.create(t0);
        // the page polls every 5 s; none of it counts as the admin being there
        for i in 1..=11 {
            assert_eq!(s.check(&tok, t0 + Duration::from_secs(i * 5)), Some(csrf.clone()));
        }
        assert_eq!(s.check(&tok, t0 + Duration::from_secs(61)), None, "idle since t0");
        assert_eq!(s.touch(&tok, t0 + Duration::from_secs(61)), None);
        assert_eq!(s.check("short", t0), None);
    }

    #[test]
    fn session_cap() {
        let t0 = Instant::now();
        let mut s = Sessions::new(Duration::from_secs(600), Duration::from_secs(6000));
        for i in 0..40 {
            s.create(t0 + Duration::from_secs(i));
        }
        assert_eq!(s.len(), MAX_SESSIONS);
    }

    #[test]
    fn cookie_parsing() {
        assert_eq!(cookie("a=1; rweb_session=abc; b=2", "rweb_session"), Some("abc"));
        assert_eq!(cookie("rweb_sessionx=abc", "rweb_session"), None);
        assert_eq!(cookie("", "rweb_session"), None);
    }
}
