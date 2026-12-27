//! Traffic and system statistics, a small luci-app-statistics + nlbwmon: rates from counter
//! deltas, three retention tiers, 24 h totals per Wi-Fi client and VPN peer, and a versioned file
//! in the state directory. `Stats::tick` gets the sample and both clocks, so it is pure and every
//! rule here is unit-tested:
//!
//! - The first sight of a counter only sets its baseline. A counter that went down (interface
//!   recreated, daemon restarted, Wi-Fi client reconnected) counts as 0 for that interval and
//!   becomes the new baseline: a reset is never a spike. Baselines are never saved, so there is
//!   no rate across an rweb restart either.
//! - The daemons rewrite their status files every few seconds. Their counters are compared
//!   between two versions of the file, over the files' modification times, and the last rate is
//!   held in between, so sampling faster than they write gives no 0/2x sawtooth.
//! - Tiers: every sample for 10 min, 1 min means for 24 h, 1 h means for 30 d. The means are
//!   time-weighted, so a rate's mean is bytes over seconds. Buckets follow the wall clock; the
//!   board has no RTC, so while the clock is behind the newest stored data (before wand has set
//!   it) the tiers wait instead of overwriting history. Only after 6 h behind is that data
//!   considered to be from a wrong clock and dropped.

use crate::sample::{self, CpuTimes, IfCounters, Raw};
use crate::status::Lease;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::Path;

pub const FILE_VERSION: u32 = 1;
/// Saved this often (and at stop): flash wear, about 100 writes a day.
pub const SAVE_EVERY_S: u64 = 900;
pub const MAX_CLIENTS: usize = 64;
pub const MAX_PEERS: usize = 32;
/// Hostnames, MACs, keys and names are cut to this many characters.
const MAX_STR: usize = 64;
const MAX_FILE_BYTES: u64 = 4 << 20;
/// A status file not rewritten for this long is a stopped daemon: no rates from it.
const STALE_S: f64 = 30.0;
/// The daemons also write on state changes; compare counters over at least this long.
const MIN_WINDOW_S: f64 = 2.0;
const BEHIND_GIVE_UP_S: f64 = 6.0 * 3600.0;
/// Hourly buckets kept per client: the current hour and the 24 before it.
const HOURS_KEPT: usize = 25;
const FIXED_COLS: [&str; 7] = ["cpu", "mem_used", "mem_avail", "temp", "dns_q", "dns_hit", "dns_blocked"];
const MAX_COLS: usize = FIXED_COLS.len() + 2 * sample::MAX_IFACES;

// ------------------------------------------------------------------ ranges

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    Recent,
    Day,
    Month,
}

impl Range {
    pub const ALL: [Range; 3] = [Range::Recent, Range::Day, Range::Month];

    /// Anything but the three known values is the default (never echoed back).
    pub fn parse(q: Option<&str>) -> Range {
        match q {
            Some("24h") => Range::Day,
            Some("30d") => Range::Month,
            _ => Range::Recent,
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Range::Recent => "10m",
            Range::Day => "24h",
            Range::Month => "30d",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Range::Recent => "10 min",
            Range::Day => "24 h",
            Range::Month => "30 days",
        }
    }

    pub fn span(self) -> u64 {
        match self {
            Range::Recent => 600,
            Range::Day => 86_400,
            Range::Month => 30 * 86_400,
        }
    }

    fn idx(self) -> usize {
        match self {
            Range::Recent => 0,
            Range::Day => 1,
            Range::Month => 2,
        }
    }
}

// ------------------------------------------------------------------ tiers

/// The running mean of one bucket: per column [sum of value * seconds, seconds].
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Acc {
    bucket: u64,
    sums: BTreeMap<String, [f64; 2]>,
}

impl Acc {
    fn mean(&self, col: &str) -> Option<f32> {
        self.sums.get(col).filter(|s| s[1] > 0.0).map(|s| (s[0] / s[1]) as f32)
    }
}

/// One retention tier: rows (time + one value per column, NaN = no value), oldest first.
#[derive(Debug)]
struct Tier {
    step: u64,
    span: u64,
    cap: usize,
    /// false: a row per sample (10 min tier); true: a row per wall-clock bucket of `step` seconds
    bucketed: bool,
    times: VecDeque<u64>,
    cols: BTreeMap<String, VecDeque<f32>>,
    acc: Option<Acc>,
}

impl Tier {
    fn new(step: u64, span: u64, bucketed: bool) -> Tier {
        let cap = (span / step.max(1)) as usize + 2;
        Tier { step, span, cap, bucketed, times: VecDeque::with_capacity(cap), cols: BTreeMap::new(), acc: None }
    }

    fn newest(&self) -> Option<u64> {
        let a = self.acc.as_ref().map(|a| a.bucket * self.step);
        self.times.back().copied().max(a)
    }

    fn add(&mut self, t: u64, row: &[(String, f32)], w: f64) {
        if !self.bucketed {
            self.push_row(t, row);
            return;
        }
        let b = t / self.step;
        if self.acc.as_ref().is_some_and(|a| a.bucket < b) {
            if let Some(a) = self.acc.take() {
                let means: Vec<(String, f32)> = a.sums.keys().filter_map(|k| a.mean(k).map(|m| (k.clone(), m))).collect();
                self.push_row(a.bucket * self.step, &means);
            }
        }
        if self.acc.as_ref().is_some_and(|a| a.bucket > b) {
            return; // clock behind the bucket: Stats::record holds before this happens
        }
        let a = self.acc.get_or_insert_with(|| Acc { bucket: b, sums: BTreeMap::new() });
        if w.is_finite() && w > 0.0 {
            for (k, v) in row.iter().filter(|(_, v)| v.is_finite()) {
                let s = a.sums.entry(k.clone()).or_insert([0.0, 0.0]);
                s[0] += f64::from(*v) * w;
                s[1] += w;
            }
        }
    }

    fn push_row(&mut self, t: u64, row: &[(String, f32)]) {
        let mut popped = false;
        while self.times.len() >= self.cap {
            self.pop_front();
            popped = true;
        }
        let len = self.times.len();
        for (k, v) in row {
            if v.is_finite() && !self.cols.contains_key(k) {
                // the whole capacity at once: a column never reallocates
                let mut c = VecDeque::with_capacity(self.cap);
                c.extend(std::iter::repeat_n(f32::NAN, len));
                self.cols.insert(k.clone(), c);
            }
        }
        self.times.push_back(t);
        for (k, c) in self.cols.iter_mut() {
            c.push_back(row.iter().find(|(rk, _)| rk == k).map_or(f32::NAN, |(_, v)| *v));
        }
        while self.times.front().is_some_and(|&f| f.saturating_add(self.span) < t) {
            self.pop_front();
            popped = true;
        }
        if popped {
            self.cols.retain(|_, c| c.iter().any(|v| v.is_finite()));
        }
    }

    fn pop_front(&mut self) {
        self.times.pop_front();
        for c in self.cols.values_mut() {
            c.pop_front();
        }
    }

    /// The clock went back for good: forget what is "in the future".
    fn drop_after(&mut self, t: u64) {
        while self.times.back().is_some_and(|&b| b > t) {
            self.times.pop_back();
            for c in self.cols.values_mut() {
                c.pop_back();
            }
        }
        if self.acc.as_ref().is_some_and(|a| a.bucket * self.step > t) {
            self.acc = None;
        }
        self.cols.retain(|_, c| c.iter().any(|v| v.is_finite()));
    }

    fn remove_cols(&mut self, names: &[String]) {
        for n in names {
            self.cols.remove(n);
            if let Some(a) = &mut self.acc {
                a.sums.remove(n);
            }
        }
    }

    /// (time, value) of every row with a value, plus the bucket still being filled.
    fn series(&self, col: &str) -> Vec<(u64, f32)> {
        let mut v: Vec<(u64, f32)> = match self.cols.get(col) {
            Some(c) => self.times.iter().zip(c).filter(|(_, v)| v.is_finite()).map(|(t, v)| (*t, *v)).collect(),
            None => Vec::new(),
        };
        if let Some(m) = self.acc.as_ref().and_then(|a| a.mean(col).map(|m| (a.bucket * self.step, m))) {
            v.push(m);
        }
        v
    }

    fn has(&self, col: &str) -> bool {
        self.cols.contains_key(col) || self.acc.as_ref().is_some_and(|a| a.sums.contains_key(col))
    }

    #[cfg(test)]
    fn bytes(&self) -> usize {
        let acc = self.acc.as_ref().map_or(0, |a| a.sums.len() * 64);
        self.times.capacity() * 8 + self.cols.values().map(|c| c.capacity() * 4 + 64).sum::<usize>() + acc
    }

