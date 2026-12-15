//! /run/ddnsd/status.json: the contract in docs/status-files.md (read by rweb's Dynamic DNS page
//! and `ddnsd status`). Optional fields are `null`, never left out. The secret never appears
//! here: every text is redacted before it is stored.

use crate::machine::LastUpdate;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Family {
    pub detected: Option<String>,
    pub published: Option<String>,
    /// The echo service (scheme://host/path) or "wand".
    pub source: Option<String>,
    pub checked: Option<u64>,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Status {
    pub version: u32,
    pub updated: u64,
    pub enabled: bool,
    /// ok | disabled | waiting | updating | backoff | fatal | error | stopped
    pub state: String,
    pub provider: Option<String>,
    pub hostname: Option<String>,
    pub ipv4: Option<Family>,
    pub ipv6: Option<Family>,
    pub last_update: Option<LastUpdate>,
    pub last_success: Option<u64>,
    pub next_attempt: Option<u64>,
    pub failures: u32,
    pub fatal: Option<String>,
}

/// DDNSD_STATUS overrides; else $RUNTIME_DIRECTORY (RuntimeDirectory=ddnsd) or /run/ddnsd.
pub fn path() -> PathBuf {
    if let Some(p) = std::env::var_os("DDNSD_STATUS") {
        return PathBuf::from(p);
    }
    let dir = std::env::var_os("RUNTIME_DIRECTORY")
        .and_then(|d| d.to_string_lossy().split(':').next().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/run/ddnsd"));
    dir.join("status.json")
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Atomic (temp file + rename), 0644 whatever the umask.
pub fn write(path: &Path, s: &Status) -> std::io::Result<()> {
    let mut json = serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?;
    json.push(b'\n');
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&json)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o644))?;
        }
    }
    std::fs::rename(&tmp, path)
}

fn ago(now: u64, t: Option<u64>) -> String {
    match t {
        None => "never".into(),
        Some(t) => {
            let s = now.saturating_sub(t);
            match s {
                0..=119 => format!("{s} s ago"),
                120..=7199 => format!("{} min ago", s / 60),
                _ => format!("{} h ago", s / 3600),
            }
        }
    }
}

fn until(now: u64, t: Option<u64>) -> String {
    match t {
        None => "-".into(),
        Some(t) if t <= now => "now".into(),
        Some(t) => format!("in {} s", t - now),
    }
}

/// `ddnsd status`.
pub fn render(s: &Status, now: u64) -> String {
    let mut out = format!(
        "ddnsd: {} ({}) {} {} (updated {})\n",
        s.state,
        if s.enabled { "enabled" } else { "disabled" },
        s.provider.as_deref().unwrap_or("-"),
        s.hostname.as_deref().unwrap_or("-"),
        ago(now, Some(s.updated))
    );
    for (name, f) in [("ipv4", &s.ipv4), ("ipv6", &s.ipv6)] {
        if let Some(f) = f {
            out.push_str(&format!(
                "  {name}: detected {} published {} (checked {}{}){}\n",
                f.detected.as_deref().unwrap_or("-"),
                f.published.as_deref().unwrap_or("-"),
                ago(now, f.checked),
                f.source.as_deref().map(|s| format!(" via {s}")).unwrap_or_default(),
                f.error.as_deref().map(|e| format!("\n    error: {e}")).unwrap_or_default()
            ));
        }
    }
    if let Some(l) = &s.last_update {
        out.push_str(&format!("  last update {}: {} {}\n", ago(now, Some(l.time)), l.result, l.message));
    }
    out.push_str(&format!("  last success {}, next attempt {}, failures {}\n", ago(now, s.last_success), until(now, s.next_attempt), s.failures));
    if let Some(f) = &s.fatal {
        out.push_str(&format!("  STOPPED: {f} (fix the settings, or `systemctl reload ddnsd` to try again)\n"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_field_names() {
        let s = Status { version: 1, state: "ok".into(), ipv4: Some(Family::default()), ..Default::default() };
        let v = serde_json::to_value(&s).unwrap();
        for k in ["version", "updated", "enabled", "state", "provider", "hostname", "ipv4", "ipv6", "last_update", "last_success", "next_attempt", "failures", "fatal"] {
            assert!(v.get(k).is_some(), "{k}");
        }
        for k in ["detected", "published", "source", "checked", "error"] {
            assert!(v["ipv4"].get(k).is_some(), "{k}");
        }
        assert!(v["ipv6"].is_null());
        let text = render(&s, 100);
        assert!(text.starts_with("ddnsd: ok (disabled)"), "{text}");
    }
}
