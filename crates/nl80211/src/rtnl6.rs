//! IPv6 rtnetlink for the router's IPv6 (wand: WAN routes, routerd: LAN addresses): addresses
//! with lifetimes, flags and an owner protocol, unicast and unreachable routes, and dumps. Request
//! bodies and parsers are pure (tested everywhere); the socket is Linux only.
//!
//! Constants are from the Linux uapi headers (linux/rtnetlink.h, linux/if_addr.h), checked
//! against the copies zig bundles.

use crate::attr::{Attrs, Builder};
use std::net::Ipv6Addr;

pub const AF_INET6: u8 = 10;

pub const RTM_NEWADDR: u16 = 20;
pub const RTM_DELADDR: u16 = 21;
pub const RTM_GETADDR: u16 = 22;
pub const RTM_NEWROUTE: u16 = 24;
pub const RTM_DELROUTE: u16 = 25;
pub const RTM_GETROUTE: u16 = 26;

pub const IFA_ADDRESS: u16 = 1;
pub const IFA_LOCAL: u16 = 2;
pub const IFA_CACHEINFO: u16 = 6;
pub const IFA_FLAGS: u16 = 8;
pub const IFA_PROTO: u16 = 11;

pub const IFA_F_TEMPORARY: u32 = 0x01;
pub const IFA_F_NODAD: u32 = 0x02;
pub const IFA_F_OPTIMISTIC: u32 = 0x04;
pub const IFA_F_DADFAILED: u32 = 0x08;
pub const IFA_F_DEPRECATED: u32 = 0x20;
pub const IFA_F_TENTATIVE: u32 = 0x40;
pub const IFA_F_PERMANENT: u32 = 0x80;
pub const IFA_F_NOPREFIXROUTE: u32 = 0x200;

pub const RTA_DST: u16 = 1;
pub const RTA_OIF: u16 = 4;
pub const RTA_GATEWAY: u16 = 5;
pub const RTA_PRIORITY: u16 = 6;
pub const RTA_CACHEINFO: u16 = 12;
pub const RTA_TABLE: u16 = 15;
pub const RTA_PREF: u16 = 20;
pub const RTA_EXPIRES: u16 = 23;

pub const RTN_UNICAST: u8 = 1;
pub const RTN_UNREACHABLE: u8 = 7;

pub const RTPROT_KERNEL: u8 = 2;
pub const RTPROT_STATIC: u8 = 4;
pub const RTPROT_RA: u8 = 9;
pub const RTPROT_DHCP: u8 = 16;

pub const RT_SCOPE_UNIVERSE: u8 = 0;
pub const RT_SCOPE_LINK: u8 = 253;
pub const RT_SCOPE_HOST: u8 = 254;
pub const RT_TABLE_MAIN: u8 = 254;

pub const RTNLGRP_IPV6_IFADDR: u32 = 9;
pub const RTNLGRP_IPV6_ROUTE: u32 = 11;

/// An address or route lifetime of "forever".
pub const INFINITE: u32 = u32::MAX;

/// An IPv6 address on an interface (RTM_NEWADDR / a dump entry).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Addr6 {
    pub ifindex: u32,
    pub ip: Ipv6Addr,
    pub prefix: u8,
    pub scope: u8,
    /// IFA_F_* (IFA_FLAGS when present, else the 8-bit header field)
    pub flags: u32,
    /// Seconds left; INFINITE for permanent addresses.
    pub preferred: u32,
    pub valid: u32,
    /// IFA_PROTO: who added it (0 when the kernel does not report it).
    pub proto: u8,
}

impl Addr6 {
    pub fn tentative(&self) -> bool {
        self.flags & (IFA_F_TENTATIVE | IFA_F_DADFAILED) != 0
    }
    pub fn is_link_local(&self) -> bool {
        self.ip.segments()[0] & 0xffc0 == 0xfe80
    }
}

