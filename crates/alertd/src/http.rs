//! The HTTPS client both channels use: ureq with rustls on ring and Mozilla's roots compiled in
//! (no system CA files), short timeouts, no redirects (a redirect could carry a secret URL to
//! another host), plain HTTP refused. ureq's errors become short fixed texts here: the Display
//! of variants that can carry the URL (BadUri, Http, RequireHttpsOnly, Other, ...) is never used.

use serde_json::Value;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq)]
pub enum SendError {
    /// Could not talk to the service (DNS, connect, TLS, timeout, ...); retryable.
    Network(String),
    /// The service answered with an error. `description` is short and already redacted.
    Rejected { code: u16, description: String, retry_after: Option<Duration> },
}

impl SendError {
    pub fn retryable(&self) -> bool {
        match self {
            SendError::Network(_) => true,
            SendError::Rejected { code, .. } => *code == 429 || *code >= 500,
        }
    }

    /// The service's rate-limit hint (HTTP 429 retry_after).
    pub fn retry_after(&self) -> Option<Duration> {
        match self {
            SendError::Rejected { retry_after, .. } => *retry_after,
            SendError::Network(_) => None,
        }
    }

    /// Apply a redaction to every text in the error.
    pub fn map_text(self, f: impl Fn(&str) -> String) -> SendError {
        match self {
            SendError::Network(s) => SendError::Network(f(&s)),
            SendError::Rejected { code, description, retry_after } => {
                SendError::Rejected { code, description: f(&description), retry_after }
            }
        }
    }
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SendError::Network(s) => f.write_str(s),
            SendError::Rejected { code, description, .. } => write!(f, "{code} {description}"),
        }
    }
}

/// Printable, single-line, at most `n` characters (plus "...").
pub fn clip(s: &str, n: usize) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let s = s.trim();
    if s.chars().count() <= n { s.to_string() } else { s.chars().take(n).collect::<String>() + "..." }
}

/// Seconds as Telegram (integer) or Discord (float) send them, rounded up, capped at an hour.
pub fn seconds(v: f64) -> Option<Duration> {
    (v.is_finite() && v >= 0.0).then(|| Duration::from_secs(v.ceil().min(3600.0) as u64))
}

/// ureq's error as a short text that never contains the URL.
pub fn network_error(e: &ureq::Error, host: &str) -> String {
    use ureq::Error as E;
    match e {
        E::Timeout(t) => format!("timeout ({t})"),
        E::HostNotFound => format!("DNS lookup failed for {host}"),
        E::ConnectionFailed => format!("connection to {host} failed"),
        E::Io(io) => format!("network: {}", clip(&io.to_string(), 80)),
        E::Rustls(r) => format!("TLS: {}", clip(&r.to_string(), 80)),
        E::Tls(s) => format!("TLS: {s}"),
        E::Protocol(_) => "HTTP protocol error".into(),
        E::StatusCode(c) => format!("HTTP {c}"),
        E::BodyExceedsLimit(_) => "response too large".into(),
        E::LargeResponseHeader(..) => "response header too large".into(),
        E::TooManyRedirects | E::RedirectFailed => "unexpected redirect".into(),
        E::InvalidProxyUrl | E::ConnectProxyFailed(_) => "proxy error (check https_proxy)".into(),
        E::TlsRequired | E::RequireHttpsOnly(_) => "refusing plain HTTP".into(),
        _ => "request failed".into(),
    }
}

/// rustls on *ring*: pure Rust + assembly, cross-compiles with zig cc (aws-lc-rs needs cmake and
/// a C toolchain, and is bigger). rustls 0.23.48 deprecated this provider because *ring* has no
/// post-quantum key exchange; classical X25519/ECDHE is fine for sending alerts.
#[allow(deprecated)]
fn ring_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

pub fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder()
        .provider(TlsProvider::Rustls)
        .root_certs(RootCerts::WebPki)
        .unversioned_rustls_crypto_provider(Arc::new(ring_provider()))
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(true)
        .http_status_as_error(false)
        // never follow: a redirect could take the secret URL to another host
        .max_redirects(0)
        // alerts are rare: no idle connection to go stale between them
        .max_idle_connections(0)
        .timeout_resolve(Some(Duration::from_secs(5)))
        .timeout_connect(Some(Duration::from_secs(8)))
        .timeout_global(Some(Duration::from_secs(20)))
        .user_agent(concat!("alertd/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// What came back: status, the Retry-After header (seconds) and the body (at most 1 MiB).
pub struct Reply {
    pub status: u16,
    pub retry_after: Option<Duration>,
    pub body: String,
}

fn finish(r: Result<ureq::http::Response<ureq::Body>, ureq::Error>, host: &str) -> Result<Reply, SendError> {
    let mut resp = r.map_err(|e| SendError::Network(network_error(&e, host)))?;
    let status = resp.status().as_u16();
    let retry_after = resp
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<f64>().ok())
        .and_then(seconds);
    let body = if status == 204 {
        String::new()
    } else {
        resp.body_mut()
            .with_config()
            .limit(1 << 20)
            .read_to_string()
            .map_err(|e| SendError::Network(network_error(&e, host)))?
    };
    Ok(Reply { status, retry_after, body })
}

/// POST a JSON body. The caller redacts the result with its own secret.
pub fn post_json(agent: &ureq::Agent, url: &str, host: &str, body: &Value) -> Result<Reply, SendError> {
    let bytes = serde_json::to_vec(body).map_err(|_| SendError::Network("could not encode the request".into()))?;
    finish(agent.post(url).header("content-type", "application/json").send(&bytes[..]), host)
}

pub fn get(agent: &ureq::Agent, url: &str, host: &str) -> Result<Reply, SendError> {
    finish(agent.get(url).call(), host)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A local TCP server that answers every connection with garbage (not TLS), `n` times.
    pub fn not_tls_server(n: usize) -> (u16, std::thread::JoinHandle<()>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let h = std::thread::spawn(move || {
            for _ in 0..n {
                if let Ok((mut s, _)) = listener.accept() {
                    use std::io::{Read, Write};
                    let mut buf = [0u8; 512];
                    let _ = s.read(&mut buf); // the ClientHello
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\n\r\nnot tls");
                }
            }
        });
        (port, h)
    }

    #[test]
    fn errors_and_helpers() {
        let e = SendError::Rejected { code: 429, description: "slow down".into(), retry_after: Some(Duration::from_secs(3)) };
        assert!(e.retryable());
        assert_eq!(e.retry_after(), Some(Duration::from_secs(3)));
        assert_eq!(e.to_string(), "429 slow down");
        let e = SendError::Rejected { code: 404, description: "x".into(), retry_after: None };
        assert!(!e.retryable());
        assert!(SendError::Rejected { code: 503, description: "x".into(), retry_after: None }.retryable());
        let e = SendError::Network("token abc".into()).map_text(|s| s.replace("abc", "***"));
        assert_eq!(e.to_string(), "token ***");
        assert_eq!(seconds(0.529), Some(Duration::from_secs(1)));
        assert_eq!(seconds(7.0), Some(Duration::from_secs(7)));
        assert_eq!(seconds(1e9), Some(Duration::from_secs(3600)));
        assert_eq!(seconds(-1.0), None);
        assert_eq!(seconds(f64::NAN), None);
        assert_eq!(clip("a\nb", 10), "a b");
        assert_eq!(clip("abcdef", 3), "abc...");
    }
}
