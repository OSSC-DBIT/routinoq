//! The strip at the top: Tux between the server, the router and the devices, and the Berserker while Berserk
//! mode is on. The same acts as on the web dashboard (crates/rdash/assets/scene.js), written again in Rust: no
//! browser, no script engine, nothing but this program.
//!
//! `world` is the place and its picture, `tux` and `dark` are what happens in it, `knight` and `art` the drawings;
//! `Strip` here decides what comes next. `kitty` and `paint` bring the picture to the terminal, `stage` runs it all.

pub mod acts;
mod art;
pub mod camera;
mod canvas;
mod dark;
mod knight;
pub mod kitty;
mod octants;
pub mod paint;
pub mod stage;
pub mod smooth;
pub mod weight;
pub mod tiles;
mod tux;
mod world;

use crate::sample::{NetState, View};
use acts::{Act, Gag, Play};
use canvas::{Canvas, Rgba};
use std::collections::{BTreeSet, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Waker};
use std::time::Duration;
use weight::Effects;
use world::{Bug, Dns, GROUND, Live, News, SERVER, World};

/// The strip's height in its own pixels, and the time of one frame.
pub const HEIGHT: usize = 64;
pub const FRAME: Duration = Duration::from_nanos(1_000_000_000 / 12);
/// Narrower than this the figures have no room for their acts; wider than that is only more street.
pub const WIDTH: std::ops::RangeInclusive<usize> = 280..=960;

/// What Tux says, in the strip's own pixels: over which spot, and how high above the lower edge.
#[derive(Debug, Clone, PartialEq)]
pub struct Bubble {
    pub words: String,
    pub x: f64,
    pub bottom: f64,
}

/// What is there in the strip.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Thing {
    Tux,
    Server,
    Router,
    Device(u32),
    /// The sign that there are more devices than room.
    More,
    Ads,
    /// A place where he can go.
    Ground(f64),
}

/// An act that is on: polled once a frame, over when it is ready. The number tells it from every other.
struct Running {
    id: u64,
    act: Pin<Box<dyn Future<Output = ()>>>,
}

/// An act somebody chose. The scene follows the numbers, so where an act needs a certain state (no internet, Berserk
/// mode) that is made up for as long as it lasts, for the scene alone.
struct Show {
    dark: bool,
    play: Play,
    now: Turn,
}

#[derive(Clone, Copy, PartialEq)]
enum Turn {
    /// Asked for, not looked at yet.
    Asked,
    /// The armour goes on or off first, and that is an act of its own.
    Dressing,
    /// It is on or off; the act that did it (this one) is not over yet.
    Dressed(u64),
    /// Until this act is over.
    Until(u64),
    /// For so many frames.
    For(i64),
}

pub struct Strip {
    s: Rc<World>,
    canvas: Canvas,
    on: Option<Running>,
    count: u64,
    /// The last thing was a fight: something else first.
    shot: bool,
    doing: Option<Gag>,
    /// What Tux does next, and what the Berserker does.
    deck: [VecDeque<Gag>; 2],
    // what the numbers were
    blocked: Option<u64>,
    seen: Option<BTreeSet<u32>>,
    rank: u64,
    best: f64,
    real: Option<Live>,
    show: Option<Show>,
    /// The Berserker (or Tux) whatever the router does.
    dark: Option<bool>,
}

impl Strip {
    /// `wide` pixels. `seed`: chance comes out the same for the same one.
    pub fn new(wide: usize, seed: u64) -> Strip {
        Strip {
            s: Rc::new(World::new(wide, seed)),
            canvas: Canvas::new(wide, HEIGHT),
            on: None,
            count: 0,
            shot: false,
            doing: None,
            deck: Default::default(),
            blocked: None,
            seen: None,
            rank: 0,
            best: 0.0,
            real: None,
            show: None,
            dark: None,
        }
    }

