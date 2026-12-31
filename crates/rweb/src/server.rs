//! The HTTP side: routes, login, CSRF, security headers, the static assets, and the form handlers
//! that turn a change into a queued request for `rweb apply`. Runs unprivileged on the LAN address
//! only.

use crate::auth::{self, Limiter, Sessions};
use crate::backup;
use crate::config::Config;
use crate::diag::{self, Family, Kind, Req};
use crate::edit;
use crate::guard;
use crate::html::{self, Chrome, Theme, layout};
use crate::pages::{self, Snapshot, Sparks};
use crate::pending::{self, ChatOp, Envelope, PskWhich, Request, Target};
use crate::sample;
use crate::stats::{self, Range, Stats};
use crate::status::{self, BotdStatus, now_unix};
use crate::telegram;
use crate::tools::{self, Jobs};
use crate::{netpages, restore};
use axum::Router;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Form, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use toml_edit::{DocumentMut, Item, Table, Value};

pub const COOKIE: &str = "rweb_session";
/// Styles, the font, the script, images and the live-numbers fetch from this origin only; no
/// inline script or style, no eval, no framing, forms post here only.
pub const CSP: &str = "default-src 'none'; style-src 'self'; img-src 'self'; font-src 'self'; script-src 'self'; connect-src 'self'; form-action 'self'; frame-ancestors 'none'; base-uri 'none'";
/// The assets' URLs carry html::ASSET_V (the font html::FONT_V), so a new build gets new URLs:
/// cache them for a year.
const CACHE_ASSET: &str = "public, max-age=31536000, immutable";

pub struct App {
    pub cfg: Config,
    pub state_dir: PathBuf,
    pub passwd_hash: Option<String>,
    pub auth: Mutex<AuthState>,
    pub stats: Mutex<Stats>,
    pub stats_file: PathBuf,
    /// Diagnostics runs (rweb-diag), the last few.
    pub jobs: Mutex<Jobs>,
}

pub struct AuthState {
    pub sessions: Sessions,
    pub limiter: Limiter,
}

type F = Form<HashMap<String, String>>;
type S = State<Arc<App>>;
type Q = Query<HashMap<String, String>>;

impl App {
    pub fn new(cfg: Config, state_dir: PathBuf, passwd_hash: Option<String>) -> Self {
        let sessions = Sessions::new(Duration::from_secs(cfg.session_idle_s), Duration::from_secs(cfg.session_max_s));
        let stats = Mutex::new(Stats::new(cfg.stats.interval_s));
        let stats_file = cfg.stats_file(&state_dir);
        App { cfg, state_dir, passwd_hash, auth: Mutex::new(AuthState { sessions, limiter: Limiter::default() }), stats, stats_file, jobs: Mutex::new(Jobs::default()) }
    }

    pub fn jobs(&self) -> std::sync::MutexGuard<'_, Jobs> {
        self.jobs.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The uplink's highest download and upload rates seen (bit/s): the SQM page's hint.
    fn sqm_hint(&self) -> Option<(f64, f64, String)> {
        let s = self.stats();
        let live = s.live();
        let wan = live.wan.clone().or_else(|| live.ifaces.iter().find(|i| i.zone == "wan").map(|i| i.name.clone()))?;
        let peak = |col: &str| [Range::Recent, Range::Day].iter().flat_map(|r| s.series(*r, &format!("{wan}.{col}"))).map(|p| f64::from(p.1)).fold(0.0, f64::max);
        let (d, u) = (peak("rx"), peak("tx"));
        (d > 0.0 || u > 0.0).then(|| (d, u, format!("{wan} in the last 24 h")))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, AuthState> {
        self.auth.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn stats(&self) -> std::sync::MutexGuard<'_, Stats> {
        self.stats.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The saved statistics, if any (a corrupt file is moved aside).
    pub fn load_stats(&self) {
        let (s, msg) = stats::load_file(&self.stats_file, self.cfg.stats.interval_s);
        if let Some(m) = msg {
            eprintln!("rweb: stats: {m}");
        }
        *self.stats() = s;
    }

    /// Save the statistics now (atomically, 0600).
    pub fn save_stats(&self) {
        if self.cfg.stats.enabled {
            let data = self.stats().to_json(now_unix());
            write_stats(&self.stats_file, &data);
        }
    }

    /// The system time zone (re-read each time: the Time page changes it).
    pub(crate) fn tz(&self) -> rtime::Tz {
        rtime::Tz::system_at(&self.cfg.status.localtime)
    }

    fn host(&self) -> String {
        status::hostname(&self.cfg.status.proc_root).unwrap_or_else(|| "UNO Q".into())
    }

    fn snapshot(&self) -> Snapshot {
        let st = &self.cfg.status;
        let (wan_now, cpu_pct, mut uplink_if, spark) = {
            let s = self.stats();
            let live = s.live();
            let uplink = live.wan.clone().or_else(|| live.ifaces.iter().find(|i| i.zone == "wan").map(|i| i.name.clone()));
            let wan = s.wan_now();
            let spark = match &wan {
                Some(w) => Sparks { down: s.series(Range::Recent, &format!("{}.rx", w.iface)), up: s.series(Range::Recent, &format!("{}.tx", w.iface)) },
                None => Sparks::default(),
            };
            (wan, live.cpu_pct, uplink, spark)
        };
        if uplink_if.is_none() && !self.cfg.stats.enabled {
            uplink_if = sample::read_ifaces(&st.sys_root).into_iter().find(|i| sample::zone(&i.name) == Some("wan")).map(|i| i.name);
        }
        Snapshot {
            now: now_unix(),
            host: self.host(),
            sys: status::system(&st.proc_root, &st.sys_root),
            routerd: status::load(&st.routerd),
            apd: status::load(&st.apd),
            wand: status::load(&st.wand),
            wgd: status::load(&st.wgd),
            wan_now,
            alertd: status::load(&st.alertd),
            cpu_pct,
            uplink_if,
            spark,
        }
    }

    fn file(&self, t: Target) -> &PathBuf {
        let f = &self.cfg.files;
        match t {
            Target::Ap => &f.ap,
            Target::Routerd => &f.routerd,
            Target::Wand => &f.wand,
            Target::Firewall => &f.firewall,
            Target::Botd => &f.botd,
            Target::Alertd => &f.alertd,
            Target::Sqm => &f.sqm,
            Target::Upnp => &f.upnp,
            Target::Led => &f.led,
            Target::Wireguard => &f.wireguard,
            Target::Ddns => &f.ddns,
        }
    }

    fn doc(&self, t: Target) -> Option<DocumentMut> {
        self.doc_state(t).ok()
    }

    /// The config of `t`; Err(None) if the file does not exist, Err(Some(why)) if it cannot be used.
    fn doc_state(&self, t: Target) -> Result<DocumentMut, Option<String>> {
        let text = match std::fs::read_to_string(self.file(t)) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(None),
            Err(e) => return Err(Some(e.to_string())),
        };
        edit::parse_doc(&text).map_err(Some)
    }
}

pub fn router(app: Arc<App>) -> Router {
    Router::new()
        .route("/style.css", get(css))
        .route("/app.js", get(js))
        .route("/font/geist-mono.woff2", get(font))
        .route("/logo.png", get(logo))
        .route("/favicon.png", get(favicon))
        .route("/", get(overview))
        .route("/login", get(login_page).post(login))
        .route("/logout", post(logout))
        .route("/theme", post(theme))
        .route("/api/live", get(api_live))
        .route("/api/change", get(api_change))
        .route("/more", get(more))
        .route("/ui", get(components))
        .route("/ui/demo", post(components_demo))
        .route("/clients", get(clients))
        .route("/stats", get(stats_page))
        .route("/wifi", get(wifi))
        .route("/wifi/ssid", post(wifi_ssid))
        .route("/wifi/password", post(wifi_password))
        .route("/wifi/guest", post(wifi_guest))
        .route("/wifi/guest-password", post(wifi_guest_password))
        .route("/wifi/band", post(wifi_band))
        .route("/network", get(network))
        .route("/network/wan-move", post(wan_move))
        .route("/network/wan-enable", post(wan_enable))
        .route("/network/dns", post(network_dns))
        .route("/firewall", get(firewall))
        .route("/firewall/ssh", post(firewall_ssh))
        .route("/firewall/forward-add", post(forward_add))
        .route("/firewall/forward-del", post(forward_del))
        .route("/firewall/confirm", post(firewall_confirm))
        .route("/firewall/reapply", post(firewall_reapply))
        .route("/dns", get(dns))
        .route("/dns/adblock", post(dns_adblock))
        .route("/dns/lists", post(dns_lists))
        .route("/sqm", get(sqm_get))
        .route("/sqm/save", post(sqm_save))
        .route("/upnp", get(upnp_get))
        .route("/upnp/switch", post(upnp_switch))
        .route("/diag", get(diag_get))
        .route("/diag/run", post(diag_run))
        .route("/backup", get(backup_get))
        .route("/backup/download", post(backup_download))
        .route("/backup/fetch", post(backup_fetch))
        .route("/backup/restore", get(restore_get).post(restore_upload).layer(DefaultBodyLimit::max(MAX_UPLOAD)))
        .route("/backup/restore-apply", post(restore_apply))
        .route("/telegram", get(telegram_get))
        .route("/telegram/allow", post(tg_allow))
        .route("/telegram/add", post(tg_add))
        .route("/telegram/remove", post(tg_remove))
        .route("/telegram/ignore", post(tg_ignore))
        .route("/telegram/alerts", post(tg_alerts))
        .route("/system", get(system))
        .route("/system/reboot", post(reboot))
        .route("/system/poweroff", post(poweroff))
        .route("/changes", get(changes))
        .merge(policy::routes())
        .merge(sys::routes())
        .merge(vpn::routes())
        .merge(ddns::routes())
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn_with_state(app.clone(), guard_headers))
        .with_state(app)
}

