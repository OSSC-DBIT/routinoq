//! Everything at a glance: the line with its graph, the devices, the router, the services.

use super::widgets::{BIG_RATE_W, big, big_width, live_graph, live_ticks, meter, pair, panel, window_words};
use super::history::temp_graph;
use super::{Cx, devices, services};
use crate::app::Drawn;
use crate::fmt;
use crate::graph::Trace;
use crate::settings::Key;
use crate::theme::{Glyphs, Icon};
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::Widget;

pub fn draw(buf: &mut Buffer, area: Rect, cx: &Cx, out: &mut Drawn) {
    let rows = cx.v.devices.as_ref().map_or(1, |d| d.len().max(1)) as u16;
    // the boxes somebody wants: the router's own numbers, the services, the devices
    let [sys, svc, dev] = [Key::Router, Key::Services, Key::Devices].map(|k| cx.app.set.is(k, "show"));
    if area.width >= 110 && area.height >= 18 && (svc || dev) {
        let [left, right] = Layout::horizontal([Constraint::Percentage(if area.width < 140 { 50 } else { 54 }), Constraint::Fill(1)]).spacing(1).areas(area);
        let low = if area.height >= 30 { 12 } else { 7 };
        let [net, sys] = Layout::vertical([Constraint::Min(8), Constraint::Length(if sys { low } else { 0 })]).areas(left);
        let [dev, svc] = Layout::vertical(if dev { [Constraint::Min(5), Constraint::Length(if svc { low } else { 0 })] } else { [Constraint::Length(0), Constraint::Min(5)] }).areas(right);
        internet(buf, net, cx);
        router(buf, sys, cx);
        devices::panel_of(buf, dev, cx, out);
        services::panel_of(buf, svc, cx);
        return;
    }
    if area.width >= 70 {
        // the line, then the two small boxes side by side, then the devices, as far as there is room
        let pair = if !sys && !svc { 0 } else if area.height >= 40 { 12 } else if area.height >= 14 { 7 } else { 0 };
        let left = area.height - pair;
        let low = if dev && left >= 13 { (rows + 3).clamp(5, left - 8) } else { 0 };
        let [net, mid, low] = Layout::vertical([Constraint::Min(6), Constraint::Length(pair), Constraint::Length(low)]).areas(area);
        internet(buf, net, cx);
        let [a, b] = match (sys, svc) {
            (true, true) => Layout::horizontal([Constraint::Percentage(47), Constraint::Fill(1)]).spacing(1).areas(mid),
            (true, false) => [mid, Rect::ZERO],
            _ => [Rect::ZERO, mid],
        };
        router(buf, a, cx);
        services::panel_of(buf, b, cx);
        devices::panel_of(buf, low, cx, out);
        return;
    }
    let mut left = area.height.saturating_sub(6);
    let mut take = |on: bool, want: u16| if on && left >= want { left -= want; want } else { 0 };
    let (sys, dev, svc) = (take(sys, 5), take(dev, 5), take(svc, 7));
    let grow = (left / 2).min((rows + 3).saturating_sub(5));
    let dev = if dev > 0 { dev + grow } else { 0 };
    let [net, sys, dev, svc] = Layout::vertical([Constraint::Min(6), Constraint::Length(sys), Constraint::Length(dev), Constraint::Length(svc)]).areas(area);
    internet(buf, net, cx);
    router(buf, sys, cx);
    devices::panel_of(buf, dev, cx, out);
    services::panel_of(buf, svc, cx);
}

pub fn internet(buf: &mut Buffer, area: Rect, cx: &Cx) {
    if area.height < 3 {
        return;
    }
    let total = format!("{} in {}", fmt::bytes(Some(cx.v.day.down_bytes + cx.v.day.up_bytes)), fmt::span(Some(cx.v.day.covered_s)));
    let inner = panel(buf, area, cx, cx.th.net, (Icon::Internet, "Internet"), &window_words(cx.live), &total);
    let from = cx.v.mono - cx.live;
    let peak = |f: fn(&crate::sample::Point) -> Option<u64>| cx.v.live.iter().filter(|p| p.t > from).filter_map(f).max();
    let both = [("↓", "Download", cx.th.down, cx.v.down, peak(|p| p.down)), ("↑", "Upload", cx.th.up, cx.v.up, peak(|p| p.up))];
    if inner.width >= 62 && inner.height >= 7 {
        // the numbers beside the graph; in big digits where there is room for them
        let [plot, _, side] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(3), Constraint::Length(BIG_RATE_W)]).areas(inner);
        live_graph(buf, plot, cx, &cx.v.live);
        let huge = cx.app.set.is(Key::Digits, "big") && inner.height >= 9 && cx.glyphs != Glyphs::Ascii;
        // name, number and peak; the last one goes first when it gets tight
        let peaks = !huge || inner.height >= 11;
        let step = match (huge, peaks) {
            (true, true) => 6,
            (true, false) => 5,
            _ => 4,
        };
        let top = side.y + (side.height.saturating_sub(step * 2 - 1)) / 2;
        for (i, (arrow, name, colour, now, peak)) in both.into_iter().enumerate() {
            let y = top + i as u16 * step;
            let (n, unit) = fmt::rate_parts(now);
            buf.set_line(side.x, y, &Line::from(vec![Span::styled(format!("{arrow} "), Style::new().fg(colour)).bold(), Span::styled(name, Style::new().fg(cx.th.muted))]), side.width);
            let peak = Line::styled(format!("peak {}", fmt::rate(peak)), Style::new().fg(cx.th.muted));
            if huge {
                big(buf, side.x, y + 1, &n, |_| cx.th.ink);
                buf.set_stringn(side.x + big_width(&n) + 1, y + 3, unit, 6, Style::new().fg(cx.th.muted));
                if peaks {
                    buf.set_line(side.x, y + 4, &peak, side.width);
                }
            } else {
                buf.set_line(side.x, y + 1, &Line::from(vec![Span::raw(n).bold(), Span::raw(format!(" {unit}"))]), side.width);
                buf.set_line(side.x, y + 2, &peak, side.width);
            }
        }
        return;
    }
    let mut line = Line::default();
    for (arrow, _, colour, now, peak) in both {
        line.push_span(Span::styled(format!("{arrow} "), Style::new().fg(colour)).bold());
        line.push_span(Span::raw(fmt::rate(now)).bold());
        if inner.width >= 60 {
            line.push_span(Span::styled(format!("  peak {}", fmt::rate(peak)), Style::new().fg(cx.th.muted)));
        }
        line.push_span(Span::raw("   "));
    }
    buf.set_line(inner.x, inner.y, &line, inner.width);
    live_graph(buf, Rect { y: inner.y + 1, height: inner.height.saturating_sub(1), ..inner }, cx, &cx.v.live);
}

