//! The daemon: per LAN interface an SSDP socket (0.0.0.0:1900, bound to the device, joined to
//! 239.255.255.250 there), a NAT-PMP/PCP socket (LAN address:5351) and the HTTP listener (LAN
//! address:http_port), all with SO_BINDTODEVICE so nothing arriving on the WAN or guest network
//! can reach them, whatever the firewall says. One single-threaded poll loop
//! (nl80211::socket::poll) over those, the HTTP connections, an rtnetlink event socket (links,
//! addresses, routes: the LAN addresses and the active WAN) and the signal wake socket.
//!
//! The mappings live in memory only (leases expire; clients renew them); on stop the nftables
//! table is removed and SSDP byebyes are sent. SIGHUP re-reads the config and starts over (the
//! epoch restarts, so NAT-PMP/PCP clients notice and map again).

use crate::config::Config;
use crate::desc::Identity;
use crate::mapping::{Firewall, Listening, Mapping, Proto, Service, Source};
use crate::ratelimit::Limiter;
use crate::status::{self, Status};
use crate::{debug, error, http, igd, info, nft, pmp, ports, ssdp, warn};
use nl80211::consts::{IFF_UP, NETLINK_ROUTE, NLM_F_DUMP};
use nl80211::route::{self, Addr4, RTNLGRP_IPV4_IFADDR, RTNLGRP_IPV4_ROUTE, RTNLGRP_LINK};
use nl80211::socket::Socket as Netlink;
use socket2::{Domain, InterfaceIndexOrAddress, Protocol, Socket, Type};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const MAX_CONNS: usize = 16;
const CONN_TIMEOUT: Duration = Duration::from_secs(5);
const STATUS_EVERY: Duration = Duration::from_secs(5);
const RESCAN_EVERY: Duration = Duration::from_secs(30);
const RESCAN_FALLBACK: Duration = Duration::from_secs(5);
const FW_RETRY: Duration = Duration::from_secs(30);
const BATCH: usize = 32;
const ALL_HOSTS: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 1);

/// The nftables firewall, shared with the daemon (which changes its WAN interface).
struct SharedNft(Rc<RefCell<nft::Nft>>);
impl Firewall for SharedNft {
    fn apply(&mut self, active: &[Mapping]) -> Result<(), String> {
        self.0.borrow_mut().apply(active)
    }
}

/// /proc/self/net listeners, with the current WAN address.
struct SharedProc(Rc<RefCell<Option<Ipv4Addr>>>);
impl Listening for SharedProc {
    fn ports(&self) -> Result<BTreeSet<(Proto, u16)>, String> {
        ports::Proc { root: PathBuf::from("/proc/self/net"), wan: *self.0.borrow() }.ports()
    }
}

struct Lan {
    name: String,
    ifindex: u32,
    addr: Addr4,
    ssdp: Option<UdpSocket>,
    pmp: Option<UdpSocket>,
    http: Option<TcpListener>,
}

struct Conn {
    stream: TcpStream,
    peer: Ipv4Addr,
    lan_ifindex: u32,
    buf: Vec<u8>,
    deadline: Instant,
    sent_continue: bool,
}

struct Pending {
    at: Instant,
    lan_ifindex: u32,
    to: SocketAddr,
    data: Vec<u8>,
}

fn open_ssdp(name: &str, ifindex: u32, addr: Ipv4Addr) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    s.set_reuse_port(true)?;
    // before bind: unprivileged since Linux 5.7 on a socket not yet bound to a device
    s.bind_device(Some(name.as_bytes()))?;
    let _ = s.set_multicast_all_v4(false);
    s.set_multicast_loop_v4(false)?;
    s.set_multicast_ttl_v4(2)?; // UPnP 1.1: TTL 2
    s.set_multicast_if_v4(&addr)?;
    s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, ssdp::PORT)).into())?;
    s.join_multicast_v4_n(&ssdp::GROUP, &InterfaceIndexOrAddress::Index(ifindex))?;
    s.set_nonblocking(true)?;
    Ok(s.into())
}

fn open_pmp(name: &str, addr: Ipv4Addr) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_reuse_address(true)?;
    s.bind_device(Some(name.as_bytes()))?;
    s.set_multicast_loop_v4(false)?;
    s.set_multicast_ttl_v4(1)?;
    s.set_multicast_if_v4(&addr)?;
    s.bind(&SocketAddr::from((addr, pmp::PORT)).into())?;
    s.set_nonblocking(true)?;
    Ok(s.into())
}

