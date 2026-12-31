//! The numbers behind the page: one `tick` a second reads the files and the uplink's counters and
//! turns them into rates. Everything is kept in memory only (no eMMC writes): 10 min of 1 s samples and
//! 24 h of 1 min sums.
//!
//! Time is monotonic everywhere, because the board has no RTC and its clock jumps early in each boot.
//! The page places the samples on the viewer's own clock. A counter that went down (interface recreated,
//! daemon restarted, device reconnected) counts as 0 and becomes the new baseline: a reset is never a spike.

use crate::config::Paths;
use crate::status::{self, Alertd, Apd, Counters, Dns, Routerd, Sqmd, Station, Wand, Watched, Wgd};
use serde::Serialize;
use std::collections::{BTreeMap, VecDeque};

pub const RECENT_S: usize = 600;
pub const DAY_MIN: u64 = 1440;
/// The daemons also write on state changes; compare counters over at least this long.
const MIN_WINDOW_S: f64 = 2.0;
/// A device that left keeps its number this long, so it is the same "Device 3" when it comes back.
const KEEP_GONE_S: f64 = 3600.0;
const MAX_DEVICES: usize = 64;
/// A WireGuard session lives 180 s after its last handshake.
const VPN_SESSION_S: u64 = 180;

/// (second, download bit/s, upload bit/s); null while there is no uplink to measure.
pub type Point = (u64, Option<u64>, Option<u64>);

#[derive(Debug, Clone, Copy)]
struct Minute {
    minute: u64,
    down: f64,
    up: f64,
    secs: f64,
}

/// A device's counters at one version of apd's file.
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

#[derive(Debug, Clone, Copy, Default, Serialize)]
pub struct DnsRates {
    qps: f64,
    blocked_ps: f64,
}

/// Bytes this process itself moved over the uplink, frame headers included: the page's own traffic
/// goes out the same cable it measures (about 250 MB a day), so it is taken off the counters.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Own {
    pub rx: u64,
    pub tx: u64,
}

pub struct Sampler {
    paths: Paths,
    apd: Watched<Apd>,
    routerd: Watched<Routerd>,
    wand: Watched<Wand>,
    wgd: Watched<Wgd>,
    alertd: Watched<Alertd>,
    sqmd: Watched<Sqmd>,
    mono: f64,
    t: u64,
    uplink: Option<(String, Counters, Own, f64)>,
    now: (Option<f64>, Option<f64>),
    recent: VecDeque<Point>,
    minutes: VecDeque<Minute>,
    cpu_prev: Option<(u64, u64)>,
    cpu: Option<f64>,
    memory: Option<(f64, f64)>,
    temp: Option<f64>,
    uptime: Option<u64>,
    dns_base: Option<(f64, Dns)>,
    dns: Option<DnsRates>,
    devices: BTreeMap<String, Device>,
}

impl Sampler {
    pub fn new(paths: Paths) -> Sampler {
        Sampler {
            apd: Watched::new(&paths.apd),
            routerd: Watched::new(&paths.routerd),
            wand: Watched::new(&paths.wand),
            wgd: Watched::new(&paths.wgd),
            alertd: Watched::new(&paths.alertd),
            sqmd: Watched::new(&paths.sqmd),
            paths,
            mono: 0.0,
            t: 0,
            uplink: None,
            now: (None, None),
            recent: VecDeque::with_capacity(RECENT_S + 1),
            minutes: VecDeque::new(),
            cpu_prev: None,
            cpu: None,
            memory: None,
            temp: None,
            uptime: None,
            dns_base: None,
            dns: None,
            devices: BTreeMap::new(),
        }
    }

    /// One sample. `mono`: seconds on a monotonic clock; `wall`: unix time, only used to judge a file
    /// seen for the first time; `own`: what this process has moved so far.
    pub fn tick(&mut self, mono: f64, wall: f64, own: Own) {
        self.mono = mono;
        self.t = (mono.round().max(0.0) as u64).max(self.t + 1);
        self.apd.poll(mono, wall);
        self.routerd.poll(mono, wall);
        self.wand.poll(mono, wall);
        self.wgd.poll(mono, wall);
        self.alertd.poll(mono, wall);
        self.sqmd.poll(mono, wall);

        self.tick_uplink(own);
        let cpu = status::cpu_times(&self.paths.proc_root);
        self.cpu = match (cpu, self.cpu_prev) {
            (Some((t, i)), Some((pt, pi))) if t > pt && i >= pi => Some(100.0 * (1.0 - ((i - pi) as f64 / (t - pt) as f64).min(1.0))),
            _ => None,
        };
        self.cpu_prev = cpu;
        self.memory = status::memory(&self.paths.proc_root);
        self.temp = status::hottest(&self.paths.sys_root);
        self.uptime = status::uptime(&self.paths.proc_root);
        self.tick_dns();
        self.tick_devices();
    }

    fn uplink_name(&self) -> Option<String> {
        let active = self.wand.get(self.mono).and_then(|w| w.active()).and_then(|w| w.interface.clone());
        Some(active.unwrap_or_else(|| "usb0".into())).filter(|n| status::is_wan(n))
    }

