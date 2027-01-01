//! The world of the strip: Tux between the server, the router and the devices. Everything in it follows the real
//! numbers: packets on the cable (speed), devices (who is on the Wi-Fi), ad bugs (blocked lookups), the broken
//! cable (no internet), sweat (too hot). What Tux does in it is in `tux` and `dark`.

use super::art::{BG, LABEL, LINE, P, Pose, TOWN, c, known, pic, sign, tux, wide};
use super::canvas::{Canvas, Rgba, hex, round};
use super::knight::{self, Pen, REST, Show, Stance};
use super::weight::{Effects, Weight};
use crate::sample::{NetState, View};
use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::f64::consts::PI;
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll};

pub const H: f64 = 64.0;
pub const GROUND: f64 = 53.0;
pub const FPS: i64 = 12;
pub const MIN: i64 = 60 * FPS;
pub const SERVER: f64 = 5.0;

// ------------------------------------------------------------------ acts: a frame ends at each `frame().await`

pub struct Frame(bool);

impl Future for Frame {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if std::mem::replace(&mut self.0, true) { Poll::Ready(()) } else { Poll::Pending }
    }
}

/// The rest of the act goes on in the next frame.
pub fn frame() -> Frame {
    Frame(false)
}
pub async fn frames(n: i64) {
    for _ in 0..n {
        frame().await;
    }
}

/// A number an act and its drawing share.
pub fn cell<T: Copy>(v: T) -> Rc<Cell<T>> {
    Rc::new(Cell::new(v))
}

/// Something drawn as long as an act wants it; and something Tux holds, which is told where he stands.
type Draw = dyn Fn(&World, &mut Canvas);
type Hold = dyn Fn(&World, &mut Canvas, f64, f64);
pub type Paint = Rc<Draw>;
pub type Prop = Rc<Hold>;
/// What happens where a snowball lands.
pub type Land = Box<dyn FnOnce(&World)>;

pub fn paint(f: impl Fn(&World, &mut Canvas) + 'static) -> Paint {
    Rc::new(f)
}
pub fn prop(f: impl Fn(&World, &mut Canvas, f64, f64) + 'static) -> Prop {
    Rc::new(f)
}

/// `with!((a, b) closure)`: the closure gets its own handles of `a` and `b`.
macro_rules! with {
    (($($v:ident),*) $body:expr) => {{ $(let $v = $v.clone();)* $body }};
}
pub(super) use with;

/// Room for one drawing.
pub struct Slot<T: ?Sized>(RefCell<Option<Rc<T>>>);

impl<T: ?Sized> Slot<T> {
    fn new() -> Slot<T> {
        Slot(RefCell::new(None))
    }
    pub fn put(&self, f: Rc<T>) {
        *self.0.borrow_mut() = Some(f);
    }
    pub fn none(&self) {
        *self.0.borrow_mut() = None;
    }
    fn get(&self) -> Option<Rc<T>> {
        self.0.borrow().clone()
    }
}

// ------------------------------------------------------------------ what is in the world

/// One bug: an ad that was blocked, or many of them; or a dummy to train with.
pub struct Bug {
    pub x: Cell<f64>,
    pub i: usize,
    /// How many ads it stands for.
    pub n: Cell<u64>,
    pub hit: Cell<bool>,
    pub dead: Cell<bool>,
    pub dummy: bool,
    pub lv: usize,
}

impl Bug {
    pub fn new(x: f64, i: usize, n: u64) -> Rc<Bug> {
        Rc::new(Bug { x: Cell::new(x), i, n: Cell::new(n), hit: Cell::new(false), dead: Cell::new(false), dummy: false, lv: 0 })
    }
    pub fn dummy(x: f64, i: usize, lv: usize) -> Rc<Bug> {
        Rc::new(Bug { x: Cell::new(x), i, n: Cell::new(0), hit: Cell::new(false), dead: Cell::new(false), dummy: true, lv })
    }
}

pub type Pack = [Rc<Bug>];

/// How many ads are in a pack.
pub fn ads(pack: &Pack) -> u64 {
    pack.iter().map(|b| b.n.get()).sum()
}
/// The one in front.
pub fn lead(pack: &Pack) -> f64 {
    pack.iter().fold(0.0, |x, b| x.max(b.x.get()))
}
pub fn last_x(pack: &Pack) -> f64 {
    pack.iter().fold(f64::INFINITY, |x, b| x.min(b.x.get()))
}

pub struct Fight {
    pub lv: usize,
    pub hp: Cell<f64>,
    pub pack: Vec<Rc<Bug>>,
    pub training: bool,
    /// The height of a boss that its fight draws itself.
    pub own: Cell<Option<f64>>,
}

/// Something that flies: a picture or a short sign, with a speed and a life in frames.
struct Bit {
    what: Cow<'static, str>,
    x: f64,
    y: f64,
    dx: f64,
    dy: f64,
    life: i32,
    colour: Rgba,
}

/// A snowball on its way.
pub struct Ball {
    pub x0: f64,
    pub n: i64,
    /// Frames it takes.
    pub t: i64,
    pub to: Rc<Bug>,
    pub big: bool,
    pub land: Option<Land>,
}

/// A cut through the world: through (x, y) with the slope m, open d pixels to each side.
#[derive(Clone, Copy)]
pub struct Rift {
    pub x: f64,
    pub y: f64,
    pub m: f64,
    pub d: f64,
}

/// News from the router that Tux has something to say about.
#[derive(Debug, Clone, PartialEq)]
pub enum News {
    Hello(Vec<u32>),
    Bye(Vec<u32>),
    Score(String),
    Level(u64),
    Back,
}

/// The attacks, by level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Move {
    Gun,
    Thunder,
    Launcher,
    Purple,
    Slash,
    Arise,
    Gear5,
    Ultimate,
    Berserk,
}

impl Move {
    pub fn level(self) -> usize {
        [1, 2, 2, 3, 3, 4, 4, 5, 6][self as usize]
    }
}

// ------------------------------------------------------------------ the numbers it follows

#[derive(Debug, Clone)]
pub struct Device {
    pub n: u32,
    pub guest: bool,
    pub busy: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Dns {
    pub blocking: bool,
    pub blocked: u64,
    pub berserk: bool,
}

/// What the strip needs to know, once a second.
#[derive(Debug, Clone)]
pub struct Live {
    pub state: NetState,
    pub ping_ms: Option<f64>,
    pub down: f64,
    pub up: f64,
    pub wifi: bool,
    pub devices: Option<Vec<Device>>,
    pub dns: Option<Dns>,
    pub temp: Option<f64>,
    pub hot: bool,
    pub uptime_s: u64,
}

impl Live {
    pub fn of(v: &View) -> Live {
        Live {
            state: v.net.state,
            ping_ms: v.net.ping_ms,
            down: v.down.unwrap_or(0) as f64,
            up: v.up.unwrap_or(0) as f64,
            wifi: v.wifi.as_ref().is_some_and(|w| !w.is_empty()),
            devices: v.devices.as_ref().map(|l| l.iter().map(|d| Device { n: d.n, guest: d.guest, busy: d.down.unwrap_or(0) + d.up.unwrap_or(0) > 100_000 }).collect()),
            dns: v.dns.as_ref().map(|d| Dns { blocking: d.blocking, blocked: d.blocked, berserk: d.berserk_until.is_some() }),
            temp: v.temp.c,
            hot: v.temp.hot,
            uptime_s: v.uptime_s.unwrap_or(0),
        }
    }