    pub fn resize(&mut self, wide: usize) {
        if self.canvas.width() as usize == wide {
            return;
        }
        self.canvas = Canvas::new(wide, HEIGHT);
        self.s.w.set(wide as f64);
        self.s.weight.take();
        let (a, b) = self.s.stage();
        self.s.x.set(self.s.x.get().max(a).min(b));
        self.end();
        // an act somebody chose starts again in the new size
        if let Some(show) = self.show.as_mut().filter(|s| matches!(s.now, Turn::Until(_))) {
            show.now = Turn::Asked;
        }
    }

    /// What a blow does to the picture.
    pub fn effects(&mut self, how: Effects) {
        if self.s.effects.replace(how) != how {
            self.s.weight.take();
        }
    }

    /// The hour of the day where the router is.
    pub fn hour(&self, hour: i32) {
        self.s.hour.set(hour);
    }

    /// The next frame.
    pub fn tick(&mut self) {
        self.skip();
        self.s.draw(&mut self.canvas);
    }

    /// The next frame, which nobody sees.
    pub fn skip(&mut self) {
        if !self.s.lost.get() && !self.s.held() {
            self.direct();
            // some things land in `step`
            let before = self.s.before();
            self.s.step();
            let mut on = self.on.take().unwrap_or_else(|| self.next());
            let over = on.act.as_mut().poll(&mut Context::from_waker(Waker::noop())).is_ready();
            self.s.felt(&before);
            self.on = Some(if over { self.next() } else { on });
        }
    }

    /// How wide, and the pixels row by row.
    pub fn picture(&self) -> (usize, &[Rgba]) {
        (self.canvas.width() as usize, self.canvas.pixels())
    }

    pub fn says(&self) -> Option<Bubble> {
        self.s.words().map(|words| Bubble { words, x: self.s.x.get(), bottom: self.s.words_y() })
    }

    // -------------------------------------------------------------- what is where

    /// Where to look: in the middle of what goes on, and how high it reaches.
    pub fn focus(&self) -> (f64, f64) {
        let s = &self.s;
        let x = s.x.get();
        let foe = s.fight.borrow().as_ref().map(|f| world::lead(&f.pack)).filter(|l| *l > 0.0 && (x - l).abs() < 90.0);
        (foe.map_or(x, |l| (x + l) / 2.0), HEIGHT as f64 - s.words_y())
    }

    /// What is at this dot.
    pub fn thing(&self, x: f64, y: f64) -> Option<Thing> {
        let s = &self.s;
        let near = |from: f64, to: f64, top: f64| (from - 1.0..to + 1.0).contains(&x) && y >= top;
        let (tux, r) = (s.x.get(), s.router());
        let half = if s.big() { 16.0 } else { 10.0 };
        if near(tux - half, tux + half, HEIGHT as f64 - s.words_y()) && y < GROUND + 3.0 {
            return Some(Thing::Tux);
        }
        if s.waiting().iter().any(|b| near(b.x.get() - 7.0, b.x.get() + 7.0, GROUND - 14.0) && y < GROUND + 3.0) {
            return Some(Thing::Ads);
        }
        if near(SERVER - 2.0, SERVER + 16.0, GROUND - 29.0) {
            return Some(Thing::Server);
        }
        if near(r - 1.0, r + 27.0, GROUND - 30.0) {
            return Some(Thing::Router);
        }
        let list: Vec<u32> = s.live(|v| v.devices.as_ref().map(|l| l.iter().map(|d| d.n).collect())).flatten().unwrap_or_default();
        let n = list.len().min(if list.len() > s.room() { s.room() - 1 } else { s.room() });
        if y >= GROUND - 13.0 && x >= s.phone_x(0) - 2.0 {
            let i = ((x - s.phone_x(0) + 2.0) / 13.0) as usize;
            return if i < n { Some(Thing::Device(list[i])) } else { (i == n && list.len() > n).then_some(Thing::More) };
        }
        let (a, b) = s.stage();
        (y >= GROUND - 8.0 && (a - 12.0..=b + 12.0).contains(&x)).then_some(Thing::Ground(x.clamp(a, b)))
    }

