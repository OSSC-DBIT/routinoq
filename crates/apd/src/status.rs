//! /run/apd/status.json: what apd runs and who is connected, for rweb and other readers.
//! Format: docs/status-files.md ("version": 1; readers ignore unknown fields). Written
//! atomically (temporary file + rename) with mode 0644, every 5 s and on client changes.

use nl80211::{Station, mac_string};
use serde::Serialize;
use std::io::{self, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub version: u32,
    pub updated: u64,
    pub country: String,
    /// The APs running now; a network the schedule switched off is absent.
    pub aps: Vec<ApStatus>,
    /// Only with a Wi-Fi schedule or a guest time limit configured.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub schedule: Option<crate::schedule::ScheduleStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ApStatus {
    /// "lan" or "guest".
    pub role: &'static str,
    pub interface: String,
    pub ssid: String,
    pub channel: u32,
    pub freq: u32,
    /// MHz, as the kernel runs it (the chosen width if the kernel did not say).
    pub width: u32,
    /// "5" or "2.4".
    pub band: &'static str,
    /// Unix seconds when the AP came up.
    pub up_since: u64,
    pub clients: Vec<ClientStatus>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ClientStatus {
    pub mac: String,
    pub signal_dbm: Option<i32>,
    pub connected_s: Option<u32>,
    pub inactive_ms: Option<u32>,
    pub rx_bitrate_mbps: Option<f64>,
    /// null when the driver reports no TX rate (ath10k on this board does not for AP clients).
    pub tx_bitrate_mbps: Option<f64>,
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
}

impl ClientStatus {
    pub fn from_station(s: &Station) -> ClientStatus {
        let mbps = |r: Option<u32>| r.map(|v| f64::from(v) / 10.0);
        ClientStatus {
            mac: mac_string(&s.mac),
            signal_dbm: s.signal_dbm.or(s.signal_avg_dbm).map(i32::from),
            connected_s: s.connected_s,
            inactive_ms: s.inactive_ms,
            rx_bitrate_mbps: mbps(s.rx_bitrate),
            tx_bitrate_mbps: mbps(s.tx_bitrate),
            rx_bytes: s.rx_bytes,
            tx_bytes: s.tx_bytes,
        }
    }
}

pub fn band_label(freq: u32) -> &'static str {
    if freq < 3000 { "2.4" } else { "5" }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The JSON text (one line, newline-terminated).
pub fn render(s: &Status) -> String {
    let mut t = serde_json::to_string(s).unwrap_or_else(|_| "{}".into());
    t.push('\n');
    t
}

/// Write `text` to `path` atomically, world-readable (0644 regardless of the umask).
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("status.json");
    let tmp = dir.join(format!(".{name}.{}", std::process::id()));
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))?;
        }
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn station() -> Station {
        Station {
            mac: [0x2e, 0x8f, 0xc0, 0x85, 0xb5, 0xa5],
            inactive_ms: Some(804),
            connected_s: Some(197),
            signal_dbm: Some(-57),
            rx_bitrate: Some(963),
            tx_bitrate: None,
            rx_bytes: Some(16_279_904),
            tx_bytes: Some(145_651_214),
            ..Default::default()
        }
    }

    #[test]
    fn matches_the_contract() {
        let s = Status {
            version: 1,
            updated: 1_797_180_000,
            country: "IN".into(),
            schedule: None,
            aps: vec![
                ApStatus {
                    role: "lan",
                    interface: "wlan0".into(),
                    ssid: "ardn5".into(),
                    channel: 36,
                    freq: 5180,
                    width: 20,
                    band: band_label(5180),
                    up_since: 1_797_170_000,
                    clients: vec![ClientStatus::from_station(&station())],
                },
                ApStatus {
                    role: "guest",
                    interface: "wlan0g".into(),
                    ssid: "ardn5-guest".into(),
                    channel: 36,
                    freq: 5180,
                    width: 20,
                    band: "5",
                    up_since: 1_797_170_005,
                    clients: vec![],
                },
            ],
        };
        let text = render(&s);
        assert!(text.ends_with('\n'));
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(v["version"], 1);
        assert_eq!(v["country"], "IN");
        let ap = &v["aps"][0];
        assert_eq!(
            (
                ap["role"].as_str(),
                ap["interface"].as_str(),
                ap["band"].as_str()
            ),
            (Some("lan"), Some("wlan0"), Some("5"))
        );
        assert_eq!(
            (ap["channel"].as_u64(), ap["width"].as_u64()),
            (Some(36), Some(20))
        );
        let c = &ap["clients"][0];
        assert_eq!(c["mac"], "2e:8f:c0:85:b5:a5");
        assert_eq!(c["signal_dbm"], -57);
        assert_eq!(c["rx_bitrate_mbps"], 96.3);
        assert!(c["tx_bitrate_mbps"].is_null());
        assert_eq!(c["tx_bytes"], 145_651_214u64);
        assert_eq!(v["aps"][1]["role"], "guest");
        assert_eq!(band_label(2437), "2.4");
        assert!(v.get("schedule").is_none(), "absent without a schedule (unchanged file)");
        let w = crate::schedule::Wanted { main_on: false, guest_on: false, reason: Some(crate::schedule::Reason::Schedule), next_change: Some(1_797_200_000) };
        let with = Status { aps: vec![], schedule: Some(crate::schedule::ScheduleStatus::of(&w, true, None)), ..s };
        let v: serde_json::Value = serde_json::from_str(&render(&with)).unwrap();
        assert_eq!(v["schedule"], serde_json::json!({"main":"off","guest":"off","reason":"schedule","next_change":1_797_200_000u64,"guest_until":null}));
        assert_eq!(v["aps"].as_array().map(Vec::len), Some(0));
    }

    #[cfg(unix)]
    #[test]
    fn atomic_write_is_world_readable() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("apd-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("status.json");
        write_atomic(&p, "{\"version\":1}\n").unwrap();
        write_atomic(&p, "{\"version\":1,\"aps\":[]}\n").unwrap();
        assert_eq!(
            std::fs::read_to_string(&p).unwrap(),
            "{\"version\":1,\"aps\":[]}\n"
        );
        let mode = std::fs::metadata(&p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o644);
        // no temporary files left behind
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
