//! DHCPv4 client side of RFC 2131/2132: encode our requests, decode server replies.
//! Hand-written and strictly bounds-checked (routerd's codec is the server side). Options that
//! repeat are concatenated (RFC 3396); option overload (52) is honoured.

use crate::config::valid_dns_name;
use std::net::Ipv4Addr;

pub const CLIENT_PORT: u16 = 68;
pub const SERVER_PORT: u16 = 67;
pub const BOOTREQUEST: u8 = 1;
pub const BOOTREPLY: u8 = 2;
pub const HTYPE_ETHER: u8 = 1;
pub const MAGIC: [u8; 4] = [99, 130, 83, 99];
pub const FLAG_BROADCAST: u16 = 0x8000;
const FIXED: usize = 236; // BOOTP header up to the options
const MIN_LEN: usize = 300; // classic BOOTP minimum; some servers drop shorter requests

pub mod msg {
    pub const DISCOVER: u8 = 1;
    pub const OFFER: u8 = 2;
    pub const REQUEST: u8 = 3;
    pub const DECLINE: u8 = 4;
    pub const ACK: u8 = 5;
    pub const NAK: u8 = 6;
    pub const RELEASE: u8 = 7;

    pub fn name(t: u8) -> &'static str {
        match t {
            DISCOVER => "DISCOVER",
            OFFER => "OFFER",
            REQUEST => "REQUEST",
            DECLINE => "DECLINE",
            ACK => "ACK",
            NAK => "NAK",
            RELEASE => "RELEASE",
            _ => "UNKNOWN",
        }
    }
}

pub mod opt {
    pub const PAD: u8 = 0;
    pub const SUBNET_MASK: u8 = 1;
    pub const ROUTER: u8 = 3;
    pub const DNS: u8 = 6;
    pub const HOSTNAME: u8 = 12;
    pub const DOMAIN: u8 = 15;
    pub const MTU: u8 = 26;
    pub const BROADCAST: u8 = 28;
    pub const NTP: u8 = 42;
    pub const REQUESTED_IP: u8 = 50;
    pub const LEASE_TIME: u8 = 51;
    pub const OVERLOAD: u8 = 52;
    pub const MSG_TYPE: u8 = 53;
    pub const SERVER_ID: u8 = 54;
    pub const PARAM_LIST: u8 = 55;
    pub const MESSAGE: u8 = 56;
    pub const MAX_SIZE: u8 = 57;
    pub const RENEWAL: u8 = 58;
    pub const REBINDING: u8 = 59;
    pub const CLIENT_ID: u8 = 61;
    pub const END: u8 = 255;
}

/// What we ask servers for (option 55).
const PARAMS: [u8; 11] = [
    opt::SUBNET_MASK,
    opt::ROUTER,
    opt::DNS,
    opt::DOMAIN,
    opt::MTU,
    opt::BROADCAST,
    opt::NTP,
    opt::LEASE_TIME,
    opt::SERVER_ID,
    opt::RENEWAL,
    opt::REBINDING,
];

/// One client message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub msg_type: u8,
    pub xid: u32,
    pub secs: u16,
    pub mac: [u8; 6],
    pub ciaddr: Ipv4Addr,
    pub requested: Option<Ipv4Addr>,
    pub server_id: Option<Ipv4Addr>,
    pub hostname: Option<String>,
    pub broadcast_flag: bool,
}

