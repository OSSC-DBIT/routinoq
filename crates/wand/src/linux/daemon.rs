//! The main loop: owns the rtnetlink socket and all configuration decisions. Links, DHCP threads,
//! probes and the time worker report through one channel; the loop configures addresses,
//! keeps one default route per usable WAN (the active one with the lowest metric), writes
//! resolv.conf from the active WAN and publishes /run/wand/state.json.

use super::dhcp6_thread::{self, Dhcp6Event};
use super::dhcp_thread::{self, DhcpEvent, Params};
use super::rtnl::{LinkEvent, Rtnl, watch};
use super::workers::{self, Shared, WorkerEvent};
use crate::config::{self, Config, Method, Wan};
use crate::dhcp::client::Lease;
use crate::dhcp6::client::{self as dhcp6, Binding};
use crate::failover::{Candidate, Health, Late, V6Candidate, choose_active, choose_v6_uplink, metric_for};
use crate::route::{LinkInfo, RTPROT_DHCP, RTPROT_STATIC, RouteSpec};
use crate::state::{self, Delegated6, Ipv6Summary, Status, TimeStatus, Wan6Status, WanStatus};
use crate::{error, info, resolv, warn};
use nl80211::rtnl6::{RTN_UNICAST, RTN_UNREACHABLE, RTPROT_RA, RT_SCOPE_UNIVERSE, Route6, Route6Sock};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub enum Ev {
    Link(LinkEvent),
    Dhcp(usize, DhcpEvent),
    Dhcp6(usize, Dhcp6Event),
    Worker(WorkerEvent),
}

fn link_ev(e: LinkEvent) -> Ev {
    Ev::Link(e)
}
fn worker_ev(e: WorkerEvent) -> Ev {
    Ev::Worker(e)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Installed {
    ip: Ipv4Addr,
    prefix: u8,
    route: Option<RouteSpec>,
    gw_host: Option<RouteSpec>,
}

struct WanRt {
    cfg: Wan,
    link: Option<LinkInfo>,
    dhcp: Option<dhcp_thread::Handle>,
    dhcp_state: &'static str,
    lease: Option<Lease>,
    installed: Option<Installed>,
    health: Health,
    rtt: Option<Duration>,
    late: Late,
    hint: Option<Ipv4Addr>,
    acquiring_since: Option<Instant>,
    /// When the link was claimed: a link without carrier gets a few seconds (Ethernet autoneg)
    /// before wait-online stops waiting for it, like NetworkManager's carrier-wait timeout.
    link_seen: Option<Instant>,
    v6: Wan6Rt,
}

/// One WAN's IPv6: the DHCPv6 thread and binding, and what the last route/address dump showed.
#[derive(Default)]
struct Wan6Rt {
    thread: Option<dhcp6_thread::Handle>,
    state: Option<&'static str>,
    binding: Option<Binding>,
    /// IA_NA addresses configured on the interface.
    na: Vec<Ipv6Addr>,
    /// The kernel's RA default route on this WAN.
    router: Option<Route6>,
    /// Global addresses on the interface ("address/length").
    addrs: Vec<String>,
    /// The interface index the sysctls were written for.
    sysctls_for: Option<u32>,
}

impl WanRt {
    fn ifname(&self) -> &str {
        self.link.as_ref().map_or("-", |l| l.name.as_str())
    }
    fn carrier(&self) -> bool {
        self.link.as_ref().is_some_and(LinkInfo::carrier)
    }
    fn proto(&self) -> u8 {
        if self.cfg.method == Method::Dhcp {
            RTPROT_DHCP
        } else {
            RTPROT_STATIC
        }
    }
}

struct Daemon {
    cfg: Config,
    rtnl: Rtnl,
    wans: Vec<WanRt>,
    active: Option<usize>,
    tx: Sender<Ev>,
    shared: Arc<Mutex<Shared>>,
    started: Instant,
    hostname: Option<String>,
    time: TimeStatus,
    dirty: bool,
    seed: u64,
    /// IPv6 (only with some WAN's ipv6 on).
    rtnl6: Option<Route6Sock>,
    /// The default route wand adds at the active metric via the IPv6 uplink's router.
    shadow: Option<Route6>,
    /// Unreachable routes for the delegated prefixes (RFC 7084 WPD-5).
    unreach: Vec<(Ipv6Addr, u8)>,
    v6_uplink: Option<usize>,
    duid: Option<Vec<u8>>,
    v6_warned: std::collections::HashSet<String>,
}

fn seed() -> u64 {
    let mut b = [0u8; 8];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b))
        .is_ok()
    {
        return u64::from_ne_bytes(b);
    }
    crate::sntp::unix_nanos(std::time::SystemTime::now()) as u64 ^ u64::from(std::process::id())
}

fn hint_path(name: &str) -> PathBuf {
    Path::new(config::STATE_DIR).join(format!("{name}.lease"))
}

/// The DHCPv6 binding of WAN `name`, kept for a Rebind after a restart.
fn binding_path(name: &str) -> PathBuf {
    config::state_dir().join(format!("{name}.dhcp6"))
}

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn ms(d: Duration) -> u128 {
    d.as_millis()
}

fn join_ips(v: &[Ipv4Addr]) -> String {
    if v.is_empty() {
        "-".into()
    } else {
        v.iter()
            .map(Ipv4Addr::to_string)
            .collect::<Vec<_>>()
            .join(",")
    }
}

impl Daemon {
    fn resync(&mut self) {
        match self.rtnl.links() {
            Ok(links) => {
                let present: Vec<u32> = links.iter().map(|l| l.ifindex).collect();
                for i in 0..self.wans.len() {
                    if let Some(idx) = self.wans[i].link.as_ref().map(|l| l.ifindex) {
                        if !present.contains(&idx) {
                            self.link_gone(idx);
                        }
                    }
                }
                for l in links {
                    self.link_changed(l);
                }
            }
            Err(e) => warn!("reading interfaces: {e}"),
        }
        self.check_addresses();
    }

