//! The daemon: one UDP socket per (interface, family), the protocol engine, a single-threaded
//! poll loop, and a small thread that turns rtnetlink address/link events into a wake-up.
//!
//! Why per-interface sockets: each socket is bound to its device (SO_BINDTODEVICE) and joined to
//! the group on that interface only (with IP_MULTICAST_ALL off), so the socket a packet arrives on
//! *is* the interface, and replies leave through it with that interface's address. No
//! IP_PKTINFO/cmsg parsing (which would need unsafe) is required.
//!
//! Why events and not a periodic rescan: the nl80211 socket has no pollable fd, so a thread
//! blocks on it and writes one byte to the wake socket per event; the main loop then re-reads the
//! addresses with an RTM_GETADDR dump. New addresses are probed within milliseconds, and an idle
//! board sees no timer wake-ups. A full rescan also runs every 60 s as a safety net (every 5 s if
//! the event socket could not be opened).

use super::sys;
use crate::config::Config;
use crate::engine::{Dest, Engine, LinkId, LinkInfo, MDNS_PORT, Out};
use crate::netaddr::{self, IfAddr, RTM_GETADDR, RTNLGRP_IPV4_IFADDR, RTNLGRP_IPV6_IFADDR, RTNLGRP_LINK};
use crate::{debug, error, info, warn};
use nl80211::consts::{IFF_UP, NETLINK_ROUTE, NLM_F_DUMP};
use socket2::{Domain, InterfaceIndexOrAddress, Protocol, Socket, Type};
use std::collections::BTreeMap;
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6, UdpSocket};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixDatagram;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const MDNS_V4: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_V6: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 0xfb);
const RESCAN_EVERY: Duration = Duration::from_secs(60);
const RESCAN_FALLBACK: Duration = Duration::from_secs(5);
/// Datagrams read per socket per wake-up, so one busy interface cannot starve the others.
const BATCH: usize = 64;
/// RFC 6762 §17: mDNS messages may be up to 9000 bytes.
const RECV_BUF: usize = 9000;

struct Sock {
    udp: UdpSocket,
    last_err: Option<Instant>,
}

fn open_v4(ifname: &str, ifindex: u32) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    // share 5353 with any other responder (avahi while testing side by side)
    s.set_reuse_address(true)?;
    s.set_reuse_port(true)?;
    // unprivileged since Linux 5.7 on a socket not yet bound to a device
    s.bind_device(Some(ifname.as_bytes()))?;
    // only the groups this socket joined, on its interface (Linux default: all groups of all sockets)
    let _ = s.set_multicast_all_v4(false);
    // loop on: other programs on the router (an mDNS browser, `netbench mdns-query`) see our answers
    s.set_multicast_loop_v4(true)?;
    // RFC 6762 §11: send with IP TTL 255
    s.set_multicast_ttl_v4(255)?;
    s.set_ttl_v4(255)?;
    s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, MDNS_PORT)).into())?;
    s.join_multicast_v4_n(&MDNS_V4, &InterfaceIndexOrAddress::Index(ifindex))?;
    s.set_nonblocking(true)?;
    Ok(s.into())
}

fn open_v6(ifname: &str, ifindex: u32) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_only_v6(true)?;
    s.set_reuse_address(true)?;
    s.set_reuse_port(true)?;
    s.bind_device(Some(ifname.as_bytes()))?;
    let _ = s.set_multicast_all_v6(false);
    s.set_multicast_loop_v6(true)?;
    s.set_multicast_hops_v6(255)?;
    s.set_unicast_hops_v6(255)?;
    s.set_multicast_if_v6(ifindex)?;
    s.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, MDNS_PORT)).into())?;
    s.join_multicast_v6(&MDNS_V6, ifindex)?;
    s.set_nonblocking(true)?;
    Ok(s.into())
}

/// Administratively up and not known to be without carrier ("unknown" is what TUN and some
/// drivers report while working).
fn iface_up(name: &str) -> bool {
    let flags = std::fs::read_to_string(format!("/sys/class/net/{name}/flags"))
        .ok()
        .and_then(|s| u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok());
    let oper = std::fs::read_to_string(format!("/sys/class/net/{name}/operstate")).unwrap_or_default();
    flags.is_some_and(|f| f & IFF_UP != 0) && matches!(oper.trim(), "up" | "unknown")
}

fn dump_addrs(nl: &mut nl80211::socket::Socket) -> io::Result<Vec<IfAddr>> {
    let replies = nl.request(RTM_GETADDR, NLM_F_DUMP, &netaddr::dump_request())?;
    Ok(replies.iter().filter_map(|p| netaddr::parse(p)).collect())
}

