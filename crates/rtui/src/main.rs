//! rtui: the UNO Q router's dashboard in the terminal, for checking it over SSH. The same numbers as
//! the web dashboard (rdash), read straight from the status files in /run (docs/status-files.md).
//! Read-only, no login, no names and no addresses.
//!
//! `status` reads and `sample` counts, on one computer or on two (`remote`), `app` keeps what is shown and what the keys do, `view` draws it.

mod app;
mod demo;
mod fmt;
mod graph;
mod remote;
mod sample;
mod scene;
mod settings;
mod status;
mod term;
mod text;
mod theme;
mod view;

use app::App;
use demo::Demo;
use ratatui::buffer::Buffer;
use remote::{Link, State};
use sample::Sampler;
use scene::kitty;
use scene::paint::Pixels;
use scene::stage::{Stage, guess};
use status::Paths;
use ratatui::crossterm::event::{Event, KeyCode, KeyModifiers};
use ratatui::crossterm::terminal::window_size;
use settings::{Key, Settings};
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use theme::{Glyphs, TERMINAL};

const USAGE: &str = "usage: rtui                 live dashboard (? shows the keys, o the settings, q quits)
       rtui --once          print the numbers as plain text and exit
       rtui --demo          an invented router, to see what it looks like
       rtui --ssh HOST      runs here, for the router HOST: only the numbers come over ssh, and the
                            router has next to nothing to do (needs rtui in ~/bin there, and an ssh key
                            to connect again by itself: a password can only be typed at the start)
       rtui --feed          the router's side of --ssh: writes the numbers down as they come
  --ssh-config FILE         ssh reads this file instead of ~/.ssh/config (with --ssh)
  --theme NAME              auto (router, and berserker while Berserk mode is on), router, berserker,
                            paper (light), terminal (its own 16 colours), nord, gruvbox, dracula,
                            mocha, tokyo or contrast
  --no-icons                for a font without Nerd Font icons
  --ascii                   nothing but ASCII
  --strip HOW               how Tux is shown: auto, picture (Kitty graphics), octants, blocks or off
  --no-mouse                leave the mouse to the terminal
  --interval MS             refresh every MS ms (200 to 10000, default 1000)
  --set KEY=VALUE           any setting, by its name in the settings file
  --config FILE             another settings file than ~/.config/rtui/settings
  --defaults                without a settings file
  --version
Options are for this time only; what is changed with o is kept in the settings file.";

/// Drawing more often than this is not seen, only sent.
const FRAME: Duration = Duration::from_millis(40);
/// Every terminal answers at once, but the way there may be long. What comes later is not lost (`Late`).
const ANSWER: Duration = Duration::from_millis(800);

struct Options {
    once: bool,
    demo: bool,
    feed: bool,
    /// The router is another computer.
    ssh: Option<String>,
    ssh_config: Option<PathBuf>,
    set: Settings,
    /// What is wrong in the settings file.
    wrong: Vec<String>,
}