    /// A new or changed link. Claims it for the first matching enabled WAN that has none.
    fn link_changed(&mut self, l: LinkInfo) {
        if let Some(i) = self
            .wans
            .iter()
            .position(|w| w.link.as_ref().is_some_and(|c| c.ifindex == l.ifindex))
        {
            if !self.wans[i].cfg.iface.matches(&l.name) {
                // renamed away from the pattern: undo what we configured on it, then let it go
                if let Some(p) = self.wans[i].installed.take() {
                    for r in [p.route, p.gw_host].into_iter().flatten() {
                        let _ = self.rtnl.del_route(&r);
                    }
                    let _ = self.rtnl.del_addr(l.ifindex, p.ip, p.prefix);
                }
                self.link_gone(l.ifindex);
                return;
            }
            let had = self.wans[i].carrier();
            self.wans[i].link = Some(l.clone());
            match (had, l.carrier()) {
                (false, true) => {
                    info!("wan {} ({}): carrier up", self.wans[i].cfg.name, l.name);
                    self.start(i);
                }
                (true, false) => {
                    warn!("wan {} ({}): carrier lost", self.wans[i].cfg.name, l.name);
                    self.carrier_lost(i);
                }
                _ => {}
            }
            self.dirty = true;
            return;
        }
        let Some(i) = self
            .wans
            .iter()
            .position(|w| w.cfg.enabled && w.link.is_none() && w.cfg.iface.matches(&l.name))
        else {
            return;
        };
        info!(
            "wan {}: using interface {} (index {}, {})",
            self.wans[i].cfg.name,
            l.name,
            l.ifindex,
            if l.carrier() {
                "carrier"
            } else {
                "no carrier yet"
            }
        );
        if !l.admin_up() {
            if let Err(e) = self.rtnl.set_up(l.ifindex) {
                warn!("wan {}: setting {} up: {e}", self.wans[i].cfg.name, l.name);
            }
        }
        let carrier = l.carrier();
        self.wans[i].link = Some(l);
        self.wans[i].link_seen = Some(Instant::now());
        self.sysctls6(i);
        if carrier {
            self.start(i);
        }
        self.dirty = true;
    }

    /// IPv6 sysctls for WAN `i`'s interface (once per interface index).
    fn sysctls6(&mut self, i: usize) {
        let Some(l) = self.wans[i].link.clone() else { return };
        if !self.wans[i].cfg.ipv6 || self.wans[i].v6.sysctls_for == Some(l.ifindex) {
            return;
        }
        let list = crate::ipv6::sysctls(&l.name, self.cfg.ipv6.slaac, self.wans[i].cfg.metric);
        let errs = crate::ipv6::apply_sysctls(Path::new("/proc/sys"), &list);
        if errs.is_empty() {
            info!("wan {} ({}): IPv6 on (accept_ra 2{})", self.wans[i].cfg.name, l.name, if self.cfg.ipv6.slaac { ", SLAAC" } else { "" });
        } else {
            warn!("wan {} ({}): IPv6 sysctls: {}", self.wans[i].cfg.name, l.name, errs.join("; "));
        }
        self.wans[i].v6.sysctls_for = Some(l.ifindex);
    }

    fn link_gone(&mut self, ifindex: u32) {
        let Some(i) = self
            .wans
            .iter()
            .position(|w| w.link.as_ref().is_some_and(|l| l.ifindex == ifindex))
        else {
            return;
        };
        warn!(
            "wan {} ({}): interface gone",
            self.wans[i].cfg.name,
            self.wans[i].ifname()
        );
        if let Some(h) = self.wans[i].dhcp.take() {
            h.stop(false);
        }
        if let Some(h) = self.wans[i].v6.thread.take() {
            h.stop(false);
        }
        if self.shadow.is_some_and(|r| r.ifindex == Some(ifindex)) {
            self.shadow = None; // removed with the interface
        }
        let w = &mut self.wans[i];
        w.v6.state = None;
        w.v6.na.clear();
        w.v6.router = None;
        w.v6.addrs.clear();
        w.v6.sysctls_for = None;
        w.link = None;
        w.lease = None;
        w.installed = None; // the kernel removed its addresses and routes with it
        w.dhcp_state = "-";
        w.acquiring_since = None;
        w.link_seen = None;
        self.reconcile();
    }

    fn carrier_lost(&mut self, i: usize) {
        if let Some(h) = self.wans[i].dhcp.take() {
            h.stop(false);
        }
        // IPv6: keep the binding (a Rebind asks for it again when the carrier returns)
        if let Some(h) = self.wans[i].v6.thread.take() {
            h.stop(false);
        }
        self.wans[i].v6.state = None;
        // Keep the address (sessions survive a brief USB re-enumeration) but stop routing via it;
        // when carrier returns, INIT-REBOOT asks for the same address again.
        if let Some(l) = &self.wans[i].lease {
            self.wans[i].hint = Some(l.ip);
        }
        self.wans[i].lease = None;
        self.wans[i].dhcp_state = "-";
        self.reconcile();
    }

    /// The DUID: generated once (DUID-LLT from this WAN's MAC) and kept in the state directory.
    fn duid(&mut self, mac: [u8; 6]) -> Vec<u8> {
        if let Some(d) = &self.duid {
            return d.clone();
        }
        let path = config::state_dir().join("dhcp6-duid");
        let loaded = std::fs::read_to_string(&path).ok().and_then(|t| {
            let t = t.trim();
            (t.len() % 2 == 0 && (8..=260).contains(&t.len()))
                .then(|| (0..t.len()).step_by(2).map(|i| u8::from_str_radix(&t[i..i + 2], 16).ok()).collect::<Option<Vec<u8>>>())
                .flatten()
        });
        let d = loaded.unwrap_or_else(|| {
            let d = dhcp6::duid_llt(mac, unix_now());
            let hex: String = d.iter().map(|b| format!("{b:02x}")).collect();
            if let Err(e) = resolv::write_atomic(&path, &format!("{hex}\n")) {
                warn!("dhcp6: saving the DUID to {}: {e} (a new one at every start)", path.display());
            }
            d
        });
        self.duid = Some(d.clone());
        d
    }

    /// Carrier is up (IPv6 part): the DHCPv6 client (or just the Router Solicitations).
    fn start6(&mut self, i: usize) {
        let Some(link) = self.wans[i].link.clone() else { return };
        if !self.wans[i].cfg.ipv6 || self.wans[i].v6.thread.is_some() {
            return;
        }
        let Some(mac) = link.mac else { return };
        let name = self.wans[i].cfg.name.clone();
        let hint = self.wans[i].v6.binding.clone().or_else(|| {
            let t = std::fs::read_to_string(binding_path(&name)).ok()?;
            crate::ipv6::load_binding(&t, Instant::now(), unix_now())
        });
        if let Some(b) = &hint {
            let p: Vec<String> = b.prefixes.iter().map(|l| format!("{}/{}", l.addr, l.len)).collect();
            info!("wan {name} ({}): DHCPv6 asks for {} again (Rebind)", link.name, if p.is_empty() { "its address".into() } else { p.join(", ") });
        }
        let ip6 = self.cfg.ipv6.clone();
        self.seed = self.seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        let p = dhcp6_thread::Params {
            ifname: link.name.clone(),
            ifindex: link.ifindex,
            mac,
            duid: self.duid(mac),
            iaid: dhcp6::iaid(&name),
            opts: dhcp6::Options { pd: true, hint_len: ip6.prefix_hint, na: ip6.ia_na, rapid_commit: ip6.rapid_commit },
            dhcpv6: ip6.dhcpv6,
            hint,
            seed: self.seed,
        };
        match dhcp6_thread::spawn(p, self.tx.clone(), move |e| Ev::Dhcp6(i, e)) {
            Ok(h) => self.wans[i].v6.thread = Some(h),
            Err(e) => error!("wan {name}: starting DHCPv6: {e}"),
        }
    }

