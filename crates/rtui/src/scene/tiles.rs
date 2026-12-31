//! The strip as a picture in the terminal, in tiles: only those that changed are sent. Most of the scene stands still
//! most of the time, and a tile that stands still costs nothing, neither here nor on the way nor in the terminal.

use super::WIDTH;
use super::kitty::{self, Place};
use super::smooth::{Cut, Dots, Rgb};

/// The biggest tile, in cells. Wide and low: things move along the street.
const TILE: (u16, u16) = (50, 2);
/// How many pixels a dot of the scene gets in each direction with `Shapes::Smooth`, if the screen has that many.
const FINE: f64 = 4.0;

/// How the outlines are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shapes {
    /// Smooth, with every pixel the screen has.
    Finest,
    /// Smooth, with fewer pixels: the terminal makes them bigger.
    Smooth,
    /// The bare dots.
    Dots,
}

/// How it is to be shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct How {
    pub at: Place,
    /// A cell in real pixels.
    pub cell: (u16, u16),
    pub shapes: Shapes,
}

#[derive(Default)]
pub struct Tiles {
    /// What the terminal shows now.
    how: Option<How>,
    /// Dots in a row, and rows.
    size: (usize, usize),
    tiles: Vec<Tile>,
    cuts: Vec<Cut>,
    /// How many tiles the terminal has.
    sent: u32,
}

/// What a tile in the terminal was painted from.
#[derive(Default, Clone)]
struct Tile {
    dots: Vec<Rgb>,
    /// Its cuts and their colours, as a sum that tells one set of them from another.
    mark: u64,
}

/// Where the tiles lie, in cells and in the picture's pixels.
struct Grid {
    how: How,
    /// The picture's pixels for one cell.
    unit: (usize, usize),
    /// Pixels for one dot.
    scale: (f32, f32),
    cols: u16,
    rows: u16,
    /// The dots there are.
    size: (usize, usize),
}

impl Grid {
    fn new(how: How, (wide, high): (usize, usize)) -> Grid {
        let at = how.at;
        let all = f64::from(how.cell.1).max(1.0);
        let want = if how.shapes == Shapes::Finest { all } else { (FINE * high as f64 / f64::from(at.rows)).ceil().min(all) };
        let unit = ((want * f64::from(how.cell.0) / f64::from(how.cell.1)).ceil() as usize, want as usize);
        let scale = ((usize::from(at.cols) * unit.0) as f32 / wide as f32, (usize::from(at.rows) * unit.1) as f32 / high as f32);
        Grid { how, unit, scale, cols: at.cols.div_ceil(TILE.0), rows: at.rows.div_ceil(TILE.1), size: (wide, high) }
    }

    /// The cells of a tile: from and to, in both directions.
    fn cells(&self, i: usize) -> (u16, u16, u16, u16) {
        let (c, r) = ((i % usize::from(self.cols)) as u16 * TILE.0, (i / usize::from(self.cols)) as u16 * TILE.1);
        (c, (c + TILE.0).min(self.how.at.cols), r, (r + TILE.1).min(self.how.at.rows))
    }

    /// Its pixels.
    fn pixels(&self, i: usize) -> (usize, usize, usize, usize) {
        let (c0, c1, r0, r1) = self.cells(i);
        (usize::from(c0) * self.unit.0, usize::from(c1) * self.unit.0, usize::from(r0) * self.unit.1, usize::from(r1) * self.unit.1)
    }

    /// The dots it shows, each at least in part.
    fn dots(&self, i: usize) -> (usize, usize, usize, usize) {
        let (x0, x1, y0, y1) = self.pixels(i);
        let first = |p: usize, s: f32| (p as f32 / s) as usize;
        let end = |p: usize, s: f32, most: usize| ((p as f32 / s).ceil() as usize).min(most);
        (first(x0, self.scale.0), end(x1, self.scale.0, self.size.0), first(y0, self.scale.1), end(y1, self.scale.1, self.size.1))
    }

    /// The corners of a cut's box, in pixels.
    fn span(&self, c: &Cut) -> (f32, f32, f32, f32) {
        let (x, y) = ((c.x + i32::from(c.sx > 0)) as f32, (c.y + i32::from(c.sy > 0)) as f32);
        let (x2, y2) = (x - c.sx as f32 * c.along, y - c.sy as f32 * c.up);
        (x.min(x2) * self.scale.0, x.max(x2) * self.scale.0, y.min(y2) * self.scale.1, y.max(y2) * self.scale.1)
    }
}