pub fn encode(r: &Request) -> Vec<u8> {
    let mut b = vec![0u8; FIXED];
    b[0] = BOOTREQUEST;
    b[1] = HTYPE_ETHER;
    b[2] = 6;
    b[4..8].copy_from_slice(&r.xid.to_be_bytes());
    b[8..10].copy_from_slice(&r.secs.to_be_bytes());
    if r.broadcast_flag {
        b[10..12].copy_from_slice(&FLAG_BROADCAST.to_be_bytes());
    }
    b[12..16].copy_from_slice(&r.ciaddr.octets());
    b[28..34].copy_from_slice(&r.mac);
    b.extend_from_slice(&MAGIC);
    let mut put = |code: u8, val: &[u8]| {
        // values here are always < 256 bytes (hostname is length-checked below)
        b.push(code);
        b.push(val.len() as u8);
        b.extend_from_slice(val);
    };
    put(opt::MSG_TYPE, &[r.msg_type]);
    let mut cid = vec![HTYPE_ETHER];
    cid.extend_from_slice(&r.mac);
    put(opt::CLIENT_ID, &cid);
    if let Some(ip) = r.requested {
        put(opt::REQUESTED_IP, &ip.octets());
    }
    if let Some(s) = r.server_id {
        put(opt::SERVER_ID, &s.octets());
    }
    if r.msg_type != msg::RELEASE && r.msg_type != msg::DECLINE {
        if let Some(h) = r
            .hostname
            .as_deref()
            .filter(|h| !h.is_empty() && h.len() <= 63)
        {
            put(opt::HOSTNAME, h.as_bytes());
        }
        put(opt::MAX_SIZE, &1500u16.to_be_bytes());
        put(opt::PARAM_LIST, &PARAMS);
    }
    b.push(opt::END);
    if b.len() < MIN_LEN {
        b.resize(MIN_LEN, opt::PAD);
    }
    b
}

/// The fields of a server reply that the client acts on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reply {
    pub msg_type: u8,
    pub xid: u32,
    pub yiaddr: Ipv4Addr,
    pub chaddr: [u8; 6],
    pub server_id: Option<Ipv4Addr>,
    /// Prefix length from option 1 (None if missing or not a contiguous mask).
    pub prefix: Option<u8>,
    pub routers: Vec<Ipv4Addr>,
    pub dns: Vec<Ipv4Addr>,
    pub ntp: Vec<Ipv4Addr>,
    /// Option 15, only if it is a well-formed domain name (it ends up in resolv.conf).
    pub domain: Option<String>,
    pub mtu: Option<u16>,
    pub lease: Option<u32>,
    pub t1: Option<u32>,
    pub t2: Option<u32>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Short,
    NotReply,
    NotEthernet,
    NoMagic,
    NoMsgType,
}

/// Collects options, concatenating repeats of the same code (RFC 3396).
fn collect_opts(area: &[u8], out: &mut Vec<(u8, Vec<u8>)>) {
    let mut i = 0;
    while i < area.len() {
        let code = area[i];
        if code == opt::PAD {
            i += 1;
            continue;
        }
        if code == opt::END {
            break;
        }
        let Some(&len) = area.get(i + 1) else { break };
        let Some(val) = area.get(i + 2..i + 2 + len as usize) else {
            break;
        };
        match out.iter_mut().find(|(c, _)| *c == code) {
            Some((_, v)) => v.extend_from_slice(val),
            None => out.push((code, val.to_vec())),
        }
        i += 2 + len as usize;
    }
}

fn addrs(v: &[u8]) -> Vec<Ipv4Addr> {
    v.chunks_exact(4)
        .map(|c| Ipv4Addr::new(c[0], c[1], c[2], c[3]))
        .filter(|a| !a.is_unspecified() && !a.is_broadcast())
        .take(8)
        .collect()
}

fn addr(v: &[u8]) -> Option<Ipv4Addr> {
    (v.len() == 4).then(|| Ipv4Addr::new(v[0], v[1], v[2], v[3]))
}

fn u32_of(v: &[u8]) -> Option<u32> {
    (v.len() == 4).then(|| u32::from_be_bytes([v[0], v[1], v[2], v[3]]))
}

/// Prefix length of a contiguous netmask.
pub fn mask_to_prefix(m: Ipv4Addr) -> Option<u8> {
    let v = u32::from(m);
    let p = v.leading_ones();
    (v.checked_shl(p).unwrap_or(0) == 0 && p > 0).then_some(p as u8)
}

fn text(v: &[u8]) -> String {
    let end = v.iter().position(|&c| c == 0).unwrap_or(v.len());
    v[..end]
        .iter()
        .map(|&c| {
            if (0x20..0x7f).contains(&c) {
                c as char
            } else {
                '?'
            }
        })
        .take(128)
        .collect()
}