    // -------------------------------------------------------------- the numbers

    /// The Berserker always (`true`), never, or while Berserk mode is on (`None`).
    pub fn dress(&mut self, dark: Option<bool>) {
        if self.dark != dark {
            self.dark = dark;
            self.sent();
        }
    }

    /// The numbers, once a second. `shown`: somebody sees the strip, so time passes in it.
    pub fn feed(&mut self, v: &View, shown: bool) {
        self.real = Some(Live::of(v));
        let more = self.sent();
        if shown {
            let mut flow = self.s.flow.borrow_mut();
            flow.push_back(more);
            if flow.len() > 60 {
                flow.pop_front();
            }
            let usual = self.s.usual.get();
            self.s.usual.set(usual + (flow.iter().sum::<u64>() as f64 - usual) / 1800.0);
        }
    }

    /// The numbers as the scene shall see them; how many ads were blocked since the last ones.
    fn sent(&mut self) -> u64 {
        let Some(mut v) = self.real.clone() else { return 0 };
        if let Some(dark) = self.dark {
            v.dns.get_or_insert(Dns { blocking: false, blocked: 0, berserk: false }).berserk = dark;
        }
        if let Some(show) = &self.show {
            let dns = v.dns.get_or_insert(Dns { blocking: false, blocked: 0, berserk: false });
            dns.berserk = show.dark;
            match show.play {
                Play::Net(state, _) => v.state = state,
                // the acts need a line that works
                _ if !v.reached() => v.state = NetState::Online,
                _ => {}
            }
        }
        self.news(v)
    }

    fn news(&mut self, v: Live) -> u64 {
        let s = self.s.clone();
        let now = v.devices.as_ref().map(|l| l.iter().map(|d| d.n).collect::<BTreeSet<u32>>());
        let blocked = v.dns.filter(|d| d.blocking).map(|d| d.blocked);
        let was = s.v.replace(Some(v));
        if let (Some(now), Some(seen)) = (&now, &self.seen) {
            let come: Vec<u32> = now.difference(seen).copied().collect();
            let left: Vec<u32> = seen.difference(now).copied().collect();
            if !come.is_empty() {
                s.todo.borrow_mut().push_back(News::Hello(come));
            }
            if !left.is_empty() {
                s.todo.borrow_mut().push_back(News::Bye(left));
            }
        }
        self.seen = now;
        let more = match (blocked, self.blocked) {
            (Some(b), Some(before)) if b > before && !s.lost.get() => b - before,
            _ => 0,
        };
        self.wave(more);
        let own = s.xp().map_or(0, |x| x.0);
        if self.rank > 0 && own > self.rank {
            s.todo.borrow_mut().push_back(News::Level(own));
        }
        self.rank = own;
        self.blocked = blocked;
        if let Some(was) = was {
            let berserk = |v: Option<&Live>| v.and_then(|v| v.dns).map(|d| d.berserk);
            let (before, after) = (berserk(Some(&was)), berserk(s.v.borrow().as_ref()));
            if before.is_some() && after.is_some() && before != after && s.fight.borrow().is_none() {
                self.end(); // `next` sees to it
            }
            if s.state() == Some(NetState::Unknown) && was.state != NetState::Unknown {
                self.end();
            }
            if s.broken() && !was.broken() {
                self.end();
                s.todo.borrow_mut().clear();
            }
            if s.online() && !was.reached() {
                self.end();
                s.todo.borrow_mut().push_front(News::Back);
            }
        }
        let mut todo = s.todo.borrow_mut();
        while todo.len() > 4 {
            todo.pop_front();
        }
        more
    }

