//! Router Advertisements (RFC 4861 4.2) with Prefix Information, MTU, Source Link-Layer Address,
//! RDNSS and DNSSL (RFC 8106) options, and Router Solicitation checks. The kernel fills in the
//! ICMPv6 checksum of raw ICMPv6 sockets, so messages here leave it 0.

use super::prefix::Prefix6;
use std::net::Ipv6Addr;

pub const RS: u8 = 133;
pub const RA: u8 = 134;
const OPT_SLLA: u8 = 1;
const OPT_PIO: u8 = 3;
const OPT_MTU: u8 = 5;
const OPT_RDNSS: u8 = 25;
const OPT_DNSSL: u8 = 31;

/// All-nodes and all-routers (link scope).
pub const ALL_NODES: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 1);
pub const ALL_ROUTERS: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 0, 2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pio {
    pub prefix: Prefix6,
    pub on_link: bool,
    pub autonomous: bool,
    pub valid: u32,
    pub preferred: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ra {
    pub hop_limit: u8,
    pub managed: bool,
    pub other: bool,
    /// Seconds; 0 = "not a default router".
    pub router_lifetime: u16,
    pub reachable_ms: u32,
    pub retrans_ms: u32,
    pub sllao: Option<[u8; 6]>,
    pub mtu: Option<u32>,
    pub prefixes: Vec<Pio>,
    /// (lifetime, servers)
    pub rdnss: Option<(u32, Vec<Ipv6Addr>)>,
    /// (lifetime, domains)
    pub dnssl: Option<(u32, Vec<String>)>,
}

fn pad8(v: &mut Vec<u8>) {
    while v.len() % 8 != 0 {
        v.push(0);
    }
}

pub fn encode(ra: &Ra) -> Vec<u8> {
    let mut b = vec![RA, 0, 0, 0, ra.hop_limit, (u8::from(ra.managed) << 7) | (u8::from(ra.other) << 6)];
    b.extend_from_slice(&ra.router_lifetime.to_be_bytes());
    b.extend_from_slice(&ra.reachable_ms.to_be_bytes());
    b.extend_from_slice(&ra.retrans_ms.to_be_bytes());
    if let Some(m) = ra.sllao {
        b.extend_from_slice(&[OPT_SLLA, 1]);
        b.extend_from_slice(&m);
    }
    if let Some(mtu) = ra.mtu {
        b.extend_from_slice(&[OPT_MTU, 1, 0, 0]);
        b.extend_from_slice(&mtu.to_be_bytes());
    }
    for p in &ra.prefixes {
        b.extend_from_slice(&[OPT_PIO, 4, p.prefix.len, (u8::from(p.on_link) << 7) | (u8::from(p.autonomous) << 6)]);
        b.extend_from_slice(&p.valid.to_be_bytes());
        b.extend_from_slice(&p.preferred.min(p.valid).to_be_bytes());
        b.extend_from_slice(&[0; 4]);
        b.extend_from_slice(&p.prefix.addr.octets());
    }
    if let Some((life, servers)) = &ra.rdnss {
        if !servers.is_empty() {
            b.extend_from_slice(&[OPT_RDNSS, (1 + 2 * servers.len()) as u8, 0, 0]);
            b.extend_from_slice(&life.to_be_bytes());
            for s in servers {
                b.extend_from_slice(&s.octets());
            }
        }
    }
    if let Some((life, domains)) = &ra.dnssl {
        let mut names = Vec::new();
        for d in domains {
            for l in d.split('.').filter(|l| !l.is_empty() && l.len() < 64) {
                names.push(l.len() as u8);
                names.extend_from_slice(l.as_bytes());
            }
            names.push(0);
        }
        if !names.is_empty() {
            let mut o = vec![OPT_DNSSL, 0, 0, 0];
            o.extend_from_slice(&life.to_be_bytes());
            o.extend_from_slice(&names);
            pad8(&mut o);
            o[1] = (o.len() / 8) as u8;
            b.extend_from_slice(&o);
        }
    }
    b
}

/// The (type, body) options of an ND message after its fixed part; None if one is malformed
/// (length 0 or past the end), which makes the whole message invalid (RFC 4861 6.1).
fn options(mut b: &[u8]) -> Option<Vec<(u8, &[u8])>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        if b.len() < 2 || b[1] == 0 {
            return None;
        }
        let n = usize::from(b[1]) * 8;
        if n > b.len() {
            return None;
        }
        out.push((b[0], &b[2..n]));
        b = &b[n..];
    }
    Some(out)
}

