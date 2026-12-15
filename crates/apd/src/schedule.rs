//! The Wi-Fi schedule (`[[schedule]]` off windows, `guest.until`): which networks should run now,
//! and when that changes next. Pure functions of the config, the zone and the instant (the
//! daemon passes the clock in), plus a small watcher that reloads /etc/localtime when the web
//! page changes the time zone.

use crate::config::WifiSchedule;
use rtime::{Tz, Window, active_at};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Why a network is off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Reason {
    #[serde(rename = "schedule")]
    Schedule,
    #[serde(rename = "time limit")]
    TimeLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Wanted {
    pub main_on: bool,
    /// Always false without a guest network, and while the main network is off.
    pub guest_on: bool,
    /// Why something is off (the main network's reason first).
    pub reason: Option<Reason>,
    /// The next instant (unix s) at which `main_on` or `guest_on` changes, within 8 days.
    pub next_change: Option<i64>,
}

fn windows(s: &[WifiSchedule], main: bool) -> Vec<Window> {
    s.iter().filter(|e| if main { e.main } else { e.guest }).map(|e| e.window).collect()
}

/// The first instant after `now` (to the minute, within 8 days) where `active_at(ws)` differs
/// from now: the windows can only change state at their own start and end times or when the
/// zone's offset changes, so only those instants are looked at.
pub fn next_change(ws: &[Window], tz: &Tz, now: i64) -> Option<i64> {
    if ws.is_empty() {
        return None;
    }
    let cur = active_at(ws, tz, now);
    let horizon = now + 8 * 86_400;
    let today = tz.local(now).civil;
    let base = rtime::civil::days_from_civil(today.year, today.month, today.day);
    let mut cands: Vec<i64> = tz.changes(now, horizon).into_iter().map(|(t, _)| t).collect();
    for k in -1..=9 {
        for w in ws {
            for minute in [w.from, w.to] {
                let (dd, mm) = if minute == 1440 { (1, 0) } else { (0, minute) };
                let (y, m, d) = rtime::civil::civil_from_days(base + k + dd);
                let c = rtime::Civil { year: y, month: m, day: d, hour: u32::from(mm / 60), minute: u32::from(mm % 60), second: 0, weekday: 0 };
                cands.push(tz.to_utc(&c));
            }
        }
    }
    cands.retain(|&t| t > now && t <= horizon);
    cands.sort_unstable();
    cands.dedup();
    cands.into_iter().find(|&t| active_at(ws, tz, t) != cur)
}

/// What should run at `now`. `guest`: a guest network is configured (and usable).
pub fn wanted(s: &[WifiSchedule], guest_until: Option<u64>, guest: bool, tz: &Tz, now: i64) -> Wanted {
    let (mw, gw) = (windows(s, true), windows(s, false));
    let main_off = active_at(&mw, tz, now);
    let guest_sched_off = active_at(&gw, tz, now);
    let limit_off = guest_until.is_some_and(|u| now >= u as i64);
    let main_on = !main_off;
    let guest_on = guest && main_on && !guest_sched_off && !limit_off;
    let reason = if main_off {
        Some(Reason::Schedule)
    } else if guest && limit_off {
        Some(Reason::TimeLimit)
    } else if guest && guest_sched_off {
        Some(Reason::Schedule)
    } else {
        None
    };
    // candidates: either window set changing, or the time limit running out
    let mut next: Vec<i64> = [next_change(&mw, tz, now), if guest { next_change(&gw, tz, now) } else { None }].into_iter().flatten().collect();
    if let Some(u) = guest_until.filter(|_| guest) {
        if u as i64 > now {
            next.push(u as i64);
        }
    }
    next.sort_unstable();
    // the earliest candidate that changes the outcome (a guest window ending while the main
    // network is off changes nothing visible, so it is skipped)
    let next_change = next.into_iter().find(|&t| {
        let w = wanted_now(&mw, &gw, guest_until, guest, tz, t);
        w != (main_on, guest_on)
    });
    Wanted { main_on, guest_on, reason, next_change }
}

fn wanted_now(mw: &[Window], gw: &[Window], until: Option<u64>, guest: bool, tz: &Tz, t: i64) -> (bool, bool) {
    let main_on = !active_at(mw, tz, t);
    (main_on, guest && main_on && !active_at(gw, tz, t) && !until.is_some_and(|u| t >= u as i64))
}

/// `schedule` in /run/apd/status.json (docs/status-files.md).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ScheduleStatus {
    /// "on" or "off"
    pub main: &'static str,
    /// "on", "off" or "none" (no guest network configured)
    pub guest: &'static str,
    pub reason: Option<Reason>,
    pub next_change: Option<i64>,
    pub guest_until: Option<u64>,
}

