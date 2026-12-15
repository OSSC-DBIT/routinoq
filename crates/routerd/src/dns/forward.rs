//! Forwarding to upstream resolvers.
//!
//! Each upstream attempt uses a fresh UDP socket on an OS-chosen (randomized) ephemeral port,
//! connected to that upstream, and a fresh random query ID; a reply is accepted only if it comes
//! from that upstream (the connected socket filters by source), carries that ID and repeats the
//! question. Anything else is discarded and the wait continues until the timeout. A truncated
//! UDP reply is retried over TCP. SERVFAIL/REFUSED/timeouts fail over to the next upstream.

use super::wire::{self, Question, Scan, rcode};
use crate::config::{Upstreams, parse_resolv_conf};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};
use tokio::time::timeout;

/// The current upstream list; in resolv.conf mode it is re-read when the file changes.
pub struct UpstreamSet {
    source: Option<PathBuf>,
    own: Ipv4Addr,
    list: Vec<SocketAddr>,
    mtime: Option<SystemTime>,
    checked: Option<Instant>,
}

impl UpstreamSet {
    pub fn new(cfg: &Upstreams, own: Ipv4Addr) -> UpstreamSet {
        let mut s = match cfg {
            Upstreams::List(l) => UpstreamSet { source: None, own, list: l.clone(), mtime: None, checked: None },
            Upstreams::ResolvConf(p) => UpstreamSet { source: Some(p.clone()), own, list: vec![], mtime: None, checked: None },
        };
        s.refresh(Instant::now(), true);
        s
    }

    /// Re-reads resolv.conf if its mtime changed (checked at most every 2 s unless forced).
    pub fn refresh(&mut self, now: Instant, force: bool) -> bool {
        let Some(path) = &self.source else { return false };
        if !force && self.checked.is_some_and(|c| now.duration_since(c) < Duration::from_secs(2)) {
            return false;
        }
        self.checked = Some(now);
        let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        if !force && mtime == self.mtime {
            return false;
        }
        self.mtime = mtime;
        let new = std::fs::read_to_string(path).map(|t| parse_resolv_conf(&t, self.own)).unwrap_or_default();
        let changed = new != self.list;
        self.list = new;
        changed
    }

    pub fn list(&self) -> &[SocketAddr] {
        &self.list
    }
}

fn random_id() -> u16 {
    let mut b = [0u8; 2];
    // The OS CSPRNG; if it ever fails, the query fails (no predictable fallback IDs).
    getrandom::fill(&mut b).expect("OS random number generator failed");
    u16::from_ne_bytes(b)
}

#[derive(Debug, PartialEq)]
pub enum Attempt {
    Ok(Vec<u8>, Scan),
    /// SERVFAIL/REFUSED/NOTIMP: try the next upstream, but remember it
    Failed(Vec<u8>, Scan),
    Timeout,
    Error,
}

async fn udp_exchange(up: SocketAddr, pkt: &[u8], id: u16, q: &Question, wait: Duration) -> Result<Vec<u8>, ()> {
    let bind: SocketAddr = if up.is_ipv4() { "0.0.0.0:0".parse().unwrap() } else { "[::]:0".parse().unwrap() };
    let sock = UdpSocket::bind(bind).await.map_err(|_| ())?;
    sock.connect(up).await.map_err(|_| ())?;
    sock.send(pkt).await.map_err(|_| ())?;
    let deadline = tokio::time::Instant::now() + wait;
    let mut buf = vec![0u8; 4096];
    loop {
        let n = match tokio::time::timeout_at(deadline, sock.recv(&mut buf)).await {
            Ok(Ok(n)) => n,
            Ok(Err(_)) => return Err(()),
            Err(_) => return Err(()),
        };
        if wire::response_matches(&buf[..n], id, q) {
            buf.truncate(n);
            return Ok(buf);
        }
        // spoofed or stale: keep waiting
    }
}

async fn tcp_exchange(up: SocketAddr, pkt: &[u8], id: u16, q: &Question, wait: Duration) -> Result<Vec<u8>, ()> {
    let work = async {
        let mut s = TcpStream::connect(up).await.ok()?;
        let mut framed = Vec::with_capacity(pkt.len() + 2);
        framed.extend_from_slice(&(pkt.len() as u16).to_be_bytes());
        framed.extend_from_slice(pkt);
        s.write_all(&framed).await.ok()?;
        let mut len = [0u8; 2];
        s.read_exact(&mut len).await.ok()?;
        let mut buf = vec![0u8; usize::from(u16::from_be_bytes(len))];
        s.read_exact(&mut buf).await.ok()?;
        wire::response_matches(&buf, id, q).then_some(buf)
    };
    timeout(wait, work).await.ok().flatten().ok_or(())
}

/// One upstream: UDP, then TCP if the UDP answer was truncated.
pub async fn ask(up: SocketAddr, q: &Question, rd: bool, cd: bool, do_bit: bool, wait: Duration) -> Attempt {
    let id = random_id();
    let pkt = wire::build_upstream_query(id, q, rd, cd, do_bit);
    let mut resp = match udp_exchange(up, &pkt, id, q, wait).await {
        Ok(r) => r,
        Err(()) => return Attempt::Timeout,
    };
    if wire::Header::parse(&resp).is_ok_and(|h| h.tc()) {
        let id = random_id();
        let pkt = wire::build_upstream_query(id, q, rd, cd, do_bit);
        resp = match tcp_exchange(up, &pkt, id, q, wait).await {
            Ok(r) => r,
            Err(()) => return Attempt::Timeout,
        };
    }
    let Ok(scan) = wire::scan_response(&resp) else { return Attempt::Error };
    match scan.header.rcode() {
        rcode::SERVFAIL | rcode::REFUSED | rcode::NOTIMP => Attempt::Failed(resp, scan),
        _ => Attempt::Ok(resp, scan),
    }
}