    /// A jammed line is not a cut one.
    pub fn reached(&self) -> bool {
        matches!(self.state, NetState::Online | NetState::Slow)
    }
    pub fn broken(&self) -> bool {
        matches!(self.state, NetState::Offline | NetState::NoUplink)
    }
    fn berserk(&self) -> bool {
        self.dns.is_some_and(|d| d.berserk)
    }
}

// ------------------------------------------------------------------ the world

pub struct World {
    pub w: Cell<f64>,
    pub frame: Cell<i64>,
    /// The hour of the day here: the town has its lights on at night.
    pub hour: Cell<i32>,
    pub lost: Cell<bool>,
    pub v: RefCell<Option<Live>>,
    dice: Cell<u64>,

    // Tux
    pub x: Cell<f64>,
    pub y: Cell<f64>,
    pub dir: Cell<f64>,
    pub pose: Cell<Pose>,
    pub prop: Slot<Hold>,
    pub fall: Cell<bool>,
    pub form: Cell<&'static str>,
    pub sx: Cell<f64>,
    pub sy: Cell<f64>,
    pub hide: Cell<bool>,
    /// The armour is closing, or he fights in it for a while.
    pub doom: Cell<bool>,
    pub knight: Cell<Option<Stance>>,
    /// He wears the armour: Berserk mode is on.
    pub suit: Cell<bool>,
    /// How much of the black sun is there.
    pub gloom: Cell<f64>,
    /// Frames of black on white.
    pub stark: Cell<i32>,
    trail: RefCell<Vec<(f64, f64)>>,
    pen: RefCell<Pen>,

    pub todo: RefCell<VecDeque<News>>,
    bits: RefCell<Vec<Bit>>,
    down: RefCell<Vec<f64>>,
    up: RefCell<Vec<f64>>,
    pub bugs: RefCell<Vec<Rc<Bug>>>,
    pub balls: RefCell<Vec<Ball>>,
    next_down: Cell<f64>,
    next_up: Cell<f64>,

    // the effects of a fight: its numbers, a drawing behind Tux, darkness, a flash of light, a shaking picture; and
    // for the big ones another sky, a drawing in front of everything, a cut through the world, flat bugs
    pub fight: RefCell<Option<Rc<Fight>>>,
    pub fx: Slot<Draw>,
    pub sky: Slot<Draw>,
    pub over: Slot<Draw>,
    pub dark: Cell<f64>,
    pub bright: Cell<f64>,
    pub shake: Cell<i32>,
    /// What a blow does to the picture, and all that the strong way has of it.
    pub effects: Cell<Effects>,
    pub weight: RefCell<Weight>,
    /// How light the last picture was: only on the web page it may be white at once.
    light: Cell<Option<f64>>,
    pub rift: Cell<Option<Rift>>,
    pub flat: Cell<bool>,

    // the sizes of the last waves; a coin for equal ones; when the last fight was; what was dealt already
    real: RefCell<VecDeque<u64>>,
    luck: Cell<f64>,
    pub fought: Cell<i64>,
    pub bouts: Cell<i64>,
    pub last: RefCell<[Option<i64>; 9]>,
    coin: Cell<[f64; 9]>,
    pub bag: RefCell<Vec<Move>>,
    /// The Berserker's last three.
    pub lately: RefCell<Vec<super::dark::Blow>>,
    // what has a clock of its own, in frames: the boss, the other space, the armour
    pub due_boss: Cell<i64>,
    pub due_domain: Cell<i64>,
    pub due_storm: Cell<i64>,
    /// The ads of the last 60 seconds, one number a second; and ads a minute, the mean of about half an hour.
    pub flow: RefCell<VecDeque<u64>>,
    pub usual: Cell<f64>,

    /// The strip was just opened: Tux is still on the way.
    pub coming: Cell<bool>,
    words: RefCell<Option<String>>,
    words_left: Cell<i64>,
    back: RefCell<Back>,
}

/// The backdrops: for which time of day and width they are, the town, and what is left of it under the black sun.
type Back = (Option<(bool, i64)>, Canvas, Canvas);

/// The seven that are dealt like cards.
pub const SEVEN: [Move; 7] = [Move::Gun, Move::Thunder, Move::Launcher, Move::Purple, Move::Slash, Move::Arise, Move::Gear5];

/// "85523" is "85,523".
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

impl World {
    /// `seed`: chance comes out the same for the same one.
    pub fn new(wide: usize, seed: u64) -> World {
        let s = World {
            w: Cell::new(wide as f64),
            frame: Cell::new(0),
            hour: Cell::new(12),
            lost: Cell::new(false),
            v: RefCell::new(None),
            dice: Cell::new(seed % 2_147_483_646 + 1),
            x: Cell::new(90.0),
            y: Cell::new(0.0),
            dir: Cell::new(1.0),
            pose: Cell::new(P),
            prop: Slot::new(),
            fall: Cell::new(false),
            form: Cell::new(""),
            sx: Cell::new(1.0),
            sy: Cell::new(1.0),
            hide: Cell::new(true),
            doom: Cell::new(false),
            knight: Cell::new(None),
            suit: Cell::new(false),
            gloom: Cell::new(0.0),
            stark: Cell::new(0),
            trail: RefCell::default(),
            pen: RefCell::new(Pen::new()),
            todo: RefCell::default(),
            bits: RefCell::default(),
            down: RefCell::default(),
            up: RefCell::default(),
            bugs: RefCell::default(),
            balls: RefCell::default(),
            next_down: Cell::new(0.0),
            next_up: Cell::new(0.0),
            fight: RefCell::new(None),
            fx: Slot::new(),
            sky: Slot::new(),
            over: Slot::new(),
            dark: Cell::new(0.0),
            bright: Cell::new(0.0),
            shake: Cell::new(0),
            effects: Cell::new(Effects::Web),
            weight: RefCell::default(),
            light: Cell::new(None),
            rift: Cell::new(None),
            flat: Cell::new(false),
            real: RefCell::default(),
            luck: Cell::new(0.0),
            fought: Cell::new(0),
            bouts: Cell::new(0),
            last: RefCell::default(),
            coin: Cell::default(),
            bag: RefCell::new(SEVEN.to_vec()),
            lately: RefCell::default(),
            due_boss: Cell::new(0),
            due_domain: Cell::new(0),
            due_storm: Cell::new(0),
            flow: RefCell::default(),
            usual: Cell::new(0.0),
            coming: Cell::new(true),
            words: RefCell::new(None),
            words_left: Cell::new(0),
            back: RefCell::new((None, Canvas::new(1, 1), Canvas::new(1, 1))),
        };
        s.luck.set(s.rnd());
        s.due_boss.set((s.between(4.0, 6.0) * MIN as f64).ceil() as i64);
        s.due_domain.set((s.between(4.0, 8.0) * MIN as f64).ceil() as i64);
        s.flip();
        let (a, b) = s.stage();
        s.x.set(s.x.get().max(a).min(b));
        s
    }

