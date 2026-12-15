//! Addresses, prefixes, ports, rates and interface patterns as the config accepts them.
//! Everything that ends up in the nft text is validated here, so the generator never has to
//! quote or escape: names are restricted to characters that are safe in nft syntax.

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// An IPv4 or IPv6 prefix, normalised to its network address ("10.42.0.1/24" -> 10.42.0.0/24).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cidr {
    pub addr: IpAddr,
    pub prefix: u8,
}

impl Cidr {
    pub fn parse(s: &str) -> Result<Self, String> {
        let (a, p) = match s.split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (s, None),
        };
        let addr: IpAddr = a.trim().parse().map_err(|_| format!("'{s}' is not an IP address or prefix"))?;
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match p {
            None => max,
            Some(p) => match p.trim().parse::<u8>() {
                Ok(n) if n <= max => n,
                _ => return Err(format!("'{s}': prefix length must be 0..={max}")),
            },
        };
        Ok(Cidr { addr: network(addr, prefix), prefix })
    }

    pub fn is_v4(&self) -> bool {
        self.addr.is_ipv4()
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, ip) {
            (IpAddr::V4(_), IpAddr::V4(_)) | (IpAddr::V6(_), IpAddr::V6(_)) => network(ip, self.prefix) == self.addr,
            _ => false,
        }
    }
}

fn network(addr: IpAddr, prefix: u8) -> IpAddr {
    match addr {
        IpAddr::V4(a) => {
            let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - u32::from(prefix)) };
            IpAddr::V4(Ipv4Addr::from(u32::from(a) & mask))
        }
        IpAddr::V6(a) => {
            let mask = if prefix == 0 { 0 } else { u128::MAX << (128 - u32::from(prefix)) };
            IpAddr::V6(Ipv6Addr::from(u128::from(a) & mask))
        }
    }
}

impl fmt::Display for Cidr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let max = if self.addr.is_ipv4() { 32 } else { 128 };
        if self.prefix == max { write!(f, "{}", self.addr) } else { write!(f, "{}/{}", self.addr, self.prefix) }
    }
}

/// A port or an inclusive port range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PortRange {
    pub lo: u16,
    pub hi: u16,
}

impl PortRange {
    pub fn parse(s: &str) -> Result<Self, String> {
        let one = |p: &str| -> Result<u16, String> {
            match p.trim().parse::<u32>() {
                Ok(n) if (1..=65535).contains(&n) => Ok(n as u16),
                _ => Err(format!("'{s}': ports are 1..=65535")),
            }
        };
        match s.split_once('-') {
            Some((a, b)) => {
                let (lo, hi) = (one(a)?, one(b)?);
                if lo > hi {
                    return Err(format!("'{s}': range start is after its end"));
                }
                Ok(PortRange { lo, hi })
            }
            None => {
                let p = one(s)?;
                Ok(PortRange { lo: p, hi: p })
            }
        }
    }

    pub fn single(p: u16) -> Self {
        PortRange { lo: p, hi: p }
    }

    pub fn width(&self) -> u32 {
        u32::from(self.hi) - u32::from(self.lo)
    }
}

impl fmt::Display for PortRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.lo == self.hi { write!(f, "{}", self.lo) } else { write!(f, "{}-{}", self.lo, self.hi) }
    }
}

/// A rate limit as nft writes it: "25/second burst 50 packets".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rate {
    pub count: u32,
    pub unit: &'static str,
    pub burst: Option<u32>,
}

impl Rate {
    pub fn parse(s: &str, burst: Option<u32>) -> Result<Self, String> {
        let (n, u) = s.split_once('/').ok_or_else(|| format!("limit '{s}': write it as N/second, N/minute, N/hour or N/day"))?;
        let count = match n.trim().parse::<u32>() {
            Ok(c) if c > 0 => c,
            _ => return Err(format!("limit '{s}': N must be a positive integer")),
        };
        let unit = match u.trim() {
            "second" | "sec" | "s" => "second",
            "minute" | "min" | "m" => "minute",
            "hour" | "h" => "hour",
            "day" | "d" => "day",
            _ => return Err(format!("limit '{s}': unit must be second, minute, hour or day")),
        };
        if burst == Some(0) {
            return Err(format!("limit '{s}': burst must be positive"));
        }
        Ok(Rate { count, unit, burst })
    }
}

