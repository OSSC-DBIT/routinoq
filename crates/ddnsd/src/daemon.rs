//! The daemon: every `interval_s` detect the addresses, ask the state machine whether to
//! update, run the provider's update, persist the result and rewrite /run/ddnsd/status.json.
//! One thread. SIGHUP = "update now" (re-detect, update even without a change, clear a fatal
//! stop); SIGTERM/SIGINT stop it (the status file then says "stopped").

use crate::config::Config;
use crate::detect;
use crate::http::{Http, Ureq};
use crate::machine::{Machine, Plan, Timing};
use crate::persist;
use crate::provider::{Updater, Verdict};
use crate::secret::{self, Secret};
use crate::status::{self, Family, Status};
use crate::{error, info, warn};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Clone, Debug)]
struct Detected<A> {
    addr: Option<A>,
    source: Option<String>,
    checked: Option<u64>,
    error: Option<String>,
}

impl<A> Default for Detected<A> {
    fn default() -> Self {
        Detected { addr: None, source: None, checked: None, error: None }
    }
}

pub struct Daemon<H: Http> {
    pub cfg: Config,
    secret: Option<Secret>,
    /// Why the secret cannot be used (missing, unreadable, bad).
    secret_problem: Option<String>,
    pub http: H,
    pub machine: Machine,
    timing: Timing,
    interval_s: u64,
    updater: Option<Updater>,
    d4: Detected<Ipv4Addr>,
    d6: Detected<Ipv6Addr>,
    next_check: u64,
    salt: String,
    state_path: Option<PathBuf>,
}

/// DDNSD_TEST_FAST=1: seconds instead of minutes (the end-to-end tests only).
fn fast() -> bool {
    std::env::var_os("DDNSD_TEST_FAST").is_some_and(|v| v == "1")
}

impl<H: Http> Daemon<H> {
    pub fn new(cfg: Config, secret: Result<Option<Secret>, String>, http: H, state_path: Option<PathBuf>) -> Daemon<H> {
        let (secret, secret_problem) = match secret {
            Ok(Some(s)) => (Some(s), None),
            Ok(None) => (None, Some("no secret: set it on the Dynamic DNS page".to_string())),
            Err(e) => (None, Some(e)),
        };
        let identity = cfg.identity();
        let saved = state_path.as_deref().and_then(persist::load);
        let (machine, salt, kept) = persist::restore(saved.as_ref(), &identity, secret.as_ref().map(|s| s.expose()));
        if kept && cfg.enabled {
            info!(
                "restored state: published {} {}{}",
                machine.published4.map(|a| a.to_string()).unwrap_or_else(|| "-".into()),
                machine.published6.map(|a| a.to_string()).unwrap_or_else(|| "-".into()),
                machine.fatal.as_deref().map(|f| format!("; stopped: {f}")).unwrap_or_default()
            );
        }
        let mut timing = Timing::new(cfg.min_interval_s, cfg.force_days);
        let mut interval_s = cfg.interval_s;
        if fast() {
            timing = Timing { min_interval_s: 1, force_s: timing.force_s, backoff_base_s: 1, backoff_cap_s: 4, debounce_s: 1 };
            interval_s = 2;
        }
        let updater = match (&cfg.provider, &cfg.hostname) {
            (Some(p), Some(h)) if cfg.enabled => Some(Updater::new(p.clone(), h.clone())),
            _ => None,
        };
        Daemon { cfg, secret, secret_problem, http, machine, timing, interval_s, updater, d4: Detected::default(), d6: Detected::default(), next_check: 0, salt, state_path }
    }

    fn redact(&self, s: &str) -> String {
        match &self.secret {
            Some(sec) => sec.redact(s),
            None => s.to_string(),
        }
    }