/// struct ifaddrmsg + attributes for adding (or replacing) an address. `preferred`/`valid` of
/// INFINITE give a permanent address; `proto` marks the owner (IFA_PROTO, Linux 6.1+; older
/// kernels ignore it).
pub fn addr6_payload(ifindex: u32, ip: Ipv6Addr, prefix: u8, flags: u32, preferred: u32, valid: u32, proto: Option<u8>) -> Vec<u8> {
    let mut v = vec![AF_INET6, prefix, (flags & 0xff) as u8, RT_SCOPE_UNIVERSE];
    v.extend_from_slice(&ifindex.to_ne_bytes());
    let mut b = Builder::new();
    b.put(IFA_LOCAL, &ip.octets()).put(IFA_ADDRESS, &ip.octets()).u32(IFA_FLAGS, flags);
    if preferred != INFINITE || valid != INFINITE {
        let mut ci = Vec::with_capacity(16);
        ci.extend_from_slice(&preferred.min(valid).to_ne_bytes());
        ci.extend_from_slice(&valid.to_ne_bytes());
        ci.extend_from_slice(&[0u8; 8]); // cstamp, tstamp: ignored on input
        b.put(IFA_CACHEINFO, &ci);
    }
    if let Some(p) = proto {
        b.u8(IFA_PROTO, p);
    }
    v.extend_from_slice(b.bytes());
    v
}

/// struct ifaddrmsg + IFA_LOCAL for deleting an address.
pub fn del_addr6_payload(ifindex: u32, ip: Ipv6Addr, prefix: u8) -> Vec<u8> {
    let mut v = vec![AF_INET6, prefix, 0, RT_SCOPE_UNIVERSE];
    v.extend_from_slice(&ifindex.to_ne_bytes());
    let mut b = Builder::new();
    b.put(IFA_LOCAL, &ip.octets()).put(IFA_ADDRESS, &ip.octets());
    v.extend_from_slice(b.bytes());
    v
}

fn v6(p: &[u8]) -> Option<Ipv6Addr> {
    <[u8; 16]>::try_from(p).ok().map(Ipv6Addr::from)
}

pub fn parse_addr6(p: &[u8]) -> Option<Addr6> {
    if p.len() < 8 || p[0] != AF_INET6 {
        return None;
    }
    let a = Attrs::parse(&p[8..]);
    let ip = a.get(IFA_LOCAL).or_else(|| a.get(IFA_ADDRESS)).and_then(v6)?;
    let (preferred, valid) = match a.get(IFA_CACHEINFO) {
        Some(c) if c.len() >= 8 => (
            u32::from_ne_bytes([c[0], c[1], c[2], c[3]]),
            u32::from_ne_bytes([c[4], c[5], c[6], c[7]]),
        ),
        _ => (INFINITE, INFINITE),
    };
    Some(Addr6 {
        ifindex: u32::from_ne_bytes([p[4], p[5], p[6], p[7]]),
        ip,
        prefix: p[1],
        scope: p[3],
        flags: a.u32(IFA_FLAGS).unwrap_or(u32::from(p[2])),
        preferred,
        valid,
        proto: a.u8(IFA_PROTO).unwrap_or(0),
    })
}

/// An IPv6 route in the main table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Route6 {
    pub dst: Ipv6Addr,
    pub dst_len: u8,
    pub gateway: Option<Ipv6Addr>,
    pub ifindex: Option<u32>,
    pub metric: u32,
    pub proto: u8,
    /// RTN_UNICAST or RTN_UNREACHABLE
    pub kind: u8,
    pub table: u32,
    /// Seconds until the kernel removes it (RA routes); None: no expiry.
    pub expires: Option<u32>,
    /// RFC 4191 router preference (RTA_PREF: 0 medium, 1 high, 3 low), when reported.
    pub pref: Option<u8>,
}

impl Route6 {
    pub fn default_via(gateway: Ipv6Addr, ifindex: u32, metric: u32, proto: u8, expires: Option<u32>) -> Route6 {
        Route6 {
            dst: Ipv6Addr::UNSPECIFIED,
            dst_len: 0,
            gateway: Some(gateway),
            ifindex: Some(ifindex),
            metric,
            proto,
            kind: RTN_UNICAST,
            table: u32::from(RT_TABLE_MAIN),
            expires,
            pref: None,
        }
    }
    /// An unreachable route: packets to `dst/len` get ICMPv6 unreachable instead of following the
    /// default route (RFC 7084 WPD-5 for a delegated prefix).
    pub fn unreachable(dst: Ipv6Addr, dst_len: u8, metric: u32, proto: u8) -> Route6 {
        Route6 {
            dst,
            dst_len,
            gateway: None,
            ifindex: None,
            metric,
            proto,
            kind: RTN_UNREACHABLE,
            table: u32::from(RT_TABLE_MAIN),
            expires: None,
            pref: None,
        }
    }
    pub fn is_default(&self) -> bool {
        self.dst_len == 0 && self.table == u32::from(RT_TABLE_MAIN)
    }
}

