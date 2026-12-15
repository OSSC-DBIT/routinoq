//! Line charts and sparklines as inline SVG, rendered on the server. The CSP forbids script and
//! inline style, so geometry and font size are presentation attributes and the colours are classes
//! that style.css maps to the theme (light or dark): `s1`/`f1` the ink, `s2`/`f2` the muted grey,
//! dashed, so the two series differ by more than colour; `g`
//! grid, `ax` axis, `rg` the ring around the latest value (the card colour). Every text goes
//! through html::esc.
//!
//! Sized for a phone: the 480-unit-wide box fills about 330 px on an iPhone, so the 13-unit labels
//! show at about 9 px. A legend names every line; the tables carry the numbers.

use crate::html::esc;
use std::fmt::Write as _;

/// Series classes (style.css): the ink, solid; the muted grey, dashed.
pub const SERIES1: &str = "1";
pub const SERIES2: &str = "2";
const W: f64 = 480.0;
const H: f64 = 200.0;
const LEFT: f64 = 84.0;
const RIGHT: f64 = 16.0;
const TOP: f64 = 28.0;
const BOTTOM: f64 = 24.0;
/// Label size in viewBox units, and the average width of one of its characters (legend spacing).
const FONT: f64 = 13.0;
const CHAR_W: f64 = 7.7;
/// At most this many points per line (about one per 2 px); more are averaged per x bucket.
pub const MAX_POINTS: usize = 320;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// stored as bit/s, shown with k/M/G (powers of 1000)
    Bits,
    Percent,
    Celsius,
    MegaBytes,
    PerSecond,
}

pub struct Line<'a> {
    pub label: &'a str,
    /// SERIES1 or SERIES2
    pub color: &'static str,
    /// (unix time, value), oldest first
    pub points: Vec<(u64, f32)>,
}

/// At most 3 significant digits, no trailing zeros: 0.25, 2.5, 12.5, 125, 1250.
pub fn num(v: f64) -> String {
    let a = v.abs();
    let d = if a >= 100.0 || a == 0.0 { 0 } else if a >= 10.0 { 1 } else { 2 };
    let s = format!("{v:.d$}");
    let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.').to_string() } else { s };
    if s == "-0" { "0".into() } else { s }
}

pub fn bits(v: f64) -> String {
    let a = v.abs();
    let (div, p) = if a >= 1e9 {
        (1e9, "G")
    } else if a >= 1e6 {
        (1e6, "M")
    } else if a >= 1e3 {
        (1e3, "k")
    } else {
        (1.0, "")
    };
    format!("{} {p}bit/s", num(v / div))
}

pub fn value(v: f64, unit: Unit) -> String {
    match unit {
        Unit::Bits => bits(v),
        Unit::Percent => format!("{} %", num(v)),
        Unit::Celsius => format!("{} °C", num(v)),
        Unit::MegaBytes => format!("{} MB", num(v)),
        Unit::PerSecond => format!("{}/s", num(v)),
    }
}

/// 1, 2, 2.5 or 5 times a power of ten, at least `x`.
fn nice(x: f64) -> f64 {
    let e = 10f64.powf(x.log10().floor());
    let f = x / e;
    let n = if f <= 1.0 {
        1.0
    } else if f <= 2.0 {
        2.0
    } else if f <= 2.5 {
        2.5
    } else if f <= 5.0 {
        5.0
    } else {
        10.0
    };
    n * e
}

/// (bottom, top, grid step) of the y axis for data in `range` (None: no data).
fn axis(unit: Unit, range: Option<(f64, f64)>) -> (f64, f64, f64) {
    if unit == Unit::Percent {
        return (0.0, 100.0, 25.0);
    }
    let (lo, hi) = match (unit, range) {
        (Unit::Celsius, Some((lo, hi))) => (lo - 2.0, hi + 2.0),
        (_, Some((lo, hi))) => (lo.min(0.0), hi),
        (_, None) => (0.0, 0.0),
    };
    let min_span = match unit {
        Unit::Bits => 1000.0,
        Unit::Celsius => 10.0,
        _ => 1.0,
    };
    let hi = hi.max(lo + min_span);
    let step = nice((hi - lo) / 4.0);
    let lo = (lo / step).floor() * step;
    let hi = ((hi / step).ceil() * step).max(lo + step);
    (lo, hi, step)
}

