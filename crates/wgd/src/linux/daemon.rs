//! The daemon: TUN + one UDP socket + the device core, in a single-threaded poll loop.

use super::client::{self as cl, Slot};
use super::sys;
use crate::config::{self, Config};
use crate::core::{Device, Io, PeerSpec};
use crate::{error, info, rtmsg, status, warn};
use nl80211::consts::{NETLINK_ROUTE, NLM_F_CREATE, NLM_F_REPLACE, RTM_NEWLINK};
use std::collections::BTreeSet;
use std::fs::File;
use std::io::{ErrorKind, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket};
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(250);
const STATUS_EVERY: Duration = Duration::from_secs(5);
const RESOLVE_EVERY: Duration = Duration::from_secs(30);
/// Packets handled per fd per wake-up, so neither direction can starve the other.
const BATCH: usize = 256;

struct LinuxIo<'a> {
    udp: &'a UdpSocket,
    tun: &'a File,
    last_err: Option<Instant>,
}

impl LinuxIo<'_> {
    fn complain(&mut self, what: &str, e: std::io::Error) {
        if e.kind() == ErrorKind::WouldBlock {
            return; // a full socket buffer drops the packet, as a congested link would
        }
        let now = Instant::now();
        if self.last_err.is_none_or(|t| now.duration_since(t) >= Duration::from_secs(10)) {
            self.last_err = Some(now);
            warn!("{what}: {e}");
        }
    }
}

impl Io for LinuxIo<'_> {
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

/// Resolve "host:port" to an IPv4 address (the socket is IPv4).
fn resolve(endpoint: &str) -> Option<SocketAddr> {
    endpoint.to_socket_addrs().ok()?.find(SocketAddr::is_ipv4)
}

/// (peer name, endpoint) pairs whose host name has not resolved yet.
type Unresolved = Vec<(String, String)>;

/// Peer specs with preshared keys loaded and endpoints resolved; returns the names whose
/// endpoints did not resolve yet (retried every 30 s).
fn load_specs(cfg: &Config) -> Result<(Vec<PeerSpec>, Unresolved), String> {
    let mut specs = Vec::new();
    let mut unresolved = Vec::new();
    for p in &cfg.peers {
        let preshared_key = match &p.preshared_key_file {
            Some(f) => Some(config::read_secret_key(f).map_err(|e| format!("peer {}: {e}", p.name))?),
            None => None,
        };
        let endpoint = p.endpoint.as_deref().and_then(|e| {
            let r = resolve(e);
            if r.is_none() {
                unresolved.push((p.name.clone(), e.to_string()));
            }
            r
        });
        specs.push(PeerSpec {
            name: p.name.clone(),
            public_key: p.public_key,
            preshared_key,
            allowed_ips: p.allowed_ips.clone(),
            persistent_keepalive: p.persistent_keepalive,
            endpoint,
        });
    }
    Ok((specs, unresolved))
}

/// IPv4 networks that need a route through the interface: allowed IPs outside its own subnet.
/// A default route (/0) is never installed: it would take the router's own internet traffic.
fn wanted_routes(cfg: &Config) -> BTreeSet<(Ipv4Addr, u8)> {
    let subnet = cfg.subnet();
    let mut out = BTreeSet::new();
    for p in &cfg.peers {
        for n in &p.allowed_ips {
            let IpAddr::V4(a) = n.addr else { continue };
            if n.prefix == 0 {
                warn!("peer {}: not routing {n} through {}: it would replace the router's own default route", p.name, cfg.interface);
                continue;
            }
            if subnet.contains(n.addr) && n.prefix >= subnet.prefix {
                continue; // already on-link through the interface address
            }
            out.insert((a, n.prefix));
        }
    }
    out
}

struct NetCfg {
    ifindex: u32,
    sock: nl80211::socket::Socket,
    routes: BTreeSet<(Ipv4Addr, u8)>,
}

impl NetCfg {
    fn setup(ifname: &str, cfg: &Config) -> Result<NetCfg, String> {
        let ifindex = nl80211::rtnl::ifindex(ifname).map_err(|e| format!("{ifname}: {e}"))?;
        let mut sock = nl80211::socket::Socket::open(NETLINK_ROUTE).map_err(|e| format!("rtnetlink: {e}"))?;
        sock.request(RTM_NEWLINK, 0, &rtmsg::mtu_payload(ifindex, u32::from(cfg.mtu)))
            .map_err(|e| format!("{ifname}: set mtu {}: {e}", cfg.mtu))?;
        let mut rt = nl80211::rtnl::Route::open().map_err(|e| format!("rtnetlink: {e}"))?;
        rt.add_addr(ifindex, cfg.address, cfg.prefix)
            .map_err(|e| format!("{ifname}: add {}/{}: {e}", cfg.address, cfg.prefix))?;
        rt.set_link(ifindex, true).map_err(|e| format!("{ifname}: link up: {e}"))?;
        let mut n = NetCfg { ifindex, sock, routes: BTreeSet::new() };
        n.sync_routes(wanted_routes(cfg));
        Ok(n)
    }

