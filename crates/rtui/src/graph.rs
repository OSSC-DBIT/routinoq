//! Graphs of solid bars, eight steps to a character, after the web dashboard: they get brighter with height,
//! download above the line and upload below it, both on one scale. A column without a measurement stays empty;
//! one that measured nothing gets a thin grey line.

use crate::fmt;
use crate::sample::Point;
use crate::theme::{Theme, mix};
use ratatui::buffer::{Buffer, Cell};
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear, Widget};

/// Mean of `value` in each of `cols` equal columns of the `window` seconds up to `now`. The columns stand
/// still on the clock (they do not shimmer as time goes on); the last one is not full yet.
/// `series`: (end, length, value), the value being the mean over that length.
pub fn columns(series: impl Iterator<Item = (f64, f64, Option<f64>)>, now: f64, window: f64, cols: usize) -> Vec<Option<f64>> {
    let mut sum = vec![(0.0, 0.0); cols];
    if cols == 0 || window <= 0.0 {
        return Vec::new();
    }
    let bin = window / cols as f64;
    let first = first_column(now, bin, cols);
    for (end, len, value) in series {
        let Some(v) = value else { continue };
        let start = end - len;
        // the columns this sample reaches into, and how much of each
        let a = ((start / bin).floor() - first).max(0.0);
        let b = ((end / bin).ceil() - first).min(cols as f64);
        let mut i = a;
        while i < b {
            let left = (first + i) * bin;
            let part = end.min(left + bin) - start.max(left);
            if part > 0.0 {
                let c = &mut sum[i as usize];
                c.0 += v * part;
                c.1 += part;
            }
            i += 1.0;
        }
    }
    sum.into_iter().map(|(v, t)| (t > bin * 1e-6).then_some(v / t)).collect()
}

fn first_column(now: f64, bin: f64, cols: usize) -> f64 {
    (now / bin).ceil() - cols as f64
}

/// The next round number at or above `v`: 1, 2 or 5 times a power of ten.
pub fn nice(v: f64) -> f64 {
    let p = 10f64.powf(v.max(1e-9).log10().floor());
    [1.0, 2.0, 5.0].into_iter().find(|m| m * p >= v * 0.999).unwrap_or(10.0) * p
}

/// A character filled to `n` eighths from the bottom.
const EIGHTHS: [char; 9] = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];

/// Bars in `area`, one to a character, `heights` in eighths, growing up from the bottom or down from the top.
/// `colour`: by the row, counted from where the bars start.
fn bars(buf: &mut Buffer, area: Rect, heights: &[Option<u16>], up: bool, colour: impl Fn(u16) -> Color, off: Color) {
    for (x, h) in (area.x..area.right()).zip(heights) {
        let Some(h) = *h else { continue };
        if h == 0 && up && area.height > 0 {
            // measured, and nothing there; never below download, only once
            if let Some(c) = buf.cell_mut((x, area.bottom() - 1)) {
                c.set_char(EIGHTHS[1]).set_fg(off);
            }
        }
        for row in 0..area.height.min(h.div_ceil(8)) {
            let n = usize::from((h - row * 8).min(8));
            let y = if up { area.bottom() - 1 - row } else { area.top() + row };
            let Some(c) = buf.cell_mut((x, y)) else { continue };
            if up || n == 8 {
                c.set_char(EIGHTHS[n]).set_fg(colour(row));
            } else {
                // there are no characters filled from the top: one filled from the bottom, with its colours changed over
                c.set_char(EIGHTHS[8 - n]);
                if c.bg == Color::Reset {
                    c.set_fg(colour(row)).modifier.insert(Modifier::REVERSED);
                } else {
                    let under = c.bg;
                    c.set_fg(under).set_bg(colour(row));
                }
            }
        }
    }
}

/// Changes a character of a bar that hangs down back to one that says how full it is, for a screen of letters.
pub fn upright(c: &mut Cell, bg: Color) {
    let Some(n) = c.symbol().chars().next().and_then(|s| EIGHTHS[1..8].iter().position(|e| *e == s)) else { return };
    let turned = c.modifier.contains(Modifier::REVERSED);
    if turned || c.bg != bg {
        let colour = if turned { c.fg } else { c.bg };
        c.modifier.remove(Modifier::REVERSED);
        c.set_char(EIGHTHS[7 - n]).set_fg(colour).set_bg(bg);
    }
}

