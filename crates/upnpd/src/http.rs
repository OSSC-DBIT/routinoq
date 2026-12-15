//! The small HTTP/1.1 server side for UPnP: an incremental request parser with hard limits, the
//! routing (description documents, SOAP control), and responses. One request per connection
//! (`Connection: close`). Pure; the daemon owns the sockets and the timeouts.
//!
//! Requests whose Host header is not the router's LAN address are refused (DNS rebinding: a web
//! page whose name resolves to 10.42.0.1 could otherwise set the SOAPAction header itself).

use crate::desc::{self, Svc};
use crate::igd;
use crate::mapping::Service;
use crate::soap;
use std::net::Ipv4Addr;

pub const MAX_HEAD: usize = 4096;
pub const MAX_BODY: usize = 16 * 1024;
pub const MAX_HEADERS: usize = 32;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Request {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Parse {
    /// need more bytes; `expect_continue`: the headers are complete and the client waits for
    /// "100 Continue" before sending the body
    Incomplete { expect_continue: bool },
    Done(Request),
    /// answer with this status and close
    Error(u16),
}

fn find_end(buf: &[u8]) -> Option<(usize, usize)> {
    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
        return Some((i, i + 4));
    }
    buf.windows(2).position(|w| w == b"\n\n").map(|i| (i, i + 2))
}

pub fn parse(buf: &[u8]) -> Parse {
    let Some((head_end, body_start)) = find_end(buf) else {
        return if buf.len() > MAX_HEAD { Parse::Error(431) } else { Parse::Incomplete { expect_continue: false } };
    };
    if head_end > MAX_HEAD {
        return Parse::Error(431);
    }
    let Ok(head) = std::str::from_utf8(&buf[..head_end]) else { return Parse::Error(400) };
    let mut lines = head.split('\n').map(|l| l.trim_end_matches('\r'));
    let first = lines.next().unwrap_or("");
    let parts: Vec<&str> = first.split(' ').collect();
    let [method, path, version] = parts[..] else { return Parse::Error(400) };
    if !version.starts_with("HTTP/1.") || method.is_empty() || !method.bytes().all(|b| b.is_ascii_uppercase()) || !path.starts_with('/') {
        return Parse::Error(400);
    }
    let mut headers = Vec::new();
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { return Parse::Error(400) };
        if k.is_empty() || k.contains(' ') {
            return Parse::Error(400);
        }
        headers.push((k.to_string(), v.trim().to_string()));
        if headers.len() > MAX_HEADERS {
            return Parse::Error(431);
        }
    }
    let mut r = Request { method: method.into(), path: path.into(), headers, body: Vec::new() };
    if r.header("Transfer-Encoding").is_some() {
        return Parse::Error(501);
    }
    let len = match r.header("Content-Length") {
        Some(v) => match v.parse::<usize>() {
            Ok(n) => n,
            Err(_) => return Parse::Error(400),
        },
        None if r.method == "POST" => return Parse::Error(411),
        None => 0,
    };
    if len > MAX_BODY {
        return Parse::Error(413);
    }
    let have = buf.len() - body_start;
    if have < len {
        let expect = r.header("Expect").is_some_and(|e| e.eq_ignore_ascii_case("100-continue"));
        return Parse::Incomplete { expect_continue: expect };
    }
    r.body = buf[body_start..body_start + len].to_vec();
    Parse::Done(r)
}

pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        411 => "Length Required",
        413 => "Payload Too Large",
        415 => "Unsupported Media Type",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

pub fn response(status: u16, body: &str, head_only: bool) -> Vec<u8> {
    let mut r = format!("HTTP/1.1 {status} {}\r\nServer: {}\r\nConnection: close\r\nContent-Length: {}\r\n", reason(status), crate::ssdp::server_header(), body.len());
    if !body.is_empty() {
        r.push_str("Content-Type: text/xml; charset=\"utf-8\"\r\n");
    }
    if status == 405 {
        r.push_str("Allow: GET, HEAD, POST\r\n");
    }
    // UPnP control responses carry EXT
    r.push_str("EXT:\r\n\r\n");
    let mut v = r.into_bytes();
    if !head_only {
        v.extend_from_slice(body.as_bytes());
    }
    v
}

pub fn status_only(status: u16) -> Vec<u8> {
    response(status, "", false)
}

/// Is the Host header (if any) the LAN address, with or without our port?
pub fn host_ok(h: Option<&str>, lan: Ipv4Addr, port: u16) -> bool {
    match h.map(str::trim) {
        None => true,
        Some(h) => {
            let ip = lan.to_string();
            h == ip || h == format!("{ip}:{port}")
        }
    }
}

