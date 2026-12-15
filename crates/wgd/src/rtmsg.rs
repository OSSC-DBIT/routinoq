//! rtnetlink request bodies wgd needs beyond nl80211::rtnl (address, link up): the MTU, routes
//! for peers' allowed IPs outside the interface subnet, and the VPN client's routes (any family,
//! a TOS key, a metric, a gateway or `unreachable`) with the dump parser that finds them again.
//! Pure functions, tested on any OS.
//! Constants checked against linux/rtnetlink.h and linux/if_link.h (uapi).

use crate::client::{Hop, RouteSpec};
use nl80211::attr::{Attrs, Builder};
use nl80211::consts::{AF_INET, AF_UNSPEC};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

pub const RTM_NEWROUTE: u16 = 24;
pub const RTM_DELROUTE: u16 = 25;
pub const RTA_DST: u16 = 1;
pub const RTA_OIF: u16 = 4;
pub const IFLA_MTU: u16 = 4;
pub const RT_TABLE_MAIN: u8 = 254;
pub const RTPROT_STATIC: u8 = 4;
pub const RT_SCOPE_LINK: u8 = 253;
pub const RTN_UNICAST: u8 = 1;
pub const RTN_UNREACHABLE: u8 = 7;
pub const RTM_GETROUTE: u16 = 26;
pub const RTA_GATEWAY: u16 = 5;
pub const RTA_PRIORITY: u16 = 6;
pub const RTA_TABLE: u16 = 15;
pub const RT_SCOPE_UNIVERSE: u8 = 0;
pub const AF_INET6: u8 = 10;
pub const AF_INET4: u8 = AF_INET;

/// struct ifinfomsg (no flag change) + IFLA_MTU.
pub fn mtu_payload(ifindex: u32, mtu: u32) -> Vec<u8> {
    let mut v = vec![AF_UNSPEC, 0, 0, 0];
    v.extend_from_slice(&(ifindex as i32).to_ne_bytes());
    v.extend_from_slice(&0u32.to_ne_bytes()); // ifi_flags
    v.extend_from_slice(&0u32.to_ne_bytes()); // ifi_change
    let mut b = Builder::new();
    b.u32(IFLA_MTU, mtu);
    v.extend_from_slice(b.bytes());
    v
}

/// struct rtmsg + RTA_DST + RTA_OIF: a link-scope route for `dst/prefix` through `ifindex`.
pub fn route_payload(ifindex: u32, dst: Ipv4Addr, prefix: u8) -> Vec<u8> {
    let mut v = vec![
        AF_INET,
        prefix,
        0, // rtm_src_len
        0, // rtm_tos
        RT_TABLE_MAIN,
        RTPROT_STATIC,
        RT_SCOPE_LINK,
        RTN_UNICAST,
    ];
    v.extend_from_slice(&0u32.to_ne_bytes()); // rtm_flags
    let mut b = Builder::new();
    b.put(RTA_DST, &dst.octets()).u32(RTA_OIF, ifindex);
    v.extend_from_slice(b.bytes());
    v
}

fn octets(ip: IpAddr) -> Vec<u8> {
    match ip {
        IpAddr::V4(a) => a.octets().to_vec(),
        IpAddr::V6(a) => a.octets().to_vec(),
    }
}

/// struct rtmsg + attributes for one of the client's routes (main table, protocol 83). The same
/// body serves RTM_NEWROUTE and RTM_DELROUTE (the kernel matches dst, tos, metric and table).
pub fn client_route_payload(r: &RouteSpec, proto: u8) -> Vec<u8> {
    let (kind, scope) = match r.hop {
        Hop::Dev(_) => (RTN_UNICAST, RT_SCOPE_LINK),
        Hop::Via(..) => (RTN_UNICAST, RT_SCOPE_UNIVERSE),
        Hop::Unreachable => (RTN_UNREACHABLE, RT_SCOPE_UNIVERSE),
    };
    let family = if r.dst.is_ipv4() { AF_INET } else { AF_INET6 };
    let mut v = vec![family, r.prefix, 0, r.tos, RT_TABLE_MAIN, proto, scope, kind];
    v.extend_from_slice(&0u32.to_ne_bytes()); // rtm_flags
    let mut b = Builder::new();
    if r.prefix > 0 {
        b.put(RTA_DST, &octets(r.dst));
    }
    if r.metric != 0 {
        b.u32(RTA_PRIORITY, r.metric);
    }
    match r.hop {
        Hop::Dev(oif) => {
            b.u32(RTA_OIF, oif);
        }
        Hop::Via(gw, oif) => {
            b.put(RTA_GATEWAY, &octets(gw)).u32(RTA_OIF, oif);
        }
        Hop::Unreachable => {}
    }
    v.extend_from_slice(b.bytes());
    v
}

/// The RTM_GETROUTE dump request for one family.
pub fn route_dump(family: u8) -> Vec<u8> {
    let mut v = vec![0u8; 12];
    v[0] = family;
    v
}

/// One route of a dump, with the fields wgd's client compares.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DumpedRoute {
    pub dst: IpAddr,
    pub prefix: u8,
    pub tos: u8,
    pub table: u32,
    pub proto: u8,
    pub kind: u8,
    pub metric: u32,
    pub oif: Option<u32>,
    pub gateway: Option<IpAddr>,
}