// ------------------------------------------------------------------ headers, host check, assets

pub fn host_allowed(cfg: &Config, host: Option<&str>) -> bool {
    let Some(h) = host else { return false };
    let h = h.trim().to_ascii_lowercase();
    // strip a port; keep IPv6 brackets intact
    let name = if h.starts_with('[') { h.split(']').next().map(|x| format!("{x}]")).unwrap_or_default() } else { h.split(':').next().unwrap_or("").to_string() };
    name == cfg.listen.ip().to_string() || cfg.allowed_hosts.iter().any(|a| a.eq_ignore_ascii_case(&name))
}

async fn guard_headers(State(app): S, req: axum::extract::Request, next: Next) -> Response {
    let host = req.headers().get(header::HOST).and_then(|v| v.to_str().ok());
    if !host_allowed(&app.cfg, host) {
        return (StatusCode::MISDIRECTED_REQUEST, "unknown host name\n").into_response();
    }
    let mut res = next.run(req).await;
    let h = res.headers_mut();
    let set = |h: &mut HeaderMap, k: header::HeaderName, v: &'static str| {
        h.insert(k, HeaderValue::from_static(v));
    };
    set(h, header::CONTENT_SECURITY_POLICY, CSP);
    set(h, header::X_FRAME_OPTIONS, "DENY");
    set(h, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(h, header::REFERRER_POLICY, "no-referrer");
    // each request comes over a connection of its own: after a firewall change, a page that loads
    // and a Confirm that arrives mean that new connections still get in (one opened before the
    // change would get through anyway)
    set(h, header::CONNECTION, "close");
    if !h.contains_key(header::CACHE_CONTROL) {
        set(h, header::CACHE_CONTROL, "no-store");
    }
    res
}

/// Does the client take `gzip` (Accept-Encoding, `q=0` meaning no)?
pub fn accepts_gzip(h: &HeaderMap) -> bool {
    h.get_all(header::ACCEPT_ENCODING).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).any(|e| {
        let mut parts = e.split(';');
        let name = parts.next().unwrap_or("").trim();
        let refused = parts.any(|p| p.trim().strip_prefix("q=").and_then(|q| q.trim().parse::<f32>().ok()).is_some_and(|q| q <= 0.0));
        (name.eq_ignore_ascii_case("gzip") || name == "*") && !refused
    })
}

/// A static asset (public: the login page needs them), from its gzip when the client takes it.
fn asset(h: &HeaderMap, ctype: &'static str, plain: &'static [u8], gz: Option<&'static [u8]>) -> Response {
    let mut r = match gz {
        Some(g) if accepts_gzip(h) => ([(header::CONTENT_ENCODING, "gzip")], g).into_response(),
        _ => plain.into_response(),
    };
    let hs = r.headers_mut();
    hs.insert(header::CONTENT_TYPE, HeaderValue::from_static(ctype));
    hs.insert(header::CACHE_CONTROL, HeaderValue::from_static(CACHE_ASSET));
    if gz.is_some() {
        hs.insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    }
    r
}

async fn css(headers: HeaderMap) -> Response {
    asset(&headers, "text/css; charset=utf-8", html::CSS.as_bytes(), Some(html::CSS_GZ))
}

async fn js(headers: HeaderMap) -> Response {
    asset(&headers, "text/javascript; charset=utf-8", html::JS.as_bytes(), Some(html::JS_GZ))
}

async fn font(headers: HeaderMap) -> Response {
    asset(&headers, "font/woff2", html::FONT, None)
}

async fn logo(headers: HeaderMap) -> Response {
    asset(&headers, "image/png", html::LOGO, None)
}

async fn favicon(headers: HeaderMap) -> Response {
    asset(&headers, "image/png", html::FAVICON, None)
}

fn cookie_value<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(header::COOKIE).and_then(|v| v.to_str().ok()).and_then(|c| auth::cookie(c, name))
}

fn theme_of(headers: &HeaderMap) -> Theme {
    cookie_value(headers, html::THEME_COOKIE).and_then(Theme::parse).unwrap_or_default()
}

const STALLED: &str = "rweb apply has not handled it after two minutes: is rweb-apply.path running? (sudo systemctl status rweb-apply.path)";

/// The restore upload's body limit (the bundle's limit plus the multipart framing).
const MAX_UPLOAD: usize = backup::MAX_BUNDLE_BYTES + 64 * 1024;

/// How a page is shown around its body.
#[derive(Default)]
struct Opts<'a> {
    code: Option<StatusCode>,
    title: &'a str,
    /// The navigation entry that is lit (its path).
    active: &'a str,
    /// Where the theme form returns to (default: `active`).
    path: Option<&'a str>,
    toast: Option<&'a str>,
    live: bool,
    /// Reload after this many seconds (something still running).
    refresh: Option<u32>,
}

/// A full page: the board's hostname in the header, alertd's banner while it says "hot", the
/// admin's theme.
fn render(app: &App, headers: &HeaderMap, csrf: Option<&str>, o: Opts, body: &str) -> Response {
    let host = app.host();
    let now = now_unix();
    let alert = pages::alert_banner(&status::load(&app.cfg.status.alertd), now);
    let path = o.path.unwrap_or(if o.active.is_empty() { "/" } else { o.active });
    // on every page: a firewall change that waits for its Confirm must not be missed
    let hold = csrf.and_then(|t| pages::firewall_pending(&pending::results(&app.state_dir, 30), now).map(|r| pages::confirm_bar(t, r, now, path))).unwrap_or_default();
    let chrome = Chrome {
        host: &host,
        alert: alert.as_deref(),
        theme: theme_of(headers),
        toast: o.toast,
        live: o.live,
        path,
        title_extra: "",
        hold: &hold,
        refresh: o.refresh,
    };
    (o.code.unwrap_or(StatusCode::OK), [(header::CONTENT_TYPE, "text/html; charset=utf-8")], layout(&chrome, o.title, o.active, csrf, body)).into_response()
}

fn page(app: &App, headers: &HeaderMap, code: StatusCode, title: &str, active: &str, csrf: Option<&str>, body: &str) -> Response {
    render(app, headers, csrf, Opts { code: Some(code), title, active, ..Default::default() }, body)
}

// ------------------------------------------------------------------ auth

/// The CSRF token of a valid session.
fn session(app: &App, headers: &HeaderMap) -> Option<String> {
    let token = cookie_value(headers, COOKIE)?;
    app.lock().sessions.touch(token, Instant::now())
}

/// The CSRF token of a valid session, or the response to send instead (setup page / login redirect).
fn require(app: &App, headers: &HeaderMap) -> Result<String, Response> {
    if app.passwd_hash.is_none() {
        return Err(page(app, headers, StatusCode::OK, "First run", "", None, &pages::setup()));
    }
    session(app, headers).ok_or_else(|| Redirect::to("/login").into_response())
}