    /// Borrowed for saving: no copy of the columns is made (a copy would be ~1 MB at worst).
    fn out(&self) -> TierOut<'_> {
        TierOut { step: self.step, times: &self.times, cols: self.cols.iter().map(|(k, c)| (k.as_str(), ColOut(k, c))).collect(), acc: &self.acc }
    }

    fn load(&mut self, f: TierFile) -> Result<(), String> {
        if f.times.windows(2).any(|w| w[1] < w[0]) {
            return Err(format!("{} s tier: times out of order", self.step));
        }
        if f.cols.len() > MAX_COLS {
            return Err(format!("{} s tier: {} columns", self.step, f.cols.len()));
        }
        for (k, c) in &f.cols {
            if !col_ok(k) || c.len() != f.times.len() {
                return Err(format!("{} s tier: bad column {:?}", self.step, clip(k)));
            }
        }
        if let Some(a) = &f.acc {
            let sums_ok = a.sums.len() <= MAX_COLS && a.sums.iter().all(|(k, s)| col_ok(k) && s[0].is_finite() && s[1].is_finite() && s[1] >= 0.0);
            if !self.bucketed || !sums_ok {
                return Err(format!("{} s tier: bad partial bucket", self.step));
            }
        }
        let skip = f.times.len().saturating_sub(self.cap);
        self.times.extend(&f.times[skip..]);
        for (k, c) in f.cols {
            let s = scale(&k);
            let mut d = VecDeque::with_capacity(self.cap);
            d.extend(c[skip..].iter().map(|v| v.map_or(f32::NAN, |i| (i as f64 / s) as f32)));
            if d.iter().any(|v| v.is_finite()) {
                self.cols.insert(k, d);
            }
        }
        self.acc = f.acc;
        Ok(())
    }
}

/// Saved as integers: bit/s as is, the queries/s pair in hundredths, the rest in tenths.
fn scale(col: &str) -> f64 {
    if col.ends_with(".rx") || col.ends_with(".tx") {
        1.0
    } else if col == "dns_q" || col == "dns_blocked" {
        100.0
    } else {
        10.0
    }
}

fn col_ok(k: &str) -> bool {
    FIXED_COLS.contains(&k) || k.strip_suffix(".rx").or_else(|| k.strip_suffix(".tx")).is_some_and(|n| sample::zone(n).is_some())
}

fn clip(s: &str) -> String {
    s.chars().take(MAX_STR).collect()
}

// ------------------------------------------------------------------ per-device traffic

/// One device as the status file shows it right now.
pub struct Obs {
    pub key: String,
    pub net: String,
    pub name: Option<String>,
    pub signal: Option<i32>,
    pub rx: Option<u64>,
    pub tx: Option<u64>,
    pub connected_s: Option<u64>,
}

#[derive(Debug, Clone, Default)]
struct Entry {
    name: Option<String>,
    ip: Option<String>,
    net: String,
    signal: Option<i32>,
    last_seen: u64,
    online: bool,
    /// rx, tx, connected_s of the last observation (never saved)
    prev: Option<(u64, u64, Option<u64>)>,
    /// bytes/s the router received from / sent to the device
    rate: Option<(f64, f64)>,
    /// [hour, rx bytes, tx bytes]
    hours: VecDeque<[u64; 3]>,
}

impl Entry {
    fn add(&mut self, hour: u64, rx: u64, tx: u64) {
        match self.hours.back_mut() {
            // the same hour, or the clock went back: into the newest bucket
            Some(b) if b[0] >= hour => {
                b[1] = b[1].saturating_add(rx);
                b[2] = b[2].saturating_add(tx);
            }
            _ => {
                if self.hours.len() >= HOURS_KEPT {
                    self.hours.pop_front();
                }
                self.hours.push_back([hour, rx, tx]);
            }
        }
    }

    fn total(&self, hour: u64) -> (u64, u64) {
        self.hours.iter().filter(|b| b[0] + 24 > hour).fold((0, 0), |(r, t), b| (r.saturating_add(b[1]), t.saturating_add(b[2])))
    }
}

/// A device row for the Statistics page.
#[derive(Debug, Clone, PartialEq)]
pub struct TrafficRow {
    pub key: String,
    pub name: Option<String>,
    pub ip: Option<String>,
    pub net: String,
    pub signal: Option<i32>,
    pub online: bool,
    /// bytes/s the router received from / sent to the device (its upload / download)
    pub rate: Option<(f64, f64)>,
    /// bytes received from / sent to it in the last 24 h
    pub total: (u64, u64),
}

#[derive(Debug)]
struct Tracker {
    cap: usize,
    entries: BTreeMap<String, Entry>,
}

impl Tracker {
    fn new(cap: usize) -> Tracker {
        Tracker { cap, entries: BTreeMap::new() }
    }

    /// A new version of the status file: `dt` seconds after the previous one (None: no rates).
    fn update(&mut self, obs: &[Obs], dt: Option<f64>, wall: u64) {
        let hour = wall / 3600;
        let present: BTreeSet<&str> = obs.iter().map(|o| o.key.as_str()).collect();
        let mut done: BTreeSet<&str> = BTreeSet::new();
        for o in obs {
            if o.key.is_empty() || !done.insert(o.key.as_str()) {
                continue; // the same device twice (two APs): the first one counts
            }
            if !self.entries.contains_key(&o.key) && !self.make_room(&present) {
                continue; // full of devices that are all connected right now
            }
            let e = self.entries.entry(o.key.clone()).or_insert_with(|| Entry { hours: VecDeque::with_capacity(HOURS_KEPT), ..Default::default() });
            e.net.clone_from(&o.net);
            e.signal = o.signal;
            e.online = true;
            e.last_seen = wall;
            if o.name.is_some() {
                e.name.clone_from(&o.name);
            }
            let cur = match (o.rx, o.tx) {
                (Some(r), Some(t)) => Some((r, t, o.connected_s)),
                _ => None,
            };
            e.rate = match (cur, e.prev, dt) {
                (Some((r, t, c)), Some((pr, pt, pc)), Some(dt)) => {
                    let reconnected = matches!((c, pc), (Some(c), Some(pc)) if c < pc);
                    if r >= pr && t >= pt && !reconnected {
                        e.add(hour, r - pr, t - pt);
                        Some(((r - pr) as f64 / dt, (t - pt) as f64 / dt))
                    } else {
                        Some((0.0, 0.0))
                    }
                }
                _ => None,
            };
            e.prev = cur;
        }
        for (k, e) in self.entries.iter_mut() {
            if !present.contains(k.as_str()) {
                Self::gone(e);
            }
        }
        self.expire(wall);
    }

    /// Evict the least recently seen device that is not in the current file.
    fn make_room(&mut self, present: &BTreeSet<&str>) -> bool {
        if self.entries.len() < self.cap {
            return true;
        }
        let victim = self.entries.iter().filter(|(k, _)| !present.contains(k.as_str())).min_by_key(|(_, e)| e.last_seen).map(|(k, _)| k.clone());
        match victim {
            Some(k) => {
                self.entries.remove(&k);
                true
            }
            None => false,
        }
    }

    fn gone(e: &mut Entry) {
        e.online = false;
        e.prev = None;
        e.rate = None;
        e.signal = None;
    }

    fn offline_all(&mut self) {
        self.entries.values_mut().for_each(Self::gone);
    }

    fn expire(&mut self, wall: u64) {
        let hour = wall / 3600;
        for e in self.entries.values_mut() {
            while e.hours.front().is_some_and(|b| b[0] + 24 <= hour) {
                e.hours.pop_front();
            }
        }
        self.entries.retain(|_, e| e.online || !e.hours.is_empty() || e.last_seen + 86_400 > wall);
    }

    fn names(&mut self, leases: &[Lease]) {
        for l in leases {
            if let Some(e) = self.entries.get_mut(&norm_key(&l.mac)) {
                if let Some(h) = l.hostname.as_deref().filter(|h| !h.is_empty()) {
                    e.name = Some(clip(h));
                }
                if !l.ip.is_empty() {
                    e.ip = Some(clip(&l.ip));
                }
            }
        }
    }

    /// Most traffic in 24 h first, then most traffic now.
    fn rows(&self, wall: u64) -> Vec<TrafficRow> {
        let hour = wall / 3600;
        let mut v: Vec<TrafficRow> = self
            .entries
            .iter()
            .map(|(k, e)| TrafficRow {
                key: k.clone(),
                name: e.name.clone(),
                ip: e.ip.clone(),
                net: e.net.clone(),
                signal: e.signal,
                online: e.online,
                rate: e.rate,
                total: e.total(hour),
            })
            .collect();
        let now = |r: &TrafficRow| r.rate.map_or(0.0, |(a, b)| a + b);
        v.sort_by(|a, b| {
            (b.total.0.saturating_add(b.total.1))
                .cmp(&a.total.0.saturating_add(a.total.1))
                .then(now(b).total_cmp(&now(a)))
                .then(a.key.cmp(&b.key))
        });
        v
    }