    /// Carrier is up: acquire (DHCP) or apply (static).
    fn start(&mut self, i: usize) {
        self.start6(i);
        let Some(link) = self.wans[i].link.clone() else {
            return;
        };
        self.wans[i].acquiring_since = Some(Instant::now());
        match self.wans[i].cfg.method.clone() {
            Method::Static {
                address,
                prefix,
                gateway,
                dns,
            } => {
                let now = Instant::now();
                let lease = Lease {
                    ip: address,
                    prefix,
                    gateway,
                    dns,
                    ntp: vec![],
                    domain: None,
                    mtu: None,
                    server: Ipv4Addr::UNSPECIFIED,
                    secs: u32::MAX,
                    t1: u32::MAX,
                    t2: u32::MAX,
                    acquired: now,
                };
                self.apply_lease(i, lease, Duration::ZERO, false);
            }
            Method::Dhcp => {
                if self.wans[i].dhcp.is_some() {
                    return;
                }
                let Some(mac) = link.mac else {
                    warn!(
                        "wan {} ({}): no MAC address; cannot run DHCP",
                        self.wans[i].cfg.name, link.name
                    );
                    return;
                };
                let hint = self.wans[i]
                    .hint
                    .or_else(|| self.existing_addr(link.ifindex))
                    .or_else(|| {
                        std::fs::read_to_string(hint_path(&self.wans[i].cfg.name))
                            .ok()
                            .and_then(|t| t.trim().parse().ok())
                    });
                self.seed = self
                    .seed
                    .wrapping_mul(6_364_136_223_846_793_005)
                    .wrapping_add(1_442_695_040_888_963_407);
                let p = Params {
                    ifname: link.name.clone(),
                    ifindex: link.ifindex,
                    mac,
                    hostname: self.hostname.clone(),
                    hint,
                    seed: self.seed,
                };
                match dhcp_thread::spawn(p, self.tx.clone(), move |e| Ev::Dhcp(i, e)) {
                    Ok(h) => self.wans[i].dhcp = Some(h),
                    Err(e) => error!("wan {}: starting DHCP: {e}", self.wans[i].cfg.name),
                }
            }
        }
    }

    fn existing_addr(&mut self, ifindex: u32) -> Option<Ipv4Addr> {
        self.rtnl
            .addrs()
            .ok()?
            .into_iter()
            .find(|a| a.ifindex == ifindex && !a.ip.is_link_local())
            .map(|a| a.ip)
    }

    /// Remove IPv4 addresses on `ifindex` other than `keep` (e.g. NetworkManager's old lease).
    fn remove_foreign_addrs(&mut self, name: &str, ifindex: u32, keep: Ipv4Addr) {
        let Ok(addrs) = self.rtnl.addrs() else { return };
        for a in addrs
            .iter()
            .filter(|a| a.ifindex == ifindex && a.ip != keep)
        {
            match self.rtnl.del_addr(ifindex, a.ip, a.prefix) {
                Ok(()) => info!("wan {name}: removed old address {}/{}", a.ip, a.prefix),
                Err(e) => warn!(
                    "wan {name}: removing old address {}/{}: {e}",
                    a.ip, a.prefix
                ),
            }
        }
    }

    fn apply_lease(&mut self, i: usize, lease: Lease, took: Duration, renewed: bool) {
        let Some(link) = self.wans[i].link.clone() else {
            return;
        };
        let name = self.wans[i].cfg.name.clone();
        let prev = self.wans[i].installed;
        if let Some(p) = prev {
            if p.ip != lease.ip || p.prefix != lease.prefix {
                if let Some(r) = p.route {
                    let _ = self.rtnl.del_route(&r);
                }
                if let Err(e) = self.rtnl.del_addr(link.ifindex, p.ip, p.prefix) {
                    warn!(
                        "wan {name}: removing old address {}/{}: {e}",
                        p.ip, p.prefix
                    );
                }
                self.wans[i].installed = None;
            }
        }
        if let Err(e) = self.rtnl.add_addr(link.ifindex, lease.ip, lease.prefix) {
            error!(
                "wan {name} ({}): adding {}/{}: {e}",
                link.name, lease.ip, lease.prefix
            );
            return;
        }
        if self.wans[i].installed.is_none() {
            self.wans[i].installed = Some(Installed {
                ip: lease.ip,
                prefix: lease.prefix,
                route: None,
                gw_host: None,
            });
            self.remove_foreign_addrs(&name, link.ifindex, lease.ip);
        }
        if let (true, Some(m), Some(cur)) = (self.wans[i].cfg.apply_mtu, lease.mtu, link.mtu) {
            let m = u32::from(m);
            if (576..cur).contains(&m) {
                match self.rtnl.set_mtu(link.ifindex, m) {
                    Ok(()) => info!("wan {name} ({}): MTU {cur} -> {m} (from DHCP)", link.name),
                    Err(e) => warn!("wan {name}: MTU {m}: {e}"),
                }
            }
        }
        let same_ip = prev.is_some_and(|p| p.ip == lease.ip);
        let w = &mut self.wans[i];
        w.hint = Some(lease.ip);
        if !renewed {
            w.health = Health::default();
            w.late = Late::default();
        }
        w.acquiring_since = None;
        w.lease = Some(lease.clone());
        let _ = resolv::write_atomic(&hint_path(&name), &format!("{}\n", lease.ip));
        self.reconcile();
        let active = self.active == Some(i);
        if renewed && same_ip {
            crate::debug!(
                "wan {name}: lease on {} renewed for {}s",
                lease.ip,
                lease.secs
            );
            return;
        }
        info!(
            "wan {name} ({}): lease {}/{} gw {} dns {} in {} ms{}",
            link.name,
            lease.ip,
            lease.prefix,
            lease.gateway.map_or("-".into(), |g| g.to_string()),
            join_ips(&lease.dns),
            ms(took),
            if active { "; active" } else { "; backup" }
        );
    }

    fn lose_lease(&mut self, i: usize, reason: &str) {
        let name = self.wans[i].cfg.name.clone();
        warn!("wan {name} ({}): {reason}", self.wans[i].ifname());
        if let (Some(p), Some(idx)) = (
            self.wans[i].installed.take(),
            self.wans[i].link.as_ref().map(|l| l.ifindex),
        ) {
            for r in [p.route, p.gw_host].into_iter().flatten() {
                let _ = self.rtnl.del_route(&r);
            }
            if let Err(e) = self.rtnl.del_addr(idx, p.ip, p.prefix) {
                warn!("wan {name}: removing {}/{}: {e}", p.ip, p.prefix);
            }
        }
        self.wans[i].lease = None;
        self.wans[i].acquiring_since = Some(Instant::now());
        self.reconcile();
    }