    fn sync_routes(&mut self, want: BTreeSet<(Ipv4Addr, u8)>) {
        for (a, p) in self.routes.difference(&want) {
            if let Err(e) = self.sock.request(rtmsg::RTM_DELROUTE, 0, &rtmsg::route_payload(self.ifindex, *a, *p)) {
                warn!("route {a}/{p}: remove: {e}");
            }
        }
        for (a, p) in want.difference(&self.routes) {
            match self.sock.request(
                rtmsg::RTM_NEWROUTE,
                NLM_F_CREATE | NLM_F_REPLACE,
                &rtmsg::route_payload(self.ifindex, *a, *p),
            ) {
                Ok(_) => info!("route {a}/{p} via wg interface"),
                Err(e) => warn!("route {a}/{p}: {e}"),
            }
        }
        self.routes = want;
    }
}

/// The client's key files as they are now (a new key on SIGHUP restarts the client).
fn keys_of(c: &crate::client::ClientConfig) -> (Option<crate::keys::Key>, Option<crate::keys::Key>) {
    (config::read_secret_key(&c.private_key_file).ok(), c.preshared_key_file.as_ref().and_then(|f| config::read_secret_key(f).ok()))
}

fn write_status(dev: &Device, ifname: &str, cfg: &Config, client: Option<&Slot>) {
    let s = status::Status {
        version: 1,
        updated: status::unix_now(),
        interface: ifname.to_string(),
        address: format!("{}/{}", cfg.address, cfg.prefix),
        listen_port: cfg.listen_port,
        public_key: dev.public_key().to_base64(),
        peers: dev.peer_status().into_iter().map(Into::into).collect(),
        client: client.map(Slot::status),
    };
    if let Err(e) = status::write(&status::path(), &s) {
        warn!("status file {}: {e}", status::path().display());
    }
}

