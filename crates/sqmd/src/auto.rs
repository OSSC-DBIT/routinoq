//! Automatic rates (`auto = true`): finds the rate the line can carry right now, from pings sent
//! while the line is busy. The idea is OpenWrt's cake-autorate; the rules here are simpler.
//!
//! - **Raise** a direction while it is nearly full and the pings are as fast as on a quiet line:
//!   quickly in unknown territory, slowly around the speed the line had when it was last full.
//! - **Cut** a direction when the pings slow down while it is busy: the more delay, the deeper the
//!   cut, measured from what really got through. How fast the queue then drains tells the speed of
//!   the line: up to there the rate climbs quickly, from there slowly.
//! - **Did it help?** A cut that does not shorten the delay is undone after a few seconds: then the
//!   other direction is tried, or the delay is not ours (someone else fills the line).
//! - **Quiet line:** never raise. Long after the last traffic, drift down to the configured rate.
//! - **No answers is not delay.** A lost ping says nothing; without any answers the rates stay.
//!
//! This file has no clock, sockets or netlink: the daemon hands in times, byte counters and
//! round-trip times and gets rates back, so the tests run it against a simulated line.
//!
//! A round trip does not tell which direction is slow: the full ones are cut first (both, when both
//! are full), else the one in use the most. Pings do not cross the router's own Wi-Fi: a full Wi-Fi is not seen here, which
//! is why the highest rate is a setting.

use std::collections::VecDeque;

/// How often to look while the line is busy, and while it is quiet.
pub const TICK_BUSY_MS: u64 = 200;
pub const TICK_QUIET_MS: u64 = 1000;
/// How often to ping every address while the line is busy, and while it is quiet (only to know
/// what the round trip is without load).
pub const PING_BUSY_MS: u64 = 250;
pub const PING_QUIET_MS: u64 = 10_000;

/// Throughput is measured over about this long.
const WINDOW_MS: u64 = 600;
/// A direction using this share of its rate makes the line busy...
const BUSY_LOAD: f64 = 0.2;
/// ...or this much, kbit/s: 3 Mbit/s can fill a line that is far slower than its rate...
const BUSY_KBIT: f64 = 1000.0;
/// ...and it stays busy this long after the last such moment.
const BUSY_FOR_MS: u64 = 10_000;
/// Share of the rate in use above which a direction may be raised / is surely to blame for a delay.
const RAISE_LOAD: f64 = 0.75;
const CUT_LOAD: f64 = 0.5;
/// It is to blame this long after it was that full, too: when the line drops to a third, only a
/// third of the rate arrives, and that looks like little use.
const BLAME_FOR_MS: u64 = 5000;
/// Growth per second: in unknown territory (doubles in about 5 s), and near the last cut.
const GROW_FAST: f64 = 0.16;
const GROW_SLOW: f64 = 0.005;
/// Near the last cut, when the one before it was somewhere else: that may not be the line's speed.
const GROW_UNSURE: f64 = 0.02;
/// Two cuts within this factor are about the same place.
const SAME_PLACE: f64 = 1.2;
/// The pings are as fast as without load below this share of the delay that counts as a full line.
const CLEAR: f64 = 0.7;
/// "Near the last cut": this range around the speed of the line seen then.
const NEAR_LOW: f64 = 0.9;
const NEAR_HIGH: f64 = 1.05;
/// Drift towards the configured rate: starts after this much quiet, at this share per second.
const DRIFT_AFTER_MS: u64 = 300_000;
const DRIFT: f64 = 0.005;
/// An address counts while its last answer is at most this old.
const LIVE_MS: u64 = 2000;
/// After a cut the old queue still has to drain. While the delay falls by this much per ms, looked
/// at over this long, the cut was deep enough and nothing more is cut.
const DRAIN_MS: u64 = 500;
const DRAIN_RATE: f64 = 0.05;
/// While the line is busy an answer raises the usual round trip by at most this, ms.
const BASE_UP_MS: f64 = 0.03;
/// A cut has this long to help, plus this many times the highest delay (with 5 s of queue every answer
/// is 5 s old), then as long again and again while it does: the delay must be down to this share, or be
/// going down as fast as a queue that drains (DRAIN_RATE).
const TRIAL_MS: u64 = 5000;
const TRIAL_DELAYS: f64 = 3.0;
const HELPED: f64 = 0.7;
/// Not blamed again for this long after cutting it did not help (or until the delay is gone).
const INNOCENT_MS: u64 = 60_000;
/// Smaller changes than this share are not worth a request to the kernel.
const WORTH_IT: f64 = 0.005;
/// One full-size packet with its Ethernet header, in bits.
const PACKET_BITS: f64 = 12_112.0;

/// What one direction may be set to, kbit/s.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Bounds {
    pub start: u64,
    pub min: u64,
    pub max: u64,
}

/// One shaped direction.
#[derive(Clone, Debug)]
pub struct Dir {
    pub bounds: Bounds,
    /// the rate wanted now
    want: f64,
    /// the rate last handed out
    out: u64,
    /// what got through, kbit/s
    through: f64,
    /// the mean rate over the same time (while the rate climbs, the newest one was never in use)
    over: f64,
    /// the speed of the line when it was last full
    ceiling: Option<f64>,
    /// what got through at the last cut, and whether that was about the same as at the one before
    last_cut: Option<f64>,
    sure: bool,
    /// when it last used more than CUT_LOAD of its rate
    full: Option<u64>,
    /// `want` and `ceiling` from before the cuts that are on trial. Never more than a rate at which
    /// the queue was seen to drain: that is `drained`, until the trial ends.
    before: Option<(f64, Option<f64>)>,
    drained: Option<f64>,
    /// cutting it did not help: not blamed until then
    innocent_until: u64,
    /// cuts since the start
    pub cuts: u64,
}