    // -------------------------------------------------------------- chance

    /// 0 to 1.
    pub fn rnd(&self) -> f64 {
        self.dice.set(self.dice.get() * 16807 % 2_147_483_647);
        self.dice.get() as f64 / 2_147_483_647.0
    }
    pub fn between(&self, a: f64, b: f64) -> f64 {
        a + self.rnd() * (b - a)
    }
    /// A whole number below `n`.
    pub fn below(&self, n: i64) -> i64 {
        (self.rnd() * n as f64).floor() as i64
    }
    pub fn pick<T: Clone>(&self, a: &[T]) -> T {
        a[self.below(a.len() as i64) as usize].clone()
    }
    pub fn shuffle<T>(&self, a: &mut [T]) {
        for i in (1..a.len()).rev() {
            a.swap(i, self.below(i as i64 + 1) as usize);
        }
    }

    // -------------------------------------------------------------- places

    pub fn router(&self) -> f64 {
        round(self.w.get() * 0.6)
    }
    /// Where Tux plays: from, to.
    pub fn stage(&self) -> (f64, f64) {
        (SERVER + 76.0, self.router() - 16.0)
    }
    pub fn phone_x(&self, i: usize) -> f64 {
        self.router() + 38.0 + i as f64 * 13.0
    }
    /// How many devices there is room for.
    pub fn room(&self) -> usize {
        ((self.w.get() - self.router() - 42.0) / 13.0).floor().max(1.0) as usize
    }
    pub fn gap(&self) -> f64 {
        let (a, b) = self.stage();
        round((a + b) / 2.0)
    }
    pub fn middle(&self) -> f64 {
        let (a, b) = self.stage();
        round((self.w.get() / 2.0).min(b).max(a))
    }

    // -------------------------------------------------------------- how things are

    pub fn live<R>(&self, f: impl FnOnce(&Live) -> R) -> Option<R> {
        self.v.borrow().as_ref().map(f)
    }
    pub fn state(&self) -> Option<NetState> {
        self.live(|v| v.state)
    }
    pub fn mbit(&self) -> f64 {
        self.live(|v| v.down).unwrap_or(0.0) / 1e6
    }
    pub fn online(&self) -> bool {
        self.live(Live::reached).unwrap_or(false)
    }
    pub fn broken(&self) -> bool {
        self.live(Live::broken).unwrap_or(false)
    }
    /// Berserk mode on the router: Tux wears the black armour for as long as it is on.
    pub fn armed(&self) -> bool {
        !self.lost.get() && self.live(Live::berserk).unwrap_or(false)
    }
    pub fn big(&self) -> bool {
        self.suit.get() || self.form.get() == "berserk"
    }
    pub fn waiting(&self) -> Vec<Rc<Bug>> {
        self.bugs.borrow().iter().filter(|b| !b.hit.get() && !b.dummy).cloned().collect()
    }
    /// A real flood: 300 blocked ads within a minute, and three times what is usual here.
    pub fn flooded(&self) -> bool {
        let n = self.flow.borrow().iter().sum::<u64>() as f64;
        self.frame.get() >= self.due_storm.get() && n >= (3.0 * self.usual.get()).max(300.0)
    }
    /// Tux's own level, from all ads the router has blocked since it started, and the way to the next one.
    pub fn xp(&self) -> Option<(u64, f64)> {
        let n = self.live(|v| v.dns.filter(|d| d.blocking).map(|d| d.blocked)).flatten()? as f64;
        let l = (n / 20.0).sqrt().floor();
        Some((l as u64 + 1, (n - 20.0 * l * l) / (20.0 * (2.0 * l + 1.0))))
    }

    // -------------------------------------------------------------- which attack

    pub fn remember(&self, n: u64) {
        let mut real = self.real.borrow_mut();
        real.push_back(n);
        if real.len() > 60 {
            real.pop_front();
        }
    }
    /// How a wave of n ads compares with the last 60 on this network: 0 is the smallest, 1 the biggest. Until
    /// enough real ones are known others stand in.
    pub fn bigness(&self, n: u64) -> f64 {
        const FIRST: [u64; 10] = [1, 1, 2, 2, 3, 4, 6, 9, 14, 30];
        let real = self.real.borrow();
        let usual = || FIRST[real.len().min(10)..].iter().chain(real.iter());
        (usual().filter(|w| **w < n).count() as f64 + self.luck.get() * usual().filter(|w| **w == n).count() as f64) / usual().count() as f64
    }
    /// The next attack. The boss has a clock of its own. The seven others are dealt like cards: each has its turn
    /// before one comes again, never with fewer than four others in between. The size of the wave picks among those
    /// that can come; the cuts give every attack the same share.
    pub fn plan(&self, size: f64) -> Move {
        const CUTS: [f64; 3] = [1.0 / 7.0, 3.0 / 7.0, 5.0 / 7.0];
        if self.frame.get() >= self.due_boss.get() && (size >= 0.5 || self.frame.get() >= self.due_boss.get() + 2 * MIN) {
            return Move::Ultimate;
        }
        let want = 1 + CUTS.iter().filter(|c| size >= **c).count();
        let (bag, last, coin) = (self.bag.borrow(), self.last.borrow(), self.coin.get());
        let rested = |m: &&Move| self.bouts.get() - last[**m as usize].unwrap_or(-9) >= 4;
        let best = |a: &&Move, b: &&Move| a.level().abs_diff(want).cmp(&b.level().abs_diff(want)).then(coin[**a as usize].total_cmp(&coin[**b as usize]));
        bag.iter().filter(rested).min_by(best).or_else(|| bag.iter().min_by(best)).copied().unwrap_or(Move::Gun)
    }
    pub fn flip(&self) {
        self.luck.set(self.rnd());
        self.coin.set(std::array::from_fn(|_| self.rnd()));
    }

    // -------------------------------------------------------------- what acts do to it

