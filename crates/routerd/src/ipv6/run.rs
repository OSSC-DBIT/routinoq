//! The IPv6 tasks (Linux): the manager (every 2 s: wand's delegated prefix, the kernel's IPv6
//! default route, the plan, and the router's LAN addresses over rtnetlink), and per LAN the RA
//! sender, the stateless DHCPv6 server and the DNS listeners on the router's IPv6 addresses.
//!
//! The router's addresses carry IFA_PROTO = `ADDR_PROTO`, so routerd recognises its own on
//! later runs and removes the ones no longer planned (a changed prefix, a removed LAN) without
//! touching anybody else's.

use super::plan::{Adv, Delegated, Inputs, LanPlan, plan_lan};
use super::prefix::{Prefix6, ula_load_or_create};
use super::wand::WandSource;
use super::{Ipv6Config, LanV6, RaSchedule, V6Snapshot, build_ra, dhcp6, ra};
use crate::state::Shared;
use crate::{info, warn};
use nl80211::rtnl6::{Addr6, IFA_F_NODAD, RTN_UNICAST, Route6Sock};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashSet;
use std::io;
use std::net::{Ipv6Addr, SocketAddrV6};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// IFA_PROTO of the addresses routerd adds ('R'; the kernel itself uses 0-3).
pub const ADDR_PROTO: u8 = 0x52;
const TICK: Duration = Duration::from_secs(2);

fn rnd() -> u64 {
    let mut b = [0u8; 8];
    let _ = getrandom::fill(&mut b);
    u64::from_ne_bytes(b)
}

/// Handles for an orderly stop: the RA tasks send a final RA with router lifetime 0.
pub struct Handles {
    stop: watch::Sender<bool>,
    ra: Vec<JoinHandle<()>>,
}

impl Handles {
    pub async fn shutdown(self) {
        let _ = self.stop.send(true);
        let deadline = tokio::time::Instant::now() + Duration::from_millis(500);
        for h in self.ra {
            let _ = tokio::time::timeout_at(deadline, h).await;
        }
    }
}

/// Starts the IPv6 tasks when `[ipv6]` is configured.
pub fn spawn(shared: Arc<Shared>, state_dir: PathBuf) -> Option<Handles> {
    let v6 = shared.config().ipv6.clone()?;
    let (stop, stop_rx) = watch::channel(false);
    tokio::spawn(manager(shared.clone(), v6.clone(), state_dir));
    let mut ras = Vec::new();
    for &(idx, _) in &v6.lans {
        ras.push(tokio::spawn(ra_task(shared.clone(), idx, v6.ra_interval, stop_rx.clone())));
        if v6.dhcpv6 {
            tokio::spawn(dhcp6_task(shared.clone(), idx));
        }
        tokio::spawn(dns6_task(shared.clone(), idx));
    }
    Some(Handles { stop, ra: ras })
}

// ---------------------------------------------------------------- manager

/// One problem per kind is logged until it goes away.
#[derive(Default)]
struct Kernel {
    nl: Option<Route6Sock>,
    warned: HashSet<String>,
}

struct Job {
    lans: Vec<(usize, String, u32)>,
    prev: Vec<Vec<Adv>>,
    delegated: Vec<Delegated>,
    ula: Option<Prefix6>,
    v6: Ipv6Config,
    n_lans: usize,
}

struct StepOut {
    lans: Vec<Option<LanV6>>,
    wan_default: bool,
    logs: Vec<(bool, String)>,
}

fn sysfs(ifname: &str, what: &str) -> Option<String> {
    if ifname.is_empty() || ifname.contains('/') || ifname.starts_with('.') {
        return None;
    }
    std::fs::read_to_string(format!("/sys/class/net/{ifname}/{what}")).ok().map(|s| s.trim().to_string())
}

fn mac_of(ifname: &str) -> Option<[u8; 6]> {
    let t = sysfs(ifname, "address")?;
    crate::config::parse_mac(&t).ok().filter(|m| *m != [0; 6])
}