#[cfg(test)]
fn names(mut v: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur: Vec<String> = Vec::new();
    while let Some((&l, rest)) = v.split_first() {
        let l = usize::from(l);
        if l == 0 {
            if !cur.is_empty() {
                out.push(cur.join("."));
            }
            cur.clear();
            v = rest;
            continue;
        }
        if l > 63 || l > rest.len() {
            break;
        }
        cur.push(String::from_utf8_lossy(&rest[..l]).into_owned());
        v = &rest[l..];
    }
    out
}

/// Decodes a Router Advertisement (for the tests: hosts do this, not routerd).
#[cfg(test)]
pub fn decode(b: &[u8]) -> Result<Ra, &'static str> {
    if b.len() < 16 || b[0] != RA || b[1] != 0 {
        return Err("not a router advertisement");
    }
    let mut ra = Ra {
        hop_limit: b[4],
        managed: b[5] & 0x80 != 0,
        other: b[5] & 0x40 != 0,
        router_lifetime: u16::from_be_bytes([b[6], b[7]]),
        reachable_ms: u32::from_be_bytes([b[8], b[9], b[10], b[11]]),
        retrans_ms: u32::from_be_bytes([b[12], b[13], b[14], b[15]]),
        ..Default::default()
    };
    for (t, v) in options(&b[16..]).ok_or("malformed option")? {
        let u32_at = |i: usize| u32::from_be_bytes([v[i], v[i + 1], v[i + 2], v[i + 3]]);
        match t {
            OPT_SLLA if v.len() >= 6 => ra.sllao = v[..6].try_into().ok(),
            OPT_MTU if v.len() == 6 => ra.mtu = Some(u32_at(2)),
            OPT_PIO if v.len() == 30 => {
                let addr = Ipv6Addr::from(<[u8; 16]>::try_from(&v[14..30]).map_err(|_| "pio")?);
                ra.prefixes.push(Pio {
                    prefix: Prefix6::new(addr, v[0].min(128)),
                    on_link: v[1] & 0x80 != 0,
                    autonomous: v[1] & 0x40 != 0,
                    valid: u32_at(2),
                    preferred: u32_at(6),
                });
            }
            OPT_RDNSS if v.len() >= 22 && (v.len() - 6) % 16 == 0 => {
                let servers = v[6..].chunks_exact(16).filter_map(|c| <[u8; 16]>::try_from(c).ok().map(Ipv6Addr::from)).collect();
                ra.rdnss = Some((u32_at(2), servers));
            }
            OPT_DNSSL if v.len() >= 6 => ra.dnssl = Some((u32_at(2), names(&v[6..]))),
            _ => {}
        }
    }
    Ok(ra)
}

/// A valid Router Solicitation (RFC 4861 6.1.1: code 0, at least 8 bytes, well-formed options).
/// The hop-limit-255 check needs ancillary data; a forged off-link RS can only make us send an
/// RA early (which is rate limited), so it is not worth unsafe code here.
pub fn is_rs(b: &[u8]) -> bool {
    b.len() >= 8 && b[0] == RS && b[1] == 0 && options(&b[8..]).is_some()
}