/// `Err`: what to say instead of running, and whether it is an error. `file`: the usual settings file.
fn options(args: impl Iterator<Item = String>, term: &str, file: Option<PathBuf>) -> Result<Options, (String, bool)> {
    let bad = |e: &str| (format!("rtui: {e}\n{USAGE}"), true);
    let args: Vec<String> = args.collect();
    // the file first, whatever the order: an option counts more
    let file = if args.iter().any(|a| a == "--defaults") {
        None
    } else if let Some(i) = args.iter().position(|a| a == "--config") {
        Some(PathBuf::from(args.get(i + 1).ok_or_else(|| bad("--config wants a file"))?))
    } else {
        file
    };
    let (set, wrong) = Settings::load(file);
    let mut o = Options { once: false, demo: false, feed: false, ssh: None, ssh_config: None, set, wrong };
    if poor(term) {
        o.set.lend(Key::Theme, TERMINAL + 1);
        o.set.lend(Key::Icons, 2);
    }
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--once" => o.once = true,
            "--demo" => o.demo = true,
            "--feed" => o.feed = true,
            "--ssh" => o.ssh = Some(it.next().and_then(|h| remote::host(&h)).ok_or_else(|| bad("--ssh wants a host, like arduino@10.42.0.1"))?),
            "--ssh-config" => o.ssh_config = Some(it.next().filter(|f| !f.is_empty()).map(PathBuf::from).ok_or_else(|| bad("--ssh-config wants a file"))?),
            "--defaults" => {}
            "--config" => drop(it.next()),
            "--no-mouse" => o.set.lend(Key::Mouse, 1),
            "--no-icons" => o.set.lend(Key::Icons, 1),
            "--ascii" => o.set.lend(Key::Icons, 2),
            "--theme" => o.set.set("theme", &it.next().unwrap_or_default()).map_err(|e| bad(&format!("--{e}")))?,
            "--strip" => match it.next().unwrap_or_default().as_str() {
                "off" => o.set.lend(Key::Tux, 2),
                how => o.set.set("tux.drawing", how).map_err(|_| bad("--strip wants one of: auto, picture, octants, blocks, off"))?,
            },
            "--set" => {
                let words = it.next().unwrap_or_default();
                let (name, value) = words.split_once('=').ok_or_else(|| bad("--set wants KEY=VALUE"))?;
                o.set.set(name, value).map_err(|e| bad(&format!("--set: {e}")))?;
            }
            "--interval" => {
                let ms = it.next().and_then(|s| s.parse::<u64>().ok()).filter(|ms| (200..=10_000).contains(ms));
                o.set.interval = Some(Duration::from_millis(ms.ok_or_else(|| bad("--interval wants a number of milliseconds, 200 to 10000"))?));
            }
            "--version" => return Err((format!("rtui {}", env!("CARGO_PKG_VERSION")), false)),
            "-h" | "--help" => return Err((USAGE.into(), false)),
            other => return Err(bad(&format!("unknown option '{other}'"))),
        }
    }
    if o.ssh.is_some() && (o.demo || o.feed) {
        return Err(bad("--ssh goes with neither --demo nor --feed"));
    }
    // the settings file may name the router
    if !o.demo && !o.feed && o.ssh.is_none() {
        o.ssh = o.set.router.clone();
    }
    Ok(o)
}

/// The Linux console and old terminals: 16 colours and hardly a font.
fn poor(term: &str) -> bool {
    matches!(term, "linux" | "dumb" | "ansi") || term.starts_with("vt")
}

fn main() -> ExitCode {
    let o = match options(std::env::args().skip(1), &std::env::var("TERM").unwrap_or_default(), settings::usual_file()) {
        Ok(o) => o,
        Err((words, false)) => {
            println!("{words}");
            return ExitCode::SUCCESS;
        }
        Err((words, true)) => {
            eprintln!("{words}");
            return ExitCode::from(2);
        }
    };
    match if o.feed { feed(&o) } else if o.once { once(&o) } else { run(o) } {
        Ok(()) => ExitCode::SUCCESS,
        // `rtui --once | head -1`: the reader has seen enough
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rtui: {e}");
            ExitCode::FAILURE
        }
    }
}

/// The router's side of `--ssh`.
fn feed(o: &Options) -> io::Result<()> {
    let mut demo = if o.demo { Some(Demo::new()?) } else { None };
    let paths = demo.as_ref().map_or_else(Paths::from_env, Demo::paths);
    remote::feed(paths, o.set.interval(), |mono| demo.as_mut().map_or(Ok(()), |d| d.step(mono)))
}

/// Where the numbers come from.
enum From {
    /// This computer is the router.
    Files,
    /// Has to be moved on before each look.
    Demo(Demo),
    Link(Box<Link>),
}

struct Source {
    sampler: Sampler,
    from: From,
    start: Instant,
    /// Seconds the demo already had before `start`.
    before: f64,
    state: State,
}

