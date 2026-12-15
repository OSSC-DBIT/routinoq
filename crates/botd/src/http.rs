//! HTTPS for both bot APIs: hyper's HTTP/1.1 client connection over tokio-rustls (ring, Mozilla's
//! roots compiled in; no system CA files, no aws-lc). One kept-alive connection per host is
//! reused; a second concurrent request opens its own.
//!
//! Secrets: a [`Request`]'s path may hold a token (Telegram's `/bot<token>/…`, Discord's
//! interaction token), so Request has no derived Debug and only its `route` label (no secrets)
//! is ever printed. The Discord token goes into a sensitive Authorization header value. Errors
//! become a [`NetError`] built from fixed texts and io/TLS error texts, which never contain the
//! request (and callers still pass them through the redactor).

use bytes::Bytes;
use http_body_util::{BodyExt, Full, Limited};
use hyper::client::conn::http1::SendRequest;
use hyper::header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HOST, HeaderValue, USER_AGENT};
use hyper_util::rt::TokioIo;
use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tokio_rustls::TlsConnector;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_BODY: usize = 4 << 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Get,
    Post,
    Put,
    Patch,
}

impl Method {
    fn hyper(self) -> hyper::Method {
        match self {
            Method::Get => hyper::Method::GET,
            Method::Post => hyper::Method::POST,
            Method::Put => hyper::Method::PUT,
            Method::Patch => hyper::Method::PATCH,
        }
    }
    fn idempotent(self) -> bool {
        matches!(self, Method::Get | Method::Put)
    }
}

pub struct Request {
    pub method: Method,
    /// May contain a token: never printed.
    path: String,
    /// `POST /channels/{id}/messages`, `telegram getUpdates`: what logs and errors show, and the
    /// rate-limit key.
    pub route: String,
    pub body: Option<Vec<u8>>,
}

impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Request({})", self.route)
    }
}

impl Request {
    pub fn new(method: Method, path: String, route: impl Into<String>, body: Option<&serde_json::Value>) -> Request {
        Request { method, path, route: route.into(), body: body.map(|b| b.to_string().into_bytes()) }
    }
    pub(crate) fn path(&self) -> &str {
        &self.path
    }
}

/// Discord's rate-limit headers (absent on Telegram).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RateHeaders {
    pub remaining: Option<u32>,
    pub reset_after: Option<f64>,
    pub bucket: Option<String>,
    pub global: bool,
    /// `Retry-After` (seconds).
    pub retry_after: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Response {
    pub status: u16,
    pub rate: RateHeaders,
    pub body: Vec<u8>,
}

/// A network failure as a short text without the request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NetError(pub String);

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// An io error (connect, DNS, TLS) as a short text. It never holds request data; DNS and TLS
/// errors name only the problem.
pub fn io_kind_text(e: &std::io::Error) -> String {
    use std::io::ErrorKind as K;
    match e.kind() {
        K::ConnectionRefused => "connection refused".into(),
        K::ConnectionReset => "connection reset".into(),
        K::ConnectionAborted => "connection aborted".into(),
        K::TimedOut => "timed out".into(),
        K::NotConnected => "not connected".into(),
        K::AddrNotAvailable => "address not available".into(),
        K::UnexpectedEof => "connection closed".into(),
        _ => crate::report::clean(&e.to_string(), 120),
    }
}

fn hyper_text(e: &hyper::Error) -> String {
    if e.is_timeout() {
        "HTTP timeout".into()
    } else if e.is_canceled() {
        "HTTP request canceled".into()
    } else if e.is_incomplete_message() {
        "connection closed before the response was complete".into()
    } else if e.is_closed() {
        "connection closed".into()
    } else if e.is_parse() {
        "bad HTTP response".into()
    } else {
        // hyper's own fixed descriptions
        format!("HTTP: {}", crate::report::clean(&e.to_string(), 100))
    }
}

pub trait Transport: Send + Sync {
    fn send(&self, req: &Request, timeout: Duration) -> impl Future<Output = Result<Response, NetError>> + Send;
}

/// rustls on *ring* (pure Rust + assembly; cross-compiles with zig cc, unlike aws-lc-rs). rustls
/// 0.23.48 deprecated this provider because *ring* has no post-quantum key exchange; classical
/// X25519/ECDHE is what alertd uses too.
#[allow(deprecated)]
fn ring_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}

pub fn tls_connector() -> TlsConnector {
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(ring_provider()))
        .with_safe_default_protocol_versions()
        .expect("ring supports the default TLS versions")
        .with_root_certificates(roots)
        .with_no_client_auth();
    TlsConnector::from(Arc::new(cfg))
}

