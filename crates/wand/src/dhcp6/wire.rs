//! DHCPv6 client side of RFC 8415: encode our messages (Solicit, Request, Renew, Rebind, Release),
//! decode the server's (Advertise, Reply). Hand-written and strictly bounds-checked: a truncated
//! or overrunning option discards the whole message; unknown options are skipped.

use crate::config::valid_dns_name;
use std::net::Ipv6Addr;

pub const CLIENT_PORT: u16 = 546;
pub const SERVER_PORT: u16 = 547;
/// All_DHCP_Relay_Agents_and_Servers (link scope).
pub const ALL_SERVERS: Ipv6Addr = Ipv6Addr::new(0xff02, 0, 0, 0, 0, 0, 1, 2);
/// Lifetimes and timers of 0xffffffff mean "infinity".
pub const INFINITY: u32 = u32::MAX;

pub mod msg {
    pub const SOLICIT: u8 = 1;
    pub const ADVERTISE: u8 = 2;
    pub const REQUEST: u8 = 3;
    pub const RENEW: u8 = 5;
    pub const REBIND: u8 = 6;
    pub const REPLY: u8 = 7;
    pub const RELEASE: u8 = 8;
    pub const INFORMATION_REQUEST: u8 = 11;

    pub fn name(t: u8) -> &'static str {
        match t {
            SOLICIT => "Solicit",
            ADVERTISE => "Advertise",
            REQUEST => "Request",
            4 => "Confirm",
            RENEW => "Renew",
            REBIND => "Rebind",
            REPLY => "Reply",
            RELEASE => "Release",
            9 => "Decline",
            10 => "Reconfigure",
            INFORMATION_REQUEST => "Information-Request",
            _ => "unknown",
        }
    }
}

pub mod opt {
    pub const CLIENTID: u16 = 1;
    pub const SERVERID: u16 = 2;
    pub const IA_NA: u16 = 3;
    pub const IAADDR: u16 = 5;
    pub const ORO: u16 = 6;
    pub const PREFERENCE: u16 = 7;
    pub const ELAPSED_TIME: u16 = 8;
    pub const STATUS_CODE: u16 = 13;
    pub const RAPID_COMMIT: u16 = 14;
    pub const DNS_SERVERS: u16 = 23;
    pub const DOMAIN_LIST: u16 = 24;
    pub const IA_PD: u16 = 25;
    pub const IAPREFIX: u16 = 26;
    pub const SOL_MAX_RT: u16 = 82;
}

/// Status codes (RFC 8415 21.13); not every one is acted on, all are listed.
#[allow(dead_code)]
pub mod status {
    pub const SUCCESS: u16 = 0;
    pub const UNSPEC_FAIL: u16 = 1;
    pub const NO_ADDRS_AVAIL: u16 = 2;
    pub const NO_BINDING: u16 = 3;
    pub const NOT_ON_LINK: u16 = 4;
    pub const USE_MULTICAST: u16 = 5;
    pub const NO_PREFIX_AVAIL: u16 = 6;
}

/// What we ask servers for (Option Request option): DNS servers, domain list, SOL_MAX_RT
/// (RFC 8415 requires SOL_MAX_RT in the ORO of Solicit, Request, Renew and Rebind).
const ORO: [u16; 3] = [opt::DNS_SERVERS, opt::DOMAIN_LIST, opt::SOL_MAX_RT];

/// IAID, held prefixes (address, length), prefix-length hint.
pub type PdRequest = (u32, Vec<(Ipv6Addr, u8)>, u8);

/// One client message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientMsg {
    pub msg_type: u8,
    pub xid: [u8; 3],
    pub duid: Vec<u8>,
    pub server_id: Option<Vec<u8>>,
    /// Centiseconds since the exchange began.
    pub elapsed_cs: u16,
    /// IA_NA: IAID and the addresses we hold (lifetimes are sent as 0, RFC 8415 21.6).
    pub ia_na: Option<(u32, Vec<Ipv6Addr>)>,
    /// IA_PD: IAID, the prefixes we hold, and a prefix-length hint (0: none) used when we hold none.
    pub ia_pd: Option<PdRequest>,
    pub rapid_commit: bool,
}