/// Points inside [start, end], averaged per bucket of `bucket_s` seconds; (time, value) as f64.
fn decimate(points: &[(u64, f32)], start: u64, end: u64, bucket_s: f64) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    let mut cur: Option<(i64, f64, f64, f64)> = None; // bucket, sum t, sum v, n
    for &(t, v) in points {
        if t < start || t > end || !v.is_finite() {
            continue;
        }
        let b = ((t - start) as f64 / bucket_s) as i64;
        match &mut cur {
            Some(c) if c.0 == b => {
                c.1 += t as f64;
                c.2 += f64::from(v);
                c.3 += 1.0;
            }
            _ => {
                if let Some(c) = cur.take() {
                    out.push((c.1 / c.3, c.2 / c.3));
                }
                cur = Some((b, t as f64, f64::from(v), 1.0));
            }
        }
    }
    if let Some(c) = cur {
        out.push((c.1 / c.3, c.2 / c.3));
    }
    out
}

/// "-10 min", "-4 h", "-5 d" or "now".
fn rel(off: u64) -> String {
    match off {
        0 => "now".into(),
        1..7200 => format!("-{} min", off / 60),
        7200..259_200 => format!("-{} h", off / 3600),
        _ => format!("-{} d", off / 86_400),
    }
}

/// A chart of `lines` over the `span` seconds up to `end`. Points further apart than `gap_s`
/// (and the bucket width) are not joined: no data in between.
pub fn svg(title: &str, unit: Unit, end: u64, span: u64, gap_s: u64, lines: &[Line]) -> String {
    let span = span.max(1);
    let start = end.saturating_sub(span);
    let (pw, ph) = (W - LEFT - RIGHT, H - TOP - BOTTOM);
    let bucket_s = span as f64 / MAX_POINTS as f64;
    let gap = (gap_s as f64).max(2.5 * bucket_s);
    let pts: Vec<Vec<(f64, f64)>> = lines.iter().map(|l| decimate(&l.points, start, end, bucket_s)).collect();
    let (lo, hi) = pts.iter().flatten().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p.1), hi.max(p.1)));
    let has_data = hi.is_finite();
    let (y0, y1, step) = axis(unit, has_data.then_some((lo, hi)));
    let x = |t: f64| LEFT + (t - start as f64) / span as f64 * pw;
    let y = |v: f64| TOP + ph - (v.clamp(y0, y1) - y0) / (y1 - y0) * ph;
    let t = esc(title);
    let mut o = String::with_capacity(2048 + pts.iter().map(|p| p.len() * 14).sum::<usize>());
    let _ = write!(
        o,
        "<svg class=\"chart\" viewBox=\"0 0 {W} {H}\" width=\"100%\" role=\"img\" aria-label=\"{t}\" font-size=\"{FONT}\"><title>{t}</title>"
    );
    // y grid and labels
    let n = ((y1 - y0) / step).round().max(1.0) as usize;
    for i in 0..=n {
        let v = y0 + step * i as f64;
        let yy = y(v);
        let _ = write!(
            o,
            "<line class=\"{}\" x1=\"{LEFT}\" y1=\"{yy:.1}\" x2=\"{:.1}\" y2=\"{yy:.1}\" stroke-width=\"1\"/><text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"end\">{}</text>",
            if i == 0 { "ax" } else { "g" },
            W - RIGHT,
            LEFT - 6.0,
            yy + 4.0,
            esc(&value(v, unit))
        );
    }
    // x ticks, relative to now (no time zone on the board, no script in the page)
    let tick = if span <= 3600 {
        120
    } else if span <= 2 * 86_400 {
        4 * 3600
    } else {
        5 * 86_400
    };
    let mut off = 0;
    while off <= span {
        let xx = x((end - off) as f64);
        let anchor = if off == 0 {
            "end"
        } else if off + tick > span {
            "start"
        } else {
            "middle"
        };
        let _ = write!(
            o,
            "<line class=\"ax\" x1=\"{xx:.1}\" y1=\"{:.1}\" x2=\"{xx:.1}\" y2=\"{:.1}\" stroke-width=\"1\"/><text x=\"{xx:.1}\" y=\"{:.1}\" text-anchor=\"{anchor}\">{}</text>",
            TOP + ph,
            TOP + ph + 4.0,
            H - 6.0,
            esc(&rel(off))
        );
        off += tick;
    }
    // legend: a short line key and the name (text in ink, never in the series colour)
    if lines.len() > 1 {
        let mut lx = LEFT;
        for l in lines {
            let _ = write!(
                o,
                "<line class=\"s{}\" x1=\"{lx:.1}\" y1=\"11\" x2=\"{:.1}\" y2=\"11\" stroke-width=\"2.5\" stroke-linecap=\"round\"/><text x=\"{:.1}\" y=\"15\">{}</text>",
                l.color,
                lx + 16.0,
                lx + 22.0,
                esc(l.label)
            );
            lx += 22.0 + CHAR_W * l.label.chars().count() as f64 + 18.0;
        }
    }
    if !has_data {
        // between two grid lines, not on one
        let _ = write!(o, "<text x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">no data yet</text>", LEFT + pw / 2.0, TOP + ph * 0.375 + 4.0);
    }
    for (l, p) in lines.iter().zip(&pts) {
        let mut seg: Vec<(f64, f64)> = Vec::new();
        let flush = |seg: &mut Vec<(f64, f64)>, o: &mut String| {
            match seg.len() {
                0 => {}
                1 => {
                    let _ = write!(o, "<circle class=\"f{}\" cx=\"{:.1}\" cy=\"{:.1}\" r=\"3\"/>", l.color, x(seg[0].0), y(seg[0].1));
                }
                _ => {
                    let _ = write!(o, "<polyline class=\"s{}\" fill=\"none\" stroke-width=\"2\" stroke-linejoin=\"round\" stroke-linecap=\"round\" points=\"", l.color);
                    for (i, (t, v)) in seg.iter().enumerate() {
                        let _ = write!(o, "{}{:.1},{:.1}", if i == 0 { "" } else { " " }, x(*t), y(*v));
                    }
                    o.push_str("\"/>");
                }
            }
            seg.clear();
        };
        for &(t, v) in p {
            if seg.last().is_some_and(|&(pt, _)| t - pt > gap) {
                flush(&mut seg, &mut o);
            }
            seg.push((t, v));
        }
        flush(&mut seg, &mut o);
        // the latest value: a dot with a ring in the surface colour
        if let Some(&(t, v)) = p.last() {
            let _ = write!(o, "<circle class=\"f{} rg\" cx=\"{:.1}\" cy=\"{:.1}\" r=\"4\" stroke-width=\"2\"/>", l.color, x(t), y(v));
        }
    }
    o.push_str("</svg>");
    o
}

