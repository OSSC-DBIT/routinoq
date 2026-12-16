//! `ledd run`: keeps the matrix at the wanted level. Sends the level when it changes, checks it
//! with `led_get` every 30 s (the MCU restarts at full brightness whenever the router restarts
//! it) and sends it again every 5 min regardless; failures are retried with backoff (5 s doubling
//! to 60 s). The state machine takes the clock and the MCU link as arguments, so it is tested
//! without a socket.

use crate::config::Config;
use crate::level::{Want, wanted};
use crate::rpc::RpcError;
use rtime::Tz;
use serde::Serialize;

pub const CHECK_EVERY_S: i64 = 30;
pub const RESEND_EVERY_S: i64 = 300;
pub const RETRY_FIRST_S: i64 = 5;
pub const RETRY_MAX_S: i64 = 60;

/// The MCU as the daemon sees it.
pub trait Mcu {
    fn set(&mut self, level: u8) -> Result<i64, RpcError>;
    fn get(&mut self) -> Result<i64, RpcError>;
    /// `led_mode` (sketch v4): 1 idle with animations, 2 calm.
    fn mode(&mut self, m: u8) -> Result<i64, RpcError>;
    /// `led_event` (sketch v4): 1 heart; answers 1 if it plays.
    fn event(&mut self, e: u8) -> Result<i64, RpcError>;
    /// `lcd_text` (sketch v5): the LCD's I2C address, 0 = no LCD, -1 = busy.
    fn lcd(&mut self, _line1: &str, _line2: &str) -> Result<i64, RpcError> {
        Err(RpcError::NotProvided("lcd_text".into()))
    }
    /// `led_play` (sketch v6): animation N; answers 1 if it plays.
    fn play(&mut self, _anim: u8) -> Result<i64, RpcError> {
        Err(RpcError::NotProvided("led_play".into()))
    }
    /// `lcd_tux` (sketch v6): a move of the LCD's Tux (1..5); the LCD's address.
    fn lcd_tux(&mut self, _m: u8) -> Result<i64, RpcError> {
        Err(RpcError::NotProvided("lcd_tux".into()))
    }
}

/// /run/ledd/status.json (docs/status-files.md).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub version: u32,
    pub updated: i64,
    /// What the MCU confirmed last (null until it answers).
    pub level: Option<u8>,
    pub wanted: u8,
    pub night: bool,
    pub next_change: Option<i64>,
    /// "ok" or "error: <text>"
    pub mcu: String,
    // added with sketch v4 (effects.rs); filled by Fx::fill
    /// apd's status was fresh once: the sketch was told the router is up.
    pub router_up: bool,
    /// "waiting" | "ok" | "unsupported" (a sketch without led_mode) | "error: <text>"
    pub effects: String,
    pub known_devices: usize,
    pub hearts: u64,
    pub last_heart: Option<i64>,
    pub hellos: u64,
    pub last_hello: Option<i64>,
    /// The 16x2 LCD (sketch v5): "ok 0x27" | "no LCD attached" | "waiting" | "unsupported" | "off" | "error: <text>"
    pub lcd: String,
    // added with the admin page's demos (demo.rs); filled by Demo::fill
    /// What the LED page offers: (name, button label) for the matrix and for the LCD.
    pub demos: crate::demo::Demos,
    /// The last demo played, e.g. "matrix Dance: playing" (null: none since ledd started).
    pub last_demo: Option<String>,
    pub last_demo_at: Option<i64>,
}

impl Status {
    #[cfg(test)]
    pub fn empty() -> Status {
        Status { version: 1, updated: 0, level: None, wanted: 7, night: false, next_change: None, mcu: String::new(), router_up: false, effects: "waiting".into(), known_devices: 0, hearts: 0, last_heart: None, hellos: 0, last_hello: None, lcd: "waiting".into(), demos: crate::demo::Demos::default(), last_demo: None, last_demo_at: None }
    }
}

pub struct Daemon {
    pub cfg: Config,
    /// The level the MCU confirmed, and when it was sent or checked.
    confirmed: Option<u8>,
    sent_at: i64,
    checked_at: i64,
    retry_at: i64,
    backoff: i64,
    pub mcu: Result<(), String>,
    pub want: Want,
}

/// What one step did (for the log).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Did {
    Nothing,
    Sent(u8),
    Checked,
    Failed(String),
}

impl Daemon {
    pub fn new(cfg: Config) -> Daemon {
        let want = Want { level: cfg.brightness, night: false, next_change: None };
        Daemon { cfg, confirmed: None, sent_at: i64::MIN / 2, checked_at: i64::MIN / 2, retry_at: i64::MIN / 2, backoff: RETRY_FIRST_S, mcu: Err("not contacted yet".into()), want }
    }

