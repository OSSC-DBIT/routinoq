//! Drawing: the frame around everything (name, state, tabs, alerts, keys) and one module for each view.

mod devices;
mod history;
mod overview;
mod services;
mod settings;
mod tux;
mod widgets;

use crate::app::{App, Data, Drawn, Hit, Tab};
use crate::fmt;
use crate::sample::{Level, NetState, View};
use crate::scene::paint::colour;
use crate::graph::upright;
use crate::theme::{Glyphs, Icon, Theme, ascii};
use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::KeyCode;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Paragraph, Widget};

/// What every part of the screen needs.
pub struct Cx<'a> {
    app: &'a App,
    data: &'a Data,
    v: &'a View,
    th: &'a Theme,
    glyphs: Glyphs,
    /// Seconds in the live graphs.
    live: f64,
}

/// Everything but the strip: that comes last (`strip`), because it moves when nothing else does.
pub fn draw(f: &mut Frame, app: &App) -> Drawn {
    let area = f.area();
    let buf = f.buffer_mut();
    let th = &app.theme();
    app.style();
    let mut out = Drawn { dev_offset: app.drawn.dev_offset, ..Drawn::default() };
    buf.set_style(area, Style::new().bg(th.bg).fg(th.ink));
    let data = app.data();
    if let Some(v) = &data.view {
        let cx = Cx { app, data, v, th, glyphs: app.glyphs(), live: app.set.live() };
        if area.width < 36 || area.height < 9 {
            tiny(buf, area, &cx);
        } else {
            screen(buf, area, &cx, &mut out);
        }
        if let Some(k) = app.panel.filter(|_| !app.help) {
            out.over = Some(settings::draw(buf, area, &cx, k, &mut out));
        }
    }
    if app.help {
        out.over = Some(help(buf, area, app.tab, th));
    }
    if app.glyphs() == Glyphs::Ascii {
        for c in &mut buf.content {
            upright(c, th.bg);
            let a = ascii(c.symbol());
            c.set_char(a);
        }
    }
    out
}

/// The strip, with what Tux says, on a screen that has everything else; `under`: that screen without it.
pub fn strip(buf: &mut Buffer, app: &App, out: &Drawn, under: &Buffer) {
    let Some(area) = out.strip.filter(|_| !app.stage.broken()) else { return };
    let (letters, few) = (app.glyphs() == Glyphs::Ascii, app.theme().bg == Color::Reset);
    app.stage.paint(buf, area, letters, few);
    if let Some((words, x, high)) = app.stage.says().filter(|_| area.height >= 3) {
        let words = format!(" {} ", if letters { words.chars().map(|c| ascii(c.encode_utf8(&mut [0; 4]))).collect() } else { words.to_string() });
        let w = (Span::raw(words.as_str()).width() as u16).min(area.width);
        // the words, the tip under them, then his head
        let end = (((1.0 - high) * f64::from(area.height)) as u16).clamp(2, area.height);
        let at = ((x * f64::from(area.width)) as u16).min(area.width - 1);
        let left = at.saturating_sub(w / 2).min(area.width - w);
        let tip = at.clamp(left + 1, left + w - 2);
        let of = |c| colour(c, app.stage.depth(few));
        let (light, night) = (of([227, 231, 239]), of([11, 13, 19]));
        buf.set_stringn(area.x + left, area.y + end - 2, &words, w.into(), Style::new().fg(night).bg(light));
        buf[(area.x + tip, area.y + end - 1)].set_char(if letters { 'v' } else { '▼' }).set_fg(light);
    }
    if let Some((at, words)) = app.hint() {
        // beside the mouse, not under it
        let words = format!(" {words} ");
        let w = (words.len() as u16).min(area.width);
        let x = if at.x + 2 + w <= area.right() { at.x + 2 } else { at.x.saturating_sub(w + 1).max(area.x) };
        let of = |c| colour(c, app.stage.depth(few));
        buf.set_stringn(x, at.y, &words, usize::from(area.right() - x), Style::new().fg(of([227, 231, 239])).bg(of([54, 62, 82])));
    }
    if let Some(over) = out.over {
        for p in over.intersection(area).positions() {
            buf[p] = under[p].clone();
        }
    }
}