fn explain(e: &io::Error, ifname: &str) -> String {
    match e.raw_os_error() {
        Some(1) => "permission denied: routerd needs CAP_NET_ADMIN for its IPv6 LAN addresses (see routerd.service)".into(),
        Some(13) => format!("IPv6 is disabled on {ifname} (net.ipv6.conf.{ifname}.disable_ipv6 = 1; `rfw sysctl` with [defaults] ipv6 = true clears it)"),
        _ => e.to_string(),
    }
}

impl Kernel {
    fn note(&mut self, logs: &mut Vec<(bool, String)>, key: String, msg: String) {
        if self.warned.insert(key) {
            logs.push((true, msg));
        }
    }

    fn sock(&mut self) -> io::Result<&mut Route6Sock> {
        if self.nl.is_none() {
            self.nl = Some(Route6Sock::open()?);
        }
        Ok(self.nl.as_mut().expect("just opened"))
    }

    fn step(&mut self, job: Job, now: Instant) -> StepOut {
        let mut logs = Vec::new();
        let mut out = StepOut { lans: vec![None; job.n_lans], wan_default: false, logs: vec![] };
        let info: Vec<(usize, String, u32, Option<u32>)> =
            job.lans.iter().map(|(i, n, s)| (*i, n.clone(), *s, nl80211::rtnl::ifindex(n).ok())).collect();
        let lan_idx: Vec<u32> = info.iter().filter_map(|l| l.3).collect();
        let routes = match self.sock().and_then(|s| s.routes()) {
            Ok(r) => {
                self.warned.remove("routes");
                r
            }
            Err(e) => {
                self.nl = None;
                self.note(&mut logs, "routes".into(), format!("ipv6: reading routes: {e}"));
                vec![]
            }
        };
        out.wan_default = routes.iter().any(|r| r.is_default() && r.kind == RTN_UNICAST && r.ifindex.is_some_and(|i| !lan_idx.contains(&i)));
        let inp = Inputs {
            now,
            ula: job.ula,
            ula_always: job.v6.ula_always,
            delegated: &job.delegated,
            wan_default: out.wan_default,
            default_router: job.v6.default_router,
            ra_interval: job.v6.ra_interval,
        };
        let mut want: Vec<(u32, Ipv6Addr, u32, u32)> = Vec::new();
        for (idx, ifname, subnet, ifindex) in &info {
            let plan: LanPlan = plan_lan(&job.prev[*idx], *subnet, &inp);
            if let Some(i) = ifindex {
                for a in &plan.prefixes {
                    let (pl, vl) = a.lifetimes(now);
                    if vl > 0 {
                        want.push((*i, a.prefix.router_addr(), pl, vl));
                    }
                }
            } else {
                self.note(&mut logs, format!("noif {ifname}"), format!("ipv6 {ifname}: interface not there yet; addresses and RAs wait for it"));
            }
            if ifindex.is_some() {
                self.warned.remove(&format!("noif {ifname}"));
            }
            let mtu = sysfs(ifname, "mtu").and_then(|m| m.parse().ok());
            out.lans[*idx] = Some(LanV6 { plan, ifindex: *ifindex, mac: mac_of(ifname), mtu });
        }
        let have: Vec<Addr6> = match self.sock().and_then(|s| s.addrs()) {
            Ok(a) => a,
            Err(e) => {
                self.nl = None;
                self.note(&mut logs, "addrs".into(), format!("ipv6: reading addresses: {e}"));
                out.logs = logs;
                return out;
            }
        };
        for (ifindex, ip, pl, vl) in &want {
            let cur = have.iter().find(|a| a.ifindex == *ifindex && a.ip == *ip);
            let stale = match cur {
                None => true,
                Some(c) => c.prefix != 64 || (*pl == 0) != (c.preferred == 0) || u64::from(*vl) > u64::from(c.valid) + 60,
            };
            if !stale {
                continue;
            }
            let ifname = info.iter().find(|l| l.3 == Some(*ifindex)).map(|l| l.1.clone()).unwrap_or_default();
            let r = self.sock().and_then(|s| s.add_addr(*ifindex, *ip, 64, IFA_F_NODAD, *pl, *vl, Some(ADDR_PROTO)));
            match r {
                Ok(()) => {
                    if cur.is_none() {
                        logs.push((false, format!("ipv6 {ifname}: added {ip}/64")));
                    }
                    self.warned.remove(&format!("add {ifname}"));
                }
                Err(e) => {
                    let msg = format!("ipv6 {ifname}: adding {ip}/64: {}", explain(&e, &ifname));
                    self.note(&mut logs, format!("add {ifname}"), msg);
                }
            }
        }
        for a in have.iter().filter(|a| a.proto == ADDR_PROTO) {
            if want.iter().any(|(i, ip, _, _)| *i == a.ifindex && *ip == a.ip) {
                continue;
            }
            match self.sock().and_then(|s| s.del_addr(a.ifindex, a.ip, a.prefix)) {
                Ok(()) => logs.push((false, format!("ipv6: removed {}/{} (no longer advertised)", a.ip, a.prefix))),
                Err(e) => self.note(&mut logs, format!("del {}", a.ip), format!("ipv6: removing {}/{}: {e}", a.ip, a.prefix)),
            }
        }
        out.logs = logs;
        out
    }
}

