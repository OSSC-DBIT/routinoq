//! POSIX TZ rule strings (the footer of a TZif v2+ file, RFC 8536 section 3.3), e.g.
//! `IST-5:30`, `CET-1CEST,M3.5.0,M10.5.0/3`, `<+1030>-10:30<+11>-11,M10.1.0,M4.1.0`.
//! Offsets in the string count west of UTC; here they are stored as seconds east of UTC (`utoff`).

use crate::civil::{SECS_PER_DAY, days_from_civil, days_in_month, is_leap, weekday};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RuleDate {
    /// Jn: day n (1..=365) of the year, February 29 never counted.
    Julian1(u16),
    /// n: zero-based day of the year (0..=365), February 29 counted.
    Julian0(u16),
    /// Mm.w.d: day d (0 = Sunday) of week w (1..=5, 5 = last) of month m.
    Month { month: u8, week: u8, day: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub date: RuleDate,
    /// Seconds after local midnight (may be negative or past 24 h, RFC 8536).
    pub time: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Posix {
    pub std_abbr: String,
    pub std_utoff: i32,
    /// (abbreviation, utoff, start rule, end rule)
    pub dst: Option<(String, i32, Rule, Rule)>,
}

struct P<'a> {
    s: &'a [u8],
    i: usize,
}

impl P<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn eat(&mut self, c: u8) -> bool {
        if self.peek() == Some(c) {
            self.i += 1;
            true
        } else {
            false
        }
    }

    fn abbr(&mut self) -> Result<String, String> {
        let start = self.i;
        if self.eat(b'<') {
            let s = self.i;
            while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == b'+' || c == b'-') {
                self.i += 1;
            }
            let a = String::from_utf8_lossy(&self.s[s..self.i]).into_owned();
            if !self.eat(b'>') || a.len() < 3 {
                return Err(format!("bad quoted abbreviation at {start}"));
            }
            Ok(a)
        } else {
            while self.peek().is_some_and(|c| c.is_ascii_alphabetic()) {
                self.i += 1;
            }
            let a = String::from_utf8_lossy(&self.s[start..self.i]).into_owned();
            if a.len() < 3 {
                return Err(format!("abbreviation too short at {start}"));
            }
            Ok(a)
        }
    }

    fn num(&mut self, max_digits: usize) -> Result<i32, String> {
        let s = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) && self.i - s < max_digits {
            self.i += 1;
        }
        if self.i == s {
            return Err(format!("number expected at {s}"));
        }
        std::str::from_utf8(&self.s[s..self.i]).ok().and_then(|t| t.parse().ok()).ok_or_else(|| "bad number".to_string())
    }

    /// [+-]hh[:mm[:ss]] in seconds; hours up to 167 (RFC 8536 rule times).
    fn hms(&mut self) -> Result<i32, String> {
        let neg = if self.eat(b'-') {
            true
        } else {
            self.eat(b'+');
            false
        };
        let h = self.num(3)?;
        if h > 167 {
            return Err("hours out of range".into());
        }
        let mut v = h * 3600;
        if self.eat(b':') {
            let m = self.num(2)?;
            if m > 59 {
                return Err("minutes out of range".into());
            }
            v += m * 60;
            if self.eat(b':') {
                let s = self.num(2)?;
                if s > 59 {
                    return Err("seconds out of range".into());
                }
                v += s;
            }
        }
        Ok(if neg { -v } else { v })
    }

    fn rule(&mut self) -> Result<Rule, String> {
        let date = if self.eat(b'J') {
            let n = self.num(3)?;
            if !(1..=365).contains(&n) {
                return Err("Jn out of range".into());
            }
            RuleDate::Julian1(n as u16)
        } else if self.eat(b'M') {
            let m = self.num(2)?;
            if !self.eat(b'.') {
                return Err("Mm.w.d expected".into());
            }
            let w = self.num(1)?;
            if !self.eat(b'.') {
                return Err("Mm.w.d expected".into());
            }
            let d = self.num(1)?;
            if !(1..=12).contains(&m) || !(1..=5).contains(&w) || d > 6 {
                return Err("Mm.w.d out of range".into());
            }
            RuleDate::Month { month: m as u8, week: w as u8, day: d as u8 }
        } else {
            let n = self.num(3)?;
            if n > 365 {
                return Err("n out of range".into());
            }
            RuleDate::Julian0(n as u16)
        };
        let time = if self.eat(b'/') { self.hms()? } else { 7200 };
        Ok(Rule { date, time })
    }
}

