//! Weekly schedules in local time: windows "on these weekdays from HH:MM to HH:MM" (a window whose
//! end is not after its start runs past midnight into the next day). Used for parental-control
//! internet time (rfw), the Wi-Fi schedule (apd), the LED night mode (ledd) and the pages (rweb).
//!
//! `utc_pieces` turns windows into per-UTC-weekday second ranges for a fixed UTC offset: what rfw
//! hands nftables (`meta day` / `meta hour`, which the kernel matches in UTC).

use crate::civil::{SECS_PER_DAY, SECS_PER_WEEK};
use crate::tzif::Tz;

/// Config keys of the weekdays, Monday first.
pub const DAY_KEYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
/// English names (also nftables' `meta day` names).
pub const DAY_NAMES: [&str; 7] = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
pub const DAY_SHORT: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// A set of weekdays: bit 0 = Monday .. bit 6 = Sunday.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct Days(pub u8);

impl Days {
    pub const ALL: Days = Days(0x7f);
    pub const WEEKDAYS: Days = Days(0x1f);
    pub const WEEKEND: Days = Days(0x60);

    /// From config keys: "mon".."sun", or one of "all", "weekdays", "weekend".
    pub fn parse<S: AsRef<str>>(keys: &[S]) -> Result<Days, String> {
        let mut d = 0u8;
        for k in keys {
            let k = k.as_ref();
            match k {
                "all" | "daily" => d |= Days::ALL.0,
                "weekdays" => d |= Days::WEEKDAYS.0,
                "weekend" => d |= Days::WEEKEND.0,
                _ => match DAY_KEYS.iter().position(|x| *x == k) {
                    Some(i) => d |= 1 << i,
                    None => return Err(format!("{k:?} is not a weekday (mon, tue, wed, thu, fri, sat, sun)")),
                },
            }
        }
        if d == 0 {
            return Err("no weekday given".into());
        }
        Ok(Days(d))
    }

    /// 0 = Monday .. 6 = Sunday
    pub fn has(self, wd: u8) -> bool {
        wd < 7 && self.0 & (1 << wd) != 0
    }

    pub fn keys(self) -> Vec<&'static str> {
        (0..7).filter(|&i| self.has(i)).map(|i| DAY_KEYS[usize::from(i)]).collect()
    }

    /// "Every day", "Mon-Fri", "Sat, Sun", "Mon, Wed, Fri", "Mon-Thu, Sun".
    pub fn label(self) -> String {
        match self.0 & 0x7f {
            0x7f => return "Every day".into(),
            0x1f => return "Mon-Fri".into(),
            0x60 => return "Sat, Sun".into(),
            0 => return "Never".into(),
            _ => {}
        }
        let mut parts = Vec::new();
        let mut i = 0u8;
        while i < 7 {
            if self.has(i) {
                let s = i;
                while i + 1 < 7 && self.has(i + 1) {
                    i += 1;
                }
                parts.push(if i - s >= 2 { format!("{}-{}", DAY_SHORT[usize::from(s)], DAY_SHORT[usize::from(i)]) } else if i > s { format!("{}, {}", DAY_SHORT[usize::from(s)], DAY_SHORT[usize::from(i)]) } else { DAY_SHORT[usize::from(s)].to_string() });
            }
            i += 1;
        }
        parts.join(", ")
    }
}

/// "07:30" -> minutes since midnight (0..=1439); `end` also allows "24:00" (1440).
pub fn parse_hm(s: &str, end: bool) -> Result<u16, String> {
    let t = s.trim();
    let bad = || format!("{:?} is not a time (HH:MM, 24-hour)", t.chars().take(12).collect::<String>());
    let (h, m) = t.split_once(':').ok_or_else(bad)?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
        return Err(bad());
    }
    let (h, m): (u16, u16) = (h.parse().map_err(|_| bad())?, m.parse().map_err(|_| bad())?);
    match (h, m) {
        (24, 0) if end => Ok(1440),
        (0..=23, 0..=59) => Ok(h * 60 + m),
        _ => Err(bad()),
    }
}

/// Minutes since midnight as "07:30" (1440 as "24:00").
pub fn fmt_hm(m: u16) -> String {
    format!("{:02}:{:02}", m / 60, m % 60)
}

