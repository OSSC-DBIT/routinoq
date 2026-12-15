//! Stateless DHCPv6 server (RFC 8415 6.1): answers Information-Request with the DNS server
//! (the router's address on that LAN) and the search domain. No addresses or prefixes are
//! assigned (the RA's M flag is off); every other message type is ignored.

use std::net::Ipv6Addr;

pub const SERVER_PORT: u16 = 547;
/// All_DHCP_Relay_Agents_and_Servers (link scope).
pub const ALL_SERVERS: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 1, 2);
const INFORMATION_REQUEST: u8 = 11;
const REPLY: u8 = 7;
const OPT_CLIENTID: u16 = 1;
const OPT_SERVERID: u16 = 2;
const OPT_IA_NA: u16 = 3;
const OPT_IA_TA: u16 = 4;
const OPT_DNS: u16 = 23;
const OPT_DOMAIN_LIST: u16 = 24;
const OPT_IA_PD: u16 = 25;
const OPT_REFRESH: u16 = 32;
/// Information Refresh Time: clients ask again after this (RFC 8415 21.23; minimum 600 s).
pub const REFRESH_S: u32 = 1800;

/// DUID-LL (RFC 8415 11.4) from the LAN interface's MAC.
pub fn duid_ll(mac: [u8; 6]) -> Vec<u8> {
    let mut v = vec![0, 3, 0, 1];
    v.extend_from_slice(&mac);
    v
}

fn put(b: &mut Vec<u8>, code: u16, val: &[u8]) {
    b.extend_from_slice(&code.to_be_bytes());
    b.extend_from_slice(&(val.len() as u16).to_be_bytes());
    b.extend_from_slice(val);
}

/// The Reply to a client message, or None if it must be ignored (not an Information-Request,
/// malformed, asks for addresses or prefixes, or names another server).
pub fn answer(req: &[u8], server_duid: &[u8], dns: &[Ipv6Addr], domain: &str) -> Option<Vec<u8>> {
    if req.len() < 4 || req[0] != INFORMATION_REQUEST {
        return None;
    }
    let mut client_id: Option<&[u8]> = None;
    let mut b = &req[4..];
    while !b.is_empty() {
        if b.len() < 4 {
            return None;
        }
        let code = u16::from_be_bytes([b[0], b[1]]);
        let len = usize::from(u16::from_be_bytes([b[2], b[3]]));
        let v = b.get(4..4 + len)?;
        match code {
            OPT_CLIENTID => client_id = Some(v),
            OPT_SERVERID if v != server_duid => return None,
            OPT_IA_NA | OPT_IA_TA | OPT_IA_PD => return None, // RFC 8415 16.12
            _ => {}
        }
        b = &b[4 + len..];
    }
    let mut out = vec![REPLY, req[1], req[2], req[3]];
    put(&mut out, OPT_SERVERID, server_duid);
    if let Some(c) = client_id {
        put(&mut out, OPT_CLIENTID, c);
    }
    if !dns.is_empty() {
        let v: Vec<u8> = dns.iter().flat_map(|a| a.octets()).collect();
        put(&mut out, OPT_DNS, &v);
    }
    let mut names = Vec::new();
    for l in domain.split('.').filter(|l| !l.is_empty() && l.len() < 64) {
        names.push(l.len() as u8);
        names.extend_from_slice(l.as_bytes());
    }
    if !names.is_empty() {
        names.push(0);
        put(&mut out, OPT_DOMAIN_LIST, &names);
    }
    put(&mut out, OPT_REFRESH, &REFRESH_S.to_be_bytes());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAC: [u8; 6] = [2, 0, 0, 0, 0, 1];

    fn info_req(extra: &[(u16, &[u8])]) -> Vec<u8> {
        let mut b = vec![INFORMATION_REQUEST, 0xab, 0xcd, 0xef];
        put(&mut b, OPT_CLIENTID, &[0, 3, 0, 1, 9, 9, 9, 9, 9, 9]);
        put(&mut b, 8, &[0, 0]); // elapsed time
        put(&mut b, 6, &[0, 23, 0, 24]); // ORO
        for (c, v) in extra {
            put(&mut b, *c, v);
        }
        b
    }

    #[test]
    fn reply_byte_by_byte() {
        let dns: Ipv6Addr = "fd12:3456:789a::1".parse().unwrap();
        let r = answer(&info_req(&[]), &duid_ll(MAC), &[dns], "lan").unwrap();
        let mut want = vec![REPLY, 0xab, 0xcd, 0xef];
        want.extend_from_slice(&[0, 2, 0, 10, 0, 3, 0, 1, 2, 0, 0, 0, 0, 1]);
        want.extend_from_slice(&[0, 1, 0, 10, 0, 3, 0, 1, 9, 9, 9, 9, 9, 9]);
        want.extend_from_slice(&[0, 23, 0, 16]);
        want.extend_from_slice(&dns.octets());
        want.extend_from_slice(&[0, 24, 0, 5, 3, b'l', b'a', b'n', 0]);
        want.extend_from_slice(&[0, 32, 0, 4, 0, 0, 0x07, 0x08]);
        assert_eq!(r, want);
    }

    #[test]
    fn ignored_messages() {
        let duid = duid_ll(MAC);
        let dns = ["fd00::1".parse().unwrap()];
        assert!(answer(&info_req(&[(OPT_SERVERID, &duid)]), &duid, &dns, "lan").is_some(), "our own server id is fine");
        assert!(answer(&info_req(&[(OPT_SERVERID, &[0, 3, 0, 1, 1, 1, 1, 1, 1, 1])]), &duid, &dns, "lan").is_none());
        assert!(answer(&info_req(&[(OPT_IA_NA, &[0; 12])]), &duid, &dns, "lan").is_none());
        assert!(answer(&info_req(&[(OPT_IA_PD, &[0; 12])]), &duid, &dns, "lan").is_none());
        let mut solicit = info_req(&[]);
        solicit[0] = 1;
        assert!(answer(&solicit, &duid, &dns, "lan").is_none(), "stateless: no Solicit handling");
        let mut trunc = info_req(&[]);
        trunc.truncate(trunc.len() - 1);
        assert!(answer(&trunc, &duid, &dns, "lan").is_none());
        assert!(answer(&[11, 1], &duid, &dns, "lan").is_none());
        // no client id is allowed in Information-Request; the reply then has none either
        let bare = [INFORMATION_REQUEST, 1, 2, 3];
        let r = answer(&bare, &duid, &[], "").unwrap();
        assert_eq!(r[..4], [REPLY, 1, 2, 3]);
        assert_eq!(r.len(), 4 + 4 + duid.len() + 8, "server id and refresh time only");
    }
}