    fn detect(&mut self, now: u64) {
        if self.cfg.ipv4 {
            match detect::ipv4(&mut self.http, &self.cfg.ipv4_detect) {
                Ok((a, src)) => {
                    if self.d4.addr != Some(a) {
                        info!("IPv4 address {a} (from {src})");
                    }
                    self.d4 = Detected { addr: Some(a), source: Some(src), checked: Some(now), error: None };
                }
                Err(e) => {
                    let e = self.redact(&e);
                    if self.d4.error.as_deref() != Some(e.as_str()) {
                        warn!("IPv4 address unknown: {e}");
                    }
                    // keep the last good answer: no internet now does not mean a new address
                    self.d4.checked = Some(now);
                    self.d4.error = Some(e);
                }
            }
        }
        if self.cfg.ipv6 {
            match detect::ipv6_from_wand(&self.cfg.wan_state) {
                Ok(a) => {
                    if self.d6.addr != Some(a) {
                        info!("IPv6 address {a} (from wand)");
                    }
                    self.d6 = Detected { addr: Some(a), source: Some("wand".into()), checked: Some(now), error: None };
                }
                Err(e) => {
                    if self.d6.error.as_deref() != Some(e.as_str()) {
                        warn!("IPv6 address unknown: {e}");
                    }
                    self.d6 = Detected { addr: None, source: Some("wand".into()), checked: Some(now), error: Some(e) };
                }
            }
        }
    }

    fn wanted(&self) -> (Option<Ipv4Addr>, Option<Ipv6Addr>) {
        (if self.cfg.ipv4 { self.d4.addr } else { None }, if self.cfg.ipv6 { self.d6.addr } else { None })
    }

    fn persist(&self) {
        let Some(p) = &self.state_path else { return };
        let snap = persist::snapshot(&self.machine, &self.salt, &self.cfg.identity(), self.secret.as_ref().map(|s| s.expose()));
        if let Err(e) = persist::save(p, &snap) {
            warn!("saving {}: {e}", p.display());
        }
    }

    /// One step at `now`. `hup`: "update now". `on_status` sees the status before a request
    /// goes out ("updating") and after the step.
    pub fn step(&mut self, now: u64, hup: bool, on_status: &mut dyn FnMut(&Status)) {
        if !self.cfg.enabled {
            on_status(&self.status(now, None));
            return;
        }
        if self.secret.is_none() {
            on_status(&self.status(now, None));
            return;
        }
        if hup {
            info!("update now (SIGHUP){}", if self.machine.fatal.is_some() { ": trying again after the earlier refusal" } else { "" });
            self.machine.force();
            self.next_check = now;
        }
        if now >= self.next_check {
            self.detect(now);
            self.next_check = now + self.interval_s;
        }
        let (v4, v6) = self.wanted();
        let plan = self.machine.plan(&self.timing, now, v4, v6);
        if let Plan::Update { v4, v6 } = plan {
            let mut st = self.status(now, Some(&plan));
            st.state = "updating".into();
            on_status(&st);
            let (Some(up), Some(secret)) = (self.updater.as_mut(), self.secret.as_ref()) else { return };
            let mut o = up.update(&mut self.http, secret, v4, v6);
            o.message = secret.redact(&o.message);
            o.result = secret.redact(&o.result);
            let addrs = [v4.map(|a| a.to_string()), v6.map(|a| a.to_string())].into_iter().flatten().collect::<Vec<_>>().join(" ");
            match &o.verdict {
                Verdict::Ok => info!("{}: {addrs}: {} ({})", up.hostname, o.result, o.message),
                Verdict::Retry { .. } => warn!("{}: {addrs}: {} ({}); trying again later", up.hostname, o.result, o.message),
                Verdict::Fatal => error!("{}: {addrs}: {} ({}); stopped until the settings change or `systemctl reload ddnsd`", up.hostname, o.result, o.message),
            }
            self.machine.record(&self.timing, now, v4, v6, &o);
            self.persist();
            let after = self.machine.plan(&self.timing, now, v4, v6);
            on_status(&self.status(now, Some(&after)));
            return;
        }
        on_status(&self.status(now, Some(&plan)));
    }

