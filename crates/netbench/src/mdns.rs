//! mDNS test tools (std only, like the rest of netbench): a one-shot query and a passive listener.
//!
//!   netbench mdns-query NAME [TYPE] [--src ADDR] [--qu | --qm] [--timeout MS]
//!   netbench mdns-listen NAME [--src ADDR] [--goodbye] [--timeout MS]
//!
//! mdns-query, default mode: a legacy unicast query (RFC 6762 §6.7) from an ephemeral port to
//! 224.0.0.251:5353; the responder answers by unicast, echoing the ID and question, TTLs <= 10 s.
//! --qm / --qu: a real mDNS query from port 5353 (QU asks for a unicast reply); the first response
//! that answers the question is printed. Those two need port 5353 free in this network namespace.
//! mdns-listen: joins the group on port 5353 and prints records for NAME from responses; exits 0
//! at the first one, or with --goodbye at the first TTL-0 (goodbye) record.
//!
//! --src ADDR binds the socket to that local address. Linux then sends the multicast query out
//! of the interface that owns ADDR (no IP_MULTICAST_IF needed), and mdns-listen joins the group
//! there. Without --src the route to 224.0.0.0/4 (or the default route) picks the interface.
//! Output: one line per record, "SECTION NAME TYPE DATA ttl=N [flush]", then a summary line.
//! Exit status: 0 answered, 1 timeout, 2 usage or socket error, 3 a reply with no answers.

use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::{Duration, Instant};

const GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const PORT: u16 = 5353;
const MAX_NAME: usize = 255;
const MAX_JUMPS: usize = 32;

pub fn rtype_from(s: &str) -> Option<u16> {
    Some(match s.to_ascii_uppercase().as_str() {
        "A" => 1,
        "PTR" => 12,
        "HINFO" => 13,
        "TXT" => 16,
        "AAAA" => 28,
        "SRV" => 33,
        "NSEC" => 47,
        "ANY" => 255,
        n => n.strip_prefix("TYPE").unwrap_or(n).parse().ok()?,
    })
}

pub fn type_name(t: u16) -> String {
    match t {
        1 => "A".into(),
        12 => "PTR".into(),
        13 => "HINFO".into(),
        16 => "TXT".into(),
        28 => "AAAA".into(),
        33 => "SRV".into(),
        41 => "OPT".into(),
        47 => "NSEC".into(),
        255 => "ANY".into(),
        _ => format!("TYPE{t}"),
    }
}

/// A query for `name` (labels split at dots; spaces are fine: "OSSC SSH._ssh._tcp.local").
pub fn query(id: u16, name: &str, qtype: u16, qu: bool) -> Option<Vec<u8>> {
    let mut q = Vec::with_capacity(32 + name.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0, 0, 0]); // flags 0 (no RD), QDCOUNT 1
    let mut total = 1;
    for label in name.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        total += label.len() + 1;
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    if total > MAX_NAME {
        return None;
    }
    q.push(0);
    q.extend_from_slice(&qtype.to_be_bytes());
    q.extend_from_slice(&(if qu { 0x8001u16 } else { 1 }).to_be_bytes());
    Some(q)
}

fn u16_at(m: &[u8], at: usize) -> Option<u16> {
    m.get(at..at + 2).map(|b| u16::from_be_bytes([b[0], b[1]]))
}

/// A possibly compressed name: (dotted text, offset after it). Pointers must go strictly
/// backwards, so no input can loop; length and jumps are capped.
fn read_name(m: &[u8], pos: usize) -> Option<(String, usize)> {
    let (mut p, mut seg, mut end, mut total, mut jumps) = (pos, pos, None, 1usize, 0);
    let mut labels: Vec<String> = Vec::new();
    loop {
        let len = *m.get(p)? as usize;
        match len & 0xC0 {
            0 if len == 0 => {
                let s = if labels.is_empty() { ".".to_string() } else { labels.join(".") };
                return Some((s, end.unwrap_or(p + 1)));
            }
            0 => {
                total += len + 1;
                if total > MAX_NAME {
                    return None;
                }
                let l = m.get(p + 1..p + 1 + len)?;
                labels.push(String::from_utf8_lossy(l).replace('.', "\\."));
                p += 1 + len;
            }
            0xC0 => {
                let target = ((len & 0x3F) << 8) | *m.get(p + 1)? as usize;
                jumps += 1;
                if target >= seg || jumps > MAX_JUMPS {
                    return None;
                }
                end.get_or_insert(p + 2);
                p = target;
                seg = target;
            }
            _ => return None,
        }
    }
}

