//! Tux's own page: the strip as big as it gets, and every act of it to be played.

use super::Cx;
use super::widgets::panel;
use crate::app::{Drawn, Hit};
use crate::scene::acts::Group;
use crate::theme::Icon;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style, Stylize};
use ratatui::text::{Line, Span};

/// The least a column of the list needs, and more than it ever uses.
const COLUMN: (u16, u16) = (17, 32);

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    Title(&'static str),
    Act(usize, &'static str),
    Gap,
}

/// The rows for the strip on a screen of this size: what the list does not need, or half.
pub fn strip_rows(area: Rect, cx: &Cx) -> u16 {
    let room = area.height.saturating_sub(3); // name, tabs, keys
    let most = columns(area.width.saturating_sub(4));
    // his page: at least two fifths of it are his, and the list has pages where that is too short for all of it
    let list = (8..64).find(|h| whole(&cx.app.stage.acts, *h, most).is_some()).unwrap_or(64) as u16 + 2;
    cx.app.stage.big(area.width, area.height, room.saturating_sub(list.min(room * 3 / 5)))
}

fn columns(width: u16) -> usize {
    usize::from(width / COLUMN.0).max(1)
}

/// Every group with its acts, numbered through.
fn blocks(groups: &[Group]) -> Vec<Vec<Row>> {
    let mut i = 0..;
    groups.iter().map(|g| std::iter::once(Row::Title(g.title)).chain(g.acts.iter().zip(&mut i).map(|(a, i)| Row::Act(i, a.title))).collect()).collect()
}

/// The list in at most `most` columns of `high` rows without breaking a group; `None`: that does not work.
fn whole(groups: &[Group], high: usize, most: usize) -> Option<Vec<Vec<Row>>> {
    let blocks = blocks(groups);
    if blocks.iter().any(|b| b.len() > high) {
        return None;
    }
    if blocks.len() <= most {
        return Some(blocks);
    }
    let mut all: Vec<Vec<Row>> = Vec::new();
    for b in blocks {
        match all.last_mut().filter(|c| c.len() + 1 + b.len() <= high) {
            Some(c) => {
                c.push(Row::Gap);
                c.extend(b);
            }
            None => all.push(b),
        }
    }
    (all.len() <= most).then_some(all)
}

/// The same when there is no room for that: a group that goes on in the next column has its name there again.
fn broken(groups: &[Group], high: usize) -> Vec<Vec<Row>> {
    let mut all: Vec<Vec<Row>> = vec![Vec::new()];
    for b in blocks(groups) {
        let last = all.last().map_or(0, Vec::len);
        if last > 0 && last + 3 > high {
            all.push(Vec::new());
        }
        for (k, row) in b.iter().enumerate() {
            if all.last().is_some_and(|c| c.len() >= high) {
                all.push(if high > 1 { vec![b[0]] } else { Vec::new() });
            }
            if let Some(c) = all.last_mut() {
                if k == 0 && !c.is_empty() {
                    c.push(Row::Gap);
                }
                c.push(*row);
            }
        }
    }
    all
}

pub fn draw(buf: &mut Buffer, area: Rect, cx: &Cx, out: &mut Drawn) {
    if area.height < 3 {
        return;
    }
    let stage = &cx.app.stage;
    let playing = stage.playing();
    let now = if stage.broken() {
        "the strip stopped: a mistake in it".into()
    } else if stage.off {
        "switched off: o for the settings".into()
    } else if out.strip.is_none() {
        "make the window bigger to see him".into()
    } else {
        playing.map_or(String::new(), |(_, a)| format!("now: {a}"))
    };
    let (high, most) = (usize::from(area.height - 2), columns(area.width.saturating_sub(4)));
    let mut page = String::new();
    let shown = whole(&stage.acts, high, most).unwrap_or_else(|| {
        // a page of the columns: the one with the chosen act
        let all = broken(&stage.acts, high);
        let at = all.iter().position(|c| c.iter().any(|r| matches!(r, Row::Act(i, _) if *i == cx.app.act))).unwrap_or(0) / most;
        if all.len() > most {
            page = format!("page {} of {}", at + 1, all.len().div_ceil(most));
        }
        all.into_iter().skip(at * most).take(most).collect()
    });
    let inner = panel(buf, area, cx, cx.th.dev, (Icon::Tux, "Acts"), &page, &now);
    if inner.width < 4 {
        return;
    }
    let wide = (inner.width / shown.len().max(1) as u16).clamp(COLUMN.0.min(inner.width), COLUMN.1);
    for (k, column) in shown.into_iter().enumerate() {
        for (y, row) in column.into_iter().enumerate() {
            let r = Rect { x: inner.x + k as u16 * wide, y: inner.y + y as u16, width: if wide > 18 { wide - 2 } else { wide }, height: 1 }.intersection(inner);
            match row {
                Row::Gap => {}
                Row::Title(t) => {
                    buf.set_stringn(r.x, r.y, t, r.width.into(), Style::new().fg(cx.th.dev).bold());
                }
                Row::Act(i, t) => {
                    let (chosen, on) = (i == cx.app.act, playing.is_some_and(|p| p.0 == i));
                    let style = Style::new().fg(if on { cx.th.good } else { cx.th.ink });
                    let style = if !chosen { style } else if cx.th.bg == Color::Reset { style.reversed() } else { style.bg(cx.th.faint).bold() };
                    buf.set_style(r, style);
                    buf.set_stringn(r.x, r.y, format!("{} {t}", if on { "▶" } else if chosen { "›" } else { " " }), r.width.into(), style);
                    out.hits.push((r, Hit::Act(i)));
                }
            }
        }
    }
    // what the chosen one is about, in the box's lower line
    if let Some(a) = stage.list().nth(cx.app.act) {
        let l = Line::from(vec![Span::styled(format!(" {}: ", a.title), Style::new().fg(cx.th.ink)).bold(), Span::styled(format!("{} ", a.about), Style::new().fg(cx.th.muted))]);
        buf.set_line(area.x + 2, area.bottom() - 1, &l, area.width.saturating_sub(4));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::acts::groups;

    /// Each act once and in order, no column too high, and every column begins with the name of a group.
    fn check(all: &[Vec<Row>], high: usize) {
        let acts: Vec<_> = all.iter().flatten().filter_map(|r| if let Row::Act(i, _) = r { Some(*i) } else { None }).collect();
        assert_eq!(acts, (0..58).collect::<Vec<_>>());
        for c in all {
            assert!(c.len() <= high && matches!(c[0], Row::Title(_)) && !matches!(c.last(), Some(Row::Title(_) | Row::Gap)), "{high}: {c:?}");
        }
    }

    /// The narrowest column has room for every name, with the mark in front of it.
    #[test]
    fn names_fit() {
        for a in groups().iter().flat_map(|g| &g.acts) {
            assert!(a.title.chars().count() + 2 <= usize::from(COLUMN.0), "{}", a.title);
        }
    }

    #[test]
    fn groups_stay_whole_where_they_can() {
        let g = groups();
        // half of the user's screen: three columns of 28 rows
        let c = whole(&g, 28, 3).unwrap();
        check(&c, 28);
        assert_eq!(c.iter().map(Vec::len).collect::<Vec<_>>(), [27, 23, 15]);
        assert_eq!(whole(&g, 16, 5).unwrap().len(), 5, "one each");
        assert!(whole(&g, 26, 2).is_none() && whole(&g, 15, 5).is_none());
        for high in 4..40 {
            check(&broken(&g, high), high);
        }
        broken(&g, 1);
    }
}
