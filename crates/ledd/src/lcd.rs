//! The 16x2 LCD on the MCU (sketch v5, `lcd_text`): two windows in turn: Tux
//! (the sketch v5.2 animates him), how the router is doing, the clock, a message and the board's
//! temperature; then the
//! Wi-Fi's band and channel, the download speed and how much was downloaded today. A banner for 6 s when the matrix
//! plays a heart or a hello. Everything comes from the other daemons'
//! status files (docs/status-files.md); no device names, MACs or secrets are ever shown.
//! The text is ASCII; codes 1..8 are the sketch's own characters (v5.1: see the constants), 0x7F
//! a full block, '`' a degree sign. Pure apart from the MCU link: the state machine takes the clock
//! and a snapshot of the files.

use crate::daemon::Mcu;
use crate::rpc::RpcError;
use std::collections::HashMap;

/// apd's `updated` and each client's (rx, tx) byte counters.
pub type Counters = (i64, HashMap<String, (u64, u64)>);

pub const WAND_STATE: &str = "/run/wand/state.json";
pub const ALERTD_STATUS: &str = "/run/alertd/status.json";
/// The same text is sent again this often (an MCU reset blanks it).
pub const RESEND_S: i64 = 30;
pub const BANNER_S: i64 = 6;
pub const UNSUPPORTED_RETRY_S: i64 = 300;
pub const W: usize = 16;
/// Above this the home screen says so (alertd's own alert has its own threshold).
pub const HOT_C: f64 = 70.0;
/// A clock before 2026 is the board's: no RTC, NTP has not set it yet.
pub const CLOCK_SANE: i64 = 1_767_225_600;

/// The sketch's own characters (v5.1; v5 shows a space for them).
pub const DOWN: char = '\x01';
/// The sketch has an up arrow at 2 too; not used.
pub const HEART: char = '\x03';
pub const TUX: char = '\x04';
// 5..8 and 0x7F (bar cells, a full block) are there too; not used since the bar went (2026-12-16).

/// `[lcd]` in led.toml.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LcdConfig {
    pub enabled: bool,
    /// Seconds per page, 2..=60.
    pub page_s: u8,
}

impl Default for LcdConfig {
    fn default() -> LcdConfig {
        LcdConfig { enabled: true, page_s: 5 }
    }
}

/// What the pages are made of; None = that file is missing or unreadable.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snap {
    /// The Internet: None while wand is not running.
    pub online: Option<bool>,
    /// The main network's band ("2.4", "5") and channel.
    pub radio: Option<(String, i64)>,
    pub devices: Option<(usize, usize)>,
    pub counters: Option<Counters>,
    pub temp_c: Option<f64>,
    /// Local (hour, minute); None while the clock is not set.
    pub clock: Option<(u32, u32)>,
    /// The local date as yyyymmdd; None while the clock is not set.
    pub day: Option<i64>,
}

fn json(text: Option<&str>) -> Option<serde_json::Value> {
    text.and_then(|t| serde_json::from_str(t).ok())
}