fn put(b: &mut Vec<u8>, code: u16, val: &[u8]) {
    b.extend_from_slice(&code.to_be_bytes());
    b.extend_from_slice(&(val.len() as u16).to_be_bytes());
    b.extend_from_slice(val);
}

pub fn encode(m: &ClientMsg) -> Vec<u8> {
    let mut b = vec![m.msg_type, m.xid[0], m.xid[1], m.xid[2]];
    put(&mut b, opt::CLIENTID, &m.duid);
    if let Some(s) = &m.server_id {
        put(&mut b, opt::SERVERID, s);
    }
    put(&mut b, opt::ELAPSED_TIME, &m.elapsed_cs.to_be_bytes());
    if m.msg_type != msg::RELEASE {
        let oro: Vec<u8> = ORO.iter().flat_map(|c| c.to_be_bytes()).collect();
        put(&mut b, opt::ORO, &oro);
    }
    if m.rapid_commit {
        put(&mut b, opt::RAPID_COMMIT, &[]);
    }
    if let Some((iaid, addrs)) = &m.ia_na {
        let mut ia = Vec::new();
        ia.extend_from_slice(&iaid.to_be_bytes());
        ia.extend_from_slice(&[0u8; 8]); // T1, T2: the server decides
        for a in addrs {
            let mut v = a.octets().to_vec();
            v.extend_from_slice(&[0u8; 8]); // preferred, valid
            put(&mut ia, opt::IAADDR, &v);
        }
        put(&mut b, opt::IA_NA, &ia);
    }
    if let Some((iaid, prefixes, hint)) = &m.ia_pd {
        let mut ia = Vec::new();
        ia.extend_from_slice(&iaid.to_be_bytes());
        ia.extend_from_slice(&[0u8; 8]);
        let mut iaprefix = |p: Ipv6Addr, len: u8| {
            let mut v = vec![0u8; 8]; // preferred, valid
            v.push(len);
            v.extend_from_slice(&p.octets());
            put(&mut ia, opt::IAPREFIX, &v);
        };
        if prefixes.is_empty() {
            if *hint > 0 {
                iaprefix(Ipv6Addr::UNSPECIFIED, *hint);
            }
        } else {
            for (p, l) in prefixes {
                iaprefix(*p, *l);
            }
        }
        put(&mut b, opt::IA_PD, &ia);
    }
    b
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WireError {
    Short,
    BadOption(u16),
}

/// An address (IA_NA, length 128) or prefix (IA_PD) with its lifetimes in seconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IaLease {
    pub addr: Ipv6Addr,
    pub len: u8,
    pub preferred: u32,
    pub valid: u32,
    /// A status code inside the IAADDR/IAPREFIX option (nonzero: unusable).
    pub status: u16,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ia {
    pub iaid: u32,
    pub t1: u32,
    pub t2: u32,
    /// The IA's own status code (0 when absent).
    pub status: u16,
    pub leases: Vec<IaLease>,
}

/// A server message (Advertise or Reply).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServerMsg {
    pub msg_type: u8,
    pub xid: [u8; 3],
    pub client_id: Option<Vec<u8>>,
    pub server_id: Option<Vec<u8>>,
    /// Top-level status code and message (None when absent: success).
    pub status: Option<(u16, String)>,
    pub preference: u8,
    pub rapid_commit: bool,
    pub ia_na: Vec<Ia>,
    pub ia_pd: Vec<Ia>,
    pub dns: Vec<Ipv6Addr>,
    pub domains: Vec<String>,
    pub sol_max_rt: Option<u32>,
}

/// Iterate (code, value) over an option area; an option that overruns is an error.
fn options(mut b: &[u8]) -> Result<Vec<(u16, &[u8])>, WireError> {
    let mut out = Vec::new();
    while !b.is_empty() {
        if b.len() < 4 {
            return Err(WireError::Short);
        }
        let code = u16::from_be_bytes([b[0], b[1]]);
        let len = usize::from(u16::from_be_bytes([b[2], b[3]]));
        if b.len() < 4 + len {
            return Err(WireError::BadOption(code));
        }
        out.push((code, &b[4..4 + len]));
        b = &b[4 + len..];
    }
    Ok(out)
}

