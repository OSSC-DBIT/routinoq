//! Tux's animations (sketch v4, system/mcu-matrix/ossc_matrix):
//! - the sketch shows Tux running from its start until ledd says the router is up: `led_mode(1)`
//!   (idle with random animations) or `led_mode(2)` (calm). "Up" is apd's status file being fresh
//!   (the Wi-Fi is on). The mode is sent again every few seconds, because every arduino-router
//!   restart resets the MCU, and the sketch then starts over in its boot run.
//! - a device that joins the Wi-Fi for the first time ever gets a heart: `led_event(1)`. The MACs
//!   seen are kept in the state directory (`known-devices`), so a known device reconnecting shows
//!   nothing, unless it was away for 5 min or more: then Tux waves hello (`led_event(2)`; not in the
//!   first 2 min after ledd sees the Wi-Fi, when every device reconnects; at most one every 20 s).
//!   On the very first run (no file yet) the devices already connected are learnt
//!   silently. No heart while the matrix is off (level 0): the device is learnt anyway.
//!
//! A sketch without `led_mode` (v3) is left alone and asked again every 5 min. Pure apart from the
//! MCU link and the file helpers: the state machine takes the clock and the station list.

use crate::config::Effects;
use crate::daemon::{Mcu, Status};
use crate::rpc::RpcError;
use std::collections::HashSet;
use std::path::Path;

pub const MODE_EVERY_S: i64 = 5;
pub const UNSUPPORTED_RETRY_S: i64 = 300;
/// apd's status counts as "router up" when written within this many seconds.
pub const APD_FRESH_S: i64 = 60;
/// The most MACs kept; the oldest are forgotten first.
pub const KNOWN_MAX: usize = 4096;
pub const APD_STATUS: &str = "/run/apd/status.json";
pub const KNOWN_FILE: &str = "known-devices";
/// Without a known-devices file (the first run), the devices seen in this many seconds are learnt
/// silently: at the first boot with this ledd the household's phones reconnect one by one.
pub const LEARN_S: i64 = 600;
/// A known device away at least this long gets a hello when it comes back.
pub const AWAY_S: i64 = 300;
/// No hellos this long after the first station list (at boot every device reconnects).
pub const SETTLE_S: i64 = 120;
/// At most one hello this often.
pub const HELLO_GAP_S: i64 = 20;

pub const MODE_IDLE: u8 = 1;
pub const MODE_CALM: u8 = 2;
pub const EVENT_HEART: u8 = 1;
pub const EVENT_HELLO: u8 = 2;

/// The Wi-Fi clients in apd's status file (docs/status-files.md).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stations {
    pub updated: i64,
    /// (guest network?, MAC in lower case)
    pub clients: Vec<(bool, String)>,
}