fn describe(plan: &LanPlan) -> String {
    let p: Vec<String> = plan
        .prefixes
        .iter()
        .map(|a| format!("{} ({}{})", a.prefix, a.source.name(), if a.deprecated { ", deprecated" } else { "" }))
        .collect();
    format!("{}; router lifetime {} s", if p.is_empty() { "no prefix".into() } else { p.join(", ") }, plan.router_lifetime)
}

async fn manager(shared: Arc<Shared>, v6: Ipv6Config, state_dir: PathBuf) {
    let ula = match v6.ula_prefix {
        Some(p) => Some(p),
        None => {
            let path = state_dir.join("ula-prefix");
            let shown = path.display().to_string();
            match tokio::task::spawn_blocking(move || ula_load_or_create(&path)).await {
                Ok(Ok((p, true))) => {
                    info!("ipv6: generated the ULA prefix {p} (kept in {shown})");
                    Some(p)
                }
                Ok(Ok((p, false))) => Some(p),
                Ok(Err(e)) => {
                    warn!("ipv6: ULA prefix {shown}: {e}; the LANs get IPv6 only from a delegated prefix");
                    None
                }
                Err(e) => {
                    warn!("ipv6: ULA prefix: {e}");
                    None
                }
            }
        }
    };
    let n_lans = shared.lans.len();
    let lans: Vec<(usize, String, u32)> = v6.lans.iter().map(|&(i, s)| (i, shared.lans[i].lan.interface.clone(), s)).collect();
    let kernel = Arc::new(Mutex::new(Kernel::default()));
    let mut wand = WandSource::new(v6.wand_state.clone());
    let mut prev: Vec<Vec<Adv>> = vec![Vec::new(); n_lans];
    let mut sigs: Vec<Option<(super::plan::Signature, Option<u32>)>> = vec![None; n_lans];
    let mut wan_default: Option<bool> = None;
    let mut generation = 0u64;
    let mut tick = tokio::time::interval(TICK);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        let now = Instant::now();
        if wand.refresh(now) {
            let list: Vec<String> = wand.current(now).iter().map(|d| d.prefix.to_string()).collect();
            info!("ipv6: delegated prefix from wand: {}", if list.is_empty() { "none".into() } else { list.join(", ") });
        }
        let delegated = wand.current(now);
        let job = Job { lans: lans.clone(), prev: prev.clone(), delegated: delegated.clone(), ula, v6: v6.clone(), n_lans };
        let k = kernel.clone();
        let res = tokio::task::spawn_blocking(move || k.lock().unwrap_or_else(|e| e.into_inner()).step(job, now)).await;
        let Ok(out) = res else { continue };
        for (is_warn, m) in &out.logs {
            if *is_warn {
                warn!("{m}");
            } else {
                info!("{m}");
            }
        }
        if wan_default != Some(out.wan_default) {
            info!(
                "ipv6: the WAN {} IPv6 default route{}",
                if out.wan_default { "has an" } else { "has no" },
                // whether the LANs actually advertise a default router also depends on the prefix source
                // and default_router (see plan::router_lifetime); the per-LAN lines below show the lifetime
                if out.wan_default { "" } else { "; RAs say \"not a default router\" (lifetime 0)" }
            );
            wan_default = Some(out.wan_default);
        }
        let mut changed = false;
        for (idx, l) in out.lans.iter().enumerate() {
            let sig = l.as_ref().map(|l| (l.plan.signature(), l.ifindex));
            if sig != sigs[idx] {
                changed = true;
                if let Some(l) = l {
                    info!("ipv6 {}: {}", shared.lans[idx].lan.name, describe(&l.plan));
                }
                sigs[idx] = sig;
            }
            prev[idx] = l.as_ref().map(|l| l.plan.prefixes.clone()).unwrap_or_default();
        }
        if changed {
            generation += 1;
        }
        let current_pd = delegated.iter().find(|d| d.preferred_until > now).map(|d| d.prefix);
        shared.v6.send_replace(Arc::new(V6Snapshot { generation, lans: out.lans, ula, delegated: current_pd, wan_default: out.wan_default }));
    }
}