/// Start the rtnetlink event thread; false if events are unavailable (then rescans are periodic).
fn spawn_watcher(dirty: Arc<AtomicBool>, wake: UnixDatagram) -> bool {
    let mut s = match nl80211::socket::Socket::open(NETLINK_ROUTE) {
        Ok(s) => s,
        Err(e) => {
            warn!("rtnetlink events: {e}; re-reading addresses every {} s instead", RESCAN_FALLBACK.as_secs());
            return false;
        }
    };
    for g in [RTNLGRP_LINK, RTNLGRP_IPV4_IFADDR, RTNLGRP_IPV6_IFADDR] {
        if let Err(e) = s.join_group(g) {
            warn!("rtnetlink events: join group {g}: {e}; re-reading addresses every {} s instead", RESCAN_FALLBACK.as_secs());
            return false;
        }
    }
    if let Err(e) = s.set_read_timeout(None) {
        warn!("rtnetlink events: {e}");
        return false;
    }
    let spawned = std::thread::Builder::new().name("rtnl-events".into()).stack_size(64 * 1024).spawn(move || {
        loop {
            match s.recv() {
                Ok(_) => {}
                // ENOBUFS: the kernel dropped events for us; a rescan catches up all the same
                Err(e) if e.raw_os_error() == Some(libc::ENOBUFS) => {}
                Err(e) => {
                    warn!("rtnetlink events: {e}");
                    std::thread::sleep(Duration::from_secs(1));
                }
            }
            dirty.store(true, Ordering::Relaxed);
            let _ = wake.send(&[1]);
        }
    });
    spawned.is_ok()
}

struct Daemon {
    cfg: Config,
    engine: Engine,
    nl: nl80211::socket::Socket,
    socks: BTreeMap<LinkId, Sock>,
    /// per configured interface: what was last logged about it ("up", "missing", ...)
    state: BTreeMap<String, String>,
    /// links whose socket failed to open (logged once until it works)
    open_failed: Vec<LinkId>,
}

impl Daemon {
    fn note(&mut self, ifname: &str, what: &str) {
        if self.state.get(ifname).map(String::as_str) != Some(what) {
            match what {
                "ok" => {}
                _ => info!("{ifname}: {what}; waiting for it"),
            }
            self.state.insert(ifname.to_string(), what.to_string());
        }
    }

    /// Re-read interfaces and addresses, open/close sockets, tell the engine.
    fn rescan(&mut self, now: Instant) {
        let addrs = match dump_addrs(&mut self.nl) {
            Ok(a) => a,
            Err(e) => {
                warn!("rtnetlink address dump: {e}");
                return;
            }
        };
        let mut wanted: Vec<(LinkInfo, String)> = Vec::new();
        for name in self.cfg.interfaces.clone() {
            let Ok(ifindex) = nl80211::rtnl::ifindex(&name) else {
                self.note(&name, "not present");
                continue;
            };
            if !iface_up(&name) {
                self.note(&name, "down");
                continue;
            }
            let a = netaddr::of_interface(&addrs, ifindex, self.cfg.ipv6);
            if a.is_empty() {
                self.note(&name, "no address yet");
                continue;
            }
            self.note(&name, "ok");
            if !a.v4.is_empty() {
                wanted.push((LinkInfo { id: LinkId { ifindex, v6: false }, name: format!("{name}/ipv4"), addrs: a.clone() }, name.clone()));
            }
            if self.cfg.ipv6 && !a.v6.is_empty() {
                wanted.push((LinkInfo { id: LinkId { ifindex, v6: true }, name: format!("{name}/ipv6"), addrs: a }, name.clone()));
            }
        }
        let mut infos = Vec::new();
        for (info, ifname) in wanted {
            if !self.socks.contains_key(&info.id) {
                let r = if info.id.v6 { open_v6(&ifname, info.id.ifindex) } else { open_v4(&ifname, info.id.ifindex) };
                match r {
                    Ok(udp) => {
                        self.open_failed.retain(|x| *x != info.id);
                        self.socks.insert(info.id, Sock { udp, last_err: None });
                    }
                    Err(e) => {
                        if !self.open_failed.contains(&info.id) {
                            warn!("{}: cannot open the mDNS socket: {e}", info.name);
                            self.open_failed.push(info.id);
                        }
                        continue;
                    }
                }
            }
            infos.push(info);
        }
        let keep: Vec<LinkId> = infos.iter().map(|i| i.id).collect();
        self.engine.set_links(now, infos);
        // goodbyes for vanished links go out before their sockets close
        self.flush();
        self.socks.retain(|id, _| keep.contains(id));
    }

    fn flush(&mut self) {
        let out = self.engine.take_output();
        send_all(&mut self.socks, out);
    }
}

