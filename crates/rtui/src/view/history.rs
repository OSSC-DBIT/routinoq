//! The line over hours, as a graph or a table, and the router's own numbers of the last minutes. All of it is
//! what this program has seen since it was started: nothing is stored on the router.

use super::Cx;
use super::overview::cpu_graph;
use super::widgets::{live_ticks, panel, window_words};
use crate::app::{Drawn, Series};
use crate::fmt;
use crate::graph::{Trace, Traffic, nice};
use crate::sample::Point;
use crate::theme::{Icon, mix};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::Widget;

pub fn draw(buf: &mut Buffer, area: Rect, cx: &Cx, out: &mut Drawn) {
    let small = if area.height >= 20 && area.width >= 72 { (area.height / 3).min(12) } else { 0 };
    let [top, low] = Layout::vertical([Constraint::Fill(1), Constraint::Length(small)]).areas(area);
    let window = cx.app.set.day();
    let seen = cx.v.day.covered_s;
    let since = if (seen as f64) < window { format!("{}, counting for {}", window_words(window), fmt::span(Some(seen))) } else { window_words(window) };
    let from = cx.v.mono - window;
    let peak = |f: fn(&Point) -> Option<u64>| fmt::rate(cx.v.minutes.iter().filter(|p| p.t > from).filter_map(f).max());
    let right = format!("busiest minute ↓ {}  ↑ {}", peak(|p| p.down), peak(|p| p.up));
    let inner = panel(buf, top, cx, cx.th.net, (Icon::History, "Traffic"), &since, &right);
    if cx.app.table {
        table(buf, inner, cx, window, out);
    } else {
        // the minute that is still running moves every second; the graph of an hour can show it
        let when = |end: f64, len: f64| {
            let t = |ago: f64| fmt::hm(&cx.app.local(cx.v.wall - ago));
            if len < 60.0 { t(end) } else { format!("{} to {}", t(end + len), t(end)) }
        };
        Traffic { points: &cx.v.minutes, now: cx.v.mono, window, ticks: &day_ticks(cx, window), cursor: cx.app.mouse, when: &when, theme: cx.th }.render(inner, buf);
    }
    if small == 0 {
        return;
    }
    let [a, b, c] = Layout::horizontal([Constraint::Fill(1); 3]).areas(low);
    let v = cx.v;
    let inner = panel(buf, a, cx, cx.th.sys, (Icon::Cpu, "CPU"), "", &v.cpu.map(|c| format!("{c:.0}%")).unwrap_or_default());
    cpu_graph(buf, inner, cx);
    let inner = panel(buf, b, cx, cx.th.sys, (Icon::Temp, "Temp"), "", &v.temp.c.map(|c| format!("{c:.1} °C")).unwrap_or_default());
    temp_graph(buf, inner, cx);
    let qps = v.dns.as_ref().and_then(|d| d.qps);
    let inner = panel(buf, c, cx, cx.th.world, (Icon::Dns, "Lookups"), "a second", &qps.map(|q| format!("{q:.0}")).unwrap_or_default());
    lookups(buf, inner, cx);
}

/// Full at the alert.
pub fn temp_graph(buf: &mut Buffer, area: Rect, cx: &Cx) {
    trace(buf, area, cx, &cx.data.temp, cx.v.temp.limit(), &|v| format!("{v:.0}°"), &|k| cx.th.heat(k));
}

pub fn lookups(buf: &mut Buffer, area: Rect, cx: &Cx) {
    let from = cx.v.mono - cx.live;
    let most = cx.data.qps.iter().filter(|p| p.0 > from).filter_map(|p| p.2).fold(5.0, f64::max);
    trace(buf, area, cx, &cx.data.qps, nice(most), &fmt::plain, &|k| mix(cx.th.world, cx.th.good, k));
}

fn trace(buf: &mut Buffer, area: Rect, cx: &Cx, s: &Series, max: f64, label: &dyn Fn(f64) -> String, colour: &dyn Fn(f64) -> Color) {
    let points: Vec<_> = s.iter().copied().collect();
    Trace { points: &points, now: cx.v.mono, window: cx.live, max, label, ticks: &live_ticks(cx.live), colour, theme: cx.th }.render(area, buf);
}