impl Tiles {
    /// The terminal was cleared: it has nothing any more.
    pub fn forget(&mut self) {
        self.how = None;
    }

    pub fn shown(&self) -> Option<Place> {
        self.how.map(|h| h.at)
    }

    /// The bytes that take everything away.
    pub fn remove(&mut self) -> Vec<u8> {
        self.how = None;
        kitty::remove(0..std::mem::take(&mut self.sent)).into()
    }

    /// The bytes that make the terminal show `px` (rows of `wide`) after what it showed before.
    pub fn show(&mut self, px: &[Rgb], wide: usize, how: How) -> Vec<u8> {
        let high = px.len() / wide.max(1);
        if high == 0 || how.at.cols == 0 || how.at.rows == 0 {
            return self.remove();
        }
        let grid = Grid::new(how, (wide, high));
        let n = usize::from(grid.cols) * usize::from(grid.rows);
        let all = self.how != Some(how) || self.size != grid.size || self.tiles.len() != n;
        if all {
            self.tiles = vec![Tile::default(); n];
        }
        let dots = Dots { px, wide, high };
        if how.shapes != Shapes::Dots {
            dots.cuts(&mut self.cuts);
        } else {
            self.cuts.clear();
        }
        let mut marks = vec![0u64; n];
        let (tw, th) = (f32::from(TILE.0) * grid.unit.0 as f32, f32::from(TILE.1) * grid.unit.1 as f32);
        let mut touching: Vec<(u32, u32)> = Vec::with_capacity(self.cuts.len() + 64);
        for (k, c) in self.cuts.iter().enumerate() {
            let (x0, x1, y0, y1) = grid.span(c);
            // the colours may come from dots that are not in the tile
            let colours = (0..c.up.ceil() as i32).map(|i| dots.at(c.x + c.sx, c.y - i * c.sy)).chain((1..=c.along.ceil() as i32).map(|k| dots.at(c.x - k * c.sx, c.y + c.sy)));
            let mark = [c.x as u32, c.y as u32, (c.sx + 2 * c.sy) as u32, c.along.to_bits(), c.up.to_bits()].into_iter().chain(colours).fold(0xcbf2_9ce4_8422_2325u64, |h, v| (h ^ u64::from(v)).wrapping_mul(0x0000_0100_0000_01b3));
            for r in (y0 / th) as usize..=((y1 / th) as usize).min(usize::from(grid.rows) - 1) {
                for t in (x0 / tw) as usize..=((x1 / tw) as usize).min(usize::from(grid.cols) - 1) {
                    let i = r * usize::from(grid.cols) + t;
                    marks[i] = marks[i].wrapping_add(mark ^ mark >> 29);
                    touching.push((i as u32, k as u32));
                }
            }
        }
        touching.sort_unstable();
        let mut out = Vec::new();
        if all && self.sent > n as u32 {
            out.extend(kitty::remove(n as u32..self.sent).as_bytes());
        }
        for (i, tile) in self.tiles.iter_mut().enumerate() {
            let own = grid.dots(i);
            let rows = || (own.2..own.3).map(|y| &px[y * wide + own.0..y * wide + own.1]);
            if !all && marks[i] == tile.mark && tile.same(rows()) {
                continue;
            }
            tile.mark = marks[i];
            tile.dots.clear();
            rows().for_each(|r| tile.dots.extend_from_slice(r));
            let from = touching.partition_point(|t| t.0 < i as u32);
            let cuts = touching[from..].iter().take_while(|t| t.0 == i as u32).map(|t| &self.cuts[t.1 as usize]);
            let (x0, x1, y0, y1) = grid.pixels(i);
            let (colours, at) = paint(&dots, &grid, (x0, x1, y0, y1), cuts);
            let (c0, c1, r0, r1) = grid.cells(i);
            let place = Place { x: how.at.x + c0, y: how.at.y + r0, cols: c1 - c0, rows: r1 - r0 };
            kitty::show(&mut out, i as u32, &colours, &at, x1 - x0, place);
        }
        self.sent = if all { n as u32 } else { self.sent };
        (self.how, self.size) = (Some(how), grid.size);
        out
    }
}

