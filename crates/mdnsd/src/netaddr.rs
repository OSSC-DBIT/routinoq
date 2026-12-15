//! rtnetlink address messages (struct ifaddrmsg + IFA_* attributes), parsed on any OS so the
//! parsing is tested on the Mac too. The Linux side sends RTM_GETADDR dumps and listens for
//! RTNLGRP_*_IFADDR / RTNLGRP_LINK events with the nl80211 crate's socket.

use crate::records::IfAddrs;
use nl80211::attr::Attrs;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

// From <linux/rtnetlink.h> and <linux/if_addr.h> (not in nl80211::consts).
pub const RTM_GETADDR: u16 = 22;
pub const RTNLGRP_LINK: u32 = 1;
pub const RTNLGRP_IPV4_IFADDR: u32 = 5;
pub const RTNLGRP_IPV6_IFADDR: u32 = 9;
const IFA_ADDRESS: u16 = 1;
const IFA_LOCAL: u16 = 2;
const IFA_FLAGS: u16 = 8;
const IFA_F_DADFAILED: u32 = 0x08;
const IFA_F_DEPRECATED: u32 = 0x20;
const IFA_F_TENTATIVE: u32 = 0x40;
const AF_INET: u8 = 2;
const AF_INET6: u8 = 10;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IfAddr {
    pub ifindex: u32,
    pub addr: IpAddr,
    pub prefix: u8,
    pub flags: u32,
}

impl IfAddr {
    /// Not usable while IPv6 duplicate address detection runs or after it failed; deprecated
    /// addresses are skipped too (they are on their way out).
    pub fn usable(&self) -> bool {
        self.flags & (IFA_F_TENTATIVE | IFA_F_DADFAILED | IFA_F_DEPRECATED) == 0
    }
}

/// The RTM_GETADDR dump request body: an all-zero ifaddrmsg (AF_UNSPEC: both families).
pub fn dump_request() -> Vec<u8> {
    vec![0; 8]
}

/// One RTM_NEWADDR payload; None for other families or malformed messages.
pub fn parse(p: &[u8]) -> Option<IfAddr> {
    let h = p.get(..8)?;
    let (family, prefix, hflags) = (h[0], h[1], u32::from(h[2]));
    let ifindex = u32::from_ne_bytes([h[4], h[5], h[6], h[7]]);
    let a = Attrs::parse(p.get(8..)?);
    let flags = a.u32(IFA_FLAGS).unwrap_or(hflags);
    let addr = match family {
        // IFA_LOCAL is the interface's own address (IFA_ADDRESS is the peer on point-to-point)
        AF_INET => {
            let b: [u8; 4] = a.get(IFA_LOCAL).or_else(|| a.get(IFA_ADDRESS))?.try_into().ok()?;
            if prefix > 32 {
                return None;
            }
            IpAddr::V4(Ipv4Addr::from(b))
        }
        AF_INET6 => {
            let b: [u8; 16] = a.get(IFA_ADDRESS).or_else(|| a.get(IFA_LOCAL))?.try_into().ok()?;
            if prefix > 128 {
                return None;
            }
            IpAddr::V6(Ipv6Addr::from(b))
        }
        _ => return None,
    };
    Some(IfAddr { ifindex, addr, prefix, flags })
}

/// The usable addresses of one interface, in a stable order.
pub fn of_interface(all: &[IfAddr], ifindex: u32, ipv6: bool) -> IfAddrs {
    let mut out = IfAddrs::default();
    for a in all.iter().filter(|a| a.ifindex == ifindex && a.usable()) {
        match a.addr {
            IpAddr::V4(v4) => out.v4.push((v4, a.prefix)),
            IpAddr::V6(v6) if ipv6 && !v6.is_loopback() && !v6.is_unspecified() => out.v6.push((v6, a.prefix)),
            IpAddr::V6(_) => {}
        }
    }
    out.v4.sort();
    out.v4.dedup();
    out.v6.sort();
    out.v6.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use nl80211::attr::Builder;

    fn msg(family: u8, prefix: u8, flags: u8, index: u32, attrs: &[(u16, &[u8])]) -> Vec<u8> {
        let mut v = vec![family, prefix, flags, 0];
        v.extend_from_slice(&index.to_ne_bytes());
        let mut b = Builder::new();
        for (t, p) in attrs {
            b.put(*t, p);
        }
        v.extend_from_slice(b.bytes());
        v
    }

    #[test]
    fn parses_v4_and_v6() {
        let v4 = msg(AF_INET, 24, 0, 3, &[(IFA_ADDRESS, &[10, 42, 0, 9]), (IFA_LOCAL, &[10, 42, 0, 1])]);
        assert_eq!(parse(&v4), Some(IfAddr { ifindex: 3, addr: "10.42.0.1".parse().unwrap(), prefix: 24, flags: 0 }));
        let ll: Ipv6Addr = "fe80::1".parse().unwrap();
        let v6 = msg(AF_INET6, 64, 0, 3, &[(IFA_ADDRESS, &ll.octets()), (IFA_FLAGS, &IFA_F_TENTATIVE.to_ne_bytes())]);
        let a = parse(&v6).unwrap();
        assert_eq!(a.addr, IpAddr::V6(ll));
        assert!(!a.usable(), "tentative");
        let done = msg(AF_INET6, 64, 0, 3, &[(IFA_ADDRESS, &ll.octets()), (IFA_FLAGS, &0x80u32.to_ne_bytes())]);
        assert!(parse(&done).unwrap().usable(), "IFA_F_PERMANENT only");
        let ours = of_interface(&[parse(&v4).unwrap(), a, parse(&done).unwrap()], 3, true);
        assert_eq!(ours.v4, vec![("10.42.0.1".parse().unwrap(), 24)]);
        assert_eq!(ours.v6, vec![(ll, 64)]);
        assert!(of_interface(&[parse(&done).unwrap()], 3, false).is_empty());
        assert!(of_interface(&[parse(&v4).unwrap()], 4, true).is_empty());
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse(&[]), None);
        assert_eq!(parse(&[AF_INET, 24, 0, 0, 1, 0, 0, 0]), None, "no address attribute");
        assert_eq!(parse(&msg(AF_INET, 33, 0, 1, &[(IFA_LOCAL, &[1, 2, 3, 4])])), None);
        assert_eq!(parse(&msg(AF_INET, 24, 0, 1, &[(IFA_LOCAL, &[1, 2, 3])])), None);
        assert_eq!(parse(&msg(7, 24, 0, 1, &[(IFA_LOCAL, &[1, 2, 3, 4])])), None);
        let mut x = 0x1234_5678u32;
        for len in 0..200 {
            let b: Vec<u8> = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    x as u8
                })
                .collect();
            let _ = parse(&b);
        }
    }
}
