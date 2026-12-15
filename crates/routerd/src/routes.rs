//! Static routes (`[[route]]`, TP-Link's "static routing"): routerd installs them with its own
//! rtnetlink protocol number and keeps them. Routes through a LAN host vanish whenever the LAN
//! interface loses its address (apd re-creates wlan0's address on every Wi-Fi restart), so a
//! one-shot helper would not do: every tick routerd compares the kernel's main table with the
//! config, re-adds what is missing and removes routes of its own that are no longer configured.
//! Only routes with `rtm_protocol == ROUTE_PROTO` are ever removed.
//!
//! Request bodies and the dump parser are pure (tested on any OS); sending is Linux only.

use crate::config::RouteConfig;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// rtm_protocol of routerd's routes ('R', like the IFA_PROTO of its IPv6 addresses).
pub const ROUTE_PROTO: u8 = 0x52;
pub const RTM_NEWROUTE: u16 = 24;
pub const RTM_DELROUTE: u16 = 25;
pub const RTM_GETROUTE: u16 = 26;
const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;
const RT_TABLE_MAIN: u8 = 254;
const RTN_UNICAST: u8 = 1;
const RT_SCOPE_UNIVERSE: u8 = 0;
const RTA_DST: u16 = 1;
const RTA_OIF: u16 = 4;
const RTA_GATEWAY: u16 = 5;
const RTA_PRIORITY: u16 = 6;
const RTA_TABLE: u16 = 15;
pub const ENETUNREACH: i32 = 101;
pub const ENODEV: i32 = 19;
pub const EHOSTUNREACH: i32 = 113;

/// A route in the kernel's main table (the fields routerd compares).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KRoute {
    pub dest: IpAddr,
    pub prefix: u8,
    pub gateway: Option<IpAddr>,
    pub oif: Option<u32>,
    pub metric: u32,
    pub proto: u8,
    pub table: u32,
}

/// One configured route as it should be: the output interface resolved (when it needs one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Want {
    pub dest: IpAddr,
    pub prefix: u8,
    pub gateway: IpAddr,
    pub oif: Option<u32>,
    pub metric: u32,
}

impl Want {
    fn as_kroute(&self) -> KRoute {
        KRoute { dest: self.dest, prefix: self.prefix, gateway: Some(self.gateway), oif: self.oif, metric: self.metric, proto: ROUTE_PROTO, table: u32::from(RT_TABLE_MAIN) }
    }
}

fn rta(out: &mut Vec<u8>, ty: u16, v: &[u8]) {
    out.extend_from_slice(&((4 + v.len()) as u16).to_ne_bytes());
    out.extend_from_slice(&ty.to_ne_bytes());
    out.extend_from_slice(v);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

fn ip_bytes(ip: &IpAddr) -> Vec<u8> {
    match ip {
        IpAddr::V4(a) => a.octets().to_vec(),
        IpAddr::V6(a) => a.octets().to_vec(),
    }
}

/// struct rtmsg + RTA_TABLE, RTA_DST, RTA_GATEWAY, RTA_OIF, RTA_PRIORITY (add, replace or delete).
pub fn payload(r: &KRoute) -> Vec<u8> {
    let family = if r.dest.is_ipv4() { AF_INET } else { AF_INET6 };
    let mut v = vec![family, r.prefix, 0, 0, RT_TABLE_MAIN, r.proto, RT_SCOPE_UNIVERSE, RTN_UNICAST];
    v.extend_from_slice(&0u32.to_ne_bytes());
    rta(&mut v, RTA_TABLE, &r.table.to_ne_bytes());
    rta(&mut v, RTA_DST, &ip_bytes(&r.dest));
    if let Some(g) = &r.gateway {
        rta(&mut v, RTA_GATEWAY, &ip_bytes(g));
    }
    if let Some(i) = r.oif {
        rta(&mut v, RTA_OIF, &i.to_ne_bytes());
    }
    rta(&mut v, RTA_PRIORITY, &r.metric.to_ne_bytes());
    v
}

/// The dump request: a struct rtmsg with only the family set (AF_UNSPEC: both).
pub fn dump_request() -> Vec<u8> {
    vec![0u8; 12]
}

fn ip_of(family: u8, b: &[u8]) -> Option<IpAddr> {
    match (family, b.len()) {
        (AF_INET, 4) => Some(IpAddr::V4(Ipv4Addr::new(b[0], b[1], b[2], b[3]))),
        (AF_INET6, 16) => <[u8; 16]>::try_from(b).ok().map(|a| IpAddr::V6(Ipv6Addr::from(a))),
        _ => None,
    }
}

/// One RTM_NEWROUTE payload of a dump; None for anything that is not a unicast route.
pub fn parse(p: &[u8]) -> Option<KRoute> {
    if p.len() < 12 {
        return None;
    }
    let family = p[0];
    if (family != AF_INET && family != AF_INET6) || p[7] != RTN_UNICAST {
        return None;
    }
    let mut r = KRoute {
        dest: if family == AF_INET { IpAddr::V4(Ipv4Addr::UNSPECIFIED) } else { IpAddr::V6(Ipv6Addr::UNSPECIFIED) },
        prefix: p[1],
        gateway: None,
        oif: None,
        metric: 0,
        proto: p[5],
        table: u32::from(p[4]),
    };
    let u32_of = |v: &[u8]| <[u8; 4]>::try_from(v).ok().map(u32::from_ne_bytes);
    for (ty, v) in crate::neigh::attrs(&p[12..]) {
        match ty {
            RTA_DST => r.dest = ip_of(family, v)?,
            RTA_GATEWAY => r.gateway = ip_of(family, v),
            RTA_OIF => r.oif = u32_of(v),
            RTA_PRIORITY => r.metric = u32_of(v).unwrap_or(0),
            RTA_TABLE => r.table = u32_of(v).unwrap_or(r.table),
            _ => {}
        }
    }
    Some(r)
}

/// What the status file says about a configured route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Installed,
    /// Not installable right now (no interface, the gateway is not on a connected network yet).
    Waiting(String),
    Error(String),
}

