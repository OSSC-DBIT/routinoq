//! The strip in characters, for terminals that show no pictures: each cell gets the two colours that fit its dots
//! best, and the block character with their shape.

use super::octants::OCTANTS;
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;

/// How the strip gets to the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pixels {
    /// Real pixels (`kitty`).
    Picture,
    /// Two by four dots in a cell: square ones. New in Unicode 16; few fonts have them, some terminals draw them.
    Octants,
    /// Two by two: every terminal has these.
    Quadrants,
    /// No block characters at all.
    Letters,
}

/// The colours a terminal can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Depth {
    True,
    C256,
    C16,
}

type Rgb = [u8; 3];

/// Mean of every part of a grid of `w` by `h` laid over the picture.
fn shrink(px: &[Rgb], wide: usize, w: usize, h: usize) -> Vec<Rgb> {
    let high = px.len() / wide;
    if (w, h) == (wide, high) {
        return px.to_vec();
    }
    // for each part: from which pixel, and how much of each following one
    let parts = |n: usize, of: usize| -> Vec<(usize, Vec<f32>)> {
        let step = of as f32 / n as f32;
        (0..n)
            .map(|i| {
                let (a, b) = (i as f32 * step, ((i + 1) as f32 * step).min(of as f32));
                let first = (a as usize).min(of - 1);
                (first, (first..of).take_while(|p| (*p as f32) < b - 1e-3).map(|p| (b.min(p as f32 + 1.0) - a.max(p as f32)).max(0.0)).collect())
            })
            .collect()
    };
    let (xs, ys) = (parts(w, wide), parts(h, high));
    let mut out = Vec::with_capacity(w * h);
    for (y0, wy) in &ys {
        for (x0, wx) in &xs {
            let (mut sum, mut all) = ([0f32; 3], 0f32);
            for (j, fy) in wy.iter().enumerate() {
                let row = &px[(y0 + j) * wide..][..wide];
                for (i, fx) in wx.iter().enumerate() {
                    let f = fx * fy;
                    all += f;
                    (0..3).for_each(|c| sum[c] += f * f32::from(row[x0 + i][c]));
                }
            }
            out.push(sum.map(|v| (v / all.max(1e-6)).round() as u8));
        }
    }
    out
}

fn mean(of: &[Rgb], mask: u8, set: bool) -> Rgb {
    let (mut sum, mut n) = ([0u32; 3], 0);
    for (i, p) in of.iter().enumerate() {
        if (mask >> i & 1 == 1) == set {
            n += 1;
            (0..3).for_each(|c| sum[c] += u32::from(p[c]));
        }
    }
    sum.map(|v| ((v + n / 2) / n.max(1)) as u8)
}

/// The dots of one cell in two colours: which dots are in front, their colour, and that of the others.
fn split(dots: &[Rgb]) -> (u8, Rgb, Rgb) {
    let far = |a: Rgb, b: Rgb| -> u32 { (0..3).map(|c| u32::from(a[c].abs_diff(b[c])).pow(2) * [2, 4, 1][c]).sum() };
    // the two that differ most, then every dot goes to the nearer one
    let (mut a, mut b, mut most) = (dots[0], dots[0], 0);
    for (i, p) in dots.iter().enumerate() {
        for q in &dots[i + 1..] {
            if far(*p, *q) > most {
                (a, b, most) = (*p, *q, far(*p, *q));
            }
        }
    }
    if most == 0 {
        return (0, a, a);
    }
    let mut mask = 0;
    for _ in 0..2 {
        mask = dots.iter().enumerate().fold(0, |m, (i, p)| m | u8::from(far(*p, a) > far(*p, b)) << i);
        (a, b) = (mean(dots, mask, false), mean(dots, mask, true));
    }
    (mask, b, a)
}

pub fn colour(c: Rgb, depth: Depth) -> Color {
    let [r, g, b] = c;
    match depth {
        Depth::True => Color::Rgb(r, g, b),
        Depth::C256 => {
            // the six by six by six cube, or the greys if they are nearer
            let step = |v: u8| (0..6u8).min_by_key(|i| level(*i).abs_diff(v)).unwrap_or(0);
            let far = |x: Rgb| -> u32 { (0..3).map(|i| u32::from(x[i].abs_diff(c[i])).pow(2)).sum() };
            let (i, j, k) = (step(r), step(g), step(b));
            let grey = (((u16::from(r) + u16::from(g) + u16::from(b)) / 3).saturating_sub(3) / 10).min(23) as u8;
            let v = 8 + 10 * grey;
            Color::Indexed(if far([v; 3]) < far([level(i), level(j), level(k)]) { 232 + grey } else { 16 + 36 * i + 6 * j + k })
        }
        Depth::C16 => {
            let top = r.max(g).max(b);
            if top < 40 {
                return Color::Black;
            }
            let on = |v: u8| u8::from(u16::from(v) * 10 > u16::from(top) * 6);
            match (on(r) | on(g) << 1 | on(b) << 2, top > 150) {
                (1, false) => Color::Red,
                (2, false) => Color::Green,
                (3, false) => Color::Yellow,
                (4, false) => Color::Blue,
                (5, false) => Color::Magenta,
                (6, false) => Color::Cyan,
                (_, false) => Color::DarkGray,
                (1, true) => Color::LightRed,
                (2, true) => Color::LightGreen,
                (3, true) => Color::LightYellow,
                (4, true) => Color::LightBlue,
                (5, true) => Color::LightMagenta,
                (6, true) => Color::LightCyan,
                (_, true) if top > 215 => Color::White,
                (_, true) => Color::Gray,
            }
        }
    }
}

