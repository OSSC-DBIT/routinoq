//! Routes of the Wi-Fi schedule page and the System group's Time, System log, Administration and
//! LED pages, and the System page's scheduled reboot.

use super::*;
use crate::logreq::{self, LogReq};
use crate::status::{ApdStatus, LeddStatus};
use crate::syspages;
use crate::ui;

pub(super) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/wifi-schedule", get(wifi_schedule_get))
        .route("/wifi-schedule/add", post(wifi_schedule_add))
        .route("/wifi-schedule/remove", post(wifi_schedule_remove))
        .route("/wifi-schedule/guest", post(wifi_schedule_guest))
        .route("/time", get(time_get))
        .route("/time/zone", post(time_zone))
        .route("/time/ntp", post(time_ntp))
        .route("/logs", get(logs_get))
        .route("/admin", get(admin_get))
        .route("/admin/password", post(admin_password))
        .route("/admin/session", post(admin_session))
        .route("/led", get(led_get))
        .route("/led/save", post(led_save))
        .route("/led/demo", post(led_demo))
        .route("/system/reboot-schedule", post(reboot_schedule))
}

const QUEUED: &str = "Change queued. It is applied within a few seconds; see Changes for the result.";

/// A page: (title, the nav entry it lights).
fn show(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>, (title, active): (&str, &str), body: &str) -> Response {
    render(app, h, Some(csrf), Opts { code: Some(code_for(err)), title, active, toast, ..Default::default() }, body)
}

fn toast_of(q: &HashMap<String, String>) -> Option<&'static str> {
    q.contains_key("queued").then_some(QUEUED)
}

// ---- Wi-Fi schedule (ap.toml, the Wi-Fi page's whole-file edits)

fn wifi_schedule_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    wifi_schedule_view(app, h, csrf, err, None)
}

fn wifi_schedule_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>) -> Response {
    let st = status::load::<ApdStatus>(&app.cfg.status.apd);
    let body = syspages::wifi_schedule(app.doc(Target::Ap).as_ref(), st.ok().and_then(|a| a.schedule.as_ref()), &app.tz(), now_unix() as i64, csrf, err);
    show(app, h, csrf, err, toast, ("Wi-Fi schedule", "/wifi-schedule"), &body)
}

async fn wifi_schedule_get(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    wifi_schedule_view(&app, &headers, &csrf, None, toast_of(&q))
}

post_handler!(wifi_schedule_add, wifi_schedule_page, |app, form| {
    let nets: Vec<&str> = match field(form, "networks") {
        "guest" => vec!["guest"],
        "main" => vec!["main"],
        _ => return Err("choose the guest network or all Wi-Fi".into()),
    };
    let days = syspages::days_of(form, "s_");
    let (off, on) = (field(form, "s_from").get(..5).unwrap_or(""), field(form, "s_to").get(..5).unwrap_or(""));
    let w = rtime::Window::parse(&days, off, on)?;
    queue_edit_to(app, Target::Ap, format!("Wi-Fi schedule: {} off {}", if nets == ["main"] { "all Wi-Fi" } else { "guest network" }, w.label()), "/wifi-schedule?queued=1", |d| {
        if syspages::schedule_entries(d).len() >= 16 {
            return Err("at most 16 schedules".into());
        }
        let mut t = Table::new();
        t.insert("networks", Item::Value(edit::str_array(&nets.iter().map(|s| s.to_string()).collect::<Vec<_>>())));
        t.insert("days", Item::Value(edit::str_array(&w.days.keys().iter().map(|s| s.to_string()).collect::<Vec<_>>())));
        t.insert("off", Item::Value(Value::from(rtime::fmt_hm(w.from))));
        t.insert("on", Item::Value(Value::from(rtime::fmt_hm(w.to % 1440))));
        edit::append_table(d, "schedule", t)
    })
});

post_handler!(wifi_schedule_remove, wifi_schedule_page, |app, form| {
    let i: usize = field(form, "index").parse().map_err(|_| "bad schedule")?;
    queue_edit_to(app, Target::Ap, "Wi-Fi schedule removed".into(), "/wifi-schedule?queued=1", |d| {
        let a = d.as_table_mut().get_mut("schedule").and_then(Item::as_array_of_tables_mut).ok_or("there is no schedule")?;
        if i >= a.len() {
            return Err("that schedule is gone already".into());
        }
        a.remove(i);
        if a.is_empty() {
            d.as_table_mut().remove("schedule");
        }
        Ok(())
    })
});

