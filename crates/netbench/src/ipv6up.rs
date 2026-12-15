//! Test-only IPv6 helpers for system/tests/ipv6-netns-test.sh (Linux). Written independently of
//! wand's and routerd's codecs, so a symmetric wire bug cannot hide.
//!
//!   netbench ipv6-upstream IFACE --prefix P/64 [--pd POOL/LEN --pd-len N] [--dns ADDR]
//!            [--t1 S --t2 S --preferred S --valid S] [--router-lifetime S] [--ra-interval S]
//!            [--rapid-commit] [--route] [--control FILE]
//!     An upstream IPv6 router: RAs for the on-link /64 (and answers to RSs), and a DHCPv6
//!     server delegating a /N from POOL (IA_PD) with DNS. --route installs the route for each
//!     delegated prefix via the client's link-local address (needs `ip`). --control FILE is
//!     re-read twice a second: "up" (default), "withdraw" (router lifetime 0, Renew/Rebind are
//!     answered with lifetime 0 = the prefix is withdrawn, Solicits ignored) or "ra-only" (RAs
//!     as usual, no DHCPv6 at all).
//!
//!   netbench dhcp6-info IFACE [--timeout MS]
//!     A stateless DHCPv6 client: one Information-Request; prints the DNS servers and domains.
//!
//!   netbench ra-listen IFACE [--solicit] [--timeout MS] [--want-prefix TEXT]
//!     Prints the first router advertisement seen on IFACE (one line); --solicit sends a Router
//!     Solicitation first; --want-prefix waits for an RA that mentions TEXT. Exit 0 if one came.