    /// A new config (SIGHUP): send its level at once.
    pub fn reconfigure(&mut self, cfg: Config) {
        self.cfg = cfg;
        self.retry_at = i64::MIN / 2;
        self.sent_at = i64::MIN / 2;
    }

    fn fail(&mut self, now: i64, e: &RpcError) -> Did {
        self.confirmed = None;
        self.retry_at = now + self.backoff;
        self.backoff = (self.backoff * 2).min(RETRY_MAX_S);
        let text = e.to_string();
        self.mcu = Err(text.clone());
        Did::Failed(text)
    }

    pub fn step(&mut self, mcu: &mut dyn Mcu, tz: &Tz, now: i64) -> Did {
        self.want = wanted(&self.cfg, tz, now);
        let lvl = self.want.level;
        let due = self.confirmed != Some(lvl) || now - self.sent_at >= RESEND_EVERY_S;
        if now < self.retry_at {
            return Did::Nothing;
        }
        if due {
            return match mcu.set(lvl) {
                Ok(v) if v == i64::from(lvl) => {
                    self.confirmed = Some(lvl);
                    self.sent_at = now;
                    self.checked_at = now;
                    self.backoff = RETRY_FIRST_S;
                    self.mcu = Ok(());
                    Did::Sent(lvl)
                }
                Ok(v) => self.fail(now, &RpcError::Bad(format!("led_level({lvl}) answered {v}"))),
                Err(e) => self.fail(now, &e),
            };
        }
        if now - self.checked_at >= CHECK_EVERY_S {
            self.checked_at = now;
            return match mcu.get() {
                Ok(v) if v == i64::from(lvl) => {
                    self.mcu = Ok(());
                    Did::Checked
                }
                Ok(_) => {
                    // the MCU restarted (full brightness) or someone else set it: send again now
                    self.confirmed = None;
                    self.step(mcu, tz, now)
                }
                Err(e) => self.fail(now, &e),
            };
        }
        Did::Nothing
    }

    pub fn status(&self, now: i64) -> Status {
        Status {
            version: 1,
            updated: now,
            level: self.confirmed,
            wanted: self.want.level,
            night: self.want.night,
            next_change: self.want.next_change,
            mcu: match &self.mcu {
                Ok(()) => "ok".into(),
                Err(e) => format!("error: {e}"),
            },
            router_up: false,
            effects: "waiting".into(),
            known_devices: 0,
            hearts: 0,
            last_heart: None,
            hellos: 0,
            last_hello: None,
            lcd: "waiting".into(),
            demos: crate::demo::Demos::default(),
            last_demo: None,
            last_demo_at: None,
        }
    }
}

/// The JSON line (newline-terminated).
pub fn render(s: &Status) -> String {
    let mut t = serde_json::to_string(s).unwrap_or_else(|_| "{}".into());
    t.push('\n');
    t
}

