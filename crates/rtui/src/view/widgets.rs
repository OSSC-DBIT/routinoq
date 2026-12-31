//! The small pieces the views share: boxes, meters, signal bars, big digits, the name at the top.

use super::Cx;
use crate::fmt;
use crate::graph::Traffic;
use crate::sample::Point;
use crate::settings::Key;
use crate::theme::{Glyphs, Icon, mix};
use ratatui::buffer::Buffer;
use ratatui::layout::{Margin, Rect};
use ratatui::style::{Color, Style, Stylize};
use ratatui::symbols::border;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Widget};

/// An empty box with the lines somebody likes.
pub fn borders(cx: &Cx) -> Block<'static> {
    const NONE: border::Set = border::Set { top_left: " ", top_right: " ", bottom_left: " ", bottom_right: " ", vertical_left: " ", vertical_right: " ", horizontal_top: " ", horizontal_bottom: " " };
    let b = Block::bordered();
    match cx.app.set.word(Key::Borders) {
        "square" => b.border_type(BorderType::Plain),
        "double" => b.border_type(BorderType::Double),
        "thick" => b.border_type(BorderType::Thick),
        "none" => b.border_set(NONE),
        _ => b.border_type(BorderType::Rounded),
    }
}

/// A quiet box with its title in the upper line, in front of it an icon in `colour`; returns the room inside.
pub fn panel(buf: &mut Buffer, area: Rect, cx: &Cx, colour: Color, (icon, title): (Icon, &str), facts: &str, right: &str) -> Rect {
    let mut t = vec![Span::raw(" "), Span::styled(cx.glyphs.icon(icon), Style::new().fg(colour)), Span::styled(title.to_string(), Style::new().fg(cx.th.ink)).bold(), Span::raw(" ")];
    if !facts.is_empty() {
        t.push(Span::styled(format!("{facts} "), Style::new().fg(cx.th.muted)));
    }
    let left = Line::from(t);
    let mut b = borders(cx).border_style(Style::new().fg(cx.th.line)).style(Style::new().fg(cx.th.ink));
    let words = Line::styled(format!(" {right} "), Style::new().fg(cx.th.muted)).right_aligned();
    if !right.is_empty() && left.width() + words.width() + 4 <= area.width.into() {
        b = b.title_top(words);
    }
    b.title_top(left).render(area, buf);
    area.inner(Margin::new(2, 1))
}

/// btop's meter: green, then yellow, then red.
pub fn meter(cx: &Cx, percent: Option<f64>, cells: usize) -> Vec<Span<'static>> {
    let lit = percent.map_or(0, |p| ((p / 100.0 * cells as f64).round() as usize).clamp(1, cells.max(1)));
    let (on, off) = if cx.glyphs == Glyphs::Ascii { ("#", ".") } else { ("━", "━") };
    (0..cells).map(|i| if i < lit { Span::styled(on, Style::new().fg(cx.th.heat(i as f64 / (cells.max(2) - 1) as f64))) } else { Span::styled(off, Style::new().fg(cx.th.off)) }).collect()
}

/// A meter for a share that is neither good nor bad: one colour.
pub fn share(cx: &Cx, percent: f64, cells: usize, colour: Color) -> Vec<Span<'static>> {
    let lit = if percent <= 0.0 { 0 } else { ((percent / 100.0 * cells as f64).round() as usize).clamp(1, cells) };
    let (on, off) = if cx.glyphs == Glyphs::Ascii { ("#", ".") } else { ("━", "━") };
    vec![Span::styled(on.repeat(lit), Style::new().fg(colour)), Span::styled(off.repeat(cells - lit), Style::new().fg(cx.th.off))]
}

/// Four rising bars, like the page's.
pub fn signal(cx: &Cx, dbm: Option<i32>) -> Vec<Span<'static>> {
    let (n, _) = fmt::signal(dbm);
    let on = if n == 1 { cx.th.warn } else { cx.th.good };
    (0..4u8)
        .map(|i| {
            let lit = i < n;
            let glyph = match (cx.glyphs, lit) {
                (Glyphs::Ascii, true) => "|",
                (Glyphs::Ascii, false) => ".",
                // never the full height: the rows of a table stay apart
                _ => ["▁", "▃", "▅", "▇"][usize::from(i)],
            };
            Span::styled(glyph, Style::new().fg(if lit { on } else { cx.th.off }))
        })
        .collect()
}

/// `name  value` with the value at the right edge.
pub fn pair(buf: &mut Buffer, area: Rect, y: u16, left: Line, right: Line) {
    if y >= area.bottom() {
        return;
    }
    let w = (right.width() as u16).min(area.width);
    buf.set_line(area.x, y, &left, area.width.saturating_sub(w + 1));
    buf.set_line(area.right() - w, y, &right, w);
}

