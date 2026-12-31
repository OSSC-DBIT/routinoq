//! Readers for the daemons' status files (docs/status-files.md) and a few /proc and /sys values.
//!
//! These shapes mirror `crates/rdash/src/status.rs`; the status files are a documented, additive-only
//! contract, so the TUI reads them itself rather than depending on rdash (which pulls in a web server).
//!
//! Privacy by construction, as in rdash: no field holds a host name, peer name, IP address, key or error
//! text, so none of that is ever in the TUI's memory. The one exception is a station's MAC, used only to
//! follow a device between two reads; it never leaves this process (`remote` sends a number instead).
//!
//! `Router` reads, and what it finds is a `Look`; the counting is done from that in `sample`, here or on another
//! computer.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// A daemon that has not rewritten its file for this long is not running (alertd writes every 10 s).
pub const STALE_S: f64 = 30.0;
const MAX_BYTES: u64 = 4 << 20;

/// No count that comes in is bigger than this (a million gigabytes), and no measure than that: a broken file must not
/// make a sum overflow or fill the screen with digits.
const COUNT: u64 = 1 << 50;
const MEASURE: f64 = 1e9;

fn count<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    u64::deserialize(d).map(|v| v.min(COUNT))
}
fn some_count<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    Option::<u64>::deserialize(d).map(|v| v.map(|v| v.min(COUNT)))
}
fn some_measure<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    Option::<f64>::deserialize(d).map(|v| v.filter(|v| v.abs() < MEASURE))
}

/// A name somebody gave, without anything that a terminal would take for a command or that turns the line around.
pub fn clean(name: &str) -> String {
    name.chars().take(64).map(|c| if c.is_control() || matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}') { '?' } else { c }).collect()
}

/// Where the status files and the /proc, /sys roots are. Env overrides let tests point at a fake tree:
/// `RTUI_RUN` (the /run directory), `RTUI_PROC`, `RTUI_SYS`.
#[derive(Debug, Clone)]
pub struct Paths {
    pub apd: PathBuf,
    pub routerd: PathBuf,
    pub wand: PathBuf,
    pub wgd: PathBuf,
    pub alertd: PathBuf,
    pub sqmd: PathBuf,
    pub proc_root: PathBuf,
    pub sys_root: PathBuf,
}

impl Paths {
    pub fn from_env() -> Paths {
        let dir = |name: &str, usual: &str| PathBuf::from(std::env::var_os(name).unwrap_or_else(|| usual.into()));
        Paths::under(&dir("RTUI_RUN", "/run"), &dir("RTUI_PROC", "/proc"), &dir("RTUI_SYS", "/sys"))
    }

