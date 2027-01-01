//! What the screen shows and what the keys do. No drawing here (`view`), and no reading of files (`sample`).

use crate::fmt;
use crate::sample::{DeviceRow, NetState, Point, RECENT_S, View};
use crate::scene::Thing;
use crate::scene::paint::Pixels;
use crate::scene::stage::{Size, Stage, guess};
use crate::scene::tiles::Shapes;
use crate::scene::weight::Effects;
use crate::settings::{ENTRIES, Key, Settings};
use crate::theme::{Glyphs, ROUTER, BERSERKER, THEMES, Theme};
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEventKind};
use ratatui::layout::{Position, Rect};
use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Overview,
    Devices,
    History,
    Services,
    Tux,
}

impl Tab {
    pub const ALL: [Tab; 5] = [Tab::Overview, Tab::Devices, Tab::History, Tab::Services, Tab::Tux];

    pub fn words(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Devices => "Devices",
            Tab::History => "History",
            Tab::Services => "Services",
            Tab::Tux => "Tux",
        }
    }

    fn step(self, by: usize) -> Tab {
        Tab::ALL[(self as usize + by) % Tab::ALL.len()]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Number,
    Download,
    Upload,
    Used,
    Signal,
}

impl Sort {
    pub const ALL: [Sort; 5] = [Sort::Number, Sort::Download, Sort::Upload, Sort::Used, Sort::Signal];

    fn next(self) -> Sort {
        Sort::ALL[(self as usize + 1) % Sort::ALL.len()]
    }

    pub fn words(self) -> &'static str {
        match self {
            Sort::Number => "number",
            Sort::Download => "download",
            Sort::Upload => "upload",
            Sort::Used => "used",
            Sort::Signal => "signal",
        }
    }
}

/// (end, length, value): what `graph::Trace` draws.
pub type Series = VecDeque<(f64, f64, Option<f64>)>;

/// The newest numbers, and the last 10 minutes of those the sampler keeps no history of.
#[derive(Default, Clone)]
pub struct Data {
    pub view: Option<View>,
    pub cpu: Series,
    pub temp: Series,
    pub qps: Series,
    pub devices: BTreeMap<u32, VecDeque<Point>>,
}

impl Data {
    fn take(&mut self, v: View) {
        let now = v.mono;
        let dt = self.view.as_ref().map_or(0.0, |old| now - old.mono);
        if dt > 0.0 {
            for (s, value) in [(&mut self.cpu, v.cpu), (&mut self.temp, v.temp.c), (&mut self.qps, v.dns.as_ref().and_then(|d| d.qps))] {
                s.push_back((now, dt, value));
                while s.front().is_some_and(|p| p.0 < now - RECENT_S) {
                    s.pop_front();
                }
            }
        }
        // a number that is free again may go to another device: its past goes with the one that left
        let here = v.devices.as_deref().unwrap_or_default();
        self.devices.retain(|n, _| here.iter().any(|d| d.n == *n));
        for d in here {
            let s = self.devices.entry(d.n).or_default();
            if dt > 0.0 {
                s.push_back(Point { t: now, dt, down: d.down, up: d.up });
            }
            while s.front().is_some_and(|p| p.t < now - RECENT_S) {
                s.pop_front();
            }
        }
        self.view = Some(v);
    }
}

/// How long the screen says what a key did.
const NOTE: Duration = Duration::from_millis(2500);

/// Something on the screen that can be clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hit {
    Tab(Tab),
    Device(u32),
    /// The strip with Tux.
    Strip,
    /// One of the acts in the list.
    Act(usize),
    /// A column's heading: the devices in that order.
    Sort(Sort),
    /// A key in the bottom line.
    Key(KeyCode),
    /// A setting in the panel, and the arrows beside its value (`true`: back).
    Set(Key),
    Turn(Key, bool),
}

/// What the last drawing left behind for the next key or click.
#[derive(Default)]
pub struct Drawn {
    pub hits: Vec<(Rect, Hit)>,
    pub dev_offset: usize,
    /// The furthest the history's table can be scrolled.
    pub table_end: usize,
    /// Where the strip goes.
    pub strip: Option<Rect>,
    /// What lies over everything else.
    pub over: Option<Rect>,
}

