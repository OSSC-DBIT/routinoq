//! What the bot reads: the other daemons' status files (contracts in docs/status-files.md) and a
//! few plain files under /proc and /sys. Every root is injectable (tests use fixture trees).
//! Everything is tolerant: a missing file is "absent", an unparsable one "unreadable", missing
//! fields take defaults and unknown fields are ignored; a file older than [`STALE_S`] is reported
//! as stale (and the notifier ignores it).
//!
//! Nothing here reads secrets: no Wi-Fi passphrases, no WireGuard keys, no token files.

use crate::config::{Config, iface_matches};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

/// The daemons rewrite their files every 5-10 s; a minute without an update means "not running".
pub const STALE_S: u64 = 60;

// ------------------------------------------------------------------ status documents

#[derive(Clone, Debug, PartialEq)]
pub enum Doc<T> {
    Absent,
    Unreadable(String),
    Present { v: T, age_s: Option<u64> },
}

impl<T> Doc<T> {
    /// The document, if present and not stale.
    pub fn fresh(&self) -> Option<&T> {
        match self {
            Doc::Present { v, age_s } if age_s.is_none_or(|a| a <= STALE_S) => Some(v),
            _ => None,
        }
    }
    /// The document, stale or not.
    pub fn get(&self) -> Option<&T> {
        match self {
            Doc::Present { v, .. } => Some(v),
            _ => None,
        }
    }
    pub fn stale_age(&self) -> Option<u64> {
        match self {
            Doc::Present { age_s: Some(a), .. } if *a > STALE_S => Some(*a),
            _ => None,
        }
    }
}

