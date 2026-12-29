//! The Security pages (access control, parental controls, IP & MAC binding, DMZ) and the Network
//! pages for address reservation and static routes. Pure functions of what they are given, every
//! value escaped (host names come from DHCP clients).

use crate::html::esc;
use crate::pages::Snapshot;
use crate::pending::{AccessList, ResultRec};
use crate::policy::{self, AccessConf, ProfileConf};
use crate::status::{Loaded, RouterdStatus};
use crate::ui::{self, Btn, Tone, badge, card, empty, error_box, field, form, group, note, row, row_html, warn};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use toml_edit::DocumentMut;

/// A device the router knows: a lease and/or a Wi-Fi station.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Known {
    pub mac: String,
    pub ip: Option<String>,
    pub name: Option<String>,
    /// "lan" / "guest"
    pub lan: Option<String>,
    pub online: bool,
}

impl Known {
    pub fn label(&self) -> String {
        match (&self.name, &self.ip) {
            (Some(n), Some(ip)) => format!("{n} ({ip})"),
            (Some(n), None) => n.clone(),
            (None, Some(ip)) => format!("{ip} ({})", self.mac),
            (None, None) => self.mac.clone(),
        }
    }
}

/// routerd's leases merged with apd's stations, by MAC; named ones first.
pub fn known_devices(s: &Snapshot) -> Vec<Known> {
    let mut by: BTreeMap<String, Known> = BTreeMap::new();
    if let Loaded::Ok(r, _) = &s.routerd {
        for l in &r.leases {
            let Ok(m) = policy::mac(&l.mac) else { continue };
            let k = by.entry(m.clone()).or_insert_with(|| Known { mac: m, ..Default::default() });
            k.ip = Some(l.ip.clone());
            k.name = l.hostname.clone().filter(|h| !h.is_empty());
            k.lan = Some(l.lan.clone());
        }
    }
    if let Loaded::Ok(a, _) = &s.apd {
        for ap in &a.aps {
            for st in &ap.clients {
                let Ok(m) = policy::mac(&st.mac) else { continue };
                let k = by.entry(m.clone()).or_insert_with(|| Known { mac: m, ..Default::default() });
                k.online = true;
                k.lan.get_or_insert_with(|| ap.role.clone());
            }
        }
    }
    let mut v: Vec<Known> = by.into_values().collect();
    v.sort_by_key(|k| (k.name.is_none(), k.name.clone(), k.mac.clone()));
    v
}

/// The MAC of the device at `ip` (the admin's own device: never block it).
pub fn mac_of_ip(s: &Snapshot, ip: &str) -> Option<String> {
    s.routerd.ok()?.leases.iter().find(|l| l.ip == ip).and_then(|l| policy::mac(&l.mac).ok())
}

/// What the pages need beyond the snapshot.
pub struct Ctx<'a> {
    pub s: &'a Snapshot,
    /// firewall.toml (None: rfw not installed or unreadable)
    pub fw: Option<&'a DocumentMut>,
    /// routerd.toml
    pub rd: Option<&'a DocumentMut>,
    pub tz: &'a rtime::Tz,
    pub now: i64,
    /// The admin's own device (from the request's address and the leases).
    pub me: Option<String>,
    pub pending: Option<&'a ResultRec>,
    /// A firewall change that rolled back without its Confirm (the file still has it).
    pub lapsed: Option<&'a ResultRec>,
    pub csrf: &'a str,
    pub err: Option<&'a str>,
}

impl Ctx<'_> {
    fn known(&self) -> Vec<Known> {
        known_devices(self.s)
    }

    fn name_of(&self, mac: &str, known: &[Known]) -> String {
        known.iter().find(|k| k.mac == mac).map(Known::label).unwrap_or_else(|| mac.to_string())
    }

    fn head(&self, out: &mut String) {
        if let Some(e) = self.err {
            out.push_str(&error_box(e));
        }
        if let Some(l) = self.lapsed {
            out.push_str(&crate::pages::lapsed_card(self.csrf, l));
        }
    }

    fn routerd(&self) -> Option<&RouterdStatus> {
        self.s.routerd.ok()
    }
}

/// A device picker: the known devices (not in `skip`), then a field for any MAC.
fn device_picker(known: &[Known], skip: &[String], with_ip: bool) -> String {
    let mut opts: Vec<(String, String, bool)> = vec![(String::new(), "Choose a device".into(), true)];
    for k in known.iter().filter(|k| !skip.contains(&k.mac) && (!with_ip || k.ip.is_some())) {
        opts.push((k.mac.clone(), format!("{}{}", k.label(), if k.online { ", online" } else { "" }), false));
    }
    format!(
        "{}{}",
        field("Device", &ui::select("device", &opts), None),
        field("Or its MAC address", &ui::input("text", "mac", "", " autocomplete=\"off\" spellcheck=\"false\" autocapitalize=\"off\" placeholder=\"aa:bb:cc:dd:ee:ff\" maxlength=\"17\""), None)
    )
}

/// Why `mac` has no network now (access control, then parental controls), if it has not.
pub fn blocked_why(access: &AccessConf, profiles: &[ProfileConf], tz: &rtime::Tz, now: i64, mac: &str) -> Option<String> {
    if let Some((mode, list)) = access.enforced() {
        let listed = list.iter().any(|m| m == mac);
        match mode {
            AccessList::Block if listed => return Some("blocked (access control)".into()),
            AccessList::Allow if !listed => return Some("not on the allow list (access control)".into()),
            _ => {}
        }
    }
    profiles.iter().find(|p| p.macs.iter().any(|m| m == mac)).and_then(|p| p.blocked_why(tz, now).map(|w| format!("no internet: {} {w}", p.name)))
}

fn not_installed(icon: &str, title: &str, text: &str) -> String {
    card(&empty(icon, title, Some(text)))
}

// ------------------------------------------------------------------ access control

