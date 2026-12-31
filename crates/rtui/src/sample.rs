//! The numbers behind the TUI: one `tick` reads the status files and the uplink's byte counters and
//! turns them into rates, the same way `crates/rdash/src/sample.rs` does for the web dashboard.
//!
//! Everything is in memory. Time is monotonic (the board has no RTC and its clock jumps early in boot);
//! a counter that went down (interface recreated, device reconnected) counts as 0 and becomes the new
//! baseline, so a reset is never shown as a spike.

use crate::status::{self, Alertd, Apd, Counters, Dns, Kept, Look, Paths, Router, Routerd, Sqmd, Station, Wand, Wgd};
use std::collections::{BTreeMap, VecDeque};

/// How long the uplink's samples are kept for the live graph; after that only the minutes remain.
pub const RECENT_S: f64 = 600.0;
const DAY_MIN: u64 = 1440;
const MIN_WINDOW_S: f64 = 2.0;
/// A device that left keeps its number this long, so it is the same "Device 3" when it comes back.
const KEEP_GONE_S: f64 = 3600.0;
const MAX_DEVICES: usize = 64;
const VPN_SESSION_S: u64 = 180;

/// Mean rates over the `dt` seconds up to `t` (seconds on the sampler's monotonic clock); `None`
/// while there is no uplink to measure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Point {
    pub t: f64,
    pub dt: f64,
    pub down: Option<u64>,
    pub up: Option<u64>,
}

/// Bytes of one minute, and the part of it that was measured.
#[derive(Debug, Clone, Copy)]
struct Minute {
    minute: u64,
    from: f64,
    to: f64,
    secs: f64,
    down: f64,
    up: f64,
}

#[derive(Debug, Clone, Copy)]
struct Base {
    file: f64,
    mono: f64,
    rx: u64,
    tx: u64,
    connected_s: u64,
}

#[derive(Debug, Default)]
struct Device {
    n: u32,
    seen_mono: f64,
    base: Option<Base>,
    down: Option<f64>,
    up: Option<f64>,
}

pub struct Sampler {
    /// The router, when this runs on it.
    router: Option<Router>,
    apd: Kept<Apd>,
    routerd: Kept<Routerd>,
    wand: Kept<Wand>,
    wgd: Kept<Wgd>,
    alertd: Kept<Alertd>,
    sqmd: Kept<Sqmd>,
    mono: f64,
    wall: f64,
    ticked: Option<f64>,
    uplink: Option<(String, Counters, f64)>,
    now: (Option<u64>, Option<u64>),
    recent: VecDeque<Point>,
    minutes: VecDeque<Minute>,
    cpu_prev: Option<(u64, u64)>,
    cpu: Option<f64>,
    memory: Option<(f64, f64)>,
    temp: Option<f64>,
    uptime: Option<u64>,
    dns_base: Option<(f64, Dns)>,
    dns_qps: Option<f64>,
    devices: BTreeMap<String, Device>,
}

impl Sampler {
    /// Reads this computer's files.
    pub fn new(paths: Paths) -> Sampler {
        Sampler { router: Some(Router::new(paths)), ..Sampler::remote() }
    }

    /// Reads nothing: somebody else looks (`take`).
    pub fn remote() -> Sampler {
        Sampler {
            router: None,
            apd: Kept::default(),
            routerd: Kept::default(),
            wand: Kept::default(),
            wgd: Kept::default(),
            alertd: Kept::default(),
            sqmd: Kept::default(),
            mono: 0.0,
            wall: 0.0,
            ticked: None,
            uplink: None,
            now: (None, None),
            recent: VecDeque::new(),
            minutes: VecDeque::new(),
            cpu_prev: None,
            cpu: None,
            memory: None,
            temp: None,
            uptime: None,
            dns_base: None,
            dns_qps: None,
            devices: BTreeMap::new(),
        }
    }

    /// One look at this computer's files. `mono`: seconds on a monotonic clock; `wall`: unix time (to judge a file seen
    /// for the first time, and to put times of day under the graphs). Any interval between ticks will do.
    pub fn tick(&mut self, mono: f64, wall: f64) {
        if let Some(look) = self.router.as_mut().map(|r| r.look(mono, wall)) {
            self.take(look);
        }
    }

