//! The VPN client: wgd connects OUT to a remote WireGuard server on a second interface (`wgc0`),
//! next to the road-warrior server on wg0. Everything here is pure (config, route plan, endpoint
//! supervision, tunnel state), so it is tested on any OS; `linux/client.rs` drives it.
//!
//! # Routing without policy routing
//!
//! The board's kernel (7.2.11-arduino1+) is built without `CONFIG_IP_ADVANCED_ROUTER`: there are
//! no `ip rule`s and no extra tables (`ip rule` answers EOPNOTSUPP). The one key besides the
//! destination that the plain FIB matches is the TOS: a route `default tos 0x1c dev wgc0` is
//! used only by packets whose DS field has the TOS bits 0x1c (DSCP 7, which no standard DSCP
//! produces). So:
//!
//! - **split** (default): routes in the main table for the remote subnets (allowed IPs other than
//!   /0) through wgc0. The router and every LAN reach them; nothing else changes.
//! - **full**: rfw marks the LAN's forwarded IPv4 traffic DSCP 7 before routing (zone option
//!   `full_tunnel` on the vpnc zone; connections from the LAN only, so port-forward answers keep
//!   the WAN) and clears the mark again after routing; wgd adds `0.0.0.0/0 tos 0x1c dev wgc0`.
//!   The router's own traffic carries TOS 0 and keeps the WAN default; every more specific route
//!   (the LANs, wg0's subnet, the WAN's own subnet, static routes) still wins for marked packets,
//!   like `suppress_prefixlength 0`. The endpoint gets a host route through the WAN gateway, so
//!   it never goes into its own tunnel.
//! - **kill switch** (full mode): `unreachable 0.0.0.0/0 tos 0x1c metric 4294967295` as well. It
//!   is not tied to wgc0, so marked LAN traffic is dropped while the tunnel is down, while wgd is
//!   restarting or stopped, instead of falling back to the WAN default. Without the kill switch
//!   the tunnel route is only present while the tunnel is up (the LAN falls back to the WAN).
//! - IPv6 has no TOS key: with an IPv6 tunnel address and `::/0` allowed, full mode routes `::/1`
//!   and `8000::/1` through the tunnel (the router's own IPv6 too); without one the firewall keeps
//!   the LAN's IPv6 off the WAN (rweb's apply adds that rule in full mode).
//!
//! wgd's client routes carry rtm_protocol 83 (routerd's are 82), so a new wgd finds and replaces
//! what an earlier run left behind.

use crate::allowed::Net;
use crate::keys::Key;
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub const DEFAULT_INTERFACE: &str = "wgc0";
pub const DEFAULT_KEY_FILE: &str = "/etc/rustino/wgc.key";
pub const DEFAULT_WAN_STATE: &str = "/run/wand/state.json";
/// rtm_protocol of every route wgd's client installs (routerd uses 82).
pub const RT_PROTO: u8 = 83;
/// The TOS byte that full mode routes on: DSCP 7 (DS field 0x1c). rfw sets it on the LAN's
/// forwarded traffic; the kernel compares only the bits 0x1c of the DS field.
pub const FULL_TOS: u8 = 0x1c;
/// The kill switch's unreachable routes sit behind everything else.
pub const KILL_METRIC: u32 = u32::MAX;
/// Handshakes are kept fresh at this age (boringtun rekeys only while data flows), and a session
/// counts as dead after REJECT_AFTER_TIME.
pub const REFRESH_AFTER: Duration = Duration::from_secs(120);
pub const SESSION_LIFE: Duration = Duration::from_secs(180);
/// An initiation unanswered this long means the server is not answering: the tunnel is down.
pub const DOWN_AFTER: Duration = Duration::from_secs(20);
/// No handshake for this long: resolve the endpoint's name again (as wg-quick's reresolve-dns).
pub const STALL_AFTER: Duration = Duration::from_secs(135);
/// Re-resolve a name at most this often while stalled.
pub const RERESOLVE_EVERY: Duration = Duration::from_secs(60);
/// Kick a new handshake at most this often while there is no session.
pub const KICK_EVERY: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Split,
    Full,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Split => "split",
            Mode::Full => "full",
        }
    }
}

/// `address = "10.77.0.2/32"` or `address = ["10.77.0.2/32", "fd00:77::2/128"]`.
#[derive(Deserialize)]
#[serde(untagged)]
pub enum OneOrMany {
    One(String),
    Many(Vec<String>),
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RawClient {
    enabled: Option<bool>,
    interface: Option<String>,
    address: OneOrMany,
    private_key_file: Option<PathBuf>,
    /// The server's public key ([Peer] PublicKey of a wg-quick config).
    peer_public_key: String,
    preshared_key_file: Option<PathBuf>,
    endpoint: String,
    allowed_ips: Vec<String>,
    persistent_keepalive: Option<u16>,
    dns: Option<Vec<String>>,
    mtu: Option<u16>,
    listen_port: Option<u16>,
    mode: Option<Mode>,
    kill_switch: Option<bool>,
    /// wand's state file: a change of the active WAN (failover) re-resolves the endpoint and
    /// starts a new handshake.
    wan_state: Option<PathBuf>,
}

/// An interface address with its prefix length.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IfAddr {
    pub ip: IpAddr,
    pub prefix: u8,
}

impl fmt::Display for IfAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.ip, self.prefix)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClientConfig {
    pub enabled: bool,
    pub interface: String,
    pub addresses: Vec<IfAddr>,
    pub private_key_file: PathBuf,
    pub peer_public_key: Key,
    pub preshared_key_file: Option<PathBuf>,
    pub endpoint: String,
    pub allowed_ips: Vec<Net>,
    pub persistent_keepalive: Option<u16>,
    pub dns: Vec<IpAddr>,
    pub mtu: u16,
    pub listen_port: u16,
    pub mode: Mode,
    pub kill_switch: bool,
    pub wan_state: PathBuf,
}

