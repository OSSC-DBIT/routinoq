//! Client address -> MAC for the per-client DNS profiles. IPv4 clients are found in the LAN's
//! lease table first; everything else (IPv6 clients, which phones use for DNS through RDNSS, and
//! IPv4 hosts with a fixed address) through the kernel's neighbour table: an RTM_GETNEIGH dump
//! over rtnetlink, refreshed in the background every few seconds and soon after a miss.
//!
//! Parsing the dump is pure (tested everywhere); the dump itself is Linux only.

use crate::config::Mac;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Instant;

pub const RTM_GETNEIGH: u16 = 30;
const NDA_DST: u16 = 1;
const NDA_LLADDR: u16 = 2;
const NUD_INCOMPLETE: u16 = 0x01;
const NUD_FAILED: u16 = 0x20;
const NUD_NOARP: u16 = 0x40;
const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;

/// Netlink attributes (struct rtattr: u16 len, u16 type, payload, padded to 4) after `off`.
pub fn attrs(p: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 4 <= p.len() {
        let len = usize::from(u16::from_ne_bytes([p[i], p[i + 1]]));
        let ty = u16::from_ne_bytes([p[i + 2], p[i + 3]]) & 0x3fff;
        if len < 4 || i + len > p.len() {
            break;
        }
        out.push((ty, &p[i + 4..i + len]));
        i += (len + 3) & !3;
    }
    out
}

/// One RTM_NEWNEIGH payload (struct ndmsg + NDA_*): (address, MAC) of a usable entry.
pub fn parse_neigh(p: &[u8]) -> Option<(IpAddr, Mac)> {
    if p.len() < 12 {
        return None;
    }
    let family = p[0];
    let state = u16::from_ne_bytes([p[8], p[9]]);
    if state & (NUD_INCOMPLETE | NUD_FAILED | NUD_NOARP) != 0 {
        return None;
    }
    let mut ip = None;
    let mut mac = None;
    for (ty, v) in attrs(&p[12..]) {
        match ty {
            NDA_DST => {
                ip = match (family, v.len()) {
                    (AF_INET, 4) => Some(IpAddr::V4(Ipv4Addr::new(v[0], v[1], v[2], v[3]))),
                    (AF_INET6, 16) => <[u8; 16]>::try_from(v).ok().map(|a| IpAddr::V6(Ipv6Addr::from(a))),
                    _ => None,
                }
            }
            NDA_LLADDR if v.len() == 6 => mac = <[u8; 6]>::try_from(v).ok(),
            _ => {}
        }
    }
    let mac = mac.filter(|m| *m != [0; 6] && m[0] & 1 == 0)?;
    Some((ip?, mac))
}

/// The ndmsg of a dump request for every family.
pub fn dump_request() -> Vec<u8> {
    vec![0u8; 12]
}

/// IPv4-mapped IPv6 addresses (::ffff:a.b.c.d) as plain IPv4.
pub fn canonical(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        v4 => v4,
    }
}

/// The neighbour table as last read.
#[derive(Default)]
pub struct Neighbours {
    map: HashMap<IpAddr, Mac>,
    /// The last dump worked (else IPv6 clients are not refused: nothing could identify them).
    pub ok: bool,
    pub refreshed: Option<Instant>,
    pub dumps: u64,
}

/// How a client was (not) identified.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    Mac(Mac),
    /// Not in the lease table nor the neighbour table (yet).
    Unknown,
}

impl Neighbours {
    pub fn set(&mut self, entries: Vec<(IpAddr, Mac)>, now: Instant) {
        self.map = entries.into_iter().map(|(i, m)| (canonical(i), m)).collect();
        self.ok = true;
        self.refreshed = Some(now);
        self.dumps += 1;
    }

    pub fn failed(&mut self, now: Instant) {
        self.ok = false;
        self.refreshed = Some(now);
    }

    pub fn get(&self, ip: IpAddr) -> Option<Mac> {
        self.map.get(&canonical(ip)).copied()
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }
}