fn valid_mac(m: &str) -> bool {
    m.len() == 17
        && m.split(':').count() == 6
        && m.split(':')
            .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// None: unreadable (apd not running, or not yet).
pub fn parse_apd(text: &str) -> Option<Stations> {
    let v: serde_json::Value = serde_json::from_str(text).ok()?;
    let updated = v.get("updated")?.as_i64()?;
    let mut clients = Vec::new();
    for ap in v
        .get("aps")
        .and_then(|a| a.as_array())
        .into_iter()
        .flatten()
    {
        let guest = ap.get("role").and_then(|r| r.as_str()) == Some("guest");
        for c in ap
            .get("clients")
            .and_then(|c| c.as_array())
            .into_iter()
            .flatten()
        {
            if let Some(m) = c
                .get("mac")
                .and_then(|m| m.as_str())
                .map(str::to_ascii_lowercase)
                .filter(|m| valid_mac(m))
            {
                clients.push((guest, m));
            }
        }
    }
    Some(Stations { updated, clients })
}

/// The devices seen so far, oldest first.
#[derive(Debug, Default)]
pub struct Known {
    order: Vec<String>,
    set: HashSet<String>,
    /// The file existed when ledd started (false: learn the first devices silently).
    pub existed: bool,
    pub dirty: bool,
}

impl Known {
    /// A missing or unreadable file is an empty list that did not exist.
    pub fn load(path: Option<&Path>) -> Known {
        let mut k = Known::default();
        let Some(text) = path.and_then(|p| std::fs::read_to_string(p).ok()) else {
            return k;
        };
        k.existed = true;
        for l in text.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
            if valid_mac(l) {
                k.insert(&l.to_ascii_lowercase());
            }
        }
        k.dirty = false;
        k
    }

    /// true: it is new.
    pub fn insert(&mut self, mac: &str) -> bool {
        if self.set.contains(mac) {
            return false;
        }
        self.set.insert(mac.to_string());
        self.order.push(mac.to_string());
        if self.order.len() > KNOWN_MAX {
            let old = self.order.remove(0);
            self.set.remove(&old);
        }
        self.dirty = true;
        true
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn render(&self) -> String {
        let mut t = String::from(
            "# ledd: devices seen on the Wi-Fi, oldest first (a device not listed gets a heart when it joins)\n",
        );
        for m in &self.order {
            t.push_str(m);
            t.push('\n');
        }
        t
    }

    /// Write atomically, mode 0600 (MACs are personal data).
    pub fn save(&mut self, path: &Path) -> std::io::Result<()> {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let dir = path.parent().unwrap_or(Path::new("."));
        let tmp = dir.join(format!(".{KNOWN_FILE}.{}", std::process::id()));
        let r = (|| {
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&tmp)?;
            f.write_all(self.render().as_bytes())?;
            f.sync_all()?;
            std::fs::rename(&tmp, path)
        })();
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        } else {
            self.dirty = false;
            self.existed = true;
        }
        r
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Support {
    Unknown,
    Yes,
    /// The sketch has no `led_mode`: ask again at this time.
    No(i64),
}

/// What one step did (for the log; never MACs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Note {
    RouterUp,
    /// The first run (no known-devices file yet): these many devices learnt without hearts.
    Learnt(usize),
    /// New devices, and whether the heart was played.
    NewDevices(usize, bool),
    /// Known devices back after 5 min or more, and whether Tux waved.
    Back(usize, bool),
    Mode(u8),
    Unsupported,
}

pub struct Fx {
    pub up: bool,
    pub support: Support,
    pub known: Known,
    seeded: bool,
    /// The first run: devices are learnt silently until then.
    learn_until: Option<i64>,
    /// No hellos before this (SETTLE_S after the first station list).
    watch_from: Option<i64>,
    /// When each device was last in the station list (only the last AWAY_S: older is "away").
    last_seen: std::collections::HashMap<String, i64>,
    /// The last led_mode call (mode, time), and the mode the sketch confirmed.
    mode_try: Option<(u8, i64)>,
    mode_ok: Option<u8>,
    pub hearts: u64,
    pub last_heart: Option<i64>,
    pub hellos: u64,
    pub last_hello: Option<i64>,
    pub error: Option<String>,
}

impl Fx {
    pub fn new(known: Known) -> Fx {
        Fx {
            up: false,
            support: Support::Unknown,
            known,
            seeded: false,
            learn_until: None,
            watch_from: None,
            last_seen: std::collections::HashMap::new(),
            mode_try: None,
            mode_ok: None,
            hearts: 0,
            last_heart: None,
            hellos: 0,
            last_hello: None,
            error: None,
        }
    }

    /// A new config: send the (maybe changed) mode at once.
    pub fn reconfigure(&mut self) {
        self.mode_try = None;
    }