    /// Install `spec`; a gateway outside the leased subnet first gets an on-link host route.
    fn install_route(&mut self, i: usize, spec: RouteSpec) -> bool {
        match self.rtnl.replace_route(&spec) {
            Ok(()) => true,
            Err(e) if e.raw_os_error() == Some(libc::ENETUNREACH) => {
                let Some(gw) = spec.gateway else { return false };
                let host = RouteSpec::host_on_link(spec.ifindex, gw, spec.metric, spec.proto);
                if let Err(e) = self
                    .rtnl
                    .replace_route(&host)
                    .and_then(|()| self.rtnl.replace_route(&spec))
                {
                    warn!(
                        "wan {}: route via {gw} (off-subnet gateway): {e}",
                        self.wans[i].cfg.name
                    );
                    return false;
                }
                if let Some(inst) = &mut self.wans[i].installed {
                    inst.gw_host = Some(host);
                }
                true
            }
            Err(e) => {
                warn!(
                    "wan {}: default route via {:?}: {e}",
                    self.wans[i].cfg.name, spec.gateway
                );
                false
            }
        }
    }

    /// Remove default routes on `ifindex` that are not `keep` (e.g. NetworkManager's leftovers).
    fn remove_foreign_defaults(&mut self, ifindex: u32, keep: &RouteSpec) {
        let Ok(routes) = self.rtnl.routes() else {
            return;
        };
        for r in routes
            .iter()
            .filter(|r| r.is_default_v4() && r.ifindex == Some(ifindex))
        {
            if r.metric == keep.metric && r.gateway == keep.gateway {
                continue;
            }
            if let Some(spec) = r.to_spec() {
                if self.rtnl.del_route(&spec).is_ok() {
                    info!(
                        "removed old default route via {:?} metric {} on index {ifindex}",
                        r.gateway, r.metric
                    );
                }
            }
        }
    }

    /// Choose the active WAN, set route metrics, write resolv.conf, update the workers.
    fn reconcile(&mut self) {
        let probes = !self.cfg.failover.probes.is_empty();
        let cands: Vec<Candidate> = self
            .wans
            .iter()
            .map(|w| Candidate {
                usable: w.link.is_some() && w.lease.as_ref().is_some_and(|l| l.gateway.is_some()),
                carrier: w.carrier(),
                healthy: !probes || w.health.up,
            })
            .collect();
        let active = choose_active(&cands);
        for i in 0..self.wans.len() {
            let want = match (
                cands[i].usable && cands[i].carrier,
                &self.wans[i].lease,
                &self.wans[i].link,
            ) {
                (true, Some(l), Some(link)) => l.gateway.map(|gw| {
                    let m = metric_for(
                        i,
                        active,
                        self.wans[i].cfg.metric,
                        self.cfg.failover.active_metric,
                    );
                    RouteSpec::default_via(link.ifindex, gw, m, self.wans[i].proto(), Some(l.ip))
                }),
                _ => None,
            };
            let have = self.wans[i].installed.and_then(|x| x.route);
            if want == have {
                continue;
            }
            if let Some(w) = want {
                if self.install_route(i, w) {
                    if let Some(old) =
                        have.filter(|o| o.metric != w.metric || o.gateway != w.gateway)
                    {
                        let _ = self.rtnl.del_route(&old);
                    }
                    if let Some(inst) = &mut self.wans[i].installed {
                        inst.route = Some(w);
                    }
                    self.remove_foreign_defaults(w.ifindex, &w);
                }
            } else if let Some(old) = have {
                let _ = self.rtnl.del_route(&old);
                if let Some(inst) = &mut self.wans[i].installed {
                    inst.route = None;
                }
            }
        }
        if active != self.active {
            match active {
                Some(i) => {
                    let w = &self.wans[i];
                    info!(
                        "active WAN: {} ({} via {}){}",
                        w.cfg.name,
                        w.ifname(),
                        w.lease
                            .as_ref()
                            .and_then(|l| l.gateway)
                            .map_or("-".into(), |g| g.to_string()),
                        self.active
                            .map(|p| format!(", was {}", self.wans[p].cfg.name))
                            .unwrap_or_default()
                    );
                }
                None => warn!("no WAN is usable"),
            }
            self.active = active;
        }
        self.reconcile6();
        self.write_resolv();
        {
            let mut sh = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            sh.online = active.is_some();
            sh.dhcp_ntp = active
                .and_then(|i| self.wans[i].lease.as_ref())
                .map(|l| l.ntp.clone())
                .unwrap_or_default();
            sh.probe = self
                .wans
                .iter()
                .enumerate()
                .filter(|(_, w)| w.carrier() && w.lease.is_some())
                .map(|(i, w)| (i, w.ifname().to_string()))
                .collect();
        }
        self.dirty = true;
    }

    fn write_resolv(&mut self) {
        if !self.cfg.dns.write {
            return;
        }
        let Some(i) = self.active else { return }; // keep the last file rather than leave no DNS
        let w = &self.wans[i];
        let Some(l) = &w.lease else { return };
        let search: Vec<String> = if self.cfg.dns.search.is_empty() {
            l.domain.iter().cloned().collect()
        } else {
            self.cfg.dns.search.clone()
        };
        let v6: Vec<(Ipv6Addr, String)> = self
            .v6_uplink
            .and_then(|u| Some((self.wans[u].v6.binding.as_ref()?, self.wans[u].ifname().to_string())))
            .map(|(b, ifname)| b.dns.iter().map(|d| (*d, ifname.clone())).collect())
            .unwrap_or_default();
        let text = resolv::render6(&w.cfg.name, &l.dns, &v6, &self.cfg.dns.extra, &search);
        match resolv::write_atomic(&self.cfg.dns.resolv_conf, &text) {
            Ok(true) => info!(
                "dns: {} now lists {} (from {})",
                self.cfg.dns.resolv_conf.display(),
                join_ips(&l.dns),
                w.cfg.name
            ),
            Ok(false) => {}
            Err(e) => error!("dns: writing {}: {e}", self.cfg.dns.resolv_conf.display()),
        }
    }

    fn any_v6(&self) -> bool {
        self.wans.iter().any(|w| w.cfg.ipv6)
    }

    fn warn6(&mut self, key: &str, msg: String) {
        if self.v6_warned.insert(key.to_string()) {
            warn!("{msg}");
        }
    }

