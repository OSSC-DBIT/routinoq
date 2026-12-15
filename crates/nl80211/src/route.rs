//! rtnetlink routes and IPv4 addresses for the daemons that follow the active WAN (sqmd, upnpd):
//! dump requests and parsers (pure, tested on any OS), the default-route choice, interface-name
//! patterns, and index -> name from sysfs. Sending the dumps uses `socket::Socket::request` with
//! NLM_F_DUMP (Linux only).
//!
//! Layouts from include/uapi/linux/rtnetlink.h (struct rtmsg, struct rtnexthop, RTA_*, RTNLGRP_*)
//! and include/uapi/linux/if_addr.h (struct ifaddrmsg, IFA_*).

use crate::attr::Attrs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub const RTM_NEWROUTE: u16 = 24;
pub const RTM_DELROUTE: u16 = 25;
pub const RTM_GETROUTE: u16 = 26;
pub const RTM_GETADDR: u16 = 22;
/// rtnetlink multicast groups (the numbers passed to NETLINK_ADD_MEMBERSHIP).
pub const RTNLGRP_LINK: u32 = 1;
pub const RTNLGRP_IPV4_IFADDR: u32 = 5;
pub const RTNLGRP_IPV4_ROUTE: u32 = 7;
pub const RTNLGRP_IPV6_ROUTE: u32 = 11;

pub const AF_INET: u8 = 2;
pub const AF_INET6: u8 = 10;
pub const RTA_DST: u16 = 1;
const RTA_OIF: u16 = 4;
const RTA_GATEWAY: u16 = 5;
const RTA_PRIORITY: u16 = 6;
const RTA_MULTIPATH: u16 = 9;
const RTA_TABLE: u16 = 15;
const RTN_UNICAST: u8 = 1;
pub const RT_TABLE_MAIN: u32 = 254;
pub const RTNH_F_DEAD: u32 = 1;
pub const RTNH_F_LINKDOWN: u32 = 16;
const IFA_ADDRESS: u16 = 1;
const IFA_LOCAL: u16 = 2;
const IFA_FLAGS: u16 = 8;
const IFA_F_SECONDARY: u32 = 0x01;
const IFA_F_DADFAILED: u32 = 0x08;
const IFA_F_TENTATIVE: u32 = 0x40;

/// The RTM_GETROUTE dump request: a struct rtmsg (12 bytes) with only the family set.
pub fn route_dump_request(family: u8) -> Vec<u8> {
    let mut v = vec![0u8; 12];
    v[0] = family;
    v
}

/// One route from a dump or an event (only the fields the WAN choice needs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    pub family: u8,
    pub dst_len: u8,
    pub table: u32,
    /// rtm_type (RTN_UNICAST = 1 for normal routes)
    pub kind: u8,
    /// rtm_flags (RTNH_F_DEAD, RTNH_F_LINKDOWN, ...)
    pub flags: u32,
    pub oif: Option<u32>,
    /// RTA_PRIORITY, the metric (0 if absent)
    pub metric: u32,
    pub gateway: Option<IpAddr>,
    /// RTA_MULTIPATH next hops: (ifindex, rtnh_flags)
    pub nexthops: Vec<(u32, u32)>,
}

impl Route {
    pub fn is_default(&self) -> bool {
        self.dst_len == 0 && self.kind == RTN_UNICAST && self.table == RT_TABLE_MAIN
    }
    /// Output interfaces that are usable (not dead, carrier present).
    pub fn usable_oifs(&self) -> Vec<u32> {
        let bad = RTNH_F_DEAD | RTNH_F_LINKDOWN;
        if !self.nexthops.is_empty() {
            return self.nexthops.iter().filter(|(_, f)| f & bad == 0).map(|(i, _)| *i).collect();
        }
        match self.oif {
            Some(i) if self.flags & bad == 0 => vec![i],
            _ => Vec::new(),
        }
    }
}

fn ip_of(family: u8, b: &[u8]) -> Option<IpAddr> {
    match family {
        AF_INET => <[u8; 4]>::try_from(b).ok().map(|a| IpAddr::V4(Ipv4Addr::from(a))),
        AF_INET6 => <[u8; 16]>::try_from(b).ok().map(|a| IpAddr::V6(Ipv6Addr::from(a))),
        _ => None,
    }
}

