//! The daemon: one rtnetlink socket for requests and dumps, one subscribed to link and route
//! events, a wake socket for signals, and a single-threaded poll loop (nl80211::socket::poll, so
//! there is no unsafe code here).
//!
//! Each event triggers a route dump; the active WAN goes through the follower's settle time and
//! the shaping moves with it. Every 5 s the qdiscs are dumped for the status file's counters and
//! to check that sqmd's qdiscs are still in place (re-applied if not, at most every 30 s). A route
//! check also runs every 30 s as a safety net (every 2 s without events). SIGHUP re-reads the
//! config; SIGTERM/SIGINT remove everything sqmd created, the ifb included.
//!
//! With `auto = true` the loop also counts the WAN's bytes, sends pings while the line is busy and
//! changes the rates in place (auto.rs decides; the rates live in memory only).

use super::ping::Pinger;
use crate::auto::{self, Auto};
use crate::config::Config;
use crate::shaper::{self, Applied, Kernel, Link, Req};
use crate::status::{self, AutoDir, AutoStatus, Options, Status};
use crate::tc::{self, NlError};
use crate::wan::{self, Action, Follower};
use crate::{error, info, warn};
use nl80211::consts::{NETLINK_ROUTE, NLM_F_ACK, NLM_F_DUMP, NLM_F_REQUEST, NLMSG_ERROR};
use nl80211::route::{self, RTM_GETROUTE, RTNLGRP_IPV4_ROUTE, RTNLGRP_IPV6_ROUTE, RTNLGRP_LINK};
use nl80211::socket::Socket;
use std::io;
use std::os::fd::AsFd;
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const SETTLE_MS: u64 = 1500;
const STATUS_EVERY: Duration = Duration::from_secs(5);
const CHECK_EVERY: Duration = Duration::from_secs(30);
const CHECK_FALLBACK: Duration = Duration::from_secs(2);
const RETRY_AFTER: Duration = Duration::from_secs(30);
/// Cuts are logged at most this often (the journal is on the eMMC); the status file counts them all.
const LOG_CUTS_EVERY: Duration = Duration::from_secs(600);

/// rtnetlink requests as the shaper's `Kernel`.
pub struct Rtnl {
    sock: Socket,
}

impl Rtnl {
    pub fn open() -> io::Result<Rtnl> {
        Ok(Rtnl { sock: Socket::open(NETLINK_ROUTE)? })
    }

    fn dump(&mut self, ty: u16, payload: &[u8]) -> io::Result<Vec<Vec<u8>>> {
        self.sock.request(ty, NLM_F_DUMP, payload)
    }

    pub fn qdiscs(&mut self) -> io::Result<Vec<tc::QdiscInfo>> {
        Ok(self.dump(tc::RTM_GETQDISC, &tc::dump_qdiscs())?.iter().filter_map(|p| tc::parse_qdisc(p)).collect())
    }

    /// The WAN the routes point at now.
    pub fn wan(&mut self, patterns: &[String]) -> io::Result<Option<Link>> {
        let mut routes: Vec<route::Route> =
            self.dump(RTM_GETROUTE, &route::route_dump_request(route::AF_INET))?.iter().filter_map(|p| route::parse_route(p)).collect();
        // IPv6 may be disabled; its dump failing is not an error
        if let Ok(v6) = self.dump(RTM_GETROUTE, &route::route_dump_request(route::AF_INET6)) {
            routes.extend(v6.iter().filter_map(|p| route::parse_route(p)));
        }
        Ok(route::pick_wan(&routes, patterns, route::ifname).map(|(name, ifindex)| Link { name, ifindex }))
    }
}