    fn sock6(&mut self) -> Option<&mut Route6Sock> {
        if self.rtnl6.is_none() {
            match Route6Sock::open() {
                Ok(s) => self.rtnl6 = Some(s),
                Err(e) => {
                    self.warn6("open", format!("ipv6: rtnetlink: {e}"));
                    return None;
                }
            }
        }
        self.rtnl6.as_mut()
    }

    /// A DHCPv6 binding arrived (new, renewed, changed): IA_NA addresses, the binding file.
    fn apply_binding(&mut self, i: usize, b: Binding, took: Duration, renewed: bool) {
        let name = self.wans[i].cfg.name.clone();
        let ifname = self.wans[i].ifname().to_string();
        let ifindex = self.wans[i].link.as_ref().map(|l| l.ifindex);
        let now = Instant::now();
        let old: Vec<String> = self.wans[i].v6.binding.iter().flat_map(|b| &b.prefixes).map(|l| format!("{}/{}", l.addr, l.len)).collect();
        let new: Vec<String> = b.prefixes.iter().map(|l| format!("{}/{}", l.addr, l.len)).collect();
        if old != new || !renewed {
            let dns: Vec<String> = b.dns.iter().map(Ipv6Addr::to_string).collect();
            info!(
                "wan {name} ({ifname}): DHCPv6 {} prefix {}{} dns {} in {} ms",
                if renewed { "now" } else { "delegated" },
                if new.is_empty() { "none".into() } else { new.join(", ") },
                if b.addrs.is_empty() { String::new() } else { format!(", address {}", b.addrs.iter().map(|a| a.addr.to_string()).collect::<Vec<_>>().join(",")) },
                if dns.is_empty() { "-".into() } else { dns.join(",") },
                ms(took)
            );
        }
        if let Some(idx) = ifindex {
            let want: Vec<Ipv6Addr> = b.addrs.iter().map(|a| a.addr).collect();
            let stale: Vec<Ipv6Addr> = self.wans[i].v6.na.iter().filter(|a| !want.contains(a)).copied().collect();
            for a in b.addrs.clone() {
                let (pl, vl) = a.left(now);
                let r = self.sock6().map(|s| s.add_addr(idx, a.addr, 128, nl80211::rtnl6::IFA_F_NODAD, pl, vl, None));
                if let Some(Err(e)) = r {
                    warn!("wan {name}: adding {}/128: {e}", a.addr);
                }
            }
            for a in stale {
                if let Some(s) = self.sock6() {
                    let _ = s.del_addr(idx, a, 128);
                }
            }
            self.wans[i].v6.na = want;
        }
        let _ = resolv::write_atomic(&binding_path(&name), &crate::ipv6::save_binding(&b, now, unix_now()));
        self.wans[i].v6.binding = Some(b);
        self.reconcile6();
        self.write_resolv();
        self.dirty = true;
    }

    fn lose_binding(&mut self, i: usize, why: &str) {
        let name = self.wans[i].cfg.name.clone();
        warn!("wan {name} ({}): DHCPv6: {why}", self.wans[i].ifname());
        if let Some(idx) = self.wans[i].link.as_ref().map(|l| l.ifindex) {
            for a in std::mem::take(&mut self.wans[i].v6.na) {
                if let Some(s) = self.sock6() {
                    let _ = s.del_addr(idx, a, 128);
                }
            }
        }
        self.wans[i].v6.binding = None;
        let _ = std::fs::remove_file(binding_path(&name));
        self.reconcile6();
        self.write_resolv();
        self.dirty = true;
    }

    /// IPv6 routes: the kernel's RA default routes per WAN, the IPv6 uplink, the shadow default
    /// route at the active metric through it, and unreachable routes for every delegated prefix.
    fn reconcile6(&mut self) {
        if !self.any_v6() {
            return;
        }
        let (routes, addrs) = match self.sock6().map(|s| (s.routes(), s.addrs())) {
            Some((Ok(r), Ok(a))) => (r, a),
            Some((Err(e), _)) | Some((_, Err(e))) => {
                self.rtnl6 = None;
                self.warn6("dump", format!("ipv6: reading routes and addresses: {e}"));
                return;
            }
            None => return,
        };
        self.v6_warned.remove("dump");
        let active_metric = self.cfg.failover.active_metric;
        let now = Instant::now();
        // a shadow route left by an earlier run: adopt it (it is replaced or removed below)
        if self.shadow.is_none() {
            self.shadow = routes.iter().find(|r| r.is_default() && r.proto == RTPROT_RA && r.metric == active_metric && r.kind == RTN_UNICAST).copied();
        }
        for w in self.wans.iter_mut() {
            let idx = w.link.as_ref().map(|l| l.ifindex);
            w.v6.router = routes
                .iter()
                .filter(|r| r.is_default() && r.kind == RTN_UNICAST && r.proto == RTPROT_RA && r.gateway.is_some() && r.ifindex == idx && idx.is_some())
                .filter(|r| r.metric != active_metric)
                .min_by_key(|r| match r.pref {
                    Some(1) => 0, // high
                    Some(3) => 2, // low
                    _ => 1,
                })
                .copied();
            w.v6.addrs = addrs
                .iter()
                .filter(|a| Some(a.ifindex) == idx && a.scope == RT_SCOPE_UNIVERSE && !a.is_link_local() && !a.tentative())
                .map(|a| format!("{}/{}", a.ip, a.prefix))
                .collect();
            if let Some(b) = &mut w.v6.binding {
                let n = b.prefixes.len() + b.addrs.len();
                b.prefixes.retain(|l| l.valid_until().is_none_or(|t| t > now));
                b.addrs.retain(|l| l.valid_until().is_none_or(|t| t > now));
                if n != b.prefixes.len() + b.addrs.len() && b.is_empty() {
                    w.v6.binding = None;
                }
            }
        }
        let cands: Vec<V6Candidate> = self
            .wans
            .iter()
            .map(|w| {
                let has_pd = w.v6.binding.as_ref().is_some_and(|b| !b.prefixes.is_empty());
                V6Candidate { carrier: w.cfg.ipv6 && w.carrier(), has_v6: w.cfg.ipv6 && (has_pd || w.v6.router.is_some()), has_pd: w.cfg.ipv6 && has_pd }
            })
            .collect();
        let uplink = choose_v6_uplink(self.active, &cands, self.v6_uplink);
        if uplink != self.v6_uplink {
            match uplink {
                Some(u) => {
                    let w = &self.wans[u];
                    let pd: Vec<String> = w.v6.binding.iter().flat_map(|b| &b.prefixes).map(|l| format!("{}/{}", l.addr, l.len)).collect();
                    info!(
                        "ipv6: uplink {} ({}): {}{}",
                        w.cfg.name,
                        w.ifname(),
                        if pd.is_empty() { "no delegated prefix (LANs use their ULA)".into() } else { format!("LANs use {}", pd.join(", ")) },
                        w.v6.router.and_then(|r| r.gateway).map(|g| format!(", default router {g}")).unwrap_or_default()
                    );
                }
                None => warn!("ipv6: no WAN has IPv6 now"),
            }
            self.v6_uplink = uplink;
            self.dirty = true;
        }
        // the shadow default route
        let want = uplink.and_then(|u| self.wans[u].v6.router).and_then(|r| {
            Some(Route6::default_via(r.gateway?, r.ifindex?, active_metric, RTPROT_RA, r.expires))
        });
        let have = self.shadow;
        let same_path = |a: &Route6, b: &Route6| a.gateway == b.gateway && a.ifindex == b.ifindex;
        match (want, have) {
            (Some(w), Some(h)) if same_path(&w, &h) => {
                let drift = w.expires.unwrap_or(0).abs_diff(routes.iter().find(|r| r.is_default() && r.metric == active_metric && same_path(r, &h)).and_then(|r| r.expires).unwrap_or(0));
                let missing = !routes.iter().any(|r| r.is_default() && r.metric == active_metric && same_path(r, &h));
                if missing || drift > 30 {
                    self.add_shadow(w);
                }
            }
            (Some(w), h) => {
                if let Some(h) = h {
                    if let Some(s) = self.sock6() {
                        let _ = s.del_route(&h);
                    }
                }
                self.add_shadow(w);
            }
            (None, Some(h)) => {
                if let Some(s) = self.sock6() {
                    let _ = s.del_route(&h);
                }
                self.shadow = None;
                self.dirty = true;
            }
            (None, None) => {}
        }
        // unreachable routes for the delegated prefixes we hold
        let want_u: Vec<(Ipv6Addr, u8)> = {
            let mut v: Vec<(Ipv6Addr, u8)> = self.wans.iter().filter_map(|w| w.v6.binding.as_ref()).flat_map(|b| b.prefixes.iter().map(|l| (l.addr, l.len))).collect();
            v.sort();
            v.dedup();
            v
        };
        let have_u: Vec<Route6> = routes.iter().filter(|r| r.kind == RTN_UNREACHABLE && r.proto == RTPROT_DHCP).copied().collect();
        for (a, l) in &want_u {
            if !have_u.iter().any(|r| r.dst == *a && r.dst_len == *l) {
                if let Some(Err(e)) = self.sock6().map(|s| s.replace_route(&Route6::unreachable(*a, *l, 1024, RTPROT_DHCP))) {
                    self.warn6(&format!("unreach {a}"), format!("ipv6: unreachable route for {a}/{l}: {e}"));
                }
            }
        }
        for r in have_u.iter().filter(|r| !want_u.contains(&(r.dst, r.dst_len))) {
            if let Some(s) = self.sock6() {
                let _ = s.del_route(r);
            }
        }
        self.unreach = want_u;
    }