pub fn access(c: &Ctx) -> String {
    let mut out = String::new();
    c.head(&mut out);
    let Some(fw) = c.fw else {
        out.push_str(&not_installed("ban", "The firewall is not installed", "Access control is part of rfw (sudo deploy firewall)."));
        return out;
    };
    let a = policy::access(fw);
    let known = c.known();
    let state = match a.enforced() {
        Some((AccessList::Block, l)) => format!("On: no network at all for {} on the block list", ui::count(l.len(), "device")),
        Some((AccessList::Allow, l)) => format!("On: network only for {} on the allow list", ui::count(l.len(), "device")),
        None => "Off: every device may use the network".into(),
    };
    let tag = if a.enforced().is_some() { badge("On", Tone::Solid, true) } else { badge("Off", Tone::Line, false) };
    let cur = if a.enforced().is_none() { "off" } else { a.mode.key() };
    let inner = format!(
        "{}{}{}{}{}",
        row_html(Some("ban"), "Access control", Some(&state), &tag),
        ui::radio_row("mode", "off", "Off", Some("No device is kept out"), cur == "off"),
        ui::radio_row("mode", "block", "Block list", Some("The devices on the block list get no address, no router and no internet"), cur == "block"),
        ui::radio_row("mode", "allow", "Allow list", Some("Only the devices on the allow list may use the network; every other device is kept out"), cur == "allow"),
        ui::actions(&ui::button("Save", Btn::Primary, Some("save"), false))
    );
    out.push_str(&group("Mode", &form("/access/mode", c.csrf, "card", &inner), Some("Applies to the main and the guest network. Blocked devices stay connected to the Wi-Fi; they get no address, router or internet, but two devices on the same Wi-Fi network can still reach each other directly (the access point passes that on without the firewall). Every firewall change rolls back by itself unless you confirm it.")));
    if a.mode == AccessList::Allow || a.enforced().is_none() {
        if let Some(me) = &c.me {
            if !a.allow.contains(me) {
                out.push_str(&note(&format!("This device ({me}) is not on the allow list: add it before you switch the allow list on.")));
            }
        }
    }
    for l in [AccessList::Block, AccessList::Allow] {
        let list = a.list(l);
        let mut sheets = String::new();
        let rows: Vec<(String, Vec<String>)> = list
            .iter()
            .map(|m| {
                let k = known.iter().find(|k| &k.mac == m);
                let id = format!("acc-{}-{}", l.key(), m.replace(':', ""));
                sheets.push_str(&ui::sheet(
                    &id,
                    &format!("Remove {} from the {} list?", c.name_of(m, &known), l.key()),
                    if l == AccessList::Block { "It gets its network back." } else { "With the allow list on, it loses its network." },
                    &form("/access/remove", c.csrf, "", &format!("{}{}{}", ui::hidden("list", l.key()), ui::hidden("mac", m), ui::button("Remove", Btn::Destructive, Some("trash-2"), false))),
                ));
                let me = c.me.as_deref() == Some(m.as_str());
                (
                    String::new(),
                    vec![
                        format!("<span class=\"dev\">{}<span>{}</span></span>", ui::icon(if k.is_some_and(|k| k.online) { "smartphone" } else { "laptop" }), esc(k.and_then(|k| k.name.as_deref()).unwrap_or("-"))),
                        esc(m),
                        esc(k.and_then(|k| k.ip.as_deref()).unwrap_or("-")),
                        if me { badge("this device", Tone::Plain, false) } else if k.is_some_and(|k| k.online) { badge("online", Tone::Solid, true) } else { badge("offline", Tone::Line, false) },
                        ui::sheet_link(&id, "Remove", Btn::Ghost, Some("trash-2"), true),
                    ],
                )
            })
            .collect();
        let enforced = a.enforced().is_some_and(|(m, _)| m == l);
        let table = if rows.is_empty() {
            card(&empty(if l == AccessList::Block { "ban" } else { "shield-check" }, if l == AccessList::Block { "No blocked devices" } else { "The allow list is empty" }, None))
        } else {
            ui::table_html("", &["Name", "MAC", "IP", "Now", ""], &rows, true)
        };
        let title = format!("{} list ({}){}", if l == AccessList::Block { "Block" } else { "Allow" }, list.len(), if enforced { ", in force" } else { "" });
        out.push_str(&group(&title, &table, None));
        out.push_str(&sheets);
        let add = form(
            "/access/add",
            c.csrf,
            "card",
            &format!("{}{}{}", ui::hidden("list", l.key()), device_picker(&known, list, false), ui::actions(&ui::button(&format!("Add to the {} list", l.key()), Btn::Primary, Some("plus"), false))),
        );
        out.push_str(&group(&format!("Add to the {} list", l.key()), &add, if l == AccessList::Block { Some("You cannot block the device you are using.") } else { None }));
    }
    out
}

// ------------------------------------------------------------------ parental controls

fn profile_state(c: &Ctx, p: &ProfileConf) -> (String, String) {
    if p.macs.is_empty() {
        return ("No devices yet".into(), badge("Empty", Tone::Line, false));
    }
    match p.blocked_why(c.tz, c.now) {
        Some(w) => (format!("No internet now: {w}"), badge("Off", Tone::Line, false)),
        None => {
            let until = (!p.windows.is_empty()).then(|| rtime::next_change(&p.windows, c.tz, c.now)).flatten().map(|t| format!(" until {}", policy::local_when(c.tz, t, c.now))).unwrap_or_default();
            (format!("Online{until}"), badge("Online", Tone::Solid, true))
        }
    }
}

fn pause_form(c: &Ctx, p: &ProfileConf, from_list: bool) -> String {
    let paused = p.paused || p.paused_until.is_some_and(|u| u > c.now);
    let mut b = String::new();
    if paused {
        b.push_str(&ui::button_value("Resume now", Btn::Primary, Some("play"), true, "action", "resume"));
    } else {
        b.push_str(&ui::button_value("Pause now", Btn::Destructive, Some("power"), true, "action", "now"));
        b.push_str(&ui::button_value("1 h", Btn::Secondary, Some("timer"), true, "action", "1h"));
        b.push_str(&ui::button_value("2 h", Btn::Secondary, Some("timer"), true, "action", "2h"));
    }
    let from = if from_list { ui::hidden("from", "list") } else { String::new() };
    form("/parental/pause", c.csrf, "", &format!("{}{from}<div class=\"acts start\">{b}</div>", ui::hidden("name", &p.name)))
}

pub fn parental(c: &Ctx) -> String {
    let mut out = String::new();
    c.head(&mut out);
    let Some(fw) = c.fw else {
        out.push_str(&not_installed("users", "The firewall is not installed", "Parental controls are part of rfw (sudo deploy firewall) and routerd."));
        return out;
    };
    let ps = policy::profiles(fw, c.rd);
    let known = c.known();
    let local = c.tz.local(c.now);
    out.push_str(&note(&format!(
        "Times are the router's local time: {} {} ({}, {}). Change the time zone on the Time page.",
        rtime::DAY_SHORT[usize::from(local.civil.weekday)],
        local.civil.hm(),
        c.tz.name,
        rtime::Tz::offset_label(local.utoff)
    )));
    if ps.is_empty() {
        out.push_str(&group("Profiles", &card(&empty("users", "No profiles yet", Some("A profile is a group of devices (a child's phone and tablet) with internet times, a pause switch and a content filter."))), None));
    } else {
        let mut c2 = String::from("<div class=\"card\">");
        for p in &ps {
            let (state, tag) = profile_state(c, p);
            let devs = p.macs.iter().map(|m| c.name_of(m, &known)).collect::<Vec<_>>().join(", ");
            let sched = if p.windows.is_empty() { "No time limit".to_string() } else { p.windows.iter().map(|w| w.label()).collect::<Vec<_>>().join("; ") };
            let filt = match &p.filter {
                Some(f) => format!("Filter: {}", filter_label(f)),
                None => "No content filter".into(),
            };
            let _ = write!(
                c2,
                "<a class=\"row\" href=\"/parental/profile?name={}\"><span class=\"ic\">{}</span><span class=\"rl\"><b>{}</b><small>{}</small><small>{}</small><small>{}</small></span><span class=\"rv\">{tag}</span>{}</a>",
                esc(&p.name),
                ui::icon("users"),
                esc(&p.name),
                esc(&state),
                esc(&if devs.is_empty() { "No devices".to_string() } else { devs }),
                esc(&format!("{sched} · {filt}")),
                ui::chevron()
            );
            if !p.macs.is_empty() {
                c2.push_str(&pause_form(c, p, true));
            }
        }
        c2.push_str("</div>");
        out.push_str(&group(&format!("Profiles ({})", ps.len()), &c2, Some("Pause stops the profile's internet at once (also connections already open); the router and the LAN stay reachable.")));
    }
    // devices that are kept off right now, and why
    let a = policy::access(fw);
    let blocked: Vec<Vec<String>> = known
        .iter()
        .filter_map(|k| blocked_why(&a, &ps, c.tz, c.now, &k.mac).map(|w| vec![k.label(), k.mac.clone(), w]))
        .collect();
    if !blocked.is_empty() {
        out.push_str(&group("Without network now", &ui::table(&["Device", "MAC", "Why"], &blocked), None));
    }
    let add = form(
        "/parental/add",
        c.csrf,
        "card",
        &format!(
            "{}{}",
            field("Profile name", &ui::input("text", "name", "", " maxlength=\"32\" required autocomplete=\"off\" placeholder=\"kids\""), Some("Letters, digits, - and _")),
            ui::actions(&ui::button("Add profile", Btn::Primary, Some("plus"), false))
        ),
    );
    out.push_str(&group("Add a profile", &add, None));
    out
}