impl Kernel for Rtnl {
    fn exec(&mut self, r: &Req) -> Result<(), NlError> {
        crate::debug!("netlink: {}", r.what);
        let seq = self.sock.send(r.ty, r.flags | NLM_F_REQUEST | NLM_F_ACK, &r.payload).map_err(|e| NlError::io(&e))?;
        loop {
            let data = self.sock.recv().map_err(|e| NlError::io(&e))?;
            for m in nl80211::msg::iter(data) {
                if m.seq != seq {
                    continue; // a late answer to an earlier, timed-out request
                }
                if m.ty == NLMSG_ERROR {
                    return tc::parse_error(m.flags, m.payload);
                }
                if m.is_done() {
                    return Ok(());
                }
            }
        }
    }
    fn ifindex(&self, name: &str) -> Option<u32> {
        nl80211::rtnl::ifindex(name).ok()
    }
    fn ifalias(&self, name: &str) -> Option<String> {
        if nl80211::rtnl::ifindex(name).is_err() {
            return None;
        }
        let a = std::fs::read_to_string(format!("/sys/class/net/{name}/ifalias")).ok()?;
        let a = a.trim();
        (!a.is_empty()).then(|| a.to_string())
    }
}

fn events_socket() -> Option<Socket> {
    let s = match Socket::open(NETLINK_ROUTE) {
        Ok(s) => s,
        Err(e) => {
            warn!("rtnetlink events: {e}; checking the routes every {} s instead", CHECK_FALLBACK.as_secs());
            return None;
        }
    };
    for g in [RTNLGRP_LINK, RTNLGRP_IPV4_ROUTE, RTNLGRP_IPV6_ROUTE] {
        if let Err(e) = s.join_group(g) {
            warn!("rtnetlink events: join group {g}: {e}; checking the routes every {} s instead", CHECK_FALLBACK.as_secs());
            return None;
        }
    }
    let _ = s.set_recv_buffer(256 * 1024);
    Some(s)
}