/// Processor, memory and temperature.
pub fn router(buf: &mut Buffer, area: Rect, cx: &Cx) {
    if area.height < 3 {
        return;
    }
    let inner = panel(buf, area, cx, cx.th.sys, (Icon::Router, "Router"), "", "");
    let wide = inner.width >= 62 && inner.height >= 5;
    let [left, _, right] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(if wide { 3 } else { 0 }), Constraint::Percentage(if wide { 50 } else { 0 })]).areas(inner);
    let v = cx.v;
    let hot = if v.temp.hot { vec![Span::styled("▲ hot ", Style::new().fg(cx.th.bad)).bold()] } else { vec![] };
    let mem = match (v.mem_used_mb, v.mem_total_mb) {
        (Some(u), Some(t)) => format!("{u:.0} MB of {:.1} GB", t / 1024.0),
        _ => String::new(),
    };
    let percent = |p: Option<f64>| p.map_or("–".to_string(), |p| format!("{p:.0}%"));
    let rows = [
        (Icon::Cpu, "CPU", v.cpu, percent(v.cpu), vec![], String::new()),
        (Icon::Memory, "Memory", v.mem_percent(), percent(v.mem_percent()), vec![], mem),
        (Icon::Temp, "Temp", v.temp.percent(), v.temp.c.map_or("–".into(), |c| format!("{c:.1} °C")), hot, v.temp.limit_c.map(|l| format!("alert above {l:.0} °C")).unwrap_or_default()),
    ];
    // name, value and what it means on one line and the meter below it, or all on one line
    let two = left.height >= 6;
    let step = if two { (left.height / 3).min(8) } else if left.height == 5 { 2 } else { 1 };
    for (i, (icon, name, p, value, mark, small)) in rows.into_iter().enumerate() {
        let y = left.y + i as u16 * step;
        if y >= left.bottom() {
            break;
        }
        let mut head = vec![Span::styled(cx.glyphs.icon(icon), Style::new().fg(cx.th.sys)), Span::styled(name, Style::new().fg(cx.th.muted))];
        let mut value = vec![Span::raw(value).bold()];
        value.splice(0..0, mark);
        if !two {
            let w = Line::from(value.clone()).width().max(7) as u16;
            let at = 8 + Span::raw(cx.glyphs.icon(icon)).width() as u16;
            pair(buf, left, y, Line::from(head), Line::from(value));
            let cells = usize::from(left.width.saturating_sub(at + w + 1));
            buf.set_line(left.x + at, y, &Line::from(meter(cx, p, cells)), cells as u16);
        } else {
            if !small.is_empty() && left.width >= 34 {
                head.push(Span::styled(format!("  {small}"), Style::new().fg(cx.th.muted)));
            }
            pair(buf, left, y, Line::from(head), Line::from(value));
            buf.set_line(left.x, y + 1, &Line::from(meter(cx, p, left.width.into())), left.width);
        }
    }
    if wide && right.height >= 16 {
        let [a, _, b] = Layout::vertical([Constraint::Fill(1), Constraint::Length(1), Constraint::Fill(1)]).areas(right);
        cpu_graph(buf, a, cx);
        temp_graph(buf, b, cx);
    } else if wide {
        cpu_graph(buf, right, cx);
    }
}

pub fn cpu_graph(buf: &mut Buffer, area: Rect, cx: &Cx) {
    let points: Vec<_> = cx.data.cpu.iter().copied().collect();
    Trace { points: &points, now: cx.v.mono, window: cx.live, max: 100.0, label: &|v| format!("{v:.0}%"), ticks: &live_ticks(cx.live), colour: &|k| cx.th.heat(k), theme: cx.th }.render(area, buf);
}