fn filter_label(f: &policy::DnsFilter) -> String {
    let mut parts: Vec<String> = f.categories.iter().map(|c| policy::CATEGORIES.iter().find(|(k, _)| k == c).map(|(_, l)| l.to_string()).unwrap_or_else(|| c.clone())).collect();
    if !f.block.is_empty() {
        parts.push(ui::count(f.block.len(), "blocked site"));
    }
    if f.safesearch {
        parts.push("SafeSearch".into());
    }
    if parts.is_empty() { "allow list only".into() } else { parts.join(", ") }
}

/// One profile: devices, internet times, pause, content filter, delete.
pub fn profile(c: &Ctx, name: &str) -> String {
    let mut out = String::new();
    c.head(&mut out);
    let Some(fw) = c.fw else {
        out.push_str(&not_installed("users", "The firewall is not installed", "Parental controls are part of rfw."));
        return out;
    };
    let ps = policy::profiles(fw, c.rd);
    let Some(p) = ps.iter().find(|p| p.name == name) else {
        out.push_str(&card(&empty("users", "No such profile", Some("It may have been removed."))));
        out.push_str(&ui::actions(&ui::link_button("/parental", "All profiles", Btn::Secondary, Some("users"), false)));
        return out;
    };
    let known = c.known();
    let (state, tag) = profile_state(c, p);
    let mut now = String::from("<div class=\"card\">");
    now.push_str(&row_html(Some("users"), &p.name, Some(&state), &tag));
    now.push_str("</div>");
    out.push_str(&group("Now", &now, None));
    if !p.macs.is_empty() {
        out.push_str(&group("Pause", &card(&pause_form(c, p, false)), Some("\"Pause until\" picks the next time the clock shows that time.")));
        let until = form(
            "/parental/pause",
            c.csrf,
            "card",
            &format!(
                "{}{}{}{}",
                ui::hidden("name", &p.name),
                ui::hidden("action", "until"),
                field("Pause until", &ui::input("time", "until", "", " required"), None),
                ui::actions(&ui::button("Pause until then", Btn::Secondary, Some("clock"), false))
            ),
        );
        out.push_str(&until);
    }
    // devices
    let mut sheets = String::new();
    let rows: Vec<(String, Vec<String>)> = p
        .macs
        .iter()
        .map(|m| {
            let id = format!("pd-{}", m.replace(':', ""));
            sheets.push_str(&ui::sheet(
                &id,
                &format!("Remove {} from {}?", c.name_of(m, &known), p.name),
                "Its internet times and filter no longer apply.",
                &form("/parental/device", c.csrf, "", &format!("{}{}{}{}", ui::hidden("name", &p.name), ui::hidden("mac", m), ui::hidden("op", "remove"), ui::button("Remove", Btn::Destructive, Some("trash-2"), false))),
            ));
            let k = known.iter().find(|k| &k.mac == m);
            (String::new(), vec![esc(k.and_then(|k| k.name.as_deref()).unwrap_or("-")), esc(m), esc(k.and_then(|k| k.ip.as_deref()).unwrap_or("-")), ui::sheet_link(&id, "Remove", Btn::Ghost, Some("trash-2"), true)])
        })
        .collect();
    let list = if rows.is_empty() { card(&empty("smartphone", "No devices", Some("Add the devices this profile is for."))) } else { ui::table_html("", &["Name", "MAC", "IP", ""], &rows, true) };
    out.push_str(&group(&format!("Devices ({})", p.macs.len()), &list, None));
    out.push_str(&sheets);
    let taken: Vec<String> = ps.iter().flat_map(|q| q.macs.clone()).collect();
    out.push_str(&form("/parental/device", c.csrf, "card", &format!("{}{}{}{}", ui::hidden("name", &p.name), ui::hidden("op", "add"), device_picker(&known, &taken, false), ui::actions(&ui::button("Add device", Btn::Primary, Some("plus"), false)))));
    // internet times
    let mut w = String::new();
    let blank = rtime::Window::parse(&["weekdays"], "07:00", "21:00").expect("constant window");
    let shown: Vec<(rtime::Window, bool)> = p.windows.iter().map(|x| (*x, true)).chain(std::iter::once((blank, false))).collect();
    for (i, (win, existing)) in shown.iter().enumerate() {
        let on: [bool; 7] = std::array::from_fn(|d| *existing && win.days.has(d as u8));
        let _ = write!(
            w,
            "<div class=\"win\"><b>{}</b>{}<div class=\"times\"><label><span>From</span>{}</label><label><span>To</span>{}</label></div>{}</div>",
            if *existing { format!("Window {}", i + 1) } else { "Add a window".into() },
            ui::day_chips(&format!("w{i}_"), &on),
            ui::input("time", &format!("w{i}_from"), &if *existing { rtime::fmt_hm(win.from) } else { String::new() }, ""),
            ui::input("time", &format!("w{i}_to"), &if *existing { rtime::fmt_hm(win.to % 1440) } else { String::new() }, ""),
            if *existing { format!("<label class=\"del\"><input type=\"checkbox\" name=\"w{i}_del\" value=\"1\"> Remove this window</label>") } else { String::new() }
        );
    }
    let sched = form(
        "/parental/schedule",
        c.csrf,
        "card",
        &format!("{}{}{w}{}", ui::hidden("name", &p.name), ui::hidden("count", &shown.len().to_string()), ui::actions(&ui::button("Save internet times", Btn::Primary, Some("save"), false))),
    );
    out.push_str(&group(
        "Internet times",
        &sched,
        Some("Internet only inside these windows; with no window there is no time limit. A window whose end is not after its start runs past midnight (21:00 to 06:30). Times are local."),
    ));
    // content filter
    let f = p.filter.clone().unwrap_or_default();
    let cats: String = policy::CATEGORIES.iter().map(|(k, l)| ui::switch_row(&format!("cat_{k}"), "1", l, None, f.categories.iter().any(|c| c == k))).collect();
    let cat_note = c
        .routerd()
        .map(|r| {
            r.categories
                .iter()
                .filter(|x| !x.loaded)
                .map(|x| format!("{}: {}", x.name, x.error.as_deref().unwrap_or("not loaded")))
                .collect::<Vec<_>>()
                .join("; ")
        })
        .filter(|s| !s.is_empty());
    let stat = c.routerd().and_then(|r| r.profiles.iter().find(|x| x.name == p.name)).map(|x| format!("{} lookups, {} blocked, {} domains on its lists", x.queries, x.blocked, x.domains));
    let filter = form(
        "/parental/filter",
        c.csrf,
        "card",
        &format!(
            "{}{cats}{}{}{}{}",
            ui::hidden("name", &p.name),
            ui::switch_row("safesearch", "1", "SafeSearch", Some("Google, Bing, YouTube (restricted mode) and DuckDuckGo show safe results only"), f.safesearch),
            field("Always block (one domain per line)", &format!("<textarea name=\"block\" spellcheck=\"false\" autocapitalize=\"off\">{}</textarea>", esc(&f.block.join("\n"))), None),
            field("Never block (one domain per line)", &format!("<textarea name=\"allow\" spellcheck=\"false\" autocapitalize=\"off\">{}</textarea>", esc(&f.allow.join("\n"))), Some("Wins over the categories and the router's block lists, for this profile's devices only.")),
            ui::actions(&ui::button("Save filter", Btn::Primary, Some("save"), false))
        ),
    );
    let foot = format!(
        "routerd answers the profile's devices from these lists (blocking a name blocks everything under it).{}{}",
        stat.map(|s| format!(" Now: {s}.")).unwrap_or_default(),
        cat_note.map(|n| format!(" Not loaded yet: {n}.")).unwrap_or_default()
    );
    out.push_str(&group("Content filter", &filter, Some(&foot)));
    // delete
    let del = form("/parental/remove", c.csrf, "", &format!("{}{}", ui::hidden("name", &p.name), ui::button("Delete profile", Btn::Destructive, Some("trash-2"), false)));
    out.push_str(&group("Delete", &card(&format!("{}{}", row(Some("trash-2"), "Delete this profile", Some("Its devices get unlimited internet and no filter."), None), ui::actions(&ui::sheet_link("profile-del", "Delete profile", Btn::Destructive, Some("trash-2"), false)))), None));
    out.push_str(&ui::sheet("profile-del", &format!("Delete the profile {}?", p.name), "Its schedule, pause and content filter go away.", &del));
    out
}

