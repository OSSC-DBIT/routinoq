//! rtnetlink messages for routes, links and addresses: pure builders and parsers (tested on any
//! OS); the socket and the sending are in `linux::rtnl`. Constants are from linux/rtnetlink.h,
//! linux/if_link.h, linux/if_addr.h and linux/if.h (uapi), checked against the headers.

use nl80211::attr::{Attrs, Builder};
use std::net::Ipv4Addr;

pub const RTM_NEWLINK: u16 = 16;
pub const RTM_DELLINK: u16 = 17;
pub const RTM_GETLINK: u16 = 18;
pub const RTM_NEWADDR: u16 = 20;
pub const RTM_DELADDR: u16 = 21;
pub const RTM_GETADDR: u16 = 22;
pub const RTM_NEWROUTE: u16 = 24;
pub const RTM_DELROUTE: u16 = 25;
pub const RTM_GETROUTE: u16 = 26;

pub const RTA_DST: u16 = 1;
pub const RTA_OIF: u16 = 4;
pub const RTA_GATEWAY: u16 = 5;
pub const RTA_PRIORITY: u16 = 6;
pub const RTA_PREFSRC: u16 = 7;
pub const RTA_TABLE: u16 = 15;

pub const IFLA_ADDRESS: u16 = 1;
pub const IFLA_IFNAME: u16 = 3;
pub const IFLA_MTU: u16 = 4;
pub const IFLA_OPERSTATE: u16 = 16;

pub const IFA_ADDRESS: u16 = 1;
pub const IFA_LOCAL: u16 = 2;

pub const AF_UNSPEC: u8 = 0;
pub const AF_INET: u8 = 2;
pub const RTN_UNICAST: u8 = 1;
pub const RTPROT_STATIC: u8 = 4;
pub const RTPROT_DHCP: u8 = 16;
pub const RT_SCOPE_UNIVERSE: u8 = 0;
pub const RT_SCOPE_LINK: u8 = 253;
pub const RT_TABLE_MAIN: u8 = 254;

pub const IFF_UP: u32 = 1;
pub const IFF_LOWER_UP: u32 = 1 << 16;
#[cfg(test)]
pub const IF_OPER_UP: u8 = 6;

pub const RTNLGRP_LINK: u32 = 1;
pub const RTNLGRP_IPV4_IFADDR: u32 = 5;

/// One IPv4 route in the main table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteSpec {
    pub ifindex: u32,
    pub dst: Ipv4Addr,
    pub dst_len: u8,
    pub gateway: Option<Ipv4Addr>,
    pub metric: u32,
    pub proto: u8,
    pub src: Option<Ipv4Addr>,
}

impl RouteSpec {
    pub fn default_via(
        ifindex: u32,
        gw: Ipv4Addr,
        metric: u32,
        proto: u8,
        src: Option<Ipv4Addr>,
    ) -> RouteSpec {
        RouteSpec {
            ifindex,
            dst: Ipv4Addr::UNSPECIFIED,
            dst_len: 0,
            gateway: Some(gw),
            metric,
            proto,
            src,
        }
    }
    /// gw/32 on the link, for a gateway outside the leased subnet.
    pub fn host_on_link(ifindex: u32, host: Ipv4Addr, metric: u32, proto: u8) -> RouteSpec {
        RouteSpec {
            ifindex,
            dst: host,
            dst_len: 32,
            gateway: None,
            metric,
            proto,
            src: None,
        }
    }
}

/// struct rtmsg + attributes.
pub fn route_payload(r: &RouteSpec) -> Vec<u8> {
    let scope = if r.gateway.is_none() && r.dst_len > 0 {
        RT_SCOPE_LINK
    } else {
        RT_SCOPE_UNIVERSE
    };
    let mut v = vec![
        AF_INET,
        r.dst_len,
        0,
        0,
        RT_TABLE_MAIN,
        r.proto,
        scope,
        RTN_UNICAST,
    ];
    v.extend_from_slice(&0u32.to_ne_bytes()); // rtm_flags
    let mut b = Builder::new();
    b.u32(RTA_TABLE, u32::from(RT_TABLE_MAIN));
    if r.dst_len > 0 {
        b.put(RTA_DST, &r.dst.octets());
    }
    if let Some(g) = r.gateway {
        b.put(RTA_GATEWAY, &g.octets());
    }
    b.u32(RTA_OIF, r.ifindex);
    b.u32(RTA_PRIORITY, r.metric);
    if let Some(s) = r.src {
        b.put(RTA_PREFSRC, &s.octets());
    }
    v.extend_from_slice(b.bytes());
    v
}

