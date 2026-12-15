//! SSDP (UPnP discovery) on 239.255.255.250:1900: parsing M-SEARCH requests (tolerant of the
//! header spellings real clients use), the unicast answers, and the NOTIFY alive / byebye
//! announcements. Pure; the daemon owns the sockets.

use crate::desc::Identity;

pub const GROUP: std::net::Ipv4Addr = std::net::Ipv4Addr::new(239, 255, 255, 250);
pub const PORT: u16 = 1900;
pub const MAX_AGE: u32 = 1800;
pub const MAX_REQUEST: usize = 2048;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Search {
    pub st: String,
    /// MX in seconds (1-5 after clamping); None for a unicast search without MX
    pub mx: Option<u8>,
}

/// Parse an M-SEARCH; None for anything else (NOTIFYs from other devices, responses, garbage).
pub fn parse_search(pkt: &[u8]) -> Option<Search> {
    if pkt.len() > MAX_REQUEST {
        return None;
    }
    let text = std::str::from_utf8(pkt).ok()?;
    let mut lines = text.split('\n').map(|l| l.trim_end_matches('\r'));
    let first = lines.next()?;
    let mut parts = first.split_whitespace();
    if parts.next()? != "M-SEARCH" || parts.next()? != "*" || !parts.next()?.starts_with("HTTP/1.") {
        return None;
    }
    let (mut st, mut man, mut mx) = (None, None, None);
    for l in lines {
        if l.is_empty() {
            break;
        }
        let Some((k, v)) = l.split_once(':') else { continue };
        let v = v.trim();
        match k.trim().to_ascii_uppercase().as_str() {
            "ST" => st = Some(v.to_string()),
            "MAN" => man = Some(v.trim_matches('"').to_string()),
            "MX" => mx = v.parse::<u32>().ok(),
            _ => {}
        }
    }
    if man.as_deref() != Some("ssdp:discover") {
        return None;
    }
    let st = st.filter(|s| !s.is_empty() && s.len() <= 200 && s.bytes().all(|b| b.is_ascii_graphic()))?;
    Some(Search { st, mx: mx.map(|m| m.clamp(1, 5) as u8) })
}

pub fn server_header() -> String {
    format!("Linux/7 UPnP/1.1 upnpd/{}", env!("CARGO_PKG_VERSION"))
}

/// The unicast answer for one (ST, USN).
pub fn response(location: &str, st: &str, usn: &str, boot_id: u32) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nCACHE-CONTROL: max-age={MAX_AGE}\r\nEXT:\r\nLOCATION: {location}\r\nSERVER: {}\r\nST: {st}\r\nUSN: {usn}\r\n\
         BOOTID.UPNP.ORG: {boot_id}\r\nCONFIGID.UPNP.ORG: 1\r\n\r\n",
        server_header()
    )
}

/// The answers to a search (one datagram per matching ST), capped.
pub fn answers(id: &Identity, s: &Search, location: &str, boot_id: u32) -> Vec<String> {
    id.search(&s.st).into_iter().take(16).map(|(st, usn)| response(location, &st, &usn, boot_id)).collect()
}

pub fn notify(location: &str, nt: &str, usn: &str, alive: bool, boot_id: u32) -> String {
    if alive {
        format!(
            "NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nCACHE-CONTROL: max-age={MAX_AGE}\r\nLOCATION: {location}\r\nNT: {nt}\r\n\
             NTS: ssdp:alive\r\nSERVER: {}\r\nUSN: {usn}\r\nBOOTID.UPNP.ORG: {boot_id}\r\nCONFIGID.UPNP.ORG: 1\r\n\r\n",
            server_header()
        )
    } else {
        format!(
            "NOTIFY * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nNT: {nt}\r\nNTS: ssdp:byebye\r\nUSN: {usn}\r\nBOOTID.UPNP.ORG: {boot_id}\r\nCONFIGID.UPNP.ORG: 1\r\n\r\n"
        )
    }
}

