//! What address to publish. IPv4: the public address as an HTTPS echo service sees it (the
//! router sits behind at least one NAT, so its own WAN address is private); the configured
//! services are tried in order, the first valid answer wins. IPv6: no NAT, so the active WAN's
//! first global address from wand's state file.

use crate::http::{Http, Request, clip};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::path::Path;

/// The body of an echo service: a bare address ("203.0.113.7\n") or Cloudflare's
/// /cdn-cgi/trace (`key=value` lines, the address in `ip=`).
pub fn parse_v4(body: &str) -> Option<Ipv4Addr> {
    let text = match body.lines().find_map(|l| l.trim().strip_prefix("ip=")) {
        Some(ip) => ip.trim(),
        None => body.trim(),
    };
    text.parse::<Ipv4Addr>().ok()
}

/// An address worth publishing: not private, loopback, CGNAT (100.64/10), link-local,
/// multicast, broadcast, unspecified or reserved (240/4). Documentation ranges are allowed
/// (the tests use them).
pub fn public_v4(a: Ipv4Addr) -> bool {
    let o = a.octets();
    !(a.is_private()
        || a.is_loopback()
        || a.is_link_local()
        || a.is_multicast()
        || a.is_broadcast()
        || a.is_unspecified()
        || o[0] == 0
        || o[0] >= 240
        || (o[0] == 100 && (o[1] & 0xc0) == 64))
}

/// Global unicast (2000::/3).
pub fn global_v6(a: Ipv6Addr) -> bool {
    (a.segments()[0] & 0xe000) == 0x2000
}

/// Ok((address, the service that said it)) or why none worked (each service's reason).
pub fn ipv4(http: &mut dyn Http, services: &[String]) -> Result<(Ipv4Addr, String), String> {
    let mut why = Vec::new();
    for s in services {
        let name = crate::url::redact(s);
        let mut r = Request::get(s.clone());
        r.limit = 4096;
        r.ipv4_only = true;
        match http.send(&r) {
            Ok(rep) if rep.status == 200 => match parse_v4(&rep.body) {
                Some(a) if public_v4(a) => return Ok((a, name)),
                Some(a) => why.push(format!("{name}: answered {a}, not a public address")),
                None => why.push(format!("{name}: no IPv4 address in the answer ({})", clip(&rep.body, 40))),
            },
            Ok(rep) => why.push(format!("{name}: HTTP {}", rep.status)),
            Err(e) => why.push(format!("{name}: {e}")),
        }
    }
    Err(clip(&why.join("; "), 300))
}

/// The active WAN's first global IPv6 address from wand's state.json.
pub fn ipv6_from_wand(path: &Path) -> Result<Ipv6Addr, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("wand state {}: {e}", path.display()))?;
    ipv6_from_wand_text(&text)
}