/// A route from a dump or an event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteInfo {
    pub family: u8,
    pub dst_len: u8,
    pub table: u32,
    pub proto: u8,
    pub ifindex: Option<u32>,
    pub dst: Option<Ipv4Addr>,
    pub gateway: Option<Ipv4Addr>,
    pub metric: u32,
}

fn v4(p: &[u8]) -> Option<Ipv4Addr> {
    (p.len() == 4).then(|| Ipv4Addr::new(p[0], p[1], p[2], p[3]))
}

pub fn parse_route(p: &[u8]) -> Option<RouteInfo> {
    if p.len() < 12 {
        return None;
    }
    let a = Attrs::parse(&p[12..]);
    Some(RouteInfo {
        family: p[0],
        dst_len: p[1],
        table: a.u32(RTA_TABLE).unwrap_or(u32::from(p[4])),
        proto: p[5],
        ifindex: a.u32(RTA_OIF),
        dst: a.get(RTA_DST).and_then(v4),
        gateway: a.get(RTA_GATEWAY).and_then(v4),
        metric: a.u32(RTA_PRIORITY).unwrap_or(0),
    })
}

impl RouteInfo {
    pub fn is_default_v4(&self) -> bool {
        self.family == AF_INET && self.dst_len == 0 && self.table == u32::from(RT_TABLE_MAIN)
    }
    /// The same route as a spec, to delete it.
    pub fn to_spec(self) -> Option<RouteSpec> {
        Some(RouteSpec {
            ifindex: self.ifindex?,
            dst: self.dst.unwrap_or(Ipv4Addr::UNSPECIFIED),
            dst_len: self.dst_len,
            gateway: self.gateway,
            metric: self.metric,
            proto: self.proto,
            src: None,
        })
    }
}

/// A network interface.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkInfo {
    pub ifindex: u32,
    pub name: String,
    pub flags: u32,
    pub mac: Option<[u8; 6]>,
    pub mtu: Option<u32>,
    pub operstate: Option<u8>,
}

impl LinkInfo {
    pub fn admin_up(&self) -> bool {
        self.flags & IFF_UP != 0
    }
    /// The driver reports a link (cable / USB host / association).
    pub fn carrier(&self) -> bool {
        self.flags & IFF_LOWER_UP != 0
    }
}

pub fn parse_link(p: &[u8]) -> Option<LinkInfo> {
    if p.len() < 16 {
        return None;
    }
    let ifindex = i32::from_ne_bytes([p[4], p[5], p[6], p[7]]);
    let flags = u32::from_ne_bytes([p[8], p[9], p[10], p[11]]);
    let a = Attrs::parse(&p[16..]);
    let name = a.string(IFLA_IFNAME)?;
    Some(LinkInfo {
        ifindex: u32::try_from(ifindex).ok().filter(|&i| i > 0)?,
        name,
        flags,
        mac: a
            .get(IFLA_ADDRESS)
            .and_then(|m| <[u8; 6]>::try_from(m).ok()),
        mtu: a.u32(IFLA_MTU),
        operstate: a.u8(IFLA_OPERSTATE),
    })
}

/// An IPv4 address on an interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddrInfo {
    pub ifindex: u32,
    pub ip: Ipv4Addr,
    pub prefix: u8,
}

pub fn parse_addr(p: &[u8]) -> Option<AddrInfo> {
    if p.len() < 8 || p[0] != AF_INET {
        return None;
    }
    let a = Attrs::parse(&p[8..]);
    let ip = a
        .get(IFA_LOCAL)
        .or_else(|| a.get(IFA_ADDRESS))
        .and_then(v4)?;
    Some(AddrInfo {
        ifindex: u32::from_ne_bytes([p[4], p[5], p[6], p[7]]),
        ip,
        prefix: p[1],
    })
}

/// struct ifinfomsg changing only the MTU.
pub fn mtu_payload(ifindex: u32, mtu: u32) -> Vec<u8> {
    let mut v = vec![AF_UNSPEC, 0, 0, 0];
    v.extend_from_slice(&(ifindex as i32).to_ne_bytes());
    v.extend_from_slice(&0u32.to_ne_bytes()); // flags
    v.extend_from_slice(&0u32.to_ne_bytes()); // change mask
    let mut b = Builder::new();
    b.u32(IFLA_MTU, mtu);
    v.extend_from_slice(b.bytes());
    v
}

