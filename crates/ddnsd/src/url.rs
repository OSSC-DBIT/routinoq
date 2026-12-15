//! The few URL rules ddnsd needs: every URL is https://, except plain http:// to a loopback
//! literal (127.0.0.1, [::1], localhost: how the tests reach their fake provider); no user info,
//! no fragment. Query values are percent-encoded here, and a URL leaves the process (logs,
//! status, errors) only as `scheme://host[:port]/path`, never with its query (DuckDNS and custom
//! templates carry the secret there).

/// A checked URL split into its parts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Url {
    pub https: bool,
    /// Host as written ("[::1]" keeps its brackets), lower-case.
    pub host: String,
    pub port: Option<u16>,
    /// Path without the query, starting with "/" ("/" when empty).
    pub path: String,
    /// Everything after "?" (may be empty).
    pub query: Option<String>,
}

pub fn is_loopback(host: &str) -> bool {
    matches!(host, "127.0.0.1" | "localhost" | "[::1]")
}

fn host_ok(h: &str) -> bool {
    if let Some(inner) = h.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
        return inner.parse::<std::net::Ipv6Addr>().is_ok();
    }
    !h.is_empty()
        && h.len() <= 253
        && h.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
        && !h.starts_with('.')
        && !h.starts_with('-')
}

impl Url {
    /// Parse and check. The error never contains the URL (a template may hold a secret).
    pub fn parse(s: &str) -> Result<Url, String> {
        if s.len() > 2048 {
            return Err("URL longer than 2048 characters".into());
        }
        if s.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("URL contains spaces or control characters".into());
        }
        let (https, rest) = if let Some(r) = s.strip_prefix("https://") {
            (true, r)
        } else if let Some(r) = s.strip_prefix("http://") {
            (false, r)
        } else {
            return Err("URL must start with https://".into());
        };
        if rest.contains('#') {
            return Err("URL must not have a #fragment".into());
        }
        let (authority, path_query) = match rest.find(['/', '?']) {
            Some(i) => (&rest[..i], &rest[i..]),
            None => (rest, ""),
        };
        if authority.contains('@') {
            return Err("URL must not carry a user name or password".into());
        }
        let (host, port) = split_host_port(authority)?;
        if !host_ok(&host) {
            return Err("URL has an invalid host name".into());
        }
        if !https && !is_loopback(&host) {
            return Err("plain http:// is allowed only to 127.0.0.1, [::1] or localhost; use https://".into());
        }
        let (path, query) = match path_query.split_once('?') {
            Some((p, q)) => (p, Some(q.to_string())),
            None => (path_query, None),
        };
        let path = if path.is_empty() { "/".to_string() } else { path.to_string() };
        Ok(Url { https, host, port, path, query })
    }

    /// `scheme://host[:port]/path`: what may be logged.
    pub fn display(&self) -> String {
        format!("{}://{}{}{}", if self.https { "https" } else { "http" }, self.host, self.port.map(|p| format!(":{p}")).unwrap_or_default(), self.path)
    }

    /// `scheme://host[:port]` (a base for API paths).
    pub fn origin(&self) -> String {
        format!("{}://{}{}", if self.https { "https" } else { "http" }, self.host, self.port.map(|p| format!(":{p}")).unwrap_or_default())
    }
}

/// "host", "host:port", "[v6]", "[v6]:port". The host is lower-cased.
pub fn split_host_port(a: &str) -> Result<(String, Option<u16>), String> {
    let (host, port) = if a.starts_with('[') {
        match a.find(']') {
            Some(i) => {
                let rest = &a[i + 1..];
                let port = match rest.strip_prefix(':') {
                    Some(p) => Some(p),
                    None if rest.is_empty() => None,
                    None => return Err("URL has an invalid host".into()),
                };
                (&a[..=i], port)
            }
            None => return Err("URL has an invalid host".into()),
        }
    } else {
        match a.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (a, None),
        }
    };
    let port = match port {
        Some(p) => Some(p.parse::<u16>().ok().filter(|p| *p != 0).ok_or("URL has an invalid port")?),
        None => None,
    };
    Ok((host.to_ascii_lowercase(), port))
}

/// Only scheme://host[:port]/path of a URL-ish string, for messages; "(URL)" if it does not parse.
pub fn redact(s: &str) -> String {
    Url::parse(s).map(|u| u.display()).unwrap_or_else(|_| "(URL)".into())
}

/// RFC 3986 percent-encoding of a query value: everything but unreserved characters.
pub fn encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_and_display() {
        let u = Url::parse("https://API.ipify.org").unwrap();
        assert_eq!((u.https, u.host.as_str(), u.port, u.path.as_str(), u.query.as_deref()), (true, "api.ipify.org", None, "/", None));
        let u = Url::parse("https://example.com:8443/update?token=SECRET&ip=1").unwrap();
        assert_eq!(u.port, Some(8443));
        assert_eq!(u.path, "/update");
        assert_eq!(u.query.as_deref(), Some("token=SECRET&ip=1"));
        assert_eq!(u.display(), "https://example.com:8443/update");
        assert_eq!(u.origin(), "https://example.com:8443");
        let u = Url::parse("http://127.0.0.1:4242/nic/update").unwrap();
        assert!(!u.https);
        assert!(Url::parse("http://[::1]:80/x").is_ok());
        assert!(Url::parse("http://localhost/x").is_ok());
        assert!(Url::parse("https://[2001:db8::1]/x").is_ok());
        assert!(Url::parse("https://h?x=1").unwrap().query.is_some());
    }

    #[test]
    fn refused() {
        for bad in [
            "http://example.com/",
            "http://10.0.0.1/",
            "http://127.0.0.2/",
            "ftp://example.com/",
            "example.com",
            "https://user:pw@example.com/",
            "https://example.com/#x",
            "https://exa mple.com/",
            "https:///x",
            "https://example.com:0/",
            "https://example.com:99999/",
            "https://[nothex]/",
            "https://-x.com/",
            "https://ex_ample.com/",
        ] {
            assert!(Url::parse(bad).is_err(), "accepted {bad}");
        }
        let e = Url::parse("http://evil.example/?token=SECRET").unwrap_err();
        assert!(!e.contains("SECRET") && !e.contains("evil"), "{e}");
    }

    #[test]
    fn encoding_and_redaction() {
        assert_eq!(encode("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
        assert_eq!(encode("2001:db8::1"), "2001%3Adb8%3A%3A1");
        assert_eq!(encode("Az09-_.~"), "Az09-_.~");
        assert_eq!(redact("https://www.duckdns.org/update?token=SECRET"), "https://www.duckdns.org/update");
        assert_eq!(redact("garbage SECRET"), "(URL)");
    }
}