impl Dir {
    fn new(bounds: Bounds) -> Dir {
        Dir { bounds, want: bounds.start as f64, out: bounds.start, through: 0.0, over: bounds.start as f64, ceiling: None, last_cut: None, sure: false, full: None, before: None, drained: None, innocent_until: 0, cuts: 0 }
    }
    fn load(&self) -> f64 {
        self.through / self.over.max(1.0)
    }
    fn in_use(&self) -> bool {
        self.load() >= BUSY_LOAD || self.through >= BUSY_KBIT
    }
    fn set(&mut self, kbit: f64) {
        self.want = kbit.clamp(self.bounds.min as f64, self.bounds.max as f64);
    }
    fn raise(&mut self, dt_s: f64) {
        // (what gets through is compared, not the rate: real traffic fills only 80 % of it at times)
        let used = self.through.min(self.want);
        let grow = match self.ceiling {
            Some(c) if used > c * NEAR_HIGH => {
                self.ceiling = None; // the line carries more than it did then
                GROW_FAST
            }
            Some(c) if used >= c * NEAR_LOW => if self.sure { GROW_SLOW } else { GROW_UNSURE },
            _ => GROW_FAST,
        };
        self.set(self.want * (1.0 + grow * dt_s));
    }
    /// The queue drains, and the delay falls by `fall` ms per ms: that tells the speed of the line. (An
    /// answer comes later the longer it waited, so `fall` is (line - used) / used.)
    fn drains(&mut self, fall: f64) {
        self.drained.get_or_insert(self.want);
        if self.load() >= RAISE_LOAD {
            let used = self.through.min(self.want);
            let line = (used * (1.0 + fall)).min(self.last_cut.unwrap_or(f64::INFINITY)).max(used);
            self.ceiling = Some(line);
        }
    }
    fn cut(&mut self, share: f64) {
        let through = self.through.min(self.want);
        self.before.get_or_insert((self.want, self.ceiling));
        self.sure = self.last_cut.is_some_and(|c| through < c * SAME_PLACE && c < through * SAME_PLACE);
        self.last_cut = Some(through);
        self.ceiling = Some(through); // a first guess, until the queue drains
        self.set(through * share);
        self.cuts += 1;
    }
    /// The rate to set now, when it differs enough from the one in place.
    fn take(&mut self) -> Option<u64> {
        let k = self.want.round() as u64;
        let at_bound = [self.bounds.min, self.bounds.start, self.bounds.max].contains(&k);
        let far = (self.want - self.out as f64).abs() >= self.out as f64 * WORTH_IT;
        if k == self.out || !(far || at_bound) {
            return None;
        }
        self.out = k;
        Some(k)
    }
    /// The rate in place, kbit/s.
    pub fn kbit(&self) -> u64 {
        self.out
    }
}

/// One address that answers pings.
#[derive(Clone, Debug, Default)]
struct Target {
    /// round trip without load, ms
    base: Option<f64>,
    /// the last two answers that count, in the order they came
    last: VecDeque<Answer>,
}

#[derive(Clone, Copy, Debug)]
struct Answer {
    came: u64,
    sent: u64,
    /// above `base`, ms
    delay: f64,
}

impl Target {
    /// The line was stuck and lets go: answers to pings sent one after the other come all at once, each
    /// less late than the one before. That is no queue, and the next answer may be in time.
    fn let_go(&self) -> bool {
        let (Some(a), Some(b)) = (self.last.front(), self.last.back()) else { return false };
        b.sent > a.sent && a.delay - b.delay > (b.sent - a.sent) as f64 * 0.5
    }
}

/// The WAN's byte counters at one time, and the rates in place from then on.
#[derive(Clone, Copy, Debug)]
struct Count {
    at: u64,
    received: u64,
    sent: u64,
    download: f64,
    upload: f64,
}

/// Rates to set, each only when it changed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub download: Option<u64>,
    pub upload: Option<u64>,
    /// the delay that caused a cut, ms
    pub cut_ms: Option<u32>,
}

/// Where the line stands with its delay.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Queue {
    /// no delay worth a cut
    Short,
    /// cut; no word yet about the new rate
    Cut,
    /// cut, and this was the delay at that time
    Draining(u64, f64),
}

#[derive(Clone, Debug)]
pub struct Auto {
    pub download: Option<Dir>,
    pub upload: Option<Dir>,
    delay_ms: f64,
    targets: Vec<Target>,
    counters: VecDeque<Count>,
    /// when the last answer came
    heard: u64,
    /// answers to pings sent before this do not count: they waited in the queue of the old rate
    fresh_from: u64,
    queue: Queue,
    /// since when there are cuts that did not end the delay yet, and the highest delay since
    trial: Option<(u64, f64)>,
    /// how often cuts were undone
    undone: u64,
    busy_until: u64,
    busy_since: Option<u64>,
    last_busy: u64,
    last_tick: Option<u64>,
}

