//! Wall-clock helpers without a time zone library: Unix seconds, ISO 8601 (UTC) for Discord embed
//! timestamps, a fixed UTC offset for "local" times (config `utc_offset`, default +05:30), and
//! short human durations.

pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// 2024-01-01T00:00:00Z. A board whose clock reads earlier has not synced yet (no RTC battery):
/// daily schedules wait, and ages computed from it are not trusted.
pub const SANE_UNIX: u64 = 1_704_067_200;

/// (year, month, day) from days since 1970-01-01 (Howard Hinnant's algorithm).
pub fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// `2026-12-14T07:05:09Z`
pub fn iso8601(unix: u64) -> String {
    let days = (unix / 86_400) as i64;
    let rem = unix % 86_400;
    let (y, m, d) = civil(days);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, (rem % 3600) / 60, rem % 60)
}

/// `+05:30`, `-03:00`, `+0530`, `Z` or `UTC` -> seconds east of UTC (at most ±14 h).
pub fn parse_offset(s: &str) -> Result<i32, String> {
    let s = s.trim();
    if s.eq_ignore_ascii_case("z") || s.eq_ignore_ascii_case("utc") {
        return Ok(0);
    }
    let bad = || format!("utc_offset \"{s}\": use +HH:MM or -HH:MM (India: +05:30)");
    let (sign, rest) = match s.as_bytes().first() {
        Some(b'+') => (1, &s[1..]),
        Some(b'-') => (-1, &s[1..]),
        _ => return Err(bad()),
    };
    let digits: String = rest.chars().filter(|c| *c != ':').collect();
    if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) || (rest.contains(':') && rest.len() != 5) {
        return Err(bad());
    }
    let h: i32 = digits[..2].parse().map_err(|_| bad())?;
    let m: i32 = digits[2..].parse().map_err(|_| bad())?;
    if h > 14 || m > 59 || (h == 14 && m > 0) {
        return Err(bad());
    }
    Ok(sign * (h * 3600 + m * 60))
}

/// `21:00` -> minutes after midnight.
pub fn parse_hm(s: &str) -> Result<u32, String> {
    let bad = || format!("time \"{s}\": use HH:MM (24 h), e.g. 21:00");
    let (h, m) = s.trim().split_once(':').ok_or_else(bad)?;
    if h.is_empty() || h.len() > 2 || m.len() != 2 {
        return Err(bad());
    }
    let h: u32 = h.parse().map_err(|_| bad())?;
    let m: u32 = m.parse().map_err(|_| bad())?;
    if h > 23 || m > 59 {
        return Err(bad());
    }
    Ok(h * 60 + m)
}

/// (local day number, minute of that day) at a fixed offset.
pub fn local_day_minute(unix: u64, offset_s: i32) -> (i64, u32) {
    let local = unix as i64 + i64::from(offset_s);
    (local.div_euclid(86_400), (local.rem_euclid(86_400) / 60) as u32)
}

/// `14:05` local time at the offset.
pub fn local_hhmm(unix: u64, offset_s: i32) -> String {
    let (_, min) = local_day_minute(unix, offset_s);
    format!("{:02}:{:02}", min / 60, min % 60)
}

/// `+05:30`
pub fn offset_label(offset_s: i32) -> String {
    let sign = if offset_s < 0 { '-' } else { '+' };
    let a = offset_s.unsigned_abs();
    format!("UTC{sign}{:02}:{:02}", a / 3600, (a % 3600) / 60)
}

/// `45 s`, `12 min`, `3 h 05 min`, `2 d 4 h`
pub fn dur(s: u64) -> String {
    match s {
        0..=119 => format!("{s} s"),
        120..=3599 => format!("{} min", s / 60),
        3600..=86_399 => format!("{} h {:02} min", s / 3600, (s % 3600) / 60),
        _ => format!("{} d {} h", s / 86_400, (s % 86_400) / 3600),
    }
}

/// `12 s ago`, `5 min ago`, `in 3 min` (clock skew), relative to `now`.
pub fn ago(then: u64, now: u64) -> String {
    if then > now {
        "just now".into()
    } else {
        format!("{} ago", dur(now - then))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_and_civil() {
        assert_eq!(iso8601(0), "1970-01-01T00:00:00Z");
        assert_eq!(iso8601(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(iso8601(1_797_224_709), "2026-12-14T05:05:09Z");
        assert_eq!(civil(-1), (1969, 12, 31));
    }

    #[test]
    fn offsets_and_times() {
        assert_eq!(parse_offset("+05:30").unwrap(), 19_800);
        assert_eq!(parse_offset("+0530").unwrap(), 19_800);
        assert_eq!(parse_offset("-03:00").unwrap(), -10_800);
        assert_eq!(parse_offset("UTC").unwrap(), 0);
        for bad in ["05:30", "+5:30", "+15:00", "+05:60", "+05:3", "x", "", "+05:30:00"] {
            assert!(parse_offset(bad).is_err(), "{bad}");
        }
        assert_eq!(parse_hm("21:00").unwrap(), 1260);
        assert_eq!(parse_hm("7:05").unwrap(), 425);
        for bad in ["24:00", "21:60", "2100", "21:0", "", "a:bc"] {
            assert!(parse_hm(bad).is_err(), "{bad}");
        }
        // 2026-12-14 05:05:09 UTC is 10:35 in India, same day
        let t = 1_797_224_709;
        assert_eq!(local_hhmm(t, 19_800), "10:35");
        let (d_utc, _) = local_day_minute(t, 0);
        let (d_late, m) = local_day_minute(t + 15 * 3600, 19_800);
        assert_eq!(d_late, d_utc + 1, "20:05 UTC is the next day in India");
        assert_eq!(m, 95);
        assert_eq!(offset_label(19_800), "UTC+05:30");
        assert_eq!(offset_label(-10_800), "UTC-03:00");
    }

    #[test]
    fn durations() {
        assert_eq!(dur(45), "45 s");
        assert_eq!(dur(119), "119 s");
        assert_eq!(dur(720), "12 min");
        assert_eq!(dur(3 * 3600 + 300), "3 h 05 min");
        assert_eq!(dur(2 * 86_400 + 4 * 3600 + 7), "2 d 4 h");
        assert_eq!(ago(100, 160), "60 s ago");
        assert_eq!(ago(200, 100), "just now");
    }
}
