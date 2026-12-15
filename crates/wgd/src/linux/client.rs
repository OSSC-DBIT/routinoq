//! The VPN client at run time: its own TUN interface (wgc0), its own UDP socket and `Device`
//! with one peer (the remote server), driven from the daemon's poll loop. Routes come from
//! `client::plan` and are converged against what the kernel has (rtm_protocol 83), so a restart,
//! a crash or a mode change never leaves stale routes and the kill switch has no gap.

use super::sys;
use crate::client::{self, Action, ClientConfig, PlanInput, RouteSpec, Supervisor, TunnelState, WanRoute};
use crate::config;
use crate::core::{Device, Io, PeerSpec};
use crate::rtmsg;
use crate::status::ClientStatus;
use crate::{debug, info, warn};
use nl80211::consts::{NETLINK_ROUTE, NLM_F_CREATE, NLM_F_DUMP, NLM_F_REPLACE, RTM_NEWLINK};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::os::fd::{AsRawFd, RawFd};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// The remote server's name in the client's Device (and in logs).
const PEER: &str = "server";
const SUPERVISE_EVERY: Duration = Duration::from_secs(1);
const RETRY_SETUP: Duration = Duration::from_secs(30);
const BATCH: usize = 256;

struct ClientIo<'a> {
    udp: &'a UdpSocket,
    tun: &'a File,
    last_err: &'a mut Option<Instant>,
}

impl ClientIo<'_> {
    fn complain(&mut self, what: &str, e: std::io::Error) {
        if e.kind() == ErrorKind::WouldBlock {
            return;
        }
        let now = Instant::now();
        if self.last_err.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(10)) {
            *self.last_err = Some(now);
            warn!("client: {what}: {e}");
        }
    }
}

impl Io for ClientIo<'_> {
    fn send_udp(&mut self, to: SocketAddr, data: &[u8]) {
        if let Err(e) = self.udp.send_to(data, to) {
            self.complain(&format!("send to {to}"), e);
        }
    }
    fn write_tun(&mut self, packet: &[u8]) {
        let mut tun = self.tun;
        if let Err(e) = tun.write(packet) {
            self.complain("write to the TUN interface", e);
        }
    }
}

/// Resolve "host" to an IPv4 address (the client socket is IPv4), in a thread: getaddrinfo can
/// block for seconds while the uplink is down, and the poll loop also carries wg0.
fn spawn_resolve(host: String, port: u16) -> Option<JoinHandle<Option<SocketAddr>>> {
    std::thread::Builder::new()
        .name("wgd-resolve".into())
        .spawn(move || (host.as_str(), port).to_socket_addrs().ok()?.find(SocketAddr::is_ipv4))
        .map_err(|e| warn!("client: cannot start the resolver thread: {e}"))
        .ok()
}

// ------------------------------------------------------------------ routes (rtnetlink)

struct Routes {
    sock: nl80211::socket::Socket,
    installed: BTreeSet<RouteSpec>,
    last_err: Option<Instant>,
}

fn ignorable_delete(e: &std::io::Error) -> bool {
    // ESRCH / ENOENT: already gone (with its device, or never there)
    matches!(e.raw_os_error(), Some(3) | Some(2))
}

impl Routes {
    fn open() -> Result<Routes, String> {
        let sock = nl80211::socket::Socket::open(NETLINK_ROUTE).map_err(|e| format!("rtnetlink: {e}"))?;
        Ok(Routes { sock, installed: BTreeSet::new(), last_err: None })
    }

    /// Every main-table route of ours (protocol 83) the kernel has now, both families.
    fn dump_ours(&mut self) -> Vec<RouteSpec> {
        let mut out = Vec::new();
        for fam in [rtmsg::AF_INET4, rtmsg::AF_INET6] {
            match self.sock.request(rtmsg::RTM_GETROUTE, NLM_F_DUMP, &rtmsg::route_dump(fam)) {
                Ok(msgs) => {
                    for m in msgs {
                        if let Some(r) = rtmsg::parse_route(&m) {
                            if r.proto == client::RT_PROTO && r.table == u32::from(rtmsg::RT_TABLE_MAIN) {
                                if let Some(s) = r.spec() {
                                    out.push(s);
                                }
                            }
                        }
                    }
                }
                Err(e) => warn!("client: route dump: {e}"),
            }
        }
        out
    }