impl Auto {
    /// `None` for a direction that is not shaped. `delay_ms`: the extra delay that counts as a
    /// full line.
    pub fn new(now: u64, download: Option<Bounds>, upload: Option<Bounds>, targets: usize, delay_ms: u32) -> Auto {
        Auto {
            download: download.map(Dir::new),
            upload: upload.map(Dir::new),
            delay_ms: f64::from(delay_ms),
            targets: vec![Target::default(); targets],
            counters: VecDeque::new(),
            heard: now,
            fresh_from: now,
            queue: Queue::Short,
            trial: None,
            undone: 0,
            busy_until: 0,
            busy_since: None,
            last_busy: now,
            last_tick: None,
        }
    }

    pub fn busy(&self, now: u64) -> bool {
        now < self.busy_until
    }

    /// The WAN's byte counters (with what the shaper adds per packet). One that went backwards (interface re-created) starts afresh.
    pub fn counters(&mut self, now: u64, received: u64, sent: u64) {
        if self.counters.back().is_some_and(|c| received < c.received || sent < c.sent || now < c.at) {
            self.counters.clear();
        }
        let rate = |d: &Option<Dir>| d.as_ref().map_or(0.0, |d| d.want);
        self.counters.push_back(Count { at: now, received, sent, download: rate(&self.download), upload: rate(&self.upload) });
        while self.counters.len() > 2 && now - self.counters[1].at >= WINDOW_MS {
            self.counters.pop_front();
        }
        let (Some(&a), Some(&b)) = (self.counters.front(), self.counters.back()) else { return };
        let ms = (b.at - a.at) as f64;
        let kbit = |bytes: u64| if ms > 0.0 { bytes as f64 * 8.0 / ms } else { 0.0 };
        // each count's rate was in place until the next one
        let mean = |f: fn(&Count) -> f64| {
            let sum: f64 = self.counters.iter().zip(self.counters.iter().skip(1)).map(|(x, y)| f(x) * (y.at - x.at) as f64).sum();
            if ms > 0.0 { sum / ms } else { f(&b) }
        };
        let (down, up) = (mean(|c| c.download), mean(|c| c.upload));
        if let Some(d) = &mut self.download {
            (d.through, d.over) = (kbit(b.received - a.received), down);
        }
        if let Some(d) = &mut self.upload {
            (d.through, d.over) = (kbit(b.sent - a.sent), up);
        }
    }

    /// An answer to a ping: from which address, when that ping was sent, and its round trip.
    pub fn answer(&mut self, now: u64, target: usize, sent: u64, rtt_ms: f64) {
        let busy = self.busy(now);
        self.heard = now;
        let Some(t) = self.targets.get_mut(target) else { return };
        let base = *t.base.get_or_insert(rtt_ms);
        // down at once (nothing is faster than the empty line), up slowly, and hardly while busy
        let more = rtt_ms - base;
        t.base = Some(base + if more < 0.0 { 0.9 * more } else if busy { (0.001 * more).min(BASE_UP_MS) } else { 0.1 * more });
        if sent >= self.fresh_from {
            t.last.push_back(Answer { came: now, sent, delay: (rtt_ms - base).max(0.0) });
            while t.last.len() > 2 {
                t.last.pop_front();
            }
        }
    }

    /// Extra delay now, as most addresses see it: (lower, upper) median over the addresses that
    /// answer. Each counts with the better of its last two answers, so one slow answer is nothing.
    fn delay(&self, now: u64) -> Option<(f64, f64)> {
        let mut d: Vec<f64> = self
            .targets
            .iter()
            .filter(|t| t.last.len() == 2 && t.last.back().is_some_and(|l| now.saturating_sub(l.came) <= LIVE_MS))
            .map(|t| (t.last.iter().map(|l| l.delay).fold(f64::INFINITY, f64::min), t.let_go()))
            .filter(|(ms, let_go)| !let_go || *ms <= self.limit_ms())
            .map(|(ms, _)| ms)
            .collect();
        if d.is_empty() {
            return None;
        }
        d.sort_by(f64::total_cmp);
        Some((d[(d.len() - 1) / 2], d[d.len() / 2]))
    }

    /// Extra delay in ms for the status file; None without enough answers.
    pub fn delay_now(&self, now: u64) -> Option<f64> {
        self.delay(now).map(|(_, hi)| hi)
    }

    /// What the last look saw, for the debug log.
    pub fn seen(&self, now: u64) -> String {
        let dir = |d: &Option<Dir>| d.as_ref().map_or("-".into(), |d| format!("{:.0} of {:.0} kbit/s ({:.0} %)", d.through, d.want, d.load() * 100.0));
        let base: Vec<String> = self.targets.iter().map(|t| t.base.map_or("-".into(), |b| format!("{b:.1}"))).collect();
        format!("download {}, upload {}, extra delay {:.1?} (limit {:.0}), without load {}, cuts undone {}", dir(&self.download), dir(&self.upload), self.delay(now), self.limit_ms(), base.join("/"), self.undone)
    }

    /// The usual round trip without load, ms (the fastest address).
    pub fn base_rtt(&self) -> Option<f64> {
        self.targets.iter().filter_map(|t| t.base).min_by(f64::total_cmp)
    }

    /// Busy for a while and nothing answers: the rates stay where they are.
    pub fn unanswered(&self, now: u64) -> bool {
        self.busy(now) && self.busy_since.is_some_and(|t| now - t.max(self.heard) >= LIVE_MS + 1000)
    }

    /// The extra delay that counts as a full line: the setting, plus the time one full packet takes
    /// at the lowest rate in place (much on a very slow line).
    fn limit_ms(&self) -> f64 {
        let slowest = [&self.download, &self.upload].into_iter().flatten().map(|d| d.want).fold(f64::INFINITY, f64::min);
        self.delay_ms + PACKET_BITS / slowest.max(1.0)
    }

