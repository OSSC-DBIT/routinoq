//! NAT-PMP (RFC 6886) and PCP (RFC 6887, MAP and ANNOUNCE) on UDP 5351: decoding, the answers,
//! and the unsolicited announcements sent to 224.0.0.1:5350. Pure: `handle` gets the datagram,
//! its (already on-link, non-router) source address, the external address, the epoch and the
//! clock, and returns the reply.

use crate::mapping::{Granted, Proto, Refusal, Service, Source, Want};
use std::net::{Ipv4Addr, Ipv6Addr};

pub const PORT: u16 = 5351;
/// Clients listen here for announcements (RFC 6886 §3.2.1, RFC 6887 §8.5)
pub const ANNOUNCE_PORT: u16 = 5350;
pub const MAX_PCP: usize = 1100;

// NAT-PMP result codes (RFC 6886 §3.5)
pub const PMP_SUCCESS: u16 = 0;
pub const PMP_UNSUPP_VERSION: u16 = 1;
pub const PMP_NOT_AUTHORIZED: u16 = 2;
pub const PMP_NETWORK_FAILURE: u16 = 3;
pub const PMP_NO_RESOURCES: u16 = 4;
pub const PMP_UNSUPP_OPCODE: u16 = 5;

// PCP opcodes and result codes (RFC 6887 §7.4, §19.2)
pub const OP_ANNOUNCE: u8 = 0;
pub const OP_MAP: u8 = 1;
pub const SUCCESS: u8 = 0;
pub const UNSUPP_VERSION: u8 = 1;
pub const NOT_AUTHORIZED: u8 = 2;
pub const MALFORMED_REQUEST: u8 = 3;
pub const UNSUPP_OPCODE: u8 = 4;
pub const UNSUPP_OPTION: u8 = 5;
pub const MALFORMED_OPTION: u8 = 6;
pub const NETWORK_FAILURE: u8 = 7;
pub const NO_RESOURCES: u8 = 8;
pub const UNSUPP_PROTOCOL: u8 = 9;
pub const USER_EX_QUOTA: u8 = 10;
pub const CANNOT_PROVIDE_EXTERNAL: u8 = 11;
pub const ADDRESS_MISMATCH: u8 = 12;
// PCP options (RFC 6887 §13)
pub const OPT_THIRD_PARTY: u8 = 1;
pub const OPT_PREFER_FAILURE: u8 = 2;
pub const OPT_FILTER: u8 = 3;

/// What the reply depends on besides the request.
#[derive(Clone, Copy, Debug)]
pub struct Ctx {
    pub client: Ipv4Addr,
    /// None while there is no WAN address
    pub ext_ip: Option<Ipv4Addr>,
    /// seconds since the mapping table started (RFC 6886 "seconds since start of epoch")
    pub epoch: u32,
    /// engine clock, seconds
    pub now: u64,
    pub natpmp: bool,
    pub pcp: bool,
}

