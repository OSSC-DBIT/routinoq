//! The devices on the Wi-Fi, as numbers: no names and no addresses, as on the web dashboard.

use super::Cx;
use super::widgets::{live_graph, pair, panel, signal, window_words};
use crate::app::{Drawn, Hit, Sort, Tab};
use crate::fmt;
use crate::graph::activity;
use crate::sample::{DeviceRow, Point};
use crate::theme::Icon;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Flex, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Row, StatefulWidget, Table, TableState};

pub fn draw(buf: &mut Buffer, area: Rect, cx: &Cx, out: &mut Drawn) {
    let list = cx.app.devices();
    let chosen = list.as_deref().and_then(|l| l.iter().find(|d| Some(d.n) == cx.app.selected).or(l.first()));
    let Some(d) = chosen.filter(|_| area.height >= 16) else {
        panel_of(buf, area, cx, out);
        return;
    };
    let rows = list.as_deref().map_or(0, <[_]>::len) as u16;
    // all of them if they fit, and never less than a graph one can read
    let low = area.height.saturating_sub(rows + 3).max(9).min(area.height - 6);
    let [top, low] = Layout::vertical([Constraint::Fill(1), Constraint::Length(low)]).areas(area);
    panel_of(buf, top, cx, out);
    one(buf, low, cx, d);
}