impl Source {
    fn new(o: &Options) -> io::Result<Source> {
        let (from, sampler) = if let Some(host) = &o.ssh {
            (From::Link(Box::new(Link::new(host, o.ssh_config.as_deref(), o.set.interval())?)), Sampler::remote())
        } else if o.demo {
            let demo = Demo::new()?;
            let paths = demo.paths();
            (From::Demo(demo), Sampler::new(paths))
        } else {
            (From::Files, Sampler::new(Paths::from_env()))
        };
        Ok(Source { sampler, from, start: Instant::now(), before: 0.0, state: State::Fine })
    }

    /// What is new, if there is something. `due`: it is time for a look; what comes from elsewhere comes when it likes.
    fn tick(&mut self, due: bool) -> io::Result<Option<sample::View>> {
        let mono = self.before + self.start.elapsed().as_secs_f64();
        match &mut self.from {
            From::Link(l) => {
                let mut new = false;
                while let Some((look, anew)) = l.take(mono) {
                    if anew {
                        self.sampler.anew();
                    }
                    self.sampler.take(look);
                    new = true;
                }
                let state = l.state();
                new |= state != self.state;
                self.state = state;
                return Ok(new.then(|| self.view()));
            }
            _ if !due => return Ok(None),
            From::Demo(d) => d.step(mono)?,
            From::Files => {}
        }
        self.sampler.tick(mono, wall());
        Ok(Some(self.view()))
    }

    fn view(&self) -> sample::View {
        let mut v = self.sampler.view();
        if let State::Lost(why) = &self.state {
            v.lost(why);
        }
        v
    }

    /// How long until it is worth looking for something new, besides the interval.
    fn wait(&self) -> Option<Duration> {
        if let From::Link(l) = &self.from { Some(l.wait()) } else { None }
    }

    /// The interval was changed.
    fn every(&mut self, t: Duration) {
        if let From::Link(l) = &mut self.from {
            l.every(t);
        }
    }

    /// A day the demo has behind it: the line in steps of five minutes, the last hours by the minute, then ten minutes
    /// of everything.
    fn warm_up(&mut self, app: &mut App, stop: impl Fn() -> bool) -> io::Result<()> {
        let From::Demo(d) = &mut self.from else { return Ok(()) };
        let (day, now) = (86_400.0, wall());
        let mut t = 0.0;
        while t < day && !stop() {
            let close = t >= day - 600.0;
            if close { d.step(t)? } else { d.step_line(t)? };
            self.sampler.tick(t, now - (day - t));
            if close {
                app.remember(self.sampler.view());
            }
            t += if close { 3.0 } else if t < day - 6.0 * 3600.0 { 300.0 } else { 60.0 };
        }
        (self.before, self.start) = (day, Instant::now());
        Ok(())
    }
}

fn once(o: &Options) -> io::Result<()> {
    // Two reads a short moment apart: a rate needs two.
    let mut s = Source::new(o)?;
    let first = s.tick(true)?;
    let mut last = None;
    std::thread::sleep(o.set.interval().min(Duration::from_secs(1)));
    while last.is_none() {
        last = s.tick(true)?;
        if let State::Lost(why) = &s.state {
            return Err(io::Error::other(why.clone()));
        }
        std::thread::sleep(if last.is_none() { Duration::from_millis(20) } else { Duration::ZERO });
    }
    let Some(v) = last.or(first) else { return Ok(()) };
    o.wrong.iter().for_each(|w| eprintln!("rtui: settings, {w}"));
    fmt::style(o.set.is(Key::Units, "bytes"), o.set.is(Key::Clock, "12 h"));
    io::stdout().write_all(text::snapshot(&v).as_bytes())
}

/// How big a cell is, in pixels, where the terminal tells the system (ssh passes it on); it changes with the font.
fn cell_size() -> Option<(u16, u16)> {
    let s = window_size().ok()?;
    (s.width >= s.columns && s.height >= s.rows && s.columns > 0 && s.rows > 0).then(|| (s.width / s.columns, s.height / s.rows))
}

/// The answer about pictures when it took longer than `ANSWER`: then it comes in like keys that somebody presses, and
/// must not do what those keys do.
#[derive(Default)]
struct Late {
    words: Option<(String, Instant)>,
}