    pub fn step(
        &mut self,
        cfg: &Effects,
        level: u8,
        mcu_ok: bool,
        st: Option<&Stations>,
        mcu: &mut dyn Mcu,
        now: i64,
    ) -> Vec<Note> {
        let mut notes = Vec::new();
        if !self.up && st.is_some_and(|s| now.abs_diff(s.updated) <= APD_FRESH_S as u64) {
            self.up = true;
            notes.push(Note::RouterUp);
        }
        // led_mode only once led_level works: right after boot (and after each router restart) the
        // sketch has not registered its methods yet, which is not "an older sketch"
        if !mcu_ok {
            self.mode_try = None;
            self.mode_ok = None;
            if matches!(self.support, Support::No(_)) {
                self.support = Support::Unknown;
            }
        } else if self.up {
            self.send_mode(cfg, mcu, now, &mut notes);
        }
        let Some(st) = st else { return notes };
        let first = !self.seeded;
        if first {
            self.seeded = true;
            self.watch_from = Some(now + SETTLE_S);
            if !self.known.existed {
                self.learn_until = Some(now + LEARN_S);
                self.known.dirty = true; // the file exists from now on, even empty
            }
        }
        let learning = self.learn_until.is_some_and(|t| now < t);
        if !learning {
            self.learn_until = None;
        }
        let watching = self.watch_from.is_some_and(|t| now >= t);
        // every device is learnt; only the wanted networks get a heart or a hello
        let (mut learnt, mut new, mut back) = (0, 0, 0);
        let (mut heart_worthy, mut hello_worthy) = (false, false);
        for (guest, m) in &st.clients {
            let wanted = !guest || cfg.guests;
            if self.known.insert(m) {
                if learning {
                    learnt += 1;
                } else {
                    new += 1;
                    heart_worthy |= wanted;
                }
            } else if watching && self.last_seen.get(m).is_none_or(|t| now - t >= AWAY_S) {
                back += 1;
                hello_worthy |= wanted;
            }
            self.last_seen.insert(m.clone(), now);
        }
        // a device not seen for AWAY_S is "away" whether listed or not: keeps the map small
        self.last_seen.retain(|_, t| (0..AWAY_S).contains(&(now - *t)));
        if (first && learning) || learnt > 0 {
            notes.push(Note::Learnt(learnt));
        }
        let ready = level > 0 && self.up && self.support == Support::Yes;
        if new > 0 {
            let mut played = false;
            if heart_worthy && cfg.new_device_heart && ready {
                if let Ok(1) = mcu.event(EVENT_HEART) {
                    played = true;
                    self.hearts += 1;
                    self.last_heart = Some(now);
                }
            }
            notes.push(Note::NewDevices(new, played));
        }
        if back > 0 {
            let mut played = false;
            let gap = self.last_hello.is_none_or(|t| !(0..HELLO_GAP_S).contains(&(now - t)));
            if hello_worthy && cfg.hello_wave && ready && gap {
                if let Ok(1) = mcu.event(EVENT_HELLO) {
                    played = true;
                    self.hellos += 1;
                    self.last_hello = Some(now);
                }
            }
            notes.push(Note::Back(back, played));
        }
        notes
    }

    fn send_mode(&mut self, cfg: &Effects, mcu: &mut dyn Mcu, now: i64, notes: &mut Vec<Note>) {
        if let Support::No(at) = self.support {
            if now < at {
                return;
            }
        }
        let m = if cfg.animations { MODE_IDLE } else { MODE_CALM };
        if self
            .mode_try
            .is_some_and(|(tm, t)| tm == m && (0..MODE_EVERY_S).contains(&(now - t)))
        {
            return;
        }
        self.mode_try = Some((m, now));
        match mcu.mode(m) {
            Ok(v) if v == i64::from(m) => {
                self.support = Support::Yes;
                self.error = None;
                if self.mode_ok != Some(m) {
                    notes.push(Note::Mode(m));
                }
                self.mode_ok = Some(m);
            }
            Err(RpcError::NotProvided(_)) => {
                if !matches!(self.support, Support::No(_)) {
                    notes.push(Note::Unsupported);
                }
                self.support = Support::No(now + UNSUPPORTED_RETRY_S);
                self.error = None;
                self.mode_ok = None;
            }
            Ok(v) => {
                self.error = Some(format!("led_mode({m}) answered {v}"));
                self.mode_ok = None;
            }
            Err(e) => {
                // the level loop reports and backs off for router/MCU trouble; try again shortly
                self.error = Some(e.to_string());
                self.mode_ok = None;
            }
        }
    }

    /// The effects' fields of /run/ledd/status.json.
    pub fn fill(&self, s: &mut Status) {
        s.router_up = self.up;
        s.effects = match (&self.support, &self.error) {
            (_, _) if !self.up => "waiting".into(),
            (Support::No(_), _) => "unsupported".into(),
            (_, Some(e)) => format!("error: {e}"),
            (Support::Yes, None) => "ok".into(),
            (Support::Unknown, None) => "waiting".into(),
        };
        s.known_devices = self.known.len();
        s.hearts = self.hearts;
        s.last_heart = self.last_heart;
        s.hellos = self.hellos;
        s.last_hello = self.last_hello;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        v4: bool,
        down: bool,
        calls: Vec<String>,
    }