/// The chosen device: its own graph and what is known about it.
fn one(buf: &mut Buffer, area: Rect, cx: &Cx, d: &DeviceRow) {
    let inner = panel(buf, area, cx, cx.th.net, (Icon::Internet, &format!("Device {}", d.n)), &window_words(cx.live), if d.guest { "guest network" } else { "" });
    let side = if inner.width >= 62 { 24 } else { 0 };
    let [plot, _, facts] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(if side > 0 { 3 } else { 0 }), Constraint::Length(side)]).areas(inner);
    let points: Vec<Point> = cx.data.devices.get(&d.n).into_iter().flatten().copied().collect();
    live_graph(buf, plot, cx, &points);
    let from = cx.v.mono - cx.live;
    if !points.iter().any(|p| p.t > from && p.down.unwrap_or(0) + p.up.unwrap_or(0) > 0) && plot.height >= 5 {
        let words = " quiet all this time ";
        let w = (words.len() as u16).min(plot.width);
        buf.set_stringn(plot.x + (plot.width - w) / 2, plot.y + plot.height / 2, words, w.into(), Style::new().fg(cx.th.muted));
    }
    if side == 0 {
        return;
    }
    let (_, word) = fmt::signal(d.signal_dbm);
    let rows = [
        ("Download", vec![Span::raw(fmt::rate(d.down)).bold()]),
        ("Upload", vec![Span::raw(fmt::rate(d.up)).bold()]),
        ("Signal", { let mut s = signal(cx, d.signal_dbm); s.push(Span::raw(format!(" {word}"))); s }),
        ("", vec![Span::styled(d.signal_dbm.map(|s| format!("{s} dBm")).unwrap_or_default(), Style::new().fg(cx.th.muted))]),
        ("Link", vec![Span::raw(d.link_mbps.map_or("–".into(), fmt::limit))]),
        ("Downloaded", vec![Span::raw(fmt::bytes(d.down_bytes))]),
        ("Uploaded", vec![Span::raw(fmt::bytes(d.up_bytes))]),
        ("Online for", vec![Span::raw(fmt::span(d.connected_s))]),
    ];
    let y = facts.y + facts.height.saturating_sub(rows.len() as u16) / 2;
    for (i, (name, value)) in rows.into_iter().enumerate() {
        pair(buf, facts, y + i as u16, Line::styled(name, Style::new().fg(cx.th.muted)), Line::from(value));
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Col {
    Name,
    Activity,
    Signal,
    Dbm,
    Down,
    Up,
    Used,
    Online,
}

/// The least of the activity's width; it takes what the others leave, up to `ACTIVITY.1`.
const ACTIVITY: (u16, u16) = (8, 40);
/// Seconds in one of its characters.
const STEP_S: f64 = 5.0;
const GAP: u16 = 2;

/// The columns that fit into `width`; the signal goes without its word where that saves another one.
fn cols(width: u16, guest: bool) -> Vec<(Col, u16)> {
    let (long, short) = (fitting(width, guest, 11), fitting(width, guest, BARS));
    if short.len() > long.len() && !long.iter().any(|c| c.0 == Col::Activity) { short } else { long }
}

/// The signal's bars alone.
const BARS: u16 = 6;

/// The most useful first, in the order they are shown.
fn fitting(width: u16, guest: bool, signal: u16) -> Vec<(Col, u16)> {
    let all = [(Col::Name, if guest { 15 } else { 9 }), (Col::Activity, ACTIVITY.0), (Col::Signal, signal), (Col::Dbm, 7), (Col::Down, 11), (Col::Up, 11), (Col::Used, 8), (Col::Online, 11)];
    let mut used = 0;
    let mut fits = Vec::new();
    for c in [Col::Name, Col::Down, Col::Signal, Col::Up, Col::Activity, Col::Used, Col::Online, Col::Dbm] {
        let w = all.iter().find(|a| a.0 == c).map_or(0, |a| a.1) + if fits.is_empty() { 0 } else { GAP };
        if used + w > width && !fits.is_empty() {
            break;
        }
        used += w;
        fits.push(c);
    }
    let spare = width.saturating_sub(used).min(ACTIVITY.1 - ACTIVITY.0);
    all.into_iter().filter(|c| fits.contains(&c.0)).map(|(c, w)| (c, if c == Col::Activity { w + spare } else { w })).collect()
}

/// What a column is called, and the order a click on its name brings.
fn heading(c: Col) -> (&'static str, Option<Sort>) {
    match c {
        Col::Name => ("Device", Some(Sort::Number)),
        Col::Activity => ("Activity", None),
        Col::Signal => ("Signal", Some(Sort::Signal)),
        Col::Dbm => ("", None),
        Col::Down => ("Download", Some(Sort::Download)),
        Col::Up => ("Upload", Some(Sort::Upload)),
        Col::Used => ("Used", Some(Sort::Used)),
        Col::Online => ("Online for", None),
    }
}

pub fn panel_of(buf: &mut Buffer, area: Rect, cx: &Cx, out: &mut Drawn) {
    if area.height < 3 {
        return;
    }
    let list = cx.app.devices();
    let facts = list.as_ref().map(|l| format!("{} on the Wi-Fi", l.len())).unwrap_or_default();
    let busy = list.iter().flat_map(|l| l.iter()).filter(|d| d.down.unwrap_or(0) + d.up.unwrap_or(0) > 100_000).count();
    let inner = panel(buf, area, cx, cx.th.dev, (Icon::Devices, "Devices"), &facts, &format!("{busy} active"));
    let list = match &list {
        None => return none(buf, inner, cx, "The Wi-Fi service is not reporting."),
        Some(l) if l.is_empty() => return none(buf, inner, cx, "Nobody is connected."),
        Some(l) => l,
    };
    let cols = cols(inner.width, list.iter().any(|d| d.guest));
    let muted = Style::new().fg(cx.th.muted);
    let widths = || cols.iter().map(|c| Constraint::Length(c.1));
    let head = Row::new(cols.iter().map(|(c, _)| {
        let (name, order) = heading(*c);
        // the one they are sorted by, from the top down; by their numbers needs no mark
        let sorted = order == Some(cx.app.set.sort()) && cx.app.set.sort() != Sort::Number;
        let l = if sorted { Line::styled(format!("▼ {name}"), Style::new().fg(cx.th.ink)).bold() } else { Line::raw(name) };
        if matches!(c, Col::Down | Col::Up | Col::Used | Col::Online) { l.right_aligned() } else { l }
    }))
    .style(muted);
    for (at, (c, _)) in Layout::horizontal(widths()).flex(Flex::SpaceBetween).spacing(GAP).split(Rect { height: 1, ..inner }).iter().zip(&cols) {
        if let Some(s) = heading(*c).1 {
            out.hits.push((*at, Hit::Sort(s)));
        }
    }
    let rows = list.iter().map(|d| Row::new(cols.iter().map(|(c, w)| cell(cx, d, *c, *w))));
    let on_tab = cx.app.tab == Tab::Devices;
    // their own page always shows one of them below, the first if none was chosen
    let selected = cx.app.selected.and_then(|n| list.iter().position(|d| d.n == n)).or(on_tab.then_some(0));
    let room = usize::from(inner.height.saturating_sub(1));
    // without a mark to follow the first ones are shown, and how many are left
    let offset = if selected.is_some() { out.dev_offset.min(list.len().saturating_sub(room)) } else { 0 };
    let mut state = TableState::new().with_offset(offset).with_selected(selected);
    let mark = Style::new().bg(cx.th.faint);
    let mark = if cx.th.bg == ratatui::style::Color::Reset { Style::new().reversed() } else { mark };
    let table = Table::new(rows, widths()).header(head).flex(Flex::SpaceBetween).column_spacing(GAP).row_highlight_style(mark);
    StatefulWidget::render(table, inner, buf, &mut state);
    out.dev_offset = state.offset();
    for (i, d) in list.iter().skip(state.offset()).take(room).enumerate() {
        out.hits.push((Rect { y: inner.y + 1 + i as u16, height: 1, ..inner }, Hit::Device(d.n)));
    }
    let more = list.len().saturating_sub(state.offset() + room);
    if more > 0 {
        let words = format!(" +{more} more ");
        buf.set_string(area.right().saturating_sub(words.len() as u16 + 2), area.bottom() - 1, words, muted);
    }
}

fn cell(cx: &Cx, d: &DeviceRow, c: Col, width: u16) -> Line<'static> {
    let right = |s: String| Line::raw(s).right_aligned();
    // who does nothing steps back
    let rate = |v: Option<u64>| Line::styled(fmt::rate(v), Style::new().fg(if v.unwrap_or(0) < 1000 { cx.th.muted } else { cx.th.ink })).right_aligned();
    match c {
        Col::Name => {
            let mut l = vec![Span::raw(format!("Device {}", d.n))];
            if d.guest {
                l.push(Span::styled(" guest", Style::new().fg(cx.th.warn)));
            }
            Line::from(l)
        }
        Col::Activity => {
            let points: Vec<Point> = cx.data.devices.get(&d.n).into_iter().flatten().copied().collect();
            Line::from(activity(&points, cx.v.mono, STEP_S * f64::from(width), width.into(), cx.th))
        }
        Col::Signal => {
            let mut l = signal(cx, d.signal_dbm);
            if width == BARS {
                return Line::from(l);
            }
            l.push(Span::raw(format!(" {}", if d.signal_dbm.is_none() { "–" } else { fmt::signal(d.signal_dbm).1 })));
            Line::from(l)
        }
        Col::Dbm => Line::styled(d.signal_dbm.map(|s| format!("{s} dBm")).unwrap_or_default(), Style::new().fg(cx.th.muted)),
        Col::Down => rate(d.down),
        Col::Up => rate(d.up),
        Col::Used => right(fmt::bytes(d.used_bytes())),
        Col::Online => right(fmt::span(d.connected_s)),
    }
}

fn none(buf: &mut Buffer, area: Rect, cx: &Cx, words: &str) {
    buf.set_stringn(area.x, area.y, words, area.width.into(), Style::new().fg(cx.th.muted));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_fit_the_width() {
        for w in 0..200 {
            for guest in [false, true] {
                let c = cols(w, guest);
                let need = c.iter().map(|c| c.1 + GAP).sum::<u16>().saturating_sub(GAP);
                assert!(need <= w || c.len() <= 1, "{w}: {need}");
            }
        }
        assert_eq!(cols(120, true).len(), 8);
        assert!(cols(50, true).contains(&(Col::Up, 11)) && cols(50, true).contains(&(Col::Signal, BARS)));
        assert!(cols(70, true).contains(&(Col::Signal, 11)));
        assert!(cols(36, false).iter().any(|c| c.0 == Col::Signal));
    }
}