    /// At stop: unreachable routes of prefixes no longer held; the shadow route unless `keep`.
    fn reconcile6_prune(&mut self, keep: bool) {
        let Some(Ok(routes)) = self.sock6().map(|s| s.routes()) else { return };
        let held: Vec<(Ipv6Addr, u8)> = self.wans.iter().filter_map(|w| w.v6.binding.as_ref()).flat_map(|b| b.prefixes.iter().map(|l| (l.addr, l.len))).collect();
        for r in routes.iter().filter(|r| r.kind == RTN_UNREACHABLE && r.proto == RTPROT_DHCP && !held.contains(&(r.dst, r.dst_len))) {
            if let Some(s) = self.sock6() {
                let _ = s.del_route(r);
            }
        }
        if !keep {
            if let Some(h) = self.shadow.take() {
                if let Some(s) = self.sock6() {
                    let _ = s.del_route(&h);
                }
            }
        }
    }

    fn add_shadow(&mut self, r: Route6) {
        let name = self.v6_uplink.map(|u| self.wans[u].cfg.name.clone()).unwrap_or_default();
        match self.sock6().map(|s| s.replace_route(&r)) {
            Some(Ok(())) => {
                if self.shadow.is_none_or(|h| h.gateway != r.gateway || h.ifindex != r.ifindex) {
                    info!("ipv6: default route via {} (wan {name}) metric {}", r.gateway.map_or("-".into(), |g| g.to_string()), r.metric);
                }
                self.shadow = Some(r);
                self.dirty = true;
            }
            Some(Err(e)) => self.warn6("shadow", format!("ipv6: default route via {:?}: {e}", r.gateway)),
            None => {}
        }
    }

    fn status6(&self, w: &WanRt, now: Instant) -> Option<Wan6Status> {
        if !w.cfg.ipv6 {
            return None;
        }
        let b = w.v6.binding.as_ref();
        Some(Wan6Status {
            dhcp6: w.v6.state.map(str::to_string),
            addresses: w.v6.addrs.clone(),
            delegated: b.map(|b| delegated6(b, now)).unwrap_or_default(),
            dns: b.map(|b| b.dns.iter().map(Ipv6Addr::to_string).collect()).unwrap_or_default(),
            domains: b.map(|b| b.domains.clone()).unwrap_or_default(),
            router: w.v6.router.and_then(|r| r.gateway).map(|g| g.to_string()),
            router_left_s: w.v6.router.and_then(|r| r.expires),
        })
    }

    /// Someone removed one of our addresses (or an event was lost): put it back.
    fn check_addresses(&mut self) {
        let Ok(addrs) = self.rtnl.addrs() else { return };
        for i in 0..self.wans.len() {
            let (Some(inst), Some(link)) = (self.wans[i].installed, self.wans[i].link.clone())
            else {
                continue;
            };
            if !addrs
                .iter()
                .any(|a| a.ifindex == link.ifindex && a.ip == inst.ip)
            {
                warn!(
                    "wan {}: {}/{} disappeared from {}; adding it back",
                    self.wans[i].cfg.name, inst.ip, inst.prefix, link.name
                );
                let _ = self.rtnl.add_addr(link.ifindex, inst.ip, inst.prefix);
                if let Some(r) = inst.route {
                    let _ = self.install_route(i, r);
                }
            }
        }
    }

