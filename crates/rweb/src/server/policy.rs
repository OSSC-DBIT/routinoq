//! Routes of the Security pages (access control, parental controls, IP & MAC binding, DMZ), the
//! Network pages for address reservation and static routes, and the Devices page's Block button.
//! Every change is an intent (`Request::Policy`) that `rweb apply` makes on the current files.

use super::*;
use crate::ui;
use crate::pending::{AccessList, Change, IpMacSpec, ResultRec, WindowSpec};
use crate::policypages::{self, Ctx};

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/clients/block", post(clients_block))
        .route("/clients/unblock", post(clients_unblock))
        .route("/clients/server-allow", post(clients_server_allow))
        .route("/clients/server-remove", post(clients_server_remove))
        .route("/access", get(access_get))
        .route("/access/add", post(access_add))
        .route("/access/remove", post(access_remove))
        .route("/access/mode", post(access_mode))
        .route("/parental", get(parental_get))
        .route("/parental/profile", get(profile_get))
        .route("/parental/add", post(parental_add))
        .route("/parental/remove", post(parental_remove))
        .route("/parental/device", post(parental_device))
        .route("/parental/schedule", post(parental_schedule))
        .route("/parental/pause", post(parental_pause))
        .route("/parental/filter", post(parental_filter))
        .route("/ipmac", get(ipmac_get))
        .route("/ipmac/add", post(ipmac_add))
        .route("/ipmac/remove", post(ipmac_remove))
        .route("/ipmac/import", post(ipmac_import))
        .route("/dmz", get(dmz_get))
        .route("/dmz/save", post(dmz_save))
        .route("/server-access", get(server_get))
        .route("/server-access/mode", post(server_mode))
        .route("/server-access/add", post(server_add))
        .route("/server-access/remove", post(server_remove))
        .route("/server-access/hosts", post(server_hosts))
        .route("/berserk", get(berserk_get))
        .route("/berserk/start", post(berserk_start))
        .route("/berserk/stop", post(berserk_stop))
        .route("/reservations", get(reservations_get))
        .route("/reservations/add", post(reservations_add))
        .route("/reservations/remove", post(reservations_remove))
        .route("/routes", get(routes_get))
        .route("/routes/add", post(routes_add))
        .route("/routes/remove", post(routes_remove))
}

const QUEUED_FW: &str = "Change queued. It is applied within a few seconds: then reload this page and confirm the change within two minutes, or it rolls back.";
const QUEUED_RD: &str = "Change queued. DHCP and DNS restart with it within a few seconds; see Changes for the result.";

/// The files, the snapshot and the time the pages are drawn from.
struct Parts {
    s: Snapshot,
    fw: Option<DocumentMut>,
    rd: Option<DocumentMut>,
    tz: rtime::Tz,
    results: Vec<ResultRec>,
    now: i64,
}

fn parts(app: &App) -> Parts {
    Parts { s: app.snapshot(), fw: app.doc(Target::Firewall), rd: app.doc(Target::Routerd), tz: app.tz(), results: pending::results(&app.state_dir, 30), now: now_unix() as i64 }
}

impl Parts {
    fn ctx<'a>(&'a self, csrf: &'a str, err: Option<&'a str>, peer: SocketAddr, confirm: bool) -> Ctx<'a> {
        Ctx {
            s: &self.s,
            fw: self.fw.as_ref(),
            rd: self.rd.as_ref(),
            tz: &self.tz,
            now: self.now,
            me: policypages::mac_of_ip(&self.s, &peer.ip().to_string()),
            pending: if confirm { pages::firewall_pending(&self.results, self.now as u64) } else { None },
            lapsed: if confirm { pages::firewall_lapsed(&self.results, self.now as u64) } else { None },
            csrf,
            err,
        }
    }
}

/// A page's title, its nav entry, and the path the theme form comes back to.
struct Where<'a> {
    title: &'a str,
    active: &'a str,
    path: Option<&'a str>,
}

fn view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>, w: Where, body: &str) -> Response {
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title: w.title, active: w.active, toast, path: w.path, ..Default::default() }, body)
}