// ------------------------------------------------------------------ letters made of half blocks

/// Six rows of dots; two rows make one row of characters.
fn glyph(c: char) -> [&'static str; 6] {
    match c {
        'O' => [".###.", "#...#", "#...#", "#...#", "#...#", ".###."],
        'S' => [".####", "#....", ".###.", "....#", "....#", "####."],
        'C' => [".####", "#....", "#....", "#....", "#....", ".####"],
        'R' => ["####.", "#...#", "####.", "#.#..", "#..#.", "#...#"],
        'U' => ["#...#", "#...#", "#...#", "#...#", "#...#", ".###."],
        'T' => ["#####", "..#..", "..#..", "..#..", "..#..", "..#.."],
        'E' => ["#####", "#....", "####.", "#....", "#....", "#####"],
        '0' => ["####", "#..#", "#..#", "#..#", "#..#", "####"],
        '1' => ["..#.", ".##.", "..#.", "..#.", "..#.", ".###"],
        '2' => ["####", "...#", "...#", "####", "#...", "####"],
        '3' => ["####", "...#", ".###", "...#", "...#", "####"],
        '4' => ["#..#", "#..#", "#..#", "####", "...#", "...#"],
        '5' => ["####", "#...", "####", "...#", "...#", "####"],
        '6' => ["####", "#...", "#...", "####", "#..#", "####"],
        '7' => ["####", "...#", "...#", "..#.", "..#.", "..#."],
        '8' => ["####", "#..#", "####", "#..#", "#..#", "####"],
        '9' => ["####", "#..#", "#..#", "####", "...#", "####"],
        '.' => [".", ".", ".", ".", ".", "#"],
        '–' => ["....", "....", "####", "....", "....", "...."],
        _ => ["..", "..", "..", "..", "..", ".."],
    }
}

pub fn big_width(text: &str) -> u16 {
    text.chars().map(|c| glyph(c)[0].len() as u16 + 1).sum::<u16>().saturating_sub(1)
}

/// The widest number `fmt::rate_parts` makes ("23.1") and its unit beside it.
pub const BIG_RATE_W: u16 = 16 + 1 + 6;

/// Text three rows high, for the letters above; `colour` by how far along the text.
pub fn big(buf: &mut Buffer, x: u16, y: u16, text: &str, colour: impl Fn(f64) -> Color) {
    let width = f64::from(big_width(text).max(2) - 1);
    let mut at = 0;
    for c in text.chars() {
        let g = glyph(c);
        for i in 0..g[0].len() {
            let dot = |row: usize| g[row].as_bytes()[i] == b'#';
            for row in 0..3u16 {
                let r = usize::from(row) * 2;
                let half = match (dot(r), dot(r + 1)) {
                    (true, true) => '█',
                    (true, false) => '▀',
                    (false, true) => '▄',
                    _ => continue,
                };
                if let Some(cell) = buf.cell_mut((x + at, y + row)) {
                    cell.set_char(half).set_fg(colour(f64::from(at) / width));
                }
            }
            at += 1;
        }
        at += 1;
    }
}

pub fn banner(buf: &mut Buffer, x: u16, y: u16, cx: &Cx) {
    big(buf, x, y, "OSSC ROUTER", |k| mix(cx.th.banner[0], cx.th.banner[1], k));
}

pub const BANNER_W: u16 = 61;

// ------------------------------------------------------------------ the live graph's words

pub fn ago(s: f64) -> String {
    let s = s.round() as u64;
    match (s / 60, s % 60) {
        (0, 0 | 1) => "now".into(),
        (0, s) => format!("{s} s ago"),
        (m, 0) => format!("{m} min ago"),
        (m, s) => format!("{m} min {s} s ago"),
    }
}

/// Marks for the last minutes, from now into the past.
pub fn live_ticks(window: f64) -> Vec<(f64, String)> {
    let step = if window <= 60.0 { 20.0 } else if window <= 180.0 { 60.0 } else { 120.0 };
    (0..=(window / step) as u32).map(|i| f64::from(i) * step).map(|s| (s, if s == 0.0 { "now".into() } else if s < 60.0 { format!("{s:.0} s") } else { format!("{:.0} min", s / 60.0) })).collect()
}

pub fn window_words(s: f64) -> String {
    if s >= 3600.0 { format!("last {:.0} h", s / 3600.0) } else { format!("last {:.0} min", s / 60.0) }
}

/// Download and upload over the live window.
pub fn live_graph(buf: &mut Buffer, area: Rect, cx: &Cx, points: &[Point]) {
    Traffic { points, now: cx.v.mono, window: cx.live, ticks: &live_ticks(cx.live), cursor: cx.app.mouse, when: &|a, _| ago(a), theme: cx.th }.render(area, buf);
}