pub fn run(cfg: Config, path: &Path) -> ExitCode {
    let started = Instant::now();
    let key = match config::read_secret_key(&cfg.private_key_path()) {
        Ok(k) => k,
        Err(e) => {
            error!("private key: {e}");
            return ExitCode::from(2);
        }
    };
    let (specs, mut unresolved) = match load_specs(&cfg) {
        Ok(s) => s,
        Err(e) => {
            error!("{e}");
            return ExitCode::from(2);
        }
    };
    let (tun, ifname) = match sys::tun_open(&cfg.interface) {
        Ok(t) => t,
        Err(e) => {
            error!("TUN {}: {e} (needs CAP_NET_ADMIN and /dev/net/tun)", cfg.interface);
            return ExitCode::FAILURE;
        }
    };
    let mut net = match NetCfg::setup(&ifname, &cfg) {
        Ok(n) => n,
        Err(e) => {
            error!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let udp = match UdpSocket::bind((Ipv4Addr::UNSPECIFIED, cfg.listen_port)).and_then(|s| {
        s.set_nonblocking(true)?;
        Ok(s)
    }) {
        Ok(s) => s,
        Err(e) => {
            error!("UDP port {}: {e}", cfg.listen_port);
            return ExitCode::FAILURE;
        }
    };
    let term = Arc::new(AtomicBool::new(false));
    let hup = Arc::new(AtomicBool::new(false));
    for (sig, flag) in [
        (signal_hook::consts::SIGTERM, &term),
        (signal_hook::consts::SIGINT, &term),
        (signal_hook::consts::SIGHUP, &hup),
    ] {
        if let Err(e) = signal_hook::flag::register(sig, Arc::clone(flag)) {
            error!("signal handler: {e}");
            return ExitCode::FAILURE;
        }
    }

    let mut dev = Device::new(key, specs);
    let mut cfg = cfg;
    let mut io = LinuxIo { udp: &udp, tun: &tun, last_err: None };
    info!(
        "wgd ready in {:.1} ms: {} on {ifname}; public key {}",
        started.elapsed().as_secs_f64() * 1000.0,
        cfg.summary(),
        dev.public_key().to_base64()
    );
    for (name, ep) in &unresolved {
        warn!("peer {name}: endpoint {ep} does not resolve yet; retrying every 30 s");
    }
    dev.start(&mut io);
    // the VPN client (second interface); without [client], only leftovers of an earlier one go
    let mut client: Option<Slot> = match &cfg.client {
        Some(c) => Some(Slot::start(c)),
        None => {
            match cl::cleanup_all() {
                Ok(0) | Err(_) => {}
                Ok(n) => info!("no [client]: removed {n} leftover client route(s)"),
            }
            None
        }
    };
    let mut client_keys = cfg.client.as_ref().map(keys_of).unwrap_or_default();
    write_status(&dev, &ifname, &cfg, client.as_ref());

    let mut buf = vec![0u8; 65_536];
    let mut next_tick = Instant::now() + TICK;
    let mut next_status = Instant::now() + STATUS_EVERY;
    let mut next_resolve = Instant::now() + RESOLVE_EVERY;
    let code = loop {
        if term.load(Ordering::Relaxed) {
            info!("stopping");
            break 0u8;
        }
        if hup.swap(false, Ordering::Relaxed) {
            match Config::load(path).and_then(|new| load_specs(&new).map(|s| (new, s))) {
                Ok((new, (specs, unres))) => {
                    if (new.interface.as_str(), new.address, new.prefix, new.listen_port, new.mtu)
                        != (cfg.interface.as_str(), cfg.address, cfg.prefix, cfg.listen_port, cfg.mtu)
                    {
                        warn!("SIGHUP: interface, address, port or mtu changed; restart wgd to apply them");
                    }
                    dev.set_peers(specs);
                    net.sync_routes(wanted_routes(&new));
                    unresolved = unres;
                    // the client: restarted when its config or one of its key files changed
                    let changed = match (&client, &new.client) {
                        (None, None) => false,
                        (Some(old), Some(nc)) => old.config() != nc || client_keys != keys_of(nc),
                        _ => true,
                    };
                    if changed {
                        let keep = new.client.as_ref().is_some_and(|c| c.enabled && c.kill_switch_on());
                        if let Some(old) = client.take() {
                            old.stop(keep);
                        }
                        client = new.client.as_ref().map(Slot::start);
                        if client.is_none() {
                            let _ = cl::cleanup_all();
                        }
                        client_keys = new.client.as_ref().map(keys_of).unwrap_or_default();
                        info!("SIGHUP: client {}", new.client.as_ref().map_or("removed".to_string(), |c| c.summary()));
                    }
                    cfg = Config { interface: cfg.interface.clone(), address: cfg.address, prefix: cfg.prefix,
                                   listen_port: cfg.listen_port, mtu: cfg.mtu, ..new };
                    info!("SIGHUP: reloaded: {}", cfg.summary());
                    dev.start(&mut io);
                    write_status(&dev, &ifname, &cfg, client.as_ref());
                }
                Err(e) => warn!("SIGHUP: {e}; keeping the running configuration"),
            }
        }
        let wait = next_tick.saturating_duration_since(Instant::now());
        let [ctun, cudp] = client.as_ref().map_or([-1, -1], Slot::fds);
        let [tun_ready, udp_ready, ctun_ready, cudp_ready] = match sys::poll_readable([tun.as_raw_fd(), udp.as_raw_fd(), ctun, cudp], wait) {
            Ok(r) => r,
            Err(e) => {
                error!("poll: {e}");
                break 1;
            }
        };
        if tun_ready {
            for _ in 0..BATCH {
                match (&tun).read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => dev.tun_packet(&buf[..n], &mut io),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) => {
                        io.complain("read from the TUN interface", e);
                        break;
                    }
                }
            }
        }
        if udp_ready {
            for _ in 0..BATCH {
                match udp.recv_from(&mut buf) {
                    Ok((n, from)) => dev.udp_packet(from, &buf[..n], &mut io),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) => {
                        io.complain("UDP receive", e);
                        break;
                    }
                }
            }
        }
        if let Some(c) = client.as_mut() {
            if ctun_ready {
                c.on_tun(&mut buf);
            }
            if cudp_ready {
                c.on_udp(&mut buf);
            }
        }
        let now = Instant::now();
        if now >= next_tick {
            dev.tick(&mut io);
            if let Some(c) = client.as_mut() {
                c.tick(now);
            }
            next_tick = now + TICK;
        }
        let client_changed = client.as_mut().is_some_and(Slot::take_dirty);
        if now >= next_status || client_changed {
            write_status(&dev, &ifname, &cfg, client.as_ref());
            next_status = now + STATUS_EVERY;
        }
        if now >= next_resolve && !unresolved.is_empty() {
            unresolved.retain(|(name, ep)| match resolve(ep) {
                Some(addr) => {
                    info!("peer {name}: endpoint {ep} is {addr}");
                    dev.set_endpoint(name, addr);
                    false
                }
                None => true,
            });
            dev.start(&mut io);
            next_resolve = now + RESOLVE_EVERY;
        }
    };
    if let Some(c) = client.take() {
        let keep = c.config().enabled && c.config().kill_switch_on();
        c.stop(keep);
    }
    let _ = std::fs::remove_file(status::path());
    let c = dev.counters;
    info!(
        "counters: no_route {} spoofed {} rejected {} cookies {}",
        c.no_route, c.spoofed, c.rejected, c.cookies
    );
    ExitCode::from(code)
}