pub fn parse_reply(b: &[u8]) -> Result<Reply, Error> {
    if b.len() < FIXED + 4 {
        return Err(Error::Short);
    }
    if b[0] != BOOTREPLY {
        return Err(Error::NotReply);
    }
    if b[1] != HTYPE_ETHER || b[2] != 6 {
        return Err(Error::NotEthernet);
    }
    if b[FIXED..FIXED + 4] != MAGIC {
        return Err(Error::NoMagic);
    }
    let mut opts = Vec::new();
    collect_opts(&b[FIXED + 4..], &mut opts);
    // Overload: more options in `file` (1), `sname` (2) or both (3), in that order (RFC 2131 4.1).
    if let Some((_, v)) = opts.iter().find(|(c, _)| *c == opt::OVERLOAD).cloned() {
        let o = v.first().copied().unwrap_or(0);
        if o & 1 != 0 {
            collect_opts(&b[108..236], &mut opts);
        }
        if o & 2 != 0 {
            collect_opts(&b[44..108], &mut opts);
        }
    }
    let get = |c: u8| {
        opts.iter()
            .find(|(k, _)| *k == c)
            .map(|(_, v)| v.as_slice())
    };
    let msg_type = get(opt::MSG_TYPE)
        .and_then(|v| (v.len() == 1).then(|| v[0]))
        .ok_or(Error::NoMsgType)?;
    let mut chaddr = [0u8; 6];
    chaddr.copy_from_slice(&b[28..34]);
    let domain = get(opt::DOMAIN)
        .map(|v| text(v).trim_end_matches('.').to_ascii_lowercase())
        .filter(|d| valid_dns_name(d));
    Ok(Reply {
        msg_type,
        xid: u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
        yiaddr: Ipv4Addr::new(b[16], b[17], b[18], b[19]),
        chaddr,
        server_id: get(opt::SERVER_ID).and_then(addr),
        prefix: get(opt::SUBNET_MASK)
            .and_then(addr)
            .and_then(mask_to_prefix),
        routers: get(opt::ROUTER).map(addrs).unwrap_or_default(),
        dns: get(opt::DNS).map(addrs).unwrap_or_default(),
        ntp: get(opt::NTP).map(addrs).unwrap_or_default(),
        domain,
        mtu: get(opt::MTU).and_then(|v| (v.len() == 2).then(|| u16::from_be_bytes([v[0], v[1]]))),
        lease: get(opt::LEASE_TIME).and_then(u32_of),
        t1: get(opt::RENEWAL).and_then(u32_of),
        t2: get(opt::REBINDING).and_then(u32_of),
        message: get(opt::MESSAGE).map(text),
    })
}

/// Option collection, for the client's tests.
#[cfg(test)]
pub fn tests_collect(area: &[u8], out: &mut Vec<(u8, Vec<u8>)>) {
    collect_opts(area, out)
}

