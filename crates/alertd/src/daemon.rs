//! The daemon: every `interval_s` read the zones, step the state machine, hand alerts to the
//! channels' delivery threads and rewrite /run/alertd/status.json. Nothing here waits on the
//! network. Missing secrets or chat id: it keeps running, logs alerts, reports "not configured".

use crate::config::Config;
use crate::message::{self, Alert, Context, Kind, Sources};
use crate::monitor::{Clock, Event, Monitor, SystemClock};
#[cfg(test)]
use crate::monitor::State;
use crate::secret;
use crate::sender::{self, Outbox, Policy};
use crate::status::{self, Status};
use crate::thermal::{self, Reading};
use crate::{discord, info, telegram, warn};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

/// Where alerts go; the tests record them instead.
pub trait Notifier {
    fn notify(&self, alert: &Alert);
    fn telegram(&self) -> String;
    fn discord(&self) -> String;
}

pub enum Slot {
    /// "not configured" or "error: ..."
    Off(String),
    On(Outbox),
}

impl Slot {
    fn status(&self) -> String {
        match self {
            Slot::Off(s) => s.clone(),
            Slot::On(o) => o.status(),
        }
    }
    fn send(&self, a: &Alert) {
        if let Slot::On(o) = self {
            o.send(a.clone());
        }
    }
    fn is_on(&self) -> bool {
        matches!(self, Slot::On(_))
    }
}

pub struct Channels {
    pub telegram: Slot,
    pub discord: Slot,
}

impl Notifier for Channels {
    fn notify(&self, a: &Alert) {
        self.telegram.send(a);
        self.discord.send(a);
    }
    fn telegram(&self) -> String {
        self.telegram.status()
    }
    fn discord(&self) -> String {
        self.discord.status()
    }
}

const NOT_CONFIGURED: &str = "not configured";

fn start(ch: impl sender::Channel) -> Slot {
    let name = ch.name();
    match Outbox::start(ch, Policy::default()) {
        Ok(o) => Slot::On(o),
        Err(e) => {
            warn!("{name}: cannot start the delivery thread: {e}");
            Slot::Off(sender::error_text(&e))
        }
    }
}

/// Load both secrets and start a delivery thread for each configured channel. Reasons for an
/// unconfigured channel go to the log: one warning if neither is configured.
pub fn channels(cfg: &Config, tag: &str) -> Channels {
    let mut off: Vec<String> = Vec::new();
    let telegram = match secret::load_token(&cfg.token_file) {
        Err(e) => {
            warn!("telegram: {e}");
            Slot::Off(sender::error_text(&e))
        }
        Ok(None) => {
            off.push(format!("telegram (no bot token in {})", cfg.token_file.display()));
            Slot::Off(NOT_CONFIGURED.into())
        }
        Ok(Some((_, src))) if cfg.chat_id.is_none() => {
            off.push(format!("telegram (bot token from {src}, but no chat_id in the config; run `sudo alertd chat-ids`)"));
            Slot::Off(NOT_CONFIGURED.into())
        }
        Ok(Some((token, src))) => {
            let chat_id = cfg.chat_id.expect("checked above");
            info!("telegram: bot token from {src}, chat {chat_id}");
            start(telegram::Channel { client: telegram::Client::new(token), chat_id })
        }
    };
    let discord = match secret::load_webhook(&cfg.discord_webhook_file) {
        Err(e) => {
            warn!("discord: {e}");
            Slot::Off(sender::error_text(&e))
        }
        Ok(None) => {
            off.push(format!("discord (no webhook URL in {})", cfg.discord_webhook_file.display()));
            Slot::Off(NOT_CONFIGURED.into())
        }
        Ok(Some((hook, src))) => {
            info!("discord: {hook:?} from {src}");
            start(discord::Channel { client: discord::Client::new(hook), username: tag.to_string() })
        }
    };
    let ch = Channels { telegram, discord };
    if !ch.telegram.is_on() && !ch.discord.is_on() {
        warn!("no alert channel works: {}; alerts are only logged (see crates/alertd/README.md)", if off.is_empty() { "see above".into() } else { off.join("; ") });
    } else {
        for o in off {
            info!("not configured: {o}");
        }
    }
    ch
}

