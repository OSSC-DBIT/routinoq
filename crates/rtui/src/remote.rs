//! The dashboard on two computers. The router does as little as it can: `rtui --feed` there reads the status files and
//! writes down what is new, a line a second. `rtui --ssh HOST` here starts that over ssh, counts and draws.
//!
//! The line is JSON (`status::Look`), and both sides may be of different versions: what one of them does not know is
//! left out. No address goes over it: a device is a number, and so is an adapter's name made of its address.
//! Nothing listens anywhere and nothing stays: the feed ends with the connection.

use crate::status::{Look, News, Paths, Router};
use rustix::event::{PollFd, PollFlags, poll};
use rustix::io::Errno;
use std::collections::{HashMap, VecDeque};
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A line longer than this is not ours.
const LONGEST: u64 = 4 << 20;
/// Between two looks, whatever the other side asks for, in milliseconds.
const EVERY: std::ops::RangeInclusive<u64> = 200..=60_000;

// ------------------------------------------------------------------ on the router

/// Writes a line for each look until the other side is gone. What comes in are numbers: milliseconds between two looks.
pub fn feed(paths: Paths, mut every: Duration, mut before: impl FnMut(f64) -> io::Result<()>) -> io::Result<()> {
    let (start, input) = (Instant::now(), io::stdin());
    let (mut router, mut numbers, mut line, mut asked) = (Router::new(paths), Numbers::default(), Vec::new(), Vec::new());
    let mut next = start;
    loop {
        let mono = start.elapsed().as_secs_f64();
        before(mono)?;
        let mut look = router.look(mono, crate::wall());
        numbers.hide(&mut look);
        line.clear();
        serde_json::to_writer(&mut line, &look)?;
        line.push(b'\n');
        io::stdout().write_all(&line)?;
        // looks that were missed are not caught up
        next = (next + every).max(Instant::now());
        loop {
            let left = next.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let mut fds = [PollFd::new(&input, PollFlags::IN)];
            match poll(&mut fds, left.as_millis() as i32 + 1) {
                Ok(0) | Err(Errno::INTR) => continue,
                Ok(_) => {}
                Err(e) => return Err(e.into()),
            }
            let mut part = [0u8; 64];
            match rustix::io::read(&input, &mut part) {
                Ok(0) => return Ok(()),
                Ok(n) => asked.extend(&part[..n]),
                Err(Errno::INTR | Errno::AGAIN) => continue,
                Err(e) => return Err(e.into()),
            }
            while let Some(end) = asked.iter().position(|b| *b == b'\n') {
                let words: Vec<u8> = asked.drain(..=end).collect();
                if let Some(ms) = std::str::from_utf8(&words).ok().and_then(|w| w.trim().parse::<u64>().ok()) {
                    every = Duration::from_millis(ms.clamp(*EVERY.start(), *EVERY.end()));
                    next = next.min(Instant::now() + every);
                }
            }
            if asked.len() > 64 {
                asked.clear();
            }
        }
    }
}

/// Which device has which number, for as long as the feed runs.
#[derive(Default)]
struct Numbers {
    known: HashMap<String, u64>,
    last: u64,
}

impl Numbers {
    /// Takes out what is nobody's business.
    fn hide(&mut self, look: &mut Look) {
        // phones make up new addresses all the time
        if self.known.len() > 1000 {
            self.known.clear();
        }
        if let News::New { value: Some(apd), .. } = &mut look.apd {
            for c in apd.aps.iter_mut().flat_map(|a| &mut a.clients) {
                let last = &mut self.last;
                let n = self.known.entry(c.mac.to_ascii_lowercase()).or_insert_with(|| {
                    *last += 1;
                    *last
                });
                c.mac = n.to_string();
            }
        }
        // a USB adapter's name is its address
        let plain = |n: &mut String| {
            if n.starts_with("enx") {
                n.truncate(3);
            }
        };
        if let News::New { value: Some(wand), .. } = &mut look.wand {
            let active = wand.active.take();
            for w in &mut wand.wans {
                w.active |= active.as_deref() == Some(w.name.as_str());
                w.name.clear();
                w.interface.iter_mut().for_each(plain);
            }
        }
        look.uplink.iter_mut().for_each(|u| plain(&mut u.0));
    }
}