#[derive(Debug, PartialEq)]
enum Heard {
    /// Really from the keyboard, or the mouse, or a new size.
    Event,
    /// A piece of an answer.
    Piece,
    /// The last one: this terminal can show pictures.
    Pictures,
}

impl Late {
    fn hear(&mut self, e: &Event) -> Heard {
        let Event::Key(k) = e else { return Heard::Event };
        let alt = k.modifiers.contains(KeyModifiers::ALT);
        // ESC _ begins it and ESC \ ends it, which are Alt and a key for whoever reads keys
        if alt && k.code == KeyCode::Char('_') {
            self.words = Some((String::new(), Instant::now()));
            return Heard::Piece;
        }
        let Some((words, since)) = &mut self.words else { return Heard::Event };
        if since.elapsed() > Duration::from_secs(1) || words.len() > 100 {
            self.words = None;
            return Heard::Event;
        }
        match k.code {
            KeyCode::Char('\\') if alt => {
                let yes = kitty::answer(format!("\x1b_{words}\x1b\\").as_bytes()).0;
                self.words = None;
                if yes { Heard::Pictures } else { Heard::Piece }
            }
            KeyCode::Char(c) => {
                words.push(c);
                Heard::Piece
            }
            _ => Heard::Event,
        }
    }
}

/// The strip, shown the best way there is: the terminal is asked whether it can show pictures.
fn stage(set: &Settings, screen: &term::Screen) -> io::Result<Stage> {
    let env = |name| std::env::var(name).unwrap_or_default();
    let term = env("TERM");
    let asked = !set.is(Key::Tux, "nowhere") && !matches!(term.as_str(), "linux" | "dumb");
    let got = if asked { screen.ask(kitty::ASK, kitty::answered, ANSWER)? } else { Vec::new() };
    let (pictures, cell) = kitty::answer(&got);
    let look = guess(pictures, cell.or_else(cell_size), &term, &env("TERM_PROGRAM"));
    let seed = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_micros() as u64);
    Ok(Stage::new(look, true, seed))
}

fn run(o: Options) -> io::Result<()> {
    // before the screen is taken: ssh may have to ask something
    let mut s = Source::new(&o)?;
    let mut mouse = o.set.is(Key::Mouse, "on");
    let mut screen = term::Screen::enter(mouse, demo::clean)?; // restores the terminal when it is dropped, also on a panic
    let mut stage = stage(&o.set, &screen)?;
    stage.on_router = matches!(s.from, From::Files);
    let mut app = App::new(o.set);
    app.demo = o.demo;
    app.stage(stage);
    if let Some(w) = o.wrong.first() {
        let more = if o.wrong.len() > 1 { format!(" (+{} more)", o.wrong.len() - 1) } else { String::new() };
        app.say(format!("Settings: {w}{more}"));
    }
    let end = show(&mut app, &mut s, &mut screen, &mut mouse);
    // the last change may be younger than the wait before it is written
    let saved = app.set.save(true);
    drop(screen);
    if let Err(e) = saved {
        eprintln!("rtui: {e}");
    }
    end
}