impl State {
    pub fn text(&self) -> String {
        match self {
            State::Installed => "installed".into(),
            State::Waiting(w) => format!("waiting: {w}"),
            State::Error(e) => format!("error: {e}"),
        }
    }
}

/// The configured routes with their interfaces resolved; `ifindex(lan)` gives a LAN's interface
/// index (None: the interface is not there).
pub fn wants(cfg: &[RouteConfig], lan_if: impl Fn(usize) -> Option<(String, Option<u32>)>) -> Vec<Result<Want, State>> {
    cfg.iter()
        .map(|r| {
            let oif = match r.lan {
                None => None,
                Some(i) => match lan_if(i) {
                    Some((_, Some(idx))) => Some(idx),
                    Some((name, None)) => return Err(State::Waiting(format!("interface {name} is not there"))),
                    None => return Err(State::Error("no such LAN".into())),
                },
            };
            Ok(Want { dest: r.dest, prefix: r.prefix, gateway: r.gateway, oif, metric: r.metric })
        })
        .collect()
}

/// Whether kernel route `k` is the wanted route `w` (an unspecified output interface matches any).
fn same(k: &KRoute, w: &Want) -> bool {
    k.table == u32::from(RT_TABLE_MAIN) && k.dest == w.dest && k.prefix == w.prefix && k.gateway == Some(w.gateway) && k.metric == w.metric && w.oif.is_none_or(|o| k.oif == Some(o))
}

/// The plan for one tick: routes to add (index into `wants`) and own kernel routes to delete.
pub fn plan(wants: &[Result<Want, State>], kernel: &[KRoute]) -> (Vec<usize>, Vec<KRoute>) {
    let mut add = Vec::new();
    for (i, w) in wants.iter().enumerate() {
        if let Ok(w) = w {
            if !kernel.iter().any(|k| k.proto == ROUTE_PROTO && same(k, w)) {
                add.push(i);
            }
        }
    }
    let del = kernel
        .iter()
        .filter(|k| k.proto == ROUTE_PROTO && k.table == u32::from(RT_TABLE_MAIN))
        .filter(|k| !wants.iter().any(|w| w.as_ref().is_ok_and(|w| same(k, w))))
        .cloned()
        .collect();
    (add, del)
}

/// The kernel side, injected in tests.
pub trait Kernel {
    fn routes(&mut self) -> std::io::Result<Vec<KRoute>>;
    fn add(&mut self, r: &KRoute) -> std::io::Result<()>;
    fn del(&mut self, r: &KRoute) -> std::io::Result<()>;
}

/// One tick: read the table, delete stale own routes, add missing ones. Returns the state of
/// every configured route (same order as `cfg`).
pub fn reconcile(k: &mut dyn Kernel, wants: &[Result<Want, State>]) -> Vec<State> {
    let kernel = match k.routes() {
        Ok(r) => r,
        Err(e) => return wants.iter().map(|_| State::Error(format!("reading the routing table: {e}"))).collect(),
    };
    let (add, del) = plan(wants, &kernel);
    for d in &del {
        if let Err(e) = k.del(d) {
            crate::warn!("static route {}/{}: removing it failed: {e}", d.dest, d.prefix);
        }
    }
    wants
        .iter()
        .enumerate()
        .map(|(i, w)| match w {
            Err(s) => s.clone(),
            Ok(_) if !add.contains(&i) => State::Installed,
            Ok(w) => match k.add(&w.as_kroute()) {
                Ok(()) => State::Installed,
                Err(e) if matches!(e.raw_os_error(), Some(ENETUNREACH | EHOSTUNREACH)) => State::Waiting(format!("gateway {} is not on a connected network yet", w.gateway)),
                Err(e) if e.raw_os_error() == Some(ENODEV) => State::Waiting("the interface is not there".into()),
                Err(e) => State::Error(e.to_string()),
            },
        })
        .collect()
}