impl Tile {
    /// Whether its dots are those it was painted from.
    fn same<'a>(&self, rows: impl Iterator<Item = &'a [Rgb]>) -> bool {
        let mut from = 0;
        rows.into_iter().all(|new| {
            from += new.len();
            self.dots.get(from - new.len()..from) == Some(new)
        })
    }
}

/// The colours of a tile, each with its number.
#[derive(Default)]
struct Palette {
    colours: Vec<Rgb>,
    last: Option<(Rgb, u8)>,
}

impl Palette {
    /// After 256 the nearest one has to do: a tile hardly ever has a tenth of that.
    fn of(&mut self, c: Rgb) -> u8 {
        if let Some((l, i)) = self.last.filter(|l| l.0 == c) {
            debug_assert_eq!(l, c);
            return i;
        }
        let i = match self.colours.iter().position(|k| *k == c) {
            Some(i) => i,
            None if self.colours.len() < 256 => {
                self.colours.push(c);
                self.colours.len() - 1
            }
            None => {
                let far = |k: Rgb| -> u32 { [16, 8, 0].iter().map(|s| (k >> s & 255).abs_diff(c >> s & 255)).sum() };
                (0..256).min_by_key(|i| far(self.colours[*i])).unwrap_or(0)
            }
        } as u8;
        self.last = Some((c, i));
        i
    }
}