fn show(app: &mut App, s: &mut Source, screen: &mut term::Screen, mouse: &mut bool) -> io::Result<()> {
    s.warm_up(app, || screen.told_to_quit())?;
    let mut next = Instant::now();
    let mut drawn: Option<Instant> = None;
    // Tux moves twelve times a second, the rest once: for a frame of his the rest is only copied
    let (mut dirty, mut moved, mut under) = (true, false, Buffer::default());
    let mut late = Late::default();
    while !app.quit && !screen.told_to_quit() {
        // The files are read on the interval and at no other time: keys and the mouse only draw again.
        let now = Instant::now();
        let due = now >= next;
        if due {
            next = (next + app.set.interval()).max(now);
        }
        s.every(app.set.interval());
        if let Some(v) = s.tick(due)? {
            app.take(v);
            dirty = true;
        }
        if !app.paused() {
            let before = app.stage.playing();
            moved |= app.stage.tick();
            dirty |= app.stage.broken() && moved || app.stage.playing() != before;
        }
        dirty |= app.forget_note();
        if let Err(e) = app.set.save(false) {
            app.say(e);
            dirty = true;
        }
        if *mouse != app.set.is(Key::Mouse, "on") {
            *mouse = !*mouse;
            app.mouse = None;
            screen.mouse(*mouse)?;
        }
        if std::mem::take(&mut app.ring) {
            screen.ring()?;
            dirty = true;
        }
        let rest = drawn.map_or(Duration::ZERO, |d| FRAME.saturating_sub(d.elapsed()));
        if (dirty || moved) && (rest.is_zero() || app.behind) {
            let mut new = None;
            app.stage.on_page(app.theme().bg);
            let cells = app.stage.in_cells(app.glyphs() == Glyphs::Ascii);
            screen.begin()?;
            // nothing but the picture moved: the cells stay as they are
            let draw = |f: &mut ratatui::Frame| {
                if dirty || f.area() != under.area {
                    new = Some(view::draw(f, app));
                    under.clone_from(f.buffer_mut());
                } else {
                    f.buffer_mut().content.clone_from_slice(&under.content);
                }
                view::strip(f.buffer_mut(), app, new.as_ref().unwrap_or(&app.drawn), &under);
            };
            if dirty || cells {
                screen.draw(draw)?;
            }
            app.drawn = new.unwrap_or(std::mem::take(&mut app.drawn));
            app.stage.put(app.drawn.strip);
            // without a background of its own the help would let the picture through
            let picture = app.stage.send((app.help || app.panel.is_some()) && app.theme().bg == ratatui::style::Color::Reset || app.glyphs() == Glyphs::Ascii);
            let sent = Instant::now();
            screen.finish(&picture)?;
            app.stage.took(sent.elapsed());
            (drawn, dirty, moved, app.behind) = (Some(Instant::now()), false, false, false);
        }
        let mut wait = next.saturating_duration_since(Instant::now());
        if dirty || moved {
            wait = wait.min(rest);
        }
        if let Some(w) = app.stage.wait().filter(|_| !app.paused()) {
            wait = wait.min(w);
        }
        for w in [app.note_wait(), app.set.wait(), s.wait()].into_iter().flatten() {
            wait = wait.min(w);
        }
        // everything that is there already, but not for ever: a moving mouse sends a lot
        for _ in 0..200 {
            let Some(e) = screen.event(wait)? else { break };
            wait = Duration::ZERO;
            match late.hear(&e) {
                Heard::Event => {}
                Heard::Piece => continue,
                Heard::Pictures => {
                    app.stage.best = Pixels::Picture;
                    app.apply();
                    app.stage.forget();
                    dirty = true;
                    continue;
                }
            }
            if matches!(e, Event::Resize(..)) {
                app.stage.look.cell = cell_size().unwrap_or(app.stage.look.cell);
                app.stage.changed();
                app.stage.forget();
            }
            let before = app.set.interval();
            dirty |= app.event(e);
            if app.set.interval() < before {
                next = next.min(Instant::now() + app.set.interval());
            }
            if app.quit || app.behind {
                break;
            }
        }
    }
    Ok(())
}