/// Every NOTIFY of one round (alive or byebye) for one interface's LOCATION.
pub fn notifications(id: &Identity, location: &str, alive: bool, boot_id: u32) -> Vec<String> {
    id.notifications().iter().map(|(nt, usn)| notify(location, nt, usn, alive, boot_id)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINIUPNPC: &str = "M-SEARCH * HTTP/1.1\r\nHOST: 239.255.255.250:1900\r\nST: urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\nMAN: \"ssdp:discover\"\r\nMX: 2\r\n\r\n";
    // Windows' SSDP service: lower-case header names, MX 3, extra headers
    const WINDOWS: &str = "M-SEARCH * HTTP/1.1\r\nHost:239.255.255.250:1900\r\nST:urn:schemas-upnp-org:service:WANIPConnection:1\r\nMan:\"ssdp:discover\"\r\nMX:3\r\nUSER-AGENT: Microsoft-Windows/10.0 UPnP/1.0\r\n\r\n";

    #[test]
    fn parses_searches() {
        let s = parse_search(MINIUPNPC.as_bytes()).unwrap();
        assert_eq!((s.st.as_str(), s.mx), ("urn:schemas-upnp-org:device:InternetGatewayDevice:1", Some(2)));
        let w = parse_search(WINDOWS.as_bytes()).unwrap();
        assert_eq!((w.st.as_str(), w.mx), ("urn:schemas-upnp-org:service:WANIPConnection:1", Some(3)));
        // LF-only line ends, MX out of range, unicast search without MX
        let lf = "M-SEARCH * HTTP/1.1\nST: ssdp:all\nMAN: \"ssdp:discover\"\nMX: 120\n\n";
        assert_eq!(parse_search(lf.as_bytes()).unwrap().mx, Some(5));
        let uni = "M-SEARCH * HTTP/1.1\r\nHOST: 10.42.0.1:1900\r\nST: upnp:rootdevice\r\nMAN: \"ssdp:discover\"\r\n\r\n";
        assert_eq!(parse_search(uni.as_bytes()).unwrap().mx, None);
        for bad in [
            "NOTIFY * HTTP/1.1\r\nNT: upnp:rootdevice\r\nNTS: ssdp:alive\r\n\r\n",
            "HTTP/1.1 200 OK\r\nST: upnp:rootdevice\r\n\r\n",
            "M-SEARCH * HTTP/1.1\r\nST: ssdp:all\r\n\r\n",
            "M-SEARCH * HTTP/1.1\r\nMAN: \"ssdp:discover\"\r\n\r\n",
            "M-SEARCH * HTTP/1.1\r\nST: a b\r\nMAN: \"ssdp:discover\"\r\n\r\n",
            "GET / HTTP/1.1\r\n\r\n",
            "",
        ] {
            assert!(parse_search(bad.as_bytes()).is_none(), "{bad:?}");
        }
        assert!(parse_search(&[0xff, 0xfe]).is_none());
        assert!(parse_search(format!("M-SEARCH * HTTP/1.1\r\nST: ssdp:all\r\nMAN: \"ssdp:discover\"\r\nX: {}\r\n\r\n", "a".repeat(3000)).as_bytes()).is_none());
    }

    #[test]
    fn answers_and_notifications() {
        let id = Identity::new(1, "seed", "OSSC Router", "http://10.42.0.1/");
        let loc = "http://10.42.0.1:5000/rootDesc.xml";
        let a = answers(&id, &parse_search(MINIUPNPC.as_bytes()).unwrap(), loc, 7);
        assert_eq!(a.len(), 1);
        assert!(a[0].starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(a[0].contains("\r\nLOCATION: http://10.42.0.1:5000/rootDesc.xml\r\n"));
        assert!(a[0].contains(&format!("\r\nUSN: uuid:{}::urn:schemas-upnp-org:device:InternetGatewayDevice:1\r\n", id.root_uuid)));
        assert!(a[0].contains("\r\nEXT:\r\n") && a[0].ends_with("\r\n\r\n"));
        assert_eq!(answers(&id, &Search { st: "ssdp:all".into(), mx: Some(1) }, loc, 7).len(), 10);
        assert!(answers(&id, &Search { st: "urn:schemas-upnp-org:device:MediaRenderer:1".into(), mx: Some(1) }, loc, 7).is_empty());
        let alive = notifications(&id, loc, true, 7);
        assert_eq!(alive.len(), 10);
        assert!(alive.iter().all(|n| n.contains("NTS: ssdp:alive") && n.contains("LOCATION: ")));
        let bye = notifications(&id, loc, false, 7);
        assert!(bye.iter().all(|n| n.contains("NTS: ssdp:byebye") && !n.contains("LOCATION")));
    }
}
