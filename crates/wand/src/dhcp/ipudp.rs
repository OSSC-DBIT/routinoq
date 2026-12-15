//! IPv4 + UDP framing for the packet socket. Before the interface has an address, DHCP has to
//! go out (and come in) below the IP stack: the kernel would neither send from 0.0.0.0 reliably
//! nor accept unicast replies to an address it does not have yet, and rp_filter could drop the
//! replies. With an AF_PACKET SOCK_DGRAM socket the kernel adds the Ethernet header; we build
//! and check the IP and UDP headers here.

use std::net::Ipv4Addr;

const IP_HDR: usize = 20;
const UDP_HDR: usize = 8;
const PROTO_UDP: u8 = 17;

fn sum16(data: &[u8], mut acc: u32) -> u32 {
    let mut chunks = data.chunks_exact(2);
    for c in &mut chunks {
        acc += u32::from(u16::from_be_bytes([c[0], c[1]]));
    }
    if let [last] = chunks.remainder() {
        acc += u32::from(*last) << 8;
    }
    acc
}

fn fold(mut acc: u32) -> u16 {
    while acc > 0xffff {
        acc = (acc & 0xffff) + (acc >> 16);
    }
    !(acc as u16)
}

fn udp_checksum(src: Ipv4Addr, dst: Ipv4Addr, udp: &[u8]) -> u16 {
    let mut acc = sum16(&src.octets(), 0);
    acc = sum16(&dst.octets(), acc);
    acc += u32::from(PROTO_UDP) + udp.len() as u32;
    let c = fold(sum16(udp, acc));
    if c == 0 { 0xffff } else { c } // RFC 768: a computed 0 is sent as all ones
}

/// An IPv4/UDP datagram carrying `payload` (TTL 64, DF clear).
pub fn build(
    src: Ipv4Addr,
    dst: Ipv4Addr,
    sport: u16,
    dport: u16,
    id: u16,
    payload: &[u8],
) -> Vec<u8> {
    let udp_len = UDP_HDR + payload.len();
    let total = IP_HDR + udp_len;
    let mut p = Vec::with_capacity(total);
    p.extend_from_slice(&[0x45, 0x10]); // IPv4, IHL 5, TOS low-delay (as other DHCP clients do)
    p.extend_from_slice(&(total as u16).to_be_bytes());
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&[0, 0, 64, PROTO_UDP, 0, 0]);
    p.extend_from_slice(&src.octets());
    p.extend_from_slice(&dst.octets());
    let c = fold(sum16(&p[..IP_HDR], 0));
    p[10..12].copy_from_slice(&c.to_be_bytes());
    p.extend_from_slice(&sport.to_be_bytes());
    p.extend_from_slice(&dport.to_be_bytes());
    p.extend_from_slice(&(udp_len as u16).to_be_bytes());
    p.extend_from_slice(&[0, 0]);
    p.extend_from_slice(payload);
    let c = udp_checksum(src, dst, &p[IP_HDR..]);
    p[IP_HDR + 6..IP_HDR + 8].copy_from_slice(&c.to_be_bytes());
    p
}

/// The UDP payload of an IPv4 datagram to `dport`, with its source; `None` for anything else
/// (other protocols or ports, fragments, bad lengths or checksums).
#[cfg(test)]
pub fn parse(p: &[u8], dport: u16) -> Option<(Ipv4Addr, u16, &[u8])> {
    parse_checked(p, dport, true)
}