impl fmt::Display for Rate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.count, self.unit)?;
        if let Some(b) = self.burst {
            write!(f, " burst {b} packets")?;
        }
        Ok(())
    }
}

/// An interface name or a prefix pattern ("enx*"): exactly what nft's iifname/oifname accept.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IfMatch {
    Exact(String),
    Prefix(String),
}

impl IfMatch {
    /// Linux names are at most 15 bytes. Only [A-Za-z0-9_.-] (and a trailing '*') are accepted,
    /// which also keeps them safe to place between quotes in nft syntax.
    pub fn parse(s: &str) -> Result<Self, String> {
        let (base, glob) = match s.strip_suffix('*') {
            Some(b) => (b, true),
            None => (s, false),
        };
        if base.is_empty() {
            return Err(format!("interface '{s}': a pattern needs at least one character before '*'"));
        }
        if base.len() > 15 {
            return Err(format!("interface '{s}': Linux interface names are at most 15 characters"));
        }
        if !base.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'.' || b == b'-') {
            return Err(format!("interface '{s}': only letters, digits, '_', '.', '-' and a trailing '*' are allowed"));
        }
        Ok(if glob { IfMatch::Prefix(base.to_string()) } else { IfMatch::Exact(base.to_string()) })
    }

    pub fn matches(&self, name: &str) -> bool {
        match self {
            IfMatch::Exact(e) => e == name,
            IfMatch::Prefix(p) => name.starts_with(p.as_str()),
        }
    }

    /// True when some interface name could be matched by both patterns.
    pub fn overlaps(&self, other: &IfMatch) -> bool {
        match (self, other) {
            (IfMatch::Exact(a), IfMatch::Exact(b)) => a == b,
            (IfMatch::Exact(a), IfMatch::Prefix(p)) | (IfMatch::Prefix(p), IfMatch::Exact(a)) => a.starts_with(p.as_str()),
            (IfMatch::Prefix(a), IfMatch::Prefix(b)) => a.starts_with(b.as_str()) || b.starts_with(a.as_str()),
        }
    }

    pub fn is_exact(&self) -> bool {
        matches!(self, IfMatch::Exact(_))
    }

    /// The quoted nft literal: "wlan0" or "enx*".
    pub fn nft(&self) -> String {
        match self {
            IfMatch::Exact(e) => format!("\"{e}\""),
            IfMatch::Prefix(p) => format!("\"{p}*\""),
        }
    }
}

impl fmt::Display for IfMatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            IfMatch::Exact(e) => write!(f, "{e}"),
            IfMatch::Prefix(p) => write!(f, "{p}*"),
        }
    }
}

/// A unicast Ethernet (Wi-Fi) MAC address, written lower-case `aa:bb:cc:dd:ee:ff`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Mac(pub [u8; 6]);

impl Mac {
    /// Six hex pairs separated by `:` (or `-`); refuses multicast/broadcast and all-zero addresses.
    pub fn parse(s: &str) -> Result<Self, String> {
        let t = s.trim();
        let parts: Vec<&str> = t.split([':', '-']).collect();
        if parts.len() != 6 || parts.iter().any(|p| p.len() != 2 || !p.bytes().all(|b| b.is_ascii_hexdigit())) {
            return Err(format!("'{t}' is not a MAC address (aa:bb:cc:dd:ee:ff)"));
        }
        let mut m = [0u8; 6];
        for (i, p) in parts.iter().enumerate() {
            m[i] = u8::from_str_radix(p, 16).map_err(|_| format!("'{t}' is not a MAC address"))?;
        }
        if m[0] & 1 == 1 {
            return Err(format!("'{t}' is a multicast or broadcast address, not a device"));
        }
        if m == [0; 6] {
            return Err(format!("'{t}' is not a device address"));
        }
        Ok(Mac(m))
    }
}

impl fmt::Display for Mac {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let m = self.0;
        write!(f, "{:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}", m[0], m[1], m[2], m[3], m[4], m[5])
    }
}

/// Names that end up inside nft comments, log prefixes and chain names.
pub fn check_label(what: &str, s: &str, max: usize) -> Result<(), String> {
    if s.is_empty() || s.len() > max {
        return Err(format!("{what} '{s}': must be 1..={max} characters"));
    }
    if !s.bytes().all(|b| b.is_ascii_alphanumeric() || b" _.:/+-".contains(&b)) {
        return Err(format!("{what} '{s}': only letters, digits, space and _ . : / + - are allowed"));
    }
    Ok(())
}