// ------------------------------------------------------------------ on the other computer

/// A place ssh can go to: no option for it, and nothing that is not a name.
pub fn host(name: &str) -> Option<String> {
    let fine = !name.is_empty() && name.len() < 256 && !name.starts_with('-') && !name.contains(|c: char| c.is_whitespace() || c.is_control());
    fine.then(|| name.to_string())
}

/// What runs over there: in ~/bin, or wherever programs are.
fn command(every: Duration) -> String {
    format!("PATH=\"$HOME/bin:$PATH\"; exec rtui --feed --interval {}", every.as_millis())
}

/// The ssh that goes there. `alone`: nobody is there to type a password (the screen is full of the dashboard).
fn ssh(host: &str, config: Option<&Path>, every: Duration, alone: bool) -> Command {
    let mut c = Command::new("ssh");
    if let Some(file) = config {
        c.arg("-F").arg(file);
    }
    // a line that is dead is found out in 15 s
    c.args(["-T", "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=5", "-o", "ServerAliveCountMax=3"]);
    if alone {
        c.args(["-o", "BatchMode=yes"]);
    }
    c.args(["--", host, &command(every)]);
    c
}

/// A feed that runs, and the two threads that listen to it.
struct Feed {
    child: Child,
    asks: Option<ChildStdin>,
    looks: Receiver<Look>,
    /// The last thing ssh said.
    words: Arc<Mutex<String>>,
    /// From now on it must not write on the screen.
    quiet: Arc<AtomicBool>,
}

impl Feed {
    fn start(mut c: Command, quiet: bool, every: Duration) -> io::Result<Feed> {
        let mut child = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let (mut asks, out, err) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        // the command says it too, but a key that may only do this one thing leaves the command out (router-screen)
        if let Some(i) = &mut asks {
            let _ = writeln!(i, "{}", every.as_millis());
        }
        // a few looks: when nobody takes them the feed waits, too
        let (to, looks) = sync_channel(16);
        if let Some(out) = out {
            std::thread::spawn(move || {
                let (mut out, mut line) = (BufReader::new(out), Vec::new());
                loop {
                    line.clear();
                    match out.by_ref().take(LONGEST).read_until(b'\n', &mut line) {
                        Ok(0) | Err(_) => return,
                        // what a login script says is no look
                        Ok(_) => {
                            if let Ok(look) = serde_json::from_slice::<Look>(&line) {
                                if to.send(look).is_err() {
                                    return;
                                }
                            }
                        }
                    }
                }
            });
        }
        let (words, quiet) = (Arc::new(Mutex::new(String::new())), Arc::new(AtomicBool::new(quiet)));
        if let Some(err) = err {
            let (words, quiet) = (words.clone(), quiet.clone());
            std::thread::spawn(move || {
                let (mut err, mut line) = (BufReader::new(err), Vec::new());
                while matches!(err.by_ref().take(4096).read_until(b'\n', &mut line), Ok(1..)) {
                    if !quiet.load(Relaxed) {
                        let _ = io::stderr().write_all(&line);
                    }
                    let said = crate::status::clean(String::from_utf8_lossy(&line).trim());
                    if let (false, Ok(mut w)) = (said.is_empty(), words.lock()) {
                        *w = said;
                    }
                    line.clear();
                }
            });
        }
        Ok(Feed { child, asks, looks, words, quiet })
    }

    /// It has ended: why? And whether those are ssh's own words.
    fn why(&mut self) -> (String, bool) {
        // it closes its output first and ends a little later
        let mut code = None;
        for _ in 0..30 {
            code = self.child.try_wait().ok().flatten();
            std::thread::sleep(Duration::from_millis(10));
            if code.is_some() {
                break;
            }
        }
        let said = self.words.lock().map(|w| w.clone()).unwrap_or_default();
        match code.and_then(|s| s.code()) {
            Some(127) => ("there is no rtui over there (it belongs in ~/bin)".into(), false),
            Some(2) => ("the rtui over there does not know --feed: it is too old".into(), false),
            // "ssh: connect to host X port 22: Connection refused": the end of it is what matters
            _ if !said.is_empty() => (said.rsplit(": ").next().unwrap_or(&said).to_string(), true),
            _ => ("the connection ended".into(), false),
        }
    }
}

