//! The Wi-Fi schedule page and the System group's Time, System log, Administration and LED pages,
//! plus the scheduled-reboot card of the System page. Pure functions of what they are given.

use crate::html::{dur, esc};
use crate::logreq;
use crate::status::{ApdSchedule, Loaded, LeddStatus, TimeState};
use crate::ui::{self, Btn, Tone, badge, card, empty, error_box, field, form, group, note, row, row_html, warn};
use std::fmt::Write as _;
use toml_edit::{DocumentMut, Item};

fn when(tz: &rtime::Tz, t: i64, now: i64) -> String {
    crate::policy::local_when(tz, t, now)
}

/// The weekday chips + from/to of one window (the schedule forms), `prefix` like "w0_".
fn window_fields(prefix: &str, days: rtime::Days, from: &str, to: &str, from_label: &str, to_label: &str) -> String {
    let on: [bool; 7] = std::array::from_fn(|d| days.has(d as u8));
    format!(
        "<div class=\"win\">{}<div class=\"times\"><label><span>{}</span>{}</label><label><span>{}</span>{}</label></div></div>",
        ui::day_chips(prefix, &on),
        esc(from_label),
        ui::input("time", &format!("{prefix}from"), from, " required"),
        esc(to_label),
        ui::input("time", &format!("{prefix}to"), to, " required")
    )
}

/// Days from `{prefix}mon` .. `{prefix}sun` checkboxes.
pub fn days_of(form: &std::collections::HashMap<String, String>, prefix: &str) -> Vec<String> {
    rtime::DAY_KEYS.iter().filter(|d| form.get(&format!("{prefix}{d}")).is_some_and(|v| v == "1")).map(|d| d.to_string()).collect()
}

// ------------------------------------------------------------------ Wi-Fi schedule

#[derive(Debug, Clone, PartialEq)]
pub struct SchedEntry {
    pub networks: Vec<String>,
    pub window: rtime::Window,
}