fn open_http(name: &str, addr: Ipv4Addr, port: u16) -> io::Result<TcpListener> {
    let s = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?;
    s.set_reuse_address(true)?;
    s.bind_device(Some(name.as_bytes()))?;
    s.bind(&SocketAddr::from((addr, port)).into())?;
    s.listen(16)?;
    s.set_nonblocking(true)?;
    Ok(s.into())
}

/// Administratively up and not known to be without carrier.
fn iface_up(name: &str) -> bool {
    let flags = std::fs::read_to_string(format!("/sys/class/net/{name}/flags"))
        .ok()
        .and_then(|s| u32::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok());
    let oper = std::fs::read_to_string(format!("/sys/class/net/{name}/operstate")).unwrap_or_default();
    flags.is_some_and(|f| f & IFF_UP != 0) && matches!(oper.trim(), "up" | "unknown")
}

fn sys_u64(dev: &str, what: &str) -> u64 {
    std::fs::read_to_string(format!("/sys/class/net/{dev}/{what}")).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
}

fn events_socket() -> Option<Netlink> {
    let s = Netlink::open(NETLINK_ROUTE).map_err(|e| warn!("rtnetlink events: {e}")).ok()?;
    for g in [RTNLGRP_LINK, RTNLGRP_IPV4_IFADDR, RTNLGRP_IPV4_ROUTE] {
        if let Err(e) = s.join_group(g) {
            warn!("rtnetlink events: join group {g}: {e}");
            return None;
        }
    }
    let _ = s.set_recv_buffer(256 * 1024);
    Some(s)
}

fn uuid_seed(cfg: &Config) -> String {
    cfg.uuid_seed
        .clone()
        .or_else(|| std::fs::read_to_string("/etc/machine-id").ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()))
        .unwrap_or_else(|| "upnpd".into())
}

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

type Snapshot = BTreeMap<(Proto, u16), (Ipv4Addr, u16, Source, bool, u64)>;

fn snapshot(svc: &Service) -> Snapshot {
    svc.table.all().map(|m| ((m.proto, m.ext_port), (m.client, m.int_port, m.source, m.enabled, m.expires))).collect()
}

struct Daemon {
    cfg: Config,
    path: PathBuf,
    nl: Netlink,
    lans: Vec<Lan>,
    iface_state: BTreeMap<String, String>,
    router_addrs: Vec<Ipv4Addr>,
    conns: Vec<Conn>,
    pending: Vec<Pending>,
    svc: Service,
    nft: Rc<RefCell<nft::Nft>>,
    proc_wan: Rc<RefCell<Option<Ipv4Addr>>>,
    id: Identity,
    limiter: Limiter,
    rng: Rng,
    start: Instant,
    epoch_base: u64,
    wan: Option<(String, u32)>,
    ext_ip: Option<Ipv4Addr>,
    wan_since: Instant,
    boot_id: u32,
    next_notify: Option<Instant>,
    quick_notifies: u8,
    announce: Option<(Instant, u8, Duration)>,
    counters: status::Counters,
    fw_retry: Option<Instant>,
    dirty: bool,
}