/// Write atomically, mode 0644.
pub fn write_atomic(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let dir = path.parent().unwrap_or(std::path::Path::new("."));
    let tmp = dir.join(format!(".status.json.{}", std::process::id()));
    let r = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))?;
        std::fs::rename(&tmp, path)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A scripted MCU: its level, whether the method exists, a log of calls.
    struct Fake {
        level: i64,
        provided: bool,
        down: bool,
        calls: Vec<String>,
    }

    impl Mcu for Fake {
        fn set(&mut self, l: u8) -> Result<i64, RpcError> {
            self.calls.push(format!("set {l}"));
            if self.down {
                return Err(RpcError::Io("connection refused".into()));
            }
            if !self.provided {
                return Err(RpcError::NotProvided("led_level".into()));
            }
            self.level = i64::from(l);
            Ok(self.level)
        }
        fn get(&mut self) -> Result<i64, RpcError> {
            self.calls.push("get".into());
            if self.down {
                return Err(RpcError::Io("connection refused".into()));
            }
            Ok(self.level)
        }
        fn mode(&mut self, _: u8) -> Result<i64, RpcError> {
            Err(RpcError::NotProvided("led_mode".into()))
        }
        fn event(&mut self, _: u8) -> Result<i64, RpcError> {
            Err(RpcError::NotProvided("led_event".into()))
        }
    }

    fn night_cfg() -> Config {
        Config::parse("brightness = 7\n[night]\nenabled = true\nfrom = \"22:00\"\nto = \"07:00\"\nbrightness = 0\n").unwrap()
    }

    #[test]
    fn sends_on_change_checks_and_resends() {
        let tz = Tz::fixed("Asia/Kolkata", 19_800);
        let mut d = Daemon::new(night_cfg());
        let mut m = Fake { level: 7, provided: true, down: false, calls: vec![] };
        // 21:59:00 IST: day level sent once
        let t0 = rtime::civil::days_from_civil(2026, 12, 14) * 86_400 + 16 * 3600 + 29 * 60;
        assert_eq!(d.step(&mut m, &tz, t0), Did::Sent(7));
        assert_eq!(d.step(&mut m, &tz, t0 + 1), Did::Nothing);
        // 22:00 IST: off
        assert_eq!(d.step(&mut m, &tz, t0 + 60), Did::Sent(0));
        assert_eq!(m.level, 0);
        let s = d.status(t0 + 60);
        assert_eq!((s.level, s.wanted, s.night, s.mcu.as_str()), (Some(0), 0, true, "ok"));
        // checked every 30 s; the MCU reset to full brightness in between: sent again at once
        assert_eq!(d.step(&mut m, &tz, t0 + 89), Did::Nothing);
        m.level = 7;
        assert_eq!(d.step(&mut m, &tz, t0 + 90), Did::Sent(0));
        assert_eq!(m.calls[m.calls.len() - 2..], ["get".to_string(), "set 0".to_string()]);
        assert_eq!(d.step(&mut m, &tz, t0 + 120), Did::Checked);
        // and sent anyway every 5 min
        assert_eq!(d.step(&mut m, &tz, t0 + 90 + RESEND_EVERY_S), Did::Sent(0));
        let j: serde_json::Value = serde_json::from_str(&render(&d.status(t0 + 400))).unwrap();
        assert_eq!(j["version"], 1);
        assert_eq!(j["level"], 0);
        assert!(j["next_change"].is_i64());
    }

    #[test]
    fn backoff_when_the_sketch_or_router_is_missing() {
        let tz = Tz::utc();
        let mut d = Daemon::new(Config::parse("brightness = 4\n").unwrap());
        let mut m = Fake { level: 7, provided: false, down: false, calls: vec![] };
        let t = 1_000_000;
        assert!(matches!(d.step(&mut m, &tz, t), Did::Failed(e) if e.contains("does not provide led_level")));
        assert!(d.status(t).mcu.starts_with("error: the MCU sketch does not provide led_level"));
        assert_eq!(d.status(t).level, None);
        assert_eq!(d.step(&mut m, &tz, t + 4), Did::Nothing, "waits 5 s");
        assert!(matches!(d.step(&mut m, &tz, t + 5), Did::Failed(_)));
        assert_eq!(d.step(&mut m, &tz, t + 14), Did::Nothing, "then 10 s");
        assert!(matches!(d.step(&mut m, &tz, t + 15), Did::Failed(_)));
        // backoff caps at 60 s
        let mut now = t + 15;
        for _ in 0..8 {
            now += RETRY_MAX_S;
            let _ = d.step(&mut m, &tz, now);
        }
        assert_eq!(d.step(&mut m, &tz, now + RETRY_MAX_S - 1), Did::Nothing);
        // the new sketch is flashed: the next attempt works and the backoff resets
        m.provided = true;
        assert_eq!(d.step(&mut m, &tz, now + RETRY_MAX_S), Did::Sent(4));
        assert_eq!(d.status(now).mcu, "ok");
        // the router goes away during a check
        m.down = true;
        assert!(matches!(d.step(&mut m, &tz, now + RETRY_MAX_S + CHECK_EVERY_S), Did::Failed(e) if e.contains("router socket")));
        // a new config is sent at once
        m.down = false;
        d.reconfigure(Config::parse("brightness = 2\n").unwrap());
        assert_eq!(d.step(&mut m, &tz, now + RETRY_MAX_S + CHECK_EVERY_S + 1), Did::Sent(2));
    }

    #[test]
    fn status_file_is_world_readable_json() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("ledd-status-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("status.json");
        let d = Daemon::new(Config::parse("").unwrap());
        write_atomic(&p, &render(&d.status(5))).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
        let mut v: serde_json::Value = v;
        let demos = v.as_object_mut().unwrap().remove("demos").unwrap();
        assert_eq!(v, serde_json::json!({"version":1,"updated":5,"level":null,"wanted":7,"night":false,"next_change":null,"mcu":"error: not contacted yet","router_up":false,"effects":"waiting","known_devices":0,"hearts":0,"last_heart":null,"hellos":0,"last_hello":null,"lcd":"waiting","last_demo":null,"last_demo_at":null}));
        assert_eq!(demos["matrix"][0], serde_json::json!(["boot", "Boot run"]));
        assert_eq!(demos["lcd"][0], serde_json::json!(["home", "Home screen"]));
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o644);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