/// As `require`, plus the form's CSRF token must match.
fn require_post(app: &App, headers: &HeaderMap, form: &HashMap<String, String>) -> Result<String, Response> {
    let csrf = require(app, headers)?;
    match form.get("csrf") {
        Some(t) if auth::ct_eq(t, &csrf) => Ok(csrf),
        _ => Err((StatusCode::FORBIDDEN, "stale or missing form token: reload the page and try again\n").into_response()),
    }
}

async fn login_page(State(app): S, headers: HeaderMap) -> Response {
    if app.passwd_hash.is_none() {
        return page(&app, &headers, StatusCode::OK, "First run", "", None, &pages::setup());
    }
    if require(&app, &headers).is_ok() {
        return Redirect::to("/").into_response();
    }
    page(&app, &headers, StatusCode::OK, "Log in", "", None, &pages::login(None))
}

async fn login(State(app): S, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Form(form): F) -> Response {
    let Some(hash) = app.passwd_hash.clone() else {
        return page(&app, &headers, StatusCode::OK, "First run", "", None, &pages::setup());
    };
    let ip = peer.ip();
    if let Err(wait) = app.lock().limiter.check(ip, Instant::now()) {
        let msg = format!("Too many failed attempts. Try again in {} s.", wait.as_secs().max(1));
        return page(&app, &headers, StatusCode::TOO_MANY_REQUESTS, "Log in", "", None, &pages::login(Some(&msg)));
    }
    let pw = form.get("password").cloned().unwrap_or_default();
    let ok = tokio::task::spawn_blocking(move || pw.len() <= 256 && auth::verify_password(&hash, &pw)).await.unwrap_or(false);
    let mut st = app.lock();
    if !ok {
        st.limiter.fail(ip, Instant::now());
        eprintln!("rweb: failed login from {ip}");
        drop(st);
        return page(&app, &headers, StatusCode::UNAUTHORIZED, "Log in", "", None, &pages::login(Some("Wrong password.")));
    }
    st.limiter.success(ip);
    let (token, _) = st.sessions.create(Instant::now());
    eprintln!("rweb: login from {ip}");
    let cookie = format!("{COOKIE}={token}; HttpOnly; SameSite=Strict; Path=/");
    // back to the page the script remembered; without it the Overview
    ([(header::SET_COOKIE, cookie)], Redirect::to(safe_next(field(&form, "next")))).into_response()
}

async fn logout(State(app): S, headers: HeaderMap, Form(form): F) -> Response {
    if let Err(r) = require_post(&app, &headers, &form) {
        return r;
    }
    if let Some(t) = cookie_value(&headers, COOKIE) {
        app.lock().sessions.remove(t);
    }
    let clear = format!("{COOKIE}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0");
    ([(header::SET_COOKIE, clear)], Redirect::to("/login")).into_response()
}

/// A local path to come back to after the theme form: "/", "/wifi", "/stats?range=24h".
/// Anything else (another host, "//x", "/\x", odd characters) means "/".
pub fn safe_next(s: &str) -> &str {
    let ok = s.len() <= 200
        && s.starts_with('/')
        && !s.starts_with("//")
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"/?=&_.-".contains(&b));
    if ok { s } else { "/" }
}

/// The appearance (no-script path; the script sets the same cookie itself). Not a secret, so
/// readable by the script; per browser, kept a year.
async fn theme(State(app): S, headers: HeaderMap, Form(form): F) -> Response {
    if let Err(r) = require_post(&app, &headers, &form) {
        return r;
    }
    let Some(t) = Theme::parse(field(&form, "theme")) else {
        return (StatusCode::BAD_REQUEST, "theme must be auto, light or dark\n").into_response();
    };
    let cookie = format!("{}={}; Path=/; Max-Age=31536000; SameSite=Strict", html::THEME_COOKIE, t.key());
    ([(header::SET_COOKIE, cookie)], Redirect::to(safe_next(field(&form, "next")))).into_response()
}

// ------------------------------------------------------------------ read-only pages

macro_rules! auth_or_return {
    ($app:expr, $headers:expr) => {
        match require(&$app, &$headers) {
            Ok(c) => c,
            Err(r) => return r,
        }
    };
}

async fn overview(State(app): S, headers: HeaderMap) -> Response {
    let csrf = auth_or_return!(app, headers);
    render(&app, &headers, Some(&csrf), Opts { title: "Overview", active: "/", live: true, ..Default::default() }, &pages::overview(&app.snapshot()))
}

/// The overview's numbers for the script (GET, the session cookie; changes nothing). It does not
/// count as activity: a page left open still logs out after [session] idle time.
async fn api_live(State(app): S, headers: HeaderMap) -> Response {
    let ok = cookie_value(&headers, COOKIE).and_then(|t| app.lock().sessions.check(t, Instant::now())).is_some();
    if app.passwd_hash.is_none() || !ok {
        return (StatusCode::UNAUTHORIZED, [(header::CONTENT_TYPE, "application/json")], "{\"error\":\"log in\"}").into_response();
    }
    ([(header::CONTENT_TYPE, "application/json")], pages::live_json(&app.snapshot())).into_response()
}

/// How a queued change went, for the script that keeps the page where it is (GET, the session
/// cookie; changes nothing, and like /api/live it is not activity).
async fn api_change(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let ok = cookie_value(&headers, COOKIE).and_then(|t| app.lock().sessions.check(t, Instant::now())).is_some();
    let (code, body) = match q.get("id") {
        _ if app.passwd_hash.is_none() || !ok => (StatusCode::UNAUTHORIZED, "{\"error\":\"log in\"}".to_string()),
        Some(id) if pending::valid_id(id) => (StatusCode::OK, pages::change_json(pending::result(&app.state_dir, id).as_ref(), now_unix())),
        _ => (StatusCode::BAD_REQUEST, "{\"error\":\"id\"}".to_string()),
    };
    (code, [(header::CONTENT_TYPE, "application/json")], body).into_response()
}

async fn more(State(app): S, headers: HeaderMap) -> Response {
    let csrf = auth_or_return!(app, headers);
    page(&app, &headers, StatusCode::OK, "More", "/more", Some(&csrf), &pages::more(&csrf, theme_of(&headers)))
}

async fn components(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    let toast = q.contains_key("saved").then_some("Demo form sent: nothing was changed.");
    render(&app, &headers, Some(&csrf), Opts { title: "Components", active: "/ui", toast, ..Default::default() }, &pages::components(&csrf))
}

/// The components page's demo forms: checked like every form, change nothing.
async fn components_demo(State(app): S, headers: HeaderMap, Form(form): F) -> Response {
    if let Err(r) = require_post(&app, &headers, &form) {
        return r;
    }
    Redirect::to("/ui?saved=1").into_response()
}

async fn clients(State(app): S, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    policy::clients_view(&app, &headers, &csrf, None, peer, q.contains_key("queued"))
}

async fn stats_page(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    let range = Range::parse(q.get("range").map(String::as_str));
    let body = pages::stats(&app.stats(), app.cfg.stats.enabled, range, now_unix());
    let path = format!("/stats?range={}", range.key());
    render(&app, &headers, Some(&csrf), Opts { title: "Statistics", active: "/stats", path: Some(&path), ..Default::default() }, &body)
}

async fn changes(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    let body = pages::changes(&pending::queued(&app.state_dir), &pending::results(&app.state_dir, 30), now_unix());
    let toast = q.contains_key("queued").then_some("Change queued. It is applied within a few seconds; reload this page to see the result.");
    render(&app, &headers, Some(&csrf), Opts { title: "Changes", active: "/changes", toast, ..Default::default() }, &body)
}

fn code_for(err: Option<&str>) -> StatusCode {
    if err.is_some() { StatusCode::BAD_REQUEST } else { StatusCode::OK }
}

fn wifi_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    wifi_view(app, h, csrf, err, None)
}

fn wifi_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>) -> Response {
    let body = pages::wifi(app.doc(Target::Ap).as_ref(), &app.cfg.keys, &app.snapshot(), csrf, err);
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: "Wi-Fi", active: "/wifi", toast, ..Default::default() }, &body)
}

fn network_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    network_view(app, h, csrf, err, None)
}

fn network_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>) -> Response {
    let wan = app.doc_state(Target::Wand);
    let body = pages::network(wan.as_ref().map_err(Option::as_deref), app.doc(Target::Routerd).as_ref(), &app.cfg.keys, &app.snapshot(), csrf, err);
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: "Network", active: "/network", toast, ..Default::default() }, &body)
}

fn firewall_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    firewall_view(app, h, csrf, err, None)
}