/// "host:port" split; IPv6 literals in brackets. The port was checked by `valid_endpoint`.
pub fn split_endpoint(s: &str) -> Option<(String, u16)> {
    let (host, port) = s.rsplit_once(':')?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    Some((host.to_string(), port.parse().ok()?))
}

fn parse_ifaddr(s: &str) -> Result<IfAddr, String> {
    let (a, p) = s.trim().split_once('/').ok_or_else(|| format!("address {s:?}: use address/prefix, e.g. 10.77.0.2/32"))?;
    let ip: IpAddr = a.parse().map_err(|_| format!("address {s:?}: not an IP address"))?;
    let prefix: u8 = p.parse().map_err(|_| format!("address {s:?}: bad prefix"))?;
    let ok = match ip {
        IpAddr::V4(v) => (8..=32).contains(&prefix) && !v.is_unspecified() && !v.is_multicast() && !v.is_loopback(),
        IpAddr::V6(v) => (48..=128).contains(&prefix) && !v.is_unspecified() && !v.is_multicast() && !v.is_loopback(),
    };
    if !ok {
        return Err(format!("address {s:?}: use a unicast address with /8-/32 (IPv4) or /48-/128 (IPv6)"));
    }
    Ok(IfAddr { ip, prefix })
}

impl ClientConfig {
    /// Validate `[client]`. `server` is wg0's interface name and subnet (they must not clash).
    pub fn from_raw(r: RawClient, server_if: &str, server_net: Net) -> Result<ClientConfig, String> {
        let ctx = "[client]";
        let interface = r.interface.unwrap_or_else(|| DEFAULT_INTERFACE.into());
        if !crate::config::valid_ifname(&interface) {
            return Err(format!("{ctx} interface {interface:?}: not a valid interface name"));
        }
        if interface == server_if {
            return Err(format!("{ctx} interface {interface:?} is the server's interface; use another (wgc0)"));
        }
        let raw_addrs = match r.address {
            OneOrMany::One(s) => vec![s],
            OneOrMany::Many(v) => v,
        };
        let addresses = raw_addrs.iter().map(|s| parse_ifaddr(s).map_err(|e| format!("{ctx} {e}"))).collect::<Result<Vec<_>, _>>()?;
        let v4 = addresses.iter().filter(|a| a.ip.is_ipv4()).count();
        let v6 = addresses.len() - v4;
        if addresses.is_empty() || v4 > 1 || v6 > 1 {
            return Err(format!("{ctx} address: give one IPv4 and/or one IPv6 address"));
        }
        for a in &addresses {
            if server_net.contains(a.ip) {
                return Err(format!("{ctx} address {a} is inside the VPN server's subnet {server_net}"));
            }
        }
        let peer_public_key = Key::parse(&r.peer_public_key).map_err(|e| format!("{ctx} peer_public_key: {e}"))?;
        if !crate::config::valid_endpoint(&r.endpoint) {
            return Err(format!("{ctx} endpoint {:?}: use host:port", r.endpoint));
        }
        if r.allowed_ips.is_empty() || r.allowed_ips.len() > 64 {
            return Err(format!("{ctx} allowed_ips: list 1 to 64 networks"));
        }
        let allowed_ips = r
            .allowed_ips
            .iter()
            .map(|s| s.parse::<Net>().map_err(|e| format!("{ctx} allowed_ips: {e}")))
            .collect::<Result<Vec<_>, _>>()?;
        let mode = r.mode.unwrap_or_default();
        let has_default = |v6: bool| allowed_ips.iter().any(|n| n.prefix == 0 && n.addr.is_ipv6() == v6);
        match mode {
            Mode::Split => {
                if allowed_ips.iter().all(|n| n.prefix == 0) {
                    return Err(format!(
                        "{ctx} allowed_ips {}: split mode routes only the remote networks; use mode = \"full\" to send the LAN's internet through the tunnel, or list the remote networks",
                        allowed_ips.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ")
                    ));
                }
            }
            Mode::Full => {
                if !(v4 == 1 && has_default(false)) && !(v6 == 1 && has_default(true)) {
                    return Err(format!("{ctx} mode = \"full\" needs allowed_ips 0.0.0.0/0 (with an IPv4 address) or ::/0 (with an IPv6 address)"));
                }
            }
        }
        for n in &allowed_ips {
            if n.prefix > 0 && (n.contains(server_net.addr) || server_net.contains(n.addr)) {
                return Err(format!("{ctx} allowed_ips {n} overlaps the VPN server's subnet {server_net}"));
            }
        }
        let dns = r
            .dns
            .unwrap_or_default()
            .iter()
            .map(|s| s.trim().parse::<IpAddr>().map_err(|_| format!("{ctx} dns {s:?}: not an IP address")))
            .collect::<Result<Vec<_>, _>>()?;
        if dns.len() > 4 {
            return Err(format!("{ctx} dns: at most 4 servers"));
        }
        let mtu = r.mtu.unwrap_or(1420);
        if !(1280..=1500).contains(&mtu) {
            return Err(format!("{ctx} mtu {mtu}: use 1280 to 1500 (1420 is the WireGuard default)"));
        }
        let persistent_keepalive = match r.persistent_keepalive {
            None => Some(25),
            Some(0) => None,
            Some(s) => Some(s),
        };
        let kill_switch = r.kill_switch.unwrap_or(false);
        Ok(ClientConfig {
            enabled: r.enabled.unwrap_or(true),
            interface,
            addresses,
            private_key_file: r.private_key_file.unwrap_or_else(|| PathBuf::from(DEFAULT_KEY_FILE)),
            peer_public_key,
            preshared_key_file: r.preshared_key_file,
            endpoint: r.endpoint,
            allowed_ips,
            persistent_keepalive,
            dns,
            mtu,
            listen_port: r.listen_port.unwrap_or(0),
            mode,
            kill_switch,
            wan_state: r.wan_state.unwrap_or_else(|| PathBuf::from(DEFAULT_WAN_STATE)),
        })
    }

