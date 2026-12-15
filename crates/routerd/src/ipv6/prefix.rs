//! IPv6 prefixes: parsing, carving a LAN's /64 out of a delegated prefix, and the ULA /48
//! (RFC 4193) generated once and kept in the state directory.

use std::fmt;
use std::net::Ipv6Addr;
use std::path::Path;

/// An IPv6 prefix, normalised to its network address.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Prefix6 {
    pub addr: Ipv6Addr,
    pub len: u8,
}

fn mask(len: u8) -> u128 {
    if len == 0 { 0 } else { u128::MAX << (128 - u32::from(len.min(128))) }
}

impl Prefix6 {
    pub fn new(addr: Ipv6Addr, len: u8) -> Prefix6 {
        let len = len.min(128);
        Prefix6 { addr: Ipv6Addr::from(u128::from(addr) & mask(len)), len }
    }

    pub fn parse(s: &str) -> Result<Prefix6, String> {
        let (a, l) = s.split_once('/').ok_or_else(|| format!("{s:?}: expected an IPv6 prefix like fd12:3456:789a::/48"))?;
        let addr: Ipv6Addr = a.parse().map_err(|_| format!("{s:?}: not an IPv6 address"))?;
        let len: u8 = l.parse().ok().filter(|l| *l <= 128).ok_or_else(|| format!("{s:?}: prefix length must be 0..=128"))?;
        Ok(Prefix6::new(addr, len))
    }

    #[cfg(test)]
    pub fn contains(&self, ip: Ipv6Addr) -> bool {
        u128::from(ip) & mask(self.len) == u128::from(self.addr)
    }

    pub fn is_ula(&self) -> bool {
        self.addr.segments()[0] & 0xfe00 == 0xfc00
    }

    /// The router's own address in a LAN /64: prefix::1.
    pub fn router_addr(&self) -> Ipv6Addr {
        Ipv6Addr::from(u128::from(self.addr) | 1)
    }

    /// LAN `subnet`'s /64 inside this prefix (subnet 0 is the prefix's first /64). None when the
    /// prefix is longer than /64 or the subnet id does not fit in the bits between.
    pub fn carve(&self, subnet: u32) -> Option<Prefix6> {
        if self.len > 64 {
            return None;
        }
        let bits = 64 - u32::from(self.len);
        if bits < 32 && u64::from(subnet) >= 1u64 << bits {
            return None;
        }
        let net = u128::from(self.addr) | (u128::from(subnet) << 64);
        Some(Prefix6::new(Ipv6Addr::from(net), 64))
    }

    /// How many /64s fit (saturating).
    #[cfg(test)]
    pub fn subnets(&self) -> u64 {
        if self.len > 64 { 0 } else { 1u64.checked_shl(64 - u32::from(self.len)).unwrap_or(u64::MAX) }
    }
}

impl fmt::Display for Prefix6 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}", self.addr, self.len)
    }
}

/// A ULA /48 from a 40-bit random global ID: fd + global ID (RFC 4193 3.2.2 allows any good
/// random source in place of the SHA-1 construction).
pub fn ula_from(global_id: [u8; 5]) -> Prefix6 {
    let mut o = [0u8; 16];
    o[0] = 0xfd;
    o[1..6].copy_from_slice(&global_id);
    Prefix6::new(Ipv6Addr::from(o), 48)
}

/// The ULA /48 kept in `path`, created (from the OS random generator) on first use. Returns the
/// prefix and whether it was just created. A file that does not hold a fd00::/8 /48 is replaced.
pub fn ula_load_or_create(path: &Path) -> std::io::Result<(Prefix6, bool)> {
    if let Ok(t) = std::fs::read_to_string(path) {
        if let Ok(p) = Prefix6::parse(t.trim()) {
            if p.len == 48 && p.addr.segments()[0] & 0xff00 == 0xfd00 {
                return Ok((p, false));
            }
        }
    }
    let mut id = [0u8; 5];
    getrandom::fill(&mut id).map_err(|e| std::io::Error::other(e.to_string()))?;
    let p = ula_from(id);
    crate::dhcp::leases::write_atomic(path, &format!("{p}\n"))?;
    Ok((p, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> Prefix6 {
        Prefix6::parse(s).unwrap()
    }

    #[test]
    fn parse_and_normalise() {
        assert_eq!(p("2001:db8:1:2::5/60").to_string(), "2001:db8:1::/60");
        assert!(Prefix6::parse("2001:db8::/129").is_err());
        assert!(Prefix6::parse("10.0.0.0/8").is_err());
        assert!(Prefix6::parse("2001:db8::").is_err());
        assert!(p("fd00::/8").is_ula() && p("fc12::/16").is_ula() && !p("2001:db8::/32").is_ula());
        assert!(p("2001:db8:1::/48").contains("2001:db8:1:ffff::9".parse().unwrap()));
        assert!(!p("2001:db8:1::/48").contains("2001:db8:2::9".parse().unwrap()));
        assert_eq!(p("fd12:3456:789a:1::/64").router_addr(), "fd12:3456:789a:1::1".parse::<Ipv6Addr>().unwrap());
    }

    #[test]
    fn carving_per_lan() {
        let pd = p("2001:db8:0:10::/60");
        assert_eq!(pd.carve(0), Some(p("2001:db8:0:10::/64")));
        assert_eq!(pd.carve(1), Some(p("2001:db8:0:11::/64")));
        assert_eq!(pd.carve(15), Some(p("2001:db8:0:1f::/64")));
        assert_eq!(pd.carve(16), None, "a /60 has 16 subnets");
        assert_eq!(pd.subnets(), 16);
        let s64 = p("2001:db8:0:7::/64");
        assert_eq!(s64.carve(0), Some(s64));
        assert_eq!(s64.carve(1), None, "a /64 fits one LAN only");
        assert_eq!(p("2001:db8::/56").carve(255), Some(p("2001:db8:0:ff::/64")));
        assert_eq!(p("2001:db8::/80").carve(0), None);
        assert_eq!(p("2001:db8::/80").subnets(), 0);
        let ula = ula_from([0x12, 0x34, 0x56, 0x78, 0x9a]);
        assert_eq!(ula.to_string(), "fd12:3456:789a::/48");
        assert_eq!(ula.carve(1).unwrap().to_string(), "fd12:3456:789a:1::/64");
        assert_eq!(p("::/0").subnets(), u64::MAX);
        assert_eq!(p("::/0").carve(u32::MAX).map(|x| x.len), Some(64));
    }

    #[test]
    fn ula_is_generated_once_and_kept() {
        let dir = std::env::temp_dir().join(format!("routerd-ula-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("ula-prefix");
        let _ = std::fs::remove_file(&f);
        let (a, created) = ula_load_or_create(&f).unwrap();
        assert!(created && a.len == 48 && a.is_ula() && a.addr.segments()[0] >> 8 == 0xfd);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), format!("{a}\n"));
        let (b, created) = ula_load_or_create(&f).unwrap();
        assert_eq!((b, created), (a, false), "persisted across restarts");
        std::fs::write(&f, "2001:db8::/48\n").unwrap();
        let (c, created) = ula_load_or_create(&f).unwrap();
        assert!(created && c.is_ula(), "a non-ULA file is replaced");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
