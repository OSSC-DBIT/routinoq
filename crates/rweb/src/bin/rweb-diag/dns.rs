//! A small DNS client for the lookup: A and AAAA (PTR for an address) over UDP to the router's
//! own DNS (routerd, what the LAN sees, blocking included) and to the uplink's first nameserver
//! from /etc/resolv.conf, so the page can tell "blocked here" from "broken upstream".

use crate::Opts;
use crate::diag::{Family, Req};
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::path::Path;
use std::time::{Duration, Instant};

pub const A: u16 = 1;
pub const CNAME: u16 = 5;
pub const PTR: u16 = 12;
pub const AAAA: u16 = 28;

fn type_name(t: u16) -> String {
    match t {
        A => "A".into(),
        AAAA => "AAAA".into(),
        CNAME => "CNAME".into(),
        PTR => "PTR".into(),
        t => format!("type {t}"),
    }
}

/// A query (recursion desired) for `name` (validated by diag::host, or a PTR name).
pub fn query_msg(id: u16, name: &str, qtype: u16) -> Vec<u8> {
    let mut m = Vec::with_capacity(32 + name.len());
    m.extend_from_slice(&id.to_be_bytes());
    m.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
    for l in name.trim_end_matches('.').split('.').filter(|l| !l.is_empty()) {
        m.push(l.len().min(63) as u8);
        m.extend_from_slice(&l.as_bytes()[..l.len().min(63)]);
    }
    m.push(0);
    m.extend_from_slice(&qtype.to_be_bytes());
    m.extend_from_slice(&1u16.to_be_bytes());
    m
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub rtype: u16,
    pub ttl: u32,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Answer {
    pub rcode: u8,
    pub truncated: bool,
    pub records: Vec<Record>,
}

impl Answer {
    /// The answers of one type, as text.
    pub fn data(&self, t: u16) -> Vec<String> {
        self.records.iter().filter(|r| r.rtype == t).map(|r| r.data.clone()).collect()
    }
}

/// A name at `pos` (labels and compression pointers, at most 32 jumps); (name, position after it).
fn read_name(m: &[u8], mut pos: usize) -> Result<(String, usize), String> {
    let mut labels: Vec<String> = Vec::new();
    let mut end = None;
    for _ in 0..64 {
        let len = *m.get(pos).ok_or("short name")? as usize;
        if len == 0 {
            return Ok((labels.join("."), end.unwrap_or(pos + 1)));
        }
        if len & 0xc0 == 0xc0 {
            let p = ((len & 0x3f) << 8) | *m.get(pos + 1).ok_or("short pointer")? as usize;
            end.get_or_insert(pos + 2);
            pos = p;
            continue;
        }
        let l = m.get(pos + 1..pos + 1 + len).ok_or("short label")?;
        labels.push(l.iter().map(|&b| if b.is_ascii_graphic() { b as char } else { '?' }).collect());
        pos += 1 + len;
    }
    Err("name too long or a pointer loop".into())
}

fn u16_at(m: &[u8], p: usize) -> Result<u16, String> {
    m.get(p..p + 2).map(|b| u16::from_be_bytes([b[0], b[1]])).ok_or_else(|| "short message".to_string())
}

pub fn parse_answer(m: &[u8], id: u16) -> Result<Answer, String> {
    if m.len() < 12 || u16_at(m, 0)? != id {
        return Err("not the answer to our query".into());
    }
    let flags = u16_at(m, 2)?;
    if flags & 0x8000 == 0 {
        return Err("not an answer".into());
    }
    let (qd, an) = (u16_at(m, 4)?, u16_at(m, 6)?);
    let mut pos = 12;
    for _ in 0..qd {
        pos = read_name(m, pos)?.1 + 4;
    }
    let mut a = Answer { rcode: (flags & 0x0f) as u8, truncated: flags & 0x0200 != 0, records: Vec::new() };
    for _ in 0..an.min(64) {
        let (_, p) = read_name(m, pos)?;
        let rtype = u16_at(m, p)?;
        let ttl = m.get(p + 4..p + 8).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok_or("short record")?;
        let len = u16_at(m, p + 8)? as usize;
        let rd = m.get(p + 10..p + 10 + len).ok_or("short record data")?;
        let data = match (rtype, len) {
            (A, 4) => Ipv4Addr::new(rd[0], rd[1], rd[2], rd[3]).to_string(),
            (AAAA, 16) => {
                let mut b = [0u8; 16];
                b.copy_from_slice(rd);
                Ipv6Addr::from(b).to_string()
            }
            (CNAME | PTR, _) => read_name(m, p + 10)?.0,
            _ => format!("({len} bytes)"),
        };
        a.records.push(Record { rtype, ttl, data });
        pos = p + 10 + len;
    }
    Ok(a)
}

fn random_id() -> u16 {
    let mut b = [0u8; 2];
    let _ = getrandom::fill(&mut b);
    u16::from_be_bytes(b)
}

/// One query over UDP (two tries within `timeout`): the answer and how long it took.
pub fn query(server: SocketAddr, name: &str, qtype: u16, timeout: Duration) -> Result<(Answer, Duration), String> {
    let bind: SocketAddr = if server.is_ipv4() { (Ipv4Addr::UNSPECIFIED, 0).into() } else { (Ipv6Addr::UNSPECIFIED, 0).into() };
    let sock = UdpSocket::bind(bind).map_err(|e| e.to_string())?;
    sock.connect(server).map_err(|e| format!("cannot reach {}: {e}", server.ip()))?;
    let id = random_id();
    let msg = query_msg(id, name, qtype);
    let t0 = Instant::now();
    let deadline = t0 + timeout;
    let mut buf = [0u8; 1500];
    for attempt in 0..2 {
        sock.send(&msg).map_err(|e| format!("cannot send to {}: {e}", server.ip()))?;
        let until = if attempt == 0 { (t0 + timeout / 2).min(deadline) } else { deadline };
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break;
            }
            let _ = sock.set_read_timeout(Some(left));
            match sock.recv(&mut buf) {
                Ok(n) => {
                    if let Ok(a) = parse_answer(&buf[..n], id) {
                        return Ok((a, t0.elapsed()));
                    }
                }
                Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => break,
                Err(e) => return Err(format!("{e}")),
            }
        }
    }
    Err(format!("no answer within {} s", timeout.as_secs()))
}