#[cfg(target_os = "linux")]
pub struct Rtnl {
    sock: Option<nl80211::socket::Socket>,
}

#[cfg(target_os = "linux")]
impl Rtnl {
    pub fn new() -> Rtnl {
        Rtnl { sock: None }
    }

    fn sock(&mut self) -> std::io::Result<&mut nl80211::socket::Socket> {
        if self.sock.is_none() {
            self.sock = Some(nl80211::socket::Socket::open(nl80211::consts::NETLINK_ROUTE)?);
        }
        Ok(self.sock.as_mut().expect("just opened"))
    }

    fn req(&mut self, ty: u16, flags: u16, p: &[u8]) -> std::io::Result<Vec<Vec<u8>>> {
        let r = self.sock().and_then(|s| s.request(ty, flags, p));
        if r.as_ref().is_err_and(|e| e.raw_os_error().is_none()) {
            self.sock = None; // a broken socket (timeout): open a new one next time
        }
        r
    }
}

#[cfg(target_os = "linux")]
impl Kernel for Rtnl {
    fn routes(&mut self) -> std::io::Result<Vec<KRoute>> {
        Ok(self.req(RTM_GETROUTE, nl80211::consts::NLM_F_DUMP, &dump_request())?.iter().filter_map(|p| parse(p)).collect())
    }
    fn add(&mut self, r: &KRoute) -> std::io::Result<()> {
        use nl80211::consts::{NLM_F_CREATE, NLM_F_REPLACE};
        self.req(RTM_NEWROUTE, NLM_F_CREATE | NLM_F_REPLACE, &payload(r)).map(drop)
    }
    fn del(&mut self, r: &KRoute) -> std::io::Result<()> {
        match self.req(RTM_DELROUTE, 0, &payload(r)) {
            Err(e) if matches!(e.raw_os_error(), Some(3 /* ESRCH */) | Some(2 /* ENOENT */)) => Ok(()),
            r => r.map(drop),
        }
    }
}