    #[cfg(test)]
    fn bytes(&self) -> usize {
        self.entries
            .iter()
            .map(|(k, e)| {
                std::mem::size_of::<Entry>() + 64 + k.len() + e.net.len() + e.name.as_ref().map_or(0, String::len) + e.ip.as_ref().map_or(0, String::len) + e.hours.capacity() * 24
            })
            .sum()
    }

    fn to_file(&self) -> Vec<EntryFile> {
        self.entries
            .iter()
            .map(|(k, e)| EntryFile { key: k.clone(), name: e.name.clone(), ip: e.ip.clone(), net: e.net.clone(), last_seen: e.last_seen, hours: e.hours.iter().copied().collect() })
            .collect()
    }

    fn load(&mut self, mut v: Vec<EntryFile>) {
        v.sort_by_key(|e| std::cmp::Reverse(e.last_seen));
        for f in v {
            if f.key.is_empty() || self.entries.len() >= self.cap {
                continue;
            }
            let mut hours: VecDeque<[u64; 3]> = VecDeque::with_capacity(HOURS_KEPT);
            if f.hours.windows(2).all(|w| w[0][0] < w[1][0]) {
                hours.extend(f.hours.iter().skip(f.hours.len().saturating_sub(HOURS_KEPT)));
            }
            let e = Entry { name: f.name.map(|s| clip(&s)), ip: f.ip.map(|s| clip(&s)), net: clip(&f.net), last_seen: f.last_seen, hours, ..Default::default() };
            // as saved: MACs were normalised when first seen, WireGuard keys are case-sensitive
            self.entries.insert(clip(f.key.trim()), e);
        }
    }
}

fn norm_key(s: &str) -> String {
    clip(&s.trim().to_ascii_lowercase())
}

// ------------------------------------------------------------------ the store

#[derive(Debug, Clone, Default, PartialEq)]
pub struct IfLive {
    pub name: String,
    pub zone: &'static str,
    pub rx_bps: Option<f64>,
    pub tx_bps: Option<f64>,
    pub rx_pps: Option<f64>,
    pub tx_pps: Option<f64>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub errors: u64,
    pub dropped: u64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DnsRates {
    pub qps: f64,
    /// None: no cache lookups in the window
    pub hit_pct: Option<f64>,
    pub blocked_ps: f64,
}

/// The values of the latest sample.
#[derive(Debug, Clone, Default)]
pub struct Live {
    pub ifaces: Vec<IfLive>,
    /// wand's active uplink interface
    pub wan: Option<String>,
    pub cpu_pct: Option<f64>,
    pub load1: Option<f64>,
    pub mem_used_mb: Option<f64>,
    pub mem_avail_mb: Option<f64>,
    pub mem_total_mb: Option<f64>,
    pub temp_max: Option<f64>,
    pub dns: Option<DnsRates>,
    pub dns_cache_entries: Option<u64>,
}

/// The overview page's uplink line.
#[derive(Debug, Clone, PartialEq)]
pub struct WanNow {
    pub iface: String,
    pub down_bps: f64,
    pub up_bps: f64,
}

#[derive(Debug, Clone, Copy)]
struct DnsPrev {
    at: f64,
    hits: u64,
    misses: u64,
    blocked: u64,
}

#[derive(Debug)]
pub struct Stats {
    interval_s: u64,
    tiers: [Tier; 3],
    live: Live,
    last_mono: Option<f64>,
    behind_since: Option<f64>,
    ifprev: BTreeMap<String, IfCounters>,
    /// tracked interfaces and when they were last present (bounded by sample::MAX_IFACES)
    if_seen: BTreeMap<String, u64>,
    cpu_prev: Option<CpuTimes>,
    dns_prev: Option<DnsPrev>,
    dns_rates: Option<DnsRates>,
    clients: Tracker,
    peers: Tracker,
    apd_at: Option<f64>,
    wgd_at: Option<f64>,
}

impl Stats {
    pub fn new(interval_s: u64) -> Stats {
        let interval_s = interval_s.clamp(1, 60);
        Stats {
            interval_s,
            tiers: [Tier::new(interval_s, 600, false), Tier::new(60, 86_400, true), Tier::new(3600, 30 * 86_400, true)],
            live: Live::default(),
            last_mono: None,
            behind_since: None,
            ifprev: BTreeMap::new(),
            if_seen: BTreeMap::new(),
            cpu_prev: None,
            dns_prev: None,
            dns_rates: None,
            clients: Tracker::new(MAX_CLIENTS),
            peers: Tracker::new(MAX_PEERS),
            apd_at: None,
            wgd_at: None,
        }
    }

    /// One sample: `mono` is a monotonic clock in seconds, `wall` the unix time.
    pub fn tick(&mut self, raw: &Raw, mono: f64, wall: u64) {
        let dt = self.last_mono.map(|m| mono - m).filter(|d| *d > 0.0);
        self.last_mono = Some(mono);
        let mut row: Vec<(String, f32)> = Vec::with_capacity(MAX_COLS);
        let ifaces = self.interfaces(raw, dt, wall, &mut row);
        let cpu = match (raw.cpu, self.cpu_prev) {
            (Some(c), Some(p)) if c.total > p.total && c.idle >= p.idle => {
                let total = (c.total - p.total) as f64;
                let idle = ((c.idle - p.idle) as f64).min(total);
                Some(100.0 * (total - idle) / total)
            }
            _ => None,
        };
        self.cpu_prev = raw.cpu;
        let mb = |kb: u64| kb as f64 / 1024.0;
        let mem_used = match (raw.mem_total_kb, raw.mem_avail_kb) {
            (Some(t), Some(a)) => Some(mb(t.saturating_sub(a))),
            _ => None,
        };
        let temp = raw.temps.iter().map(|(_, c)| *c).filter(|c| c.is_finite()).fold(None, |m: Option<f64>, c| Some(m.map_or(c, |m| m.max(c))));
        let dns = self.dns(raw, wall);
        self.wifi_clients(raw, wall);
        self.vpn_peers(raw, wall);
        let mut put = |k: &str, v: Option<f64>| {
            if let Some(v) = v.filter(|v| v.is_finite()) {
                row.push((k.to_string(), v as f32));
            }
        };
        put("cpu", cpu);
        put("mem_used", mem_used);
        put("mem_avail", raw.mem_avail_kb.map(mb));
        put("temp", temp);
        put("dns_q", dns.map(|d| d.qps));
        put("dns_hit", dns.and_then(|d| d.hit_pct));
        put("dns_blocked", dns.map(|d| d.blocked_ps));
        self.live = Live {
            ifaces,
            wan: raw.wan_active.clone(),
            cpu_pct: cpu,
            load1: raw.load1,
            mem_used_mb: mem_used,
            mem_avail_mb: raw.mem_avail_kb.map(mb),
            mem_total_mb: raw.mem_total_kb.map(mb),
            temp_max: temp,
            dns,
            dns_cache_entries: raw.routerd.as_ref().filter(|t| wall as f64 - t.at <= STALE_S).map(|t| t.v.dns.cache_entries),
        };
        self.record(&row, dt, mono, wall);
    }

    fn record(&mut self, row: &[(String, f32)], dt: Option<f64>, mono: f64, wall: u64) {
        if let Some(newest) = self.tiers.iter().filter_map(Tier::newest).max() {
            if wall < newest {
                let since = *self.behind_since.get_or_insert(mono);
                if mono - since < BEHIND_GIVE_UP_S {
                    return; // the clock is not set yet: live values only
                }
                eprintln!("rweb: stats: the clock stayed {} s behind the stored statistics; dropping the newer data", newest - wall);
                self.tiers.iter_mut().for_each(|t| t.drop_after(wall));
            }
        }
        self.behind_since = None;
        let w = dt.unwrap_or(self.interval_s as f64).min(3600.0);
        self.tiers.iter_mut().for_each(|t| t.add(wall, row, w));
    }