    pub fn v4(&self) -> Option<IfAddr> {
        self.addresses.iter().copied().find(|a| a.ip.is_ipv4())
    }

    pub fn v6(&self) -> Option<IfAddr> {
        self.addresses.iter().copied().find(|a| a.ip.is_ipv6())
    }

    /// The kill switch only means something in full mode.
    pub fn kill_switch_on(&self) -> bool {
        self.mode == Mode::Full && self.kill_switch
    }

    pub fn summary(&self) -> String {
        format!(
            "client {} {} to {} ({} mode{}{})",
            self.interface,
            self.addresses.iter().map(|a| a.to_string()).collect::<Vec<_>>().join(" "),
            self.endpoint,
            self.mode.name(),
            if self.kill_switch_on() { ", kill switch" } else { "" },
            if self.enabled { "" } else { ", disabled" }
        )
    }
}

// ------------------------------------------------------------------ route plan

/// What a route does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Hop {
    /// Through the tunnel interface (link scope).
    Dev(u32),
    /// Through a gateway on an interface (the endpoint's host route over the WAN).
    Via(IpAddr, u32),
    /// The kill switch: no route (the sender gets "network unreachable").
    Unreachable,
}

/// One route in the main table, rtm_protocol RT_PROTO. Its kernel identity is (dst, tos, metric).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RouteSpec {
    pub dst: IpAddr,
    pub prefix: u8,
    pub tos: u8,
    pub metric: u32,
    pub hop: Hop,
}

impl fmt::Display for RouteSpec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.hop == Hop::Unreachable {
            f.write_str("unreachable ")?;
        }
        write!(f, "{}/{}", self.dst, self.prefix)?;
        if self.tos != 0 {
            write!(f, " tos 0x{:02x}", self.tos)?;
        }
        match self.hop {
            Hop::Via(gw, _) => write!(f, " via {gw}")?,
            Hop::Dev(_) | Hop::Unreachable => {}
        }
        if self.metric != 0 {
            write!(f, " metric {}", self.metric)?;
        }
        Ok(())
    }
}

/// The WAN's current default route (the lowest-metric one that is not ours).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WanRoute {
    pub gateway: Option<IpAddr>,
    pub oif: u32,
}

/// Inputs of the route plan besides the config.
#[derive(Clone, Copy, Debug)]
pub struct PlanInput {
    pub ifindex: u32,
    pub endpoint: Option<SocketAddr>,
    pub wan: Option<WanRoute>,
    pub tunnel_up: bool,
}

/// What wgd routes (and why some allowed IPs are not routed).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    pub routes: BTreeSet<RouteSpec>,
    pub notes: Vec<String>,
}

fn host_prefix(ip: IpAddr) -> u8 {
    if ip.is_ipv4() { 32 } else { 128 }
}

/// The routes for a config and the current state. Pure: tested below for split/full/kill switch.
pub fn plan(cfg: &ClientConfig, inp: &PlanInput) -> Plan {
    let mut p = Plan::default();
    let dev = Hop::Dev(inp.ifindex);
    let (has4, has6) = (cfg.v4().is_some(), cfg.v6().is_some());
    let mut tunnel_nets: Vec<Net> = Vec::new();
    // the remote networks: both modes
    for n in &cfg.allowed_ips {
        if n.prefix == 0 {
            continue; // full mode's job (TOS route / IPv6 halves), never a main default
        }
        if (n.is_ipv4() && !has4) || (!n.is_ipv4() && !has6) {
            p.notes.push(format!("{n} not routed: the tunnel has no {} address", if n.is_ipv4() { "IPv4" } else { "IPv6" }));
            continue;
        }
        // an address inside the tunnel's own on-link prefix is reached through it anyway
        p.routes.insert(RouteSpec { dst: n.addr, prefix: n.prefix, tos: 0, metric: 0, hop: dev });
        tunnel_nets.push(*n);
    }
    if cfg.mode == Mode::Full {
        let want_dev = inp.tunnel_up || cfg.kill_switch;
        let default4 = cfg.allowed_ips.iter().any(|n| n.prefix == 0 && n.is_ipv4());
        let default6 = cfg.allowed_ips.iter().any(|n| n.prefix == 0 && !n.is_ipv4());
        if has4 && default4 {
            let any4 = IpAddr::V4(Ipv4Addr::UNSPECIFIED);
            if want_dev {
                p.routes.insert(RouteSpec { dst: any4, prefix: 0, tos: FULL_TOS, metric: 0, hop: dev });
                tunnel_nets.push(Net::new(any4, 0).expect("valid"));
            }
            if cfg.kill_switch {
                p.routes.insert(RouteSpec { dst: any4, prefix: 0, tos: FULL_TOS, metric: KILL_METRIC, hop: Hop::Unreachable });
            }
        }
        if has6 && default6 {
            for half in [Ipv6Addr::UNSPECIFIED, Ipv6Addr::new(0x8000, 0, 0, 0, 0, 0, 0, 0)] {
                let h = IpAddr::V6(half);
                if want_dev {
                    p.routes.insert(RouteSpec { dst: h, prefix: 1, tos: 0, metric: 0, hop: dev });
                    tunnel_nets.push(Net::new(h, 1).expect("valid"));
                }
                if cfg.kill_switch {
                    p.routes.insert(RouteSpec { dst: h, prefix: 1, tos: 0, metric: KILL_METRIC, hop: Hop::Unreachable });
                }
            }
        }
    }
    // the endpoint never goes into its own tunnel: a host route over the WAN where a tunnel route
    // would cover it (a remote network that contains it; full mode, for the LAN's marked traffic)
    if let Some(ep) = inp.endpoint {
        let ip = ep.ip();
        let covered = tunnel_nets.iter().any(|n| n.contains(ip)) || (cfg.mode == Mode::Full && ip.is_ipv4() && has4);
        if covered {
            match inp.wan {
                Some(w) if w.gateway.is_none_or(|g| g.is_ipv4() == ip.is_ipv4()) => {
                    let hop = match w.gateway {
                        Some(g) => Hop::Via(g, w.oif),
                        None => Hop::Dev(w.oif),
                    };
                    p.routes.insert(RouteSpec { dst: ip, prefix: host_prefix(ip), tos: 0, metric: 0, hop });
                }
                _ => p.notes.push(format!("no WAN route known yet for the endpoint {ip}")),
            }
        }
    }
    p
}