/// On `days`, from `from` to `to` (minutes; `to` <= `from` means it ends the next day).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Window {
    pub days: Days,
    pub from: u16,
    pub to: u16,
}

impl Window {
    pub fn new(days: Days, from: u16, to: u16) -> Result<Window, String> {
        if from >= 1440 || to > 1440 {
            return Err("times are 00:00 to 23:59 (an end may be 24:00)".into());
        }
        // an end of 00:00 is midnight at the end of the day
        let to = if to == 0 { 1440 } else { to };
        if from == to {
            return Err(format!("the window from {} to {} is empty (use 00:00 to 24:00 for the whole day)", fmt_hm(from), fmt_hm(to)));
        }
        if days.0 & 0x7f == 0 {
            return Err("choose at least one day".into());
        }
        Ok(Window { days: Days(days.0 & 0x7f), from, to })
    }

    /// From config strings.
    pub fn parse<S: AsRef<str>>(days: &[S], from: &str, to: &str) -> Result<Window, String> {
        Window::new(Days::parse(days)?, parse_hm(from, false)?, parse_hm(to, true)?)
    }

    /// Runs past midnight into the next day.
    pub fn overnight(&self) -> bool {
        self.to <= self.from
    }

    /// Minutes the window lasts.
    pub fn len_min(&self) -> u32 {
        if self.overnight() { u32::from(1440 - self.from + self.to) } else { u32::from(self.to - self.from) }
    }

    /// Whether local weekday `wd` (0 = Monday) at minute `min` is inside.
    pub fn contains(&self, wd: u8, min: u16) -> bool {
        if self.overnight() {
            (self.days.has(wd) && min >= self.from) || (self.days.has((wd + 6) % 7) && min < self.to)
        } else {
            self.days.has(wd) && min >= self.from && min < self.to
        }
    }

    /// "Mon-Fri 07:00-21:00"
    pub fn label(&self) -> String {
        format!("{} {}-{}{}", self.days.label(), fmt_hm(self.from), fmt_hm(self.to), if self.overnight() && self.to != 1440 { " (next day)" } else { "" })
    }

    /// The window's occurrences as [start, end) seconds since Monday 00:00 of the local week
    /// (an occurrence may end after the week's end).
    fn week_intervals(&self) -> Vec<(i64, i64)> {
        (0..7u8)
            .filter(|&d| self.days.has(d))
            .map(|d| {
                let s = i64::from(d) * SECS_PER_DAY + i64::from(self.from) * 60;
                (s, s + i64::from(self.len_min()) * 60)
            })
            .collect()
    }
}

/// Whether any window contains local weekday `wd` at minute `min`.
pub fn any_contains(ws: &[Window], wd: u8, min: u16) -> bool {
    ws.iter().any(|w| w.contains(wd, min))
}

/// Whether any window contains UTC instant `t` in zone `tz`.
pub fn active_at(ws: &[Window], tz: &Tz, t: i64) -> bool {
    let l = tz.local(t).civil;
    any_contains(ws, l.weekday, l.minute_of_day() as u16)
}

/// The next instant after `now` (to the minute, within 8 days) where `active_at` changes.
pub fn next_change(ws: &[Window], tz: &Tz, now: i64) -> Option<i64> {
    let cur = active_at(ws, tz, now);
    let mut t = now - now.rem_euclid(60) + 60;
    let end = now + 8 * SECS_PER_DAY;
    while t <= end {
        if active_at(ws, tz, t) != cur {
            return Some(t);
        }
        t += 60;
    }
    None
}

/// One UTC weekday and the [start, end) seconds of that UTC day inside the windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct UtcPiece {
    /// 0 = Monday .. 6 = Sunday (UTC)
    pub weekday: u8,
    pub start_s: u32,
    /// exclusive, 1..=86400
    pub end_s: u32,
}

impl UtcPiece {
    /// nftables' `meta day` name.
    pub fn day_name(&self) -> &'static str {
        DAY_NAMES[usize::from(self.weekday)]
    }
}