// ------------------------------------------------------------------ IP & MAC binding

pub fn ipmac(c: &Ctx) -> String {
    let mut out = String::new();
    c.head(&mut out);
    let Some(fw) = c.fw else {
        out.push_str(&not_installed("link", "The firewall is not installed", "IP & MAC binding is part of rfw (sudo deploy firewall)."));
        return out;
    };
    let binds = policy::ipmac(fw);
    let known = c.known();
    out.push_str(&note("A bound address may only be used by its device: traffic from that address with another MAC is dropped (a device pretending to be another). Reserve the addresses too (Address reservation), so the devices always get them."));
    let mut sheets = String::new();
    let rows: Vec<(String, Vec<String>)> = binds
        .iter()
        .map(|b| {
            let id = format!("ipm-{}", b.ip.replace('.', "-"));
            sheets.push_str(&ui::sheet(&id, &format!("Unbind {}?", b.ip), "Any device may then use this address.", &form("/ipmac/remove", c.csrf, "", &format!("{}{}", ui::hidden("ip", &b.ip), ui::button("Unbind", Btn::Destructive, Some("trash-2"), false)))));
            let k = known.iter().find(|k| k.mac == b.mac);
            let now = match k.and_then(|k| k.ip.as_deref()) {
                Some(ip) if ip == b.ip => badge("matches", Tone::Solid, false),
                Some(ip) => badge(&format!("now {ip}"), Tone::Line, false),
                None => badge("not seen", Tone::Line, false),
            };
            (String::new(), vec![esc(b.name.as_deref().or(k.and_then(|k| k.name.as_deref())).unwrap_or("-")), esc(&b.ip), esc(&b.mac), now, ui::sheet_link(&id, "Unbind", Btn::Ghost, Some("trash-2"), true)])
        })
        .collect();
    let list = if rows.is_empty() { card(&empty("link", "No bindings", None)) } else { ui::table_html("", &["Name", "IP", "MAC", "Lease now", ""], &rows, true) };
    out.push_str(&group(&format!("Bindings ({})", binds.len()), &list, None));
    out.push_str(&sheets);
    // import
    let nets: Vec<(std::net::Ipv4Addr, u8)> = policy::fw_subnets(fw, "lan").into_iter().chain(policy::fw_subnets(fw, "guest")).collect();
    let inside = |ip: &str| nets.iter().any(|(n, p)| crate::edit::ipv4_in(ip, *n, *p).is_ok());
    let cand: Vec<&Known> = known.iter().filter(|k| k.ip.as_deref().is_some_and(inside) && !binds.iter().any(|b| b.mac == k.mac || Some(&b.ip) == k.ip.as_ref())).collect();
    if !cand.is_empty() {
        let list = cand.iter().map(|k| k.label()).collect::<Vec<_>>().join(", ");
        out.push_str(&group(
            "Import from current devices",
            &card(&format!(
                "{}{}",
                row(Some("download"), &format!("Bind {} to the current address", ui::count(cand.len(), "device")), Some(&list), None),
                ui::actions(&ui::sheet_link("ipm-import", "Import", Btn::Secondary, Some("download"), false))
            )),
            None,
        ));
        out.push_str(&ui::sheet(
            "ipm-import",
            &format!("Bind {}?", ui::count(cand.len(), "device")),
            &format!("Each address will only work for its device: {list}."),
            &form("/ipmac/import", c.csrf, "", &ui::button("Bind them", Btn::Primary, Some("link"), false)),
        ));
    }
    let add = form(
        "/ipmac/add",
        c.csrf,
        "card",
        &format!(
            "{}{}{}{}",
            field("IP address", &ui::input("text", "ip", "", " required inputmode=\"decimal\" autocomplete=\"off\" placeholder=\"10.42.0.50\""), None),
            field("MAC address", &ui::input("text", "mac", "", " required autocomplete=\"off\" spellcheck=\"false\" autocapitalize=\"off\" placeholder=\"aa:bb:cc:dd:ee:ff\" maxlength=\"17\""), None),
            field("Name (optional)", &ui::input("text", "name", "", " maxlength=\"32\" autocomplete=\"off\""), None),
            ui::actions(&ui::button("Bind", Btn::Primary, Some("link"), false))
        ),
    );
    out.push_str(&group("Add a binding", &add, Some("IPv4 on the main or guest network. Every firewall change rolls back unless confirmed.")));
    out
}

// ------------------------------------------------------------------ DMZ

pub fn dmz(c: &Ctx) -> String {
    let mut out = String::new();
    c.head(&mut out);
    let Some(fw) = c.fw else {
        out.push_str(&not_installed("globe", "The firewall is not installed", "The DMZ is part of rfw (sudo deploy firewall)."));
        return out;
    };
    let (on, host) = policy::dmz(fw);
    out.push_str(&warn("The DMZ host gets every connection from the internet side that nothing else claims, on every port: it is as exposed as if it had no firewall. Use it only for one device that needs it (a game console), and prefer port forwards."));
    out.push_str(&note("Behind the server's NAT, the DMZ only receives what the server itself forwards to this router."));
    let known = c.known();
    let mut opts: Vec<(String, String, bool)> = vec![(String::new(), "Choose a device".into(), host.is_none())];
    for k in known.iter().filter(|k| k.lan.as_deref() == Some("lan") && k.ip.is_some()) {
        let ip = k.ip.clone().unwrap_or_default();
        opts.push((ip.clone(), k.label(), host.as_deref() == Some(ip.as_str())));
    }
    let inner = format!(
        "{}{}{}{}{}",
        row_html(Some("globe"), "DMZ", Some(&match (&host, on) { (Some(h), true) => format!("On: unsolicited traffic goes to {h}"), (Some(h), false) => format!("Off (host {h} kept)"), _ => "Off".into() }), &if on { badge("On", Tone::Solid, true) } else { badge("Off", Tone::Line, false) }),
        ui::switch_row("enabled", "1", "DMZ on", Some("The router keeps SSH, DHCP and its other own services"), on),
        field("DMZ host", &ui::select("device", &opts), None),
        field("Or its IP address", &ui::input("text", "host", host.as_deref().unwrap_or(""), " inputmode=\"decimal\" autocomplete=\"off\" placeholder=\"10.42.0.60\""), Some("A device on the main network; reserve its address so it keeps it.")),
        ui::actions(&ui::button("Save", Btn::Primary, Some("save"), false))
    );
    out.push_str(&group("DMZ host", &form("/dmz/save", c.csrf, "card", &inner), Some("Port forwards and UPnP mappings come first; the DMZ takes the rest (TCP and UDP, IPv4). Every firewall change rolls back unless confirmed.")));
    out
}

