//! Turning numbers into short words, the same way `crates/rdash/assets/app.js` does for the page.

use std::cell::Cell;

thread_local! {
    /// Speeds in bytes, and a clock of twelve hours: the same for everything on the screen, so it is set once for a
    /// drawing (`style`) and not handed to every number.
    static BYTES: Cell<bool> = const { Cell::new(false) };
    static TWELVE: Cell<bool> = const { Cell::new(false) };
}

/// How numbers are written from now on (in this thread).
pub fn style(bytes: bool, twelve: bool) {
    BYTES.with(|b| b.set(bytes));
    TWELVE.with(|t| t.set(twelve));
}

/// How many bits the unit has, and its names: for a thousand, a million and a thousand million.
fn unit() -> (f64, [&'static str; 3]) {
    if BYTES.with(Cell::get) { (8.0, ["kB/s", "MB/s", "GB/s"]) } else { (1.0, ["kbit/s", "Mbit/s", "Gbit/s"]) }
}

/// The time of day.
pub fn hm(t: &rtime::Civil) -> String {
    if TWELVE.with(Cell::get) { format!("{}:{:02} {}", (t.hour + 11) % 12 + 1, t.minute, if t.hour < 12 { "am" } else { "pm" }) } else { t.hm() }
}

/// Three significant figures: 2 decimals below 10, 1 below 100, none above.
fn three(v: f64) -> String {
    if v < 9.995 {
        format!("{v:.2}")
    } else if v < 99.95 {
        format!("{v:.1}")
    } else {
        format!("{v:.0}")
    }
}

/// A bit/s rate as a number and its unit, e.g. ("12.3", "Mbit/s") or ("1.54", "MB/s"); no unit when there is no number.
pub fn rate_parts(v: Option<u64>) -> (String, &'static str) {
    let Some(v) = v else { return ("–".into(), "") };
    let (bits, [k, m, g]) = unit();
    let v = v as f64 / bits;
    if v >= 1e9 {
        (three(v / 1e9), g)
    } else if v >= 1e6 {
        (three(v / 1e6), m)
    } else {
        (format!("{}", (v / 1e3).round()), k)
    }
}

/// A whole number of Mbit/s, as limits and Wi-Fi links have it.
pub fn limit(mbit: f64) -> String {
    if unit().0 == 1.0 { format!("{mbit:.0} Mbit/s") } else { rate(Some((mbit * 1e6) as u64)) }
}

/// The unit for a graph that goes up to `top` bit/s: how many bits it has, its name, and that in one letter.
pub fn scale(top: f64) -> (f64, &'static str, &'static str) {
    let (bits, [k, m, g]) = unit();
    match top * 1.001 / bits {
        v if v >= 1e9 => (1e9 * bits, g, "G"),
        v if v >= 1e6 => (1e6 * bits, m, "M"),
        _ => (1e3 * bits, k, "k"),
    }
}

/// A bit/s rate as a short string, e.g. "12.3 Mbit/s", "0 kbit/s".
pub fn rate(v: Option<u64>) -> String {
    let (n, unit) = rate_parts(v);
    if unit.is_empty() { n } else { format!("{n} {unit}") }
}

/// A byte count as a short string, e.g. "3.21 GB", "48 kB".
pub fn bytes(v: Option<u64>) -> String {
    let Some(v) = v else { return "–".into() };
    let v = v as f64;
    for (n, u) in [(1e12, "TB"), (1e9, "GB"), (1e6, "MB")] {
        if v >= n {
            return format!("{} {u}", three(v / n));
        }
    }
    format!("{} kB", (v / 1e3).round())
}

/// A duration in seconds as a short span, e.g. "3 d 4 h", "12 min", "9 s".
pub fn span(s: Option<u64>) -> String {
    let Some(s) = s else { return "–".into() };
    let (d, h, m) = (s / 86400, (s / 3600) % 24, (s / 60) % 60);
    if d > 0 {
        if h > 0 { format!("{d} d {h} h") } else { format!("{d} d") }
    } else if h > 0 {
        if m > 0 { format!("{h} h {m} min") } else { format!("{h} h") }
    } else if m > 0 {
        format!("{m} min")
    } else {
        format!("{s} s")
    }
}

/// A round number for a scale: "0", "20", "2.5".
pub fn plain(v: f64) -> String {
    if (v - v.round()).abs() < 1e-6 { format!("{v:.0}") } else { format!("{v:.1}") }
}

/// A thousands-separated integer, e.g. "85,523".
pub fn thousands(v: u64) -> String {
    let s = v.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    let bytes = s.as_bytes();
    for (i, b) in bytes.iter().enumerate() {
        if i > 0 && (bytes.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(*b as char);
    }
    out
}

/// Signal strength from dBm: 0..=4 bars and a word, like the page.
pub fn signal(dbm: Option<i32>) -> (u8, &'static str) {
    match dbm {
        None => (0, "unknown"),
        Some(d) if d >= -55 => (4, "Strong"),
        Some(d) if d >= -67 => (3, "Good"),
        Some(d) if d >= -75 => (2, "Fair"),
        Some(_) => (1, "Weak"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rates() {
        assert_eq!(rate(None), "–");
        assert_eq!(rate(Some(0)), "0 kbit/s");
        assert_eq!(rate(Some(12_300)), "12 kbit/s");
        assert_eq!(rate(Some(1_000_000)), "1.00 Mbit/s");
        assert_eq!(rate(Some(12_340_000)), "12.3 Mbit/s");
        assert_eq!(rate(Some(2_500_000_000)), "2.50 Gbit/s");
    }

    #[test]
    fn as_somebody_likes_it() {
        let at = |hour, minute| rtime::Civil { hour, minute, ..rtime::Civil::from_secs(0) };
        assert_eq!((hm(&at(18, 5)), limit(300.0), scale(2e6)), ("18:05".into(), "300 Mbit/s".into(), (1e6, "Mbit/s", "M")));
        style(true, true);
        assert_eq!([at(0, 5), at(11, 59), at(12, 0), at(18, 5)].map(|t| hm(&t)), ["12:05 am", "11:59 am", "12:00 pm", "6:05 pm"]);
        assert_eq!((rate(Some(12_340_000)), rate(Some(80_000)), limit(300.0)), ("1.54 MB/s".into(), "10 kB/s".into(), "37.5 MB/s".into()));
        assert_eq!((scale(8e6), scale(7e6)), ((8e6, "MB/s", "M"), (8e3, "kB/s", "k")));
        style(false, false);
    }

    #[test]
    fn byte_counts() {
        assert_eq!(bytes(Some(48_000)), "48 kB");
        assert_eq!(bytes(Some(3_210_000_000)), "3.21 GB");
        assert_eq!(bytes(None), "–");
    }

    #[test]
    fn spans() {
        assert_eq!(span(Some(9)), "9 s");
        assert_eq!(span(Some(125)), "2 min");
        assert_eq!(span(Some(3700)), "1 h 1 min");
        assert_eq!(span(Some(100_000)), "1 d 3 h");
        assert_eq!((span(Some(86_400)), span(Some(7200))), ("1 d".into(), "2 h".into()));
    }

    #[test]
    fn groups() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(42), "42");
        assert_eq!(thousands(85_523), "85,523");
        assert_eq!(thousands(1_000_000), "1,000,000");
    }

    #[test]
    fn bars() {
        assert_eq!(signal(None).0, 0);
        assert_eq!(signal(Some(-50)), (4, "Strong"));
        assert_eq!(signal(Some(-90)), (1, "Weak"));
    }
}
