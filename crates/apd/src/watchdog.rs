//! The radio watchdog: rebuild the AP when nobody has been able to stay connected for a while.
//!
//! Why: on 2026-12-16 the ath10k firmware stopped transmitting ("failed to flush transmit queue")
//! while wpa_supplicant kept running and reporting the AP as up. Every client timed out within six
//! minutes and none could join again for three hours, until `systemctl restart apd` rebuilt the
//! AP. apd only restarted wpa_supplicant when it exited, so the stall went unnoticed. apd cannot
//! read the kernel log (ProtectKernelLogs=yes), but it sees what the stall does: the station list
//! empties and stays empty.
//!
//! The rule: once the AP (main and guest together) has had no station for `empty_s`, rebuild it
//! (stop wpa_supplicant, re-plan, start again: about 0.7 s on this board). It never fires while a
//! station is associated, so a false positive (everyone really went home) costs a beacon gap that
//! nobody sees. If the AP stays empty after a rebuild, the next one waits twice as long, up to
//! `max_s`; any station resets that. Before the first station of an apd run the wait starts at
//! 4 x `empty_s`, so an empty house at boot is not rebuilt every few minutes.
//!
//! Pure state over `Instant`s (the board has no RTC; the wall clock jumps at boot), so the tests
//! replay the incident's timeline.

use std::time::{Duration, Instant};

/// A watchdog that is off (`empty_s = 0`) never fires.
#[derive(Debug, Clone)]
pub struct Watchdog {
    empty: Duration,
    max: Duration,
    /// The wait before the next rebuild while empty.
    wait: Duration,
    /// Since when no station has been associated (None while one is).
    empty_since: Option<Instant>,
    /// A station has been seen since apd started.
    had_station: bool,
}

impl Watchdog {
    pub fn new(empty_s: u64, max_s: u64, now: Instant) -> Watchdog {
        let empty = Duration::from_secs(empty_s);
        let max = Duration::from_secs(max_s.max(empty_s));
        Watchdog {
            empty,
            max,
            wait: (empty * 4).min(max),
            empty_since: Some(now),
            had_station: false,
        }
    }

    pub fn enabled(&self) -> bool {
        !self.empty.is_zero()
    }

    /// A new AP session started (after a rebuild, an exit or the schedule): count the empty time
    /// from now, keep the backoff.
    pub fn session_started(&mut self, now: Instant) {
        if self.empty_since.is_some() {
            self.empty_since = Some(now);
        }
    }

    /// Feed the station count (main + guest). Some(empty time) when the AP should be rebuilt.
    pub fn observe(&mut self, stations: usize, now: Instant) -> Option<Duration> {
        if stations > 0 {
            self.empty_since = None;
            self.had_station = true;
            self.wait = self.empty;
            return None;
        }
        let since = *self.empty_since.get_or_insert(now);
        if !self.enabled() {
            return None;
        }
        let empty_for = now.saturating_duration_since(since);
        if empty_for < self.wait {
            return None;
        }
        // rebuilding: count again from the new AP, and wait longer if it stays empty
        self.empty_since = Some(now);
        self.wait = (self.wait * 2).min(self.max);
        Some(empty_for)
    }

    /// The wait before the next rebuild, for the log line.
    pub fn next_wait(&self) -> Duration {
        self.wait
    }

    pub fn had_station(&self) -> bool {
        self.had_station
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(n: u64) -> Duration {
        Duration::from_secs(n)
    }

    /// Feed `stations` every 5 s from `from` to `to` (seconds after t0); the rebuild times.
    fn run(w: &mut Watchdog, t0: Instant, from: u64, to: u64, stations: usize) -> Vec<u64> {
        let mut fired = Vec::new();
        let mut t = from;
        while t <= to {
            if w.observe(stations, t0 + s(t)).is_some() {
                fired.push(t);
                w.session_started(t0 + s(t));
            }
            t += 5;
        }
        fired
    }

    #[test]
    fn the_incident_is_caught_minutes_after_the_last_client_drops() {
        // 2026-12-16: clients until 12:20:48, then nobody until a manual restart at 15:21
        let t0 = Instant::now();
        let mut w = Watchdog::new(300, 14_400, t0);
        assert!(run(&mut w, t0, 0, 3_600, 10).is_empty());
        let fired = run(&mut w, t0, 3_605, 3_605 + 600, 0);
        assert_eq!(fired, vec![3_905], "5 min after the AP emptied");
    }

    #[test]
    fn never_while_a_station_is_associated() {
        let t0 = Instant::now();
        let mut w = Watchdog::new(300, 14_400, t0);
        assert!(run(&mut w, t0, 0, 86_400, 1).is_empty());
    }

    #[test]
    fn an_empty_ap_backs_off_and_a_station_resets_it() {
        let t0 = Instant::now();
        let mut w = Watchdog::new(300, 3_600, t0);
        run(&mut w, t0, 0, 10, 2);
        // the last client leaves normally: 5, 10, 20, 40 min apart, then hourly (max)
        let fired = run(&mut w, t0, 15, 15 + 4 * 3_600, 0);
        let gaps: Vec<u64> = fired.windows(2).map(|p| p[1] - p[0]).collect();
        assert_eq!(fired[0], 315);
        assert_eq!(&gaps[..4], &[600, 1_200, 2_400, 3_600]);
        assert!(gaps[4..].iter().all(|&g| g == 3_600));
        // someone joins: back to 5 min after they leave
        let back = 15 + 4 * 3_600 + 5;
        run(&mut w, t0, back, back + 60, 1);
        let fired = run(&mut w, t0, back + 65, back + 65 + 400, 0);
        assert_eq!(fired, vec![back + 65 + 300]);
    }

    #[test]
    fn an_empty_house_at_boot_waits_four_times_as_long() {
        let t0 = Instant::now();
        let mut w = Watchdog::new(300, 14_400, t0);
        let fired = run(&mut w, t0, 0, 1_300, 0);
        assert_eq!(fired, vec![1_200]);
        assert!(!w.had_station());
    }

    #[test]
    fn a_new_session_restarts_the_empty_count() {
        let t0 = Instant::now();
        let mut w = Watchdog::new(300, 14_400, t0);
        run(&mut w, t0, 0, 10, 1);
        run(&mut w, t0, 15, 200, 0);
        // wpa_supplicant exited and was restarted at 200 s: the 5 min count from there
        w.session_started(t0 + s(200));
        assert_eq!(run(&mut w, t0, 205, 600, 0), vec![500]);
    }

    #[test]
    fn off_never_fires() {
        let t0 = Instant::now();
        let mut w = Watchdog::new(0, 14_400, t0);
        assert!(!w.enabled());
        run(&mut w, t0, 0, 10, 3);
        assert!(run(&mut w, t0, 15, 86_400, 0).is_empty());
    }

    #[test]
    fn max_below_empty_is_raised_to_empty() {
        let t0 = Instant::now();
        let mut w = Watchdog::new(300, 60, t0);
        run(&mut w, t0, 0, 5, 1);
        assert_eq!(run(&mut w, t0, 10, 700, 0), vec![310, 610]);
        assert_eq!(w.next_wait(), s(300));
    }
}