    /// Counts one look.
    pub fn take(&mut self, look: Look) {
        let mono = look.mono;
        (self.mono, self.wall) = (mono, look.wall);
        self.apd.take(look.apd, mono);
        self.routerd.take(look.routerd, mono);
        self.wand.take(look.wand, mono);
        self.wgd.take(look.wgd, mono);
        self.alertd.take(look.alertd, mono);
        self.sqmd.take(look.sqmd, mono);

        self.tick_uplink(look.uplink);
        self.cpu = match (look.cpu, self.cpu_prev) {
            (Some((t, i)), Some((pt, pi))) if t > pt && i >= pi => Some(100.0 * (1.0 - ((i - pi) as f64 / (t - pt) as f64).min(1.0))),
            _ => None,
        };
        self.cpu_prev = look.cpu;
        self.memory = look.memory;
        self.temp = look.temp;
        self.uptime = look.uptime;
        self.tick_dns();
        self.tick_devices();
        self.ticked = Some(mono);
    }

    /// Whoever looks has begun anew: nothing of the next look is counted from the last one. What was measured stays.
    pub fn anew(&mut self) {
        let old = std::mem::replace(self, Sampler::remote());
        *self = Sampler { router: old.router, mono: old.mono, wall: old.wall, ticked: old.ticked, recent: old.recent, minutes: old.minutes, ..Sampler::remote() };
    }

    fn tick_uplink(&mut self, uplink: Option<(String, Counters)>) {
        let cur = uplink.map(|(n, c)| (n, c, self.mono));
        self.now = (None, None);
        if let (Some((n, c, at)), Some((pn, pc, pat))) = (&cur, &self.uplink) {
            let dt = at - pat;
            if n == pn && dt > 0.0 {
                let reset = c.ifindex != pc.ifindex || c.rx < pc.rx || c.tx < pc.tx;
                let bytes = |new: u64, old: u64| if reset { 0 } else { new - old };
                let (d, u) = (bytes(c.rx, pc.rx) as f64, bytes(c.tx, pc.tx) as f64);
                self.now = (Some((d * 8.0 / dt).round() as u64), Some((u * 8.0 / dt).round() as u64));
                self.add_minute(d, u, dt);
            }
        }
        self.uplink = cur;
        let mono = self.mono;
        if let Some(dt) = self.ticked.map(|t| mono - t).filter(|dt| *dt > 0.0) {
            self.recent.push_back(Point { t: mono, dt, down: self.now.0, up: self.now.1 });
        }
        while self.recent.front().is_some_and(|p| p.t < mono - RECENT_S) {
            self.recent.pop_front();
        }
    }

    fn add_minute(&mut self, down: f64, up: f64, dt: f64) {
        let minute = (self.mono / 60.0) as u64;
        match self.minutes.back_mut().filter(|m| m.minute == minute) {
            Some(m) => {
                m.to = self.mono;
                m.secs += dt;
                m.down += down;
                m.up += up;
            }
            None => self.minutes.push_back(Minute { minute, from: self.mono - dt, to: self.mono, secs: dt, down, up }),
        }
        while self.minutes.front().is_some_and(|m| m.minute + DAY_MIN <= minute) {
            self.minutes.pop_front();
        }
    }

    fn tick_dns(&mut self) {
        let Some(d) = self.routerd.get(self.mono).map(|r| r.dns) else {
            (self.dns_base, self.dns_qps) = (None, None);
            return;
        };
        if !self.routerd.fresh {
            return;
        }
        match self.dns_base {
            Some((at, _)) if self.mono - at < MIN_WINDOW_S => return,
            Some((at, p)) => {
                let dt = self.mono - at;
                let reset = d.hits < p.hits || d.misses < p.misses || d.blocked < p.blocked;
                let rate = |new: u64, old: u64| if reset { 0.0 } else { (new - old) as f64 / dt };
                self.dns_qps = Some(rate(d.hits, p.hits) + rate(d.misses, p.misses) + rate(d.blocked, p.blocked));
            }
            None => {}
        }
        self.dns_base = Some((self.mono, d));
    }

