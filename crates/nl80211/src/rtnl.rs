//! Minimal rtnetlink: add/remove an IPv4 address and set a link up or down. Request bodies are
//! built by pure functions (tested everywhere); sending is Linux only.

use crate::attr::Builder;
use crate::consts::*;
use std::io;
use std::net::Ipv4Addr;

/// struct ifaddrmsg + IFA_LOCAL/IFA_ADDRESS (+ IFA_BROADCAST below /31).
pub fn addr_payload(ifindex: u32, ip: Ipv4Addr, prefix: u8) -> Vec<u8> {
    let mut v = vec![AF_INET, prefix, 0, RT_SCOPE_UNIVERSE as u8];
    v.extend_from_slice(&ifindex.to_ne_bytes());
    let mut b = Builder::new();
    b.put(IFA_LOCAL, &ip.octets())
        .put(IFA_ADDRESS, &ip.octets());
    if prefix < 31 {
        let mask = if prefix == 0 {
            0
        } else {
            u32::MAX << (32 - prefix)
        };
        b.put(
            IFA_BROADCAST,
            &Ipv4Addr::from(u32::from(ip) | !mask).octets(),
        );
    }
    v.extend_from_slice(b.bytes());
    v
}

/// struct ifinfomsg changing only IFF_UP.
pub fn link_payload(ifindex: u32, up: bool) -> Vec<u8> {
    let mut v = vec![AF_UNSPEC, 0, 0, 0];
    v.extend_from_slice(&(ifindex as i32).to_ne_bytes());
    v.extend_from_slice(&(if up { IFF_UP } else { 0 }).to_ne_bytes());
    v.extend_from_slice(&IFF_UP.to_ne_bytes()); // change mask
    v
}

/// Interface index from sysfs (no syscalls needed).
pub fn ifindex(name: &str) -> io::Result<u32> {
    if name.is_empty() || name.len() > 15 || name.contains('/') || name == "." || name == ".." {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("bad interface name {name:?}"),
        ));
    }
    std::fs::read_to_string(format!("/sys/class/net/{name}/ifindex"))?
        .trim()
        .parse()
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "bad ifindex in sysfs"))
}

#[cfg(target_os = "linux")]
pub struct Route {
    sock: crate::socket::Socket,
}

#[cfg(target_os = "linux")]
impl Route {
    pub fn open() -> io::Result<Route> {
        Ok(Route {
            sock: crate::socket::Socket::open(NETLINK_ROUTE)?,
        })
    }
    /// Add (or replace) an IPv4 address; idempotent.
    pub fn add_addr(&mut self, ifindex: u32, ip: Ipv4Addr, prefix: u8) -> io::Result<()> {
        self.sock
            .request(
                RTM_NEWADDR,
                NLM_F_CREATE | NLM_F_REPLACE,
                &addr_payload(ifindex, ip, prefix),
            )
            .map(drop)
    }
    /// Remove an IPv4 address; Ok if it was not there.
    pub fn del_addr(&mut self, ifindex: u32, ip: Ipv4Addr, prefix: u8) -> io::Result<()> {
        match self
            .sock
            .request(RTM_DELADDR, 0, &addr_payload(ifindex, ip, prefix))
        {
            Err(e)
                if matches!(
                    e.raw_os_error(),
                    Some(libc::EADDRNOTAVAIL) | Some(libc::ENOENT)
                ) =>
            {
                Ok(())
            }
            r => r.map(drop),
        }
    }
    pub fn set_link(&mut self, ifindex: u32, up: bool) -> io::Result<()> {
        self.sock
            .request(RTM_NEWLINK, 0, &link_payload(ifindex, up))
            .map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::attr::Attrs;

    #[test]
    fn address_request_layout() {
        let p = addr_payload(4, Ipv4Addr::new(10, 42, 0, 1), 24);
        assert_eq!(&p[..4], &[AF_INET, 24, 0, 0]);
        assert_eq!(u32::from_ne_bytes(p[4..8].try_into().unwrap()), 4);
        let a = Attrs::parse(&p[8..]);
        assert_eq!(a.get(IFA_LOCAL), Some(&[10, 42, 0, 1][..]));
        assert_eq!(a.get(IFA_ADDRESS), Some(&[10, 42, 0, 1][..]));
        assert_eq!(a.get(IFA_BROADCAST), Some(&[10, 42, 0, 255][..]));
        let p32 = addr_payload(4, Ipv4Addr::new(10, 0, 0, 1), 32);
        assert!(Attrs::parse(&p32[8..]).get(IFA_BROADCAST).is_none());
    }

    #[test]
    fn link_request_layout() {
        let p = link_payload(7, true);
        assert_eq!(p.len(), 16);
        assert_eq!(i32::from_ne_bytes(p[4..8].try_into().unwrap()), 7);
        assert_eq!(u32::from_ne_bytes(p[8..12].try_into().unwrap()), IFF_UP);
        assert_eq!(u32::from_ne_bytes(p[12..16].try_into().unwrap()), IFF_UP);
        assert_eq!(
            u32::from_ne_bytes(link_payload(7, false)[8..12].try_into().unwrap()),
            0
        );
    }

    #[test]
    fn ifindex_rejects_odd_names() {
        for n in ["", "..", "a/b", "abcdefghijklmnop"] {
            assert_eq!(ifindex(n).unwrap_err().kind(), io::ErrorKind::InvalidInput);
        }
    }
}