// ---------------------------------------------------------------- sockets

/// A raw ICMPv6 socket on one LAN for sending RAs (hop limit 255, RFC 4861 6.1.2) and
/// receiving RSs (it joins all-routers). Wrapped as a UDP socket: the same sendto/recvfrom
/// calls, and tokio can drive it without unsafe code.
fn icmp6_socket(ifname: &str, ifindex: u32) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV6, Type::RAW, Some(Protocol::ICMPV6))?;
    s.bind_device(Some(ifname.as_bytes()))?;
    s.set_multicast_hops_v6(255)?;
    s.set_unicast_hops_v6(255)?;
    s.set_multicast_if_v6(ifindex)?;
    s.set_multicast_loop_v6(false)?;
    if let Err(e) = s.join_multicast_v6(&ra::ALL_ROUTERS, ifindex) {
        if e.raw_os_error() != Some(98) {
            return Err(e); // EADDRINUSE: forwarding already joined it
        }
    }
    s.set_nonblocking(true)?;
    UdpSocket::from_std(s.into())
}

/// UDP [::]:547 on one LAN, joined to All_DHCP_Relay_Agents_and_Servers.
fn dhcp6_socket(ifname: &str, ifindex: u32) -> io::Result<UdpSocket> {
    let s = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_only_v6(true)?;
    s.set_reuse_address(true)?;
    s.bind_device(Some(ifname.as_bytes()))?;
    s.bind(&SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, dhcp6::SERVER_PORT, 0, 0).into())?;
    s.join_multicast_v6(&dhcp6::ALL_SERVERS, ifindex)?;
    s.set_nonblocking(true)?;
    UdpSocket::from_std(s.into())
}