/// Interface index from sysfs.
pub fn ifindex(name: &str) -> Option<u32> {
    if name.is_empty() || name.len() > 15 || name.contains('/') || name.starts_with('.') {
        return None;
    }
    std::fs::read_to_string(format!("/sys/class/net/{name}/ifindex")).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    const CFG: &str = "lan_interface = \"wlan0\"\nlan_address = \"10.42.0.1/24\"\n[dhcp]\npool_start = \"10.42.0.100\"\npool_end = \"10.42.0.199\"\n";

    fn kr(dest: &str, prefix: u8, gw: &str, oif: Option<u32>, metric: u32, proto: u8) -> KRoute {
        KRoute { dest: dest.parse().unwrap(), prefix, gateway: Some(gw.parse().unwrap()), oif, metric, proto, table: 254 }
    }

    #[test]
    fn payload_bytes_and_round_trip() {
        let r = kr("192.168.50.0", 24, "10.42.0.20", Some(3), 100, ROUTE_PROTO);
        let p = payload(&r);
        assert_eq!(&p[..12], &[2, 24, 0, 0, 254, 0x52, 0, 1, 0, 0, 0, 0]);
        // RTA_TABLE (8 bytes), RTA_DST, RTA_GATEWAY, RTA_OIF, RTA_PRIORITY: 5 x 8 bytes
        assert_eq!(p.len(), 12 + 5 * 8);
        let hdr = |len: u16, ty: u16| [len.to_ne_bytes(), ty.to_ne_bytes()].concat();
        assert_eq!(&p[12..20], [hdr(8, 15), 254u32.to_ne_bytes().to_vec()].concat());
        assert_eq!(&p[20..28], [hdr(8, 1), vec![192, 168, 50, 0]].concat());
        assert_eq!(&p[28..36], [hdr(8, 5), vec![10, 42, 0, 20]].concat());
        assert_eq!(&p[36..44], [hdr(8, 4), 3u32.to_ne_bytes().to_vec()].concat());
        assert_eq!(&p[44..52], [hdr(8, 6), 100u32.to_ne_bytes().to_vec()].concat());
        assert_eq!(parse(&p), Some(r));
        let r6 = kr("fd99::", 64, "fe80::1", Some(4), 0, ROUTE_PROTO);
        let p6 = payload(&r6);
        assert_eq!(&p6[..2], &[10, 64]);
        assert_eq!(p6.len(), 12 + 8 + 20 + 20 + 8 + 8);
        assert_eq!(parse(&p6), Some(r6));
        // not unicast (e.g. a local-table route): ignored
        let mut local = p.clone();
        local[7] = 2;
        assert_eq!(parse(&local), None);
        assert_eq!(parse(&[1, 2]), None);
    }

    #[test]
    fn plan_adds_missing_and_removes_only_own_stale_routes() {
        let w = vec![
            Ok(Want { dest: "192.168.50.0".parse().unwrap(), prefix: 24, gateway: "10.42.0.20".parse().unwrap(), oif: Some(3), metric: 100 }),
            Ok(Want { dest: "192.168.60.0".parse().unwrap(), prefix: 24, gateway: "10.42.0.21".parse().unwrap(), oif: Some(3), metric: 100 }),
            Err(State::Waiting("interface wlan0g is not there".into())),
        ];
        let kernel = vec![
            kr("192.168.50.0", 24, "10.42.0.20", Some(3), 100, ROUTE_PROTO),  // ours, wanted
            kr("192.168.70.0", 24, "10.42.0.22", Some(3), 100, ROUTE_PROTO),  // ours, stale
            kr("192.168.80.0", 24, "10.42.0.23", Some(3), 100, 4),            // someone else's (static): kept
            kr("192.168.60.0", 24, "10.42.0.21", Some(3), 100, 4),            // same route but not ours: we add ours
        ];
        let (add, del) = plan(&w, &kernel);
        assert_eq!(add, vec![1]);
        assert_eq!(del, vec![kernel[1].clone()]);
    }

    struct Fake {
        table: Vec<KRoute>,
        fail_add: Option<i32>,
        log: Vec<String>,
    }

    impl Kernel for Fake {
        fn routes(&mut self) -> std::io::Result<Vec<KRoute>> {
            Ok(self.table.clone())
        }
        fn add(&mut self, r: &KRoute) -> std::io::Result<()> {
            self.log.push(format!("add {}/{}", r.dest, r.prefix));
            if let Some(e) = self.fail_add {
                return Err(std::io::Error::from_raw_os_error(e));
            }
            self.table.retain(|k| !(k.dest == r.dest && k.prefix == r.prefix && k.metric == r.metric));
            self.table.push(r.clone());
            Ok(())
        }
        fn del(&mut self, r: &KRoute) -> std::io::Result<()> {
            self.log.push(format!("del {}/{}", r.dest, r.prefix));
            self.table.retain(|k| k != r);
            Ok(())
        }
    }

    #[test]
    fn reconcile_reinstalls_after_the_kernel_drops_them() {
        let cfg = Config::parse(&format!("{CFG}[[route]]\ndest = \"192.168.50.0/24\"\ngateway = \"10.42.0.20\"\n")).unwrap();
        let lan_if = |_: usize| Some(("wlan0".to_string(), Some(3)));
        let w = wants(&cfg.routes, lan_if);
        let mut k = Fake { table: vec![], fail_add: None, log: vec![] };
        assert_eq!(reconcile(&mut k, &w), vec![State::Installed]);
        assert_eq!(k.log, ["add 192.168.50.0/24"]);
        assert_eq!(reconcile(&mut k, &w), vec![State::Installed]);
        assert_eq!(k.log.len(), 1, "nothing to do while it is there");
        // the address of wlan0 was flushed: the kernel dropped the route; the next tick re-adds it
        k.table.clear();
        reconcile(&mut k, &w);
        assert_eq!(k.log.last().unwrap(), "add 192.168.50.0/24");
        // gateway not reachable (no address on the LAN yet): waiting, retried next tick
        k.table.clear();
        k.fail_add = Some(ENETUNREACH);
        assert!(matches!(&reconcile(&mut k, &w)[0], State::Waiting(t) if t.contains("not on a connected network")));
        k.fail_add = Some(22);
        assert!(matches!(&reconcile(&mut k, &w)[0], State::Error(_)));
        // the interface is gone
        let w2 = wants(&cfg.routes, |_| Some(("wlan0".to_string(), None)));
        assert_eq!(reconcile(&mut k, &w2), vec![State::Waiting("interface wlan0 is not there".into())]);
        // the route is removed from the config: ours goes away
        k.fail_add = None;
        reconcile(&mut k, &w);
        assert_eq!(k.table.len(), 1);
        assert!(reconcile(&mut k, &[]).is_empty());
        assert!(k.table.is_empty() && k.log.last().unwrap() == "del 192.168.50.0/24");
        assert_eq!(State::Waiting("x".into()).text(), "waiting: x");
    }
}
