//! Allowed IPs: CIDR networks and a longest-prefix-match table (WireGuard's cryptokey routing).
//! Outgoing packets go to the peer whose allowed IPs best match the destination; incoming packets
//! are accepted only if their inner source address maps back to the peer they came from.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

/// An IPv4 or IPv6 network; host bits are cleared on parse (as `wg` does).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Net {
    pub addr: IpAddr,
    pub prefix: u8,
}

fn mask4(prefix: u8) -> u32 {
    if prefix == 0 { 0 } else { u32::MAX << (32 - prefix) }
}

fn mask6(prefix: u8) -> u128 {
    if prefix == 0 { 0 } else { u128::MAX << (128 - prefix) }
}

impl Net {
    pub fn new(addr: IpAddr, prefix: u8) -> Result<Net, String> {
        let max = if addr.is_ipv4() { 32 } else { 128 };
        if prefix > max {
            return Err(format!("prefix /{prefix} is longer than /{max}"));
        }
        let addr = match addr {
            IpAddr::V4(a) => IpAddr::V4(Ipv4Addr::from(u32::from(a) & mask4(prefix))),
            IpAddr::V6(a) => IpAddr::V6(Ipv6Addr::from(u128::from(a) & mask6(prefix))),
        };
        Ok(Net { addr, prefix })
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, ip) {
            (IpAddr::V4(n), IpAddr::V4(i)) => u32::from(i) & mask4(self.prefix) == u32::from(n),
            (IpAddr::V6(n), IpAddr::V6(i)) => u128::from(i) & mask6(self.prefix) == u128::from(n),
            _ => false,
        }
    }

    pub fn is_ipv4(&self) -> bool {
        self.addr.is_ipv4()
    }
}

impl FromStr for Net {
    type Err = String;
    fn from_str(s: &str) -> Result<Net, String> {
        let s = s.trim();
        let (a, p) = match s.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (s, None),
        };
        let addr: IpAddr = a.parse().map_err(|_| format!("{s:?}: not an IP address"))?;
        let prefix = match p {
            Some(p) => p
                .parse::<u8>()
                .map_err(|_| format!("{s:?}: bad prefix length"))?,
            None if addr.is_ipv4() => 32,
            None => 128,
        };
        Net::new(addr, prefix).map_err(|e| format!("{s:?}: {e}"))
    }
}

impl fmt::Display for Net {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.prefix)
    }
}

/// Longest-prefix match over IPv4 and IPv6 networks. Entries are kept sorted by prefix length
/// (longest first), so the first match is the best one; a router has a handful of peers, so a
/// linear scan beats a trie in code size and is just as fast here.
#[derive(Clone, Debug)]
pub struct Table<T> {
    v4: Vec<(u32, u8, T)>,
    v6: Vec<(u128, u8, T)>,
}

impl<T> Default for Table<T> {
    fn default() -> Self {
        Table { v4: Vec::new(), v6: Vec::new() }
    }
}

impl<T: Clone> Table<T> {
    pub fn insert(&mut self, net: Net, value: T) {
        match net.addr {
            IpAddr::V4(a) => {
                self.v4.retain(|(n, p, _)| !(*n == u32::from(a) && *p == net.prefix));
                self.v4.push((u32::from(a), net.prefix, value));
                self.v4.sort_by_key(|e| std::cmp::Reverse(e.1));
            }
            IpAddr::V6(a) => {
                self.v6.retain(|(n, p, _)| !(*n == u128::from(a) && *p == net.prefix));
                self.v6.push((u128::from(a), net.prefix, value));
                self.v6.sort_by_key(|e| std::cmp::Reverse(e.1));
            }
        }
    }

    pub fn lookup(&self, ip: IpAddr) -> Option<&T> {
        match ip {
            IpAddr::V4(a) => {
                let a = u32::from(a);
                self.v4.iter().find(|(n, p, _)| a & mask4(*p) == *n).map(|e| &e.2)
            }
            IpAddr::V6(a) => {
                let a = u128::from(a);
                self.v6.iter().find(|(n, p, _)| a & mask6(*p) == *n).map(|e| &e.2)
            }
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.v4.len() + self.v6.len()
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> Net {
        s.parse().unwrap()
    }

    #[test]
    fn parse_masks_host_bits_and_defaults_prefix() {
        assert_eq!(n("10.44.0.7/24").to_string(), "10.44.0.0/24");
        assert_eq!(n("10.44.0.7").to_string(), "10.44.0.7/32");
        assert_eq!(n("fd00::1/64").to_string(), "fd00::/64");
        assert_eq!(n("0.0.0.0/0").to_string(), "0.0.0.0/0");
        assert!("10.0.0.1/33".parse::<Net>().is_err());
        assert!("fd00::/129".parse::<Net>().is_err());
        assert!("bogus/8".parse::<Net>().is_err());
        assert!("10.0.0.1/x".parse::<Net>().is_err());
    }

    #[test]
    fn longest_prefix_wins_in_both_families() {
        let mut t = Table::default();
        t.insert(n("0.0.0.0/0"), "default");
        t.insert(n("10.44.0.0/24"), "vpn");
        t.insert(n("10.44.0.2/32"), "phone");
        t.insert(n("::/0"), "v6default");
        t.insert(n("fd00::/64"), "v6net");
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert_eq!(t.lookup(ip("10.44.0.2")), Some(&"phone"));
        assert_eq!(t.lookup(ip("10.44.0.3")), Some(&"vpn"));
        assert_eq!(t.lookup(ip("1.1.1.1")), Some(&"default"));
        assert_eq!(t.lookup(ip("fd00::5")), Some(&"v6net"));
        assert_eq!(t.lookup(ip("2001:db8::1")), Some(&"v6default"));
        assert_eq!(t.len(), 5);
    }

    #[test]
    fn no_match_and_replacement() {
        let mut t = Table::default();
        assert!(t.is_empty());
        t.insert(n("10.44.0.2/32"), 1);
        assert_eq!(t.lookup("10.44.0.3".parse().unwrap()), None);
        assert_eq!(t.lookup("fd00::1".parse().unwrap()), None);
        t.insert(n("10.44.0.2/32"), 2); // same network again replaces
        assert_eq!(t.len(), 1);
        assert_eq!(t.lookup("10.44.0.2".parse().unwrap()), Some(&2));
    }

    #[test]
    fn contains() {
        assert!(n("10.44.0.0/24").contains("10.44.0.5".parse().unwrap()));
        assert!(n("0.0.0.0/0").contains("10.0.0.1".parse().unwrap()));
        assert!(!n("10.44.0.0/24").contains("10.45.0.1".parse().unwrap()));
        assert!(!n("10.44.0.0/24").contains("fd00::1".parse().unwrap()));
        assert!(n("fd00::/8").contains("fd12::1".parse().unwrap()));
    }
}