/// Like `parse`; `check_udp = false` skips the UDP checksum when the kernel reported that it was
/// never computed (locally generated packet) or already verified. The IP header checksum is
/// always checked.
pub fn parse_checked(p: &[u8], dport: u16, check_udp: bool) -> Option<(Ipv4Addr, u16, &[u8])> {
    if p.len() < IP_HDR || p[0] >> 4 != 4 {
        return None;
    }
    let ihl = usize::from(p[0] & 0x0f) * 4;
    let total = usize::from(u16::from_be_bytes([p[2], p[3]]));
    if ihl < IP_HDR || total < ihl + UDP_HDR || total > p.len() || p[9] != PROTO_UDP {
        return None;
    }
    let frag = u16::from_be_bytes([p[6], p[7]]);
    if frag & 0x3fff != 0 {
        return None; // MF set or non-zero offset: DHCP replies are never fragmented here
    }
    if fold(sum16(&p[..ihl], 0)) != 0 {
        return None;
    }
    let src = Ipv4Addr::new(p[12], p[13], p[14], p[15]);
    let dst = Ipv4Addr::new(p[16], p[17], p[18], p[19]);
    let udp = &p[ihl..total];
    let sport = u16::from_be_bytes([udp[0], udp[1]]);
    let len = usize::from(u16::from_be_bytes([udp[4], udp[5]]));
    if u16::from_be_bytes([udp[2], udp[3]]) != dport || len < UDP_HDR || len > udp.len() {
        return None;
    }
    let udp = &udp[..len];
    let csum = u16::from_be_bytes([udp[6], udp[7]]);
    if check_udp && csum != 0 {
        let mut acc = sum16(&src.octets(), 0);
        acc = sum16(&dst.octets(), acc);
        acc += u32::from(PROTO_UDP) + len as u32;
        if fold(sum16(udp, acc)) != 0 {
            return None;
        }
    }
    Some((src, sport, &udp[UDP_HDR..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let payload = b"hello dhcp";
        let p = build(
            Ipv4Addr::UNSPECIFIED,
            Ipv4Addr::BROADCAST,
            68,
            67,
            7,
            payload,
        );
        assert_eq!(p.len(), 20 + 8 + payload.len());
        assert_eq!(fold(sum16(&p[..20], 0)), 0, "IP header checksum");
        let (src, sport, got) = parse(&p, 67).unwrap();
        assert_eq!((src, sport, got), (Ipv4Addr::UNSPECIFIED, 68, &payload[..]));
        assert!(parse(&p, 68).is_none(), "wrong port");
        // odd-length payloads checksum correctly too
        let q = build(
            Ipv4Addr::new(10, 55, 0, 1),
            Ipv4Addr::new(10, 55, 0, 23),
            67,
            68,
            1,
            b"abc",
        );
        assert_eq!(parse(&q, 68).map(|x| x.2), Some(&b"abc"[..]));
    }

    #[test]
    fn known_header_checksum() {
        // a classic example header: 45 00 00 73 00 00 40 00 40 11 [b8 61] c0 a8 00 01 c0 a8 00 c7
        let h = [
            0x45, 0, 0, 0x73, 0, 0, 0x40, 0, 0x40, 0x11, 0, 0, 0xc0, 0xa8, 0, 1, 0xc0, 0xa8, 0,
            0xc7,
        ];
        assert_eq!(fold(sum16(&h, 0)), 0xb861);
    }

    #[test]
    fn rejects_damage() {
        let good = build(
            Ipv4Addr::new(10, 0, 0, 1),
            Ipv4Addr::BROADCAST,
            67,
            68,
            9,
            b"payload!",
        );
        let mut bad = good.clone();
        bad[30] ^= 1; // payload bit flip -> UDP checksum
        assert!(parse(&bad, 68).is_none());
        let mut bad = good.clone();
        bad[8] ^= 1; // TTL flip -> IP checksum
        assert!(parse(&bad, 68).is_none());
        let mut frag = good.clone();
        frag[6] = 0x20; // MF
        assert!(parse(&frag, 68).is_none());
        let mut tcp = good.clone();
        tcp[9] = 6;
        assert!(parse(&tcp, 68).is_none());
        for cut in 0..good.len() {
            assert!(parse(&good[..cut], 68).is_none());
        }
        let mut s = 99u32;
        for _ in 0..3000 {
            let mut b = good.clone();
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            let i = (s as usize) % b.len();
            b[i] = (s >> 8) as u8;
            let _ = parse(&b, 68);
        }
    }

    #[test]
    fn unverified_checksum_skipped_only_when_asked() {
        let mut p = build(Ipv4Addr::new(10, 55, 0, 1), Ipv4Addr::BROADCAST, 67, 68, 7, b"offer");
        let n = p.len();
        p[n - 1] ^= 0xff; // payload changed after the checksum: like CHECKSUM_PARTIAL on veth
        assert!(parse_checked(&p, 68, true).is_none());
        assert!(parse_checked(&p, 68, false).is_some());
        p[8] ^= 1; // a broken IP header is still refused
        assert!(parse_checked(&p, 68, false).is_none());
    }

    #[test]
    fn zero_udp_checksum_is_accepted() {
        let mut p = build(
            Ipv4Addr::new(10, 0, 0, 1),
            Ipv4Addr::BROADCAST,
            67,
            68,
            9,
            b"x",
        );
        p[26] = 0;
        p[27] = 0;
        assert!(parse(&p, 68).is_some());
    }
}
