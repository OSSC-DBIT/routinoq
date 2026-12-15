//! The delegated prefix, from wand's /run/wand/state.json (`ipv6.delegated`, remaining lifetimes
//! in seconds at the time wand wrote it). Re-read when the file's mtime changes; deadlines are
//! kept on the monotonic clock, so a clock step (SNTP) changes nothing. When the file is missing
//! (wand stopped or restarting) the last known prefixes are kept until they expire, so a wand
//! restart does not renumber the LANs.

use super::plan::Delegated;
use super::prefix::Prefix6;
use serde::Deserialize;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};

#[derive(Deserialize, Default)]
#[serde(default)]
struct File {
    ipv6: Option<V6>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct V6 {
    delegated: Vec<Pd>,
}

#[derive(Deserialize)]
struct Pd {
    prefix: String,
    preferred_s: u64,
    valid_s: u64,
}

/// The delegated prefixes in a wand state document (newest first, as wand lists them).
pub fn parse(text: &str, now: Instant) -> Option<Vec<Delegated>> {
    let f: File = serde_json::from_str(text).ok()?;
    let secs = |s: u64| Duration::from_secs(s.min(10 * 365 * 86_400));
    Some(
        f.ipv6
            .map(|v| v.delegated)
            .unwrap_or_default()
            .iter()
            .filter_map(|d| {
                let prefix = Prefix6::parse(&d.prefix).ok()?;
                Some(Delegated { prefix, preferred_until: now + secs(d.preferred_s.min(d.valid_s)), valid_until: now + secs(d.valid_s) })
            })
            .filter(|d| d.valid_until > now)
            .collect(),
    )
}

pub struct WandSource {
    path: PathBuf,
    mtime: Option<SystemTime>,
    last: Vec<Delegated>,
}

impl WandSource {
    pub fn new(path: PathBuf) -> WandSource {
        WandSource { path, mtime: None, last: Vec::new() }
    }

    /// Re-reads the file if it changed. Returns true when the set of prefixes changed.
    pub fn refresh(&mut self, now: Instant) -> bool {
        let Ok(mtime) = std::fs::metadata(&self.path).and_then(|m| m.modified()) else {
            self.mtime = None;
            return false; // missing: keep what we had
        };
        if self.mtime == Some(mtime) {
            return false;
        }
        let Some(list) = std::fs::read_to_string(&self.path).ok().and_then(|t| parse(&t, now)) else {
            return false; // half-written or not wand's: try again next time
        };
        self.mtime = Some(mtime);
        let before: Vec<Prefix6> = self.current(now).iter().map(|d| d.prefix).collect();
        self.last = list;
        before != self.current(now).iter().map(|d| d.prefix).collect::<Vec<_>>()
    }

    /// The prefixes still valid at `now`, newest first.
    pub fn current(&self, now: Instant) -> Vec<Delegated> {
        self.last.iter().filter(|d| d.valid_until > now).copied().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_wands_document() {
        let now = Instant::now();
        let text = r#"{"pid":7,"active":"server","wans":[],"ipv6":{"uplink":"server","delegated":[
            {"prefix":"2001:db8:0:20::/60","preferred_s":100,"valid_s":200},
            {"prefix":"2001:db8:0:10::/60","preferred_s":0,"valid_s":50},
            {"prefix":"bogus","preferred_s":1,"valid_s":1},
            {"prefix":"2001:db8:0:30::/60","preferred_s":0,"valid_s":0}],"default_route":true,"future":1}}"#;
        let d = parse(text, now).unwrap();
        assert_eq!(d.len(), 2, "bad and expired entries dropped");
        assert_eq!(d[0].prefix.to_string(), "2001:db8:0:20::/60");
        assert_eq!(d[0].preferred_until, now + Duration::from_secs(100));
        assert_eq!(d[1].valid_until, now + Duration::from_secs(50));
        assert_eq!(parse(r#"{"pid":1,"wans":[]}"#, now), Some(vec![]), "wand without IPv6");
        assert_eq!(parse("{not json", now), None);
    }

    #[test]
    fn file_follows_mtime_and_survives_removal() {
        let dir = std::env::temp_dir().join(format!("routerd-wand-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("state.json");
        let mut s = WandSource::new(f.clone());
        let now = Instant::now();
        assert!(!s.refresh(now) && s.current(now).is_empty(), "no file yet");
        std::fs::write(&f, r#"{"ipv6":{"delegated":[{"prefix":"2001:db8::/56","preferred_s":10,"valid_s":20}]}}"#).unwrap();
        assert!(s.refresh(now));
        assert_eq!(s.current(now).len(), 1);
        assert!(!s.refresh(now), "unchanged mtime: not re-read");
        std::fs::remove_file(&f).unwrap();
        assert!(!s.refresh(now));
        assert_eq!(s.current(now).len(), 1, "wand restarting: the prefix is kept");
        assert!(s.current(now + Duration::from_secs(21)).is_empty(), "until it expires");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