/// A sparkline of the `span` seconds up to `end`: no axes, a line and a faint area, scaled to its
/// own range (from 0 for rates). Empty data still reserves the space (no layout shift).
pub fn spark(points: &[(u64, f32)], end: u64, span: u64, from_zero: bool) -> String {
    const SW: f64 = 120.0;
    const SH: f64 = 30.0;
    let start = end.saturating_sub(span.max(1));
    let pts = decimate(points, start, end, span.max(1) as f64 / 60.0);
    let mut o = format!("<svg class=\"spark\" viewBox=\"0 0 {SW} {SH}\" preserveAspectRatio=\"none\" aria-hidden=\"true\">");
    if pts.len() >= 2 {
        let (mut lo, mut hi) = pts.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| (lo.min(p.1), hi.max(p.1)));
        if from_zero {
            lo = lo.min(0.0);
        }
        if hi - lo < 1e-9 {
            hi = lo + 1.0;
        }
        // from the first point: right after a start there is only a little data
        let t0 = pts[0].0;
        let w = (end as f64 - t0).max(1.0);
        let x = |t: f64| ((t - t0) / w * SW).clamp(0.0, SW);
        let y = |v: f64| 2.0 + (SH - 4.0) * (1.0 - (v - lo) / (hi - lo));
        let line: Vec<String> = pts.iter().map(|(t, v)| format!("{:.1},{:.1}", x(*t), y(*v))).collect();
        let _ = write!(
            o,
            "<polygon class=\"sa\" points=\"{:.1},{SH} {} {:.1},{SH}\"/><polyline class=\"sl\" vector-effect=\"non-scaling-stroke\" points=\"{}\"/>",
            x(pts[0].0),
            line.join(" "),
            x(pts[pts.len() - 1].0),
            line.join(" ")
        );
    }
    o.push_str("</svg>");
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    const END: u64 = 1_797_000_000;

    fn line(points: Vec<(u64, f32)>) -> Line<'static> {
        Line { label: "received", color: SERIES1, points }
    }

    /// Every number inside points="..." and the circle centres is finite and inside the box.
    fn geometry_ok(svg: &str) {
        for part in svg.split("points=\"").skip(1) {
            let pts = part.split('"').next().unwrap();
            for xy in pts.split(' ') {
                let (a, b) = xy.split_once(',').unwrap();
                let (a, b): (f64, f64) = (a.parse().unwrap(), b.parse().unwrap());
                assert!((0.0..=W).contains(&a) && (0.0..=H).contains(&b), "{xy} in {svg}");
            }
        }
        assert!(!svg.contains("NaN") && !svg.contains("inf"), "{svg}");
    }

    #[test]
    fn units() {
        assert_eq!(bits(0.0), "0 bit/s");
        assert_eq!(bits(999.0), "999 bit/s");
        assert_eq!(bits(1000.0), "1 kbit/s");
        assert_eq!(bits(1500.0), "1.5 kbit/s");
        assert_eq!(bits(12_345_678.0), "12.3 Mbit/s");
        assert_eq!(bits(250_000_000.0), "250 Mbit/s");
        assert_eq!(bits(1.25e9), "1.25 Gbit/s");
        assert_eq!(value(47.26, Unit::Celsius), "47.3 °C");
        assert_eq!(value(100.0, Unit::Percent), "100 %");
        assert_eq!(value(0.5, Unit::PerSecond), "0.5/s");
        assert_eq!(value(512.0, Unit::MegaBytes), "512 MB");
        assert_eq!(num(-0.001), "0");
        assert_eq!((nice(0.8), nice(3.0), nice(2.2), nice(7.0)), (1.0, 5.0, 2.5, 10.0));
        // axis: rates from 0 with round steps; an all-zero chart still has a scale
        assert_eq!(axis(Unit::Bits, Some((0.0, 3_300_000.0))), (0.0, 4_000_000.0, 1_000_000.0));
        assert_eq!(axis(Unit::Bits, Some((0.0, 0.0))), (0.0, 1000.0, 250.0));
        assert_eq!(axis(Unit::Bits, None), (0.0, 1000.0, 250.0));
        assert_eq!(axis(Unit::Celsius, Some((44.0, 52.0))), (40.0, 55.0, 5.0));
        assert_eq!(axis(Unit::Percent, Some((3.0, 7.0))), (0.0, 100.0, 25.0));
        assert_eq!((rel(0), rel(600), rel(86_400), rel(30 * 86_400)), ("now".to_string(), "-10 min".to_string(), "-24 h".to_string(), "-30 d".to_string()));
    }

    #[test]
    fn axis_labels_carry_units() {
        let s = svg("wan", Unit::Bits, END, 600, 5, &[line(vec![(END - 10, 3_300_000.0)])]);
        for l in ["0 bit/s", "1 Mbit/s", "2 Mbit/s", "3 Mbit/s", "4 Mbit/s", "-10 min", "-4 min", "now"] {
            assert!(s.contains(&format!(">{l}</text>")), "{l} missing in {s}");
        }
        let s = svg("t", Unit::Celsius, END, 86_400, 60, &[line(vec![(END - 60, 47.0), (END, 49.0)])]);
        assert!(s.contains(">50 °C</text>") && s.contains(">-24 h</text>") && s.contains(">-12 h</text>"));
        let s = svg("m", Unit::Percent, END, 30 * 86_400, 3600, &[]);
        assert!(s.contains(">100 %</text>") && s.contains(">-30 d</text>") && s.contains(">-15 d</text>"));
    }

    #[test]
    fn empty_and_single_point() {
        let empty = svg("Nothing", Unit::Bits, END, 600, 5, &[line(vec![]), Line { label: "sent", color: SERIES2, points: vec![] }]);
        assert!(empty.starts_with("<svg") && empty.ends_with("</svg>"));
        assert!(empty.contains("no data yet") && !empty.contains("<polyline") && !empty.contains("<circle"));
        geometry_ok(&empty);
        // NaN and out-of-range points count as no data
        let nan = svg("x", Unit::Bits, END, 600, 5, &[line(vec![(END - 5, f32::NAN), (END - 9999, 1.0), (END + 50, 1.0)])]);
        assert!(nan.contains("no data yet"));
        geometry_ok(&nan);
        // one point: a dot (a one-point polyline draws nothing)
        let one = svg("One", Unit::Bits, END, 600, 5, &[line(vec![(END - 30, 5000.0)])]);
        assert!(!one.contains("<polyline") && one.contains("<circle") && !one.contains("no data yet"));
        geometry_ok(&one);
        // all zeros: a flat line on the baseline, not a division by zero
        let zero = svg("Zero", Unit::Bits, END, 600, 5, &[line((0..10).map(|i| (END - 50 + i * 5, 0.0)).collect())]);
        assert!(zero.contains("<polyline"));
        geometry_ok(&zero);
    }

    #[test]
    fn gaps_split_lines_and_long_series_are_decimated() {
        let mut p: Vec<(u64, f32)> = (0..20).map(|i| (END - 600 + i * 5, 1000.0)).collect();
        p.extend((0..20).map(|i| (END - 200 + i * 5, 2000.0)));
        let s = svg("gap", Unit::Bits, END, 600, 13, &[line(p)]);
        assert_eq!(s.matches("<polyline").count(), 2);
        geometry_ok(&s);
        // 30 days of minute rows would be 43200 points: capped
        let many: Vec<(u64, f32)> = (0..43_200u64).map(|i| (END - 43_200 * 60 + i * 60, (i % 97) as f32 * 1e6)).collect();
        let s = svg("many", Unit::Bits, END, 30 * 86_400, 60, &[line(many)]);
        let pts = s.split("points=\"").nth(1).unwrap().split('"').next().unwrap().split(' ').count();
        assert!(pts <= MAX_POINTS + 1, "{pts}");
        assert!(s.len() < 16 * 1024, "{}", s.len());
        geometry_ok(&s);
    }

    #[test]
    fn every_text_is_escaped() {
        let h = "\"><script>alert(1)</script><svg onload=x>";
        let s = svg(h, Unit::Bits, END, 600, 5, &[Line { label: h, color: SERIES1, points: vec![(END, 1.0)] }, Line { label: h, color: SERIES2, points: vec![] }]);
        assert!(!s.contains("<script") && !s.contains(h));
        assert_eq!(s.matches("<svg").count(), 1);
        assert!(s.contains("&lt;script&gt;"));
        assert!(!s.contains("style="));
        // colours come from the theme (classes), never from the markup
        assert!(!s.contains('#') && !s.contains("fill=\"rgb") && s.contains("class=\"f1 rg\""));
    }

    #[test]
    fn sparklines() {
        let pts: Vec<(u64, f32)> = (0..20).map(|i| (END - 600 + i * 30, (i % 5) as f32)).collect();
        let s = spark(&pts, END, 600, true);
        assert!(s.starts_with("<svg class=\"spark\"") && s.contains("<polyline class=\"sl\"") && s.contains("<polygon class=\"sa\""));
        geometry_ok(&s);
        // nothing (or one point): the box only, no NaN from a zero range
        assert_eq!(spark(&[], END, 600, true), "<svg class=\"spark\" viewBox=\"0 0 120 30\" preserveAspectRatio=\"none\" aria-hidden=\"true\"></svg>");
        let flat = spark(&[(END - 10, 5.0), (END, 5.0)], END, 600, false);
        assert!(!flat.contains("NaN") && flat.contains("<polyline"));
    }
}