fn rdata(m: &[u8], rtype: u16, start: usize, len: usize) -> Option<String> {
    let raw = m.get(start..start + len)?;
    Some(match (rtype, len) {
        (1, 4) => Ipv4Addr::new(raw[0], raw[1], raw[2], raw[3]).to_string(),
        (28, 16) => std::net::Ipv6Addr::from(<[u8; 16]>::try_from(raw).ok()?).to_string(),
        (12, _) => read_name(m, start)?.0,
        (33, 7..) => {
            let (target, _) = read_name(m, start + 6)?;
            format!("{} {} {} {target}", u16_at(m, start)?, u16_at(m, start + 2)?, u16_at(m, start + 4)?)
        }
        (16, _) => {
            let mut parts = Vec::new();
            let mut i = 0;
            while i < raw.len() {
                let l = raw[i] as usize;
                parts.push(format!("{:?}", String::from_utf8_lossy(raw.get(i + 1..i + 1 + l)?)));
                i += 1 + l;
            }
            parts.join(" ")
        }
        (47, _) => {
            let (next, after) = read_name(m, start)?;
            let mut types = Vec::new();
            let mut i = after;
            while i + 2 <= start + len {
                let (window, bl) = (u16::from(m[i]), m[i + 1] as usize);
                let bits = m.get(i + 2..(i + 2 + bl).min(start + len))?;
                for (byte, &b) in bits.iter().enumerate() {
                    for bit in 0..8 {
                        if b & (0x80 >> bit) != 0 {
                            types.push(type_name((window << 8) | (byte * 8 + bit) as u16));
                        }
                    }
                }
                i += 2 + bl;
            }
            format!("{next} {}", types.join(" "))
        }
        _ => format!("({len} bytes)"),
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct Rr {
    pub section: &'static str,
    pub name: String,
    pub rtype: u16,
    pub flush: bool,
    pub ttl: u32,
    pub data: String,
}

impl std::fmt::Display for Rr {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "{} {} {} {} ttl={}{}", self.section, self.name, type_name(self.rtype), self.data, self.ttl, if self.flush { " flush" } else { "" })
    }
}

#[derive(Debug)]
pub struct Reply {
    pub id: u16,
    pub flags: u16,
    /// (name, type, class)
    pub questions: Vec<(String, u16, u16)>,
    pub records: Vec<Rr>,
}

impl Reply {
    pub fn is_response(&self) -> bool {
        self.flags & 0x8000 != 0
    }
    pub fn answers(&self) -> impl Iterator<Item = &Rr> {
        self.records.iter().filter(|r| r.section == "an")
    }
}

/// Any DNS message; None if malformed (bounds-checked throughout).
pub fn parse(m: &[u8]) -> Option<Reply> {
    let id = u16_at(m, 0)?;
    let flags = u16_at(m, 2)?;
    let counts = [u16_at(m, 4)?, u16_at(m, 6)?, u16_at(m, 8)?, u16_at(m, 10)?];
    if counts.iter().map(|&c| usize::from(c)).sum::<usize>() > 512 {
        return None;
    }
    let mut p = 12;
    let mut questions = Vec::new();
    for _ in 0..counts[0] {
        let (name, next) = read_name(m, p)?;
        questions.push((name, u16_at(m, next)?, u16_at(m, next + 2)?));
        p = next + 4;
    }
    let mut records = Vec::new();
    for (section, count) in [("an", counts[1]), ("ns", counts[2]), ("ar", counts[3])] {
        for _ in 0..count {
            let (name, next) = read_name(m, p)?;
            let rtype = u16_at(m, next)?;
            let class = u16_at(m, next + 2)?;
            let ttl = (u32::from(u16_at(m, next + 4)?) << 16) | u32::from(u16_at(m, next + 6)?);
            let len = usize::from(u16_at(m, next + 8)?);
            let data = rdata(m, rtype, next + 10, len)?;
            records.push(Rr { section, name, rtype, flush: rtype != 41 && class & 0x8000 != 0, ttl, data });
            p = next + 10 + len;
        }
    }
    Some(Reply { id, flags, questions, records })
}

fn same_name(a: &str, b: &str) -> bool {
    a.trim_end_matches('.').eq_ignore_ascii_case(b.trim_end_matches('.'))
}

struct Opts {
    name: String,
    qtype: u16,
    src: Option<Ipv4Addr>,
    mode: Mode,
    timeout: Duration,
    goodbye: bool,
}

#[derive(PartialEq, Clone, Copy)]
enum Mode {
    Legacy,
    Qm,
    Qu,
}

fn parse_opts(args: &[String], listen: bool) -> Option<Opts> {
    let mut o = Opts { name: String::new(), qtype: 1, src: None, mode: Mode::Legacy, timeout: Duration::from_millis(2000), goodbye: false };
    let mut positional = 0;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--src" => o.src = Some(it.next()?.parse().ok()?),
            "--timeout" => o.timeout = Duration::from_millis(it.next()?.parse().ok()?),
            "--qm" if !listen => o.mode = Mode::Qm,
            "--qu" if !listen => o.mode = Mode::Qu,
            "--goodbye" if listen => o.goodbye = true,
            s if s.starts_with("--") => return None,
            s if positional == 0 => {
                o.name = s.to_string();
                positional = 1;
            }
            s if positional == 1 && !listen => {
                o.qtype = rtype_from(s)?;
                positional = 2;
            }
            _ => return None,
        }
    }
    (positional > 0).then_some(o)
}