/// Parse an RTM_NEWROUTE payload (struct rtmsg + RTA_* attributes); None if malformed.
pub fn parse_route(p: &[u8]) -> Option<Route> {
    let h = p.get(..12)?;
    let family = h[0];
    if family != AF_INET && family != AF_INET6 {
        return None;
    }
    let a = Attrs::parse(&p[12..]);
    let mut nexthops = Vec::new();
    if let Some(mut mp) = a.get(RTA_MULTIPATH) {
        // struct rtnexthop { u16 len; u8 flags; u8 hops; i32 ifindex; } + attributes, 4-aligned
        while mp.len() >= 8 {
            let len = u16::from_ne_bytes([mp[0], mp[1]]) as usize;
            if len < 8 || len > mp.len() {
                break;
            }
            let ifindex = u32::from_ne_bytes([mp[4], mp[5], mp[6], mp[7]]);
            nexthops.push((ifindex, u32::from(mp[2])));
            mp = &mp[((len + 3) & !3).min(mp.len())..];
        }
    }
    Some(Route {
        family,
        dst_len: h[1],
        table: a.u32(RTA_TABLE).unwrap_or(u32::from(h[4])),
        kind: h[7],
        flags: u32::from_ne_bytes([h[8], h[9], h[10], h[11]]),
        oif: a.u32(RTA_OIF),
        metric: a.u32(RTA_PRIORITY).unwrap_or(0),
        gateway: a.get(RTA_GATEWAY).and_then(|g| ip_of(family, g)),
        nexthops,
    })
}

/// `usb0` matches only usb0; `enx*` matches every name starting with "enx".
pub fn name_matches(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => pattern == name,
    }
}

/// A valid pattern: an interface name (1-15 of [A-Za-z0-9_.-]), optionally ending in `*`.
pub fn valid_pattern(p: &str) -> bool {
    let base = p.strip_suffix('*').unwrap_or(p);
    (!base.is_empty() || p == "*")
        && base.len() <= 15
        && base != "."
        && base != ".."
        && base.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// The active WAN: among usable default routes in the main table whose output interface matches
/// one of `patterns`, the one with the lowest metric (IPv4 before IPv6 at equal standing).
/// `name_of` maps an ifindex to its name. Returns (name, ifindex).
pub fn pick_wan(routes: &[Route], patterns: &[String], name_of: impl Fn(u32) -> Option<String>) -> Option<(String, u32)> {
    let mut best: Option<((u8, u32), String, u32)> = None;
    for r in routes.iter().filter(|r| r.is_default()) {
        let rank = (u8::from(r.family != AF_INET), r.metric);
        for ifindex in r.usable_oifs() {
            let Some(name) = name_of(ifindex) else { continue };
            if !patterns.iter().any(|p| name_matches(p, &name)) {
                continue;
            }
            if best.as_ref().is_none_or(|(b, _, _)| rank < *b) {
                best = Some((rank, name, ifindex));
            }
        }
    }
    best.map(|(_, n, i)| (n, i))
}

/// The RTM_GETADDR dump request for IPv4: struct ifaddrmsg (8 bytes) with family AF_INET.
pub fn addr_dump_request() -> Vec<u8> {
    vec![AF_INET, 0, 0, 0, 0, 0, 0, 0]
}

/// An IPv4 interface address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Addr4 {
    pub ifindex: u32,
    pub addr: Ipv4Addr,
    pub prefix: u8,
    /// IFA_F_SECONDARY: not the interface's primary address in its subnet
    pub secondary: bool,
}

impl Addr4 {
    /// Is `ip` inside this address's subnet?
    pub fn contains(&self, ip: Ipv4Addr) -> bool {
        let mask = if self.prefix == 0 { 0 } else { u32::MAX << (32 - u32::from(self.prefix.min(32))) };
        u32::from(ip) & mask == u32::from(self.addr) & mask
    }
    pub fn network(&self) -> Ipv4Addr {
        let mask = if self.prefix == 0 { 0 } else { u32::MAX << (32 - u32::from(self.prefix.min(32))) };
        Ipv4Addr::from(u32::from(self.addr) & mask)
    }
    pub fn broadcast(&self) -> Ipv4Addr {
        let mask = if self.prefix == 0 { 0 } else { u32::MAX << (32 - u32::from(self.prefix.min(32))) };
        Ipv4Addr::from(u32::from(self.addr) | !mask)
    }
}

