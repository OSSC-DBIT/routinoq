//! The Diagnostics page's protocol, shared by rweb and the `rweb-diag` helper (src/bin/rweb-diag).
//!
//! rweb may only talk to the LAN (IPAddressAllow=localhost 10.42.0.0/24) and has no raw sockets,
//! so it hands each diagnostic to rweb-diag over the unix socket of rweb-diag.socket (Accept=yes:
//! one helper process per connection, its own sandboxed unit). One request line:
//!
//! ```text
//! ping auto example.com        ping 4|6|auto HOST
//! trace 4 192.0.2.7            traceroute
//! dns auto example.com         DNS lookup (A, AAAA; PTR for an address)
//! check auto -                 "check internet": default route, DNS, HTTP (fixed targets only)
//! ```
//!
//! The answer is plain text, one line at a time while it runs, and ends with one line that starts
//! with END: `\x1eok` or `\x1efail: why`. Both sides validate the request with the same functions,
//! and the helper never passes the typed text to a program: it resolves the name itself and gives
//! `ping` a numeric address after fixed options.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// The record separator starts the final status line (never in a cleaned output line).
pub const END: char = '\u{1e}';
/// Limits of one answer: lines are cut, the rest is dropped with a note.
pub const MAX_LINE: usize = 240;
pub const MAX_LINES: usize = 200;
pub const MAX_OUTPUT: usize = 48 * 1024;
/// The request line, at most.
pub const MAX_REQUEST: usize = 300;
/// How long rweb waits for the whole answer.
pub const TIMEOUT_S: u64 = 90;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Ping,
    Trace,
    Dns,
    Check,
}

impl Kind {
    pub const ALL: [Kind; 4] = [Kind::Ping, Kind::Trace, Kind::Dns, Kind::Check];

    pub fn key(self) -> &'static str {
        match self {
            Kind::Ping => "ping",
            Kind::Trace => "trace",
            Kind::Dns => "dns",
            Kind::Check => "check",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::Ping => "Ping",
            Kind::Trace => "Traceroute",
            Kind::Dns => "DNS lookup",
            Kind::Check => "Check internet",
        }
    }

    pub fn parse(s: &str) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.key() == s)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    Auto,
    V4,
    V6,
}