    /// So many ads come down the line: up to three bugs at a time (seven in Berserk mode); more ads make them stronger.
    fn wave(&self, mut n: u64) {
        let most = if self.s.suit.get() { 7 } else { 3 };
        let mut i = self.s.waiting().len();
        while i < most && n > 0 {
            self.s.bugs.borrow_mut().push(Bug::new(SERVER + 20.0 - i as f64 * 12.0, i, 1));
            (i, n) = (i + 1, n - 1);
        }
        let all = self.s.waiting();
        for (i, b) in all.iter().enumerate() {
            let (each, rest) = (n / all.len() as u64, n % all.len() as u64);
            b.n.set(b.n.get() + each + u64::from((i as u64) < rest));
        }
    }

    /// The busiest minute so far (bit/s), and how to say it.
    pub fn score(&mut self, bps: f64, words: &str) {
        if self.best > 0.0 && bps > self.best * 1.05 && bps > 5e6 {
            self.s.todo.borrow_mut().push_back(News::Score(words.into()));
        }
        self.best = self.best.max(bps);
    }

    /// No numbers at all: everything stands still, Tux looks for the router.
    pub fn lost(&mut self, on: bool) {
        let s = &self.s;
        if on == s.lost.get() {
            return;
        }
        s.lost.set(on);
        s.clear();
        s.calm();
        s.coming.set(false);
        s.suit.set(false);
        s.gloom.set(0.0);
        s.pose.set(if on { art::Pose { view: "back", eyes: "none", ..art::P } } else { art::P });
        if on {
            s.say("Router? Hello? ...", 1e6);
        }
        (self.on, self.show, self.seen, self.blocked, self.rank) = (None, None, None, None, 0);
    }

    // -------------------------------------------------------------- what comes next

    /// The act that is on ends here, but the arrival does not.
    fn end(&mut self) {
        if !self.s.coming.get() {
            self.on = None;
        }
    }