    impl Mcu for Fake {
        fn set(&mut self, l: u8) -> Result<i64, RpcError> {
            Ok(i64::from(l))
        }
        fn get(&mut self) -> Result<i64, RpcError> {
            Ok(7)
        }
        fn mode(&mut self, m: u8) -> Result<i64, RpcError> {
            self.calls.push(format!("mode {m}"));
            if self.down {
                return Err(RpcError::Io("connection refused".into()));
            }
            if !self.v4 {
                return Err(RpcError::NotProvided("led_mode".into()));
            }
            Ok(i64::from(m))
        }
        fn event(&mut self, e: u8) -> Result<i64, RpcError> {
            self.calls.push(format!("event {e}"));
            Ok(1)
        }
    }

    // test MACs (locally administered, not real devices)
    const A: &str = "02:00:00:00:00:0a";
    const B: &str = "02:00:00:00:00:0b";
    const G: &str = "02:00:00:00:00:0c";

    fn apd(updated: i64, lan: &[&str], guest: &[&str]) -> String {
        let cl = |ms: &[&str]| {
            ms.iter()
                .map(|m| format!("{{\"mac\":\"{}\",\"signal_dbm\":-50}}", m.to_uppercase()))
                .collect::<Vec<_>>()
                .join(",")
        };
        format!(
            "{{\"version\":1,\"updated\":{updated},\"aps\":[{{\"role\":\"lan\",\"clients\":[{}]}},{{\"role\":\"guest\",\"clients\":[{}]}}]}}",
            cl(lan),
            cl(guest)
        )
    }

    fn on() -> Effects {
        Effects::default()
    }

    #[test]
    fn parses_apd_status() {
        let s = parse_apd(&apd(100, &[A], &[G])).unwrap();
        assert_eq!(
            s,
            Stations {
                updated: 100,
                clients: vec![(false, A.into()), (true, G.into())]
            }
        );
        assert_eq!(
            parse_apd("{\"version\":1,\"updated\":5}").unwrap().clients,
            vec![]
        );
        assert!(parse_apd("not json").is_none());
        assert!(parse_apd("{\"aps\":[]}").is_none(), "no updated");
        // junk MACs are skipped
        assert_eq!(
            parse_apd(
                "{\"updated\":1,\"aps\":[{\"role\":\"lan\",\"clients\":[{\"mac\":\"zz\"},{}]}]}"
            )
            .unwrap()
            .clients,
            vec![]
        );
    }

    #[test]
    fn boot_then_up_then_mode_resent() {
        let mut fx = Fx::new(Known::default());
        let mut m = Fake {
            v4: true,
            down: false,
            calls: vec![],
        };
        // no apd yet: nothing sent, the sketch keeps running Tux across
        assert_eq!(fx.step(&on(), 7, true, None, &mut m, 1000), vec![]);
        let mut st = Status::empty();
        fx.fill(&mut st);
        assert_eq!((st.router_up, st.effects.as_str()), (false, "waiting"));
        // a stale apd file (from before a crash) is not "up"
        let stale = parse_apd(&apd(800, &[], &[])).unwrap();
        assert_eq!(
            fx.step(&on(), 7, true, Some(&stale), &mut m, 1000),
            vec![Note::Learnt(0)]
        );
        assert!(m.calls.is_empty());
        let s = parse_apd(&apd(1001, &[], &[])).unwrap();
        assert_eq!(
            fx.step(&on(), 7, true, Some(&s), &mut m, 1002),
            vec![Note::RouterUp, Note::Mode(1)]
        );
        // again every 5 s (an MCU reset starts the sketch over in its boot run)
        assert_eq!(fx.step(&on(), 7, true, Some(&s), &mut m, 1006), vec![]);
        assert_eq!(fx.step(&on(), 7, true, Some(&s), &mut m, 1007), vec![]);
        assert_eq!(m.calls, ["mode 1", "mode 1"]);
        // "up" stays even when apd's file goes stale or away
        assert_eq!(fx.step(&on(), 7, true, None, &mut m, 1012), vec![]);
        assert_eq!(m.calls.len(), 3);
        // animations off: calm mode, sent at once after a reload
        fx.reconfigure();
        let calm = Effects {
            animations: false,
            ..on()
        };
        assert_eq!(fx.step(&calm, 7, true, None, &mut m, 1013), vec![Note::Mode(2)]);
        fx.fill(&mut st);
        assert_eq!((st.router_up, st.effects.as_str()), (true, "ok"));
        // router trouble: reported, retried 5 s later
        m.down = true;
        assert_eq!(fx.step(&calm, 7, true, None, &mut m, 1018), vec![]);
        fx.fill(&mut st);
        assert!(
            st.effects.starts_with("error: router socket"),
            "{}",
            st.effects
        );
        m.down = false;
        assert_eq!(fx.step(&calm, 7, true, None, &mut m, 1022), vec![]);
        assert_eq!(fx.step(&calm, 7, true, None, &mut m, 1023), vec![Note::Mode(2)]);
    }