pub fn rcode_text(rcode: u8, empty: bool) -> String {
    match rcode {
        0 if empty => "no such record".into(),
        0 => "ok".into(),
        1 => "FORMERR".into(),
        2 => "SERVFAIL (the server could not resolve it)".into(),
        3 => "NXDOMAIN (no such name)".into(),
        5 => "REFUSED".into(),
        r => format!("rcode {r}"),
    }
}

/// The first usable nameserver in resolv.conf that is not the router's own DNS.
pub fn uplink_server(resolv: &Path, router: SocketAddr) -> Option<SocketAddr> {
    let t = std::fs::read_to_string(resolv).ok()?;
    t.lines()
        .filter_map(|l| l.trim().strip_prefix("nameserver"))
        .filter_map(|v| v.trim().parse::<IpAddr>().ok())
        .map(|ip| SocketAddr::new(ip, 53))
        .find(|s| s.ip() != router.ip() && !s.ip().is_loopback())
}

/// in-addr.arpa / ip6.arpa name of an address.
pub fn ptr_name(ip: IpAddr) -> String {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            format!("{}.{}.{}.{}.in-addr.arpa", o[3], o[2], o[1], o[0])
        }
        IpAddr::V6(a) => {
            // the 32 nibbles, least significant first
            let nibbles: Vec<String> = a.octets().iter().rev().flat_map(|b| [format!("{:x}", b & 0xf), format!("{:x}", b >> 4)]).collect();
            format!("{}.ip6.arpa", nibbles.join("."))
        }
    }
}