    fn tick_devices(&mut self) {
        let mono = self.mono;
        if self.apd.fresh {
            let file = self.apd.mtime();
            for s in self.apd.get(mono).into_iter().flat_map(|a| &a.aps).flat_map(|a| &a.clients) {
                let key = s.mac.to_ascii_lowercase();
                if !self.devices.contains_key(&key) {
                    if self.devices.len() >= MAX_DEVICES {
                        let Some(old) = self.devices.iter().filter(|(_, d)| d.seen_mono < mono).min_by(|a, b| a.1.seen_mono.total_cmp(&b.1.seen_mono)).map(|(k, _)| k.clone()) else { continue };
                        self.devices.remove(&old);
                    }
                    let n = (1..).find(|n| self.devices.values().all(|d| d.n != *n)).unwrap_or(0);
                    self.devices.insert(key.clone(), Device { n, ..Device::default() });
                }
                if let Some(d) = self.devices.get_mut(&key) {
                    d.seen_mono = mono;
                    d.update(s, file, mono);
                }
            }
        }
        self.devices.retain(|_, d| mono - d.seen_mono <= KEEP_GONE_S);
    }

    // -------------------------------------------------------------- what the screen gets

    pub fn view(&self) -> View {
        let mono = self.mono;
        let wand = self.wand.get(mono);
        let active = wand.and_then(|w| w.active());
        let state = match (wand, active) {
            (None, _) => NetState::Unknown,
            (_, None) => NetState::NoUplink,
            (_, Some(w)) if w.state == "bound" && w.healthy => NetState::Online,
            (_, Some(w)) if w.state == "bound" && w.late_rtt_ms.is_some() => NetState::Slow,
            _ => NetState::Offline,
        };
        let apd = self.apd.get(mono);
        let routerd = self.routerd.get(mono);
        let alertd = self.alertd.get(mono);
        let temp = Temp {
            c: alertd.and_then(|a| a.temperature_c).or(self.temp),
            limit_c: alertd.and_then(|a| a.threshold_c),
            hot: alertd.and_then(|a| a.state.as_deref()).is_some_and(|s| s.trim().eq_ignore_ascii_case("hot")),
        };
        let vpn = self.wgd.get(mono).map(|w| Vpn {
            peers: w.peers.len(),
            online: w.peers.iter().filter(|p| p.last_handshake_s.is_some_and(|s| s < VPN_SESSION_S)).count(),
            client: w.client.as_ref().filter(|c| c.enabled).map(|c| match c.state.as_str() {
                "up" => "up",
                "connecting" => "connecting",
                _ => "down",
            }),
            blocking: w.client.as_ref().is_some_and(|c| c.enabled && c.kill_switch_active),
        });
        let mut view = View {
            mono,
            wall: self.wall,
            uptime_s: self.uptime,
            net: Internet {
                state,
                ping_ms: active.and_then(|w| if w.healthy { w.probe_rtt_ms } else { w.late_rtt_ms.filter(|_| state == NetState::Slow) }),
                via: active.and_then(|w| w.interface.as_deref()).map(|i| if i == "usb0" { "USB cable" } else { "USB Ethernet" }),
            },
            down: self.now.0,
            up: self.now.1,
            day: self.totals(),
            live: self.recent.iter().copied().collect(),
            minutes: self.minutes.iter().filter(|m| m.secs > 0.0).map(Minute::point).collect(),
            wifi: apd.map(|a| {
                a.aps
                    .iter()
                    .map(|a| Wifi { net: net_label(&a.role), ssid: status::clean(&a.ssid), band: status::clean(&a.band), channel: a.channel, width: a.width, devices: a.clients.len() })
                    .collect()
            }),
            devices: apd.map(|a| self.device_rows(a)),
            dns: routerd.map(|r| DnsRow {
                qps: self.dns_qps,
                queries: r.dns.hits + r.dns.misses + r.dns.blocked,
                blocked: r.dns.blocked,
                blocking: r.dns.adblock,
                listed: r.dns.blocklist_domains,
                berserk_until: r.dns.strict.map(|s| s.until),
            }),
            temp,
            cpu: self.cpu,
            mem_used_mb: self.memory.map(|(t, a)| (t - a).max(0.0)),
            mem_total_mb: self.memory.map(|m| m.0),
            vpn,
            sqm: self.sqmd.get(mono).map(|s| {
                let now = |d: fn(&status::SqmdAuto) -> &Option<status::SqmdRate>, fixed: u64| s.auto.as_ref().and_then(|a| d(a).as_ref()).map_or(fixed, |r| r.kbit);
                Sqm { on: s.state == "active", auto: s.auto.is_some(), down_kbit: now(|a| &a.download, s.download_kbit), up_kbit: now(|a| &a.upload, s.upload_kbit) }
            }),
            alerts: Vec::new(),
        };
        view.alerts = alerts(&view);
        view
    }