impl Daemon {
    fn now_s(&self) -> u64 {
        self.start.elapsed().as_secs()
    }
    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis() as u64
    }
    fn epoch(&self) -> u32 {
        self.now_s().saturating_sub(self.epoch_base).min(u64::from(u32::MAX)) as u32
    }
    fn location(&self, lan: &Lan) -> String {
        format!("http://{}:{}{}", lan.addr.addr, self.cfg.http_port, crate::desc::DESC_PATH)
    }

    /// A LAN client we answer: on the interface's subnet, not the router, not network/broadcast.
    fn client_ok(&self, lan: &Lan, ip: Ipv4Addr) -> bool {
        lan.addr.contains(ip) && ip != lan.addr.network() && ip != lan.addr.broadcast() && !self.router_addrs.contains(&ip)
    }

    fn sync_fw(&mut self) {
        match self.svc.sync() {
            Ok(()) => {
                self.fw_retry = None;
                let text = self.nft.borrow().last.clone();
                let _ = std::fs::write(status::runtime_dir().join("upnp.nft"), text);
            }
            Err(e) => {
                error!("nftables: {e}; retrying in {} s", FW_RETRY.as_secs());
                self.fw_retry = Some(Instant::now() + FW_RETRY);
            }
        }
        self.dirty = true;
    }

    fn close_lan(&mut self, i: usize) {
        let lan = self.lans.remove(i);
        if let Some(s) = &lan.ssdp {
            for m in ssdp::notifications(&self.id, &self.location(&lan), false, self.boot_id) {
                let _ = s.send_to(m.as_bytes(), (ssdp::GROUP, ssdp::PORT));
            }
        }
        self.conns.retain(|c| c.lan_ifindex != lan.ifindex);
        self.pending.retain(|p| p.lan_ifindex != lan.ifindex);
        info!("no longer serving {}", lan.name);
    }

    fn open_lan(&mut self, name: &str, ifindex: u32, addr: Addr4) -> Result<Lan, String> {
        let mut lan = Lan { name: name.into(), ifindex, addr, ssdp: None, pmp: None, http: None };
        if self.cfg.upnp {
            lan.ssdp = Some(open_ssdp(name, ifindex, addr.addr).map_err(|e| format!("SSDP socket: {e}"))?);
            lan.http = Some(open_http(name, addr.addr, self.cfg.http_port).map_err(|e| format!("HTTP {}:{}: {e}", addr.addr, self.cfg.http_port))?);
        }
        if self.cfg.natpmp || self.cfg.pcp {
            lan.pmp = Some(open_pmp(name, addr.addr).map_err(|e| format!("NAT-PMP/PCP {}:{}: {e}", addr.addr, pmp::PORT))?);
        }
        Ok(lan)
    }

    /// Re-read addresses and routes: open/close LAN sockets, follow the WAN and its address.
    fn rescan(&mut self) {
        let addrs: Vec<Addr4> = match self.nl.request(route::RTM_GETADDR, NLM_F_DUMP, &route::addr_dump_request()) {
            Ok(r) => r.iter().filter_map(|p| route::parse_addr4(p)).collect(),
            Err(e) => {
                warn!("address dump: {e}");
                return;
            }
        };
        self.router_addrs = addrs.iter().map(|a| a.addr).collect();
        let mut wanted = Vec::new();
        for name in self.cfg.interfaces.clone() {
            let st = match nl80211::rtnl::ifindex(&name) {
                Err(_) => "missing".to_string(),
                Ok(_) if !iface_up(&name) => "down".to_string(),
                Ok(i) => match route::primary_addr4(&addrs, i) {
                    None => "no address".to_string(),
                    Some(a) => {
                        wanted.push((name.clone(), i, a));
                        "ok".to_string()
                    }
                },
            };
            if self.iface_state.get(&name) != Some(&st) && st != "ok" {
                info!("{name}: {st}; waiting for it");
            }
            self.iface_state.insert(name, st);
        }
        let mut i = 0;
        while i < self.lans.len() {
            let l = &self.lans[i];
            if wanted.iter().any(|(n, idx, a)| *n == l.name && *idx == l.ifindex && *a == l.addr) {
                i += 1;
            } else {
                self.close_lan(i);
            }
        }
        for (name, ifindex, addr) in wanted {
            if self.lans.iter().any(|l| l.name == name) {
                continue;
            }
            match self.open_lan(&name, ifindex, addr) {
                Ok(l) => {
                    info!("serving {name} {}/{}{}", addr.addr, addr.prefix, if self.cfg.upnp { format!(", {}", self.location(&l)) } else { String::new() });
                    self.lans.push(l);
                    self.next_notify = Some(Instant::now());
                    self.quick_notifies = 2;
                    self.announce = Some((Instant::now(), 10, Duration::from_millis(250)));
                }
                Err(e) => {
                    warn!("{name}: {e}");
                    self.iface_state.insert(name, format!("error: {e}"));
                }
            }
        }
        // the WAN
        let mut routes = Vec::new();
        match self.nl.request(route::RTM_GETROUTE, NLM_F_DUMP, &route::route_dump_request(route::AF_INET)) {
            Ok(r) => routes.extend(r.iter().filter_map(|p| route::parse_route(p))),
            Err(e) => warn!("route dump: {e}"),
        }
        let wan = route::pick_wan(&routes, &self.cfg.wan_interfaces, route::ifname);
        let wan_ip = wan.as_ref().and_then(|(_, i)| route::primary_addr4(&addrs, *i)).map(|a| a.addr);
        let ext_ip = if wan.is_some() { self.cfg.external_ip.or(wan_ip) } else { None };
        if wan.as_ref().map(|w| &w.0) != self.wan.as_ref().map(|w| &w.0) {
            match &wan {
                Some((n, _)) => info!("WAN is {n}: mappings are forwarded from there"),
                None => info!("no WAN default route: mappings are kept but not forwarded"),
            }
            self.nft.borrow_mut().wan = wan.as_ref().map(|w| w.0.clone());
            self.wan = wan;
            self.sync_fw();
        } else {
            self.wan = wan;
        }
        *self.proc_wan.borrow_mut() = wan_ip;
        if ext_ip != self.ext_ip {
            info!("external address {}", ext_ip.map(|i| i.to_string()).unwrap_or_else(|| "unknown".into()));
            self.ext_ip = ext_ip;
            self.wan_since = Instant::now();
            self.announce = Some((Instant::now(), 10, Duration::from_millis(250)));
            self.dirty = true;
        }
    }

    fn log_changes(&mut self, before: &Snapshot) {
        let after = snapshot(&self.svc);
        let now = self.now_s();
        for (k, v) in &after {
            let new = match before.get(k) {
                None => true,
                Some(old) => (old.0, old.1, old.3) != (v.0, v.1, v.3),
            };
            if new {
                self.counters.mappings_added += 1;
                info!("mapped {} {} -> {}:{} ({}, {} s{})", k.0.name(), k.1, v.0, v.1, v.2.name(), v.4.saturating_sub(now), if v.3 { "" } else { ", disabled" });
            }
        }
        for (k, v) in before {
            if !after.contains_key(k) {
                info!("unmapped {} {} -> {}:{}", k.0.name(), k.1, v.0, v.1);
            }
        }
        if *before != after {
            self.dirty = true;
            if self.svc.fw_error.is_none() {
                let text = self.nft.borrow().last.clone();
                let _ = std::fs::write(status::runtime_dir().join("upnp.nft"), text);
            }
        }
    }

    fn on_ssdp(&mut self, li: usize) {
        let mut buf = [0u8; ssdp::MAX_REQUEST + 1];
        for _ in 0..BATCH {
            let Some(sock) = self.lans[li].ssdp.as_ref() else { return };
            let (n, src) = match sock.recv_from(&mut buf) {
                Ok((n, SocketAddr::V4(s))) => (n, s),
                Ok(_) => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(e) => {
                    debug!("ssdp receive: {e}");
                    return;
                }
            };
            if !self.client_ok(&self.lans[li], *src.ip()) {
                continue;
            }
            let Some(search) = ssdp::parse_search(&buf[..n]) else { continue };
            self.counters.requests += 1;
            let now_ms = self.now_ms();
            if !self.limiter.allow(*src.ip(), now_ms) {
                self.counters.rate_limited += 1;
                continue;
            }
            let ifindex = self.lans[li].ifindex;
            let answers = ssdp::answers(&self.id, &search, &self.location(&self.lans[li]), self.boot_id);
            debug!("M-SEARCH {} from {src}: {} answer(s)", search.st, answers.len());
            // UPnP: answer a multicast search after a random delay within MX (here at most 1 s)
            let delay = match search.mx {
                Some(mx) => Duration::from_millis(self.rng.next() % (u64::from(mx.min(2)) * 500)),
                None => Duration::ZERO,
            };
            let at = Instant::now() + delay;
            for a in answers {
                self.pending.push(Pending { at, lan_ifindex: ifindex, to: SocketAddr::V4(src), data: a.into_bytes() });
            }
            if self.pending.len() > 256 {
                self.pending.drain(..self.pending.len() - 256);
            }
        }
    }

    fn flush_pending(&mut self) {
        let now = Instant::now();
        let (due, rest): (Vec<Pending>, Vec<Pending>) = std::mem::take(&mut self.pending).into_iter().partition(|p| p.at <= now);
        self.pending = rest;
        for p in due {
            if let Some(s) = self.lans.iter().find(|l| l.ifindex == p.lan_ifindex).and_then(|l| l.ssdp.as_ref()) {
                let _ = s.send_to(&p.data, p.to);
            }
        }
    }

    fn on_pmp(&mut self, li: usize) {
        let mut buf = [0u8; pmp::MAX_PCP + 4];
        for _ in 0..BATCH {
            let Some(sock) = self.lans[li].pmp.as_ref() else { return };
            let (n, src) = match sock.recv_from(&mut buf) {
                Ok((n, SocketAddr::V4(s))) => (n, s),
                Ok(_) => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(e) => {
                    debug!("pmp receive: {e}");
                    return;
                }
            };
            if !self.client_ok(&self.lans[li], *src.ip()) || n == 0 {
                continue;
            }
            self.counters.requests += 1;
            let now_ms = self.now_ms();
            if !self.limiter.allow(*src.ip(), now_ms) {
                self.counters.rate_limited += 1;
                continue;
            }
            let ctx = pmp::Ctx { client: *src.ip(), ext_ip: self.ext_ip, epoch: self.epoch(), now: self.now_s(), natpmp: self.cfg.natpmp, pcp: self.cfg.pcp };
            let before = snapshot(&self.svc);
            let reply = pmp::handle(&mut self.svc, &ctx, &buf[..n]);
            self.log_changes(&before);
            if let Some(r) = reply {
                let refused = match r.first() {
                    Some(0) => r.get(2..4).is_some_and(|c| c != [0, 0]),
                    Some(2) => r.get(3).is_some_and(|&c| c != 0),
                    _ => false,
                };
                if refused {
                    self.counters.refused += 1;
                    debug!("NAT-PMP/PCP from {src}: refused");
                }
                if let Some(sock) = self.lans[li].pmp.as_ref() {
                    let _ = sock.send_to(&r, src);
                }
            }
        }
    }

    fn on_accept(&mut self, li: usize) {
        for _ in 0..8 {
            let Some(l) = self.lans[li].http.as_ref() else { return };
            let (stream, peer) = match l.accept() {
                Ok((s, SocketAddr::V4(p))) => (s, p),
                Ok(_) => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => return,
                Err(e) => {
                    debug!("accept: {e}");
                    return;
                }
            };
            if !self.client_ok(&self.lans[li], *peer.ip()) {
                continue;
            }
            self.counters.requests += 1;
            let now_ms = self.now_ms();
            if !self.limiter.allow(*peer.ip(), now_ms) {
                self.counters.rate_limited += 1;
                let _ = (&stream).write(&http::status_only(503));
                continue;
            }
            if stream.set_nonblocking(true).is_err() {
                continue;
            }
            if self.conns.len() >= MAX_CONNS {
                self.conns.remove(0);
            }
            self.conns.push(Conn { stream, peer: *peer.ip(), lan_ifindex: self.lans[li].ifindex, buf: Vec::new(), deadline: Instant::now() + CONN_TIMEOUT, sent_continue: false });
        }
    }

    fn link_info(&self) -> igd::LinkInfo {
        let Some((dev, _)) = &self.wan else { return igd::LinkInfo::default() };
        let speed = sys_u64(dev, "speed").clamp(0, 4000);
        let bps = if speed == 0 { 0 } else { (speed * 1_000_000) as u32 };
        igd::LinkInfo {
            up: self.ext_ip.is_some(),
            tx_bytes: sys_u64(dev, "statistics/tx_bytes"),
            rx_bytes: sys_u64(dev, "statistics/rx_bytes"),
            tx_packets: sys_u64(dev, "statistics/tx_packets"),
            rx_packets: sys_u64(dev, "statistics/rx_packets"),
            up_bps: bps,
            down_bps: bps,
        }
    }

    /// Read from connection `ci`; false when it is finished (answered or broken).
    fn on_conn(&mut self, ci: usize) -> bool {
        let mut tmp = [0u8; 4096];
        // EOF right after the request is normal: clients like socat or `curl -T` half-close
        // their side once the request is sent and still wait for the answer
        let mut eof = false;
        loop {
            let c = &mut self.conns[ci];
            match c.stream.read(&mut tmp) {
                Ok(0) => {
                    eof = true;
                    break;
                }
                Ok(n) => {
                    c.buf.extend_from_slice(&tmp[..n]);
                    if c.buf.len() > http::MAX_HEAD + http::MAX_BODY + 4 {
                        break;
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(_) => return false,
            }
        }
        let parsed = http::parse(&self.conns[ci].buf);
        let reply = match parsed {
            // the peer closed before a whole request arrived: nothing to answer
            http::Parse::Incomplete { .. } if eof => return false,
            http::Parse::Incomplete { expect_continue } => {
                let c = &mut self.conns[ci];
                if expect_continue && !c.sent_continue {
                    c.sent_continue = true;
                    let _ = c.stream.write(b"HTTP/1.1 100 Continue\r\n\r\n");
                }
                return true;
            }
            http::Parse::Error(code) => http::status_only(code),
            http::Parse::Done(req) => {
                let (peer, ifindex) = (self.conns[ci].peer, self.conns[ci].lan_ifindex);
                let Some(lan) = self.lans.iter().find(|l| l.ifindex == ifindex) else { return false };
                let lan_ip = lan.addr.addr;
                let mut id = self.id.clone();
                id.presentation_url = format!("http://{lan_ip}/");
                let ctx = igd::Ctx { client: peer, ext_ip: self.ext_ip, now: self.now_s(), uptime: self.wan_since.elapsed().as_secs(), id: &id, link: self.link_info() };
                let before = snapshot(&self.svc);
                let mut log = Vec::new();
                let r = http::handle(&req, lan_ip, self.cfg.http_port, &mut self.svc, &ctx, &mut log);
                for l in log {
                    info!("{l}");
                }
                self.log_changes(&before);
                if r.get(9..12) == Some(b"500") {
                    self.counters.refused += 1;
                }
                r
            }
        };
        let c = &mut self.conns[ci];
        // the answer is a few KB at most: write it out with a short blocking timeout
        let _ = c.stream.set_nonblocking(false);
        let _ = c.stream.set_write_timeout(Some(Duration::from_secs(1)));
        let _ = c.stream.write_all(&reply);
        let _ = c.stream.shutdown(std::net::Shutdown::Write);
        // closing with unread input would make the kernel send a RST, which can destroy the
        // answer still in flight: read away whatever is left (without waiting)
        let _ = c.stream.set_nonblocking(true);
        for _ in 0..16 {
            match c.stream.read(&mut tmp) {
                Ok(n) if n > 0 => {}
                _ => break,
            }
        }
        false
    }

    fn notify_round(&mut self, alive: bool) {
        for lan in &self.lans {
            let Some(s) = &lan.ssdp else { continue };
            for m in ssdp::notifications(&self.id, &self.location(lan), alive, self.boot_id) {
                if let Err(e) = s.send_to(m.as_bytes(), (ssdp::GROUP, ssdp::PORT)) {
                    debug!("NOTIFY on {}: {e}", lan.name);
                    break;
                }
            }
        }
    }

    fn announce_round(&mut self) {
        let (natpmp, pcp) = (pmp::pmp_external(self.ext_ip, self.epoch()), pmp::pcp_announce(self.epoch()));
        for lan in &self.lans {
            let Some(s) = &lan.pmp else { continue };
            let to = SocketAddrV4::new(ALL_HOSTS, pmp::ANNOUNCE_PORT);
            if self.cfg.natpmp {
                let _ = s.send_to(&natpmp, to);
            }
            if self.cfg.pcp {
                let _ = s.send_to(&pcp, to);
            }
        }
    }

    fn teardown(&mut self) {
        while !self.lans.is_empty() {
            self.close_lan(0);
        }
        self.conns.clear();
        self.pending.clear();
        self.svc.clear();
        let nft = self.nft.borrow().nft.clone();
        if let Err(e) = nft::run(&nft, &nft::remove_text()) {
            warn!("removing table ip {}: {e}", nft::TABLE);
        }
        self.nft.borrow_mut().last.clear();
        self.wan = None;
        self.ext_ip = None;
    }

    fn reload(&mut self) {
        match Config::load(&self.path) {
            Ok(new) if new == self.cfg => info!("reload: config unchanged"),
            Ok(new) => {
                info!("reload: {}; starting over (clients map again)", new.summary());
                self.teardown();
                self.limiter = Limiter::new(new.rate_limit_per_s, new.rate_limit_burst);
                self.id = Identity::new(new.igd_version, &uuid_seed(&new), &new.friendly_name, "");
                self.svc.table.limits = new.limits.clone();
                self.epoch_base = self.now_s();
                self.boot_id = self.boot_id.wrapping_add(1);
                self.cfg = new;
            }
            Err(e) => error!("reload refused, keeping the running config: {e}"),
        }
        self.dirty = true;
    }

    fn status(&self) -> Status {
        let (now, unix) = (self.now_s(), status::unix_now());
        let l = &self.cfg.limits;
        Status {
            version: 1,
            updated: unix,
            enabled: self.cfg.enabled,
            state: if !self.cfg.enabled {
                "disabled"
            } else if self.wan.is_none() {
                "no wan"
            } else {
                "running"
            }
            .into(),
            wan_interface: self.wan.as_ref().map(|w| w.0.clone()),
            external_ip: self.ext_ip.map(|i| i.to_string()),
            interfaces: self
                .cfg
                .interfaces
                .iter()
                .map(|n| {
                    let lan = self.lans.iter().find(|l| &l.name == n);
                    status::Iface {
                        name: n.clone(),
                        address: lan.map(|l| format!("{}/{}", l.addr.addr, l.addr.prefix)),
                        state: self.iface_state.get(n).cloned().unwrap_or_else(|| if self.cfg.enabled { "unknown".into() } else { "disabled".into() }),
                    }
                })
                .collect(),
            http_port: self.cfg.http_port,
            igd_version: self.cfg.igd_version,
            upnp: self.cfg.upnp,
            natpmp: self.cfg.natpmp,
            pcp: self.cfg.pcp,
            mappings: self.svc.table.all().map(|m| status::entry(m, now, unix)).collect(),
            limits: status::LimitInfo {
                max_mappings: l.max_mappings,
                max_per_client: l.max_per_client,
                min_lease_s: l.min_lease,
                max_lease_s: l.max_lease,
                external_ports: format!("{}-{}", l.ext_ports.0, l.ext_ports.1),
                internal_ports: format!("{}-{}", l.int_ports.0, l.int_ports.1),
            },
            counters: self.counters.clone(),
            firewall: match &self.svc.fw_error {
                None => "ok".into(),
                Some(e) => format!("error: {}", e.chars().take(200).collect::<String>()),
            },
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
    let nl = match Netlink::open(NETLINK_ROUTE) {
        Ok(n) => n,
        Err(e) => {
            error!("rtnetlink: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut events = events_socket();
    let rescan_every = if events.is_some() { RESCAN_EVERY } else { RESCAN_FALLBACK };
    let nft_path = std::env::var("UPNPD_NFT").unwrap_or_else(|_| nft::NFT.to_string());
    let nft = Rc::new(RefCell::new(nft::Nft { nft: nft_path, wan: None, last: String::new() }));
    let proc_wan = Rc::new(RefCell::new(None));
    let svc = Service::new(cfg.limits.clone(), Box::new(SharedNft(Rc::clone(&nft))), Box::new(SharedProc(Rc::clone(&proc_wan))));
    let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) ^ (u64::from(std::process::id()) << 32);
    info!("upnpd {} starting: {}", env!("CARGO_PKG_VERSION"), cfg.summary());
    let mut d = Daemon {
        limiter: Limiter::new(cfg.rate_limit_per_s, cfg.rate_limit_burst),
        id: Identity::new(cfg.igd_version, &uuid_seed(&cfg), &cfg.friendly_name, ""),
        cfg,
        path: path.to_path_buf(),
        nl,
        lans: Vec::new(),
        iface_state: BTreeMap::new(),
        router_addrs: Vec::new(),
        conns: Vec::new(),
        pending: Vec::new(),
        svc,
        nft,
        proc_wan,
        rng: Rng(seed | 1),
        start: Instant::now(),
        epoch_base: 0,
        wan: None,
        ext_ip: None,
        wan_since: Instant::now(),
        boot_id: status::unix_now() as u32,
        next_notify: None,
        quick_notifies: 0,
        announce: None,
        counters: status::Counters::default(),
        fw_retry: None,
        dirty: true,
    };
    if let Err(e) = (ports::Proc { root: PathBuf::from("/proc/self/net"), wan: None }).ports() {
        error!("cannot read the router's listening sockets ({e}): every mapping will be refused");
    }
    // a table left by a crash or SIGKILL goes first
    let nft_bin = d.nft.borrow().nft.clone();
    if let Err(e) = nft::run(&nft_bin, &nft::remove_text()) {
        warn!("nftables: {e}");
    }
    let status_path = status::path();
    let mut next_scan = Instant::now();
    let mut next_status = Instant::now();
    let mut wake_buf = [0u8; 64];
    if !d.cfg.enabled {
        info!("disabled in {}; idle until reloaded (systemctl reload upnpd)", path.display());
    }
    let mut say_ready = d.cfg.enabled;
    while !term.load(Ordering::Relaxed) {
        if hup.swap(false, Ordering::Relaxed) {
            d.reload();
            next_scan = Instant::now();
            say_ready = d.cfg.enabled;
            if !d.cfg.enabled {
                info!("disabled; idle until reloaded");
            }
        }
        let now = Instant::now();
        if d.cfg.enabled && now >= next_scan {
            d.rescan();
            next_scan = Instant::now() + rescan_every;
            if say_ready {
                say_ready = false;
                let serving: Vec<&str> = d.lans.iter().map(|l| l.name.as_str()).collect();
                info!("upnpd ready: serving [{}], wan {}", serving.join(", "), d.wan.as_ref().map_or("none yet", |w| w.0.as_str()));
            }
        }
        // leases
        let expired = d.svc.expire(d.now_s());
        for m in &expired {
            info!("expired {} {} -> {}:{}", m.proto.name(), m.ext_port, m.client, m.int_port);
        }
        if !expired.is_empty() {
            d.counters.expired += expired.len() as u64;
            d.dirty = true;
        }
        if d.fw_retry.is_some_and(|t| Instant::now() >= t) {
            d.sync_fw();
        }
        d.flush_pending();
        if d.next_notify.is_some_and(|t| Instant::now() >= t) {
            d.notify_round(true);
            d.next_notify = Some(if d.quick_notifies > 0 {
                d.quick_notifies -= 1;
                Instant::now() + Duration::from_secs(2)
            } else {
                Instant::now() + Duration::from_secs(u64::from(d.cfg.notify_interval_s))
            });
        }
        if let Some((t, left, iv)) = d.announce {
            if Instant::now() >= t {
                d.announce_round();
                d.announce = (left > 1).then(|| (Instant::now() + iv, left - 1, iv * 2));
            }
        }
        if d.dirty || Instant::now() >= next_status {
            if let Err(e) = status::write(&status_path, &d.status()) {
                warn!("{}: {e}", status_path.display());
            }
            d.dirty = false;
            next_status = Instant::now() + STATUS_EVERY;
        }
        // drop connections that took too long
        let now = Instant::now();
        d.conns.retain(|c| c.deadline > now);

        // wait
        let mut deadline = next_status;
        if d.cfg.enabled {
            deadline = deadline.min(next_scan);
        }
        for t in [d.next_notify, d.announce.map(|a| a.0), d.fw_retry, d.pending.iter().map(|p| p.at).min(), d.conns.iter().map(|c| c.deadline).min()].into_iter().flatten() {
            deadline = deadline.min(t);
        }
        if let Some(e) = d.svc.table.next_expiry() {
            deadline = deadline.min(d.start + Duration::from_secs(e));
        }
        let timeout = deadline.saturating_duration_since(Instant::now());
        // fd order: wake, events, per LAN (ssdp, pmp, http), then connections
        let mut kinds: Vec<(u8, usize)> = Vec::new();
        let ready = {
            let mut fds: Vec<BorrowedFd<'_>> = vec![wake_rx.as_fd()];
            kinds.push((0, 0));
            if let Some(e) = &events {
                fds.push(e.as_fd());
                kinds.push((1, 0));
            }
            for (i, l) in d.lans.iter().enumerate() {
                if let Some(s) = &l.ssdp {
                    fds.push(s.as_fd());
                    kinds.push((2, i));
                }
                if let Some(s) = &l.pmp {
                    fds.push(s.as_fd());
                    kinds.push((3, i));
                }
                if let Some(s) = &l.http {
                    fds.push(s.as_fd());
                    kinds.push((4, i));
                }
            }
            for (i, c) in d.conns.iter().enumerate() {
                fds.push(c.stream.as_fd());
                kinds.push((5, i));
            }
            match nl80211::socket::poll(&fds, timeout) {
                Ok(r) => r,
                Err(e) => {
                    error!("poll: {e}");
                    break;
                }
            }
        };
        // connections first (reading never changes their indices), then the finished ones go,
        // then the sockets (accepting may evict the oldest connection)
        let mut done_conns = Vec::new();
        for (k, (kind, i)) in kinds.iter().enumerate() {
            if *kind == 5 && ready.get(k).copied().unwrap_or(false) && *i < d.conns.len() && !d.on_conn(*i) {
                done_conns.push(*i);
            }
        }
        done_conns.sort_unstable();
        for i in done_conns.into_iter().rev() {
            d.conns.remove(i);
        }
        for (k, (kind, i)) in kinds.iter().enumerate() {
            if !ready.get(k).copied().unwrap_or(false) {
                continue;
            }
            match kind {
                0 => while wake_rx.recv(&mut wake_buf).is_ok() {},
                1 => {
                    let mut got = false;
                    if let Some(e) = events.as_mut() {
                        for _ in 0..256 {
                            match e.try_recv() {
                                Ok(Some(_)) => got = true,
                                Ok(None) => break,
                                Err(_) => {
                                    got = true;
                                    break;
                                }
                            }
                        }
                    }
                    if got {
                        next_scan = next_scan.min(Instant::now() + Duration::from_millis(300));
                    }
                }
                2 if *i < d.lans.len() => d.on_ssdp(*i),
                3 if *i < d.lans.len() => d.on_pmp(*i),
                4 if *i < d.lans.len() => d.on_accept(*i),
                _ => {}
            }
        }
    }
    info!("stopping: {} mapping(s) dropped, table ip {} removed", d.svc.table.len(), nft::TABLE);
    d.teardown();
    let mut s = d.status();
    s.state = "stopped".into();
    let _ = status::write(&status_path, &s);
    ExitCode::SUCCESS
}