pub struct Daemon<C: Clock, N: Notifier> {
    cfg: Config,
    clock: C,
    pub(crate) notifier: N,
    monitor: Monitor,
    tag: String,
    thermal_dir: PathBuf,
    sources: Sources,
    warned_no_zone: bool,
    warned_fallback: bool,
}

impl<C: Clock, N: Notifier> Daemon<C, N> {
    pub fn new(cfg: Config, clock: C, notifier: N, tag: String, thermal_dir: PathBuf, sources: Sources) -> Self {
        let monitor = Monitor::new((&cfg).into());
        Daemon { cfg, clock, notifier, monitor, tag, thermal_dir, sources, warned_no_zone: false, warned_fallback: false }
    }

    /// One sample: read, step, alert if due; returns the status to write.
    pub fn tick(&mut self) -> Status {
        let zones = thermal::read_zones(&self.thermal_dir);
        let reading = thermal::select(&zones, &self.cfg.zones);
        match &reading {
            None => {
                if !self.warned_no_zone {
                    warn!("no readable thermal zone in {}; temperature unknown", self.thermal_dir.display());
                    self.warned_no_zone = true;
                }
            }
            Some(r) => {
                if self.warned_no_zone {
                    info!("thermal zones readable again");
                    self.warned_no_zone = false;
                }
                if !r.matched && !self.warned_fallback {
                    warn!("no thermal zone matches {:?}; watching the hottest zone instead ({})", self.cfg.zones, r.zone);
                    self.warned_fallback = true;
                }
                if let Some(ev) = self.monitor.step(self.clock.mono(), r.temp_c) {
                    self.alert(ev, r);
                }
            }
        }
        self.status(reading.as_ref())
    }

    fn alert(&mut self, ev: Event, r: &Reading) {
        let (z, t) = (&r.zone, r.temp_c);
        let kind = match ev {
            Event::Hot { first: true, hot_for } => {
                info!("hot: {z} {t:.1} °C, at or above {:.1} °C for {}; alerting", self.cfg.threshold_c, message::human(hot_for));
                Kind::Hot { first: true, hot_for }
            }
            Event::Hot { first: false, hot_for } => {
                info!("still hot: {z} {t:.1} °C (hot for {}); repeating the alert", message::human(hot_for));
                Kind::Hot { first: false, hot_for }
            }
            Event::Normal { hot_for } => {
                info!("back to normal: {z} {t:.1} °C, below {:.1} °C; was hot for {}", self.cfg.clear_c(), message::human(hot_for));
                Kind::Normal { hot_for }
            }
        };
        let facts = message::gather(&self.sources);
        let cx = Context {
            tag: &self.tag,
            reading: Some(r),
            threshold_c: self.cfg.threshold_c,
            clear_c: self.cfg.clear_c(),
            info: &facts,
        };
        self.notifier.notify(&message::compose(kind, &cx));
    }

    fn status(&self, reading: Option<&Reading>) -> Status {
        let (mono, unix) = (self.clock.mono(), self.clock.unix());
        // monotonic event times -> unix, against the current wall clock (right after NTP steps it)
        let to_unix = |m: Duration| unix.saturating_sub(mono.saturating_sub(m).as_secs());
        Status {
            version: 1,
            updated: unix,
            temperature_c: reading.map(|r| status::round1(r.temp_c)),
            zone: reading.map(|r| r.zone.clone()),
            threshold_c: self.cfg.threshold_c,
            state: self.monitor.state().as_str().into(),
            hot_since: self.monitor.hot_since().map(to_unix),
            last_alert: self.monitor.last_alert().map(to_unix),
            telegram: self.notifier.telegram(),
            discord: self.notifier.discord(),
        }
    }