    /// The WAN's default route: the lowest-metric IPv4 default with TOS 0 that is not ours.
    fn wan(&mut self) -> Option<WanRoute> {
        let msgs = self.sock.request(rtmsg::RTM_GETROUTE, NLM_F_DUMP, &rtmsg::route_dump(rtmsg::AF_INET4)).ok()?;
        msgs.iter()
            .filter_map(|m| rtmsg::parse_route(m))
            .filter(|r| {
                r.prefix == 0 && r.tos == 0 && r.kind == rtmsg::RTN_UNICAST && r.proto != client::RT_PROTO && r.table == u32::from(rtmsg::RT_TABLE_MAIN)
            })
            .filter(|r| r.oif.is_some())
            .min_by_key(|r| r.metric)
            .map(|r| WanRoute { gateway: r.gateway, oif: r.oif.unwrap_or(0) })
    }

    fn add(&mut self, r: &RouteSpec) -> std::io::Result<()> {
        self.sock.request(rtmsg::RTM_NEWROUTE, NLM_F_CREATE | NLM_F_REPLACE, &rtmsg::client_route_payload(r, client::RT_PROTO)).map(drop)
    }

    fn del(&mut self, r: &RouteSpec) -> std::io::Result<()> {
        match self.sock.request(rtmsg::RTM_DELROUTE, 0, &rtmsg::client_route_payload(r, client::RT_PROTO)) {
            Err(e) if !ignorable_delete(&e) => Err(e),
            _ => Ok(()),
        }
    }

    fn complain(&mut self, msg: String) {
        let now = Instant::now();
        if self.last_err.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(30)) {
            self.last_err = Some(now);
            warn!("client: {msg}");
        }
    }

    /// Make the kernel's routes of ours equal `want`: add (replace) first, then delete, so the
    /// route a packet takes never disappears in between. Failures are retried on the next call.
    fn sync(&mut self, want: &BTreeSet<RouteSpec>) {
        for r in want.difference(&self.installed.clone()) {
            match self.add(r) {
                Ok(()) => {
                    info!("client: route {r}");
                    self.installed.insert(*r);
                }
                Err(e) => self.complain(format!("route {r}: {e}")),
            }
        }
        let extra: Vec<RouteSpec> = self.installed.difference(want).copied().collect();
        for r in extra {
            match self.del(&r) {
                Ok(()) => {
                    debug!("client: route {r} removed");
                    self.installed.remove(&r);
                }
                Err(e) => self.complain(format!("removing route {r}: {e}")),
            }
        }
    }
}

/// `wgd client-cleanup`: remove every route the client ever installed (kill switch included).
pub fn cleanup_all() -> Result<usize, String> {
    let mut rt = Routes::open()?;
    let ours = rt.dump_ours();
    let mut n = 0;
    for r in &ours {
        rt.del(r).map_err(|e| format!("removing route {r}: {e}"))?;
        n += 1;
    }
    Ok(n)
}

// ------------------------------------------------------------------ the running client

pub struct Running {
    cfg: ClientConfig,
    tun: File,
    ifname: String,
    ifindex: u32,
    udp: UdpSocket,
    dev: Device,
    sup: Supervisor,
    routes: Routes,
    resolver: Option<JoinHandle<Option<SocketAddr>>>,
    wan: Option<WanRoute>,
    state: TunnelState,
    since: u64,
    public_key: String,
    notes: Vec<String>,
    next_supervise: Instant,
    last_err: Option<Instant>,
    /// The state, the endpoint or the routes changed: the daemon rewrites the status file now.
    dirty: bool,
}

/// The client as the daemon holds it.
pub enum Slot {
    Running(Box<Running>),
    /// enabled = false (leftover routes were removed).
    Disabled(ClientConfig),
    /// Setting up failed; retried every 30 s.
    Failed { cfg: ClientConfig, error: String, retry_at: Instant },
}

fn read_wand(cfg: &ClientConfig) -> Option<(String, Option<String>)> {
    std::fs::read_to_string(&cfg.wan_state).ok().and_then(|t| client::wand_active(&t))
}