/// A server reply, for tests: the fields and options a real server would send.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn server_reply(
    t: u8,
    xid: u32,
    mac: [u8; 6],
    yiaddr: Ipv4Addr,
    server: Ipv4Addr,
    lease: Option<u32>,
    extra: &[(u8, Vec<u8>)],
) -> Vec<u8> {
    let mut b = vec![0u8; FIXED];
    b[0] = BOOTREPLY;
    b[1] = HTYPE_ETHER;
    b[2] = 6;
    b[4..8].copy_from_slice(&xid.to_be_bytes());
    b[16..20].copy_from_slice(&yiaddr.octets());
    b[20..24].copy_from_slice(&server.octets());
    b[28..34].copy_from_slice(&mac);
    b.extend_from_slice(&MAGIC);
    b.extend_from_slice(&[opt::MSG_TYPE, 1, t, opt::SERVER_ID, 4]);
    b.extend_from_slice(&server.octets());
    if let Some(l) = lease {
        b.extend_from_slice(&[opt::LEASE_TIME, 4]);
        b.extend_from_slice(&l.to_be_bytes());
    }
    for (c, v) in extra {
        b.push(*c);
        b.push(v.len() as u8);
        b.extend_from_slice(v);
    }
    b.push(opt::END);
    b
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [2, 0x55, 0x4e, 0x4f, 0x51, 1];

    fn req(t: u8) -> Request {
        Request {
            msg_type: t,
            xid: 0xdead_beef,
            secs: 3,
            mac: MAC,
            ciaddr: Ipv4Addr::UNSPECIFIED,
            requested: Some(Ipv4Addr::new(10, 55, 0, 23)),
            server_id: Some(Ipv4Addr::new(10, 55, 0, 1)),
            hostname: Some("OSSC".into()),
            broadcast_flag: false,
        }
    }

    #[test]
    fn request_layout() {
        let b = encode(&req(msg::REQUEST));
        assert!(b.len() >= MIN_LEN);
        assert_eq!(&b[..3], &[BOOTREQUEST, HTYPE_ETHER, 6]);
        assert_eq!(&b[4..8], &0xdead_beefu32.to_be_bytes());
        assert_eq!(&b[8..10], &3u16.to_be_bytes());
        assert_eq!(&b[28..34], &MAC);
        assert_eq!(&b[236..240], &MAGIC);
        let mut o = Vec::new();
        collect_opts(&b[240..], &mut o);
        let get = |c: u8| o.iter().find(|(k, _)| *k == c).map(|(_, v)| v.clone());
        assert_eq!(get(opt::MSG_TYPE), Some(vec![msg::REQUEST]));
        assert_eq!(get(opt::CLIENT_ID), Some([&[1u8][..], &MAC].concat()));
        assert_eq!(get(opt::REQUESTED_IP), Some(vec![10, 55, 0, 23]));
        assert_eq!(get(opt::SERVER_ID), Some(vec![10, 55, 0, 1]));
        assert_eq!(get(opt::HOSTNAME), Some(b"OSSC".to_vec()));
        assert!(get(opt::PARAM_LIST).unwrap().contains(&opt::NTP));
        // RELEASE carries no hostname/parameter list
        let r = encode(&req(msg::RELEASE));
        let mut o = Vec::new();
        collect_opts(&r[240..], &mut o);
        assert!(
            o.iter()
                .all(|(c, _)| *c != opt::HOSTNAME && *c != opt::PARAM_LIST)
        );
    }

    #[test]
    fn broadcast_flag() {
        let mut r = req(msg::DISCOVER);
        r.broadcast_flag = true;
        assert_eq!(&encode(&r)[10..12], &[0x80, 0]);
    }

    #[test]
    fn reply_round_trip() {
        let extra = vec![
            (opt::SUBNET_MASK, vec![255, 255, 255, 0]),
            (opt::ROUTER, vec![10, 55, 0, 1]),
            (opt::DNS, vec![10, 55, 0, 1, 1, 1, 1, 1]),
            (opt::DOMAIN, b"Lab.Example.\0".to_vec()),
            (opt::MTU, vec![5, 220]),
            (opt::NTP, vec![10, 55, 0, 1]),
            (opt::RENEWAL, 1800u32.to_be_bytes().to_vec()),
            (opt::REBINDING, 3150u32.to_be_bytes().to_vec()),
        ];
        let b = server_reply(
            msg::ACK,
            7,
            MAC,
            Ipv4Addr::new(10, 55, 0, 23),
            Ipv4Addr::new(10, 55, 0, 1),
            Some(3600),
            &extra,
        );
        let r = parse_reply(&b).unwrap();
        assert_eq!(r.msg_type, msg::ACK);
        assert_eq!(r.xid, 7);
        assert_eq!(r.chaddr, MAC);
        assert_eq!(r.yiaddr, Ipv4Addr::new(10, 55, 0, 23));
        assert_eq!(r.server_id, Some(Ipv4Addr::new(10, 55, 0, 1)));
        assert_eq!(r.prefix, Some(24));
        assert_eq!(r.routers, vec![Ipv4Addr::new(10, 55, 0, 1)]);
        assert_eq!(
            r.dns,
            vec![Ipv4Addr::new(10, 55, 0, 1), Ipv4Addr::new(1, 1, 1, 1)]
        );
        assert_eq!(r.domain.as_deref(), Some("lab.example"));
        assert_eq!(r.mtu, Some(1500));
        assert_eq!(r.ntp, vec![Ipv4Addr::new(10, 55, 0, 1)]);
        assert_eq!((r.lease, r.t1, r.t2), (Some(3600), Some(1800), Some(3150)));
    }

    #[test]
    fn hostile_domain_is_dropped() {
        let extra = vec![(opt::DOMAIN, b"evil\nnameserver 6.6.6.6".to_vec())];
        let b = server_reply(
            msg::ACK,
            1,
            MAC,
            Ipv4Addr::new(10, 0, 0, 2),
            Ipv4Addr::new(10, 0, 0, 1),
            Some(60),
            &extra,
        );
        assert_eq!(parse_reply(&b).unwrap().domain, None);
    }

    #[test]
    fn split_options_are_concatenated() {
        // DNS servers split across two option 6 instances (RFC 3396)
        let extra = vec![(opt::DNS, vec![1, 1, 1, 1]), (opt::DNS, vec![9, 9, 9, 9])];
        let b = server_reply(
            msg::OFFER,
            1,
            MAC,
            Ipv4Addr::new(10, 0, 0, 2),
            Ipv4Addr::new(10, 0, 0, 1),
            None,
            &extra,
        );
        assert_eq!(
            parse_reply(&b).unwrap().dns,
            vec![Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(9, 9, 9, 9)]
        );
    }

    #[test]
    fn overload_reads_file_field() {
        let mut b = server_reply(
            msg::OFFER,
            1,
            MAC,
            Ipv4Addr::new(10, 0, 0, 2),
            Ipv4Addr::new(10, 0, 0, 1),
            None,
            &[(opt::OVERLOAD, vec![1])],
        );
        // routers inside the `file` field (bytes 108..236)
        b[108..115].copy_from_slice(&[opt::ROUTER, 4, 10, 0, 0, 1, opt::END]);
        assert_eq!(
            parse_reply(&b).unwrap().routers,
            vec![Ipv4Addr::new(10, 0, 0, 1)]
        );
    }

    #[test]
    fn masks() {
        assert_eq!(mask_to_prefix(Ipv4Addr::new(255, 255, 255, 0)), Some(24));
        assert_eq!(mask_to_prefix(Ipv4Addr::new(255, 255, 255, 255)), Some(32));
        assert_eq!(mask_to_prefix(Ipv4Addr::new(255, 0, 255, 0)), None);
        assert_eq!(mask_to_prefix(Ipv4Addr::new(0, 0, 0, 0)), None);
    }

    #[test]
    fn malformed_input_never_panics() {
        assert_eq!(parse_reply(&[]), Err(Error::Short));
        let good = server_reply(
            msg::ACK,
            1,
            MAC,
            Ipv4Addr::new(10, 0, 0, 2),
            Ipv4Addr::new(10, 0, 0, 1),
            Some(60),
            &[],
        );
        let mut bad = good.clone();
        bad[0] = BOOTREQUEST;
        assert_eq!(parse_reply(&bad), Err(Error::NotReply));
        let mut bad = good.clone();
        bad[236] = 0;
        assert_eq!(parse_reply(&bad), Err(Error::NoMagic));
        // truncated options, absurd lengths, overload pointing at garbage
        for cut in 240..good.len() {
            let _ = parse_reply(&good[..cut]);
        }
        let mut x = good.clone();
        x.extend_from_slice(&[opt::DNS, 200, 1, 2]);
        let _ = parse_reply(&x);
        // deterministic pseudo-random bytes after a valid header
        let mut s = 0x1234_5678u32;
        for _ in 0..2000 {
            let mut b = good[..240].to_vec();
            for _ in 0..(s % 200) {
                s ^= s << 13;
                s ^= s >> 17;
                s ^= s << 5;
                b.push(s as u8);
            }
            let _ = parse_reply(&b);
        }
    }
}
