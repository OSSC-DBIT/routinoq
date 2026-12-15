//! Routes of the VPN page: the WireGuard server (read-only) and the VPN client (wgd `[client]`):
//! import a wg-quick .conf (pasted or uploaded: multipart, so it works without the script),
//! the manual form, options, on/off, remove. Every change is one intent (`Request::VpnClient`)
//! that `rweb apply` (root) makes on the current wireguard.toml and firewall.toml; the keys travel
//! only inside it.

use super::*;
use crate::vpnc::{self, KeyChoice, PskChoice, Settings, VpnChange};
use crate::vpnpages;

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/vpn", get(vpn_get))
        .route("/vpn/client/import", post(client_import))
        .route("/vpn/client/save", post(client_save))
        .route("/vpn/client/options", post(client_options))
        .route("/vpn/client/enable", post(client_enable))
        .route("/vpn/client/remove", post(client_remove))
}

const QUEUED: &str = "Change queued. It is applied within a few seconds; see Changes for the result (a firewall part needs Confirm).";

fn vpn_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>) -> Response {
    let now = now_unix();
    let results = pending::results(&app.state_dir, 30);
    let mut body = String::new();
    if let Some(e) = err {
        body.push_str(&crate::ui::error_box(e));
    }
    if let Some(p) = pages::firewall_pending(&results, now) {
        body.push_str(&pages::confirm_card(csrf, p, now));
    }
    if let Some(l) = pages::firewall_lapsed(&results, now) {
        body.push_str(&pages::lapsed_card(csrf, l));
    }
    let snap = app.snapshot();
    body.push_str(&pages::vpn(&snap));
    let wg = app.doc_state(Target::Wireguard);
    let fw = app.doc(Target::Firewall);
    let cur = wg.as_ref().ok().and_then(|d| vpnc::current(d, fw.as_ref()));
    let guest_zone = fw.as_ref().is_some_and(vpnc::has_guest_zone);
    body.push_str(&vpnpages::client(cur.as_ref(), wg.is_ok(), guest_zone, &snap.wgd, now, csrf));
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: "VPN", active: "/vpn", toast, ..Default::default() }, &body)
}

fn vpn_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    vpn_view(app, h, csrf, err, None)
}

async fn vpn_get(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    vpn_view(&app, &headers, &csrf, None, q.contains_key("queued").then_some(QUEUED))
}

fn guest_ok(app: &App, want: bool) -> Result<bool, String> {
    if want && !app.doc(Target::Firewall).as_ref().is_some_and(vpnc::has_guest_zone) {
        return Err("there is no guest network zone in the firewall".into());
    }
    Ok(want)
}

fn current(app: &App) -> Option<vpnc::Current> {
    let wg = app.doc(Target::Wireguard)?;
    vpnc::current(&wg, app.doc(Target::Firewall).as_ref())
}

fn split_list(s: &str) -> Vec<String> {
    s.split([',', '\n', ' ']).map(str::trim).filter(|x| !x.is_empty()).map(str::to_string).collect()
}

/// The import: a pasted or uploaded .conf, the mode (auto/split/full), kill switch, guest.
async fn client_import(State(app): S, headers: HeaderMap, body: axum::body::Bytes) -> Response {
    let csrf = match require(&app, &headers) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let ct = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("");
    let parts = match backup::multipart(ct, &body) {
        Ok(p) => p,
        Err(e) => return (StatusCode::BAD_REQUEST, format!("{e}\n")).into_response(),
    };
    let text = |name: &str| parts.iter().find(|p| p.name == name).map(|p| String::from_utf8_lossy(&p.data).into_owned()).unwrap_or_default();
    if !auth::ct_eq(&text("csrf"), &csrf) {
        return (StatusCode::FORBIDDEN, "stale or missing form token: reload the page and try again\n").into_response();
    }
    let r = (|| -> Result<Response, String> {
        let file = parts.iter().find(|p| p.name == "file" && !p.data.is_empty());
        let conf = match file {
            Some(f) => String::from_utf8(f.data.clone()).map_err(|_| "the uploaded file is not a text file".to_string())?,
            None => text("conf"),
        };
        if conf.trim().is_empty() {
            return Err("paste the config or choose the .conf file first".into());
        }
        let imp = vpnc::parse_conf(&conf)?;
        let mut s = imp.settings.clone();
        match text("mode").as_str() {
            "split" | "full" => s.mode = text("mode"),
            _ => {}
        }
        s.kill_switch = text("kill_switch") == "1";
        s.guest = guest_ok(&app, text("guest") == "1")?;
        let s = s.validate()?;
        let summary = format!(
            "VPN client: imported a config for {} ({} mode{}){}",
            s.endpoint,
            s.mode,
            if s.kill_switch { ", kill switch" } else { "" },
            if imp.ignored.is_empty() { String::new() } else { format!("; ignored: {}", imp.ignored.join(", ")) }
        );
        let change = VpnChange::Set {
            settings: s,
            private_key: KeyChoice::Set(imp.private_key.clone()),
            preshared_key: imp.preshared_key.clone().map_or(PskChoice::Remove, PskChoice::Set),
        };
        queue_to(&app, summary.chars().take(200).collect(), Request::VpnClient { change }, "/vpn?queued=1")
    })();
    match r {
        Ok(resp) => resp,
        Err(e) => vpn_page(&app, &headers, &csrf, Some(&e)),
    }
}