impl Posix {
    pub fn parse(s: &str) -> Result<Posix, String> {
        let mut p = P { s: s.as_bytes(), i: 0 };
        let std_abbr = p.abbr()?;
        let std_utoff = -p.hms()?;
        let dst = if p.peek().is_none() {
            None
        } else {
            let abbr = p.abbr()?;
            let utoff = if matches!(p.peek(), Some(b',') | None) { std_utoff + 3600 } else { -p.hms()? };
            let (start, end) = if p.eat(b',') {
                let a = p.rule()?;
                if !p.eat(b',') {
                    return Err("second rule expected".into());
                }
                (a, p.rule()?)
            } else {
                // no rule: the US rule (POSIX leaves it to the implementation; glibc does this)
                (Rule { date: RuleDate::Month { month: 3, week: 2, day: 0 }, time: 7200 }, Rule { date: RuleDate::Month { month: 11, week: 1, day: 0 }, time: 7200 })
            };
            Some((abbr, utoff, start, end))
        };
        if p.peek().is_some() {
            return Err(format!("trailing characters in TZ string {s:?}"));
        }
        Ok(Posix { std_abbr, std_utoff, dst })
    }

    /// UTC instants of the year's two transitions: (to daylight time, back to standard time).
    pub fn transitions(&self, year: i64) -> Option<(i64, i64)> {
        let (_, dst_off, start, end) = self.dst.as_ref()?;
        let s = rule_local(year, start) - i64::from(self.std_utoff);
        let e = rule_local(year, end) - i64::from(*dst_off);
        Some((s, e))
    }

    /// (utoff, is_dst, abbreviation) at UTC instant `t`.
    pub fn at(&self, t: i64) -> (i32, bool, &str) {
        let Some((abbr, dst_off, _, _)) = &self.dst else { return (self.std_utoff, false, &self.std_abbr) };
        let year = crate::civil::Civil::from_secs(t + i64::from(self.std_utoff)).year;
        let in_dst = |y: i64| -> bool {
            let (s, e) = self.transitions(y).unwrap_or((0, 0));
            if s < e { t >= s && t < e } else { !(t >= e && t < s) }
        };
        // a southern-hemisphere rule (start after end in the year) spans New Year: the year of the
        // standard-time clock decides which pair applies, the neighbour years cover the edges
        let d = in_dst(year);
        if d { (*dst_off, true, abbr) } else { (self.std_utoff, false, &self.std_abbr) }
    }
}