    #[test]
    fn v3_sketch_is_left_alone() {
        let mut fx = Fx::new(Known::default());
        let mut m = Fake {
            v4: false,
            down: false,
            calls: vec![],
        };
        let s = parse_apd(&apd(10, &[A], &[])).unwrap();
        assert_eq!(
            fx.step(&on(), 7, true, Some(&s), &mut m, 10),
            vec![Note::RouterUp, Note::Unsupported, Note::Learnt(1)]
        );
        let s2 = parse_apd(&apd(20, &[A, B], &[])).unwrap();
        // (first run: learnt silently for 10 min)
        assert_eq!(fx.step(&on(), 7, true, Some(&s2), &mut m, 20), vec![Note::Learnt(1)]);
        // after that a new device is learnt, but no heart without v4
        let s3 = parse_apd(&apd(20 + LEARN_S, &[A, B, G], &[])).unwrap();
        assert_eq!(fx.step(&on(), 7, true, Some(&s3), &mut m, 20 + LEARN_S), vec![Note::NewDevices(1, false), Note::Back(2, false)]);
        assert_eq!(m.calls, ["mode 1", "mode 1"], "asked at 10 s, then not again for 5 min");
        let mut st = Status::empty();
        fx.fill(&mut st);
        assert_eq!(st.effects, "unsupported");
        // the new sketch is flashed: found at the next try
        m.v4 = true;
        assert_eq!(
            fx.step(&on(), 7, true, None, &mut m, 20 + LEARN_S + UNSUPPORTED_RETRY_S),
            vec![Note::Mode(1)]
        );
    }

    #[test]
    fn sketch_still_starting_is_not_an_old_sketch() {
        // at boot apd is up before the sketch has registered its methods: led_level fails too, so
        // led_mode waits for it instead of concluding "v3" for 5 min
        let mut fx = Fx::new(Known::default());
        let mut m = Fake { v4: false, down: false, calls: vec![] };
        let s = parse_apd(&apd(100, &[], &[])).unwrap();
        assert_eq!(fx.step(&on(), 7, false, Some(&s), &mut m, 100), vec![Note::RouterUp, Note::Learnt(0)]);
        assert!(m.calls.is_empty(), "no led_mode before led_level works");
        m.v4 = true;
        assert_eq!(fx.step(&on(), 7, true, Some(&s), &mut m, 113), vec![Note::Mode(1)]);
        // a router restart resets the MCU: led_level fails, then the mode is sent again at once
        assert_eq!(fx.step(&on(), 7, false, None, &mut m, 120), vec![]);
        assert_eq!(fx.step(&on(), 7, true, None, &mut m, 121), vec![Note::Mode(1)]);
        // "unsupported" is forgotten when the level path fails (a reflash), and asked again at once
        m.v4 = false;
        fx.reconfigure();
        assert_eq!(fx.step(&on(), 7, true, None, &mut m, 130), vec![Note::Unsupported]);
        assert_eq!(fx.step(&on(), 7, false, None, &mut m, 131), vec![]);
        m.v4 = true;
        assert_eq!(fx.step(&on(), 7, true, None, &mut m, 132), vec![Note::Mode(1)]);
    }