/// Parse an RTM_NEWADDR payload; None for IPv6, unusable (tentative / DAD-failed) or malformed.
pub fn parse_addr4(p: &[u8]) -> Option<Addr4> {
    let h = p.get(..8)?;
    if h[0] != AF_INET || h[1] > 32 {
        return None;
    }
    let a = Attrs::parse(&p[8..]);
    let flags = a.u32(IFA_FLAGS).unwrap_or(u32::from(h[2]));
    if flags & (IFA_F_TENTATIVE | IFA_F_DADFAILED) != 0 {
        return None;
    }
    // IFA_LOCAL is the interface's own address (IFA_ADDRESS is the peer on point-to-point links)
    let b: [u8; 4] = a.get(IFA_LOCAL).or_else(|| a.get(IFA_ADDRESS))?.try_into().ok()?;
    Some(Addr4 {
        ifindex: u32::from_ne_bytes([h[4], h[5], h[6], h[7]]),
        addr: Ipv4Addr::from(b),
        prefix: h[1],
        secondary: flags & IFA_F_SECONDARY != 0,
    })
}

/// The primary IPv4 address of `ifindex` (the first non-secondary one), if any.
pub fn primary_addr4(all: &[Addr4], ifindex: u32) -> Option<Addr4> {
    let mine = || all.iter().filter(|a| a.ifindex == ifindex);
    mine().find(|a| !a.secondary).or_else(|| mine().next()).copied()
}