    fn device_rows(&self, apd: &Apd) -> Vec<DeviceRow> {
        let mut v: Vec<DeviceRow> = apd
            .aps
            .iter()
            .flat_map(|a| a.clients.iter().map(move |s| (a, s)))
            .filter_map(|(a, s)| {
                let d = self.devices.get(&s.mac.to_ascii_lowercase())?;
                Some(DeviceRow {
                    n: d.n,
                    guest: net_label(&a.role) == "guest",
                    signal_dbm: s.signal_dbm,
                    down: d.down.map(|v| v.round() as u64),
                    up: d.up.map(|v| v.round() as u64),
                    down_bytes: s.tx_bytes,
                    up_bytes: s.rx_bytes,
                    link_mbps: s.tx_bitrate_mbps.or(s.rx_bitrate_mbps),
                    connected_s: s.connected_s,
                })
            })
            .collect();
        v.sort_by_key(|d| d.n);
        v
    }

    fn totals(&self) -> Totals {
        let s = |f: fn(&Minute) -> f64| self.minutes.iter().map(f).sum::<f64>().round() as u64;
        Totals { down_bytes: s(|m| m.down), up_bytes: s(|m| m.up), covered_s: s(|m| m.secs) }
    }
}

impl Minute {
    fn point(&self) -> Point {
        let bps = |bytes: f64| Some((bytes * 8.0 / self.secs).round() as u64);
        Point { t: self.to, dt: self.to - self.from, down: bps(self.down), up: bps(self.up) }
    }
}

impl Device {
    fn update(&mut self, s: &Station, file: f64, mono: f64) {
        let (Some(rx), Some(tx)) = (s.rx_bytes, s.tx_bytes) else {
            (self.base, self.down, self.up) = (None, None, None);
            return;
        };
        let new = Base { file, mono, rx, tx, connected_s: s.connected_s.unwrap_or(0) };
        if let Some(b) = self.base {
            let (df, dm) = (file - b.file, mono - b.mono);
            let dt = if (df - dm).abs() <= 2.0 { df } else { dm };
            if dt < MIN_WINDOW_S {
                return;
            }
            let reset = rx < b.rx || tx < b.tx || new.connected_s < b.connected_s;
            let rate = |new: u64, old: u64| Some(if reset { 0.0 } else { (new - old) as f64 * 8.0 / dt });
            (self.down, self.up) = (rate(tx, b.tx), rate(rx, b.rx));
        }
        self.base = Some(new);
    }
}

fn net_label(role: &str) -> &'static str {
    if role == "guest" { "guest" } else { "main" }
}

