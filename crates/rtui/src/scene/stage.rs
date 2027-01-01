//! Runs the strip for the screen: its clock, its size, its numbers, and what has to go to the terminal.
//!
//! The strip is decoration. A mistake in it switches it off, and says so; the numbers never depend on it.

use super::acts::{Act, Group, groups};
use super::camera::Camera;
use super::kitty::Place;
use super::paint::{self, Depth, Pixels};
use super::tiles::{How, Shapes, Tiles};
use super::weight::Effects;
use super::{FRAME, HEIGHT, Strip, Thing, WIDTH};
use crate::fmt;
use crate::sample::{NetState, View};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Color;
use std::borrow::Cow;
use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::{Duration, Instant};

thread_local! {
    static CAREFUL: Cell<bool> = const { Cell::new(false) };
}

/// A panic right now is one of the strip: it is caught, so nobody has to be told and the terminal stays as it is.
pub fn careful() -> bool {
    CAREFUL.with(Cell::get)
}

/// The least and the most rows of text the strip takes on the pages with the numbers.
const ROWS: std::ops::RangeInclusive<u16> = 6..=16;

/// The narrowest piece of the street he can be seen in on his own page, in dots.
const NEAR: f64 = 120.0;
/// Sending a picture takes this long at most, or there are fewer of them: the line is a slow one.
const SLOW: Duration = Duration::from_millis(40);
/// The fewest pictures on a slow line: one in so many frames.
const FEWEST: u32 = 12;

/// The strip's own background, as the web page has it.
const SKY: [u8; 3] = [super::art::BG[0], super::art::BG[1], super::art::BG[2]];

/// How the strip is brought to this terminal, and how big one of its cells is, in pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Look {
    pub how: Pixels,
    pub depth: Depth,
    pub cell: (u16, u16),
    /// A picture's outlines.
    pub shapes: Shapes,
}

/// How much of the window the strip gets. A picture always shows the whole street, and it stands still.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Size {
    Small,
    Medium,
    Large,
}

impl Size {
    /// One row in so many of the window's, and the most.
    fn share(self) -> (u16, u16) {
        match self {
            Size::Small => (6, 7),
            Size::Medium => (4, 10),
            Size::Large => (3, *ROWS.end()),
        }
    }
}

/// What he says, and where: over which part of the strip, and how far above its lower edge (0 to 1).
#[derive(Debug, Clone, PartialEq)]
struct Words {
    words: String,
    x: f64,
    up: f64,
}

pub struct Stage {
    pub look: Look,
    /// The best way to show it here, whatever is chosen.
    pub best: Pixels,
    /// The router itself draws, and has better things to do.
    pub on_router: bool,
    pub size: Size,
    pub speech: bool,
    /// One picture in so many frames; he is no slower for it.
    pub every: u32,
    /// The same while another window has the keys; 0: none at all.
    pub behind: u32,
    /// Another window has the keys.
    pub away: bool,
    /// The same for a slow line.
    slow: u32,
    /// Pictures since the line was found slow, or fast again.
    calm: u32,
    /// Wanted above the numbers.
    pub on: bool,
    /// Not wanted anywhere.
    pub off: bool,
    pub acts: Vec<Group>,
    /// Something went wrong in it.
    broken: bool,
    strip: Strip,
    /// Where it was drawn last.
    at: Option<Rect>,
    due: Option<Instant>,
    camera: Camera,
    /// What it sees, in rows of `wide`.
    px: Vec<[u8; 3]>,
    /// The background of the page around it, when that is a dark one: no edge between the two.
    sky: [u8; 3],
    wide: usize,
    says: Option<Words>,
    /// What the terminal shows as a picture at the moment.
    tiles: Tiles,
    /// The picture is not the one that was sent last.
    fresh: bool,
    /// What Tux says is not what the cells show.
    words: bool,
    /// The act that was chosen by hand: its place in the list (two of them may have the same name), and its name.
    playing: Option<(usize, &'static str)>,
}

impl Stage {
    pub fn new(look: Look, on: bool, seed: u64) -> Stage {
        Stage {
            look,
            best: look.how,
            on_router: false,
            size: Size::Small,
            speech: true,
            every: 1,
            behind: 1,
            away: false,
            slow: 1,
            calm: 0,
            camera: Camera::new(1.0, 1.0, 1.0),
            on,
            off: !on,
            acts: groups(),
            broken: false,
            strip: Strip::new(*WIDTH.start(), seed),
            at: None,
            due: None,
            px: Vec::new(),
            sky: SKY,
            wide: 0,
            says: None,
            tiles: Tiles::default(),
            fresh: false,
            words: false,
            playing: None,
        }
    }