    fn interfaces(&mut self, raw: &Raw, dt: Option<f64>, wall: u64, row: &mut Vec<(String, f32)>) -> Vec<IfLive> {
        let present: Vec<&IfCounters> = raw.ifaces.iter().filter(|c| sample::zone(&c.name).is_some()).take(sample::MAX_IFACES).collect();
        // known names first, so that a new one can only push out one that is gone
        for c in &present {
            if let Some(t) = self.if_seen.get_mut(&c.name) {
                *t = wall;
            }
        }
        let mut prev = std::mem::take(&mut self.ifprev);
        let mut out = Vec::new();
        for c in present {
            if !self.if_seen.contains_key(&c.name) && !self.admit_iface(&c.name, wall) {
                continue;
            }
            let rates = match (prev.remove(&c.name), dt) {
                (Some(p), Some(dt)) => {
                    let reset = p.ifindex != c.ifindex || c.rx_bytes < p.rx_bytes || c.tx_bytes < p.tx_bytes || c.rx_packets < p.rx_packets || c.tx_packets < p.tx_packets;
                    let d = |new: u64, old: u64| if reset { 0.0 } else { (new - old) as f64 / dt };
                    Some((d(c.rx_bytes, p.rx_bytes) * 8.0, d(c.tx_bytes, p.tx_bytes) * 8.0, d(c.rx_packets, p.rx_packets), d(c.tx_packets, p.tx_packets)))
                }
                _ => None,
            };
            if let Some((rx, tx, _, _)) = rates {
                row.push((format!("{}.rx", c.name), rx as f32));
                row.push((format!("{}.tx", c.name), tx as f32));
            }
            out.push(IfLive {
                name: c.name.clone(),
                zone: sample::zone(&c.name).unwrap_or(""),
                rx_bps: rates.map(|r| r.0),
                tx_bps: rates.map(|r| r.1),
                rx_pps: rates.map(|r| r.2),
                tx_pps: rates.map(|r| r.3),
                rx_bytes: c.rx_bytes,
                tx_bytes: c.tx_bytes,
                errors: c.rx_errors.saturating_add(c.tx_errors),
                dropped: c.rx_dropped.saturating_add(c.tx_dropped),
            });
            self.ifprev.insert(c.name.clone(), c.clone());
        }
        out
    }

    fn admit_iface(&mut self, name: &str, wall: u64) -> bool {
        if self.if_seen.len() >= sample::MAX_IFACES {
            let Some(old) = self.if_seen.iter().filter(|(_, t)| **t < wall).min_by_key(|(_, t)| **t).map(|(n, _)| n.clone()) else {
                return false;
            };
            self.if_seen.remove(&old);
            let cols = [format!("{old}.rx"), format!("{old}.tx")];
            self.tiers.iter_mut().for_each(|t| t.remove_cols(&cols));
        }
        self.if_seen.insert(name.to_string(), wall);
        true
    }

    fn dns(&mut self, raw: &Raw, wall: u64) -> Option<DnsRates> {
        let Some(t) = raw.routerd.as_ref().filter(|t| wall as f64 - t.at <= STALE_S) else {
            self.dns_prev = None;
            self.dns_rates = None;
            return None;
        };
        let d = &t.v.dns;
        let cur = DnsPrev { at: t.at, hits: d.hits, misses: d.misses, blocked: d.blocked };
        match self.dns_prev {
            None => self.dns_prev = Some(cur),
            Some(p) if cur.at < p.at => {
                self.dns_prev = Some(cur);
                self.dns_rates = None;
            }
            Some(p) if cur.at - p.at >= MIN_WINDOW_S => {
                let w = cur.at - p.at;
                self.dns_rates = Some(if cur.hits >= p.hits && cur.misses >= p.misses && cur.blocked >= p.blocked {
                    let (h, m, b) = ((cur.hits - p.hits) as f64, (cur.misses - p.misses) as f64, (cur.blocked - p.blocked) as f64);
                    DnsRates { qps: (h + m + b) / w, hit_pct: (h + m > 0.0).then_some(100.0 * h / (h + m)), blocked_ps: b / w }
                } else {
                    DnsRates { qps: 0.0, hit_pct: None, blocked_ps: 0.0 } // routerd restarted
                });
                self.dns_prev = Some(cur);
            }
            Some(_) => {} // the same file, or rewritten right after: keep the last rate
        }
        self.dns_rates
    }

    /// Is the status file at `at` a new version to compare with the one at `prev`?
    fn new_version(prev: Option<f64>, at: f64) -> bool {
        prev.is_none_or(|p| at < p || at - p >= MIN_WINDOW_S)
    }

    fn wifi_clients(&mut self, raw: &Raw, wall: u64) {
        match raw.apd.as_ref().filter(|t| wall as f64 - t.at <= STALE_S) {
            Some(t) if Self::new_version(self.apd_at, t.at) => {
                let dt = self.apd_at.map(|p| t.at - p).filter(|d| *d > 0.0);
                let obs: Vec<Obs> = t
                    .v
                    .aps
                    .iter()
                    .flat_map(|ap| {
                        ap.clients.iter().map(move |s| Obs {
                            key: norm_key(&s.mac),
                            net: clip(&ap.role),
                            name: None,
                            signal: s.signal_dbm,
                            rx: s.rx_bytes,
                            tx: s.tx_bytes,
                            connected_s: s.connected_s,
                        })
                    })
                    .collect();
                self.clients.update(&obs, dt, wall);
                self.apd_at = Some(t.at);
            }
            Some(_) => {}
            None => {
                self.clients.offline_all();
                self.apd_at = None;
            }
        }
        if let Some(r) = &raw.routerd {
            self.clients.names(&r.v.leases);
        }
    }

    fn vpn_peers(&mut self, raw: &Raw, wall: u64) {
        match raw.wgd.as_ref().filter(|t| wall as f64 - t.at <= STALE_S) {
            Some(t) if Self::new_version(self.wgd_at, t.at) => {
                let dt = self.wgd_at.map(|p| t.at - p).filter(|d| *d > 0.0);
                let obs: Vec<Obs> = t
                    .v
                    .peers
                    .iter()
                    .map(|p| Obs {
                        key: clip(if p.public_key.is_empty() { &p.name } else { &p.public_key }),
                        net: "vpn".into(),
                        name: Some(clip(&p.name)).filter(|n| !n.is_empty()),
                        signal: None,
                        rx: Some(p.rx_bytes),
                        tx: Some(p.tx_bytes),
                        connected_s: None,
                    })
                    .collect();
                self.peers.update(&obs, dt, wall);
                self.wgd_at = Some(t.at);
            }
            Some(_) => {}
            None => {
                self.peers.offline_all();
                self.wgd_at = None;
            }
        }
    }

    // -------------------------------------------------------------- views

    pub fn interval_s(&self) -> u64 {
        self.interval_s
    }

    pub fn live(&self) -> &Live {
        &self.live
    }

    pub fn series(&self, r: Range, col: &str) -> Vec<(u64, f32)> {
        self.tiers[r.idx()].series(col)
    }

    /// Seconds between two points of the range (to tell a gap from the normal spacing).
    pub fn step(&self, r: Range) -> u64 {
        self.tiers[r.idx()].step
    }

    /// Interfaces to chart: the ones present now and any with data left in the range.
    pub fn chart_ifaces(&self, r: Range) -> Vec<String> {
        let t = &self.tiers[r.idx()];
        let mut v: Vec<String> = self.live.ifaces.iter().map(|i| i.name.clone()).collect();
        for n in self.if_seen.keys() {
            if !v.contains(n) && (t.has(&format!("{n}.rx")) || t.has(&format!("{n}.tx"))) {
                v.push(n.clone());
            }
        }
        v
    }

    pub fn clients(&self, wall: u64) -> Vec<TrafficRow> {
        self.clients.rows(wall)
    }

    pub fn peers(&self, wall: u64) -> Vec<TrafficRow> {
        self.peers.rows(wall)
    }

    pub fn wan_now(&self) -> Option<WanNow> {
        let l = &self.live;
        let i = l.wan.as_deref().and_then(|w| l.ifaces.iter().find(|i| i.name == w)).or_else(|| l.ifaces.iter().find(|i| i.zone == "wan"))?;
        Some(WanNow { iface: i.name.clone(), down_bps: i.rx_bps?, up_bps: i.tx_bps? })
    }

    /// Heap held by the history (capacities, not lengths: columns are allocated in full).
    #[cfg(test)]
    pub fn approx_bytes(&self) -> usize {
        std::mem::size_of::<Stats>() + self.tiers.iter().map(Tier::bytes).sum::<usize>() + self.clients.bytes() + self.peers.bytes() + self.if_seen.len() * 64
    }

    // -------------------------------------------------------------- persistence

    pub fn to_json(&self, wall: u64) -> Vec<u8> {
        let f = FileOut {
            version: FILE_VERSION,
            saved: wall,
            interval_s: self.interval_s,
            tiers: self.tiers.iter().map(Tier::out).collect(),
            ifaces: &self.if_seen,
            clients: self.clients.to_file(),
            peers: self.peers.to_file(),
        };
        serde_json::to_vec(&f).unwrap_or_default()
    }