pub const ICMP_TYPES: &[&str] = &[
    "echo-reply",
    "destination-unreachable",
    "source-quench",
    "redirect",
    "echo-request",
    "router-advertisement",
    "router-solicitation",
    "time-exceeded",
    "parameter-problem",
    "timestamp-request",
    "timestamp-reply",
    "info-request",
    "info-reply",
    "address-mask-request",
    "address-mask-reply",
];

pub const ICMPV6_TYPES: &[&str] = &[
    "destination-unreachable",
    "packet-too-big",
    "time-exceeded",
    "parameter-problem",
    "echo-request",
    "echo-reply",
    "mld-listener-query",
    "mld-listener-report",
    "mld-listener-done",
    "nd-router-solicit",
    "nd-router-advert",
    "nd-neighbor-solicit",
    "nd-neighbor-advert",
    "nd-redirect",
    "mld2-listener-report",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cidr_normalises_and_contains() {
        let c = Cidr::parse("10.42.0.1/24").unwrap();
        assert_eq!(c.to_string(), "10.42.0.0/24");
        assert!(c.contains("10.42.0.77".parse().unwrap()));
        assert!(!c.contains("10.43.0.1".parse().unwrap()));
        assert!(!c.contains("::1".parse().unwrap()));
        assert_eq!(Cidr::parse("192.168.1.5").unwrap().to_string(), "192.168.1.5");
        assert_eq!(Cidr::parse("fe80::1/10").unwrap().to_string(), "fe80::/10");
        assert_eq!(Cidr::parse("0.0.0.0/0").unwrap().to_string(), "0.0.0.0/0");
        for bad in ["10.42.0.0/33", "fe80::/129", "nope", "10.0.0.0/x", "10.0.0.0/-1", ""] {
            assert!(Cidr::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn ports_and_ranges() {
        assert_eq!(PortRange::parse("22").unwrap(), PortRange::single(22));
        assert_eq!(PortRange::parse("1000-2000").unwrap().to_string(), "1000-2000");
        for bad in ["0", "65536", "20-10", "a", "-", "1-", ""] {
            assert!(PortRange::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn rates() {
        assert_eq!(Rate::parse("25/second", Some(50)).unwrap().to_string(), "25/second burst 50 packets");
        assert_eq!(Rate::parse("10/min", None).unwrap().to_string(), "10/minute");
        for bad in ["10", "0/second", "10/fortnight", "x/second"] {
            assert!(Rate::parse(bad, None).is_err(), "{bad}");
        }
        assert!(Rate::parse("1/second", Some(0)).is_err());
    }

    #[test]
    fn interface_patterns() {
        let enx = IfMatch::parse("enx*").unwrap();
        assert_eq!(enx, IfMatch::Prefix("enx".into()));
        assert!(enx.matches("enx207bd51a908d"));
        assert!(!enx.matches("eth0"));
        let usb0 = IfMatch::parse("usb0").unwrap();
        assert!(usb0.matches("usb0") && !usb0.matches("usb01"));
        assert_eq!(enx.nft(), "\"enx*\"");
        assert!(IfMatch::parse("wlan").unwrap().overlaps(&IfMatch::parse("wlan").unwrap()));
        assert!(IfMatch::parse("wlan*").unwrap().overlaps(&IfMatch::parse("wlan0").unwrap()));
        assert!(IfMatch::parse("wlan*").unwrap().overlaps(&IfMatch::parse("wl*").unwrap()));
        assert!(!IfMatch::parse("wlan0").unwrap().overlaps(&IfMatch::parse("wlan0g").unwrap()));
        assert!(!IfMatch::parse("usb*").unwrap().overlaps(&IfMatch::parse("enx*").unwrap()));
        for bad in ["*", "", "a\"b", "with space", "sixteen_chars_xx", "eth*0", "a/b"] {
            assert!(IfMatch::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn labels() {
        assert!(check_label("rule", "Allow-SSH-WAN", 64).is_ok());
        assert!(check_label("rule", "a\"b", 64).is_err());
        assert!(check_label("rule", "line\nbreak", 64).is_err());
        assert!(check_label("rule", "", 64).is_err());
    }
}