pub struct App {
    pub tab: Tab,
    pub set: Settings,
    /// The settings are open, with this one chosen.
    pub panel: Option<Key>,
    pub demo: bool,
    pub help: bool,
    pub table: bool,
    pub table_top: usize,
    /// The chosen device, by its number: it stays chosen when the order changes.
    pub selected: Option<u32>,
    pub mouse: Option<Position>,
    pub tz: rtime::Tz,
    pub drawn: Drawn,
    pub stage: Stage,
    /// The chosen act in the list.
    pub act: usize,
    /// The next key may mean a place on the screen that is not drawn yet: draw first.
    pub behind: bool,
    /// What the last key did, said for a moment.
    note: Option<(String, Instant)>,
    /// The bell is to ring.
    pub ring: bool,
    /// Whether the internet was there when that was known last.
    there: Option<bool>,
    data: Data,
    frozen: Option<Data>,
    pub quit: bool,
}

impl App {
    pub fn new(set: Settings) -> App {
        let mut a = App {
            tab: Tab::ALL[set.get(Key::Start)],
            set,
            panel: None,
            demo: false,
            help: false,
            table: false,
            table_top: 0,
            selected: None,
            mouse: None,
            tz: rtime::Tz::system(),
            drawn: Drawn::default(),
            stage: Stage::new(guess(false, None, "", ""), true, 1),
            act: 0,
            behind: false,
            note: None,
            ring: false,
            there: None,
            data: Data::default(),
            frozen: None,
            quit: false,
        };
        a.apply();
        a
    }

    /// Hands the settings on to whoever keeps something of them.
    pub fn apply(&mut self) {
        let (s, set) = (&mut self.stage, &self.set);
        let before = (s.on, s.off, s.size, s.speech, s.every, s.behind, s.look);
        (s.on, s.off) = (set.is(Key::Tux, "everywhere"), set.is(Key::Tux, "nowhere"));
        s.size = [Size::Small, Size::Medium, Size::Large][set.get(Key::Size)];
        s.speech = set.is(Key::Speech, "on");
        s.every = [1, 2, 3][set.get(Key::Pictures)];
        s.behind = [2, 1, 0][set.get(Key::Behind)];
        s.look.shapes = match set.word(Key::Shapes) {
            "auto" if !s.on_router => Shapes::Finest,
            "finest" => Shapes::Finest,
            "auto" | "smooth" => Shapes::Smooth,
            _ => Shapes::Dots,
        };
        s.look.how = [s.best, Pixels::Picture, Pixels::Octants, Pixels::Quadrants][set.get(Key::Drawing)];
        s.effects([Effects::Strong, Effects::Calm, Effects::Web][set.get(Key::Effects)]);
        s.dress([None, Some(false), Some(true)][set.get(Key::Who)]);
        if before != (s.on, s.off, s.size, s.speech, s.every, s.behind, s.look) {
            s.changed();
        }
        self.behind = true;
    }

    /// The strip for this terminal.
    pub fn stage(&mut self, s: Stage) {
        self.stage = s;
        self.apply();
    }

    pub fn take(&mut self, v: View) {
        self.style();
        if v.net.state != NetState::Unknown {
            let now = Some(matches!(v.net.state, NetState::Online | NetState::Slow));
            self.ring |= self.set.is(Key::Bell, "on") && self.there.is_some() && self.there != now;
            self.there = now;
        }
        self.stage.feed(&v, self.local(v.wall).hour as i32);
        self.data.take(v);
    }

    /// The same for what was before anybody looked: Tux need not catch up on it.
    pub fn remember(&mut self, v: View) {
        self.data.take(v);
    }

    /// What to show: the newest, or what was there when the screen was paused.
    pub fn data(&self) -> &Data {
        self.frozen.as_ref().unwrap_or(&self.data)
    }

    pub fn paused(&self) -> bool {
        self.frozen.is_some()
    }

    pub fn theme(&self) -> Theme {
        THEMES[self.theme_index()].with(&self.set.colours)
    }

    pub fn glyphs(&self) -> Glyphs {
        self.set.glyphs()
    }

    /// Numbers are written the way the settings say from here on.
    pub fn style(&self) {
        fmt::style(self.set.is(Key::Units, "bytes"), self.set.is(Key::Clock, "12 h"));
    }

    fn theme_index(&self) -> usize {
        let berserk = || self.data().view.as_ref().and_then(|v| v.dns.as_ref()).is_some_and(|d| d.berserk_until.is_some());
        self.set.theme().unwrap_or_else(|| if berserk() { BERSERKER } else { ROUTER })
    }

