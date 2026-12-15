//! Routes of the Dynamic DNS page (ddnsd): settings, on/off, "update now". Every change is one
//! intent (`Request::Ddns`) that `rweb apply` (root) makes on the current ddns.toml; the token or
//! password travels only inside it.

use super::*;
use crate::ddns::{self, DdnsChange, SecretChoice, Settings};
use crate::ddnspages;

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/ddns", get(ddns_get))
        .route("/ddns/save", post(ddns_save))
        .route("/ddns/enable", post(ddns_enable))
        .route("/ddns/update", post(ddns_update))
}

const QUEUED: &str = "Change queued. It is applied within a few seconds; see Changes for the result.";

fn ddns_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>) -> Response {
    let doc = app.doc_state(Target::Ddns);
    let st = status::load(&app.cfg.status.ddnsd);
    let body = ddnspages::page(doc.as_ref().map_err(Option::as_deref), &st, now_unix(), csrf, err);
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: "Dynamic DNS", active: "/ddns", toast, ..Default::default() }, &body)
}

fn ddns_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    ddns_view(app, h, csrf, err, None)
}

async fn ddns_get(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    ddns_view(&app, &headers, &csrf, None, q.contains_key("queued").then_some(QUEUED))
}

fn current(app: &App) -> Result<Settings, String> {
    app.doc(Target::Ddns).map(|d| ddns::current(&d)).ok_or_else(|| "ddnsd is not installed (on the board: sudo deploy ddns)".to_string())
}

post_handler!(ddns_save, ddns_page, |app, form| {
    let cur = current(app)?;
    let num = |k: &str, what: &str| -> Result<u64, String> { field(form, k).trim().parse::<u64>().map_err(|_| format!("{what}: a number")) };
    let s = Settings {
        enabled: field(form, "enabled") == "1",
        provider: field(form, "provider").to_string(),
        hostname: field(form, "hostname").to_string(),
        ipv4: field(form, "ipv4") == "1",
        ipv6: field(form, "ipv6") == "1",
        interval_s: num("interval_min", "Check interval")?.saturating_mul(60),
        force_days: num("force_days", "Refresh days")?,
        zone: field(form, "zone").to_string(),
        proxied: field(form, "proxied") == "1",
        ttl: u32::try_from(num("ttl", "TTL")?).map_err(|_| "TTL: 1 or 60 to 86400")?,
        server: field(form, "server").to_string(),
        username: field(form, "username").to_string(),
        url: field(form, "url").to_string(),
    }
    .validate()?;
    let typed = field(form, "secret");
    let secret = if typed.trim().is_empty() {
        if !cur.provider.is_empty() && cur.destination() != s.destination() {
            return Err("a new provider, server, zone or URL needs the token or password again".into());
        }
        SecretChoice::Keep
    } else {
        SecretChoice::Set(ddns::secret(typed)?)
    };
    let summary = format!("Dynamic DNS: {} via {}{}{}", s.hostname, s.provider, if s.enabled { "" } else { " (off)" }, if matches!(secret, SecretChoice::Set(_)) { ", new token" } else { "" });
    queue_to(app, summary, Request::Ddns { change: DdnsChange::Set { settings: s, secret } }, "/ddns?queued=1")
});

post_handler!(ddns_enable, ddns_page, |app, form| {
    let cur = current(app)?;
    let enabled = field(form, "enabled") == "1";
    if enabled == cur.enabled {
        return Err(format!("Dynamic DNS is already {}", if enabled { "on" } else { "off" }));
    }
    if enabled && cur.provider.is_empty() {
        return Err("fill in the settings first (provider, host name, token)".into());
    }
    queue_to(app, format!("Dynamic DNS switched {}", if enabled { "on" } else { "off" }), Request::Ddns { change: DdnsChange::Enable { enabled } }, "/ddns?queued=1")
});

post_handler!(ddns_update, ddns_page, |app, _form| {
    let cur = current(app)?;
    if !cur.enabled {
        return Err("Dynamic DNS is off".into());
    }
    queue_to(app, "Dynamic DNS: update now".into(), Request::Ddns { change: DdnsChange::UpdateNow }, "/ddns?queued=1")
});