impl Snap {
    /// From the files' text (None: not readable).
    pub fn parse(apd: Option<&str>, wand: Option<&str>, alertd: Option<&str>) -> Snap {
        let mut s = Snap::default();
        if let Some(v) = json(wand) {
            let active = v.get("active").and_then(|a| a.as_str());
            let wans = v.get("wans").and_then(|w| w.as_array()).cloned().unwrap_or_default();
            s.online = Some(active.is_some_and(|a| {
                wans.iter().any(|w| {
                    w.get("name").and_then(|n| n.as_str()) == Some(a)
                        && w.get("healthy").and_then(|h| h.as_bool()).unwrap_or(false)
                        && w.get("address").is_some_and(|x| x.is_string())
                })
            }));
        }
        if let Some(v) = json(apd) {
            let (mut main, mut guest) = (0, 0);
            let mut counters = HashMap::new();
            for ap in v.get("aps").and_then(|a| a.as_array()).into_iter().flatten() {
                let is_guest = ap.get("role").and_then(|r| r.as_str()) == Some("guest");
                if !is_guest && s.radio.is_none() {
                    if let (Some(b), Some(c)) = (ap.get("band").and_then(|b| b.as_str()), ap.get("channel").and_then(|c| c.as_i64())) {
                        s.radio = Some((b.to_string(), c));
                    }
                }
                for c in ap.get("clients").and_then(|c| c.as_array()).into_iter().flatten() {
                    if is_guest {
                        guest += 1;
                    } else {
                        main += 1;
                    }
                    let n = |k: &str| c.get(k).and_then(|x| x.as_u64());
                    if let (Some(m), Some(rx), Some(tx)) = (c.get("mac").and_then(|m| m.as_str()), n("rx_bytes"), n("tx_bytes")) {
                        counters.insert(m.to_ascii_lowercase(), (rx, tx));
                    }
                }
            }
            s.devices = Some((main, guest));
            if let Some(u) = v.get("updated").and_then(|u| u.as_i64()) {
                s.counters = Some((u, counters));
            }
        }
        s.temp_c = json(alertd).and_then(|v| v.get("temperature_c").and_then(|t| t.as_f64()));
        s
    }
}

/// The local wall clock, if it has been set.
pub fn clock(tz: &rtime::Tz, now: i64) -> Option<(u32, u32)> {
    (now >= CLOCK_SANE).then(|| {
        let c = tz.local(now).civil;
        (c.hour, c.minute)
    })
}

/// The local date as yyyymmdd, if the clock has been set.
pub fn day(tz: &rtime::Tz, now: i64) -> Option<i64> {
    (now >= CLOCK_SANE).then(|| {
        let c = tz.local(now).civil;
        c.year * 10_000 + i64::from(c.month) * 100 + i64::from(c.day)
    })
}

/// Download/upload in bit/s over the Wi-Fi, from the clients' counters between two apd updates,
/// and the bytes downloaded since `today` was last zeroed. tx (router -> device) is the download.
/// A device that joined or left in between is skipped.
#[derive(Debug, Default)]
pub struct Meter {
    last: Option<Counters>,
    pub rate: Option<(f64, f64)>,
    pub today: u64,
}

impl Meter {
    pub fn update(&mut self, c: &Option<Counters>) {
        let Some((t, now)) = c else { return };
        if let Some((t0, before)) = &self.last {
            if t == t0 {
                return;
            }
            let dt = (t - t0) as f64;
            let (mut down, mut up) = (0u64, 0u64);
            for (m, (rx, tx)) in now {
                if let Some((rx0, tx0)) = before.get(m) {
                    // a counter that went back (wrapped, or the device reconnected) counts 0
                    up += rx.saturating_sub(*rx0);
                    down += tx.saturating_sub(*tx0);
                }
            }
            if dt > 0.0 {
                self.today = self.today.saturating_add(down);
            }
            self.rate = (dt > 0.0 && dt <= 60.0).then_some((down as f64 * 8.0 / dt, up as f64 * 8.0 / dt));
        }
        self.last = Some((*t, now.clone()));
    }
}

/// `left` and `right` on one 16-character line, right aligned (left is cut if they do not fit).
pub fn line(left: &str, right: &str) -> String {
    let r: String = right.chars().take(W).collect();
    let room = W.saturating_sub(r.chars().count());
    let mut l: String = left.chars().take(room.saturating_sub(if r.is_empty() { 0 } else { 1 })).collect();
    while l.chars().count() + r.chars().count() < W {
        l.push(' ');
    }
    l + &r
}

/// A speed: "850 kb/s", "12.3 Mb/s", "250 Mb/s", "1.2 Gb/s" (at most 9 characters).
pub fn rate(bps: f64) -> String {
    if bps >= 999.5e6 {
        format!("{:.1} Gb/s", bps / 1e9)
    } else if bps >= 99.95e6 {
        format!("{:.0} Mb/s", bps / 1e6)
    } else if bps >= 999.5e3 {
        format!("{:.1} Mb/s", bps / 1e6)
    } else {
        format!("{:.0} kb/s", bps / 1e3)
    }
}