    fn new_pings_only(&mut self, now: u64) {
        self.fresh_from = now;
        for t in &mut self.targets {
            t.last.clear();
        }
    }

    /// Is it time to cut (again)? The delay `ms` is over the limit.
    fn cut_now(&mut self, now: u64, ms: f64) -> bool {
        match self.queue {
            Queue::Short => true,
            Queue::Cut => {
                self.queue = Queue::Draining(now, ms);
                false
            }
            Queue::Draining(t, _) if now - t < DRAIN_MS => false,
            Queue::Draining(t, was) if ms <= was - (now - t) as f64 * DRAIN_RATE => {
                self.queue = Queue::Draining(now, ms);
                let fall = (was - ms) / (now - t) as f64;
                for d in [&mut self.download, &mut self.upload].into_iter().flatten().filter(|d| d.before.is_some()) {
                    d.drains(fall);
                }
                false
            }
            Queue::Draining(..) => true,
        }
    }

    /// Cuts so far have had their time and the delay is as long as ever: they were not the cause.
    fn undo_useless_cuts(&mut self, now: u64, ms: f64) {
        let Some((since, highest)) = &mut self.trial else { return };
        *highest = highest.max(ms);
        if now - *since < TRIAL_MS + (*highest * TRIAL_DELAYS) as u64 {
            return;
        }
        if ms <= *highest * HELPED || *highest - ms >= (now - *since) as f64 * DRAIN_RATE {
            self.trial = Some((now, ms));
            for d in [&mut self.download, &mut self.upload].into_iter().flatten() {
                if d.before.is_some() {
                    d.before = Some((d.drained.take().unwrap_or(d.want), d.ceiling));
                }
            }
            return;
        }
        self.trial = None;
        self.undone += 1;
        self.queue = Queue::Short;
        for d in [&mut self.download, &mut self.upload].into_iter().flatten() {
            d.drained = None;
            if let Some((want, ceiling)) = d.before.take() {
                (d.want, d.ceiling, d.innocent_until) = (want, ceiling, now + INNOCENT_MS);
            }
        }
    }

