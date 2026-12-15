//! Lease table: address allocation, offers, binding, release/decline, expiry and persistence.
//! Time is wall-clock unix seconds, so the file stays meaningful across restarts.
//!
//! File format (one lease per line, like dnsmasq): `<expires-unix> <mac> <ip> <hostname|*>`.

use crate::config::{DhcpConfig, Mac, Net, StaticLease, check_label, fmt_mac, parse_mac};
use std::collections::HashMap;
use std::io::Write;
use std::net::Ipv4Addr;
use std::path::Path;

/// How long an OFFER holds an address for the client that was offered it.
pub const OFFER_HOLD: u64 = 60;
/// How long a DECLINEd address (in use by someone else) is skipped.
pub const DECLINE_HOLD: u64 = 600;

#[derive(Debug, Clone, PartialEq)]
pub struct Lease {
    pub mac: Mac,
    pub ip: Ipv4Addr,
    pub expires: u64,
    pub hostname: Option<String>,
    /// false while only offered; true once ACKed (stays true after RELEASE/expiry)
    pub bound: bool,
}

#[derive(Debug, Default)]
pub struct LeaseDb {
    by_mac: HashMap<Mac, Lease>,
    by_ip: HashMap<Ipv4Addr, Mac>,
    declined: HashMap<Ipv4Addr, u64>,
    statics: HashMap<Mac, StaticLease>,
    static_ips: HashMap<Ipv4Addr, Mac>,
    pool: (u32, u32),
    net: Option<Net>,
    lan_ip: Option<Ipv4Addr>,
    dirty: bool,
}

/// Turns a client-supplied hostname into a DNS label, or None if nothing usable is left.
pub fn sanitize_hostname(raw: &[u8]) -> Option<String> {
    let first = raw.split(|&b| b == b'.').next().unwrap_or(&[]);
    let s: String = first
        .iter()
        .filter_map(|&b| match b {
            b'a'..=b'z' | b'0'..=b'9' | b'-' => Some(b as char),
            b'A'..=b'Z' => Some(b.to_ascii_lowercase() as char),
            b'_' | b' ' => Some('-'),
            _ => None,
        })
        .take(63)
        .collect();
    let s = s.trim_matches('-').to_string();
    check_label(&s).ok().map(|_| s)
}

impl LeaseDb {
    pub fn new(cfg: &DhcpConfig, net: Net, lan_ip: Ipv4Addr) -> LeaseDb {
        let mut db = LeaseDb {
            pool: (u32::from(cfg.pool_start), u32::from(cfg.pool_end)),
            net: Some(net),
            lan_ip: Some(lan_ip),
            ..Default::default()
        };
        db.set_statics(&cfg.statics);
        db
    }

    pub fn set_statics(&mut self, statics: &[StaticLease]) {
        self.statics = statics.iter().map(|s| (s.mac, s.clone())).collect();
        self.static_ips = statics.iter().map(|s| (s.ip, s.mac)).collect();
        // A dynamic lease that now collides with a static entry is dropped.
        let clash: Vec<Mac> = self
            .by_mac
            .values()
            .filter(|l| self.static_ips.get(&l.ip).is_some_and(|m| *m != l.mac))
            .map(|l| l.mac)
            .collect();
        for m in clash {
            self.remove(&m);
        }
    }

    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    fn in_pool(&self, ip: Ipv4Addr) -> bool {
        (self.pool.0..=self.pool.1).contains(&u32::from(ip))
    }

    pub fn in_subnet(&self, ip: Ipv4Addr) -> bool {
        self.net.is_some_and(|n| n.contains(ip))
    }

    fn remove(&mut self, mac: &Mac) {
        if let Some(l) = self.by_mac.remove(mac) {
            if self.by_ip.get(&l.ip) == Some(mac) {
                self.by_ip.remove(&l.ip);
            }
            self.dirty |= l.bound;
        }
    }

    fn declined_now(&self, ip: Ipv4Addr, now: u64) -> bool {
        self.declined.get(&ip).is_some_and(|&until| until > now)
    }