fn wall() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opt(args: &[&str], term: &str) -> Result<Options, (String, bool)> {
        options(args.iter().map(|s| s.to_string()), term, None)
    }

    #[test]
    fn options_and_mistakes() {
        let o = opt(&["--theme", "berserker", "--interval", "200", "--no-mouse", "--set", "units=bytes", "--set", "color.text=#ffffff"], "xterm-256color").ok().unwrap();
        assert_eq!((o.set.theme(), o.set.interval().as_millis(), o.set.word(Key::Mouse), o.set.glyphs()), (Some(theme::BERSERKER), 200, "off", Glyphs::Nerd));
        assert_eq!((o.set.word(Key::Units), o.set.colours.len()), ("bytes", 1));
        for bad in [&["--interval", "100"][..], &["--interval"], &["--theme", "x"], &["--theme"], &["--set", "x"], &["--set", "x=1"], &["--set"], &["--strip", "x"], &["--config"], &["-x"]] {
            assert!(opt(bad, "xterm").is_err_and(|e| e.1), "{bad:?}");
        }
        assert!(opt(&["--help"], "xterm").is_err_and(|e| !e.1));
        assert!(opt(&["--theme", "x"], "xterm").is_err_and(|e| e.0.starts_with("rtui: --theme wants one of: auto, router, ")));
    }

    /// An option counts more than the file, wherever it stands, and is not written into it.
    #[test]
    fn the_file_and_the_options() {
        let file = std::env::temp_dir().join(format!("rtui-options-{}", std::process::id()));
        std::fs::write(&file, "theme = nord\nunits = bytes\ntux = nowhere\nnonsense\n").unwrap();
        let name = file.to_str().unwrap();
        let mut o = opt(&["--theme", "paper", "--config", name], "xterm").ok().unwrap();
        assert_eq!((o.set.word(Key::Theme), o.set.word(Key::Units), o.set.word(Key::Tux), o.wrong.len()), ("paper", "bytes", "nowhere", 1));
        o.set.put(Key::Bell, 1);
        o.set.save(true).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "theme = nord\nunits = bytes\ntux = nowhere\nnonsense\nbell = on\n");
        let o = opt(&["--config", name, "--defaults"], "xterm").ok().unwrap();
        assert_eq!((o.set.word(Key::Theme), o.wrong.len()), ("auto", 0));
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn where_the_router_is() {
        let file = std::env::temp_dir().join(format!("rtui-where-{}", std::process::id()));
        std::fs::write(&file, "router = me@there\n").unwrap();
        let name = file.to_str().unwrap();
        let ssh = |args: &[&str]| opt(args, "xterm").ok().unwrap().ssh;
        assert_eq!(ssh(&["--config", name]).as_deref(), Some("me@there"));
        assert_eq!(ssh(&["--config", name, "--ssh", "other"]).as_deref(), Some("other"));
        for here in [vec!["--config", name, "--set", "router=here"], vec!["--config", name, "--demo"], vec!["--config", name, "--feed"], vec!["--defaults"]] {
            assert_eq!(ssh(&here), None, "{here:?}");
        }
        for bad in [vec!["--ssh"], vec!["--ssh", "-oProxyCommand=x"], vec!["--ssh", "a", "--demo"]] {
            assert!(opt(&bad, "xterm").is_err(), "{bad:?}");
        }
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn a_late_answer_is_not_taken_for_keys() {
        use ratatui::crossterm::event::KeyEvent;
        let send = |l: &mut Late, words: &str| {
            let mut heard = Vec::new();
            let mut alt = false;
            for c in words.chars() {
                if c == '\x1b' {
                    alt = true;
                    continue;
                }
                heard.push(l.hear(&Event::Key(KeyEvent::new(KeyCode::Char(c), if alt { KeyModifiers::ALT } else { KeyModifiers::NONE }))));
                alt = false;
            }
            heard
        };
        let mut l = Late::default();
        let mut h = send(&mut l, "\x1b_Gi=31;OK\x1b\\");
        assert_eq!(h.pop(), Some(Heard::Pictures));
        assert!(h.iter().all(|h| *h == Heard::Piece), "{h:?}");
        assert!(send(&mut l, "\x1b_Gi=31;ENOTSUPPORTED:no\x1b\\").iter().all(|h| *h == Heard::Piece), "it cannot");
        assert_eq!(send(&mut l, "i3q"), [Heard::Event, Heard::Event, Heard::Event], "keys are keys again");
    }

    #[test]
    fn a_poor_terminal_gets_what_it_can_show() {
        let o = opt(&[], "linux").ok().unwrap();
        assert_eq!((o.set.theme(), o.set.glyphs()), (Some(TERMINAL), Glyphs::Ascii));
        let o = opt(&["--theme", "router"], "vt220").ok().unwrap();
        assert_eq!(o.set.theme(), Some(theme::ROUTER));
    }
}