fn level(i: u8) -> u8 {
    if i == 0 { 0 } else { 55 + 40 * i }
}

/// Draws the picture (rows of `wide`) into `area`.
pub fn cells(buf: &mut Buffer, area: Rect, px: &[Rgb], wide: usize, how: Pixels, depth: Depth) {
    let (sx, sy) = match how {
        Pixels::Picture => return,
        Pixels::Octants => (2, 4),
        Pixels::Quadrants => (2, 2),
        Pixels::Letters => (1, 1),
    };
    if px.is_empty() || wide == 0 || px.len() % wide != 0 || area.is_empty() {
        return;
    }
    let (w, h) = (usize::from(area.width) * sx, usize::from(area.height) * sy);
    let grid = shrink(px, wide, w, h);
    let mut dots = [[0u8; 3]; 8];
    for row in 0..usize::from(area.height) {
        for col in 0..usize::from(area.width) {
            let dots = &mut dots[..sx * sy];
            for (i, d) in dots.iter_mut().enumerate() {
                *d = grid[(row * sy + i / sx) * w + col * sx + i % sx];
            }
            let cell = &mut buf[(area.x + col as u16, area.y + row as u16)];
            if how == Pixels::Letters {
                let c = dots[0];
                let light = (u32::from(c[0]) * 3 + u32::from(c[1]) * 6 + u32::from(c[2])) / 10;
                cell.set_char(b" .:-=+*#%@"[(light as usize * 10 / 256).min(9)] as char).set_fg(colour(c, depth)).set_bg(Color::Reset);
                continue;
            }
            let (mask, front, back) = split(dots);
            let mask = if how == Pixels::Quadrants { wide_mask(mask) } else { mask };
            cell.set_char(OCTANTS[usize::from(mask)]).set_fg(colour(front, depth)).set_bg(colour(back, depth));
        }
    }
}

/// Two by two dots as two by four: each twice as high.
fn wide_mask(m: u8) -> u8 {
    let (top, low) = (m & 3, m >> 2 & 3);
    top | top << 2 | low << 4 | low << 6
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::HEIGHT;

    /// The dots a character stands for.
    fn dots(c: char) -> usize {
        OCTANTS.iter().position(|o| *o == c).unwrap()
    }

    #[test]
    fn two_colours_come_out_exactly() {
        let (a, b) = ([10, 200, 30], [250, 5, 90]);
        for mask in 0..=255u8 {
            let (wide, w, h) = (32, 16, 16);
            let px: Vec<Rgb> = (0..wide * HEIGHT).map(|i| if mask >> ((i / wide % 4) * 2 + i % wide % 2) & 1 == 1 { a } else { b }).collect();
            let mut buf = Buffer::empty(Rect::new(0, 0, w, h));
            cells(&mut buf, Rect::new(0, 0, w, h), &px, wide, Pixels::Octants, Depth::True);
            let c = &buf[(3, 5)];
            let shape = dots(c.symbol().chars().next().unwrap()) as u8;
            let rgb = |c: Color| if let Color::Rgb(r, g, b) = c { [r, g, b] } else { panic!() };
            for i in 0..8 {
                let shown = if shape >> i & 1 == 1 { rgb(c.fg) } else { rgb(c.bg) };
                assert_eq!(shown, if mask >> i & 1 == 1 { a } else { b }, "mask {mask:08b}, dot {i}");
            }
        }
    }

    #[test]
    fn every_shape_is_there_once() {
        let mut all = OCTANTS.to_vec();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 256);
        assert_eq!((OCTANTS[0], OCTANTS[255], OCTANTS[0x0f], OCTANTS[0x55]), (' ', '█', '▀', '▌'));
        // quadrants use nothing newer than Unicode 3.2
        for m in 0..16 {
            assert!((OCTANTS[usize::from(wide_mask(m))] as u32) < 0x25a0, "{m}");
        }
    }

    #[test]
    fn shrinking_keeps_the_mean_and_flat_areas_flat() {
        let flat = vec![[37, 90, 201]; 340 * HEIGHT];
        assert!(shrink(&flat, 340, 300, 56).iter().all(|p| *p == [37, 90, 201]));
        let half: Vec<Rgb> = (0..340 * HEIGHT).map(|i| if i % 340 < 170 { [0; 3] } else { [200; 3] }).collect();
        let s = shrink(&half, 340, 101, 20);
        let mean = s.iter().map(|p| f64::from(p[0])).sum::<f64>() / s.len() as f64;
        assert!((mean - 100.0).abs() < 1.0, "{mean}");
    }

    #[test]
    fn fewer_colours() {
        assert_eq!(colour([255, 0, 0], Depth::C256), Color::Indexed(196));
        assert_eq!(colour([11, 13, 19], Depth::C256), Color::Indexed(233));
        assert_eq!(colour([255, 157, 46], Depth::C16), Color::LightYellow);
        assert_eq!(colour([244, 246, 250], Depth::C16), Color::White);
        assert_eq!(colour([11, 13, 19], Depth::C16), Color::Black);
    }
}