#[cfg(target_os = "linux")]
pub fn dump() -> std::io::Result<Vec<(IpAddr, Mac)>> {
    use nl80211::consts::{NETLINK_ROUTE, NLM_F_DUMP};
    let mut s = nl80211::socket::Socket::open(NETLINK_ROUTE)?;
    Ok(s.request(RTM_GETNEIGH, NLM_F_DUMP, &dump_request())?.iter().filter_map(|p| parse_neigh(p)).collect())
}

#[cfg(not(target_os = "linux"))]
pub fn dump() -> std::io::Result<Vec<(IpAddr, Mac)>> {
    Err(std::io::Error::other("the neighbour table is read on Linux only"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn rta(ty: u16, v: &[u8]) -> Vec<u8> {
        let mut o = ((4 + v.len()) as u16).to_ne_bytes().to_vec();
        o.extend_from_slice(&ty.to_ne_bytes());
        o.extend_from_slice(v);
        while o.len() % 4 != 0 {
            o.push(0);
        }
        o
    }

    /// An RTM_NEWNEIGH payload as the kernel sends it.
    pub fn neigh_msg(family: u8, ip: &[u8], mac: Option<[u8; 6]>, state: u16) -> Vec<u8> {
        let mut p = vec![family, 0, 0, 0];
        p.extend_from_slice(&3i32.to_ne_bytes());
        p.extend_from_slice(&state.to_ne_bytes());
        p.extend_from_slice(&[0, 1]);
        p.extend(rta(NDA_DST, ip));
        if let Some(m) = mac {
            p.extend(rta(NDA_LLADDR, &m));
        }
        p.extend(rta(8, &[0; 16])); // NDA_CACHEINFO, ignored
        p
    }

    #[test]
    fn parses_kernel_entries() {
        let v6: Ipv6Addr = "fd12:3456:789a::42".parse().unwrap();
        let m = [0x02, 0x11, 0x22, 0x33, 0x44, 0x55];
        assert_eq!(parse_neigh(&neigh_msg(AF_INET6, &v6.octets(), Some(m), 0x02)), Some((IpAddr::V6(v6), m)), "REACHABLE");
        assert_eq!(parse_neigh(&neigh_msg(AF_INET6, &v6.octets(), Some(m), 0x04)), Some((IpAddr::V6(v6), m)), "STALE counts");
        assert_eq!(parse_neigh(&neigh_msg(AF_INET, &[10, 42, 0, 7], Some(m), 0x02)), Some((IpAddr::V4(Ipv4Addr::new(10, 42, 0, 7)), m)));
        assert_eq!(parse_neigh(&neigh_msg(AF_INET6, &v6.octets(), None, 0x01)), None, "INCOMPLETE: no MAC yet");
        assert_eq!(parse_neigh(&neigh_msg(AF_INET6, &v6.octets(), Some(m), 0x20)), None, "FAILED");
        assert_eq!(parse_neigh(&neigh_msg(AF_INET6, &v6.octets(), Some([0x33, 0x33, 0, 0, 0, 1]), 0x40)), None, "multicast / NOARP");
        assert_eq!(parse_neigh(&[1, 2, 3]), None);
        assert_eq!(parse_neigh(&neigh_msg(AF_INET, &[1, 2], Some(m), 2)), None);
        let mut n = Neighbours::default();
        let t = Instant::now();
        assert!(n.refreshed.is_none() && !n.ok);
        n.set(vec![(IpAddr::V6(v6), m), (IpAddr::V6("::ffff:10.42.0.9".parse().unwrap()), [2, 0, 0, 0, 0, 9])], t);
        assert_eq!(n.get(IpAddr::V6(v6)), Some(m));
        assert_eq!(n.get(IpAddr::V4(Ipv4Addr::new(10, 42, 0, 9))), Some([2, 0, 0, 0, 0, 9]), "mapped addresses are IPv4");
        assert!(n.ok && n.refreshed == Some(t) && n.len() == 2 && n.dumps == 1);
        n.failed(t);
        assert!(!n.ok && n.get(IpAddr::V6(v6)).is_some(), "a failed dump keeps the last table");
        assert_eq!(dump_request().len(), 12);
    }
}