fn eighths(v: Option<f64>, per_unit: f64, most: u16) -> Option<u16> {
    v.map(|v| {
        let d = v * per_unit;
        if d > 0.1 { (d.round() as u16).clamp(1, most) } else { 0 }
    })
}

fn put_right(buf: &mut Buffer, right: u16, y: u16, words: &str, colour: Color) {
    let w = Span::raw(words).width() as u16;
    buf.set_string(right.saturating_sub(w), y, words, Style::new().fg(colour));
}

/// Marks under a graph from the right to the left; one that would touch its neighbour is left out.
fn time_axis(buf: &mut Buffer, x: u16, width: u16, y: u16, window: f64, ticks: &[(f64, String)], colour: Color) {
    let mut free = x + width + 2;
    for (ago, label) in ticks {
        let w = Span::raw(label.as_str()).width() as u16;
        if *ago < 0.0 || *ago > window * 1.001 || w > width {
            continue;
        }
        let at = f64::from(x) + (1.0 - ago / window) * f64::from(width);
        let left = ((at - f64::from(w) / 2.0).round().max(0.0) as u16).clamp(x, x + width - w);
        if left + w + 2 > free {
            continue;
        }
        free = left;
        buf.set_string(left, y, label, Style::new().fg(colour));
    }
}

// ------------------------------------------------------------------ download and upload

pub struct Traffic<'a> {
    pub points: &'a [Point],
    pub now: f64,
    /// Seconds shown.
    pub window: f64,
    /// Marks under the graph, from now into the past: (seconds ago, words).
    pub ticks: &'a [(f64, String)],
    /// The mouse, for the numbers of the column under it.
    pub cursor: Option<Position>,
    /// What to call a column that ended this many seconds ago and is this long.
    pub when: &'a dyn Fn(f64, f64) -> String,
    pub theme: &'a Theme,
}

/// The scale never goes below this, so that background noise does not look like a download.
const LEAST_BPS: f64 = 5e5;

