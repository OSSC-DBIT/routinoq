//! What the router does for the network: Wi-Fi, ads, lookups, VPN, speed control.

use super::history::lookups;
use super::widgets::{pair, panel, share};
use super::{Cx, overview};
use crate::fmt;
use crate::theme::Icon;
use ratatui::buffer::Buffer;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Style, Stylize};
use ratatui::text::{Line, Span};

struct Service {
    icon: Icon,
    name: &'static str,
    value: String,
    small: String,
    /// Said in the warning colour.
    warn: bool,
}

fn list(cx: &Cx) -> [Service; 5] {
    let v = cx.v;
    let s = |icon, name, value: String, small: String| Service { icon, name, value, small, warn: false };
    let silent = |icon, name| Service { icon, name, value: "not reporting".into(), small: String::new(), warn: true };
    let main = v.wifi.as_ref().map(|w| w.iter().find(|w| w.net == "main").or(w.first()));
    let wifi = match main {
        None => silent(Icon::Wifi, "Wi-Fi"),
        Some(None) => s(Icon::Wifi, "Wi-Fi", "Off".into(), String::new()),
        Some(Some(m)) => {
            let guest = if v.wifi.iter().flatten().any(|w| w.net == "guest") { ", guest on" } else { "" };
            let width = if m.width > 0 { format!(", {} MHz", m.width) } else { String::new() };
            s(Icon::Wifi, "Wi-Fi", m.ssid.clone(), format!("{} GHz, channel {}{width}{guest}", m.band, m.channel))
        }
    };
    let (ads, dns) = match &v.dns {
        None => (silent(Icon::Ads, "Ads blocked"), silent(Icon::Dns, "DNS")),
        Some(d) => {
            let small = match d.berserk_until {
                Some(t) => format!("Berserk mode until {}", fmt::hm(&cx.app.local(t as f64))),
                None if d.blocking => format!("{:.1}% of lookups, {} on the list", d.blocked_percent(), fmt::thousands(d.listed)),
                None => String::new(),
            };
            let mut ads = s(Icon::Ads, "Ads blocked", if d.blocking || d.berserk_until.is_some() { fmt::thousands(d.blocked) } else { "Off".into() }, small);
            ads.warn = d.berserk_until.is_some();
            (ads, s(Icon::Dns, "DNS", d.qps.map_or("–".into(), |q| if q < 10.0 { format!("{q:.1} a second") } else { format!("{q:.0} a second") }), format!("{} lookups so far", fmt::thousands(d.queries))))
        }
    };
    let vpn = match &v.vpn {
        None => s(Icon::Vpn, "VPN", "Off".into(), String::new()),
        Some(w) => {
            let mut x = s(Icon::Vpn, "VPN", format!("{} of {} online", w.online, w.peers), w.client.map_or("devices away from the club".into(), |c| format!("internet through a VPN: {c}")));
            x.warn = w.blocking || w.client.is_some_and(|c| c != "up");
            x
        }
    };
    let speed = match &v.sqm {
        None => s(Icon::Speed, "Speed control", "–".into(), String::new()),
        Some(q) if q.on => s(Icon::Speed, "Speed control", if q.auto { "Auto" } else { "On" }.into(), format!("{} down, {} up", fmt::limit(q.down_kbit as f64 / 1000.0), fmt::limit(q.up_kbit as f64 / 1000.0))),
        Some(_) => s(Icon::Speed, "Speed control", "Off".into(), String::new()),
    };
    [wifi, ads, dns, vpn, speed]
}

fn name(cx: &Cx, s: &Service) -> Vec<Span<'static>> {
    vec![Span::styled(cx.glyphs.icon(s.icon), Style::new().fg(cx.th.world)), Span::styled(s.name, Style::new().fg(cx.th.muted))]
}

/// The box of the overview: one line each, with the details below where there is room.
pub fn panel_of(buf: &mut Buffer, area: Rect, cx: &Cx) {
    if area.height < 3 {
        return;
    }
    let inner = panel(buf, area, cx, cx.th.world, (Icon::Services, "Services"), "", "");
    let two = inner.height >= 10;
    for (i, s) in list(cx).iter().enumerate() {
        let y = inner.y + i as u16 * if two { 2 } else { 1 };
        let mut left = name(cx, s);
        // on one line the details go between, if they fit whole
        let icon = Span::raw(cx.glyphs.icon(s.icon)).width();
        let used = icon + 15 + s.value.chars().count() + 2;
        if !two && used + s.small.chars().count() <= inner.width.into() {
            let pad = (icon + 15).saturating_sub(Line::from(left.clone()).width());
            left.push(Span::styled(format!("{}{}", " ".repeat(pad), s.small), Style::new().fg(cx.th.muted)));
        }
        pair(buf, inner, y, Line::from(left), Line::raw(s.value.clone()).bold());
        if two && y + 1 < inner.bottom() {
            let style = Style::new().fg(if s.warn { cx.th.warn } else { cx.th.muted });
            buf.set_stringn(inner.x + icon as u16, y + 1, &s.small, usize::from(inner.width).saturating_sub(icon), style);
        }
    }
}

// ------------------------------------------------------------------ the whole view