    #[cfg(test)]
    pub fn state(&self) -> State {
        self.monitor.state()
    }
}

pub fn run(path: &Path) -> ExitCode {
    let (cfg, note) = match Config::load_or_default(path) {
        Ok(x) => x,
        Err(e) => {
            crate::error!("config: {e}");
            return ExitCode::from(2);
        }
    };
    if let Some(n) = note {
        warn!("{n}");
    }
    let sources = Sources::default();
    let tag = cfg.tag.clone().unwrap_or_else(|| message::default_tag(&message::hostname(&sources)));
    info!("alertd {}: {}", env!("CARGO_PKG_VERSION"), cfg.summary());
    let thermal_dir = PathBuf::from(thermal::SYS_CLASS_THERMAL);
    let zones = thermal::read_zones(&thermal_dir);
    let watched: Vec<String> = zones
        .iter()
        .filter(|z| cfg.zones.iter().any(|p| thermal::matches(p, &z.name)))
        .map(|z| format!("{} {:.1} °C", z.name, z.temp_c))
        .collect();
    info!("watching: {}", if watched.is_empty() { "no matching zone yet".into() } else { watched.join(", ") });
    let channels = channels(&cfg, &tag);
    let interval = cfg.interval;
    let status_path = status::path();
    let mut d = Daemon::new(cfg, SystemClock::new(), channels, tag, thermal_dir, sources);
    let mut status_failing = false;
    let mut next = Instant::now();
    loop {
        let s = d.tick();
        match status::write(&status_path, &s) {
            Ok(()) => status_failing = false,
            Err(e) if !status_failing => {
                warn!("{}: {e}", status_path.display());
                status_failing = true;
            }
            Err(_) => {}
        }
        next += interval;
        let now = Instant::now();
        if next <= now {
            next = now + interval; // fell behind (suspend, overload): don't catch up in a burst
        }
        std::thread::sleep(next - now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::monitor::tests::FakeClock;
    use std::cell::RefCell;

    #[derive(Default)]
    struct Recorder {
        alerts: RefCell<Vec<Alert>>,
    }

    impl Notifier for Recorder {
        fn notify(&self, a: &Alert) {
            self.alerts.borrow_mut().push(a.clone());
        }
        fn telegram(&self) -> String {
            "ok".into()
        }
        fn discord(&self) -> String {
            NOT_CONFIGURED.into()
        }
    }

    fn set_temp(dir: &Path, zone: u32, mc: i64) {
        std::fs::write(dir.join(format!("thermal_zone{zone}/temp")), format!("{mc}\n")).unwrap();
    }

    #[test]
    fn end_to_end_with_fake_clock_and_fixture_tree() {
        let dir = thermal::tests::board("daemon");
        let (facts_dir, sources) = message::tests::sources("daemon-facts");
        let clock = FakeClock::new(1_765_700_000);
        let mut d = Daemon::new(Config::default(), clock, Recorder::default(), "OSSC Router".into(), dir.clone(), sources);

        let s = d.tick();
        assert_eq!((s.temperature_c, s.zone.as_deref(), s.state.as_str()), (Some(43.4), Some("cpuss1-thermal"), "ok"));
        assert_eq!((s.hot_since, s.last_alert), (None, None));
        assert_eq!((s.telegram.as_str(), s.discord.as_str()), ("ok", NOT_CONFIGURED));

        // cpuss0 heats up to 47.26 °C; mapss (not watched) is hotter but ignored
        set_temp(&dir, 0, 47_260);
        set_temp(&dir, 2, 60_000);
        let mut first_hot = None;
        for _ in 0..=12 {
            d.clock.advance(10);
            let s = d.tick();
            first_hot.get_or_insert(d.clock.unix());
            if s.state == "hot" {
                break;
            }
        }
        let s = d.tick();
        assert_eq!(s.state, "hot");
        assert_eq!(s.zone.as_deref(), Some("cpuss0-thermal"));
        assert_eq!(s.temperature_c, Some(47.3));
        assert_eq!(s.hot_since, first_hot, "hot since the first sample at/above the threshold");
        assert_eq!(s.last_alert, Some(d.clock.unix()));
        {
            let alerts = d.notifier.alerts.borrow();
            assert_eq!(alerts.len(), 1);
            let html = message::telegram_html(&alerts[0]);
            assert!(html.starts_with("<b>OSSC Router</b>: too hot, 47.3 °C\nSensor: cpuss0-thermal (threshold 45.0 °C)\nHot for: 2 min\n"), "{html}");
            assert!(html.contains("Wi-Fi clients: 3 (lan 2, guest 1)") && html.ends_with("Host: OSSC"), "{html}");
        }

        // both cpu zones cool down: back to normal after the sustain period, once
        set_temp(&dir, 0, 41_000);
        set_temp(&dir, 1, 40_000);
        for _ in 0..30 {
            d.clock.advance(10);
            d.tick();
        }
        assert_eq!(d.state(), State::Ok);
        let alerts = d.notifier.alerts.borrow();
        assert_eq!(alerts.len(), 2);
        assert!(matches!(alerts[1].kind, Kind::Normal { .. }));
        assert_eq!(alerts[1].headline, "back to normal, 41.0 °C");
        drop(alerts);
        let s = d.tick();
        assert_eq!((s.state.as_str(), s.hot_since), ("ok", None));
        assert!(s.last_alert.is_some(), "last_alert survives the recovery");

        // all zones unreadable: temperature null, state kept, no crash
        std::fs::remove_dir_all(&dir).unwrap();
        let s = d.tick();
        assert_eq!((s.temperature_c, s.zone), (None, None));
        assert_eq!(s.state, "ok");
        std::fs::remove_dir_all(&facts_dir).unwrap();
    }

    #[test]
    fn unconfigured_channels_report_not_configured() {
        let d = crate::secret::tests::tmpdir("channels");
        let cfg = Config {
            token_file: d.join("telegram.token"),
            discord_webhook_file: d.join("discord.webhook"),
            ..Config::default()
        };
        let ch = channels(&cfg, "OSSC Router");
        assert_eq!((ch.telegram(), ch.discord()), (NOT_CONFIGURED.to_string(), NOT_CONFIGURED.to_string()));
        ch.notify(&Alert { kind: Kind::Test, tag: "t".into(), headline: "h".into(), lines: vec![] });

        // a valid token without chat_id is "not configured"; broken secrets are errors that
        // never quote the secret (no network: no channel starts in this test)
        #[cfg(unix)]
        {
            use crate::secret::tests::{FAKE, HOOK_TOKEN};
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
            std::fs::write(&cfg.token_file, FAKE).unwrap();
            mode(&cfg.token_file, 0o600);
            let bad_hook = format!("https://discord.evil.example/api/webhooks/123456789012345678/{HOOK_TOKEN}");
            std::fs::write(&cfg.discord_webhook_file, &bad_hook).unwrap();
            mode(&cfg.discord_webhook_file, 0o600);
            let ch = channels(&cfg, "OSSC Router");
            assert_eq!(ch.telegram(), NOT_CONFIGURED);
            assert!(ch.discord().starts_with("error: ") && ch.discord().contains("not a Discord webhook"), "{}", ch.discord());
            mode(&cfg.token_file, 0o640);
            let ch = channels(&Config { chat_id: Some(42), ..cfg.clone() }, "OSSC Router");
            assert!(ch.telegram().starts_with("error: ") && ch.telegram().contains("mode 640"), "{}", ch.telegram());
            let (_, secret) = FAKE.split_once(':').unwrap();
            for text in [ch.telegram(), ch.discord()] {
                assert!(!text.contains(secret) && !text.contains(HOOK_TOKEN), "{text}");
                assert!(text.chars().count() <= 163, "short enough for the status file: {text}");
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