/// What to keep when the client stops: with the kill switch, its unreachable routes (they hold
/// marked LAN traffic back while wgd is down); everything else goes.
pub fn keep_on_stop(cfg: &ClientConfig, r: &RouteSpec) -> bool {
    cfg.kill_switch_on() && r.hop == Hop::Unreachable
}

// ------------------------------------------------------------------ tunnel state

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TunnelState {
    /// `enabled = false`.
    Disabled,
    /// The endpoint's name does not resolve (yet).
    NoEndpoint,
    /// No handshake since the start.
    Connecting,
    Up,
    /// It was up; the session expired or the server stopped answering.
    Down,
    /// Setting the interface up failed (the status says why); retried.
    Error,
}

impl TunnelState {
    pub fn name(self) -> &'static str {
        match self {
            TunnelState::Disabled => "disabled",
            TunnelState::NoEndpoint => "no endpoint",
            TunnelState::Connecting => "connecting",
            TunnelState::Up => "up",
            TunnelState::Down => "down",
            TunnelState::Error => "error",
        }
    }
}

/// Up = a session younger than REJECT_AFTER_TIME and no initiation unanswered for DOWN_AFTER.
pub fn tunnel_state(endpoint_known: bool, handshake_age: Option<Duration>, init_pending: Option<Duration>, ever_up: bool) -> TunnelState {
    if !endpoint_known {
        return TunnelState::NoEndpoint;
    }
    let fresh = handshake_age.is_some_and(|a| a < SESSION_LIFE);
    let answering = init_pending.is_none_or(|p| p < DOWN_AFTER);
    match (fresh && answering, ever_up) {
        (true, _) => TunnelState::Up,
        (false, false) => TunnelState::Connecting,
        (false, true) => TunnelState::Down,
    }
}

// ------------------------------------------------------------------ endpoint supervision

/// What the supervisor wants done.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// Resolve the endpoint's host name (in the background; answer with `resolved`).
    Resolve,
    /// Send to this address from now on.
    SetEndpoint(SocketAddr),
    /// Start a handshake; `force` also restarts one in progress (new NAT mapping after a WAN change).
    Kick { force: bool },
}

/// Why a name is resolved (logged).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Start,
    Retry,
    Stalled,
    WanChanged,
}

/// Endpoint and handshake supervision: resolve the name at start (retrying with backoff), again
/// when the handshake stalls (no handshake for STALL_AFTER) and at once when the WAN changes
/// (wand's failover: a new uplink, a new address); restart the handshake when boringtun has
/// given up, when the session gets old on an idle tunnel, and after a WAN change. The clock is
/// passed in; resolving happens outside (a thread in the daemon, a fake in the tests).
#[derive(Debug)]
pub struct Supervisor {
    pub host: String,
    pub port: u16,
    /// An IP literal is never resolved.
    literal: bool,
    pub endpoint: Option<SocketAddr>,
    started: Instant,
    resolving: Option<Why>,
    last_resolve: Option<Instant>,
    failures: u32,
    last_up: Option<Instant>,
    pub ever_up: bool,
    wan_sig: Option<String>,
    kick_after_resolve: bool,
    last_kick: Option<Instant>,
}

fn backoff(failures: u32) -> Duration {
    Duration::from_secs(match failures {
        0 => 0,
        1 => 5,
        2 => 10,
        3 => 20,
        _ => 30,
    })
}

impl Supervisor {
    pub fn new(endpoint: &str, now: Instant) -> Supervisor {
        let (host, port) = split_endpoint(endpoint).unwrap_or_else(|| (endpoint.to_string(), 0));
        let literal = host.parse::<IpAddr>().ok();
        Supervisor {
            endpoint: literal.map(|ip| SocketAddr::new(ip, port)),
            literal: literal.is_some(),
            host,
            port,
            started: now,
            resolving: None,
            last_resolve: None,
            failures: 0,
            last_up: None,
            ever_up: false,
            wan_sig: None,
            kick_after_resolve: false,
            last_kick: None,
        }
    }

    pub fn resolving(&self) -> Option<Why> {
        self.resolving
    }

    fn start_resolve(&mut self, why: Why, now: Instant, out: &mut Vec<Action>) {
        if self.resolving.is_none() && !self.literal {
            self.resolving = Some(why);
            self.last_resolve = Some(now);
            out.push(Action::Resolve);
        }
    }

    fn kick(&mut self, force: bool, now: Instant, out: &mut Vec<Action>) {
        if self.endpoint.is_some() {
            self.last_kick = Some(now);
            out.push(Action::Kick { force });
        }
    }