/// Full hours (or quarters) on the wall clock.
fn day_ticks(cx: &Cx, window: f64) -> Vec<(f64, String)> {
    let step = if window <= 3600.0 { 900.0 } else if window <= 21_600.0 { 3600.0 } else { 14_400.0 };
    let into = cx.app.local(cx.v.wall).to_secs().rem_euclid(step as i64) as f64;
    (0..=(window / step) as u32).map(|i| into + f64::from(i) * step).filter(|a| *a <= window).map(|a| (a, fmt::hm(&cx.app.local(cx.v.wall - a)))).collect()
}

/// Newest first: from when, mean download and upload, the busiest minute.
fn table(buf: &mut Buffer, area: Rect, cx: &Cx, window: f64, out: &mut Drawn) {
    let step = if window <= 3600.0 { 300 } else if window <= 21_600.0 { 1800 } else { 3600 };
    let rows = means(&cx.v.minutes, cx.v.mono - window, step, |t| cx.app.local(cx.v.wall - (cx.v.mono - t)).to_secs());
    let muted = Style::new().fg(cx.th.muted);
    let line = |buf: &mut Buffer, y: u16, cells: [String; 4], style: Style| {
        let w = (area.width / 4).min(20);
        for (i, c) in cells.iter().enumerate() {
            let l = if i == 0 { Line::raw(c.as_str()) } else { Line::raw(c.as_str()).right_aligned() };
            l.style(style).render(Rect { x: area.x + w * i as u16, y, width: w, height: 1 }.intersection(area), buf);
        }
    };
    if area.height < 2 {
        return;
    }
    line(buf, area.y, ["From".into(), "Download".into(), "Upload".into(), "Top download".into()], muted);
    let room = usize::from(area.height - 1);
    out.table_end = rows.len().saturating_sub(room);
    for (i, r) in rows.iter().skip(cx.app.table_top.min(out.table_end)).take(room).enumerate() {
        let from = fmt::hm(&rtime::Civil::from_secs(r.0));
        line(buf, area.y + 1 + i as u16, [from, fmt::rate(Some(r.1)), fmt::rate(Some(r.2)), fmt::rate(Some(r.3))], Style::new());
    }
    if rows.is_empty() {
        buf.set_stringn(area.x, area.y + 1, "Nothing measured yet.", area.width.into(), muted.italic());
    }
}

/// (local time the row begins, mean down, mean up, highest down), newest first.
fn means(points: &[Point], from: f64, step: i64, local: impl Fn(f64) -> i64) -> Vec<(i64, u64, u64, u64)> {
    let mut rows: Vec<(i64, f64, f64, f64, u64)> = Vec::new();
    for p in points.iter().filter(|p| p.t > from).rev() {
        let (Some(d), Some(u)) = (p.down, p.up) else { continue };
        // the minute's middle says where it belongs
        let k = local(p.t - p.dt / 2.0).div_euclid(step) * step;
        if rows.last().is_none_or(|r| r.0 != k) {
            rows.push((k, 0.0, 0.0, 0.0, 0));
        }
        if let Some(r) = rows.last_mut() {
            r.1 += p.dt;
            r.2 += d as f64 * p.dt;
            r.3 += u as f64 * p.dt;
            r.4 = r.4.max(d);
        }
    }
    rows.into_iter().filter(|r| r.1 > 0.0).map(|r| (r.0, (r.2 / r.1).round() as u64, (r.3 / r.1).round() as u64, r.4)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_rows_are_means_newest_first() {
        let p = |t: f64, dt: f64, d: u64| Point { t, dt, down: Some(d), up: Some(1) };
        let points = [p(60.0, 60.0, 9), p(360.0, 60.0, 100), p(420.0, 60.0, 400), p(450.0, 30.0, 0), Point { t: 480.0, dt: 30.0, down: None, up: None }];
        let r = means(&points, 100.0, 300, |t| t as i64);
        assert_eq!(r, [(300, 200, 1, 400)], "weighted by time; the first is too old, the last was not measured");
        let r = means(&points, 0.0, 300, |t| t as i64);
        assert_eq!(r.iter().map(|r| r.0).collect::<Vec<_>>(), [300, 0]);
    }
}