/// struct rtmsg + attributes (add, replace or delete).
pub fn route6_payload(r: &Route6) -> Vec<u8> {
    let scope = if r.kind == RTN_UNICAST && r.gateway.is_none() && r.dst_len > 0 { RT_SCOPE_LINK } else { RT_SCOPE_UNIVERSE };
    let mut v = vec![AF_INET6, r.dst_len, 0, 0, RT_TABLE_MAIN, r.proto, scope, r.kind];
    v.extend_from_slice(&0u32.to_ne_bytes()); // rtm_flags
    let mut b = Builder::new();
    b.u32(RTA_TABLE, r.table);
    if r.dst_len > 0 {
        b.put(RTA_DST, &r.dst.octets());
    }
    if let Some(g) = r.gateway {
        b.put(RTA_GATEWAY, &g.octets());
    }
    if let Some(i) = r.ifindex {
        b.u32(RTA_OIF, i);
    }
    b.u32(RTA_PRIORITY, r.metric);
    if let Some(e) = r.expires {
        b.u32(RTA_EXPIRES, e);
    }
    v.extend_from_slice(b.bytes());
    v
}

pub fn parse_route6(p: &[u8]) -> Option<Route6> {
    if p.len() < 12 || p[0] != AF_INET6 {
        return None;
    }
    let a = Attrs::parse(&p[12..]);
    // struct rta_cacheinfo: clntref, lastuse, expires (s32, clock ticks of 1/100 s), ...
    let expires = a.get(RTA_CACHEINFO).filter(|c| c.len() >= 12).and_then(|c| {
        let e = i32::from_ne_bytes([c[8], c[9], c[10], c[11]]);
        (e > 0).then(|| (e as u32).div_ceil(100))
    });
    Some(Route6 {
        dst: a.get(RTA_DST).and_then(v6).unwrap_or(Ipv6Addr::UNSPECIFIED),
        dst_len: p[1],
        gateway: a.get(RTA_GATEWAY).and_then(v6),
        ifindex: a.u32(RTA_OIF),
        metric: a.u32(RTA_PRIORITY).unwrap_or(0),
        proto: p[5],
        kind: p[7],
        table: a.u32(RTA_TABLE).unwrap_or(u32::from(p[4])),
        expires,
        pref: a.u8(RTA_PREF),
    })
}

/// Request headers for dumps of IPv6 addresses and routes.
pub fn addr6_dump() -> Vec<u8> {
    let mut v = vec![0u8; 8];
    v[0] = AF_INET6;
    v
}
pub fn route6_dump() -> Vec<u8> {
    let mut v = vec![0u8; 12];
    v[0] = AF_INET6;
    v
}