fn screen(buf: &mut Buffer, area: Rect, cx: &Cx, out: &mut Drawn) {
    let own = cx.app.tab == Tab::Tux;
    let high = if own { tux::strip_rows(area, cx) } else { cx.app.stage.rows(area.width, area.height) };
    let tall = high == 0 && !own && area.height >= 34 && area.width >= widgets::BANNER_W + 34 && cx.glyphs != Glyphs::Ascii;
    let room = usize::from(area.height / 10).clamp(1, 4);
    let alerts = cx.v.alerts.len().min(room);
    let [head, tabs, world, warn, body, foot] =
        Layout::vertical([Constraint::Length(if tall { 5 } else { 1 }), Constraint::Length(1), Constraint::Length(high), Constraint::Length(alerts as u16), Constraint::Min(0), Constraint::Length(1)]).areas(area);
    if high > 0 {
        out.strip = Some(world);
        out.hits.push((world, Hit::Strip));
    }
    if tall {
        big_header(buf, head, cx);
    } else {
        header(buf, head, cx);
    }
    tab_line(buf, tabs, cx, out);
    for (i, a) in cx.v.alerts.iter().take(alerts).enumerate() {
        let style = if a.level == Level::Critical { Style::new().fg(cx.th.on_bad).bg(cx.th.bad).bold() } else { Style::new().fg(cx.th.warn) };
        let row = Rect { y: warn.y + i as u16, height: 1, ..warn };
        buf.set_style(row, style);
        let more = cx.v.alerts.len() - alerts;
        let more = if more > 0 && i + 1 == alerts { format!(" (+{more} more)") } else { String::new() };
        buf.set_stringn(row.x + 1, row.y, format!("▲ {}{more}", a.text), usize::from(row.width.saturating_sub(2)), style);
    }
    match cx.app.tab {
        Tab::Overview => overview::draw(buf, body, cx, out),
        Tab::Devices => devices::draw(buf, body, cx, out),
        Tab::History => history::draw(buf, body, cx, out),
        Tab::Services => services::draw(buf, body, cx),
        Tab::Tux => tux::draw(buf, body, cx, out),
    }
    footer(buf, foot, cx, out);
    pointed(buf, cx, out);
    if let Some(words) = cx.app.note() {
        let words = format!(" {words} ");
        let w = (Span::raw(words.as_str()).width() as u16).min(area.width);
        buf.set_stringn(area.right() - w, foot.y.saturating_sub(1), words, w.into(), lit(cx.th));
    }
}

/// Words on a block of colour: the open tab, and what a key did. Not the ink's: that is what Tux speaks on.
fn lit(th: &Theme) -> Style {
    // the terminal's own colours have no name for "the background": turn them around instead
    if th.bg == Color::Reset { Style::new().bold().reversed() } else { Style::new().fg(th.bg).bg(th.net).bold() }
}

/// What a click would do something to is lit when the mouse is on it.
fn pointed(buf: &mut Buffer, cx: &Cx, out: &Drawn) {
    let Some(at) = cx.app.mouse.filter(|_| !cx.app.help && cx.app.panel.is_none()) else { return };
    match out.hits.iter().find(|(r, _)| r.contains(at)) {
        Some((r, Hit::Device(_) | Hit::Act(_))) if cx.th.bg != Color::Reset => buf.set_style(*r, Style::new().bg(cx.th.faint)),
        Some((r, Hit::Sort(_) | Hit::Key(_))) => buf.set_style(*r, Style::new().underlined()),
        Some((r, Hit::Tab(t))) if *t != cx.app.tab => buf.set_style(*r, Style::new().fg(cx.th.ink)),
        _ => {}
    }
}

// ------------------------------------------------------------------ the top

fn state(cx: &Cx) -> Span<'static> {
    let words = cx.v.net.state.words();
    match cx.v.net.state {
        NetState::Online => Span::styled(format!("● {words}"), Style::new().fg(cx.th.good)),
        NetState::Slow => Span::styled(format!("▲ {words}"), Style::new().fg(cx.th.warn)),
        NetState::Unknown => Span::styled(format!("… {words}"), Style::new().fg(cx.th.muted)),
        _ => Span::styled(format!(" ▲ {words} "), Style::new().fg(cx.th.on_bad).bg(cx.th.bad)).bold(),
    }
}

fn fact(cx: &Cx, name: &str, value: String) -> Vec<Span<'static>> {
    vec![Span::styled(format!("{name} "), Style::new().fg(cx.th.muted)), Span::raw(value)]
}