impl Running {
    fn start(cfg: &ClientConfig) -> Result<Running, String> {
        let key = config::read_secret_key(&cfg.private_key_file).map_err(|e| format!("private key: {e}"))?;
        let psk = match &cfg.preshared_key_file {
            Some(f) => Some(config::read_secret_key(f).map_err(|e| format!("preshared key: {e}"))?),
            None => None,
        };
        let (tun, ifname) = sys::tun_open(&cfg.interface).map_err(|e| format!("TUN {}: {e}", cfg.interface))?;
        let ifindex = nl80211::rtnl::ifindex(&ifname).map_err(|e| format!("{ifname}: {e}"))?;
        let mut sock = nl80211::socket::Socket::open(NETLINK_ROUTE).map_err(|e| format!("rtnetlink: {e}"))?;
        sock.request(RTM_NEWLINK, 0, &rtmsg::mtu_payload(ifindex, u32::from(cfg.mtu)))
            .map_err(|e| format!("{ifname}: set mtu {}: {e}", cfg.mtu))?;
        let mut rt = nl80211::rtnl::Route::open().map_err(|e| format!("rtnetlink: {e}"))?;
        for a in &cfg.addresses {
            match a.ip {
                IpAddr::V4(ip) => rt.add_addr(ifindex, ip, a.prefix).map_err(|e| format!("{ifname}: add {a}: {e}"))?,
                IpAddr::V6(ip) => {
                    let mut r6 = nl80211::rtnl6::Route6Sock::open().map_err(|e| format!("rtnetlink: {e}"))?;
                    r6.add_addr(ifindex, ip, a.prefix, nl80211::rtnl6::IFA_F_NODAD, nl80211::rtnl6::INFINITE, nl80211::rtnl6::INFINITE, None)
                        .map_err(|e| format!("{ifname}: add {a}: {e}"))?;
                }
            }
        }
        rt.set_link(ifindex, true).map_err(|e| format!("{ifname}: link up: {e}"))?;
        let udp = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, cfg.listen_port))
            .and_then(|s| {
                s.set_nonblocking(true)?;
                Ok(s)
            })
            .map_err(|e| format!("UDP port {}: {e}", cfg.listen_port))?;
        let now = Instant::now();
        let sup = Supervisor::new(&cfg.endpoint, now);
        let dev = Device::new(
            key,
            vec![PeerSpec {
                name: PEER.into(),
                public_key: cfg.peer_public_key,
                preshared_key: psk,
                allowed_ips: cfg.allowed_ips.clone(),
                persistent_keepalive: cfg.persistent_keepalive,
                endpoint: sup.endpoint,
            }],
        );
        let mut routes = Routes::open()?;
        routes.installed = routes.dump_ours().into_iter().collect();
        let public_key = dev.public_key().to_base64();
        let mut c = Running {
            cfg: cfg.clone(),
            tun,
            ifname,
            ifindex,
            udp,
            dev,
            sup,
            routes,
            resolver: None,
            wan: None,
            state: TunnelState::Connecting,
            since: crate::status::unix_now(),
            public_key,
            notes: Vec::new(),
            next_supervise: now,
            last_err: None,
            dirty: true,
        };
        c.supervise(now);
        Ok(c)
    }

    fn io(&mut self) -> (ClientIo<'_>, &mut Device) {
        (ClientIo { udp: &self.udp, tun: &self.tun, last_err: &mut self.last_err }, &mut self.dev)
    }

    fn fds(&self) -> [RawFd; 2] {
        [self.tun.as_raw_fd(), self.udp.as_raw_fd()]
    }

    fn on_tun(&mut self, buf: &mut [u8]) {
        for _ in 0..BATCH {
            let n = match (&self.tun).read(buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => {
                    self.io().0.complain("read from the TUN interface", e);
                    break;
                }
            };
            let (mut io, dev) = self.io();
            dev.tun_packet(&buf[..n], &mut io);
        }
    }

    fn on_udp(&mut self, buf: &mut [u8]) {
        for _ in 0..BATCH {
            let (n, from) = match self.udp.recv_from(buf) {
                Ok(x) => x,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => {
                    self.io().0.complain("UDP receive", e);
                    break;
                }
            };
            let (mut io, dev) = self.io();
            dev.udp_packet(from, &buf[..n], &mut io);
        }
    }

    fn act(&mut self, actions: Vec<Action>) {
        for a in actions {
            match a {
                Action::Resolve => {
                    if self.resolver.is_none() {
                        debug!("client: resolving {} ({:?})", self.sup.host, self.sup.resolving());
                        self.resolver = spawn_resolve(self.sup.host.clone(), self.sup.port);
                    }
                }
                Action::SetEndpoint(addr) => {
                    info!("client: endpoint {} is {addr}", self.cfg.endpoint);
                    self.dev.set_endpoint(PEER, addr);
                    self.dirty = true;
                }
                Action::Kick { force } => {
                    let (mut io, dev) = self.io();
                    if dev.kick(PEER, force, &mut io) && force {
                        debug!("client: new handshake (forced)");
                    }
                }
            }
        }
    }

    /// Once a second: the WAN, the endpoint, the handshake, the tunnel state and the routes.
    fn supervise(&mut self, now: Instant) {
        if let Some(h) = self.resolver.take_if(|h| h.is_finished()) {
            let r = h.join().unwrap_or(None);
            if r.is_none() {
                warn!("client: endpoint {} does not resolve (retrying)", self.cfg.endpoint);
            }
            let acts = self.sup.resolved(now, r);
            self.act(acts);
        }
        self.wan = self.routes.wan();
        let wand = read_wand(&self.cfg);
        let sig = client::wan_signature(self.wan, wand.as_ref().map(|(n, a)| (n.as_str(), a.as_deref())));
        let (age, pending) = self.dev.handshake_info(PEER).unwrap_or((None, None));
        let acts = self.sup.tick(now, age, pending, sig.as_deref());
        if acts.contains(&Action::Resolve) && self.sup.resolving() == Some(client::Why::WanChanged) {
            info!("client: the WAN changed; looking up {} again", self.sup.host);
        }
        self.act(acts);
        let (age, pending) = self.dev.handshake_info(PEER).unwrap_or((None, None));
        let state = client::tunnel_state(self.sup.endpoint.is_some(), age, pending, self.sup.ever_up);
        if state != self.state {
            match state {
                TunnelState::Up => info!("client: tunnel up ({} at {})", self.cfg.endpoint, self.sup.endpoint.map(|e| e.to_string()).unwrap_or_default()),
                TunnelState::Down if self.cfg.kill_switch_on() => warn!("client: tunnel down; the kill switch holds the LAN's internet traffic back"),
                TunnelState::Down => warn!("client: tunnel down{}", if self.cfg.mode == client::Mode::Full { "; the LAN uses the WAN until it is back" } else { "" }),
                other => info!("client: {}", other.name()),
            }
            self.state = state;
            self.since = crate::status::unix_now();
            self.dirty = true;
        }
        let plan = client::plan(
            &self.cfg,
            &PlanInput { ifindex: self.ifindex, endpoint: self.sup.endpoint, wan: self.wan, tunnel_up: state == TunnelState::Up },
        );
        if plan.notes != self.notes {
            for n in &plan.notes {
                warn!("client: {n}");
            }
            self.notes = plan.notes.clone();
        }
        let before = self.routes.installed.clone();
        self.routes.sync(&plan.routes);
        if self.routes.installed != before {
            self.dirty = true;
        }
    }

    fn tick(&mut self, now: Instant) {
        let (mut io, dev) = self.io();
        dev.tick(&mut io);
        if now >= self.next_supervise {
            self.supervise(now);
            self.next_supervise = now + SUPERVISE_EVERY;
        }
    }

    fn status(&self) -> ClientStatus {
        let st = self.dev.peer_status().into_iter().next();
        let ks = self.cfg.kill_switch_on();
        ClientStatus {
            enabled: true,
            interface: self.ifname.clone(),
            addresses: self.cfg.addresses.iter().map(|a| a.to_string()).collect(),
            state: self.state.name().into(),
            endpoint: self.cfg.endpoint.clone(),
            endpoint_address: self.dev.endpoint_of(PEER).map(|e| e.to_string()),
            public_key: Some(self.public_key.clone()),
            peer_public_key: self.cfg.peer_public_key.to_base64(),
            last_handshake_s: st.as_ref().and_then(|p| p.last_handshake_s),
            rx_bytes: st.as_ref().map_or(0, |p| p.rx_bytes),
            tx_bytes: st.as_ref().map_or(0, |p| p.tx_bytes),
            mode: self.cfg.mode.name().into(),
            kill_switch: ks,
            kill_switch_active: ks && self.state != TunnelState::Up,
            allowed_ips: self.cfg.allowed_ips.iter().map(|n| n.to_string()).collect(),
            routes: self.routes.installed.iter().map(|r| r.to_string()).collect(),
            dns: self.cfg.dns.iter().map(|d| d.to_string()).collect(),
            mtu: self.cfg.mtu,
            since: Some(self.since),
            error: None,
        }
    }

    /// Remove our routes (with the kill switch on, its unreachable routes stay: they hold the
    /// LAN's marked traffic back while wgd is not running); the TUN interface goes with `self`.
    fn stop(mut self, keep_kill: bool) {
        let keep: BTreeSet<RouteSpec> = self
            .routes
            .installed
            .iter()
            .filter(|r| keep_kill && client::keep_on_stop(&self.cfg, r))
            .copied()
            .collect();
        self.routes.sync(&keep);
        if !keep.is_empty() {
            info!("client: stopped; the kill switch stays in force ({} route(s))", keep.len());
        }
    }
}