/// Interface name for an index, from sysfs (`/sys/class/net/*/ifindex`); no syscalls beyond reads.
pub fn ifname(index: u32) -> Option<String> {
    for e in std::fs::read_dir("/sys/class/net").ok()?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let p = e.path().join("ifindex");
        if std::fs::read_to_string(p).ok().and_then(|s| s.trim().parse::<u32>().ok()) == Some(index) {
            return Some(name);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::Builder;

    fn rtmsg(family: u8, dst_len: u8, table: u8, kind: u8, flags: u32, attrs: &Builder) -> Vec<u8> {
        let mut v = vec![family, dst_len, 0, 0, table, 3, 0, kind];
        v.extend_from_slice(&flags.to_ne_bytes());
        v.extend_from_slice(attrs.bytes());
        v
    }

    #[test]
    fn parses_default_routes() {
        let mut b = Builder::new();
        b.u32(RTA_TABLE, 254).u32(RTA_PRIORITY, 100).put(RTA_GATEWAY, &[10, 55, 0, 1]).u32(RTA_OIF, 3);
        let r = parse_route(&rtmsg(AF_INET, 0, 254, 1, 0, &b)).unwrap();
        assert!(r.is_default());
        assert_eq!((r.oif, r.metric), (Some(3), 100));
        assert_eq!(r.gateway, Some("10.55.0.1".parse().unwrap()));
        assert_eq!(r.usable_oifs(), vec![3]);
        let mut b = Builder::new();
        b.put(RTA_DST, &[10, 42, 0, 0]).u32(RTA_OIF, 4);
        let lan = parse_route(&rtmsg(AF_INET, 24, 254, 1, 0, &b)).unwrap();
        assert!(!lan.is_default());
        // carrier lost: the kernel keeps the route but flags it
        let mut b = Builder::new();
        b.u32(RTA_OIF, 3);
        assert!(parse_route(&rtmsg(AF_INET, 0, 254, 1, RTNH_F_LINKDOWN, &b)).unwrap().usable_oifs().is_empty());
        // other tables (policy routing) are ignored
        let mut b = Builder::new();
        b.u32(RTA_TABLE, 100).u32(RTA_OIF, 3);
        assert!(!parse_route(&rtmsg(AF_INET, 0, 100, 1, 0, &b)).unwrap().is_default());
    }

    #[test]
    fn parses_multipath() {
        let mut mp = Vec::new();
        for (idx, flags) in [(3u32, 0u8), (5, RTNH_F_DEAD as u8)] {
            let mut gw = Builder::new();
            gw.put(RTA_GATEWAY, &[10, 0, 0, idx as u8]);
            let len = 8 + gw.bytes().len();
            mp.extend_from_slice(&(len as u16).to_ne_bytes());
            mp.push(flags);
            mp.push(0);
            mp.extend_from_slice(&idx.to_ne_bytes());
            mp.extend_from_slice(gw.bytes());
        }
        let mut b = Builder::new();
        b.put(RTA_MULTIPATH, &mp);
        let r = parse_route(&rtmsg(AF_INET, 0, 254, 1, 0, &b)).unwrap();
        assert_eq!(r.nexthops, vec![(3, 0), (5, RTNH_F_DEAD)]);
        assert_eq!(r.usable_oifs(), vec![3]);
    }

    #[test]
    fn route_garbage_never_panics() {
        assert!(parse_route(&[]).is_none());
        assert!(parse_route(&[7; 12]).is_none(), "unknown family");
        let mut x = 0x9E37_79B9u32;
        for len in 0..300 {
            let mut v: Vec<u8> = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    x as u8
                })
                .collect();
            if !v.is_empty() {
                v[0] = AF_INET;
            }
            let _ = parse_route(&v);
            let _ = parse_addr4(&v);
        }
    }

    fn route(family: u8, oif: u32, metric: u32) -> Route {
        Route { family, dst_len: 0, table: 254, kind: 1, flags: 0, oif: Some(oif), metric, gateway: None, nexthops: vec![] }
    }

    #[test]
    fn wan_choice() {
        let names = |i: u32| match i {
            3 => Some("usb0".to_string()),
            7 => Some("enx00e04c680001".to_string()),
            9 => Some("wlan0".to_string()),
            _ => None,
        };
        let pats = vec!["usb0".to_string(), "enx*".to_string()];
        assert_eq!(pick_wan(&[route(AF_INET, 3, 100), route(AF_INET, 7, 200)], &pats, names), Some(("usb0".into(), 3)));
        // failover: the USB Ethernet adapter got the better metric
        assert_eq!(pick_wan(&[route(AF_INET, 3, 300), route(AF_INET, 7, 200)], &pats, names), Some(("enx00e04c680001".into(), 7)));
        // a default route through a LAN interface is never the WAN
        assert_eq!(pick_wan(&[route(AF_INET, 9, 0)], &pats, names), None);
        // IPv4 is preferred; IPv6 only when there is no IPv4 default route
        assert_eq!(pick_wan(&[route(AF_INET6, 7, 1), route(AF_INET, 3, 1024)], &pats, names), Some(("usb0".into(), 3)));
        assert_eq!(pick_wan(&[route(AF_INET6, 7, 1)], &pats, names), Some(("enx00e04c680001".into(), 7)));
        // unknown index (interface gone between the dump and the lookup)
        assert_eq!(pick_wan(&[route(AF_INET, 42, 0)], &pats, names), None);
        assert_eq!(pick_wan(&[], &pats, names), None);
    }

    #[test]
    fn patterns() {
        assert!(name_matches("enx*", "enx00e04c680001"));
        assert!(!name_matches("enx*", "usb0"));
        assert!(name_matches("usb0", "usb0"));
        assert!(!name_matches("usb0", "usb01"));
        assert!(name_matches("*", "anything"));
        for ok in ["usb0", "enx*", "*", "eth0.2"] {
            assert!(valid_pattern(ok), "{ok}");
        }
        for bad in ["", "a/b", "..", "abcdefghijklmnop", "us b0", "x*y"] {
            assert!(!valid_pattern(bad), "{bad}");
        }
    }

    #[test]
    fn addresses() {
        let msg = |prefix: u8, flags: u32, idx: u32, local: [u8; 4]| {
            let mut v = vec![AF_INET, prefix, 0, 0];
            v.extend_from_slice(&idx.to_ne_bytes());
            let mut b = Builder::new();
            b.put(IFA_ADDRESS, &local).put(IFA_LOCAL, &local).u32(IFA_FLAGS, flags);
            v.extend_from_slice(b.bytes());
            v
        };
        let a = parse_addr4(&msg(24, 0x80, 4, [10, 42, 0, 1])).unwrap();
        assert_eq!((a.ifindex, a.addr, a.prefix, a.secondary), (4, Ipv4Addr::new(10, 42, 0, 1), 24, false));
        assert!(a.contains(Ipv4Addr::new(10, 42, 0, 105)));
        assert!(!a.contains(Ipv4Addr::new(10, 43, 0, 105)));
        assert_eq!(a.network(), Ipv4Addr::new(10, 42, 0, 0));
        assert_eq!(a.broadcast(), Ipv4Addr::new(10, 42, 0, 255));
        let sec = parse_addr4(&msg(24, IFA_F_SECONDARY, 4, [10, 42, 0, 2])).unwrap();
        assert!(sec.secondary);
        assert!(parse_addr4(&msg(24, IFA_F_TENTATIVE, 4, [10, 42, 0, 3])).is_none());
        assert!(parse_addr4(&msg(33, 0, 4, [10, 42, 0, 3])).is_none());
        assert_eq!(primary_addr4(&[sec, a], 4), Some(a));
        assert_eq!(primary_addr4(&[sec], 4), Some(sec));
        assert_eq!(primary_addr4(&[a], 5), None);
        assert_eq!(addr_dump_request(), vec![2, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(route_dump_request(AF_INET6), vec![10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    }
}