    /// No effects, no costume; what was hit is gone.
    pub fn calm(&self) {
        *self.fight.borrow_mut() = None;
        self.fx.none();
        self.sky.none();
        self.over.none();
        self.prop.none();
        self.rift.set(None);
        self.dark.set(0.0);
        self.bright.set(0.0);
        self.shake.set(0);
        self.stark.set(0);
        self.flat.set(false);
        self.hide.set(false);
        self.doom.set(false);
        self.form.set("");
        self.knight.set(None);
        self.sx.set(1.0);
        self.sy.set(1.0);
        self.fall.set(false);
        self.y.set(0.0);
        for b in self.bugs.borrow().iter().filter(|b| b.hit.get() || b.dummy) {
            b.dead.set(true);
        }
    }
    pub fn say(&self, text: impl Into<String>, seconds: f64) {
        *self.words.borrow_mut() = Some(text.into());
        self.words_left.set(round(seconds * FPS as f64) as i64);
    }
    /// One of these.
    pub fn say_one(&self, of: &[&str], seconds: f64) {
        self.say(self.pick(of), seconds);
    }
    pub fn hush(&self) {
        *self.words.borrow_mut() = None;
    }
    pub fn words(&self) -> Option<String> {
        self.words.borrow().clone()
    }
    /// How high above the ground his words are.
    pub fn words_y(&self) -> f64 {
        H - GROUND + if self.big() { 43.0 } else if self.form.get().is_empty() { 23.0 } else { 27.0 } + self.y.get() + 3.0
    }

    pub fn fly(&self, what: impl Into<Cow<'static, str>>, x: f64, y: f64, dx: f64, dy: f64, life: i32) {
        self.fly_in(what, x, y, (dx, dy), life, c('W'));
    }
    /// A sign in its own colour.
    pub fn fly_in(&self, what: impl Into<Cow<'static, str>>, x: f64, y: f64, (dx, dy): (f64, f64), life: i32, colour: Rgba) {
        let what = what.into();
        // what falls has to have the time to come down
        let life = if self.effects.get() == Effects::Strong && metal(&what) { life * 2 } else { life };
        let mut bits = self.bits.borrow_mut();
        if bits.len() < 110 {
            bits.push(Bit { what, x, y, dx, dy, life, colour });
        }
    }
    pub fn burst(&self, what: &'static str, x: f64, n: i32, wide: f64, high: f64, life: i32) {
        for _ in 0..n {
            let (x, y) = (x + self.between(-5.0, 5.0), GROUND - self.between(2.0, 9.0));
            let dx = self.between(-wide, wide);
            self.fly(what, x, y, dx, -self.between(0.2, high), life);
        }
    }
    /// Sparks where steel meets something.
    pub fn sparks(&self, x: f64, y: f64, n: i32) {
        for _ in 0..n {
            let what = self.pick(&["ember", "ember", "spark"]);
            let dx = self.between(-2.4, 2.4);
            self.fly(what, x, y, dx, -self.between(0.3, 2.6), 10);
        }
    }

    pub fn training(&self) -> bool {
        self.fight.borrow().as_ref().is_some_and(|f| f.training)
    }
    /// Damage: a share of the wave's life, and the number that flies up.
    pub fn hurt(&self, share: f64, points: i64) {
        let Some(f) = self.fight.borrow().clone() else { return };
        f.hp.set((f.hp.get() - share).max(0.0));
        if points != 0 {
            // above the bar, not on it
            let high = f.own.get().map_or(if f.lv == 5 { 29.0 } else { 21.0 }, |o| o + 8.0) + if f.training { 6.0 } else { 0.0 };
            self.fly(format!("-{points}"), lead(&f.pack) - 1.0, GROUND - high, 0.2, -1.0, 10);
        }
    }
    /// The yellow number is real: it is how many ads were blocked.
    pub fn count(&self, pack: &Pack, high: f64) {
        if !self.training() {
            self.fly_in(format!("+{}", ads(pack)), lead(pack) - 10.0, GROUND - high, (0.0, -0.45), 26, c('Y'));
        }
        if let Some(f) = &*self.fight.borrow() {
            if f.pack.iter().all(|b| b.dead.get()) {
                f.hp.set(0.0);
            }
        }
    }
    /// The end of a wave.
    pub fn finish(&self, pack: &Pack) {
        for b in pack {
            b.hit.set(true);
            b.dead.set(true);
            self.fly("star", b.x.get(), GROUND - 6.0, 0.0, -0.3, 6);
        }
        self.count(pack, 15.0);
    }

    // -------------------------------------------------------------- one frame

    /// Everything that moves by itself. The act comes after this.
    pub fn step(&self) {
        let t = self.frame.get() + 1;
        self.frame.set(t);
        let (a, b) = (SERVER + 16.0, self.router());
        if self.online() {
            // evenly spaced: the faster, the closer together
            let (d, u) = self.live(|v| (v.down, v.up)).unwrap_or_default();
            for (next, speed, list, from) in [(&self.next_down, d, &self.down, a), (&self.next_up, u, &self.up, b - 4.0)] {
                next.set(next.get() + density(speed));
                if next.get() >= 1.0 {
                    next.set(next.get() - 1.0);
                    list.borrow_mut().push(from);
                }
            }
        }
        self.down.borrow_mut().retain_mut(|x| {
            *x += 4.0;
            *x <= b - 4.0
        });
        self.up.borrow_mut().retain_mut(|x| {
            *x -= 4.0;
            *x >= a
        });
        let (suit, training) = (self.suit.get(), self.training());
        self.bugs.borrow_mut().retain(|u| {
            if !u.hit.get() && !u.dummy && !training {
                // they keep their distance
                let i = u.i as f64;
                let stop = (SERVER + 21.0).max(self.x.get() - if suit { 50.0 + i * 9.0 } else { 42.0 + i * 11.0 });
                u.x.set(u.x.get() + (stop - u.x.get()).max(-1.6).min(if suit { 1.9 } else { 0.8 }));
            }
            !u.dead.get()
        });
        let mut balls = self.balls.take();
        for s in &mut balls {
            s.n += 1;
            if s.n >= s.t {
                if let Some(land) = s.land.take() {
                    land(self);
                }
            }
        }
        balls.retain(|s| s.n < s.t);
        self.balls.replace(balls);
        self.shake.set((self.shake.get() - 1).max(0));
        self.stark.set((self.stark.get() - 1).max(0));
        self.gloom.set(if self.big() || self.doom.get() { (self.gloom.get() + 0.04).min(1.0) } else { (self.gloom.get() - 0.05).max(0.0) });
        self.bright.set((self.bright.get() - 0.14).max(0.0));
        self.settle();
        let heavy = self.effects.get() == Effects::Strong;
        self.bits.borrow_mut().retain_mut(|q| {
            q.x += q.dx;
            q.y += q.dy;
            if !matches!(&*q.what, "Z" | "note" | "heart") && known(&q.what).is_some() {
                q.dy += if heavy && metal(&q.what) { 0.26 } else { 0.08 };
            }
            if heavy && metal(&q.what) && q.y >= GROUND && q.dy > 0.0 {
                (q.y, q.dx, q.dy) = (GROUND, q.dx * 0.5, q.dy * -0.35);
            }
            q.life -= 1;
            q.life >= 0
        });
        if self.broken() {
            self.down.borrow_mut().clear();
            self.up.borrow_mut().clear();
        }
        if self.words_left.get() > 0 {
            self.words_left.set(self.words_left.get() - 1);
            if self.words_left.get() == 0 {
                self.hush();
            }
        }
    }

