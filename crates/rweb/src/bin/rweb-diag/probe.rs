//! Ping, traceroute and "check internet". The board has iputils `ping` (also for IPv6) but no
//! traceroute or tracepath, so the traceroute is `ping -c 1 -t TTL` per hop (five hops at a time),
//! reading "Time to live exceeded" from the router that dropped it. `ping` always gets fixed
//! options and a numeric address after `--`, a cleared environment, and a deadline.

use crate::Opts;
use crate::diag::{self, Family, Req};
use crate::dns;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Runs `ping` with these arguments; each output line (stdout, then stderr) goes to `line`.
/// True if it exited with success (a reply came back).
pub trait Runner: Sync {
    fn run(&self, args: &[String], timeout: Duration, line: &mut dyn FnMut(&str)) -> bool;
}

/// The real one: /usr/bin/ping (iputils).
pub struct Ping {
    pub path: PathBuf,
}

impl Runner for Ping {
    fn run(&self, args: &[String], timeout: Duration, line: &mut dyn FnMut(&str)) -> bool {
        let mut cmd = Command::new(&self.path);
        cmd.args(args).env_clear().env("PATH", "/usr/bin:/bin").env("LC_ALL", "C").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                line(&format!("{}: {e}", self.path.display()));
                return false;
            }
        };
        let (tx, rx) = mpsc::channel::<String>();
        let readers: Vec<_> = [child.stdout.take().map(|o| Box::new(o) as Box<dyn Read + Send>), child.stderr.take().map(|e| Box::new(e) as Box<dyn Read + Send>)]
            .into_iter()
            .flatten()
            .map(|r| {
                let tx = tx.clone();
                std::thread::spawn(move || {
                    for l in BufReader::new(r.take(64 * 1024)).lines().map_while(Result::ok) {
                        if tx.send(l).is_err() {
                            break;
                        }
                    }
                })
            })
            .collect();
        drop(tx);
        let deadline = Instant::now() + timeout;
        let mut killed = false;
        loop {
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(l) => line(&l),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let _ = child.kill();
                    killed = true;
                    break;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        let status = loop {
            match child.try_wait() {
                Ok(Some(s)) => break Some(s),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = child.kill();
                    killed = true;
                    break child.wait().ok();
                }
            }
        };
        // after a kill, a reader may still wait for a pipe some leftover holds open: leave it
        if !killed {
            for r in readers {
                let _ = r.join();
            }
        }
        for l in rx.try_iter() {
            line(&l);
        }
        if killed {
            line(&format!("(stopped after {} s)", timeout.as_secs()));
        }
        !killed && status.is_some_and(|s| s.success())
    }
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// The address to probe: the literal itself, or the name resolved by the system resolver.
pub fn resolve<W: Write>(host: &str, family: Family, out: &mut crate::Out<W>) -> Result<IpAddr, String> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(ip);
    }
    let addrs: Vec<IpAddr> = (host, 0).to_socket_addrs().map_err(|e| format!("{host}: cannot resolve the name ({e})"))?.map(|a| a.ip()).collect();
    let v4 = addrs.iter().find(|a| a.is_ipv4()).copied();
    let v6 = addrs.iter().find(|a| a.is_ipv6()).copied();
    let ip = match family {
        Family::V4 => v4.ok_or_else(|| format!("{host} has no IPv4 address"))?,
        Family::V6 => v6.ok_or_else(|| format!("{host} has no IPv6 address"))?,
        Family::Auto => v4.or(v6).ok_or_else(|| format!("{host}: no address"))?,
    };
    out.line(&format!("{host} is {ip}"));
    Ok(ip)
}

fn fam(ip: IpAddr) -> &'static str {
    if ip.is_ipv6() { "-6" } else { "-4" }
}