    fn run<F: Future<Output = ()> + 'static>(&mut self, act: impl FnOnce(Rc<World>) -> F) -> Running {
        self.count += 1;
        Running { id: self.count, act: Box::pin(act(self.s.clone())) }
    }

    /// Trouble first, then news, then whatever Tux feels like.
    fn next(&mut self) -> Running {
        let s = self.s.clone();
        let suit = s.suit.get();
        s.calm();
        if s.coming.get() {
            return self.gag(Gag::Arrive);
        }
        if s.armed() != suit {
            let on = s.armed();
            return self.run(move |s| async move { dark::armour(&s, on).await });
        }
        if s.broken() {
            return self.run(move |s| async move { if suit { dark::repair(&s).await } else { tux::repair(&s).await } });
        }
        if s.state() == Some(NetState::Unknown) {
            return self.run(move |s| async move { if suit { dark::puzzled(&s).await } else { tux::puzzled(&s).await } });
        }
        let first = s.todo.borrow_mut().pop_front();
        if let Some(n) = first {
            return self.event(n);
        }
        if !self.shot && !s.waiting().is_empty() {
            self.shot = true;
            return self.run(|s| async move { tux::zap(&s).await });
        }
        self.shot = false;
        if s.online() && s.frame.get() - s.fought.get() > 75 * world::FPS {
            return self.play_gag(Gag::Train);
        }
        if suit {
            if self.deck[1].is_empty() {
                let mut rest = [Gag::Walk, Gag::Kata, Gag::Drag, Gag::Roar, Gag::Camp];
                s.shuffle(&mut rest);
                let [a, b, c, d, e] = rest;
                self.deck[1].extend([Gag::Guard, a, b, Gag::Beast, c, d, Gag::Guard, e]);
            }
        } else {
            if s.live(|v| v.hot).unwrap_or(false) && s.rnd() < 0.4 {
                return self.gag(Gag::Cool);
            }
            if s.mbit() > 40.0 && s.rnd() < 0.35 {
                return self.gag(Gag::Surf);
            }
            if self.doing != Some(Gag::Sleep) && (s.mbit() < 0.2 || s.hour.get() < 6) && s.rnd() < 0.2 {
                return self.play_gag(Gag::Sleep);
            }
            // like a pack of cards: every act has its turn, and the guitar comes first and then every few acts
            if self.deck[0].is_empty() {
                let mut rest = [Gag::Walk, Gag::Wave, Gag::Dance, Gag::Code, Gag::Fish, Gag::Juggle, Gag::Moonwalk, Gag::Hop, Gag::Spin, Gag::Trip];
                s.shuffle(&mut rest);
                for (i, g) in rest.into_iter().enumerate() {
                    if matches!(i, 0 | 3 | 6) {
                        self.deck[0].push_back(Gag::Rock);
                    }
                    self.deck[0].push_back(g);
                }
            }
        }
        let g = self.deck[usize::from(suit)].pop_front().unwrap_or(Gag::Walk);
        self.play_gag(g)
    }

    fn play_gag(&mut self, g: Gag) -> Running {
        self.doing = Some(g);
        self.gag(g)
    }

    fn gag(&mut self, g: Gag) -> Running {
        let suit = self.s.suit.get();
        self.run(move |s| async move {
            let s = &*s;
            match g {
                Gag::Walk if suit => dark::walk(s).await,
                Gag::Train if suit => dark::train(s, false).await,
                Gag::Guard => dark::guard(s).await,
                Gag::Drag => dark::drag(s).await,
                Gag::Kata => dark::kata(s).await,
                Gag::Howl => dark::howl(s, 26).await,
                Gag::Roar => dark::roar(s).await,
                Gag::Beast => dark::beast(s).await,
                Gag::Camp => dark::camp(s, false).await,
                Gag::Arrive => tux::arrive(s).await,
                Gag::Walk => tux::walk(s).await,
                Gag::Wave => tux::wave(s).await,
                Gag::Dance => tux::dance(s).await,
                Gag::Sleep => tux::sleep(s).await,
                Gag::Rock => tux::rock(s).await,
                Gag::Code => tux::code(s).await,
                Gag::Fish => tux::fish(s).await,
                Gag::Juggle => tux::juggle(s).await,
                Gag::Moonwalk => tux::moonwalk(s).await,
                Gag::Hop => tux::hop(s).await,
                Gag::Spin => tux::spin(s).await,
                Gag::Trip => tux::trip(s).await,
                Gag::Surf => tux::surf(s).await,
                Gag::Cool => tux::cool(s).await,
                Gag::Train => tux::train(s, None).await,
            }
        })
    }

    fn event(&mut self, n: News) -> Running {
        let suit = self.s.suit.get();
        self.run(move |s| async move {
            let s = &*s;
            match (n, suit) {
                (News::Hello(n), false) => tux::hello(s, &n).await,
                (News::Hello(n), true) => dark::hello(s, &n).await,
                (News::Bye(n), false) => tux::bye(s, &n).await,
                (News::Bye(n), true) => dark::bye(s, &n).await,
                (News::Score(w), false) => tux::score(s, &w).await,
                (News::Score(w), true) => dark::score(s, &w).await,
                (News::Level(n), false) => tux::level_up(s, n).await,
                (News::Level(n), true) => dark::level_up(s, n).await,
                (News::Back, false) => tux::back(s).await,
                (News::Back, true) => dark::back(s).await,
            }
        })
    }

    // -------------------------------------------------------------- by hand

    /// A click on the strip: something else, please.
    pub fn click(&mut self) {
        if self.show.take().is_some() {
            self.sent();
        }
        let s = self.s.clone();
        if s.lost.get() || s.broken() {
            return;
        }
        s.calm();
        s.coming.set(false);
        let g = if s.suit.get() {
            let other: Vec<Gag> = [Gag::Kata, Gag::Roar, Gag::Beast].into_iter().filter(|g| self.doing != Some(*g)).collect();
            s.pick(&other)
        } else if self.doing == Some(Gag::Rock) {
            s.pick(&[Gag::Dance, Gag::Spin, Gag::Hop, Gag::Wave])
        } else {
            Gag::Rock
        };
        self.on = Some(self.play_gag(g));
    }

    /// What was on ends for something somebody pointed at. `false`: not now.
    fn free(&mut self) -> bool {
        if self.show.take().is_some() {
            self.sent();
        }
        if self.s.lost.get() || self.s.broken() || self.s.armed() != self.s.suit.get() {
            return false;
        }
        self.s.calm();
        self.s.coming.set(false);
        self.doing = None;
        true
    }

    /// He goes there.
    pub fn walk(&mut self, x: f64) {
        if self.free() {
            let suit = self.s.suit.get();
            self.on = Some(self.run(move |s| async move { if suit { dark::go_to(&s, x).await } else { tux::go_to(&s, x).await } }));
        }
    }

    /// He sees to the ads that wait, now.
    pub fn zap(&mut self) {
        if !self.s.waiting().is_empty() && self.s.fight.borrow().is_none() && self.free() {
            self.shot = true;
            self.on = Some(self.run(|s| async move { tux::zap(&s).await }));
        }
    }

    /// Plays one act now.
    pub fn play(&mut self, act: &Act) {
        if self.s.lost.get() {
            return;
        }
        self.show = Some(Show { dark: act.dark, play: act.play.clone(), now: Turn::Asked });
        self.sent();
    }

    /// Whatever is on ends here, a fight and the arrival too: by themselves these keep the next one waiting.
    pub fn cut(&mut self) {
        self.s.calm();
        self.s.coming.set(false);
        self.on = None;
    }

    /// Ends the act that was chosen; the real numbers rule again.
    pub fn stop(&mut self) {
        if self.show.take().is_some() {
            self.sent();
            self.s.calm();
            self.end();
        }
    }

    /// Is an act on that was chosen by hand?
    pub fn showing(&self) -> bool {
        self.show.is_some()
    }

    /// Before every frame: is it time for the act that was chosen, or is it over?
    fn direct(&mut self) {
        let Some(show) = &mut self.show else { return };
        let (suit, on) = (self.s.suit.get(), self.on.as_ref().map(|r| r.id));
        match show.now {
            Turn::Asked | Turn::Dressing | Turn::Dressed(_) if suit != show.dark => {
                show.now = Turn::Dressing;
                return;
            }
            Turn::Dressing => {
                show.now = on.map_or(Turn::Asked, Turn::Dressed);
                return;
            }
            Turn::Dressed(id) if on == Some(id) => return,
            Turn::Asked | Turn::Dressed(_) => {}
            Turn::Until(id) if on == Some(id) => return,
            Turn::For(left) if left > 1 => {
                show.now = Turn::For(left - 1);
                return;
            }
            Turn::Until(_) | Turn::For(_) => {
                self.show = None;
                self.sent();
                return;
            }
        }
        // now
        let (play, show_again) = (show.play.clone(), show.now == Turn::Asked);
        self.s.calm();
        self.s.coming.set(false);
        let act = match play {
            Play::Gag(Gag::Train) if suit => {
                self.doing = Some(Gag::Train);
                self.run(|s| async move { dark::train(&s, true).await })
            }
            Play::Gag(g) => self.play_gag(g),
            Play::Train(m) => self.run(move |s| async move { tux::train(&s, Some(m)).await }),
            Play::Fight(b) => self.run(move |s| async move { dark::show(&s, b).await }),
            Play::News(n) => self.event(n),
            Play::Ads(n) => {
                self.wave(n);
                self.run(|s| async move { tux::zap(&s).await })
            }
            Play::Net(_, seconds) => {
                (self.on, self.show.as_mut().expect("it is on").now) = (None, Turn::For(seconds * world::FPS));
                return;
            }
            // it was on already: once more
            Play::Armour if show_again => {
                self.s.suit.set(false);
                self.run(|s| async move { dark::armour(&s, true).await })
            }
            Play::Armour => {
                self.show = None;
                self.sent();
                return;
            }
        };
        if let Some(show) = &mut self.show {
            show.now = Turn::Until(act.id);
        }
        self.on = Some(act);
    }
}

#[cfg(test)]
mod tests;