    /// Runs `f` on the strip; if it breaks, there is no strip any more.
    fn with(&mut self, f: impl FnOnce(&mut Strip)) {
        if self.broken {
            return;
        }
        CAREFUL.with(|c| c.set(true));
        let fine = catch_unwind(AssertUnwindSafe(|| f(&mut self.strip))).is_ok();
        CAREFUL.with(|c| c.set(false));
        if !fine {
            (self.broken, self.at, self.says, self.playing) = (true, None, None, None);
        }
    }

    pub fn broken(&self) -> bool {
        self.broken
    }

    // -------------------------------------------------------------- the numbers

    /// The numbers, once a second; `hour` of the day where the router is.
    pub fn feed(&mut self, v: &View, hour: i32) {
        let shown = self.at.is_some();
        // nothing answers, not one service: the router is off, or this is not one
        let lost = v.net.state == NetState::Unknown && v.wifi.is_none() && v.devices.is_none() && v.dns.is_none();
        // the busiest minute's download, as on the page; the newest one is not over yet
        let best = v.minutes.iter().rev().skip(1).filter(|p| p.dt >= 50.0).map(|p| p.down.unwrap_or(0)).max().unwrap_or(0);
        self.with(|s| {
            s.hour(hour);
            s.lost(lost);
            if !lost {
                s.feed(v, shown);
                s.score(best as f64, &fmt::rate(Some(best)));
            }
        });
    }

    // -------------------------------------------------------------- where and how big

    /// Rows for the strip in a window of this size, over the numbers; 0: no room for it.
    pub fn rows(&self, cols: u16, high: u16) -> u16 {
        if self.on { self.room(cols, high) } else { 0 }
    }

    fn room(&self, cols: u16, high: u16) -> u16 {
        let whole = self.whole(cols).floor() as u16;
        // characters need more rows than pixels before one can see what it is, and are sharp at one size only
        let (want, least) = if self.look.how == Pixels::Picture {
            let (part, most) = self.size.share();
            // the street has an end: a very wide window needs more rows, or he gets fat
            let wide = (self.whole(cols) * *WIDTH.start() as f64 / *WIDTH.end() as f64).ceil() as u16;
            ((high / part).clamp(*ROWS.start(), most).max(wide), *ROWS.start())
        } else {
            ((high * 2 / 5).min(*ROWS.end()), 8)
        };
        // the name, the tabs and the keys take a row each, and the numbers need 14
        let most = whole.min(want).min(high.saturating_sub(17));
        if self.broken || most < least { 0 } else { most }
    }

    /// The same for his own page, where `room` is left for him. A picture is as big as on the other pages, so nothing
    /// jumps when the page is turned.
    pub fn big(&self, cols: u16, high: u16, room: u16) -> u16 {
        let most = if self.look.how == Pixels::Picture {
            self.room(cols, high)
        } else {
            let near = if self.size == Size::Large { *WIDTH.start() as f64 / NEAR } else { 1.0 };
            (self.whole(cols).floor() * near) as u16
        };
        let most = most.min(room);
        // a dot for each pixel is sharper than a bit bigger
        let most = if self.look.how == Pixels::Octants && (16..32).contains(&most) { 16 } else { most };
        if self.broken || self.off || most < *ROWS.start() { 0 } else { most }
    }


    /// The most rows at this width that still have the whole street in them.
    fn whole(&self, cols: u16) -> f64 {
        let (w, h) = self.look.cell;
        HEIGHT as f64 * f64::from(cols) * f64::from(w) / (*WIDTH.start() as f64 * f64::from(h))
    }

    /// How much closer than the whole street. Only block characters that shall be large: sharp are two by two dots in a
    /// cell at half the height, two by four at the whole.
    fn close(&self) -> f64 {
        match self.look.how {
            Pixels::Quadrants | Pixels::Octants if self.size == Size::Large => 2.0,
            _ => 1.0,
        }
    }

    /// The screen was drawn, with the strip there (or without it).
    pub fn put(&mut self, at: Option<Rect>) {
        if at == self.at {
            return;
        }
        self.at = at.filter(|_| !self.broken);
        self.due = None;
        self.point();
    }