/// An amount: "850kB", "12MB", "1.4GB", "120GB" (at most 5 characters).
pub fn bytes(b: u64) -> String {
    let b = b as f64;
    let (v, u) = if b >= 999.5e9 {
        (b / 1e12, "TB")
    } else if b >= 999.5e6 {
        (b / 1e9, "GB")
    } else if b >= 999.5e3 {
        (b / 1e6, "MB")
    } else {
        (b / 1e3, "kB")
    };
    if v < 9.95 { format!("{v:.1}{u}") } else { format!("{v:.0}{u}") }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// Tux, the mood, the clock and a message.
    Home,
    /// The Wi-Fi's band and channel, the download speed and today's download.
    Wifi,
}

pub const SCHEDULE: [Page; 2] = [Page::Home, Page::Wifi];

/// How long a window stays, in `page_s`: the Wi-Fi window twice as long as the home screen.
pub fn span(p: Page) -> i64 {
    match p {
        Page::Home => 2,
        Page::Wifi => 4,
    }
}

/// The home screen's second line on every other visit.
/// At most 10 characters: the temperature is on the same line.
pub const FUN: [&str; 4] = ["On guard!", "Surf's up!", "Fish time!", "Rust power"];

pub fn mood(s: &Snap) -> &'static str {
    match s.online {
        None => "Hello!",
        Some(false) => "Offline!",
        Some(true) if s.temp_c.is_some_and(|t| t >= HOT_C) => "Too hot!",
        Some(true) if s.devices == Some((0, 0)) => "Quiet",
        Some(true) => "All good",
    }
}

fn devices(n: usize, g: usize) -> String {
    match (n, g) {
        (n, 0) => format!("{n} device{}", if n == 1 { "" } else { "s" }),
        (n, g) => format!("{n}+{g} guest{}", if g == 1 { "" } else { "s" }),
    }
}