    #[test]
    fn first_run_learns_for_ten_minutes_and_writes_the_file() {
        let mut fx = Fx::new(Known::default());
        let mut m = Fake { v4: true, down: false, calls: vec![] };
        let s = parse_apd(&apd(1000, &[], &[])).unwrap();
        assert_eq!(fx.step(&on(), 7, true, Some(&s), &mut m, 1000), vec![Note::RouterUp, Note::Mode(1), Note::Learnt(0)]);
        assert!(fx.known.dirty, "an empty file is written, so the next start is not a first run");
        // phones reconnecting after the first boot: no hearts
        let s = parse_apd(&apd(1200, &[A], &[G])).unwrap();
        assert_eq!(fx.step(&on(), 7, true, Some(&s), &mut m, 1200), vec![Note::Learnt(2)]);
        // after 10 min a device never seen gets its heart
        let s = parse_apd(&apd(1000 + LEARN_S, &[A, B], &[G])).unwrap();
        assert_eq!(fx.step(&on(), 7, true, Some(&s), &mut m, 1000 + LEARN_S), vec![Note::NewDevices(1, true), Note::Back(2, true)]);
        assert_eq!((fx.hearts, fx.hellos), (1, 1));
        assert_eq!(m.calls[m.calls.len() - 2..], ["event 1".to_string(), "event 2".to_string()]);
    }

    #[test]
    fn hello_when_a_known_device_comes_back() {
        let mut known = Known::default();
        for mac in [A, B, G] {
            known.insert(mac);
        }
        known.existed = true;
        let mut fx = Fx::new(known);
        let mut m = Fake { v4: true, down: false, calls: vec![] };
        let at = |t: i64, lan: &[&str], guest: &[&str]| parse_apd(&apd(t, lan, guest)).unwrap();
        // boot: A reconnects in the first 2 min: no hello
        assert_eq!(fx.step(&on(), 7, true, Some(&at(0, &[], &[])), &mut m, 0), vec![Note::RouterUp, Note::Mode(1)]);
        assert_eq!(fx.step(&on(), 7, true, Some(&at(60, &[A], &[])), &mut m, 60), vec![]);
        // B joins after the settle time, never seen since ledd started: hello
        assert_eq!(fx.step(&on(), 7, true, Some(&at(130, &[A, B], &[])), &mut m, 130), vec![Note::Back(1, true)]);
        assert_eq!(m.calls.last().unwrap(), "event 2");
        // B drops for 1 min and rejoins: nothing (roaming, power save)
        assert_eq!(fx.step(&on(), 7, true, Some(&at(140, &[A], &[])), &mut m, 140), vec![]);
        assert_eq!(fx.step(&on(), 7, true, Some(&at(200, &[A, B], &[])), &mut m, 200), vec![]);
        // A stays connected (listed every 5 s), then both are away
        assert_eq!(fx.step(&on(), 7, true, Some(&at(210, &[A], &[])), &mut m, 210), vec![]);
        let mut t = 210;
        while t < 520 {
            t += 5;
            let _ = fx.step(&on(), 7, true, Some(&at(t, &[A], &[])), &mut m, t);
        }
        assert_eq!(fx.step(&on(), 7, true, Some(&at(t, &[], &[])), &mut m, t), vec![]);
        // (A away from now on)
        let (b_back, a_back) = (t + AWAY_S, t + AWAY_S + 5);
        let mut n = vec![];
        for k in t + 1..=b_back {
            n = fx.step(&on(), 7, true, Some(&at(k, &[], &[])), &mut m, k);
        }
        assert_eq!(n, vec![]);
        assert_eq!(fx.step(&on(), 7, true, Some(&at(b_back, &[B], &[])), &mut m, b_back + 1), vec![Note::Back(1, true)]);
        // A back 5 s later: within 20 s of the last hello, so no second wave
        assert_eq!(fx.step(&on(), 7, true, Some(&at(a_back, &[A, B], &[])), &mut m, a_back), vec![Note::Back(1, false)]);
        // a guest with guests off, hellos off, and the matrix off: no wave
        fx.last_hello = None;
        let gone = a_back + AWAY_S + 30;
        assert_eq!(fx.step(&Effects { guests: false, ..on() }, 7, true, Some(&at(gone, &[], &[G])), &mut m, gone), vec![Note::Back(1, false)]);
        let gone = gone + AWAY_S + 30;
        assert_eq!(fx.step(&Effects { hello_wave: false, ..on() }, 7, true, Some(&at(gone, &[A], &[])), &mut m, gone), vec![Note::Back(1, false)]);
        let gone = gone + AWAY_S + 30;
        assert_eq!(fx.step(&on(), 0, true, Some(&at(gone, &[B], &[])), &mut m, gone), vec![Note::Back(1, false)]);
        let mut st = Status::empty();
        fx.fill(&mut st);
        assert_eq!(st.hellos, 2);
    }

