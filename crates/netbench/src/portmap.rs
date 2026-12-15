//! Port-mapping test clients for upnpd's board test (no natpmpc/upnpc on the board). Own,
//! minimal encoders (the tool must not depend on what it tests):
//!
//!   netbench natpmp GW addr [--src ADDR]                                  NAT-PMP external address
//!   netbench natpmp GW map tcp|udp INT [EXT] [LIFETIME] [--src ADDR]      NAT-PMP mapping (lifetime 0 = delete)
//!   netbench pcp GW map tcp|udp INT [EXT] [LIFETIME] [--src ADDR] [--client IP] [--third-party IP]
//!                 [--nonce N] [--prefer-failure]                         PCP MAP
//!   netbench pmp-flood GW COUNT [--src ADDR]                              COUNT NAT-PMP requests at once: how many are answered
//!   netbench ssdp-search ST [--src ADDR] [--to ADDR] [--timeout MS]      M-SEARCH (multicast, or unicast with --to)
//!   netbench upnp-call HOST:PORT ACTION [NAME=VALUE ...] [--service URN] [--path P]
//!                                                                         one SOAP action
//!
//! Exit status: 0 success, 3 the server answered with an error, 1 no answer / local error, 2 usage.

use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream, UdpSocket};
use std::time::{Duration, Instant};

fn opt<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

/// Positional arguments (options and their values removed).
fn positional(args: &[String]) -> Vec<&str> {
    let with_value = ["--src", "--client", "--third-party", "--nonce", "--to", "--timeout", "--service", "--path"];
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        if with_value.contains(&args[i].as_str()) {
            i += 2;
        } else if args[i].starts_with("--") {
            i += 1;
        } else {
            out.push(args[i].as_str());
            i += 1;
        }
    }
    out
}

fn bad(msg: &str) -> i32 {
    eprintln!("netbench: {msg}");
    2
}

fn udp(src: Option<&str>, timeout: Duration) -> std::io::Result<UdpSocket> {
    let ip: Ipv4Addr = src.and_then(|s| s.parse().ok()).unwrap_or(Ipv4Addr::UNSPECIFIED);
    let s = UdpSocket::bind(SocketAddrV4::new(ip, 0))?;
    s.set_read_timeout(Some(timeout))?;
    Ok(s)
}

fn exchange(sock: &UdpSocket, to: SocketAddr, req: &[u8]) -> Option<Vec<u8>> {
    sock.send_to(req, to).ok()?;
    let mut buf = [0u8; 1200];
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        match sock.recv_from(&mut buf) {
            Ok((n, from)) if from == to => return Some(buf[..n].to_vec()),
            Ok(_) => continue,
            Err(_) => return None,
        }
    }
    None
}