/// Ping: 4 echo requests, 2 s each, 10 s in all.
pub fn ping<W: Write>(req: &Req, _o: &Opts, r: &dyn Runner, out: &mut crate::Out<W>) -> Result<(), String> {
    let ip = resolve(&req.host, req.family, out)?;
    let a = ip.to_string();
    let ok = r.run(&s(&[fam(ip), "-n", "-c", "4", "-W", "2", "-w", "10", "--", &a]), Duration::from_secs(15), &mut |l| out.line(l));
    if ok { Ok(()) } else { Err(format!("no reply from {ip}")) }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hop {
    /// No answer within the timeout.
    Silent,
    /// A router said "time to live exceeded".
    Router(String),
    /// The destination answered: (address, "time=12.3 ms").
    Reached(String, String),
    /// "Destination Host Unreachable" and friends: (from, what).
    Unreachable(String, String),
}

/// One `ping -c 1 -t N` run's output, read.
pub fn parse_hop(text: &str) -> Hop {
    for l in text.lines() {
        if let Some(rest) = l.strip_prefix("From ") {
            let from = rest.split_whitespace().next().unwrap_or("?").to_string();
            let what = rest.split_once("icmp_seq=").and_then(|(_, r)| r.split_once(' ')).map(|(_, w)| w.trim().to_string()).unwrap_or_default();
            if what.to_ascii_lowercase().contains("exceeded") {
                return Hop::Router(from);
            }
            return Hop::Unreachable(from, if what.is_empty() { "unreachable".into() } else { what });
        }
        if let Some((_, rest)) = l.split_once(" bytes from ") {
            let from = rest.split_once(": ").map(|(a, _)| a).unwrap_or(rest).to_string();
            let time = l.split_once("time=").map(|(_, t)| t.trim().to_string()).unwrap_or_default();
            return Hop::Reached(from, time);
        }
    }
    Hop::Silent
}

pub const MAX_HOPS: u8 = 20;
const BATCH: u8 = 5;

/// Traceroute with ping: one probe per hop, up to MAX_HOPS, BATCH hops at a time.
pub fn trace<W: Write>(req: &Req, _o: &Opts, r: &dyn Runner, out: &mut crate::Out<W>) -> Result<(), String> {
    let ip = resolve(&req.host, req.family, out)?;
    let a = ip.to_string();
    out.line(&format!("traceroute to {} ({ip}), {MAX_HOPS} hops at most, one probe per hop", req.host));
    let mut ttl = 1u8;
    while ttl <= MAX_HOPS {
        let batch: Vec<u8> = (ttl..=(ttl + BATCH - 1).min(MAX_HOPS)).collect();
        let hops: Vec<Hop> = std::thread::scope(|sc| {
            let hs: Vec<_> = batch
                .iter()
                .map(|t| {
                    let args = s(&[fam(ip), "-n", "-c", "1", "-W", "1", "-t", &t.to_string(), "--", &a]);
                    sc.spawn(move || {
                        let mut text = String::new();
                        r.run(&args, Duration::from_secs(4), &mut |l| {
                            text.push_str(l);
                            text.push('\n');
                        });
                        parse_hop(&text)
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap_or(Hop::Silent)).collect()
        });
        for (t, h) in batch.iter().zip(hops) {
            match h {
                Hop::Silent => out.line(&format!("{t:>2}  *")),
                Hop::Router(f) => out.line(&format!("{t:>2}  {f}")),
                Hop::Reached(f, time) => {
                    out.line(&format!("{t:>2}  {f}  {time}"));
                    out.line(&format!("reached {ip} in {t} hop{}", if *t == 1 { "" } else { "s" }));
                    return Ok(());
                }
                Hop::Unreachable(f, what) => {
                    out.line(&format!("{t:>2}  {f}  {what}"));
                    return Err(format!("{what} (from {f}, hop {t})"));
                }
            }
        }
        ttl = ttl.saturating_add(BATCH);
    }
    Err(format!("{ip} not reached within {MAX_HOPS} hops"))
}

// ------------------------------------------------------------------ check internet

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub dev: String,
    pub gateway: Option<IpAddr>,
    pub metric: u32,
}

/// The IPv4 default route with the lowest metric (/proc/net/route).
pub fn default_v4(proc_root: &Path) -> Option<Route> {
    let t = std::fs::read_to_string(proc_root.join("net/route")).ok()?;
    t.lines()
        .skip(1)
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            let (dev, dest, gw, flags, metric, mask) = (f.first()?, f.get(1)?, f.get(2)?, f.get(3)?, f.get(6)?, f.get(7)?);
            let up = u32::from_str_radix(flags, 16).ok()? & 1 == 1;
            (*dest == "00000000" && *mask == "00000000" && up).then_some(())?;
            let g = u32::from_str_radix(gw, 16).ok()?;
            Some(Route { dev: dev.to_string(), gateway: (g != 0).then(|| IpAddr::V4(Ipv4Addr::from(g.to_le_bytes()))), metric: metric.parse().ok()? })
        })
        .min_by_key(|r| r.metric)
}

fn hex16(s: &str) -> Option<[u8; 16]> {
    let mut b = [0u8; 16];
    if s.len() != 32 {
        return None;
    }
    for (i, x) in b.iter_mut().enumerate() {
        *x = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(b)
}

/// The IPv6 default route with the lowest metric (/proc/net/ipv6_route; not lo, not reject).
pub fn default_v6(proc_root: &Path) -> Option<Route> {
    let t = std::fs::read_to_string(proc_root.join("net/ipv6_route")).ok()?;
    t.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 10 || f[0] != "0".repeat(32) || f[1] != "00" || f[9] == "lo" {
                return None;
            }
            let flags = u32::from_str_radix(f[8], 16).ok()?;
            if flags & 0x1 == 0 || flags & 0x200 != 0 {
                return None;
            }
            let nh = Ipv6Addr::from(hex16(f[4])?);
            Some(Route { dev: f[9].to_string(), gateway: (!nh.is_unspecified()).then_some(IpAddr::V6(nh)), metric: u32::from_str_radix(f[5], 16).ok()? })
        })
        .min_by_key(|r| r.metric)
}