    pub fn from_json(b: &[u8], interval_s: u64) -> Result<Stats, String> {
        let f: FileV1 = serde_json::from_slice(b).map_err(|e| format!("unreadable: {e}"))?;
        if f.version != FILE_VERSION {
            return Err(format!("format version {} (this rweb reads {FILE_VERSION})", f.version));
        }
        let mut s = Stats::new(interval_s);
        for (tier, tf) in s.tiers.iter_mut().zip(f.tiers) {
            if tf.step == tier.step {
                tier.load(tf)?; // a different step: the sample interval changed, start that tier over
            }
        }
        for (n, t) in f.ifaces {
            if sample::zone(&n).is_some() && s.if_seen.len() < sample::MAX_IFACES {
                s.if_seen.insert(n, t);
            }
        }
        // interface columns must belong to a tracked interface (that is what bounds them)
        let known = |k: &str| FIXED_COLS.contains(&k) || k.rsplit_once('.').is_some_and(|(n, _)| s.if_seen.contains_key(n));
        let orphans: Vec<String> = s.tiers.iter().flat_map(|t| t.cols.keys().chain(t.acc.iter().flat_map(|a| a.sums.keys()))).filter(|k| !known(k)).cloned().collect();
        s.tiers.iter_mut().for_each(|t| t.remove_cols(&orphans));
        s.clients.load(f.clients);
        s.peers.load(f.peers);
        Ok(s)
    }
}

/// The file, version 1, as read. FileOut/TierOut write the same fields plus "saved" (unix time)
/// and "interval_s" for people reading it; loading compares each tier's own step instead.
#[derive(Deserialize)]
struct FileV1 {
    version: u32,
    tiers: Vec<TierFile>,
    ifaces: BTreeMap<String, u64>,
    clients: Vec<EntryFile>,
    peers: Vec<EntryFile>,
}

#[derive(Deserialize)]
struct TierFile {
    step: u64,
    times: Vec<u64>,
    cols: BTreeMap<String, Vec<Option<i64>>>,
    acc: Option<Acc>,
}

#[derive(Serialize)]
struct FileOut<'a> {
    version: u32,
    saved: u64,
    interval_s: u64,
    tiers: Vec<TierOut<'a>>,
    ifaces: &'a BTreeMap<String, u64>,
    clients: Vec<EntryFile>,
    peers: Vec<EntryFile>,
}

#[derive(Serialize)]
struct TierOut<'a> {
    step: u64,
    times: &'a VecDeque<u64>,
    cols: BTreeMap<&'a str, ColOut<'a>>,
    acc: &'a Option<Acc>,
}

/// A column as saved, straight from its ring: integers (see `scale`), null for no value.
struct ColOut<'a>(&'a str, &'a VecDeque<f32>);

impl Serialize for ColOut<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let k = scale(self.0);
        s.collect_seq(self.1.iter().map(|v| v.is_finite().then(|| (f64::from(*v) * k).round() as i64)))
    }
}

#[derive(Serialize, Deserialize)]
struct EntryFile {
    key: String,
    name: Option<String>,
    ip: Option<String>,
    net: String,
    last_seen: u64,
    hours: Vec<[u64; 3]>,
}