    /// Whether `mac` may hold `ip` (static entries, pool, declines and other clients considered).
    pub fn can_hold(&self, mac: &Mac, ip: Ipv4Addr, now: u64) -> bool {
        if let Some(s) = self.statics.get(mac) {
            return s.ip == ip;
        }
        if self.static_ips.contains_key(&ip) || Some(ip) == self.lan_ip || !self.in_pool(ip) || self.declined_now(ip, now) {
            return false;
        }
        match self.by_ip.get(&ip) {
            None => true,
            Some(m) if m == mac => true,
            Some(m) => self.by_mac.get(m).is_none_or(|l| l.expires <= now),
        }
    }

    /// Picks an address for a DISCOVER: static, then the client's previous address, then the
    /// requested one, then a never-used one, then the longest-expired lease of another client.
    pub fn allocate(&self, mac: &Mac, requested: Option<Ipv4Addr>, now: u64) -> Option<Ipv4Addr> {
        if let Some(s) = self.statics.get(mac) {
            return Some(s.ip);
        }
        if let Some(l) = self.by_mac.get(mac)
            && self.can_hold(mac, l.ip, now)
        {
            return Some(l.ip);
        }
        if let Some(ip) = requested
            && self.can_hold(mac, ip, now)
        {
            return Some(ip);
        }
        for n in self.pool.0..=self.pool.1 {
            let ip = Ipv4Addr::from(n);
            if !self.by_ip.contains_key(&ip) && self.can_hold(mac, ip, now) {
                return Some(ip);
            }
        }
        self.by_mac
            .values()
            .filter(|l| l.expires <= now && self.can_hold(mac, l.ip, now))
            .min_by_key(|l| (l.expires, u32::from(l.ip)))
            .map(|l| l.ip)
    }

    fn put(&mut self, mac: Mac, ip: Ipv4Addr, expires: u64, hostname: Option<String>, bound: bool) {
        // Free the address from whoever held it before (an expired lease being reclaimed).
        if let Some(prev) = self.by_ip.get(&ip).copied()
            && prev != mac
        {
            self.remove(&prev);
        }
        if let Some(old) = self.by_mac.get(&mac)
            && old.ip != ip
            && self.by_ip.get(&old.ip) == Some(&mac)
        {
            self.by_ip.remove(&old.ip);
        }
        let hostname = hostname.or_else(|| self.by_mac.get(&mac).and_then(|l| l.hostname.clone()));
        self.by_ip.insert(ip, mac);
        self.by_mac.insert(mac, Lease { mac, ip, expires, hostname, bound });
    }

    /// Records an offer, holding the address for OFFER_HOLD seconds (never shortening a bound lease).
    pub fn offer(&mut self, mac: Mac, ip: Ipv4Addr, now: u64, hostname: Option<String>) {
        if let Some(l) = self.by_mac.get(&mac)
            && l.ip == ip
            && l.bound
            && l.expires > now
        {
            return;
        }
        self.put(mac, ip, now + OFFER_HOLD, hostname, false);
    }

    pub fn bind(&mut self, mac: Mac, ip: Ipv4Addr, now: u64, secs: u32, hostname: Option<String>) {
        self.put(mac, ip, now + u64::from(secs), hostname, true);
        self.dirty = true;
    }

    /// The client chose another server: forget an unbound offer.
    pub fn forget_offer(&mut self, mac: &Mac) {
        if self.by_mac.get(mac).is_some_and(|l| !l.bound) {
            self.remove(mac);
        }
    }

    /// RELEASE: the lease ends now, but the record stays so the client gets the same address back.
    pub fn release(&mut self, mac: &Mac, ip: Ipv4Addr, now: u64) -> bool {
        match self.by_mac.get_mut(mac) {
            Some(l) if l.ip == ip && l.bound => {
                l.expires = l.expires.min(now);
                self.dirty = true;
                true
            }
            _ => false,
        }
    }