// ------------------------------------------------------------------ server access

pub fn server_access(c: &Ctx) -> String {
    let mut out = String::new();
    c.head(&mut out);
    let Some(fw) = c.fw else {
        out.push_str(&not_installed("server", "The firewall is not installed", "Server access is part of rfw (sudo deploy firewall)."));
        return out;
    };
    let sv = policy::server(fw);
    let known = c.known();
    let on = sv.on();
    let state = if on { format!("On: the server is open only to {} below", ui::count(sv.allow.len(), "device")) } else { "Off: every device and guest reaches the server's open ports".into() };
    let inner = format!(
        "{}{}{}",
        row_html(Some("server"), "Server access", Some(&state), &if on { badge("On", Tone::Solid, true) } else { badge("Off", Tone::Line, false) }),
        ui::switch_row("enabled", "1", "Only the listed devices", Some("Every other device, guests and VPN users get \"connection refused\" from the server"), on),
        ui::actions(&ui::button("Save", Btn::Primary, Some("save"), false))
    );
    out.push_str(&note("The server is the machine this router gets its internet from (server.lan). It sees every device as the router's own address, and it cannot open connections to your devices."));
    out.push_str(&group("Mode", &form("/server-access/mode", c.csrf, "card", &inner), Some("Every firewall change rolls back by itself unless you confirm it.")));
    if !on && sv.allow.is_empty() {
        if let Some(me) = &c.me {
            out.push_str(&note(&format!("Add this device ({me}) first if you want to keep reaching the server from it.")));
        }
    }
    let mut sheets = String::new();
    let rows: Vec<(String, Vec<String>)> = sv
        .allow
        .iter()
        .map(|m| {
            let k = known.iter().find(|k| &k.mac == m);
            let id = format!("srv-{}", m.replace(':', ""));
            sheets.push_str(&ui::sheet(
                &id,
                &format!("Take {} off the server list?", c.name_of(m, &known)),
                if on { "It can no longer reach the server; its open connections to it end." } else { "It is kept off the list for when server access is on." },
                &form("/server-access/remove", c.csrf, "", &format!("{}{}", ui::hidden("mac", m), ui::button("Remove", Btn::Destructive, Some("trash-2"), false))),
            ));
            let me = c.me.as_deref() == Some(m.as_str());
            (
                String::new(),
                vec![
                    format!("<span class=\"dev\">{}<span>{}</span></span>", ui::icon(if k.is_some_and(|k| k.online) { "smartphone" } else { "laptop" }), esc(k.and_then(|k| k.name.as_deref()).unwrap_or("-"))),
                    esc(m),
                    esc(k.and_then(|k| k.ip.as_deref()).unwrap_or("-")),
                    if me { badge("this device", Tone::Plain, false) } else if k.is_some_and(|k| k.online) { badge("online", Tone::Solid, true) } else { badge("offline", Tone::Line, false) },
                    ui::sheet_link(&id, "Remove", Btn::Ghost, Some("trash-2"), true),
                ],
            )
        })
        .collect();
    let table = if rows.is_empty() { card(&empty("server", "No devices yet", Some("With server access on and no devices, nobody reaches the server."))) } else { ui::table_html("", &["Name", "MAC", "IP", "Now", ""], &rows, true) };
    out.push_str(&group(&format!("Devices that may reach the server ({})", sv.allow.len()), &table, None));
    out.push_str(&sheets);
    let lan_known: Vec<Known> = known.into_iter().filter(|k| k.lan.as_deref() != Some("guest")).collect();
    let add = form("/server-access/add", c.csrf, "card", &format!("{}{}", device_picker(&lan_known, &sv.allow, false), ui::actions(&ui::button("Allow", Btn::Primary, Some("plus"), false))));
    out.push_str(&group("Allow a device", &add, Some("Devices on the main network only: guests never reach the server.")));
    let hosts = if sv.present { sv.hosts.clone() } else { policy::DEFAULT_SERVER_HOSTS.map(String::from).to_vec() };
    let inner = format!(
        "{}{}",
        field("Addresses", &ui::input("text", "hosts", &hosts.join(", "), " autocomplete=\"off\" spellcheck=\"false\" autocapitalize=\"off\""), Some("Every address the server has, comma-separated: its link to this router, its Docker networks and any other address (Docker opens published ports on all of them).")),
        ui::actions(&ui::button("Save", Btn::Secondary, Some("save"), false))
    );
    out.push_str(&group("The server's addresses", &form("/server-access/hosts", c.csrf, "card", &inner), None));
    out
}

// ------------------------------------------------------------------ Berserk mode

/// "1 hour", "90 min", "20 s": how long Berserk mode lasts (rweb.toml `berserk_s`).
fn lasts(s: u64) -> String {
    match s {
        3600 => "1 hour".into(),
        s if s % 3600 == 0 => format!("{} hours", s / 3600),
        s if s >= 60 => format!("{} min", s / 60),
        s => format!("{s} s"),
    }
}