fn firewall_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>) -> Response {
    let now = now_unix();
    let results = pending::results(&app.state_dir, 30);
    let body = pages::firewall(app.doc(Target::Firewall).as_ref(), csrf, err, pages::firewall_lapsed(&results, now));
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: "Firewall", active: "/firewall", toast, ..Default::default() }, &body)
}

fn dns_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    dns_view(app, h, csrf, err, None)
}

fn dns_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>) -> Response {
    let body = pages::dns(app.doc(Target::Routerd).as_ref(), &app.cfg.keys, &app.snapshot(), csrf, err);
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: "DNS blocking", active: "/dns", toast, ..Default::default() }, &body)
}

fn system_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    system_view(app, h, csrf, err, None)
}

fn system_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>) -> Response {
    let mut body = pages::system(&app.snapshot(), csrf, err);
    body.push_str(&crate::syspages::reboot_card(sys::reboot_now(app).as_ref(), csrf));
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: "System", active: "/system", toast, ..Default::default() }, &body)
}

fn telegram_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>) -> Response {
    let botd = app.doc_state(Target::Botd).and_then(|d| edit::telegram_conf(&d).map_err(Some));
    let alertd = app.doc_state(Target::Alertd).and_then(|d| edit::alert_chat(&d).map_err(Some));
    let st = status::load::<BotdStatus>(&app.cfg.status.botd);
    let ignored = telegram::load_ignored(&app.state_dir);
    let v = telegram::View { now: now_unix(), botd, alertd, status: &st, ignored: &ignored, botd_path: &app.cfg.files.botd };
    let body = telegram::page(&v, csrf, err);
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: "Telegram access", active: "/telegram", toast, ..Default::default() }, &body)
}

fn telegram_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    telegram_view(app, h, csrf, err, None)
}

async fn wifi(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    wifi_view(&app, &headers, &csrf, None, q.contains_key("queued").then_some(QUEUED))
}
async fn network(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    network_view(&app, &headers, &csrf, None, q.contains_key("queued").then_some(QUEUED))
}
async fn firewall(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    firewall_view(&app, &headers, &csrf, None, q.contains_key("queued").then_some(QUEUED))
}
async fn dns(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    dns_view(&app, &headers, &csrf, None, q.contains_key("queued").then_some(QUEUED))
}
async fn system(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    system_view(&app, &headers, &csrf, None, q.contains_key("queued").then_some(QUEUED))
}
async fn telegram_get(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    let toast = if q.contains_key("queued") {
        Some("Change queued. It is applied within a few seconds; see Changes for the result.")
    } else if q.contains_key("ignored") {
        Some("Request hidden. It shows again if that chat asks again.")
    } else {
        None
    };
    telegram_view(&app, &headers, &csrf, None, toast)
}

// ------------------------------------------------------------------ changes (POST)

/// Queue a request for `rweb apply` under `id`; returns the id.
fn enqueue_id(app: &App, id: String, summary: String, request: Request) -> Result<String, String> {
    let env = Envelope { version: 1, id, created: now_unix(), summary, request };
    pending::ensure_dirs(&app.state_dir).map_err(|e| format!("cannot queue the change: {e}"))?;
    pending::submit(&app.state_dir, &env).map_err(|e| format!("cannot queue the change: {e}"))?;
    eprintln!("rweb: queued {} ({:?})", env.id, env.request);
    Ok(env.id)
}

fn enqueue(app: &App, summary: String, request: Request) -> Result<String, String> {
    enqueue_id(app, pending::new_id(now_unix()), summary, request)
}

/// Back to the page a change was made on, with the change's id: the script follows it from there.
fn back_with(back: &str, id: &str) -> Response {
    Redirect::to(&format!("{back}{}queued={id}", if back.contains('?') { '&' } else { '?' })).into_response()
}

fn queue_to(app: &App, summary: String, request: Request, back: &str) -> Result<Response, String> {
    enqueue(app, summary, request).map(|id| back_with(back, &id))
}

/// Edit the current file of `t` and queue it; `back`: the page to return to.
fn queue_edit_to(app: &App, t: Target, summary: String, back: &str, f: impl FnOnce(&mut DocumentMut) -> Result<(), String>) -> Result<Response, String> {
    let path = app.file(t);
    let text = std::fs::read_to_string(path).map_err(|e| format!("{} is not readable: {e}", path.display()))?;
    let mut doc = edit::parse_doc(&text)?;
    f(&mut doc)?;
    let new = doc.to_string();
    // the same guard `rweb apply` runs, so the admin gets the error right away
    guard::allowed_change(t, &text, &new, &app.cfg.keys)?;
    if new == text {
        return Err("nothing changed".into());
    }
    queue_to(app, summary, Request::Config { target: t, content: new }, back)
}

fn field<'a>(form: &'a HashMap<String, String>, k: &str) -> &'a str {
    form.get(k).map(String::as_str).unwrap_or("")
}

macro_rules! post_handler {
    ($name:ident, $page:ident, |$app:ident, $form:ident| $body:block) => {
        async fn $name(State(app): S, headers: HeaderMap, Form(form): F) -> Response {
            fn inner($app: &App, $form: &HashMap<String, String>) -> Result<Response, String> $body
            let csrf = match require_post(&app, &headers, &form) {
                Ok(c) => c,
                Err(r) => return r,
            };
            match inner(&app, &form) {
                Ok(r) => r,
                Err(e) => $page(&app, &headers, &csrf, Some(&e)),
            }
        }
    };
}

post_handler!(wifi_ssid, wifi_page, |app, form| {
    let ssid = edit::ssid(field(form, "ssid"))?;
    let key = app.cfg.keys.ap_ssid.clone();
    queue_edit_to(app, Target::Ap, format!("Wi-Fi name set to {ssid}"), "/wifi", |d| edit::set_value(d, &key, Value::from(ssid.as_str())))
});

fn psk_pair(form: &HashMap<String, String>) -> Result<String, String> {
    let (a, b) = (field(form, "psk"), field(form, "psk2"));
    if a != b {
        return Err("the two passwords differ".into());
    }
    edit::psk(a)
}

post_handler!(wifi_password, wifi_page, |app, form| {
    let psk = psk_pair(form)?;
    queue_to(app, "Wi-Fi password changed".into(), Request::Psk { which: PskWhich::Lan, psk }, "/wifi")
});

post_handler!(wifi_guest_password, wifi_page, |app, form| {
    let psk = psk_pair(form)?;
    queue_to(app, "Guest Wi-Fi password changed".into(), Request::Psk { which: PskWhich::Guest, psk }, "/wifi")
});

post_handler!(wifi_guest, wifi_page, |app, form| {
    let on = field(form, "enabled") == "1";
    let raw = field(form, "ssid");
    let ssid = if raw.is_empty() && !on { None } else { Some(edit::ssid(raw)?) };
    let k = app.cfg.keys.clone();
    let summary = format!("Guest Wi-Fi {}", if on { "on" } else { "off" });
    let now = now_unix() as i64;
    queue_edit_to(app, Target::Ap, summary, "/wifi", |d| {
        edit::set_value(d, &k.guest_enabled, Value::from(on))?;
        if let Some(s) = &ssid {
            edit::set_value(d, &k.guest_ssid, Value::from(s.as_str()))?;
        }
        // a time limit that is over keeps apd's guest network off: switching it on here clears it
        if on {
            if let Some(g) = d.as_table_mut().get_mut("guest").and_then(Item::as_table_mut) {
                if g.get("until").and_then(Item::as_integer).is_some_and(|u| u <= now) {
                    g.remove("until");
                }
            }
        }
        Ok(())
    })
});

post_handler!(wan_move, network_page, |app, form| {
    let name = edit::entry_name(field(form, "name"))?;
    let up = match field(form, "dir") {
        "up" => true,
        "down" => false,
        _ => return Err("bad direction".into()),
    };
    queue_edit_to(app, Target::Wand, format!("Uplink {name} moved {}", if up { "up" } else { "down" }), "/network", |d| edit::move_named(d, "wan", &name, up))
});

post_handler!(wan_enable, network_page, |app, form| {
    let name = edit::entry_name(field(form, "name"))?;
    let on = field(form, "enabled") == "1";
    queue_edit_to(app, Target::Wand, format!("Uplink {name} {}", if on { "enabled" } else { "disabled" }), "/network", |d| {
        edit::set_named_field(d, "wan", &name, "enabled", Value::from(on))
    })
});