fn u32_at(v: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([v[i], v[i + 1], v[i + 2], v[i + 3]])
}

fn status_of(v: &[u8]) -> Result<(u16, String), WireError> {
    if v.len() < 2 {
        return Err(WireError::BadOption(opt::STATUS_CODE));
    }
    let text: String = String::from_utf8_lossy(&v[2..]).chars().filter(|c| !c.is_control()).take(120).collect();
    Ok((u16::from_be_bytes([v[0], v[1]]), text))
}

fn parse_ia(code: u16, v: &[u8]) -> Result<Ia, WireError> {
    if v.len() < 12 {
        return Err(WireError::BadOption(code));
    }
    let mut ia = Ia { iaid: u32_at(v, 0), t1: u32_at(v, 4), t2: u32_at(v, 8), status: 0, leases: Vec::new() };
    for (c, sub) in options(&v[12..])? {
        match (code, c) {
            (_, opt::STATUS_CODE) => ia.status = status_of(sub)?.0,
            (opt::IA_NA, opt::IAADDR) => {
                if sub.len() < 24 {
                    return Err(WireError::BadOption(c));
                }
                let mut status = 0;
                for (cc, s) in options(&sub[24..])? {
                    if cc == opt::STATUS_CODE {
                        status = status_of(s)?.0;
                    }
                }
                let addr = Ipv6Addr::from(<[u8; 16]>::try_from(&sub[..16]).map_err(|_| WireError::Short)?);
                ia.leases.push(IaLease { addr, len: 128, preferred: u32_at(sub, 16), valid: u32_at(sub, 20), status });
            }
            (opt::IA_PD, opt::IAPREFIX) => {
                if sub.len() < 25 {
                    return Err(WireError::BadOption(c));
                }
                let mut status = 0;
                for (cc, s) in options(&sub[25..])? {
                    if cc == opt::STATUS_CODE {
                        status = status_of(s)?.0;
                    }
                }
                let len = sub[8];
                let addr = Ipv6Addr::from(<[u8; 16]>::try_from(&sub[9..25]).map_err(|_| WireError::Short)?);
                ia.leases.push(IaLease { addr, len, preferred: u32_at(sub, 0), valid: u32_at(sub, 4), status });
            }
            _ => {}
        }
    }
    Ok(ia)
}

/// RFC 1035 names without compression (RFC 8415 10); invalid names are dropped.
fn domain_list(v: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut cur: Vec<String> = Vec::new();
    while i < v.len() {
        let l = usize::from(v[i]);
        i += 1;
        if l == 0 {
            let name = cur.join(".");
            if valid_dns_name(&name) && !out.contains(&name) {
                out.push(name);
            }
            cur.clear();
            continue;
        }
        if l > 63 || i + l > v.len() {
            break;
        }
        cur.push(String::from_utf8_lossy(&v[i..i + l]).to_ascii_lowercase());
        i += l;
    }
    out.truncate(6);
    out
}