pub fn alerts(v: &View) -> Vec<Alert> {
    let mut out = Vec::new();
    let mut add = |level, text: String| out.push(Alert { level, text });
    if v.net.state == NetState::Unknown && v.wifi.is_none() && v.dns.is_none() {
        add(Level::Critical, "None of the router's services is reporting: is this the router, and is it in router mode?".into());
        return out;
    }
    match v.net.state {
        NetState::Offline => add(Level::Critical, "No internet: the uplink is connected, but the internet does not answer".into()),
        NetState::Slow => {
            let took = v.net.ping_ms.map(|ms| format!(": answers take {:.1} s", ms / 1000.0)).unwrap_or_default();
            add(Level::Warning, format!("The internet is slow{took}. The line is probably busy with a big upload or download"));
        }
        NetState::NoUplink => add(Level::Critical, "No internet: the router has no uplink".into()),
        NetState::Unknown => add(Level::Warning, "The uplink service is not reporting".into()),
        NetState::Online => {}
    }
    match &v.wifi {
        None => add(Level::Critical, "The Wi-Fi service is not reporting".into()),
        Some(w) if w.is_empty() => add(Level::Warning, "Wi-Fi is off".into()),
        _ => {}
    }
    if v.dns.is_none() {
        add(Level::Critical, "The DNS and address service is not reporting".into());
    }
    if v.temp.hot {
        let c = v.temp.c.map(|c| format!(": {c:.1} °C")).unwrap_or_default();
        add(Level::Warning, format!("The router is hot{c}"));
    }
    if let Some(vpn) = &v.vpn {
        if vpn.blocking {
            add(Level::Critical, "The VPN is down and its kill switch is blocking the internet".into());
        } else if vpn.client.is_some_and(|c| c != "up") {
            add(Level::Warning, "The VPN connection is not up".into());
        }
    }
    out
}

// ------------------------------------------------------------------ the view

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetState {
    Online,
    Slow,
    Offline,
    NoUplink,
    Unknown,
}

impl NetState {
    pub fn words(self) -> &'static str {
        match self {
            NetState::Online => "online",
            NetState::Slow => "internet is slow",
            NetState::Offline => "no internet",
            NetState::NoUplink => "no uplink",
            NetState::Unknown => "state unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Warning,
    Critical,
}

#[derive(Debug, Clone)]
pub struct View {
    /// When this was: seconds on the sampler's clock (the points' `t`), and unix time.
    pub mono: f64,
    pub wall: f64,
    pub uptime_s: Option<u64>,
    pub net: Internet,
    pub down: Option<u64>,
    pub up: Option<u64>,
    /// Since this program started, at most 24 hours.
    pub day: Totals,
    /// The uplink's rates of the last 10 minutes, oldest first.
    pub live: Vec<Point>,
    /// The same in means of a minute, up to 24 hours back.
    pub minutes: Vec<Point>,
    /// `None`: apd is not running.
    pub wifi: Option<Vec<Wifi>>,
    pub devices: Option<Vec<DeviceRow>>,
    pub dns: Option<DnsRow>,
    pub temp: Temp,
    pub cpu: Option<f64>,
    pub mem_used_mb: Option<f64>,
    pub mem_total_mb: Option<f64>,
    pub vpn: Option<Vpn>,
    pub sqm: Option<Sqm>,
    pub alerts: Vec<Alert>,
}

impl View {
    /// Nothing comes from the router any more: what is here is from before.
    pub fn lost(&mut self, why: &str) {
        (self.net.state, self.net.ping_ms, self.down, self.up) = (NetState::Unknown, None, None, None);
        self.alerts = vec![Alert { level: Level::Critical, text: format!("No connection, trying again: {why}") }];
    }

