//! netbench: measure a DNS server the same way whatever implements it (dnsmasq or routerd).
//!
//!   netbench dns-cached   SERVER NAME [COUNT]          one name, repeated: cache-hit latency
//!   netbench dns-uncached SERVER DOMAIN [COUNT]        unique random labels under DOMAIN: forwarding latency
//!   netbench dns-load     SERVER NAME SECONDS [CONC]   closed loop, CONC queries in flight: throughput
//!   netbench dns-query    SERVER NAME [A|AAAA]         one query: rcode and the A/AAAA records (for tests)
//!   netbench ipv6-upstream IFACE ...                   test-only IPv6 upstream router (RA + DHCPv6-PD; Linux)
//!   netbench ra-listen    IFACE [--solicit] ...        print a router advertisement (Linux; see ipv6up.rs)
//!   netbench dhcp6-info   IFACE                        one stateless DHCPv6 Information-Request (Linux)
//!   netbench mdns-query   NAME [TYPE] [--src ADDR] [--qu|--qm] [--timeout MS]   one mDNS query (see mdns.rs)
//!   netbench mdns-listen  NAME [--src ADDR] [--goodbye] [--timeout MS]           watch mDNS responses
//!   netbench natpmp | pcp | pmp-flood | ssdp-search | upnp-call ...      port-mapping test clients (see portmap.rs)
//!
//! SERVER is IP or IP:PORT (port 53 by default). Every reply is checked (ID, QR bit, question echo);
//! anything else counts as an error, not a success. Output is one summary line per run, plus rcodes.
#[cfg(target_os = "linux")]
mod ipv6up;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod ipv6wire;
mod mdns;
mod portmap;

use std::collections::BTreeMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const TIMEOUT: Duration = Duration::from_secs(2);

/// xorshift64*: fast, seeded per thread; good enough for query IDs and random labels.
struct Rng(u64);
impl Rng {
    fn new(salt: u64) -> Self {
        let t = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos() as u64;
        Rng((t ^ salt.wrapping_mul(0x9E37_79B9_7F4A_7C15)) | 1)
    }
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn label(&mut self) -> String {
        (0..12).map(|_| (b'a' + (self.next() % 26) as u8) as char).collect()
    }
}

/// A standard recursive query for `name`, type A, class IN.
fn query(id: u16, name: &str) -> Vec<u8> {
    query_type(id, name, 1)
}

/// A standard recursive query for `name`, type `qtype`, class IN.
fn query_type(id: u16, name: &str, qtype: u16) -> Vec<u8> {
    let mut q = Vec::with_capacity(32 + name.len());
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]); // RD; QDCOUNT=1
    for label in name.trim_end_matches('.').split('.') {
        assert!(!label.is_empty() && label.len() < 64, "bad name: {name}");
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0); // root
    q.extend_from_slice(&qtype.to_be_bytes());
    q.extend_from_slice(&[0, 1]); // QCLASS IN
    q
}

/// Some(rcode) if `resp` answers `req` (same ID, QR set, same question bytes), else None.
fn check(req: &[u8], resp: &[u8]) -> Option<u8> {
    if resp.len() < req.len() || resp[..2] != req[..2] || resp[2] & 0x80 == 0 {
        return None;
    }
    // question section starts at 12 and has the same length as ours when echoed (no compression)
    (resp[12..req.len()] == req[12..]).then_some(resp[3] & 0x0F)
}

#[derive(Default)]
struct Stats {
    lat_us: Vec<u64>,
    rcodes: BTreeMap<u8, u64>,
    timeouts: u64,
    bad: u64,
}