fn base_status(cfg: &ClientConfig, state: TunnelState, error: Option<String>) -> ClientStatus {
    ClientStatus {
        enabled: cfg.enabled,
        interface: cfg.interface.clone(),
        addresses: cfg.addresses.iter().map(|a| a.to_string()).collect(),
        state: state.name().into(),
        endpoint: cfg.endpoint.clone(),
        peer_public_key: cfg.peer_public_key.to_base64(),
        public_key: config::read_secret_key(&cfg.private_key_file).ok().map(|k| k.public().to_base64()),
        mode: cfg.mode.name().into(),
        kill_switch: cfg.kill_switch_on(),
        // a kill switch that could not start still holds (its routes stay from before, or none)
        kill_switch_active: false,
        allowed_ips: cfg.allowed_ips.iter().map(|n| n.to_string()).collect(),
        dns: cfg.dns.iter().map(|d| d.to_string()).collect(),
        mtu: cfg.mtu,
        error,
        ..Default::default()
    }
}

impl Slot {
    /// Start the client of a config (or note why not). A disabled client removes leftovers.
    pub fn start(cfg: &ClientConfig) -> Slot {
        if !cfg.enabled {
            match cleanup_all() {
                Ok(0) => {}
                Ok(n) => info!("client: disabled; removed {n} leftover route(s)"),
                Err(e) => warn!("client: disabled; {e}"),
            }
            return Slot::Disabled(cfg.clone());
        }
        match Running::start(cfg) {
            Ok(r) => {
                info!("client: {} up on {}; public key {}", cfg.summary(), r.ifname, r.public_key);
                Slot::Running(Box::new(r))
            }
            Err(e) => {
                warn!("client: {e} (retrying every {} s)", RETRY_SETUP.as_secs());
                Slot::Failed { cfg: cfg.clone(), error: e, retry_at: Instant::now() + RETRY_SETUP }
            }
        }
    }

