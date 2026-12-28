//! DNS listeners on each LAN address, port 53 (UDP and TCP). Local names, blocked names and
//! cache hits are answered inline; anything else is forwarded in a task (bounded by a
//! semaphore). Each LAN sees only its own local names (the router and its own clients).

use super::cache::{Key, cache_ttl};
use super::local::{self, Local, Zone};
use super::profile::{Categories, Verdict, decide};
use super::wire::{self, LocalRr, Query, Question, rcode, rtype};
use super::forward;
use crate::config::BlockResponse;
use crate::log::RateLimit;
use crate::neigh::Who;
use crate::state::{Shared, unix_now};
use crate::{debug, limited};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};

static BAD_QUERY: RateLimit = RateLimit::new(10);
static BUSY: RateLimit = RateLimit::new(5);

/// Either an answer now, or a query that has to go upstream.
pub enum Step {
    Answer(Vec<u8>),
    Forward(Query),
    /// A SafeSearch name: answer with a CNAME to this host (wire form) and its addresses.
    SafeSearch(Query, &'static [u8]),
    Drop,
}

/// Answers from local data or the cache for the primary LAN, without awaiting anything.
#[cfg(test)]
pub fn answer_now(shared: &Shared, raw: &[u8]) -> Step {
    answer_now_on(shared, 0, raw)
}

/// As `answer_from` without a known client (no profile applies).
#[cfg(test)]
pub fn answer_now_on(shared: &Shared, idx: usize, raw: &[u8]) -> Step {
    answer_from(shared, idx, None, raw)
}

/// Answers a query that arrived on LAN `idx` from `client` with local data, the filters
/// (profiles, blocklist, SafeSearch) or the cache, without awaiting anything.
pub fn answer_from(shared: &Shared, idx: usize, client: Option<IpAddr>, raw: &[u8]) -> Step {
    let query = match wire::parse_query(raw) {
        Ok(q) => q,
        Err(e) => {
            limited!(BAD_QUERY, crate::log::DEBUG, "dns: dropped malformed query: {e:?}");
            return Step::Drop;
        }
    };
    if query.header.opcode() != 0 {
        return Step::Answer(wire::build_response(raw, &query, rcode::NOTIMP, false, &[], None));
    }
    let cfg = shared.config();
    let lan = &shared.lans[idx];
    let lan_ip6 = shared.router_ip6(idx);
    let zone = Zone {
        domain: &cfg.domain,
        router_name: &cfg.router_name,
        lan_ip: lan.lan.ip,
        lan_ip6: &lan_ip6,
        net: lan.lan.net(),
        ttl: cfg.dns.local_ttl,
        hosts: &cfg.dns.hosts,
    };
    let now = unix_now();
    let local = {
        let db = lan.leases();
        local::resolve(&zone, &query.q, |h| db.name_to_ip(h, now), |ip| db.ip_to_name(ip, now))
    };
    match local {
        Local::Answer(rrs) => return Step::Answer(wire::build_response(raw, &query, rcode::NOERROR, true, &rrs, None)),
        Local::NoData => return Step::Answer(wire::build_response(raw, &query, rcode::NOERROR, true, &[], Some(&zone.soa()))),
        Local::NxDomain => return Step::Answer(wire::build_response(raw, &query, rcode::NXDOMAIN, true, &[], Some(&zone.soa()))),
        Local::Forward => {}
    }
    let blocking = &cfg.dns.blocking;
    let global_applies = blocking.applies_to(&lan.lan.name);
    let profiles = shared.profiles();
    let profile = match client {
        Some(ip) if !profiles.is_empty() => match shared.client(idx, ip, now) {
            Who::Mac(m) => profiles.of(&m),
            // An IPv6 client the kernel has no neighbour entry for yet (a new privacy address):
            // refused once, so it cannot slip past its profile; answering it makes the kernel
            // resolve its MAC (neighbour discovery), and its retry is identified.
            Who::Unknown if crate::neigh::canonical(ip).is_ipv6() && shared.neigh_ok() => {
                debug!("dns: client {ip} not identified yet; SERVFAIL until the neighbour table has it");
                return Step::Answer(wire::build_response(raw, &query, rcode::SERVFAIL, false, &[], None));
            }
            Who::Unknown => None,
        },
        _ => None,
    };
    if let Some(p) = profile {
        p.queries.fetch_add(1, Ordering::Relaxed);
    }
    if profile.is_some() || global_applies {
        let global = global_applies.then(|| shared.blocklist());
        let cats = if profile.is_some() { shared.categories() } else { Arc::new(Categories::default()) };
        match decide(&query.q.name, profile, &cats, global.as_deref()) {
            Verdict::Pass => {}
            Verdict::Block => {
                shared.count_blocked();
                if let Some(p) = profile {
                    p.blocked.fetch_add(1, Ordering::Relaxed);
                }
                debug!("dns: blocked {}{}", wire::name_to_string(&query.q.name), profile.map(|p| format!(" (profile {})", p.cfg.name)).unwrap_or_default());
                return Step::Answer(blocked_answer(raw, &query, blocking.response, cfg.dns.local_ttl));
            }
            Verdict::SafeSearch(target) => {
                return match query.q.qtype {
                    rtype::A | rtype::AAAA => Step::SafeSearch(query, target),
                    // HTTPS/SVCB and the rest: no data, so clients ask for A/AAAA (whose answers
                    // point at the safe front end) instead of using hints for the normal one
                    _ => Step::Answer(wire::build_response(raw, &query, rcode::NOERROR, false, &[], None)),
                };
            }
        }
    }
    // Berserk mode: the strict lists on top, for every device (allowed names stay allowed)
    if blocking.strict_at(now) && shared.strict().is_some_and(|s| s.is_blocked(&query.q.name)) {
        shared.count_blocked();
        debug!("dns: blocked {} (Berserk mode)", wire::name_to_string(&query.q.name));
        return Step::Answer(blocked_answer(raw, &query, blocking.response, cfg.dns.local_ttl));
    }
    let key = cache_key(&query);
    let hit = shared.cache().get_with(&key, Instant::now(), |msg, scan, left| wire::for_client(msg, scan, raw, &query, Some(left)));
    if let Some(Some(out)) = hit {
        return Step::Answer(out);
    }
    Step::Forward(query)
}

/// The answer for a blocked name: NXDOMAIN, or 0.0.0.0 / :: (no data for other types).
fn blocked_answer(raw: &[u8], query: &Query, how: BlockResponse, ttl: u32) -> Vec<u8> {
    match how {
        BlockResponse::NxDomain => wire::build_response(raw, query, rcode::NXDOMAIN, false, &[], None),
        BlockResponse::Null => {
            let rr = match query.q.qtype {
                rtype::A => vec![LocalRr { rtype: rtype::A, ttl, rdata: vec![0; 4] }],
                rtype::AAAA => vec![LocalRr { rtype: rtype::AAAA, ttl, rdata: vec![0; 16] }],
                _ => vec![],
            };
            wire::build_response(raw, query, rcode::NOERROR, false, &rr, None)
        }
    }
}

fn cache_key(q: &Query) -> Key {
    Key::new(&q.q.name, q.q.qtype, q.q.qclass, q.edns.is_some_and(|e| e.do_bit), q.header.cd())
}

/// Resolves upstream, caches, and builds the client's answer (SERVFAIL if all upstreams fail).
pub async fn forward_and_answer(shared: &Shared, raw: &[u8], query: &Query) -> Vec<u8> {
    let cfg = shared.config();
    // resolv.conf is re-read by the background tick, not here.
    let ups = shared.upstreams().list().to_vec();
    let do_bit = query.edns.is_some_and(|e| e.do_bit);
    let res = forward::resolve(&ups, &query.q, query.header.rd(), query.header.cd(), do_bit, cfg.dns.timeout).await;
    let Some((resp, scan)) = res else {
        debug!("dns: no upstream answered {}", wire::name_to_string(&query.q.name));
        return wire::build_response(raw, query, rcode::SERVFAIL, false, &[], None);
    };
    if let Some(ttl) = cache_ttl(&scan, &cfg.dns) {
        shared.cache().insert(cache_key(query), &resp, scan.clone(), ttl, Instant::now());
    }
    wire::for_client(&resp, &scan, raw, query, None)
        .unwrap_or_else(|| wire::build_response(raw, query, rcode::SERVFAIL, false, &[], None))
}

/// A SafeSearch answer: the target's addresses (from the shared cache, else upstream, cached under
/// the target's own name, never the client's), behind a CNAME from the client's name.
pub async fn safesearch_answer(shared: &Shared, raw: &[u8], query: &Query, target: &'static [u8]) -> Vec<u8> {
    let cfg = shared.config();
    let do_bit = query.edns.is_some_and(|e| e.do_bit);
    let key = Key::new(target, query.q.qtype, query.q.qclass, do_bit, query.header.cd());
    let cached = shared.cache().get_with(&key, Instant::now(), |msg, _, left| wire::address_records(msg).ok().map(|(rc, r)| (rc, r, left)));
    let (rc, mut recs, cap) = match cached.flatten() {
        Some(x) => x,
        None => {
            let tq = Question { name: target.to_vec(), qtype: query.q.qtype, qclass: query.q.qclass, end: 0 };
            let ups = shared.upstreams().list().to_vec();
            let Some((resp, scan)) = forward::resolve(&ups, &tq, true, query.header.cd(), do_bit, cfg.dns.timeout).await else {
                return wire::build_response(raw, query, rcode::SERVFAIL, false, &[], None);
            };
            if let Some(ttl) = cache_ttl(&scan, &cfg.dns) {
                shared.cache().insert(key, &resp, scan, ttl, Instant::now());
            }
            match wire::address_records(&resp) {
                Ok((rc, r)) => (rc, r, u32::MAX),
                Err(_) => return wire::build_response(raw, query, rcode::SERVFAIL, false, &[], None),
            }
        }
    };
    if rc != rcode::NOERROR {
        return wire::build_response(raw, query, rcode::SERVFAIL, false, &[], None);
    }
    for r in &mut recs {
        r.1 = r.1.min(cap);
    }
    let ttl = recs.iter().map(|r| r.1).min().unwrap_or(cfg.dns.local_ttl);
    wire::build_cname_response(raw, query, target, ttl, &recs)
}

/// Fits a response into the client's UDP limit, or replaces it with a TC answer.
fn fit_udp(resp: Vec<u8>, raw: &[u8]) -> Vec<u8> {
    match wire::parse_query(raw) {
        Ok(q) if resp.len() > q.udp_limit() => wire::build_truncated(raw, &q),
        _ => resp,
    }
}

#[cfg(test)]
pub async fn run_udp(shared: Arc<Shared>, sock: Arc<UdpSocket>) -> std::io::Result<()> {
    run_udp_on(shared, 0, sock).await
}

pub async fn run_udp_on(shared: Arc<Shared>, idx: usize, sock: Arc<UdpSocket>) -> std::io::Result<()> {
    let mut buf = vec![0u8; 4096];
    loop {
        let (n, src) = sock.recv_from(&mut buf).await?;
        let raw = &buf[..n];
        match answer_from(&shared, idx, Some(src.ip()), raw) {
            Step::Drop => {}
            Step::Answer(resp) => {
                let _ = sock.send_to(&fit_udp(resp, raw), src).await;
            }
            Step::SafeSearch(query, target) => {
                let Ok(permit) = shared.dns_slots.clone().try_acquire_owned() else {
                    limited!(BUSY, crate::log::WARN, "dns: too many queries in flight, dropping");
                    continue;
                };
                let (shared, sock, raw) = (shared.clone(), sock.clone(), raw.to_vec());
                tokio::spawn(async move {
                    let resp = safesearch_answer(&shared, &raw, &query, target).await;
                    let _ = sock.send_to(&fit_udp(resp, &raw), src).await;
                    drop(permit);
                });
            }
            Step::Forward(query) => {
                let Ok(permit) = shared.dns_slots.clone().try_acquire_owned() else {
                    limited!(BUSY, crate::log::WARN, "dns: too many queries in flight, dropping");
                    continue;
                };
                let (shared, sock, raw) = (shared.clone(), sock.clone(), raw.to_vec());
                tokio::spawn(async move {
                    let resp = forward_and_answer(&shared, &raw, &query).await;
                    let _ = sock.send_to(&fit_udp(resp, &raw), src).await;
                    drop(permit);
                });
            }
        }
    }
}

const TCP_IDLE: Duration = Duration::from_secs(10);
const TCP_MAX_QUERIES: usize = 100;

async fn serve_tcp(shared: Arc<Shared>, idx: usize, mut s: TcpStream, peer: IpAddr) {
    for _ in 0..TCP_MAX_QUERIES {
        let mut len = [0u8; 2];
        if !matches!(tokio::time::timeout(TCP_IDLE, s.read_exact(&mut len)).await, Ok(Ok(_))) {
            return;
        }
        let n = usize::from(u16::from_be_bytes(len));
        if n < wire::HEADER {
            return;
        }
        let mut raw = vec![0u8; n];
        if !matches!(tokio::time::timeout(TCP_IDLE, s.read_exact(&mut raw)).await, Ok(Ok(_))) {
            return;
        }
        let resp = match answer_from(&shared, idx, Some(peer), &raw) {
            Step::Drop => return,
            Step::Answer(r) => r,
            Step::Forward(q) => forward_and_answer(&shared, &raw, &q).await,
            Step::SafeSearch(q, t) => safesearch_answer(&shared, &raw, &q, t).await,
        };
        let mut out = Vec::with_capacity(resp.len() + 2);
        out.extend_from_slice(&(resp.len() as u16).to_be_bytes());
        out.extend_from_slice(&resp);
        if s.write_all(&out).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
pub async fn run_tcp(shared: Arc<Shared>, listener: TcpListener) -> std::io::Result<()> {
    run_tcp_on(shared, 0, listener).await
}

pub async fn run_tcp_on(shared: Arc<Shared>, idx: usize, listener: TcpListener) -> std::io::Result<()> {
    loop {
        let (s, peer): (TcpStream, SocketAddr) = listener.accept().await?;
        let Ok(permit) = shared.tcp_slots.clone().try_acquire_owned() else {
            limited!(BUSY, crate::log::WARN, "dns: too many TCP connections, closing one");
            continue;
        };
        let shared = shared.clone();
        tokio::spawn(async move {
            serve_tcp(shared, idx, s, peer.ip()).await;
            drop(permit);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::dns::wire::tests::query;
    use crate::dns::wire::{Header, rtype, scan_response};

    fn shared() -> Arc<Shared> {
        let cfg = Config::parse(
            r#"
lan_interface = "wlan0"
lan_address = "10.42.0.1/24"
[dhcp]
pool_start = "10.42.0.100"
pool_end = "10.42.0.199"
[[dhcp.static]]
mac = "02:00:00:00:00:01"
ip = "10.42.0.10"
name = "nas"
[dns]
upstreams = ["127.0.0.1:9"]
timeout_ms = 100
"#,
        )
        .unwrap();
        Shared::new(cfg, "/nonexistent/leases".into())
    }

    fn answer(s: &Shared, raw: &[u8]) -> Vec<u8> {
        match answer_now(s, raw) {
            Step::Answer(r) => r,
            Step::Forward(_) => panic!("forwarded"),
            Step::SafeSearch(..) => panic!("safesearch"),
            Step::Drop => panic!("dropped"),
        }
    }

    #[test]
    fn local_answers_and_negatives() {
        let s = shared();
        let r = answer(&s, &query(1, "NAS.lan", rtype::A, None));
        let sc = scan_response(&r).unwrap();
        assert_eq!((sc.header.id, sc.header.an, sc.header.rcode()), (1, 1, rcode::NOERROR));
        assert_eq!(&r[r.len() - 4..], &[10, 42, 0, 10]);
        assert_eq!(&r[12..17], &query(1, "NAS.lan", rtype::A, None)[12..17], "client's letter case echoed");
        let nx = scan_response(&answer(&s, &query(2, "nope.lan", rtype::A, Some(1232)))).unwrap();
        assert_eq!(nx.header.rcode(), rcode::NXDOMAIN);
        assert_eq!(nx.soa_negative, Some(60));
        assert_eq!(nx.header.ar, 1, "EDNS echoed");
        let nodata = scan_response(&answer(&s, &query(3, "router.lan", rtype::AAAA, None))).unwrap();
        assert_eq!((nodata.header.rcode(), nodata.header.an), (rcode::NOERROR, 0));
    }

    fn two_lans(blocking: &str) -> Arc<Shared> {
        let cfg = Config::parse(&format!(
            "lan_interface = \"wlan0\"\nlan_address = \"10.42.0.1/24\"\n[dhcp]\npool_start = \"10.42.0.100\"\n\
             pool_end = \"10.42.0.199\"\n[[lan]]\nname = \"guest\"\n[dns]\nupstreams = [\"127.0.0.1:9\"]\n{blocking}"
        ))
        .unwrap();
        let s = Shared::new(cfg, "/nonexistent/leases".into());
        s.lans[0].leases().bind([2, 0, 0, 0, 0, 1], "10.42.0.100".parse().unwrap(), unix_now(), 3600, Some("laptop".into()));
        s.lans[1].leases().bind([2, 0, 0, 0, 0, 2], "10.43.0.100".parse().unwrap(), unix_now(), 3600, Some("phone".into()));
        s
    }

    fn answer_on(s: &Shared, idx: usize, raw: &[u8]) -> Vec<u8> {
        match answer_now_on(s, idx, raw) {
            Step::Answer(r) => r,
            Step::Forward(_) => panic!("forwarded"),
            Step::SafeSearch(..) => panic!("safesearch"),
            Step::Drop => panic!("dropped"),
        }
    }

    #[test]
    fn each_lan_sees_only_its_own_names() {
        let s = two_lans("");
        let rcode_of = |idx, name: &str| scan_response(&answer_on(&s, idx, &query(9, name, rtype::A, None))).unwrap().header.rcode();
        // guest: the router is the guest address; guest clients resolve, lan clients do not
        let r = answer_on(&s, 1, &query(1, "router.lan", rtype::A, None));
        assert_eq!(&r[r.len() - 4..], &[10, 43, 0, 1]);
        let r = answer_on(&s, 1, &query(2, "phone.lan", rtype::A, None));
        assert_eq!(&r[r.len() - 4..], &[10, 43, 0, 100]);
        assert_eq!(rcode_of(1, "laptop.lan"), rcode::NXDOMAIN);
        assert_eq!(rcode_of(1, "laptop"), rcode::NXDOMAIN, "single-label names follow the same view");
        // lan: the opposite
        let r = answer_on(&s, 0, &query(3, "router.lan", rtype::A, None));
        assert_eq!(&r[r.len() - 4..], &[10, 42, 0, 1]);
        assert_eq!(rcode_of(0, "laptop.lan"), rcode::NOERROR);
        assert_eq!(rcode_of(0, "phone.lan"), rcode::NXDOMAIN);
        // reverse lookups of the other LAN's clients do not leak names either
        let ptr = |idx, n: &str| scan_response(&answer_on(&s, idx, &query(4, n, rtype::PTR, None))).unwrap();
        assert_eq!(ptr(1, "100.0.43.10.in-addr.arpa").header.an, 1);
        assert_eq!(ptr(0, "100.0.43.10.in-addr.arpa").header.rcode(), rcode::NXDOMAIN, "private range stays local");
        assert_eq!(ptr(1, "100.0.42.10.in-addr.arpa").header.rcode(), rcode::NXDOMAIN);
    }

    #[test]
    fn blocking_per_lan_and_response_kinds() {
        let s = two_lans("[dns.blocking]\nenabled = true\nlans = [\"guest\"]\ndeny = [\"ads.example.com\", \"lan\"]\nallow = [\"ok.ads.example.com\"]\n");
        let b = s.config().dns.blocking.clone();
        s.set_blocklist(crate::dns::block::Blocklist::build(&[], &b.deny, &b.allow).0);
        let nx = scan_response(&answer_on(&s, 1, &query(1, "x.ADS.example.com", rtype::A, None))).unwrap();
        assert_eq!((nx.header.rcode(), nx.header.an), (rcode::NXDOMAIN, 0));
        assert!(matches!(answer_now_on(&s, 0, &query(2, "x.ads.example.com", rtype::A, None)), Step::Forward(_)), "lan not blocked");
        assert!(matches!(answer_now_on(&s, 1, &query(3, "ok.ads.example.com", rtype::A, None)), Step::Forward(_)), "allow wins");
        // local names are never blocked, even with "lan" on the deny list
        let r = answer_on(&s, 1, &query(4, "router.lan", rtype::A, None));
        assert_eq!(&r[r.len() - 4..], &[10, 43, 0, 1]);
        assert_eq!(s.blocked.load(std::sync::atomic::Ordering::Relaxed), 1);

        let s = two_lans("[dns.blocking]\nenabled = true\nresponse = \"null\"\ndeny = [\"ads.example.com\"]\n");
        let b = s.config().dns.blocking.clone();
        s.set_blocklist(crate::dns::block::Blocklist::build(&[], &b.deny, &b.allow).0);
        let a = answer_on(&s, 0, &query(5, "ads.example.com", rtype::A, Some(1232)));
        let sc = scan_response(&a).unwrap();
        assert_eq!((sc.header.rcode(), sc.header.an, sc.header.ar), (rcode::NOERROR, 1, 1));
        let aaaa = answer_on(&s, 1, &query(6, "ads.example.com", rtype::AAAA, None));
        assert_eq!(&aaaa[aaaa.len() - 16..], &[0u8; 16]);
        let mx = scan_response(&answer_on(&s, 0, &query(7, "ads.example.com", 15, None))).unwrap();
        assert_eq!((mx.header.rcode(), mx.header.an), (rcode::NOERROR, 0));
    }

    #[test]
    fn berserk_for_every_lan_until_its_end() {
        let lists = |s: &Shared| {
            let b = s.config().dns.blocking.clone();
            let mut deny = vec!["tracker.example".to_string()];
            deny.extend(crate::config::STRICT_NAMES.map(String::from));
            s.set_strict(Some(crate::dns::block::Blocklist::build(&[], &deny, &b.allow).0));
        };
        // the ordinary blocking is off here, and on the lan only: Berserk mode covers everybody
        let text = |until: u64| format!("[dns.blocking]\nlans = [\"lan\"]\nallow = [\"ok.tracker.example\"]\nstrict_until = {until}\n");
        let s = two_lans(&text(unix_now() + 3600));
        assert!(matches!(answer_now_on(&s, 0, &query(1, "tracker.example", rtype::A, None)), Step::Forward(_)), "lists not loaded yet");
        lists(&s);
        for idx in [0, 1] {
            for n in ["a.tracker.example", "use-application-dns.net", "mask.icloud.com", "_dns.resolver.arpa"] {
                let r = scan_response(&answer_on(&s, idx, &query(2, n, rtype::A, None))).unwrap();
                assert_eq!(r.header.rcode(), rcode::NXDOMAIN, "{n} on lan {idx}");
            }
            assert!(matches!(answer_now_on(&s, idx, &query(3, "ok.tracker.example", rtype::A, None)), Step::Forward(_)), "allow wins");
            assert!(matches!(answer_now_on(&s, idx, &query(4, "example.org", rtype::A, None)), Step::Forward(_)));
        }
        let r = answer_on(&s, 0, &query(5, "router.lan", rtype::A, None));
        assert_eq!(&r[r.len() - 4..], &[10, 42, 0, 1], "local names stay");
        // over: at once, with the lists still in memory
        let s = two_lans(&text(unix_now() - 1));
        lists(&s);
        assert!(matches!(answer_now_on(&s, 0, &query(6, "tracker.example", rtype::A, None)), Step::Forward(_)));
    }

    const A: &str = "10.42.0.100";
    const B: &str = "10.42.0.101";
    const MAC_A: [u8; 6] = [2, 0, 0, 0, 0, 0xa];
    const MAC_B: [u8; 6] = [2, 0, 0, 0, 0, 0xb];

    /// Two clients on the main LAN: A (in profile "kids") and B (no profile), global blocking on.
    fn profiled(upstream: &str) -> (Arc<Shared>, std::path::PathBuf) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("routerd-prof-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("adult.txt"), "0.0.0.0 adult.example\n||casino.example^\n").unwrap();
        let cfg = Config::parse(&format!(
            "lan_interface = \"wlan0\"\nlan_address = \"10.42.0.1/24\"\n[dhcp]\npool_start = \"10.42.0.100\"\npool_end = \"10.42.0.199\"\n\
             [dns]\nupstreams = [\"{upstream}\"]\ntimeout_ms = 300\ncategory_dir = \"{}\"\n\
             [dns.blocking]\nenabled = true\nlists = []\ndeny = [\"ads.example\", \"ok.example\"]\n\
             [[dns.profile]]\nname = \"kids\"\nmacs = [\"02:00:00:00:00:0a\"]\ncategories = [\"adult\"]\nblock = [\"tiktok.com\"]\nallow = [\"ok.example\"]\nsafesearch = true\n",
            dir.display()
        ))
        .unwrap();
        let s = Shared::new(cfg, "/nonexistent/leases".into());
        let b = s.config().dns.blocking.clone();
        s.set_blocklist(crate::dns::block::Blocklist::build(&[], &b.deny, &b.allow).0);
        s.set_categories(crate::dns::profile::Categories::load(&dir, &["adult".to_string()]));
        s.lans[0].leases().bind(MAC_A, A.parse().unwrap(), unix_now(), 3600, Some("kid".into()));
        s.lans[0].leases().bind(MAC_B, B.parse().unwrap(), unix_now(), 3600, Some("dad".into()));
        (s, dir)
    }

    fn from(s: &Shared, ip: &str, name: &str, qtype: u16) -> Step {
        answer_from(s, 0, Some(ip.parse().unwrap()), &query(7, name, qtype, None))
    }

    fn rcode_from(s: &Shared, ip: &str, name: &str) -> Option<u8> {
        match from(s, ip, name, rtype::A) {
            Step::Answer(r) => Some(scan_response(&r).unwrap().header.rcode()),
            _ => None,
        }
    }

    #[test]
    fn per_client_profiles_two_clients_one_lan() {
        let (s, dir) = profiled("127.0.0.1:9");
        // the profile's own block list and its category: blocked for A only
        for n in ["tiktok.com", "www.tiktok.com", "x.adult.example", "casino.example"] {
            assert_eq!(rcode_from(&s, A, n), Some(rcode::NXDOMAIN), "A {n}");
            assert!(matches!(from(&s, B, n, rtype::A), Step::Forward(_)), "B {n}");
        }
        // the global list blocks both; the profile's allow wins over it for A only
        assert_eq!(rcode_from(&s, A, "ads.example"), Some(rcode::NXDOMAIN));
        assert_eq!(rcode_from(&s, B, "ads.example"), Some(rcode::NXDOMAIN));
        assert!(matches!(from(&s, A, "ok.example", rtype::A), Step::Forward(_)), "allow wins for A");
        assert_eq!(rcode_from(&s, B, "ok.example"), Some(rcode::NXDOMAIN));
        // local names are answered first, never blocked
        assert!(matches!(from(&s, A, "router.lan", rtype::A), Step::Answer(_)));
        assert_eq!(rcode_from(&s, A, "router.lan"), Some(rcode::NOERROR));
        // SafeSearch for A only; HTTPS records of a SafeSearch name: no data
        assert!(matches!(from(&s, A, "www.google.com", rtype::A), Step::SafeSearch(_, t) if t == crate::dns::profile::GOOGLE_SAFE));
        assert!(matches!(from(&s, A, "www.youtube.com", rtype::AAAA), Step::SafeSearch(_, t) if t == crate::dns::profile::YOUTUBE_SAFE));
        assert!(matches!(from(&s, B, "www.google.com", rtype::A), Step::Forward(_)));
        let Step::Answer(r) = from(&s, A, "www.google.com", 65) else { panic!("HTTPS answered at once") };
        let sc = scan_response(&r).unwrap();
        assert_eq!((sc.header.rcode(), sc.header.an), (rcode::NOERROR, 0));
        // counters: A's queries and blocks
        let p = s.profiles();
        let k = &p.list[0];
        assert!(k.queries.load(Ordering::Relaxed) == 9 && k.blocked.load(Ordering::Relaxed) == 5, "local names are not counted: {} {}", k.queries.load(Ordering::Relaxed), k.blocked.load(Ordering::Relaxed));
        let doc = crate::status::render(&s, unix_now());
        assert!(doc.contains("\"profiles\":[{\"name\":\"kids\",\"macs\":[\"02:00:00:00:00:0a\"],\"categories\":[\"adult\"],\"safesearch\":true,\"block\":1,\"allow\":1,\"domains\":3,"), "{doc}");
        assert!(doc.contains("\"categories\":[{\"name\":\"adult\",\"domains\":2,\"loaded\":true,\"error\":null}]"), "{doc}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_shared_cache_never_crosses_profiles() {
        let (s, dir) = profiled("127.0.0.1:9");
        let now = Instant::now();
        for name in ["tiktok.com", "www.google.com"] {
            let raw = query(1, name, rtype::A, None);
            let q = wire::parse_query(&raw).unwrap();
            let up = crate::dns::wire::tests::response(9, name, &[300], rcode::NOERROR, None);
            s.cache().insert(cache_key(&q), &up, scan_response(&up).unwrap(), 300, now);
        }
        // B (no profile) gets the cached answers; A still gets its block and its SafeSearch rewrite
        assert!(matches!(from(&s, B, "tiktok.com", rtype::A), Step::Answer(r) if scan_response(&r).unwrap().header.an == 1));
        assert_eq!(rcode_from(&s, A, "tiktok.com"), Some(rcode::NXDOMAIN));
        assert!(matches!(from(&s, B, "www.google.com", rtype::A), Step::Answer(r) if scan_response(&r).unwrap().header.an == 1));
        assert!(matches!(from(&s, A, "www.google.com", rtype::A), Step::SafeSearch(..)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Without [[dns.profile]] (the deployed config) the query path is the one from before: an
    /// IPv6 client the neighbour table does not know is never refused, and only the global list
    /// blocks.
    #[test]
    fn without_profiles_nothing_changes_for_unknown_clients() {
        let s = two_lans("[dns.blocking]\nenabled = true\ndeny = [\"ads.example.com\"]\n");
        let b = s.config().dns.blocking.clone();
        s.set_blocklist(crate::dns::block::Blocklist::build(&[], &b.deny, &b.allow).0);
        s.neighbours.lock().unwrap().set(vec![("fe80::1".parse().unwrap(), [2, 0, 0, 0, 0, 1])], Instant::now());
        assert!(s.neigh_ok() && s.profiles().is_empty());
        for ip in ["fd12:3456:789a::77", "2001:db8::1", "10.42.0.250"] {
            let src: IpAddr = ip.parse().unwrap();
            assert!(matches!(answer_from(&s, 0, Some(src), &query(1, "example.org", rtype::A, None)), Step::Forward(_)), "{ip}: forwarded, not refused");
            match answer_from(&s, 0, Some(src), &query(2, "x.ads.example.com", rtype::A, None)) {
                Step::Answer(r) => assert_eq!(scan_response(&r).unwrap().header.rcode(), rcode::NXDOMAIN, "{ip}"),
                _ => panic!("{ip}: the global list still blocks"),
            }
            assert!(matches!(answer_from(&s, 0, Some(src), &query(3, "www.google.com", rtype::A, None)), Step::Forward(_)), "{ip}: no SafeSearch without a profile");
        }
    }

    #[test]
    fn ipv6_clients_through_the_neighbour_table() {
        let (s, dir) = profiled("127.0.0.1:9");
        let v6a = "fd12:3456:789a::a";
        // neighbour table never read (or unreadable): unknown IPv6 clients are not refused
        assert!(matches!(from(&s, "fd12:3456:789a::77", "tiktok.com", rtype::A), Step::Forward(_)));
        s.neighbours.lock().unwrap().set(vec![(v6a.parse().unwrap(), MAC_A), ("fe80::b".parse().unwrap(), MAC_B)], Instant::now());
        assert_eq!(rcode_from(&s, v6a, "tiktok.com"), Some(rcode::NXDOMAIN), "A over IPv6 is filtered too");
        assert!(matches!(from(&s, "fe80::b", "tiktok.com", rtype::A), Step::Forward(_)), "B over link-local IPv6");
        // a new privacy address not in the table yet: SERVFAIL once (the reply makes the kernel learn it)
        assert_eq!(rcode_from(&s, "fd12:3456:789a::77", "example.org"), Some(rcode::SERVFAIL));
        // IPv4 found by the neighbour table when there is no lease (a fixed address)
        s.neighbours.lock().unwrap().set(vec![("10.42.0.50".parse().unwrap(), MAC_A)], Instant::now());
        assert_eq!(rcode_from(&s, "10.42.0.50", "tiktok.com"), Some(rcode::NXDOMAIN));
        // an unknown IPv4 client: no profile, not refused
        assert!(matches!(from(&s, "10.42.0.60", "tiktok.com", rtype::A), Step::Forward(_)));
        // IPv4-mapped IPv6 source = the IPv4 client
        assert_eq!(rcode_from(&s, "::ffff:10.42.0.100", "tiktok.com"), Some(rcode::NXDOMAIN));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test(flavor = "current_thread")]
    async fn safesearch_answer_is_a_cname_and_cached_under_the_target() {
        let up = crate::dns::forward::tests::fake_upstream("ok").await;
        let (s, dir) = profiled(&up.to_string());
        let raw = query(0x5353, "www.google.com", rtype::A, Some(1232));
        let Step::SafeSearch(q, t) = answer_from(&s, 0, Some(A.parse().unwrap()), &raw) else { panic!() };
        let r = safesearch_answer(&s, &raw, &q, t).await;
        let sc = scan_response(&r).unwrap();
        assert_eq!((sc.header.id, sc.header.rcode(), sc.header.an, sc.header.ar), (0x5353, rcode::NOERROR, 2, 1));
        // the CNAME's data is the target; the A record follows, its owner a pointer into it
        let cname_at = q.q.end + 2 + 10;
        assert_eq!(&r[q.q.end + 2..q.q.end + 4], &5u16.to_be_bytes());
        assert_eq!(&r[cname_at..cname_at + t.len()], t);
        let (rc, recs) = wire::address_records(&r).unwrap();
        assert_eq!((rc, recs.len(), recs[0].2.as_slice()), (rcode::NOERROR, 1, &[192, 0, 2, 0][..]));
        // cached under forcesafesearch.google.com only: a client without a profile never sees it
        assert_eq!(s.cache().len(), 1);
        let tk = Key::new(t, rtype::A, wire::CLASS_IN, false, false);
        assert!(s.cache().get_with(&tk, Instant::now(), |_, _, _| ()).is_some());
        assert!(matches!(from(&s, B, "www.google.com", rtype::A), Step::Forward(_)));
        // the second time from the cache, the same shape
        let r2 = safesearch_answer(&s, &raw, &q, t).await;
        assert_eq!(scan_response(&r2).unwrap().header.an, 2);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn malformed_dropped_and_opcode_notimp() {
        let s = shared();
        assert!(matches!(answer_now(&s, &[1, 2, 3]), Step::Drop));
        let mut notify = query(4, "example.com", rtype::SOA, None);
        notify[2] |= 4 << 3; // opcode NOTIFY
        let r = answer(&s, &notify);
        assert_eq!(Header::parse(&r).unwrap().rcode(), rcode::NOTIMP);
        assert!(matches!(answer_now(&s, &query(5, "example.com", rtype::A, None)), Step::Forward(_)));
    }

    #[test]
    fn cache_hit_rewrites_id_and_caps_ttl() {
        let s = shared();
        let raw = query(0x1111, "example.com", rtype::A, None);
        let q = wire::parse_query(&raw).unwrap();
        let up = crate::dns::wire::tests::response(0x9999, "example.com", &[300], rcode::NOERROR, None);
        let scan = scan_response(&up).unwrap();
        let now = Instant::now();
        s.cache().insert(cache_key(&q), &up, scan, 100, now);
        let raw2 = query(0x2222, "EXAMPLE.com", rtype::A, None);
        let r = answer(&s, &raw2);
        let sc = scan_response(&r).unwrap();
        assert_eq!(sc.header.id, 0x2222);
        assert!(sc.min_ttl.unwrap() <= 100);
        assert_eq!(&r[12..q.q.end], &raw2[12..q.q.end]);
    }

    #[test]
    fn udp_size_limit_truncates() {
        let raw = query(7, "big.example", rtype::A, None);
        let big = vec![0u8; 600];
        let out = fit_udp(big, &raw);
        assert!(Header::parse(&out).unwrap().tc());
        let small = fit_udp(vec![0u8; 100], &raw);
        assert_eq!(small.len(), 100);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn all_upstreams_down_gives_servfail() {
        let s = shared();
        let raw = query(8, "example.com", rtype::A, None);
        let Step::Forward(q) = answer_now(&s, &raw) else { panic!() };
        let r = forward_and_answer(&s, &raw, &q).await;
        let h = Header::parse(&r).unwrap();
        assert_eq!((h.id, h.rcode()), (8, rcode::SERVFAIL));
        assert_eq!(s.cache().len(), 0, "SERVFAIL is not cached");
    }

    fn shared_with_upstream(up: SocketAddr) -> Arc<Shared> {
        let cfg = Config::parse(&format!(
            "lan_interface = \"wlan0\"\nlan_address = \"10.42.0.1/24\"\n[dhcp]\npool_start = \"10.42.0.100\"\n\
             pool_end = \"10.42.0.199\"\n[dns]\nupstreams = [\"{up}\"]\ntimeout_ms = 500\n"
        ))
        .unwrap();
        Shared::new(cfg, "/nonexistent/leases".into())
    }

    async fn exchange(client: &UdpSocket, raw: &[u8]) -> Vec<u8> {
        client.send(raw).await.unwrap();
        let mut buf = vec![0u8; 4096];
        let n = tokio::time::timeout(Duration::from_secs(2), client.recv(&mut buf)).await.unwrap().unwrap();
        buf.truncate(n);
        buf
    }

    #[tokio::test(flavor = "current_thread")]
    async fn udp_end_to_end_forward_cache_local() {
        let up = crate::dns::forward::tests::fake_upstream("ok").await;
        let s = shared_with_upstream(up);
        let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr = sock.local_addr().unwrap();
        tokio::spawn(run_udp(s.clone(), sock));
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client.connect(addr).await.unwrap();

        let r = exchange(&client, &query(0x4242, "Example.com", rtype::A, None)).await;
        let sc = scan_response(&r).unwrap();
        assert_eq!((sc.header.id, sc.header.an, sc.min_ttl), (0x4242, 1, Some(300)));
        assert_eq!(s.cache().len(), 1);

        let r = exchange(&client, &query(0x4343, "example.COM", rtype::A, None)).await;
        assert_eq!(scan_response(&r).unwrap().header.id, 0x4343);
        assert_eq!(s.cache().hits, 1, "second query answered from the cache");

        let r = exchange(&client, &query(0x4444, "router.lan", rtype::A, None)).await;
        assert_eq!(&r[r.len() - 4..], &[10, 42, 0, 1]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn guest_listener_answers_with_guest_view() {
        let s = two_lans("");
        let sock = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let addr = sock.local_addr().unwrap();
        tokio::spawn(run_udp_on(s.clone(), 1, sock));
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        client.connect(addr).await.unwrap();
        let r = exchange(&client, &query(0x5151, "router.lan", rtype::A, None)).await;
        assert_eq!(&r[r.len() - 4..], &[10, 43, 0, 1]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tcp_end_to_end() {
        let up = crate::dns::forward::tests::fake_upstream("ok").await;
        let s = shared_with_upstream(up);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(run_tcp(s, listener));
        let mut c = TcpStream::connect(addr).await.unwrap();
        for (id, name) in [(1u16, "router.lan"), (2, "example.org")] {
            let q = query(id, name, rtype::A, None);
            let mut framed = (q.len() as u16).to_be_bytes().to_vec();
            framed.extend_from_slice(&q);
            c.write_all(&framed).await.unwrap();
            let mut len = [0u8; 2];
            c.read_exact(&mut len).await.unwrap();
            let mut r = vec![0u8; usize::from(u16::from_be_bytes(len))];
            c.read_exact(&mut r).await.unwrap();
            let sc = scan_response(&r).unwrap();
            assert_eq!((sc.header.id, sc.header.an), (id, 1), "{name}");
        }
    }
}