fn print_reply(r: &Reply) {
    for rr in &r.records {
        println!("{rr}");
    }
}

/// Socket on port 5353 joined to the group, for --qm/--qu and mdns-listen.
fn group_socket(src: Option<Ipv4Addr>) -> Result<UdpSocket, String> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT))
        .map_err(|e| format!("bind 0.0.0.0:5353: {e} (is an mDNS responder running in this network namespace?)"))?;
    s.join_multicast_v4(&GROUP, &src.unwrap_or(Ipv4Addr::UNSPECIFIED)).map_err(|e| format!("join 224.0.0.251: {e}"))?;
    let _ = s.set_multicast_ttl_v4(255);
    Ok(s)
}

/// Receive until `deadline`; `f` returns Some(exit code) to stop.
fn receive(s: &UdpSocket, deadline: Instant, mut f: impl FnMut(Reply, SocketAddr) -> Option<i32>) -> i32 {
    let mut buf = [0u8; 9000];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() || s.set_read_timeout(Some(left)).is_err() {
            return 1;
        }
        match s.recv_from(&mut buf) {
            Ok((n, from)) => {
                if let Some(r) = parse(&buf[..n]) {
                    if let Some(code) = f(r, from) {
                        return code;
                    }
                }
            }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return 1,
            Err(_) => continue,
        }
    }
}

pub fn run_query(args: &[String], id: u16) -> i32 {
    let Some(o) = parse_opts(args, false) else { return usage() };
    let id = if o.mode == Mode::Legacy { id | 1 } else { 0 };
    let Some(q) = query(id, &o.name, o.qtype, o.mode == Mode::Qu) else {
        eprintln!("mdns-query: bad name {:?}", o.name);
        return 2;
    };
    let sock = match o.mode {
        Mode::Legacy => match UdpSocket::bind((o.src.unwrap_or(Ipv4Addr::UNSPECIFIED), 0)) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("mdns-query: bind: {e}");
                return 2;
            }
        },
        _ => match group_socket(o.src) {
            Ok(s) => s,
            Err(e) => {
                eprintln!("mdns-query: {e}");
                return 2;
            }
        },
    };
    let _ = sock.set_multicast_ttl_v4(255);
    let t0 = Instant::now();
    if let Err(e) = sock.send_to(&q, (GROUP, PORT)) {
        eprintln!("mdns-query: send to 224.0.0.251:5353: {e} (no route? use --src or add a route for 224.0.0.0/4)");
        return 2;
    }
    let what = format!("mdns-query {} {}", o.name, type_name(o.qtype));
    let code = receive(&sock, t0 + o.timeout, |r, from| {
        if !r.is_response() {
            return None; // our own query looped back, or someone else's
        }
        if o.mode == Mode::Legacy {
            // a legacy reply echoes our ID and question
            let echoed = r.questions.first().is_some_and(|(n, t, _)| same_name(n, &o.name) && *t == o.qtype);
            if r.id != id || !echoed {
                return None;
            }
        } else if !r.answers().any(|a| same_name(&a.name, &o.name) && (o.qtype == 255 || a.rtype == o.qtype || a.rtype == 47)) {
            return None; // a response, but not to our question
        }
        print_reply(&r);
        let an = r.answers().count();
        let ar = r.records.len() - an;
        println!("{what}: {an} answer(s), {ar} other from {from} in {:.1} ms", t0.elapsed().as_secs_f64() * 1000.0);
        Some(if an > 0 { 0 } else { 3 })
    });
    if code == 1 {
        println!("{what}: timeout after {} ms", o.timeout.as_millis());
    }
    code
}

pub fn run_listen(args: &[String]) -> i32 {
    let Some(o) = parse_opts(args, true) else { return usage() };
    let sock = match group_socket(o.src) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("mdns-listen: {e}");
            return 2;
        }
    };
    let t0 = Instant::now();
    let code = receive(&sock, t0 + o.timeout, |r, from| {
        if !r.is_response() {
            return None;
        }
        let mut done = false;
        for rr in r.records.iter().filter(|rr| same_name(&rr.name, &o.name)) {
            println!("{rr} from={from} t={:.0}ms", t0.elapsed().as_secs_f64() * 1000.0);
            done |= !o.goodbye || rr.ttl == 0;
        }
        done.then_some(0)
    });
    if code == 1 {
        println!("mdns-listen {}: nothing{} within {} ms", o.name, if o.goodbye { " with TTL 0" } else { "" }, o.timeout.as_millis());
    }
    code
}

