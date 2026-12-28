//! The HTTP side: one page, its assets and two JSON endpoints. GET only; there is no login because there
//! is nothing to protect (sample.rs) and nothing to change.

use crate::config::Config;
use crate::gate::{Gate, Meter};
use crate::sample::{Live, Sampler};
use axum::extract::{Query, Request, State};
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::net::TcpListener;
use tokio::time::MissedTickBehavior;

const HTML: &str = include_str!("../assets/index.html");
const CSS: &str = include_str!("../assets/style.css");
const JS: &str = include_str!("../assets/app.js");
const SCENE: &str = include_str!("../assets/scene.js");
const KNIGHT: &str = include_str!("../assets/knight.js");
// the admin page's font, one copy in the repository (its licence is next to it)
const FONT: &[u8] = include_bytes!("../../rweb/assets/fonts/GeistMono-latin.woff2");
const LOGO: &[u8] = include_bytes!("../../rweb/assets/ossc-logo-256.png");
const FAVICON: &[u8] = include_bytes!("../../rweb/assets/ossc-logo-64.png");

/// Changes with the page's files. An open page reloads itself when the router's version differs.
const BUILD: u32 = fnv(fnv(fnv(fnv(fnv(0x811c_9dc5, HTML.as_bytes()), CSS.as_bytes()), JS.as_bytes()), SCENE.as_bytes()), KNIGHT.as_bytes());

const fn fnv(mut h: u32, b: &[u8]) -> u32 {
    let mut i = 0;
    while i < b.len() {
        h = (h ^ b[i] as u32).wrapping_mul(0x0100_0193);
        i += 1;
    }
    h
}

const CSP: &str = "default-src 'none'; style-src 'self'; img-src 'self'; font-src 'self'; script-src 'self'; connect-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'";

pub struct App {
    pub cfg: Arc<Config>,
    pub sampler: Mutex<Sampler>,
    /// This run: the page starts its graph over when it changes.
    pub run: String,
}

impl App {
    pub fn new(cfg: Config) -> App {
        let ns = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let sampler = Mutex::new(Sampler::new(cfg.status.clone()));
        App { cfg: Arc::new(cfg), sampler, run: format!("{:x}-{:x}", std::process::id(), ns & 0xffff_ffff_ffff) }
    }

    pub fn sampler(&self) -> MutexGuard<'_, Sampler> {
        self.sampler.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/", get(|| async { file("text/html; charset=utf-8", HTML.replace("{{V}}", &format!("{BUILD:08x}"))) }))
        .route("/style.css", get(|| async { asset("text/css; charset=utf-8", CSS.as_bytes()) }))
        .route("/app.js", get(|| async { asset("text/javascript; charset=utf-8", JS.as_bytes()) }))
        .route("/scene.js", get(|| async { asset("text/javascript; charset=utf-8", SCENE.as_bytes()) }))
        .route("/knight.js", get(|| async { asset("text/javascript; charset=utf-8", KNIGHT.as_bytes()) }))
        .route("/geist-mono.woff2", get(|| async { asset("font/woff2", FONT) }))
        .route("/logo.png", get(|| async { asset("image/png", LOGO) }))
        .route("/favicon.png", get(|| async { asset("image/png", FAVICON) }))
        .route("/api/live", get(live))
        .route("/api/day", get(day))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

fn file(ctype: &'static str, body: impl IntoResponse) -> Response {
    ([(header::CONTENT_TYPE, ctype)], body).into_response()
}

/// Linked with ?v=<build>, so they can be kept for good.
fn asset(ctype: &'static str, body: &'static [u8]) -> Response {
    ([(header::CONTENT_TYPE, ctype), (header::CACHE_CONTROL, "public, max-age=31536000, immutable")], body).into_response()
}

/// An IP address, "localhost" (an SSH tunnel) or a configured name. DNS rebinding needs a name of its own.
pub fn host_ok(cfg: &Config, host: Option<&str>) -> bool {
    let Some(h) = host.map(|h| h.trim().to_ascii_lowercase()) else { return false };
    let name = match h.rsplit_once(':') {
        Some((n, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => n,
        _ => h.as_str(),
    };
    name.parse::<IpAddr>().is_ok() || name == "localhost" || cfg.hosts.iter().any(|a| a.eq_ignore_ascii_case(name))
}

async fn guard(State(app): State<Arc<App>>, req: Request, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|v| v.to_str().ok());
    let mut res = if host_ok(&app.cfg, host) { next.run(req).await } else { (StatusCode::MISDIRECTED_REQUEST, "unknown host name\n").into_response() };
    let h = res.headers_mut();
    let mut set = |k: HeaderName, v: &'static str| h.insert(k, HeaderValue::from_static(v));
    set(header::CONTENT_SECURITY_POLICY, CSP);
    set(header::X_FRAME_OPTIONS, "DENY");
    set(header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(header::REFERRER_POLICY, "no-referrer");
    set(HeaderName::from_static("cross-origin-resource-policy"), "same-origin");
    if !h.contains_key(header::CACHE_CONTROL) {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Since {
    run: String,
    since: u64,
}

#[derive(Serialize)]
struct LiveOut<'a> {
    run: &'a str,
    build: String,
    #[serde(flatten)]
    live: Live<'a>,
}

/// The current numbers and the samples after `since` (all of them for a page from another run).
async fn live(State(app): State<Arc<App>>, Query(q): Query<Since>) -> Response {
    let since = if q.run == app.run { q.since } else { 0 };
    let s = app.sampler();
    json(&LiveOut { run: &app.run, build: format!("{BUILD:08x}"), live: s.live(since) })
}

async fn day(State(app): State<Arc<App>>) -> Response {
    json(&app.sampler().day())
}

fn json(v: &impl Serialize) -> Response {
    match serde_json::to_string(v) {
        Ok(t) => file("application/json", t),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub async fn serve(app: Arc<App>) -> std::io::Result<()> {
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let listener = TcpListener::bind(app.cfg.listen).await?;
    let meter = Arc::new(Meter::default());
    let allow: Vec<String> = app.cfg.allow.iter().map(|n| n.to_string()).collect();
    eprintln!("rdash {} listening on http://{}/ for {}", env!("CARGO_PKG_VERSION"), listener.local_addr()?, allow.join(", "));
    let (a, m) = (app.clone(), meter.clone());
    tokio::spawn(async move {
        let start = Instant::now();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            let wall = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
            a.sampler().tick(start.elapsed().as_secs_f64(), wall, m.own());
        }
    });
    let gate = Gate::new(listener, app.cfg.clone(), meter);
    tokio::select! {
        r = async { axum::serve(gate, router(app)).await } => r,
        _ = term.recv() => Ok(()),
    }
}