    fn handle(&mut self, ev: Ev) {
        match ev {
            Ev::Link(LinkEvent::New(l)) => self.link_changed(l),
            Ev::Link(LinkEvent::Gone { ifindex }) => self.link_gone(ifindex),
            Ev::Link(LinkEvent::AddrChanged) => self.check_addresses(),
            Ev::Link(LinkEvent::V6 { ifindex }) => {
                if ifindex.is_some_and(|i| self.wans.iter().any(|w| w.link.as_ref().is_some_and(|l| l.ifindex == i))) {
                    self.reconcile6();
                }
            }
            Ev::Dhcp6(i, Dhcp6Event::State(s)) => {
                self.wans[i].v6.state = Some(s);
                self.dirty = true;
            }
            Ev::Dhcp6(i, Dhcp6Event::Bound { binding, took, renewed }) => self.apply_binding(i, binding, took, renewed),
            Ev::Dhcp6(i, Dhcp6Event::Lost(why)) => self.lose_binding(i, &why),
            Ev::Link(LinkEvent::Resync) => self.resync(),
            Ev::Dhcp(i, DhcpEvent::State(s)) => {
                self.wans[i].dhcp_state = s;
                self.dirty = true;
            }
            Ev::Dhcp(
                i,
                DhcpEvent::Bound {
                    lease,
                    took,
                    renewed,
                },
            ) => self.apply_lease(i, lease, took, renewed),
            Ev::Dhcp(i, DhcpEvent::Lost(why)) => self.lose_lease(i, &why),
            Ev::Worker(WorkerEvent::Probe { wan, rtt }) => {
                let f = &self.cfg.failover;
                let (down, up) = (f.failures_down, f.successes_up);
                let w = &mut self.wans[wan];
                if w.lease.is_none() {
                    return;
                }
                w.rtt = rtt;
                let changed = w.health.record(rtt.is_some(), down, up);
                w.late.record(rtt.is_some(), w.health.up, down);
                if let Some(now_up) = changed {
                    if now_up {
                        info!("wan {} ({}): probes answer again", w.cfg.name, w.ifname());
                    } else {
                        warn!(
                            "wan {} ({}): {} probe rounds failed; treating it as down{}",
                            w.cfg.name,
                            w.ifname(),
                            w.health.failures(),
                            w.late.rtt().map(|d| format!(" (slow, not dead: a ping was answered after {:.1} s)", d.as_secs_f64())).unwrap_or_default()
                        );
                    }
                    self.reconcile();
                }
                self.dirty = true;
            }
            Ev::Worker(WorkerEvent::Late { wan, rtt }) => {
                let w = &mut self.wans[wan];
                if w.lease.is_none() {
                    return;
                }
                if !w.health.up && w.late.rtt().is_none() {
                    info!(
                        "wan {} ({}): slow, not dead: a ping was answered after {:.1} s",
                        w.cfg.name,
                        w.ifname(),
                        rtt.as_secs_f64()
                    );
                }
                w.late.answer(rtt);
                self.dirty = true;
            }
            Ev::Worker(WorkerEvent::Time {
                server,
                offset_ns,
                delay_ns,
                stepped,
            }) => {
                let off_ms = offset_ns as f64 / 1e6;
                if stepped || !self.time.synced {
                    info!(
                        "time: synced with {server}, offset {off_ms:+.1} ms, delay {:.1} ms{}",
                        delay_ns as f64 / 1e6,
                        if stepped { "; clock stepped" } else { "" }
                    );
                }
                self.time = TimeStatus {
                    enabled: true,
                    synced: true,
                    server: Some(server),
                    offset_ms: Some(off_ms),
                    stepped,
                };
                self.dirty = true;
            }
            Ev::Worker(WorkerEvent::TimeFailed(why)) => {
                if !self.time.synced {
                    warn!("time: no server answered ({why}); retrying");
                }
            }
        }
    }

    fn status(&self) -> Status {
        let now = Instant::now();
        let pending = self.wans.iter().any(|w| {
            let acquiring = w.carrier()
                && w.lease.is_none()
                && w.acquiring_since
                    .is_some_and(|t| now.duration_since(t) < Duration::from_secs(20));
            let carrier_wait = w.link.is_some()
                && !w.carrier()
                && w.link_seen
                    .is_some_and(|t| now.duration_since(t) < Duration::from_secs(5));
            w.cfg.enabled && (acquiring || carrier_wait)
        });
        Status {
            pid: std::process::id(),
            uptime_s: now.duration_since(self.started).as_secs(),
            active: self.active.map(|i| self.wans[i].cfg.name.clone()),
            pending,
            wans: self
                .wans
                .iter()
                .enumerate()
                .map(|(i, w)| {
                    let st = if !w.cfg.enabled {
                        "disabled"
                    } else if w.link.is_none() {
                        "no-link"
                    } else if !w.carrier() {
                        "no-carrier"
                    } else if w.lease.is_some() {
                        "bound"
                    } else {
                        "acquiring"
                    };
                    let l = w.lease.as_ref();
                    WanStatus {
                        name: w.cfg.name.clone(),
                        interface: w.link.as_ref().map(|l| l.name.clone()),
                        method: if w.cfg.method == Method::Dhcp {
                            "dhcp".into()
                        } else {
                            "static".into()
                        },
                        state: st.into(),
                        dhcp: (w.cfg.method == Method::Dhcp && w.link.is_some())
                            .then(|| w.dhcp_state.to_string()),
                        address: l.map(|l| format!("{}/{}", l.ip, l.prefix)),
                        gateway: l.and_then(|l| l.gateway).map(|g| g.to_string()),
                        dns: l
                            .map(|l| l.dns.iter().map(Ipv4Addr::to_string).collect())
                            .unwrap_or_default(),
                        domain: l.and_then(|l| l.domain.clone()),
                        lease_s: l.filter(|l| !l.infinite()).map(|l| l.secs),
                        lease_left_s: l.and_then(|l| l.left(now)).map(|d| d.as_secs()),
                        healthy: w.health.up,
                        probe_failures: w.health.failures(),
                        probe_rtt_ms: w.rtt.map(|d| d.as_secs_f64() * 1000.0),
                        late_rtt_ms: w.late.rtt().filter(|_| !w.health.up).map(|d| (d.as_secs_f64() * 1000.0).round()),
                        metric: w.installed.and_then(|x| x.route).map(|r| r.metric),
                        active: self.active == Some(i),
                        ipv6: self.status6(w, now),
                    }
                })
                .collect(),
            time: self.time.clone(),
            ipv6: self.any_v6().then(|| {
                let up = self.v6_uplink.map(|u| &self.wans[u]);
                let b = up.and_then(|w| w.v6.binding.as_ref());
                Ipv6Summary {
                    uplink: up.map(|w| w.cfg.name.clone()),
                    delegated: b.map(|b| delegated6(b, now)).unwrap_or_default(),
                    default_route: self.wans.iter().any(|w| w.v6.router.is_some()),
                    dns: b.map(|b| b.dns.iter().map(Ipv6Addr::to_string).collect()).unwrap_or_default(),
                }
            }),
        }
    }
}

/// The delegated prefixes with their lifetimes left, newest first.
fn delegated6(b: &Binding, now: Instant) -> Vec<Delegated6> {
    b.prefixes
        .iter()
        .filter_map(|l| {
            let (pl, vl) = l.left(now);
            (vl > 0).then(|| Delegated6 { prefix: format!("{}/{}", l.addr, l.len), preferred_s: u64::from(pl), valid_s: u64::from(vl) })
        })
        .collect()
}