/// A Router Solicitation (tests; also what hosts send).
#[cfg(test)]
pub fn rs(mac: Option<[u8; 6]>) -> Vec<u8> {
    let mut b = vec![RS, 0, 0, 0, 0, 0, 0, 0];
    if let Some(m) = mac {
        b.extend_from_slice(&[OPT_SLLA, 1]);
        b.extend_from_slice(&m);
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Ra {
        Ra {
            hop_limit: 64,
            managed: false,
            other: false,
            router_lifetime: 1800,
            reachable_ms: 0,
            retrans_ms: 0,
            sllao: Some([2, 0, 0, 0, 0, 1]),
            mtu: Some(1500),
            prefixes: vec![
                Pio { prefix: Prefix6::parse("2001:db8:0:10::/64").unwrap(), on_link: true, autonomous: true, valid: 5400, preferred: 2700 },
                Pio { prefix: Prefix6::parse("fd12:3456:789a::/64").unwrap(), on_link: true, autonomous: true, valid: 3600, preferred: 0 },
            ],
            rdnss: Some((1200, vec!["fd12:3456:789a::1".parse().unwrap()])),
            dnssl: Some((1200, vec!["lan".into()])),
        }
    }

    #[test]
    fn layout_byte_by_byte() {
        let b = encode(&sample());
        assert_eq!(&b[..16], &[134, 0, 0, 0, 64, 0, 0x07, 0x08, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&b[16..24], &[1, 1, 2, 0, 0, 0, 0, 1]);
        assert_eq!(&b[24..32], &[5, 1, 0, 0, 0, 0, 0x05, 0xdc]);
        let pio = &b[32..64];
        assert_eq!(&pio[..4], &[3, 4, 64, 0xc0]);
        assert_eq!(&pio[4..12], &[0, 0, 0x15, 0x18, 0, 0, 0x0a, 0x8c]);
        assert_eq!(&pio[16..24], &[0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0x10]);
        let rdnss = &b[96..120];
        assert_eq!(&rdnss[..8], &[25, 3, 0, 0, 0, 0, 0x04, 0xb0]);
        let dnssl = &b[120..];
        assert_eq!(dnssl, &[31, 2, 0, 0, 0, 0, 0x04, 0xb0, 3, b'l', b'a', b'n', 0, 0, 0, 0]);
        assert_eq!(b.len() % 8, 0);
    }

    #[test]
    fn round_trip_and_flags() {
        let mut ra = sample();
        assert_eq!(decode(&encode(&ra)).unwrap(), ra);
        ra.managed = true;
        ra.other = true;
        ra.router_lifetime = 0;
        ra.dnssl = Some((600, vec!["lan".into(), "home.example".into()]));
        let b = encode(&ra);
        assert_eq!(b[5], 0xc0);
        assert_eq!(decode(&b).unwrap(), ra);
        // preferred is never advertised above valid
        ra.prefixes[0].preferred = 9999;
        assert_eq!(decode(&encode(&ra)).unwrap().prefixes[0].preferred, 5400);
        // empty RDNSS/DNSSL lists are left out
        ra.rdnss = Some((600, vec![]));
        ra.dnssl = Some((600, vec![]));
        let d = decode(&encode(&ra)).unwrap();
        assert!(d.rdnss.is_none() && d.dnssl.is_none());
    }

    #[test]
    fn solicitations() {
        assert!(is_rs(&rs(None)));
        assert!(is_rs(&rs(Some([2, 0, 0, 0, 0, 9]))));
        let mut bad = rs(Some([2, 0, 0, 0, 0, 9]));
        bad[9] = 0; // option length 0
        assert!(!is_rs(&bad));
        let mut code = rs(None);
        code[1] = 1;
        assert!(!is_rs(&code));
        assert!(!is_rs(&[133, 0, 0]));
        assert!(!is_rs(&encode(&sample())), "an RA is not an RS");
        assert!(decode(&rs(None)).is_err());
        let mut trunc = encode(&sample());
        trunc.truncate(trunc.len() - 3);
        assert!(decode(&trunc).is_err());
    }
}