impl Family {
    pub fn key(self) -> &'static str {
        match self {
            Family::Auto => "auto",
            Family::V4 => "4",
            Family::V6 => "6",
        }
    }

    pub fn parse(s: &str) -> Option<Family> {
        match s {
            "auto" => Some(Family::Auto),
            "4" => Some(Family::V4),
            "6" => Some(Family::V6),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Family::Auto => "Automatic",
            Family::V4 => "IPv4",
            Family::V6 => "IPv6",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Req {
    pub kind: Kind,
    pub family: Family,
    /// A validated host; empty for Check.
    pub host: String,
}

impl Req {
    /// Validate a request from the page (or from the socket).
    pub fn new(kind: Kind, family: Family, host: &str) -> Result<Req, String> {
        let host = if kind == Kind::Check { String::new() } else { self::host(host)? };
        if let Ok(ip) = host.parse::<IpAddr>() {
            if family == Family::V4 && ip.is_ipv6() || family == Family::V6 && ip.is_ipv4() {
                return Err(format!("{host} is an {} address", if ip.is_ipv4() { "IPv4" } else { "IPv6" }));
            }
        }
        Ok(Req { kind, family, host })
    }

    pub fn line(&self) -> String {
        format!("{} {} {}\n", self.kind.key(), self.family.key(), if self.host.is_empty() { "-" } else { &self.host })
    }

    /// The helper's side: exactly three fields, each checked again.
    pub fn parse(line: &str) -> Result<Req, String> {
        if line.len() > MAX_REQUEST {
            return Err("request too long".into());
        }
        let f: Vec<&str> = line.trim_end_matches(['\n', '\r']).split(' ').collect();
        let [k, fam, h] = f[..] else { return Err("bad request".into()) };
        let kind = Kind::parse(k).ok_or("unknown diagnostic")?;
        let family = Family::parse(fam).ok_or("bad address family")?;
        if kind == Kind::Check && h != "-" {
            return Err("check takes no host".into());
        }
        Req::new(kind, family, h)
    }
}

/// A host the admin typed: an IPv4 or IPv6 address, or a DNS name (labels of letters, digits,
/// '-' and '_', 1-63 each, 253 in all, the last one starting with a letter). Anything else is
/// refused: spaces, options ("-c"), shell characters, '%' zones, URLs.
pub fn host(s: &str) -> Result<String, String> {
    let t = s.trim();
    let shown: String = t.chars().filter(|c| !c.is_control()).take(60).collect();
    let bad = || Err(format!("{shown:?} is not a host name or IP address"));
    if t.is_empty() {
        return Err("type a host name or an IP address".into());
    }
    if t.len() > 253 + 2 {
        return Err("the host name is longer than 253 characters".into());
    }
    let inner = t.strip_prefix('[').and_then(|x| x.strip_suffix(']')).unwrap_or(t);
    if let Ok(a) = inner.parse::<Ipv4Addr>() {
        return Ok(a.to_string());
    }
    if let Ok(a) = inner.parse::<Ipv6Addr>() {
        return Ok(a.to_string());
    }
    let name = t.strip_suffix('.').unwrap_or(t).to_ascii_lowercase();
    if name.is_empty() || name.len() > 253 {
        return bad();
    }
    let labels: Vec<&str> = name.split('.').collect();
    let label_ok = |l: &str| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_');
    if !labels.iter().all(|l| label_ok(l)) || !labels.last().is_some_and(|l| l.as_bytes()[0].is_ascii_lowercase()) {
        return bad();
    }
    Ok(name)
}

/// One output line as shown: control characters (the END marker included) replaced, cut at MAX_LINE.
pub fn clean(line: &str) -> String {
    let l: String = line.trim_end_matches(['\r', '\n']).chars().map(|c| if c.is_control() && c != '\t' { '?' } else if c == '\t' { ' ' } else { c }).collect();
    if l.chars().count() > MAX_LINE { format!("{}...", l.chars().take(MAX_LINE).collect::<String>()) } else { l }
}

/// The END line's verdict: Ok(()) for "ok", Err(why) for "fail: why"; None if `line` is not one.
pub fn verdict(line: &str) -> Option<Result<(), String>> {
    let rest = line.strip_prefix(END)?;
    Some(match rest.trim_end() {
        "ok" => Ok(()),
        r => Err(clean(r.strip_prefix("fail: ").unwrap_or(r))),
    })
}

/// A structured result line of "check internet": "OK   label: detail" (also FAIL, WARN).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    Ok,
    Warn,
    Fail,
}

pub fn mark(line: &str) -> Option<(Mark, &str)> {
    for (p, m) in [("OK   ", Mark::Ok), ("WARN ", Mark::Warn), ("FAIL ", Mark::Fail)] {
        if let Some(r) = line.strip_prefix(p) {
            return Some((m, r.trim()));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_are_names_or_addresses_only() {
        assert_eq!(host(" Example.COM. ").unwrap(), "example.com");
        assert_eq!(host("1.1.1.1").unwrap(), "1.1.1.1");
        assert_eq!(host("[2606:4700:4700::1111]").unwrap(), "2606:4700:4700::1111");
        assert_eq!(host("2001:DB8::1").unwrap(), "2001:db8::1");
        assert_eq!(host("router").unwrap(), "router");
        assert_eq!(host("ossc.local").unwrap(), "ossc.local");
        assert_eq!(host("_dmarc.example.com").unwrap(), "_dmarc.example.com");
        assert_eq!(host("xn--bcher-kva.example").unwrap(), "xn--bcher-kva.example");
        for bad in [
            "",
            "-c 1000 example.com",
            "-f",
            "--help",
            "example.com -c 9",
            "example.com;reboot",
            "$(reboot)",
            "`id`",
            "a|b",
            "a&b",
            "a>b",
            "a\nb",
            "a\u{0}b",
            "a b",
            "http://example.com",
            "example.com/x",
            "fe80::1%wlan0",
            "1.2.3",
            "0x7f.1",
            "999.1.1.1",
            "example..com",
            "-example.com",
            "example-.com",
            "ex*ample.com",
            "例え.jp",
            ".",
            "..",
        ] {
            assert!(host(bad).is_err(), "{bad:?}");
        }
        let long = format!("{}.com", ["a".repeat(63), "b".repeat(63), "c".repeat(63), "d".repeat(59)].join("."));
        assert!(long.len() > 253 && host(&long).is_err());
        assert!(host(&format!("{}.com", "a".repeat(64))).is_err());
        assert!(host(&format!("{}.com", "a".repeat(63))).is_ok());
    }

    #[test]
    fn requests_round_trip_and_are_checked_again() {
        let r = Req::new(Kind::Ping, Family::Auto, "Example.com").unwrap();
        assert_eq!(r.line(), "ping auto example.com\n");
        assert_eq!(Req::parse(&r.line()).unwrap(), r);
        let c = Req::new(Kind::Check, Family::Auto, "ignored; rm -rf").unwrap();
        assert_eq!(c.line(), "check auto -\n");
        assert_eq!(Req::parse("check auto -").unwrap(), c);
        for bad in ["ping auto", "ping auto a b", "ping  auto a", "rm auto a", "ping 5 a", "ping auto -c", "check auto example.com", "trace 4 ::1", "trace 6 1.1.1.1", &format!("ping auto {}", "a".repeat(400))] {
            assert!(Req::parse(bad).is_err(), "{bad:?}");
        }
        assert!(Req::new(Kind::Dns, Family::V6, "1.1.1.1").is_err());
    }

    #[test]
    fn output_lines_and_verdicts() {
        assert_eq!(clean("a\u{1e}b\u{1b}[31mc\r\n"), "a?b?[31mc");
        assert_eq!(clean(&"x".repeat(300)).len(), MAX_LINE + 3);
        assert_eq!(verdict("\u{1e}ok"), Some(Ok(())));
        assert_eq!(verdict("\u{1e}fail: no route"), Some(Err("no route".into())));
        assert_eq!(verdict("ok"), None);
        assert_eq!(mark("OK   default route: via 10.55.0.1 dev usb0"), Some((Mark::Ok, "default route: via 10.55.0.1 dev usb0")));
        assert_eq!(mark("FAIL HTTP: timed out").map(|m| m.0), Some(Mark::Fail));
        assert_eq!(mark("plain"), None);
    }
}