fn ping(cx: &Cx) -> Vec<Span<'static>> {
    fact(cx, "ping", cx.v.net.ping_ms.map_or("–".into(), |p| format!("{p:.0} ms")))
}

fn clock(cx: &Cx) -> String {
    const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let t = cx.app.local(cx.v.wall);
    format!("{} {} {} {}", DAYS[usize::from(t.weekday) % 7], t.day, MONTHS[(t.month as usize).clamp(1, 12) - 1], fmt::hm(&t))
}

/// That these are not the numbers of now, or not of a real router: always there, whatever else has to go.
fn marks(cx: &Cx) -> Line<'static> {
    let mut l = Line::default();
    if cx.app.paused() {
        let style = if cx.th.bg == Color::Reset { Style::new().fg(cx.th.warn).reversed() } else { Style::new().fg(cx.th.bg).bg(cx.th.warn) };
        l.push_span(Span::styled(format!(" {}PAUSED ", cx.glyphs.icon(Icon::Pause)), style.bold()));
    }
    if cx.app.demo {
        l.push_span(Span::styled(" DEMO ", Style::new().fg(cx.th.warn).bold()));
    }
    l
}

fn header(buf: &mut Buffer, area: Rect, cx: &Cx) {
    let marks = marks(cx);
    let w = marks.width() as u16;
    buf.set_line(area.right().saturating_sub(w), area.y, &marks, w);
    let mut left = usize::from(area.width.saturating_sub(w + 1));
    let mut parts = vec![
        // (how important, what), in the order they are shown
        (1, vec![Span::styled(cx.glyphs.icon(Icon::Router), Style::new().fg(cx.th.banner[0])), Span::styled("OSSC Router", Style::new().fg(cx.th.banner[0])).bold()]),
        (0, vec![state(cx)]),
        (2, ping(cx)),
        (3, fact(cx, "up", fmt::span(cx.v.uptime_s))),
    ];
    if let Some(d) = &cx.v.devices {
        parts.push((4, fact(cx, "devices", d.len().to_string())));
    }
    if let Some(via) = cx.v.net.via {
        parts.push((5, fact(cx, "via", via.into())));
    }
    // as many as fit whole, the state of the line before all others
    let mut fits = Vec::new();
    for i in 0..parts.len() {
        let Some(p) = parts.iter().find(|p| p.0 == i) else { continue };
        let w = p.1.iter().map(Span::width).sum::<usize>() + if fits.is_empty() { 1 } else { 3 };
        if w > left {
            break;
        }
        left -= w;
        fits.push(i);
    }
    let mut line = Line::raw(" ");
    for (i, p) in parts.into_iter().filter(|p| fits.contains(&p.0)).enumerate() {
        if i > 0 {
            line.push_span(Span::raw("   "));
        }
        line.extend(p.1);
    }
    buf.set_line(area.x, area.y, &line, area.width);
    let time = format!("{} ", clock(cx));
    if left > time.len() + 2 {
        buf.set_string(area.right() - w - time.len() as u16, area.y, time, Style::new());
    }
}

fn big_header(buf: &mut Buffer, area: Rect, cx: &Cx) {
    widgets::banner(buf, area.x + 2, area.y + 1, cx);
    let marks = marks(cx);
    let w = marks.width() as u16;
    buf.set_line(area.right().saturating_sub(w + 1), area.y, &marks, w);
    let mut first = vec![state(cx), Span::raw("   ")];
    first.extend(ping(cx));
    let mut second = fact(cx, "up", fmt::span(cx.v.uptime_s));
    if let Some(via) = cx.v.net.via {
        second.push(Span::raw("   "));
        second.extend(fact(cx, "via", via.into()));
    }
    for (i, l) in [Line::from(first), Line::from(second), Line::raw(clock(cx))].iter().enumerate() {
        let w = l.width() as u16;
        buf.set_line(area.right().saturating_sub(w + 2), area.y + 1 + i as u16, l, w);
    }
}