    pub fn under(run: &Path, proc_root: &Path, sys_root: &Path) -> Paths {
        Paths {
            apd: run.join("apd/status.json"),
            routerd: run.join("routerd/status.json"),
            wand: run.join("wand/state.json"),
            wgd: run.join("wgd/status.json"),
            alertd: run.join("alertd/status.json"),
            sqmd: run.join("sqmd/status.json"),
            proc_root: proc_root.into(),
            sys_root: sys_root.into(),
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Apd {
    pub aps: Vec<Ap>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Ap {
    pub role: String,
    pub ssid: String,
    pub channel: u32,
    pub width: u32,
    pub band: String,
    pub clients: Vec<Station>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Station {
    pub mac: String,
    pub signal_dbm: Option<i32>,
    #[serde(deserialize_with = "some_count")]
    pub connected_s: Option<u64>,
    #[serde(deserialize_with = "some_measure")]
    pub rx_bitrate_mbps: Option<f64>,
    #[serde(deserialize_with = "some_measure")]
    pub tx_bitrate_mbps: Option<f64>,
    /// Received from the device: its upload.
    #[serde(deserialize_with = "some_count")]
    pub rx_bytes: Option<u64>,
    /// Sent to the device: its download.
    #[serde(deserialize_with = "some_count")]
    pub tx_bytes: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Routerd {
    pub dns: Dns,
}

#[derive(Debug, Default, Serialize, Deserialize, Clone, Copy)]
#[serde(default)]
pub struct Dns {
    #[serde(deserialize_with = "count")]
    pub hits: u64,
    #[serde(deserialize_with = "count")]
    pub misses: u64,
    #[serde(deserialize_with = "count")]
    pub blocked: u64,
    #[serde(deserialize_with = "count")]
    pub blocklist_domains: u64,
    pub adblock: bool,
    /// Berserk mode, only while it is in force.
    pub strict: Option<Strict>,
}

#[derive(Debug, Default, Serialize, Deserialize, Clone, Copy)]
#[serde(default)]
pub struct Strict {
    #[serde(deserialize_with = "count")]
    pub until: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Wand {
    pub active: Option<String>,
    pub wans: Vec<Wan>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Wan {
    pub name: String,
    pub interface: Option<String>,
    pub state: String,
    pub healthy: bool,
    #[serde(deserialize_with = "some_measure")]
    pub probe_rtt_ms: Option<f64>,
    /// While not `healthy`: pings are answered, but too late (a jammed line).
    #[serde(deserialize_with = "some_measure")]
    pub late_rtt_ms: Option<f64>,
    pub active: bool,
}

impl Wand {
    pub fn active(&self) -> Option<&Wan> {
        self.wans.iter().find(|x| x.active || self.active.as_deref() == Some(x.name.as_str()))
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Wgd {
    pub peers: Vec<Peer>,
    pub client: Option<VpnClient>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Peer {
    #[serde(deserialize_with = "some_count")]
    pub last_handshake_s: Option<u64>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct VpnClient {
    pub enabled: bool,
    pub state: String,
    pub kill_switch_active: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Alertd {
    #[serde(deserialize_with = "some_measure")]
    pub temperature_c: Option<f64>,
    #[serde(deserialize_with = "some_measure")]
    pub threshold_c: Option<f64>,
    pub state: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Sqmd {
    pub state: String,
    #[serde(deserialize_with = "count")]
    pub download_kbit: u64,
    #[serde(deserialize_with = "count")]
    pub upload_kbit: u64,
    /// the automatic speed, with the rates in place now
    pub auto: Option<SqmdAuto>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SqmdAuto {
    pub download: Option<SqmdRate>,
    pub upload: Option<SqmdRate>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SqmdRate {
    #[serde(deserialize_with = "count")]
    pub kbit: u64,
}

// ------------------------------------------------------------------ files

/// What a look at a status file found.
#[derive(Debug, Default, Serialize, Deserialize)]
pub enum News<T> {
    /// Nothing that was not there the last time.
    #[default]
    Same,
    Gone,
    /// Written again, so many seconds ago; `mtime` is the time of day of it. No value: it makes no sense.
    New { age: f64, mtime: f64, value: Option<T> },
}

impl<T> News<T> {
    fn same(&self) -> bool {
        matches!(self, News::Same)
    }
}

/// To the millisecond: such a number comes over a line of text as it is, to the last bit.
fn milli(s: f64) -> f64 {
    (s * 1000.0).round() / 1000.0
}

/// One status file, read again only when it changed.
#[derive(Debug)]
struct File {
    path: PathBuf,
    /// (modification time in unix seconds, length) of the version that was read
    seen: Option<(f64, u64)>,
}

impl File {
    fn new(path: &Path) -> File {
        File { path: path.to_path_buf(), seen: None }
    }

    fn look<T: DeserializeOwned>(&mut self, wall: f64) -> News<T> {
        let meta = std::fs::metadata(&self.path).ok().filter(|m| m.is_file() && m.len() <= MAX_BYTES);
        let Some((mtime, len)) = meta.and_then(|m| Some((m.modified().ok()?.duration_since(UNIX_EPOCH).ok()?.as_secs_f64(), m.len()))) else {
            return if self.seen.take().is_some() { News::Gone } else { News::Same };
        };
        if self.seen == Some((mtime, len)) {
            return News::Same;
        }
        // the first sight of a file: it may have been left by a daemon that died long ago
        let age = if self.seen.is_none() { (wall - mtime).max(0.0) } else { 0.0 };
        self.seen = Some((mtime, len));
        News::New { age: milli(age), mtime: milli(mtime), value: std::fs::read_to_string(&self.path).ok().and_then(|t| serde_json::from_str(&t).ok()) }
    }
}

/// What is known of one status file. Its age runs on the monotonic clock from the last change seen: the board has no
/// RTC, and its clock jumps by days early in each boot.
#[derive(Debug)]
pub struct Kept<T> {
    mtime: f64,
    changed_mono: f64,
    /// a new version came with the last look
    pub fresh: bool,
    value: Option<T>,
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Kept { mtime: 0.0, changed_mono: 0.0, fresh: false, value: None }
    }
}

impl<T> Kept<T> {
    pub fn take(&mut self, news: News<T>, mono: f64) {
        self.fresh = false;
        match news {
            News::Same => {}
            News::Gone => *self = Kept::default(),
            News::New { age, mtime, value } => *self = Kept { mtime, changed_mono: mono - age, fresh: value.is_some(), value },
        }
    }

    /// The value while its daemon keeps the file current.
    pub fn get(&self, mono: f64) -> Option<&T> {
        self.value.as_ref().filter(|_| mono - self.changed_mono <= STALE_S)
    }

    /// The modification time of the current version.
    pub fn mtime(&self) -> f64 {
        self.mtime
    }
}

/// Everything one look at the router finds. What is as it was is left out.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    /// Seconds on a clock that never jumps, and unix time.
    pub mono: f64,
    pub wall: f64,
    #[serde(skip_serializing_if = "News::same")]
    pub apd: News<Apd>,
    #[serde(skip_serializing_if = "News::same")]
    pub routerd: News<Routerd>,
    #[serde(skip_serializing_if = "News::same")]
    pub wand: News<Wand>,
    #[serde(skip_serializing_if = "News::same")]
    pub wgd: News<Wgd>,
    #[serde(skip_serializing_if = "News::same")]
    pub alertd: News<Alertd>,
    #[serde(skip_serializing_if = "News::same")]
    pub sqmd: News<Sqmd>,
    /// The interface that leads to the internet.
    pub uplink: Option<(String, Counters)>,
    pub cpu: Option<(u64, u64)>,
    pub memory: Option<(f64, f64)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temp: Option<f64>,
    pub uptime: Option<u64>,
}

/// The router as its files show it.
#[derive(Debug)]
pub struct Router {
    paths: Paths,
    /// apd, routerd, wand, wgd, alertd, sqmd
    files: [File; 6],
    /// The uplink wand named last, and when.
    uplink: Option<(String, f64)>,
    /// When alertd told the temperature last.
    warm: Option<f64>,
}

impl Router {
    pub fn new(paths: Paths) -> Router {
        let files = [&paths.apd, &paths.routerd, &paths.wand, &paths.wgd, &paths.alertd, &paths.sqmd].map(|p| File::new(p));
        Router { paths, files, uplink: None, warm: None }
    }

    /// `mono`: seconds on a monotonic clock; `wall`: unix time (to judge a file seen for the first time).
    pub fn look(&mut self, mono: f64, wall: f64) -> Look {
        let (mono, wall) = (milli(mono), milli(wall));
        let [apd, routerd, wand, wgd, alertd, sqmd] = &mut self.files;
        let (wand, alertd) = (wand.look::<Wand>(wall), alertd.look::<Alertd>(wall));
        match &wand {
            News::Same => {}
            News::New { age, value: Some(w), .. } => self.uplink = w.active().and_then(|w| w.interface.clone()).map(|n| (n, mono - age)),
            _ => self.uplink = None,
        }
        match &alertd {
            News::Same => {}
            News::New { age, value: Some(a), .. } => self.warm = a.temperature_c.map(|_| mono - age),
            _ => self.warm = None,
        }
        let current = |t: f64| mono - t <= STALE_S;
        let name = self.uplink.as_ref().filter(|u| current(u.1)).map_or("usb0", |u| u.0.as_str());
        let (proc_root, sys_root) = (&self.paths.proc_root, &self.paths.sys_root);
        Look {
            mono,
            wall,
            apd: apd.look(wall),
            routerd: routerd.look(wall),
            wand,
            wgd: wgd.look(wall),
            alertd,
            sqmd: sqmd.look(wall),
            uplink: Some(name).filter(|n| is_wan(n)).and_then(|n| Some((n.to_string(), counters(sys_root, n)?))),
            cpu: cpu_times(proc_root),
            memory: memory(proc_root),
            // asking every sensor takes longer than all the rest: only when alertd has not done it already
            temp: if self.warm.is_some_and(current) { None } else { hottest(sys_root) },
            uptime: uptime(proc_root),
        }
    }
}

// ------------------------------------------------------------------ /proc and /sys

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Counters {
    pub ifindex: u64,
    #[serde(deserialize_with = "count")]
    pub rx: u64,
    #[serde(deserialize_with = "count")]
    pub tx: u64,
}

/// Is this one of the router's uplink interfaces (docs/status-files.md, "Zones")?
pub fn is_wan(name: &str) -> bool {
    name == "usb0" || (name.len() > 3 && name.len() <= 15 && name.starts_with("enx") && name[3..].bytes().all(|b| b.is_ascii_hexdigit()))
}

pub fn counters(sys_root: &Path, iface: &str) -> Option<Counters> {
    let d = sys_root.join("class/net").join(iface);
    let n = |p: &str| read(&d.join(p))?.trim().parse::<u64>().ok().map(|v| v.min(COUNT));
    Some(Counters { ifindex: n("ifindex")?, rx: n("statistics/rx_bytes")?, tx: n("statistics/tx_bytes")? })
}

/// (total, idle) jiffies of all CPUs.
pub fn cpu_times(proc_root: &Path) -> Option<(u64, u64)> {
    let t = read(&proc_root.join("stat"))?;
    let v: Vec<u64> = t.lines().find(|l| l.starts_with("cpu "))?.split_whitespace().skip(1).map(|x| x.parse::<u64>().ok().map(|v| v.min(COUNT))).collect::<Option<_>>()?;
    (v.len() >= 4).then(|| (v.iter().take(8).sum(), v[3] + v.get(4).copied().unwrap_or(0)))
}

/// (total, available) in MB.
pub fn memory(proc_root: &Path) -> Option<(f64, f64)> {
    let t = read(&proc_root.join("meminfo"))?;
    let kb = |k: &str| t.lines().find_map(|l| l.strip_prefix(k))?.split_whitespace().next()?.parse::<f64>().ok().filter(|v| (0.0..MEASURE * 1024.0).contains(v));
    Some((kb("MemTotal:")? / 1024.0, kb("MemAvailable:")? / 1024.0))
}

pub fn uptime(proc_root: &Path) -> Option<u64> {
    read(&proc_root.join("uptime"))?.split_whitespace().next()?.parse::<f64>().ok().map(|f| (f as u64).min(COUNT))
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
    fn nothing_beyond_reason_comes_in() {
        let d: Dns = serde_json::from_str(r#"{"hits": 18446744073709551615, "blocked": 7}"#).unwrap();
        assert_eq!((d.hits, d.blocked, d.misses), (COUNT, 7, 0));
        let s: Station = serde_json::from_str(r#"{"tx_bytes": 18446744073709551615, "rx_bytes": null, "rx_bitrate_mbps": 1e300, "tx_bitrate_mbps": 433.3}"#).unwrap();
        assert_eq!((s.tx_bytes, s.rx_bytes, s.rx_bitrate_mbps, s.tx_bitrate_mbps), (Some(COUNT), None, None, Some(433.3)));
        assert_eq!(clean("Caf\u{e9} \u{1b}[2J\u{202e}x\n"), "Caf\u{e9} ?[2J?x?");
    }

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
        let d = std::env::temp_dir().join(format!("rtui-watch-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join("w.json");
        let (mut f, mut w) = (File::new(&p), Kept::<Wand>::default());
        w.take(f.look(0.0), 100.0);
        assert!(w.get(100.0).is_none() && !w.fresh);
        std::fs::write(&p, r#"{"active":"server","wans":[{"name":"server","healthy":true}]}"#).unwrap();
        let wall = std::fs::metadata(&p).unwrap().modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_secs_f64();
        w.take(f.look(wall), 101.0);
        assert!(w.fresh && w.get(101.0).is_some_and(|v| v.active().is_some()));
        w.take(f.look(wall + 90_000.0), 102.0);
        assert!(!w.fresh && w.get(102.0).is_some());
        w.take(f.look(wall), 140.0);
        assert!(w.get(140.0).is_none());
        let mut late = Kept::<Wand>::default();
        late.take(File::new(&p).look(wall + 3600.0), 500.0);
        assert!(late.get(500.0).is_none());
        std::fs::remove_file(&p).unwrap();
        assert!(matches!(f.look::<Wand>(wall), News::Gone) && matches!(f.look::<Wand>(wall), News::Same));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