/// The Devices page, with Block / Unblock and why a device has no network.
pub(super) fn clients_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, peer: SocketAddr, queued: bool) -> Response {
    let p = parts(app);
    let c = p.ctx(csrf, err, peer, true);
    let pol = pages::DevicePolicy {
        csrf,
        access: p.fw.as_ref().map(crate::policy::access),
        server: p.fw.as_ref().map(crate::policy::server).unwrap_or_default(),
        profiles: p.fw.as_ref().map(|f| crate::policy::profiles(f, None)).unwrap_or_default(),
        tz: &p.tz,
        now: p.now,
        me: c.me.clone(),
    };
    let mut body = String::new();
    if let Some(e) = err {
        body.push_str(&ui::error_box(e));
    }
    if let Some(r) = c.lapsed {
        body.push_str(&pages::lapsed_card(csrf, r));
    }
    body.push_str(&pages::clients(&p.s, &pol));
    view(app, h, csrf, err, queued.then_some(QUEUED_FW), Where { title: "Devices", active: "/clients", path: None }, &body)
}

macro_rules! page_get {
    ($name:ident, $title:literal, $active:literal, $toast:expr, |$app:ident, $c:ident| $body:expr) => {
        async fn $name(State($app): S, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Query(q): Q) -> Response {
            let csrf = auth_or_return!($app, headers);
            let p = parts(&$app);
            let $c = p.ctx(&csrf, None, peer, true);
            let body: String = $body;
            let toast = q.contains_key("queued").then_some($toast);
            view(&$app, &headers, &csrf, None, toast, Where { title: $title, active: $active, path: None }, &body)
        }
    };
}

page_get!(access_get, "Access control", "/access", QUEUED_FW, |app, c| policypages::access(&c));
page_get!(parental_get, "Parental controls", "/parental", QUEUED_FW, |app, c| policypages::parental(&c));
page_get!(ipmac_get, "IP & MAC binding", "/ipmac", QUEUED_FW, |app, c| policypages::ipmac(&c));
page_get!(dmz_get, "DMZ", "/dmz", QUEUED_FW, |app, c| policypages::dmz(&c));
page_get!(server_get, "Server access", "/server-access", QUEUED_FW, |app, c| policypages::server_access(&c));
page_get!(berserk_get, "Berserk mode", "/berserk", QUEUED_FW, |app, c| policypages::berserk(&c, app.cfg.berserk_s));
page_get!(reservations_get, "Address reservation", "/reservations", QUEUED_RD, |app, c| policypages::reservations(&c));
page_get!(routes_get, "Static routes", "/routes", QUEUED_RD, |app, c| policypages::routes(&c, &policypages::kernel_routes(&app.cfg.status.proc_root)));

async fn profile_get(State(app): S, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    let name = q.get("name").cloned().unwrap_or_default();
    profile_view(&app, &headers, &csrf, None, peer, &name, q.contains_key("queued"))
}

fn profile_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, peer: SocketAddr, name: &str, queued: bool) -> Response {
    let p = parts(app);
    let c = p.ctx(csrf, err, peer, true);
    let body = policypages::profile(&c, name);
    let path = format!("/parental/profile?name={}", if crate::policy::profile_name(name).is_ok() { name } else { "" });
    view(app, h, csrf, err, queued.then_some(QUEUED_FW), Where { title: "Parental controls", active: "/parental", path: Some(safe_next(&path)) }, &body)
}

/// The error view of each page (the page again, with the message).
fn page_for(app: &App, h: &HeaderMap, csrf: &str, err: &str, peer: SocketAddr, route: &str, form: &HashMap<String, String>) -> Response {
    let p = parts(app);
    let c = p.ctx(csrf, Some(err), peer, true);
    let (title, active, body) = match route {
        "/access" => ("Access control", "/access", policypages::access(&c)),
        "/parental" => ("Parental controls", "/parental", policypages::parental(&c)),
        "/parental/profile" => return profile_view(app, h, csrf, Some(err), peer, field(form, "name"), false),
        "/ipmac" => ("IP & MAC binding", "/ipmac", policypages::ipmac(&c)),
        "/dmz" => ("DMZ", "/dmz", policypages::dmz(&c)),
        "/server-access" => ("Server access", "/server-access", policypages::server_access(&c)),
        "/berserk" => ("Berserk mode", "/berserk", policypages::berserk(&c, app.cfg.berserk_s)),
        "/reservations" => ("Address reservation", "/reservations", policypages::reservations(&c)),
        "/routes" => ("Static routes", "/routes", policypages::routes(&c, &policypages::kernel_routes(&app.cfg.status.proc_root))),
        _ => return clients_view(app, h, csrf, Some(err), peer, false),
    };
    view(app, h, csrf, Some(err), None, Where { title, active, path: None }, &body)
}