post_handler!(wifi_schedule_guest, wifi_schedule_page, |app, form| {
    let now = now_unix() as i64;
    let k = app.cfg.keys.clone();
    match field(form, "action") {
        "start" => {
            let h: i64 = field(form, "hours").parse().ok().filter(|h| (1..=24).contains(h)).ok_or("choose 1 to 24 hours")?;
            queue_edit_to(app, Target::Ap, format!("Guest Wi-Fi on for {h} h"), "/wifi-schedule?queued=1", |d| {
                if d.as_table().get("guest").and_then(Item::as_table).is_none() {
                    return Err("there is no guest network: set it up on the Wi-Fi page first".into());
                }
                edit::set_value(d, &k.guest_enabled, Value::from(true))?;
                edit::set_value(d, "guest.until", Value::from(now + h * 3600))
            })
        }
        "clear" => queue_edit_to(app, Target::Ap, "Guest Wi-Fi: no time limit".into(), "/wifi-schedule?queued=1", |d| {
            let g = d.as_table_mut().get_mut("guest").and_then(Item::as_table_mut).ok_or("there is no guest network")?;
            if g.remove("until").is_none() {
                return Err("the guest network has no time limit".into());
            }
            Ok(())
        }),
        _ => Err("bad action".into()),
    }
});

// ---- Time

fn time_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    time_view(app, h, csrf, err, None)
}

fn time_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>) -> Response {
    let tz = app.tz();
    let zones = rtime::zone_names(&app.cfg.status.zoneinfo);
    let servers = app.doc(Target::Wand).map(|d| edit::get_str_array(&d, "time.servers").unwrap_or_else(|| vec!["pool.ntp.org".into(), "time.cloudflare.com".into()]));
    let wand = status::load::<status::WandState>(&app.cfg.status.wand);
    let results = pending::results(&app.state_dir, 30);
    let now = now_unix();
    let mut body = String::new();
    if let Some(p) = pages::firewall_pending(&results, now) {
        body.push_str(&pages::confirm_card(csrf, p, now));
    }
    if let Some(l) = pages::firewall_lapsed(&results, now) {
        body.push_str(&pages::lapsed_card(csrf, l));
    }
    body.push_str(&syspages::time(&tz, now as i64, &zones, servers, wand.ok().map(|w| &w.time), csrf, err));
    show(app, h, csrf, err, toast, ("Time", "/time"), &body)
}

async fn time_get(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    time_view(&app, &headers, &csrf, None, toast_of(&q))
}

post_handler!(time_zone, time_page, |app, form| {
    let zone = field(form, "zone").trim().to_string();
    if !rtime::valid_name(&zone) || rtime::Tz::named(&app.cfg.status.zoneinfo, &zone).is_err() {
        return Err(format!("{:?} is not a time zone of this system", zone.chars().take(40).collect::<String>()));
    }
    if app.tz().name == zone {
        return Err(format!("the time zone is already {zone}"));
    }
    queue_to(app, format!("Time zone set to {zone}"), Request::TimeZone { zone }, "/time?queued=1")
});

post_handler!(time_ntp, time_page, |app, form| {
    let mut servers = Vec::new();
    for l in field(form, "servers").lines().map(str::trim).filter(|l| !l.is_empty()) {
        let s = if l.parse::<std::net::Ipv4Addr>().is_ok() { l.to_string() } else { edit::domain(l)? };
        if !servers.contains(&s) {
            servers.push(s);
        }
    }
    if servers.is_empty() || servers.len() > 8 {
        return Err("give 1 to 8 time servers".into());
    }
    let summary = format!("Time servers: {}", servers.join(", "));
    queue_edit_to(app, Target::Wand, summary, "/time?queued=1", |d| edit::set_value(d, "time.servers", edit::str_array(&servers)))
});

// ---- System log (rweb-log helper)