pub fn schedule_entries(ap: &DocumentMut) -> Vec<SchedEntry> {
    ap.as_table()
        .get("schedule")
        .and_then(Item::as_array_of_tables)
        .map(|a| {
            a.iter()
                .filter_map(|t| {
                    let strs = |k: &str| t.get(k).and_then(Item::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect::<Vec<_>>()).unwrap_or_default();
                    Some(SchedEntry { networks: strs("networks"), window: rtime::Window::parse(&strs("days"), t.get("off")?.as_str()?, t.get("on")?.as_str()?).ok()? })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn nets_label(n: &[String]) -> &'static str {
    if n.iter().any(|x| x == "main") { "All Wi-Fi (main and guest)" } else { "Guest network" }
}

pub fn wifi_schedule(ap: Option<&DocumentMut>, st: Option<&ApdSchedule>, tz: &rtime::Tz, now: i64, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    let Some(doc) = ap else {
        out.push_str(&error_box("apd's config (ap.toml) is not readable; is apd installed?"));
        return out;
    };
    let guest = doc.as_table().get("guest").and_then(Item::as_table);
    let until = guest.and_then(|g| g.get("until")).and_then(Item::as_integer).filter(|u| *u > 0);
    let entries = schedule_entries(doc);
    // now
    let mut c = String::from("<div class=\"card\">");
    match st {
        Some(s) => {
            let next = s.next_change.map(|t| format!("; next change {}", when(tz, t, now))).unwrap_or_default();
            let why = match s.reason.as_deref() {
                Some("schedule") => " (schedule)",
                Some("time limit") => " (time limit)",
                _ => "",
            };
            c.push_str(&row_html(Some("wifi"), "Main network", Some(&format!("{}{why}{next}", if s.main == "on" { "On" } else { "Off" })), &if s.main == "on" { badge("On", Tone::Solid, true) } else { badge("Off", Tone::Line, false) }));
            c.push_str(&row_html(Some("users"), "Guest network", Some(match s.guest.as_str() { "on" => "On", "off" => "Off", _ => "Not set up" }), &if s.guest == "on" { badge("On", Tone::Solid, true) } else { badge("Off", Tone::Line, false) }));
        }
        None => c.push_str(&row(Some("wifi"), "Schedule", Some(if entries.is_empty() && until.is_none() { "No schedule: the Wi-Fi is always on" } else { "apd has not reported the schedule yet" }), None)),
    }
    c.push_str("</div>");
    out.push_str(&group("Now", &c, Some(&format!("Local time {} ({}).", tz.local(now).civil.hm(), tz.name))));
    // entries
    let mut sheets = String::new();
    let rows: Vec<(String, Vec<String>)> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let id = format!("ws-{i}");
            sheets.push_str(&ui::sheet(&id, "Remove this schedule?", &format!("{}: off {}", nets_label(&e.networks), e.window.label()), &form("/wifi-schedule/remove", csrf, "", &format!("{}{}", ui::hidden("index", &i.to_string()), ui::button("Remove", Btn::Destructive, Some("trash-2"), false)))));
            (String::new(), vec![esc(nets_label(&e.networks)), esc(&e.window.days.label()), esc(&format!("{} to {}", rtime::fmt_hm(e.window.from), rtime::fmt_hm(e.window.to % 1440))), ui::sheet_link(&id, "Remove", Btn::Ghost, Some("trash-2"), true)])
        })
        .collect();
    let list = if rows.is_empty() { card(&empty("calendar-clock", "No Wi-Fi schedule", Some("The Wi-Fi stays on all the time."))) } else { ui::table_html("", &["Networks", "Days", "Off", ""], &rows, true) };
    out.push_str(&group(&format!("Wi-Fi off times ({})", entries.len()), &list, None));
    out.push_str(&sheets);
    let add = form(
        "/wifi-schedule/add",
        csrf,
        "card",
        &format!(
            "{}{}{}{}",
            ui::radio_row("networks", "guest", "Guest network only", Some("The main network stays on"), true),
            ui::radio_row("networks", "main", "All Wi-Fi", Some("Both networks stop: no device can reach this page over Wi-Fi until it is back on"), false),
            window_fields("s_", rtime::Days::WEEKDAYS, "23:00", "06:00", "Off at", "On again at"),
            ui::actions(&ui::button("Add schedule", Btn::Primary, Some("plus"), false))
        ),
    );
    out.push_str(&group("Add an off time", &add, Some("An \"on again\" time not after the \"off\" time is the next day. apd stops and starts the networks itself, without restarting.")));
    // guest time limit
    match guest {
        None => out.push_str(&group("Guest network time limit", &card(&empty("users", "No guest network", Some("Set one up on the Wi-Fi page first."))), None)),
        Some(g) => {
            let on = g.get("enabled").and_then(Item::as_bool).unwrap_or(true);
            let state = match until {
                Some(u) if u > now && on => format!("On until {} ({} left)", when(tz, u, now), dur((u - now) as u64)),
                Some(_) if on => "Off: its time is up".into(),
                _ if on => "On, no time limit".into(),
                _ => "Off".into(),
            };
            let hours: Vec<(String, String, bool)> = [1, 2, 3, 4, 6, 8, 12, 24].iter().map(|h| (h.to_string(), format!("{h} h"), *h == 2)).collect();
            let inner = format!(
                "{}{}{}",
                row(Some("timer"), "Guest network", Some(&state), None),
                field("Turn the guest network on for", &ui::select("hours", &hours), None),
                ui::actions(&format!(
                    "{}{}",
                    if until.is_some() { ui::button_value("No time limit", Btn::Secondary, None, false, "action", "clear") } else { String::new() },
                    ui::button_value("Start", Btn::Primary, Some("play"), false, "action", "start")
                ))
            );
            out.push_str(&group("Guest network time limit", &form("/wifi-schedule/guest", csrf, "card", &inner), Some("The guest network turns off by itself when the time is up (for a party, a visit). It stays off until you turn it on again here or on the Wi-Fi page.")));
        }
    }
    out
}

// ------------------------------------------------------------------ Time

pub fn time(tz: &rtime::Tz, now: i64, zones: &[String], servers: Option<Vec<String>>, sync: Option<&TimeState>, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    let l = tz.local(now);
    let utc = rtime::Civil::from_secs(now);
    let sync_text = match sync {
        Some(t) if !t.enabled => "Off in wand (time.enabled = false)".to_string(),
        Some(t) if t.synced => format!("Synchronised with {}{}", t.server.as_deref().unwrap_or("a server"), t.offset_ms.map(|o| format!(" (last correction {o:.1} ms)")).unwrap_or_default()),
        Some(_) => "Not synchronised yet (the board has no clock battery: it waits for the uplink)".into(),
        None => "wand is not running".into(),
    };
    out.push_str(&group(
        "Now",
        &ui::kv(&[
            ("Local time", format!("{} {} {}", rtime::DAY_SHORT[usize::from(l.civil.weekday)], l.civil.ymd_hms(), l.abbr)),
            ("UTC", utc.ymd_hms()),
            ("Time zone", format!("{} ({}{})", tz.name, rtime::Tz::offset_label(l.utoff), if l.dst { ", daylight saving time" } else { "" })),
            ("Clock", sync_text),
        ]),
        None,
    ));
    let mut opts: Vec<(String, String, bool)> = zones.iter().map(|z| (z.clone(), z.replace('_', " "), *z == tz.name)).collect();
    // the zone in force may not be in the list (Etc/UTC on a fresh board): keep it selected
    if !zones.contains(&tz.name) {
        opts.insert(0, (tz.name.clone(), format!("{} (now)", tz.name.replace('_', " ")), true));
    }
    let zf = form(
        "/time/zone",
        csrf,
        "card",
        &format!("{}{}", field("Time zone", &ui::select("zone", &opts), Some("Parental-control times, the Wi-Fi schedule, the LED night mode and the scheduled reboot follow it.")), ui::actions(&ui::button("Save time zone", Btn::Primary, Some("save"), false))),
    );
    out.push_str(&group("Time zone", &zf, Some("With parental-control times set, the firewall is applied again (confirm it on the Firewall page).")));
    match servers {
        Some(list) => {
            let nf = form(
                "/time/ntp",
                csrf,
                "card",
                &format!(
                    "{}{}",
                    field("Time servers (one per line)", &format!("<textarea name=\"servers\" spellcheck=\"false\" autocapitalize=\"off\">{}</textarea>", esc(&list.join("\n"))), Some("Host names or IPv4 addresses, 1 to 8. Servers from the uplink's DHCP come first.")),
                    ui::actions(&ui::button("Save servers", Btn::Primary, Some("save"), false))
                ),
            );
            out.push_str(&group("Time servers (SNTP, wand)", &nf, Some("Saving restarts wand: the uplink reconnects within a few seconds.")));
        }
        None => out.push_str(&group("Time servers", &card(&empty("clock", "wand is not deployed", Some("The time servers are set in wand's wan.toml."))), None)),
    }
    out
}

// ------------------------------------------------------------------ System log

pub struct LogView<'a> {
    pub unit: &'a str,
    pub prio: &'a str,
    pub lines: u32,
    pub filter: &'a str,
    /// None: nothing asked yet; Some(Err): the helper failed.
    pub result: Option<Result<Vec<String>, String>>,
}

pub fn logs(v: &LogView) -> String {
    let mut out = String::new();
    let sel = |name: &str, items: &[(&str, &str)], cur: &str| ui::select(name, &items.iter().map(|(k, l)| (k.to_string(), l.to_string(), *k == cur)).collect::<Vec<_>>());
    let n: Vec<(String, String, bool)> = logreq::LINE_CHOICES.iter().map(|x| (x.to_string(), format!("last {x}"), *x == v.lines)).collect();
    let f = format!(
        "<form method=\"get\" action=\"/logs\" class=\"card\">{}{}{}{}{}</form>",
        field("Service", &sel("unit", logreq::UNITS, v.unit), None),
        field("Level", &sel("prio", logreq::PRIOS, v.prio), None),
        field("Lines", &ui::select("n", &n), None),
        field("Containing (optional)", &ui::input("search", "q", v.filter, " autocomplete=\"off\" spellcheck=\"false\" maxlength=\"80\""), Some("Plain text, not case-sensitive")),
        ui::actions(&ui::button("Show", Btn::Primary, Some("search"), false))
    );
    out.push_str(&group("Filter", &f, None));
    match &v.result {
        None => {}
        Some(Err(e)) => out.push_str(&error_box(&format!("The journal could not be read: {e}"))),
        Some(Ok(lines)) => {
            let q = v.filter.to_lowercase();
            let shown: Vec<&String> = lines.iter().filter(|l| q.is_empty() || l.to_lowercase().contains(&q)).collect();
            let text = shown.iter().map(|s| s.as_str()).collect::<Vec<_>>().join("\n");
            let title = format!("{} line(s){}", shown.len(), if q.is_empty() { String::new() } else { format!(" of {} containing \"{}\"", lines.len(), v.filter) });
            out.push_str(&group(&title, &if shown.is_empty() { card(&empty("scroll-text", "No lines", Some("Nothing matches; try another service or level."))) } else { ui::output(&text) }, Some("Newest last. Times are the board's (ISO 8601 with the offset).")));
        }
    }
    out
}

// ------------------------------------------------------------------ Administration

pub fn admin(idle_s: u64, max_s: u64, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    let pw = form(
        "/admin/password",
        csrf,
        "card",
        &format!(
            "{}{}{}{}",
            field("Current password", &ui::password("current", " autocomplete=\"current-password\" required"), None),
            field("New password (at least 10 characters)", &ui::password("new", " minlength=\"10\" maxlength=\"256\" autocomplete=\"new-password\" required"), None),
            field("Repeat it", &ui::password("new2", " autocomplete=\"new-password\" required"), None),
            ui::actions(&ui::button("Change password", Btn::Primary, Some("key-round"), false))
        ),
    );
    out.push_str(&group("Admin password", &pw, Some("The page restarts with the new password: everyone logs in again. Stored as an argon2id hash; the new password itself never reaches a file.")));
    let mins: Vec<(String, String, bool)> = [5u64, 10, 15, 30, 60, 120, 240, 480, 720].iter().filter(|m| **m * 60 <= max_s).map(|m| (m.to_string(), if *m >= 60 { format!("{} h", m / 60) } else { format!("{m} min") }, m * 60 == idle_s)).collect();
    let mut mins = mins;
    if !mins.iter().any(|m| m.2) {
        mins.push(((idle_s / 60).to_string(), format!("{} min (now)", idle_s / 60), true));
    }
    let st = form(
        "/admin/session",
        csrf,
        "card",
        &format!(
            "{}{}{}",
            row(Some("timer"), "Log out after", Some(&format!("{} without a request; at most {} in any case", dur(idle_s), dur(max_s))), None),
            field("Inactivity timeout", &ui::select("idle_min", &mins), None),
            ui::actions(&ui::button("Save timeout", Btn::Primary, Some("save"), false))
        ),
    );
    out.push_str(&group("Session timeout", &st, Some("Saved in rweb.toml (session_idle_s); the page restarts, so everyone logs in again.")));
    out
}

// ------------------------------------------------------------------ LED

pub struct LedConf {
    pub brightness: u8,
    pub night_on: bool,
    pub night: rtime::Window,
    pub night_level: u8,
}

pub fn led_conf(doc: &DocumentMut) -> LedConf {
    let lvl = |i: Option<&Item>, d: u8| i.and_then(Item::as_integer).map(|v| v.clamp(0, 7) as u8).unwrap_or(d);
    let n = doc.as_table().get("night").and_then(Item::as_table);
    let days: Vec<String> = n.and_then(|t| t.get("days")).and_then(Item::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_else(|| vec!["all".into()]);
    let from = n.and_then(|t| t.get("from")).and_then(Item::as_str).unwrap_or("22:00");
    let to = n.and_then(|t| t.get("to")).and_then(Item::as_str).unwrap_or("07:00");
    LedConf {
        brightness: lvl(doc.get("brightness"), 7),
        night_on: n.and_then(|t| t.get("enabled")).and_then(Item::as_bool).unwrap_or(false),
        night: rtime::Window::parse(&days, from, to).unwrap_or_else(|_| rtime::Window::parse(&["all"], "22:00", "07:00").expect("constant")),
        night_level: lvl(n.and_then(|t| t.get("brightness")), 0),
    }
}

fn level_label(l: u8) -> String {
    match l {
        0 => "Off".into(),
        7 => "7 (full)".into(),
        l => l.to_string(),
    }
}

/// The LED page's Demo card: a choice of the LED matrix (the default) or the LCD, and a button for each
/// thing ledd offers there (its status `demos`); a button asks ledd to play it on the board.
/// `sel`: "lcd" shows the LCD's buttons first (after a press there). Without JavaScript the choice is a
/// small GET form; app.js switches the buttons at once.
pub fn led_demos(st: &Loaded<LeddStatus>, sel: &str, csrf: &str, now: i64, tz: &rtime::Tz) -> String {
    let Some(s) = st.ok().filter(|s| !s.demos.matrix.is_empty() || !s.demos.lcd.is_empty()) else {
        return group("Demo", &card(&empty("lightbulb", "No demos yet", Some("The Demo buttons need ledd and the matrix sketch from 2026-12-16 (sketch v6)."))), None);
    };
    let lcd_first = sel == "lcd" && !s.demos.lcd.is_empty();
    let pick = format!(
        "<form method=\"get\" action=\"/led\" class=\"acts start demo-pick\"><label class=\"fld\"><span>Show on</span><span class=\"sel\"><select name=\"demo\" data-pane-switch=\"demo\">{}{}</select>{}</span></label>{}</form>",
        format_args!("<option value=\"matrix\"{}>LED matrix</option>", if lcd_first { "" } else { " selected" }),
        format_args!("<option value=\"lcd\"{}>LCD screen</option>", if lcd_first { " selected" } else { "" }),
        ui::icon("chevron-down"),
        ui::button("Show", Btn::Secondary, None, true)
    );
    let pane = |target: &str, items: &[(String, String)], hidden: bool| -> String {
        let mut b = String::new();
        for (name, label) in items {
            if name.len() <= 24 && name.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_') {
                b.push_str(&ui::button_value(label, Btn::Secondary, None, true, "name", name));
            }
        }
        format!(
            "<div data-pane=\"demo\" data-pane-value=\"{t}\"{}>{}</div>",
            if hidden { " hidden" } else { "" },
            form("/led/demo", csrf, "", &format!("<input type=\"hidden\" name=\"target\" value=\"{t}\"><div class=\"acts start\">{b}</div>", t = esc(target))),
            t = esc(target)
        )
    };
    let inner = format!("<div class=\"card\">{pick}{}{}</div>", pane("matrix", &s.demos.matrix, lcd_first), pane("lcd", &s.demos.lcd, !lcd_first));
    let last = match (&s.last_demo, s.last_demo_at) {
        (Some(d), Some(t)) => format!("Last: {d} ({}).", when(tz, t, now)),
        _ => String::new(),
    };
    group("Demo", &inner, Some(&format!("Plays on the board right away, cutting short what is playing; nothing is saved. At night (brightness 0) the matrix stays dark. {last}")))
}

pub fn led(doc: Option<&DocumentMut>, st: &Loaded<LeddStatus>, tz: &rtime::Tz, now: i64, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    let Some(doc) = doc else {
        out.push_str(&card(&empty("lightbulb", "ledd is not installed", Some("ledd sets the brightness of the 8x13 LED matrix and its night mode. On the board: sudo deploy led"))));
        return out;
    };
    let c = led_conf(doc);
    let mut now_c = String::from("<div class=\"card\">");
    match st {
        Loaded::Ok(s, _) => {
            let mcu_ok = s.mcu == "ok";
            let lvl = s.level.map(level_label).unwrap_or_else(|| "unknown".into());
            let detail = format!(
                "{}{}{}",
                if s.night { "Night mode" } else { "Normal" },
                s.next_change.map(|t| format!("; changes {}", when(tz, t, now))).unwrap_or_default(),
                if mcu_ok { String::new() } else { format!("; {}", s.mcu) }
            );
            now_c.push_str(&row_html(Some(if s.level == Some(0) { "lightbulb-off" } else { "lightbulb" }), &format!("Brightness {lvl}"), Some(&detail), &if mcu_ok { badge("MCU ok", Tone::Solid, true) } else { badge("MCU not reached", Tone::Line, false) }));
        }
        Loaded::Missing => now_c.push_str(&row(Some("lightbulb"), "ledd is not running", Some("The matrix keeps the brightness it has."), None)),
        Loaded::Bad(e) => now_c.push_str(&row(Some("lightbulb"), "ledd's status is unreadable", Some(e), None)),
    }
    now_c.push_str("</div>");
    out.push_str(&group("Now", &now_c, None));
    if let Loaded::Ok(s, _) = st {
        if s.mcu.contains("does not provide") {
            out.push_str(&warn("The MCU runs a sketch without the brightness control: it needs the night-mode sketch (system/mcu-matrix, flashed with flash-sketch-only)."));
        }
    }
    let levels = |cur: u8| -> Vec<(String, String, bool)> { (0..=7).map(|l| (l.to_string(), level_label(l), l == cur)).collect() };
    let inner = format!(
        "{}{}{}{}{}",
        field("Brightness", &ui::select("brightness", &levels(c.brightness)), Some("0 turns the matrix off")),
        ui::switch_row("night", "1", "Night mode", Some("Dim or turn the matrix off at night"), c.night_on),
        window_fields("n_", c.night.days, &rtime::fmt_hm(c.night.from), &rtime::fmt_hm(c.night.to % 1440), "From", "To"),
        field("Night brightness", &ui::select("night_brightness", &levels(c.night_level)), None),
        ui::actions(&ui::button("Save", Btn::Primary, Some("save"), false))
    );
    out.push_str(&group("LED matrix", &form("/led/save", csrf, "card", &inner), Some("A \"to\" time not after \"from\" is the next morning. Local time. Saving restarts ledd.")));
    out.push_str(&note("The matrix shows Tux: running while the router starts, then standing in the middle with now and then an animation, a heart when a device joins the Wi-Fi for the first time and a wave when a known one comes back (animations, hearts and waves: [effects] in led.toml). A 16x2 LCD on the MCU shows Tux, the time and the Wi-Fi ([lcd] in led.toml). After an MCU reset the matrix is at full brightness until ledd sets its level again, within 30 s."));
    out
}

// ------------------------------------------------------------------ System page: scheduled reboot

pub fn reboot_card(cur: Option<&(Vec<String>, String)>, csrf: &str) -> String {
    let (days, at, on) = match cur {
        Some((d, a)) => (rtime::Days::parse(d).unwrap_or(rtime::Days::ALL), a.clone(), true),
        None => (rtime::Days(1 << 6), "04:00".to_string(), false),
    };
    let state = if on { format!("{} at {at}", days.label()) } else { "Off".into() };
    let mut b = String::new();
    let _ = write!(
        b,
        "{}{}<div class=\"win\">{}<div class=\"times\"><label><span>At</span>{}</label></div></div>{}",
        row_html(Some("calendar-clock"), "Scheduled reboot", Some(&state), &if on { badge("On", Tone::Solid, false) } else { badge("Off", Tone::Line, false) }),
        ui::switch_row("enabled", "1", "Reboot on a schedule", Some("Wi-Fi and the internet are gone for about a minute each time"), on),
        ui::day_chips("r_", &std::array::from_fn(|d| days.has(d as u8))),
        ui::input("time", "at", &at, " required"),
        ui::actions(&ui::button("Save schedule", Btn::Primary, Some("save"), false))
    );
    group("Scheduled reboot", &form("/system/reboot-schedule", csrf, "card", &b), Some("A systemd timer (rweb-reboot.timer), in local time. A reboot missed while the router was off is not made up."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::tests::{HOSTILE, assert_clean};

    #[test]
    fn wifi_schedule_page() {
        let tz = rtime::Tz::fixed("Asia/Kolkata", 19_800);
        let ap: DocumentMut = "ssid = \"x\"\n[guest]\nssid = \"g\"\nuntil = 1797280000\n[[schedule]]\nnetworks = [\"guest\"]\ndays = [\"weekdays\"]\noff = \"23:00\"\non = \"06:00\"\n".parse().unwrap();
        let st = ApdSchedule { main: "on".into(), guest: "off".into(), reason: Some("schedule".into()), next_change: Some(1_797_280_000), guest_until: Some(1_797_280_000) };
        let p = wifi_schedule(Some(&ap), Some(&st), &tz, 1_797_271_200, "tok", None);
        assert!(p.contains("Guest network") && p.contains("Mon-Fri") && p.contains("23:00 to 06:00") && p.contains("On until Tue 01:56"), "{p}");
        assert_eq!(schedule_entries(&ap).len(), 1);
        assert!(p.contains("name=\"s_mon\" value=\"1\" checked") && p.contains("No time limit"), "{p}");
        let none: DocumentMut = "ssid = \"x\"\n".parse().unwrap();
        let p = wifi_schedule(Some(&none), None, &tz, 0, "tok", None);
        assert!(p.contains("No Wi-Fi schedule") && p.contains("No guest network"), "{p}");
        assert!(!wifi_schedule(None, None, &tz, 0, "tok", None).contains("<form"));
    }

    #[test]
    fn led_demo_card_escapes_what_ledd_offers() {
        use crate::status::LedDemos;
        let tz = rtime::Tz::fixed("Asia/Kolkata", 19_800);
        let st = |m: Vec<(String, String)>, last: &str| Loaded::Ok(LeddStatus { demos: LedDemos { matrix: m, lcd: vec![("home".into(), "Home screen".into())] }, last_demo: Some(last.into()), last_demo_at: Some(0), ..Default::default() }, None);
        for h in HOSTILE {
            let p = led_demos(&st(vec![("dance".into(), h.into()), (h.into(), "Bad name".into())], h), "", h, 0, &tz);
            assert_clean(&p, h);
            assert!(p.contains("value=\"dance\"") && !p.contains("Bad name"), "a name that is not [a-z0-9_] is left out: {p}");
        }
        assert!(led_demos(&Loaded::Missing, "", "tok", 0, &tz).contains("No demos yet"));
        assert!(led_demos(&Loaded::Ok(LeddStatus::default(), None), "lcd", "tok", 0, &tz).contains("No demos yet"));
        // "lcd" asked but nothing there for the LCD: the matrix stays first
        let only_matrix = Loaded::Ok(LeddStatus { demos: LedDemos { matrix: vec![("hop".into(), "Hop".into())], lcd: vec![] }, ..Default::default() }, None);
        assert!(led_demos(&only_matrix, "lcd", "tok", 0, &tz).contains("<option value=\"matrix\" selected>"));
    }

    #[test]
    fn time_logs_admin_led_reboot_pages() {
        let tz = rtime::Tz::fixed("Asia/Kolkata", 19_800);
        let t = time(&tz, 1_797_271_200, &["Asia/Kolkata".into(), "UTC".into()], Some(vec!["pool.ntp.org".into()]), Some(&TimeState { enabled: true, synced: true, server: Some("time.cloudflare.com".into()), offset_ms: Some(1.5) }), "tok", None);
        assert!(t.contains("Mon 2026-12-14 23:30:00") && t.contains("UTC+05:30") && t.contains("<option value=\"Asia/Kolkata\" selected>") && t.contains("pool.ntp.org") && t.contains("time.cloudflare.com"), "{t}");
        assert!(time(&tz, 0, &[], None, None, "tok", None).contains("wand is not deployed"));
        let lv = LogView { unit: "routerd", prio: "warning", lines: 200, filter: "lease", result: Some(Ok(vec!["2026-12-14T18:00:00+0000 routerd: lease for phone".into(), "other".into()])) };
        let l = logs(&lv);
        assert!(l.contains("1 line(s) of 2 containing") && l.contains("lease for phone") && !l.contains(">other<"), "{l}");
        assert!(l.contains("<option value=\"routerd\" selected>"), "{l}");
        assert!(logs(&LogView { result: Some(Err("no helper".into())), ..lv }).contains("could not be read"));
        let a = admin(1800, 43_200, "tok", None);
        assert!(a.contains("action=\"/admin/password\"") && a.contains("<option value=\"30\" selected>") && a.contains("30 min without a request"), "{a}");
        let doc: DocumentMut = "brightness = 5\n[night]\nenabled = true\ndays = [\"all\"]\nfrom = \"21:00\"\nto = \"06:30\"\nbrightness = 1\n".parse().unwrap();
        let st = Loaded::Ok(LeddStatus { level: Some(1), wanted: 1, night: true, next_change: Some(1_797_271_200 + 3600), mcu: "ok".into(), ..Default::default() }, None);
        let p = led(Some(&doc), &st, &tz, 1_797_271_200, "tok", None);
        assert!(p.contains("Brightness 1") && p.contains("Night mode; changes Tue 00:30") && p.contains("name=\"night\" value=\"1\" checked") && p.contains("value=\"21:00\""), "{p}");
        let st = Loaded::Ok(LeddStatus { mcu: "error: the MCU sketch does not provide led_level".into(), ..Default::default() }, None);
        assert!(led(Some(&doc), &st, &tz, 0, "tok", None).contains("night-mode sketch"));
        assert!(led(None, &Loaded::Missing, &tz, 0, "tok", None).contains("sudo deploy led"));
        let r = reboot_card(Some(&(vec!["sun".into()], "04:30".into())), "tok");
        assert!(r.contains("Sun at 04:30") && r.contains("name=\"r_sun\" value=\"1\" checked") && r.contains("value=\"04:30\""), "{r}");
        assert!(reboot_card(None, "tok").contains("Off"));
        for h in HOSTILE {
            assert_clean(&logs(&LogView { unit: h, prio: h, lines: 100, filter: h, result: Some(Ok(vec![h.to_string()])) }), h);
            assert_clean(&time(&tz, 0, &[h.to_string()], Some(vec![h.to_string()]), Some(&TimeState { server: Some(h.into()), ..Default::default() }), h, Some(h)), h);
            assert_clean(&led(Some(&doc), &Loaded::Ok(LeddStatus { mcu: h.into(), ..Default::default() }, None), &tz, 0, h, Some(h)), h);
            assert_clean(&admin(1800, 43_200, h, Some(h)), h);
        }
    }
}