/// One window. `today`: bytes downloaded today. `fun`: a FUN line instead of the devices on the home screen.
pub fn page(p: Page, s: &Snap, r: Option<(f64, f64)>, today: u64, fun: Option<&str>) -> [String; 2] {
    let dash = "--".to_string();
    match p {
        Page::Home => [
            line(&format!("{TUX} {}", mood(s)), &s.clock.map_or(String::new(), |(h, m)| format!("{h:02}:{m:02}"))),
            line(
                &match (s.online, fun) {
                    (Some(false), _) => " no uplink".to_string(),
                    (_, Some(f)) => format!(" {f}"),
                    _ => format!(" {}", s.devices.map_or(dash.clone(), |(n, g)| devices(n, g))),
                },
                &s.temp_c.map_or(String::new(), |t| format!("{t:.0}`C")),
            ),
        ],
        Page::Wifi => [
            match (&s.radio, s.devices) {
                (_, None) => line("WiFi", "off"),
                (None, _) => line("WiFi", ""),
                (Some((b, c)), _) => line(&format!("{b}G ch {c}"), "today"),
            },
            line(&format!("{DOWN}{}", r.map_or(dash.clone(), |(d, _)| rate(d))), &bytes(today)),
        ],
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Banner {
    Heart,
    Hello,
}

pub fn banner_text(b: Banner) -> [String; 2] {
    match b {
        Banner::Heart => [line(&format!("{TUX} New device! {HEART}"), ""), line(" joined the WiFi", "")],
        Banner::Hello => [line(&format!("{TUX} Welcome back!"), ""), line(&format!("  Tux says hi {HEART}"), "")],
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum State {
    Waiting,
    Ok(i64),
    NoLcd,
    Unsupported(i64),
    Error(String),
}

pub struct Lcd {
    page: usize,
    page_at: i64,
    banner: Option<(i64, Banner)>,
    sent: Option<([String; 2], i64)>,
    state: State,
    pub meter: Meter,
    /// The local date `meter.today` counts for.
    day: Option<i64>,
    /// Home screens shown, for the FUN lines.
    homes: usize,
}

impl Default for Lcd {
    fn default() -> Lcd {
        Lcd { page: 0, page_at: i64::MIN / 2, banner: None, sent: None, state: State::Waiting, meter: Meter::default(), day: None, homes: 0 }
    }
}

impl Lcd {
    /// Show this window now, for its full time (a demo from the admin page).
    pub fn show(&mut self, p: Page, now: i64) {
        self.banner = None;
        self.page = SCHEDULE.iter().position(|x| *x == p).unwrap_or(0);
        self.page_at = now;
    }

    pub fn banner(&mut self, now: i64, b: Banner) {
        self.banner = Some((now + BANNER_S, b));
    }

    /// What should be on the LCD now (also moves to the next page when it is time).
    pub fn text(&mut self, cfg: &LcdConfig, s: &Snap, now: i64) -> [String; 2] {
        if let Some((until, b)) = self.banner {
            if now < until {
                return banner_text(b);
            }
            self.banner = None;
            self.page_at = now; // the page after a banner gets its full time
        }
        if !(0..span(SCHEDULE[self.page]) * i64::from(cfg.page_s)).contains(&(now - self.page_at)) {
            if self.page_at > i64::MIN / 2 {
                self.page = (self.page + 1) % SCHEDULE.len();
                if SCHEDULE[self.page] == Page::Home {
                    self.homes += 1;
                }
            }
            self.page_at = now;
        }
        let fun = (self.homes % 2 == 1).then(|| FUN[self.homes / 2 % FUN.len()]);
        page(SCHEDULE[self.page], s, self.meter.rate, self.meter.today, fun)
    }

    pub fn step(&mut self, cfg: &LcdConfig, s: &Snap, mcu_ok: bool, mcu: &mut dyn Mcu, now: i64) {
        // a new day starts at 0 (the time before the clock was set counts for the first day)
        if s.day.is_some() {
            if self.day.is_some() && self.day != s.day {
                self.meter.today = 0;
            }
            self.day = s.day;
        }
        self.meter.update(&s.counters);
        let blank = [line("", ""), line("", "")];
        let want = if cfg.enabled { self.text(cfg, s, now) } else { blank };
        if !mcu_ok {
            self.sent = None; // the MCU was reset or is starting: send again when it answers
            return;
        }
        if let State::Unsupported(at) = self.state {
            if now < at {
                return;
            }
        }
        let resend = match &self.sent {
            None => true,
            // switched off: blanked once
            Some((t, _)) if !cfg.enabled => *t != want,
            Some((_, at)) if !(0..RESEND_S).contains(&(now - at)) => true,
            // without an LCD the sketch is asked every RESEND_S only
            Some(_) if self.state == State::NoLcd => false,
            Some((t, _)) => *t != want,
        };
        if !resend {
            return;
        }
        match mcu.lcd(&want[0], &want[1]) {
            Ok(-1) => {} // the sketch is still taking the last text: next second
            Ok(0) => {
                self.state = State::NoLcd;
                self.sent = Some((want, now));
            }
            Ok(a) => {
                self.state = State::Ok(a);
                self.sent = Some((want, now));
            }
            Err(RpcError::NotProvided(_)) => self.state = State::Unsupported(now + UNSUPPORTED_RETRY_S),
            Err(e) => self.state = State::Error(e.to_string()),
        }
    }

    /// The `lcd` field of /run/ledd/status.json.
    pub fn status(&self, cfg: &LcdConfig) -> String {
        if !cfg.enabled {
            return "off".into();
        }
        match &self.state {
            State::Waiting => "waiting".into(),
            State::Ok(a) => format!("ok 0x{a:02x}"),
            State::NoLcd => "no LCD attached".into(),
            State::Unsupported(_) => "unsupported".into(),
            State::Error(e) => format!("error: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        addr: i64,
        v5: bool,
        sent: Vec<(String, String)>,
    }

    impl Mcu for Fake {
        fn set(&mut self, l: u8) -> Result<i64, RpcError> {
            Ok(i64::from(l))
        }
        fn get(&mut self) -> Result<i64, RpcError> {
            Ok(7)
        }
        fn mode(&mut self, m: u8) -> Result<i64, RpcError> {
            Ok(i64::from(m))
        }
        fn event(&mut self, _: u8) -> Result<i64, RpcError> {
            Ok(1)
        }
        fn lcd(&mut self, a: &str, b: &str) -> Result<i64, RpcError> {
            if !self.v5 {
                return Err(RpcError::NotProvided("lcd_text".into()));
            }
            self.sent.push((a.into(), b.into()));
            Ok(self.addr)
        }
    }

    const APD: &str = r#"{"version":1,"updated":100,"aps":[
        {"role":"lan","band":"5","channel":36,"clients":[{"mac":"02:00:00:00:00:0A","rx_bytes":1000,"tx_bytes":5000},{"mac":"02:00:00:00:00:0b","rx_bytes":0,"tx_bytes":0}]},
        {"role":"guest","band":"5","channel":36,"clients":[{"mac":"02:00:00:00:00:0c","rx_bytes":10,"tx_bytes":10}]}]}"#;
    const WAND: &str = r#"{"pid":1,"uptime_s":273600,"active":"server","wans":[{"name":"server","address":"192.0.2.2/24","healthy":true,"probe_rtt_ms":33.9},{"name":"ethernet","address":null,"healthy":true}]}"#;
    const ALERTD: &str = r#"{"version":1,"temperature_c":38.66}"#;
    /// For reading the lines in a test: the own characters as letters.
    fn show(l: &str) -> String {
        l.chars()
            .map(|c| match c {
                DOWN => 'v',
                HEART => '<',
                TUX => 'T',
                c => c,
            })
            .collect()
    }

    #[test]
    fn lines_are_16_characters() {
        assert_eq!(line("Internet", "up"), "Internet      up");
        assert_eq!(line("a-very-long-uplink-name", "34 ms"), "a-very-lon 34 ms");
        assert_eq!(line("", ""), " ".repeat(16));
        assert_eq!(line("x", "12345678901234567890"), "1234567890123456");
        assert_eq!([rate(0.0), rate(850e3), rate(999.6e3), rate(12.34e6), rate(250e6), rate(1.2e9)], ["0 kb/s", "850 kb/s", "1.0 Mb/s", "12.3 Mb/s", "250 Mb/s", "1.2 Gb/s"]);
        assert_eq!([bytes(0), bytes(850_000), bytes(12_300_000), bytes(1_400_000_000), bytes(120_000_000_000), bytes(999_600_000)], ["0.0kB", "850kB", "12MB", "1.4GB", "120GB", "1.0GB"]);
    }

    #[test]
    fn windows_from_the_status_files() {
        let mut s = Snap::parse(Some(APD), Some(WAND), Some(ALERTD));
        assert_eq!((s.online, s.devices, s.temp_c), (Some(true), Some((2, 1)), Some(38.66)));
        s.clock = Some((5, 7));
        let r = Some((12.34e6, 1.2e6));
        let flat: Vec<String> = [Page::Home, Page::Wifi].iter().flat_map(|p| page(*p, &s, r, 1_400_000_000, None)).collect();
        assert_eq!(flat.iter().map(|l| show(l)).collect::<Vec<_>>(), ["T All good 05:07", " 2+1 guest  39`C", "5G ch 36   today", "v12.3 Mb/s 1.4GB"].map(String::from));
        assert!(flat.iter().all(|l| l.chars().count() == W && l.is_ascii()), "{flat:?}");
        // no names, MACs or ping, ever
        assert!(!flat.iter().any(|l| l.contains("02:00") || l.contains("ms")));
        // a fun line instead of the devices
        assert_eq!(page(Page::Home, &s, r, 0, Some(FUN[0]))[1], " On guard!  39`C");
        assert!(FUN.iter().all(|f| f.len() <= 10));
        // nothing running yet, no clock
        let none = Snap::default();
        assert_eq!(page(Page::Home, &none, None, 0, None).map(|l| show(&l)), ["T Hello!        ", " --             "].map(String::from));
        assert_eq!(page(Page::Wifi, &none, None, 0, None).map(|l| show(&l)), ["WiFi         off", "v--        0.0kB"].map(String::from));
        // WAN down: said on the home screen, fun line or not
        let down = Snap::parse(None, Some(r#"{"uptime_s":5,"active":null,"wans":[]}"#), None);
        assert_eq!(down.online, Some(false));
        assert_eq!(page(Page::Home, &down, None, 0, Some(FUN[1])).map(|l| show(&l)), ["T Offline!      ", " no uplink      "].map(String::from));
        let unhealthy = Snap::parse(None, Some(r#"{"active":"server","wans":[{"name":"server","address":"192.0.2.2/24","healthy":false}]}"#), None);
        assert_eq!(unhealthy.online, Some(false));
        // hot, and nobody there
        let mut hot = s.clone();
        hot.temp_c = Some(72.0);
        assert_eq!(mood(&hot), "Too hot!");
        hot.temp_c = None;
        hot.devices = Some((0, 0));
        assert_eq!(mood(&hot), "Quiet");
        assert_eq!(page(Page::Home, &hot, None, 0, None)[1], line(" 0 devices", ""));
        hot.devices = Some((1, 2));
        assert_eq!(page(Page::Home, &hot, None, 0, None)[1], line(" 1+2 guests", ""));
    }

    #[test]
    fn meter_from_counters() {
        let mut m = Meter::default();
        let at = |t: i64, v: &[(&str, u64, u64)]| Some((t, v.iter().map(|(k, a, b)| (k.to_string(), (*a, *b))).collect()));
        m.update(&at(100, &[("a", 1000, 5000)]));
        assert_eq!(m.rate, None);
        m.update(&at(100, &[("a", 9999, 9999)]));
        assert_eq!(m.rate, None, "the same apd update");
        // 5 s later: a sent 10 kB up (rx) and got 1.25 MB down (tx); b joined (skipped)
        m.update(&at(105, &[("a", 11_000, 1_255_000), ("b", 7, 7)]));
        assert_eq!(m.rate, Some((2_000_000.0, 16_000.0)));
        // a's counters went back (reconnected): 0, not a huge number
        m.update(&at(110, &[("a", 5, 5), ("b", 7, 7)]));
        assert_eq!(m.rate, Some((0.0, 0.0)));
        // today: every download counted once, also over a gap too long for a rate
        assert_eq!(m.today, 1_250_000);
        m.update(&at(200, &[("a", 5, 1_000_005), ("b", 7, 7)]));
        assert_eq!((m.rate, m.today), (None, 2_250_000));
    }

    #[test]
    fn today_starts_again_at_midnight() {
        let cfg = LcdConfig::default();
        let mut l = Lcd::default();
        let mut m = Fake { addr: 0x27, v5: true, sent: vec![] };
        let snap = |day: Option<i64>, t: i64, tx: u64| Snap { day, counters: Some((t, [("a".to_string(), (0, tx))].into())), ..Snap::default() };
        // before the clock is set: counted, and kept for the first day
        l.step(&cfg, &snap(None, 100, 0), true, &mut m, 1000);
        l.step(&cfg, &snap(None, 105, 500), true, &mut m, 1005);
        l.step(&cfg, &snap(Some(20261216), 110, 800), true, &mut m, 1010);
        assert_eq!(l.meter.today, 800);
        // the next day: from 0
        l.step(&cfg, &snap(Some(20261217), 115, 1000), true, &mut m, 1015);
        assert_eq!(l.meter.today, 200);
        // the clock unknown again (it never is, but): kept
        l.step(&cfg, &snap(None, 120, 1100), true, &mut m, 1020);
        assert_eq!(l.meter.today, 300);
    }

    #[test]
    fn rotates_sends_changes_and_banners() {
        let cfg = LcdConfig::default();
        let s = Snap::parse(Some(APD), Some(WAND), Some(ALERTD));
        let mut l = Lcd::default();
        let mut m = Fake { addr: 0x27, v5: true, sent: vec![] };
        l.step(&cfg, &s, true, &mut m, 1000);
        assert_eq!(m.sent.len(), 1);
        assert_eq!(show(&m.sent[0].0), "T All good      ");
        assert_eq!(l.status(&cfg), "ok 0x27");
        // same text: not sent again until the window changes (10 s) or 30 s pass
        l.step(&cfg, &s, true, &mut m, 1009);
        assert_eq!(m.sent.len(), 1);
        l.step(&cfg, &s, true, &mut m, 1010);
        assert_eq!((m.sent[1].0.as_str(), show(&m.sent[1].1).as_str()), ("5G ch 36   today", "v--        0.0kB"));
        // a heart: the banner for 6 s, then the page it interrupted
        l.banner(1011, Banner::Heart);
        l.step(&cfg, &s, true, &mut m, 1011);
        assert_eq!(show(&m.sent[2].0), "T New device! < ");
        assert_eq!(m.sent[2].1, " joined the WiFi");
        l.step(&cfg, &s, true, &mut m, 1016);
        assert_eq!(m.sent.len(), 3);
        l.step(&cfg, &s, true, &mut m, 1017);
        assert_eq!(m.sent[3].0, "5G ch 36   today", "back to the window it interrupted, for its full time");
        l.step(&cfg, &s, true, &mut m, 1036);
        assert_eq!(m.sent.len(), 4);
        // the second home screen has a fun line
        l.step(&cfg, &s, true, &mut m, 1037);
        assert_eq!(m.sent[4].1, line(&format!(" {}", FUN[0]), "39`C"));
        l.step(&cfg, &s, true, &mut m, 1042);
        assert_eq!(m.sent.len(), 5);
        // the MCU restarts: sent again as soon as it answers
        l.step(&cfg, &s, false, &mut m, 1043);
        l.step(&cfg, &s, true, &mut m, 1044);
        assert_eq!(m.sent.len(), 6);
        // no LCD attached: asked every 30 s only, whatever the pages do
        m.addr = 0;
        l.step(&cfg, &s, true, &mut m, 1047);
        assert_eq!(l.status(&cfg), "no LCD attached");
        let n = m.sent.len();
        for t in 1048..1077 {
            l.step(&cfg, &s, true, &mut m, t);
        }
        assert_eq!(m.sent.len(), n);
        l.step(&cfg, &s, true, &mut m, 1077);
        assert_eq!(m.sent.len(), n + 1);
        // a sketch without lcd_text: asked again after 5 min
        m.v5 = false;
        l.step(&cfg, &s, true, &mut m, 1110);
        assert_eq!(l.status(&cfg), "unsupported");
        m.v5 = true;
        m.addr = 0x27;
        l.step(&cfg, &s, true, &mut m, 1111);
        assert_eq!(m.sent.len(), n + 1);
        l.step(&cfg, &s, true, &mut m, 1110 + UNSUPPORTED_RETRY_S);
        assert_eq!(m.sent.len(), n + 2);
        // switched off: blanked once
        let off = LcdConfig { enabled: false, ..cfg };
        l.step(&off, &s, true, &mut m, 1500);
        assert_eq!(m.sent.last().unwrap().0, " ".repeat(16));
        let n = m.sent.len();
        l.step(&off, &s, true, &mut m, 1600);
        assert_eq!((m.sent.len(), l.status(&off).as_str()), (n, "off"));
    }
}