    /// Sets the camera up for the place it has now.
    fn point(&mut self) {
        if let Some(r) = self.at {
            let (w, h) = self.look.cell;
            self.camera = Camera::new(f64::from(r.width) * f64::from(w), f64::from(r.height) * f64::from(h), self.close());
            let street = self.camera.street;
            self.with(|s| s.resize(street));
            self.fresh = true;
        }
    }

    /// Something about how it looks was changed.
    pub fn changed(&mut self) {
        self.due = None;
        self.point();
    }

    /// The keys went to another window, or came back.
    pub fn away_or_back(&mut self) {
        self.due = None;
    }

    /// The Berserker always (`true`), never, or while Berserk mode is on.
    pub fn dress(&mut self, dark: Option<bool>) {
        self.with(|s| s.dress(dark));
    }

    /// What a blow does to the picture.
    pub fn effects(&mut self, how: Effects) {
        self.with(|s| s.effects(how));
    }

    /// The terminal was cleared: whatever it showed is gone.
    pub fn forget(&mut self) {
        self.tiles.forget();
        self.fresh = true;
    }

    // -------------------------------------------------------------- the clock

    /// One picture in so many frames; 0: none.
    fn pace(&self) -> u32 {
        if self.away && self.behind == 0 { 0 } else { (self.every * if self.away { self.behind } else { 1 }).max(self.slow) }
    }

    /// How long until the next picture; `None`: nobody sees it.
    pub fn wait(&self) -> Option<Duration> {
        self.at.filter(|_| self.pace() > 0)?;
        Some(self.due.map_or(Duration::ZERO, |d| d.saturating_duration_since(Instant::now())))
    }

    /// The next picture, if it is time. `true`: there is something new to see.
    pub fn tick(&mut self) -> bool {
        if self.wait() != Some(Duration::ZERO) {
            return false;
        }
        let (now, pace) = (Instant::now(), self.pace());
        // frames that were missed are not caught up
        self.due = Some(self.due.map_or(now, |d| d.max(now - FRAME)) + FRAME * pace);
        self.with(|s| (1..pace).for_each(|_| s.skip()));
        self.step()
    }

    /// How long it took to send the last picture. The program waits for the line, so on a slow one the keys would too.
    pub fn took(&mut self, t: Duration) {
        self.calm = if t > SLOW { 0 } else { self.calm + 1 };
        if t > SLOW {
            self.slow = (self.slow * 2).min(FEWEST);
        } else if self.slow > 1 && self.calm >= 20 {
            (self.slow, self.calm) = (self.slow / 2, 0);
        }
    }

    fn step(&mut self) -> bool {
        self.with(Strip::tick);
        if self.broken {
            return true;
        }
        if !self.strip.showing() {
            self.playing = None;
        }
        let (x, top) = self.strip.focus();
        self.camera.follow(x, top);
        let (street, px) = self.strip.picture();
        let ((x0, y0), wide, high) = (self.camera.at(), self.camera.wide, self.camera.high);
        let rows = || (y0..y0 + high).map(|y| &px[y * street + x0..][..wide]);
        let same = self.wide == wide && self.px.len() == wide * high && self.px.chunks_exact(wide).zip(rows()).all(|(a, b)| a.iter().zip(b).all(|(a, b)| a[..] == b[..3]));
        let camera = self.camera;
        let says = self.strip.says().filter(|_| self.speech).map(|b| {
            let (x, y) = camera.part(b.x, HEIGHT as f64 - b.bottom);
            Words { words: b.words, x: x.clamp(0.0, 1.0), up: (1.0 - y).clamp(0.0, 1.0) }
        });
        let quiet = same && says == self.says;
        if !same {
            let mut new = std::mem::take(&mut self.px);
            new.clear();
            rows().for_each(|r| new.extend(r.iter().map(|p| [p[0], p[1], p[2]])));
            (self.px, self.wide, self.fresh) = (new, wide, true);
        }
        self.words |= says != self.says;
        self.says = says;
        !quiet
    }

    /// Whether the new frame changes any cell. With a real picture only the words do, and the rest of the screen need
    /// not be gone through twelve times a second.
    pub fn in_cells(&mut self, letters: bool) -> bool {
        std::mem::take(&mut self.words) || letters || self.look.how != Pixels::Picture || self.broken
    }

    // -------------------------------------------------------------- the picture