/// Warn if /etc/resolv.conf does not lead to the file wand writes.
fn check_resolv_link(cfg: &Config) {
    if !cfg.dns.write || cfg.dns.resolv_conf == Path::new("/etc/resolv.conf") {
        return;
    }
    let target = std::fs::read_link("/etc/resolv.conf").ok();
    if target.as_deref() != Some(cfg.dns.resolv_conf.as_path()) {
        warn!(
            "dns: /etc/resolv.conf is not a symlink to {}; the system resolver and routerd will not follow the WAN's DNS (see README)",
            cfg.dns.resolv_conf.display()
        );
    }
}

pub fn run(cfg: Config) -> ExitCode {
    let started = Instant::now();
    let term = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        if let Err(e) = signal_hook::flag::register(sig, term.clone()) {
            error!("signal handler: {e}");
            return ExitCode::FAILURE;
        }
    }
    let hup = Arc::new(AtomicBool::new(false));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGHUP, hup.clone());
    let _ = std::fs::create_dir_all(config::state_dir());
    if let Some(dir) = config::state_file().parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if cfg.time.enabled {
        match super::clock::restore(&cfg.time.clock_file) {
            Ok(Some(s)) => info!("time: clock moved forward {s} s to the last saved time (no RTC)"),
            Ok(None) => {}
            Err(e) => warn!("time: clock file {}: {e}", cfg.time.clock_file.display()),
        }
    }
    check_resolv_link(&cfg);

    let rtnl = match Rtnl::open() {
        Ok(r) => r,
        Err(e) => {
            error!("rtnetlink: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (tx, rx) = channel();
    let any_v6 = cfg.wans.iter().any(|w| w.ipv6);
    if let Err(e) = watch(tx.clone(), link_ev, any_v6) {
        error!("link watcher: {e}");
        return ExitCode::FAILURE;
    }
    let shared = Arc::new(Mutex::new(Shared::default()));
    if !cfg.failover.probes.is_empty() {
        if let Err(e) = workers::spawn_probes(
            cfg.failover.clone(),
            shared.clone(),
            tx.clone(),
            worker_ev,
            term.clone(),
        ) {
            error!("probe worker: {e}");
        }
    }
    if cfg.time.enabled {
        if let Err(e) = workers::spawn_time(
            cfg.time.clone(),
            shared.clone(),
            tx.clone(),
            worker_ev,
            term.clone(),
        ) {
            error!("time worker: {e}");
        }
    }
    let wans = cfg
        .wans
        .iter()
        .map(|w| WanRt {
            cfg: w.clone(),
            link: None,
            dhcp: None,
            dhcp_state: "-",
            lease: None,
            installed: None,
            health: Health::default(),
            rtt: None,
            late: Late::default(),
            hint: None,
            acquiring_since: None,
            link_seen: None,
            v6: Wan6Rt::default(),
        })
        .collect();
    let mut d = Daemon {
        hostname: config::hostname(&cfg),
        time: TimeStatus {
            enabled: cfg.time.enabled,
            ..Default::default()
        },
        cfg,
        rtnl,
        wans,
        active: None,
        tx,
        shared,
        started,
        dirty: true,
        seed: seed(),
        rtnl6: None,
        shadow: None,
        unreach: Vec::new(),
        v6_uplink: None,
        duid: None,
        v6_warned: Default::default(),
    };
    info!(
        "wand {} starting: {}",
        env!("CARGO_PKG_VERSION"),
        d.cfg.summary()
    );
    d.resync();

    let state_path_buf = config::state_file();
    let state_path = state_path_buf.as_path();
    let mut last_write = Instant::now() - Duration::from_secs(60);
    let mut last6 = Instant::now();
    // systemd's service watchdog (`WatchdogSec=`): pinged from this loop only, so a hung event
    // loop (the WAN no longer handled) stops the pings and systemd restarts wand
    let mut dog = sdnotify::Watchdog::from_env();
    if let Some(w) = &dog {
        info!("service watchdog: pinging systemd every {:.0} s", w.every().as_secs_f64());
    }
    while !term.load(Ordering::Relaxed) {
        if let Some(e) = dog.as_mut().and_then(sdnotify::Watchdog::ping) {
            warn!("service watchdog: cannot reach systemd: {e}");
        }
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(ev) => d.handle(ev),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        // RA routes age without events (a refresh by the next RA is not announced): re-read them
        if last6.elapsed() >= Duration::from_secs(5) {
            d.reconcile6();
            last6 = Instant::now();
        }
        if hup.swap(false, Ordering::Relaxed) {
            warn!("SIGHUP: wand reads its config only at start; restart it to apply changes");
        }
        if d.dirty || last_write.elapsed() >= Duration::from_secs(5) {
            if let Err(e) = state::write(state_path, &d.status()) {
                warn!("state file: {e}");
            }
            d.dirty = false;
            last_write = Instant::now();
        }
    }

    info!("stopping");
    for i in 0..d.wans.len() {
        let release = d.wans[i].cfg.release_on_stop;
        if let Some(h) = d.wans[i].dhcp.take() {
            h.stop(release);
        }
        if let Some(h) = d.wans[i].v6.thread.take() {
            h.stop(release);
        }
        if release && d.wans[i].v6.binding.take().is_some() {
            let _ = std::fs::remove_file(binding_path(&d.wans[i].cfg.name));
            if let Some(idx) = d.wans[i].link.as_ref().map(|l| l.ifindex) {
                for a in std::mem::take(&mut d.wans[i].v6.na) {
                    if let Some(s) = d.sock6() {
                        let _ = s.del_addr(idx, a, 128);
                    }
                }
            }
        }
        // A released lease must not stay configured: remove its routes and address too.
        // Without release_on_stop the address is kept on purpose, so a restart is seamless.
        if release {
            if let (Some(p), Some(idx)) = (d.wans[i].installed.take(), d.wans[i].link.as_ref().map(|l| l.ifindex)) {
                for r in [p.route, p.gw_host].into_iter().flatten() {
                    let _ = d.rtnl.del_route(&r);
                }
                let _ = d.rtnl.del_addr(idx, p.ip, p.prefix);
            }
        }
    }
    // Released prefixes must not keep their unreachable routes; and with nothing held, the
    // shadow default route goes too (else it stays: a restart keeps IPv6 working throughout).
    if d.any_v6() {
        let held = d.wans.iter().any(|w| w.v6.binding.is_some());
        d.reconcile6_prune(held);
    }
    if d.cfg.time.enabled {
        super::workers::keep_clock(&d.cfg.time, d.time.synced);
    }
    let _ = std::fs::remove_file(state_path);
    ExitCode::SUCCESS
}