post_handler!(network_dns, network_page, |app, form| {
    let key = app.cfg.keys.dns_upstreams.clone();
    let (v, summary) = match edit::upstreams(field(form, "upstreams"))? {
        edit::Upstreams::ResolvConf => (Value::from("resolv.conf"), "DNS servers: follow the uplink".to_string()),
        edit::Upstreams::List(l) => (edit::str_array(&l), format!("DNS servers set to {}", l.join(", "))),
    };
    queue_edit_to(app, Target::Routerd, summary, "/network", |d| edit::set_value(d, &key, v))
});

post_handler!(firewall_ssh, firewall_page, |app, form| {
    let on = field(form, "enabled") == "1";
    queue_edit_to(app, Target::Firewall, format!("Firewall: SSH from WAN {}", if on { "allowed" } else { "blocked" }), "/firewall", |d| {
        edit::remove_named(d, "rule", guard::SSH_RULE);
        if on {
            let mut t = Table::new();
            t.insert("name", Item::Value(Value::from(guard::SSH_RULE)));
            t.insert("src", Item::Value(Value::from("wan")));
            t.insert("proto", Item::Value(Value::from("tcp")));
            t.insert("dest_port", Item::Value(Value::from(22)));
            edit::append_table(d, "rule", t)?;
        }
        Ok(())
    })
});

post_handler!(forward_add, firewall_page, |app, form| {
    let name = edit::entry_name(field(form, "name"))?;
    let proto = field(form, "proto");
    if !["tcp", "udp", "tcpudp"].contains(&proto) {
        return Err("choose TCP, UDP or both".into());
    }
    let sport = edit::port(field(form, "src_dport"))?;
    let dport = edit::port(field(form, "dest_port"))?;
    let text = std::fs::read_to_string(&app.cfg.files.firewall).map_err(|e| format!("firewall.toml: {e}"))?;
    let table: toml::Table = toml::from_str(&text).map_err(|e| format!("firewall.toml: {}", e.message()))?;
    let (net, prefix) = guard::lan_subnet(&table)?;
    let ip = edit::ipv4_in(field(form, "dest_ip"), net, prefix)?;
    let proto = proto.to_string();
    queue_edit_to(app, Target::Firewall, format!("Port forward {name} added ({sport} -> {ip}:{dport})"), "/firewall", |d| {
        if edit::array_of_tables(d, "redirect").iter().any(|t| edit::table_name(t) == Some(name.as_str())) {
            return Err(format!("a port forward called {name} already exists"));
        }
        let mut t = Table::new();
        t.insert("name", Item::Value(Value::from(name.as_str())));
        t.insert("src", Item::Value(Value::from("wan")));
        t.insert("proto", Item::Value(Value::from(proto.as_str())));
        t.insert("src_dport", Item::Value(Value::from(i64::from(sport))));
        t.insert("dest", Item::Value(Value::from("lan")));
        t.insert("dest_ip", Item::Value(Value::from(ip.to_string())));
        t.insert("dest_port", Item::Value(Value::from(i64::from(dport))));
        edit::append_table(d, "redirect", t)
    })
});

post_handler!(forward_del, firewall_page, |app, form| {
    let name = edit::entry_name(field(form, "name"))?;
    queue_edit_to(app, Target::Firewall, format!("Port forward {name} removed"), "/firewall", |d| {
        if edit::remove_named(d, "redirect", &name) == 0 {
            return Err(format!("no port forward called {name}"));
        }
        Ok(())
    })
});

post_handler!(firewall_confirm, firewall_page, |app, form| {
    // back to the page the bar was on
    let back = match field(form, "back") {
        "" => "/firewall",
        b => safe_next(b),
    };
    queue_to(app, "Confirm firewall change".into(), Request::FirewallConfirm, back)
});

post_handler!(firewall_reapply, firewall_page, |app, form| {
    let _ = form;
    if !app.file(Target::Firewall).exists() {
        return Err("rfw is not installed".into());
    }
    queue_to(app, "Firewall applied again".into(), Request::FirewallReapply, "/firewall")
});

post_handler!(dns_adblock, dns_page, |app, form| {
    let (lan, guest) = (field(form, "lan") == "1", field(form, "guest") == "1");
    let k = app.cfg.keys.clone();
    queue_edit_to(app, Target::Routerd, format!("DNS blocking: main {}, guest {}", on_off(lan), on_off(guest)), "/dns", |d| {
        // routerd: enabled = any LAN filtered; lans = the filtered LANs
        edit::set_value(d, &k.adblock_enabled, Value::from(lan || guest))?;
        if lan || guest {
            let lans: toml_edit::Array = [("lan", lan), ("guest", guest)].iter().filter(|(_, on)| *on).map(|(n, _)| *n).collect();
            edit::set_value(d, &k.adblock_lans, Value::Array(lans))?;
        }
        Ok(())
    })
});

fn on_off(b: bool) -> &'static str {
    if b { "on" } else { "off" }
}

post_handler!(dns_lists, dns_page, |app, form| {
    let allow = edit::domain_list(field(form, "allow"))?;
    let deny = edit::domain_list(field(form, "deny"))?;
    let k = app.cfg.keys.clone();
    let summary = format!("DNS lists: {} allowed, {} blocked", allow.len(), deny.len());
    queue_edit_to(app, Target::Routerd, summary, "/dns", |d| {
        edit::set_value(d, &k.adblock_allow, edit::str_array(&allow))?;
        edit::set_value(d, &k.adblock_deny, edit::str_array(&deny))
    })
});

/// This boot's id (see `Request::Reboot`); None where it cannot be read.
fn boot_id() -> Option<String> {
    std::fs::read_to_string(crate::apply::BOOT_ID).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

post_handler!(reboot, system_page, |app, form| {
    if field(form, "confirm") != "yes" {
        return Err("confirm the reboot first".into());
    }
    queue_to(app, "Reboot".into(), Request::Reboot { boot_id: boot_id() }, "/system")
});

post_handler!(poweroff, system_page, |app, form| {
    if field(form, "confirm") != "shut down" {
        return Err("type \"shut down\" to confirm".into());
    }
    queue_to(app, "Shut down".into(), Request::PowerOff { boot_id: boot_id() }, "/system")
});

// ---- Telegram access: queued for `rweb apply`, which edits botd.toml / alertd.toml itself

fn current(app: &App, t: Target) -> Result<String, String> {
    let path = app.file(t);
    std::fs::read_to_string(path).map_err(|e| format!("{} is not readable: {e}", path.display()))
}

/// Allow or remove a chat: checked here on the current botd.toml (the same edit root makes), then
/// queued as the intent, not as a file.
fn queue_chat(app: &App, op: ChatOp, id: i64) -> Result<Response, String> {
    edit::telegram_chats(&current(app, Target::Botd)?, op, id)?;
    let summary = match op {
        ChatOp::Allow => format!("Telegram: chat {id} allowed"),
        ChatOp::Remove => format!("Telegram: chat {id} removed"),
    };
    queue_to(app, summary, Request::TelegramChat { op, chat_id: id }, "/telegram")
}

fn alert_chat_now(app: &App) -> Option<i64> {
    app.doc(Target::Alertd).and_then(|d| edit::alert_chat(&d).ok().flatten())
}

post_handler!(tg_allow, telegram_page, |app, form| {
    let id = edit::chat_id(field(form, "chat_id"))?;
    queue_chat(app, ChatOp::Allow, id)
});

post_handler!(tg_add, telegram_page, |app, form| {
    let id = edit::chat_id(field(form, "chat_id"))?;
    queue_chat(app, ChatOp::Allow, id)
});

post_handler!(tg_remove, telegram_page, |app, form| {
    let id = edit::chat_id(field(form, "chat_id"))?;
    if alert_chat_now(app) == Some(id) {
        return Err(format!("chat {id} gets the temperature alerts: choose another chat for them first"));
    }
    queue_chat(app, ChatOp::Remove, id)
});

post_handler!(tg_ignore, telegram_page, |app, form| {
    let id = edit::chat_id(field(form, "chat_id"))?;
    telegram::ignore(&app.state_dir, id, now_unix()).map_err(|e| format!("cannot save the ignore list: {e}"))?;
    eprintln!("rweb: telegram request from chat {id} hidden");
    Ok(Redirect::to("/telegram?ignored=1").into_response())
});

post_handler!(tg_alerts, telegram_page, |app, form| {
    let id = edit::chat_id(field(form, "chat_id"))?;
    let conf = edit::telegram_conf(&edit::parse_doc(&current(app, Target::Botd)?)?)?;
    if !conf.allowed.contains(&id) {
        return Err(format!("chat {id} is not an allowed chat: allow it first"));
    }
    edit::set_alert_chat(&current(app, Target::Alertd)?, id)?;
    queue_to(app, format!("Temperature alerts go to chat {id}"), Request::AlertChat { chat_id: id }, "/telegram")
});

// ------------------------------------------------------------------ Wi-Fi band, SQM, UPnP

post_handler!(wifi_band, wifi_page, |app, form| {
    let band = field(form, "band");
    let order = match band {
        "5" => ["5", "2.4"],
        "2.4" => ["2.4", "5"],
        _ => return Err("choose 5 GHz or 2.4 GHz".into()),
    };
    let key = app.cfg.keys.ap_bands.clone();
    queue_edit_to(app, Target::Ap, format!("Wi-Fi band: {band} GHz preferred"), "/wifi", |d| {
        if pages::preferred_band(d, &app.cfg.keys) == band {
            return Err(format!("{band} GHz is already the preferred band"));
        }
        let a: toml_edit::Array = order.iter().copied().collect();
        edit::set_value(d, &key, Value::Array(a))
    })
});

const QUEUED: &str = "Change queued. It is applied within a few seconds; see Changes for the result.";

fn sqm_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    sqm_view(app, h, csrf, err, None)
}