/// Answer one request. `log` receives a line for every change made (mapping added/removed).
pub fn handle(req: &Request, lan: Ipv4Addr, port: u16, svc: &mut Service, c: &igd::Ctx, log: &mut Vec<String>) -> Vec<u8> {
    if !host_ok(req.header("Host"), lan, port) {
        return status_only(403);
    }
    let head = req.method == "HEAD";
    let path = req.path.split('?').next().unwrap_or("");
    match req.method.as_str() {
        "GET" | "HEAD" => {
            if path == desc::DESC_PATH {
                return response(200, &c.id.description(), head);
            }
            match Svc::by_scpd(path).filter(|s| s.present(c.id.igd)) {
                Some(s) => response(200, &desc::scpd(s, c.id.igd), head),
                None => status_only(404),
            }
        }
        "POST" => {
            let Some(svc_kind) = Svc::by_control(path).filter(|s| s.present(c.id.igd)) else { return status_only(404) };
            if !req.header("Content-Type").is_some_and(|t| t.to_ascii_lowercase().contains("xml")) {
                return status_only(415);
            }
            let Ok(body) = std::str::from_utf8(&req.body) else { return response(500, &soap::fault(402), false) };
            let r = match soap::parse_request(req.header("SOAPAction"), body) {
                Ok(r) => r,
                Err(b) => {
                    log.push(format!("{}: bad SOAP request: {}", c.client, b.why));
                    return response(500, &soap::fault(b.code), false);
                }
            };
            let before = svc.table.len();
            match igd::call(svc, svc_kind, &r, c) {
                Ok(out) => {
                    if r.action.contains("PortMapping") && !r.action.starts_with("Get") {
                        let args: Vec<String> = ["NewProtocol", "NewExternalPort", "NewInternalPort"].iter().filter_map(|a| r.arg(a)).map(String::from).collect();
                        log.push(format!("{}: {} {} ({} mappings, was {before})", c.client, r.action, args.join(" "), svc.table.len()));
                    }
                    response(200, &soap::response(&r.service, &r.action, &out), false)
                }
                Err(code) => {
                    if !r.action.starts_with("Get") {
                        log.push(format!("{}: {} refused: {code} {}", c.client, r.action, soap::error_text(code)));
                    }
                    response(500, &soap::fault(code), false)
                }
            }
        }
        // no GENA eventing (eventSubURL is empty in the description)
        "SUBSCRIBE" | "UNSUBSCRIBE" => status_only(501),
        _ => status_only(405),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desc::Identity;
    use crate::igd::LinkInfo;
    use crate::mapping::tests::{A, service};
    use crate::mapping::{Limits, Proto};
    use crate::soap::tests::{SVC1, miniupnpc_add};

    const LAN: Ipv4Addr = Ipv4Addr::new(10, 42, 0, 1);

    fn ctx(id: &Identity) -> igd::Ctx<'_> {
        igd::Ctx { client: A, ext_ip: Some(Ipv4Addr::new(10, 55, 0, 23)), now: 0, uptime: 1, id, link: LinkInfo::default() }
    }

    fn post(body: &str, action: &str) -> Vec<u8> {
        format!(
            "POST /ctl/IPConn HTTP/1.1\r\nHost: 10.42.0.1:5000\r\nUser-Agent: Debian/13 UPnP/1.1 MiniUPnPc/2.2.8\r\nContent-Length: {}\r\n\
             Content-Type: text/xml\r\nSOAPAction: \"{SVC1}#{action}\"\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .into_bytes()
    }

    fn done(b: &[u8]) -> Request {
        match parse(b) {
            Parse::Done(r) => r,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn incremental_parsing_and_limits() {
        let raw = post(&miniupnpc_add(5000, 5000, "10.42.0.105", "TCP"), "AddPortMapping");
        for cut in [0, 10, 60, raw.len() - 1] {
            assert_eq!(parse(&raw[..cut]), Parse::Incomplete { expect_continue: false }, "cut at {cut}");
        }
        let r = done(&raw);
        assert_eq!((r.method.as_str(), r.path.as_str()), ("POST", "/ctl/IPConn"));
        assert_eq!(r.header("soapaction"), Some(&*format!("\"{SVC1}#AddPortMapping\"")));
        assert_eq!(r.body.len(), miniupnpc_add(5000, 5000, "10.42.0.105", "TCP").len());
        let expect = b"POST /ctl/IPConn HTTP/1.1\r\nContent-Length: 10\r\nExpect: 100-continue\r\n\r\n";
        assert_eq!(parse(expect), Parse::Incomplete { expect_continue: true });
        assert_eq!(parse(b"POST /x HTTP/1.1\r\n\r\n"), Parse::Error(411));
        assert_eq!(parse(b"POST /x HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n"), Parse::Error(501));
        assert_eq!(parse(b"POST /x HTTP/1.1\r\nContent-Length: 99999\r\n\r\n"), Parse::Error(413));
        assert_eq!(parse(b"POST /x HTTP/1.1\r\nContent-Length: -1\r\n\r\n"), Parse::Error(400));
        assert_eq!(parse(b"GET x HTTP/1.1\r\n\r\n"), Parse::Error(400));
        assert_eq!(parse(b"get / HTTP/1.1\r\n\r\n"), Parse::Error(400));
        assert_eq!(parse(b"GET / HTTP/1.1\r\nbad header\r\n\r\n"), Parse::Error(400));
        assert_eq!(parse(&vec![b'a'; MAX_HEAD + 1]), Parse::Error(431));
        assert_eq!(parse(b"GET /rootDesc.xml HTTP/1.0\n\n"), Parse::Done(Request { method: "GET".into(), path: "/rootDesc.xml".into(), headers: vec![], body: vec![] }));
        let mut x = 0xA5A5_5A5Au32;
        for len in 0..500 {
            let v: Vec<u8> = (0..len)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 17;
                    x ^= x << 5;
                    b"GET /\r\n: HTTP1.Content-Length 0123456789"[x as usize % 39]
                })
                .collect();
            let _ = parse(&v);
        }
    }

    fn status(resp: &[u8]) -> u16 {
        std::str::from_utf8(&resp[9..12]).unwrap().parse().unwrap()
    }

    #[test]
    fn routes_requests() {
        let id = Identity::new(1, "seed", "OSSC Router", "http://10.42.0.1/");
        let (mut s, _) = service(Limits::default());
        let c = ctx(&id);
        let mut log = Vec::new();
        let get = |p: &str, host: &str| done(format!("GET {p} HTTP/1.1\r\nHost: {host}\r\n\r\n").as_bytes());
        let r = handle(&get("/rootDesc.xml", "10.42.0.1:5000"), LAN, 5000, &mut s, &c, &mut log);
        assert_eq!(status(&r), 200);
        assert!(String::from_utf8_lossy(&r).contains("InternetGatewayDevice:1"));
        assert_eq!(status(&handle(&get("/WANIPCn.xml", "10.42.0.1:5000"), LAN, 5000, &mut s, &c, &mut log)), 200);
        assert_eq!(status(&handle(&get("/nope", "10.42.0.1"), LAN, 5000, &mut s, &c, &mut log)), 404);
        // DNS rebinding: a foreign Host header
        assert_eq!(status(&handle(&get("/rootDesc.xml", "evil.example:5000"), LAN, 5000, &mut s, &c, &mut log)), 403);
        // SOAP: add a mapping
        let add = done(&post(&miniupnpc_add(5000, 5000, "10.42.0.105", "TCP"), "AddPortMapping"));
        let r = handle(&add, LAN, 5000, &mut s, &c, &mut log);
        assert_eq!(status(&r), 200, "{}", String::from_utf8_lossy(&r));
        assert!(String::from_utf8_lossy(&r).contains("<u:AddPortMappingResponse"));
        assert!(s.table.get(Proto::Tcp, 5000).is_some());
        assert!(log.last().unwrap().contains("AddPortMapping TCP 5000 5000"), "{log:?}");
        // a mapping for another host: a SOAP fault, nothing added
        let other = done(&post(&miniupnpc_add(5001, 5001, "10.42.0.106", "TCP"), "AddPortMapping"));
        let r = handle(&other, LAN, 5000, &mut s, &c, &mut log);
        assert_eq!(status(&r), 500);
        assert!(String::from_utf8_lossy(&r).contains("<errorCode>718</errorCode>"));
        assert!(s.table.get(Proto::Tcp, 5001).is_none());
        // a browser-style form post: no SOAPAction / not XML
        let mut form = add.clone();
        form.headers.retain(|(k, _)| k != "SOAPAction");
        assert!(String::from_utf8_lossy(&handle(&form, LAN, 5000, &mut s, &c, &mut log)).contains("<errorCode>401</errorCode>"));
        let mut plain = add.clone();
        for h in plain.headers.iter_mut().filter(|(k, _)| k == "Content-Type") {
            h.1 = "text/plain".into();
        }
        assert_eq!(status(&handle(&plain, LAN, 5000, &mut s, &c, &mut log)), 415);
        // eventing and other methods
        let sub = done(b"SUBSCRIBE /evt/IPConn HTTP/1.1\r\nHost: 10.42.0.1:5000\r\nCALLBACK: <http://10.42.0.105:1234/>\r\nNT: upnp:event\r\n\r\n");
        assert_eq!(status(&handle(&sub, LAN, 5000, &mut s, &c, &mut log)), 501);
        let del = done(b"DELETE / HTTP/1.1\r\n\r\n");
        assert_eq!(status(&handle(&del, LAN, 5000, &mut s, &c, &mut log)), 405);
        let headreq = done(b"HEAD /rootDesc.xml HTTP/1.1\r\nHost: 10.42.0.1\r\n\r\n");
        let r = handle(&headreq, LAN, 5000, &mut s, &c, &mut log);
        assert!(r.ends_with(b"\r\n\r\n") && status(&r) == 200, "no body for HEAD");
        assert!(host_ok(None, LAN, 5000) && !host_ok(Some("10.42.0.1:80"), LAN, 5000));
    }
}