/// Check the change on the current files (the same plan and guard `rweb apply` runs) and queue it.
fn queue_change(app: &App, change: Change, back: &str) -> Result<Response, String> {
    let read = |t: Target| std::fs::read_to_string(app.file(t)).ok();
    let (fw, rd) = (read(Target::Firewall), read(Target::Routerd));
    let plan = crate::policy::plan(fw.as_deref(), rd.as_deref(), &change)?;
    if let (Some(new), Some(cur)) = (&plan.firewall, &fw) {
        guard::allowed_change(Target::Firewall, cur, new, &app.cfg.keys)?;
    }
    if let (Some(new), Some(cur)) = (&plan.routerd, &rd) {
        guard::allowed_change(Target::Routerd, cur, new, &app.cfg.keys)?;
    }
    // say who it is about: the device's name, where the summary has only its address
    let snap = app.snapshot();
    let mut summary = plan.summary;
    for k in crate::policypages::known_devices(&snap) {
        if let Some(n) = k.name.filter(|_| summary.contains(&k.mac)) {
            summary = summary.replace(&k.mac, &n);
        }
    }
    queue_to(app, summary, Request::Policy { change }, back)
}

/// POST handlers that know the admin's own device (`me`, from the request's address).
macro_rules! policy_post {
    ($name:ident, $route:literal, |$app:ident, $form:ident, $me:ident| $body:block) => {
        async fn $name(State(app): S, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Form(form): F) -> Response {
            fn inner($app: &App, $form: &HashMap<String, String>, $me: Option<String>) -> Result<Response, String> $body
            let csrf = match require_post(&app, &headers, &form) {
                Ok(c) => c,
                Err(r) => return r,
            };
            let me = policypages::mac_of_ip(&app.snapshot(), &peer.ip().to_string());
            match inner(&app, &form, me) {
                Ok(r) => r,
                Err(e) => page_for(&app, &headers, &csrf, &e, peer, $route, &form),
            }
        }
    };
}

/// The device a form names: the typed MAC, else the picked one.
fn device_mac(form: &HashMap<String, String>) -> Result<String, String> {
    let typed = field(form, "mac").trim();
    let picked = field(form, "device").trim();
    match (typed.is_empty(), picked.is_empty()) {
        (false, _) => crate::policy::mac(typed),
        (true, false) => crate::policy::mac(picked),
        (true, true) => Err("choose a device, or type its MAC address".into()),
    }
}

fn list_of(form: &HashMap<String, String>) -> Result<AccessList, String> {
    match field(form, "list") {
        "block" => Ok(AccessList::Block),
        "allow" => Ok(AccessList::Allow),
        _ => Err("bad list".into()),
    }
}

fn not_me(mac: &str, me: &Option<String>) -> Result<(), String> {
    if me.as_deref() == Some(mac) {
        return Err(format!("{mac} is the device you are using: blocking it would lock you out of this page"));
    }
    Ok(())
}

// ---- Devices page

policy_post!(clients_block, "/clients", |app, form, me| {
    let mac = crate::policy::mac(field(form, "mac"))?;
    not_me(&mac, &me)?;
    queue_change(app, Change::AccessAdd { list: AccessList::Block, mac, enforce: true }, "/clients")
});

policy_post!(clients_unblock, "/clients", |app, form, me| {
    let _ = me;
    let mac = crate::policy::mac(field(form, "mac"))?;
    queue_change(app, Change::AccessRemove { list: AccessList::Block, mac }, "/clients")
});

policy_post!(clients_server_allow, "/clients", |app, form, me| {
    let _ = me;
    let mac = crate::policy::mac(field(form, "mac"))?;
    queue_change(app, Change::ServerAdd { mac, enforce: true }, "/clients")
});

policy_post!(clients_server_remove, "/clients", |app, form, me| {
    let _ = me;
    let mac = crate::policy::mac(field(form, "mac"))?;
    queue_change(app, Change::ServerRemove { mac }, "/clients")
});

// ---- access control