fn be16(b: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([b[i], b[i + 1]])
}
fn be32(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

/// The reply to one datagram on port 5351 (None: drop it silently).
pub fn handle(svc: &mut Service, c: &Ctx, pkt: &[u8]) -> Option<Vec<u8>> {
    if pkt.len() < 2 || pkt[1] & 0x80 != 0 {
        return None; // too short, or a response (ours, looped back)
    }
    match pkt[0] {
        0 if c.natpmp => natpmp(svc, c, pkt),
        2 if c.pcp => Some(pcp(svc, c, pkt)),
        0 | 2 => None,
        1 => Some(pmp_header(pkt[1], PMP_UNSUPP_VERSION, c.epoch)),
        // a newer PCP: answer with the version we speak
        _ if c.pcp => Some(pcp_response(pkt[1] & 0x7f, UNSUPP_VERSION, 1800, c.epoch, &[])),
        _ => None,
    }
}

fn pmp_header(op: u8, result: u16, epoch: u32) -> Vec<u8> {
    let mut v = vec![0, 128 + (op & 0x7f)];
    v.extend_from_slice(&result.to_be_bytes());
    v.extend_from_slice(&epoch.to_be_bytes());
    v
}

/// The external-address response (also the unsolicited announcement).
pub fn pmp_external(ext_ip: Option<Ipv4Addr>, epoch: u32) -> Vec<u8> {
    let mut v = pmp_header(0, if ext_ip.is_some() { PMP_SUCCESS } else { PMP_NETWORK_FAILURE }, epoch);
    v.extend_from_slice(&ext_ip.unwrap_or(Ipv4Addr::UNSPECIFIED).octets());
    v
}

fn pmp_map_reply(op: u8, result: u16, epoch: u32, int_port: u16, ext_port: u16, lifetime: u32) -> Vec<u8> {
    let mut v = pmp_header(op, result, epoch);
    v.extend_from_slice(&int_port.to_be_bytes());
    v.extend_from_slice(&ext_port.to_be_bytes());
    v.extend_from_slice(&lifetime.to_be_bytes());
    v
}

fn natpmp(svc: &mut Service, c: &Ctx, pkt: &[u8]) -> Option<Vec<u8>> {
    let op = pkt[1];
    match op {
        0 => Some(pmp_external(c.ext_ip, c.epoch)),
        1 | 2 => {
            if pkt.len() < 12 {
                return None;
            }
            let proto = if op == 1 { Proto::Udp } else { Proto::Tcp };
            let (int_port, ext_port, lifetime) = (be16(pkt, 4), be16(pkt, 6), be32(pkt, 8));
            if lifetime == 0 {
                // RFC 6886 §3.4: delete one mapping, or all of this client's for the protocol
                if int_port == 0 {
                    svc.delete_all_of(c.client, proto, Source::NatPmp);
                } else if let Some(m) = svc.table.by_internal(c.client, proto, int_port).cloned() {
                    if svc.delete(proto, m.ext_port, Some(c.client)).is_err() {
                        return Some(pmp_map_reply(op, PMP_NETWORK_FAILURE, c.epoch, int_port, 0, 0));
                    }
                }
                return Some(pmp_map_reply(op, PMP_SUCCESS, c.epoch, int_port, 0, 0));
            }
            if int_port == 0 {
                return Some(pmp_map_reply(op, PMP_NOT_AUTHORIZED, c.epoch, 0, 0, 0));
            }
            if c.ext_ip.is_none() {
                return Some(pmp_map_reply(op, PMP_NETWORK_FAILURE, c.epoch, int_port, 0, 0));
            }
            let w = Want {
                client: c.client,
                proto,
                int_port,
                ext_port,
                exact: false,
                lease: lifetime,
                description: format!("NAT-PMP {} {int_port}", proto.name()),
                enabled: true,
                source: Source::NatPmp,
                nonce: None,
                prefer_failure: false,
            };
            Some(match svc.add(c.now, &w) {
                Ok(Granted { ext_port, lease }) => pmp_map_reply(op, PMP_SUCCESS, c.epoch, int_port, ext_port, lease),
                Err(e) => {
                    let code = match e {
                        Refusal::NoResources(_) => PMP_NO_RESOURCES,
                        Refusal::Failure(_) => PMP_NETWORK_FAILURE,
                        _ => PMP_NOT_AUTHORIZED,
                    };
                    pmp_map_reply(op, code, c.epoch, int_port, 0, 0)
                }
            })
        }
        _ => Some(pmp_header(op, PMP_UNSUPP_OPCODE, c.epoch)),
    }
}

fn mapped(ip: Ipv4Addr) -> [u8; 16] {
    ip.to_ipv6_mapped().octets()
}

/// The IPv4 address inside an IPv4-mapped IPv6 address (None for real IPv6).
fn unmapped(b: &[u8]) -> Option<Ipv4Addr> {
    let a = Ipv6Addr::from(<[u8; 16]>::try_from(b).ok()?);
    a.to_ipv4_mapped()
}

/// Short-lived errors (30 s) vs. long-lived ones (30 min), RFC 6887 §7.4.
fn error_lifetime(result: u8) -> u32 {
    match result {
        NETWORK_FAILURE | NO_RESOURCES | USER_EX_QUOTA | CANNOT_PROVIDE_EXTERNAL | ADDRESS_MISMATCH => 30,
        _ => 1800,
    }
}

/// A PCP response: header (24 bytes) + opcode data.
pub fn pcp_response(op: u8, result: u8, lifetime: u32, epoch: u32, data: &[u8]) -> Vec<u8> {
    let mut v = vec![2, 0x80 | op, 0, result];
    v.extend_from_slice(&lifetime.to_be_bytes());
    v.extend_from_slice(&epoch.to_be_bytes());
    v.extend_from_slice(&[0u8; 12]);
    v.extend_from_slice(data);
    v
}

/// The unsolicited ANNOUNCE (RFC 6887 §14.1.3), sent after a restart or an address change.
pub fn pcp_announce(epoch: u32) -> Vec<u8> {
    pcp_response(OP_ANNOUNCE, SUCCESS, 0, epoch, &[])
}

fn pcp(svc: &mut Service, c: &Ctx, pkt: &[u8]) -> Vec<u8> {
    let op = pkt[1] & 0x7f;
    let err = |result: u8, data: &[u8]| pcp_response(op, result, error_lifetime(result), c.epoch, data);
    if pkt.len() < 24 || pkt.len() > MAX_PCP || pkt.len() % 4 != 0 {
        return err(MALFORMED_REQUEST, &[]);
    }
    if unmapped(&pkt[8..24]) != Some(c.client) {
        return err(ADDRESS_MISMATCH, &[]);
    }
    let lifetime = be32(pkt, 4);
    match op {
        OP_ANNOUNCE => pcp_response(OP_ANNOUNCE, SUCCESS, 0, c.epoch, &[]),
        OP_MAP => {
            let Some(data) = pkt.get(24..60) else { return err(MALFORMED_REQUEST, &[]) };
            map(svc, c, lifetime, data, &pkt[60..])
        }
        _ => err(UNSUPP_OPCODE, &[]),
    }
}

fn map(svc: &mut Service, c: &Ctx, lifetime: u32, data: &[u8], mut opts: &[u8]) -> Vec<u8> {
    let err = |result: u8| pcp_response(OP_MAP, result, error_lifetime(result), c.epoch, data);
    let mut prefer_failure = false;
    while !opts.is_empty() {
        if opts.len() < 4 {
            return err(MALFORMED_OPTION);
        }
        let (code, len) = (opts[0], usize::from(be16(opts, 2)));
        let padded = (len + 3) & !3;
        if 4 + padded > opts.len() {
            return err(MALFORMED_OPTION);
        }
        match code {
            // secure mode: a client maps only to itself
            OPT_THIRD_PARTY => return err(NOT_AUTHORIZED),
            OPT_PREFER_FAILURE if len == 0 => prefer_failure = true,
            OPT_PREFER_FAILURE => return err(MALFORMED_OPTION),
            OPT_FILTER => return err(UNSUPP_OPTION),
            // 0-127 are mandatory to process, 128-255 optional (RFC 6887 §7.3)
            c if c < 128 => return err(UNSUPP_OPTION),
            _ => {}
        }
        opts = &opts[4 + padded..];
    }
    let nonce: [u8; 12] = data[..12].try_into().unwrap_or([0; 12]);
    let Some(proto) = Proto::from_ipproto(data[12]) else { return err(UNSUPP_PROTOCOL) };
    let int_port = be16(data, 16);
    let ext_port = be16(data, 18);
    let want_ip = unmapped(&data[20..36]).filter(|ip| !ip.is_unspecified());
    let reply = |lease: u32, port: u16, ip: Ipv4Addr| {
        let mut d = data[..20].to_vec();
        d[18..20].copy_from_slice(&port.to_be_bytes());
        d.extend_from_slice(&mapped(ip));
        pcp_response(OP_MAP, SUCCESS, lease, c.epoch, &d)
    };
    if lifetime == 0 {
        // delete: our mapping for this internal port (all of them for port 0), if the nonce fits
        let mine: Vec<_> = svc
            .table
            .all()
            .filter(|m| m.client == c.client && m.proto == proto && (int_port == 0 || m.int_port == int_port))
            .cloned()
            .collect();
        if mine.iter().any(|m| m.nonce.is_some_and(|n| n != nonce)) {
            return err(NOT_AUTHORIZED);
        }
        for m in mine {
            if svc.delete(proto, m.ext_port, Some(c.client)).is_err() {
                return err(NETWORK_FAILURE);
            }
        }
        return reply(0, 0, c.ext_ip.unwrap_or(Ipv4Addr::UNSPECIFIED));
    }
    if int_port == 0 {
        return err(NOT_AUTHORIZED); // "all ports" mappings are not offered
    }
    let Some(ext_ip) = c.ext_ip else { return err(NETWORK_FAILURE) };
    if prefer_failure && want_ip.is_some_and(|ip| ip != ext_ip) {
        return err(CANNOT_PROVIDE_EXTERNAL);
    }
    let w = Want {
        client: c.client,
        proto,
        int_port,
        ext_port,
        exact: false,
        lease: lifetime,
        description: format!("PCP {} {int_port}", proto.name()),
        enabled: true,
        source: Source::Pcp,
        nonce: Some(nonce),
        prefer_failure,
    };
    match svc.add(c.now, &w) {
        Ok(g) => reply(g.lease, g.ext_port, ext_ip),
        Err(Refusal::NoResources(why)) if why.contains("max_per_client") => err(USER_EX_QUOTA),
        Err(Refusal::NoResources(_)) => err(NO_RESOURCES),
        Err(Refusal::Conflict) => err(CANNOT_PROVIDE_EXTERNAL),
        Err(Refusal::NotAuthorized(_)) if prefer_failure => err(CANNOT_PROVIDE_EXTERNAL),
        Err(Refusal::NotAuthorized(_) | Refusal::NonceMismatch) => err(NOT_AUTHORIZED),
        Err(Refusal::Failure(_)) => err(NETWORK_FAILURE),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::Limits;
    use crate::mapping::tests::{A, B, service};

    const WAN: Ipv4Addr = Ipv4Addr::new(10, 55, 0, 23);

    fn ctx(client: Ipv4Addr) -> Ctx {
        Ctx { client, ext_ip: Some(WAN), epoch: 77, now: 1000, natpmp: true, pcp: true }
    }

    fn pmp_map(op: u8, int: u16, ext: u16, life: u32) -> Vec<u8> {
        let mut v = vec![0, op, 0, 0];
        v.extend_from_slice(&int.to_be_bytes());
        v.extend_from_slice(&ext.to_be_bytes());
        v.extend_from_slice(&life.to_be_bytes());
        v
    }

    #[test]
    fn natpmp_external_address() {
        let (mut s, _) = service(Limits::default());
        let r = handle(&mut s, &ctx(A), &[0, 0]).unwrap();
        assert_eq!(r, vec![0, 128, 0, 0, 0, 0, 0, 77, 10, 55, 0, 23]);
        let no_wan = Ctx { ext_ip: None, ..ctx(A) };
        assert_eq!(handle(&mut s, &no_wan, &[0, 0]).unwrap()[2..4], [0, 3], "network failure");
        assert_eq!(pmp_external(Some(WAN), 5).len(), 12);
    }

    #[test]
    fn natpmp_map_refresh_delete() {
        let (mut s, fw) = service(Limits::default());
        // TCP (op 2), internal 8080, suggested 8080, 7200 s -> capped at 3600
        let r = handle(&mut s, &ctx(A), &pmp_map(2, 8080, 8080, 7200)).unwrap();
        assert_eq!(r.len(), 16);
        assert_eq!(&r[..4], &[0, 130, 0, 0]);
        assert_eq!(be32(&r, 4), 77, "epoch");
        assert_eq!((be16(&r, 8), be16(&r, 10), be32(&r, 12)), (8080, 8080, 3600));
        assert_eq!(fw.applied.borrow().last().unwrap(), &vec![(Proto::Tcp, 8080, A, 8080)]);
        // UDP (op 1) with no suggestion gets the internal port
        let r = handle(&mut s, &ctx(A), &pmp_map(1, 9000, 0, 600)).unwrap();
        assert_eq!((r[1], be16(&r, 10), be32(&r, 12)), (129, 9000, 600));
        // B asks for 8080: gets another port
        let r = handle(&mut s, &ctx(B), &pmp_map(2, 8080, 8080, 600)).unwrap();
        assert_eq!(be16(&r, 2), 0);
        assert_ne!(be16(&r, 10), 8080);
        // delete A's TCP 8080 (lifetime 0)
        let r = handle(&mut s, &ctx(A), &pmp_map(2, 8080, 0, 0)).unwrap();
        assert_eq!((be16(&r, 2), be16(&r, 8), be16(&r, 10), be32(&r, 12)), (0, 8080, 0, 0));
        assert!(s.table.get(Proto::Tcp, 8080).is_none());
        // delete all of A's UDP mappings
        handle(&mut s, &ctx(A), &pmp_map(1, 0, 0, 0)).unwrap();
        assert_eq!(s.table.of_client(A), 0);
        assert_eq!(s.table.of_client(B), 1);
    }

    #[test]
    fn natpmp_errors() {
        let (mut s, _) = service(Limits { max_per_client: 1, ..Limits::default() });
        // internal port below the allowed range
        let r = handle(&mut s, &ctx(A), &pmp_map(2, 22, 22, 600)).unwrap();
        assert_eq!(be16(&r, 2), PMP_NOT_AUTHORIZED);
        assert!(handle(&mut s, &ctx(A), &pmp_map(2, 5000, 5000, 600)).is_some());
        let r = handle(&mut s, &ctx(A), &pmp_map(2, 5001, 5001, 600)).unwrap();
        assert_eq!(be16(&r, 2), PMP_NO_RESOURCES);
        // internal port 0 with a lifetime
        assert_eq!(be16(&handle(&mut s, &ctx(A), &pmp_map(2, 0, 0, 600)).unwrap(), 2), PMP_NOT_AUTHORIZED);
        // unsupported opcode, version 1, short and response packets
        assert_eq!(handle(&mut s, &ctx(A), &[0, 9]).unwrap(), vec![0, 137, 0, 5, 0, 0, 0, 77]);
        assert_eq!(handle(&mut s, &ctx(A), &[1, 0]).unwrap(), vec![0, 128, 0, 1, 0, 0, 0, 77]);
        assert!(handle(&mut s, &ctx(A), &[0]).is_none());
        assert!(handle(&mut s, &ctx(A), &[0, 2, 0]).is_none(), "truncated map request");
        assert!(handle(&mut s, &ctx(A), &[0, 128]).is_none(), "a response");
        // NAT-PMP switched off: silence
        let off = Ctx { natpmp: false, ..ctx(A) };
        assert!(handle(&mut s, &off, &[0, 0]).is_none());
    }

    fn pcp_req(op: u8, life: u32, client: Ipv4Addr, data: &[u8], opts: &[u8]) -> Vec<u8> {
        let mut v = vec![2, op, 0, 0];
        v.extend_from_slice(&life.to_be_bytes());
        v.extend_from_slice(&client.to_ipv6_mapped().octets());
        v.extend_from_slice(data);
        v.extend_from_slice(opts);
        v
    }

    fn map_data(nonce: u8, proto: u8, int: u16, ext: u16, ip: Ipv4Addr) -> Vec<u8> {
        let mut d = vec![nonce; 12];
        d.extend_from_slice(&[proto, 0, 0, 0]);
        d.extend_from_slice(&int.to_be_bytes());
        d.extend_from_slice(&ext.to_be_bytes());
        d.extend_from_slice(&if ip.is_unspecified() { [0u8; 16] } else { ip.to_ipv6_mapped().octets() });
        d
    }

    fn result(r: &[u8]) -> u8 {
        assert_eq!(r[0], 2);
        r[3]
    }

    #[test]
    fn pcp_map_and_delete() {
        let (mut s, fw) = service(Limits::default());
        let r = handle(&mut s, &ctx(A), &pcp_req(1, 7200, A, &map_data(7, 17, 4500, 4500, Ipv4Addr::UNSPECIFIED), &[])).unwrap();
        assert_eq!(r.len(), 60);
        assert_eq!((r[1], result(&r)), (0x81, SUCCESS));
        assert_eq!(be32(&r, 4), 3600, "lifetime capped");
        assert_eq!(be32(&r, 8), 77, "epoch");
        assert_eq!(&r[24..36], &[7; 12], "nonce echoed");
        assert_eq!((r[36], be16(&r, 40), be16(&r, 42)), (17, 4500, 4500));
        assert_eq!(&r[44..60], &WAN.to_ipv6_mapped().octets());
        assert_eq!(fw.applied.borrow().last().unwrap(), &vec![(Proto::Udp, 4500, A, 4500)]);
        // refresh with another nonce is refused; with the right one it works
        let r = handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &map_data(8, 17, 4500, 0, Ipv4Addr::UNSPECIFIED), &[])).unwrap();
        assert_eq!(result(&r), NOT_AUTHORIZED);
        assert_eq!(be32(&r, 4), 1800, "long-lived error");
        let r = handle(&mut s, &ctx(A), &pcp_req(1, 0, A, &map_data(8, 17, 4500, 0, Ipv4Addr::UNSPECIFIED), &[])).unwrap();
        assert_eq!(result(&r), NOT_AUTHORIZED, "delete needs the nonce too");
        let r = handle(&mut s, &ctx(A), &pcp_req(1, 0, A, &map_data(7, 17, 4500, 0, Ipv4Addr::UNSPECIFIED), &[])).unwrap();
        assert_eq!((result(&r), be32(&r, 4)), (SUCCESS, 0));
        assert_eq!(s.table.len(), 0);
    }

    #[test]
    fn pcp_refuses_other_clients_and_odd_requests() {
        let (mut s, _) = service(Limits::default());
        let d = map_data(1, 6, 5000, 5000, Ipv4Addr::UNSPECIFIED);
        // the client field says B but the packet comes from A
        let r = handle(&mut s, &ctx(A), &pcp_req(1, 600, B, &d, &[])).unwrap();
        assert_eq!((result(&r), be32(&r, 4)), (ADDRESS_MISMATCH, 30));
        // THIRD_PARTY (for B) from A
        let mut tp = vec![OPT_THIRD_PARTY, 0, 0, 16];
        tp.extend_from_slice(&B.to_ipv6_mapped().octets());
        assert_eq!(result(&handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &d, &tp)).unwrap()), NOT_AUTHORIZED);
        assert_eq!(s.table.len(), 0);
        // FILTER is not supported; unknown mandatory option; optional ones are ignored
        let filter = [OPT_FILTER, 0, 0, 20].iter().copied().chain([0u8; 20]).collect::<Vec<_>>();
        assert_eq!(result(&handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &d, &filter)).unwrap()), UNSUPP_OPTION);
        assert_eq!(result(&handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &d, &[99, 0, 0, 0])).unwrap()), UNSUPP_OPTION);
        assert_eq!(result(&handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &d, &[200, 0, 0, 0])).unwrap()), SUCCESS);
        // malformed option length
        assert_eq!(result(&handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &d, &[200, 0, 0, 8])).unwrap()), MALFORMED_OPTION);
        // protocols
        let sctp = map_data(1, 132, 5000, 0, Ipv4Addr::UNSPECIFIED);
        assert_eq!(result(&handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &sctp, &[])).unwrap()), UNSUPP_PROTOCOL);
        let all = map_data(1, 0, 0, 0, Ipv4Addr::UNSPECIFIED);
        assert_eq!(result(&handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &all, &[])).unwrap()), UNSUPP_PROTOCOL);
        let any_port = map_data(1, 6, 0, 0, Ipv4Addr::UNSPECIFIED);
        assert_eq!(result(&handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &any_port, &[])).unwrap()), NOT_AUTHORIZED);
        // sizes, opcodes, versions
        assert_eq!(result(&handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &d[..20], &[])).unwrap()), MALFORMED_REQUEST);
        assert_eq!(result(&handle(&mut s, &ctx(A), &[2, 1, 0, 0, 0, 0]).unwrap()), MALFORMED_REQUEST);
        assert_eq!(result(&handle(&mut s, &ctx(A), &vec![2; 1104]).unwrap()), MALFORMED_REQUEST);
        assert_eq!(result(&handle(&mut s, &ctx(A), &pcp_req(2, 600, A, &[0; 56], &[])).unwrap()), UNSUPP_OPCODE, "PEER");
        assert_eq!(result(&handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &d, &[]).iter().enumerate().map(|(i, b)| if i == 0 { 3 } else { *b }).collect::<Vec<_>>()).unwrap()), UNSUPP_VERSION);
    }

    #[test]
    fn pcp_prefer_failure_and_announce() {
        let (mut s, _) = service(Limits::default());
        // the suggested port is reserved: with PREFER_FAILURE that is an error, without it another port
        let d = map_data(1, 6, 5000, 22, Ipv4Addr::UNSPECIFIED);
        let pf = [OPT_PREFER_FAILURE, 0, 0, 0];
        assert_eq!(result(&handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &d, &pf)).unwrap()), CANNOT_PROVIDE_EXTERNAL);
        let r = handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &d, &[])).unwrap();
        assert_eq!((result(&r), be16(&r, 42)), (SUCCESS, 5000));
        // another external address than ours, with PREFER_FAILURE
        let other = map_data(2, 6, 5001, 5001, Ipv4Addr::new(192, 0, 2, 1));
        assert_eq!(result(&handle(&mut s, &ctx(A), &pcp_req(1, 600, A, &other, &pf)).unwrap()), CANNOT_PROVIDE_EXTERNAL);
        // no WAN
        let no_wan = Ctx { ext_ip: None, ..ctx(A) };
        let r = handle(&mut s, &no_wan, &pcp_req(1, 600, A, &map_data(3, 6, 6000, 0, Ipv4Addr::UNSPECIFIED), &[])).unwrap();
        assert_eq!((result(&r), be32(&r, 4)), (NETWORK_FAILURE, 30));
        // ANNOUNCE request and the unsolicited one
        let r = handle(&mut s, &ctx(A), &pcp_req(0, 0, A, &[], &[])).unwrap();
        assert_eq!((r.len(), r[1], result(&r)), (24, 0x80, SUCCESS));
        assert_eq!(pcp_announce(9), {
            let mut v = vec![2, 0x80, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9];
            v.extend_from_slice(&[0; 12]);
            v
        });
    }

    #[test]
    fn garbage_never_panics() {
        let (mut s, _) = service(Limits::default());
        let mut x = 0x1357_9BDFu32;
        for len in 0..400 {
            let mut v: Vec<u8> = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    x as u8
                })
                .collect();
            if len > 1 {
                v[0] = (len % 3) as u8;
                v[1] &= 0x7f;
            }
            if len >= 24 {
                v[8..24].copy_from_slice(&A.to_ipv6_mapped().octets());
            }
            let _ = handle(&mut s, &ctx(A), &v);
        }
    }
}