use crate::ipv6wire::{ALL_DHCP, ALL_NODES, ALL_ROUTERS, Mode, Pd, Server, describe_ra, die, if_inet6_lookup, opt, prefix, ra, say};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::BTreeMap;
use std::net::{Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket};
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// (ifindex, MAC) of `name` in this network namespace, waiting up to `wait` for it to get its
/// IPv6 link-local address (a veth only gets one once both ends are up).
fn lookup_iface(name: &str, wait: Duration) -> (u32, Option<[u8; 6]>) {
    let t0 = Instant::now();
    loop {
        let text = std::fs::read_to_string("/proc/self/net/if_inet6").unwrap_or_default();
        if let Some(found) = if_inet6_lookup(&text, name) {
            return found;
        }
        if t0.elapsed() >= wait {
            die(&format!("{name}: no such interface with IPv6 in this network namespace (/proc/self/net/if_inet6)"));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

/// A raw ICMPv6 socket on `iface` (hop limit 255), wrapped as a UDP socket for safe recv_from.
fn icmp6(iface: &str, ifindex: u32, join_routers: bool) -> UdpSocket {
    let s = Socket::new(Domain::IPV6, Type::RAW, Some(Protocol::ICMPV6)).unwrap_or_else(|e| die(&format!("raw ICMPv6 socket: {e}")));
    s.bind_device(Some(iface.as_bytes())).unwrap_or_else(|e| die(&format!("bind to {iface}: {e}")));
    s.set_multicast_hops_v6(255).expect("hops");
    s.set_unicast_hops_v6(255).expect("hops");
    s.set_multicast_if_v6(ifindex).expect("multicast if");
    s.set_multicast_loop_v6(false).expect("loop");
    if join_routers {
        let _ = s.join_multicast_v6(&ALL_ROUTERS, ifindex);
    }
    s.into()
}

pub fn run_upstream(args: &[String]) -> i32 {
    let iface = args.first().cloned().unwrap_or_else(|| die("ipv6-upstream IFACE ..."));
    let mut on_link = None;
    let mut pool = None;
    let mut pd_len = 60u8;
    let mut dns = Vec::new();
    let mut pd = Pd { t1: 1800, t2: 2880, preferred: 3600, valid: 7200 };
    let mut router_lifetime = 1800u16;
    let mut interval = 600u64;
    let mut control: Option<PathBuf> = None;
    let mut route = false;
    let mut rapid_commit = false;
    let mut i = 1;
    let val = |i: usize| args.get(i + 1).cloned().unwrap_or_else(|| die(&format!("{} needs a value", args[i])));
    let n = |s: String| -> u64 { s.parse().unwrap_or_else(|_| die(&format!("{s}: not a number"))) };
    while i < args.len() {
        match args[i].as_str() {
            "--prefix" => on_link = Some(prefix(&val(i))),
            "--pd" => pool = Some(prefix(&val(i))),
            "--pd-len" => pd_len = n(val(i)) as u8,
            "--dns" => dns.push(val(i).parse().unwrap_or_else(|_| die("--dns: bad address"))),
            "--t1" => pd.t1 = n(val(i)) as u32,
            "--t2" => pd.t2 = n(val(i)) as u32,
            "--preferred" => pd.preferred = n(val(i)) as u32,
            "--valid" => pd.valid = n(val(i)) as u32,
            "--router-lifetime" => router_lifetime = n(val(i)) as u16,
            "--ra-interval" => interval = n(val(i)).max(1),
            "--control" => control = Some(PathBuf::from(val(i))),
            "--route" => {
                route = true;
                i -= 1;
            }
            "--rapid-commit" => {
                rapid_commit = true;
                i -= 1;
            }
            o => die(&format!("unknown option {o}")),
        }
        i += 2;
    }
    let on_link = on_link.unwrap_or_else(|| die("--prefix P/64 is required"));
    let (ifindex, m) = lookup_iface(&iface, Duration::from_secs(60));
    let ra_sock = icmp6(&iface, ifindex, true);
    let _ = ra_sock.set_read_timeout(Some(Duration::from_millis(50)));
    let dh = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)).expect("udp");
    dh.set_only_v6(true).expect("v6only");
    dh.set_reuse_address(true).expect("reuse");
    dh.bind_device(Some(iface.as_bytes())).expect("bind device");
    dh.bind(&SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, 547, 0, 0).into()).unwrap_or_else(|e| die(&format!("[::]:547: {e}")));
    dh.join_multicast_v6(&ALL_DHCP, ifindex).expect("join ff02::1:2");
    let dh: UdpSocket = dh.into();
    let _ = dh.set_read_timeout(Some(Duration::from_millis(50)));
    let mut duid = vec![0, 3, 0, 1];
    duid.extend_from_slice(&m.unwrap_or([2, 0, 0, 0, 0x76, 0x36]));
    let mut srv = Server { duid, pool, pd_len, pd, dns: dns.clone(), rapid_commit, route, iface: iface.clone(), bindings: BTreeMap::new() };
    let dest = SocketAddrV6::new(ALL_NODES, 0, 0, ifindex);
    let mut mode = Mode::Up;
    let mut next_ra = Instant::now();
    let mut last_ra: Option<Instant> = None;
    let mut next_ctl = Instant::now();
    let mut buf = [0u8; 2048];
    say(format!("ipv6-upstream on {iface}: RA {}/{} (router lifetime {router_lifetime} s), PD {} /{pd_len}", on_link.0, on_link.1, pool.map_or("off".into(), |p| format!("{}/{}", p.0, p.1))));
    loop {
        let now = Instant::now();
        if now >= next_ctl {
            next_ctl = now + Duration::from_millis(500);
            let want = control
                .as_ref()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map(|t| match t.trim() {
                    "withdraw" => Mode::Withdraw,
                    "ra-only" => Mode::RaOnly,
                    _ => Mode::Up,
                })
                .unwrap_or(Mode::Up);
            if want != mode {
                say(format!("mode: {want:?}"));
                mode = want;
                next_ra = now;
            }
        }
        if now >= next_ra && last_ra.is_none_or(|l| now.duration_since(l) >= Duration::from_millis(300)) {
            let rl = if mode == Mode::Withdraw { 0 } else { router_lifetime };
            match ra_sock.send_to(&ra(rl, m, on_link, &dns), dest) {
                Ok(_) => say(format!("ra: sent (router lifetime {rl})")),
                Err(e) => say(format!("ra: send failed: {e}")),
            }
            last_ra = Some(now);
            next_ra = now + Duration::from_secs(interval);
        }
        if let Ok((n, from)) = ra_sock.recv_from(&mut buf) {
            if n >= 8 && buf[0] == 133 && buf[1] == 0 {
                say(format!("ra: router solicitation from {}", from.ip()));
                next_ra = Instant::now();
            }
        }
        if let Ok((n, SocketAddr::V6(from))) = dh.recv_from(&mut buf) {
            if let Some(r) = srv.handle(&buf[..n], mode, &from) {
                let _ = dh.send_to(&r, from);
            }
        }
    }
}