    fn tick_uplink(&mut self, own: Own) {
        let cur = self.uplink_name().and_then(|n| status::counters(&self.paths.sys_root, &n).map(|c| (n, c, own, self.mono)));
        self.now = (None, None);
        if let (Some((n, c, o, at)), Some((pn, pc, po, pat))) = (&cur, &self.uplink) {
            let dt = at - pat;
            if n == pn && dt > 0.0 {
                let reset = c.ifindex != pc.ifindex || c.rx < pc.rx || c.tx < pc.tx;
                // the page travels over the USB cable, also while the internet comes from another adapter
                let own = |v: u64| if n == "usb0" { v } else { 0 };
                let bytes = |new: u64, old: u64, page: u64| if reset { 0 } else { (new - old).saturating_sub(own(page)) };
                let (d, u) = (bytes(c.rx, pc.rx, o.rx - po.rx) as f64, bytes(c.tx, pc.tx, o.tx - po.tx) as f64);
                self.now = (Some(d * 8.0 / dt), Some(u * 8.0 / dt));
                self.add_minute(d, u, dt);
            }
        }
        self.uplink = cur;
        let bit = |v: Option<f64>| v.map(|v| v.round() as u64);
        self.recent.push_back((self.t, bit(self.now.0), bit(self.now.1)));
        while self.recent.len() > RECENT_S {
            self.recent.pop_front();
        }
    }

    fn add_minute(&mut self, down: f64, up: f64, secs: f64) {
        let minute = self.t / 60;
        match self.minutes.back_mut().filter(|m| m.minute == minute) {
            Some(m) => {
                m.down += down;
                m.up += up;
                m.secs += secs;
            }
            None => self.minutes.push_back(Minute { minute, down, up, secs }),
        }
        while self.minutes.front().is_some_and(|m| m.minute + DAY_MIN <= minute) {
            self.minutes.pop_front();
        }
    }