policy_post!(access_add, "/access", |app, form, me| {
    let list = list_of(form)?;
    let mac = device_mac(form)?;
    if list == AccessList::Block {
        not_me(&mac, &me)?;
    }
    queue_change(app, Change::AccessAdd { list, mac, enforce: false }, "/access")
});

policy_post!(access_remove, "/access", |app, form, me| {
    let list = list_of(form)?;
    let mac = crate::policy::mac(field(form, "mac"))?;
    if list == AccessList::Allow && me.as_deref() == Some(mac.as_str()) {
        let enforced = app.doc(Target::Firewall).map(|d| crate::policy::access(&d)).is_some_and(|a| a.enforced().is_some_and(|(m, _)| m == AccessList::Allow));
        if enforced {
            return Err("that is the device you are using: with the allow list in force you would lock yourself out".into());
        }
    }
    queue_change(app, Change::AccessRemove { list, mac }, "/access")
});

policy_post!(access_mode, "/access", |app, form, me| {
    let (enabled, mode) = match field(form, "mode") {
        "off" => (false, AccessList::Block),
        "block" => (true, AccessList::Block),
        "allow" => (true, AccessList::Allow),
        _ => return Err("choose off, block list or allow list".into()),
    };
    if enabled && mode == AccessList::Allow {
        let a = app.doc(Target::Firewall).map(|d| crate::policy::access(&d)).unwrap_or_default();
        match &me {
            Some(m) if a.allow.contains(m) => {}
            Some(m) => return Err(format!("this device ({m}) is not on the allow list: add it first, or you would lock yourself out")),
            None => return Err("the router cannot tell which device you are using (no DHCP lease for your address), so the allow list could lock you out: use the block list".into()),
        }
    }
    if let Some(me) = &me {
        if enabled && mode == AccessList::Block && app.doc(Target::Firewall).map(|d| crate::policy::access(&d)).is_some_and(|a| a.block.contains(me)) {
            return Err(format!("this device ({me}) is on the block list: remove it first"));
        }
    }
    queue_change(app, Change::AccessMode { enabled, mode }, "/access")
});

// ---- parental controls

fn profile_back(name: &str) -> String {
    format!("/parental/profile?name={}", if crate::policy::profile_name(name).is_ok() { name } else { "" })
}

policy_post!(parental_add, "/parental", |app, form, me| {
    let _ = me;
    let name = crate::policy::profile_name(field(form, "name"))?;
    queue_change(app, Change::ProfileAdd { name: name.clone() }, &profile_back(&name))
});

policy_post!(parental_remove, "/parental/profile", |app, form, me| {
    let _ = me;
    let name = crate::policy::profile_name(field(form, "name"))?;
    queue_change(app, Change::ProfileRemove { name }, "/parental")
});

policy_post!(parental_device, "/parental/profile", |app, form, me| {
    let _ = me;
    let name = crate::policy::profile_name(field(form, "name"))?;
    let add = match field(form, "op") {
        "add" => true,
        "remove" => false,
        _ => return Err("bad operation".into()),
    };
    let mac = if add { device_mac(form)? } else { crate::policy::mac(field(form, "mac"))? };
    queue_change(app, Change::ProfileDevice { name: name.clone(), mac, add }, &profile_back(&name))
});

/// The schedule editor's windows: w{i}_mon .. w{i}_sun, w{i}_from, w{i}_to, w{i}_del.
fn windows_of(form: &HashMap<String, String>) -> Result<Vec<WindowSpec>, String> {
    let n: usize = field(form, "count").parse().map_err(|_| "bad form")?;
    if n > crate::policy::MAX_WINDOWS + 1 {
        return Err("too many windows".into());
    }
    let mut out = Vec::new();
    for i in 0..n {
        let g = |k: &str| field(form, &format!("w{i}_{k}")).trim().to_string();
        if g("del") == "1" {
            continue;
        }
        let days: Vec<String> = rtime::DAY_KEYS.iter().filter(|d| g(d) == "1").map(|d| d.to_string()).collect();
        let (from, to) = (g("from"), g("to"));
        if days.is_empty() && from.is_empty() && to.is_empty() {
            continue; // the blank "add a window" row
        }
        if days.is_empty() {
            return Err(format!("window {}: choose at least one day", i + 1));
        }
        if from.is_empty() || to.is_empty() {
            return Err(format!("window {}: give both times", i + 1));
        }
        // <input type=time> may send seconds
        let hm = |t: &str| t.get(..5).unwrap_or(t).to_string();
        out.push(WindowSpec { days, from: hm(&from), to: hm(&to) });
    }
    crate::policy::windows(&out)?;
    Ok(out)
}

