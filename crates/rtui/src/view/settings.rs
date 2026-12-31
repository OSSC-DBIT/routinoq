//! The settings: every one with its value, changed on the spot, so what lies behind the panel shows what it does.

use super::Cx;
use super::widgets::borders;
use crate::app::{Drawn, Hit};
use crate::settings::{ENTRIES, Entry, Key};
use crate::theme::Icon;
use ratatui::buffer::Buffer;
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Clear, Widget};

const WIDTH: u16 = 62;
/// Where the values begin.
const VALUE: u16 = 18;

enum Row {
    Group(&'static str),
    One(&'static Entry),
}

fn rows() -> Vec<Row> {
    let mut all = Vec::new();
    for (i, e) in ENTRIES.iter().enumerate() {
        if i == 0 || ENTRIES[i - 1].group != e.group {
            all.push(Row::Group(e.group));
        }
        all.push(Row::One(e));
    }
    all
}

/// Below the strip where there is room, so that he can be seen changing.
fn place(area: Rect, strip: Option<Rect>, want: u16) -> Rect {
    let top = strip.map_or(area.y, |s| s.bottom()).min(area.bottom());
    let below = area.bottom() - top;
    let (y, room) = if below >= 14 { (top, below) } else { (area.y, area.height) };
    let (w, h) = (WIDTH.min(area.width), want.min(room));
    // at the right, over the smaller half of the numbers
    Rect { x: if area.width > w + 40 { area.right() - w - 2 } else { area.x + (area.width - w) / 2 }, y: y + (room - h) / 2, width: w, height: h }
}

pub fn draw(buf: &mut Buffer, area: Rect, cx: &Cx, chosen: Key, out: &mut Drawn) -> Rect {
    let rows = rows();
    let at = place(area, out.strip, rows.len() as u16 + 4);
    Clear.render(at, buf);
    buf.set_style(at, Style::new().bg(cx.th.bg).fg(cx.th.ink));
    let title = Line::from(vec![Span::raw(" "), Span::styled(cx.glyphs.icon(Icon::Settings), Style::new().fg(cx.th.net)), Span::raw("Settings ").bold()]);
    let keys = Line::styled(" ← → change   r reset   R reset all   esc close ", Style::new().fg(cx.th.muted)).right_aligned();
    borders(cx).border_style(Style::new().fg(cx.th.net)).title_top(title).title_bottom(keys).render(at, buf);
    let inner = at.inner(Margin::new(2, 1));
    if inner.height < 1 || inner.width < 4 {
        return at;
    }
    // the last two lines say what the chosen one is about
    let (list, about) = if inner.height >= 6 { (inner.height - 2, 1) } else { (inner.height, 0) };
    let mine = rows.iter().position(|r| matches!(r, Row::One(e) if e.key == chosen)).unwrap_or(0);
    let top = mine.saturating_sub(usize::from(list) / 2).min(rows.len().saturating_sub(list.into()));
    for (i, row) in rows.iter().skip(top).take(list.into()).enumerate() {
        let r = Rect { y: inner.y + i as u16, height: 1, ..inner };
        let e = match row {
            Row::Group(g) => {
                buf.set_stringn(r.x, r.y, g, r.width.into(), Style::new().fg(cx.th.net).bold());
                continue;
            }
            Row::One(e) => e,
        };
        let on = e.key == chosen;
        let style = match (on, cx.th.bg == Color::Reset) {
            (false, _) => Style::new(),
            (true, true) => Style::new().reversed(),
            (true, false) => Style::new().bg(cx.th.faint).bold(),
        };
        buf.set_style(r, style);
        let mark = if on { "› " } else { "  " };
        buf.set_stringn(r.x, r.y, format!("{mark}{}", e.title), usize::from(VALUE.min(r.width)), style.fg(if on { cx.th.ink } else { cx.th.muted }));
        out.hits.push((r, Hit::Set(e.key)));
        if r.width <= VALUE + 8 {
            continue;
        }
        let (x, w) = (r.x + VALUE, r.width - VALUE);
        let k = cx.app.set.get(e.key);
        // all choices where they fit, else the one between its arrows
        let all: usize = e.choices.iter().map(|c| c.chars().count() + 2).sum();
        let own = |i: usize| Style::new().fg(if i == k { cx.th.good } else { cx.th.muted });
        if on && all + 4 <= usize::from(w) && cx.th.bg != Color::Reset {
            let words = e.choices.iter().enumerate().flat_map(|(i, c)| [if i == k { Span::styled(*c, own(i)).bold() } else { Span::styled(*c, own(i)) }, Span::raw("  ")]);
            buf.set_line(x, r.y, &Line::from_iter([Span::raw("‹ ")].into_iter().chain(words).chain([Span::raw("›")])), w);
            arrows(out, e.key, r, x, all as u16 + 3);
        } else if on {
            let words = format!("‹ {} ›", e.choices[k]);
            let n = words.chars().count() as u16;
            buf.set_stringn(x, r.y, words, w.into(), style);
            arrows(out, e.key, r, x, n);
        } else {
            let own = if k == e.usual { Style::new() } else { Style::new().fg(cx.th.good) };
            buf.set_stringn(x + 2, r.y, e.choices[k], usize::from(w - 2), own);
        }
    }
    if about > 0 {
        let e = &ENTRIES[chosen as usize];
        buf.set_stringn(inner.x, inner.bottom() - 1, e.about, inner.width.into(), Style::new().fg(cx.th.muted));
        if rows.len() > usize::from(list) {
            let words = format!("{} of {}", chosen as usize + 1, ENTRIES.len());
            let w = words.len() as u16;
            if w < inner.width {
                buf.set_string(inner.right() - w, inner.bottom() - 2, words, Style::new().fg(cx.th.muted));
            }
        }
    }
    at
}

/// The two arrows of the chosen one, and everything between them for the next choice.
fn arrows(out: &mut Drawn, k: Key, r: Rect, x: u16, w: u16) {
    let mut hit = |x: u16, w: u16, back| {
        let at = Rect { x, width: w, ..r }.intersection(r);
        if !at.is_empty() {
            // before the row itself: the first one that is hit counts
            out.hits.insert(0, (at, Hit::Turn(k, back)));
        }
    };
    hit(x + 2, w.saturating_sub(2), false);
    hit(x.saturating_sub(1), 3, true);
}