    /// Call about once a second. `handshake_age`: time since the session's handshake (None: no
    /// session); `init_pending`: how long an initiation has gone unanswered; `wan_sig`: the WAN's
    /// identity (default route + wand's active uplink), None while unknown.
    pub fn tick(&mut self, now: Instant, handshake_age: Option<Duration>, init_pending: Option<Duration>, wan_sig: Option<&str>) -> Vec<Action> {
        let mut out = Vec::new();
        if let Some(a) = handshake_age {
            if a < SESSION_LIFE {
                let at = now.checked_sub(a).unwrap_or(now);
                self.last_up = Some(self.last_up.map_or(at, |l| l.max(at)));
                self.ever_up = true;
            }
        }
        // the WAN changed (failover, new address): new NAT mapping, maybe a new answer for the name
        if let Some(sig) = wan_sig {
            let changed = self.wan_sig.as_deref().is_some_and(|old| old != sig);
            self.wan_sig = Some(sig.to_string());
            if changed {
                if self.literal {
                    self.kick(true, now, &mut out);
                } else {
                    // (a lookup already running answers for this one too: kick then)
                    self.kick_after_resolve = true;
                    self.start_resolve(Why::WanChanged, now, &mut out);
                }
            }
        }
        if self.endpoint.is_none() {
            let due = self.last_resolve.is_none_or(|t| now.duration_since(t) >= backoff(self.failures));
            if due {
                let why = if self.last_resolve.is_none() { Why::Start } else { Why::Retry };
                self.start_resolve(why, now, &mut out);
            }
            return out;
        }
        // stalled: no handshake for STALL_AFTER (since the start or the last good one)
        let since_ok = now.duration_since(self.last_up.unwrap_or(self.started).max(self.started));
        let fresh = handshake_age.is_some_and(|a| a < STALL_AFTER);
        if !fresh && since_ok >= STALL_AFTER && self.last_resolve.is_none_or(|t| now.duration_since(t) >= RERESOLVE_EVERY) {
            self.start_resolve(Why::Stalled, now, &mut out);
        }
        // keep the handshake going: boringtun gives up after 90 s and rekeys only while data flows.
        // A kick while boringtun's own handshake is in progress is a no-op there, so this needs
        // no knowledge of its retry state; after it gave up, the next kick starts a new one.
        let _ = init_pending;
        let no_session = handshake_age.is_none_or(|a| a >= SESSION_LIFE);
        let old = handshake_age.is_some_and(|a| a >= REFRESH_AFTER);
        let kick_due = self.last_kick.is_none_or(|t| now.duration_since(t) >= KICK_EVERY);
        if (no_session || old) && kick_due && !out.contains(&Action::Kick { force: true }) {
            self.kick(false, now, &mut out);
        }
        out
    }

    /// The background lookup finished.
    pub fn resolved(&mut self, now: Instant, addr: Option<SocketAddr>) -> Vec<Action> {
        let mut out = Vec::new();
        self.resolving = None;
        match addr {
            Some(a) => {
                self.failures = 0;
                let changed = self.endpoint != Some(a);
                if changed {
                    self.endpoint = Some(a);
                    out.push(Action::SetEndpoint(a));
                }
                if changed || std::mem::take(&mut self.kick_after_resolve) {
                    self.kick(true, now, &mut out);
                }
            }
            None => {
                self.failures = self.failures.saturating_add(1);
                if self.kick_after_resolve && self.endpoint.is_some() {
                    // keep the old address, but the NAT mapping is new: handshake again anyway
                    self.kick_after_resolve = false;
                    self.kick(true, now, &mut out);
                }
            }
        }
        out
    }
}

/// The WAN's identity for change detection: the default route and wand's active uplink and its
/// address (failover changes one of them).
pub fn wan_signature(route: Option<WanRoute>, wand: Option<(&str, Option<&str>)>) -> Option<String> {
    if route.is_none() && wand.is_none() {
        return None;
    }
    let r = route.map(|r| format!("{:?}@{}", r.gateway, r.oif)).unwrap_or_else(|| "-".into());
    let w = wand.map(|(n, a)| format!("{n}={}", a.unwrap_or("-"))).unwrap_or_else(|| "-".into());
    Some(format!("{r} {w}"))
}

