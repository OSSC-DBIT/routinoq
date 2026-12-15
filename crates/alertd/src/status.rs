//! /run/alertd/status.json: the contract in docs/status-files.md (read by rweb and
//! `alertd status`). Exactly these fields; `hot_since`/`last_alert` (and `temperature_c`/`zone`
//! when no zone can be read) are `null`, never left out.

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Status {
    pub version: u32,
    pub updated: u64,
    pub temperature_c: Option<f64>,
    pub zone: Option<String>,
    pub threshold_c: f64,
    /// "ok" | "hot"
    pub state: String,
    pub hot_since: Option<u64>,
    pub last_alert: Option<u64>,
    /// "ok" | "not configured" | "error: <short text>"
    pub telegram: String,
    /// same values as telegram
    pub discord: String,
}

/// One decimal, as in the contract's example (43.4).
pub fn round1(v: f64) -> f64 {
    (v * 10.0).round() / 10.0
}

/// ALERTD_STATUS overrides; else $RUNTIME_DIRECTORY (systemd's RuntimeDirectory=alertd) or
/// /run/alertd.
pub fn path() -> PathBuf {
    if let Some(p) = std::env::var_os("ALERTD_STATUS") {
        return PathBuf::from(p);
    }
    let dir = std::env::var_os("RUNTIME_DIRECTORY")
        .and_then(|d| d.to_string_lossy().split(':').next().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/run/alertd"));
    dir.join("status.json")
}

/// Write atomically (temp file + rename), mode 0644 whatever the UMask (the unit has 0077).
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

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::secret::tests::tmpdir;

    pub fn sample() -> Status {
        Status {
            version: 1,
            updated: 1_765_700_000,
            temperature_c: Some(43.4),
            zone: Some("cpuss1-thermal".into()),
            threshold_c: 45.0,
            state: "ok".into(),
            hot_since: None,
            last_alert: None,
            telegram: "not configured".into(),
            discord: "ok".into(),
        }
    }

    #[test]
    fn contract_field_names_exactly() {
        let v: serde_json::Value = serde_json::to_value(sample()).unwrap();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        let mut sorted = keys.clone();
        sorted.sort();
        let mut want = [
            "version", "updated", "temperature_c", "zone", "threshold_c", "state", "hot_since", "last_alert",
            "telegram", "discord",
        ];
        want.sort();
        assert_eq!(sorted, want);
        assert_eq!(v["version"], 1);
        assert!(v["hot_since"].is_null() && v["last_alert"].is_null(), "null, not omitted");
        assert_eq!(v["temperature_c"], 43.4);
        let hot = Status { state: "hot".into(), hot_since: Some(5), last_alert: Some(6), temperature_c: None, zone: None, ..sample() };
        let v = serde_json::to_value(hot).unwrap();
        assert_eq!((v["hot_since"].as_u64(), v["last_alert"].as_u64()), (Some(5), Some(6)));
        assert!(v["temperature_c"].is_null() && v["zone"].is_null());
        // the field order in the file follows the contract
        let text = serde_json::to_string(&sample()).unwrap();
        assert!(text.starts_with(r#"{"version":1,"updated":1765700000,"temperature_c":43.4,"zone":"cpuss1-thermal","threshold_c":45.0,"state":"ok","hot_since":null,"last_alert":null,"telegram":"not configured","discord":"ok"}"#), "{text}");
    }

    #[test]
    fn writes_atomically_with_mode_0644() {
        let d = tmpdir("status");
        let f = d.join("status.json");
        write(&f, &sample()).unwrap();
        write(&f, &sample()).unwrap();
        let back: Status = serde_json::from_str(&std::fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(back, sample());
        assert!(!d.join("status.json.tmp").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o644);
        }
        assert_eq!(round1(43.449), 43.4);
        assert_eq!(round1(47.26), 47.3);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