impl ScheduleStatus {
    pub fn of(w: &Wanted, guest: bool, guest_until: Option<u64>) -> ScheduleStatus {
        ScheduleStatus {
            main: if w.main_on { "on" } else { "off" },
            guest: if !guest {
                "none"
            } else if w.guest_on {
                "on"
            } else {
                "off"
            },
            reason: w.reason,
            next_change: w.next_change,
            guest_until,
        }
    }
}

/// The system zone, reloaded when /etc/localtime changes (a new symlink target or new content).
pub struct TzWatch {
    path: PathBuf,
    stamp: Option<(Option<PathBuf>, Option<SystemTime>, Option<SystemTime>)>,
    pub tz: Tz,
}

fn stamp(p: &Path) -> (Option<PathBuf>, Option<SystemTime>, Option<SystemTime>) {
    (
        std::fs::read_link(p).ok(),
        std::fs::symlink_metadata(p).and_then(|m| m.modified()).ok(),
        std::fs::metadata(p).and_then(|m| m.modified()).ok(),
    )
}

impl TzWatch {
    pub fn new(path: &Path) -> TzWatch {
        let mut w = TzWatch { path: path.to_path_buf(), stamp: None, tz: Tz::utc() };
        w.refresh();
        w
    }

    /// Reload when the file changed; true if it did.
    pub fn refresh(&mut self) -> bool {
        let s = stamp(&self.path);
        if self.stamp.as_ref() == Some(&s) {
            return false;
        }
        self.stamp = Some(s);
        let tz = Tz::system_at(&self.path);
        let changed = tz != self.tz;
        self.tz = tz;
        changed
    }
}

/// The daemon's view: re-evaluates when the cached next change is due, at least every 30 s
/// (a clock step), and when the zone changes.
pub struct Scheduler {
    pub entries: Vec<WifiSchedule>,
    pub guest_until: Option<u64>,
    pub guest: bool,
    pub tzw: TzWatch,
    cached: Option<(i64, Wanted)>,
    tz_checked: i64,
}

impl Scheduler {
    pub fn new(entries: Vec<WifiSchedule>, guest_until: Option<u64>, guest: bool, localtime: &Path) -> Scheduler {
        Scheduler { entries, guest_until, guest, tzw: TzWatch::new(localtime), cached: None, tz_checked: 0 }
    }

    /// Nothing configured: apd behaves exactly as before.
    pub fn active(&self) -> bool {
        !self.entries.is_empty() || (self.guest && self.guest_until.is_some())
    }

    pub fn at(&mut self, now: i64) -> Wanted {
        if !self.active() {
            return Wanted { main_on: true, guest_on: self.guest, reason: None, next_change: None };
        }
        let mut stale = false;
        if now.abs_diff(self.tz_checked) >= 10 {
            self.tz_checked = now;
            stale |= self.tzw.refresh();
        }
        if let Some((at, w)) = &self.cached {
            let due = w.next_change.is_some_and(|n| now >= n);
            if !stale && !due && now >= *at && now - at < 30 {
                return *w;
            }
        }
        let w = wanted(&self.entries, self.guest_until, self.guest, &self.tzw.tz, now);
        self.cached = Some((now, w));
        w
    }

    pub fn status(&mut self, now: i64) -> Option<ScheduleStatus> {
        if !self.active() {
            return None;
        }
        let w = self.at(now);
        Some(ScheduleStatus::of(&w, self.guest, if self.guest { self.guest_until } else { None }))
    }

