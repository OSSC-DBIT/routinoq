//! DHCPv4 (RFC 2131/2132) packet codec. Hand-written and strictly bounds-checked: only the
//! fields and options routerd uses are decoded; everything else is skipped by its length.
//! (dhcproto was considered; it pulls hickory-proto and the ICU/idna stack, ~90 crates.)

use std::net::Ipv4Addr;

pub const BOOTREQUEST: u8 = 1;
pub const BOOTREPLY: u8 = 2;
pub const HTYPE_ETHER: u8 = 1;
pub const MAGIC: [u8; 4] = [99, 130, 83, 99];
const FIXED: usize = 236;
const MIN_REPLY: usize = 300;
#[cfg(test)]
pub const FLAG_BROADCAST: u16 = 0x8000;

pub mod msg {
    pub const DISCOVER: u8 = 1;
    pub const OFFER: u8 = 2;
    pub const REQUEST: u8 = 3;
    pub const DECLINE: u8 = 4;
    pub const ACK: u8 = 5;
    pub const NAK: u8 = 6;
    pub const RELEASE: u8 = 7;
    pub const INFORM: u8 = 8;

    pub fn name(t: u8) -> &'static str {
        match t {
            DISCOVER => "DISCOVER",
            OFFER => "OFFER",
            REQUEST => "REQUEST",
            DECLINE => "DECLINE",
            ACK => "ACK",
            NAK => "NAK",
            RELEASE => "RELEASE",
            INFORM => "INFORM",
            _ => "UNKNOWN",
        }
    }
}

mod opt {
    pub const PAD: u8 = 0;
    pub const SUBNET_MASK: u8 = 1;
    pub const ROUTER: u8 = 3;
    pub const DNS: u8 = 6;
    pub const HOSTNAME: u8 = 12;
    pub const DOMAIN: u8 = 15;
    pub const BROADCAST: u8 = 28;
    pub const REQUESTED_IP: u8 = 50;
    pub const LEASE_TIME: u8 = 51;
    pub const MSG_TYPE: u8 = 53;
    pub const SERVER_ID: u8 = 54;
    pub const MESSAGE: u8 = 56;
    pub const RENEWAL: u8 = 58;
    pub const REBINDING: u8 = 59;
    pub const END: u8 = 255;
}

#[derive(Debug, PartialEq)]
pub enum Error {
    Short,
    BadMagic,
    BadOption,
}

/// A received client packet (BOOTREQUEST).
#[derive(Debug, Clone, PartialEq)]
pub struct Packet {
    pub op: u8,
    pub htype: u8,
    pub hlen: u8,
    pub xid: u32,
    pub flags: u16,
    pub ciaddr: Ipv4Addr,
    pub giaddr: Ipv4Addr,
    pub chaddr: [u8; 16],
    pub msg_type: Option<u8>,
    pub requested_ip: Option<Ipv4Addr>,
    pub server_id: Option<Ipv4Addr>,
    pub hostname: Option<Vec<u8>>,
}

impl Packet {
    pub fn mac(&self) -> [u8; 6] {
        let mut m = [0u8; 6];
        m.copy_from_slice(&self.chaddr[..6]);
        m
    }
}

fn ip_at(b: &[u8], at: usize) -> Ipv4Addr {
    Ipv4Addr::new(b[at], b[at + 1], b[at + 2], b[at + 3])
}

fn ip_opt(v: &[u8]) -> Option<Ipv4Addr> {
    (v.len() == 4).then(|| ip_at(v, 0))
}

pub fn parse(b: &[u8]) -> Result<Packet, Error> {
    if b.len() < FIXED + 4 {
        return Err(Error::Short);
    }
    if b[FIXED..FIXED + 4] != MAGIC {
        return Err(Error::BadMagic);
    }
    let mut chaddr = [0u8; 16];
    chaddr.copy_from_slice(&b[28..44]);
    let mut p = Packet {
        op: b[0],
        htype: b[1],
        hlen: b[2],
        xid: u32::from_be_bytes([b[4], b[5], b[6], b[7]]),
        flags: u16::from_be_bytes([b[10], b[11]]),
        ciaddr: ip_at(b, 12),
        giaddr: ip_at(b, 24),
        chaddr,
        msg_type: None,
        requested_ip: None,
        server_id: None,
        hostname: None,
    };
    let mut i = FIXED + 4;
    while i < b.len() {
        let code = b[i];
        if code == opt::PAD {
            i += 1;
            continue;
        }
        if code == opt::END {
            break;
        }
        let len = *b.get(i + 1).ok_or(Error::BadOption)? as usize;
        let v = b.get(i + 2..i + 2 + len).ok_or(Error::BadOption)?;
        match code {
            opt::MSG_TYPE if len == 1 => p.msg_type = Some(v[0]),
            opt::REQUESTED_IP => p.requested_ip = ip_opt(v),
            opt::SERVER_ID => p.server_id = ip_opt(v),
            // RFC 3396: a repeated option is concatenated.
            opt::HOSTNAME => p.hostname.get_or_insert_with(Vec::new).extend_from_slice(v),
            _ => {}
        }
        i += 2 + len;
    }
    Ok(p)
}