/// Load the saved statistics. A missing file is a fresh start; an unreadable one is moved aside
/// to `<file>.corrupt` (the message says so) and also gives a fresh start.
pub fn load_file(path: &Path, interval_s: u64) -> (Stats, Option<String>) {
    let bytes = match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (Stats::new(interval_s), None),
        Err(e) => return (Stats::new(interval_s), Some(format!("{}: {e}", path.display()))),
        Ok(m) if m.len() > MAX_FILE_BYTES => Err("file too large".to_string()),
        Ok(_) => std::fs::read(path).map_err(|e| e.to_string()),
    };
    match bytes.and_then(|b| Stats::from_json(&b, interval_s)) {
        Ok(s) => (s, None),
        Err(e) => {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "stats.json".into());
            let bad = path.with_file_name(format!("{name}.corrupt"));
            let what = match std::fs::rename(path, &bad) {
                Ok(()) => format!("moved to {}", bad.display()),
                Err(e) => format!("could not move it aside: {e}"),
            };
            (Stats::new(interval_s), Some(format!("{}: {e}; {what}; starting empty", path.display())))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::Timed;
    use crate::status::{Ap, ApdStatus, DnsStats, Peer, RouterdStatus, Station, WgdStatus};

    fn ifc(name: &str, ifindex: u32, rx: u64, tx: u64) -> IfCounters {
        IfCounters { name: name.into(), ifindex: Some(ifindex), rx_bytes: rx, tx_bytes: tx, rx_packets: rx / 1000, tx_packets: tx / 1000, ..Default::default() }
    }

    fn raw_if(v: Vec<IfCounters>) -> Raw {
        Raw { ifaces: v, ..Default::default() }
    }

    fn live_if<'a>(s: &'a Stats, n: &str) -> &'a IfLive {
        s.live().ifaces.iter().find(|i| i.name == n).unwrap()
    }

    const T0: u64 = 1_797_000_000; // a minute boundary (divisible by 60, not by 3600)

    #[test]
    fn interface_rates_and_resets() {
        let mut s = Stats::new(5);
        s.tick(&raw_if(vec![ifc("wlan0", 3, 1_000_000, 2_000_000), ifc("eth0", 2, 0, 0)]), 0.0, T0);
        // first sight: a baseline, no rate; eth0 is no zone interface
        assert_eq!(s.live().ifaces.len(), 1);
        assert_eq!(live_if(&s, "wlan0").rx_bps, None);
        s.tick(&raw_if(vec![ifc("wlan0", 3, 1_500_000, 2_250_000)]), 5.0, T0 + 5);
        let w = live_if(&s, "wlan0");
        assert_eq!((w.rx_bps, w.tx_bps), (Some(800_000.0), Some(400_000.0))); // bytes * 8 / 5 s
        assert_eq!(w.rx_pps, Some(100.0));
        // the measured interval counts, not the configured one
        s.tick(&raw_if(vec![ifc("wlan0", 3, 2_500_000, 2_250_000)]), 15.0, T0 + 15);
        assert_eq!(live_if(&s, "wlan0").rx_bps, Some(800_000.0));
        // counters went down (driver reset): 0, never a huge spike from wrapping
        s.tick(&raw_if(vec![ifc("wlan0", 3, 100, 100)]), 20.0, T0 + 20);
        assert_eq!(live_if(&s, "wlan0").rx_bps, Some(0.0));
        s.tick(&raw_if(vec![ifc("wlan0", 3, 50_100, 100)]), 25.0, T0 + 25);
        assert_eq!(live_if(&s, "wlan0").rx_bps, Some(80_000.0));
        // recreated with higher counters (new ifindex): still a reset
        s.tick(&raw_if(vec![ifc("wlan0", 9, 90_000_000, 100)]), 30.0, T0 + 30);
        assert_eq!(live_if(&s, "wlan0").rx_bps, Some(0.0));
        // gone, then back: the first sample after is a baseline again
        s.tick(&raw_if(vec![]), 35.0, T0 + 35);
        assert!(s.live().ifaces.is_empty());
        s.tick(&raw_if(vec![ifc("wlan0", 9, 95_000_000, 100)]), 40.0, T0 + 40);
        assert_eq!(live_if(&s, "wlan0").rx_bps, None);
        // the 10 min series never holds a spike
        let max = s.series(Range::Recent, "wlan0.rx").iter().map(|p| p.1).fold(0.0f32, f32::max);
        assert!(max <= 800_000.0, "{max}");
    }

    #[test]
    fn cpu_memory_temperature() {
        let mut s = Stats::new(5);
        let raw = |total, idle| Raw {
            cpu: Some(CpuTimes { total, idle }),
            mem_total_kb: Some(4 * 1024 * 1024),
            mem_avail_kb: Some(3 * 1024 * 1024),
            temps: vec![("a".into(), 41.5), ("cpu0-thermal".into(), 47.0)],
            ..Default::default()
        };
        s.tick(&raw(1000, 900), 0.0, T0);
        assert_eq!(s.live().cpu_pct, None);
        s.tick(&raw(1400, 1200), 5.0, T0 + 5);
        assert_eq!(s.live().cpu_pct, Some(25.0));
        assert_eq!((s.live().mem_used_mb, s.live().mem_total_mb), (Some(1024.0), Some(4096.0)));
        assert_eq!(s.live().temp_max, Some(47.0));
        // no progress (or counters going back): no value
        s.tick(&raw(1400, 1200), 10.0, T0 + 10);
        assert_eq!(s.live().cpu_pct, None);
    }

    fn routerd(at: f64, hits: u64, misses: u64, blocked: u64) -> Option<Timed<RouterdStatus>> {
        Some(Timed { at, v: RouterdStatus { dns: DnsStats { hits, misses, blocked, cache_entries: 7, ..Default::default() }, ..Default::default() } })
    }

    #[test]
    fn dns_rates_follow_the_file_versions() {
        let mut s = Stats::new(1);
        let t = T0 as f64;
        let tick = |s: &mut Stats, r, k: u64| s.tick(&Raw { routerd: r, ..Default::default() }, k as f64, T0 + k);
        tick(&mut s, routerd(t, 100, 50, 10), 0);
        assert_eq!(s.live().dns, None);
        // 1 s sampling, routerd writes every 5 s: the same file is not a new window
        tick(&mut s, routerd(t, 100, 50, 10), 1);
        assert_eq!(s.live().dns, None);
        tick(&mut s, routerd(t + 5.0, 130, 60, 20), 5);
        assert_eq!(s.live().dns, Some(DnsRates { qps: 10.0, hit_pct: Some(75.0), blocked_ps: 2.0 }));
        assert_eq!(s.live().dns_cache_entries, Some(7));
        // held until the next version
        tick(&mut s, routerd(t + 5.0, 130, 60, 20), 6);
        assert_eq!(s.live().dns.map(|d| d.qps), Some(10.0));
        // a rewrite 0.5 s later (state change) is too short a window: still held
        tick(&mut s, routerd(t + 5.5, 131, 60, 20), 7);
        assert_eq!(s.live().dns.map(|d| d.qps), Some(10.0));
        // only blocked queries: no cache lookups, so no hit rate
        tick(&mut s, routerd(t + 10.0, 130, 60, 30), 10);
        assert_eq!(s.live().dns, Some(DnsRates { qps: 2.0, hit_pct: None, blocked_ps: 2.0 }));
        // routerd restarted: counters from 0 -> 0, not a spike
        tick(&mut s, routerd(t + 15.0, 3, 1, 0), 15);
        assert_eq!(s.live().dns, Some(DnsRates { qps: 0.0, hit_pct: None, blocked_ps: 0.0 }));
        // stale file (routerd stopped): nothing
        tick(&mut s, routerd(t + 15.0, 3, 1, 0), 60);
        assert_eq!(s.live().dns, None);
        // missing file: nothing, and the next file is a baseline
        tick(&mut s, None, 61);
        tick(&mut s, routerd(t + 62.0, 1000, 0, 0), 62);
        assert_eq!(s.live().dns, None);
    }

    fn apd(at: f64, clients: Vec<(&str, Option<u64>, Option<u64>, u64)>) -> Option<Timed<ApdStatus>> {
        let clients = clients
            .into_iter()
            .map(|(mac, rx, tx, c)| Station { mac: mac.into(), rx_bytes: rx, tx_bytes: tx, connected_s: Some(c), signal_dbm: Some(-55), ..Default::default() })
            .collect();
        Some(Timed { at, v: ApdStatus { aps: vec![Ap { role: "lan".into(), interface: "wlan0".into(), clients, ..Default::default() }], ..Default::default() } })
    }

    #[test]
    fn client_rates_totals_and_reconnects() {
        let mut s = Stats::new(5);
        let t = T0 as f64;
        let lease = crate::status::Lease { lan: "lan".into(), ip: "10.42.0.5".into(), mac: "AA:BB:CC:00:00:01".into(), hostname: Some("phone".into()), ..Default::default() };
        let rd = Some(Timed { at: t, v: RouterdStatus { leases: vec![lease], ..Default::default() } });
        let tick = |s: &mut Stats, a, k: u64| s.tick(&Raw { apd: a, routerd: rd.as_ref().map(|r| Timed { at: r.at + k as f64, v: RouterdStatus { leases: r.v.leases.clone(), ..Default::default() } }), ..Default::default() }, k as f64, T0 + k);
        tick(&mut s, apd(t, vec![("AA:BB:CC:00:00:01", Some(1000), Some(5000), 100)]), 0);
        let c = &s.clients(T0)[0];
        assert_eq!((c.key.as_str(), c.name.as_deref(), c.ip.as_deref(), c.rate, c.total), ("aa:bb:cc:00:00:01", Some("phone"), Some("10.42.0.5"), None, (0, 0)));
        tick(&mut s, apd(t + 5.0, vec![("aa:bb:cc:00:00:01", Some(2000), Some(55_000), 105)]), 5);
        let c = &s.clients(T0 + 5)[0];
        assert_eq!((c.rate, c.total, c.signal, c.online), (Some((200.0, 10_000.0)), (1000, 50_000), Some(-55), true));
        // reconnected: connected_s went down and the counters restarted -> 0, nothing added
        tick(&mut s, apd(t + 10.0, vec![("aa:bb:cc:00:00:01", Some(10), Some(20), 3)]), 10);
        let c = &s.clients(T0 + 10)[0];
        assert_eq!((c.rate, c.total), (Some((0.0, 0.0)), (1000, 50_000)));
        // reconnected with counters already above the old ones: connected_s still catches it
        tick(&mut s, apd(t + 15.0, vec![("aa:bb:cc:00:00:01", Some(10), Some(20), 8)]), 15);
        tick(&mut s, apd(t + 20.0, vec![("aa:bb:cc:00:00:01", Some(900_000), Some(900_000), 2)]), 20);
        assert_eq!(s.clients(T0 + 20)[0].total, (1000, 50_000));
        // null counters (driver without them): no rate, no total, still listed
        tick(&mut s, apd(t + 25.0, vec![("aa:bb:cc:00:00:01", None, None, 7)]), 25);
        assert_eq!(s.clients(T0 + 25)[0].rate, None);
        // left: offline, keeps its 24 h total; comes back: first sight is a baseline
        tick(&mut s, apd(t + 30.0, vec![]), 30);
        let c = &s.clients(T0 + 30)[0];
        assert_eq!((c.online, c.rate, c.total), (false, None, (1000, 50_000)));
        tick(&mut s, apd(t + 35.0, vec![("aa:bb:cc:00:00:01", Some(7_000_000), Some(7_000_000), 1)]), 35);
        assert_eq!(s.clients(T0 + 35)[0].total, (1000, 50_000));
        // 24 h later the old traffic is out of the total
        assert_eq!(s.clients(T0 + 25 * 3600)[0].total, (0, 0));
    }

    #[test]
    fn clients_sorted_by_traffic_and_evicted_least_recent_first() {
        let mut tr = Tracker::new(3);
        let ob = |k: &str, rx: u64| Obs { key: k.into(), net: "lan".into(), name: None, signal: None, rx: Some(rx), tx: Some(0), connected_s: None };
        tr.update(&[ob("a", 0), ob("b", 0), ob("c", 0)], None, T0);
        tr.update(&[ob("a", 100), ob("b", 300), ob("c", 200)], Some(5.0), T0 + 5);
        let keys: Vec<String> = tr.rows(T0 + 5).into_iter().map(|r| r.key).collect();
        assert_eq!(keys, ["b", "c", "a"]);
        // a leaves, then c; a new device evicts the least recently seen one (a)
        tr.update(&[ob("b", 300), ob("c", 200)], Some(5.0), T0 + 10);
        tr.update(&[ob("b", 300)], Some(5.0), T0 + 15);
        tr.update(&[ob("b", 300), ob("d", 0)], Some(5.0), T0 + 20);
        let mut keys: Vec<String> = tr.entries.keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, ["b", "c", "d"]);
        // full of devices that are all connected: a 4th is not tracked, nobody is evicted
        tr.update(&[ob("b", 300), ob("c", 200), ob("d", 0), ob("e", 0)], Some(5.0), T0 + 25);
        assert!(!tr.entries.contains_key("e") && tr.entries.len() == 3);
        // the cap holds with many devices
        let mut big = Tracker::new(MAX_CLIENTS);
        for round in 0..3u64 {
            let obs: Vec<Obs> = (0..100).map(|i| ob(&format!("{round}-{i}"), 0)).collect();
            big.update(&obs, None, T0 + round);
            assert_eq!(big.entries.len(), MAX_CLIENTS);
        }
    }

    #[test]
    fn peer_keys_keep_their_case_across_a_restart() {
        let key = "AbCdEf+gH/IjKl=";
        let wgd = |at: f64, n: u64| Some(Timed { at, v: WgdStatus { peers: vec![Peer { name: "phone".into(), public_key: key.into(), rx_bytes: n, tx_bytes: 2 * n, ..Default::default() }], ..Default::default() } });
        let mut s = Stats::new(5);
        s.tick(&Raw { wgd: wgd(T0 as f64, 0), ..Default::default() }, 0.0, T0);
        s.tick(&Raw { wgd: wgd(T0 as f64 + 5.0, 1000), ..Default::default() }, 5.0, T0 + 5);
        let mut back = Stats::from_json(&s.to_json(T0 + 5), 5).unwrap();
        back.tick(&Raw { wgd: wgd(T0 as f64 + 10.0, 1500), ..Default::default() }, 0.0, T0 + 10);
        back.tick(&Raw { wgd: wgd(T0 as f64 + 15.0, 2500), ..Default::default() }, 5.0, T0 + 15);
        let p = back.peers(T0 + 15);
        assert_eq!(p.len(), 1, "{p:?}");
        assert_eq!((p[0].key.as_str(), p[0].online, p[0].total), (key, true, (2000, 4000)));
        // and once more through the file: still one entry with the whole total
        let again = Stats::from_json(&back.to_json(T0 + 15), 5).unwrap();
        assert_eq!(again.peers(T0 + 15).iter().map(|r| (r.key.clone(), r.total)).collect::<Vec<_>>(), vec![(key.to_string(), (2000, 4000))]);
    }

    #[test]
    fn peers_from_wgd() {
        let mut s = Stats::new(5);
        let wgd = |at: f64, rx, tx| Some(Timed { at, v: WgdStatus { peers: vec![Peer { name: "phone".into(), public_key: "K=".into(), rx_bytes: rx, tx_bytes: tx, ..Default::default() }], ..Default::default() } });
        s.tick(&Raw { wgd: wgd(T0 as f64, 100, 100), ..Default::default() }, 0.0, T0);
        s.tick(&Raw { wgd: wgd(T0 as f64 + 5.0, 600, 1100), ..Default::default() }, 5.0, T0 + 5);
        let p = &s.peers(T0 + 5)[0];
        assert_eq!((p.name.as_deref(), p.net.as_str(), p.rate, p.total), (Some("phone"), "vpn", Some((100.0, 200.0)), (500, 1000)));
        // wgd restarted: counters reset
        s.tick(&Raw { wgd: wgd(T0 as f64 + 10.0, 5, 5), ..Default::default() }, 10.0, T0 + 10);
        assert_eq!(s.peers(T0 + 10)[0].rate, Some((0.0, 0.0)));
    }

    fn tick_rate(s: &mut Stats, k: u64, rx: u64) {
        s.tick(&raw_if(vec![ifc("usb0", 4, rx, 0)]), k as f64, T0 + k);
    }

    #[test]
    fn downsampling_boundaries() {
        let mut s = Stats::new(5);
        // 1 kB/s for the first minute, 3 kB/s for the second
        let mut rx = 0;
        tick_rate(&mut s, 0, rx);
        for k in (5..=60).step_by(5) {
            rx += if k <= 60 { 5000 } else { 15_000 };
            tick_rate(&mut s, k, rx);
        }
        // the sample at T0+60 covers T0+55..60 but is time-stamped in the next minute's bucket
        let m = s.series(Range::Day, "usb0.tx");
        assert!(m.iter().all(|p| p.1 == 0.0));
        let m = s.series(Range::Day, "usb0.rx");
        // first minute: 11 samples (T0+5..55) of 8 kbit/s -> one row at T0 + a partial bucket at T0+60
        assert_eq!(m, vec![(T0, 8000.0), (T0 + 60, 8000.0)]);
        for k in (65..=120).step_by(5) {
            rx += 15_000;
            tick_rate(&mut s, k, rx);
        }
        let m = s.series(Range::Day, "usb0.rx");
        assert_eq!(m.len(), 3);
        assert_eq!(m[0], (T0, 8000.0));
        // T0+60 bucket: one 8 kbit/s sample (the one at :00) and 11 at 24 kbit/s, time-weighted
        assert!((m[1].1 - (8000.0 + 11.0 * 24_000.0) / 12.0).abs() < 1.0, "{:?}", m[1]);
        assert_eq!(m[1].0, T0 + 60);
        assert_eq!(m[2], (T0 + 120, 24_000.0)); // partial bucket
        // the hour tier: everything so far is one partial bucket of the hour T0 is in
        let h = s.series(Range::Month, "usb0.rx");
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].0, T0 / 3600 * 3600);
        // the 10 min tier keeps every sample, and only 10 min of them
        assert_eq!(s.series(Range::Recent, "usb0.rx").len(), 24);
        for k in (125..=1200).step_by(5) {
            rx += 15_000;
            tick_rate(&mut s, k, rx);
        }
        let r = s.series(Range::Recent, "usb0.rx");
        assert!(r.first().unwrap().0 >= T0 + 1200 - 600 && r.len() <= 122, "{} rows from {}", r.len(), r[0].0 - T0);
        // a gap (rweb stopped) leaves no rows, and the next rate is from the measured interval
        tick_rate(&mut s, 1800, rx + 600 * 1000);
        assert_eq!(live_if(&s, "usb0").rx_bps, Some(8000.0));
    }

    #[test]
    fn mean_weights_by_measured_time() {
        let mut t = Tier::new(60, 86_400, true);
        let row = |v: f32| vec![("cpu".to_string(), v)];
        t.add(T0, &row(10.0), 50.0);
        t.add(T0 + 50, &row(70.0), 10.0);
        t.add(T0 + 60, &row(0.0), 5.0);
        assert_eq!(t.series("cpu")[0], (T0, 20.0));
    }

    #[test]
    fn clock_behind_holds_then_gives_up_and_forward_jumps_are_gaps() {
        let mut s = Stats::new(5);
        let mut rx = 0;
        for k in (0..=300).step_by(5) {
            rx += 5000;
            tick_rate(&mut s, k, rx);
        }
        let before = s.series(Range::Day, "usb0.rx");
        // reboot without RTC: the clock is 2 h behind the stored data
        let back = T0 - 7200;
        let mut m = 400.0;
        for _ in 0..20 {
            rx += 5000;
            s.tick(&raw_if(vec![ifc("usb0", 4, rx, 0)]), m, back);
            m += 5.0;
        }
        assert_eq!(s.series(Range::Day, "usb0.rx"), before, "history must wait for the clock");
        assert!(s.live().ifaces[0].rx_bps.is_some(), "live values still update");
        // wand sets the clock: recording goes on, the jump is a gap, not a loop over the missing time
        s.tick(&raw_if(vec![ifc("usb0", 4, rx + 5000, 0)]), m, T0 + 86_000);
        s.tick(&raw_if(vec![ifc("usb0", 4, rx + 10_000, 0)]), m + 5.0, T0 + 86_005);
        let after = s.series(Range::Day, "usb0.rx");
        assert!(after.len() <= before.len() + 2 && after.last().unwrap().0 >= T0 + 86_000 - 60);
        // 1970 -> 2026 style jump: bounded work and memory
        s.tick(&raw_if(vec![ifc("usb0", 4, rx + 20_000, 0)]), m + 10.0, T0 + 10 * 365 * 86_400);
        assert!(s.series(Range::Month, "usb0.rx").len() <= 3);
        // a clock that was wrong in the future: after 6 h behind, the "future" rows go
        let mut s = Stats::new(5);
        tick_rate(&mut s, 0, 0);
        tick_rate(&mut s, 5, 5000);
        let mut mono = 10.0;
        let mut k = 0;
        while mono < 10.0 + 6.0 * 3600.0 + 10.0 {
            s.tick(&raw_if(vec![ifc("usb0", 4, 10_000 + k, 0)]), mono, T0 - 86_400 + k);
            mono += 60.0;
            k += 60;
        }
        assert!(s.series(Range::Recent, "usb0.rx").iter().all(|p| p.0 < T0));
        assert!(!s.series(Range::Day, "usb0.rx").is_empty());
    }

    #[test]
    fn interface_cap_evicts_the_longest_gone() {
        let mut s = Stats::new(5);
        let names: Vec<String> = (0..12).map(|i| format!("enx0000000000{i:02x}")).collect();
        for (k, n) in names.iter().enumerate() {
            let k = k as u64 * 5;
            // one adapter at a time, each plugged in for two samples
            s.tick(&raw_if(vec![ifc(n, 10 + k as u32, 0, 0)]), k as f64, T0 + k);
            s.tick(&raw_if(vec![ifc(n, 10 + k as u32, 1000, 0)]), k as f64 + 1.0, T0 + k + 1);
        }
        assert_eq!(s.if_seen.len(), sample::MAX_IFACES);
        assert!(!s.if_seen.contains_key(&names[0]) && s.if_seen.contains_key(&names[11]));
        assert!(s.tiers.iter().all(|t| t.cols.len() <= MAX_COLS));
        assert!(s.series(Range::Recent, &format!("{}.rx", names[0])).is_empty());
        assert!(!s.series(Range::Recent, &format!("{}.rx", names[11])).is_empty());
    }

    /// A store with all tiers full and every client slot used: 8 interfaces with values up to
    /// ~100 Mbit/s (worst case), or the board's usual 4 (usb0, wlan0, wlan0g, wg0) at ~1 Mbit/s.
    fn full_store(interval: u64) -> Stats {
        store(interval, 8, 98_765_432.0)
    }

    fn store(interval: u64, n_if: usize, max: f32) -> Stats {
        let mut s = Stats::new(interval);
        let ifs: Vec<String> = ["usb0", "wg0", "wlan0", "wlan0g"].iter().map(|s| s.to_string()).chain((0..4).map(|i| format!("enx00e04c6800{i:02x}"))).take(n_if).collect();
        let cols: Vec<String> = FIXED_COLS.iter().map(|s| s.to_string()).chain(ifs.iter().flat_map(|n| [format!("{n}.rx"), format!("{n}.tx")])).collect();
        for n in &ifs {
            s.if_seen.insert(n.clone(), T0);
        }
        for (i, t) in s.tiers.iter_mut().enumerate() {
            let n = t.cap as u64;
            for r in 0..n {
                let row: Vec<(String, f32)> = cols.iter().enumerate().map(|(j, c)| (c.clone(), (r * 7919 + j as u64 * 104_729) as f32 % if c.contains('.') { max } else { 100.0 })).collect();
                t.push_row(T0 - (n - r) * t.step + i as u64, &row);
            }
        }
        let obs: Vec<Obs> = (0..MAX_CLIENTS).map(|i| Obs { key: format!("aa:bb:cc:dd:{:02x}:{:02x}", i / 256, i % 256), net: "lan".into(), name: Some("x".repeat(MAX_STR)), signal: Some(-60), rx: Some(0), tx: Some(0), connected_s: Some(1) }).collect();
        for h in 0..30u64 {
            let o: Vec<Obs> = obs.iter().map(|o| Obs { rx: Some(h * 1_000_000_000), tx: Some(h * 3_000_000_000), connected_s: Some(1 + h * 3600), name: o.name.clone(), key: o.key.clone(), net: o.net.clone(), signal: o.signal }).collect();
            s.clients.update(&o, Some(3600.0), T0 + h * 3600);
        }
        s
    }

    #[test]
    fn memory_and_file_size_budget() {
        for interval in [1, 5] {
            let s = full_store(interval);
            assert!(s.tiers[1].times.len() + 3 >= s.tiers[1].cap && s.tiers[2].times.len() + 3 >= s.tiers[2].cap);
            assert!(s.tiers.iter().all(|t| t.cols.len() == MAX_COLS));
            assert_eq!(s.clients.entries.len(), MAX_CLIENTS);
            assert!(s.clients.entries.values().all(|e| e.hours.len() == 24 && e.hours.capacity() <= HOURS_KEPT + 1));
            let mem = s.approx_bytes();
            let file = s.to_json(T0).len();
            let typical = store(interval, 4, 1e6).to_json(T0).len();
            eprintln!(
                "stats: interval {interval} s: worst case (8 interfaces, {MAX_CLIENTS} clients) ~{} KiB in memory, file {} KiB; typical file {} KiB",
                mem / 1024,
                file / 1024,
                typical / 1024
            );
            assert!(mem < 512 * 1024, "{mem}");
            assert!((file as u64) < MAX_FILE_BYTES / 2, "{file}");
        }
    }

    #[test]
    fn persistence_round_trip() {
        let mut s = full_store(5);
        s.peers.update(&[Obs { key: "K=".into(), net: "vpn".into(), name: Some("phone".into()), signal: None, rx: Some(0), tx: Some(0), connected_s: None }], None, T0);
        // a partial bucket survives too
        s.tiers[2].add(T0 + 7, &[("cpu".into(), 33.0)], 5.0);
        let json = s.to_json(T0 + 100);
        let back = Stats::from_json(&json, 5).unwrap();
        for r in Range::ALL {
            for c in ["cpu", "usb0.rx", "dns_q", "temp", "enx00e04c680003.tx"] {
                let (a, b) = (s.series(r, c), back.series(r, c));
                assert_eq!(a.len(), b.len(), "{r:?} {c}");
                for (x, y) in a.iter().zip(&b) {
                    assert_eq!(x.0, y.0);
                    let tol: f32 = if c.ends_with("rx") || c.ends_with("tx") { 0.5 } else { 0.06 };
                    assert!((x.1 - y.1).abs() <= tol.max(x.1.abs() * 1e-6), "{r:?} {c}: {} vs {}", x.1, y.1);
                }
            }
        }
        // devices: names and 24 h totals are saved; the live parts (online, signal, rate) are not
        type Saved = (String, Option<String>, String, (u64, u64));
        let saved = |st: &Stats| {
            let mut v: Vec<Saved> = st.clients(T0 + 30 * 3600).into_iter().map(|r| (r.key, r.name, r.net, r.total)).collect();
            v.sort();
            v
        };
        assert_eq!(saved(&s), saved(&back));
        assert_eq!(saved(&back).len(), MAX_CLIENTS);
        assert!(saved(&back)[0].3 .0 > 0);
        assert!(back.clients(T0).iter().all(|r| !r.online && r.rate.is_none()));
        assert_eq!(back.peers(T0)[0].name.as_deref(), Some("phone"));
        assert_eq!(back.if_seen, s.if_seen);
        // another sample interval: the 10 min tier starts over, the others stay
        let other = Stats::from_json(&json, 1).unwrap();
        assert!(other.series(Range::Recent, "cpu").is_empty() && !other.series(Range::Day, "cpu").is_empty());
        // no baselines are saved: the first sample after loading is not a rate
        let mut back = back;
        back.tick(&raw_if(vec![ifc("usb0", 4, 1 << 40, 0)]), 0.0, T0 + 200);
        assert_eq!(live_if(&back, "usb0").rx_bps, None);
    }

    #[test]
    fn corrupt_or_foreign_files_are_moved_aside() {
        let d = crate::sample::tests::tmp("stats-files");
        let p = d.join("stats.json");
        // missing: fresh, no message
        let (s, msg) = load_file(&p, 5);
        assert!(msg.is_none() && s.series(Range::Day, "cpu").is_empty());
        // good file
        let mut s = Stats::new(5);
        tick_rate(&mut s, 0, 0);
        tick_rate(&mut s, 5, 5000);
        crate::pending::write_atomic(&p, &s.to_json(T0 + 5), 0o600).unwrap();
        let (l, msg) = load_file(&p, 5);
        assert!(msg.is_none() && !l.series(Range::Recent, "usb0.rx").is_empty());
        let good = std::fs::read(&p).unwrap();
        let text = String::from_utf8(good.clone()).unwrap();
        let bad_cases: Vec<Vec<u8>> = vec![
            b"{not json".to_vec(),
            good[..good.len() / 2].to_vec(),
            text.replacen("\"version\":1", "\"version\":99", 1).into_bytes(),
            text.replacen("\"cols\":{", "\"cols\":{\"evil<script>.rx\":[1],", 1).into_bytes(),
            text.replacen("\"times\":[", "\"times\":[99999999999,", 1).into_bytes(),
            vec![b' '; (MAX_FILE_BYTES + 1) as usize],
        ];
        for (i, b) in bad_cases.into_iter().enumerate() {
            std::fs::write(&p, &b).unwrap();
            let (s, msg) = load_file(&p, 5);
            let msg = msg.unwrap_or_else(|| panic!("case {i} loaded"));
            assert!(msg.contains("corrupt"), "{msg}");
            assert!(!p.exists() && d.join("stats.json.corrupt").exists(), "case {i}");
            assert!(s.series(Range::Recent, "usb0.rx").is_empty());
        }
        // unknown extra fields are fine (a newer rweb adding something)
        std::fs::write(&p, text.replacen("{", "{\"future\":[1,2],", 1)).unwrap();
        assert!(load_file(&p, 5).1.is_none());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn wan_now_prefers_wands_active_uplink() {
        let mut s = Stats::new(5);
        let r = |a: u64, wan: Option<&str>| Raw { ifaces: vec![ifc("enx00e04c680123", 5, a, a / 2), ifc("usb0", 4, a * 2, a)], wan_active: wan.map(str::to_string), ..Default::default() };
        s.tick(&r(0, None), 0.0, T0);
        assert_eq!(s.wan_now(), None);
        s.tick(&r(1000, None), 1.0, T0 + 1);
        assert_eq!(s.wan_now().unwrap().iface, "enx00e04c680123");
        s.tick(&r(2000, Some("usb0")), 2.0, T0 + 2);
        assert_eq!(s.wan_now(), Some(WanNow { iface: "usb0".into(), down_bps: 16_000.0, up_bps: 8000.0 }));
    }
}