    /// The router does not answer: nothing moves any more.
    pub fn clear(&self) {
        self.down.borrow_mut().clear();
        self.up.borrow_mut().clear();
        self.bugs.borrow_mut().clear();
        self.balls.borrow_mut().clear();
        self.bits.borrow_mut().clear();
        self.words_left.set(0);
        self.hush();
    }

    // -------------------------------------------------------------- the backdrop

    fn night(&self) -> bool {
        !(6..18).contains(&self.hour.get())
    }

    /// A quiet town at the back and the ground line, and the same town under a black sun: drawn once, kept until
    /// the size or the time of day changes.
    fn backdrop(&self) {
        let key = Some((self.night(), self.w.get() as i64));
        if self.back.borrow().0 != key {
            *self.back.borrow_mut() = (key, self.town(), self.ruins());
        }
    }

    fn town(&self) -> Canvas {
        let (w, night) = (self.w.get(), self.night());
        let mut canvas = Canvas::new(w as usize, H as usize);
        let g = &mut canvas;
        g.fill(BG, 0.0, 0.0, w, H);
        // the same "random" town every time
        let mut r = 5u64;
        let mut rnd = |n: u64| {
            r = r * 16807 % 2_147_483_647;
            (r % n) as f64
        };
        let lit = hex(if night { 0x5d5030 } else { 0x1f2635 });
        let mut x = -4.0;
        while x < w {
            let (wide, high) = (14.0 + rnd(14), 8.0 + rnd(15));
            g.fill(TOWN, x, GROUND - high, wide, high);
            let mut wy = GROUND - high + 3.0;
            while wy < GROUND - 9.0 {
                let mut wx = x + 3.0;
                while wx < x + wide - 3.0 {
                    if rnd(9) < 2.0 {
                        g.fill(lit, wx, wy, 1.0, 1.0);
                    }
                    wx += 4.0;
                }
                wy += 4.0;
            }
            x += wide + 3.0 + rnd(12);
        }
        // the club's own roof sign
        let cx = round(w * 0.32);
        g.fill(TOWN, cx - 15.0, GROUND - 27.0, 31.0, 27.0);
        g.fill(TOWN, cx - 7.0, GROUND - 29.0, 1.0, 2.0);
        g.fill(TOWN, cx + 7.0, GROUND - 29.0, 1.0, 2.0);
        sign(g, "OSSC", cx - 7.0, GROUND - 35.0, c('O'));
        for y in 0..3 {
            for x in 0..5 {
                g.fill(lit, cx - 11.0 + f64::from(x * 5), GROUND - 23.0 + f64::from(y * 5), 2.0, 2.0);
            }
        }
        g.fill(LINE, 0.0, GROUND, w, 1.0);
        if night {
            let mut i = 0.0;
            while i < w / 22.0 {
                g.fill(hex(0x4a5266), (i * 73.0 + 11.0) % w, (i * 29.0) % 17.0 + 3.0, 1.0, 1.0);
                i += 1.0;
            }
        }
        let mx = round(w * 0.88);
        let mut moon = |colour, dx: f64, dy: f64| {
            for y in -4..=4 {
                let half = round(f64::from(19 - y * y).sqrt());
                g.fill(colour, mx - half + dx, dy + f64::from(y), 2.0 * half + 1.0, 1.0);
            }
        };
        moon(if night { hex(0xcfd6e4) } else { c('Y') }, 0.0, 13.0);
        if night {
            moon(BG, 3.0, 12.0);
        }
        canvas
    }

    fn ruins(&self) -> Canvas {
        let w = self.w.get();
        let mut canvas = Canvas::new(w as usize, H as usize);
        let g = &mut canvas;
        const BANDS: [(u32, f64); 7] = [(0x0f0309, 0.0), (0x18050a, 8.0), (0x25070c, 16.0), (0x340a10, 24.0), (0x470d13, 32.0), (0x5c1218, 39.0), (0x73181c, 46.0)];
        for (i, (colour, top)) in BANDS.into_iter().enumerate() {
            g.fill(hex(colour), 0.0, top, w, H);
            for y in 0..if i > 0 { 3 } else { 0 } {
                let mut x = ((y + i) % 2) as f64;
                while x < w {
                    g.fill(hex(colour), x, top - 1.0 - y as f64, 1.0, 1.0);
                    x += (2 + (2 - y) * 2) as f64;
                }
            }
        }
        let mut r = 11u64;
        let mut rnd = |n: u64| {
            r = r * 16807 % 2_147_483_647;
            (r % n) as f64
        };
        // what is left of the town: broken roofs, and here and there a fire
        for (colour, most) in [(0x2a0a10, 26), (0x12050a, 15)] {
            let mut x = -6.0;
            while x < w {
                let (wide, high) = (12.0 + rnd(16), 6.0 + rnd(most));
                let mut cut = rnd(5);
                for i in 0..wide as i32 {
                    if i % 3 == 0 {
                        cut = (cut + rnd(5) - 2.0).max(0.0);
                    }
                    g.fill(hex(colour), x + f64::from(i), GROUND - high + cut, 1.0, high - cut);
                }
                for _ in 0..4 {
                    if rnd(3) == 0.0 {
                        let (fx, fy) = (rnd((wide - 6.0).max(1.0) as u64), rnd((high - 5.0).max(1.0) as u64));
                        g.fill(hex(0xc2411d), x + 3.0 + fx, GROUND - 3.0 - fy, 1.0, 2.0);
                    }
                }
                x += wide + rnd(9);
            }
        }
        sign(g, "OSSC", round(w * 0.32) - 7.0, GROUND - 35.0, hex(0xd0392f));
        g.fill(BG, 0.0, GROUND, w, H);
        g.fill(hex(0x5c1218), 0.0, GROUND, w, 1.0);
        canvas
    }