impl Widget for Traffic<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let area = area.intersection(buf.area);
        let th = self.theme;
        let gutter: u16 = if area.width >= 60 { 11 } else { 6 };
        if area.width < gutter + 8 || area.height < 3 {
            return;
        }
        let axis = u16::from(area.height >= 5);
        let plot = Rect { x: area.x + gutter, width: area.width - gutter, height: area.height - axis, ..area };
        let n = usize::from(plot.width);
        let get = |f: fn(&Point) -> Option<u64>| columns(self.points.iter().map(|p| (p.t, p.dt, f(p).map(|v| v as f64))), self.now, self.window, n);
        let (down, up) = (get(|p| p.down), get(|p| p.up));
        let most = |v: &[Option<f64>]| v.iter().flatten().copied().fold(0.0, f64::max);
        let (max_d, max_u) = (most(&down).max(LEAST_BPS), most(&up));

        // one scale: as many rows for each as its share of the whole
        let parts = if plot.height <= 5 { 2.0 } else if plot.height <= 14 { 3.0 } else { 5.0 };
        // a round number in the unit it is written in
        let bits = fmt::scale(0.0).0 / 1e3;
        let step = nice((max_d + max_u) / parts / bits) * bits;
        let top = (max_d / step - 1e-6).ceil() * step;
        let low = (max_u * 1.05).max(top * 0.1);
        // rounded up: the smaller part must not keep the bigger one from using its rows
        let rows_u = ((f64::from(plot.height) * low / (top + low)).ceil() as u16).clamp(1, plot.height - 1);
        let rows_d = plot.height - rows_u;
        let px = (f64::from(rows_d * 8) / top).min(f64::from(rows_u * 8) / low);
        let above = Rect { height: rows_d, ..plot };
        let below = Rect { y: plot.y + rows_d, height: rows_u, ..plot };

        // the grid, then the bars over it
        let base = plot.y + rows_d; // the first row below the line
        let row_of = |b: f64| ((b * px / 8.0).ceil() as u16).max(1); // rows from the line to `b`
        let grid = |buf: &mut Buffer, y: u16| buf.set_string(plot.x, y, "─".repeat(plot.width.into()), Style::new().fg(th.faint));
        let label = |buf: &mut Buffer, y: u16, b: f64, unit: bool| {
            let (div, long, short) = fmt::scale(top);
            let n = fmt::plain(b / div);
            let words = match (unit, gutter > 6) {
                (true, true) => format!("{n} {long}"),
                (true, false) => format!("{n}{short}"),
                _ => n,
            };
            put_right(buf, plot.x - 1, y, &words, th.muted);
        };
        let steps = (top / step).round() as u32;
        let mut taken = 1; // rows from the line that have a label: 0 is on the first
        label(buf, base - 1, 0.0, false);
        for i in 1..=steps {
            let b = f64::from(i) * step;
            let r = row_of(b).min(rows_d);
            if r <= taken {
                continue;
            }
            taken = r;
            grid(buf, base - r);
            label(buf, base - r, b, i == steps);
        }
        let mut taken = 0;
        for i in 1.. {
            let b = f64::from(i) * step;
            if b > max_u * 1.05 {
                break;
            }
            let r = row_of(b);
            if r > rows_u {
                break;
            }
            if r > taken {
                taken = r;
                if r > 1 {
                    grid(buf, base + r - 1);
                }
                label(buf, base + r - 1, b, false);
            }
        }
        let under = self.cursor.filter(|p| plot.contains(*p));
        let k = under.map(|at| usize::from(at.x - plot.x)).filter(|k| down[*k].is_some() || up[*k].is_some());
        if let (Some(at), Some(_)) = (under, k) {
            buf.set_style(Rect { x: at.x, width: 1, ..plot }, Style::new().bg(th.faint));
        }
        let shade = |ramp: [Color; 2], rows: u16| move |row: u16| mix(ramp[0], ramp[1], f64::from(row) / f64::from(rows.max(2) - 1));
        let high = |v: &[Option<f64>], rows: u16| v.iter().map(|v| eighths(*v, px, rows * 8)).collect::<Vec<_>>();
        bars(buf, above, &high(&down, rows_d), true, shade(th.down_ramp, rows_d), th.off);
        bars(buf, below, &high(&up, rows_u), false, shade(th.up_ramp, rows_u.max(4)), th.off);
        if axis == 1 {
            time_axis(buf, plot.x, plot.width, plot.bottom(), self.window, self.ticks, th.muted);
        }

        // the numbers of the column under the mouse
        let (Some(at), Some(k)) = (under, k) else { return };
        let bin = self.window / n as f64;
        let end = (first_column(self.now, bin, n) + k as f64 + 1.0) * bin;
        let row = |arrow: &'static str, colour, v: Option<f64>| {
            Line::from(vec![Span::styled(arrow, Style::new().fg(colour)), Span::raw(fmt::rate(v.map(|v| v.round() as u64)))])
        };
        let words = [Line::styled((self.when)((self.now - end).max(0.0), bin), Style::new().fg(th.muted)), row("↓ ", th.down, down[k]), row("↑ ", th.up, up[k])];
        let w = words.iter().map(Line::width).max().unwrap_or(0) as u16 + 4;
        if w > plot.width || plot.height < 5 {
            return;
        }
        let x = if at.x + 2 + w <= plot.right() { at.x + 2 } else { at.x.saturating_sub(w + 1).max(plot.x) };
        let tip = Rect { x, y: at.y.saturating_sub(2).clamp(plot.y, plot.bottom() - 5), width: w, height: 5 };
        Clear.render(tip, buf);
        buf.set_style(tip, Style::new().bg(th.bg).fg(th.ink));
        Block::bordered().border_type(BorderType::Rounded).border_style(Style::new().fg(th.net)).render(tip, buf);
        for (i, line) in words.iter().enumerate() {
            buf.set_line(tip.x + 2, tip.y + 1 + i as u16, line, w - 4);
        }
    }
}

// ------------------------------------------------------------------ one value

/// One value over time (processor, temperature, lookups), from 0 to `max`.
pub struct Trace<'a> {
    pub points: &'a [(f64, f64, Option<f64>)],
    pub now: f64,
    pub window: f64,
    pub max: f64,
    /// Written at the top and the middle of the scale.
    pub label: &'a dyn Fn(f64) -> String,
    pub ticks: &'a [(f64, String)],
    /// By height, 0..=1.
    pub colour: &'a dyn Fn(f64) -> Color,
    pub theme: &'a Theme,
}