/// One journal read from rweb-log.socket: the lines, or why not.
pub(super) async fn read_log(socket: &Path, req: &LogReq) -> Result<Vec<String>, String> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
    let talk = async {
        let mut s = tokio::net::UnixStream::connect(socket).await.map_err(|e| format!("the log helper is not available ({}: {e}); on the board: sudo deploy web", socket.display()))?;
        s.write_all(format!("{}\n", req.line()).as_bytes()).await.map_err(|e| format!("sending the request: {e}"))?;
        let mut rd = tokio::io::BufReader::new(s.take(512 * 1024));
        let mut out = Vec::new();
        let mut buf = Vec::new();
        loop {
            buf.clear();
            if rd.read_until(b'\n', &mut buf).await.map_err(|e| format!("reading: {e}"))? == 0 {
                return Err("the helper stopped without a result".to_string());
            }
            let line = String::from_utf8_lossy(&buf);
            let line = line.trim_end_matches(['\n', '\r']);
            if let Some(v) = line.strip_prefix(logreq::END) {
                return match v.strip_prefix("fail: ") {
                    Some(e) => Err(e.to_string()),
                    None => Ok(out),
                };
            }
            if out.len() < logreq::MAX_LINES as usize {
                out.push(logreq::clean(line));
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(logreq::TIMEOUT_S + 2), talk).await.unwrap_or_else(|_| Err("no answer in time".into()))
}

async fn logs_get(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    let unit = q.get("unit").map(String::as_str).unwrap_or("all");
    let prio = q.get("prio").map(String::as_str).unwrap_or("info");
    let lines: u32 = q.get("n").and_then(|n| n.parse().ok()).unwrap_or(200);
    let filter: String = q.get("q").map(|s| s.chars().filter(|c| !c.is_control()).take(80).collect()).unwrap_or_default();
    let (req, err) = match LogReq::new(unit, prio, lines) {
        Ok(r) => (Some(r), None),
        Err(e) => (None, Some(e)),
    };
    let result = match &req {
        Some(r) => Some(read_log(&app.cfg.logs.socket, r).await),
        None => None,
    };
    let (u, p, n) = req.as_ref().map(|r| (r.unit.as_str(), r.prio.as_str(), r.lines)).unwrap_or(("all", "info", 200));
    let mut body = String::new();
    if let Some(e) = &err {
        body.push_str(&ui::error_box(e));
    }
    body.push_str(&syspages::logs(&syspages::LogView { unit: u, prio: p, lines: n, filter: &filter, result }));
    show(&app, &headers, &csrf, err.as_deref(), None, ("System log", "/logs"), &body)
}

// ---- Administration

fn admin_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    admin_view(app, h, csrf, err, None)
}

fn admin_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>) -> Response {
    let body = syspages::admin(app.cfg.session_idle_s, app.cfg.session_max_s, csrf, err);
    show(app, h, csrf, err, toast, ("Administration", "/admin"), &body)
}

async fn admin_get(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    admin_view(&app, &headers, &csrf, None, toast_of(&q))
}

async fn admin_password(State(app): S, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Form(form): F) -> Response {
    let csrf = match require_post(&app, &headers, &form) {
        Ok(c) => c,
        Err(r) => return r,
    };
    let (cur, new, new2) = (field(&form, "current"), field(&form, "new"), field(&form, "new2"));
    if new != new2 {
        return admin_view(&app, &headers, &csrf, Some("the two new passwords differ"), None);
    }
    if let Err(e) = auth::check_new_password(new) {
        return admin_view(&app, &headers, &csrf, Some(&e), None);
    }
    if let Err(e) = check_password(&app, peer.ip(), cur).await {
        return admin_view(&app, &headers, &csrf, Some(&e), None);
    }
    if cur == new {
        return admin_view(&app, &headers, &csrf, Some("the new password is the current one"), None);
    }
    let n = new.to_string();
    let hash = match tokio::task::spawn_blocking(move || auth::hash_password(&n)).await {
        Ok(Ok(h)) => h,
        _ => return admin_view(&app, &headers, &csrf, Some("could not hash the new password"), None),
    };
    match enqueue(&app, "Admin password changed".into(), Request::AdminPassword { current: cur.to_string(), new_hash: hash }) {
        Ok(_) => Redirect::to("/changes?queued=1").into_response(),
        Err(e) => admin_view(&app, &headers, &csrf, Some(&e), None),
    }
}

post_handler!(admin_session, admin_page, |app, form| {
    let m: u64 = field(form, "idle_min").parse().map_err(|_| "choose a timeout")?;
    let s = m * 60;
    if !(crate::sysapply::IDLE_MIN_S..=crate::sysapply::IDLE_MAX_S).contains(&s) || s > app.cfg.session_max_s {
        return Err(format!("the timeout is 5 min to {} h", app.cfg.session_max_s.min(crate::sysapply::IDLE_MAX_S) / 3600));
    }
    if s == app.cfg.session_idle_s {
        return Err("the session timeout is already that".into());
    }
    queue(app, format!("Session timeout: {m} min"), Request::SessionTimeout { idle_s: s })
});

// ---- LED

fn led_page(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>) -> Response {
    led_view(app, h, csrf, err, None, "")
}