/// Names of present interfaces matching the WAN patterns (for cleaning up after a crash).
fn wan_like_interfaces(patterns: &[String]) -> Vec<Link> {
    let Ok(rd) = std::fs::read_dir("/sys/class/net") else { return Vec::new() };
    let mut out: Vec<Link> = rd
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !patterns.iter().any(|p| route::name_matches(p, &name)) {
                return None;
            }
            nl80211::rtnl::ifindex(&name).ok().map(|ifindex| Link { name, ifindex })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The WAN's counters as the shaper counts: (received, sent) bytes.
fn wan_bytes(name: &str, cfg: &Config) -> Option<(u64, u64)> {
    let n = |f: &str| std::fs::read_to_string(format!("/sys/class/net/{name}/statistics/{f}")).ok()?.trim().parse().ok();
    Some((cfg.shaped_bytes(n("rx_bytes")?, n("rx_packets")?), cfg.shaped_bytes(n("tx_bytes")?, n("tx_packets")?)))
}

/// The automatic rates of the WAN being shaped.
struct Live {
    wan: Link,
    auto: Auto,
    ping: Option<Pinger>,
    ping_error: Option<String>,
    /// the kernel refused a new rate: they stay as they are until the shaping is applied again
    rate_error: Option<String>,
    next_tick: Instant,
    next_ping: Instant,
    logged: Option<Instant>,
}

impl Live {
    fn deadline(&self) -> Instant {
        self.next_tick.min(self.next_ping)
    }

    fn status(&self, now: u64) -> AutoStatus {
        let ms = |v: f64| v.round().clamp(0.0, 1e6) as u32;
        let error = self.rate_error.clone().or_else(|| self.ping_error.clone());
        AutoStatus {
            state: match () {
                _ if error.is_some() => "error",
                _ if self.auto.unanswered(now) => "no answers",
                _ if self.auto.busy(now) => "adjusting",
                _ => "quiet",
            }
            .into(),
            delay_ms: self.auto.delay_now(now).map(ms),
            base_rtt_ms: self.auto.base_rtt().map(ms),
            download: self.auto.download.as_ref().map(AutoDir::of),
            upload: self.auto.upload.as_ref().map(AutoDir::of),
            error,
        }
    }
}

struct Daemon {
    start: Instant,
    /// Some exactly while something is shaped with `auto = true`
    live: Option<Live>,
    cfg: Config,
    path: PathBuf,
    nl: Rtnl,
    applied: Option<Applied>,
    follower: Follower,
    error: Option<String>,
    retry_at: Option<Instant>,
    last_reapply: Option<Instant>,
    status_path: PathBuf,
}

impl Daemon {
    fn log_applied(a: &Applied) {
        let side = |s: &Option<shaper::Side>, dir: &str| match s {
            Some(s) => format!("{dir} {} kbit/s {} on {}", s.kbit, s.kind.name(), s.device.name),
            None => format!("{dir} not shaped"),
        };
        info!(
            "shaping {}: {}, {}{}",
            a.wan.name,
            side(&a.egress, "upload"),
            side(&a.ingress, "download"),
            a.filter.map(|f| format!(" (redirect: {} + mirred)", f.name())).unwrap_or_default()
        );
        if let Some(r) = &a.fallback_reason {
            warn!("cake not available, using htb + fq_codel with the same rates: {r}");
        }
        if let Some(n) = &a.ingress_note {
            warn!("downloads are not shaped: {n}");
        }
    }

    fn ms(&self, t: Instant) -> u64 {
        t.saturating_duration_since(self.start).as_millis() as u64
    }

    /// Automatic rates for what was just applied; `old` goes on if it is about the same.
    fn go_live(&self, a: &Applied, old: Option<Live>) -> Live {
        let now = Instant::now();
        let (down, up) = (self.cfg.download_auto.filter(|_| a.ingress.is_some()), self.cfg.upload_auto.filter(|_| a.egress.is_some()));
        if let Some(l) = old.filter(|l| l.auto.download.is_some() == down.is_some() && l.auto.upload.is_some() == up.is_some()) {
            return Live { rate_error: None, next_tick: now, ..l };
        }
        Live {
            wan: a.wan.clone(),
            auto: Auto::new(self.ms(now), down, up, self.cfg.auto_ping.len(), self.cfg.auto_delay_ms),
            ping: None,
            ping_error: None,
            rate_error: None,
            next_tick: now,
            next_ping: now,
            logged: None,
        }
    }

    /// One look at the line. True when a new rate was refused: is the shaping still there?
    fn auto_step(&mut self) -> bool {
        let start = self.start;
        let ms = |t: Instant| t.saturating_duration_since(start).as_millis() as u64;
        let (Some(l), Some(a)) = (self.live.as_mut(), self.applied.as_mut()) else { return false };
        let mut refused = false;
        let now = Instant::now();
        if let Some(p) = &mut l.ping {
            for r in p.answers() {
                l.auto.answer(ms(now), r.target, ms(r.sent), r.rtt.as_secs_f64() * 1000.0);
            }
        }
        if now >= l.next_tick {
            let t = ms(now);
            if let Some((received, sent)) = wan_bytes(&l.wan.name, &self.cfg) {
                l.auto.counters(t, received, sent);
            }
            let was_busy = l.auto.busy(t);
            let c = if l.rate_error.is_none() { l.auto.tick(t) } else { auto::Change::default() };
            for (ingress, kbit) in [(true, c.download), (false, c.upload)] {
                let Some(kbit) = kbit else { continue };
                if let Err(e) = shaper::set_rate(&mut self.nl, &self.cfg, a, ingress, kbit) {
                    warn!("automatic rates stopped: {e}");
                    l.rate_error = Some(e);
                    refused = true;
                }
            }
            if let Some(delay) = c.cut_ms {
                if l.logged.is_none_or(|t| t.elapsed() >= LOG_CUTS_EVERY) {
                    l.logged = Some(now);
                    let kbit = |d: &Option<auto::Dir>| d.as_ref().map_or("not shaped".into(), |d| format!("{} kbit/s", d.kbit()));
                    info!("the line is full ({delay} ms of extra delay): download now {}, upload {}", kbit(&l.auto.download), kbit(&l.auto.upload));
                }
            }
            let busy = l.auto.busy(t);
            crate::debug!("auto: {}", l.auto.seen(t));
            if busy && !was_busy && l.ping.is_some() {
                l.next_ping = now;
            }
            l.next_tick = now + Duration::from_millis(if busy { auto::TICK_BUSY_MS } else { auto::TICK_QUIET_MS });
        }
        if now >= l.next_ping {
            if l.ping.is_none() {
                match Pinger::open(&l.wan.name, &self.cfg.auto_ping) {
                    Ok(p) => (l.ping, l.ping_error) = (Some(p), None),
                    Err(e) => {
                        if l.ping_error.is_none() {
                            warn!("cannot ping, the rates stay as they are: {e}; trying again every {} s", RETRY_AFTER.as_secs());
                        }
                        l.ping_error = Some(format!("cannot ping: {e}"));
                    }
                }
            }
            l.next_ping = now
                + match &mut l.ping {
                    Some(p) => {
                        p.send();
                        Duration::from_millis(if l.auto.busy(ms(now)) { auto::PING_BUSY_MS } else { auto::PING_QUIET_MS })
                    }
                    None => RETRY_AFTER,
                };
        }
        refused
    }

    fn apply_to(&mut self, to: &Link) {
        // put back what was in place (someone removed the qdiscs), else start at the start
        let old = self.live.take().filter(|l| l.wan == *to);
        let mut cfg = self.cfg.clone();
        if cfg.auto {
            let now = |d: Option<&auto::Dir>, b: Option<auto::Bounds>| d.map(auto::Dir::kbit).or(b.map(|b| b.start)).unwrap_or(0);
            cfg.download_kbit = now(old.as_ref().and_then(|l| l.auto.download.as_ref()), cfg.download_auto);
            cfg.upload_kbit = now(old.as_ref().and_then(|l| l.auto.upload.as_ref()), cfg.upload_auto);
        }
        match shaper::apply(&mut self.nl, &cfg, to) {
            Ok(a) => {
                Self::log_applied(&a);
                if cfg.auto {
                    self.live = Some(self.go_live(&a, old));
                }
                self.applied = Some(a);
                self.error = None;
                self.retry_at = None;
            }
            Err(e) => {
                error!("cannot shape {}: {e}; retrying in {} s", to.name, RETRY_AFTER.as_secs());
                self.error = Some(e);
                self.applied = None;
                self.retry_at = Some(Instant::now() + RETRY_AFTER);
            }
        }
    }

    fn take_off(&mut self, delete_ifb: bool) {
        self.live = None;
        if let Some(a) = self.applied.take() {
            for e in shaper::remove(&mut self.nl, &a, &self.cfg.ifb, delete_ifb) {
                warn!("cleanup: {e}");
            }
            info!("shaping removed from {}", a.wan.name);
        } else if delete_ifb {
            if let Err(e) = shaper::remove_ifb(&mut self.nl, &self.cfg.ifb) {
                warn!("cleanup: {e}");
            }
        }
    }

    /// Act on the settled WAN.
    fn act(&mut self) {
        match wan::decide(self.cfg.enabled, self.applied.as_ref().map(|a| &a.wan), self.follower.stable()) {
            Action::Keep => {}
            Action::Remove(_) => self.take_off(true),
            Action::Move { from, to } => {
                if let Some(f) = from {
                    info!("WAN is now {} (was {}): moving the shaping", to.name, f.name);
                    self.take_off(false);
                }
                self.apply_to(&to);
            }
        }
    }

    fn observe(&mut self, now_ms: u64) -> bool {
        match self.nl.wan(&self.cfg.wan_interfaces) {
            Ok(w) => self.follower.observe(now_ms, w),
            Err(e) => {
                warn!("route dump: {e}");
                false
            }
        }
    }

    fn reload(&mut self) -> bool {
        match Config::load(&self.path) {
            Ok(new) if new == self.cfg => {
                info!("reload: config unchanged");
                false
            }
            Ok(new) => {
                info!("reload: {}", new.summary());
                let ifb_changed = new.ifb != self.cfg.ifb;
                self.take_off(ifb_changed || !new.enabled);
                self.cfg = new;
                self.error = None;
                true
            }
            Err(e) => {
                error!("reload refused, keeping the running config: {e}");
                self.error = Some(format!("reload refused: {e}"));
                false
            }
        }
    }

    /// Counters for the status file, and a check that our qdiscs are still there.
    fn status(&mut self) -> (Status, bool) {
        let mut broken = false;
        let qd = if self.applied.is_some() {
            self.nl.qdiscs().map_err(|e| warn!("qdisc dump: {e}")).unwrap_or_default()
        } else {
            Vec::new()
        };
        let (mut egress, mut ingress) = (None, None);
        if let Some(a) = &self.applied {
            if !qd.is_empty() {
                if let Err(e) = status::intact(a, &qd) {
                    warn!("{e}");
                    broken = true;
                }
            }
            egress = a.egress.as_ref().map(|s| status::side_status(s, &qd));
            ingress = a.ingress.as_ref().map(|s| status::side_status(s, &qd));
        }
        let state = match (&self.applied, self.cfg.enabled) {
            (_, false) => "disabled",
            (Some(_), true) => "active",
            (None, true) if self.error.is_some() => "error",
            (None, true) => "waiting",
        };
        let a = self.applied.as_ref();
        (
            Status {
                version: 1,
                updated: status::unix_now(),
                enabled: self.cfg.enabled,
                state: state.into(),
                interface: a.map(|a| a.wan.name.clone()),
                mode: a.map(|a| a.mode().to_string()),
                fallback_reason: a.and_then(|a| a.fallback_reason.clone()),
                download_kbit: self.cfg.download_kbit,
                upload_kbit: self.cfg.upload_kbit,
                egress,
                ingress,
                ingress_note: a.and_then(|a| a.ingress_note.clone()),
                error: self.error.clone(),
                options: Options::of(&self.cfg),
                auto: (self.cfg.auto && self.cfg.enabled).then(|| match &self.live {
                    Some(l) => l.status(self.ms(Instant::now())),
                    None => AutoStatus { state: "waiting".into(), ..Default::default() },
                }),
            },
            broken,
        )
    }

    fn write_status(&self, s: &Status) {
        if let Err(e) = status::write(&self.status_path, s) {
            warn!("{}: {e}", self.status_path.display());
        }
    }
}

pub fn run(cfg: Config, path: &Path) -> ExitCode {
    let term = Arc::new(AtomicBool::new(false));
    let hup = Arc::new(AtomicBool::new(false));
    let (wake_rx, wake_tx) = match UnixDatagram::pair() {
        Ok(p) => p,
        Err(e) => {
            error!("wake socket: {e}");
            return ExitCode::FAILURE;
        }
    };
    let _ = wake_rx.set_nonblocking(true);
    let _ = wake_tx.set_nonblocking(true);
    for (sig, flag) in [(signal_hook::consts::SIGTERM, &term), (signal_hook::consts::SIGINT, &term), (signal_hook::consts::SIGHUP, &hup)] {
        let r = signal_hook::flag::register(sig, Arc::clone(flag)).and_then(|_| signal_hook::low_level::pipe::register(sig, wake_tx.try_clone()?));
        if let Err(e) = r {
            error!("signal {sig}: {e}");
            return ExitCode::FAILURE;
        }
    }
    let nl = match Rtnl::open() {
        Ok(n) => n,
        Err(e) => {
            error!("rtnetlink: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut events = events_socket();
    let check_every = if events.is_some() { CHECK_EVERY } else { CHECK_FALLBACK };
    info!("sqmd {} starting: {}", env!("CARGO_PKG_VERSION"), cfg.summary());
    let start = Instant::now();
    let mut d = Daemon {
        start,
        live: None,
        cfg,
        path: path.to_path_buf(),
        nl,
        applied: None,
        follower: Follower::new(SETTLE_MS),
        error: None,
        retry_at: None,
        last_reapply: None,
        status_path: status::path(),
    };

    // After a crash or SIGKILL, sqmd's qdiscs may still be on a WAN interface: take them off first
    // (only our "5351:" root; the ingress qdisc only where our ifb shows we were redirecting).
    let had_ifb = d.nl.ifalias(&d.cfg.ifb).as_deref() == Some(tc::IFB_ALIAS);
    for l in wan_like_interfaces(&d.cfg.wan_interfaces) {
        let r = Req { ty: tc::RTM_DELQDISC, flags: 0, payload: tc::del_qdisc(l.ifindex, tc::TC_H_ROOT, tc::ROOT_HANDLE), what: String::new() };
        if d.nl.exec(&r).is_ok() {
            info!("removed a root qdisc left by an earlier sqmd from {}", l.name);
        }
        if had_ifb {
            let r = Req { ty: tc::RTM_DELQDISC, flags: 0, payload: tc::del_qdisc(l.ifindex, tc::TC_H_INGRESS, tc::INGRESS_HANDLE), what: String::new() };
            let _ = d.nl.exec(&r);
        }
    }
    if !d.cfg.enabled && had_ifb {
        let _ = shaper::remove_ifb(&mut d.nl, &d.cfg.ifb);
    }

    let ms = |t: Instant| t.duration_since(start).as_millis() as u64;
    let mut next_check = start;
    let mut next_status = start;
    let mut need = true;
    let mut wake_buf = [0u8; 64];
    if !d.cfg.enabled {
        info!("disabled in {}; idle until reloaded (systemctl reload sqmd)", path.display());
    }
    while !term.load(Ordering::Relaxed) {
        let now = Instant::now();
        if hup.swap(false, Ordering::Relaxed) && d.reload() {
            need = true;
            next_check = now;
        }
        if now >= next_check {
            need |= d.observe(ms(now));
            next_check = now + check_every;
        }
        need |= d.follower.tick(ms(now));
        if d.retry_at.is_some_and(|t| now >= t) {
            d.retry_at = None;
            need = true;
        }
        if need {
            need = false;
            d.act();
            next_status = Instant::now();
        }
        if d.auto_step() {
            next_status = Instant::now(); // which also looks whether the qdiscs are there
        }
        if Instant::now() >= next_status {
            let (s, broken) = d.status();
            d.write_status(&s);
            next_status = Instant::now() + STATUS_EVERY;
            if broken && d.last_reapply.is_none_or(|t| t.elapsed() >= RETRY_AFTER) {
                warn!("sqmd's qdiscs were changed from outside; applying again");
                d.last_reapply = Some(Instant::now());
                d.applied = None;
                need = true;
                continue;
            }
        }
        let now = Instant::now();
        let mut deadline = next_check.min(next_status);
        if let Some(t) = d.retry_at {
            deadline = deadline.min(t);
        }
        if let Some(l) = &d.live {
            deadline = deadline.min(l.deadline());
        }
        if let Some(t) = d.follower.deadline() {
            deadline = deadline.min(start + Duration::from_millis(t));
        }
        let timeout = deadline.saturating_duration_since(now);
        let ready = {
            let mut fds = vec![wake_rx.as_fd()];
            if let Some(e) = &events {
                fds.push(e.as_fd());
            }
            // answers to pings are read at the top of the loop
            if let Some(p) = d.live.as_ref().and_then(|l| l.ping.as_ref()) {
                fds.push(p.fd());
            }
            match nl80211::socket::poll(&fds, timeout) {
                Ok(r) => r,
                Err(e) => {
                    error!("poll: {e}");
                    break;
                }
            }
        };
        if ready[0] {
            while wake_rx.recv(&mut wake_buf).is_ok() {}
        }
        if events.is_some() && ready.get(1).copied().unwrap_or(false) {
            let mut got = false;
            if let Some(e) = events.as_mut() {
                for _ in 0..256 {
                    match e.try_recv() {
                        Ok(Some(_)) => got = true,
                        Ok(None) => break,
                        // ENOBUFS: events were dropped; a fresh dump catches up all the same
                        Err(_) => {
                            got = true;
                            break;
                        }
                    }
                }
            }
            if got {
                // look again once the burst is over
                next_check = next_check.min(Instant::now() + Duration::from_millis(200));
            }
        }
    }
    d.take_off(true);
    let (mut s, _) = d.status();
    s.state = "stopped".into();
    d.write_status(&s);
    info!("stopped");
    ExitCode::SUCCESS
}