    pub fn config(&self) -> &ClientConfig {
        match self {
            Slot::Running(r) => &r.cfg,
            Slot::Disabled(c) | Slot::Failed { cfg: c, .. } => c,
        }
    }

    /// The TUN and UDP fds to poll (-1: none; poll ignores negative fds).
    pub fn fds(&self) -> [RawFd; 2] {
        match self {
            Slot::Running(r) => r.fds(),
            _ => [-1, -1],
        }
    }

    pub fn on_tun(&mut self, buf: &mut [u8]) {
        if let Slot::Running(r) = self {
            r.on_tun(buf);
        }
    }

    pub fn on_udp(&mut self, buf: &mut [u8]) {
        if let Slot::Running(r) = self {
            r.on_udp(buf);
        }
    }

    pub fn tick(&mut self, now: Instant) {
        match self {
            Slot::Running(r) => r.tick(now),
            Slot::Failed { cfg, retry_at, .. } if now >= *retry_at => {
                let cfg = cfg.clone();
                *self = Slot::start(&cfg);
            }
            _ => {}
        }
    }

    /// Whether the status file should be rewritten now (and clear the flag).
    pub fn take_dirty(&mut self) -> bool {
        match self {
            Slot::Running(r) => std::mem::take(&mut r.dirty),
            _ => false,
        }
    }

    pub fn status(&self) -> ClientStatus {
        match self {
            Slot::Running(r) => r.status(),
            Slot::Disabled(c) => base_status(c, TunnelState::Disabled, None),
            Slot::Failed { cfg, error, .. } => base_status(cfg, TunnelState::Error, Some(error.clone())),
        }
    }

    /// Stop; `keep_kill`: leave the kill switch's routes in place.
    pub fn stop(self, keep_kill: bool) {
        if let Slot::Running(r) = self {
            r.stop(keep_kill);
        }
    }
}