    pub fn mem_percent(&self) -> Option<f64> {
        match (self.mem_used_mb, self.mem_total_mb) {
            (Some(u), Some(t)) if t > 0.0 => Some(100.0 * u / t),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Internet {
    pub state: NetState,
    pub ping_ms: Option<f64>,
    pub via: Option<&'static str>,
}

#[derive(Debug, Clone)]
pub struct Totals {
    pub down_bytes: u64,
    pub up_bytes: u64,
    pub covered_s: u64,
}

#[derive(Debug, Clone)]
pub struct Wifi {
    pub net: &'static str,
    /// The network's public name, as every phone nearby sees it.
    pub ssid: String,
    pub band: String,
    pub channel: u32,
    pub width: u32,
    pub devices: usize,
}

#[derive(Debug, Clone)]
pub struct DeviceRow {
    pub n: u32,
    pub guest: bool,
    pub signal_dbm: Option<i32>,
    pub down: Option<u64>,
    pub up: Option<u64>,
    pub down_bytes: Option<u64>,
    pub up_bytes: Option<u64>,
    pub link_mbps: Option<f64>,
    pub connected_s: Option<u64>,
}

impl DeviceRow {
    pub fn used_bytes(&self) -> Option<u64> {
        match (self.down_bytes, self.up_bytes) {
            (Some(d), Some(u)) => Some(d + u),
            (a, b) => a.or(b),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DnsRow {
    pub qps: Option<f64>,
    pub queries: u64,
    pub blocked: u64,
    pub blocking: bool,
    pub listed: u64,
    pub berserk_until: Option<u64>,
}

impl DnsRow {
    pub fn blocked_percent(&self) -> f64 {
        if self.queries > 0 { 100.0 * self.blocked as f64 / self.queries as f64 } else { 0.0 }
    }
}

#[derive(Debug, Clone)]
pub struct Temp {
    pub c: Option<f64>,
    pub limit_c: Option<f64>,
    pub hot: bool,
}

impl Temp {
    /// How far to the alert.
    pub fn percent(&self) -> Option<f64> {
        self.c.map(|c| 100.0 * c / self.limit())
    }
    pub fn limit(&self) -> f64 {
        self.limit_c.filter(|l| *l > 0.0).unwrap_or(90.0)
    }
}

#[derive(Debug, Clone)]
pub struct Vpn {
    pub peers: usize,
    pub online: usize,
    pub client: Option<&'static str>,
    pub blocking: bool,
}

#[derive(Debug, Clone)]
pub struct Sqm {
    pub on: bool,
    /// the limits follow the line; `down_kbit` and `up_kbit` are the ones in place now
    pub auto: bool,
    pub down_kbit: u64,
    pub up_kbit: u64,
}

#[derive(Debug, Clone)]
pub struct Alert {
    pub level: Level,
    pub text: String,
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A router with everything on, `mono` seconds after the start.
    pub fn view(mono: f64) -> View {
        let device = |n, down, up, signal_dbm, guest| DeviceRow { n, guest, signal_dbm, down, up, down_bytes: Some(900_000_000), up_bytes: Some(20_000_000), link_mbps: Some(433.3), connected_s: Some(1200) };
        View {
            mono,
            wall: 1_798_700_000.0 + mono,
            uptime_s: Some(3700),
            net: Internet { state: NetState::Online, ping_ms: Some(3.0), via: Some("USB cable") },
            down: Some(12_340_000),
            up: Some(100_000),
            day: Totals { down_bytes: 3_210_000_000, up_bytes: 48_000, covered_s: 600 },
            live: (1..=60).map(|i| Point { t: mono - 60.0 + f64::from(i), dt: 1.0, down: Some(12_340_000), up: Some(100_000) }).collect(),
            minutes: (1..=30).map(|i| Point { t: mono - 1800.0 + 60.0 * f64::from(i), dt: 60.0, down: Some(8_000_000), up: Some(500_000) }).collect(),
            wifi: Some(vec![Wifi { net: "main", ssid: "OSSC".into(), band: "5".into(), channel: 36, width: 80, devices: 2 }, Wifi { net: "guest", ssid: "OSSC guest".into(), band: "5".into(), channel: 36, width: 80, devices: 1 }]),
            devices: Some(vec![device(1, Some(2_000_000), Some(50_000), Some(-50), false), device(2, None, None, None, false), device(3, Some(9_000_000), Some(1_000), Some(-80), true)]),
            dns: Some(DnsRow { qps: Some(5.0), queries: 1_000_000, blocked: 85_523, blocking: true, listed: 120_000, berserk_until: None }),
            temp: Temp { c: Some(42.5), limit_c: Some(90.0), hot: false },
            cpu: Some(12.0),
            mem_used_mb: Some(512.0),
            mem_total_mb: Some(1900.0),
            vpn: Some(Vpn { peers: 3, online: 1, client: None, blocking: false }),
            sqm: Some(Sqm { on: true, auto: false, down_kbit: 79_000, up_kbit: 216_000 }),
            alerts: vec![],
        }
    }

    fn tree() -> (PathBuf, Paths) {
        let d = std::env::temp_dir().join(format!("rtui-samp-{}-{}", std::process::id(), number()));
        std::fs::create_dir_all(d.join("apd")).unwrap();
        std::fs::create_dir_all(d.join("routerd")).unwrap();
        std::fs::create_dir_all(d.join("wand")).unwrap();
        std::fs::create_dir_all(d.join("sys/class/net/usb0/statistics")).unwrap();
        std::fs::create_dir_all(d.join("proc")).unwrap();
        let paths = Paths::under(&d, &d.join("proc"), &d.join("sys"));
        (d, paths)
    }

    /// A number no other test in this process gets.
    fn number() -> u32 {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    fn counters(d: &std::path::Path, ifindex: u64, rx: u64, tx: u64) {
        let s = d.join("sys/class/net/usb0");
        std::fs::write(s.join("ifindex"), ifindex.to_string()).unwrap();
        std::fs::write(s.join("statistics/rx_bytes"), rx.to_string()).unwrap();
        std::fs::write(s.join("statistics/tx_bytes"), tx.to_string()).unwrap();
    }

    #[test]
    fn uplink_rate_from_two_reads() {
        let (d, paths) = tree();
        std::fs::write(&paths.wand, r#"{"active":"server","wans":[{"name":"server","interface":"usb0","state":"bound","healthy":true,"active":true,"probe_rtt_ms":3.0}]}"#).unwrap();
        counters(&d, 2, 1_000, 500);
        let mut s = Sampler::new(paths);
        s.tick(10.0, 1_000_000.0);
        assert_eq!(s.view().down, None, "no rate on the first read");
        counters(&d, 2, 1_000 + 125_000, 500 + 12_500); // 1 s later: 1 Mbit down, 100 kbit up
        s.tick(11.0, 1_000_001.0);
        let v = s.view();
        assert_eq!(v.net.state, NetState::Online);
        assert_eq!(v.down, Some(1_000_000));
        assert_eq!(v.up, Some(100_000));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_counter_reset_is_zero_not_a_spike() {
        let (d, paths) = tree();
        std::fs::write(&paths.wand, r#"{"active":"server","wans":[{"name":"server","interface":"usb0","state":"bound","healthy":true,"active":true}]}"#).unwrap();
        counters(&d, 2, 9_000_000, 0);
        let mut s = Sampler::new(paths);
        s.tick(10.0, 1_000_000.0);
        counters(&d, 3, 100, 0); // interface recreated: ifindex changed, counter dropped
        s.tick(11.0, 1_000_001.0);
        assert_eq!(s.view().down, Some(0));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn devices_keep_their_number() {
        let (d, paths) = tree();
        let apd = |rx: u64| format!(r#"{{"aps":[{{"role":"lan","ssid":"OSSC","band":"5","channel":36,"width":80,"clients":[{{"mac":"aa:bb:cc:dd:ee:01","signal_dbm":-50,"connected_s":100,"rx_bytes":{rx},"tx_bytes":0}}]}}]}}"#);
        std::fs::write(&paths.apd, apd(0)).unwrap();
        let mut s = Sampler::new(paths.clone());
        s.tick(10.0, 1_000_000.0);
        let n = s.view().devices.unwrap()[0].n;
        std::fs::write(&paths.apd, apd(1000)).unwrap();
        s.tick(13.0, 1_000_003.0);
        let v = s.view();
        assert_eq!(v.devices.as_ref().unwrap().len(), 1);
        assert_eq!(v.devices.unwrap()[0].n, n, "same device keeps its number");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn no_uplink_and_offline_states() {
        let (d, paths) = tree();
        std::fs::write(&paths.wand, r#"{"wans":[]}"#).unwrap();
        let mut s = Sampler::new(paths.clone());
        s.tick(10.0, 1_000_000.0);
        assert_eq!(s.view().net.state, NetState::NoUplink);
        std::fs::write(&paths.wand, r#"{"active":"server","wans":[{"name":"server","interface":"usb0","state":"bound","healthy":false,"active":true}]}"#).unwrap();
        s.tick(11.0, 1_000_001.0);
        assert_eq!(s.view().net.state, NetState::Offline);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_automatic_speed_is_the_one_in_place_now() {
        let (d, paths) = tree();
        std::fs::create_dir_all(paths.sqmd.parent().unwrap()).unwrap();
        let mut now = 10.0;
        let mut sqm = |file: &str| {
            std::fs::write(&paths.sqmd, file).unwrap();
            // the way of --feed and --ssh: read there, sent as a line, counted here
            let line = serde_json::to_string(&Router::new(paths.clone()).look(now, 1_000_000.0 + now)).unwrap();
            let mut s = Sampler::new(paths.clone());
            s.take(serde_json::from_str(&line).unwrap());
            let mut direct = Sampler::new(paths.clone());
            direct.tick(now, 1_000_000.0 + now);
            now += 1.0;
            let [there, here] = [s, direct].map(|s| s.view().sqm.map(|q| (q.on, q.auto, q.down_kbit, q.up_kbit)));
            assert_eq!(there, here);
            here.unwrap()
        };
        assert_eq!(sqm(r#"{"state":"active","download_kbit":79000,"upload_kbit":216000}"#), (true, false, 79_000, 216_000), "a file from before it");
        assert_eq!(sqm(r#"{"state":"active","download_kbit":79000,"upload_kbit":0,"auto":{"state":"adjusting","download":{"kbit":183000},"upload":null}}"#), (true, true, 183_000, 0));
        assert_eq!(sqm(r#"{"state":"active","download_kbit":79000,"upload_kbit":5,"auto":null}"#), (true, false, 79_000, 5));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// 100 kB/s down for two minutes, read every `step` seconds.
    fn two_minutes(step: f64) -> View {
        let (d, paths) = tree();
        std::fs::write(&paths.wand, r#"{"active":"server","wans":[{"name":"server","interface":"usb0","state":"bound","healthy":true,"active":true}]}"#).unwrap();
        let mut s = Sampler::new(paths);
        for i in 0..=(120.0 / step) as u64 {
            let t = i as f64 * step;
            counters(&d, 2, (t * 100_000.0) as u64, 0);
            s.tick(t, 1_000_000.0 + t);
        }
        std::fs::remove_dir_all(&d).unwrap();
        s.view()
    }

    #[test]
    fn a_minute_is_a_minute_at_any_interval() {
        for step in [0.2, 1.0, 10.0] {
            let v = two_minutes(step);
            assert_eq!(v.minutes.len(), 3, "0:00, 1:00 and the read at 2:00, every {step} s");
            assert_eq!(v.day.covered_s, 120, "every {step} s");
            assert_eq!(v.day.down_bytes, 12_000_000, "every {step} s");
            assert!(v.minutes.iter().all(|p| p.down.is_some_and(|b| (799_000..=801_000).contains(&b))), "{:?}", v.minutes);
            let covered: f64 = v.live.iter().map(|p| p.dt).sum();
            assert!((covered - 120.0).abs() < 1e-6, "the live points cover the time, every {step} s");
        }
    }

    #[test]
    fn old_samples_leave_by_age() {
        let (d, paths) = tree();
        std::fs::write(&paths.wand, r#"{"wans":[]}"#).unwrap();
        let mut s = Sampler::new(paths);
        for i in 0..400 {
            s.tick(i as f64 * 5.0, 1_000_000.0);
        }
        let v = s.view();
        assert_eq!(v.live.len(), 121, "10 minutes of samples 5 s apart");
        assert!(v.live.iter().all(|p| p.down.is_none()), "no uplink is no number, not 0");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn not_the_router_is_one_alert_not_three() {
        let (d, paths) = tree();
        let mut s = Sampler::new(paths);
        s.tick(1.0, 1_000_000.0);
        assert_eq!(s.view().alerts.len(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