/// On is what routerd reports: its part follows the firewall's only after the Confirm.
pub fn berserk(c: &Ctx, secs: u64) -> String {
    let mut out = String::new();
    c.head(&mut out);
    let Some(fw) = c.fw else {
        out.push_str(&not_installed("zap", "The firewall is not installed", "Berserk mode is part of rfw (sudo deploy firewall)."));
        return out;
    };
    let live = c.s.routerd.ok().and_then(|r| r.dns.strict.clone()).filter(|s| s.until > c.now);
    let saved = policy::berserk(fw).filter(|t| *t > c.now);
    let state = match (&live, saved) {
        (Some(s), _) => format!("On until {} ({} min left), then it ends by itself. {} names blocked on top of the usual list.", policy::local_when(c.tz, s.until, c.now), (s.until - c.now + 59) / 60, s.domains),
        (None, Some(_)) if c.pending.is_some() => "Waiting for your Confirm below".into(),
        (None, Some(_)) if c.lapsed.is_some() => "Off: it was not confirmed in time. Stop now drops it for good; otherwise it comes back with the next firewall change you confirm.".into(),
        (None, Some(_)) => "Starting: the router's DNS is loading its lists, which takes a few seconds.".into(),
        (None, None) => match policy::berserk(fw) {
            Some(t) => format!("Off: the last one ended {}. It lasts {} and ends by itself.", policy::local_when(c.tz, t, c.now), lasts(secs)),
            None => format!("Off. It lasts {} and ends by itself.", lasts(secs)),
        },
    };
    let on = live.is_some();
    let mut buttons = String::new();
    // it waits for its Confirm (the bar), or for the lists
    let starting = !on && saved.is_some() && c.lapsed.is_none();
    if !on && !starting {
        buttons.push_str(&form("/berserk/start", c.csrf, "", &ui::button(&format!("Go Berserk for {}", lasts(secs)), Btn::Primary, Some("zap"), false)));
    }
    if saved.is_some() {
        buttons.push_str(&form("/berserk/stop", c.csrf, "", &ui::button("Stop now", if on { Btn::Destructive } else { Btn::Secondary }, Some("circle-x"), false)));
    } else if !on && policy::berserk(fw).is_some() {
        // only its old end is still in the files; an older rfw or routerd (deploy rollback) refuses it
        buttons.push_str(&form("/berserk/stop", c.csrf, "", &ui::button("Clear the old end", Btn::Ghost, Some("trash-2"), false)));
    }
    if starting && c.pending.is_none() {
        // the script renews the page until the lists are in
        out.push_str("<span data-renew=\"3\" hidden></span>");
    }
    let inner = format!("{}{}", row_html(Some("zap"), "Berserk mode", Some(&state), &if on { badge("On", Tone::Solid, true) } else { badge("Off", Tone::Line, false) }), ui::actions(&buttons));
    out.push_str(&group("Everyone on the Wi-Fi", &card(&inner), Some("Starting and stopping are firewall changes: confirm them within two minutes, or they roll back.")));
    if !on {
        out.push_str(&warn("Phones with Private DNS set to a provider, and devices with another DNS server typed in, lose the internet until it is over. Fix on the phone: Settings, Private DNS, Automatic or Off. Some sites and apps may break too: allow a name on the DNS blocking page."));
    }
    let what = [
        ("shield-ban", "Blocks far more", "Hundreds of thousands of extra ad, tracker, scam and malware names, for every device and guest"),
        ("lock", "No way around the router's DNS", "Other DNS servers, Private DNS and the well-known DNS-over-HTTPS services are refused"),
        ("globe-lock", "VPN apps still work", "What a device sends through its own VPN is not filtered"),
    ];
    out.push_str(&group("What it does", &card(&what.iter().map(|(i, l, d)| ui::row(Some(i), l, Some(d), None)).collect::<String>()), None));
    let sv = policy::server(fw);
    let (text, right) = if sv.on() {
        (format!("Closed to everyone but {} you listed, with or without Berserk mode", ui::count(sv.allow.len(), "device")), badge("Locked", Tone::Solid, true))
    } else {
        ("Open to every device: Berserk mode does not change that. Switch Server access on.".into(), ui::link_button("/server-access", "Server access", Btn::Secondary, Some("server"), true))
    };
    out.push_str(&group("The server", &card(&row_html(Some("server"), "Server access", Some(&text), &right)), None));
    out
}

// ------------------------------------------------------------------ address reservation

pub fn reservations(c: &Ctx) -> String {
    let mut out = String::new();
    if let Some(e) = c.err {
        out.push_str(&error_box(e));
    }
    let Some(rd) = c.rd else {
        out.push_str(&not_installed("bookmark", "routerd's config is not readable", "Address reservation is part of routerd."));
        return out;
    };
    let st = policy::statics(rd);
    let known = c.known();
    let (router, net, pool) = policy::routerd_lan(rd).unwrap_or((std::net::Ipv4Addr::UNSPECIFIED, (std::net::Ipv4Addr::UNSPECIFIED, 0), None));
    let in_pool = |ip: &str| -> bool {
        let Some((a, b)) = pool else { return false };
        ip.parse::<std::net::Ipv4Addr>().is_ok_and(|x| x >= a && x <= b)
    };
    let mut sheets = String::new();
    let rows: Vec<(String, Vec<String>)> = st
        .iter()
        .map(|r| {
            let id = format!("res-{}", r.mac.replace(':', ""));
            sheets.push_str(&ui::sheet(&id, &format!("Remove the reservation of {}?", r.ip), "The device gets a pool address at its next renewal.", &form("/reservations/remove", c.csrf, "", &format!("{}{}", ui::hidden("mac", &r.mac), ui::button("Remove", Btn::Destructive, Some("trash-2"), false)))));
            let k = known.iter().find(|k| k.mac == r.mac);
            (
                String::new(),
                vec![
                    esc(r.name.as_deref().or(k.and_then(|k| k.name.as_deref())).unwrap_or("-")),
                    esc(&r.mac),
                    esc(&r.ip),
                    badge(if in_pool(&r.ip) { "in the pool" } else { "outside the pool" }, Tone::Plain, false),
                    if k.is_some_and(|k| k.online) { badge("online", Tone::Solid, true) } else { badge("offline", Tone::Line, false) },
                    ui::sheet_link(&id, "Remove", Btn::Ghost, Some("trash-2"), true),
                ],
            )
        })
        .collect();
    let list = if rows.is_empty() { card(&empty("bookmark", "No reservations", Some("Devices get a free address from the pool."))) } else { ui::table_html("", &["Name", "MAC", "Address", "Pool", "Now", ""], &rows, true) };
    let pool_txt = pool.map(|(a, b)| format!("{a} to {b}")).unwrap_or_else(|| "-".into());
    out.push_str(&group(&format!("Reserved addresses ({})", st.len()), &list, Some(&format!("Main network {}/{}, router {router}, pool {pool_txt}. A reservation may be inside or outside the pool; the pool skips it.", net.0, net.1))));
    out.push_str(&sheets);
    // current devices without a reservation
    let free: Vec<&Known> = known.iter().filter(|k| k.lan.as_deref() == Some("lan") && k.ip.is_some() && !st.iter().any(|r| r.mac == k.mac)).collect();
    if !free.is_empty() {
        let mut c2 = String::from("<div class=\"card\">");
        for k in &free {
            let ip = k.ip.clone().unwrap_or_default();
            let f = form("/reservations/add", c.csrf, "inline", &format!("{}{}{}{}", ui::hidden("mac", &k.mac), ui::hidden("ip", &ip), ui::hidden("name", k.name.as_deref().unwrap_or("")), ui::button("Reserve", Btn::Secondary, Some("bookmark"), true)));
            c2.push_str(&row_html(Some(if k.online { "smartphone" } else { "laptop" }), &k.label(), Some(&k.mac), &f));
        }
        c2.push_str("</div>");
        out.push_str(&group("Reserve a current address", &c2, None));
    }
    let add = form(
        "/reservations/add",
        c.csrf,
        "card",
        &format!(
            "{}{}{}{}",
            field("MAC address", &ui::input("text", "mac", "", " required autocomplete=\"off\" spellcheck=\"false\" autocapitalize=\"off\" placeholder=\"aa:bb:cc:dd:ee:ff\" maxlength=\"17\""), None),
            field("Address", &ui::input("text", "ip", "", " required inputmode=\"decimal\" autocomplete=\"off\" placeholder=\"10.42.0.50\""), None),
            field("Name (optional)", &ui::input("text", "name", "", " maxlength=\"63\" autocomplete=\"off\" autocapitalize=\"off\""), Some("Also its DNS name: nas becomes nas.lan")),
            ui::actions(&ui::button("Reserve", Btn::Primary, Some("plus"), false))
        ),
    );
    out.push_str(&group("Add a reservation", &add, Some("Saving restarts DHCP and DNS; they pause for a moment.")));
    out
}

// ------------------------------------------------------------------ static routes

/// One kernel route for the table at the bottom of the Static routes page.
#[derive(Debug, Clone, PartialEq)]
pub struct KRoute {
    pub dest: String,
    pub gateway: String,
    pub iface: String,
    pub metric: u32,
}