    /// "06:00 (in 7 h 30 min)" for log lines, in local time.
    pub fn when(&self, t: Option<i64>, now: i64) -> String {
        match t {
            None => "no change within 8 days".into(),
            Some(t) => {
                let l = self.tzw.tz.local(t);
                let mins = (t - now).max(0) / 60;
                format!("{} {} (in {} h {} min)", rtime::DAY_SHORT[usize::from(l.civil.weekday)], l.civil.hm(), mins / 60, mins % 60)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use rtime::civil::days_from_civil;

    fn cfg(extra: &str) -> Config {
        Config::parse(&format!("country = \"IN\"\nssid = \"ossc router\"\n{extra}")).unwrap()
    }

    fn utc(y: i64, m: u32, d: u32, h: i64, mi: i64) -> i64 {
        days_from_civil(y, m, d) * 86_400 + h * 3600 + mi * 60
    }

    fn kolkata() -> Tz {
        Tz::fixed("Asia/Kolkata", 19_800)
    }

    fn tzfile(name: &str) -> Tz {
        let p = format!("{}/../rtime/testdata/{}.tzif", env!("CARGO_MANIFEST_DIR"), name.replace('/', "_"));
        Tz::parse(&std::fs::read(p).unwrap(), name).unwrap()
    }

    const GUEST_NIGHTS: &str = "[guest]\nssid = \"g\"\n[[schedule]]\nnetworks = [\"guest\"]\ndays = [\"mon\", \"tue\", \"wed\", \"thu\", \"fri\"]\noff = \"23:00\"\non = \"06:00\"\n";

    #[test]
    fn guest_off_on_weeknights_overnight() {
        let c = cfg(GUEST_NIGHTS);
        let k = kolkata();
        // Monday 2026-12-14 22:59 IST = 17:29 UTC: on; 23:00 IST: off until Tuesday 06:00 IST
        let t = utc(2026, 12, 14, 17, 29);
        let w = wanted(&c.schedule, None, true, &k, t);
        assert_eq!((w.main_on, w.guest_on, w.reason), (true, true, None));
        assert_eq!(w.next_change, Some(t + 60));
        let w = wanted(&c.schedule, None, true, &k, t + 60);
        assert_eq!((w.main_on, w.guest_on, w.reason), (true, false, Some(Reason::Schedule)));
        assert_eq!(w.next_change, Some(utc(2026, 12, 15, 0, 30)), "Tuesday 06:00 IST");
        // Friday night counts (Fri 23:00 to Sat 06:00), Saturday night does not
        let sat_3am = utc(2026, 12, 18, 21, 30); // Sat 03:00 IST
        assert!(!wanted(&c.schedule, None, true, &k, sat_3am).guest_on);
        let sun_3am = utc(2026, 12, 19, 21, 30); // Sun 03:00 IST
        assert!(wanted(&c.schedule, None, true, &k, sun_3am).guest_on);
        // without a guest network: nothing to switch, "none"
        let w = wanted(&c.schedule, None, false, &k, t + 60);
        assert_eq!((w.main_on, w.guest_on, w.reason, w.next_change), (true, false, None, None));
        assert_eq!(ScheduleStatus::of(&w, false, None).guest, "none");
    }

    #[test]
    fn local_weekday_differs_from_utc() {
        // "main" off Monday 01:00-04:00 IST = Sunday 19:30-22:30 UTC: the local weekday decides
        let c = cfg("[[schedule]]\nnetworks = [\"main\"]\ndays = [\"mon\"]\noff = \"01:00\"\non = \"04:00\"\n");
        let k = kolkata();
        let sun_2000_utc = utc(2026, 12, 13, 20, 0); // Monday 01:30 IST
        let w = wanted(&c.schedule, None, true, &k, sun_2000_utc);
        assert_eq!((w.main_on, w.guest_on, w.reason), (false, false, Some(Reason::Schedule)), "main off takes the guest with it");
        assert_eq!(w.next_change, Some(utc(2026, 12, 13, 22, 30)));
        // the same instant in UTC is Sunday 20:00: on
        let w = wanted(&c.schedule, None, true, &Tz::utc(), sun_2000_utc);
        assert!(w.main_on && w.guest_on);
    }

    #[test]
    fn guest_time_limit() {
        let c = cfg("[guest]\nssid = \"g\"\nuntil = 1797300000\n");
        assert_eq!(c.guest.as_ref().unwrap().until, Some(1_797_300_000));
        let k = kolkata();
        let w = wanted(&c.schedule, Some(1_797_300_000), true, &k, 1_797_299_000);
        assert_eq!((w.guest_on, w.reason, w.next_change), (true, None, Some(1_797_300_000)));
        let w = wanted(&c.schedule, Some(1_797_300_000), true, &k, 1_797_300_000);
        assert_eq!((w.main_on, w.guest_on, w.reason, w.next_change), (true, false, Some(Reason::TimeLimit), None), "stays off");
        let s = ScheduleStatus::of(&w, true, Some(1_797_300_000));
        let j = serde_json::to_value(&s).unwrap();
        assert_eq!(j, serde_json::json!({"main":"on","guest":"off","reason":"time limit","next_change":null,"guest_until":1_797_300_000u64}));
        // a guest window ending while the limit holds is no change
        let both = cfg(GUEST_NIGHTS);
        let t = utc(2026, 12, 14, 18, 0); // Mon 23:30 IST, guest window off
        let w = wanted(&both.schedule, Some(t as u64 - 10), true, &k, t);
        assert_eq!((w.guest_on, w.next_change), (false, None));
    }

    #[test]
    fn main_and_guest_windows_together() {
        let c = cfg(
            "[guest]\nssid = \"g\"\n[[schedule]]\nnetworks = [\"main\", \"guest\"]\ndays = [\"all\"]\noff = \"02:00\"\non = \"05:00\"\n\
             [[schedule]]\nnetworks = [\"guest\"]\ndays = [\"all\"]\noff = \"21:00\"\non = \"24:00\"\n",
        );
        let k = kolkata();
        let at = |h: i64, m: i64| utc(2026, 12, 14, 0, 0) + (h * 3600 + m * 60) - 19_800; // local Monday HH:MM
        let w = wanted(&c.schedule, None, true, &k, at(12, 0));
        assert_eq!((w.main_on, w.guest_on, w.next_change), (true, true, Some(at(21, 0))));
        let w = wanted(&c.schedule, None, true, &k, at(21, 30));
        assert_eq!((w.main_on, w.guest_on, w.next_change), (true, false, Some(at(24, 0))), "guest back at midnight");
        let w = wanted(&c.schedule, None, true, &k, at(24, 30));
        assert_eq!((w.main_on, w.guest_on, w.next_change), (true, true, Some(at(26, 0))));
        let w = wanted(&c.schedule, None, true, &k, at(26, 30));
        assert_eq!((w.main_on, w.guest_on, w.next_change), (false, false, Some(at(29, 0))));
        assert_eq!(w.reason, Some(Reason::Schedule));
    }

    #[test]
    fn next_change_matches_brute_force_with_dst() {
        let sets = [
            cfg("[[schedule]]\nnetworks = [\"main\"]\ndays = [\"sun\"]\noff = \"01:30\"\non = \"03:30\"\n").schedule,
            cfg(GUEST_NIGHTS).schedule,
            cfg("[[schedule]]\nnetworks = [\"guest\"]\ndays = [\"all\"]\noff = \"00:00\"\non = \"24:00\"\n").schedule,
        ];
        for z in ["Europe/Berlin", "America/New_York", "Asia/Kolkata", "Australia/Lord_Howe"] {
            let tz = tzfile(z);
            for s in &sets {
                for main in [true, false] {
                    let ws = windows(s, main);
                    // around the 2027 spring and autumn changes and an ordinary week
                    for start in [utc(2027, 3, 24, 0, 0), utc(2027, 10, 27, 0, 0), utc(2027, 1, 4, 0, 0)] {
                        for step in (0..7 * 86_400).step_by(7 * 3600 + 1234) {
                            let now = start + step;
                            assert_eq!(next_change(&ws, &tz, now), rtime::next_change(&ws, &tz, now), "{z} {ws:?} {now}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn scheduler_caches_and_follows_the_zone_file() {
        let d = std::env::temp_dir().join(format!("apd-sched-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let zi = |n: &str| format!("{}/../rtime/testdata/{n}.tzif", env!("CARGO_MANIFEST_DIR"));
        std::fs::copy(zi("UTC"), d.join("UTC")).unwrap();
        std::fs::copy(zi("Asia_Kolkata"), d.join("Kolkata")).unwrap();
        let lt = d.join("localtime");
        std::os::unix::fs::symlink(d.join("UTC"), &lt).unwrap();
        let c = cfg(GUEST_NIGHTS);
        let mut s = Scheduler::new(c.schedule.clone(), None, true, &lt);
        assert!(s.active());
        let t = utc(2026, 12, 14, 17, 30); // Mon 17:30 UTC, 23:00 IST
        assert!(s.at(t).guest_on, "UTC: 17:30, before the window");
        std::fs::remove_file(&lt).unwrap();
        std::os::unix::fs::symlink(d.join("Kolkata"), &lt).unwrap();
        assert!(!s.at(t + 11).guest_on, "the new zone is picked up within 10 s");
        let st = s.status(t + 11).unwrap();
        assert_eq!((st.main, st.guest, st.reason), ("on", "off", Some(Reason::Schedule)));
        assert!(s.when(st.next_change, t + 11).starts_with("Tue 06:00"), "{}", s.when(st.next_change, t + 11));
        // nothing configured: always on, no status section
        let mut none = Scheduler::new(vec![], None, true, &lt);
        assert!(!none.active() && none.status(t).is_none());
        assert_eq!(none.at(t), Wanted { main_on: true, guest_on: true, reason: None, next_change: None });
        std::fs::remove_dir_all(&d).unwrap();
    }
}