/// http://host[:port]/path (the fixed connectivity check; http only, no user input).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl Url {
    pub fn parse(u: &str) -> Result<Url, String> {
        let rest = u.strip_prefix("http://").ok_or_else(|| format!("{u:?}: only http:// URLs"))?;
        let (hp, path) = rest.split_once('/').map(|(a, b)| (a, format!("/{b}"))).unwrap_or((rest, "/".into()));
        let (host, port) = match hp.rsplit_once(':') {
            Some((h, p)) if !h.ends_with(']') || h.starts_with('[') => (h, p.parse::<u16>().map_err(|_| format!("{u:?}: bad port"))?),
            _ => (hp, 80),
        };
        let host = diag::host(host)?;
        if path.bytes().any(|b| b <= b' ' || b == 0x7f) {
            return Err(format!("{u:?}: bad path"));
        }
        Ok(Url { host, port, path })
    }
}

/// GET the URL: (status, time). 5 s to connect, 5 s for the answer.
pub fn http_get(url: &Url) -> Result<(u16, Duration), String> {
    let t0 = Instant::now();
    let addr = (url.host.as_str(), url.port).to_socket_addrs().map_err(|e| format!("cannot resolve {}: {e}", url.host))?.next().ok_or("no address")?;
    let mut c = TcpStream::connect_timeout(&addr, Duration::from_secs(5)).map_err(|e| format!("cannot connect to {addr}: {e}"))?;
    let _ = c.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = c.set_write_timeout(Some(Duration::from_secs(5)));
    let host = if url.host.contains(':') { format!("[{}]", url.host) } else { url.host.clone() };
    let request = format!("GET {} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: rweb-diag (OSSC router)\r\nAccept: */*\r\nConnection: close\r\n\r\n", url.path);
    c.write_all(request.as_bytes()).map_err(|e| format!("sending: {e}"))?;
    let mut buf = Vec::new();
    let _ = (&mut c).take(2048).read_to_end(&mut buf);
    let first = String::from_utf8_lossy(&buf).lines().next().unwrap_or("").to_string();
    let code = first.strip_prefix("HTTP/1.").and_then(|r| r.get(2..5)).and_then(|c| c.parse::<u16>().ok()).ok_or_else(|| format!("no HTTP answer from {addr}"))?;
    Ok((code, t0.elapsed()))
}

fn ms(d: Duration) -> String {
    format!("{} ms", d.as_millis())
}

/// One echo request to `ip` (count, per-reply timeout): (answered, "time=12.3 ms").
fn echo(r: &dyn Runner, ip: IpAddr, count: &str) -> (bool, String) {
    let mut time = String::new();
    let a = ip.to_string();
    let ok = r.run(&s(&[fam(ip), "-n", "-c", count, "-W", "2", "-w", "6", "--", &a]), Duration::from_secs(9), &mut |l| {
        if time.is_empty() {
            if let Some((_, t)) = l.split_once("time=") {
                time = t.trim().to_string();
            }
        }
    });
    (ok, time)
}