impl Widget for Trace<'_> {
    fn render(self, area: Rect, buf: &mut Buffer) {
        let area = area.intersection(buf.area);
        let gutter = 6;
        if area.width < gutter + 8 || area.height < 2 || self.max <= 0.0 {
            return;
        }
        let axis = u16::from(area.height >= 5);
        let plot = Rect { x: area.x + gutter, width: area.width - gutter, height: area.height - axis, ..area };
        let rows = plot.height;
        let cols = columns(self.points.iter().copied(), self.now, self.window, usize::from(plot.width));
        let heights: Vec<_> = cols.iter().map(|v| eighths(*v, f64::from(rows * 8) / self.max, rows * 8)).collect();
        for (y, v) in [(plot.y, self.max), (plot.y + rows / 2, self.max / 2.0)] {
            if y > plot.y && rows < 6 {
                break;
            }
            buf.set_string(plot.x, y, "─".repeat(plot.width.into()), Style::new().fg(self.theme.faint));
            put_right(buf, plot.x - 1, y, &(self.label)(v), self.theme.muted);
        }
        put_right(buf, plot.x - 1, plot.bottom() - 1, "0", self.theme.muted);
        bars(buf, plot, &heights, true, |row| (self.colour)(f64::from(row) / f64::from(rows.max(2) - 1)), self.theme.off);
        if axis == 1 {
            time_axis(buf, plot.x, plot.width, plot.bottom(), self.window, self.ticks, self.theme.muted);
        }
    }
}

// ------------------------------------------------------------------ a device's activity in one row