    /// The page around it is of this colour.
    pub fn on_page(&mut self, bg: Color) {
        let sky = match bg {
            Color::Rgb(r, g, b) if r.max(g).max(b) < 72 => [r, g, b],
            _ => SKY,
        };
        self.fresh |= sky != self.sky;
        self.sky = sky;
    }

    fn pixels(&self) -> Cow<'_, [[u8; 3]]> {
        if self.sky == SKY {
            return Cow::Borrowed(&self.px);
        }
        Cow::Owned(self.px.iter().map(|p| if *p == SKY { self.sky } else { *p }).collect())
    }

    /// Draws it into the cells, if this terminal shows it that way; a real picture shines through empty ones.
    /// `letters`: nothing but ASCII. `few`: the terminal's true colours are not to be used.
    pub fn paint(&self, buf: &mut Buffer, area: Rect, letters: bool, few: bool) {
        let how = if letters { Pixels::Letters } else { self.look.how };
        if how == Pixels::Picture {
            for p in area.positions() {
                buf[p].reset();
            }
        } else {
            paint::cells(buf, area, &self.pixels(), self.wide, how, self.depth(few));
        }
    }

    pub fn depth(&self, few: bool) -> Depth {
        if few && self.look.depth == Depth::True { Depth::C256 } else { self.look.depth }
    }

    /// The bytes to send after the cells: the picture, or that it is gone. `covered`: something is in front of it that
    /// a picture would show through.
    pub fn send(&mut self, covered: bool) -> Vec<u8> {
        let to = self.at.filter(|_| !covered && self.look.how == Pixels::Picture && !self.px.is_empty()).map(|r| Place { x: r.x, y: r.y, cols: r.width, rows: r.height });
        if self.tiles.shown() == to && !self.fresh {
            return Vec::new();
        }
        self.fresh = false;
        let Some(at) = to else { return self.tiles.remove() };
        let dots: Vec<u32> = self.pixels().iter().map(|p| u32::from(p[0]) << 16 | u32::from(p[1]) << 8 | u32::from(p[2])).collect();
        self.tiles.show(&dots, self.wide, How { at, cell: self.look.cell, shapes: self.look.shapes })
    }

    /// What Tux says: the words, and in parts of the strip over which spot and how high up.
    pub fn says(&self) -> Option<(&str, f64, f64)> {
        self.says.as_ref().map(|b| (b.words.as_str(), b.x, b.up))
    }

    /// What is under the middle of this cell.
    pub fn thing(&self, col: u16, row: u16) -> Option<Thing> {
        let r = self.at.filter(|r| !self.broken && !self.px.is_empty() && r.contains((col, row).into()))?;
        let part = |a: u16, from: u16, n: u16| (f64::from(a - from) + 0.5) / f64::from(n);
        let (x, y) = self.camera.dot(part(col, r.x, r.width), part(row, r.y, r.height));
        self.strip.thing(x, y)
    }

    /// He goes there, or sees to the ads.
    pub fn walk(&mut self, x: f64) {
        self.with(|s| s.walk(x));
        self.playing = None;
    }
    pub fn zap(&mut self) {
        self.with(Strip::zap);
        self.playing = None;
    }

    // -------------------------------------------------------------- by hand

    /// All acts in the order of the list.
    pub fn list(&self) -> impl Iterator<Item = &Act> {
        self.acts.iter().flat_map(|g| &g.acts)
    }

    pub fn play(&mut self, i: usize) {
        let Some(act) = self.list().nth(i) else { return };
        let (act, title) = (Act { play: act.play.clone(), ..*act }, act.title);
        self.with(|s| {
            s.cut();
            s.play(&act);
        });
        self.playing = (!self.broken && self.strip.showing()).then_some((i, title));
    }

    /// Something else, please.
    pub fn click(&mut self) {
        self.with(Strip::click);
        self.playing = None;
    }

    /// Ends the act that was chosen. `false`: there was none.
    pub fn stop(&mut self) -> bool {
        self.with(Strip::stop);
        self.playing.take().is_some()
    }

    /// The act that was chosen by hand, while it lasts.
    pub fn playing(&self) -> Option<(usize, &'static str)> {
        self.playing
    }
}