pub fn ipv6_from_wand_text(text: &str) -> Result<Ipv6Addr, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| format!("wand state: {}", clip(&e.to_string(), 80)))?;
    let active = v.get("active").and_then(|a| a.as_str()).ok_or("no active WAN (wand)")?;
    let wans = v.get("wans").and_then(|w| w.as_array()).ok_or("wand state has no WANs")?;
    let wan = wans
        .iter()
        .find(|w| w.get("name").and_then(|n| n.as_str()) == Some(active))
        .ok_or("the active WAN is not in wand's state")?;
    let addrs = wan.pointer("/ipv6/addresses").and_then(|a| a.as_array());
    for a in addrs.into_iter().flatten() {
        let Some(s) = a.as_str() else { continue };
        let ip = s.split('/').next().unwrap_or("");
        if let Ok(ip) = ip.parse::<Ipv6Addr>() {
            if global_v6(ip) {
                return Ok(ip);
            }
        }
    }
    Err("no global IPv6 address on the WAN".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::Method;
    use crate::http::fake::Fake;

    #[test]
    fn parsing() {
        assert_eq!(parse_v4("203.0.113.7\n"), Some(Ipv4Addr::new(203, 0, 113, 7)));
        assert_eq!(parse_v4("  198.51.100.2  "), Some(Ipv4Addr::new(198, 51, 100, 2)));
        let trace = "fl=123\nh=www.cloudflare.com\nip=203.0.113.9\nts=1.2\nvisit_scheme=https\n";
        assert_eq!(parse_v4(trace), Some(Ipv4Addr::new(203, 0, 113, 9)));
        assert_eq!(parse_v4("ip=2001:db8::1\n"), None);
        assert_eq!(parse_v4("<html>nope</html>"), None);
        assert_eq!(parse_v4("1.2.3.4 5.6.7.8"), None);
    }

    #[test]
    fn public_ranges() {
        for a in ["10.1.2.3", "172.16.0.1", "192.168.1.1", "127.0.0.1", "169.254.1.1", "100.64.0.1", "100.127.255.255", "224.0.0.1", "255.255.255.255", "0.0.0.0", "0.1.2.3", "240.0.0.1"] {
            assert!(!public_v4(a.parse().unwrap()), "{a}");
        }
        for a in ["8.8.8.8", "203.0.113.7", "100.63.0.1", "100.128.0.1", "1.1.1.1"] {
            assert!(public_v4(a.parse().unwrap()), "{a}");
        }
        assert!(global_v6("2001:db8::5".parse().unwrap()));
        assert!(!global_v6("fd00::1".parse().unwrap()));
        assert!(!global_v6("fe80::1".parse().unwrap()));
    }

    #[test]
    fn tries_services_in_order() {
        let mut f = Fake::default();
        f.on(Method::Get, "https://a.example", 200, "10.0.0.5\n")
            .on(Method::Get, "https://b.example", 503, "busy")
            .fail(Method::Get, "https://c.example", "timeout")
            .on(Method::Get, "https://d.example/cdn-cgi/trace", 200, "ip=203.0.113.20\n");
        let list: Vec<String> = ["https://a.example/?k=SECRET", "https://b.example/", "https://c.example/", "https://d.example/cdn-cgi/trace"].iter().map(|s| s.to_string()).collect();
        let (a, src) = ipv4(&mut f, &list).unwrap();
        assert_eq!(a, Ipv4Addr::new(203, 0, 113, 20));
        assert_eq!(src, "https://d.example/cdn-cgi/trace");
        assert_eq!(f.sent.len(), 4);
        assert!(f.sent.iter().all(|r| r.ipv4_only && r.limit == 4096));
        let e = ipv4(&mut f, &list[..3]).unwrap_err();
        assert!(e.contains("not a public address") && e.contains("HTTP 503") && e.contains("timeout"), "{e}");
        assert!(!e.contains("SECRET"), "{e}");
    }

    #[test]
    fn ipv6_from_wand_state() {
        let st = r#"{"pid":1,"uptime_s":5,"active":"server","pending":false,"wans":[
            {"name":"eth","interface":"enx1","ipv6":{"addresses":["2001:db8:9::1/64"]}},
            {"name":"server","interface":"usb0","ipv6":{"addresses":["fd00::5/64","2001:db8::5/64"]}}],"time":{}}"#;
        assert_eq!(ipv6_from_wand_text(st).unwrap(), "2001:db8::5".parse::<Ipv6Addr>().unwrap());
        let none = st.replace("\"2001:db8::5/64\"", "\"fe80::5/64\"");
        assert_eq!(ipv6_from_wand_text(&none).unwrap_err(), "no global IPv6 address on the WAN");
        let inactive = st.replace("\"active\":\"server\"", "\"active\":null");
        assert!(ipv6_from_wand_text(&inactive).unwrap_err().contains("no active WAN"));
        assert!(ipv6_from_wand(Path::new("/nonexistent/state.json")).unwrap_err().contains("wand state"));
    }
}