/// TCP + TLS to `host:port`, both with timeouts.
pub async fn tls_stream(
    tls: &TlsConnector,
    host: &str,
    port: u16,
) -> Result<tokio_rustls::client::TlsStream<tokio::net::TcpStream>, NetError> {
    let tcp = tokio::time::timeout(CONNECT_TIMEOUT, tokio::net::TcpStream::connect((host, port)))
        .await
        .map_err(|_| NetError(format!("connect to {host} timed out")))?
        .map_err(|e| NetError(format!("connect to {host}: {}", io_kind_text(&e))))?;
    let _ = tcp.set_nodelay(true);
    let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(|_| NetError(format!("bad host name {host}")))?;
    tokio::time::timeout(CONNECT_TIMEOUT, tls.connect(name, tcp))
        .await
        .map_err(|_| NetError(format!("TLS handshake with {host} timed out")))?
        .map_err(|e| NetError(format!("TLS with {host}: {}", io_kind_text(&e))))
}

/// The real transport to one host.
pub struct Https {
    host: &'static str,
    tls: TlsConnector,
    auth: Option<HeaderValue>,
    user_agent: &'static str,
    idle: tokio::sync::Mutex<Option<SendRequest<Full<Bytes>>>>,
}

impl fmt::Debug for Https {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Https({})", self.host)
    }
}

impl Https {
    /// `authorization`: the whole header value (Discord: `Bot <token>`), marked sensitive.
    pub fn new(host: &'static str, tls: TlsConnector, authorization: Option<&str>, user_agent: &'static str) -> Result<Https, String> {
        let auth = match authorization {
            Some(a) => {
                let mut v = HeaderValue::from_str(a).map_err(|_| "the token has characters a header cannot carry".to_string())?;
                v.set_sensitive(true);
                Some(v)
            }
            None => None,
        };
        Ok(Https { host, tls, auth, user_agent, idle: tokio::sync::Mutex::new(None) })
    }

    async fn connect(&self) -> Result<SendRequest<Full<Bytes>>, NetError> {
        let tls = tls_stream(&self.tls, self.host, 443).await?;
        let (sender, conn) = hyper::client::conn::http1::handshake(TokioIo::new(tls)).await.map_err(|e| NetError(hyper_text(&e)))?;
        tokio::spawn(async move {
            let _ = conn.await;
        });
        Ok(sender)
    }

    fn build(&self, req: &Request) -> Result<hyper::Request<Full<Bytes>>, NetError> {
        let mut b = hyper::Request::builder()
            .method(req.method.hyper())
            .uri(req.path())
            .header(HOST, self.host)
            .header(USER_AGENT, self.user_agent)
            .header(ACCEPT, "application/json");
        if let Some(a) = &self.auth {
            b = b.header(AUTHORIZATION, a.clone());
        }
        let body = match &req.body {
            Some(v) => {
                b = b.header(CONTENT_TYPE, "application/json");
                Full::new(Bytes::from(v.clone()))
            }
            None => Full::new(Bytes::new()),
        };
        b.body(body).map_err(|_| NetError(format!("{}: could not build the request", req.route)))
    }

    async fn once(&self, sender: &mut SendRequest<Full<Bytes>>, req: &Request) -> Result<Response, (NetError, bool)> {
        sender.ready().await.map_err(|e| (NetError(hyper_text(&e)), true))?;
        let resp = sender.send_request(self.build(req).map_err(|e| (e, false))?).await.map_err(|e| {
            let unsent = e.is_canceled() || (req.method.idempotent() && e.is_incomplete_message());
            (NetError(hyper_text(&e)), unsent)
        })?;
        let status = resp.status().as_u16();
        let h = resp.headers();
        let get = |k: &str| h.get(k).and_then(|v| v.to_str().ok()).map(str::to_string);
        let rate = RateHeaders {
            remaining: get("x-ratelimit-remaining").and_then(|v| v.parse().ok()),
            reset_after: get("x-ratelimit-reset-after").and_then(|v| v.parse().ok()),
            bucket: get("x-ratelimit-bucket").map(|b| crate::report::clean(&b, 64)),
            global: get("x-ratelimit-global").is_some_and(|v| v.eq_ignore_ascii_case("true")),
            retry_after: get("retry-after").and_then(|v| v.parse().ok()),
        };
        let body = Limited::new(resp.into_body(), MAX_BODY)
            .collect()
            .await
            .map_err(|_| (NetError("response body unreadable or larger than 4 MiB".into()), false))?
            .to_bytes()
            .to_vec();
        Ok(Response { status, rate, body })
    }
}