/// DNS on one of the router's IPv6 addresses (UDP and TCP, port 53). IPV6_FREEBIND: the
/// address may still be settling; no SO_REUSEADDR, so another DNS server there fails loudly.
fn dns6_sockets(ip: Ipv6Addr) -> io::Result<(UdpSocket, TcpListener)> {
    let addr = SocketAddrV6::new(ip, 53, 0, 0);
    let u = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP))?;
    u.set_only_v6(true)?;
    u.set_freebind_v6(true)?;
    u.set_nonblocking(true)?;
    u.bind(&addr.into())?;
    let t = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    t.set_only_v6(true)?;
    t.set_reuse_address(true)?;
    t.set_freebind_v6(true)?;
    t.set_nonblocking(true)?;
    t.bind(&addr.into())?;
    t.listen(64)?;
    Ok((UdpSocket::from_std(u.into())?, TcpListener::from_std(t.into())?))
}

fn lan_now(shared: &Shared, idx: usize) -> Option<LanV6> {
    shared.v6.borrow().lan(idx).cloned()
}

// ---------------------------------------------------------------- RA sender

async fn ra_task(shared: Arc<Shared>, idx: usize, interval: u32, mut stop: watch::Receiver<bool>) {
    let name = shared.lans[idx].lan.name.clone();
    let ifname = shared.lans[idx].lan.interface.clone();
    let mut v6rx = shared.v6.subscribe();
    let mut warned = false;
    loop {
        if *stop.borrow() {
            return;
        }
        let Some(ifindex) = lan_now(&shared, idx).and_then(|l| l.ifindex) else {
            tokio::select! {
                _ = v6rx.changed() => {}
                _ = stop.changed() => return,
                _ = tokio::time::sleep(Duration::from_secs(3)) => {}
            }
            continue;
        };
        let sock = match icmp6_socket(&ifname, ifindex) {
            Ok(s) => {
                warned = false;
                s
            }
            Err(e) => {
                if !warned {
                    warn!("ipv6 {name}: RA socket on {ifname}: {e}; retrying every 5 s");
                    warned = true;
                }
                tokio::select! {
                    _ = stop.changed() => return,
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                }
                continue;
            }
        };
        let dest = SocketAddrV6::new(ra::ALL_NODES, 0, 0, ifindex);
        let domain = shared.config().domain.clone();
        let mut sched = RaSchedule::new(Instant::now(), interval);
        let mut generation = v6rx.borrow().generation;
        let mut buf = vec![0u8; 1500];
        loop {
            let at = tokio::time::Instant::from_std(sched.next());
            tokio::select! {
                r = sock.recv_from(&mut buf) => match r {
                    Ok((n, _)) => if ra::is_rs(&buf[..n]) {
                        sched.solicited(Instant::now(), rnd());
                    },
                    Err(e) => {
                        warn!("ipv6 {name}: RA socket: {e}; reopening");
                        break;
                    }
                },
                _ = tokio::time::sleep_until(at) => {
                    let now = Instant::now();
                    if let Some(l) = lan_now(&shared, idx) {
                        let msg = ra::encode(&build_ra(&l, interval, &domain, now, false));
                        if let Err(e) = sock.send_to(&msg, dest).await {
                            if e.raw_os_error() == Some(99) {
                                // EADDRNOTAVAIL: the link-local address is still in DAD
                                tokio::time::sleep(Duration::from_millis(500)).await;
                                continue;
                            }
                            warn!("ipv6 {name}: sending RA on {ifname}: {e}");
                            sched.sent(now, rnd());
                            break;
                        }
                    }
                    sched.sent(now, rnd());
                }
                r = v6rx.changed() => {
                    if r.is_err() {
                        return;
                    }
                    let (g, i) = { let s = v6rx.borrow(); (s.generation, s.lan(idx).and_then(|l| l.ifindex)) };
                    if i != Some(ifindex) {
                        break; // the interface was recreated: new socket
                    }
                    if g != generation {
                        generation = g;
                        sched.changed(Instant::now());
                    }
                }
                _ = stop.changed() => {
                    if let Some(l) = lan_now(&shared, idx) {
                        let msg = ra::encode(&build_ra(&l, interval, &domain, Instant::now(), true));
                        let _ = sock.send_to(&msg, dest).await;
                    }
                    return;
                }
            }
        }
        tokio::select! {
            _ = stop.changed() => return,
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
        }
    }
}