/// Tries each upstream in order; returns the first good answer, else the last error answer.
pub async fn resolve(ups: &[SocketAddr], q: &Question, rd: bool, cd: bool, do_bit: bool, wait: Duration) -> Option<(Vec<u8>, Scan)> {
    let mut last = None;
    for &up in ups {
        match ask(up, q, rd, cd, do_bit, wait).await {
            Attempt::Ok(r, s) => return Some((r, s)),
            Attempt::Failed(r, s) => last = Some((r, s)),
            Attempt::Timeout | Attempt::Error => {}
        }
    }
    last
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::dns::wire::tests::response;
    use crate::dns::wire::{encode_name, parse_query};
    use tokio::net::TcpListener;

    fn question(name: &str) -> Question {
        Question { name: encode_name(name), qtype: 1, qclass: 1, end: 0 }
    }

    /// A fake upstream on 127.0.0.1: for each query it first sends a reply with the wrong ID
    /// (a spoof attempt), then `mode`'s reply.
    pub(crate) async fn fake_upstream(mode: &'static str) -> SocketAddr {
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = sock.local_addr().unwrap();
        let tcp = TcpListener::bind(addr).await.unwrap();
        tokio::spawn(async move {
            let mut buf = vec![0u8; 2048];
            loop {
                let Ok((n, from)) = sock.recv_from(&mut buf).await else { return };
                let q = parse_query(&buf[..n]).unwrap();
                let name = wire::name_to_string(&q.q.name);
                let spoof = response(q.header.id.wrapping_add(1), &name, &[1], rcode::NOERROR, None);
                let _ = sock.send_to(&spoof, from).await;
                let mut r = match mode {
                    "servfail" => response(q.header.id, &name, &[], rcode::SERVFAIL, None),
                    _ => response(q.header.id, &name, &[300], rcode::NOERROR, None),
                };
                if mode == "truncate" {
                    r[2] |= 0x02;
                }
                let _ = sock.send_to(&r, from).await;
            }
        });
        tokio::spawn(async move {
            while let Ok((mut s, _)) = tcp.accept().await {
                let mut len = [0u8; 2];
                s.read_exact(&mut len).await.unwrap();
                let mut b = vec![0u8; usize::from(u16::from_be_bytes(len))];
                s.read_exact(&mut b).await.unwrap();
                let q = parse_query(&b).unwrap();
                let r = response(q.header.id, &wire::name_to_string(&q.q.name), &[300, 300], rcode::NOERROR, None);
                let mut out = (r.len() as u16).to_be_bytes().to_vec();
                out.extend_from_slice(&r);
                s.write_all(&out).await.unwrap();
            }
        });
        addr
    }

    async fn silent_upstream() -> SocketAddr {
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = sock.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 512];
            loop {
                if sock.recv_from(&mut buf).await.is_err() {
                    return;
                }
            }
        });
        addr
    }

    #[tokio::test(flavor = "current_thread")]
    async fn ignores_spoof_and_answers() {
        let up = fake_upstream("ok").await;
        let (r, s) = resolve(&[up], &question("example.com"), true, false, false, Duration::from_millis(500)).await.unwrap();
        assert_eq!(s.header.an, 1);
        assert_eq!(s.min_ttl, Some(300), "the wrong-ID reply (TTL 1) was ignored");
        assert!(wire::response_matches(&r, s.header.id, &question("example.com")));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn failover_on_timeout_and_servfail() {
        let dead = silent_upstream().await;
        let bad = fake_upstream("servfail").await;
        let good = fake_upstream("ok").await;
        let wait = Duration::from_millis(200);
        let (_, s) = resolve(&[dead, bad, good], &question("a.org"), true, false, false, wait).await.unwrap();
        assert_eq!(s.header.rcode(), rcode::NOERROR);
        let (_, s) = resolve(&[dead, bad], &question("a.org"), true, false, false, wait).await.unwrap();
        assert_eq!(s.header.rcode(), rcode::SERVFAIL, "last error answer is returned");
        assert!(resolve(&[dead], &question("a.org"), true, false, false, wait).await.is_none());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn truncated_udp_retries_over_tcp() {
        let up = fake_upstream("truncate").await;
        let (_, s) = resolve(&[up], &question("big.example"), true, false, false, Duration::from_millis(500)).await.unwrap();
        assert!(!s.header.tc());
        assert_eq!(s.header.an, 2, "the TCP answer was used");
    }

    #[test]
    fn resolv_conf_reload() {
        let dir = std::env::temp_dir().join(format!("routerd-resolv-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("resolv.conf");
        std::fs::write(&p, "nameserver 127.0.0.53\nnameserver 192.168.0.1\n").unwrap();
        let mut u = UpstreamSet::new(&Upstreams::ResolvConf(p.clone()), Ipv4Addr::new(10, 42, 0, 1));
        assert_eq!(u.list(), &["192.168.0.1:53".parse::<SocketAddr>().unwrap()]);
        std::fs::write(&p, "nameserver 1.1.1.1\n").unwrap();
        assert!(u.refresh(Instant::now(), true));
        assert_eq!(u.list(), &["1.1.1.1:53".parse::<SocketAddr>().unwrap()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