/// /proc/net/route (IPv4; little-endian hex) and /proc/net/ipv6_route.
pub fn kernel_routes(proc_root: &std::path::Path) -> Vec<KRoute> {
    let mut v = Vec::new();
    if let Ok(t) = std::fs::read_to_string(proc_root.join("net/route")) {
        for l in t.lines().skip(1) {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 8 {
                continue;
            }
            let hex = |s: &str| u32::from_str_radix(s, 16).ok().map(|x| std::net::Ipv4Addr::from(x.swap_bytes()));
            let (Some(d), Some(g), Some(m)) = (hex(f[1]), hex(f[2]), hex(f[7])) else { continue };
            let len = u32::from(m).count_ones();
            v.push(KRoute { dest: if len == 0 { "default".into() } else { format!("{d}/{len}") }, gateway: if g.is_unspecified() { "-".into() } else { g.to_string() }, iface: f[0].to_string(), metric: f[6].parse().unwrap_or(0) });
        }
    }
    if let Ok(t) = std::fs::read_to_string(proc_root.join("net/ipv6_route")) {
        for l in t.lines() {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() < 10 {
                continue;
            }
            let v6 = |s: &str| u128::from_str_radix(s, 16).ok().map(std::net::Ipv6Addr::from);
            let (Some(d), Some(g)) = (v6(f[0]), v6(f[4])) else { continue };
            let len = u32::from_str_radix(f[1], 16).unwrap_or(0);
            if f[9] == "lo" || d.segments()[0] == 0xff00 {
                continue;
            }
            v.push(KRoute { dest: if len == 0 { "default".into() } else { format!("{d}/{len}") }, gateway: if g.is_unspecified() { "-".into() } else { g.to_string() }, iface: f[9].to_string(), metric: u32::from_str_radix(f[5], 16).unwrap_or(0) });
        }
    }
    v
}