pub fn run_ra_listen(args: &[String]) -> i32 {
    let iface = args.first().cloned().unwrap_or_else(|| die("ra-listen IFACE ..."));
    let mut solicit = false;
    let mut timeout = Duration::from_secs(10);
    let mut want: Option<String> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--solicit" => solicit = true,
            "--timeout" => {
                timeout = Duration::from_millis(args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or_else(|| die("--timeout MS")));
                i += 1;
            }
            "--want-prefix" => {
                want = Some(args.get(i + 1).cloned().unwrap_or_else(|| die("--want-prefix TEXT")));
                i += 1;
            }
            o => die(&format!("unknown option {o}")),
        }
        i += 1;
    }
    let (ifindex, m) = lookup_iface(&iface, Duration::from_secs(10));
    let s = icmp6(&iface, ifindex, false);
    if solicit {
        let mut rs = vec![133, 0, 0, 0, 0, 0, 0, 0];
        if let Some(m) = m {
            opt(&mut rs, 1, &m);
        }
        if let Err(e) = s.send_to(&rs, SocketAddrV6::new(ALL_ROUTERS, 0, 0, ifindex)) {
            say(format!("ra-listen: router solicitation: {e}"));
        }
    }
    let t0 = Instant::now();
    let mut buf = [0u8; 2048];
    while t0.elapsed() < timeout {
        let _ = s.set_read_timeout(Some(timeout.saturating_sub(t0.elapsed()).max(Duration::from_millis(1))));
        let Ok((n, from)) = s.recv_from(&mut buf) else { continue };
        if let Some(d) = describe_ra(&buf[..n]) {
            if want.as_ref().is_none_or(|w| d.contains(w.as_str())) {
                say(format!("RA from {} {d}", from.ip()));
                return 0;
            }
        }
    }
    say(format!("ra-listen: no router advertisement on {iface} within {} ms", timeout.as_millis()));
    1
}


pub fn run_dhcp6_info(args: &[String]) -> i32 {
    let iface = args.first().cloned().unwrap_or_else(|| die("dhcp6-info IFACE [--timeout MS]"));
    let timeout = match args.get(1).map(String::as_str) {
        Some("--timeout") => Duration::from_millis(args.get(2).and_then(|s| s.parse().ok()).unwrap_or_else(|| die("--timeout MS"))),
        None => Duration::from_secs(5),
        Some(o) => die(&format!("unknown option {o}")),
    };
    let (ifindex, m) = lookup_iface(&iface, Duration::from_secs(10));
    let s = Socket::new(Domain::IPV6, Type::DGRAM, Some(Protocol::UDP)).expect("udp");
    s.set_only_v6(true).expect("v6only");
    s.bind_device(Some(iface.as_bytes())).expect("bind device");
    s.bind(&SocketAddrV6::new(Ipv6Addr::UNSPECIFIED, 546, 0, 0).into()).unwrap_or_else(|e| die(&format!("[::]:546: {e}")));
    let s: UdpSocket = s.into();
    let mut duid = vec![0, 3, 0, 1];
    duid.extend_from_slice(&m.unwrap_or([2, 0, 0, 0, 0x64, 0x69]));
    let mut req = vec![11, 0x6e, 0x62, 0x01];
    crate::ipv6wire::put(&mut req, 1, &duid);
    crate::ipv6wire::put(&mut req, 8, &[0, 0]);
    crate::ipv6wire::put(&mut req, 6, &[0, 23, 0, 24]);
    if let Err(e) = s.send_to(&req, SocketAddrV6::new(ALL_DHCP, 547, 0, ifindex)) {
        say(format!("dhcp6-info: send: {e}"));
        return 1;
    }
    let t0 = Instant::now();
    let mut buf = [0u8; 2048];
    while t0.elapsed() < timeout {
        let _ = s.set_read_timeout(Some(timeout.saturating_sub(t0.elapsed()).max(Duration::from_millis(1))));
        let Ok((n, from)) = s.recv_from(&mut buf) else { continue };
        if n < 4 || buf[0] != 7 || buf[1..4] != req[1..4] {
            continue;
        }
        let Some(o) = crate::ipv6wire::options(&buf[4..n]) else { continue };
        let dns: Vec<String> = o
            .iter()
            .filter(|(c, _)| *c == 23)
            .flat_map(|(_, v)| v.chunks_exact(16).filter_map(|c| <[u8; 16]>::try_from(c).ok().map(|x| Ipv6Addr::from(x).to_string())).collect::<Vec<_>>())
            .collect();
        let domains: Vec<String> = o
            .iter()
            .filter(|(c, _)| *c == 24)
            .map(|(_, v)| v.iter().map(|b| if b.is_ascii_graphic() { *b as char } else { '.' }).collect::<String>().trim_matches('.').to_string())
            .collect();
        say(format!("dhcpv6 reply from {} dns={} domains={}", from.ip(), dns.join(","), domains.join(",")));
        return 0;
    }
    say(format!("dhcp6-info: no reply on {iface} within {} ms", timeout.as_millis()));
    1
}