fn sqm_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>) -> Response {
    let doc = app.doc_state(Target::Sqm);
    let body = netpages::sqm(doc.as_ref().map_err(Option::as_deref), &status::load(&app.cfg.status.sqmd), app.sqm_hint(), now_unix(), csrf, err);
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: "SQM", active: "/sqm", toast, ..Default::default() }, &body)
}

async fn sqm_get(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    sqm_view(&app, &headers, &csrf, None, q.contains_key("queued").then_some(QUEUED))
}

post_handler!(sqm_save, sqm_page, |app, form| {
    let on = field(form, "enabled") == "1";
    let down = netpages::parse_mbit(field(form, "down"), "Download")?;
    let up = netpages::parse_mbit(field(form, "up"), "Upload")?;
    if on && down == 0 && up == 0 {
        return Err("with both rates at 0 nothing would be shaped: set at least one, or switch SQM off".into());
    }
    let auto = field(form, "auto") == "1";
    // each shaped direction's range; without `auto` only to keep what was typed
    let mut ranges = Vec::new();
    let mut words = Vec::new();
    for (key, name, what, kbit) in [("download", "down", "download", down), ("upload", "up", "upload", up)] {
        let end = |e: &str, title: &str| netpages::parse_mbit(field(form, &format!("{name}_{e}")), &format!("{title} {what}"));
        match (end("min", "Lowest"), end("max", "Highest")) {
            _ if kbit == 0 => words.push(format!("not shaped {name}")),
            (Ok(lo), Ok(hi)) if lo > 0 && lo <= hi => {
                ranges.push((format!("{key}_min_kbit"), lo));
                ranges.push((format!("{key}_max_kbit"), hi));
                words.push(format!("{} to {} {name}", netpages::kbit_text(lo as u64), netpages::kbit_text(hi as u64)));
            }
            (Err(e), _) | (_, Err(e)) if auto => return Err(e),
            _ if auto => return Err(format!("the lowest {what} speed must be more than 0 and not above the highest")),
            _ => {}
        }
    }
    let summary = match (on, auto) {
        (false, _) => "SQM off".into(),
        (_, true) => format!("SQM on, automatic: {}", words.join(", ")),
        _ => format!("SQM on: {} down, {} up", netpages::kbit_text(down as u64), netpages::kbit_text(up as u64)),
    };
    queue_edit_to(app, Target::Sqm, summary, "/sqm", |d| {
        edit::set_value(d, "enabled", Value::from(on))?;
        edit::set_value(d, "download_kbit", Value::from(down))?;
        edit::set_value(d, "upload_kbit", Value::from(up))?;
        // an older sqmd refuses these keys: a file that never had them gets them only with the switch
        if auto || d.contains_key("auto") {
            edit::set_value(d, "auto", Value::from(auto))?;
            for (k, v) in &ranges {
                edit::set_value(d, k, Value::from(*v))?;
            }
        }
        Ok(())
    })
});

fn upnp_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    upnp_view(app, h, csrf, err, None)
}

fn upnp_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>) -> Response {
    let now = now_unix();
    let doc = app.doc_state(Target::Upnp);
    let fw = app.doc(Target::Firewall);
    let body = netpages::upnp(doc.as_ref().map_err(Option::as_deref), fw.as_ref(), &status::load(&app.cfg.status.upnpd), now, csrf, err);
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: "UPnP", active: "/upnp", toast, ..Default::default() }, &body)
}

async fn upnp_get(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    upnp_view(&app, &headers, &csrf, None, q.contains_key("queued").then_some("Change queued. If the firewall changes too, reload this page and confirm it within two minutes."))
}

post_handler!(upnp_switch, upnp_page, |app, form| {
    let on = match field(form, "enabled") {
        "1" => true,
        "0" => false,
        _ => return Err("bad value for enabled".into()),
    };
    let doc = app.doc_state(Target::Upnp).map_err(|e| e.unwrap_or_else(|| "upnpd is not installed (on the board: sudo deploy upnp)".into()))?;
    let fw_on = app.doc(Target::Firewall).and_then(|d| edit::get_bool(&d, "upnp.enabled")).unwrap_or(false);
    if edit::get_bool(&doc, "enabled").unwrap_or(false) == on && (fw_on == on || !app.file(Target::Firewall).exists()) {
        return Err(format!("UPnP is already {}", on_off(on)));
    }
    queue_to(app, format!("UPnP {}", on_off(on)), Request::Upnp { enabled: on }, "/upnp")
});

// ------------------------------------------------------------------ Diagnostics

fn diag_view(app: &App, h: &HeaderMap, csrf: &str, job_id: Option<&str>, err: Option<&str>, f: Option<tools::DiagForm>) -> Response {
    let now = now_unix();
    let jobs = app.jobs();
    let job = job_id.and_then(|id| jobs.get(id));
    let recent = jobs.recent();
    let default = tools::DiagForm { kind: Kind::Ping, family: Family::Auto, host: "" };
    let from_job = job.filter(|j| j.req.kind != Kind::Check).map(|j| tools::DiagForm { kind: j.req.kind, family: j.req.family, host: &j.req.host });
    let f = f.or(from_job).unwrap_or(default);
    let body = tools::diag_page(job, &recent, &f, now, csrf, err);
    let refresh = job.is_some_and(|j| j.verdict.is_none()).then_some(1);
    let path = job.map(|j| format!("/diag?job={}", j.id));
    let r = render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: "Diagnostics", active: "/diag", refresh, path: path.as_deref(), ..Default::default() }, &body);
    drop(jobs);
    r
}

async fn diag_get(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    let job = q.get("job").filter(|j| j.len() == 16 && j.bytes().all(|b| b.is_ascii_hexdigit())).cloned();
    if let Some(j) = &job {
        if app.jobs().get(j).is_none() {
            return diag_view(&app, &headers, &csrf, None, Some("That run is gone (runs are kept until rweb restarts, the last 8)."), None);
        }
    }
    diag_view(&app, &headers, &csrf, job.as_deref(), None, None)
}

/// Run one diagnostic in the background; the page shows it as it comes.
async fn run_job(app: Arc<App>, id: String, req: Req) {
    let sock = app.cfg.diag.socket.clone();
    let (a2, id2) = (app.clone(), id.clone());
    let r = tokio::time::timeout(Duration::from_secs(diag::TIMEOUT_S), tools::talk(&sock, &req, move |l| a2.jobs().line(&id2, l)))
        .await
        .unwrap_or_else(|_| Err(format!("no result within {} s", diag::TIMEOUT_S)));
    eprintln!("rweb: diagnostic {} {}: {}", req.kind.key(), req.host, r.as_ref().map(|()| "ok".to_string()).unwrap_or_else(|e| e.clone()));
    app.jobs().finish(&id, r, now_unix());
}