// ---------------------------------------------------------------- stateless DHCPv6

async fn dhcp6_task(shared: Arc<Shared>, idx: usize) {
    let name = shared.lans[idx].lan.name.clone();
    let ifname = shared.lans[idx].lan.interface.clone();
    let mut v6rx = shared.v6.subscribe();
    let mut warned = false;
    loop {
        let Some((ifindex, mac)) = lan_now(&shared, idx).and_then(|l| Some((l.ifindex?, l.mac?))) else {
            tokio::select! {
                _ = v6rx.changed() => {}
                _ = tokio::time::sleep(Duration::from_secs(3)) => {}
            }
            continue;
        };
        let sock = match dhcp6_socket(&ifname, ifindex) {
            Ok(s) => {
                warned = false;
                s
            }
            Err(e) => {
                if !warned {
                    warn!("ipv6 {name}: DHCPv6 socket on {ifname}: {e}; retrying every 5 s");
                    warned = true;
                }
                tokio::time::sleep(Duration::from_secs(5)).await;
                continue;
            }
        };
        let duid = dhcp6::duid_ll(mac);
        let mut buf = vec![0u8; 1500];
        loop {
            tokio::select! {
                r = sock.recv_from(&mut buf) => match r {
                    Ok((n, src)) => {
                        let dns = shared.router_ip6(idx);
                        let domain = shared.config().domain.clone();
                        if let Some(reply) = dhcp6::answer(&buf[..n], &duid, &dns, &domain) {
                            if let Err(e) = sock.send_to(&reply, src).await {
                                crate::debug!("ipv6 {name}: DHCPv6 reply to {src}: {e}");
                            }
                        }
                    }
                    Err(e) => {
                        warn!("ipv6 {name}: DHCPv6 socket: {e}; reopening");
                        break;
                    }
                },
                r = v6rx.changed() => {
                    if r.is_err() {
                        return;
                    }
                    if lan_now(&shared, idx).and_then(|l| l.ifindex) != Some(ifindex) {
                        break;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

// ---------------------------------------------------------------- DNS on the IPv6 addresses

type Listener = (Ipv6Addr, JoinHandle<io::Result<()>>, JoinHandle<io::Result<()>>);

async fn dns6_task(shared: Arc<Shared>, idx: usize) {
    let name = shared.lans[idx].lan.name.clone();
    let mut v6rx = shared.v6.subscribe();
    let mut running: Vec<Listener> = Vec::new();
    let mut warned: HashSet<Ipv6Addr> = HashSet::new();
    loop {
        let want: Vec<Ipv6Addr> = lan_now(&shared, idx).filter(|l| l.ifindex.is_some()).map(|l| l.plan.addrs()).unwrap_or_default();
        running.retain(|(ip, u, t)| {
            let keep = want.contains(ip) && !u.is_finished() && !t.is_finished();
            if !keep {
                u.abort();
                t.abort();
            }
            keep
        });
        let missing: Vec<Ipv6Addr> = want.iter().filter(|ip| !running.iter().any(|(r, _, _)| r == *ip)).copied().collect();
        for ip in missing {
            match dns6_sockets(ip) {
                Ok((udp, tcp)) => {
                    warned.remove(&ip);
                    let u = tokio::spawn(crate::dns::server::run_udp_on(shared.clone(), idx, Arc::new(udp)));
                    let t = tokio::spawn(crate::dns::server::run_tcp_on(shared.clone(), idx, tcp));
                    running.push((ip, u, t));
                }
                Err(e) => {
                    if warned.insert(ip) {
                        warn!("ipv6 {name}: DNS on [{ip}]:53: {e}; retrying");
                    }
                }
            }
        }
        warned.retain(|ip| want.contains(ip));
        tokio::select! {
            r = v6rx.changed() => if r.is_err() { return },
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
        }
    }
}
