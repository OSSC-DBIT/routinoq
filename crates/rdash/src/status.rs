//! Readers for the daemons' status files (docs/status-files.md) and a few /proc and /sys values.
//!
//! Privacy by construction: these structs have no field for host names, peer names, IP addresses,
//! keys or error texts, so nothing of that kind is ever in rdash's memory to leak. The one
//! exception is a station's MAC, which `sample` needs to follow a device between two files; it is
//! not `Serialize`, and tests check that none reaches a response.

use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// A daemon that has not rewritten its file for this long is not running (alertd: every 10 s).
pub const STALE_S: f64 = 30.0;
const MAX_BYTES: u64 = 4 << 20;

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Apd {
    pub aps: Vec<Ap>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Ap {
    pub role: String,
    pub ssid: String,
    pub channel: u32,
    pub width: u32,
    pub band: String,
    pub clients: Vec<Station>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Station {
    pub mac: String,
    pub signal_dbm: Option<i32>,
    pub connected_s: Option<u64>,
    pub rx_bitrate_mbps: Option<f64>,
    pub tx_bitrate_mbps: Option<f64>,
    /// Received from the device: its upload.
    pub rx_bytes: Option<u64>,
    /// Sent to the device: its download.
    pub tx_bytes: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Routerd {
    pub dns: Dns,
}

#[derive(Debug, Default, Deserialize, Clone, Copy)]
#[serde(default)]
pub struct Dns {
    pub hits: u64,
    pub misses: u64,
    pub blocked: u64,
    pub blocklist_domains: u64,
    pub adblock: bool,
    /// Berserk mode, only while it is in force.
    pub strict: Option<Strict>,
}

#[derive(Debug, Default, Deserialize, Clone, Copy)]
#[serde(default)]
pub struct Strict {
    pub until: u64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Wand {
    pub active: Option<String>,
    pub wans: Vec<Wan>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Wan {
    pub name: String,
    pub interface: Option<String>,
    pub state: String,
    pub healthy: bool,
    pub probe_rtt_ms: Option<f64>,
    /// While not `healthy`: pings are answered, but too late (a jammed line).
    pub late_rtt_ms: Option<f64>,
    pub active: bool,
}

impl Wand {
    pub fn active(&self) -> Option<&Wan> {
        self.wans.iter().find(|x| x.active || self.active.as_deref() == Some(x.name.as_str()))
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Wgd {
    pub peers: Vec<Peer>,
    pub client: Option<VpnClient>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Peer {
    pub last_handshake_s: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct VpnClient {
    pub enabled: bool,
    pub state: String,
    pub kill_switch_active: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Alertd {
    pub temperature_c: Option<f64>,
    pub threshold_c: Option<f64>,
    pub state: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct Sqmd {
    pub state: String,
    pub download_kbit: u64,
    pub upload_kbit: u64,
    /// the automatic speed, with the rates in place now
    pub auto: Option<SqmdAuto>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqmdAuto {
    pub download: Option<SqmdRate>,
    pub upload: Option<SqmdRate>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct SqmdRate {
    pub kbit: u64,
}

// ------------------------------------------------------------------ files

/// One status file, parsed again only when it changed. Its age runs on the monotonic clock from the
/// last change seen: the board has no RTC, and its clock jumps by days early in each boot.
#[derive(Debug)]
pub struct Watched<T> {
    path: PathBuf,
    /// (modification time in unix seconds, length) of the version in `value`
    seen: Option<(f64, u64)>,
    changed_mono: f64,
    /// a new version appeared at the last poll
    pub fresh: bool,
    value: Option<T>,
}

impl<T: DeserializeOwned> Watched<T> {
    pub fn new(path: &Path) -> Self {
        Watched { path: path.to_path_buf(), seen: None, changed_mono: 0.0, fresh: false, value: None }
    }

    pub fn poll(&mut self, mono: f64, wall: f64) {
        self.fresh = false;
        let meta = std::fs::metadata(&self.path).ok().filter(|m| m.is_file() && m.len() <= MAX_BYTES);
        let Some((mtime, len)) = meta.and_then(|m| Some((m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs_f64(), m.len()))) else {
            self.seen = None;
            self.value = None;
            return;
        };
        if self.seen == Some((mtime, len)) {
            return;
        }
        // the first sight of a file: it may have been left by a daemon that died long ago
        self.changed_mono = if self.seen.is_none() { mono - (wall - mtime).max(0.0) } else { mono };
        self.seen = Some((mtime, len));
        self.value = std::fs::read_to_string(&self.path).ok().and_then(|t| serde_json::from_str(&t).ok());
        self.fresh = self.value.is_some();
    }

    /// The value while its daemon keeps the file current.
    pub fn get(&self, mono: f64) -> Option<&T> {
        self.value.as_ref().filter(|_| mono - self.changed_mono <= STALE_S)
    }

    /// The modification time of the current version.
    pub fn mtime(&self) -> f64 {
        self.seen.map_or(0.0, |s| s.0)
    }
}

// ------------------------------------------------------------------ /proc and /sys

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counters {
    pub ifindex: u64,
    pub rx: u64,
    pub tx: u64,
}

/// Is this one of the router's uplink interfaces (docs/status-files.md, "Zones")?
pub fn is_wan(name: &str) -> bool {
    name == "usb0" || (name.len() > 3 && name.len() <= 15 && name.starts_with("enx") && name[3..].bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn counters(sys_root: &Path, iface: &str) -> Option<Counters> {
    let d = sys_root.join("class/net").join(iface);
    let n = |p: &str| read(&d.join(p))?.trim().parse::<u64>().ok();
    Some(Counters { ifindex: n("ifindex")?, rx: n("statistics/rx_bytes")?, tx: n("statistics/tx_bytes")? })
}

/// (total, idle) jiffies of all CPUs.
pub fn cpu_times(proc_root: &Path) -> Option<(u64, u64)> {
    let t = read(&proc_root.join("stat"))?;
    let v: Vec<u64> = t.lines().find(|l| l.starts_with("cpu "))?.split_whitespace().skip(1).map(|x| x.parse().ok()).collect::<Option<_>>()?;
    (v.len() >= 4).then(|| (v.iter().take(8).sum(), v[3] + v.get(4).copied().unwrap_or(0)))
}

/// (total, available) in MB.
pub fn memory(proc_root: &Path) -> Option<(f64, f64)> {
    let t = read(&proc_root.join("meminfo"))?;
    let kb = |k: &str| t.lines().find_map(|l| l.strip_prefix(k))?.split_whitespace().next()?.parse::<f64>().ok();
    Some((kb("MemTotal:")? / 1024.0, kb("MemAvailable:")? / 1024.0))
}

pub fn uptime(proc_root: &Path) -> Option<u64> {
    read(&proc_root.join("uptime"))?.split_whitespace().next()?.parse::<f64>().ok().map(|f| f as u64)
}

/// The hottest sensor in degrees C.
pub fn hottest(sys_root: &Path) -> Option<f64> {
    let dir = std::fs::read_dir(sys_root.join("class/thermal")).ok()?;
    dir.flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("thermal_zone"))
        .filter_map(|e| read(&e.path().join("temp"))?.trim().parse::<f64>().ok())
        .map(|m| m / 1000.0)
        .filter(|c| (-40.0..200.0).contains(c))
        .fold(None, |m: Option<f64>, c| Some(m.map_or(c, |m| m.max(c))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wan_names() {
        for n in ["usb0", "enx00e04c680123"] {
            assert!(is_wan(n), "{n}");
        }
        for n in ["wlan0", "lo", "enx", "enx../../../x", "enx00e04c6801234", "wg0", ""] {
            assert!(!is_wan(n), "{n}");
        }
    }

    #[test]
    fn a_file_ages_on_the_monotonic_clock() {
        let d = std::env::temp_dir().join(format!("rdash-watch-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("w.json");
        let mut w: Watched<Wand> = Watched::new(&p);
        w.poll(100.0, 0.0);
        assert!(w.get(100.0).is_none() && !w.fresh);
        std::fs::write(&p, r#"{"active":"server","wans":[{"name":"server","healthy":true}]}"#).unwrap();
        let wall = std::fs::metadata(&p).unwrap().modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_secs_f64();
        w.poll(101.0, wall);
        assert!(w.fresh && w.get(101.0).is_some_and(|v| v.active().is_some()));
        // unchanged: not parsed again, and it goes stale by itself, whatever the wall clock does
        w.poll(102.0, wall + 90_000.0);
        assert!(!w.fresh && w.get(102.0).is_some());
        w.poll(140.0, wall);
        assert!(w.get(140.0).is_none());
        // first seen long after it was written: a dead daemon's file is not current
        let mut late: Watched<Wand> = Watched::new(&p);
        late.poll(500.0, wall + 3600.0);
        assert!(late.get(500.0).is_none());
        // a broken file is no value
        std::fs::write(&p, "{broken").unwrap();
        w.poll(141.0, wall);
        assert!(w.get(141.0).is_none());
        std::fs::remove_file(&p).unwrap();
        w.poll(142.0, wall);
        assert!(w.get(142.0).is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