policy_post!(parental_schedule, "/parental/profile", |app, form, me| {
    let _ = me;
    let name = crate::policy::profile_name(field(form, "name"))?;
    let windows = windows_of(form)?;
    queue_change(app, Change::ProfileSchedule { name: name.clone(), windows }, &profile_back(&name))
});

/// "Pause until HH:MM": the next time the local clock shows it.
pub(super) fn next_local(tz: &rtime::Tz, now: i64, hm: &str) -> Result<i64, String> {
    let m = rtime::parse_hm(hm.get(..5).unwrap_or(hm), false)?;
    let l = tz.local(now).civil;
    let mut c = rtime::Civil { hour: u32::from(m / 60), minute: u32::from(m % 60), second: 0, ..l };
    let mut t = tz.to_utc(&c);
    if t <= now {
        let next = rtime::Civil::from_secs(c.to_secs() + 86_400);
        c = rtime::Civil { hour: c.hour, minute: c.minute, second: 0, ..next };
        t = tz.to_utc(&c);
    }
    Ok(t)
}

policy_post!(parental_pause, "/parental/profile", |app, form, me| {
    let _ = me;
    let name = crate::policy::profile_name(field(form, "name"))?;
    let now = now_unix() as i64;
    let (paused, until) = match field(form, "action") {
        "now" => (true, None),
        "1h" => (false, Some(now + 3600)),
        "2h" => (false, Some(now + 7200)),
        "until" => (false, Some(next_local(&app.tz(), now, field(form, "until"))?)),
        "resume" => (false, None),
        _ => return Err("choose how long to pause".into()),
    };
    let back = if field(form, "from") == "list" { "/parental".to_string() } else { profile_back(&name) };
    queue_change(app, Change::ProfilePause { name, paused, until }, &back)
});

policy_post!(parental_filter, "/parental/profile", |app, form, me| {
    let _ = me;
    let name = crate::policy::profile_name(field(form, "name"))?;
    let categories: Vec<String> = crate::policy::CATEGORIES.iter().filter(|(k, _)| field(form, &format!("cat_{k}")) == "1").map(|(k, _)| k.to_string()).collect();
    let block = edit::domain_list(field(form, "block"))?;
    let allow = edit::domain_list(field(form, "allow"))?;
    let safesearch = field(form, "safesearch") == "1";
    queue_change(app, Change::ProfileFilter { name: name.clone(), categories, block, allow, safesearch }, &profile_back(&name))
});

// ---- IP & MAC binding

fn not_my_address(ip: &str, mac: &str, app: &App, me: &Option<String>) -> Result<(), String> {
    let s = app.snapshot();
    if let Some(mine) = me {
        let my_ip = s.routerd.ok().and_then(|r| r.leases.iter().find(|l| crate::policy::mac(&l.mac).ok().as_deref() == Some(mine.as_str())).map(|l| l.ip.clone()));
        if my_ip.as_deref() == Some(ip.trim()) && mine != mac {
            return Err(format!("{} is the address of the device you are using: binding it to another MAC would lock you out", ip.trim()));
        }
    }
    Ok(())
}

policy_post!(ipmac_add, "/ipmac", |app, form, me| {
    let mac = crate::policy::mac(field(form, "mac"))?;
    let ip = field(form, "ip").trim().to_string();
    not_my_address(&ip, &mac, app, &me)?;
    let name = Some(field(form, "name").trim().to_string()).filter(|n| !n.is_empty());
    queue_change(app, Change::IpMacAdd { ip, mac, name }, "/ipmac")
});

policy_post!(ipmac_remove, "/ipmac", |app, form, me| {
    let _ = me;
    queue_change(app, Change::IpMacRemove { ip: field(form, "ip").trim().to_string() }, "/ipmac")
});

