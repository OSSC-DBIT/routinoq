//! `$STATE_DIRECTORY/state.json` (0600): what was published, when it last worked, a fatal stop
//! and the last answer, so a restart or reboot neither re-updates an unchanged address nor
//! retries an answer like `badauth`. It is tied to a fingerprint of the publishing settings and
//! the secret (SHA-256 with a random salt kept in the same file): after a change of either the
//! saved state is dropped and ddnsd updates afresh.

use crate::machine::{LastUpdate, Machine};
use ring::digest;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Saved {
    pub version: u32,
    pub salt: String,
    pub fingerprint: String,
    pub published4: Option<String>,
    pub published6: Option<String>,
    pub last_success: Option<u64>,
    pub fatal: Option<String>,
    pub last_update: Option<LastUpdate>,
}

/// $STATE_DIRECTORY/state.json (systemd's StateDirectory=ddnsd); None outside systemd.
pub fn path() -> Option<PathBuf> {
    let d = std::env::var_os("STATE_DIRECTORY")?;
    let first = d.to_string_lossy().split(':').next().map(PathBuf::from)?;
    Some(first.join("state.json"))
}

pub fn new_salt() -> String {
    use ring::rand::SecureRandom;
    let mut b = [0u8; 16];
    if ring::rand::SystemRandom::new().fill(&mut b).is_err() {
        // only weakens the salt, never correctness
        b = std::process::id().to_le_bytes().repeat(4).try_into().unwrap_or([7; 16]);
    }
    hex(&b)
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn fingerprint(salt: &str, identity: &str, secret: Option<&str>) -> String {
    let mut c = digest::Context::new(&digest::SHA256);
    c.update(salt.as_bytes());
    c.update(b"\0");
    c.update(identity.as_bytes());
    c.update(b"\0");
    c.update(secret.unwrap_or("").as_bytes());
    hex(c.finish().as_ref())
}

pub fn load(path: &Path) -> Option<Saved> {
    let t = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&t).ok()
}

/// The machine to start with, and the salt to keep using. A missing, unreadable or foreign
/// (other fingerprint) state means a fresh start.
pub fn restore(saved: Option<&Saved>, identity: &str, secret: Option<&str>) -> (Machine, String, bool) {
    if let Some(s) = saved {
        if !s.salt.is_empty() && s.fingerprint == fingerprint(&s.salt, identity, secret) {
            let m = Machine {
                published4: s.published4.as_deref().and_then(|a| a.parse().ok()),
                published6: s.published6.as_deref().and_then(|a| a.parse().ok()),
                last_success: s.last_success,
                fatal: s.fatal.clone(),
                last_update: s.last_update.clone(),
                ..Machine::default()
            };
            return (m, s.salt.clone(), true);
        }
    }
    (Machine::default(), new_salt(), false)
}

pub fn snapshot(m: &Machine, salt: &str, identity: &str, secret: Option<&str>) -> Saved {
    Saved {
        version: 1,
        salt: salt.to_string(),
        fingerprint: fingerprint(salt, identity, secret),
        published4: m.published4.map(|a| a.to_string()),
        published6: m.published6.map(|a| a.to_string()),
        last_success: m.last_success,
        fatal: m.fatal.clone(),
        last_update: m.last_update.clone(),
    }
}

/// Atomic, 0600.
pub fn save(path: &Path, s: &Saved) -> std::io::Result<()> {
    let mut json = serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?;
    json.push(b'\n');
    let tmp = path.with_extension("json.tmp");
    {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            o.mode(0o600);
        }
        let mut f = o.open(&tmp)?;
        f.write_all(&json)?;
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::Timing;
    use crate::provider::{Outcome, Verdict};
    use std::net::Ipv4Addr;

    #[test]
    fn survives_a_restart_only_with_the_same_settings_and_secret() {
        let t = Timing::new(60, 25);
        let mut m = Machine::default();
        let ok = Outcome { verdict: Verdict::Ok, result: "good".into(), message: "m".into() };
        m.record(&t, 1000, Some(Ipv4Addr::new(203, 0, 113, 7)), None, &ok);
        let salt = new_salt();
        assert_eq!(salt.len(), 32);
        let saved = snapshot(&m, &salt, "duckdns|a", Some("tok"));
        assert!(!serde_json::to_string(&saved).unwrap().contains("tok\""), "the secret is not stored");
        let dir = std::env::temp_dir().join(format!("ddnsd-persist-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("state.json");
        save(&p, &saved).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let back = load(&p).unwrap();
        let (m2, salt2, kept) = restore(Some(&back), "duckdns|a", Some("tok"));
        assert!(kept);
        assert_eq!(salt2, salt);
        assert_eq!(m2.published4, m.published4);
        assert_eq!(m2.last_success, Some(1000));
        assert_eq!(m2.plan(&t, 2000, m.published4, None), crate::machine::Plan::Idle, "no re-update after a restart");
        let (m3, _, kept) = restore(Some(&back), "duckdns|a", Some("other"));
        assert!(!kept && m3.published4.is_none(), "a new secret starts afresh");
        let (_, _, kept) = restore(Some(&back), "duckdns|b", Some("tok"));
        assert!(!kept, "a new host name starts afresh");
        let mut fat = m.clone();
        fat.fatal = Some("badauth".into());
        let (m4, _, _) = restore(Some(&snapshot(&fat, &salt, "x", None)), "x", None);
        assert_eq!(m4.fatal.as_deref(), Some("badauth"), "a fatal stop survives a restart");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
