//! HTTP as the providers and the address detection see it: a request in, a status and a body
//! out. `Ureq` is the real client (rustls on ring, Mozilla's roots compiled in, no redirects,
//! short timeouts, like alertd's); the tests use a recording fake. A network error is a short
//! text that never contains the URL (it may carry the secret in its query).

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Put,
    Post,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Request {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// A JSON body (PUT/POST).
    pub body: Option<String>,
    /// At most this many bytes of the answer are read.
    pub limit: u64,
    /// IPv4 only (the address detection: an answer over IPv6 would name the IPv6 address).
    pub ipv4_only: bool,
}

/// Never the query or the headers (secret, Authorization).
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} {}", self.method, crate::url::redact(&self.url))
    }
}

impl Request {
    pub fn get(url: String) -> Request {
        Request { method: Method::Get, url, headers: Vec::new(), body: None, limit: 64 * 1024, ipv4_only: false }
    }
    pub fn header(mut self, k: &str, v: String) -> Request {
        self.headers.push((k.to_string(), v));
        self
    }
    #[cfg(test)]
    pub fn header_value(&self, k: &str) -> Option<&str> {
        self.headers.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| v.as_str())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reply {
    pub status: u16,
    pub body: String,
}

pub trait Http {
    /// Err: the request did not get an HTTP answer (DNS, connect, TLS, timeout); short text.
    fn send(&mut self, r: &Request) -> Result<Reply, String>;
}

/// Printable, single-line, at most `n` characters (plus "...").
pub fn clip(s: &str, n: usize) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= n { s } else { s.chars().take(n).collect::<String>() + "..." }
}

/// ureq's error as a short text that never contains the URL.
pub fn network_error(e: &ureq::Error, host: &str) -> String {
    use ureq::Error as E;
    match e {
        E::Timeout(t) => format!("timeout ({t}) talking to {host}"),
        E::HostNotFound => format!("DNS lookup failed for {host}"),
        E::ConnectionFailed => format!("connection to {host} failed"),
        E::Io(io) => format!("network: {}", clip(&io.kind().to_string(), 80)),
        E::Rustls(r) => format!("TLS with {host}: {}", clip(&r.to_string(), 80)),
        E::Tls(s) => format!("TLS with {host}: {s}"),
        E::Protocol(_) => format!("HTTP protocol error from {host}"),
        E::StatusCode(c) => format!("HTTP {c}"),
        E::BodyExceedsLimit(_) => format!("answer from {host} too large"),
        E::LargeResponseHeader(..) => format!("answer header from {host} too large"),
        E::TooManyRedirects | E::RedirectFailed => format!("{host} answered with a redirect"),
        E::InvalidProxyUrl | E::ConnectProxyFailed(_) => "proxy error (check https_proxy)".into(),
        E::TlsRequired | E::RequireHttpsOnly(_) => "refusing plain HTTP".into(),
        _ => format!("request to {host} failed"),
    }
}

#[allow(deprecated)]
fn ring_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

fn agent(ipv4_only: bool) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(Arc::new(ring_provider()))
        .build();
    let mut b = ureq::Agent::config_builder()
        .tls_config(tls)
        // plain http only reaches loopback: the config refuses every other http:// URL
        .https_only(false)
        .http_status_as_error(false)
        // never follow: a redirect could carry the secret's URL to another host
        .max_redirects(0)
        .max_idle_connections(0)
        .timeout_resolve(Some(Duration::from_secs(5)))
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_global(Some(Duration::from_secs(10)))
        .user_agent(concat!("rustino-ddnsd/", env!("CARGO_PKG_VERSION"), " (OSSC router)"));
    if ipv4_only {
        b = b.ip_family(ureq::config::IpFamily::Ipv4Only);
    }
    b.build().into()
}

/// The real client: two agents (any family, IPv4 only).
pub struct Ureq {
    any: ureq::Agent,
    v4: ureq::Agent,
}

impl Default for Ureq {
    fn default() -> Self {
        Ureq { any: agent(false), v4: agent(true) }
    }
}

impl Http for Ureq {
    fn send(&mut self, r: &Request) -> Result<Reply, String> {
        let host = crate::url::Url::parse(&r.url).map(|u| u.host).map_err(|_| "invalid URL".to_string())?;
        let a = if r.ipv4_only { &self.v4 } else { &self.any };
        let res = match r.method {
            Method::Get => {
                let mut q = a.get(&r.url);
                for (k, v) in &r.headers {
                    q = q.header(k, v);
                }
                q.call()
            }
            Method::Put | Method::Post => {
                let mut q = if r.method == Method::Put { a.put(&r.url) } else { a.post(&r.url) };
                for (k, v) in &r.headers {
                    q = q.header(k, v);
                }
                q.header("content-type", "application/json").send(r.body.as_deref().unwrap_or("").as_bytes())
            }
        };
        let mut resp = res.map_err(|e| network_error(&e, &host))?;
        let status = resp.status().as_u16();
        let body = match resp.body_mut().with_config().limit(r.limit).read_to_vec() {
            Ok(b) => String::from_utf8_lossy(&b).into_owned(),
            Err(e) => return Err(network_error(&e, &host)),
        };
        Ok(Reply { status, body })
    }
}

#[cfg(test)]
pub mod fake {
    //! A scripted HTTP client: answers by URL prefix, records every request.
    use super::*;

    #[derive(Default)]
    pub struct Fake {
        pub sent: Vec<Request>,
        /// (method, url prefix, answer); the first match wins, a matched entry with `once`
        /// is consumed.
        pub routes: Vec<(Method, String, Result<Reply, String>, bool)>,
    }

    impl Fake {
        pub fn on(&mut self, m: Method, prefix: &str, status: u16, body: &str) -> &mut Self {
            self.routes.push((m, prefix.to_string(), Ok(Reply { status, body: body.to_string() }), false));
            self
        }
        pub fn once(&mut self, m: Method, prefix: &str, status: u16, body: &str) -> &mut Self {
            self.routes.insert(0, (m, prefix.to_string(), Ok(Reply { status, body: body.to_string() }), true));
            self
        }
        pub fn fail(&mut self, m: Method, prefix: &str, err: &str) -> &mut Self {
            self.routes.push((m, prefix.to_string(), Err(err.to_string()), false));
            self
        }
    }

    impl Http for Fake {
        fn send(&mut self, r: &Request) -> Result<Reply, String> {
            self.sent.push(r.clone());
            let i = self.routes.iter().position(|(m, p, _, _)| *m == r.method && r.url.starts_with(p.as_str()));
            match i {
                Some(i) if self.routes[i].3 => self.routes.remove(i).2,
                Some(i) => self.routes[i].2.clone(),
                None => Err("no route in the fake".into()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_hides_query_and_headers() {
        let r = Request::get("https://www.duckdns.org/update?token=SECRET".into()).header("authorization", "Basic SECRET".into());
        let d = format!("{r:?}");
        assert_eq!(d, "Get https://www.duckdns.org/update");
        assert_eq!(r.header_value("Authorization"), Some("Basic SECRET"));
        assert_eq!(clip("a\n  b\tc", 10), "a b c");
        assert_eq!(clip("abcdef", 3), "abc...");
    }

    #[test]
    fn real_client_errors_do_not_echo_the_url() {
        // a closed loopback port: connection refused, no network needed
        let port = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap().port()
        };
        let mut h = Ureq::default();
        let e = h.send(&Request::get(format!("http://127.0.0.1:{port}/update?token=SECRET"))).unwrap_err();
        assert!(!e.contains("SECRET") && !e.contains("token"), "{e}");
    }
}
