//! The alert state machine. Time comes in from outside (a monotonic `Duration` since some
//! fixed start), so it is a pure function of its inputs and the tests drive it with a fake clock.
//! Monotonic time also keeps sustain and repeat intervals right when the wall clock steps (the
//! board has no RTC: NTP sets the date after boot).
//!
//! - ok -> hot: temperature >= threshold on every sample for `sustain`. Alert at once.
//! - hot: repeat the alert every `repeat` (if set), except while cooling down.
//! - hot -> ok: temperature < threshold - hysteresis on every sample for `sustain`. One
//!   "back to normal" message.
//! - A fresh Monitor (daemon start, restart) is "ok" with no history, so a restart while hot
//!   alerts again only after a full sustain period: no alert storm.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The daemon's clock: monotonic time for the state machine, wall time for the status file.
pub trait Clock {
    fn mono(&self) -> Duration;
    fn unix(&self) -> u64;
}

pub struct SystemClock {
    start: Instant,
}

impl SystemClock {
    pub fn new() -> SystemClock {
        SystemClock { start: Instant::now() }
    }
}

impl Clock for SystemClock {
    fn mono(&self) -> Duration {
        self.start.elapsed()
    }
    fn unix(&self) -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Ok,
    Hot,
}

impl State {
    pub fn as_str(self) -> &'static str {
        match self {
            State::Ok => "ok",
            State::Hot => "hot",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// Send an alert. `first`: the hot period just started (else a repeat). `hot_for`: since the
    /// temperature first reached the threshold in this period.
    Hot { first: bool, hot_for: Duration },
    /// Back to normal; `hot_for`: from the start of the hot period until it started cooling.
    Normal { hot_for: Duration },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Params {
    pub threshold_c: f64,
    pub hysteresis_c: f64,
    pub sustain: Duration,
    pub repeat: Option<Duration>,
}

impl From<&crate::config::Config> for Params {
    fn from(c: &crate::config::Config) -> Params {
        Params { threshold_c: c.threshold_c, hysteresis_c: c.hysteresis_c, sustain: c.sustain, repeat: c.repeat }
    }
}

#[derive(Clone, Debug)]
pub struct Monitor {
    p: Params,
    state: State,
    /// ok: first sample of the current unbroken run at/above the threshold
    above_since: Option<Duration>,
    /// hot: first sample of the current unbroken run below threshold - hysteresis
    below_since: Option<Duration>,
    /// hot: start of the hot period (= above_since when it turned hot)
    hot_since: Option<Duration>,
    /// last hot alert (first or repeat); kept after recovery for the status file
    last_alert: Option<Duration>,
}

impl Monitor {
    pub fn new(p: Params) -> Monitor {
        Monitor { p, state: State::Ok, above_since: None, below_since: None, hot_since: None, last_alert: None }
    }

    pub fn state(&self) -> State {
        self.state
    }

    pub fn hot_since(&self) -> Option<Duration> {
        self.hot_since
    }

    pub fn last_alert(&self) -> Option<Duration> {
        self.last_alert
    }

    /// Feed one sample taken at monotonic time `now` (non-decreasing between calls).
    pub fn step(&mut self, now: Duration, temp_c: f64) -> Option<Event> {
        match self.state {
            State::Ok => {
                if temp_c < self.p.threshold_c {
                    self.above_since = None;
                    return None;
                }
                let since = *self.above_since.get_or_insert(now);
                if now.saturating_sub(since) < self.p.sustain {
                    return None;
                }
                self.state = State::Hot;
                self.above_since = None;
                self.below_since = None;
                self.hot_since = Some(since);
                self.last_alert = Some(now);
                Some(Event::Hot { first: true, hot_for: now.saturating_sub(since) })
            }
            State::Hot => {
                let hot_since = self.hot_since.unwrap_or(now);
                if temp_c < self.p.threshold_c - self.p.hysteresis_c {
                    let since = *self.below_since.get_or_insert(now);
                    if now.saturating_sub(since) < self.p.sustain {
                        return None; // cooling down: no repeats meanwhile
                    }
                    self.state = State::Ok;
                    self.below_since = None;
                    self.hot_since = None;
                    return Some(Event::Normal { hot_for: since.saturating_sub(hot_since) });
                }
                self.below_since = None;
                let due = match (self.p.repeat, self.last_alert) {
                    (Some(r), Some(last)) => now.saturating_sub(last) >= r,
                    (Some(_), None) => true,
                    (None, _) => false,
                };
                if !due {
                    return None;
                }
                self.last_alert = Some(now);
                Some(Event::Hot { first: false, hot_for: now.saturating_sub(hot_since) })
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::cell::Cell;

    /// A clock the tests move by hand.
    pub struct FakeClock {
        pub mono: Cell<Duration>,
        pub unix_at_zero: u64,
    }

    impl FakeClock {
        pub fn new(unix_at_zero: u64) -> FakeClock {
            FakeClock { mono: Cell::new(Duration::ZERO), unix_at_zero }
        }
        pub fn advance(&self, s: u64) {
            self.mono.set(self.mono.get() + Duration::from_secs(s));
        }
    }

    impl Clock for FakeClock {
        fn mono(&self) -> Duration {
            self.mono.get()
        }
        fn unix(&self) -> u64 {
            self.unix_at_zero + self.mono.get().as_secs()
        }
    }

    fn params() -> Params {
        Params {
            threshold_c: 45.0,
            hysteresis_c: 3.0,
            sustain: Duration::from_secs(120),
            repeat: Some(Duration::from_secs(30 * 60)),
        }
    }

    /// Feed `temp` every 10 s for `secs` seconds; collect events with their times.
    fn run(m: &mut Monitor, clock: &FakeClock, secs: u64, temp: f64) -> Vec<(u64, Event)> {
        let mut out = Vec::new();
        for _ in 0..secs / 10 {
            clock.advance(10);
            if let Some(e) = m.step(clock.mono(), temp) {
                out.push((clock.mono().as_secs(), e));
            }
        }
        out
    }

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    #[test]
    fn sustain_is_required_before_the_first_alert() {
        let c = FakeClock::new(0);
        let mut m = Monitor::new(params());
        assert!(run(&mut m, &c, 300, 43.0).is_empty());
        // first hot sample at t=310; sustained at t=430
        let ev = run(&mut m, &c, 120, 46.0);
        assert!(ev.is_empty(), "{ev:?}");
        assert_eq!(m.state(), State::Ok);
        let ev = run(&mut m, &c, 10, 46.0);
        assert_eq!(ev, vec![(430, Event::Hot { first: true, hot_for: s(120) })]);
        assert_eq!(m.state(), State::Hot);
        assert_eq!(m.hot_since(), Some(s(310)));
        assert_eq!(m.last_alert(), Some(s(430)));
    }

    #[test]
    fn a_single_cool_sample_restarts_the_sustain_timer() {
        let c = FakeClock::new(0);
        let mut m = Monitor::new(params());
        assert!(run(&mut m, &c, 110, 50.0).is_empty());
        assert!(run(&mut m, &c, 10, 44.9).is_empty()); // just below the threshold
        assert!(run(&mut m, &c, 120, 50.0).is_empty());
        assert_eq!(run(&mut m, &c, 10, 50.0).len(), 1);
        // exactly at the threshold counts as hot
        let mut m = Monitor::new(params());
        assert_eq!(run(&mut m, &c, 130, 45.0).len(), 1);
    }

    #[test]
    fn repeats_at_most_every_repeat_interval() {
        let c = FakeClock::new(0);
        let mut m = Monitor::new(params());
        let ev = run(&mut m, &c, 3 * 3600, 50.0);
        let times: Vec<u64> = ev.iter().map(|e| e.0).collect();
        // hot from t=10, alert at t=130, then every 30 min
        assert_eq!(times, [130, 1930, 3730, 5530, 7330, 9130]);
        assert!(matches!(ev[0].1, Event::Hot { first: true, .. }));
        assert_eq!(ev[1].1, Event::Hot { first: false, hot_for: s(1920) });
        // repeat disabled: only the first alert
        let mut p = params();
        p.repeat = None;
        let mut m = Monitor::new(p);
        assert_eq!(run(&mut m, &c, 3 * 3600, 50.0).len(), 1);
    }

    #[test]
    fn hysteresis_band_keeps_it_hot_and_repeating() {
        let c = FakeClock::new(0);
        let mut m = Monitor::new(params());
        assert_eq!(run(&mut m, &c, 130, 50.0).len(), 1);
        // 42.0..45.0 is inside the band: still hot, never "back to normal"
        let ev = run(&mut m, &c, 3600, 42.0);
        assert_eq!(m.state(), State::Hot);
        assert_eq!(ev.len(), 2, "two repeats in the hour: {ev:?}");
        assert!(ev.iter().all(|e| matches!(e.1, Event::Hot { first: false, .. })));
    }

    #[test]
    fn back_to_normal_needs_sustained_cooling_and_is_sent_once() {
        let c = FakeClock::new(0);
        let mut m = Monitor::new(params());
        assert_eq!(run(&mut m, &c, 600, 50.0).len(), 1); // hot since t=10
        // a dip that is too short does nothing, and a sample in the band resets it
        assert!(run(&mut m, &c, 60, 41.0).is_empty());
        assert!(run(&mut m, &c, 10, 43.0).is_empty());
        assert!(run(&mut m, &c, 120, 41.0).is_empty()); // t=680..790
        assert_eq!(m.state(), State::Hot);
        let ev = run(&mut m, &c, 10, 41.0);
        // cooling started at t=680 (after the 43.0 sample at t=670); hot since t=10
        assert_eq!(ev, vec![(800, Event::Normal { hot_for: s(670) })]);
        assert_eq!(m.state(), State::Ok);
        assert_eq!(m.hot_since(), None);
        assert_eq!(m.last_alert(), Some(s(130)), "kept for the status file");
        assert!(run(&mut m, &c, 3600, 41.0).is_empty(), "only one back-to-normal message");
    }

    #[test]
    fn no_repeat_while_cooling_down() {
        let c = FakeClock::new(0);
        let mut p = params();
        p.repeat = Some(s(60));
        p.sustain = s(300);
        let mut m = Monitor::new(p);
        assert_eq!(run(&mut m, &c, 310, 50.0).len(), 1); // hot from t=10, alert at t=310
        // cooling from t=320: repeats would be due at 370, 430, ... but are held back
        assert!(run(&mut m, &c, 290, 40.0).is_empty());
        assert_eq!(run(&mut m, &c, 20, 40.0), vec![(620, Event::Normal { hot_for: s(310) })]);
    }

    #[test]
    fn restart_while_hot_waits_for_sustain_again() {
        let c = FakeClock::new(0);
        let mut m = Monitor::new(params());
        assert_eq!(run(&mut m, &c, 600, 50.0).len(), 1);
        // the daemon restarts: a fresh monitor, still 50 °C
        let mut m = Monitor::new(params());
        assert_eq!(m.state(), State::Ok);
        assert!(run(&mut m, &c, 120, 50.0).is_empty()); // t=610..720
        let ev = run(&mut m, &c, 10, 50.0);
        assert_eq!(ev.len(), 1);
        assert_eq!(ev[0].0, 730);
        assert!(matches!(ev[0].1, Event::Hot { first: true, .. }));
        // and a fresh monitor at normal temperature never sends "back to normal"
        let mut m = Monitor::new(params());
        assert!(run(&mut m, &c, 3600, 30.0).is_empty());
    }

    #[test]
    fn zero_sustain_reacts_on_the_first_sample() {
        let c = FakeClock::new(0);
        let mut p = params();
        p.sustain = Duration::ZERO;
        let mut m = Monitor::new(p);
        assert_eq!(run(&mut m, &c, 10, 45.0), vec![(10, Event::Hot { first: true, hot_for: s(0) })]);
        assert_eq!(run(&mut m, &c, 10, 41.9), vec![(20, Event::Normal { hot_for: s(10) })]);
    }

    #[test]
    fn fake_clock_reports_wall_time() {
        let c = FakeClock::new(1_765_000_000);
        c.advance(25);
        assert_eq!(c.mono(), s(25));
        assert_eq!(c.unix(), 1_765_000_025);
        assert_eq!(State::Hot.as_str(), "hot");
    }
}
