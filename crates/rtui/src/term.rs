//! The terminal: full screen on, and off again on every way out (quit, error, panic, `kill`, a dropped SSH
//! session), and the wait for keys.
//!
//! crossterm's reader never comes back once the terminal is gone: a read of 0 bytes or EIO is tried again at
//! once, for ever. On the router that would be one core busy until the next reboot, each time an SSH session
//! drops. So a second thread watches the reader and ends the program when it does not return.

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{self, DisableFocusChange, DisableMouseCapture, EnableFocusChange, EnableMouseCapture, Event};
use ratatui::crossterm::terminal::{BeginSynchronizedUpdate, EndSynchronizedUpdate, EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};
use ratatui::crossterm::{cursor, execute, queue};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::Errno;
use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use std::io::{self, BufWriter, IsTerminal, Stdout, Write, stdin, stdout};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
use std::time::{Duration, Instant};

/// The longest one wait for a key may take, so a signal is noticed soon.
const SLICE: Duration = Duration::from_millis(250);
/// The watchdog looks this often, and gives a stuck reader and a quit that does not happen this many looks.
const LOOK: Duration = Duration::from_millis(500);
const LOOKS: u32 = 4;

/// The screen is ours: there is something to put back.
static FULL: AtomicBool = AtomicBool::new(false);
/// Counts up when a wait for keys begins and when it ends: odd while waiting.
static WAITS: AtomicU64 = AtomicU64::new(0);

pub struct Screen {
    /// Buffered: a whole frame goes out at once, not a kilobyte at a time (over SSH each would be a packet).
    term: Terminal<CrosstermBackend<BufWriter<Stdout>>>,
    quit: Arc<AtomicBool>,
}

impl Screen {
    /// `last`: what the watchdog still has to do when it ends the program and nothing else can.
    pub fn enter(mouse: bool, last: fn()) -> io::Result<Screen> {
        if !stdout().is_terminal() || !stdin().is_terminal() {
            return Err(io::Error::other("not a terminal (use --once for a plain snapshot)"));
        }
        let quit = Arc::new(AtomicBool::new(false));
        for sig in [SIGINT, SIGTERM, SIGHUP] {
            signal_hook::flag::register(sig, quit.clone())?;
        }
        let said = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if crate::scene::stage::careful() {
                return; // caught, and shown on the screen
            }
            leave();
            said(info);
        }));
        FULL.store(true, SeqCst);
        // from here on `leave` runs whatever happens: `screen` is dropped if a step fails
        let mut screen = Screen { term: Terminal::new(CrosstermBackend::new(BufWriter::with_capacity(1 << 17, stdout())))?, quit };
        enable_raw_mode()?;
        execute!(stdout(), EnterAlternateScreen, cursor::Hide)?;
        if mouse {
            execute!(stdout(), EnableMouseCapture)?;
        }
        execute!(stdout(), EnableFocusChange)?;
        screen.term.clear()?;
        let quit = screen.quit.clone();
        std::thread::Builder::new().name("watchdog".into()).spawn(move || watch(&quit, last))?;
        Ok(screen)
    }

    /// Takes the mouse, or leaves it to the terminal.
    pub fn mouse(&mut self, on: bool) -> io::Result<()> {
        if on { execute!(self.term.backend_mut(), EnableMouseCapture) } else { execute!(self.term.backend_mut(), DisableMouseCapture) }
    }

    /// Rings the terminal's bell.
    pub fn ring(&mut self) -> io::Result<()> {
        self.term.backend_mut().write_all(b"\x07")
    }

    /// Nothing that follows is shown before `finish`.
    pub fn begin(&mut self) -> io::Result<()> {
        queue!(self.term.backend_mut(), BeginSynchronizedUpdate)
    }

    /// Draws the cells.
    pub fn draw(&mut self, f: impl FnOnce(&mut ratatui::Frame)) -> io::Result<()> {
        self.term.draw(f)?;
        Ok(())
    }

    /// Shows what was drawn, and with it what a picture needs.
    pub fn finish(&mut self, more: &[u8]) -> io::Result<()> {
        let out = self.term.backend_mut();
        out.write_all(more)?;
        queue!(out, EndSynchronizedUpdate)?;
        out.flush()
    }

    /// Sends a question to the terminal and waits for its answer until `done`, at most `limit`. Only before the
    /// first `event`: what comes in goes to one reader.
    pub fn ask(&self, question: &str, done: fn(&[u8]) -> bool, limit: Duration) -> io::Result<Vec<u8>> {
        stdout().write_all(question.as_bytes())?;
        stdout().flush()?;
        let (end, mut got, mut part) = (Instant::now() + limit, Vec::new(), [0u8; 256]);
        while !done(&got) && !self.told_to_quit() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let keys = stdin();
            let mut fds = [PollFd::new(&keys, PollFlags::IN)];
            match poll(&mut fds, left.min(SLICE).as_millis() as i32) {
                Ok(0) | Err(Errno::INTR) => continue,
                Ok(_) => {}
                Err(e) => return Err(e.into()),
            }
            match rustix::io::read(&keys, &mut part) {
                // the terminal is gone: the main loop will find out too
                Ok(0) => break,
                Ok(n) => got.extend(&part[..n]),
                Err(Errno::INTR | Errno::AGAIN) => {}
                Err(e) => return Err(e.into()),
            }
        }
        // somebody typed Ctrl-C meanwhile
        if got.contains(&3) {
            self.quit.store(true, SeqCst);
        }
        Ok(got)
    }

    /// Asked to end by a signal.
    pub fn told_to_quit(&self) -> bool {
        self.quit.load(SeqCst)
    }

    /// The next key, mouse or resize event; `None` when none came within `wait` (at most `SLICE`).
    pub fn event(&self, wait: Duration) -> io::Result<Option<Event>> {
        WAITS.fetch_add(1, SeqCst);
        let got = event::poll(wait.min(SLICE)).and_then(|some| if some { event::read().map(Some) } else { Ok(None) });
        WAITS.fetch_add(1, SeqCst);
        got
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        leave();
    }
}

fn leave() {
    if FULL.swap(false, SeqCst) {
        // each on its own: one that fails must not keep the others from running
        let _ = execute!(stdout(), DisableMouseCapture);
        let _ = execute!(stdout(), DisableFocusChange);
        let _ = stdout().write_all(crate::scene::kitty::remove_all().as_bytes());
        let _ = execute!(stdout(), LeaveAlternateScreen, cursor::Show);
        let _ = disable_raw_mode();
    }
}

/// Counts looks, not seconds: a stopped or suspended program must not find itself late when it goes on.
fn watch(quit: &AtomicBool, last_thing: fn()) {
    let (mut stuck, mut late, mut last) = (0, 0, 0);
    while stuck < LOOKS && late < LOOKS {
        std::thread::sleep(LOOK);
        let waits = WAITS.load(SeqCst);
        stuck = if waits % 2 == 1 && waits == last { stuck + 1 } else { 0 };
        last = waits;
        late = if quit.load(SeqCst) { late + 1 } else { 0 };
    }
    // The other thread is stuck, perhaps in the middle of a write: do not wait for the same lock.
    let _ = disable_raw_mode();
    last_thing();
    std::process::exit(1);
}