fn be16(b: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([b[i], b[i + 1]])
}
fn be32(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

fn gateway(s: &str) -> Option<SocketAddr> {
    s.parse::<Ipv4Addr>().ok().map(|ip| SocketAddr::new(IpAddr::V4(ip), 5351)).or_else(|| s.parse().ok())
}

fn proto(s: &str) -> Option<(u8, u8)> {
    match s {
        "udp" => Some((1, 17)),
        "tcp" => Some((2, 6)),
        _ => None,
    }
}

pub fn run_natpmp(args: &[String]) -> i32 {
    let p = positional(args);
    let Some(gw) = p.first().and_then(|g| gateway(g)) else { return bad("natpmp GATEWAY addr|map ...") };
    let sock = match udp(opt(args, "--src"), Duration::from_secs(2)) {
        Ok(s) => s,
        Err(e) => return bad(&e.to_string()),
    };
    let req: Vec<u8> = match p.get(1).copied() {
        Some("addr") => vec![0, 0],
        Some("map") => {
            let Some((op, _)) = p.get(2).and_then(|s| proto(s)) else { return bad("natpmp map tcp|udp INT [EXT] [LIFETIME]") };
            let num = |i: usize, d: u32| p.get(i).and_then(|s| s.parse::<u32>().ok()).unwrap_or(d);
            let mut v = vec![0, op, 0, 0];
            v.extend_from_slice(&(num(3, 0) as u16).to_be_bytes());
            v.extend_from_slice(&(num(4, num(3, 0)) as u16).to_be_bytes());
            v.extend_from_slice(&num(5, 3600).to_be_bytes());
            v
        }
        _ => return bad("natpmp GATEWAY addr|map ..."),
    };
    let Some(r) = exchange(&sock, gw, &req) else {
        println!("natpmp: no answer");
        return 1;
    };
    if r.len() < 8 || r[0] != 0 || r[1] != 128 + req[1] {
        println!("natpmp: bad answer {r:02x?}");
        return 1;
    }
    let result = be16(&r, 2);
    match req[1] {
        0 if r.len() >= 12 => println!("natpmp: result {result} epoch {} external {}", be32(&r, 4), Ipv4Addr::new(r[8], r[9], r[10], r[11])),
        1 | 2 if r.len() >= 16 => println!("natpmp: result {result} epoch {} internal {} external {} lifetime {}", be32(&r, 4), be16(&r, 8), be16(&r, 10), be32(&r, 12)),
        _ => println!("natpmp: result {result} epoch {}", be32(&r, 4)),
    }
    if result == 0 { 0 } else { 3 }
}

const PCP_RESULTS: [&str; 14] = [
    "SUCCESS",
    "UNSUPP_VERSION",
    "NOT_AUTHORIZED",
    "MALFORMED_REQUEST",
    "UNSUPP_OPCODE",
    "UNSUPP_OPTION",
    "MALFORMED_OPTION",
    "NETWORK_FAILURE",
    "NO_RESOURCES",
    "UNSUPP_PROTOCOL",
    "USER_EX_QUOTA",
    "CANNOT_PROVIDE_EXTERNAL",
    "ADDRESS_MISMATCH",
    "EXCESSIVE_REMOTE_PEERS",
];

pub fn run_pcp(args: &[String]) -> i32 {
    let p = positional(args);
    let usage = "pcp GATEWAY map tcp|udp INT [EXT] [LIFETIME] [--client IP] [--third-party IP] [--nonce N] [--prefer-failure]";
    let Some(gw) = p.first().and_then(|g| gateway(g)) else { return bad(usage) };
    if p.get(1) != Some(&"map") {
        return bad(usage);
    }
    let Some((_, ipproto)) = p.get(2).and_then(|s| proto(s)) else { return bad(usage) };
    let num = |i: usize, d: u32| p.get(i).and_then(|s| s.parse::<u32>().ok()).unwrap_or(d);
    let src = opt(args, "--src");
    let sock = match udp(src, Duration::from_secs(2)) {
        Ok(s) => s,
        Err(e) => return bad(&e.to_string()),
    };
    // the client address field: --client, else the source address
    let client: Ipv4Addr = match opt(args, "--client").or(src).and_then(|s| s.parse().ok()) {
        Some(c) => c,
        None => match sock.local_addr() {
            Ok(SocketAddr::V4(a)) if !a.ip().is_unspecified() => *a.ip(),
            _ => return bad("pcp needs --src ADDR or --client IP"),
        },
    };
    let nonce: u8 = opt(args, "--nonce").and_then(|n| n.parse().ok()).unwrap_or(0x5a);
    let mut v = vec![2, 1, 0, 0];
    v.extend_from_slice(&num(5, 3600).to_be_bytes());
    v.extend_from_slice(&client.to_ipv6_mapped().octets());
    v.extend_from_slice(&[nonce; 12]);
    v.extend_from_slice(&[ipproto, 0, 0, 0]);
    v.extend_from_slice(&(num(3, 0) as u16).to_be_bytes());
    v.extend_from_slice(&(num(4, num(3, 0)) as u16).to_be_bytes());
    v.extend_from_slice(&[0u8; 16]);
    if let Some(tp) = opt(args, "--third-party").and_then(|s| s.parse::<Ipv4Addr>().ok()) {
        v.extend_from_slice(&[1, 0, 0, 16]);
        v.extend_from_slice(&tp.to_ipv6_mapped().octets());
    }
    if flag(args, "--prefer-failure") {
        v.extend_from_slice(&[2, 0, 0, 0]);
    }
    let Some(r) = exchange(&sock, gw, &v) else {
        println!("pcp: no answer");
        return 1;
    };
    if r.len() < 24 || r[0] != 2 || r[1] != 0x81 {
        println!("pcp: bad answer {r:02x?}");
        return 1;
    }
    let result = r[3];
    let name = PCP_RESULTS.get(usize::from(result)).copied().unwrap_or("?");
    if r.len() >= 60 {
        let ext = std::net::Ipv6Addr::from(<[u8; 16]>::try_from(&r[44..60]).unwrap_or([0; 16]));
        let ext = ext.to_ipv4_mapped().map(|a| a.to_string()).unwrap_or_else(|| ext.to_string());
        println!("pcp: result {result} ({name}) lifetime {} epoch {} external {ext}:{}", be32(&r, 4), be32(&r, 8), be16(&r, 42));
    } else {
        println!("pcp: result {result} ({name}) lifetime {} epoch {}", be32(&r, 4), be32(&r, 8));
    }
    if result == 0 { 0 } else { 3 }
}

pub fn run_flood(args: &[String]) -> i32 {
    let p = positional(args);
    let (Some(gw), Some(count)) = (p.first().and_then(|g| gateway(g)), p.get(1).and_then(|c| c.parse::<u32>().ok())) else {
        return bad("pmp-flood GATEWAY COUNT [--src ADDR]");
    };
    let sock = match udp(opt(args, "--src"), Duration::from_millis(500)) {
        Ok(s) => s,
        Err(e) => return bad(&e.to_string()),
    };
    for _ in 0..count {
        let _ = sock.send_to(&[0, 0], gw);
    }
    let mut answered = 0;
    let mut buf = [0u8; 64];
    while let Ok((n, from)) = sock.recv_from(&mut buf) {
        if from == gw && n >= 12 && buf[1] == 128 {
            answered += 1;
        }
    }
    println!("pmp-flood: {count} sent, {answered} answered");
    0
}

pub fn run_ssdp_search(args: &[String]) -> i32 {
    let p = positional(args);
    let Some(st) = p.first() else { return bad("ssdp-search ST [--src ADDR] [--to ADDR] [--timeout MS]") };
    let ms: u64 = opt(args, "--timeout").and_then(|t| t.parse().ok()).unwrap_or(2500);
    let sock = match udp(opt(args, "--src"), Duration::from_millis(200)) {
        Ok(s) => s,
        Err(e) => return bad(&e.to_string()),
    };
    let to: SocketAddr = match opt(args, "--to") {
        Some(t) => match t.parse::<Ipv4Addr>() {
            Ok(ip) => SocketAddr::new(IpAddr::V4(ip), 1900),
            Err(_) => return bad("--to ADDR"),
        },
        None => SocketAddr::new(IpAddr::V4(Ipv4Addr::new(239, 255, 255, 250)), 1900),
    };
    let mx = if opt(args, "--to").is_some() { String::new() } else { "MX: 1\r\n".into() };
    let req = format!("M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nMAN: \"ssdp:discover\"\r\n{mx}ST: {st}\r\n\r\n");
    if let Err(e) = sock.send_to(req.as_bytes(), to) {
        println!("ssdp-search: send: {e}");
        return 1;
    }
    let mut n = 0;
    let mut buf = [0u8; 2048];
    let deadline = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < deadline {
        let Ok((len, from)) = sock.recv_from(&mut buf) else { continue };
        let text = String::from_utf8_lossy(&buf[..len]);
        if !text.starts_with("HTTP/1.1 200") {
            continue;
        }
        let h = |name: &str| {
            text.lines().find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string())).unwrap_or_default()
        };
        println!("from {from}: ST {} | USN {} | LOCATION {}", h("ST"), h("USN"), h("LOCATION"));
        n += 1;
    }
    println!("ssdp-search: {n} answer(s)");
    if n > 0 { 0 } else { 1 }
}