/// Request headers for dumps.
pub fn link_dump() -> Vec<u8> {
    vec![0u8; 16] // ifinfomsg, AF_UNSPEC
}
pub fn addr_dump() -> Vec<u8> {
    let mut v = vec![0u8; 8]; // ifaddrmsg
    v[0] = AF_INET;
    v
}
pub fn route_dump() -> Vec<u8> {
    let mut v = vec![0u8; 12]; // rtmsg
    v[0] = AF_INET;
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_route_layout() {
        let r = RouteSpec::default_via(
            4,
            Ipv4Addr::new(10, 55, 0, 1),
            10,
            RTPROT_DHCP,
            Some(Ipv4Addr::new(10, 55, 0, 23)),
        );
        let p = route_payload(&r);
        assert_eq!(
            &p[..8],
            &[
                AF_INET,
                0,
                0,
                0,
                RT_TABLE_MAIN,
                RTPROT_DHCP,
                RT_SCOPE_UNIVERSE,
                RTN_UNICAST
            ]
        );
        let a = Attrs::parse(&p[12..]);
        assert_eq!(a.get(RTA_DST), None);
        assert_eq!(a.get(RTA_GATEWAY), Some(&[10, 55, 0, 1][..]));
        assert_eq!(a.u32(RTA_OIF), Some(4));
        assert_eq!(a.u32(RTA_PRIORITY), Some(10));
        assert_eq!(a.u32(RTA_TABLE), Some(254));
        assert_eq!(a.get(RTA_PREFSRC), Some(&[10, 55, 0, 23][..]));
        // parses back to the same route
        let info = parse_route(&p).unwrap();
        assert!(info.is_default_v4());
        assert_eq!(
            info.to_spec().map(|s| (s.ifindex, s.gateway, s.metric)),
            Some((4, r.gateway, 10))
        );
    }

    #[test]
    fn host_route_is_link_scope() {
        let p = route_payload(&RouteSpec::host_on_link(
            4,
            Ipv4Addr::new(192, 168, 9, 1),
            10,
            RTPROT_DHCP,
        ));
        assert_eq!((p[1], p[6]), (32, RT_SCOPE_LINK));
        assert_eq!(
            Attrs::parse(&p[12..]).get(RTA_DST),
            Some(&[192, 168, 9, 1][..])
        );
    }

    #[test]
    fn link_parsing() {
        let mut p = vec![AF_UNSPEC, 0, 1, 0];
        p.extend_from_slice(&5i32.to_ne_bytes());
        p.extend_from_slice(&(IFF_UP | IFF_LOWER_UP).to_ne_bytes());
        p.extend_from_slice(&0u32.to_ne_bytes());
        let mut b = Builder::new();
        b.string(IFLA_IFNAME, "usb0")
            .put(IFLA_ADDRESS, &[2, 0x55, 0x4e, 0x4f, 0x51, 1])
            .u32(IFLA_MTU, 1500)
            .u8(IFLA_OPERSTATE, IF_OPER_UP);
        p.extend_from_slice(b.bytes());
        let l = parse_link(&p).unwrap();
        assert_eq!(
            (l.ifindex, l.name.as_str(), l.mtu, l.operstate),
            (5, "usb0", Some(1500), Some(IF_OPER_UP))
        );
        assert!(l.admin_up() && l.carrier());
        assert_eq!(l.mac, Some([2, 0x55, 0x4e, 0x4f, 0x51, 1]));
        assert!(parse_link(&p[..10]).is_none());
        let mut neg = p.clone();
        neg[4..8].copy_from_slice(&(-1i32).to_ne_bytes());
        assert!(parse_link(&neg).is_none());
    }

    #[test]
    fn addr_parsing() {
        let mut p = vec![AF_INET, 24, 0, 0];
        p.extend_from_slice(&7u32.to_ne_bytes());
        let mut b = Builder::new();
        b.put(IFA_ADDRESS, &[192, 168, 0, 107])
            .put(IFA_LOCAL, &[192, 168, 0, 107]);
        p.extend_from_slice(b.bytes());
        assert_eq!(
            parse_addr(&p),
            Some(AddrInfo {
                ifindex: 7,
                ip: Ipv4Addr::new(192, 168, 0, 107),
                prefix: 24
            })
        );
        let mut v6 = p.clone();
        v6[0] = 10;
        assert_eq!(parse_addr(&v6), None);
    }

    #[test]
    fn mtu_request() {
        let p = mtu_payload(3, 1400);
        assert_eq!(i32::from_ne_bytes(p[4..8].try_into().unwrap()), 3);
        assert_eq!(Attrs::parse(&p[16..]).u32(IFLA_MTU), Some(1400));
    }

    #[test]
    fn garbage_never_panics() {
        let mut s = 7u32;
        for n in 0..400 {
            let b: Vec<u8> = (0..n % 64)
                .map(|_| {
                    s ^= s << 13;
                    s ^= s >> 17;
                    s ^= s << 5;
                    s as u8
                })
                .collect();
            let _ = (parse_route(&b), parse_link(&b), parse_addr(&b));
        }
    }
}