pub fn parse(b: &[u8]) -> Result<ServerMsg, WireError> {
    if b.len() < 4 {
        return Err(WireError::Short);
    }
    let mut m = ServerMsg { msg_type: b[0], xid: [b[1], b[2], b[3]], ..Default::default() };
    for (code, v) in options(&b[4..])? {
        match code {
            opt::CLIENTID if !v.is_empty() => m.client_id = Some(v.to_vec()),
            opt::SERVERID if !v.is_empty() => m.server_id = Some(v.to_vec()),
            opt::STATUS_CODE => m.status = Some(status_of(v)?),
            opt::PREFERENCE if v.len() == 1 => m.preference = v[0],
            opt::RAPID_COMMIT => m.rapid_commit = true,
            opt::IA_NA => m.ia_na.push(parse_ia(code, v)?),
            opt::IA_PD => m.ia_pd.push(parse_ia(code, v)?),
            opt::DNS_SERVERS if v.len() % 16 == 0 => {
                for c in v.chunks_exact(16) {
                    let a = Ipv6Addr::from(<[u8; 16]>::try_from(c).map_err(|_| WireError::Short)?);
                    if !a.is_unspecified() && !a.is_loopback() && !a.is_multicast() && !m.dns.contains(&a) {
                        m.dns.push(a);
                    }
                }
            }
            opt::DOMAIN_LIST => m.domains = domain_list(v),
            opt::SOL_MAX_RT if v.len() == 4 => m.sol_max_rt = Some(u32_at(v, 0)),
            _ => {}
        }
    }
    Ok(m)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// A server message built option by option (RFC 8415 layouts), for the client tests.
    pub struct Srv {
        pub b: Vec<u8>,
    }

    impl Srv {
        pub fn new(t: u8, xid: [u8; 3]) -> Srv {
            Srv { b: vec![t, xid[0], xid[1], xid[2]] }
        }
        pub fn opt(mut self, code: u16, v: &[u8]) -> Srv {
            put(&mut self.b, code, v);
            self
        }
        pub fn ids(self, client: &[u8], server: &[u8]) -> Srv {
            self.opt(opt::CLIENTID, client).opt(opt::SERVERID, server)
        }
        /// IA_PD with prefixes (prefix, len, preferred, valid) and an optional IA status.
        pub fn pd(self, iaid: u32, t1: u32, t2: u32, prefixes: &[(&str, u8, u32, u32)], ia_status: Option<u16>) -> Srv {
            let mut ia = Vec::new();
            ia.extend_from_slice(&iaid.to_be_bytes());
            ia.extend_from_slice(&t1.to_be_bytes());
            ia.extend_from_slice(&t2.to_be_bytes());
            for (p, len, pl, vl) in prefixes {
                let mut v = Vec::new();
                v.extend_from_slice(&pl.to_be_bytes());
                v.extend_from_slice(&vl.to_be_bytes());
                v.push(*len);
                v.extend_from_slice(&p.parse::<Ipv6Addr>().unwrap().octets());
                put(&mut ia, opt::IAPREFIX, &v);
            }
            if let Some(s) = ia_status {
                put(&mut ia, opt::STATUS_CODE, &s.to_be_bytes());
            }
            self.opt(opt::IA_PD, &ia)
        }
        pub fn na(self, iaid: u32, t1: u32, t2: u32, addrs: &[(&str, u32, u32)], ia_status: Option<u16>) -> Srv {
            let mut ia = Vec::new();
            ia.extend_from_slice(&iaid.to_be_bytes());
            ia.extend_from_slice(&t1.to_be_bytes());
            ia.extend_from_slice(&t2.to_be_bytes());
            for (a, pl, vl) in addrs {
                let mut v = a.parse::<Ipv6Addr>().unwrap().octets().to_vec();
                v.extend_from_slice(&pl.to_be_bytes());
                v.extend_from_slice(&vl.to_be_bytes());
                put(&mut ia, opt::IAADDR, &v);
            }
            if let Some(s) = ia_status {
                put(&mut ia, opt::STATUS_CODE, &s.to_be_bytes());
            }
            self.opt(opt::IA_NA, &ia)
        }
        pub fn dns(self, servers: &[&str]) -> Srv {
            let v: Vec<u8> = servers.iter().flat_map(|s| s.parse::<Ipv6Addr>().unwrap().octets()).collect();
            self.opt(opt::DNS_SERVERS, &v)
        }
        pub fn status(self, code: u16, text: &str) -> Srv {
            let mut v = code.to_be_bytes().to_vec();
            v.extend_from_slice(text.as_bytes());
            self.opt(opt::STATUS_CODE, &v)
        }
        pub fn msg(&self) -> ServerMsg {
            parse(&self.b).unwrap()
        }
    }

    const DUID: [u8; 14] = [0, 1, 0, 1, 0x2a, 0xbc, 0xde, 0xf0, 2, 0x55, 0x4e, 0x4f, 0x51, 1];

    #[test]
    fn solicit_layout_byte_by_byte() {
        let m = ClientMsg {
            msg_type: msg::SOLICIT,
            xid: [0x12, 0x34, 0x56],
            duid: DUID.to_vec(),
            server_id: None,
            elapsed_cs: 0,
            ia_na: None,
            ia_pd: Some((0x0102_0304, vec![], 60)),
            rapid_commit: true,
        };
        let b = encode(&m);
        let mut want = vec![1, 0x12, 0x34, 0x56];
        want.extend_from_slice(&[0, 1, 0, 14]);
        want.extend_from_slice(&DUID);
        want.extend_from_slice(&[0, 8, 0, 2, 0, 0]); // elapsed time 0
        want.extend_from_slice(&[0, 6, 0, 6, 0, 23, 0, 24, 0, 82]); // ORO
        want.extend_from_slice(&[0, 14, 0, 0]); // rapid commit
        want.extend_from_slice(&[0, 25, 0, 41, 1, 2, 3, 4, 0, 0, 0, 0, 0, 0, 0, 0]); // IA_PD, T1=T2=0
        want.extend_from_slice(&[0, 26, 0, 25, 0, 0, 0, 0, 0, 0, 0, 0, 60]); // IAPREFIX hint /60
        want.extend_from_slice(&[0u8; 16]);
        assert_eq!(b, want);
    }

    #[test]
    fn renew_carries_held_leases_and_server() {
        let m = ClientMsg {
            msg_type: msg::RENEW,
            xid: [1, 2, 3],
            duid: DUID.to_vec(),
            server_id: Some(vec![0, 3, 0, 1, 1, 2, 3, 4, 5, 6]),
            elapsed_cs: 250,
            ia_na: Some((7, vec!["2001:db8::5".parse().unwrap()])),
            ia_pd: Some((7, vec![("2001:db8:100::".parse().unwrap(), 56)], 60)),
            rapid_commit: false,
        };
        let b = encode(&m);
        let o = options(&b[4..]).unwrap();
        let codes: Vec<u16> = o.iter().map(|(c, _)| *c).collect();
        assert_eq!(codes, [opt::CLIENTID, opt::SERVERID, opt::ELAPSED_TIME, opt::ORO, opt::IA_NA, opt::IA_PD]);
        assert_eq!(o[2].1, &[0, 250]);
        let pd = parse_ia(opt::IA_PD, o[5].1).unwrap();
        assert_eq!((pd.iaid, pd.leases[0].len, pd.leases[0].addr), (7, 56, "2001:db8:100::".parse().unwrap()));
        assert_eq!((pd.leases[0].preferred, pd.leases[0].valid), (0, 0), "client lifetimes are 0");
        let na = parse_ia(opt::IA_NA, o[4].1).unwrap();
        assert_eq!(na.leases[0].addr, "2001:db8::5".parse::<Ipv6Addr>().unwrap());
        // Release carries no ORO
        let r = encode(&ClientMsg { msg_type: msg::RELEASE, ..m });
        assert!(options(&r[4..]).unwrap().iter().all(|(c, _)| *c != opt::ORO));
    }

    /// A Reply laid out the way common servers send it: server id first, then IA_PD with the
    /// prefix and a nested success status, then DNS, domain list, an unknown option and
    /// SOL_MAX_RT. Bytes written out from RFC 8415 sections 21.2-21.22, not a capture.
    #[test]
    fn reply_with_nested_options_byte_by_byte() {
        let mut b = vec![7, 0xaa, 0xbb, 0xcc];
        b.extend_from_slice(&[0, 2, 0, 10, 0, 3, 0, 1, 0x02, 0x11, 0x22, 0x33, 0x44, 0x55]); // SERVERID DUID-LL
        b.extend_from_slice(&[0, 1, 0, 14]);
        b.extend_from_slice(&DUID);
        // IA_PD len = 12 + IAPREFIX(4+25+status(4+2)) = 12 + 35 = 47
        b.extend_from_slice(&[0, 25, 0, 47, 0, 0, 0, 9, 0, 0, 0x07, 0x08, 0, 0, 0x0b, 0x40]); // iaid 9, T1 1800, T2 2880
        b.extend_from_slice(&[0, 26, 0, 31, 0, 0, 0x0e, 0x10, 0, 0, 0x1c, 0x20, 60]); // pref 3600, valid 7200, /60
        b.extend_from_slice(&[0x20, 0x01, 0x0d, 0xb8, 0, 1, 0, 0x10, 0, 0, 0, 0, 0, 0, 0, 0]);
        b.extend_from_slice(&[0, 13, 0, 2, 0, 0]); // nested status: success
        b.extend_from_slice(&[0, 23, 0, 16, 0x20, 0x01, 0x0d, 0xb8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0x53]);
        b.extend_from_slice(&[0, 24, 0, 13, 3, b'l', b'a', b'b', 7, b'e', b'x', b'a', b'm', b'p', b'l', b'e', 0]);
        b.extend_from_slice(&[0x01, 0x2c, 0, 3, 1, 2, 3]); // unknown option 300
        b.extend_from_slice(&[0, 82, 0, 4, 0, 0, 0x0e, 0x10]);
        let m = parse(&b).unwrap();
        assert_eq!((m.msg_type, m.xid), (msg::REPLY, [0xaa, 0xbb, 0xcc]));
        assert_eq!(m.client_id.as_deref(), Some(&DUID[..]));
        assert_eq!(m.server_id.as_deref(), Some(&[0, 3, 0, 1, 0x02, 0x11, 0x22, 0x33, 0x44, 0x55][..]));
        assert_eq!(m.ia_pd.len(), 1);
        let ia = &m.ia_pd[0];
        assert_eq!((ia.iaid, ia.t1, ia.t2, ia.status), (9, 1800, 2880, 0));
        assert_eq!(ia.leases, vec![IaLease { addr: "2001:db8:1:10::".parse().unwrap(), len: 60, preferred: 3600, valid: 7200, status: 0 }]);
        assert_eq!(m.dns, vec!["2001:db8::53".parse::<Ipv6Addr>().unwrap()]);
        assert_eq!(m.domains, vec!["lab.example".to_string()]);
        assert_eq!(m.sol_max_rt, Some(3600));
        assert!(m.status.is_none() && !m.rapid_commit);
    }

    #[test]
    fn advertise_no_prefix_avail_and_top_status() {
        let m = Srv::new(msg::ADVERTISE, [1, 2, 3])
            .ids(&DUID, &[0, 3, 0, 1, 1, 1, 1, 1, 1, 1])
            .opt(opt::PREFERENCE, &[255])
            .pd(1, 0, 0, &[], Some(status::NO_PREFIX_AVAIL))
            .status(status::NO_ADDRS_AVAIL, "no addresses\nfor you")
            .msg();
        assert_eq!(m.preference, 255);
        assert_eq!(m.ia_pd[0].status, status::NO_PREFIX_AVAIL);
        assert_eq!(m.status, Some((status::NO_ADDRS_AVAIL, "no addressesfor you".into())), "control characters dropped");
    }

    #[test]
    fn malformed_messages_are_rejected() {
        let good = Srv::new(msg::REPLY, [1, 2, 3]).ids(&DUID, &[1]).pd(1, 10, 20, &[("2001:db8::", 56, 10, 20)], None).b;
        assert!(parse(&good).is_ok());
        for cut in 1..good.len() {
            // every truncation either fails cleanly or parses a shorter message; never panics
            let _ = parse(&good[..cut]);
        }
        assert_eq!(parse(&good[..good.len() - 1]).unwrap_err(), WireError::BadOption(opt::IA_PD));
        // an IAPREFIX too short for its fixed fields
        let mut bad = Srv::new(msg::REPLY, [1, 2, 3]).b;
        put(&mut bad, opt::IA_PD, &[0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 26, 0, 3, 1, 2, 3]);
        assert_eq!(parse(&bad).unwrap_err(), WireError::BadOption(opt::IAPREFIX));
        // DNS option of the wrong size is ignored, not fatal
        let m = Srv::new(msg::REPLY, [1, 2, 3]).opt(opt::DNS_SERVERS, &[1, 2, 3]).msg();
        assert!(m.dns.is_empty());
        // domain list with a bad label: the bad name is dropped
        let m = Srv::new(msg::REPLY, [0; 3]).opt(opt::DOMAIN_LIST, &[3, b'a', b' ', b'b', 0, 2, b'o', b'k', 0]).msg();
        assert_eq!(m.domains, vec!["ok".to_string()]);
        let mut s = 99u32;
        for n in 0..500 {
            let b: Vec<u8> = (0..n % 90)
                .map(|_| {
                    s ^= s << 13;
                    s ^= s >> 17;
                    s ^= s << 5;
                    s as u8
                })
                .collect();
            let _ = parse(&b);
        }
    }
}