    pub fn status(&self, now: u64, plan: Option<&Plan>) -> Status {
        let m = &self.machine;
        let fam4 = self.cfg.ipv4.then(|| Family {
            detected: self.d4.addr.map(|a| a.to_string()),
            published: m.published4.map(|a| a.to_string()),
            source: self.d4.source.clone(),
            checked: self.d4.checked,
            error: self.d4.error.clone(),
        });
        let fam6 = self.cfg.ipv6.then(|| Family {
            detected: self.d6.addr.map(|a| a.to_string()),
            published: m.published6.map(|a| a.to_string()),
            source: self.d6.source.clone(),
            checked: self.d6.checked,
            error: self.d6.error.clone(),
        });
        let (state, next) = if !self.cfg.enabled {
            ("disabled", None)
        } else if self.secret.is_none() {
            ("error", None)
        } else if m.fatal.is_some() {
            ("fatal", None)
        } else {
            match plan {
                None | Some(Plan::Nothing) => ("waiting", Some(self.next_check.max(now))),
                Some(Plan::Idle) => ("ok", Some(self.next_check.max(now))),
                Some(Plan::Wait(t)) => (if m.failures > 0 { "backoff" } else { "waiting" }, Some(*t)),
                Some(Plan::Update { .. }) => ("updating", Some(now)),
            }
        };
        let fatal = m.fatal.clone().or_else(|| if self.cfg.enabled { self.secret_problem.clone() } else { None });
        Status {
            version: 1,
            updated: now,
            enabled: self.cfg.enabled,
            state: state.into(),
            provider: self.cfg.provider_name.clone(),
            hostname: self.cfg.hostname.clone(),
            ipv4: fam4,
            ipv6: fam6,
            last_update: m.last_update.clone(),
            last_success: m.last_success,
            next_attempt: next,
            failures: m.failures,
            fatal: fatal.map(|f| self.redact(&f)),
        }
    }
}

/// Write the status when it changed (apart from `updated`) or a minute has passed.
struct Writer {
    path: PathBuf,
    last: Option<Status>,
    at: u64,
}

impl Writer {
    fn put(&mut self, s: &Status) {
        let same = self.last.as_ref().is_some_and(|l| Status { updated: s.updated, ..l.clone() } == *s);
        if same && s.updated < self.at + 60 {
            return;
        }
        if let Err(e) = status::write(&self.path, s) {
            warn!("status file {}: {e}", self.path.display());
        }
        self.last = Some(s.clone());
        self.at = s.updated;
    }
}