    /// What moves in that sky: the ring of the sun, clouds and embers.
    fn burning(&self, g: &mut Canvas) {
        let (w, t) = (self.w.get(), self.frame.get());
        let (x, y, beat) = (round(w * 0.45), 20.0, t / 4 % 3);
        for i in 0..24 {
            let (a, r) = (f64::from(i) / 24.0 * 2.0 * PI, (17 + (i64::from(i) * 5 + beat * 3) % 7) as f64);
            line(g, (x + a.cos() * 14.0, y + a.sin() * 14.0), (x + a.cos() * r, y + a.sin() * r), if i % 2 == 1 { hex(0x8f2524) } else { c('R') });
        }
        disc(g, x, y, 15.0, hex(0xa82a26));
        disc(g, x, y, 14.0, c('O'));
        disc(g, x, y, 13.0, c('E'));
        disc(g, x, y, 12.0, hex(0x050106));
        let t = t as f64;
        for i in 0..9 {
            let n = f64::from(i);
            g.fill([10, 2, 6, 140], round((n * 97.0 + t * (0.35 + f64::from(i % 3) * 0.2)) % (w + 90.0)) - 90.0, f64::from(4 + i * 13 % 34), f64::from(40 + i % 4 * 14), f64::from(1 + i % 3));
        }
        for i in 0..34 {
            let n = f64::from(i);
            let up = (t * (0.35 + f64::from(i % 5) * 0.16) + n * 37.0) % GROUND;
            let colour = c(if up < 18.0 { 'O' } else if up < 34.0 { 'R' } else { 'q' });
            g.fill(colour, round((n * 53.0 + t * f64::from(i % 3 - 1) * 0.25 + (t * 0.1 + n).sin() * 3.0 + w) % w), round(GROUND - up), 1.0, 1.0);
        }
    }

    /// The world cut in two along a line, with nothing in between. Tux comes later and stays whole.
    fn tear(&self, g: &mut Canvas, cut: Rift) {
        let (w, t, calm) = (self.w.get(), self.frame.get(), self.effects.get() == Effects::Calm);
        let mut half = Canvas::new(w as usize, H as usize);
        half.copy(g);
        g.save();
        g.moved(0.0, 0.0);
        for col in 0..w as i64 {
            // the calm way: a narrow cut, and nothing is pushed aside
            let (x, d) = (col as f64, if calm { cut.d.min(2.0) } else { cut.d });
            let y = round(cut.y + (x - cut.x) * cut.m).clamp(1.0, H - 1.0);
            if d > 0.0 && calm {
                g.fill(hex(0x05030a), x, y - d, 1.0, 2.0 * d);
                g.fill(c('M'), x, y - d, 1.0, 1.0);
                g.fill(c('M'), x, y + d - 1.0, 1.0, 1.0);
            } else if d > 0.0 {
                g.fill(hex(0x05030a), x, 0.0, 1.0, H);
                if y > d {
                    g.part(&half, [x, d, 1.0, y - d], [x, 0.0, 1.0, y - d]);
                }
                if y + d < H {
                    g.part(&half, [x, y, 1.0, H - y - d], [x, y + d, 1.0, H - y - d]);
                }
                g.fill(c('M'), x, y - d, 1.0, 1.0);
                g.fill(c('M'), x, y + d - 1.0, 1.0, 1.0);
                if (col * 7 + t) % 23 == 0 {
                    g.fill(c('M'), x, y - d + ((col * 5 + t) % (2 * d as i64)) as f64, 1.0, 1.0);
                }
            } else {
                g.fill(c('M'), x, y - 1.0, 1.0, 3.0);
                g.fill(c('W'), x, y, 1.0, 1.0);
            }
        }
        g.restore();
    }

    // -------------------------------------------------------------- the picture