/// What a device did lately, as `width` characters: one step is a factor of four, from 10 kbit/s. Never a full
/// character, so that the rows of a table stay apart.
pub fn activity(points: &[Point], now: f64, window: f64, width: usize, theme: &Theme) -> Vec<Span<'static>> {
    let cols = columns(points.iter().map(|p| (p.t, p.dt, Some((p.down.unwrap_or(0) + p.up.unwrap_or(0)) as f64))), now, window, width);
    let level = |v: Option<f64>| v.map_or(0, |bps| if bps > 1e4 { ((bps / 1e4).log(4.0) as usize + 1).min(6) } else { 0 });
    cols.into_iter()
        .map(|c| match level(c) {
            0 => Span::styled(EIGHTHS[1].to_string(), Style::new().fg(theme.off)),
            n => Span::styled(EIGHTHS[n].to_string(), Style::new().fg(mix(theme.down_ramp[0], theme.down_ramp[1], n as f64 / 6.0))),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::{ROUTER, THEMES};

    #[test]
    fn columns_are_means_over_time() {
        // 4 columns of 10 s up to now = 40: a sample over (5, 25] fills half of the first, the second, and half of the third
        let c = columns([(25.0, 20.0, Some(8.0))].into_iter(), 40.0, 40.0, 4);
        assert_eq!(c, [Some(8.0), Some(8.0), Some(8.0), None]);
        // two samples in one column, weighted by their length
        let c = columns([(3.0, 3.0, Some(10.0)), (4.0, 1.0, Some(50.0))].into_iter(), 10.0, 10.0, 1);
        assert_eq!(c, [Some(20.0)]);
        // no uplink is a hole, not a zero
        let c = columns([(1.0, 1.0, Some(0.0)), (2.0, 1.0, None)].into_iter(), 2.0, 2.0, 2);
        assert_eq!(c, [Some(0.0), None]);
        // what is older than the window is not in the first column
        assert_eq!(columns([(5.0, 5.0, Some(1.0))].into_iter(), 100.0, 10.0, 2), [None, None]);
        assert!(columns(std::iter::empty(), 10.0, 10.0, 0).is_empty());
    }

    #[test]
    fn columns_stand_still_on_the_clock() {
        let series: Vec<_> = (1..=30).map(|t| (f64::from(t), 1.0, Some(f64::from(t)))).collect();
        let a = columns(series.iter().copied(), 29.5, 20.0, 10);
        let b = columns(series.iter().copied(), 30.0, 20.0, 10);
        assert_eq!(a, b, "half a second later, still in the same column: nothing moves");
    }

    #[test]
    fn round_scales() {
        for (v, n) in [(0.7, 1.0), (1.0, 1.0), (1.2, 2.0), (23e6, 50e6), (60e6, 100e6), (1e9, 1e9)] {
            assert!((nice(v) - n).abs() < n * 1e-9, "{v}: {}", nice(v));
        }
        assert!(nice(0.0) > 0.0);
    }

    #[test]
    fn bars_grow_from_the_line_both_ways() {
        let area = Rect::new(0, 0, 3, 2);
        for bg in [Color::Reset, Color::Black] {
            let draw = |up| {
                let mut b = Buffer::empty(area);
                b.set_style(area, Style::new().bg(bg));
                bars(&mut b, area, &[Some(11), Some(0), None], up, |_| Color::Blue, Color::Gray);
                b
            };
            let up = draw(true);
            assert_eq!([(0, 1), (0, 0), (1, 1), (2, 1)].map(|p| up[p].symbol().to_string()), ["█", "▃", "▁", " "]);
            let mut down = draw(false);
            assert_eq!([(0, 0), (0, 1), (1, 0)].map(|p| down[p].symbol().to_string()), ["█", "▅", " "], "three eighths from the top are five from the bottom, changed over");
            let c = &mut down[(0, 1)];
            assert!(if bg == Color::Reset { c.modifier.contains(Modifier::REVERSED) && c.fg == Color::Blue } else { (c.fg, c.bg) == (bg, Color::Blue) });
            upright(c, bg);
            assert_eq!((c.symbol(), c.fg, c.bg, c.modifier.is_empty()), ("▃", Color::Blue, bg, true));
        }
    }

    fn traffic(w: u16, h: u16, down: u64, up: u64, cursor: Option<Position>) -> Buffer {
        let points: Vec<_> = (1..=60).map(|t| Point { t: f64::from(t), dt: 1.0, down: Some(down), up: Some(up) }).collect();
        let mut buf = Buffer::empty(Rect::new(0, 0, w + 2, h + 2));
        Traffic { points: &points, now: 60.0, window: 60.0, ticks: &[(0.0, "now".into())], cursor, when: &|a, _| format!("{a:.0} s ago"), theme: &THEMES[ROUTER] }
            .render(Rect::new(1, 1, w, h), &mut buf);
        buf
    }

    /// (rows with download colours, rows with upload colours) in the graph's last column
    fn split(b: &Buffer, w: u16, h: u16) -> (usize, usize) {
        let rows = |blue: bool| {
            (1..=h).filter(|y| matches!((b[(w, *y)].fg, b[(w, *y)].symbol().chars().next()), (Color::Rgb(r, _, bl), Some('▁'..='█')) if (bl > r) == blue && b[(w, *y)].fg != THEMES[ROUTER].off)).count()
        };
        (rows(true), rows(false))
    }

    #[test]
    fn download_and_upload_share_one_scale() {
        let (d, u) = split(&traffic(80, 21, 60_000_000, 20_000_000, None), 80, 21);
        assert!(d > 0 && u > 0, "{d} {u}");
        assert!((2.4..=3.6).contains(&(d as f64 / u as f64)), "three times as much is about three times as high: {d} {u}");
        let (d, u) = split(&traffic(80, 21, 1_000_000, 90_000_000, None), 80, 21);
        assert!(d == 1 && u > 12, "a big upload gets the room: {d} {u}");
    }

    #[test]
    fn a_graph_stays_in_its_area_at_any_size() {
        for (w, h) in [(0, 0), (5, 3), (14, 3), (20, 4), (59, 5), (60, 6), (200, 50)] {
            for (d, u) in [(0, 0), (1, 1), (3_000_000_000, 7), (7, 3_000_000_000)] {
                for cursor in [None, Some(Position::new(w, h / 2 + 1)), Some(Position::new(w / 2 + 8, 1))] {
                    let b = traffic(w, h, d, u, cursor);
                    let edge = b.area.positions().filter(|p| p.x == 0 || p.y == 0 || p.x == w + 1 || p.y == h + 1);
                    for p in edge {
                        assert_eq!(b[p].symbol(), " ", "{w}x{h} at {p}, down {d} up {u}, mouse {cursor:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_mouse_shows_the_numbers() {
        let b = traffic(80, 20, 12_340_000, 1_000_000, Some(Position::new(60, 8)));
        let text: String = b.content().iter().map(|c| c.symbol()).collect();
        assert!(text.contains("12.3 Mbit/s") && text.contains("1.00 Mbit/s") && text.contains("s ago"), "{text}");
    }

    #[test]
    fn activity_is_as_wide_as_asked() {
        let p: Vec<_> = (1..=24).map(|t| Point { t: f64::from(t), dt: 1.0, down: Some(50_000_000), up: Some(0) }).collect();
        let s = activity(&p, 24.0, 24.0, 12, &THEMES[ROUTER]);
        assert_eq!(s.len(), 12);
        assert_eq!(s[11].content, "▆");
        assert_eq!(activity(&[], 24.0, 24.0, 12, &THEMES[ROUTER])[0].content, "▁");
    }
}