trait Updated {
    fn updated(&self) -> u64;
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct ApdStatus {
    pub updated: u64,
    pub country: Option<String>,
    pub aps: Vec<Ap>,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Ap {
    pub role: String,
    pub interface: String,
    pub ssid: Option<String>,
    pub channel: Option<u32>,
    pub freq: Option<u32>,
    pub width: Option<u32>,
    pub band: Option<String>,
    pub up_since: Option<u64>,
    pub clients: Vec<WifiClient>,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct WifiClient {
    pub mac: String,
    pub signal_dbm: Option<i32>,
    pub connected_s: Option<u64>,
    pub inactive_ms: Option<u64>,
    pub rx_bitrate_mbps: Option<f64>,
    pub tx_bitrate_mbps: Option<f64>,
    /// Received by the AP = sent by the device.
    pub rx_bytes: Option<u64>,
    /// Sent by the AP = received by the device.
    pub tx_bytes: Option<u64>,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct RouterdStatus {
    pub updated: u64,
    pub lans: Vec<Lan>,
    pub leases: Vec<Lease>,
    pub dns: Option<Dns>,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Lan {
    pub name: String,
    pub interface: String,
    pub address: String,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Lease {
    pub lan: String,
    pub ip: String,
    pub mac: String,
    pub hostname: Option<String>,
    pub expires_in: Option<i64>,
    #[serde(rename = "static")]
    pub is_static: bool,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Dns {
    pub upstreams: Vec<String>,
    pub cache_entries: u64,
    pub hits: u64,
    pub misses: u64,
    pub blocked: u64,
    pub blocklist_domains: u64,
    pub adblock: Option<bool>,
}

impl RouterdStatus {
    pub fn lease(&self, mac: &str) -> Option<&Lease> {
        self.leases.iter().find(|l| l.mac.eq_ignore_ascii_case(mac))
    }
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct WgdStatus {
    pub updated: u64,
    pub interface: String,
    pub address: String,
    pub listen_port: Option<u16>,
    pub peers: Vec<WgPeer>,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct WgPeer {
    pub name: String,
    pub allowed_ips: Vec<String>,
    /// Seconds since the last handshake (wgd writes an age, not a time).
    pub last_handshake_s: Option<u64>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct AlertdStatus {
    pub updated: u64,
    pub temperature_c: Option<f64>,
    pub zone: Option<String>,
    pub threshold_c: Option<f64>,
    pub state: Option<String>,
    pub hot_since: Option<u64>,
    pub last_alert: Option<u64>,
    pub telegram: Option<String>,
    pub discord: Option<String>,
}

impl AlertdStatus {
    /// Some(true) hot, Some(false) ok, None: a state this version does not know.
    pub fn hot(&self) -> Option<bool> {
        match self.state.as_deref() {
            Some("hot") => Some(true),
            Some("ok") => Some(false),
            _ => None,
        }
    }
}

/// /run/wand/state.json (crates/wand/src/state.rs); it has no `updated`, so its age is the
/// file's modification time.
#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct WandState {
    pub active: Option<String>,
    pub pending: bool,
    pub wans: Vec<WandWan>,
}

#[derive(Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct WandWan {
    pub name: String,
    pub interface: Option<String>,
    pub state: String,
    pub address: Option<String>,
    pub gateway: Option<String>,
    pub healthy: bool,
    pub active: bool,
}

impl Updated for ApdStatus {
    fn updated(&self) -> u64 {
        self.updated
    }
}
impl Updated for RouterdStatus {
    fn updated(&self) -> u64 {
        self.updated
    }
}
impl Updated for WgdStatus {
    fn updated(&self) -> u64 {
        self.updated
    }
}
impl Updated for AlertdStatus {
    fn updated(&self) -> u64 {
        self.updated
    }
}
impl Updated for WandState {
    fn updated(&self) -> u64 {
        0
    }
}

fn read_doc<T: DeserializeOwned + Updated>(path: &Path, now: u64) -> Doc<T> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Doc::Absent,
        Err(e) => return Doc::Unreadable(format!("{}: {}", path.display(), e.kind())),
    };
    match serde_json::from_str::<T>(&text) {
        Ok(v) => {
            let age_s = match v.updated() {
                0 => std::fs::metadata(path)
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map(|d| now.saturating_sub(d.as_secs())),
                u => Some(now.saturating_sub(u)),
            };
            Doc::Present { v, age_s }
        }
        Err(e) => Doc::Unreadable(format!("{}: {}", path.display(), crate::report::clean(&e.to_string(), 120))),
    }
}

// ------------------------------------------------------------------ /proc and /sys

#[derive(Clone, Debug, PartialEq)]
pub struct Mem {
    pub total_kb: u64,
    pub available_kb: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Zone {
    pub index: u32,
    pub name: String,
    pub temp_c: f64,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Iface {
    pub name: String,
    pub operstate: Option<String>,
    pub carrier: Option<bool>,
    pub rx_bytes: Option<u64>,
    pub tx_bytes: Option<u64>,
    pub speed_mbps: Option<u32>,
}

impl Iface {
    /// Link up: operstate up (or unknown, as some USB gadget drivers report) and no "no carrier".
    pub fn link_up(&self) -> bool {
        matches!(self.operstate.as_deref(), Some("up") | Some("unknown")) && self.carrier != Some(false)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Route {
    pub iface: String,
    pub dest: Ipv4Addr,
    pub gateway: Ipv4Addr,
    pub mask: Ipv4Addr,
    pub flags: u32,
    pub metric: u32,
}

const RTF_UP: u32 = 0x1;

impl Route {
    pub fn is_default(&self) -> bool {
        self.dest.is_unspecified() && self.mask.is_unspecified() && self.flags & RTF_UP != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CpuTimes {
    pub busy: u64,
    pub total: u64,
}

/// CPU use between two samples, 0-100 %.
pub fn cpu_percent(a: CpuTimes, b: CpuTimes) -> Option<f64> {
    let total = b.total.checked_sub(a.total)?;
    let busy = b.busy.checked_sub(a.busy)?;
    (total > 0).then(|| (busy as f64 * 100.0 / total as f64).clamp(0.0, 100.0))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WanSource {
    /// From wand's state file.
    Wand,
    /// From the kernel's routes (NetworkManager runs the WAN today).
    Kernel,
    /// No WAN interface found.
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Wan {
    pub iface: Option<String>,
    pub up: bool,
    pub link: Option<Iface>,
    /// `10.55.0.2/24`
    pub address: Option<String>,
    pub gateway: Option<String>,
    pub source: WanSource,
}

#[derive(Clone, Debug)]
pub struct Snapshot {
    pub now: u64,
    pub hostname: Option<String>,
    pub uptime_s: Option<u64>,
    pub load: Option<[f64; 3]>,
    pub cpus: usize,
    pub mem: Option<Mem>,
    pub zones: Vec<Zone>,
    pub wan: Wan,
    pub apd: Doc<ApdStatus>,
    pub routerd: Doc<RouterdStatus>,
    pub wgd: Doc<WgdStatus>,
    pub alertd: Doc<AlertdStatus>,
    pub wand: Doc<WandState>,
}

impl Snapshot {
    pub fn hottest(&self) -> Option<&Zone> {
        self.zones.iter().max_by(|a, b| a.temp_c.total_cmp(&b.temp_c))
    }
    pub fn ap(&self, role: &str) -> Option<&Ap> {
        self.apd.get().and_then(|a| a.aps.iter().find(|ap| ap.role == role))
    }
}

#[derive(Clone, Debug)]
pub struct Sources {
    pub proc: PathBuf,
    pub sys: PathBuf,
    pub apd: PathBuf,
    pub routerd: PathBuf,
    pub wand: PathBuf,
    pub wgd: PathBuf,
    pub alertd: PathBuf,
    pub wan_patterns: Vec<String>,
}

fn read_trim(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

fn read_u64(p: &Path) -> Option<u64> {
    read_trim(p)?.parse().ok()
}

impl Sources {
    pub fn from_config(c: &Config) -> Sources {
        Sources {
            proc: c.paths.proc.clone(),
            sys: c.paths.sys.clone(),
            apd: c.paths.apd_status.clone(),
            routerd: c.paths.routerd_status.clone(),
            wand: c.paths.wand_state.clone(),
            wgd: c.paths.wgd_status.clone(),
            alertd: c.paths.alertd_status.clone(),
            wan_patterns: c.wan_interfaces.clone(),
        }
    }

    pub fn snapshot(&self, now: u64) -> Snapshot {
        let wand = read_doc::<WandState>(&self.wand, now);
        let routes = self.routes();
        let wan = self.wan(&wand, &routes);
        Snapshot {
            now,
            hostname: read_trim(&self.proc.join("sys/kernel/hostname")).filter(|h| !h.is_empty()),
            uptime_s: self.uptime_s(),
            load: self.load(),
            cpus: self.cpus(),
            mem: self.mem(),
            zones: self.zones(),
            wan,
            apd: read_doc(&self.apd, now),
            routerd: read_doc(&self.routerd, now),
            wgd: read_doc(&self.wgd, now),
            alertd: read_doc(&self.alertd, now),
            wand,
        }
    }

    pub fn uptime_s(&self) -> Option<u64> {
        let t = read_trim(&self.proc.join("uptime"))?;
        let first: f64 = t.split_whitespace().next()?.parse().ok()?;
        (first.is_finite() && first >= 0.0).then_some(first as u64)
    }

    fn load(&self) -> Option<[f64; 3]> {
        let t = read_trim(&self.proc.join("loadavg"))?;
        let v: Vec<f64> = t.split_whitespace().take(3).filter_map(|x| x.parse().ok()).collect();
        (v.len() == 3).then(|| [v[0], v[1], v[2]])
    }

    fn stat(&self) -> Option<String> {
        std::fs::read_to_string(self.proc.join("stat")).ok()
    }

    fn cpus(&self) -> usize {
        self.stat()
            .map(|s| {
                s.lines()
                    .filter(|l| l.starts_with("cpu") && l.as_bytes().get(3).is_some_and(u8::is_ascii_digit))
                    .count()
            })
            .unwrap_or(0)
    }

    pub fn cpu_times(&self) -> Option<CpuTimes> {
        let s = self.stat()?;
        let line = s.lines().find(|l| l.starts_with("cpu "))?;
        let v: Vec<u64> = line.split_whitespace().skip(1).filter_map(|x| x.parse().ok()).collect();
        if v.len() < 4 {
            return None;
        }
        // user nice system idle iowait irq softirq steal (guest time is already in user)
        let total: u64 = v.iter().take(8).sum();
        let idle = v[3] + v.get(4).copied().unwrap_or(0);
        Some(CpuTimes { busy: total.saturating_sub(idle), total })
    }

    fn mem(&self) -> Option<Mem> {
        let t = std::fs::read_to_string(self.proc.join("meminfo")).ok()?;
        let get = |k: &str| {
            t.lines()
                .find(|l| l.starts_with(k) && l[k.len()..].starts_with(':'))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse::<u64>().ok())
        };
        Some(Mem { total_kb: get("MemTotal")?, available_kb: get("MemAvailable")? })
    }

    /// Resident memory of this process (for /bot), from /proc/self/status.
    pub fn self_rss_kb(&self) -> Option<u64> {
        let t = std::fs::read_to_string(self.proc.join("self/status")).ok()?;
        t.lines().find(|l| l.starts_with("VmRSS:"))?.split_whitespace().nth(1)?.parse().ok()
    }

    pub fn zones(&self) -> Vec<Zone> {
        let dir = self.sys.join("class/thermal");
        let mut out: Vec<Zone> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                let index: u32 = name.strip_prefix("thermal_zone")?.parse().ok()?;
                let p = e.path();
                let milli: i64 = read_trim(&p.join("temp"))?.parse().ok()?;
                let temp_c = milli as f64 / 1000.0;
                if !(-50.0..=200.0).contains(&temp_c) {
                    return None;
                }
                let zone_type = read_trim(&p.join("type")).unwrap_or_else(|| name.clone());
                Some(Zone { index, name: crate::report::clean(&zone_type, 40), temp_c })
            })
            .collect();
        out.sort_by_key(|z| z.index);
        out
    }

    pub fn iface(&self, name: &str) -> Option<Iface> {
        let d = self.sys.join("class/net").join(name);
        if !d.exists() {
            return None;
        }
        Some(Iface {
            name: name.to_string(),
            operstate: read_trim(&d.join("operstate")),
            carrier: read_trim(&d.join("carrier")).map(|c| c == "1"),
            rx_bytes: read_u64(&d.join("statistics/rx_bytes")),
            tx_bytes: read_u64(&d.join("statistics/tx_bytes")),
            speed_mbps: read_trim(&d.join("speed")).and_then(|s| s.parse::<i64>().ok()).filter(|s| *s > 0).map(|s| s as u32),
        })
    }

    pub fn iface_names(&self) -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(self.sys.join("class/net"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        v.sort();
        v
    }

    /// /proc/net/route: `Iface Destination Gateway Flags RefCnt Use Metric Mask ...`, addresses as
    /// the kernel's in-memory (network order) u32 printed in hex on this host.
    pub fn routes(&self) -> Vec<Route> {
        let Some(t) = std::fs::read_to_string(self.proc.join("net/route")).ok() else {
            return Vec::new();
        };
        let ip = |h: &str| u32::from_str_radix(h, 16).ok().map(|x| Ipv4Addr::from(x.to_ne_bytes()));
        t.lines()
            .skip(1)
            .filter_map(|l| {
                let f: Vec<&str> = l.split_whitespace().collect();
                if f.len() < 8 {
                    return None;
                }
                Some(Route {
                    iface: f[0].to_string(),
                    dest: ip(f[1])?,
                    gateway: ip(f[2])?,
                    flags: u32::from_str_radix(f[3], 16).ok()?,
                    metric: f[6].parse().ok()?,
                    mask: ip(f[7])?,
                })
            })
            .collect()
    }

    /// The router's own IPv4 addresses: `/32 host LOCAL` entries of /proc/net/fib_trie, without
    /// loopback. (No netlink: the unit allows only AF_INET, AF_INET6 and AF_UNIX.)
    pub fn local_addrs(&self) -> Vec<Ipv4Addr> {
        let Some(t) = std::fs::read_to_string(self.proc.join("net/fib_trie")).ok() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        let mut last: Option<Ipv4Addr> = None;
        for l in t.lines() {
            let s = l.trim_start_matches([' ', '|', '+', '-']).trim();
            if let Ok(a) = s.parse::<Ipv4Addr>() {
                last = Some(a);
            } else if s.starts_with("/32 host LOCAL") {
                if let Some(a) = last {
                    if !a.is_loopback() && !out.contains(&a) {
                        out.push(a);
                    }
                }
            }
        }
        out
    }

    /// `10.55.0.2/24` for an interface: a local address inside one of its on-link routes.
    pub fn iface_address(&self, iface: &str, routes: &[Route], locals: &[Ipv4Addr]) -> Option<String> {
        let mut nets: Vec<&Route> = routes.iter().filter(|r| r.iface == iface && !r.mask.is_unspecified()).collect();
        nets.sort_by_key(|r| std::cmp::Reverse(u32::from(r.mask)));
        for r in nets {
            let m = u32::from(r.mask);
            if let Some(a) = locals.iter().find(|a| u32::from(**a) & m == u32::from(r.dest) & m) {
                return Some(format!("{a}/{}", m.count_ones()));
            }
        }
        None
    }

    fn wan(&self, wand: &Doc<WandState>, routes: &[Route]) -> Wan {
        if let Some(w) = wand.fresh() {
            let active = w.wans.iter().find(|x| x.active || Some(&x.name) == w.active.as_ref());
            let pick = active.or_else(|| w.wans.iter().find(|x| x.interface.is_some()));
            if let Some(p) = pick {
                let link = p.interface.as_deref().and_then(|i| self.iface(i));
                return Wan {
                    iface: p.interface.clone(),
                    up: w.active.is_some() && active.is_some(),
                    link,
                    address: p.address.clone(),
                    gateway: p.gateway.clone(),
                    source: WanSource::Wand,
                };
            }
        }
        let wanlike = |i: &str| self.wan_patterns.iter().any(|p| iface_matches(p, i));
        let mut defaults: Vec<&Route> = routes.iter().filter(|r| r.is_default()).collect();
        defaults.sort_by_key(|r| (!wanlike(&r.iface), r.metric));
        if let Some(d) = defaults.first() {
            let link = self.iface(&d.iface);
            let locals = self.local_addrs();
            return Wan {
                iface: Some(d.iface.clone()),
                up: link.as_ref().is_some_and(Iface::link_up),
                address: self.iface_address(&d.iface, routes, &locals),
                gateway: (!d.gateway.is_unspecified()).then(|| d.gateway.to_string()),
                link,
                source: WanSource::Kernel,
            };
        }
        // no default route: report the WAN-like interface (link up first), down
        let mut cands: Vec<Iface> = self.iface_names().iter().filter(|n| wanlike(n)).filter_map(|n| self.iface(n)).collect();
        cands.sort_by_key(|i| !i.link_up());
        match cands.into_iter().next() {
            Some(i) => {
                let locals = self.local_addrs();
                Wan {
                    iface: Some(i.name.clone()),
                    up: false,
                    address: self.iface_address(&i.name, routes, &locals),
                    gateway: None,
                    link: Some(i),
                    source: WanSource::Kernel,
                }
            }
            None => Wan { iface: None, up: false, link: None, address: None, gateway: None, source: WanSource::None },
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The fixture tree in testdata/board: proc/, sys/ and run/ (apd, routerd, wgd, alertd; no
    /// wand, as on the board today).
    pub fn fixture_root() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/board")
    }

    /// The fixtures' status files say updated 1797224700.
    pub const FIXTURE_NOW: u64 = 1_797_224_703;

    pub fn fixture_sources(root: &Path) -> Sources {
        Sources {
            proc: root.join("proc"),
            sys: root.join("sys"),
            apd: root.join("run/apd/status.json"),
            routerd: root.join("run/routerd/status.json"),
            wand: root.join("run/wand/state.json"),
            wgd: root.join("run/wgd/status.json"),
            alertd: root.join("run/alertd/status.json"),
            wan_patterns: vec!["usb0".into(), "enx*".into()],
        }
    }

    pub fn fixture() -> Snapshot {
        fixture_sources(&fixture_root()).snapshot(FIXTURE_NOW)
    }

    /// A writable copy of the fixture tree.
    pub fn fixture_copy(name: &str) -> PathBuf {
        fn copy(from: &Path, to: &Path) {
            std::fs::create_dir_all(to).unwrap();
            for e in std::fs::read_dir(from).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    copy(&p, &to.join(e.file_name()));
                } else {
                    std::fs::copy(&p, to.join(e.file_name())).unwrap();
                }
            }
        }
        let d = crate::secret::tests::tmpdir(name);
        copy(&fixture_root(), &d);
        d
    }

    #[test]
    fn proc_and_sys() {
        let s = fixture();
        assert_eq!(s.hostname.as_deref(), Some("OSSC"));
        assert_eq!(s.uptime_s, Some(273_642));
        assert_eq!(s.load, Some([0.42, 0.37, 0.30]));
        assert_eq!(s.cpus, 4);
        assert_eq!(s.mem, Some(Mem { total_kb: 1_859_572, available_kb: 1_395_604 }));
        let names: Vec<&str> = s.zones.iter().map(|z| z.name.as_str()).collect();
        assert_eq!(names, ["cpuss0-thermal", "cpuss1-thermal", "gpu-thermal", "pm4125-tz"], "sorted by index; bad zone skipped");
        assert_eq!(s.hottest().unwrap().name, "cpuss1-thermal");
        assert_eq!(s.hottest().unwrap().temp_c, 44.1);
        let src = fixture_sources(&fixture_root());
        let t = src.cpu_times().unwrap();
        assert_eq!(t.total, 55_400, "user nice system idle iowait irq softirq steal");
        assert_eq!(t.busy, t.total - 50_300);
        assert_eq!(cpu_percent(CpuTimes { busy: 0, total: 0 }, CpuTimes { busy: 25, total: 100 }), Some(25.0));
        assert_eq!(cpu_percent(CpuTimes { busy: 5, total: 100 }, CpuTimes { busy: 5, total: 100 }), None);
        assert_eq!(src.self_rss_kb(), Some(5120));
    }

    #[test]
    fn routes_and_addresses() {
        let src = fixture_sources(&fixture_root());
        let routes = src.routes();
        let d = routes.iter().find(|r| r.is_default()).unwrap();
        assert_eq!(d.iface, "usb0");
        assert_eq!(d.gateway, Ipv4Addr::new(10, 55, 0, 1));
        let locals = src.local_addrs();
        assert_eq!(locals, [Ipv4Addr::new(10, 42, 0, 1), Ipv4Addr::new(10, 43, 0, 1), Ipv4Addr::new(10, 55, 0, 2)]);
        assert_eq!(src.iface_address("usb0", &routes, &locals).as_deref(), Some("10.55.0.2/24"));
        assert_eq!(src.iface_address("wlan0", &routes, &locals).as_deref(), Some("10.42.0.1/24"));
        assert_eq!(src.iface_address("wg0", &routes, &locals), None);
    }

    #[test]
    fn wan_from_kernel_routes() {
        let s = fixture();
        assert_eq!(s.wand, Doc::Absent);
        let w = &s.wan;
        assert_eq!(w.source, WanSource::Kernel);
        assert_eq!(w.iface.as_deref(), Some("usb0"));
        assert!(w.up);
        assert_eq!(w.address.as_deref(), Some("10.55.0.2/24"));
        assert_eq!(w.gateway.as_deref(), Some("10.55.0.1"));
        assert_eq!(w.link.as_ref().unwrap().rx_bytes, Some(1_234_567_890));
    }

    /// Real captures from the board (2026-12-14 ~08:10 UTC, WAN = the server's USB link): the
    /// files in testdata/board-real-20261214/ placed into a /proc tree, read by the same readers.
    /// Only /sys is synthetic (usb0 up with carrier; not captured).
    #[test]
    fn real_board_captures() {
        let real = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("testdata/board-real-20261214");
        let root = crate::secret::tests::tmpdir("real-board");
        std::fs::create_dir_all(root.join("proc/net")).unwrap();
        for (from, to) in [("route", "net/route"), ("fib_trie", "net/fib_trie"), ("loadavg", "loadavg"), ("uptime", "uptime"), ("meminfo", "meminfo")] {
            std::fs::copy(real.join(from), root.join("proc").join(to)).unwrap();
        }
        let usb0 = root.join("sys/class/net/usb0");
        std::fs::create_dir_all(&usb0).unwrap();
        std::fs::write(usb0.join("operstate"), "up\n").unwrap();
        std::fs::write(usb0.join("carrier"), "1\n").unwrap();
        let src = fixture_sources(&root);

        let routes = src.routes();
        assert_eq!(routes.len(), 4, "the header and the kernel's trailing padding are skipped");
        let d: Vec<&Route> = routes.iter().filter(|r| r.is_default()).collect();
        assert_eq!(d.len(), 1);
        assert_eq!((d[0].iface.as_str(), d[0].gateway, d[0].metric), ("usb0", Ipv4Addr::new(10, 55, 0, 1), 50));
        let locals = src.local_addrs();
        assert_eq!(locals, [Ipv4Addr::new(10, 42, 0, 1), Ipv4Addr::new(10, 43, 0, 1), Ipv4Addr::new(10, 55, 0, 2)], "no loopback, no duplicates");
        assert_eq!(src.iface_address("wlan0", &routes, &locals).as_deref(), Some("10.42.0.1/24"));
        assert_eq!(src.iface_address("wlan0g", &routes, &locals).as_deref(), Some("10.43.0.1/24"));
        assert_eq!(src.iface_address("usb0", &routes, &locals).as_deref(), Some("10.55.0.2/24"));

        let s = src.snapshot(FIXTURE_NOW);
        assert_eq!(s.wan.source, WanSource::Kernel, "no wand on the board yet");
        assert_eq!(s.wan.iface.as_deref(), Some("usb0"));
        assert_eq!(s.wan.address.as_deref(), Some("10.55.0.2/24"));
        assert_eq!(s.wan.gateway.as_deref(), Some("10.55.0.1"));
        assert!(s.wan.up);
        assert_eq!(s.uptime_s, Some(504));
        assert_eq!(s.load, Some([0.12, 0.14, 0.09]));
        assert_eq!(s.mem, Some(Mem { total_kb: 3_755_708, available_kb: 3_463_740 }));
        let st = crate::views::status(&s, &crate::views::Probe::Reachable { ms: 5 }, None);
        let wan = st.fields.iter().find(|f| f.name == "WAN").unwrap().value.plain_text(0);
        assert_eq!(wan, "up · usb0 · 10.55.0.2/24 via 10.55.0.1");
        let mem = st.fields.iter().find(|f| f.name == "Memory").unwrap().value.plain_text(0);
        assert_eq!(mem, "285.1 MiB of 3.6 GiB used (8%)");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn wan_down_without_default_route_and_with_wand() {
        let root = fixture_copy("wan");
        let src = fixture_sources(&root);
        // carrier lost, NetworkManager removed the default route
        std::fs::write(root.join("sys/class/net/usb0/carrier"), "0\n").unwrap();
        std::fs::write(root.join("sys/class/net/usb0/operstate"), "down\n").unwrap();
        let route = std::fs::read_to_string(root.join("proc/net/route")).unwrap();
        let kept: Vec<&str> = route.lines().filter(|l| !l.contains("\t00000000\t0100370A")).collect();
        std::fs::write(root.join("proc/net/route"), kept.join("\n") + "\n").unwrap();
        let w = src.snapshot(FIXTURE_NOW).wan;
        assert_eq!(w.iface.as_deref(), Some("usb0"));
        assert!(!w.up);
        assert_eq!(w.gateway, None);

        // wand running: its view wins
        std::fs::create_dir_all(root.join("run/wand")).unwrap();
        std::fs::write(
            root.join("run/wand/state.json"),
            r#"{"pid":7,"uptime_s":99,"active":"usb","pending":false,"future":1,
               "wans":[{"name":"usb","interface":"usb0","method":"dhcp","state":"bound","address":"10.55.0.9/24",
                        "gateway":"10.55.0.1","dns":[],"healthy":true,"probe_failures":0,"active":true}],
               "time":{"enabled":false,"synced":false,"stepped":false}}"#,
        )
        .unwrap();
        let s = src.snapshot(crate::timefmt::unix_now());
        assert_eq!(s.wan.source, WanSource::Wand);
        assert!(s.wan.up);
        assert_eq!(s.wan.address.as_deref(), Some("10.55.0.9/24"));
        // stale wand file (mtime long ago): ignored, back to the kernel's view
        let f = std::fs::File::options().write(true).open(root.join("run/wand/state.json")).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(FIXTURE_NOW - 3600)).unwrap();
        let s = src.snapshot(FIXTURE_NOW);
        assert_eq!(s.wan.source, WanSource::Kernel);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn status_files_tolerant() {
        let s = fixture();
        let apd = s.apd.fresh().unwrap();
        assert_eq!(apd.aps.len(), 2);
        assert_eq!(s.ap("lan").unwrap().ssid.as_deref(), Some("ardn5"));
        assert_eq!(s.ap("guest").unwrap().clients.len(), 1);
        let r = s.routerd.fresh().unwrap();
        assert_eq!(r.lease("AA:BB:CC:00:00:01").unwrap().hostname.as_deref(), Some("ravi-iphone"));
        assert_eq!(r.dns.as_ref().unwrap().blocked, 1234);
        assert_eq!(s.alertd.fresh().unwrap().hot(), Some(false));
        assert_eq!(s.wgd.fresh().unwrap().peers.len(), 2);

        let root = fixture_copy("tolerant");
        let src = fixture_sources(&root);
        std::fs::write(root.join("run/apd/status.json"), "{not json").unwrap();
        std::fs::write(root.join("run/routerd/status.json"), r#"{"updated":1797224700,"extra":{"x":1}}"#).unwrap();
        std::fs::remove_file(root.join("run/wgd/status.json")).unwrap();
        let s = src.snapshot(FIXTURE_NOW);
        assert!(matches!(s.apd, Doc::Unreadable(_)));
        let r = s.routerd.fresh().unwrap();
        assert!(r.leases.is_empty() && r.dns.is_none(), "missing fields default");
        assert_eq!(s.wgd, Doc::Absent);
        // stale: older than a minute
        let s = src.snapshot(FIXTURE_NOW + 3600);
        assert!(s.alertd.fresh().is_none() && s.alertd.get().is_some());
        assert_eq!(s.alertd.stale_age(), Some(3603));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