    /// The devices in the chosen order.
    pub fn devices(&self) -> Option<Cow<'_, [DeviceRow]>> {
        let list = self.data().view.as_ref()?.devices.as_deref()?;
        let sort = self.set.sort();
        if sort == Sort::Number {
            return Some(Cow::Borrowed(list));
        }
        let mut v = list.to_vec();
        // stable: equal ones stay in the order of their numbers
        match sort {
            Sort::Number => {}
            Sort::Download => v.sort_by_key(|d| std::cmp::Reverse(d.down)),
            Sort::Upload => v.sort_by_key(|d| std::cmp::Reverse(d.up)),
            Sort::Used => v.sort_by_key(|d| std::cmp::Reverse(d.used_bytes())),
            Sort::Signal => v.sort_by_key(|d| std::cmp::Reverse(d.signal_dbm)),
        }
        Some(Cow::Owned(v))
    }

    /// Unix time to this place's wall clock.
    pub fn local(&self, unix: f64) -> rtime::Civil {
        self.tz.local(unix as i64).civil
    }

    // -------------------------------------------------------------- a word about what a key did

    pub fn say(&mut self, words: impl Into<String>) {
        self.note = Some((words.into(), Instant::now()));
    }

    pub fn note(&self) -> Option<&str> {
        self.note.as_ref().map(|n| n.0.as_str())
    }

    /// Takes the word away when it was there long enough: `true` when it did.
    pub fn forget_note(&mut self) -> bool {
        let old = self.note.as_ref().is_some_and(|n| n.1.elapsed() >= NOTE);
        if old {
            self.note = None;
        }
        old
    }

    /// How long the word stays.
    pub fn note_wait(&self) -> Option<Duration> {
        self.note.as_ref().map(|n| NOTE.saturating_sub(n.1.elapsed()))
    }

    // -------------------------------------------------------------- keys and the mouse

    /// `true`: something may look different now.
    pub fn event(&mut self, e: Event) -> bool {
        // tmux and others may lose the word that the window is back; a key says so too
        if self.stage.away && matches!(e, Event::Key(_)) {
            self.stage.away = false;
            self.stage.away_or_back();
        }
        match e {
            Event::Key(k) if k.kind != KeyEventKind::Release => self.key(k),
            Event::Mouse(m) => {
                let at = Position::new(m.column, m.row);
                match m.kind {
                    MouseEventKind::Down(MouseButton::Left) => self.click(at),
                    MouseEventKind::ScrollDown => self.scroll(1),
                    MouseEventKind::ScrollUp => self.scroll(-1),
                    _ => {}
                }
                self.mouse = Some(at);
                true
            }
            Event::Resize(..) => {
                self.mouse = None;
                true
            }
            // a tiling screen or a browser in front: he goes on, but costs less
            Event::FocusLost | Event::FocusGained => {
                self.stage.away = e == Event::FocusLost;
                self.stage.away_or_back();
                false
            }
            _ => false,
        }
    }

    fn key(&mut self, k: KeyEvent) -> bool {
        if k.modifiers.contains(KeyModifiers::CONTROL) {
            self.quit |= matches!(k.code, KeyCode::Char('c' | 'd'));
            return self.quit;
        }
        if self.help {
            // any key closes it; q still quits
            self.help = false;
            self.quit = k.code == KeyCode::Char('q');
            return true;
        }
        if let Some(at) = self.panel {
            return self.panel_key(at, k.code);
        }
        self.press(k.code)
    }

    // -------------------------------------------------------------- the settings

    fn panel_key(&mut self, at: Key, k: KeyCode) -> bool {
        match k {
            KeyCode::Char('q' | 'Q') => self.quit = true,
            KeyCode::Esc | KeyCode::Char('o' | ',') => self.panel = None,
            KeyCode::Down | KeyCode::Char('j') | KeyCode::Tab => self.panel_move(at, 1),
            KeyCode::Up | KeyCode::Char('k') | KeyCode::BackTab => self.panel_move(at, -1),
            KeyCode::PageDown => self.panel_move(at, 8),
            KeyCode::PageUp => self.panel_move(at, -8),
            KeyCode::Home => self.panel_move(at, isize::MIN / 2),
            KeyCode::End => self.panel_move(at, isize::MAX / 2),
            KeyCode::Right | KeyCode::Char('l' | ' ') | KeyCode::Enter => self.turn(at, false),
            KeyCode::Left | KeyCode::Char('h') => self.turn(at, true),
            KeyCode::Char('r') | KeyCode::Backspace | KeyCode::Delete => self.change(at, ENTRIES[at as usize].usual),
            KeyCode::Char('R') => {
                self.set.reset();
                self.apply();
                self.say("All settings as they were at first");
            }
            _ => return false,
        }
        true
    }

    fn panel_move(&mut self, at: Key, by: isize) {
        self.panel = Some(ENTRIES[(at as usize).saturating_add_signed(by).min(ENTRIES.len() - 1)].key);
    }

    fn turn(&mut self, k: Key, back: bool) {
        self.set.turn(k, back);
        self.apply();
    }

    fn change(&mut self, k: Key, to: usize) {
        self.set.put(k, to);
        self.apply();
    }

    /// `false`: this key means nothing here.
    fn press(&mut self, k: KeyCode) -> bool {
        let list = matches!(self.tab, Tab::Overview | Tab::Devices);
        match k {
            KeyCode::Char('q' | 'Q') => self.quit = true,
            KeyCode::Char('?') | KeyCode::F(1) => self.help = true,
            KeyCode::Char('o' | ',') | KeyCode::F(2) => self.panel = Some(if self.tab == Tab::Tux { Key::Tux } else { Key::Theme }),
            KeyCode::Char(c @ '1'..='5') => self.open(Tab::ALL[c as usize - '1' as usize]),
            KeyCode::Left | KeyCode::Char('h') if self.tab == Tab::Tux => self.beside(false),
            KeyCode::Right | KeyCode::Char('l') if self.tab == Tab::Tux => self.beside(true),
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => self.open(self.tab.step(1)),
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => self.open(self.tab.step(Tab::ALL.len() - 1)),
            KeyCode::Down | KeyCode::Char('j') => self.scroll(1),
            KeyCode::Up | KeyCode::Char('k') => self.scroll(-1),
            KeyCode::PageDown => self.scroll(10),
            KeyCode::PageUp => self.scroll(-10),
            KeyCode::Home => self.scroll(isize::MIN / 2),
            KeyCode::End => self.scroll(isize::MAX / 2),
            KeyCode::Char('t') => {
                self.change(Key::Theme, (self.theme_index() + 1) % THEMES.len() + 1);
                self.say(format!("Theme: {}", self.theme().name));
            }
            KeyCode::Char('i') => {
                self.turn(Key::Icons, false);
                self.say(match self.glyphs() {
                    Glyphs::Nerd => "Icons on",
                    Glyphs::Unicode => "Icons off",
                    Glyphs::Ascii => "Plain ASCII",
                });
            }
            KeyCode::Char('p' | ' ') if self.paused() => self.go_on(),
            KeyCode::Char('p' | ' ') => self.frozen = Some(self.data.clone()),
            KeyCode::Char('s') if list => self.order(self.set.sort().next()),
            KeyCode::Char('v') if self.tab == Tab::History => (self.table, self.table_top) = (!self.table, 0),
            KeyCode::Char('+' | '=') => self.zoom(false),
            KeyCode::Char('-' | '_') => self.zoom(true),
            KeyCode::Char('w') => {
                if !self.stage.off {
                    self.change(Key::Tux, usize::from(self.stage.on));
                }
                self.say(match (self.stage.on, self.stage.off, self.tab) {
                    (_, true, _) => "Tux is switched off: o for the settings",
                    (true, _, Tab::Tux) => "Tux is on the other pages too",
                    (false, _, Tab::Tux) => "Tux is only on this page now",
                    (true, ..) => "Tux is back",
                    (false, ..) => "Tux is only on page 5 now",
                });
            }
            KeyCode::Char('a') => self.another(),
            KeyCode::Enter if self.tab == Tab::Tux => self.play(self.act),
            KeyCode::Enter if self.tab == Tab::Overview => self.open(Tab::Devices),
            // one step back: the act, the chosen device, the page
            KeyCode::Esc => {
                if self.stage.stop() {
                    self.say("Stopped");
                } else if self.selected.take().is_none() {
                    self.open(Tab::Overview);
                }
            }
            _ => return false,
        }
        true
    }

    fn open(&mut self, t: Tab) {
        self.behind |= self.tab != t;
        self.tab = t;
    }

    fn go_on(&mut self) {
        self.frozen = None;
    }

    /// Plays an act. A paused screen goes on: nobody would see it otherwise.
    fn play(&mut self, i: usize) {
        self.go_on();
        self.act = i;
        self.stage.play(i);
    }

    fn another(&mut self) {
        self.go_on();
        self.stage.click();
    }

    fn order(&mut self, s: Sort) {
        self.change(Key::Sort, s as usize);
        self.say(format!("Devices by {}", s.words()));
    }

    /// A closer look: less time in the graphs, or a bigger Tux.
    fn zoom(&mut self, out: bool) {
        let k = match self.tab {
            Tab::Tux => Key::Size,
            Tab::History => Key::Day,
            _ => Key::Live,
        };
        // the sizes go up, the times down
        let more = out != (k == Key::Size);
        let to = if more { (self.set.get(k) + 1).min(ENTRIES[k as usize].choices.len() - 1) } else { self.set.get(k).saturating_sub(1) };
        self.change(k, to);
        self.table_top = 0;
        let word = self.set.word(k);
        self.say(match k {
            Key::Size => format!("Tux: {word}"),
            Key::Day => format!("Graph: last {word}"),
            _ => format!("Graphs: last {word}"),
        });
    }

    /// The act in the next column of the list, as near as there is one to the same height.
    fn beside(&mut self, right: bool) {
        let acts = || self.drawn.hits.iter().filter_map(|(r, h)| if let Hit::Act(i) = h { Some((*r, *i)) } else { None });
        let Some(now) = acts().find(|a| a.1 == self.act).map(|a| a.0) else { return };
        let next = acts().filter(|(r, _)| if right { r.x > now.x } else { r.x < now.x }).min_by_key(|(r, _)| (r.x.abs_diff(now.x), r.y.abs_diff(now.y)));
        // a list of several pages goes on where this one ends
        let page = if right { acts().map(|a| a.1 + 1).max().filter(|i| *i < self.stage.list().count()) } else { acts().filter_map(|a| a.1.checked_sub(1)).min().filter(|i| acts().all(|a| a.1 > *i)) };
        if let Some(i) = next.map(|n| n.1).or(page) {
            self.act = i;
            self.behind = true;
        }
    }

    fn scroll(&mut self, by: isize) {
        if let Some(at) = self.panel {
            return self.panel_move(at, by);
        }
        match self.tab {
            Tab::Overview | Tab::Devices => {
                let Some(list) = self.devices().filter(|l| !l.is_empty()) else { return };
                let now = self.selected.and_then(|n| list.iter().position(|d| d.n == n));
                // the devices' own page always shows one, the first if none was chosen; on the overview the first key
                // only shows where the mark is
                let now = now.or((self.tab == Tab::Devices).then_some(0));
                let i = now.map_or(0, |i| i.saturating_add_signed(by).min(list.len() - 1));
                self.selected = Some(list[i].n);
            }
            Tab::Tux => {
                self.act = self.act.saturating_add_signed(by).min(self.stage.list().count() - 1);
                self.behind = true;
            }
            Tab::History if self.table => self.table_top = self.table_top.min(self.drawn.table_end).saturating_add_signed(by).min(self.drawn.table_end),
            _ => {}
        }
    }

    fn click(&mut self, at: Position) {
        if std::mem::take(&mut self.help) {
            // it only closes the help: what lies under it was not meant
            return;
        }
        let mut hits = self.drawn.hits.iter().filter(|(r, _)| r.contains(at)).map(|h| h.1);
        if self.panel.is_some() {
            match hits.find(|h| matches!(h, Hit::Set(_) | Hit::Turn(..))) {
                Some(Hit::Set(k)) => self.panel = Some(k),
                Some(Hit::Turn(k, back)) => {
                    self.panel = Some(k);
                    self.turn(k, back);
                }
                _ if self.drawn.over.is_some_and(|r| r.contains(at)) => {}
                _ => self.panel = None,
            }
            return;
        }
        match hits.next() {
            Some(Hit::Tab(t)) => self.open(t),
            Some(Hit::Device(n)) => {
                self.selected = Some(n);
                self.tab = Tab::Devices;
            }
            Some(Hit::Strip) => self.touch(self.stage.thing(at.x, at.y)),
            Some(Hit::Act(i)) => self.play(i),
            Some(Hit::Sort(s)) => self.order(s),
            Some(Hit::Key(k)) => {
                self.press(k);
            }
            None | Some(Hit::Set(_) | Hit::Turn(..)) => {}
        }
    }

    /// Somebody clicked on something in the strip.
    fn touch(&mut self, what: Option<Thing>) {
        match what {
            Some(Thing::Router) => self.open(Tab::Services),
            Some(Thing::Server) => self.open(Tab::History),
            Some(Thing::More) => self.open(Tab::Devices),
            Some(Thing::Device(n)) => {
                self.selected = Some(n);
                self.open(Tab::Devices);
            }
            Some(Thing::Ads) => {
                self.go_on();
                self.stage.zap();
            }
            Some(Thing::Ground(x)) => {
                self.go_on();
                self.stage.walk(x);
            }
            Some(Thing::Tux) | None => self.another(),
        }
    }

    /// What a click on the strip would do, where the mouse is.
    pub fn hint(&self) -> Option<(Position, String)> {
        let at = self.mouse.filter(|_| !self.help && self.panel.is_none())?;
        let words = match self.stage.thing(at.x, at.y)? {
            Thing::Router => "the router's services".into(),
            Thing::Server => "the last hours".into(),
            Thing::Device(n) => format!("device {n}"),
            Thing::More => "all devices".into(),
            Thing::Ads => "zap them".into(),
            // he follows a click, but a label under the mouse wherever it goes is a nuisance
            Thing::Tux | Thing::Ground(_) => return None,
        };
        Some((at, words))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sample::tests::view;

    fn press(a: &mut App, c: KeyCode) -> bool {
        a.event(Event::Key(KeyEvent::new(c, KeyModifiers::NONE)))
    }

    #[test]
    fn keys_move_between_the_tabs() {
        let mut a = App::new(Settings::default());
        press(&mut a, KeyCode::Tab);
        assert_eq!(a.tab, Tab::Devices);
        press(&mut a, KeyCode::BackTab);
        press(&mut a, KeyCode::Left);
        assert_eq!(a.tab, Tab::Tux);
        press(&mut a, KeyCode::Left);
        assert_eq!(a.tab, Tab::Tux, "there the arrows move in the list");
        press(&mut a, KeyCode::Tab);
        assert_eq!(a.tab, Tab::Overview);
        press(&mut a, KeyCode::Char('4'));
        assert_eq!(a.tab, Tab::Services);
        press(&mut a, KeyCode::Char('3'));
        assert_eq!(a.tab, Tab::History);
        assert!(!press(&mut a, KeyCode::Char('z')), "an unknown key redraws nothing");
    }

    #[test]
    fn ways_to_quit() {
        for (c, m) in [(KeyCode::Char('q'), KeyModifiers::NONE), (KeyCode::Char('c'), KeyModifiers::CONTROL), (KeyCode::Char('d'), KeyModifiers::CONTROL)] {
            for help in [false, true] {
                let mut a = App::new(Settings::default());
                a.help = help;
                a.event(Event::Key(KeyEvent::new(c, m)));
                assert!(a.quit, "{c:?} {m:?} help {help}");
            }
        }
    }

    #[test]
    fn a_paused_screen_stands_still_and_loses_nothing() {
        let mut a = App::new(Settings::default());
        a.take(view(1.0));
        press(&mut a, KeyCode::Char('p'));
        a.take(view(2.0));
        a.take(view(3.0));
        assert_eq!(a.data().view.as_ref().unwrap().mono, 1.0);
        press(&mut a, KeyCode::Char('p'));
        assert_eq!(a.data().view.as_ref().unwrap().mono, 3.0);
        assert_eq!(a.data().cpu.len(), 2, "what happened during the pause is there");
    }

    #[test]
    fn berserk_mode_brings_its_theme_until_one_is_chosen() {
        let mut a = App::new(Settings::default());
        let mut v = view(1.0);
        a.take(v.clone());
        assert_eq!(a.theme().name, "router");
        v.dns.as_mut().unwrap().berserk_until = Some(2);
        a.take(v);
        assert_eq!(a.theme().name, "berserker");
        press(&mut a, KeyCode::Char('t'));
        assert_eq!(a.theme().name, "paper");
    }

    #[test]
    fn the_chosen_device_stays_chosen() {
        let mut a = App::new(Settings::default());
        a.take(view(1.0));
        a.tab = Tab::Devices;
        let order = |a: &App| a.devices().unwrap().iter().map(|d| d.n).collect::<Vec<_>>();
        assert_eq!(order(&a), [1, 2, 3]);
        a.tab = Tab::Overview;
        press(&mut a, KeyCode::Down);
        assert_eq!(a.selected, Some(1), "the first key shows where the mark is");
        press(&mut a, KeyCode::Enter);
        assert_eq!((a.tab, a.selected), (Tab::Devices, Some(1)));
        press(&mut a, KeyCode::Esc);
        assert_eq!((a.tab, a.selected), (Tab::Devices, None));
        press(&mut a, KeyCode::Down);
        assert_eq!(a.selected, Some(2), "the first one was on the screen already");
        press(&mut a, KeyCode::Char('s'));
        assert_eq!(order(&a), [3, 1, 2], "by download, the unknown last");
        assert_eq!(a.selected, Some(2));
        press(&mut a, KeyCode::Up);
        assert_eq!(a.selected, Some(1));
        press(&mut a, KeyCode::End);
        assert_eq!(a.selected, Some(2));
        press(&mut a, KeyCode::Home);
        assert_eq!(a.selected, Some(3));
    }

    #[test]
    fn acts_are_chosen_played_and_stopped() {
        let mut a = App::new(Settings::default());
        a.take(view(1.0));
        a.tab = Tab::Tux;
        press(&mut a, KeyCode::Down);
        press(&mut a, KeyCode::Enter);
        assert_eq!((a.act, a.stage.playing()), (1, Some((1, "Rocks"))));
        press(&mut a, KeyCode::Esc);
        assert_eq!(a.stage.playing(), None);
        press(&mut a, KeyCode::End);
        press(&mut a, KeyCode::Down);
        press(&mut a, KeyCode::Enter);
        assert!(a.act > 50 && a.stage.playing().is_some());
        press(&mut a, KeyCode::Char('w'));
        assert!(!a.stage.on);
        press(&mut a, KeyCode::Char('w'));
        assert!(a.stage.on);
        a.set.lend(Key::Tux, 2);
        a.apply();
        press(&mut a, KeyCode::Char('w'));
        assert!(!a.stage.on && a.stage.off, "off is off");
    }

    #[test]
    fn an_act_ends_the_pause() {
        for (tab, key) in [(Tab::Tux, KeyCode::Enter), (Tab::Overview, KeyCode::Char('a'))] {
            let mut a = App::new(Settings::default());
            a.take(view(1.0));
            a.tab = tab;
            press(&mut a, KeyCode::Char(' '));
            assert!(a.paused());
            press(&mut a, key);
            assert!(!a.paused(), "nothing would move otherwise");
        }
    }

    #[test]
    fn keys_say_what_they_did_and_do_nothing_where_they_mean_nothing() {
        let mut a = App::new(Settings::default());
        a.take(view(1.0));
        for (key, words) in [('t', "Theme: berserker"), ('i', "Icons off"), ('s', "Devices by download"), ('-', "Graphs: last 10 min"), ('w', "Tux is only on page 5 now")] {
            assert!(press(&mut a, KeyCode::Char(key)));
            assert_eq!(a.note(), Some(words));
        }
        assert!(!a.forget_note() && a.note_wait().is_some_and(|w| w > Duration::ZERO));
        assert!(!press(&mut a, KeyCode::Char('v')), "there is no table here");
        a.tab = Tab::Services;
        assert!(!press(&mut a, KeyCode::Char('s')) && a.set.sort() == Sort::Download);
        press(&mut a, KeyCode::Esc);
        assert_eq!(a.tab, Tab::Overview);
    }

    #[test]
    fn a_device_that_left_takes_its_past_with_it() {
        let mut a = App::new(Settings::default());
        a.take(view(1.0));
        a.take(view(2.0));
        assert_eq!(a.data().devices[&2].len(), 1);
        let mut v = view(3.0);
        v.devices.as_mut().unwrap().retain(|d| d.n != 2);
        a.take(v);
        assert!(!a.data().devices.contains_key(&2));
    }

    #[test]
    fn settings_by_key_and_by_mouse() {
        let mut a = App::new(Settings::default());
        a.take(view(1.0));
        press(&mut a, KeyCode::Char('o'));
        assert_eq!(a.panel, Some(Key::Theme));
        for (key, k, word) in [(KeyCode::Right, Key::Theme, "router"), (KeyCode::Left, Key::Theme, "auto"), (KeyCode::Left, Key::Theme, "contrast"), (KeyCode::Char('r'), Key::Theme, "auto")] {
            press(&mut a, key);
            assert_eq!(a.set.word(k), word);
        }
        (0..4).for_each(|_| {
            press(&mut a, KeyCode::Down);
        });
        press(&mut a, KeyCode::Enter);
        assert_eq!((a.panel, a.set.word(Key::Units)), (Some(Key::Units), "bytes"));
        press(&mut a, KeyCode::End);
        press(&mut a, KeyCode::Down);
        assert_eq!(a.panel, Some(Key::Drawing));
        press(&mut a, KeyCode::Char('R'));
        assert_eq!(a.set.word(Key::Units), "bits");
        assert_eq!(a.tab, Tab::Overview, "keys mean nothing else here");
        press(&mut a, KeyCode::Esc);
        assert_eq!(a.panel, None);
        // the mouse: an arrow, a row, beside it
        press(&mut a, KeyCode::Char(','));
        let r = |y| Rect::new(10, y, 5, 1);
        a.drawn.hits = vec![(Rect::new(0, 0, 80, 1), Hit::Tab(Tab::Tux)), (r(5), Hit::Turn(Key::Bell, false)), (r(6), Hit::Set(Key::Clock))];
        a.drawn.over = Some(Rect::new(5, 4, 20, 5));
        a.click(Position::new(12, 5));
        assert_eq!((a.panel, a.set.word(Key::Bell)), (Some(Key::Bell), "on"));
        a.click(Position::new(12, 6));
        assert_eq!((a.panel, a.set.word(Key::Clock)), (Some(Key::Clock), "24 h"));
        a.click(Position::new(6, 7));
        assert!(a.panel.is_some());
        a.click(Position::new(3, 0));
        assert_eq!((a.panel, a.tab), (None, Tab::Overview), "it only closes the panel");
        press(&mut a, KeyCode::Char('o'));
        press(&mut a, KeyCode::Char('q'));
        assert!(a.quit);
    }

    #[test]
    fn the_bell_rings_when_the_line_goes_and_when_it_is_back() {
        for on in [false, true] {
            let mut a = App::new(Settings::default());
            a.set.lend(Key::Bell, usize::from(on));
            let mut rang = Vec::new();
            for (i, state) in [NetState::Online, NetState::Slow, NetState::Offline, NetState::NoUplink, NetState::Unknown, NetState::Online, NetState::Offline, NetState::Online].into_iter().enumerate() {
                let mut v = view(i as f64);
                v.net.state = state;
                a.take(v);
                if std::mem::take(&mut a.ring) {
                    rang.push(i);
                }
            }
            assert_eq!(rang, if on { vec![2, 5, 6, 7] } else { vec![] }, "not known is no news");
        }
    }

    #[test]
    fn finest_shapes_here_and_smooth_ones_on_the_router() {
        let mut a = App::new(Settings::default());
        assert_eq!(a.stage.look.shapes, Shapes::Finest);
        a.stage.on_router = true;
        a.apply();
        assert_eq!(a.stage.look.shapes, Shapes::Smooth);
        for (word, shapes) in [("finest", Shapes::Finest), ("smooth", Shapes::Smooth), ("pixels", Shapes::Dots)] {
            a.set.set("tux.shapes", word).unwrap();
            a.apply();
            assert_eq!(a.stage.look.shapes, shapes, "what is chosen counts");
        }
    }

    #[test]
    fn a_key_brings_him_back_when_the_terminal_does_not_say_so() {
        let mut a = App::new(Settings::default());
        a.event(Event::FocusLost);
        assert!(a.stage.away);
        a.event(Event::FocusGained);
        assert!(!a.stage.away);
        a.event(Event::FocusLost);
        press(&mut a, KeyCode::Tab);
        assert!(!a.stage.away && a.tab == Tab::Devices, "and the key does what it always does");
    }

    #[test]
    fn things_in_the_strip_do_what_the_hint_says() {
        let mut a = App::new(Settings::default());
        a.take(view(1.0));
        for (what, tab, chosen) in [(Thing::Router, Tab::Services, None), (Thing::Server, Tab::History, None), (Thing::Device(3), Tab::Devices, Some(3)), (Thing::Tux, Tab::Overview, None), (Thing::Ground(150.0), Tab::Overview, None), (Thing::Ads, Tab::Overview, None)] {
            (a.tab, a.selected) = (Tab::Overview, None);
            a.touch(Some(what));
            assert_eq!((a.tab, a.selected), (tab, chosen), "{what:?}");
        }
        assert!(!a.stage.broken());
    }
}