fn tab_line(buf: &mut Buffer, area: Rect, cx: &Cx, out: &mut Drawn) {
    let words = |t: Tab, whole: bool| {
        let icon = cx.glyphs.icon(match t {
            Tab::Overview => Icon::Internet,
            Tab::Devices => Icon::Devices,
            Tab::History => Icon::History,
            Tab::Services => Icon::Services,
            Tab::Tux => Icon::Tux,
        });
        // on a small screen only the open tab has its name
        if whole || t == cx.app.tab { format!(" {} {icon}{} ", t as usize + 1, t.words()) } else { format!(" {} ", t as usize + 1) }
    };
    let width = |t: &String| Span::raw(t.as_str()).width() as u16;
    let mut all = Tab::ALL.map(|t| words(t, true));
    if all.iter().map(width).sum::<u16>() + 2 > area.width {
        all = Tab::ALL.map(|t| words(t, false));
    }
    let mut x = area.x + 1;
    for (t, words) in Tab::ALL.into_iter().zip(all) {
        let w = width(&words);
        if x + w > area.right() {
            break;
        }
        buf.set_string(x, area.y, words, if t == cx.app.tab { lit(cx.th) } else { Style::new().fg(cx.th.muted) });
        out.hits.push((Rect { x, y: area.y, width: w, height: 1 }, Hit::Tab(t)));
        x += w;
    }
    if let Some((_, act)) = cx.app.stage.playing().filter(|_| cx.app.tab != Tab::Tux) {
        let words = format!("▶ {act} ");
        let w = Span::raw(words.as_str()).width() as u16;
        if x + w <= area.right() {
            buf.set_string(area.right() - w, area.y, words, Style::new().fg(cx.th.good));
        }
    }
}

// ------------------------------------------------------------------ the bottom

/// A key, what it does, and the same for a click on it.
type Key = (&'static str, &'static str, Option<KeyCode>);

/// The keys that do something now, the page's own first: what does not fit is left out.
fn keys(cx: &Cx) -> Vec<Key> {
    let char = |k, what, c| (k, what, Some(KeyCode::Char(c)));
    let mut all: Vec<Key> = Vec::new();
    if cx.app.panel.is_some() {
        return vec![("↑↓", "choose", None), ("←→", "change", None), char("r", "reset", 'r'), ("esc", "close", Some(KeyCode::Esc))];
    }
    if cx.app.paused() {
        all.push(char("p", "go on", 'p'));
    }
    match cx.app.tab {
        Tab::Overview if cx.app.selected.is_some() => all.extend([("↑↓", "choose", None), ("enter", "open", Some(KeyCode::Enter))]),
        Tab::Overview => all.push(("↑↓", "device", None)),
        Tab::Devices => all.extend([("↑↓", "choose", None), char("s", "sort", 's')]),
        Tab::History => {
            all.push(char("v", if cx.app.table { "graph" } else { "table" }, 'v'));
            if cx.app.table {
                all.push(("↑↓", "move", None));
            }
        }
        Tab::Services => {}
        Tab::Tux => {
            all.extend([("↑↓←→", "choose", None), ("enter", "play", Some(KeyCode::Enter))]);
            if cx.app.stage.playing().is_some() {
                all.push(("esc", "stop", Some(KeyCode::Esc)));
            }
        }
    }
    all.push(("+-", if cx.app.tab == Tab::Tux { "size" } else { "zoom" }, None));
    all.push(char("o", "settings", 'o'));
    all.push(("tab", "next page", Some(KeyCode::Tab)));
    if !cx.app.paused() {
        all.push(char("p", "pause", 'p'));
    }
    all.extend([char("a", "play with Tux", 'a'), char("t", "theme", 't')]);
    if cx.app.tab != Tab::Tux && !cx.app.stage.off {
        all.push(char("w", if cx.app.stage.on { "hide Tux" } else { "show Tux" }, 'w'));
    }
    all
}

fn footer(buf: &mut Buffer, area: Rect, cx: &Cx, out: &mut Drawn) {
    let width = |k: &Key| (Span::raw(k.0).width() + 3 + Span::raw(k.1).width()) as u16;
    let mut put = |buf: &mut Buffer, x: u16, k: &Key| {
        let cap = if cx.th.bg == Color::Reset { Style::new().bold() } else { Style::new().bg(cx.th.faint).bold() };
        let l = Line::from(vec![Span::styled(format!(" {} ", k.0), cap), Span::styled(format!(" {}", k.1), Style::new().fg(cx.th.muted))]);
        let w = width(k);
        buf.set_line(x, area.y, &l, w);
        if let Some(code) = k.2 {
            out.hits.push((Rect { x, y: area.y, width: w, height: 1 }, Hit::Key(code)));
        }
        w
    };
    // help and the way out are always there, in the same place
    let mut right = area.right();
    for k in [("q", "quit", Some(KeyCode::Char('q'))), ("?", "help", Some(KeyCode::Char('?')))] {
        if width(&k) + 1 > right - area.x {
            return;
        }
        right -= width(&k) + 1;
        put(buf, right, &k);
    }
    let mut x = area.x + 1;
    for k in keys(cx) {
        // a short one may still fit where a long one does not
        if x + width(&k) + 2 <= right {
            x += put(buf, x, &k) + 2;
        }
    }
}