/// The DNS lookup: both servers, A and AAAA (or PTR for an address). Ok if one of them answered.
pub fn lookup<W: Write>(req: &Req, o: &Opts, out: &mut crate::Out<W>) -> Result<(), String> {
    let (name, types): (String, Vec<u16>) = match req.host.parse::<IpAddr>() {
        Ok(ip) => (ptr_name(ip), vec![PTR]),
        Err(_) => (
            req.host.clone(),
            match req.family {
                Family::V4 => vec![A],
                Family::V6 => vec![AAAA],
                Family::Auto => vec![A, AAAA],
            },
        ),
    };
    out.line(&format!("DNS lookup of {name}"));
    let mut answered = false;
    let servers = [("the router's DNS (routerd, what your devices use)", Some(o.dns)), ("the uplink's DNS (from /etc/resolv.conf)", uplink_server(&o.resolv, o.dns))];
    for (label, server) in servers {
        let Some(sv) = server else {
            out.line(&format!("{label}: no nameserver found"));
            continue;
        };
        out.line(&format!("{} {label}:", sv.ip()));
        for &t in &types {
            match query(sv, &name, t, Duration::from_secs(3)) {
                Ok((a, took)) => {
                    answered = true;
                    let mut any = false;
                    for r in a.records.iter() {
                        any |= r.rtype == t;
                        let blocked = (r.rtype == A && r.data == "0.0.0.0") || (r.rtype == AAAA && r.data == "::");
                        out.line(&format!("  {:<5} {}  ttl {}{}", type_name(r.rtype), r.data, r.ttl, if blocked { "  (blocked by DNS blocking)" } else { "" }));
                    }
                    if !any {
                        out.line(&format!("  {:<5} {}", type_name(t), rcode_text(a.rcode, true)));
                    }
                    out.line(&format!("        {} ms{}", took.as_millis(), if a.truncated { ", truncated" } else { "" }));
                }
                Err(e) => out.line(&format!("  {:<5} {e}", type_name(t))),
            }
        }
    }
    if answered { Ok(()) } else { Err("no DNS server answered".into()) }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::Out;

    /// The answer section for one A record (with the question echoed by the fake server).
    pub fn answer_a(_name: &str, ip: [u8; 4]) -> Vec<u8> {
        let mut r = vec![0xc0, 12, 0, 1, 0, 1, 0, 0, 1, 44, 0, 4];
        r.extend_from_slice(&ip);
        r
    }

    /// A UDP DNS server on 127.0.0.1 answering (name, type) with the given answer records,
    /// NXDOMAIN for anything else. Runs until the test process ends.
    pub fn fake_server(answers: Vec<(&'static str, u16, Vec<u8>)>) -> SocketAddr {
        let s = UdpSocket::bind("127.0.0.1:0").unwrap();
        let addr = s.local_addr().unwrap();
        std::thread::spawn(move || {
            let mut b = [0u8; 512];
            while let Ok((n, from)) = s.recv_from(&mut b) {
                let q = &b[..n];
                let (name, p) = read_name(q, 12).unwrap();
                let qtype = u16_at(q, p).unwrap();
                let hit = answers.iter().find(|(nm, t, _)| *nm == name && *t == qtype);
                let mut r = q[..p + 4].to_vec();
                r[2] = 0x81;
                r[3] = if hit.is_some() || name == "nodata.example" { 0x80 } else { 0x83 };
                if let Some((_, _, rec)) = hit {
                    r[7] = 1;
                    r.extend_from_slice(rec);
                }
                let _ = s.send_to(&r, from);
            }
        });
        addr
    }

    #[test]
    fn messages_build_and_parse() {
        let q = query_msg(0x1234, "example.com", AAAA);
        assert_eq!(&q[..12], &[0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&q[12..], b"\x07example\x03com\x00\x00\x1c\x00\x01");
        // an answer with a CNAME chain (compressed names) and an A record
        let mut m = q[..12].to_vec();
        m[2] = 0x81;
        m[3] = 0x80;
        m[7] = 2;
        m.extend_from_slice(&q[12..]);
        m.extend_from_slice(&[0xc0, 12, 0, 5, 0, 1, 0, 0, 0, 60, 0, 6, 3, b'w', b'w', b'w', 0xc0, 12]);
        m.extend_from_slice(&[0xc0, 29, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4, 93, 184, 215, 14]);
        let a = parse_answer(&m, 0x1234).unwrap();
        assert_eq!(a.records, vec![Record { rtype: CNAME, ttl: 60, data: "www.example.com".into() }, Record { rtype: A, ttl: 30, data: "93.184.215.14".into() }]);
        assert!(parse_answer(&m, 0x9999).is_err(), "another id");
        let mut loopy = m.clone();
        let n = loopy.len();
        loopy[n - 16] = 0xc0;
        loopy[n - 15] = (n - 16) as u8;
        assert!(parse_answer(&loopy, 0x1234).is_err(), "pointer loop");
        assert!(parse_answer(&m[..20], 0x1234).is_err());
        assert_eq!(ptr_name("192.0.2.7".parse().unwrap()), "7.2.0.192.in-addr.arpa");
        assert!(ptr_name("2001:db8::1".parse().unwrap()).starts_with("1.0.0.0.0.0.0.0") && ptr_name("2001:db8::1".parse().unwrap()).ends_with("8.b.d.0.1.0.0.2.ip6.arpa"));
    }

    #[test]
    fn lookup_against_a_local_server() {
        let srv = fake_server(vec![("example.com", A, answer_a("example.com", [93, 184, 215, 14])), ("ads.example.net", A, answer_a("ads.example.net", [0, 0, 0, 0]))]);
        let d = std::env::temp_dir().join(format!("rweb-diag-dns-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("resolv.conf"), "nameserver 127.0.0.1\n").unwrap();
        let o = Opts { dns: srv, resolv: d.join("resolv.conf"), ..Opts::default() };
        for (host, want) in [
            ("example.com", vec!["DNS lookup of example.com", "127.0.0.1 the router's DNS", "  A     93.184.215.14  ttl 300", "  AAAA  NXDOMAIN (no such name)", "the uplink's DNS (from /etc/resolv.conf): no nameserver found"]),
            ("ads.example.net", vec!["  A     0.0.0.0  ttl 300  (blocked by DNS blocking)"]),
            ("nodata.example", vec!["  A     no such record"]),
        ] {
            let mut out = Out::new(Vec::new());
            let r = lookup(&Req::new(crate::diag::Kind::Dns, Family::Auto, host).unwrap(), &o, &mut out);
            assert!(r.is_ok(), "{host}");
            let text = String::from_utf8(out.end(r)).unwrap();
            for w in want {
                assert!(text.contains(w), "{w:?} in:\n{text}");
            }
        }
        assert_eq!(uplink_server(&d.join("resolv.conf"), srv), None, "loopback and the router itself are skipped");
        std::fs::write(d.join("resolv.conf"), "nameserver 10.42.0.1\nnameserver 192.168.2.1\n").unwrap();
        assert_eq!(uplink_server(&d.join("resolv.conf"), "10.42.0.1:53".parse().unwrap()), Some("192.168.2.1:53".parse().unwrap()));
        // nobody answers: a failure after the timeout
        let dead = UdpSocket::bind("127.0.0.1:0").unwrap();
        let t0 = Instant::now();
        assert!(query(dead.local_addr().unwrap(), "example.com", A, Duration::from_millis(400)).is_err());
        assert!(t0.elapsed() < Duration::from_secs(2));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