    /// DECLINE: the address is in use by another host; skip it for DECLINE_HOLD seconds.
    pub fn decline(&mut self, mac: &Mac, ip: Ipv4Addr, now: u64) {
        self.declined.insert(ip, now + DECLINE_HOLD);
        if self.by_mac.get(mac).is_some_and(|l| l.ip == ip) {
            self.remove(mac);
        }
        self.declined.retain(|_, until| *until > now);
    }

    #[cfg(test)]
    pub fn get(&self, mac: &Mac) -> Option<&Lease> {
        self.by_mac.get(mac)
    }

    /// DNS: the address for a local name (static names first, then the newest live lease).
    pub fn name_to_ip(&self, name: &str, now: u64) -> Option<Ipv4Addr> {
        if let Some(s) = self.statics.values().find(|s| s.name.as_deref() == Some(name)) {
            return Some(s.ip);
        }
        self.by_mac
            .values()
            .filter(|l| l.bound && l.expires > now && l.hostname.as_deref() == Some(name))
            .max_by_key(|l| (l.expires, u32::from(l.ip)))
            .map(|l| l.ip)
    }

    /// The device behind a LAN address (per-client DNS profiles): a static entry's MAC, else the
    /// client holding a live bound lease on it.
    pub fn mac_of(&self, ip: Ipv4Addr, now: u64) -> Option<Mac> {
        if let Some(m) = self.static_ips.get(&ip) {
            return Some(*m);
        }
        let m = self.by_ip.get(&ip)?;
        self.by_mac.get(m).filter(|l| l.bound && l.expires > now).map(|l| l.mac)
    }

    /// DNS: the name for a LAN address.
    pub fn ip_to_name(&self, ip: Ipv4Addr, now: u64) -> Option<String> {
        if let Some(m) = self.static_ips.get(&ip) {
            if let Some(n) = self.statics.get(m).and_then(|s| s.name.clone()) {
                return Some(n);
            }
        }
        let l = self.by_mac.get(self.by_ip.get(&ip)?)?;
        (l.bound && l.expires > now).then(|| l.hostname.clone()).flatten()
    }

    /// Live bound leases, sorted by address, for status reports: (ip, mac, name, expires, static).
    pub fn live(&self, now: u64) -> Vec<(Ipv4Addr, Mac, Option<String>, u64, bool)> {
        let mut v: Vec<_> = self
            .by_mac
            .values()
            .filter(|l| l.bound && l.expires > now)
            .map(|l| {
                let st = self.statics.get(&l.mac);
                let name = st.and_then(|s| s.name.clone()).or_else(|| l.hostname.clone());
                (l.ip, l.mac, name, l.expires, st.is_some())
            })
            .collect();
        v.sort_by_key(|x| u32::from(x.0));
        v
    }

    /// Bound leases (ACKed at least once, including released/expired ones, which keep the
    /// client's address stable); unbound offers are not persisted.
    pub fn to_text(&self) -> String {
        let mut v: Vec<&Lease> = self.by_mac.values().filter(|l| l.bound).collect();
        v.sort_by_key(|l| u32::from(l.ip));
        let mut s = String::new();
        for l in v {
            s.push_str(&format!("{} {} {} {}\n", l.expires, fmt_mac(&l.mac), l.ip, l.hostname.as_deref().unwrap_or("*")));
        }
        s
    }