const ZOOM: (&str, &str) = ("+ -", "less or more time in the graphs");

/// The keys of a page, then those that work on all of them, then the mouse.
fn help_words(tab: Tab) -> [(String, Vec<(&'static str, &'static str)>); 3] {
    let page = match tab {
        Tab::Overview => vec![("↑ ↓", "choose a device"), ("enter", "open the chosen device"), ZOOM],
        Tab::Devices => vec![("↑ ↓", "choose a device"), ("s", "sort by number, download, upload, used, signal"), ZOOM],
        Tab::History => vec![("v", "a graph or a table"), ("↑ ↓", "move in the table"), ("+ -", "the last hour, 6 hours or day")],
        Tab::Services => vec![ZOOM],
        Tab::Tux => vec![("↑ ↓ ← →", "choose an act"), ("enter", "play it"), ("esc", "stop it"), ("+ -", "Tux bigger or smaller")],
    };
    let all = vec![
        ("1 to 5", "open a page"),
        ("tab", "next page; with shift the one before"),
        ("p, space", "pause the screen, go on"),
        ("a", "Tux does something else"),
        ("o", "settings: look, numbers, pages, Tux"),
        ("w", "Tux on every page, or only on his own"),
        ("t", "next theme"),
        ("i", "icons, no icons, plain ASCII"),
        ("esc", "one step back"),
        ("q", "quit"),
    ];
    let mouse = vec![("click", "a page, device, heading, act or key"), ("in the strip", "Tux, ads, router, server, devices, the ground"), ("point", "at a graph, for the numbers of that moment"), ("shift+drag", "select text to copy it")];
    [(format!("{} page", tab.words()), page), ("Every page".into(), all), ("Mouse".into(), mouse)]
}

fn help(buf: &mut Buffer, area: Rect, tab: Tab, th: &Theme) -> Rect {
    let words = help_words(tab);
    let rows: usize = words.iter().map(|g| g.1.len() + 1).sum();
    // an empty line between the groups where there is room
    let airy = usize::from(area.height) >= rows + 4 + 2;
    let mut lines: Vec<Line> = Vec::new();
    for (i, (title, keys)) in words.into_iter().enumerate() {
        if airy && i > 0 {
            lines.push(Line::default());
        }
        lines.push(Line::styled(format!(" {title}"), Style::new().fg(th.net)).bold());
        lines.extend(keys.into_iter().map(|(k, what)| Line::from(vec![Span::raw(format!("   {k:<12}")).bold(), Span::styled(what, Style::new().fg(th.muted))])));
    }
    let w = 64.min(area.width);
    let h = (lines.len() as u16 + 2).min(area.height);
    let at = Rect { x: area.x + (area.width - w) / 2, y: area.y + (area.height - h) / 2, width: w, height: h };
    Clear.render(at, buf);
    let hint = Line::styled(" any key closes this ", Style::new().fg(th.muted)).right_aligned();
    let b = Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(th.net)).title_top(Line::from(" Keys ").bold()).title_bottom(hint);
    Paragraph::new(lines).style(Style::new().bg(th.bg).fg(th.ink)).block(b).render(at, buf);
    at
}

/// No room for boxes: the numbers that matter, one to a line.
fn tiny(buf: &mut Buffer, area: Rect, cx: &Cx) {
    let mut lines = vec![Line::from(state(cx)), Line::from(vec![Span::styled("↓ ", Style::new().fg(cx.th.down)), Span::raw(fmt::rate(cx.v.down))]), Line::from(vec![Span::styled("↑ ", Style::new().fg(cx.th.up)), Span::raw(fmt::rate(cx.v.up))])];
    lines.push(Line::from(ping(cx)));
    lines.push(Line::raw(format!("{} devices", cx.v.devices.as_ref().map_or("–".into(), |d| d.len().to_string()))));
    lines.extend(cx.v.alerts.iter().map(|a| Line::styled(format!("▲ {}", a.text), Style::new().fg(cx.th.warn))));
    Paragraph::new(lines).render(area, buf);
}

#[cfg(test)]
mod tests;