impl Stats {
    fn merge(&mut self, o: Stats) {
        self.lat_us.extend(o.lat_us);
        for (k, v) in o.rcodes {
            *self.rcodes.entry(k).or_default() += v;
        }
        self.timeouts += o.timeouts;
        self.bad += o.bad;
    }
    fn print(&mut self, what: &str, wall: Option<Duration>) {
        self.lat_us.sort_unstable();
        let n = self.lat_us.len();
        let pct = |p: f64| -> f64 {
            if n == 0 { f64::NAN } else { self.lat_us[((n as f64 - 1.0) * p).round() as usize] as f64 / 1000.0 }
        };
        let mean = if n == 0 { f64::NAN } else { self.lat_us.iter().sum::<u64>() as f64 / n as f64 / 1000.0 };
        let rate = wall.map(|w| format!(" qps={:.0}", n as f64 / w.as_secs_f64())).unwrap_or_default();
        println!(
            "{what}: ok={n}{rate} ms: min={:.3} p50={:.3} p90={:.3} p99={:.3} max={:.3} mean={:.3} timeouts={} bad={}",
            pct(0.0), pct(0.5), pct(0.9), pct(0.99), pct(1.0), mean, self.timeouts, self.bad
        );
        let names = ["NOERROR", "FORMERR", "SERVFAIL", "NXDOMAIN", "NOTIMP", "REFUSED"];
        let rc: Vec<String> = self.rcodes.iter()
            .map(|(k, v)| format!("{}={v}", names.get(*k as usize).copied().unwrap_or("rcode?")))
            .collect();
        println!("  rcodes: {}", rc.join(" "));
    }
}

/// Send one query and wait for its answer; records latency or the failure kind.
fn one(sock: &UdpSocket, rng: &mut Rng, name: &str, st: &mut Stats, buf: &mut [u8]) {
    let req = query(rng.next() as u16, name);
    let t0 = Instant::now();
    if sock.send(&req).is_err() {
        st.bad += 1;
        return;
    }
    loop {
        match sock.recv(buf) {
            Ok(len) => match check(&req, &buf[..len]) {
                Some(rc) => {
                    st.lat_us.push(t0.elapsed().as_micros() as u64);
                    *st.rcodes.entry(rc).or_default() += 1;
                    return;
                }
                None if t0.elapsed() < TIMEOUT => continue, // stray/late reply to an earlier query
                None => {
                    st.bad += 1;
                    return;
                }
            },
            Err(_) => {
                st.timeouts += 1;
                return;
            }
        }
    }
}

/// The rcode and the addresses of the A and AAAA records in the answer section.
fn answers(req: &[u8], resp: &[u8]) -> Option<(u8, Vec<std::net::IpAddr>)> {
    let rc = check(req, resp)?;
    let an = u16::from_be_bytes([resp[6], resp[7]]);
    let mut i = req.len(); // the echoed question ends where ours does
    let mut out = Vec::new();
    for _ in 0..an {
        // owner name: labels or a compression pointer
        loop {
            let l = *resp.get(i)? as usize;
            if l & 0xC0 == 0xC0 { i += 2; break; }
            if l == 0 { i += 1; break; }
            i += 1 + l;
        }
        let f = resp.get(i..i + 10)?;
        let (typ, len) = (u16::from_be_bytes([f[0], f[1]]), usize::from(u16::from_be_bytes([f[8], f[9]])));
        let rd = resp.get(i + 10..i + 10 + len)?;
        if typ == 1 && len == 4 {
            out.push(std::net::Ipv4Addr::new(rd[0], rd[1], rd[2], rd[3]).into());
        } else if typ == 28 && len == 16 {
            out.push(std::net::Ipv6Addr::from(<[u8; 16]>::try_from(rd).ok()?).into());
        }
        i += 10 + len;
    }
    Some((rc, out))
}

fn socket(server: SocketAddr) -> UdpSocket {
    let bind = if server.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
    let s = UdpSocket::bind(bind).expect("bind");
    s.connect(server).expect("connect");
    s.set_read_timeout(Some(TIMEOUT)).expect("timeout");
    s
}

fn parse_server(s: &str) -> SocketAddr {
    s.parse()
        .or_else(|_| s.parse::<std::net::IpAddr>().map(|ip| SocketAddr::new(ip, 53)))
        .unwrap_or_else(|_| usage())
}