    #[test]
    fn hearts_for_new_devices_only() {
        let mut known = Known::default();
        known.insert(A);
        known.existed = true;
        known.dirty = false;
        let mut fx = Fx::new(known);
        let mut m = Fake {
            v4: true,
            down: false,
            calls: vec![],
        };
        // A is known: reconnecting shows nothing
        let s = parse_apd(&apd(100, &[A], &[])).unwrap();
        assert_eq!(
            fx.step(&on(), 7, true, Some(&s), &mut m, 100),
            vec![Note::RouterUp, Note::Mode(1)]
        );
        assert!(!fx.known.dirty);
        // B is new: one heart
        let s = parse_apd(&apd(103, &[A, B], &[])).unwrap();
        assert_eq!(
            fx.step(&on(), 7, true, Some(&s), &mut m, 103),
            vec![Note::NewDevices(1, true)]
        );
        assert_eq!(m.calls.last().unwrap(), "event 1");
        assert!(fx.known.dirty);
        // B again (still connected, or later): nothing
        assert_eq!(fx.step(&on(), 7, true, Some(&s), &mut m, 104), vec![]);
        // a new guest with guests off: learnt, no heart
        let s = parse_apd(&apd(105, &[A, B], &[G])).unwrap();
        let no_guests = Effects {
            guests: false,
            ..on()
        };
        assert_eq!(
            fx.step(&no_guests, 7, true, Some(&s), &mut m, 105),
            vec![Note::NewDevices(1, false)]
        );
        // at night (level 0): learnt, no heart, and none later in the day
        let c = "02:00:00:00:00:0d";
        let s = parse_apd(&apd(106, &[A, B, c], &[G])).unwrap();
        assert_eq!(
            fx.step(&on(), 0, true, Some(&s), &mut m, 106),
            vec![Note::NewDevices(1, false)]
        );
        assert_eq!(fx.step(&on(), 7, true, Some(&s), &mut m, 107), vec![]);
        // hearts off
        let s = parse_apd(&apd(110, &["02:00:00:00:00:0e"], &[])).unwrap();
        assert_eq!(
            fx.step(
                &Effects {
                    new_device_heart: false,
                    ..on()
                },
                7,
                true,
                Some(&s),
                &mut m,
                110
            ),
            vec![Note::NewDevices(1, false)]
        );
        let mut st = Status::empty();
        fx.fill(&mut st);
        assert_eq!(
            (st.known_devices, st.hearts, st.last_heart),
            (5, 1, Some(103))
        );
    }

    #[test]
    fn known_file_roundtrip_and_cap() {
        let dir = std::env::temp_dir().join(format!("ledd-known-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(KNOWN_FILE);
        let k = Known::load(Some(&p));
        assert!(!k.existed && k.len() == 0);
        let mut k = Known::default();
        assert!(k.insert(A) && k.insert(B) && !k.insert(A));
        k.save(&p).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&p).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::write(
            &p,
            format!(
                "{}02:00:00:00:00:FF\nnot a mac\n",
                std::fs::read_to_string(&p).unwrap()
            ),
        )
        .unwrap();
        let k = Known::load(Some(&p));
        assert!(k.existed && !k.dirty);
        assert_eq!(k.order, [A, B, "02:00:00:00:00:ff"]);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
        let mut k = Known::default();
        for i in 0..KNOWN_MAX + 2 {
            k.insert(&format!("02:00:00:00:{:02x}:{:02x}", i / 256, i % 256));
        }
        assert_eq!(k.len(), KNOWN_MAX);
        assert!(
            !k.set.contains("02:00:00:00:00:00")
                && !k.set.contains("02:00:00:00:00:01")
                && k.set.contains("02:00:00:00:00:02")
        );
    }
}