fn send_all(socks: &mut BTreeMap<LinkId, Sock>, out: Vec<Out>) {
    for o in out {
        let Some(s) = socks.get_mut(&o.link) else { continue };
        let to: SocketAddr = match o.dest {
            Dest::Multicast if o.link.v6 => SocketAddrV6::new(MDNS_V6, MDNS_PORT, 0, o.link.ifindex).into(),
            Dest::Multicast => SocketAddrV4::new(MDNS_V4, MDNS_PORT).into(),
            Dest::Unicast(a) => a,
        };
        if let Err(e) = s.udp.send_to(&o.data, to) {
            let now = Instant::now();
            if s.last_err.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(10)) {
                s.last_err = Some(now);
                warn!("send to {to}: {e}");
            }
        }
    }
}

pub fn run(cfg: Config) -> ExitCode {
    let term = Arc::new(AtomicBool::new(false));
    let dirty = Arc::new(AtomicBool::new(true));
    let (wake_rx, wake_tx) = match UnixDatagram::pair() {
        Ok(p) => p,
        Err(e) => {
            error!("wake socket: {e}");
            return ExitCode::FAILURE;
        }
    };
    let _ = wake_rx.set_nonblocking(true);
    let _ = wake_tx.set_nonblocking(true);
    // SIGTERM/SIGINT: stop with goodbyes. SIGHUP: re-read the interfaces (the config is read at
    // start only). Each also writes a byte to the wake socket so poll returns at once.
    let signals = [
        (signal_hook::consts::SIGTERM, &term),
        (signal_hook::consts::SIGINT, &term),
        (signal_hook::consts::SIGHUP, &dirty),
    ];
    for (sig, flag) in signals {
        let r = signal_hook::flag::register(sig, Arc::clone(flag))
            .and_then(|_| signal_hook::low_level::pipe::register(sig, wake_tx.try_clone()?));
        if let Err(e) = r {
            error!("signal {sig}: {e}");
            return ExitCode::FAILURE;
        }
    }
    let events = match wake_tx.try_clone() {
        Ok(w) => spawn_watcher(Arc::clone(&dirty), w),
        Err(_) => false,
    };
    let rescan_every = if events { RESCAN_EVERY } else { RESCAN_FALLBACK };
    let nl = match nl80211::socket::Socket::open(NETLINK_ROUTE) {
        Ok(s) => s,
        Err(e) => {
            error!("rtnetlink: {e}");
            return ExitCode::FAILURE;
        }
    };
    let seed = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) ^ (u64::from(std::process::id()) << 32);
    info!("mdnsd {} starting: {}", env!("CARGO_PKG_VERSION"), cfg.summary());
    let engine = Engine::new(cfg.hostname.clone(), cfg.services.clone(), seed);
    let mut d = Daemon { cfg, engine, nl, socks: BTreeMap::new(), state: BTreeMap::new(), open_failed: Vec::new() };
    let mut next_scan = Instant::now();
    let mut buf = vec![0u8; RECV_BUF];
    let mut wake_buf = [0u8; 64];
    while !term.load(Ordering::Relaxed) {
        let now = Instant::now();
        if dirty.swap(false, Ordering::Relaxed) || now >= next_scan {
            d.rescan(now);
            next_scan = now + rescan_every;
        }
        let deadline = d.engine.tick(Instant::now());
        d.flush();
        let now = Instant::now();
        let mut timeout = next_scan.saturating_duration_since(now);
        if let Some(t) = deadline {
            timeout = timeout.min(t.saturating_duration_since(now));
        }
        let ids: Vec<LinkId> = d.socks.keys().copied().collect();
        let mut fds = vec![wake_rx.as_raw_fd()];
        fds.extend(ids.iter().filter_map(|id| d.socks.get(id)).map(|s| s.udp.as_raw_fd()));
        let ready = match sys::poll_readable(&fds, timeout) {
            Ok(r) => r,
            Err(e) => {
                error!("poll: {e}");
                return ExitCode::FAILURE;
            }
        };
        if ready[0] {
            while wake_rx.recv(&mut wake_buf).is_ok() {}
        }
        for (k, id) in ids.iter().enumerate() {
            if !ready.get(k + 1).copied().unwrap_or(false) {
                continue;
            }
            let Some(s) = d.socks.get(id) else { continue };
            for _ in 0..BATCH {
                match s.udp.recv_from(&mut buf) {
                    Ok((n, src)) => d.engine.on_packet(Instant::now(), *id, src, &buf[..n]),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) => {
                        debug!("receive: {e}");
                        break;
                    }
                }
            }
        }
    }
    let n = d.engine.shutdown();
    d.flush();
    info!("stopping: goodbye sent on {n} link(s)");
    ExitCode::SUCCESS
}