post_handler!(client_save, vpn_page, |app, form| {
    let cur = current(app);
    let num = |k: &str, what: &str| -> Result<u16, String> { field(form, k).trim().parse::<u16>().map_err(|_| format!("{what}: a number")) };
    let s = Settings {
        addresses: split_list(field(form, "address")),
        peer_public_key: field(form, "peer_public_key").trim().to_string(),
        endpoint: field(form, "endpoint").trim().to_string(),
        allowed_ips: split_list(field(form, "allowed_ips")),
        persistent_keepalive: num("keepalive", "Keepalive")?,
        dns: split_list(field(form, "dns")),
        mtu: num("mtu", "MTU")?,
        mode: if field(form, "mode") == "full" { "full".into() } else { "split".into() },
        kill_switch: field(form, "kill_switch") == "1",
        guest: guest_ok(app, field(form, "guest") == "1")?,
        enabled: cur.as_ref().is_none_or(|c| c.settings.enabled),
    }
    .validate()?;
    let pk = field(form, "private_key").trim();
    let private_key = if field(form, "new_key") == "1" {
        KeyChoice::Generate
    } else if !pk.is_empty() {
        KeyChoice::Set(vpnc::key(pk, "Private key")?)
    } else if cur.is_some() {
        KeyChoice::Keep
    } else {
        KeyChoice::Generate
    };
    let psk = field(form, "preshared_key").trim();
    let preshared_key = if field(form, "remove_psk") == "1" {
        PskChoice::Remove
    } else if !psk.is_empty() {
        PskChoice::Set(vpnc::key(psk, "Preshared key")?)
    } else {
        PskChoice::Keep
    };
    let summary = format!("VPN client: settings for {} ({} mode{})", s.endpoint, s.mode, if s.kill_switch { ", kill switch" } else { "" });
    queue_to(app, summary, Request::VpnClient { change: VpnChange::Set { settings: s, private_key, preshared_key } }, "/vpn?queued=1")
});

post_handler!(client_options, vpn_page, |app, form| {
    let c = current(app).ok_or("there is no VPN client yet")?;
    let mode = if field(form, "mode") == "full" { "full" } else { "split" }.to_string();
    let kill_switch = field(form, "kill_switch") == "1";
    let guest = guest_ok(app, field(form, "guest") == "1")?;
    // the same rules as root: full mode needs 0.0.0.0/0, split needs a remote network
    let mut s = c.settings.clone();
    s.mode = mode.clone();
    s.kill_switch = kill_switch;
    s.guest = guest;
    let s = s.validate()?;
    if (s.mode.as_str(), s.kill_switch, s.guest) == (c.settings.mode.as_str(), c.settings.kill_switch, c.settings.guest) {
        return Err("nothing changed".into());
    }
    let summary = format!("VPN client: {} mode{}{}", s.mode, if s.kill_switch { ", kill switch" } else { "" }, if s.guest { ", guest network too" } else { "" });
    queue_to(app, summary, Request::VpnClient { change: VpnChange::Options { mode, kill_switch: s.kill_switch, guest } }, "/vpn?queued=1")
});

post_handler!(client_enable, vpn_page, |app, form| {
    let c = current(app).ok_or("there is no VPN client yet")?;
    let enabled = field(form, "enabled") == "1";
    if enabled == c.settings.enabled {
        return Err(format!("the VPN client is already {}", if enabled { "on" } else { "off" }));
    }
    queue_to(app, format!("VPN client switched {}", if enabled { "on" } else { "off" }), Request::VpnClient { change: VpnChange::Enable { enabled } }, "/vpn?queued=1")
});

post_handler!(client_remove, vpn_page, |app, _form| {
    current(app).ok_or("there is no VPN client to remove")?;
    queue_to(app, "VPN client removed".into(), Request::VpnClient { change: VpnChange::Remove }, "/vpn?queued=1")
});