/// "check internet": default routes, the gateway, the internet by address, DNS (router's and
/// uplink's), HTTP. Every target is fixed (Opts), never typed by the admin.
pub fn check<W: Write>(family: Family, o: &Opts, r: &dyn Runner, out: &mut crate::Out<W>) -> Result<(), String> {
    let mut first_fail: Option<String> = None;
    let mut res = |out: &mut crate::Out<W>, m: &str, label: &str, detail: String| {
        out.line(&format!("{m} {label}: {detail}"));
        if m == "FAIL" && first_fail.is_none() {
            first_fail = Some(format!("{label}: {detail}"));
        }
    };
    let v4 = (family != Family::V6).then(|| default_v4(&o.proc_root)).flatten();
    let v6 = (family != Family::V4).then(|| default_v6(&o.proc_root)).flatten();
    let via = |rt: &Route| format!("{}dev {}", rt.gateway.map(|g| format!("via {g} ")).unwrap_or_default(), rt.dev);
    if family != Family::V6 {
        match &v4 {
            Some(rt) => res(out, "OK  ", "default route", via(rt)),
            None => res(out, "FAIL", "default route", "none: the router has no IPv4 uplink right now".into()),
        }
    }
    if family != Family::V4 {
        match &v6 {
            Some(rt) => res(out, "OK  ", "IPv6 default route", via(rt)),
            None => res(out, if family == Family::V6 { "FAIL" } else { "WARN" }, "IPv6 default route", "none (fine if the uplink has no IPv6)".into()),
        }
    }
    if let Some(gw) = v4.as_ref().and_then(|r| r.gateway) {
        match echo(r, gw, "1") {
            (true, t) => res(out, "OK  ", "gateway", format!("{gw} answers ({t})")),
            (false, _) => res(out, "WARN", "gateway", format!("{gw} does not answer ping (some gateways never do)")),
        }
    }
    if v4.is_some() {
        let ip: IpAddr = o.ip4.parse().map_err(|_| "bad --ip4")?;
        match echo(r, ip, "2") {
            (true, t) => res(out, "OK  ", "internet by address", format!("{ip} answers ({t})")),
            (false, _) => res(out, "FAIL", "internet by address", format!("{ip} does not answer")),
        }
    }
    if v6.is_some() {
        let ip: IpAddr = o.ip6.parse().map_err(|_| "bad --ip6")?;
        match echo(r, ip, "2") {
            (true, t) => res(out, "OK  ", "IPv6 internet by address", format!("{ip} answers ({t})")),
            (false, _) => res(out, if family == Family::V6 { "FAIL" } else { "WARN" }, "IPv6 internet by address", format!("{ip} does not answer")),
        }
    }
    let qtype = if family == Family::V6 { dns::AAAA } else { dns::A };
    for (label, server) in [("router's DNS", Some(o.dns)), ("uplink's DNS", dns::uplink_server(&o.resolv, o.dns))] {
        let Some(sv) = server else {
            res(out, "WARN", label, format!("no nameserver in {}", o.resolv.display()));
            continue;
        };
        match dns::query(sv, &o.name, qtype, Duration::from_secs(3)) {
            Ok((a, t)) if a.rcode == 0 && !a.data(qtype).is_empty() => res(out, "OK  ", label, format!("{} resolves {} to {} ({})", sv.ip(), o.name, a.data(qtype).join(", "), ms(t))),
            Ok((a, _)) => res(out, "FAIL", label, format!("{} answered {} for {}", sv.ip(), dns::rcode_text(a.rcode, a.data(qtype).is_empty()), o.name)),
            Err(e) => res(out, "FAIL", label, format!("{}: {e}", sv.ip())),
        }
    }
    match Url::parse(&o.http).and_then(|u| http_get(&u).map(|r| (u, r))) {
        Ok((u, (code, t))) if (200..400).contains(&code) => res(out, "OK  ", "HTTP", format!("{code} from {} ({})", u.host, ms(t))),
        Ok((u, (code, _))) => res(out, "FAIL", "HTTP", format!("{code} from {}", u.host)),
        Err(e) => res(out, "FAIL", "HTTP", e),
    }
    match first_fail {
        None => {
            out.line("The internet works.");
            Ok(())
        }
        Some(f) => Err(format!("the internet check failed: {f}")),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::Out;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Scripted ping: output by the destination (and TTL), every call recorded.
    #[derive(Default)]
    pub struct Fake {
        pub by_dest: HashMap<String, (bool, String)>,
        pub by_ttl: HashMap<String, String>,
        pub calls: Mutex<Vec<Vec<String>>>,
    }

    impl Runner for Fake {
        fn run(&self, args: &[String], _t: Duration, line: &mut dyn FnMut(&str)) -> bool {
            self.calls.lock().unwrap().push(args.to_vec());
            let dest = args.last().unwrap().clone();
            if let Some(i) = args.iter().position(|a| a == "-t") {
                let text = self.by_ttl.get(&args[i + 1]).cloned().unwrap_or_default();
                text.lines().for_each(&mut *line);
                return text.contains(" bytes from ");
            }
            let (ok, text) = self.by_dest.get(&dest).cloned().unwrap_or((false, String::new()));
            text.lines().for_each(&mut *line);
            ok
        }
    }

    fn out_text(o: Out<Vec<u8>>, r: Result<(), String>) -> String {
        String::from_utf8(o.end(r)).unwrap()
    }

    #[test]
    fn ping_gets_fixed_options_and_a_numeric_address() {
        let f = Fake { by_dest: HashMap::from([("192.0.2.7".to_string(), (true, "PING 192.0.2.7 (192.0.2.7) 56(84) bytes of data.\n64 bytes from 192.0.2.7: icmp_seq=1 ttl=64 time=0.3 ms\n".to_string()))]), ..Default::default() };
        let mut out = Out::new(Vec::new());
        let req = Req::new(diag::Kind::Ping, Family::Auto, "192.0.2.7").unwrap();
        let r = ping(&req, &Opts::default(), &f, &mut out);
        assert!(r.is_ok());
        assert_eq!(f.calls.lock().unwrap()[0], ["-4", "-n", "-c", "4", "-W", "2", "-w", "10", "--", "192.0.2.7"]);
        let text = out_text(out, r);
        assert!(text.contains("64 bytes from 192.0.2.7") && text.ends_with("\u{1e}ok\n"), "{text}");
        // IPv6: -6; no reply: a failure
        let req6 = Req::new(diag::Kind::Ping, Family::Auto, "2001:db8::1").unwrap();
        let mut out = Out::new(Vec::new());
        let r = ping(&req6, &Opts::default(), &f, &mut out);
        assert_eq!(f.calls.lock().unwrap()[1][0], "-6");
        assert!(out_text(out, r).ends_with("\u{1e}fail: no reply from 2001:db8::1\n"));
    }

    #[test]
    fn traceroute_reads_ping_errors_and_stops_at_the_destination() {
        let hop = |a: &str| format!("PING 203.0.113.9 (203.0.113.9) 56(84) bytes of data.\nFrom {a} icmp_seq=1 Time to live exceeded\n");
        let f = Fake {
            by_ttl: HashMap::from([
                ("1".to_string(), hop("10.55.0.1")),
                ("2".to_string(), hop("192.168.1.1")),
                ("3".to_string(), String::new()),
                ("4".to_string(), hop("198.51.100.1")),
                ("5".to_string(), hop("198.51.100.2")),
                ("6".to_string(), "64 bytes from 203.0.113.9: icmp_seq=1 ttl=58 time=12.3 ms\n".to_string()),
                ("7".to_string(), "64 bytes from 203.0.113.9: icmp_seq=1 ttl=58 time=12.1 ms\n".to_string()),
            ]),
            ..Default::default()
        };
        let mut out = Out::new(Vec::new());
        let req = Req::new(diag::Kind::Trace, Family::V4, "203.0.113.9").unwrap();
        let r = trace(&req, &Opts::default(), &f, &mut out);
        assert!(r.is_ok(), "{r:?}");
        let text = out_text(out, r);
        assert!(text.contains(" 1  10.55.0.1\n 2  192.168.1.1\n 3  *\n 4  198.51.100.1\n 5  198.51.100.2\n 6  203.0.113.9  12.3 ms\nreached 203.0.113.9 in 6 hops\n"), "{text}");
        assert!(!text.contains(" 7  "), "stops at the first hop that answers: {text}");
        let calls = f.calls.lock().unwrap();
        assert_eq!(calls.len(), 10, "two batches of five");
        assert!(calls.iter().all(|c| c[..6] == ["-4", "-n", "-c", "1", "-W", "1"] && c[6] == "-t" && c[8] == "--" && c[9] == "203.0.113.9"));
        assert_eq!(parse_hop("From 10.0.0.1 icmp_seq=1 Destination Host Unreachable\n"), Hop::Unreachable("10.0.0.1".into(), "Destination Host Unreachable".into()));
        assert_eq!(parse_hop("From fe80::1%usb0 icmp_seq=1 Time exceeded: Hop limit\n"), Hop::Router("fe80::1%usb0".into()));
        assert_eq!(parse_hop("64 bytes from 2001:db8::1: icmp_seq=1 ttl=60 time=9.1 ms"), Hop::Reached("2001:db8::1".into(), "9.1 ms".into()));
        // nothing answers: 20 stars and a failure
        let none = Fake::default();
        let mut out = Out::new(Vec::new());
        let r = trace(&req, &Opts::default(), &none, &mut out);
        let text = out_text(out, r);
        assert_eq!(text.matches("  *\n").count(), MAX_HOPS as usize, "{text}");
        assert!(text.ends_with("\u{1e}fail: 203.0.113.9 not reached within 20 hops\n"));
    }

    fn tmp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rweb-diag-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("net")).unwrap();
        d
    }

    #[test]
    fn default_routes_from_proc() {
        let d = tmp("routes");
        std::fs::write(
            d.join("net/route"),
            "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\nwlan0\t00002A0A\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\nenx1\t00000000\t0102A8C0\t0003\t0\t0\t200\t00000000\t0\t0\t0\nusb0\t00000000\t0100370A\t0003\t0\t0\t100\t00000000\t0\t0\t0\n",
        )
        .unwrap();
        assert_eq!(default_v4(&d), Some(Route { dev: "usb0".into(), gateway: Some("10.55.0.1".parse().unwrap()), metric: 100 }));
        let z = "0".repeat(32);
        std::fs::write(
            d.join("net/ipv6_route"),
            format!("{z} 00 {z} 00 {z} ffffffff 00000001 00000000 00200200 lo\n{z} 00 {z} 00 fe800000000000000000000000000001 00000400 00000001 00000000 00000003 usb0\nfd000000000000000000000000000000 40 {z} 00 {z} 00000100 00000001 00000000 00000001 wlan0\n"),
        )
        .unwrap();
        assert_eq!(default_v6(&d), Some(Route { dev: "usb0".into(), gateway: Some("fe80::1".parse().unwrap()), metric: 1024 }));
        std::fs::write(d.join("net/route"), "Iface\tDestination\n").unwrap();
        std::fs::write(d.join("net/ipv6_route"), "").unwrap();
        assert_eq!((default_v4(&d), default_v6(&d)), (None, None));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn urls_and_http_check() {
        assert_eq!(Url::parse("http://connectivitycheck.gstatic.com/generate_204").unwrap(), Url { host: "connectivitycheck.gstatic.com".into(), port: 80, path: "/generate_204".into() });
        assert_eq!(Url::parse("http://127.0.0.1:8080").unwrap().port, 8080);
        assert!(Url::parse("https://x/").is_err() && Url::parse("http://-x/").is_err() && Url::parse("http://x/a b").is_err());
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let srv = std::thread::spawn(move || {
            let (mut c, _) = l.accept().unwrap();
            let mut got = Vec::new();
            let mut b = [0u8; 512];
            while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                let n = c.read(&mut b).unwrap();
                if n == 0 {
                    break;
                }
                got.extend_from_slice(&b[..n]);
            }
            c.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\n\r\n").unwrap();
            String::from_utf8_lossy(&got).into_owned()
        });
        let (code, _) = http_get(&Url::parse(&format!("http://127.0.0.1:{port}/generate_204")).unwrap()).unwrap();
        assert_eq!(code, 204);
        let reqtext = srv.join().unwrap();
        assert!(reqtext.starts_with("GET /generate_204 HTTP/1.1\r\nHost: 127.0.0.1\r\n"), "{reqtext}");
    }

    #[test]
    fn check_internet_with_fixed_targets() {
        let d = tmp("check");
        std::fs::write(d.join("net/route"), "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\nusb0\t00000000\t0100370A\t0003\t0\t0\t100\t00000000\n").unwrap();
        std::fs::write(d.join("net/ipv6_route"), "").unwrap();
        let dns = crate::dns::tests::fake_server(vec![("example.com", crate::dns::A, crate::dns::tests::answer_a("example.com", [93, 184, 215, 14]))]);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut c, _)) = l.accept() {
                let mut b = [0u8; 512];
                let _ = c.read(&mut b);
                let _ = c.write_all(b"HTTP/1.1 204 No Content\r\n\r\n");
            }
        });
        std::fs::write(d.join("resolv.conf"), "# none usable\nnameserver fe80::1%usb0\n").unwrap();
        let o = Opts { proc_root: d.clone(), dns, resolv: d.join("resolv.conf"), http: format!("http://127.0.0.1:{port}/generate_204"), ..Opts::default() };
        let f = Fake {
            by_dest: HashMap::from([
                ("10.55.0.1".to_string(), (false, String::new())),
                ("1.1.1.1".to_string(), (true, "64 bytes from 1.1.1.1: icmp_seq=1 ttl=57 time=12.3 ms\n".to_string())),
            ]),
            ..Default::default()
        };
        let mut out = Out::new(Vec::new());
        let r = check(Family::Auto, &o, &f, &mut out);
        let text = out_text(out, r);
        for want in [
            "OK   default route: via 10.55.0.1 dev usb0\n",
            "WARN IPv6 default route: none",
            "WARN gateway: 10.55.0.1 does not answer ping",
            "OK   internet by address: 1.1.1.1 answers (12.3 ms)\n",
            "OK   router's DNS: 127.0.0.1 resolves example.com to 93.184.215.14",
            "WARN uplink's DNS: no nameserver in",
            "OK   HTTP: 204 from 127.0.0.1",
            "The internet works.\n\u{1e}ok\n",
        ] {
            assert!(text.contains(want), "{want:?} in:\n{text}");
        }
        // the typed host is never a target: only the fixed ones were pinged
        assert!(f.calls.lock().unwrap().iter().all(|c| ["10.55.0.1", "1.1.1.1"].contains(&c.last().unwrap().as_str())));
        // no route at all: FAIL, and the verdict names it
        std::fs::write(d.join("net/route"), "Iface\n").unwrap();
        let mut out = Out::new(Vec::new());
        let r = check(Family::V4, &Opts { http: "http://127.0.0.1:1/".into(), ..o.clone() }, &f, &mut out);
        let text = out_text(out, r);
        assert!(text.contains("FAIL default route: none") && text.contains("\u{1e}fail: the internet check failed: default route: none"), "{text}");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The real runner against a stand-in program: lines streamed, the deadline enforced.
    #[test]
    fn real_runner_streams_and_kills_at_the_deadline() {
        let d = tmp("runner");
        let script = d.join("fakeping");
        std::fs::write(&script, "#!/bin/sh\necho \"args: $*\"\necho oops >&2\nexec sleep 5\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let p = Ping { path: script };
        let mut lines = Vec::new();
        let t0 = Instant::now();
        // 2 s: macOS checks a new script for about 0.3 s before its first run, more under load
        let ok = p.run(&s(&["-n", "--", "192.0.2.1"]), Duration::from_secs(2), &mut |l| lines.push(l.to_string()));
        assert!(!ok && t0.elapsed() < Duration::from_secs(4), "killed at the deadline");
        assert!(lines.contains(&"args: -n -- 192.0.2.1".to_string()) && lines.contains(&"oops".to_string()) , "{lines:?}");
        assert!(lines.last().unwrap().starts_with("(stopped after"));
        let missing = Ping { path: d.join("nope") };
        let mut lines = Vec::new();
        assert!(!missing.run(&[], Duration::from_secs(1), &mut |l| lines.push(l.to_string())));
        assert!(lines[0].contains("nope"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