async fn diag_run(State(app): S, headers: HeaderMap, Form(form): F) -> Response {
    let csrf = match require_post(&app, &headers, &form) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let kind = Kind::parse(field(&form, "kind"));
    let family = match field(&form, "family") {
        "" => Some(Family::Auto),
        f => Family::parse(f),
    };
    let host = field(&form, "host");
    let req = match (kind, family) {
        (Some(k), Some(f)) => Req::new(k, f, host),
        _ => Err("choose a test and an IP version".into()),
    };
    let req = match req {
        Ok(r) => r,
        Err(e) => {
            let f = tools::DiagForm { kind: kind.filter(|k| *k != Kind::Check).unwrap_or(Kind::Ping), family: family.unwrap_or(Family::Auto), host };
            return diag_view(&app, &headers, &csrf, None, Some(&e), Some(f));
        }
    };
    let id = {
        let mut jobs = app.jobs();
        if jobs.busy() {
            drop(jobs);
            return diag_view(&app, &headers, &csrf, None, Some("A diagnostic is still running: wait for it to finish."), None);
        }
        jobs.start(req.clone(), now_unix())
    };
    tokio::spawn(run_job(app.clone(), id.clone(), req));
    Redirect::to(&format!("/diag?job={id}")).into_response()
}

// ------------------------------------------------------------------ Backup and restore

/// The admin password again (a backup with the secrets, a restore): rate-limited like the login.
/// `rweb apply` checks it once more against rweb.passwd itself.
async fn check_password(app: &App, ip: std::net::IpAddr, pw: &str) -> Result<(), String> {
    let Some(hash) = app.passwd_hash.clone() else { return Err("no admin password is set".into()) };
    if let Err(wait) = app.lock().limiter.check(ip, Instant::now()) {
        return Err(format!("Too many wrong passwords. Try again in {} s.", wait.as_secs().max(1)));
    }
    if pw.is_empty() {
        return Err("type the admin password".into());
    }
    let p = pw.to_string();
    let ok = tokio::task::spawn_blocking(move || p.len() <= 256 && auth::verify_password(&hash, &p)).await.unwrap_or(false);
    if !ok {
        app.lock().limiter.fail(ip, Instant::now());
        eprintln!("rweb: wrong admin password from {ip} (backup/restore)");
        return Err("wrong admin password".into());
    }
    Ok(())
}

/// The settings files rweb can read (the 0644 configs), for a plain backup.
fn plain_files(app: &App) -> std::collections::BTreeMap<String, String> {
    backup::catalog(&app.cfg)
        .into_iter()
        .filter(|i| !i.secret())
        .filter_map(|i| {
            std::fs::symlink_metadata(&i.path).ok().filter(|m| m.is_file() && m.len() <= backup::MAX_FILE_BYTES as u64)?;
            Some((i.name, std::fs::read_to_string(&i.path).ok()?))
        })
        .collect()
}

fn attachment(name: &str, data: Vec<u8>) -> Response {
    let disp = format!("attachment; filename=\"{name}\"");
    let mut r = ([(header::CONTENT_TYPE, "application/json")], data).into_response();
    if let Ok(v) = HeaderValue::from_str(&disp) {
        r.headers_mut().insert(header::CONTENT_DISPOSITION, v);
    }
    r
}

/// A request queued this long ago without a result: `rweb apply` is not picking it up (the page
/// stops reloading itself then).
const APPLY_WAIT_S: u64 = 120;

fn waited_too_long(id: &str, now: u64) -> bool {
    id.get(..12).and_then(|t| t.parse::<u64>().ok()).is_some_and(|t| now.saturating_sub(t) > APPLY_WAIT_S)
}

fn result_of(app: &App, id: &str) -> Option<pending::ResultRec> {
    pending::results(&app.state_dir, pending::KEEP_RESULTS).into_iter().find(|r| r.id == id)
}

fn backup_view(app: &App, h: &HeaderMap, csrf: &str, prepared: Option<&str>, err: Option<&str>) -> Response {
    restore::prune(&app.state_dir, now_unix());
    let have = plain_files(app);
    let files: Vec<String> = backup::catalog(&app.cfg).into_iter().filter(|i| have.contains_key(&i.name)).map(|i| i.name.rsplit('/').next().unwrap_or(&i.name).to_string()).collect();
    let state = prepared.filter(|id| pending::valid_id(id)).map(|id| {
        let p = match result_of(app, id) {
            None if waited_too_long(id, now_unix()) => tools::Prepared::Failed(STALLED.into()),
            None => tools::Prepared::Waiting,
            Some(r) if !r.ok => tools::Prepared::Failed(r.message),
            Some(_) if pending::backups_dir(&app.state_dir).join(format!("{id}.json")).exists() => tools::Prepared::Ready,
            Some(_) => tools::Prepared::Gone,
        };
        (id.to_string(), p)
    });
    let refresh = matches!(state, Some((_, tools::Prepared::Waiting))).then_some(1);
    let body = tools::backup_page(&files, state.as_ref().map(|(i, p)| (i.as_str(), p)), csrf, err);
    let path = prepared.map(|p| format!("/backup?prepared={p}"));
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: "Backup", active: "/backup", refresh, path: path.as_deref().map(safe_next), ..Default::default() }, &body)
}

async fn backup_get(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    backup_view(&app, &headers, &csrf, q.get("prepared").map(String::as_str), None)
}

async fn backup_download(State(app): S, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Form(form): F) -> Response {
    let csrf = match require_post(&app, &headers, &form) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let host = app.host();
    let now = now_unix();
    if field(&form, "secrets") != "1" {
        let files = plain_files(&app);
        if files.is_empty() {
            return backup_view(&app, &headers, &csrf, None, Some("none of the settings files exist yet"));
        }
        eprintln!("rweb: backup downloaded ({} files, no secrets)", files.len());
        return attachment(&backup::file_name(&host, now, false), backup::Bundle::new(&host, now, false, files).to_json());
    }
    let pw = field(&form, "password");
    if let Err(e) = check_password(&app, peer.ip(), pw).await {
        return backup_view(&app, &headers, &csrf, None, Some(&e));
    }
    match enqueue(&app, "Backup with passwords and keys".into(), Request::Backup { password: pw.to_string() }) {
        Ok(id) => Redirect::to(&format!("/backup?prepared={id}")).into_response(),
        Err(e) => backup_view(&app, &headers, &csrf, None, Some(&e)),
    }
}

async fn backup_fetch(State(app): S, headers: HeaderMap, Form(form): F) -> Response {
    let csrf = match require_post(&app, &headers, &form) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let id = field(&form, "id");
    if !pending::valid_id(id) || !result_of(&app, id).is_some_and(|r| r.ok) {
        return backup_view(&app, &headers, &csrf, None, Some("no such backup"));
    }
    let path = pending::backups_dir(&app.state_dir).join(format!("{id}.json"));
    let data = match pending::read_untrusted(&path, backup::MAX_BUNDLE_BYTES as u64 * 2) {
        Ok(d) => d,
        Err(_) => return backup_view(&app, &headers, &csrf, Some(id), None),
    };
    // one download only
    let _ = std::fs::remove_file(&path);
    eprintln!("rweb: backup with passwords and keys downloaded ({id})");
    attachment(&backup::file_name(&app.host(), now_unix(), true), data)
}

/// Stage an upload (checked like `rweb apply` will) and queue its check.
fn stage(app: &App, data: &[u8]) -> Result<String, String> {
    let (b, items) = backup::parse(&app.cfg, data)?;
    pending::ensure_dirs(&app.state_dir).map_err(|e| format!("cannot keep the upload: {e}"))?;
    let id = pending::new_id(now_unix());
    pending::write_atomic(&pending::restore_dir(&app.state_dir).join(format!("{id}.json")), data, 0o600).map_err(|e| format!("cannot keep the upload: {e}"))?;
    let summary = format!("Backup check: {} from {}", crate::ui::count(items.len(), "file"), backup::shown(&b.host));
    enqueue_id(app, id, summary, Request::RestoreCheck)
}

async fn restore_upload(State(app): S, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let csrf = match require(&app, &headers) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let ct = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    let parts = match backup::multipart(ct, &body) {
        Ok(p) => p,
        Err(e) => {
            // without a valid form the CSRF token cannot be read: refuse like any bad form
            return (StatusCode::BAD_REQUEST, format!("{e}\n")).into_response();
        }
    };
    let token = parts.iter().find(|p| p.name == "csrf").map(|p| String::from_utf8_lossy(&p.data).into_owned());
    if !token.is_some_and(|t| auth::ct_eq(&t, &csrf)) {
        return (StatusCode::FORBIDDEN, "stale or missing form token: reload the page and try again\n").into_response();
    }
    let Some(file) = parts.iter().find(|p| p.name == "file" && !p.data.is_empty()) else {
        return backup_view(&app, &headers, &csrf, None, Some("choose a backup file first"));
    };
    match stage(&app, &file.data) {
        Ok(id) => Redirect::to(&format!("/backup/restore?id={id}")).into_response(),
        Err(e) => backup_view(&app, &headers, &csrf, None, Some(&e)),
    }
}