/// The best way to show it, from what the terminal said and what it calls itself.
pub fn guess(pictures: bool, cell: Option<(u16, u16)>, term: &str, program: &str) -> Look {
    let new = |s: &str| ["ghostty", "kitty", "foot", "wezterm"].iter().any(|n| s.to_ascii_lowercase().contains(n));
    let poor = matches!(term, "linux" | "dumb" | "ansi") || term.starts_with("vt");
    let how = if poor {
        Pixels::Letters
    } else if pictures {
        Pixels::Picture
    } else if new(term) || new(program) {
        Pixels::Octants
    } else {
        Pixels::Quadrants
    };
    let depth = if poor { Depth::C16 } else { Depth::True };
    Look { how, depth, cell: cell.unwrap_or((10, 20)), shapes: Shapes::Smooth }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::tests::view;
    use crate::scene::acts::Play;

    fn stage(how: Pixels) -> Stage {
        let mut s = Stage::new(Look { how, depth: Depth::True, cell: (10, 20), shapes: Shapes::Smooth }, true, 6);
        s.feed(&view(0.0), 12);
        s
    }

    #[test]
    fn there_is_room_or_there_is_not() {
        let s = stage(Pixels::Picture);
        let mut s = s;
        // small, medium and large; at 80 columns the street has room for no more than 8 rows
        for (cols, high, rows) in [(80, 24, [6, 6, 7]), (168, 42, [7, 10, 14]), (150, 45, [7, 10, 15]), (200, 60, [7, 10, 16]), (60, 40, [6; 3]), (40, 40, [0; 3]), (120, 18, [0; 3]), (120, 23, [6; 3]), (300, 12, [0; 3])] {
            let all = [Size::Small, Size::Medium, Size::Large].map(|size| {
                s.size = size;
                assert_eq!(s.big(cols, high, 99), s.rows(cols, high), "the same on every page");
                s.rows(cols, high)
            });
            assert_eq!(all, rows, "{cols}x{high}");
        }
        assert_eq!((stage(Pixels::Quadrants).rows(80, 24), stage(Pixels::Quadrants).big(80, 24, 21)), (0, 9), "too coarse to be worth it, but on its own page");
        // nothing is stretched, however wide the window is
        for (cols, size) in (60..500).flat_map(|c| [(c, Size::Small), (c, Size::Medium), (c, Size::Large)]) {
            s.size = size;
            let rows = s.rows(cols, 80);
            s.put(Some(Rect::new(0, 2, cols, rows)));
            let (w, h) = s.look.cell;
            let (across, down) = (f64::from(cols) * f64::from(w) / s.camera.wide as f64, f64::from(rows) * f64::from(h) / s.camera.high as f64);
            assert!((0.98..1.02).contains(&(across / down)), "{cols} columns, {size:?}: {rows} rows, {across} by {down}");
        }
        let mut off = stage(Pixels::Picture);
        off.on = false;
        assert_eq!(off.rows(200, 60), 0);
    }

    #[test]
    fn fewer_pictures_on_a_slow_line_and_in_the_back() {
        let mut s = stage(Pixels::Picture);
        s.put(Some(Rect::new(0, 2, 150, 16)));
        assert_eq!(s.pace(), 1);
        let (long, short) = (SLOW + SLOW, SLOW / 8);
        let mut paces = Vec::new();
        for _ in 0..6 {
            s.took(long);
            paces.push(s.pace());
        }
        assert_eq!(paces, [2, 4, 8, 12, 12, 12], "at least one a second");
        s.tick();
        assert!(s.wait().is_some_and(|w| w > FRAME * 11 && w <= FRAME * 12));
        // one fast picture is no fast line
        for _ in 0..19 {
            s.took(short);
        }
        assert_eq!(s.pace(), 12);
        for _ in 0..80 {
            s.took(short);
        }
        assert_eq!(s.pace(), 1, "and it is found out when it is fast again");
        (s.away, s.behind) = (true, 2);
        assert_eq!(s.pace(), 2);
        s.behind = 0;
        assert_eq!((s.pace(), s.wait(), s.tick()), (0, None, false), "he stands still");
        s.away = false;
        s.away_or_back();
        assert!(s.tick(), "back at once");
    }

    /// Whatever he does, all of the street is there and stands still, on every page. Only block characters that shall be
    /// large show a part of it.
    #[test]
    fn the_street_stands_still() {
        use Pixels::{Octants, Picture, Quadrants};
        let all = [(Picture, Size::Small), (Picture, Size::Medium), (Picture, Size::Large), (Octants, Size::Small), (Octants, Size::Medium), (Quadrants, Size::Medium)];
        for ((how, size), own) in all.into_iter().flat_map(|a| [(a, false), (a, true)]) {
            let mut s = stage(how);
            s.size = size;
            let rows = if own { s.big(168, 42, 30) } else { s.rows(168, 42) };
            s.put(Some(Rect::new(0, 2, 168, rows)));
            for act in (0..s.list().count()).step_by(9) {
                s.play(act);
                for _ in 0..40 {
                    s.due = None;
                    s.tick();
                    assert_eq!((s.camera.at(), s.camera.high, s.camera.wide), ((0, 0), HEIGHT, s.camera.street), "{how:?}, {size:?}, act {act}");
                }
            }
        }
    }

    #[test]
    fn sends_a_picture_once_and_takes_it_away() {
        let mut s = stage(Pixels::Picture);
        assert_eq!((s.wait(), s.tick()), (None, false), "nobody looks");
        let at = Rect::new(0, 2, 150, 16);
        s.put(Some(at));
        assert_eq!(s.wait(), Some(Duration::ZERO));
        assert!(s.tick() && !s.tick(), "one frame, then a pause");
        assert_eq!(s.wide, 300);
        let first = s.send(false);
        assert!(first.starts_with(b"\x1b[3;1H\x1b_Ga=T") && s.send(false).is_empty());
        s.forget();
        assert_eq!(s.send(false), first);
        assert!(s.send(true).starts_with(b"\x1b_Ga=d") && s.send(true).is_empty(), "something is in front");
        assert_eq!(s.send(false), first);
        s.put(None);
        assert!(s.send(false).starts_with(b"\x1b_Ga=d") && s.send(false).is_empty());
    }

    #[test]
    fn the_strip_takes_the_pages_black_but_stays_dark_on_paper() {
        let mut s = stage(Pixels::Picture);
        s.put(Some(Rect::new(0, 0, 150, 16)));
        s.tick();
        let first = s.send(false);
        s.on_page(Color::Rgb(247, 245, 239));
        assert!(s.send(false).is_empty() && s.pixels().contains(&SKY));
        s.on_page(Color::Rgb(10, 7, 9));
        assert!(!s.pixels().contains(&SKY) && s.pixels().contains(&[10, 7, 9]));
        assert!(!s.send(false).is_empty(), "the same picture in another colour is sent again");
        s.on_page(Color::Reset);
        assert_eq!(s.send(false), first);
    }

    #[test]
    fn a_picture_leaves_the_cells_alone_unless_tux_speaks() {
        let mut s = stage(Pixels::Picture);
        s.put(Some(Rect::new(0, 2, 150, 16)));
        let mut both = [0, 0];
        for _ in 0..12 * 30 {
            let before = s.says.clone();
            s.step();
            let cells = s.in_cells(false);
            assert_eq!(cells, before != s.says);
            both[usize::from(cells)] += 1;
        }
        assert!(both[0] > 100 && both[1] > 1, "{both:?}");
        assert!(s.in_cells(true) && stage(Pixels::Octants).in_cells(false));
    }

    #[test]
    fn a_mistake_in_the_strip_ends_only_the_strip() {
        let mut s = stage(Pixels::Octants);
        s.put(Some(Rect::new(0, 0, 150, 16)));
        assert!(s.tick());
        // the test's own panic hook would print it: `careful` is what keeps the real one quiet
        s.with(|_| {
            assert!(careful());
            panic!("on purpose");
        });
        assert!(s.broken() && !careful());
        assert_eq!((s.wait(), s.rows(200, 60), s.says(), s.playing()), (None, 0, None, None));
        s.feed(&view(1.0), 12);
        s.play(3);
        s.click();
        s.put(Some(Rect::new(0, 0, 150, 16)));
        assert!(!s.tick());
    }

    #[test]
    fn no_service_at_all_means_no_router() {
        let mut s = stage(Pixels::Octants);
        s.put(Some(Rect::new(0, 0, 150, 16)));
        let mut v = view(1.0);
        (v.net.state, v.wifi, v.devices, v.dns) = (NetState::Unknown, None, None, None);
        s.feed(&v, 12);
        s.step();
        assert_eq!(s.says().map(|b| b.0), Some("Router? Hello? ..."));
        assert!(!s.step(), "nothing moves, nothing is sent");
        s.feed(&view(2.0), 12);
        assert!(s.step() && s.says().is_none_or(|b| b.0 != "Router? Hello? ..."));
    }

    #[test]
    fn an_act_by_hand_has_its_name_until_it_is_over() {
        let mut s = stage(Pixels::Octants);
        s.put(Some(Rect::new(0, 0, 150, 16)));
        let i = s.list().position(|a| matches!(a.play, Play::Gag(crate::scene::acts::Gag::Spin))).unwrap();
        s.play(i);
        assert_eq!(s.playing(), Some((i, "Spins")));
        s.put(Some(Rect::new(0, 0, 180, 16)));
        s.step();
        assert_eq!(s.playing(), Some((i, "Spins")), "another size does not end it");
        (0..100).for_each(|_| {
            s.step();
        });
        assert_eq!((s.playing(), s.stop()), (None, false));
    }

    /// The change between Tux and the Berserker waits for the end of a fight, but not when somebody wants to see it.
    #[test]
    fn a_chosen_act_does_not_wait_for_a_fight() {
        let mut s = stage(Pixels::Octants);
        s.put(Some(Rect::new(0, 0, 150, 16)));
        let mut v = view(1.0);
        s.feed(&v, 12);
        if let Some(d) = &mut v.dns {
            d.blocked += 900;
        }
        s.feed(&v, 12);
        let begun = (0..12 * 60).find(|_| {
            s.step();
            s.strip.s.fight.borrow().is_some()
        });
        assert!(begun.is_some(), "900 ads are worth a fight");
        let rush = s.list().position(|a| a.title == "Rush").unwrap();
        s.play(rush);
        s.step();
        assert!(s.strip.s.fight.borrow().is_none() && s.playing() == Some((rush, "Rush")));
        // the armour first, then the act, and nothing else in between
        let armed = (0..12 * 15).find(|_| {
            s.step();
            s.strip.s.suit.get()
        });
        assert!(armed.is_some(), "still not in the armour after 15 s");
        assert!(s.playing().is_some());
    }

    fn s_few(depth: Depth) -> Depth {
        let mut s = stage(Pixels::Octants);
        s.look.depth = depth;
        s.depth(true)
    }

    #[test]
    fn terminals_and_what_they_can_do() {
        let how = |p, t, g| guess(p, None, t, g).how;
        assert_eq!(how(true, "xterm-ghostty", ""), Pixels::Picture);
        assert_eq!(how(false, "xterm-ghostty", ""), Pixels::Octants);
        assert_eq!(how(false, "xterm-256color", "WezTerm"), Pixels::Octants);
        assert_eq!(how(false, "xterm-256color", "Apple_Terminal"), Pixels::Quadrants);
        assert_eq!(how(true, "linux", ""), Pixels::Letters);
        assert_eq!((guess(false, None, "linux", "").depth, s_few(Depth::True), s_few(Depth::C16)), (Depth::C16, Depth::C256, Depth::C16));
    }

    /// For looking at: `cargo test --release -p rtui -- --ignored speed --nocapture`.
    #[test]
    #[ignore = "measures time, for people to look at"]
    fn speed() {
        let mut s = stage(Pixels::Picture);
        let at = Rect::new(0, 0, 150, 16);
        s.put(Some(at));
        let (mut buf, n) = (Buffer::empty(at), s.list().count());
        for (how, name, acts) in [Effects::Calm, Effects::Strong].into_iter().flat_map(|e| [(e, "Tux", 0..n - 24), (e, "the Berserker", n - 24..n)]) {
            s.effects(how);
            let (mut frames, mut took, mut bytes, mut most) = (0u32, [Duration::ZERO; 3], 0, 0);
            for i in acts {
                s.play(i);
                while s.playing().is_some() {
                    let t = Instant::now();
                    s.step();
                    let u = Instant::now();
                    let out = s.send(false).len();
                    let v = Instant::now();
                    s.look.how = Pixels::Octants;
                    s.paint(&mut buf, at, false, false);
                    s.look.how = Pixels::Picture;
                    for (a, b) in took.iter_mut().zip([u - t, v - u, v.elapsed()]) {
                        *a += b;
                    }
                    (frames, bytes, most) = (frames + 1, bytes + out, most.max(out));
                }
            }
            let [draw, picture, cells] = took.map(|t| t / frames);
            println!("{how:?}, {name}: {frames} frames; drawing {draw:?}, a picture {picture:?} and {} bytes (most {most}), characters {cells:?}", bytes / frames as usize);
        }
    }
}