pub fn routes(c: &Ctx, kernel: &[KRoute]) -> String {
    let mut out = String::new();
    if let Some(e) = c.err {
        out.push_str(&error_box(e));
    }
    let Some(rd) = c.rd else {
        out.push_str(&not_installed("route", "routerd's config is not readable", "Static routes are installed by routerd."));
        return out;
    };
    let rs = policy::routes(rd);
    let live = c.routerd().map(|r| r.routes.clone()).unwrap_or_default();
    let mut sheets = String::new();
    let rows: Vec<(String, Vec<String>)> = rs
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let id = format!("rt-{i}");
            sheets.push_str(&ui::sheet(&id, &format!("Remove the route to {}?", r.dest), "It is gone within seconds.", &form("/routes/remove", c.csrf, "", &format!("{}{}", ui::hidden("dest", &r.dest), ui::button("Remove", Btn::Destructive, Some("trash-2"), false)))));
            let st = live.iter().find(|x| x.dest == r.dest);
            let state = match st.map(|x| x.state.as_str()) {
                Some("installed") => badge("installed", Tone::Solid, true),
                Some("waiting") => badge("waiting", Tone::Plain, false),
                Some(o) => badge(o, Tone::Line, false),
                None => badge("not reported", Tone::Line, false),
            };
            let detail = st.and_then(|x| x.detail.clone()).or_else(|| st.and_then(|x| x.interface.clone())).unwrap_or_default();
            (String::new(), vec![esc(&r.dest), esc(&r.gateway), esc(&r.metric.map(|m| m.to_string()).unwrap_or_else(|| "100".into())), format!("{state}{}", if detail.is_empty() { String::new() } else { format!(" <small>{}</small>", esc(&detail)) }), ui::sheet_link(&id, "Remove", Btn::Ghost, Some("trash-2"), true)])
        })
        .collect();
    let list = if rows.is_empty() { card(&empty("route", "No static routes", Some("Add one for a network behind another router on the LAN."))) } else { ui::table_html("", &["Network", "Gateway", "Metric", "State", ""], &rows, true) };
    out.push_str(&group(&format!("Static routes ({})", rs.len()), &list, Some("They come back by themselves after a Wi-Fi restart.")));
    out.push_str(&sheets);
    let add = form(
        "/routes/add",
        c.csrf,
        "card",
        &format!(
            "{}{}{}{}{}",
            field("Network", &ui::input("text", "dest", "", " required autocomplete=\"off\" spellcheck=\"false\" placeholder=\"192.168.50.0/24\""), Some("IPv4 or IPv6, with the prefix length")),
            field("Gateway", &ui::input("text", "gateway", "", " required autocomplete=\"off\" spellcheck=\"false\" placeholder=\"10.42.0.20\""), Some("A device on the main network that routes to it")),
            field("LAN (for an IPv6 link-local gateway)", &ui::select("lan", &[(String::new(), "-".into(), true), ("lan".into(), "Main".into(), false), ("guest".into(), "Guest".into(), false)]), None),
            field("Metric", &ui::input("number", "metric", "100", " min=\"0\" max=\"65535\" inputmode=\"numeric\""), None),
            ui::actions(&ui::button("Add route", Btn::Primary, Some("plus"), false))
        ),
    );
    out.push_str(&group("Add a static route", &add, Some("Replies from a routed network come back over the LAN: if the firewall's anti-spoofing drops them, add the network to the lan zone's subnets in firewall.toml. Saving restarts routerd.")));
    let krows: Vec<Vec<String>> = kernel.iter().map(|k| vec![k.dest.clone(), k.gateway.clone(), k.iface.clone(), k.metric.to_string()]).collect();
    out.push_str(&group("Routing table (kernel)", &ui::table(&["Destination", "Gateway", "Interface", "Metric"], &krows), Some("From /proc/net/route and /proc/net/ipv6_route.")));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pages::tests::{HOSTILE, assert_clean};
    use crate::status::{Ap, ApdStatus, Lease, Station};

    pub fn snap(host: &str) -> Snapshot {
        let mut s = Snapshot { now: 1_797_271_200, ..Default::default() };
        s.routerd = Loaded::Ok(
            RouterdStatus {
                leases: vec![
                    Lease { lan: "lan".into(), ip: "10.42.0.105".into(), mac: "02:00:00:00:00:a5".into(), hostname: Some(host.into()), expires_in: Some(100), is_static: false },
                    Lease { lan: "lan".into(), ip: "10.42.0.106".into(), mac: "02:00:00:00:00:a6".into(), hostname: Some("laptop".into()), expires_in: Some(100), is_static: false },
                    Lease { lan: "guest".into(), ip: "10.43.0.120".into(), mac: "02:00:00:00:00:b0".into(), hostname: None, expires_in: Some(100), is_static: false },
                ],
                ..Default::default()
            },
            None,
        );
        s.apd = Loaded::Ok(ApdStatus { aps: vec![Ap { role: "lan".into(), clients: vec![Station { mac: "02:00:00:00:00:A5".into(), ..Default::default() }], ..Default::default() }], ..Default::default() }, None);
        s
    }

    const FW: &str = "[[zone]]\nname = \"lan\"\ninterfaces = [\"wlan0\"]\nsubnets = [\"10.42.0.0/24\"]\n[[zone]]\nname = \"guest\"\ninterfaces = [\"wlan0g\"]\nsubnets = [\"10.43.0.0/24\"]\n\
[access]\nenabled = true\nmode = \"block\"\nblock = [\"02:00:00:00:00:a6\"]\nallow = [\"02:00:00:00:00:a5\"]\n\
[[profile]]\nname = \"kids\"\nmacs = [\"02:00:00:00:00:a5\"]\npaused_until = 1797271800\n[[profile.allow]]\ndays = [\"weekdays\"]\nfrom = \"07:00\"\nto = \"21:00\"\n\
[[ipmac]]\nip = \"10.42.0.105\"\nmac = \"02:00:00:00:00:a5\"\nname = \"phone\"\n[dmz]\nenabled = true\nhost = \"10.42.0.106\"\n";
    const RD: &str = "lan_interface = \"wlan0\"\nlan_address = \"10.42.0.1/24\"\n[dhcp]\npool_start = \"10.42.0.100\"\npool_end = \"10.42.0.199\"\n[[dhcp.static]]\nmac = \"02:00:00:00:00:a6\"\nip = \"10.42.0.50\"\nname = \"nas\"\n[[route]]\ndest = \"192.168.50.0/24\"\ngateway = \"10.42.0.20\"\n[[dns.profile]]\nname = \"kids\"\nmacs = [\"02:00:00:00:00:a5\"]\ncategories = [\"adult\"]\nsafesearch = true\n";

    fn ctx<'a>(s: &'a Snapshot, fw: &'a DocumentMut, rd: &'a DocumentMut, tz: &'a rtime::Tz, csrf: &'a str, err: Option<&'a str>) -> Ctx<'a> {
        Ctx { s, fw: Some(fw), rd: Some(rd), tz, now: 1_797_271_200, me: Some("02:00:00:00:00:a5".into()), pending: None, lapsed: None, csrf, err }
    }

    #[test]
    fn known_devices_merge_leases_and_stations() {
        let s = snap("phone");
        let k = known_devices(&s);
        assert_eq!(k.len(), 3);
        assert_eq!((k[0].name.as_deref(), k[0].online), (Some("laptop"), false));
        assert_eq!((k[1].mac.as_str(), k[1].online), ("02:00:00:00:00:a5", true), "the station's upper-case MAC is the lease's device");
        assert_eq!(mac_of_ip(&s, "10.42.0.106").as_deref(), Some("02:00:00:00:00:a6"));
        assert_eq!(mac_of_ip(&s, "10.42.0.9"), None);
    }

    #[test]
    fn pages_show_states_and_escape() {
        let tz = rtime::Tz::fixed("Asia/Kolkata", 19_800);
        let fw: DocumentMut = FW.parse().unwrap();
        let rd: DocumentMut = RD.parse().unwrap();
        let s = snap("phone");
        let c = ctx(&s, &fw, &rd, &tz, "tok", None);
        let a = access(&c);
        assert!(a.contains("On: no network at all for 1 device on the block list") && a.contains("Block list (1), in force") && a.contains("Allow list (1)") && a.contains("action=\"/access/remove\""), "{a}");
        assert!(a.contains("this device"), "the admin's own device is marked");
        let p = parental(&c);
        assert!(p.contains("href=\"/parental/profile?name=kids\"") && p.contains("No internet now: paused until 23:40") && p.contains("Filter: Adult content, SafeSearch"), "{p}");
        assert!(p.contains("Without network now") && p.contains("blocked (access control)"), "{p}");
        let d = profile(&c, "kids");
        assert!(d.contains("name=\"w0_mon\" value=\"1\" checked") && d.contains("name=\"w1_mon\" value=\"1\">"), "the existing window and a blank one: {d}");
        assert!(d.contains("name=\"cat_adult\" value=\"1\" checked") && d.contains("name=\"safesearch\" value=\"1\" checked") && d.contains("Resume now"), "{d}");
        assert!(profile(&c, "nobody").contains("No such profile"));
        let i = ipmac(&c);
        assert!(i.contains("10.42.0.105") && i.contains("matches") && i.contains("Import from current devices") && i.contains("Bind 2 devices to the current address"), "{i}");
        let z = dmz(&c);
        assert!(z.contains("On: unsolicited traffic goes to 10.42.0.106") && z.contains("n-warn") && z.contains("name=\"enabled\" value=\"1\" checked"), "{z}");
        let r = reservations(&c);
        assert!(r.contains("10.42.0.50") && r.contains("outside the pool") && r.contains("Reserve a current address") && r.contains("pool 10.42.0.100 to 10.42.0.199"), "{r}");
        let k = vec![KRoute { dest: "default".into(), gateway: "10.55.0.1".into(), iface: "usb0".into(), metric: 10 }];
        let rt = routes(&c, &k);
        assert!(rt.contains("192.168.50.0/24") && rt.contains("not reported") && rt.contains("10.55.0.1") && rt.contains("action=\"/routes/add\""), "{rt}");
        // nothing installed: calm pages without forms
        let none = Ctx { fw: None, rd: None, ..ctx(&s, &fw, &rd, &tz, "tok", None) };
        for page in [access(&none), parental(&none), ipmac(&none), dmz(&none), server_access(&none), reservations(&none), routes(&none, &[])] {
            assert!(!page.contains("<form") && page.contains("class=\"empty\""), "{page}");
        }
        for h in HOSTILE {
            let s = snap(h);
            let c = ctx(&s, &fw, &rd, &tz, h, Some(h));
            for page in [access(&c), parental(&c), profile(&c, "kids"), ipmac(&c), dmz(&c), server_access(&c), reservations(&c), routes(&c, &k)] {
                assert_clean(&page, h);
            }
        }
    }

    #[test]
    fn kernel_route_tables() {
        let d = std::env::temp_dir().join(format!("rweb-kroutes-{}", std::process::id()));
        std::fs::create_dir_all(d.join("net")).unwrap();
        std::fs::write(d.join("net/route"), "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\t\tMTU\tWindow\tIRTT\nusb0\t00000000\t0100370A\t0003\t0\t0\t10\t00000000\t0\t0\t0\nwlan0\t00002A0A\t00000000\t0001\t0\t0\t0\t00FFFFFF\t0\t0\t0\n").unwrap();
        std::fs::write(d.join("net/ipv6_route"), "fd123456789a00000000000000000000 40 00000000000000000000000000000000 00 00000000000000000000000000000000 00000100 00000000 00000000 00000001 wlan0\n00000000000000000000000000000001 80 00000000000000000000000000000000 00 00000000000000000000000000000000 00000000 00000000 00000000 00200200       lo\n").unwrap();
        let k = kernel_routes(&d);
        assert_eq!(k[0], KRoute { dest: "default".into(), gateway: "10.55.0.1".into(), iface: "usb0".into(), metric: 10 });
        assert_eq!(k[1], KRoute { dest: "10.42.0.0/24".into(), gateway: "-".into(), iface: "wlan0".into(), metric: 0 });
        assert_eq!(k[2].dest, "fd12:3456:789a::/64");
        assert_eq!(k.len(), 3, "loopback left out");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn why_a_device_is_off() {
        let tz = rtime::Tz::fixed("Asia/Kolkata", 19_800);
        let fw: DocumentMut = FW.parse().unwrap();
        let a = policy::access(&fw);
        let ps = policy::profiles(&fw, None);
        assert_eq!(blocked_why(&a, &ps, &tz, 1_797_271_200, "02:00:00:00:00:a6").as_deref(), Some("blocked (access control)"));
        assert_eq!(blocked_why(&a, &ps, &tz, 1_797_271_200, "02:00:00:00:00:a5").as_deref(), Some("no internet: kids paused until 23:40"));
        assert_eq!(blocked_why(&a, &ps, &tz, 1_797_271_200, "02:00:00:00:00:ff"), None);
        let allow: DocumentMut = FW.replace("mode = \"block\"", "mode = \"allow\"").parse().unwrap();
        assert_eq!(blocked_why(&policy::access(&allow), &[], &tz, 0, "02:00:00:00:00:ff").as_deref(), Some("not on the allow list (access control)"));
    }
}