    /// Decide. Call after `counters`, every TICK_BUSY_MS or TICK_QUIET_MS.
    pub fn tick(&mut self, now: u64) -> Change {
        let dt = now.saturating_sub(self.last_tick.unwrap_or(now)).min(TICK_QUIET_MS) as f64 / 1000.0;
        self.last_tick = Some(now);
        if [&self.download, &self.upload].into_iter().flatten().any(|d| d.load() >= BUSY_LOAD) {
            self.last_busy = now;
        }
        if [&self.download, &self.upload].into_iter().flatten().any(Dir::in_use) {
            self.busy_until = now + BUSY_FOR_MS;
            self.busy_since.get_or_insert(now);
        } else if now >= self.busy_until {
            self.busy_since = None;
        }
        let (limit, delay) = (self.limit_ms(), self.delay(now));
        let slow = delay.map(|(lo, _)| lo).filter(|lo| *lo > limit);
        let clear = delay.is_some_and(|(_, hi)| hi < limit * CLEAR);
        if let Some(ms) = slow {
            self.undo_useless_cuts(now, ms);
        }
        let cut = slow.filter(|ms| self.cut_now(now, *ms));
        if delay.is_some() && slow.is_none() {
            self.queue = Queue::Short;
            self.trial = None;
            for d in [&mut self.download, &mut self.upload].into_iter().flatten() {
                (d.before, d.drained) = (None, None);
                if clear {
                    d.innocent_until = 0;
                }
            }
        }
        for d in [&mut self.download, &mut self.upload].into_iter().flatten() {
            if d.load() >= CUT_LOAD {
                d.full = Some(now);
            }
        }
        // to blame: what is (or just was) full; else the direction in use the most, for a line that
        // was much slower than the rate from the start
        let full = |d: &Dir| d.full.is_some_and(|t| now - t <= BLAME_FOR_MS);
        let dirs = || [&self.download, &self.upload].into_iter().flatten().filter(|d| now >= d.innocent_until);
        let top = dirs().filter(|d| d.in_use()).map(Dir::load).fold(f64::INFINITY, |a, b| if a.is_finite() { a.max(b) } else { b });
        let any_full = dirs().any(full);
        let mut cut_ms = None;
        for d in [&mut self.download, &mut self.upload].into_iter().flatten() {
            if let Some(ms) = cut {
                if now >= d.innocent_until && d.want > d.bounds.min as f64 && if any_full { full(d) } else { d.load() >= top } {
                    let share = if ms > 10.0 * limit {
                        0.5
                    } else if ms > 3.0 * limit {
                        0.75
                    } else {
                        0.9
                    };
                    d.cut(share);
                    cut_ms = Some(ms.min(1e6) as u32);
                }
            } else if clear && d.load() >= RAISE_LOAD {
                d.raise(dt);
            }
            if now.saturating_sub(self.last_busy) >= DRIFT_AFTER_MS && d.want > d.bounds.start as f64 {
                d.set((d.want * (1.0 - DRIFT * dt)).max(d.bounds.start as f64));
            }
        }
        if cut_ms.is_some() {
            // judge the new rate by new pings only
            self.queue = Queue::Cut;
            self.trial.get_or_insert((now, 0.0));
            self.new_pings_only(now);
        }
        Change { download: self.download.as_mut().and_then(Dir::take), upload: self.upload.as_mut().and_then(Dir::take), cut_ms }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOWN: Bounds = Bounds { start: 79_000, min: 1000, max: 250_000 };
    const UP: Bounds = Bounds { start: 216_000, min: 1000, max: 250_000 };

    /// One direction of a line: a queue in front of a fixed speed.
    #[derive(Clone, Copy)]
    struct Pipe {
        /// kbit/s; 0 = dead
        speed: f64,
        /// what the devices want, kbit/s (they get at most the shaped rate)
        demand: f64,
        /// kbit waiting
        queue: f64,
        /// kbit that fit in the queue
        room: f64,
        /// bytes through so far, as the router's interface counts them
        bytes: f64,
        /// the share of the rate that real TCP reaches
        fill: f64,
    }
    impl Pipe {
        fn new(speed: f64, demand: f64) -> Pipe {
            Pipe { speed, demand, queue: 0.0, room: speed * 2.0, bytes: 0.0, fill: 1.0 }
        }
        /// 10 ms. `ours`: the router counts what it sends (upload), not what arrives.
        fn step(&mut self, shaped: u64, ours: bool) {
            let offered = self.demand.min(shaped as f64 * self.fill) * 0.01;
            let sent = (self.queue + offered).min(self.speed * 0.01);
            // the queue is full: TCP sends only as much as the line takes (home line, 2026-12-31)
            let taken = offered.min(self.room - self.queue + sent).max(0.0);
            self.queue += taken - sent;
            self.bytes += if ours { taken } else { sent } * 1000.0 / 8.0;
        }
        /// the line changes: still room for 2 s of traffic
        fn becomes(&mut self, speed: f64) {
            (self.speed, self.room) = (speed, speed * 2.0);
        }
        fn wait_ms(&self) -> f64 {
            if self.speed > 0.0 { self.queue / self.speed * 1000.0 } else { f64::INFINITY }
        }
    }

    struct Sim {
        a: Auto,
        down: Pipe,
        up: Pipe,
        now: u64,
        /// extra round trip of each address at a given time; None = no answer
        extra: fn(usize, u64) -> Option<f64>,
        flying: Vec<(u64, usize, u64, f64)>,
        next_tick: u64,
        next_ping: u64,
        /// (time, download rate, extra delay) every tick
        log: Vec<(u64, u64, f64)>,
        up_log: Vec<(u64, u64)>,
        /// every so many ms nothing gets through for so long (Wi-Fi on the way, seen 2026-12-31)
        hiccup: Option<(u64, u64)>,
    }
    impl Sim {
        fn new(down: Pipe, up: Pipe) -> Sim {
            Sim { a: Auto::new(0, Some(DOWN), Some(UP), 3, 30), down, up, now: 0, extra: |_, _| Some(0.0), flying: Vec::new(), next_tick: 0, next_ping: 0, log: Vec::new(), up_log: Vec::new(), hiccup: None }
        }
        fn rates(&self) -> (u64, u64) {
            (self.a.download.as_ref().unwrap().kbit(), self.a.upload.as_ref().unwrap().kbit())
        }
        fn run(&mut self, seconds: u64) {
            let end = self.now + seconds * 1000;
            while self.now < end {
                let (d, u) = self.rates();
                let stuck = self.hiccup.map_or(0, |(every, long)| long.saturating_sub(self.now % every));
                let speeds = (self.down.speed, self.up.speed);
                if stuck > 0 {
                    (self.down.speed, self.up.speed) = (0.0, 0.0);
                }
                self.down.step(d, false);
                self.up.step(u, true);
                (self.down.speed, self.up.speed) = speeds;
                self.now += 10;
                let now = self.now;
                if now >= self.next_ping {
                    for i in 0..3 {
                        let wait = self.down.wait_ms() + self.up.wait_ms() + stuck as f64;
                        if let (Some(x), true) = ((self.extra)(i, now), wait.is_finite()) {
                            let rtt = 4.0 + i as f64 * 8.0 + (now % 70) as f64 / 35.0 + wait + x;
                            self.flying.push((now + rtt as u64, i, now, rtt));
                        }
                    }
                    self.next_ping = now + if self.a.busy(now) { PING_BUSY_MS } else { PING_QUIET_MS };
                }
                let (landed, flying): (Vec<_>, Vec<_>) = std::mem::take(&mut self.flying).into_iter().partition(|f| f.0 <= now);
                self.flying = flying;
                for (_, i, sent, rtt) in landed {
                    self.a.answer(now, i, sent, rtt);
                }
                if now >= self.next_tick {
                    self.a.counters(now, self.down.bytes as u64, self.up.bytes as u64);
                    let was_busy = self.a.busy(now);
                    self.a.tick(now);
                    if !was_busy && self.a.busy(now) {
                        self.next_ping = now;
                    }
                    self.next_tick = now + if self.a.busy(now) { TICK_BUSY_MS } else { TICK_QUIET_MS };
                    let (d, u) = self.rates();
                    assert!((DOWN.min..=DOWN.max).contains(&d) && (UP.min..=UP.max).contains(&u), "{d} {u}");
                    self.up_log.push((now, u));
                    self.log.push((now, d, self.down.wait_ms() + self.up.wait_ms()));
                }
            }
        }
        /// (mean download rate, share of the time with more than `ms` of extra delay) since `from`
        fn since(&self, from: u64, ms: f64) -> (f64, f64) {
            let v: Vec<_> = self.log.iter().filter(|l| l.0 >= from).collect();
            let n = v.len() as f64;
            (v.iter().map(|l| l.1 as f64).sum::<f64>() / n, v.iter().filter(|l| l.2 > ms).count() as f64 / n)
        }
    }

    const MORE: f64 = 1e6;

    #[test]
    fn a_fast_line_is_used_up_to_the_highest_rate() {
        // the club today: 920 Mbit/s behind a limit of 79
        let mut s = Sim::new(Pipe::new(920_000.0, MORE), Pipe::new(890_000.0, 1000.0));
        s.run(5);
        assert!(s.rates().0 > 100_000, "{:?}", s.rates());
        s.run(10);
        assert_eq!(s.rates(), (250_000, UP.start), "only the direction in use is raised");
        s.run(600);
        assert_eq!((s.rates(), s.a.download.as_ref().unwrap().cuts), ((250_000, UP.start), 0));
    }

    #[test]
    fn traffic_that_does_not_quite_fill_the_rate() {
        // measured on a real kernel 2026-12-31: TCP reaches 80 to 85 % of a rate that climbs
        let mut s = Sim::new(Pipe::new(920_000.0, MORE), Pipe::new(890_000.0, 1000.0));
        s.down.fill = 0.8;
        s.run(12);
        assert_eq!(s.rates().0, 250_000);
        s.down.becomes(85_000.0);
        s.run(30);
        let t = s.now;
        s.run(120);
        let (mean, slow) = s.since(t, 60.0);
        assert!((75_000.0..=115_000.0).contains(&mean) && slow < 0.02, "{mean} {slow}");
        // half full proves nothing
        let mut s = Sim::new(Pipe::new(920_000.0, 45_000.0), Pipe::new(890_000.0, 1000.0));
        s.run(60);
        assert_eq!(s.rates().0, DOWN.start);
    }

    #[test]
    fn a_line_that_gets_slow_is_followed_down_and_up_again() {
        let mut s = Sim::new(Pipe::new(920_000.0, MORE), Pipe::new(890_000.0, 1000.0));
        s.run(20);
        s.down.becomes(85_000.0); // the college line of December
        s.run(15);
        let t = s.now;
        assert!((55_000..=90_000).contains(&s.rates().0), "{:?}", s.rates());
        s.run(300);
        let (mean, slow) = s.since(t, 60.0);
        assert!(mean > 85_000.0 * 0.85 && mean < 85_000.0 * 1.03, "mean {mean}");
        assert!(slow < 0.02, "more than 60 ms of extra delay for {:.1} % of the time", slow * 100.0);
        s.down.becomes(920_000.0);
        s.run(60);
        assert_eq!(s.rates().0, 250_000);
    }

    #[test]
    fn uploads_that_the_line_cannot_carry() {
        let mut s = Sim::new(Pipe::new(300_000.0, 500.0), Pipe::new(30_000.0, MORE));
        s.run(30);
        let t = s.now;
        s.run(200);
        let up = s.rates().1;
        assert!((22_000..=32_000).contains(&up), "{up}");
        assert!(s.since(t, 80.0).1 < 0.05, "{:?}", s.since(t, 80.0));
        assert_eq!(s.rates().0, DOWN.start, "the quiet direction is left alone");
    }

    #[test]
    fn the_home_line_with_the_rates_of_the_club() {
        // measured 2026-12-31: 3 Mbit/s up behind a limit of 216, pings 300 to 890 ms during an upload
        for down_demand in [100.0, 10_000.0, MORE] {
            let mut s = Sim::new(Pipe::new(105_000.0, down_demand), Pipe::new(3300.0, MORE));
            s.up.room = 3300.0 * 0.9;
            s.run(40);
            let t = s.now;
            assert!((2000..=3500).contains(&s.rates().1), "{down_demand}: {:?}", s.rates());
            s.run(200);
            assert!(s.since(t, 100.0).1 < 0.05, "{down_demand}: {:?}", s.since(t, 100.0));
            assert!((2000..=3500).contains(&s.rates().1), "{down_demand}: {:?}", s.rates());
            assert!(s.rates().0 >= 75_000, "{down_demand}: downloads are not the cause: {:?}", s.rates());
        }
    }

    #[test]
    fn a_slower_line_that_also_answers_later_stays_found() {
        // the line drops and from then on every round trip is a little over the limit, whatever is cut
        for more in [(|_, t| Some(if t < 30_000 { 0.0 } else { 38.0 })) as fn(usize, u64) -> Option<f64>, |_, t| Some(if t < 30_000 { 0.0 } else { 70.0 })] {
            let mut s = Sim::new(Pipe::new(920_000.0, MORE), Pipe::new(890_000.0, 1000.0));
            s.extra = more;
            s.run(30);
            s.down.becomes(85_000.0);
            s.run(10);
            let t = s.now;
            s.run(120);
            let highest = s.log.iter().filter(|l| l.0 > t).map(|l| l.1).max().unwrap();
            assert!(highest < 94_000, "back up to {highest}");
            // (the 2 s of queue from the drop itself take 20 s to drain)
            assert!(s.since(t + 15_000, 60.0).1 < 0.05 && s.since(t, 0.0).0 > 30_000.0, "{:?}", s.since(t + 15_000, 60.0));
        }
    }

    #[test]
    fn real_drops_are_never_undone() {
        let mut bad = Vec::new();
        for upload in [false, true] {
            for room_s in [0.2, 1.0, 5.0] {
                for speed in [200_000.0, 85_000.0, 20_000.0] {
                    let (idle, full) = (Pipe::new(920_000.0, 1000.0), Pipe::new(920_000.0, MORE));
                    let mut s = if upload { Sim::new(idle, full) } else { Sim::new(full, idle) };
                    s.run(20);
                    let p = if upload { &mut s.up } else { &mut s.down };
                    (p.speed, p.room) = (speed, speed * room_s);
                    s.run(30); // 5 s of queue have to drain
                    let t = s.now;
                    s.run(60);
                    let r = if upload { s.rates().1 } else { s.rates().0 } as f64;
                    if s.a.undone > 0 || r > speed * 1.1 || r < speed * 0.6 || s.since(t, 100.0).1 > 0.05 {
                        bad.push(format!("upload {upload}, queue {room_s} s, 250 -> {speed}: undone {}, rate {r}, over 100 ms {:.2}", s.a.undone, s.since(t, 100.0).1));
                    }
                }
            }
        }
        assert!(bad.is_empty(), "{bad:#?}");
    }

    /// The home line, 2026-12-31: 5.7 Mbit/s up, uneven pings, stuck for half a second now and then.
    fn home(down_demand: f64, up_demand: f64) -> Sim {
        let mut s = Sim::new(Pipe::new(90_000.0, down_demand), Pipe::new(5700.0, up_demand));
        s.up.room = 5700.0;
        s.extra = |i, t| Some(((t / 10).wrapping_mul(2_654_435_761) >> 7) as f64 % [30.0, 28.0, 60.0][i]);
        s.hiccup = Some((17_000, 550));
        s
    }

    #[test]
    fn a_home_line_with_hiccups_is_used_well() {
        let mut s = home(100.0, MORE);
        s.run(25);
        let t = s.now;
        s.run(180);
        let up: Vec<f64> = s.up_log.iter().filter(|l| l.0 > t).map(|l| l.1 as f64).collect();
        let mean = up.iter().sum::<f64>() / up.len() as f64;
        assert!(mean > 5700.0 * 0.75 && mean < 5700.0 * 1.05, "mean {mean}, cuts {}", s.a.upload.as_ref().unwrap().cuts);
        assert!(s.since(t, 150.0).1 < 0.1, "{:?}", s.since(t, 150.0));
    }

    /// Pings of the home line at rest, one every 0.2 s: 6.6 s that nobody here caused (2026-12-31).
    const SPELL: [u16; 33] = [518, 542, 339, 511, 528, 445, 557, 593, 390, 599, 613, 528, 508, 401, 369, 505, 555, 528, 512, 499, 666, 682, 746, 640, 652, 654, 669, 699, 647, 564, 508, 460, 255];

    #[test]
    fn somebody_else_fills_the_home_line_now_and_then() {
        // the recorded spell every 50 s, whatever the router does; with it, only 0.7 Mbit/s get through
        let mut s = home(100.0, MORE);
        s.extra = |i, t| Some(SPELL.get((t % 50_000) as usize / 200).map_or(((t / 10).wrapping_mul(2_654_435_761) >> 7) as f64 % [30.0, 28.0, 60.0][i], |ms| f64::from(*ms)));
        s.run(50);
        let t = s.now;
        for _ in 0..4 {
            (s.up.speed, s.up.room) = (700.0, 700.0);
            s.run(7);
            (s.up.speed, s.up.room) = (5700.0, 5700.0);
            s.run(43);
        }
        let up: Vec<f64> = s.up_log.iter().filter(|l| l.0 > t).map(|l| l.1 as f64).collect();
        let mean = up.iter().sum::<f64>() / up.len() as f64;
        assert!(mean > 5700.0 * 0.65 && mean < 5700.0 * 1.05, "mean {mean}");
        // (14 % is the spell itself: the lowest rate is more than the line then carries. The rest: hiccups)
        assert!(s.since(t, 150.0).1 < 0.25, "{:?}", s.since(t, 150.0));
    }

    #[test]
    fn a_hiccup_when_the_traffic_ends_is_no_reason_to_cut() {
        let mut s = home(MORE, 1000.0);
        s.run(17 * 3 - 1);
        let before = s.rates().0;
        s.down.demand = 0.0; // a second before the next hiccup
        s.run(30);
        assert!(s.rates().0 as f64 > before as f64 * 0.85, "{before} {:?}", s.rates());
    }

    #[test]
    fn a_line_with_uneven_pings() {
        // the home line at rest, 2026-12-31: 27-36, 37-57 and 25-95 ms
        let mut s = Sim::new(Pipe::new(400_000.0, MORE), Pipe::new(890_000.0, 1000.0));
        s.extra = |i, t| Some(((t / 10).wrapping_mul(2_654_435_761) >> 7) as f64 % [9.0, 20.0, 70.0][i]);
        s.run(300);
        assert_eq!((s.rates().0, s.a.download.as_ref().unwrap().cuts), (250_000, 0));
        s.down.becomes(105_000.0);
        s.run(30);
        let t = s.now;
        s.run(200);
        assert!((80_000.0..=110_000.0).contains(&s.since(t, 0.0).0) && s.since(t, 100.0).1 < 0.05, "{:?}", s.since(t, 100.0));
    }

    #[test]
    fn an_outage_is_not_a_slow_line() {
        for up_demand in [1000.0, MORE] {
            let mut s = Sim::new(Pipe::new(920_000.0, MORE), Pipe::new(890_000.0, up_demand));
            s.run(30);
            let before = s.rates();
            (s.down.speed, s.up.speed) = (0.0, 0.0);
            s.run(450); // 7.5 minutes, as on 2026-12-30
            assert_eq!(s.a.download.as_ref().unwrap().cuts + s.a.upload.as_ref().unwrap().cuts, 0);
            assert!(s.rates().0 >= DOWN.start && s.rates().0 <= before.0, "{:?}", s.rates());
        }
    }

    #[test]
    fn most_addresses_must_agree() {
        // one dead, then one always late: the others decide, and the line is still found
        for extra in [(|i, _| (i != 1).then_some(0.0)) as fn(usize, u64) -> Option<f64>, |i, t| Some(if i == 1 && t > 5000 { 200.0 } else { 0.0 })] {
            let mut s = Sim::new(Pipe::new(920_000.0, MORE), Pipe::new(890_000.0, 1000.0));
            s.extra = extra;
            s.run(30);
            assert_eq!((s.rates().0, s.a.download.as_ref().unwrap().cuts), (250_000, 0));
            s.down.becomes(100_000.0);
            s.run(30);
            assert!((70_000..=106_000).contains(&s.rates().0), "{:?}", s.rates());
        }
        // nobody answers at all: the configured rate, as without `auto`
        let mut s = Sim::new(Pipe::new(920_000.0, MORE), Pipe::new(890_000.0, MORE));
        s.extra = |_, _| None;
        s.run(60);
        assert_eq!(s.rates(), (DOWN.start, UP.start));
        assert!(s.a.unanswered(s.now) && s.a.delay_now(s.now).is_none());
    }

    #[test]
    fn single_slow_answers_do_nothing() {
        // every fifth round is 150 ms late, for all addresses
        let mut s = Sim::new(Pipe::new(920_000.0, MORE), Pipe::new(890_000.0, 1000.0));
        s.extra = |_, t| Some(if t / PING_BUSY_MS % 5 == 0 { 150.0 } else { 0.0 });
        s.run(120);
        assert_eq!((s.rates().0, s.a.download.as_ref().unwrap().cuts), (250_000, 0));
    }

    #[test]
    fn a_quiet_line_never_goes_up_and_drifts_back_late() {
        let mut s = Sim::new(Pipe::new(920_000.0, 3000.0), Pipe::new(890_000.0, 500.0));
        s.run(400);
        assert_eq!(s.rates(), (DOWN.start, UP.start), "little traffic proves nothing");
        s.down.demand = MORE;
        s.run(30);
        assert_eq!(s.rates().0, 250_000);
        s.down.demand = 0.0;
        s.run(280);
        assert_eq!(s.rates().0, 250_000, "a break does not lose what was learnt");
        s.run(600);
        assert_eq!(s.rates().0, DOWN.start);
        // and a rate below the configured one stays there: the next traffic raises it
        s.down.demand = MORE;
        s.down.becomes(30_000.0);
        s.run(40);
        let low = s.rates().0;
        assert!(low < 40_000, "{low}");
        s.down.demand = 0.0;
        s.run(2);
        let low = s.rates().0.min(low * 102 / 100); // (the last pings of the traffic are still out)
        s.run(900);
        assert_eq!(s.rates().0, low);
    }

    #[test]
    fn delay_without_traffic_of_our_own_cuts_nothing() {
        // the server fills the line itself: every ping is slow, the router's devices use little
        let mut s = Sim::new(Pipe::new(920_000.0, 10_000.0), Pipe::new(890_000.0, 500.0));
        s.run(20);
        s.extra = |_, t| Some(if t < 80_000 { 400.0 } else { 0.0 });
        // a cut is tried once a minute, for a few seconds: it does not help and is undone
        let t = s.now;
        s.run(60);
        assert!(s.log.iter().filter(|l| l.0 > t && l.1 < DOWN.start).count() * 5 < s.log.iter().filter(|l| l.0 > t).count(), "{:?}", s.rates());
        s.run(20);
        assert_eq!(s.rates(), (DOWN.start, UP.start));
        // the same with much traffic of their own
        let mut s = Sim::new(Pipe::new(920_000.0, MORE), Pipe::new(890_000.0, 500.0));
        s.run(20);
        s.extra = |_, t| Some(if t < 80_000 { 400.0 } else { 0.0 });
        let t = s.now;
        s.run(60);
        assert!(s.since(t, 0.0).0 > 200_000.0, "{:?}", s.since(t, 0.0));
        s.run(60);
        assert_eq!(s.rates(), (DOWN.max, UP.start));
    }

    #[test]
    fn counters_that_start_again_and_one_way_shaping() {
        let mut a = Auto::new(0, Some(DOWN), None, 1, 30);
        a.counters(0, 1_000_000, 5);
        a.counters(200, 2_000_000, 10);
        assert_eq!(a.download.as_ref().unwrap().through, 40_000.0, "1 MB in 200 ms");
        a.counters(400, 10, 10); // the interface was re-created
        assert_eq!(a.download.as_ref().unwrap().through, 0.0);
        a.counters(600, 1_000_010, 10);
        assert_eq!(a.download.as_ref().unwrap().through, 40_000.0);
        assert_eq!(a.tick(600).upload, None);
        a.answer(700, 9, 650, 5.0); // an address that is not there
    }

    #[test]
    fn a_slow_line_gets_the_time_one_packet_takes() {
        let b = Bounds { start: 1000, min: 500, max: 5000 };
        let a = Auto::new(0, None, Some(b), 1, 30);
        assert!((a.limit_ms() - 42.1).abs() < 0.1, "{}", a.limit_ms());
    }
}