pub fn run(path: &Path, secret_path: Option<&Path>) -> ExitCode {
    let cfg = match Config::load(path) {
        Ok(c) => c,
        Err(e) => {
            error!("config: {e}");
            return ExitCode::from(2);
        }
    };
    let term = Arc::new(AtomicBool::new(false));
    let hup = Arc::new(AtomicBool::new(false));
    for (sig, flag) in [(signal_hook::consts::SIGTERM, &term), (signal_hook::consts::SIGINT, &term), (signal_hook::consts::SIGHUP, &hup)] {
        if let Err(e) = signal_hook::flag::register(sig, Arc::clone(flag)) {
            error!("signal handler: {e}");
            return ExitCode::FAILURE;
        }
    }
    let secret = if cfg.enabled {
        let r = secret::load(secret_path);
        match &r {
            Ok(Some((_, src))) => info!("secret from {src}"),
            Ok(None) => warn!("no secret yet: set it on the Dynamic DNS page"),
            Err(e) => warn!("secret: {e}"),
        }
        r.map(|o| o.map(|(s, _)| s))
    } else {
        Ok(None)
    };
    info!("ddnsd {} starting: {}", env!("CARGO_PKG_VERSION"), cfg.summary());
    let mut d = Daemon::new(cfg, secret, Ureq::default(), persist::path());
    let mut w = Writer { path: status::path(), last: None, at: 0 };
    let tick = if fast() { Duration::from_millis(100) } else { Duration::from_secs(1) };
    loop {
        if term.load(Ordering::Relaxed) {
            break;
        }
        let h = hup.swap(false, Ordering::Relaxed);
        if h && !d.cfg.enabled {
            info!("SIGHUP: ddnsd is disabled (enabled = false); nothing to update");
        }
        d.step(status::unix_now(), h, &mut |s| w.put(s));
        std::thread::sleep(tick);
    }
    info!("stopping");
    let mut st = d.status(status::unix_now(), None);
    st.state = "stopped".into();
    st.next_attempt = None;
    let _ = status::write(&w.path, &st);
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Method;
    use crate::http::fake::Fake;

    const TOK: &str = "duck-token-123";

    fn cfg(extra: &str) -> Config {
        Config::parse(&format!(
            "enabled = true\nprovider = \"duckdns\"\nhostname = \"myrouter\"\nipv4_detect = [\"https://echo.test/ip\"]\n{extra}"
        ))
        .unwrap()
    }

    fn daemon(f: Fake, state: Option<PathBuf>) -> Daemon<Fake> {
        Daemon::new(cfg(""), Ok(Some(Secret::parse(TOK).unwrap())), f, state)
    }

    fn run_step(d: &mut Daemon<Fake>, now: u64, hup: bool) -> Vec<Status> {
        let mut seen = Vec::new();
        d.step(now, hup, &mut |s| seen.push(s.clone()));
        seen
    }

    #[test]
    fn detect_update_idle_change() {
        let mut f = Fake::default();
        f.on(Method::Get, "https://echo.test/ip", 200, "203.0.113.7\n").on(Method::Get, "https://www.duckdns.org/update", 200, "OK\n203.0.113.7\n\nUPDATED");
        let mut d = daemon(f, None);
        let seen = run_step(&mut d, 1000, false);
        assert_eq!(seen.iter().map(|s| s.state.as_str()).collect::<Vec<_>>(), ["updating", "ok"]);
        let last = seen.last().unwrap();
        assert_eq!(last.ipv4.as_ref().unwrap().published.as_deref(), Some("203.0.113.7"));
        assert_eq!(last.last_update.as_ref().unwrap().result, "good");
        assert_eq!(last.next_attempt, Some(1300));
        assert_eq!(d.http.sent.len(), 2);
        // nothing changes: no request, not even a detection until interval_s
        run_step(&mut d, 1100, false);
        assert_eq!(d.http.sent.len(), 2);
        run_step(&mut d, 1300, false);
        assert_eq!(d.http.sent.len(), 3, "re-detected, no update");
        // a new address is published
        d.http.once(Method::Get, "https://echo.test/ip", 200, "203.0.113.8");
        run_step(&mut d, 1600, false);
        assert_eq!(d.http.sent.len(), 5);
        assert!(d.http.sent[4].url.contains("ip=203.0.113.8"));
        // the secret appears nowhere in the status
        let st = serde_json::to_string(&d.status(1600, None)).unwrap();
        assert!(!st.contains(TOK), "{st}");
    }

    #[test]
    fn fatal_survives_restart_and_hup_retries() {
        let dir = std::env::temp_dir().join(format!("ddnsd-daemon-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sp = dir.join("state.json");
        let _ = std::fs::remove_file(&sp);
        let mut f = Fake::default();
        f.on(Method::Get, "https://echo.test/ip", 200, "203.0.113.7").on(Method::Get, "https://www.duckdns.org/update", 200, "KO");
        let mut d = daemon(f, Some(sp.clone()));
        let seen = run_step(&mut d, 1000, false);
        assert_eq!(seen.last().unwrap().state, "fatal");
        assert!(seen.last().unwrap().fatal.as_deref().unwrap().contains("KO"));
        run_step(&mut d, 5000, false);
        assert_eq!(d.http.sent.iter().filter(|r| r.url.contains("duckdns")).count(), 1, "no retry after KO");
        // a restart keeps the stop
        let mut f2 = Fake::default();
        f2.on(Method::Get, "https://echo.test/ip", 200, "203.0.113.7").on(Method::Get, "https://www.duckdns.org/update", 200, "OK");
        let mut d2 = daemon(f2, Some(sp.clone()));
        let seen = run_step(&mut d2, 6000, false);
        assert_eq!(seen.last().unwrap().state, "fatal");
        assert!(d2.http.sent.iter().all(|r| !r.url.contains("duckdns")));
        // update now tries again (and succeeds)
        let seen = run_step(&mut d2, 6020, true);
        assert_eq!(seen.last().unwrap().state, "ok", "{seen:?}");
        // a new secret starts afresh without SIGHUP
        let mut f3 = Fake::default();
        f3.on(Method::Get, "https://echo.test/ip", 200, "203.0.113.7").on(Method::Get, "https://www.duckdns.org/update", 200, "OK");
        let mut d3 = Daemon::new(cfg(""), Ok(Some(Secret::parse("another-token").unwrap())), f3, Some(sp.clone()));
        assert!(d3.machine.published4.is_none());
        run_step(&mut d3, 7000, false);
        assert_eq!(d3.http.sent.iter().filter(|r| r.url.contains("duckdns")).count(), 1);
        let saved = std::fs::read_to_string(&sp).unwrap();
        assert!(!saved.contains("another-token") && !saved.contains(TOK));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn backoff_and_detection_failures() {
        let mut f = Fake::default();
        f.fail(Method::Get, "https://echo.test/ip", "DNS lookup failed for echo.test");
        let mut d = daemon(f, None);
        let st = run_step(&mut d, 1000, false).pop().unwrap();
        assert_eq!(st.state, "waiting");
        assert!(st.ipv4.unwrap().error.unwrap().contains("DNS lookup failed"));
        let mut f = Fake::default();
        f.on(Method::Get, "https://echo.test/ip", 200, "203.0.113.7").on(Method::Get, "https://www.duckdns.org/update", 502, "bad gateway");
        let mut d = daemon(f, None);
        let st = run_step(&mut d, 1000, false).pop().unwrap();
        assert_eq!((st.state.as_str(), st.failures, st.next_attempt), ("backoff", 1, Some(1060)));
        run_step(&mut d, 1030, false);
        assert_eq!(d.http.sent.len(), 2, "waits for the backoff");
        run_step(&mut d, 1060, false);
        assert_eq!(d.http.sent.len(), 3);
        assert_eq!(d.machine.retry_at, Some(1180));
    }

    #[test]
    fn disabled_and_no_secret() {
        let c = Config::parse("enabled = false\nprovider = \"duckdns\"").unwrap();
        let mut d = Daemon::new(c, Ok(None), Fake::default(), None);
        assert_eq!(run_step(&mut d, 1, false).pop().unwrap().state, "disabled");
        let mut d = Daemon::new(cfg(""), Ok(None), Fake::default(), None);
        let st = run_step(&mut d, 1, true).pop().unwrap();
        assert_eq!(st.state, "error");
        assert!(st.fatal.unwrap().contains("no secret"));
        assert!(d.http.sent.is_empty());
    }

    #[test]
    fn ipv6_from_wand_file() {
        let dir = std::env::temp_dir().join(format!("ddnsd-v6-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let ws = dir.join("state.json");
        std::fs::write(&ws, r#"{"active":"server","wans":[{"name":"server","ipv6":{"addresses":["2001:db8::5/64"]}}]}"#).unwrap();
        let c = cfg(&format!("ipv6 = true\nipv4 = false\nwan_state = \"{}\"\n", ws.display()));
        let mut f = Fake::default();
        f.on(Method::Get, "https://www.duckdns.org/update", 200, "OK");
        let mut d = Daemon::new(c, Ok(Some(Secret::parse(TOK).unwrap())), f, None);
        let st = run_step(&mut d, 1000, false).pop().unwrap();
        assert_eq!(st.ipv6.unwrap().published.as_deref(), Some("2001:db8::5"));
        assert!(st.ipv4.is_none());
        assert_eq!(d.http.sent.len(), 1, "no IPv4 echo when ipv4 = false");
        assert!(d.http.sent[0].url.contains("ipv6=2001%3Adb8%3A%3A5") && !d.http.sent[0].url.contains("&ip="));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