pub fn draw(buf: &mut Buffer, area: Rect, cx: &Cx) {
    let nets = cx.v.wifi.as_ref().map_or(1, |w| w.len().max(1)) as u16 * 2 + 2;
    let [wifi, dns, router, speed, vpn] = if area.width >= 96 && area.height >= 18 || area.width >= 76 && (18..24).contains(&area.height) {
        let [left, right] = Layout::horizontal([Constraint::Fill(1), Constraint::Fill(1)]).spacing(1).areas(area);
        let [wifi, dns] = Layout::vertical([Constraint::Length(nets), Constraint::Fill(1)]).areas(left);
        let [router, speed, vpn] = Layout::vertical([Constraint::Fill(1), Constraint::Length(5), Constraint::Length(4)]).areas(right);
        [wifi, dns, router, speed, vpn]
    } else if area.width >= 70 && area.height >= 24 {
        // the same boxes one below the other, the two short ones side by side
        let router = if area.height >= 34 { 8 } else { 5 };
        let [top, dns, speed, router] = Layout::vertical([Constraint::Length(nets), Constraint::Fill(1), Constraint::Length(4), Constraint::Length(router)]).areas(area);
        let [wifi, vpn] = Layout::horizontal([Constraint::Percentage(54), Constraint::Fill(1)]).spacing(1).areas(top);
        [wifi, dns, router, speed, vpn]
    } else {
        let list = if area.height >= 17 { 12 } else { area.height };
        let [top, low] = Layout::vertical([Constraint::Length(list), Constraint::Fill(1)]).areas(area);
        panel_of(buf, top, cx);
        overview::router(buf, low, cx);
        return;
    };
    let [w, ads, lookup, tunnel, sq] = list(cx);
    let muted = Style::new().fg(cx.th.muted);
    let small = |buf: &mut Buffer, r: Rect, y: u16, s: &Service| {
        if y < r.bottom() {
            buf.set_stringn(r.x, y, &s.small, r.width.into(), if s.warn { Style::new().fg(cx.th.warn) } else { muted });
        }
    };

    let r = panel(buf, wifi, cx, cx.th.world, (Icon::Wifi, "Wi-Fi"), "", "");
    match cx.v.wifi.as_deref() {
        Some(nets) if !nets.is_empty() => {
            for (i, n) in nets.iter().enumerate() {
                let y = r.y + i as u16 * 2;
                let kind = if n.net == "guest" { Span::styled(" guest", Style::new().fg(cx.th.warn)) } else { Span::raw("") };
                pair(buf, r, y, Line::from(vec![Span::raw(n.ssid.clone()).bold(), kind]), Line::raw(format!("{} device{}", n.devices, if n.devices == 1 { "" } else { "s" })));
                if y + 1 < r.bottom() {
                    let width = if n.width > 0 { format!(", {} MHz wide", n.width) } else { String::new() };
                    buf.set_stringn(r.x, y + 1, format!("{} GHz, channel {}{width}", n.band, n.channel), r.width.into(), muted);
                }
            }
        }
        _ => pair(buf, r, r.y, Line::raw(w.value.clone()), Line::default()),
    }

    let r = panel(buf, dns, cx, cx.th.world, (Icon::Dns, "DNS and ads"), "", &lookup.small);
    pair(buf, r, r.y, Line::from(name(cx, &ads)), Line::raw(ads.value.clone()).bold());
    if let Some(d) = &cx.v.dns {
        buf.set_line(r.x, r.y + 1, &Line::from(share(cx, d.blocked_percent(), r.width.into(), cx.th.world)), r.width);
    }
    small(buf, r, r.y + 2, &ads);
    pair(buf, r, r.y + 4, Line::from(name(cx, &lookup)), Line::raw(lookup.value.clone()).bold());
    let graph = Rect { y: r.y + 5, height: r.height.saturating_sub(5), ..r };
    lookups(buf, graph, cx);

    overview::router(buf, router, cx);

    let r = panel(buf, speed, cx, cx.th.sys, (Icon::Speed, "Speed control"), match sq.value.as_str() {
        "On" => "how much of the limit is in use",
        "Auto" => "the limit follows the line",
        _ => "",
    }, &sq.value);
    match cx.v.sqm.as_ref().filter(|q| q.on) {
        Some(q) => {
            for (i, (arrow, colour, now, limit)) in [("↓ ", cx.th.down, cx.v.down, q.down_kbit), ("↑ ", cx.th.up, cx.v.up, q.up_kbit)].into_iter().enumerate() {
                let y = r.y + i as u16 * if r.height > 2 { 2 } else { 1 };
                let words = format!("{} of {}", fmt::rate(now), fmt::limit(limit as f64 / 1000.0));
                pair(buf, r, y, Line::styled(arrow, Style::new().fg(colour)).bold(), Line::raw(words.clone()));
                let cells = usize::from(r.width).saturating_sub(words.chars().count() + 4);
                let percent = if limit > 0 { now.unwrap_or(0) as f64 / (limit as f64 * 10.0) } else { 0.0 };
                buf.set_line(r.x + 2, y, &Line::from(share(cx, percent.min(100.0), cells, colour)), cells as u16);
            }
        }
        None => pair(buf, r, r.y, Line::styled("The line is not limited.", muted), Line::default()),
    }

    let r = panel(buf, vpn, cx, cx.th.world, (Icon::Vpn, "VPN"), "", "");
    pair(buf, r, r.y, Line::raw(tunnel.value.clone()).bold(), Line::default());
    small(buf, r, r.y + 1, &tunnel);
}