/// A server reply (BOOTREPLY).
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub msg_type: u8,
    pub xid: u32,
    pub flags: u16,
    pub ciaddr: Ipv4Addr,
    pub yiaddr: Ipv4Addr,
    pub chaddr: [u8; 16],
    pub hlen: u8,
    pub server_id: Ipv4Addr,
    /// Lease time; T1/T2 are sent as 1/2 and 7/8 of it.
    pub lease_seconds: Option<u32>,
    pub subnet_mask: Option<Ipv4Addr>,
    pub router: Option<Ipv4Addr>,
    pub dns: Option<Ipv4Addr>,
    pub domain: Option<String>,
    pub broadcast: Option<Ipv4Addr>,
    pub message: Option<String>,
}

fn put(out: &mut Vec<u8>, code: u8, v: &[u8]) {
    // Every value routerd sends is short; longer ones are cut rather than split.
    let v = &v[..v.len().min(255)];
    out.push(code);
    out.push(v.len() as u8);
    out.extend_from_slice(v);
}

pub fn encode(r: &Reply) -> Vec<u8> {
    let mut out = vec![0u8; FIXED];
    out[0] = BOOTREPLY;
    out[1] = HTYPE_ETHER;
    out[2] = r.hlen;
    out[4..8].copy_from_slice(&r.xid.to_be_bytes());
    out[10..12].copy_from_slice(&r.flags.to_be_bytes());
    out[12..16].copy_from_slice(&r.ciaddr.octets());
    out[16..20].copy_from_slice(&r.yiaddr.octets());
    out[28..44].copy_from_slice(&r.chaddr);
    out.extend_from_slice(&MAGIC);
    put(&mut out, opt::MSG_TYPE, &[r.msg_type]);
    put(&mut out, opt::SERVER_ID, &r.server_id.octets());
    if let Some(l) = r.lease_seconds {
        put(&mut out, opt::LEASE_TIME, &l.to_be_bytes());
        put(&mut out, opt::RENEWAL, &(l / 2).to_be_bytes());
        put(&mut out, opt::REBINDING, &((l as u64 * 7 / 8) as u32).to_be_bytes());
    }
    for (code, ip) in [
        (opt::SUBNET_MASK, r.subnet_mask),
        (opt::ROUTER, r.router),
        (opt::DNS, r.dns),
        (opt::BROADCAST, r.broadcast),
    ] {
        if let Some(ip) = ip {
            put(&mut out, code, &ip.octets());
        }
    }
    if let Some(d) = &r.domain {
        put(&mut out, opt::DOMAIN, d.as_bytes());
    }
    if let Some(m) = &r.message {
        put(&mut out, opt::MESSAGE, m.as_bytes());
    }
    out.push(opt::END);
    if out.len() < MIN_REPLY {
        out.resize(MIN_REPLY, 0);
    }
    out
}

/// Builds a client packet (tests).
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub fn client_packet(
    msg_type: u8,
    xid: u32,
    mac: [u8; 6],
    ciaddr: Ipv4Addr,
    requested: Option<Ipv4Addr>,
    server_id: Option<Ipv4Addr>,
    hostname: Option<&str>,
) -> Vec<u8> {
    let mut out = vec![0u8; FIXED];
    out[0] = BOOTREQUEST;
    out[1] = HTYPE_ETHER;
    out[2] = 6;
    out[4..8].copy_from_slice(&xid.to_be_bytes());
    out[12..16].copy_from_slice(&ciaddr.octets());
    out[28..34].copy_from_slice(&mac);
    out.extend_from_slice(&MAGIC);
    put(&mut out, opt::MSG_TYPE, &[msg_type]);
    if let Some(ip) = requested {
        put(&mut out, opt::REQUESTED_IP, &ip.octets());
    }
    if let Some(ip) = server_id {
        put(&mut out, opt::SERVER_ID, &ip.octets());
    }
    if let Some(h) = hostname {
        put(&mut out, opt::HOSTNAME, h.as_bytes());
    }
    out.push(opt::END);
    out
}