    pub fn draw(&self, g: &mut Canvas) {
        self.backdrop();
        let (w, t, r, lost) = (self.w.get(), self.frame.get(), self.router(), self.lost.get());
        let web = self.effects.get() == Effects::Web;
        let bar = |g: &mut Canvas, colour: char, x: f64, y: f64, w: f64, h: f64| g.fill(c(colour), x, y, w, h);
        {
            let back = self.back.borrow();
            g.copy(&back.1);
            if self.gloom.get() > 0.0 {
                g.alpha(self.gloom.get());
                g.image(&back.2, 0.0, 0.0);
                g.alpha(1.0);
            }
        }
        if self.gloom.get() > 0.5 {
            self.burning(g);
        }
        if let Some(sky) = self.sky.get() {
            sky(self, g);
        }
        if self.shake.get() > 0 && web {
            g.moved(if t % 2 == 1 { 1.0 } else { -1.0 }, if self.shake.get() > 6 && t % 4 < 2 { 1.0 } else { 0.0 });
        }

        // the server, with its lights
        g.image(pic("server"), SERVER - 1.0, GROUND - 29.0);
        for i in 0..5 {
            for k in 0..3 {
                let on = !lost && (i * 3 + k + t / (3 + k)) % 4 != 0;
                g.fill(if !on { hex(0x232b3b) } else if k == 2 { c('O') } else { c('L') }, SERVER + 8.0 + (k * 2) as f64, GROUND - 25.0 + (i * 5) as f64, 1.0, 1.0);
            }
        }
        // two lanes between the server and the router: download on top, upload below
        let (a, cy, cut) = (SERVER + 16.0, GROUND - 4.0, self.broken());
        let cable = |g: &mut Canvas, from: f64, to: f64| {
            g.fill(LINE, from, cy - 2.0, to - from, 1.0);
            g.fill(LINE, from, cy + 2.0, to - from, 1.0);
        };
        if cut {
            let m = self.gap();
            cable(g, a, m - 9.0);
            cable(g, m + 11.0, r);
            g.image(pic("socket"), m - 10.0, cy - 4.0);
            g.image(pic("plug"), m + 3.0, cy - 4.0);
            if t % 6 < 3 {
                for (x, y, w, h) in [(-2.0, -5.0, 1.0, 3.0), (0.0, -3.0, 1.0, 3.0), (-1.0, -3.0, 1.0, 1.0), (2.0, 1.0, 1.0, 2.0)] {
                    bar(g, 'Y', m + x, cy + y, w, h);
                }
            }
            // a warning sign on a post
            let (sx, sy) = (m + 18.0, cy - 21.0);
            bar(g, 's', sx, sy + 10.0, 1.0, 13.0);
            g.fill(if t % 12 < 8 { c('R') } else { hex(0x8f2524) }, sx - 5.0, sy, 11.0, 11.0);
            for i in 0..7 {
                let i = f64::from(i);
                bar(g, 'W', sx - 3.0 + i, sy + 2.0 + i, 1.0, 1.0);
                bar(g, 'W', sx + 3.0 - i, sy + 2.0 + i, 1.0, 1.0);
            }
        } else {
            cable(g, a, r);
        }
        for x in &*self.down.borrow() {
            bar(g, 'B', *x, cy - 3.0, 3.0, 3.0);
        }
        for x in &*self.up.borrow() {
            bar(g, 'U', *x, cy + 1.0, 3.0, 3.0);
        }

        // the router: the little Tux on its LED matrix, and Wi-Fi from the aerial
        g.image(pic("board"), r - 1.0, GROUND - 20.0);
        if !lost {
            g.image(pic("led"), r + 4.0 + if t / 10 % 6 == 5 { 1.0 } else { 0.0 }, GROUND - 13.0);
        }
        if !lost && self.live(|v| v.wifi).unwrap_or(false) {
            for i in (1..=3).filter(|i| t / 4 % 4 >= *i) {
                let (i, mut k) = (i as f64, -0.85);
                while k <= 0.86 {
                    bar(g, 'S', round(r + 22.0 + f64::sin(k) * i * 4.0), round(GROUND - 18.0 - f64::cos(k) * i * 4.0), 1.0, 1.0);
                    k += 0.85 / (i * 3.0);
                }
            }
        }

        // the devices: a screen is lit while its device is busy; guests are yellow
        if let Some(list) = self.live(|v| v.devices.clone()).flatten() {
            let room = self.room();
            let n = list.len().min(if list.len() > room { room - 1 } else { room });
            for (i, d) in list.iter().take(n).enumerate() {
                let (busy, x, y, colour) = (!lost && !cut && d.busy, self.phone_x(i), GROUND - 7.0, c(if d.guest { 'Y' } else { 'B' }));
                g.image(pic("phone"), x - 1.0, GROUND - 11.0);
                if busy {
                    g.fill(colour, x + 1.0, y - 2.0, 6.0, 8.0);
                }
                let face = if busy { c('K') } else { colour };
                let open = if busy { 2.0 } else { 1.0 };
                g.fill(face, x + 2.0, y, 1.0, open);
                g.fill(face, x + 5.0, y, 1.0, open);
                if cut {
                    g.fill(face, x + 3.0, y + 3.0, 2.0, 1.0);
                    g.fill(face, x + 2.0, y + 4.0, 1.0, 1.0);
                    g.fill(face, x + 5.0, y + 4.0, 1.0, 1.0);
                } else {
                    g.fill(face, x + 2.0, y + 3.0, 4.0, 1.0);
                }
                let s = d.n.to_string();
                sign(g, &s, x + 4.0 - wide(&s) / 2.0, GROUND + 4.0, LABEL);
            }
            if list.len() > n {
                sign(g, &format!("+{}", list.len() - n), self.phone_x(n), GROUND - 6.0, LABEL);
            }
        }
        sign(g, "SERVER", SERVER - 3.0, GROUND + 4.0, LABEL);
        sign(g, "ROUTER", r + 2.0, GROUND + 4.0, LABEL);

        if self.dark.get() > 0.0 {
            g.fill([5, 6, 12, (self.dark.get() * 255.0).round().min(255.0) as u8], 0.0, 0.0, w, H);
        }
        if let Some(fx) = self.fx.get() {
            fx(self, g);
        }
        let fight = self.fight.borrow().clone();
        self.packs(g, fight.as_deref());
        if let Some(f) = fight.as_deref().filter(|f| f.hp.get() > 0.0) {
            let (x, y, hp) = (round(lead(&f.pack)) - 16.0, GROUND - f.own.get().unwrap_or(if f.lv == 5 { 21.0 } else { 13.0 }), f.hp.get());
            bar(g, 's', x, y, 24.0, 3.0);
            bar(g, 'K', x + 1.0, y + 1.0, 22.0, 1.0);
            bar(g, if hp > 0.5 { 'L' } else if hp > 0.25 { 'Y' } else { 'R' }, x + 1.0, y + 1.0, (22.0 * hp).ceil(), 1.0);
            let name = if f.training { "TRAINING".into() } else if f.lv == 6 { "FLOOD".into() } else { format!("LV{}", f.lv) };
            sign(g, &name, x, y - 7.0, if f.training { c('O') } else if f.lv > 3 { c('R') } else { LABEL });
        }
        if let Some(cut) = self.rift.get() {
            self.tear(g, cut);
        }
        for b in &*self.balls.borrow() {
            let (k, p) = ((b.n as f64 / b.t as f64).min(1.0), pic(if b.big { "giant" } else { "pellet" }));
            let arc = if b.big { 14.0 * k * (1.0 - k) } else { 0.0 };
            g.image(p, round(b.x0 + (b.to.x.get() - b.x0) * k - p.width() / 2.0), round(GROUND - 6.0 + 2.0 * k - arc - p.height() / 2.0));
        }

        // Tux
        let (x, y, heavy) = (round(self.x.get()), GROUND + 1.0 - self.y.get(), self.big());
        let show = Show { dir: self.dir.get(), t: t as f64, floor: self.y.get(), ink: None, size: 1.0 };
        let stance = self.knight.get().unwrap_or(REST);
        if heavy && !self.hide.get() {
            let eye = knight::draw(&mut self.pen.borrow_mut(), g, x, y, &stance, show);
            // the eye leaves a line of light behind it
            let mut trail = self.trail.borrow_mut();
            trail.push(eye);
            if trail.len() > 6 {
                trail.remove(0);
            }
            for i in 1..trail.len() {
                let (a, b) = (trail[i - 1], trail[i]);
                if (b.0 - a.0).abs() < 60.0 {
                    line(g, a, b, c(if i > 3 { 'R' } else { 'q' }));
                    if i > 4 {
                        line(g, (a.0, a.1 + 1.0), (b.0, b.1 + 1.0), c('R'));
                    }
                }
            }
        } else {
            self.trail.borrow_mut().clear();
        }
        if !self.hide.get() {
            if !heavy {
                let pose = self.pose.get();
                let p = tux(pose, self.form.get());
                g.save();
                g.translate(x, y);
                g.scale(self.sx.get(), self.sy.get());
                if self.fall.get() {
                    g.translate(0.0, -8.0);
                    g.rotate(PI / 2.0 * self.dir.get());
                    g.image(&p, -14.0, -13.0);
                } else {
                    if pose.view == "side" && self.dir.get() < 0.0 {
                        g.scale(-1.0, 1.0);
                    }
                    g.image(&p, -14.0, -23.0);
                }
                g.restore();
            }
            if let Some(prop) = self.prop.get() {
                prop(self, g, x, y);
            }
        }
        let over = self.over.get();
        if let Some(over) = &over {
            over(self, g);
        }
        if !lost && !heavy && !self.hide.get() && t % 12 < 8 && self.live(|v| v.hot).unwrap_or(false) {
            let fall = (t % 12) as f64;
            bar(g, 'B', x + 8.0, y - 19.0 + fall, 1.0, 2.0);
            bar(g, 'B', x - 9.0, y - 16.0 + fall, 1.0, 2.0);
        }
        for b in &*self.bits.borrow() {
            if let Some(p) = known(&b.what) {
                g.image(p, round(b.x) - 4.0, round(b.y) - 4.0);
            } else {
                for (i, k) in [(-1.0, 0.0), (1.0, 0.0), (0.0, -1.0), (0.0, 1.0)] {
                    sign(g, &b.what, round(b.x) + i, round(b.y) + k, c('K'));
                }
                sign(g, &b.what, b.x, b.y, b.colour);
            }
        }
        if self.stark.get() > 0 {
            // one blow, black on white
            let (mut black, mut rays) = (hex(0x14060a), hex(0x14060a));
            if !web {
                // white on black, with what is there still to be seen
                g.fill([black[0], black[1], black[2], 215], 0.0, 0.0, w, GROUND);
                (black, rays) = (hex(0xf3e9df), hex(0x5c1a22));
            } else {
                g.fill(hex(0xf3e9df), 0.0, 0.0, w, GROUND);
            }
            for i in 0..26 {
                let a = f64::from(i) / 26.0 * 2.0 * PI + t as f64;
                let (cos, q, from) = (a.cos(), a.sin() * 0.6, f64::from(52 + i % 3 * 9));
                line(g, (x + cos * from, GROUND - 20.0 + q * 52.0), (x + cos * 260.0, GROUND - 20.0 + q * 260.0), rays);
            }
            g.fill(BG, 0.0, GROUND, w, H);
            if let Some(f) = fight.as_deref().filter(|f| f.own.get().is_none() && web) {
                for b in f.pack.iter().filter(|b| !b.dead.get()) {
                    g.image(pic("shade"), round(b.x.get()) - 5.0, GROUND - 8.0);
                }
            }
            if heavy && !self.hide.get() {
                knight::draw(&mut self.pen.borrow_mut(), g, x, y, &stance, Show { ink: Some(black), ..show });
            }
            if let Some(over) = &over {
                over(self, g);
            }
        }
        // Tux's level and the way to the next one
        if let Some((own, part)) = self.xp().filter(|_| !lost) {
            sign(g, &format!("TUX LV{own}"), 6.0, 7.0, if heavy { hex(0xd9b3b0) } else { LABEL });
            g.fill(LINE, 6.0, 14.0, 31.0, 2.0);
            bar(g, 'Y', 6.0, 14.0, round(31.0 * part), 2.0);
        }
        if self.bright.get() > 0.0 {
            let much = match self.effects.get() {
                Effects::Calm => 0.2,
                // white on black is light enough
                Effects::Strong if self.stark.get() > 0 => 0.12,
                Effects::Strong => 0.5,
                Effects::Web => 1.0,
            };
            g.fill([255, 250, 225, (self.bright.get() * much * 255.0).round().min(255.0) as u8], 0.0, 0.0, w, H);
        }
        g.moved(0.0, 0.0);
        self.jolt(g);
        self.draw_debris(g);
        if !web {
            // a sudden light comes up over some frames, as if the eyes had to get used to it
            let (now, most) = (g.light(), self.light.get().map_or(255.0, |l| l + if self.effects.get() == Effects::Strong { 60.0 } else { 18.0 }));
            if now > most {
                g.dim(most / now);
            }
            self.light.set(Some(now.min(most)));
        }
    }