impl Transport for Https {
    async fn send(&self, req: &Request, timeout: Duration) -> Result<Response, NetError> {
        let work = async {
            let cached = self.idle.lock().await.take().filter(|s| !s.is_closed());
            let reused = cached.is_some();
            let mut sender = match cached {
                Some(s) => s,
                None => self.connect().await?,
            };
            let r = match self.once(&mut sender, req).await {
                // the server closed the kept-alive connection before taking the request: once more
                Err((_, true)) if reused => {
                    sender = self.connect().await?;
                    self.once(&mut sender, req).await
                }
                r => r,
            };
            match r {
                Ok(resp) => {
                    if !sender.is_closed() {
                        *self.idle.lock().await = Some(sender);
                    }
                    Ok(resp)
                }
                Err((e, _)) => Err(e),
            }
        };
        tokio::time::timeout(timeout, work).await.map_err(|_| NetError(format!("{}: no response within {} s", req.route, timeout.as_secs())))?
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    type Scripted = (Option<String>, Result<Response, NetError>);
    /// A request as the fake saw it: method, path, route label, JSON body.
    pub type Seen = (Method, String, String, Option<serde_json::Value>);

    /// Scripted responses (in order; optionally only for one route); records each request
    /// (method, path, route, body) for checks.
    #[derive(Default)]
    pub struct Fake {
        pub replies: Mutex<VecDeque<Scripted>>,
        pub seen: Mutex<Vec<Seen>>,
    }

    impl Fake {
        pub fn new(replies: Vec<Result<Response, NetError>>) -> Fake {
            Fake { replies: Mutex::new(replies.into_iter().map(|r| (None, r)).collect()), seen: Mutex::new(Vec::new()) }
        }
        /// Each reply answers the first request on its route.
        pub fn routed(replies: Vec<(&str, Result<Response, NetError>)>) -> Fake {
            Fake { replies: Mutex::new(replies.into_iter().map(|(k, r)| (Some(k.to_string()), r)).collect()), seen: Mutex::new(Vec::new()) }
        }
        pub fn seen(&self) -> Vec<Seen> {
            self.seen.lock().unwrap().clone()
        }
        pub fn left(&self) -> usize {
            self.replies.lock().unwrap().len()
        }
    }

    pub fn reply(status: u16, body: &str) -> Result<Response, NetError> {
        Ok(Response { status, rate: RateHeaders::default(), body: body.as_bytes().to_vec() })
    }

    impl Transport for Fake {
        async fn send(&self, req: &Request, _timeout: Duration) -> Result<Response, NetError> {
            let body = req.body.as_ref().map(|b| serde_json::from_slice(b).unwrap());
            self.seen.lock().unwrap().push((req.method, req.path().to_string(), req.route.clone(), body));
            let mut q = self.replies.lock().unwrap();
            match q.iter().position(|(k, _)| k.as_deref().is_none_or(|k| k == req.route)) {
                Some(i) => q.remove(i).map(|(_, r)| r).unwrap(),
                None => Err(NetError("no scripted reply".into())),
            }
        }
    }

    #[test]
    fn request_debug_hides_the_path() {
        let r = Request::new(Method::Post, "/bot7123:SECRETSECRETSECRETSECRET/getUpdates".into(), "telegram getUpdates", None);
        assert_eq!(format!("{r:?}"), "Request(telegram getUpdates)");
    }

    #[test]
    fn io_texts() {
        let e = std::io::Error::from(std::io::ErrorKind::ConnectionRefused);
        assert_eq!(io_kind_text(&e), "connection refused");
        let e = std::io::Error::other("failed to lookup address information:\nName or service not known");
        assert_eq!(io_kind_text(&e), "failed to lookup address information: Name or service not known");
    }

    #[test]
    fn authorization_header_is_sensitive() {
        let h = Https::new("discord.com", tls_connector(), Some(&format!("Bot {}", crate::secret::tests::DISCORD_FAKE)), "x").unwrap();
        assert!(h.auth.as_ref().unwrap().is_sensitive());
        assert_eq!(format!("{h:?}"), "Https(discord.com)");
        let req = h.build(&Request::new(Method::Get, "/api/v10/gateway/bot".into(), "GET /gateway/bot", None)).unwrap();
        let dbg = format!("{req:?}");
        assert!(!dbg.contains(crate::secret::tests::DISCORD_MAC), "{dbg}");
        assert!(Https::new("discord.com", tls_connector(), Some("Bot a\r\nb"), "x").is_err());
    }
}