policy_post!(ipmac_import, "/ipmac", |app, form, me| {
    let _ = (form, me);
    let s = app.snapshot();
    let fw = app.doc(Target::Firewall);
    let binds = fw.as_ref().map(crate::policy::ipmac).unwrap_or_default();
    // only addresses of the lan and guest zones can be bound
    let nets: Vec<(std::net::Ipv4Addr, u8)> = fw.as_ref().map(|d| crate::policy::fw_subnets(d, "lan").into_iter().chain(crate::policy::fw_subnets(d, "guest")).collect()).unwrap_or_default();
    let inside = |ip: &str| nets.iter().any(|(n, p)| edit::ipv4_in(ip, *n, *p).is_ok());
    let pairs: Vec<IpMacSpec> = policypages::known_devices(&s)
        .into_iter()
        .filter(|k| k.ip.as_deref().is_some_and(inside) && !binds.iter().any(|b| b.mac == k.mac || Some(&b.ip) == k.ip.as_ref()))
        .map(|k| IpMacSpec { ip: k.ip.clone().unwrap_or_default(), mac: k.mac.clone(), name: k.name.clone().map(|n| n.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(32).collect()) })
        .collect();
    if pairs.is_empty() {
        return Err("every current device is bound already".into());
    }
    queue_change(app, Change::IpMacImport { pairs }, "/ipmac")
});

// ---- DMZ

// ---- server access

policy_post!(server_mode, "/server-access", |app, form, me| {
    let _ = me;
    let enabled = field(form, "enabled") == "1";
    queue_change(app, Change::ServerMode { enabled }, "/server-access")
});

policy_post!(berserk_start, "/berserk", |app, form, me| {
    let _ = (form, me);
    let until = now_unix() + app.cfg.berserk_s;
    queue_change(app, Change::Berserk { until: Some(until as i64) }, "/berserk")
});

policy_post!(berserk_stop, "/berserk", |app, form, me| {
    let _ = (form, me);
    queue_change(app, Change::Berserk { until: None }, "/berserk")
});

policy_post!(server_add, "/server-access", |app, form, me| {
    let _ = me;
    let mac = device_mac(form)?;
    queue_change(app, Change::ServerAdd { mac, enforce: false }, "/server-access")
});

policy_post!(server_remove, "/server-access", |app, form, me| {
    let _ = me;
    let mac = crate::policy::mac(field(form, "mac"))?;
    queue_change(app, Change::ServerRemove { mac }, "/server-access")
});

policy_post!(server_hosts, "/server-access", |app, form, me| {
    let _ = me;
    let hosts: Vec<String> = field(form, "hosts").split([',', '\n', ' ']).map(str::trim).filter(|h| !h.is_empty()).map(str::to_string).collect();
    if hosts.len() > crate::policy::MAX_SERVER_HOSTS {
        return Err(format!("at most {} addresses", crate::policy::MAX_SERVER_HOSTS));
    }
    queue_change(app, Change::ServerHosts { hosts }, "/server-access")
});

policy_post!(dmz_save, "/dmz", |app, form, me| {
    let _ = me;
    let enabled = field(form, "enabled") == "1";
    let typed = field(form, "host").trim();
    let host = if typed.is_empty() { field(form, "device").trim().to_string() } else { typed.to_string() };
    queue_change(app, Change::Dmz { enabled, host }, "/dmz")
});

// ---- address reservation, static routes (routerd)

policy_post!(reservations_add, "/reservations", |app, form, me| {
    let _ = me;
    let name = Some(field(form, "name").trim().to_string()).filter(|n| !n.is_empty());
    queue_change(app, Change::StaticAdd { mac: field(form, "mac").to_string(), ip: field(form, "ip").trim().to_string(), name }, "/reservations")
});

policy_post!(reservations_remove, "/reservations", |app, form, me| {
    let _ = me;
    queue_change(app, Change::StaticRemove { mac: field(form, "mac").to_string() }, "/reservations")
});

policy_post!(routes_add, "/routes", |app, form, me| {
    let _ = me;
    let lan = Some(field(form, "lan").trim().to_string()).filter(|l| !l.is_empty());
    let m = field(form, "metric").trim();
    let metric = if m.is_empty() { None } else { Some(m.parse::<u32>().map_err(|_| "the metric is a number 0 to 65535".to_string())?) };
    queue_change(app, Change::RouteAdd { dest: field(form, "dest").trim().to_string(), gateway: field(form, "gateway").trim().to_string(), lan, metric }, "/routes")
});

policy_post!(routes_remove, "/routes", |app, form, me| {
    let _ = me;
    queue_change(app, Change::RouteRemove { dest: field(form, "dest").trim().to_string() }, "/routes")
});