fn led_view(app: &App, h: &HeaderMap, csrf: &str, err: Option<&str>, toast: Option<&str>, demo: &str) -> Response {
    let st = status::load::<LeddStatus>(&app.cfg.status.ledd);
    let (tz, now) = (app.tz(), now_unix() as i64);
    let mut body = syspages::led(app.doc(Target::Led).as_ref(), &st, &tz, now, csrf, err);
    if app.doc(Target::Led).is_some() {
        body.push_str(&syspages::led_demos(&st, demo, csrf, now, &tz));
    }
    show(app, h, csrf, err, toast, ("LED matrix", "/led"), &body)
}

async fn led_get(State(app): S, headers: HeaderMap, Query(q): Q) -> Response {
    let csrf = auth_or_return!(app, headers);
    let toast = if q.contains_key("played") { Some("Sent to the board") } else { toast_of(&q) };
    led_view(&app, &headers, &csrf, None, toast, q.get("demo").map_or("", String::as_str))
}

// The Demo card's buttons: one request for ledd, "<id> <target> <name>", replacing the last one. Only what
// ledd offers in its status is sent; ledd checks it again and plays it once.
post_handler!(led_demo, led_page, |app, form| {
    let (target, name) = (field(form, "target"), field(form, "name"));
    let st = status::load::<LeddStatus>(&app.cfg.status.ledd);
    let offered = st.ok().is_some_and(|s| {
        let list = match target {
            "matrix" => &s.demos.matrix,
            "lcd" => &s.demos.lcd,
            _ => return false,
        };
        list.iter().any(|(n, _)| n == name)
    });
    if !offered || name.is_empty() || !name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_') {
        return Err("that demo is not offered (is ledd running, and new enough?)".into());
    }
    write_demo(&app.cfg.files.led_demo, &format!("{} {target} {name}\n", demo_id())).map_err(|e| format!("could not leave the request for ledd: {e}"))?;
    Ok(Redirect::to(&format!("/led?demo={target}&played=1")).into_response())
});

/// Unique per request: the time in ms, and a counter for two in the same ms.
fn demo_id() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
    format!("{ms}-{}", N.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// Atomically, mode 0644 (ledd runs as another user).
fn write_demo(path: &std::path::Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    let tmp = path.with_extension("tmp");
    let r = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o644))?;
        std::fs::rename(&tmp, path)
    })();
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

post_handler!(led_save, led_page, |app, form| {
    let lvl = |k: &str| -> Result<i64, String> { field(form, k).parse::<i64>().ok().filter(|l| (0..=7).contains(l)).ok_or_else(|| "brightness is 0 to 7".to_string()) };
    let (b, nb) = (lvl("brightness")?, lvl("night_brightness")?);
    let night = field(form, "night") == "1";
    let days = syspages::days_of(form, "n_");
    let w = rtime::Window::parse(&days, field(form, "n_from").get(..5).unwrap_or(""), field(form, "n_to").get(..5).unwrap_or(""))?;
    let summary = if night { format!("LED: brightness {b}, night {nb} {}", w.label()) } else { format!("LED: brightness {b}, no night mode") };
    queue_edit_to(app, Target::Led, summary, "/led?queued=1", |d| {
        edit::set_value(d, "brightness", Value::from(b))?;
        edit::set_value(d, "night.enabled", Value::from(night))?;
        edit::set_value(d, "night.days", edit::str_array(&w.days.keys().iter().map(|s| s.to_string()).collect::<Vec<_>>()))?;
        edit::set_value(d, "night.from", Value::from(rtime::fmt_hm(w.from)))?;
        edit::set_value(d, "night.to", Value::from(rtime::fmt_hm(w.to % 1440)))?;
        edit::set_value(d, "night.brightness", Value::from(nb))
    })
});

// ---- System page: scheduled reboot

pub(super) fn reboot_now(app: &App) -> Option<(Vec<String>, String)> {
    std::fs::read_to_string(&app.cfg.files.reboot_timer).ok().and_then(|t| crate::sysapply::read_reboot_timer(&t))
}

post_handler!(reboot_schedule, system_page, |app, form| {
    if field(form, "enabled") != "1" {
        if reboot_now(app).is_none() {
            return Err("the scheduled reboot is already off".into());
        }
        return queue(app, "Scheduled reboot off".into(), Request::RebootSchedule { days: vec![], at: None });
    }
    let days = syspages::days_of(form, "r_");
    let at = field(form, "at").get(..5).unwrap_or("").to_string();
    let w = rtime::Window::parse(&days, &at, "24:00").map_err(|e| if days.is_empty() { "choose at least one day".to_string() } else { e })?;
    let label = format!("Scheduled reboot: {} at {at}", w.days.label());
    queue(app, label, Request::RebootSchedule { days, at: Some(at) })
});