    /// The ads, the dummies, and those that are being hit.
    fn packs(&self, g: &mut Canvas, fight: Option<&Fight>) {
        let (t, suit) = (self.frame.get(), self.suit.get());
        let wild = if suit { 0 } else { self.plan(self.bigness(ads(&self.waiting()))).level() };
        let dummies = self.bugs.borrow().iter().filter(|b| b.dummy && !b.hit.get()).cloned().collect();
        let falling = fight.map(|f| f.pack.iter().filter(|b| b.hit.get() && !b.dead.get()).cloned().collect()).unwrap_or_default();
        for pack in [self.waiting(), dummies, falling] {
            let Some(first) = pack.first() else { continue };
            let its = fight.filter(|f| f.pack.iter().any(|b| Rc::ptr_eq(b, first)));
            if its.is_some_and(|f| f.own.get().is_some()) {
                continue; // drawn by its own fight
            }
            let lv = if first.dummy { first.lv } else { its.map_or(wild, |f| f.lv) };
            if self.flat.get() && its.is_some() {
                for b in &pack {
                    let x = round(b.x.get()) - 6.0;
                    g.fill(c('K'), x - 6.0, GROUND - 4.0, 12.0, 5.0);
                    g.fill(c(if b.dummy { 'N' } else { 'L' }), x - 5.0, GROUND - 3.0, 10.0, 3.0);
                    for k in [-3.0, 2.0] {
                        g.fill(c('K'), x + k, GROUND - 2.0, 1.0, 1.0);
                    }
                }
            } else if lv == 5 && !suit {
                // a level 5 wave has grown together into one boss
                let x = round(lead(&pack));
                if x > SERVER + 24.0 {
                    g.image(pic(if first.dummy { "dummy boss" } else { "boss" }), x - 15.0, GROUND - 16.0 - if t % 8 < 4 { 1.0 } else { 0.0 });
                }
            } else if first.dummy {
                for b in &pack {
                    g.image(pic("dummy"), round(b.x.get()) - 5.0, GROUND - 10.0);
                }
            } else {
                let two = if self.big() { ["demon1", "demon2"] } else { [["ads1a", "ads1b"], ["ads2a", "ads2b"], ["ads3a", "ads3b"], ["ads4a", "ads4b"]].get(lv.wrapping_sub(1)).copied().unwrap_or(["ads1a", "ads1b"]) };
                for b in pack.iter().filter(|b| b.x.get() > SERVER + 20.0) {
                    g.image(pic(two[usize::from(t % 6 >= 3)]), round(b.x.get()) - 5.0, GROUND - 8.0);
                }
            }
        }
    }

    /// The Berserker, drawn by an act.
    pub fn draw_knight(&self, g: &mut Canvas, x: f64, y: f64, p: &Stance, show: Show) {
        knight::draw(&mut self.pen.borrow_mut(), g, x, y, p, show);
    }
    pub fn draw_beast(&self, g: &mut Canvas, x: f64, y: f64, open: f64) {
        knight::beast(&mut self.pen.borrow_mut(), g, x, y, open);
    }
}

/// Packets a frame for a speed: a few at 100 kbit/s, a stream at 100 Mbit/s.
/// Falls like what it is made of.
fn metal(what: &str) -> bool {
    matches!(what, "ember" | "spark" | "gore" | "chip" | "plate")
}
fn density(bps: f64) -> f64 {
    if bps > 1e4 { (0.04 + (1.0 + bps / 1e5).log10() * 0.16).min(0.5) } else { 0.0 }
}

// ------------------------------------------------------------------ shapes

pub fn disc(g: &mut Canvas, x: f64, y: f64, r: f64, colour: Rgba) {
    let mut i = -r;
    while i <= r {
        let w = round((r * r + r * 0.8 - i * i).sqrt());
        g.fill(colour, round(x - w), round(y + i), 2.0 * w + 1.0, 1.0);
        i += 1.0;
    }
}

pub fn line(g: &mut Canvas, a: (f64, f64), b: (f64, f64), colour: Rgba) {
    let k = (b.0 - a.0).abs().max((b.1 - a.1).abs()).max(1.0);
    let mut i = 0.0;
    while i <= k {
        g.fill(colour, round(a.0 + (b.0 - a.0) * i / k), round(a.1 + (b.1 - a.1) * i / k), 1.0, 1.0);
        i += 1.0;
    }
}