fn usage() -> i32 {
    eprintln!(
        "usage:\n  netbench mdns-query NAME [TYPE] [--src ADDR] [--qu | --qm] [--timeout MS]\n  \
         netbench mdns-listen NAME [--src ADDR] [--goodbye] [--timeout MS]"
    );
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_layout() {
        let q = query(0xBEEF, "OSSC SSH._ssh._tcp.local", 33, true).unwrap();
        assert_eq!(&q[..12], &[0xBE, 0xEF, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        assert_eq!(&q[12..], b"\x08OSSC SSH\x04_ssh\x04_tcp\x05local\x00\x00\x21\x80\x01");
        assert!(query(1, "a..b", 1, false).is_none());
        assert!(query(1, &"x".repeat(64), 1, false).is_none());
        assert_eq!(rtype_from("aaaa"), Some(28));
        assert_eq!(rtype_from("TYPE65"), Some(65));
        assert_eq!(rtype_from("bogus"), None);
    }

    #[test]
    fn parses_a_compressed_response() {
        let mut m = vec![0x12, 0x34, 0x84, 0x00, 0, 1, 0, 2, 0, 0, 0, 2];
        m.extend_from_slice(b"\x04_ssh\x04_tcp\x05local\x00\x00\x0c\x00\x01"); // question at 12
        // an: PTR -> "OSSC SSH" + pointer to 12
        m.extend_from_slice(&[0xC0, 12, 0, 12, 0, 1, 0, 0, 0, 10, 0, 11]);
        let inst = m.len(); // the instance name starts the rdata (offset 45)
        m.extend_from_slice(b"\x08OSSC SSH\xC0\x0c");
        // an: SRV for the instance -> "OSSC.local" (uncompressed)
        m.extend_from_slice(&[0xC0, inst as u8, 0, 33, 0x80, 1, 0, 0, 0, 10, 0, 18, 0, 0, 0, 0, 0, 22]);
        m.extend_from_slice(b"\x04OSSC\x05local\x00");
        // ar: TXT and NSEC
        m.extend_from_slice(&[0xC0, inst as u8, 0, 16, 0x80, 1, 0, 0, 0, 10, 0, 7, 6]);
        m.extend_from_slice(b"path=/");
        m.extend_from_slice(&[0xC0, inst as u8, 0, 47, 0x80, 1, 0, 0, 0, 10, 0, 9, 0xC0, inst as u8, 0, 5, 0, 0, 0x80, 0, 0x40]);
        let r = parse(&m).expect("parses");
        assert!(r.is_response());
        assert_eq!(r.questions, vec![("_ssh._tcp.local".to_string(), 12, 1)]);
        let lines: Vec<String> = r.records.iter().map(|x| x.to_string()).collect();
        assert_eq!(
            lines,
            vec![
                "an _ssh._tcp.local PTR OSSC SSH._ssh._tcp.local ttl=10",
                "an OSSC SSH._ssh._tcp.local SRV 0 0 22 OSSC.local ttl=10 flush",
                "ar OSSC SSH._ssh._tcp.local TXT \"path=/\" ttl=10 flush",
                "ar OSSC SSH._ssh._tcp.local NSEC OSSC SSH._ssh._tcp.local TXT SRV ttl=10 flush",
            ]
        );
    }

    #[test]
    fn rejects_loops_and_garbage() {
        let mut m = vec![0, 0, 0x84, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        m.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1]);
        assert!(parse(&m).is_none(), "pointer to itself");
        let mut x = 0x2545_F491u32;
        for len in 0..3000 {
            let b: Vec<u8> = (0..len % 300)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    x as u8
                })
                .collect();
            let _ = parse(&b);
        }
    }

    #[test]
    fn options() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let o = parse_opts(&s(&["OSSC.local", "aaaa", "--src", "10.42.0.105", "--qu", "--timeout", "500"]), false).unwrap();
        assert_eq!((o.name.as_str(), o.qtype, o.src, o.timeout), ("OSSC.local", 28, Some(Ipv4Addr::new(10, 42, 0, 105)), Duration::from_millis(500)));
        assert!(o.mode == Mode::Qu);
        assert!(parse_opts(&s(&["x", "A", "B"]), false).is_none());
        assert!(parse_opts(&s(&["x", "--goodbye"]), false).is_none());
        assert!(parse_opts(&s(&["x", "--goodbye"]), true).unwrap().goodbye);
        assert!(parse_opts(&s(&[]), true).is_none());
    }
}