/// The windows (local time at UTC offset `utoff`, seconds east) as UTC pieces: merged where they
/// overlap or touch, split at UTC midnight, sorted by weekday and start.
pub fn utc_pieces(ws: &[Window], utoff: i32) -> Vec<UtcPiece> {
    // intervals in UTC seconds of the week, wrapped into [0, WEEK)
    let mut iv: Vec<(i64, i64)> = Vec::new();
    for w in ws {
        for (s, e) in w.week_intervals() {
            let len = e - s;
            if len >= SECS_PER_WEEK {
                iv.push((0, SECS_PER_WEEK));
                continue;
            }
            let us = (s - i64::from(utoff)).rem_euclid(SECS_PER_WEEK);
            let ue = us + len;
            if ue <= SECS_PER_WEEK {
                iv.push((us, ue));
            } else {
                iv.push((us, SECS_PER_WEEK));
                iv.push((0, ue - SECS_PER_WEEK));
            }
        }
    }
    iv.sort_unstable();
    let mut merged: Vec<(i64, i64)> = Vec::new();
    for (s, e) in iv {
        match merged.last_mut() {
            Some(last) if s <= last.1 => last.1 = last.1.max(e),
            _ => merged.push((s, e)),
        }
    }
    let mut out = Vec::new();
    for (s, e) in merged {
        let mut a = s;
        while a < e {
            let day = a / SECS_PER_DAY;
            let day_end = (day + 1) * SECS_PER_DAY;
            let b = e.min(day_end);
            out.push(UtcPiece { weekday: day as u8, start_s: (a - day * SECS_PER_DAY) as u32, end_s: (b - day * SECS_PER_DAY) as u32 });
            a = b;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::civil::days_from_civil;

    fn w(days: &[&str], from: &str, to: &str) -> Window {
        Window::parse(days, from, to).unwrap()
    }

    /// Brute force: is UTC second-of-week `s` inside the windows at offset `utoff`?
    fn inside(ws: &[Window], utoff: i32, s: i64) -> bool {
        let l = (s + i64::from(utoff)).rem_euclid(SECS_PER_WEEK);
        any_contains(ws, (l / SECS_PER_DAY) as u8, ((l % SECS_PER_DAY) / 60) as u16)
    }

    fn in_pieces(p: &[UtcPiece], s: i64) -> bool {
        let (d, r) = ((s / SECS_PER_DAY) as u8, (s % SECS_PER_DAY) as u32);
        p.iter().any(|x| x.weekday == d && r >= x.start_s && r < x.end_s)
    }

    #[test]
    fn parsing() {
        assert_eq!(parse_hm("07:30", false), Ok(450));
        assert_eq!(parse_hm("7:05", false), Ok(425));
        assert_eq!(parse_hm("24:00", true), Ok(1440));
        for bad in ["24:00", "12:60", "x", "1230", "12:3", "-1:00", "12:30:00", ""] {
            assert!(parse_hm(bad, false).is_err(), "{bad}");
        }
        assert_eq!(Days::parse(&["mon", "fri"]).unwrap(), Days(0b10001));
        assert_eq!(Days::parse(&["weekdays"]).unwrap(), Days::WEEKDAYS);
        assert!(Days::parse(&["funday"]).is_err() && Days::parse::<&str>(&[]).is_err());
        assert_eq!(Days::ALL.label(), "Every day");
        assert_eq!(Days::WEEKDAYS.label(), "Mon-Fri");
        assert_eq!(Days::parse(&["mon", "tue", "wed", "thu", "sun"]).unwrap().label(), "Mon-Thu, Sun");
        assert_eq!(Days::parse(&["mon", "wed"]).unwrap().label(), "Mon, Wed");
        assert_eq!(Days::parse(&["sat", "sun", "mon"]).unwrap().keys(), ["mon", "sat", "sun"]);
        assert!(Window::parse(&["mon"], "10:00", "10:00").is_err());
        assert_eq!(w(&["mon"], "22:00", "06:00").label(), "Mon 22:00-06:00 (next day)");
        assert_eq!(w(&["all"], "00:00", "24:00").len_min(), 1440);
        assert_eq!(fmt_hm(1440), "24:00");
    }

    #[test]
    fn contains_and_overnight() {
        let school = w(&["sun", "mon", "tue", "wed", "thu"], "21:00", "06:30");
        assert!(school.contains(6, 21 * 60), "Sunday 21:00");
        assert!(school.contains(0, 6 * 60), "Monday 06:00, from Sunday night");
        assert!(!school.contains(0, 6 * 60 + 30), "ends at 06:30");
        assert!(!school.contains(5, 3 * 60), "Saturday 03:00: Friday is not a school night");
        assert!(school.contains(4, 3 * 60), "Friday 03:00 belongs to Thursday night");
        let day = w(&["mon"], "08:00", "15:00");
        assert!(day.contains(0, 8 * 60) && !day.contains(0, 15 * 60) && !day.contains(1, 9 * 60));
    }

    #[test]
    fn utc_conversion_matches_brute_force() {
        let sets: Vec<Vec<Window>> = vec![
            vec![w(&["mon", "tue", "wed", "thu", "fri"], "07:00", "21:00")],
            vec![w(&["sun", "mon", "tue", "wed", "thu"], "21:00", "06:30")],
            vec![w(&["sat"], "00:00", "24:00"), w(&["sun"], "10:00", "12:00")],
            vec![w(&["all"], "00:00", "24:00")],
            vec![w(&["fri"], "23:30", "00:30"), w(&["mon"], "00:00", "01:00")],
        ];
        for ws in &sets {
            for utoff in [0, 19_800, -18_000, 5 * 3600 + 45 * 60, 14 * 3600, -12 * 3600, 3600, -3 * 3600 - 1800] {
                let p = utc_pieces(ws, utoff);
                for s in (0..SECS_PER_WEEK).step_by(60) {
                    assert_eq!(inside(ws, utoff, s), in_pieces(&p, s), "{ws:?} at {utoff}: second {s}");
                }
                for x in &p {
                    assert!(x.start_s < x.end_s && x.end_s <= 86_400 && x.weekday < 7, "{x:?}");
                }
            }
        }
    }

    #[test]
    fn kolkata_example_by_hand() {
        // Mon-Fri 07:00-21:00 IST = 01:30-15:30 UTC, same weekday
        let p = utc_pieces(&[w(&["weekdays"], "07:00", "21:00")], 19_800);
        assert_eq!(p.len(), 5);
        assert_eq!(p[0], UtcPiece { weekday: 0, start_s: 5400, end_s: 55_800 });
        assert_eq!(p[0].day_name(), "Monday");
        // Mon 03:00-05:00 IST = Sunday 21:30-23:30 UTC: the UTC weekday differs from the local one
        let p = utc_pieces(&[w(&["mon"], "03:00", "05:00")], 19_800);
        assert_eq!(p, [UtcPiece { weekday: 6, start_s: 77_400, end_s: 84_600 }]);
        // Mon 04:00-07:00 IST crosses UTC midnight: two pieces, Sunday and Monday
        let p = utc_pieces(&[w(&["mon"], "04:00", "07:00")], 19_800);
        assert_eq!(p, [UtcPiece { weekday: 0, start_s: 0, end_s: 5400 }, UtcPiece { weekday: 6, start_s: 81_000, end_s: 86_400 }]);
        // the whole week merges into one piece per day
        let p = utc_pieces(&[w(&["all"], "00:00", "24:00")], 19_800);
        assert_eq!(p.len(), 7);
        assert!(p.iter().all(|x| x.start_s == 0 && x.end_s == 86_400));
    }

    #[test]
    fn active_and_next_change_in_a_zone() {
        let k = Tz::fixed("Asia/Kolkata", 19_800);
        let ws = [w(&["mon"], "07:00", "21:00")];
        // Monday 2026-12-14 06:59 IST = 01:29 UTC
        let t = days_from_civil(2026, 12, 14) * 86400 + 3600 + 29 * 60;
        assert!(!active_at(&ws, &k, t));
        assert_eq!(next_change(&ws, &k, t), Some(t + 60));
        assert!(active_at(&ws, &k, t + 60));
        assert_eq!(next_change(&ws, &k, t + 60), Some(t + 60 + 14 * 3600));
        assert_eq!(next_change(&[], &k, t), None);
    }
}
