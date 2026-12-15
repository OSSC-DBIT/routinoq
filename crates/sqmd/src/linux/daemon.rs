//! The daemon: one rtnetlink socket for requests and dumps, one subscribed to link and route
//! events, a wake socket for signals, and a single-threaded poll loop (nl80211::socket::poll, so
//! there is no unsafe code here).
//!
//! Each event triggers a route dump; the active WAN goes through the follower's settle time and
//! the shaping moves with it. Every 5 s the qdiscs are dumped for the status file's counters and
//! to check that sqmd's qdiscs are still in place (re-applied if not, at most every 30 s). A route
//! check also runs every 30 s as a safety net (every 2 s without events). SIGHUP re-reads the
//! config; SIGTERM/SIGINT remove everything sqmd created, the ifb included.

use crate::config::Config;
use crate::shaper::{self, Applied, Kernel, Link, Req};
use crate::status::{self, Options, Status};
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

struct Daemon {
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

    fn apply_to(&mut self, to: &Link) {
        match shaper::apply(&mut self.nl, &self.cfg, to) {
            Ok(a) => {
                Self::log_applied(&a);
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
    let mut d = Daemon {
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

    let start = Instant::now();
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
        if let Some(t) = d.follower.deadline() {
            deadline = deadline.min(start + Duration::from_millis(t));
        }
        let timeout = deadline.saturating_duration_since(now);
        let ready = {
            let mut fds = vec![wake_rx.as_fd()];
            if let Some(e) = &events {
                fds.push(e.as_fd());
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
        if ready.get(1).copied().unwrap_or(false) {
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