/// Text of the first element named `local` (any prefix) in `xml`.
fn element<'a>(xml: &'a str, local: &str) -> Option<&'a str> {
    let mut rest = xml;
    while let Some(i) = rest.find('<') {
        rest = &rest[i + 1..];
        let end = rest.find(['>', ' ', '/'])?;
        let name = &rest[..end];
        if name.rsplit(':').next() == Some(local) {
            let body = &rest[rest.find('>')? + 1..];
            return Some(&body[..body.find('<')?]);
        }
    }
    None
}

pub fn run_upnp_call(args: &[String]) -> i32 {
    let p = positional(args);
    let usage = "upnp-call HOST:PORT ACTION [NAME=VALUE ...] [--service URN] [--path P]";
    let (Some(host), Some(action)) = (p.first(), p.get(1)) else { return bad(usage) };
    let Ok(addr) = host.parse::<SocketAddrV4>() else { return bad(usage) };
    let service = opt(args, "--service").unwrap_or("urn:schemas-upnp-org:service:WANIPConnection:1");
    let path = opt(args, "--path").unwrap_or("/ctl/IPConn");
    let mut body = format!(
        "<?xml version=\"1.0\"?>\r\n<s:Envelope xmlns:s=\"http://schemas.xmlsoap.org/soap/envelope/\" s:encodingStyle=\"http://schemas.xmlsoap.org/soap/encoding/\"><s:Body><u:{action} xmlns:u=\"{service}\">"
    );
    let mut names = Vec::new();
    for kv in &p[2..] {
        let Some((k, v)) = kv.split_once('=') else { return bad(usage) };
        let v = v.replace('&', "&amp;").replace('<', "&lt;");
        body.push_str(&format!("<{k}>{v}</{k}>"));
        names.push(k);
    }
    body.push_str(&format!("</u:{action}></s:Body></s:Envelope>\r\n"));
    let req = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}\r\nContent-Type: text/xml; charset=\"utf-8\"\r\nSOAPAction: \"{service}#{action}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    // the source address is the one the routing picks (std has no bind-before-connect)
    let mut s = match TcpStream::connect_timeout(&SocketAddr::V4(addr), Duration::from_secs(3)) {
        Ok(s) => s,
        Err(e) => {
            println!("upnp-call: connect {addr}: {e}");
            return 1;
        }
    };
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    if let Err(e) = s.write_all(req.as_bytes()) {
        println!("upnp-call: send: {e}");
        return 1;
    }
    let mut resp = Vec::new();
    let _ = s.take(256 * 1024).read_to_end(&mut resp);
    let text = String::from_utf8_lossy(&resp);
    let status: u16 = text.get(9..12).and_then(|c| c.parse().ok()).unwrap_or(0);
    if status == 200 {
        let resp_tag = format!("{action}Response");
        let inner = text.find(&resp_tag).map(|i| &text[i..]).unwrap_or("");
        let mut out = vec!["200".to_string()];
        let mut rest = inner;
        // the output arguments: every simple element inside the response element
        while let Some(i) = rest.find("<New") {
            rest = &rest[i + 1..];
            let Some(end) = rest.find('>') else { break };
            let name = rest[..end].trim_end_matches('/').to_string();
            let value = if rest[..end].ends_with('/') { "" } else { rest[end + 1..].split('<').next().unwrap_or("") };
            out.push(format!("{name}={value}"));
        }
        println!("{}", out.join(" "));
        0
    } else if let Some(code) = element(&text, "errorCode") {
        println!("{status} errorCode={code} errorDescription={}", element(&text, "errorDescription").unwrap_or(""));
        3
    } else {
        println!("{status} {}", text.lines().next().unwrap_or("(no answer)"));
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argument_handling() {
        let a: Vec<String> = ["10.42.0.1", "map", "tcp", "8080", "--src", "10.42.0.105", "--prefer-failure", "9000"].iter().map(|s| s.to_string()).collect();
        assert_eq!(positional(&a), vec!["10.42.0.1", "map", "tcp", "8080", "9000"]);
        assert_eq!(opt(&a, "--src"), Some("10.42.0.105"));
        assert!(flag(&a, "--prefer-failure"));
        assert_eq!(gateway("10.42.0.1"), Some("10.42.0.1:5351".parse().unwrap()));
        assert_eq!(element("<s:Fault><detail><UPnPError><errorCode>718</errorCode></UPnPError>", "errorCode"), Some("718"));
        assert_eq!(element("<a/>", "errorCode"), None);
    }
}