/// Parses a reply (tests).
#[cfg(test)]
pub fn parse_reply(b: &[u8]) -> Option<(u8, Ipv4Addr, Option<u32>)> {
    if b.len() < FIXED + 4 || b[0] != BOOTREPLY || b[FIXED..FIXED + 4] != MAGIC {
        return None;
    }
    let (mut t, mut lease) = (None, None);
    let mut i = FIXED + 4;
    while i < b.len() && b[i] != opt::END {
        if b[i] == opt::PAD {
            i += 1;
            continue;
        }
        let len = *b.get(i + 1)? as usize;
        let v = b.get(i + 2..i + 2 + len)?;
        match b[i] {
            opt::MSG_TYPE if len == 1 => t = Some(v[0]),
            opt::LEASE_TIME if len == 4 => lease = Some(u32::from_be_bytes([v[0], v[1], v[2], v[3]])),
            _ => {}
        }
        i += 2 + len;
    }
    Some((t?, ip_at(b, 16), lease))
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];

    #[test]
    fn parse_client_packet() {
        let b = client_packet(
            msg::REQUEST,
            0xdead_beef,
            MAC,
            Ipv4Addr::UNSPECIFIED,
            Some(Ipv4Addr::new(10, 42, 0, 100)),
            Some(Ipv4Addr::new(10, 42, 0, 1)),
            Some("phone"),
        );
        let p = parse(&b).unwrap();
        assert_eq!(p.op, BOOTREQUEST);
        assert_eq!(p.xid, 0xdead_beef);
        assert_eq!(p.mac(), MAC);
        assert_eq!(p.msg_type, Some(msg::REQUEST));
        assert_eq!(p.requested_ip, Some(Ipv4Addr::new(10, 42, 0, 100)));
        assert_eq!(p.server_id, Some(Ipv4Addr::new(10, 42, 0, 1)));
        assert_eq!(p.hostname.as_deref(), Some(&b"phone"[..]));
    }

    #[test]
    fn rejects_short_magic_and_overflowing_options() {
        let b = client_packet(msg::DISCOVER, 1, MAC, Ipv4Addr::UNSPECIFIED, None, None, None);
        assert_eq!(parse(&b[..200]), Err(Error::Short));
        let mut bad = b.clone();
        bad[236] = 0;
        assert_eq!(parse(&bad), Err(Error::BadMagic));
        // option claims 200 bytes but the packet ends
        let mut over = b[..240].to_vec();
        over.extend_from_slice(&[12, 200, b'x']);
        assert_eq!(parse(&over), Err(Error::BadOption));
        // option code with no length byte
        let mut nolen = b[..240].to_vec();
        nolen.push(12);
        assert_eq!(parse(&nolen), Err(Error::BadOption));
        // every truncation of a valid packet is handled without panicking
        for n in 0..b.len() {
            let _ = parse(&b[..n]);
        }
    }

    #[test]
    fn wrong_length_options_are_ignored() {
        let mut b = client_packet(msg::DISCOVER, 1, MAC, Ipv4Addr::UNSPECIFIED, None, None, None);
        b.pop(); // END
        b.extend_from_slice(&[50, 3, 1, 2, 3, 255]);
        assert_eq!(parse(&b).unwrap().requested_ip, None);
    }

    #[test]
    fn encode_reply_round_trip() {
        let r = Reply {
            msg_type: msg::ACK,
            xid: 7,
            flags: FLAG_BROADCAST,
            ciaddr: Ipv4Addr::UNSPECIFIED,
            yiaddr: Ipv4Addr::new(10, 42, 0, 100),
            chaddr: [0; 16],
            hlen: 6,
            server_id: Ipv4Addr::new(10, 42, 0, 1),
            lease_seconds: Some(3600),
            subnet_mask: Some(Ipv4Addr::new(255, 255, 255, 0)),
            router: Some(Ipv4Addr::new(10, 42, 0, 1)),
            dns: Some(Ipv4Addr::new(10, 42, 0, 1)),
            domain: Some("lan".into()),
            broadcast: Some(Ipv4Addr::new(10, 42, 0, 255)),
            message: None,
        };
        let b = encode(&r);
        assert!(b.len() >= MIN_REPLY);
        assert_eq!(parse_reply(&b), Some((msg::ACK, Ipv4Addr::new(10, 42, 0, 100), Some(3600))));
        assert_eq!(&b[10..12], &[0x80, 0]);
    }
}