/// For an rtnetlink event: None if it is not an IPv6 address or route event, else the interface
/// it concerns (an address's interface, a route's output interface; None for a route without one).
pub fn event_ifindex6(ty: u16, p: &[u8]) -> Option<Option<u32>> {
    match ty {
        RTM_NEWADDR | RTM_DELADDR => parse_addr6(p).map(|a| Some(a.ifindex)),
        RTM_NEWROUTE | RTM_DELROUTE => parse_route6(p).map(|r| r.ifindex),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
pub use sock::Route6Sock;

#[cfg(target_os = "linux")]
mod sock {
    use super::*;
    use crate::consts::{NETLINK_ROUTE, NLM_F_CREATE, NLM_F_DUMP, NLM_F_REPLACE};
    use std::io;

    fn ok_if(r: io::Result<Vec<Vec<u8>>>, benign: &[i32]) -> io::Result<()> {
        match r {
            Err(e) if e.raw_os_error().is_some_and(|c| benign.contains(&c)) => Ok(()),
            r => r.map(drop),
        }
    }

    /// An rtnetlink socket for IPv6 requests.
    pub struct Route6Sock {
        sock: crate::socket::Socket,
    }

    impl Route6Sock {
        pub fn open() -> io::Result<Route6Sock> {
            Ok(Route6Sock { sock: crate::socket::Socket::open(NETLINK_ROUTE)? })
        }
        pub fn addrs(&mut self) -> io::Result<Vec<Addr6>> {
            Ok(self.sock.request(RTM_GETADDR, NLM_F_DUMP, &addr6_dump())?.iter().filter_map(|p| parse_addr6(p)).collect())
        }
        pub fn routes(&mut self) -> io::Result<Vec<Route6>> {
            Ok(self.sock.request(RTM_GETROUTE, NLM_F_DUMP, &route6_dump())?.iter().filter_map(|p| parse_route6(p)).collect())
        }
        /// Add or update an address (lifetimes, flags, owner).
        #[allow(clippy::too_many_arguments)]
        pub fn add_addr(&mut self, ifindex: u32, ip: Ipv6Addr, prefix: u8, flags: u32, preferred: u32, valid: u32, proto: Option<u8>) -> io::Result<()> {
            self.sock
                .request(RTM_NEWADDR, NLM_F_CREATE | NLM_F_REPLACE, &addr6_payload(ifindex, ip, prefix, flags, preferred, valid, proto))
                .map(drop)
        }
        /// Remove an address; Ok if it is already gone.
        pub fn del_addr(&mut self, ifindex: u32, ip: Ipv6Addr, prefix: u8) -> io::Result<()> {
            ok_if(
                self.sock.request(RTM_DELADDR, 0, &del_addr6_payload(ifindex, ip, prefix)),
                &[libc::EADDRNOTAVAIL, libc::ENOENT, libc::ENODEV],
            )
        }
        /// Add or replace a route (same table, destination and metric = the same route).
        pub fn replace_route(&mut self, r: &Route6) -> io::Result<()> {
            self.sock.request(RTM_NEWROUTE, NLM_F_CREATE | NLM_F_REPLACE, &route6_payload(r)).map(drop)
        }
        /// Delete a route; Ok if it is already gone.
        pub fn del_route(&mut self, r: &Route6) -> io::Result<()> {
            let mut d = *r;
            d.expires = None;
            ok_if(self.sock.request(RTM_DELROUTE, 0, &route6_payload(&d)), &[libc::ESRCH, libc::ENOENT, libc::ENODEV])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(s: &str) -> Ipv6Addr {
        s.parse().unwrap()
    }

    #[test]
    fn address_request_layout_and_round_trip() {
        let p = addr6_payload(5, ip("fd12:3456:789a:1::1"), 64, IFA_F_NODAD, 2700, 5400, Some(0x52));
        assert_eq!(&p[..4], &[AF_INET6, 64, IFA_F_NODAD as u8, RT_SCOPE_UNIVERSE]);
        assert_eq!(u32::from_ne_bytes(p[4..8].try_into().unwrap()), 5);
        let a = Attrs::parse(&p[8..]);
        assert_eq!(a.get(IFA_LOCAL), Some(&ip("fd12:3456:789a:1::1").octets()[..]));
        assert_eq!(a.u32(IFA_FLAGS), Some(IFA_F_NODAD));
        assert_eq!(a.u8(IFA_PROTO), Some(0x52));
        let ci = a.get(IFA_CACHEINFO).unwrap();
        assert_eq!(ci.len(), 16);
        let back = parse_addr6(&p).unwrap();
        assert_eq!((back.ifindex, back.prefix, back.flags, back.preferred, back.valid, back.proto), (5, 64, IFA_F_NODAD, 2700, 5400, 0x52));
        // permanent: no cacheinfo at all; preferred never exceeds valid
        let perm = addr6_payload(5, ip("2001:db8::1"), 64, 0, INFINITE, INFINITE, None);
        assert!(Attrs::parse(&perm[8..]).get(IFA_CACHEINFO).is_none());
        assert!(Attrs::parse(&perm[8..]).get(IFA_PROTO).is_none());
        let odd = parse_addr6(&addr6_payload(5, ip("2001:db8::1"), 64, 0, 9000, 60, None)).unwrap();
        assert_eq!((odd.preferred, odd.valid), (60, 60));
        // v4 payloads are not IPv6 addresses
        let mut v4 = p.clone();
        v4[0] = 2;
        assert!(parse_addr6(&v4).is_none());
        let d = del_addr6_payload(5, ip("2001:db8::1"), 64);
        assert_eq!(parse_addr6(&d).unwrap().ip, ip("2001:db8::1"));
    }

    #[test]
    fn address_flags() {
        let mut a = parse_addr6(&addr6_payload(2, ip("fe80::1"), 64, IFA_F_TENTATIVE, INFINITE, INFINITE, None)).unwrap();
        assert!(a.tentative() && a.is_link_local());
        a.flags = IFA_F_PERMANENT;
        assert!(!a.tentative());
    }

    #[test]
    fn route_layouts() {
        let r = Route6::default_via(ip("fe80::1"), 4, 10, RTPROT_RA, Some(1800));
        let p = route6_payload(&r);
        assert_eq!(&p[..8], &[AF_INET6, 0, 0, 0, RT_TABLE_MAIN, RTPROT_RA, RT_SCOPE_UNIVERSE, RTN_UNICAST]);
        let a = Attrs::parse(&p[12..]);
        assert_eq!(a.get(RTA_DST), None);
        assert_eq!(a.get(RTA_GATEWAY), Some(&ip("fe80::1").octets()[..]));
        assert_eq!((a.u32(RTA_OIF), a.u32(RTA_PRIORITY), a.u32(RTA_EXPIRES), a.u32(RTA_TABLE)), (Some(4), Some(10), Some(1800), Some(254)));
        let back = parse_route6(&p).unwrap();
        assert!(back.is_default());
        assert_eq!((back.gateway, back.ifindex, back.metric, back.proto, back.kind), (Some(ip("fe80::1")), Some(4), 10, RTPROT_RA, RTN_UNICAST));
        let u = Route6::unreachable(ip("2001:db8:100::"), 56, 1024, RTPROT_DHCP);
        let p = route6_payload(&u);
        assert_eq!((p[1], p[5], p[6], p[7]), (56, RTPROT_DHCP, RT_SCOPE_UNIVERSE, RTN_UNREACHABLE));
        let a = Attrs::parse(&p[12..]);
        assert_eq!(a.get(RTA_DST), Some(&ip("2001:db8:100::").octets()[..]));
        assert!(a.get(RTA_OIF).is_none() && a.get(RTA_EXPIRES).is_none());
        assert_eq!(parse_route6(&p).unwrap().dst, ip("2001:db8:100::"));
    }

    #[test]
    fn route_dump_entry_with_cacheinfo_and_pref() {
        // what the kernel sends for an RA default route: rtmsg + table, gateway, oif, priority,
        // cacheinfo (expires in 1/100 s) and pref
        let mut p = vec![AF_INET6, 0, 0, 0, RT_TABLE_MAIN, RTPROT_RA, RT_SCOPE_UNIVERSE, RTN_UNICAST];
        p.extend_from_slice(&0u32.to_ne_bytes());
        let mut ci = Vec::new();
        for v in [0u32, 0, 179_950, 0, 0, 0, 0, 0] {
            ci.extend_from_slice(&v.to_ne_bytes());
        }
        let mut b = Builder::new();
        b.u32(RTA_TABLE, 254).put(RTA_GATEWAY, &ip("fe80::2").octets()).u32(RTA_OIF, 3).u32(RTA_PRIORITY, 1024).put(RTA_CACHEINFO, &ci).u8(RTA_PREF, 1);
        p.extend_from_slice(b.bytes());
        let r = parse_route6(&p).unwrap();
        assert_eq!((r.expires, r.pref, r.metric, r.ifindex), (Some(1800), Some(1), 1024, Some(3)));
        assert_eq!(event_ifindex6(RTM_NEWROUTE, &p), Some(Some(3)));
        assert_eq!(event_ifindex6(RTM_NEWADDR, &addr6_payload(7, ip("::1"), 128, 0, INFINITE, INFINITE, None)), Some(Some(7)));
        assert_eq!(event_ifindex6(16, &p), None);
    }

    #[test]
    fn garbage_never_panics() {
        let mut s = 11u32;
        for n in 0..400 {
            let mut b: Vec<u8> = (0..n % 80)
                .map(|_| {
                    s ^= s << 13;
                    s ^= s >> 17;
                    s ^= s << 5;
                    s as u8
                })
                .collect();
            if let Some(f) = b.first_mut() {
                *f = AF_INET6;
            }
            let _ = (parse_addr6(&b), parse_route6(&b));
        }
    }
}