impl DumpedRoute {
    /// As a client RouteSpec (for routes with our protocol).
    pub fn spec(&self) -> Option<RouteSpec> {
        let hop = match (self.kind, self.gateway, self.oif) {
            (RTN_UNREACHABLE, _, _) => Hop::Unreachable,
            (RTN_UNICAST, Some(g), Some(o)) => Hop::Via(g, o),
            (RTN_UNICAST, None, Some(o)) => Hop::Dev(o),
            _ => return None,
        };
        Some(RouteSpec { dst: self.dst, prefix: self.prefix, tos: self.tos, metric: self.metric, hop })
    }
}

pub fn parse_route(p: &[u8]) -> Option<DumpedRoute> {
    let h = p.get(..12)?;
    let family = h[0];
    let a = Attrs::parse(&p[12..]);
    let ip = |b: &[u8]| -> Option<IpAddr> {
        match family {
            AF_INET => <[u8; 4]>::try_from(b).ok().map(|x| IpAddr::V4(Ipv4Addr::from(x))),
            AF_INET6 => <[u8; 16]>::try_from(b).ok().map(|x| IpAddr::V6(Ipv6Addr::from(x))),
            _ => None,
        }
    };
    let any = match family {
        AF_INET => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
        AF_INET6 => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        _ => return None,
    };
    Some(DumpedRoute {
        dst: a.get(RTA_DST).and_then(ip).unwrap_or(any),
        prefix: h[1],
        tos: h[3],
        table: a.u32(RTA_TABLE).unwrap_or(u32::from(h[4])),
        proto: h[5],
        kind: h[7],
        metric: a.u32(RTA_PRIORITY).unwrap_or(0),
        oif: a.u32(RTA_OIF),
        gateway: a.get(RTA_GATEWAY).and_then(ip),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mtu_request_layout() {
        let p = mtu_payload(9, 1420);
        assert_eq!(p[0], AF_UNSPEC);
        assert_eq!(i32::from_ne_bytes(p[4..8].try_into().unwrap()), 9);
        assert_eq!(&p[8..16], &[0u8; 8]);
        assert_eq!(Attrs::parse(&p[16..]).u32(IFLA_MTU), Some(1420));
    }

    #[test]
    fn route_request_layout() {
        let p = route_payload(9, Ipv4Addr::new(192, 168, 50, 0), 24);
        assert_eq!(&p[..8], &[AF_INET, 24, 0, 0, 254, 4, 253, 1]);
        assert_eq!(&p[8..12], &[0u8; 4]);
        let a = Attrs::parse(&p[12..]);
        assert_eq!(a.get(RTA_DST), Some(&[192, 168, 50, 0][..]));
        assert_eq!(a.u32(RTA_OIF), Some(9));
    }

    #[test]
    fn client_routes_round_trip_through_the_dump_parser() {
        let cases = [
            RouteSpec { dst: "0.0.0.0".parse().unwrap(), prefix: 0, tos: 0x1c, metric: 0, hop: Hop::Dev(9) },
            RouteSpec { dst: "0.0.0.0".parse().unwrap(), prefix: 0, tos: 0x1c, metric: u32::MAX, hop: Hop::Unreachable },
            RouteSpec { dst: "203.0.113.10".parse().unwrap(), prefix: 32, tos: 0, metric: 0, hop: Hop::Via("10.55.0.1".parse().unwrap(), 2) },
            RouteSpec { dst: "172.30.0.0".parse().unwrap(), prefix: 24, tos: 0, metric: 0, hop: Hop::Dev(9) },
            RouteSpec { dst: "8000::".parse().unwrap(), prefix: 1, tos: 0, metric: 0, hop: Hop::Dev(9) },
            RouteSpec { dst: "::".parse().unwrap(), prefix: 1, tos: 0, metric: u32::MAX, hop: Hop::Unreachable },
        ];
        for r in cases {
            let p = client_route_payload(&r, 83);
            let d = parse_route(&p).unwrap();
            assert_eq!((d.proto, d.table), (83, 254));
            assert_eq!(d.spec(), Some(r), "{r}");
        }
        let p = client_route_payload(&cases[0], 83);
        assert_eq!(&p[..8], &[AF_INET, 0, 0, 0x1c, 254, 83, RT_SCOPE_LINK, RTN_UNICAST], "tos byte and link scope");
        let p = client_route_payload(&cases[1], 83);
        assert_eq!(p[7], RTN_UNREACHABLE);
        assert_eq!(Attrs::parse(&p[12..]).u32(RTA_PRIORITY), Some(u32::MAX));
        assert!(!Attrs::parse(&p[12..]).has(RTA_OIF), "no device: it outlives wgc0");
        let p = client_route_payload(&cases[2], 83);
        assert_eq!(p[6], RT_SCOPE_UNIVERSE);
        assert_eq!(Attrs::parse(&p[12..]).get(RTA_GATEWAY), Some(&[10, 55, 0, 1][..]));
        assert!(parse_route(&[1, 2, 3]).is_none());
        assert!(parse_route(&[7u8; 12]).is_none(), "unknown family");
    }
}