/// Local seconds (since 1970-01-01 of the local clock) of a rule's transition in `year`.
fn rule_local(year: i64, r: &Rule) -> i64 {
    let day = match r.date {
        RuleDate::Julian1(n) => {
            // day n, February 29 not counted: from March on add one day in leap years
            let n = i64::from(n);
            let extra = if is_leap(year) && n >= 60 { 1 } else { 0 };
            days_from_civil(year, 1, 1) + n - 1 + extra
        }
        RuleDate::Julian0(n) => days_from_civil(year, 1, 1) + i64::from(n),
        RuleDate::Month { month, week, day } => {
            let first = days_from_civil(year, u32::from(month), 1);
            // weekday() counts Monday = 0; the rule counts Sunday = 0
            let wd_first = (i64::from(weekday(first)) + 1) % 7;
            let mut d = first + (i64::from(day) - wd_first).rem_euclid(7) + 7 * (i64::from(week) - 1);
            let last = first + i64::from(days_in_month(year, u32::from(month))) - 1;
            while d > last {
                d -= 7;
            }
            d
        }
    };
    day * SECS_PER_DAY + i64::from(r.time)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::civil::Civil;

    fn utc(s: &str) -> i64 {
        // "YYYY-MM-DD HH:MM"
        let y: i64 = s[0..4].parse().unwrap();
        let m: u32 = s[5..7].parse().unwrap();
        let d: u32 = s[8..10].parse().unwrap();
        let h: i64 = s[11..13].parse().unwrap();
        let mi: i64 = s[14..16].parse().unwrap();
        days_from_civil(y, m, d) * 86400 + h * 3600 + mi * 60
    }

    #[test]
    fn fixed_offsets() {
        let p = Posix::parse("IST-5:30").unwrap();
        assert_eq!((p.std_abbr.as_str(), p.std_utoff, p.dst.is_none()), ("IST", 19_800, true));
        assert_eq!(p.at(0), (19_800, false, "IST"));
        let p = Posix::parse("<+0545>-5:45").unwrap();
        assert_eq!(p.std_utoff, 5 * 3600 + 45 * 60);
        assert_eq!(Posix::parse("<-03>3").unwrap().std_utoff, -3 * 3600);
        assert_eq!(Posix::parse("UTC0").unwrap().std_utoff, 0);
    }

    #[test]
    fn europe_rule() {
        let p = Posix::parse("CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        // 2027: last Sunday of March is 03-28, of October 10-31; 01:00 UTC both times
        let (s, e) = p.transitions(2027).unwrap();
        assert_eq!(Civil::from_secs(s).ymd_hms(), "2027-03-28 01:00:00");
        assert_eq!(Civil::from_secs(e).ymd_hms(), "2027-10-31 01:00:00");
        assert_eq!(p.at(s - 1).0, 3600);
        assert_eq!(p.at(s), (7200, true, "CEST"));
        assert_eq!(p.at(e - 1).0, 7200);
        assert_eq!(p.at(e).0, 3600);
        assert!(!p.at(utc("2027-01-15 12:00")).1);
    }

    #[test]
    fn us_and_southern_rules() {
        let p = Posix::parse("EST5EDT,M3.2.0,M11.1.0").unwrap();
        let (s, e) = p.transitions(2027).unwrap();
        assert_eq!(Civil::from_secs(s).ymd_hms(), "2027-03-14 07:00:00"); // 02:00 EST
        assert_eq!(Civil::from_secs(e).ymd_hms(), "2027-11-07 06:00:00"); // 02:00 EDT
        // Lord Howe: +10:30, DST +11 (half an hour), October to April
        let lh = Posix::parse("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0").unwrap();
        assert_eq!(lh.at(utc("2027-01-10 00:00")).0, 11 * 3600, "southern summer");
        assert_eq!(lh.at(utc("2027-07-10 00:00")).0, 10 * 3600 + 1800, "southern winter");
        assert_eq!(lh.at(utc("2027-12-31 23:00")).0, 11 * 3600, "across New Year");
        // the default rule when none is given
        let d = Posix::parse("EST5EDT").unwrap();
        assert_eq!(d.transitions(2027), p.transitions(2027));
    }

    #[test]
    fn julian_rules() {
        // J60 is March 1 in every year; 59 (zero-based) is March 1 only in common years
        let j1 = Rule { date: RuleDate::Julian1(60), time: 0 };
        assert_eq!(Civil::from_secs(rule_local(2028, &j1)).ymd_hms(), "2028-03-01 00:00:00");
        assert_eq!(Civil::from_secs(rule_local(2027, &j1)).ymd_hms(), "2027-03-01 00:00:00");
        let j0 = Rule { date: RuleDate::Julian0(59), time: 0 };
        assert_eq!(Civil::from_secs(rule_local(2028, &j0)).ymd_hms(), "2028-02-29 00:00:00");
        // fifth Sunday = the last one
        let m = Rule { date: RuleDate::Month { month: 2, week: 5, day: 0 }, time: -3600 };
        assert_eq!(Civil::from_secs(rule_local(2027, &m)).ymd_hms(), "2027-02-27 23:00:00");
    }

    #[test]
    fn rejects_garbage() {
        for bad in ["", "AB", "IST", "IST-5:30,x", "CET-1CEST,M3.5.0", "CET-1CEST,M13.5.0,M10.5.0", "X-200", "<+05>", "IST-5:61"] {
            assert!(Posix::parse(bad).is_err(), "{bad}");
        }
    }
}