/// What a restore of the staged bundle would do, file by file (rweb's own reading; `rweb apply`
/// decides again).
fn restore_rows(app: &App, b: &backup::Bundle, items: &[backup::Item]) -> Vec<tools::RestoreRow> {
    use backup::{Change, Daemon, FileDiff, Kind as BK};
    items
        .iter()
        .map(|it| {
            let content = b.files.get(&it.name).map(String::as_str).unwrap_or("");
            let mut r = tools::RestoreRow { name: it.name.clone(), what: String::new(), diff: None, skip: None, refused: None };
            match it.kind {
                BK::Toml(Daemon::Rweb) => {
                    r.what = Daemon::Rweb.label().into();
                    r.skip = Some("not restored from the web page: it says what this page may change (copy it on the board if needed)".into());
                }
                BK::Toml(d) => {
                    r.what = d.label().into();
                    let cur = std::fs::read_to_string(&it.path).ok();
                    if cur.is_none() && d.checker(&app.cfg).is_some_and(|(p, _)| !p.exists()) {
                        r.skip = Some(format!("{} is not installed here", d.label()));
                    } else {
                        if let Err(e) = backup::path_rule(&app.cfg, &it.name, cur.as_deref(), content) {
                            r.refused = Some(e);
                        }
                        r.diff = Some(backup::diff(cur.as_deref(), content));
                    }
                }
                BK::Secret(s) => {
                    r.what = s.label().into();
                    r.diff = Some(FileDiff { change: if it.path.exists() { Change::Secret } else { Change::New }, keys: Vec::new(), added: content.lines().count(), removed: 0 });
                }
            }
            r
        })
        .collect()
}

fn staged(app: &App, id: &str) -> Result<(backup::Bundle, Vec<backup::Item>), String> {
    if !pending::valid_id(id) {
        return Err("no such backup".into());
    }
    let data = pending::read_untrusted(&pending::restore_dir(&app.state_dir).join(format!("{id}.json")), backup::MAX_BUNDLE_BYTES as u64).map_err(|_| "That backup is gone (uploads are kept for an hour): upload it again.".to_string())?;
    backup::parse(&app.cfg, &data)
}

fn restore_view(app: &App, h: &HeaderMap, csrf: &str, id: &str, err: Option<&str>) -> Response {
    let (b, items) = match staged(app, id) {
        Ok(x) => x,
        Err(e) => return backup_view(app, h, csrf, None, Some(&e)),
    };
    let rows = restore_rows(app, &b, &items);
    let check = match result_of(app, id) {
        None if waited_too_long(id, now_unix()) => tools::CheckState::Failed(STALLED.into()),
        None => tools::CheckState::Pending,
        Some(r) if r.ok => tools::CheckState::Passed(r.message),
        Some(r) => tools::CheckState::Failed(r.message),
    };
    let (y, m, d, hh, mm) = backup::utc(b.created);
    let origin = format!("{}, {y:04}-{m:02}-{d:02} {hh:02}:{mm:02} UTC{}", backup::shown(&b.host), if b.secrets { ", with passwords and keys" } else { "" });
    let refresh = matches!(check, tools::CheckState::Pending).then_some(1);
    let body = tools::restore_page(id, &origin, &rows, &check, csrf, err);
    let path = format!("/backup/restore?id={id}");
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: "Restore", active: "/backup", refresh, path: Some(safe_next(&path)), ..Default::default() }, &body)
}

async fn restore_get(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    let id = q.get("id").cloned().unwrap_or_default();
    restore_view(&app, &headers, &csrf, &id, None)
}

async fn restore_apply(State(app): S, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Form(form): F) -> Response {
    let csrf = match require_post(&app, &headers, &form) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let id = field(&form, "id").to_string();
    let (b, items) = match staged(&app, &id) {
        Ok(x) => x,
        Err(e) => return backup_view(&app, &headers, &csrf, None, Some(&e)),
    };
    let rows = restore_rows(&app, &b, &items);
    if let Some(r) = rows.iter().find_map(|r| r.refused.clone()) {
        return restore_view(&app, &headers, &csrf, &id, Some(&r));
    }
    if !result_of(&app, &id).is_some_and(|r| r.ok) {
        return restore_view(&app, &headers, &csrf, &id, Some("the backup has not passed its check (yet)"));
    }
    if let Err(e) = check_password(&app, peer.ip(), field(&form, "password")).await {
        return restore_view(&app, &headers, &csrf, &id, Some(&e));
    }
    let n = rows.iter().filter(|r| r.skip.is_none() && r.diff.as_ref().is_some_and(|d| d.change != backup::Change::Unchanged)).count();
    match enqueue(&app, format!("Restore of the backup from {} ({})", backup::shown(&b.host), crate::ui::count(n, "file")), Request::Restore { staged: id.clone(), password: field(&form, "password").to_string() }) {
        Ok(id) => back_with("/changes", &id),
        Err(e) => restore_view(&app, &headers, &csrf, &id, Some(&e)),
    }
}

// ------------------------------------------------------------------ serving

fn write_stats(path: &Path, data: &[u8]) {
    if let Err(e) = pending::write_atomic(path, data, 0o600) {
        eprintln!("rweb: stats: saving {}: {e}", path.display());
    }
}

/// Samples every [stats] interval_s and saves every 15 min; the stop handler saves the rest.
async fn sampler(app: Arc<App>) {
    let mut tick = tokio::time::interval(Duration::from_secs(app.cfg.stats.interval_s));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let t0 = Instant::now();
    let mut saved = Instant::now();
    loop {
        tick.tick().await;
        let raw = sample::collect(&app.cfg.status);
        app.stats().tick(&raw, t0.elapsed().as_secs_f64(), now_unix());
        if saved.elapsed() >= Duration::from_secs(stats::SAVE_EVERY_S) {
            saved = Instant::now();
            let (path, data) = (app.stats_file.clone(), app.stats().to_json(now_unix()));
            let _ = tokio::task::spawn_blocking(move || write_stats(&path, &data)).await;
        }
    }
}

/// The LAN address appears when apd brings the AP up: wait for it instead of failing.
async fn bind_when_up(addr: SocketAddr) -> std::io::Result<tokio::net::TcpListener> {
    let mut tries = 0u32;
    loop {
        match tokio::net::TcpListener::bind(addr).await {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == std::io::ErrorKind::AddrNotAvailable => {
                if tries % 15 == 0 {
                    eprintln!("rweb: {addr} not available yet ({e}); waiting for the LAN address");
                }
                tries += 1;
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// SIGTERM (systemctl stop). Never returns if the handler cannot be installed.
async fn stopped(sig: &mut Option<tokio::signal::unix::Signal>) {
    match sig {
        Some(s) => {
            s.recv().await;
        }
        None => std::future::pending::<()>().await,
    }
}

pub async fn serve(app: Arc<App>) -> std::io::Result<()> {
    let addr = app.cfg.listen;
    // installed first, so that a stop while waiting for the LAN address still saves the statistics
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()).ok();
    if app.cfg.stats.enabled {
        app.load_stats();
        tokio::spawn(sampler(app.clone()));
    }
    // uploaded backups and prepared ones with the secrets: gone after an hour, also when no one looks
    let pruner = app.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(300));
        loop {
            tick.tick().await;
            restore::prune(&pruner.state_dir, now_unix());
        }
    });
    let listener = tokio::select! {
        l = bind_when_up(addr) => l?,
        () = stopped(&mut term) => {
            app.save_stats();
            return Ok(());
        }
    };
    eprintln!(
        "rweb {} listening on http://{addr}/ ({})",
        env!("CARGO_PKG_VERSION"),
        if app.passwd_hash.is_some() { "password set" } else { "no password yet: run sudo rweb passwd" }
    );
    let on_stop = app.clone();
    let shutdown = async move {
        stopped(&mut term).await;
        on_stop.save_stats();
    };
    axum::serve(listener, router(app).into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown)
        .await
}

mod policy;
mod sys;
mod ddns;
mod vpn;

#[cfg(test)]
mod tests;