fn usage() -> ! {
    eprintln!(
        "usage:\n  netbench dns-cached SERVER NAME [COUNT=500]\n  netbench dns-uncached SERVER DOMAIN [COUNT=50]\n  \
         netbench dns-load SERVER NAME SECONDS [CONC=16]\n  netbench dns-query SERVER NAME [A|AAAA]\n  \
         netbench ipv6-upstream IFACE --prefix P/64 [--pd POOL/LEN --pd-len N] ... (Linux)\n  \
         netbench ra-listen IFACE [--solicit] [--timeout MS] [--want-prefix TEXT] (Linux)\n  \
         netbench dhcp6-info IFACE [--timeout MS] (Linux)\n  \
         netbench mdns-query NAME [TYPE] [--src ADDR] [--qu | --qm] [--timeout MS]\n  \
         netbench mdns-listen NAME [--src ADDR] [--goodbye] [--timeout MS]\n  \
         netbench natpmp GW addr|map ... | pcp GW map ... | pmp-flood GW N | ssdp-search ST | upnp-call HOST:PORT ACTION ..."
    );
    std::process::exit(2)
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let arg = |i: usize| a.get(i).map(String::as_str);
    let num = |i: usize, d: u64| arg(i).map(|s| s.parse().unwrap_or_else(|_| usage())).unwrap_or(d);
    let mut buf = [0u8; 4096];
    match (arg(1), arg(2), arg(3)) {
        (Some("mdns-query"), Some(_), _) => std::process::exit(mdns::run_query(&a[2..], Rng::new(5).next() as u16)),
        (Some("mdns-listen"), Some(_), _) => std::process::exit(mdns::run_listen(&a[2..])),
        (Some("natpmp"), Some(_), _) => std::process::exit(portmap::run_natpmp(&a[2..])),
        (Some("pcp"), Some(_), _) => std::process::exit(portmap::run_pcp(&a[2..])),
        (Some("pmp-flood"), Some(_), _) => std::process::exit(portmap::run_flood(&a[2..])),
        (Some("ssdp-search"), Some(_), _) => std::process::exit(portmap::run_ssdp_search(&a[2..])),
        (Some("upnp-call"), Some(_), _) => std::process::exit(portmap::run_upnp_call(&a[2..])),
        #[cfg(target_os = "linux")]
        (Some("ipv6-upstream"), Some(_), _) => std::process::exit(ipv6up::run_upstream(&a[2..])),
        #[cfg(target_os = "linux")]
        (Some("ra-listen"), Some(_), _) => std::process::exit(ipv6up::run_ra_listen(&a[2..])),
        #[cfg(target_os = "linux")]
        (Some("dhcp6-info"), Some(_), _) => std::process::exit(ipv6up::run_dhcp6_info(&a[2..])),
        (Some("dns-cached"), Some(srv), Some(name)) => {
            let sock = socket(parse_server(srv));
            let mut rng = Rng::new(1);
            let mut warm = Stats::default();
            one(&sock, &mut rng, name, &mut warm, &mut buf); // prime the cache; not counted
            let mut st = Stats::default();
            for _ in 0..num(4, 500) {
                one(&sock, &mut rng, name, &mut st, &mut buf);
            }
            st.print(&format!("dns-cached {name}"), None);
        }
        (Some("dns-uncached"), Some(srv), Some(domain)) => {
            let sock = socket(parse_server(srv));
            let mut rng = Rng::new(2);
            let mut st = Stats::default();
            for _ in 0..num(4, 50) {
                let name = format!("{}.{}", rng.label(), domain.trim_end_matches('.'));
                one(&sock, &mut rng, &name, &mut st, &mut buf);
            }
            st.print(&format!("dns-uncached *.{domain}"), None);
        }
        (Some("dns-query"), Some(srv), Some(name)) => {
            let sock = socket(parse_server(srv));
            let qtype = match arg(4) {
                None | Some("A") => 1,
                Some("AAAA") => 28,
                Some(_) => usage(),
            };
            let req = query_type(Rng::new(4).next() as u16, name, qtype);
            let names = ["NOERROR", "FORMERR", "SERVFAIL", "NXDOMAIN", "NOTIMP", "REFUSED"];
            let t0 = Instant::now();
            if sock.send(&req).is_err() {
                println!("{name}: send failed");
                std::process::exit(1);
            }
            loop {
                match sock.recv(&mut buf) {
                    Ok(n) => {
                        if let Some((rc, ips)) = answers(&req, &buf[..n]) {
                            let ips: Vec<String> = ips.iter().map(|ip| ip.to_string()).collect();
                            println!("{name}: {} {} ({:.1} ms)", names.get(rc as usize).copied().unwrap_or("rcode?"),
                                ips.join(" "), t0.elapsed().as_secs_f64() * 1000.0);
                            std::process::exit(if rc == 0 { 0 } else { 3 });
                        }
                    }
                    Err(_) => {
                        println!("{name}: timeout");
                        std::process::exit(1);
                    }
                }
            }
        }
        (Some("dns-load"), Some(srv), Some(name)) => {
            let server = parse_server(srv);
            let secs = num(4, 0);
            if secs == 0 {
                usage()
            }
            let conc = num(5, 16).max(1);
            {
                let sock = socket(server);
                one(&sock, &mut Rng::new(3), name, &mut Stats::default(), &mut buf); // prime
            }
            let stop = Arc::new(AtomicBool::new(false));
            let total = Arc::new(Mutex::new(Stats::default()));
            let t0 = Instant::now();
            let threads: Vec<_> = (0..conc)
                .map(|i| {
                    let (stop, total, name) = (stop.clone(), total.clone(), name.to_string());
                    std::thread::spawn(move || {
                        let sock = socket(server);
                        let mut rng = Rng::new(100 + i);
                        let mut st = Stats::default();
                        let mut buf = [0u8; 4096];
                        while !stop.load(Ordering::Relaxed) {
                            one(&sock, &mut rng, &name, &mut st, &mut buf);
                        }
                        total.lock().unwrap().merge(st);
                    })
                })
                .collect();
            std::thread::sleep(Duration::from_secs(secs));
            stop.store(true, Ordering::Relaxed);
            let wall = t0.elapsed();
            for t in threads {
                t.join().expect("worker");
            }
            let mut st = std::mem::take(&mut *total.lock().unwrap());
            st.print(&format!("dns-load {name} conc={conc}"), Some(wall));
        }
        _ => usage(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_reads_a_records() {
        let req = query(9, "a.b");
        let mut resp = req.clone();
        resp[2] |= 0x80;
        resp[7] = 2; // ANCOUNT = 2
        for ip in [[10, 42, 0, 1], [10, 42, 0, 2]] {
            resp.extend_from_slice(&[0xC0, 12, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4]);
            resp.extend_from_slice(&ip);
        }
        let (rc, ips) = answers(&req, &resp).unwrap();
        assert_eq!(rc, 0);
        let want: Vec<std::net::IpAddr> = vec![std::net::Ipv4Addr::new(10, 42, 0, 1).into(), std::net::Ipv4Addr::new(10, 42, 0, 2).into()];
        assert_eq!(ips, want);
        assert!(answers(&req, &resp[..resp.len() - 3]).is_none());
    }

    #[test]
    fn answers_reads_aaaa_records() {
        let req = query_type(9, "router.lan", 28);
        assert_eq!(&req[req.len() - 4..], &[0, 28, 0, 1]);
        let mut resp = req.clone();
        resp[2] |= 0x80;
        resp[7] = 1;
        resp.extend_from_slice(&[0xC0, 12, 0, 28, 0, 1, 0, 0, 0, 60, 0, 16]);
        let ip: std::net::Ipv6Addr = "fd12:3456:789a::1".parse().unwrap();
        resp.extend_from_slice(&ip.octets());
        assert_eq!(answers(&req, &resp).unwrap().1, vec![std::net::IpAddr::V6(ip)]);
        assert_eq!(parse_server("fd12::1"), "[fd12::1]:53".parse().unwrap());
        assert_eq!(parse_server("10.42.0.1"), "10.42.0.1:53".parse().unwrap());
    }

    #[test]
    fn query_layout() {
        let q = query(0xBEEF, "example.com");
        assert_eq!(&q[..4], &[0xBE, 0xEF, 0x01, 0x00]);
        assert_eq!(&q[12..], b"\x07example\x03com\x00\x00\x01\x00\x01");
    }

    #[test]
    fn check_matches_only_real_answers() {
        let req = query(7, "a.b");
        let mut resp = req.clone();
        resp[2] |= 0x80; // QR
        resp[3] = 3; // NXDOMAIN
        assert_eq!(check(&req, &resp), Some(3));
        let mut wrong_id = resp.clone();
        wrong_id[1] ^= 1;
        assert_eq!(check(&req, &wrong_id), None);
        let mut not_resp = resp.clone();
        not_resp[2] &= 0x7F;
        assert_eq!(check(&req, &not_resp), None);
        let mut other_q = resp.clone();
        other_q[13] = b'z';
        assert_eq!(check(&req, &other_q), None);
        assert_eq!(check(&req, &resp[..10]), None);
    }
}