/// The active WAN's name and address from wand's state file (tolerant: unknown fields ignored).
pub fn wand_active(text: &str) -> Option<(String, Option<String>)> {
    #[derive(Deserialize)]
    struct W {
        name: String,
        #[serde(default)]
        address: Option<String>,
        #[serde(default)]
        active: bool,
    }
    #[derive(Deserialize)]
    struct S {
        #[serde(default)]
        active: Option<String>,
        #[serde(default)]
        wans: Vec<W>,
    }
    let s: S = serde_json::from_str(text).ok()?;
    let name = s.active?;
    let addr = s.wans.iter().find(|w| w.name == name || w.active).and_then(|w| w.address.clone());
    Some((name, addr))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PK: &str = "HIgo9xNzJMWLKASShiTqIybxZ0U3wGLiUeJ1PKf8ykw=";

    fn server_net() -> Net {
        "10.44.0.0/24".parse().unwrap()
    }

    fn cfg(extra: &str) -> Result<ClientConfig, String> {
        let text = format!("address = \"10.77.0.2/24\"\npeer_public_key = \"{PK}\"\nendpoint = \"vpn.example.org:51820\"\n{extra}");
        let raw: RawClient = toml::from_str(&text).map_err(|e| e.to_string())?;
        ClientConfig::from_raw(raw, "wg0", server_net())
    }

    fn split() -> ClientConfig {
        cfg("allowed_ips = [\"10.77.0.0/24\", \"172.30.0.0/24\"]").unwrap()
    }

    fn full(ks: bool) -> ClientConfig {
        cfg(&format!("allowed_ips = [\"0.0.0.0/0\"]\nmode = \"full\"\nkill_switch = {ks}")).unwrap()
    }

    #[test]
    fn defaults_and_validation() {
        let c = split();
        assert!(c.enabled);
        assert_eq!(c.interface, "wgc0");
        assert_eq!(c.mode, Mode::Split);
        assert_eq!(c.persistent_keepalive, Some(25), "a client behind NAT keeps its mapping alive");
        assert_eq!(c.mtu, 1420);
        assert_eq!(c.listen_port, 0);
        assert_eq!(c.private_key_file, PathBuf::from(DEFAULT_KEY_FILE));
        assert_eq!(c.wan_state, PathBuf::from(DEFAULT_WAN_STATE));
        assert!(!c.kill_switch_on());
        assert!(full(true).kill_switch_on());
        assert!(!cfg("allowed_ips = [\"10.1.0.0/16\"]\nkill_switch = true").unwrap().kill_switch_on(), "split ignores it");
        assert_eq!(cfg("allowed_ips = [\"10.1.0.0/16\"]\npersistent_keepalive = 0").unwrap().persistent_keepalive, None);
        let both = cfg("address = [\"10.77.0.2/32\", \"fd00:77::2/128\"]\nallowed_ips = [\"0.0.0.0/0\", \"::/0\"]\nmode = \"full\"");
        assert!(both.is_err(), "address given twice is a TOML error");
        let raw: RawClient = toml::from_str(&format!(
            "address = [\"10.77.0.2/32\", \"fd00:77::2/128\"]\npeer_public_key = \"{PK}\"\nendpoint = \"[2001:db8::1]:51820\"\nallowed_ips = [\"0.0.0.0/0\", \"::/0\"]\nmode = \"full\"\ndns = [\"10.77.0.1\"]"
        ))
        .unwrap();
        let c = ClientConfig::from_raw(raw, "wg0", server_net()).unwrap();
        assert_eq!(c.v4().unwrap().to_string(), "10.77.0.2/32");
        assert_eq!(c.v6().unwrap().to_string(), "fd00:77::2/128");
        assert!(c.summary().contains("full mode"));
        for bad in [
            "allowed_ips = [\"0.0.0.0/0\"]",                             // split with only /0
            "allowed_ips = [\"10.1.0.0/16\"]\nmode = \"full\"",            // full without /0
            "allowed_ips = [\"10.1.0.0/16\"]\ninterface = \"wg0\"",        // the server's interface
            "allowed_ips = [\"10.1.0.0/16\"]\ninterface = \"a/b\"",
            "allowed_ips = [\"10.44.0.0/16\"]",                           // covers wg0's subnet
            "allowed_ips = []",
            "allowed_ips = [\"10.1.0.0/33\"]",
            "allowed_ips = [\"10.1.0.0/16\"]\nmtu = 9000",
            "allowed_ips = [\"10.1.0.0/16\"]\ndns = [\"x\"]",
            "allowed_ips = [\"10.1.0.0/16\"]\nmode = \"tunnel\"",
            "allowed_ips = [\"10.1.0.0/16\"]\nsecret = 1",
            "allowed_ips = [\"10.1.0.0/16\"]\nprivate_key = \"inline keys are refused\"",
        ] {
            assert!(cfg(bad).is_err(), "accepted: {bad}");
        }
        let addr_bad = |a: &str| {
            let raw: RawClient = toml::from_str(&format!("address = {a}\npeer_public_key = \"{PK}\"\nendpoint = \"h:1\"\nallowed_ips = [\"10.1.0.0/16\"]")).unwrap();
            ClientConfig::from_raw(raw, "wg0", server_net()).is_err()
        };
        assert!(addr_bad("\"10.77.0.2\""));
        assert!(addr_bad("\"10.44.0.9/32\""), "inside wg0's subnet");
        assert!(addr_bad("[\"10.77.0.2/32\", \"10.77.0.3/32\"]"), "two IPv4 addresses");
        assert!(addr_bad("\"224.0.0.1/32\""));
        assert!(addr_bad("[]"));
        let bad_key: RawClient = toml::from_str("address = \"10.77.0.2/32\"\npeer_public_key = \"short\"\nendpoint = \"h:1\"\nallowed_ips = [\"10.1.0.0/16\"]").unwrap();
        assert!(ClientConfig::from_raw(bad_key, "wg0", server_net()).is_err());
        let bad_ep: RawClient = toml::from_str(&format!("address = \"10.77.0.2/32\"\npeer_public_key = \"{PK}\"\nendpoint = \"nohost\"\nallowed_ips = [\"10.1.0.0/16\"]")).unwrap();
        assert!(ClientConfig::from_raw(bad_ep, "wg0", server_net()).is_err());
    }

    fn inp(ep: Option<&str>, up: bool) -> PlanInput {
        PlanInput {
            ifindex: 9,
            endpoint: ep.map(|e| e.parse().unwrap()),
            wan: Some(WanRoute { gateway: Some("10.55.0.1".parse().unwrap()), oif: 2 }),
            tunnel_up: up,
        }
    }

    fn shown(p: &Plan) -> Vec<String> {
        p.routes.iter().map(|r| r.to_string()).collect()
    }

    #[test]
    fn split_plan_routes_only_the_remote_networks() {
        let p = plan(&split(), &inp(Some("203.0.113.10:51820"), true));
        assert_eq!(shown(&p), ["10.77.0.0/24", "172.30.0.0/24"]);
        assert!(p.routes.iter().all(|r| r.hop == Hop::Dev(9) && r.tos == 0));
        // the same while the tunnel is down: the remote networks are only reachable through it
        assert_eq!(plan(&split(), &inp(None, false)).routes, p.routes);
        // a provider's 0.0.0.0/0 next to a remote network: never a main-table default
        let c = cfg("allowed_ips = [\"0.0.0.0/0\", \"172.30.0.0/24\"]").unwrap();
        assert_eq!(shown(&plan(&c, &inp(Some("203.0.113.10:51820"), true))), ["172.30.0.0/24"]);
    }

    #[test]
    fn split_plan_keeps_the_endpoint_out_of_its_own_tunnel() {
        let c = cfg("allowed_ips = [\"198.51.100.0/24\"]").unwrap();
        let p = plan(&c, &inp(Some("198.51.100.10:51820"), true));
        assert_eq!(shown(&p), ["198.51.100.0/24", "198.51.100.10/32 via 10.55.0.1"]);
        assert!(p.routes.contains(&RouteSpec { dst: "198.51.100.10".parse().unwrap(), prefix: 32, tos: 0, metric: 0, hop: Hop::Via("10.55.0.1".parse().unwrap(), 2) }));
        // no WAN route yet: no pin, and a note says why
        let mut i = inp(Some("198.51.100.10:51820"), true);
        i.wan = None;
        let p = plan(&c, &i);
        assert_eq!(shown(&p), ["198.51.100.0/24"]);
        assert!(p.notes[0].contains("no WAN route"));
        // a point-to-point WAN without a gateway: a device route
        i.wan = Some(WanRoute { gateway: None, oif: 3 });
        assert!(plan(&c, &i).routes.iter().any(|r| r.hop == Hop::Dev(3) && r.prefix == 32));
        // an endpoint outside the remote networks needs no pin in split mode
        assert_eq!(shown(&plan(&split(), &inp(Some("198.51.100.10:51820"), true))).len(), 2);
    }

    #[test]
    fn full_plan_marks_only_tos_traffic_and_pins_the_endpoint() {
        let p = plan(&full(false), &inp(Some("203.0.113.10:51820"), true));
        assert_eq!(shown(&p), ["0.0.0.0/0 tos 0x1c", "203.0.113.10/32 via 10.55.0.1"]);
        let d = p.routes.iter().find(|r| r.prefix == 0).unwrap();
        assert_eq!((d.tos, d.metric, d.hop), (FULL_TOS, 0, Hop::Dev(9)));
        // fail-open without the kill switch: down = no tunnel route (the LAN falls back to the WAN)
        let down = plan(&full(false), &inp(Some("203.0.113.10:51820"), false));
        assert_eq!(shown(&down), ["203.0.113.10/32 via 10.55.0.1"]);
    }

    #[test]
    fn kill_switch_plan_holds_marked_traffic_back() {
        let up = plan(&full(true), &inp(Some("203.0.113.10:51820"), true));
        assert_eq!(shown(&up), ["0.0.0.0/0 tos 0x1c", "unreachable 0.0.0.0/0 tos 0x1c metric 4294967295", "203.0.113.10/32 via 10.55.0.1"]);
        // down: the tunnel route stays (packets wait in the tunnel), the unreachable one is behind it
        let down = plan(&full(true), &inp(Some("203.0.113.10:51820"), false));
        assert_eq!(up.routes, down.routes);
        // on stop only the unreachable route stays
        let kept: Vec<String> = down.routes.iter().filter(|r| keep_on_stop(&full(true), r)).map(|r| r.to_string()).collect();
        assert_eq!(kept, ["unreachable 0.0.0.0/0 tos 0x1c metric 4294967295"]);
        assert!(!down.routes.iter().any(|r| keep_on_stop(&full(false), r)));
        assert!(!down.routes.iter().any(|r| keep_on_stop(&split(), r)));
    }

    #[test]
    fn full_plan_with_ipv6() {
        let raw: RawClient = toml::from_str(&format!(
            "address = [\"10.77.0.2/32\", \"fd00:77::2/128\"]\npeer_public_key = \"{PK}\"\nendpoint = \"vpn.example.org:51820\"\nallowed_ips = [\"0.0.0.0/0\", \"::/0\"]\nmode = \"full\"\nkill_switch = true"
        ))
        .unwrap();
        let c = ClientConfig::from_raw(raw, "wg0", server_net()).unwrap();
        let s = shown(&plan(&c, &inp(Some("203.0.113.10:51820"), true)));
        for r in ["::/1", "8000::/1", "unreachable ::/1 metric 4294967295", "unreachable 8000::/1 metric 4294967295", "0.0.0.0/0 tos 0x1c"] {
            assert!(s.contains(&r.to_string()), "{r} in {s:?}");
        }
        // an IPv4-only tunnel routes no IPv6 at all (rfw keeps the LAN's IPv6 off the WAN)
        let s = shown(&plan(&full(true), &inp(Some("203.0.113.10:51820"), true)));
        assert!(!s.iter().any(|r| r.contains("::")));
        // remote IPv6 networks without an IPv6 tunnel address are noted, not routed
        let c = cfg("allowed_ips = [\"172.30.0.0/24\", \"fd30::/64\"]").unwrap();
        let p = plan(&c, &inp(None, true));
        assert_eq!(shown(&p), ["172.30.0.0/24"]);
        assert!(p.notes[0].contains("fd30::/64"));
    }

    #[test]
    fn tunnel_states() {
        let s = |ep, age: Option<u64>, pend: Option<u64>, ever| {
            tunnel_state(ep, age.map(Duration::from_secs), pend.map(Duration::from_secs), ever)
        };
        assert_eq!(s(false, None, None, false), TunnelState::NoEndpoint);
        assert_eq!(s(true, None, None, false), TunnelState::Connecting);
        assert_eq!(s(true, Some(3), None, false), TunnelState::Up);
        assert_eq!(s(true, Some(130), Some(2), true), TunnelState::Up, "a rekey in progress");
        assert_eq!(s(true, Some(130), Some(25), true), TunnelState::Down, "the server stopped answering");
        assert_eq!(s(true, Some(181), None, true), TunnelState::Down, "the session expired");
        assert_eq!(s(true, None, Some(40), true), TunnelState::Down);
        assert_eq!(s(true, None, Some(40), false), TunnelState::Connecting);
    }

    #[test]
    fn supervisor_resolves_with_backoff_and_kicks() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut sv = Supervisor::new("vpn.example.org:51820", t0);
        assert_eq!(sv.tick(at(0), None, None, None), [Action::Resolve]);
        assert_eq!(sv.resolving(), Some(Why::Start));
        assert!(sv.tick(at(1), None, None, None).is_empty(), "one lookup at a time");
        assert!(sv.resolved(at(2), None).is_empty());
        assert!(sv.tick(at(3), None, None, None).is_empty(), "backoff 5 s after one failure");
        assert_eq!(sv.tick(at(7), None, None, None), [Action::Resolve]);
        assert_eq!(sv.resolving(), Some(Why::Retry));
        let a: SocketAddr = "203.0.113.10:51820".parse().unwrap();
        assert_eq!(sv.resolved(at(8), Some(a)), [Action::SetEndpoint(a), Action::Kick { force: true }]);
        // no session yet: kicks every 5 s while no initiation is pending
        assert!(sv.tick(at(9), None, None, None).is_empty(), "just kicked");
        assert_eq!(sv.tick(at(13), None, None, None), [Action::Kick { force: false }]);
        assert!(sv.tick(at(15), None, Some(Duration::from_secs(1)), None).is_empty(), "not within 5 s");
        // still kicking while an initiation is unanswered: boringtun ignores it while its own
        // handshake runs, and after it gave up (90 s) the kick starts a new one
        assert_eq!(sv.tick(at(100), None, Some(Duration::from_secs(80)), None), [Action::Kick { force: false }]);
        // up: nothing to do; an old session is refreshed (idle tunnels)
        assert!(sv.tick(at(30), Some(Duration::from_secs(5)), None, None).is_empty());
        assert!(sv.ever_up);
        assert_eq!(sv.tick(at(150), Some(Duration::from_secs(125)), None, None), [Action::Kick { force: false }]);
    }

    #[test]
    fn supervisor_re_resolves_when_stalled() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut sv = Supervisor::new("vpn.example.org:51820", t0);
        sv.tick(at(0), None, None, None);
        let a: SocketAddr = "203.0.113.10:51820".parse().unwrap();
        sv.resolved(at(1), Some(a));
        sv.tick(at(10), Some(Duration::from_secs(1)), None, None); // up at 9 s
        // the server moved: handshakes fail; 135 s after the last good one the name is looked up again
        assert!(!sv.tick(at(100), None, Some(Duration::from_secs(60)), None).contains(&Action::Resolve));
        assert!(sv.tick(at(145), None, Some(Duration::from_secs(100)), None).contains(&Action::Resolve));
        assert_eq!(sv.resolving(), Some(Why::Stalled));
        let b: SocketAddr = "203.0.113.11:51820".parse().unwrap();
        assert_eq!(sv.resolved(at(146), Some(b)), [Action::SetEndpoint(b), Action::Kick { force: true }]);
        // the same answer again later: no change, no forced kick
        assert!(!sv.tick(at(200), None, Some(Duration::from_secs(50)), None).contains(&Action::Resolve), "not within 60 s");
        assert!(sv.tick(at(207), None, Some(Duration::from_secs(60)), None).contains(&Action::Resolve));
        assert!(sv.resolved(at(208), Some(b)).is_empty());
    }

    #[test]
    fn supervisor_follows_wan_failover() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut sv = Supervisor::new("vpn.example.org:51820", t0);
        sv.tick(at(0), None, None, Some("usb0"));
        let a: SocketAddr = "203.0.113.10:51820".parse().unwrap();
        sv.resolved(at(1), Some(a));
        assert!(sv.tick(at(10), Some(Duration::from_secs(2)), None, Some("usb0")).is_empty());
        // failover to the USB Ethernet uplink: look the name up again, then a forced handshake
        assert_eq!(sv.tick(at(20), Some(Duration::from_secs(12)), None, Some("enx1")), [Action::Resolve]);
        assert_eq!(sv.resolving(), Some(Why::WanChanged));
        assert_eq!(sv.resolved(at(21), Some(a)), [Action::Kick { force: true }], "same address, new NAT mapping");
        // the lookup fails on the new uplink: keep the address, still handshake again
        sv.tick(at(30), Some(Duration::from_secs(5)), None, Some("usb0"));
        assert_eq!(sv.resolved(at(31), None), [Action::Kick { force: true }]);
        // an IP literal endpoint is never resolved; a WAN change only forces a handshake
        let mut lit = Supervisor::new("198.51.100.10:51820", t0);
        assert_eq!(lit.endpoint, Some("198.51.100.10:51820".parse().unwrap()));
        assert_eq!(lit.tick(at(0), None, None, Some("usb0")), [Action::Kick { force: false }]);
        assert_eq!(lit.tick(at(10), Some(Duration::from_secs(1)), None, Some("enx1")), [Action::Kick { force: true }]);
        assert!(!lit.tick(at(500), None, Some(Duration::from_secs(100)), Some("enx1")).contains(&Action::Resolve));
    }

    #[test]
    fn wan_signature_and_wand_state() {
        let w = WanRoute { gateway: Some("10.55.0.1".parse().unwrap()), oif: 2 };
        assert_eq!(wan_signature(None, None), None);
        let a = wan_signature(Some(w), Some(("server", Some("10.55.0.23/24")))).unwrap();
        let b = wan_signature(Some(w), Some(("eth", Some("192.168.1.5/24")))).unwrap();
        assert_ne!(a, b);
        let text = r#"{"pid":1,"uptime_s":5,"active":"server","pending":false,"time":{},"wans":[
            {"name":"server","interface":"usb0","address":"10.55.0.23/24","active":true,"extra":1}]}"#;
        assert_eq!(wand_active(text), Some(("server".into(), Some("10.55.0.23/24".into()))));
        assert_eq!(wand_active(r#"{"active":null,"wans":[]}"#), None);
        assert_eq!(wand_active("not json"), None);
    }

    #[test]
    fn endpoint_split() {
        assert_eq!(split_endpoint("vpn.example.org:51820"), Some(("vpn.example.org".into(), 51820)));
        assert_eq!(split_endpoint("[2001:db8::1]:443"), Some(("2001:db8::1".into(), 443)));
        assert_eq!(split_endpoint("nohost"), None);
    }
}