impl Drop for Feed {
    fn drop(&mut self) {
        // the feed ends when nobody can ask it any more; ssh would wait for that
        self.asks = None;
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What came of asking the other side.
#[derive(Debug, PartialEq)]
pub enum State {
    Fine,
    /// Nothing comes; why.
    Lost(String),
}

/// The way to the router, made again whenever it breaks.
pub struct Link {
    /// The router's address, which is not shown.
    address: String,
    start: Box<dyn Fn(Duration, bool) -> Command>,
    feed: Option<Feed>,
    every: Duration,
    /// Looks that came and were not taken.
    here: VecDeque<Look>,
    /// This side's clock less the other's.
    ahead: Option<f64>,
    heard: Instant,
    /// How often it was tried in vain, and when it is tried again.
    tries: u32,
    again: Instant,
    why: String,
}

impl Link {
    /// Goes there and waits for the first look. ssh may ask for a password or about a new host meanwhile.
    pub fn new(host: &str, config: Option<&Path>, every: Duration) -> io::Result<Link> {
        // of ssh://me@there:22 the middle; what has more colons is an address of the new kind
        let address = host.trim_start_matches("ssh://").rsplit('@').next().unwrap_or_default().trim_end_matches('/');
        let address = address.split_once(':').filter(|(_, port)| !port.contains(':')).map_or(address, |a| a.0).to_string();
        let (host, config) = (host.to_string(), config.map(Path::to_path_buf));
        Link::with(address, Box::new(move |every, alone| ssh(&host, config.as_deref(), every, alone)), every)
    }

    fn with(address: String, start: Box<dyn Fn(Duration, bool) -> Command>, every: Duration) -> io::Result<Link> {
        let mut feed = Feed::start(start(every, false), false, every).map_err(|e| io::Error::other(format!("ssh does not start: {e}")))?;
        let first = loop {
            match feed.looks.recv_timeout(Duration::from_secs(1)) {
                Ok(l) => break l,
                Err(RecvTimeoutError::Timeout) => {}
                // what ssh says is on the screen already
                Err(RecvTimeoutError::Disconnected) => return Err(io::Error::other(Some(feed.why()).filter(|w| !w.1).map_or("no connection to the router".into(), |w| w.0))),
            }
        };
        feed.quiet.store(true, Relaxed);
        let now = Instant::now();
        Ok(Link { address, start, feed: Some(feed), every, here: VecDeque::from([first]), ahead: None, heard: now, tries: 0, again: now, why: String::new() })
    }

    /// The next look there is, on this side's clock (`mono`), and whether the feed began anew with it.
    pub fn take(&mut self, mono: f64) -> Option<(Look, bool)> {
        if self.feed.is_none() && self.here.is_empty() && Instant::now() >= self.again {
            self.reconnect();
        }
        if let Some(f) = &mut self.feed {
            loop {
                match f.looks.try_recv() {
                    Ok(l) => self.here.push_back(l),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        let why = f.why().0;
                        self.feed = None;
                        self.wait_longer(why);
                        break;
                    }
                }
            }
        }
        let mut look = self.here.pop_front()?;
        (self.heard, self.tries) = (Instant::now(), 0);
        let anew = self.ahead.is_none();
        look.mono += *self.ahead.get_or_insert(mono - look.mono);
        Some((look, anew))
    }

    fn reconnect(&mut self) {
        self.ahead = None;
        match Feed::start((self.start)(self.every, true), true, self.every) {
            Ok(f) => self.feed = Some(f),
            Err(e) => self.wait_longer(e.to_string()),
        }
    }

    fn wait_longer(&mut self, why: String) {
        self.why = if self.address.is_empty() { why } else { why.replace(&self.address, "the router") };
        self.again = Instant::now() + Duration::from_secs(1 << self.tries.min(4));
        self.tries += 1;
    }

    pub fn state(&self) -> State {
        let late = self.every * 3 + Duration::from_secs(3);
        if self.tries > 0 {
            State::Lost(self.why.clone())
        } else if self.heard.elapsed() > late {
            State::Lost("the router does not answer".into())
        } else {
            State::Fine
        }
    }

    /// How long until it is worth asking again.
    pub fn wait(&self) -> Duration {
        if !self.here.is_empty() {
            return Duration::ZERO;
        }
        let due = (self.heard + self.every + Duration::from_millis(15)).saturating_duration_since(Instant::now());
        let step = if self.heard.elapsed() > self.every * 2 { 250 } else { 40 };
        due.max(Duration::from_millis(step))
    }

    /// So often from now on.
    pub fn every(&mut self, every: Duration) {
        if every != self.every {
            self.every = every;
            if let Some(i) = self.feed.as_mut().and_then(|f| f.asks.as_mut()) {
                let _ = writeln!(i, "{}", every.as_millis());
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::demo::Demo;
    use crate::sample::Sampler;

    /// The other computer's side, fed with the very lines the router would write.
    pub struct Wire {
        router: Router,
        numbers: Numbers,
        pub far: Sampler,
        pub bytes: usize,
    }

    impl Wire {
        pub fn new(paths: Paths) -> Wire {
            Wire { router: Router::new(paths), numbers: Numbers::default(), far: Sampler::remote(), bytes: 0 }
        }

        pub fn step(&mut self, mono: f64, wall: f64) -> String {
            let mut look = self.router.look(mono, wall);
            self.numbers.hide(&mut look);
            let line = serde_json::to_string(&look).unwrap();
            self.bytes += line.len() + 1;
            self.far.take(serde_json::from_str(&line).unwrap());
            line
        }
    }

    #[test]
    fn little_goes_over_and_no_address() {
        let mut demo = Demo::new().unwrap();
        let paths = demo.paths();
        demo.step(0.0).unwrap();
        // the demo has no such adapter: an uplink whose name is an address, and a name somebody gave
        std::fs::write(&paths.wand, r#"{"active":"my hostel","wans":[{"name":"my hostel","interface":"enx00e04c680123","state":"bound","healthy":true}]}"#).unwrap();
        let macs: Vec<String> = serde_json::from_str::<crate::status::Apd>(&std::fs::read_to_string(&paths.apd).unwrap()).unwrap().aps.into_iter().flat_map(|a| a.clients).map(|c| c.mac).collect();
        assert!(macs.len() > 3 && macs[0].contains(':'));
        let mut w = Wire::new(paths);
        let line = w.step(0.0, 1_798_700_000.0);
        assert!(macs.iter().all(|m| !line.contains(m.as_str())) && !line.contains("00e04c") && !line.contains("hostel"), "{line}");
        let v = w.far.view();
        assert_eq!((v.net.via, v.devices.unwrap().len()), (Some("USB Ethernet"), macs.len()));
        // a minute of the usual; the demo writes every file every second, the router every 5 to 10
        let (mut near, mut w) = (Sampler::new(demo.paths()), Wire::new(demo.paths()));
        for t in 1..=60 {
            demo.step(t.into()).unwrap();
            let wall = 1_798_700_000.0 + f64::from(t);
            near.tick(t.into(), wall);
            w.step(t.into(), wall);
            assert_eq!(crate::text::snapshot(&near.view()), crate::text::snapshot(&w.far.view()), "after {t} s");
        }
        assert!(w.bytes < 60 * 2500, "{} bytes for everything", w.bytes / 60);
    }

    fn sh(script: &str) -> Command {
        let mut c = Command::new("sh");
        c.args(["-c", script]);
        c
    }

    fn line(mono: f64, rx: u64) -> String {
        format!(r#"{{"mono":{mono},"wall":1798700000.0,"uplink":["usb0",{{"ifindex":4,"rx":{rx},"tx":0}}],"something new":[1]}}"#)
    }

    /// Everything that comes until `done`, at most 8 s.
    fn wait(l: &mut Link, start: Instant, mut done: impl FnMut(&mut Link, Option<(Look, bool)>) -> bool) {
        while start.elapsed() < Duration::from_secs(8) {
            let got = l.take(start.elapsed().as_secs_f64());
            if done(l, got) {
                return;
            }
            std::thread::sleep(l.wait().min(Duration::from_millis(20)));
        }
        panic!("nothing came of it: {:?}", l.state());
    }

    #[test]
    fn it_comes_back_when_it_breaks() {
        // a login script talks, two looks come, then it ends; the clock over there is quite another one
        let script = format!("echo Welcome; echo '{{}}x'; echo '{}'; echo '{}'; echo 'debug: Timeout, server 10.9.8.7 not responding.' >&2; sleep 0.2", line(5000.0, 1000), line(5001.0, 126_000));
        let mut l = Link::with("10.9.8.7".into(), Box::new(move |_, _| sh(&script)), Duration::from_millis(500)).unwrap();
        let (start, mut s, mut rates, mut anew, mut lost) = (Instant::now(), Sampler::remote(), Vec::new(), 0, String::new());
        wait(&mut l, start, |l, got| {
            if let Some((look, new)) = got {
                assert!(look.mono < 60.0, "on this side's clock");
                if new {
                    s.anew();
                    anew += 1;
                }
                s.take(look);
                rates.push(s.view().down);
            }
            if let State::Lost(why) = l.state() {
                lost = why;
            }
            rates.len() == 4
        });
        assert_eq!((rates, anew), (vec![None, Some(1_000_000), None, Some(1_000_000)], 2), "nothing is counted over the gap");
        assert_eq!(lost, "Timeout, server the router not responding.");
        assert_eq!(l.state(), State::Fine);
    }

    #[test]
    fn it_says_what_is_wrong() {
        let new = |script: &'static str| Link::with(String::new(), Box::new(move |_, _| sh(script)), Duration::from_millis(500)).err().map(|e| e.to_string()).unwrap_or_default();
        assert_eq!(new("exec no-such-program-here 2>/dev/null"), "there is no rtui over there (it belongs in ~/bin)");
        assert_eq!(new("echo usage; exit 2"), "the rtui over there does not know --feed: it is too old");
        assert_eq!(new("exit 1"), "the connection ended");
        assert_eq!(new("echo 'ssh: connect to host x port 22: Connection refused' >&2; exit 255"), "no connection to the router");
        // it is there and says nothing any more
        let script = format!("echo '{}'; sleep 20", line(1.0, 0));
        let mut l = Link::with(String::new(), Box::new(move |_, _| sh(&script)), Duration::from_millis(200)).unwrap();
        let start = Instant::now();
        wait(&mut l, start, |l, _| l.state() == State::Lost("the router does not answer".into()));
        assert!(start.elapsed() > Duration::from_secs(3));
        // and leaving does not wait for it
        let end = Instant::now();
        drop(l);
        assert!(end.elapsed() < Duration::from_secs(1));
    }

    #[test]
    fn the_other_side_is_told_how_often() {
        let script = format!("read first; echo '{}'; read ms; echo '{}'; [ \"$first $ms\" = '500 2000' ] && sleep 5", line(1.0, 0), line(2.0, 0));
        let mut l = Link::with(String::new(), Box::new(move |_, _| sh(&script)), Duration::from_millis(500)).unwrap();
        let start = Instant::now();
        l.every(Duration::from_millis(500));
        l.every(Duration::from_secs(2));
        let mut n = 0;
        wait(&mut l, start, |_, got| {
            n += u32::from(got.is_some());
            n == 2
        });
        std::thread::sleep(Duration::from_millis(300));
        assert!(l.take(1.0).is_none() && l.state() == State::Fine, "it got the 500 at the start and then the 2000");
    }

    #[test]
    fn a_host_is_a_host() {
        assert_eq!(host("arduino@10.42.0.1").as_deref(), Some("arduino@10.42.0.1"));
        for bad in ["", "-oProxyCommand=x", "a b", "a\n"] {
            assert_eq!(host(bad), None, "{bad:?}");
        }
        let c = ssh("me@router", Some(Path::new("/a b/config")), Duration::from_secs(1), true);
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args[args.len() - 3..], ["--", "me@router", "PATH=\"$HOME/bin:$PATH\"; exec rtui --feed --interval 1000"]);
        assert!(args.contains(&"BatchMode=yes".into()));
        assert_eq!(args[..2], ["-F", "/a b/config"]);
    }
}