/// One tile: its colours, and which of them each pixel has.
fn paint<'a>(dots: &Dots, grid: &Grid, (x0, x1, y0, y1): (usize, usize, usize, usize), cuts: impl Iterator<Item = &'a Cut>) -> (Vec<Rgb>, Vec<u8>) {
    let (w, h) = (x1 - x0, y1 - y0);
    let (sx, sy) = grid.scale;
    let mut pal = Palette::default();
    let mut at = Vec::with_capacity(w * h);
    let dot = |p: usize, s: f32| ((p as f32 + 0.5) / s) as i32;
    // the columns of pixels: which dot each of them is in, and what that one is in the row at hand
    let first = dot(x0, sx);
    let columns: Vec<u16> = (x0..x1).map(|x| (dot(x, sx) - first) as u16).collect();
    let mut line = [0u8; *WIDTH.end() + 1];
    let mut row = None;
    for y in y0..y1 {
        let d = dot(y, sy);
        if row == Some(d) {
            at.extend_from_within(at.len() - w..);
            continue;
        }
        row = Some(d);
        for (k, to) in line[..=usize::from(columns[w - 1])].iter_mut().enumerate() {
            *to = pal.of(dots.at(first + k as i32, d));
        }
        at.extend(columns.iter().map(|k| line[usize::from(*k)]));
    }
    // the first pixel of a dot, by the same rule as above also where a pixel's middle lies just between two dots
    let start = |d: i32, s: f32| {
        let mut p = (d as f32 * s - 0.5).ceil().max(0.0) as usize;
        while p > 0 && dot(p - 1, s) >= d {
            p -= 1;
        }
        while dot(p, s) < d {
            p += 1;
        }
        p
    };
    let near = |p: f32| (p - 0.5).ceil().max(0.0) as usize;
    for c in cuts {
        let (cx, cy) = (c.x + i32::from(c.sx > 0), c.y + i32::from(c.sy > 0));
        let (vx, vy) = (cx as f32, cy as f32);
        let (_, _, top, low) = grid.span(c);
        let corner = start(cx, sx);
        let rows = if c.sy > 0 { near(top)..start(cy, sy) } else { start(cy, sy)..near(low) };
        for y in rows.start.max(y0)..rows.end.min(y1) {
            // how far this row is from the corner, and how far the cut reaches in it
            let up = ((y as f32 + 0.5) / sy - vy).abs();
            let long = c.along * (1.0 - up / c.up);
            if long <= 0.0 {
                continue;
            }
            let end = near((vx - c.sx as f32 * long) * sx);
            let (a, b) = if c.sx > 0 { (end, corner) } else { (corner, end) };
            let beside = dots.at(c.x + c.sx, dot(y, sy));
            let line = &mut at[(y - y0) * w..][..w];
            for x in a.max(x0)..b.min(x1) {
                // over the corner's own dot the colour beside it, further on the one below each
                let d = dot(x, sx);
                let colour = if d == c.x { beside } else { dots.at(d, c.y + c.sy) };
                line[x - x0] = pal.of(colour);
            }
        }
    }
    (pal.colours, at)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::sample::tests::view;
    use crate::scene::{HEIGHT, Strip};
    use crate::scene::acts::groups;
    use std::collections::{BTreeMap, HashSet};
    use std::io::Read;

    /// As much of a terminal as it takes: what the pictures that were sent look like, in pixels.
    #[derive(Default)]
    pub struct Screen {
        /// By number: the place, how wide, the colours.
        pub shown: BTreeMap<u32, (Place, usize, Vec<Rgb>)>,
    }

    impl Screen {
        pub fn take(&mut self, sent: &[u8]) {
            let s = std::str::from_utf8(sent).unwrap();
            let (mut at, mut data, mut head) = ((0, 0), String::new(), BTreeMap::new());
            for part in s.split_inclusive("\x1b\\") {
                let (cursor, rest) = part.split_once("\x1b_G").expect("nothing but pictures");
                if let Some(c) = cursor.strip_prefix("\x1b[") {
                    let (y, x) = c.strip_suffix('H').unwrap().split_once(';').unwrap();
                    at = (x.parse::<u16>().unwrap() - 1, y.parse::<u16>().unwrap() - 1);
                }
                let (keys, more) = rest.strip_suffix("\x1b\\").unwrap().split_once(';').unwrap_or((rest.strip_suffix("\x1b\\").unwrap(), ""));
                let keys: BTreeMap<&str, &str> = keys.split(',').map(|k| k.split_once('=').unwrap()).collect();
                if keys.get("a") == Some(&"d") {
                    assert_eq!(keys["d"], "I");
                    self.shown.remove(&keys["i"].parse().unwrap());
                    continue;
                }
                if keys.contains_key("a") {
                    (head, data) = (keys.clone(), String::new());
                }
                data += more;
                if keys["m"] == "0" {
                    let n = |k: &str| head[k].parse::<u16>().unwrap();
                    let (wide, px) = unpack(&unletter(&data));
                    self.shown.insert(head["i"].parse().unwrap(), (Place { x: at.0, y: at.1, cols: n("c"), rows: n("r") }, wide, px));
                }
            }
        }
    }

    fn unletter(s: &str) -> Vec<u8> {
        let six = |c: u8| match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            _ => 63,
        };
        s.as_bytes().chunks(4).flat_map(|c| {
            let v = c.iter().fold(0u32, |v, c| v << 6 | u32::from(if *c == b'=' { 0 } else { six(*c) }));
            [(v >> 16) as u8, (v >> 8) as u8, v as u8].into_iter().take(3 - c.iter().filter(|c| **c == b'=').count())
        }).collect()
    }

    fn unpack(png: &[u8]) -> (usize, Vec<Rgb>) {
        let (mut at, mut wide, mut pal, mut packed) = (8, 0, Vec::new(), Vec::new());
        while at < png.len() {
            let n = u32::from_be_bytes(png[at..at + 4].try_into().unwrap()) as usize;
            let data = &png[at + 8..at + 8 + n];
            match &png[at + 4..at + 8] {
                b"IHDR" => wide = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize,
                b"PLTE" => pal = data.chunks(3).map(|c| u32::from(c[0]) << 16 | u32::from(c[1]) << 8 | u32::from(c[2])).collect(),
                b"IDAT" => packed.extend(data),
                _ => {}
            }
            at += n + 12;
        }
        let mut raw = Vec::new();
        flate2::read::ZlibDecoder::new(packed.as_slice()).read_to_end(&mut raw).unwrap();
        (wide, raw.chunks(wide + 1).flat_map(|r| r[1..].iter().map(|i| pal[usize::from(*i)])).collect())
    }

    fn dots(s: &Strip) -> (usize, Vec<Rgb>) {
        let (wide, px) = s.picture();
        (wide, px.iter().map(|p| u32::from(p[0]) << 16 | u32::from(p[1]) << 8 | u32::from(p[2])).collect())
    }

    const CELLS: How = How { at: Place { x: 1, y: 2, cols: 74, rows: 7 }, cell: (17, 37), shapes: Shapes::Smooth };

    /// Whatever moves, the tiles that were sent one after another are the whole picture.
    #[test]
    fn what_changed_is_all_that_has_to_be_sent() {
        let groups = groups();
        let acts: Vec<_> = groups.iter().flat_map(|g| &g.acts).step_by(5).collect();
        let ways = [CELLS, How { shapes: Shapes::Dots, ..CELLS }, How { shapes: Shapes::Finest, ..CELLS }, How { at: Place { x: 0, y: 0, cols: 150, rows: 16 }, ..CELLS }, How { cell: (9, 9), ..CELLS }];
        std::thread::scope(|scope| {
            for (how, wide) in ways.into_iter().zip([311, 280, 340, 677]) {
                let acts = &acts;
                scope.spawn(move || {
                    let mut s = Strip::new(wide, 6);
                    s.feed(&view(0.0), true);
                    let (mut t, mut seen) = (Tiles::default(), Screen::default());
                    let (mut sent, mut whole) = (0, 0);
                    for act in acts {
                        s.cut();
                        s.play(act);
                        for f in 0..70 {
                            s.tick();
                            let (wide, px) = dots(&s);
                            let bytes = t.show(&px, wide, how);
                            sent += bytes.len();
                            seen.take(&bytes);
                            if f % 7 == 0 {
                                let mut fresh = Screen::default();
                                let all = Tiles::default().show(&px, wide, how);
                                whole += all.len() * 7;
                                fresh.take(&all);
                                assert!(seen.shown == fresh.shown, "{} frame {f} {how:?}", act.title);
                            }
                        }
                    }
                    assert!(sent * 10 < whole * 9, "{sent} of {whole} bytes for {how:?}");
                    seen.take(&t.remove());
                    assert!(seen.shown.is_empty());
                });
            }
        });
    }

    /// The tiles cover the place, without a gap and none over another.
    #[test]
    fn tiles_cover_the_place() {
        let px = vec![7; 300 * HEIGHT];
        for (cols, rows) in [(74, 7), (150, 16), (31, 1), (30, 2), (200, 41), (5, 9)] {
            let at = Place { x: 3, y: 4, cols, rows };
            let mut seen = Screen::default();
            seen.take(&Tiles::default().show(&px, 300, How { at, ..CELLS }));
            let mut hits = vec![0; usize::from(cols) * usize::from(rows)];
            for (p, ..) in seen.shown.values() {
                for y in p.y..p.y + p.rows {
                    for x in p.x..p.x + p.cols {
                        hits[usize::from(y - 4) * usize::from(cols) + usize::from(x - 3)] += 1;
                    }
                }
            }
            assert!(hits.iter().all(|h| *h == 1), "{cols}x{rows}");
        }
    }

    /// Smaller than before: what is left over of the old one goes away, and the same again costs nothing.
    #[test]
    fn a_smaller_place_leaves_nothing_behind() {
        let px = vec![7; 300 * HEIGHT];
        let (mut t, mut seen) = (Tiles::default(), Screen::default());
        let many = |at: Place| usize::from(at.cols.div_ceil(TILE.0)) * usize::from(at.rows.div_ceil(TILE.1));
        let big = Place { cols: 150, rows: 16, ..CELLS.at };
        assert!(many(big) > many(CELLS.at));
        seen.take(&t.show(&px, 300, How { at: big, ..CELLS }));
        assert_eq!(seen.shown.len(), many(big));
        seen.take(&t.show(&px, 300, CELLS));
        assert_eq!(seen.shown.len(), many(CELLS.at));
        assert!(t.show(&px, 300, CELLS).is_empty());
        t.forget();
        assert!(!t.show(&px, 300, CELLS).is_empty());
    }

    /// A round thing gets wider down to its middle and narrower after it, at every size: no row of pixels sticks out
    /// because it lies just between two dots.
    #[test]
    fn round_things_have_no_spikes() {
        let (wide, r) = (64i32, 11i32);
        let px: Vec<Rgb> = (0..HEIGHT as i32).flat_map(|y| (0..wide).map(move |x| if (2 * x - 63).pow(2) + (2 * y - 61).pow(2) <= 4 * r * r { 0xffffff } else { 0 })).collect();
        for shapes in [Shapes::Smooth, Shapes::Finest] {
            for rows in 5..=30 {
                for cell in [(17, 37), (10, 20), (8, 17), (9, 21)] {
                    let how = How { at: Place { cols: rows * 2, rows, ..CELLS.at }, cell, shapes };
                    let mut seen = Screen::default();
                    seen.take(&Tiles::default().show(&px, wide as usize, how));
                    let grid = Grid::new(how, (wide as usize, HEIGHT));
                    let (w, h) = (usize::from(how.at.cols) * grid.unit.0, usize::from(rows) * grid.unit.1);
                    let mut lit = vec![false; w * h];
                    for (i, t) in seen.shown.values().enumerate() {
                        let (x0, _, y0, _) = grid.pixels(i);
                        t.2.iter().enumerate().filter(|(_, c)| **c == 0xffffff).for_each(|(k, _)| lit[(k / t.1 + y0) * w + k % t.1 + x0] = true);
                    }
                    let widths = |across: usize, along: usize, at: &dyn Fn(usize, usize) -> usize| -> Vec<usize> { (0..across).map(|a| (0..along).filter(|b| lit[at(a, *b)]).count()).collect() };
                    for n in [widths(h, w, &|y, x| y * w + x), widths(w, h, &|x, y| y * w + x)] {
                        let top = n.iter().position(|v| v == n.iter().max().unwrap()).unwrap();
                        assert!(n[..top].is_sorted() && n[top..].iter().rev().is_sorted(), "{how:?}: {n:?}");
                    }
                }
            }
        }
    }

    /// Without smoothing every pixel is the dot it lies in; with it there is no new colour, and hardly a dot is gone.
    #[test]
    fn smooth_shapes_lose_nothing() {
        let groups = groups();
        let (mut all, mut gone, mut turned) = (0, 0, 0);
        for act in groups.iter().flat_map(|g| &g.acts).step_by(3) {
            let mut s = Strip::new(311, 6);
            s.feed(&view(0.0), true);
            s.cut();
            s.play(act);
            (0..60).for_each(|_| s.tick());
            let (wide, px) = dots(&s);
            let look = |shapes| {
                let mut one = Screen::default();
                one.take(&Tiles::default().show(&px, wide, How { shapes, ..CELLS }));
                one.shown
            };
            let (bare, fine) = (look(Shapes::Dots), look(Shapes::Smooth));
            let grid = Grid::new(CELLS, (wide, HEIGHT));
            for (i, (a, b)) in bare.values().zip(fine.values()).enumerate() {
                let (x0, _, y0, _) = grid.pixels(i);
                let own: HashSet<Rgb> = px.iter().copied().collect();
                assert!(b.2.iter().all(|c| own.contains(c)), "{}: a colour that is not the scene's", act.title);
                let mut seen: HashSet<(usize, usize)> = HashSet::new();
                for (k, (p, q)) in a.2.iter().zip(&b.2).enumerate() {
                    let dot = (((k % a.1 + x0) as f32 + 0.5) / grid.scale.0, ((k / a.1 + y0) as f32 + 0.5) / grid.scale.1);
                    let at = (dot.0 as usize, dot.1 as usize);
                    assert_eq!(*p, px[at.1 * wide + at.0], "{}", act.title);
                    turned += usize::from(p != q);
                    // the pixel nearest to its middle
                    if (dot.0.fract() - 0.5).abs() < 0.5 / grid.scale.0 && (dot.1.fract() - 0.5).abs() < 0.5 / grid.scale.1 && seen.insert(at) {
                        all += 1;
                        gone += usize::from(p != q);
                    }
                }
            }
        }
        assert!(gone * 400 < all && all > 100_000, "{gone} of {all} dots lost their middle");
        assert!(turned > 10_000, "nothing was smoothed: {turned}");
    }

    /// Something that stands still costs nothing, and Tux alone not much: the line to the router may be a slow one.
    #[test]
    fn a_frame_is_small() {
        for (shapes, most) in [(Shapes::Smooth, 7_000), (Shapes::Finest, 10_000)] {
            let mut s = Strip::new(311, 6);
            s.feed(&view(0.0), true);
            let (mut t, mut sizes) = (Tiles::default(), Vec::new());
            for _ in 0..12 * 60 {
                s.tick();
                let (wide, px) = dots(&s);
                sizes.push(t.show(&px, wide, How { shapes, ..CELLS }).len());
            }
            let mean = sizes[1..].iter().sum::<usize>() / (sizes.len() - 1);
            assert!(sizes[0] < 20_000 && mean < most, "{shapes:?}: first {} then {mean} bytes a frame", sizes[0]);
        }
    }
}
