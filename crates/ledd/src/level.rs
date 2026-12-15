//! Which level the matrix should show now: the night level inside the night window (local time),
//! the normal one outside it. Pure: the zone and the instant are passed in.

use crate::config::Config;
use rtime::Tz;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Want {
    pub level: u8,
    pub night: bool,
    /// When the wanted level changes next (unix s, within 8 days).
    pub next_change: Option<i64>,
}

pub fn wanted(cfg: &Config, tz: &Tz, now: i64) -> Want {
    let Some(n) = &cfg.night else { return Want { level: cfg.brightness, night: false, next_change: None } };
    let ws = [n.window];
    let night = rtime::active_at(&ws, tz, now);
    // a night level equal to the day level changes nothing visible
    let next_change = if n.brightness == cfg.brightness { None } else { rtime::next_change(&ws, tz, now) };
    Want { level: if night { n.brightness } else { cfg.brightness }, night, next_change }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtime::civil::days_from_civil;

    fn utc(y: i64, m: u32, d: u32, h: i64, mi: i64) -> i64 {
        days_from_civil(y, m, d) * 86_400 + h * 3600 + mi * 60
    }

    fn zone(name: &str) -> Tz {
        let p = format!("{}/../rtime/testdata/{}.tzif", env!("CARGO_MANIFEST_DIR"), name.replace('/', "_"));
        Tz::parse(&std::fs::read(p).unwrap(), name).unwrap()
    }

    #[test]
    fn overnight_in_kolkata() {
        let c = Config::parse("brightness = 6\n[night]\nenabled = true\nfrom = \"22:00\"\nto = \"07:00\"\nbrightness = 1\n").unwrap();
        let k = zone("Asia/Kolkata");
        // Monday 2026-12-14 21:59 IST = 16:29 UTC: day level; 22:00 IST: night until Tue 07:00 IST
        let t = utc(2026, 12, 14, 16, 29);
        assert_eq!(wanted(&c, &k, t), Want { level: 6, night: false, next_change: Some(t + 60) });
        assert_eq!(wanted(&c, &k, t + 60), Want { level: 1, night: true, next_change: Some(utc(2026, 12, 15, 1, 30)) });
        assert_eq!(wanted(&c, &k, utc(2026, 12, 15, 1, 29)).level, 1, "06:59 IST");
        assert_eq!(wanted(&c, &k, utc(2026, 12, 15, 1, 30)).level, 6, "07:00 IST");
        // the same instant read in UTC is still daytime
        assert!(!wanted(&c, &Tz::utc(), t + 60).night);
    }

    #[test]
    fn weekend_nights_and_dst() {
        // Friday and Saturday nights only, Berlin: the night that contains the 2027-03-28 change
        let c = Config::parse("[night]\nenabled = true\ndays = [\"sat\"]\nfrom = \"23:00\"\nto = \"06:00\"\nbrightness = 0\n").unwrap();
        let b = zone("Europe/Berlin");
        // Saturday 2027-03-27 23:00 CET = 22:00 UTC; Sunday 06:00 CEST = 04:00 UTC (a 6 h night)
        let start = utc(2027, 3, 27, 22, 0);
        assert_eq!(wanted(&c, &b, start - 60).level, 7);
        let w = wanted(&c, &b, start);
        assert_eq!((w.level, w.night, w.next_change), (0, true, Some(utc(2027, 3, 28, 4, 0))));
        assert_eq!(wanted(&c, &b, utc(2027, 3, 28, 4, 0)).level, 7);
        // Friday night is not listed
        assert!(!wanted(&c, &b, utc(2027, 3, 26, 23, 0)).night);
    }

    #[test]
    fn no_night_or_same_level() {
        let k = zone("Asia/Kolkata");
        let off = Config::parse("brightness = 0\n").unwrap();
        assert_eq!(wanted(&off, &k, 0), Want { level: 0, night: false, next_change: None });
        let same = Config::parse("brightness = 3\n[night]\nenabled = true\nbrightness = 3\n").unwrap();
        assert_eq!(wanted(&same, &k, 0).next_change, None);
        let disabled = Config::parse("[night]\nenabled = false\n").unwrap();
        assert_eq!(wanted(&disabled, &k, utc(2026, 12, 14, 18, 0)).level, 7, "23:30 IST, but night mode is off");
    }
}