    fn tick_dns(&mut self) {
        let Some(d) = self.routerd.get(self.mono).map(|r| r.dns) else {
            (self.dns_base, self.dns) = (None, None);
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
                let (h, m, b) = (rate(d.hits, p.hits), rate(d.misses, p.misses), rate(d.blocked, p.blocked));
                self.dns = Some(DnsRates { qps: h + m + b, blocked_ps: b });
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

    // -------------------------------------------------------------- what the page gets

    pub fn live(&self, since: u64) -> Live<'_> {
        let mono = self.mono;
        let wand = self.wand.get(mono);
        let active = wand.and_then(|w| w.active());
        let state = match (wand, active) {
            (None, _) => "unknown",
            (_, None) => "no_uplink",
            (_, Some(w)) if w.state == "bound" && w.healthy => "online",
            (_, Some(w)) if w.state == "bound" && w.late_rtt_ms.is_some() => "slow",
            _ => "offline",
        };
        let apd = self.apd.get(mono);
        let routerd = self.routerd.get(mono);
        let alertd = self.alertd.get(mono);
        let limit_c = alertd.and_then(|a| a.threshold_c);
        let temp = Temp {
            c: alertd.and_then(|a| a.temperature_c).or(self.temp),
            limit_c,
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
        let mut live = Live {
            t: self.t,
            uptime_s: self.uptime,
            net: Internet {
                state,
                ping_ms: active.and_then(|w| if w.healthy { w.probe_rtt_ms } else { w.late_rtt_ms.filter(|_| state == "slow") }),
                via: active.and_then(|w| w.interface.as_deref()).map(|i| if i == "usb0" { "USB cable" } else { "USB Ethernet" }),
            },
            down: self.now.0.map(|v| v.round() as u64),
            up: self.now.1.map(|v| v.round() as u64),
            day: self.totals(),
            wifi: apd.map(|a| {
                a.aps
                    .iter()
                    .map(|a| Wifi { net: net_label(&a.role), ssid: &a.ssid, band: &a.band, channel: a.channel, width: a.width, devices: a.clients.len() })
                    .collect()
            }),
            devices: apd.map(|a| self.device_rows(a)),
            dns: routerd.map(|r| DnsOut {
                rates: self.dns,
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
            samples: self.recent.iter().filter(|p| p.0 > since).copied().collect(),
        };
        live.alerts = alerts(&live);
        live
    }

    fn device_rows(&self, apd: &Apd) -> Vec<DeviceOut> {
        let mut v: Vec<DeviceOut> = apd
            .aps
            .iter()
            .flat_map(|a| a.clients.iter().map(move |s| (a, s)))
            .filter_map(|(a, s)| {
                let d = self.devices.get(&s.mac.to_ascii_lowercase())?;
                Some(DeviceOut {
                    n: d.n,
                    net: net_label(&a.role),
                    signal_dbm: s.signal_dbm,
                    link_mbps: s.tx_bitrate_mbps.or(s.rx_bitrate_mbps),
                    down: d.down.map(|v| v.round() as u64),
                    up: d.up.map(|v| v.round() as u64),
                    down_bytes: s.tx_bytes,
                    up_bytes: s.rx_bytes,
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

    /// One mean per minute, by the second the minute began.
    pub fn day(&self) -> Day {
        let points = self
            .minutes
            .iter()
            .filter(|m| m.secs > 0.0)
            .map(|m| (m.minute * 60, Some((m.down * 8.0 / m.secs).round() as u64), Some((m.up * 8.0 / m.secs).round() as u64)))
            .collect();
        Day { t: self.t, step_s: 60, points }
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
            // the file's own times are exact, unless the clock was set in between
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

fn alerts(l: &Live) -> Vec<Alert> {
    let mut v = Vec::new();
    let mut add = |level, text: String| v.push(Alert { level, text });
    match l.net.state {
        "offline" => add("critical", "No internet: the uplink is connected, but the internet does not answer".into()),
        "slow" => {
            let took = l.net.ping_ms.map(|ms| format!(": answers take {:.1} s", ms / 1000.0)).unwrap_or_default();
            add("warning", format!("The internet is slow{took}. The line is probably busy with a big upload or download"));
        }
        "no_uplink" => add("critical", "No internet: the router has no uplink".into()),
        "unknown" => add("warning", "The uplink service is not reporting".into()),
        _ => {}
    }
    match &l.wifi {
        None => add("critical", "The Wi-Fi service is not reporting".into()),
        Some(w) if w.is_empty() => add("warning", "Wi-Fi is off".into()),
        _ => {}
    }
    if l.dns.is_none() {
        add("critical", "The DNS and address service is not reporting".into());
    }
    if l.temp.hot {
        let c = l.temp.c.map(|c| format!(": {c:.1} °C")).unwrap_or_default();
        let limit = l.temp.limit_c.map(|c| format!(" (alert above {c:.0} °C)")).unwrap_or_default();
        add("warning", format!("The router is hot{c}{limit}"));
    }
    if let Some(vpn) = &l.vpn {
        if vpn.blocking {
            add("critical", "The VPN is down and its kill switch is blocking the internet".into());
        } else if vpn.client.is_some_and(|c| c != "up") {
            add("warning", "The VPN connection is not up".into());
        }
    }
    v
}

#[derive(Debug, Serialize)]
pub struct Live<'a> {
    pub t: u64,
    pub uptime_s: Option<u64>,
    pub net: Internet,
    pub down: Option<u64>,
    pub up: Option<u64>,
    pub day: Totals,
    /// null: apd is not running
    pub wifi: Option<Vec<Wifi<'a>>>,
    pub devices: Option<Vec<DeviceOut>>,
    pub dns: Option<DnsOut>,
    pub temp: Temp,
    pub cpu: Option<f64>,
    pub mem_used_mb: Option<f64>,
    pub mem_total_mb: Option<f64>,
    pub vpn: Option<Vpn>,
    pub sqm: Option<Sqm>,
    pub alerts: Vec<Alert>,
    pub samples: Vec<Point>,
}

#[derive(Debug, Serialize)]
pub struct Internet {
    pub state: &'static str,
    pub ping_ms: Option<f64>,
    pub via: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct Totals {
    pub down_bytes: u64,
    pub up_bytes: u64,
    pub covered_s: u64,
}

#[derive(Debug, Serialize)]
pub struct Wifi<'a> {
    pub net: &'static str,
    /// The network's public name, as every phone nearby sees it.
    pub ssid: &'a str,
    pub band: &'a str,
    pub channel: u32,
    pub width: u32,
    pub devices: usize,
}

#[derive(Debug, Serialize)]
pub struct DeviceOut {
    pub n: u32,
    pub net: &'static str,
    pub signal_dbm: Option<i32>,
    pub link_mbps: Option<f64>,
    pub down: Option<u64>,
    pub up: Option<u64>,
    pub down_bytes: Option<u64>,
    pub up_bytes: Option<u64>,
    pub connected_s: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct DnsOut {
    pub rates: Option<DnsRates>,
    pub queries: u64,
    pub blocked: u64,
    pub blocking: bool,
    pub listed: u64,
    /// Berserk mode's end (unix time); null: off
    pub berserk_until: Option<u64>,
}

#[derive(Debug, Serialize)]
pub struct Temp {
    pub c: Option<f64>,
    pub limit_c: Option<f64>,
    pub hot: bool,
}

#[derive(Debug, Serialize)]
pub struct Vpn {
    pub peers: usize,
    pub online: usize,
    /// null: no VPN client switched on
    pub client: Option<&'static str>,
    pub blocking: bool,
}

#[derive(Debug, Serialize)]
pub struct Sqm {
    pub on: bool,
    /// the rates follow the line; `down_kbit` and `up_kbit` are the ones in place now
    pub auto: bool,
    pub down_kbit: u64,
    pub up_kbit: u64,
}

#[derive(Debug, Serialize)]
pub struct Alert {
    pub level: &'static str,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct Day {
    pub t: u64,
    pub step_s: u64,
    pub points: Vec<Point>,
}