    /// Loads leases written by to_text, dropping lines that are malformed or no longer valid
    /// for the current pool/static configuration. Returns the number loaded.
    pub fn load_text(&mut self, text: &str) -> usize {
        let mut n = 0;
        for line in text.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() != 4 {
                continue;
            }
            let (Ok(exp), Ok(mac), Ok(ip)) = (f[0].parse::<u64>(), parse_mac(f[1]), f[2].parse::<Ipv4Addr>()) else {
                continue;
            };
            let host = if f[3] == "*" { None } else { sanitize_hostname(f[3].as_bytes()) };
            let ok = match self.statics.get(&mac) {
                Some(s) => s.ip == ip,
                None => self.in_pool(ip) && !self.static_ips.contains_key(&ip) && Some(ip) != self.lan_ip,
            };
            if ok && !self.by_ip.contains_key(&ip) && !self.by_mac.contains_key(&mac) {
                self.by_ip.insert(ip, mac);
                self.by_mac.insert(mac, Lease { mac, ip, expires: exp, hostname: host, bound: true });
                n += 1;
            }
        }
        n
    }

    /// Writes the lease file atomically (temp file, fsync, rename).
    #[cfg(test)]
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        write_atomic(path, &self.to_text())
    }

    pub fn load(&mut self, path: &Path) -> std::io::Result<usize> {
        match std::fs::read_to_string(path) {
            Ok(t) => Ok(self.load_text(&t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
            Err(e) => Err(e),
        }
    }
}

/// Writes `text` to `path` atomically: temp file, fsync, rename, fsync of the directory.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    // `<name>.tmp` next to the file (appended, so `leases` and `leases.guest` never share one).
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = std::path::PathBuf::from(tmp);
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    if let Some(dir) = path.parent()
        && let Ok(d) = std::fs::File::open(dir)
    {
        let _ = d.sync_all();
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn db(pool: (u8, u8), statics: Vec<StaticLease>) -> LeaseDb {
        let cfg = DhcpConfig {
            pool_start: Ipv4Addr::new(10, 42, 0, pool.0),
            pool_end: Ipv4Addr::new(10, 42, 0, pool.1),
            lease_seconds: 3600,
            statics,
        };
        LeaseDb::new(&cfg, Net::new(Ipv4Addr::new(10, 42, 0, 1), 24), Ipv4Addr::new(10, 42, 0, 1))
    }

    fn ip(n: u8) -> Ipv4Addr {
        Ipv4Addr::new(10, 42, 0, n)
    }

    const A: Mac = [2, 0, 0, 0, 0, 0xa];
    const B: Mac = [2, 0, 0, 0, 0, 0xb];

    #[test]
    fn hostname_sanitizing() {
        assert_eq!(sanitize_hostname(b"Pavan's iPhone").as_deref(), Some("pavans-iphone"));
        assert_eq!(sanitize_hostname(b"host.example.com").as_deref(), Some("host"));
        assert_eq!(sanitize_hostname(b"--x--").as_deref(), Some("x"));
        assert_eq!(sanitize_hostname(b"\xff\xfe"), None);
        assert_eq!(sanitize_hostname(&[b'a'; 100]).map(|s| s.len()), Some(63));
    }

    #[test]
    fn persistence_round_trip() {
        let mut d = db((100, 110), vec![]);
        d.bind(A, ip(100), 1000, 3600, Some("laptop".into()));
        d.bind(B, ip(101), 1000, 3600, None);
        d.offer([2, 0, 0, 0, 0, 0xc], ip(102), 1000, None);
        let text = d.to_text();
        assert_eq!(text.lines().count(), 2, "{text}");
        let mut e = db((100, 110), vec![]);
        assert_eq!(e.load_text(&text), 2);
        assert_eq!(e.get(&A).unwrap().hostname.as_deref(), Some("laptop"));
        assert_eq!(e.get(&B).unwrap().ip, ip(101));
        // garbage, outside pool and duplicates are skipped
        let mut f = db((100, 110), vec![]);
        let n = f.load_text("x y z\n5000 02:00:00:00:00:0a 10.42.0.200 *\n5000 02:00:00:00:00:0b 10.42.0.105 ok\n5000 02:00:00:00:00:0c 10.42.0.105 dup\n");
        assert_eq!(n, 1);

        let dir = std::env::temp_dir().join(format!("routerd-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("leases");
        d.save(&path).unwrap();
        let mut g = db((100, 110), vec![]);
        assert_eq!(g.load(&path).unwrap(), 2);
        assert!(!path.with_extension("tmp").exists());
        std::fs::remove_dir_all(&dir).unwrap();
        let mut h = db((100, 110), vec![]);
        assert_eq!(h.load(&dir.join("missing")).unwrap(), 0);
    }
}
