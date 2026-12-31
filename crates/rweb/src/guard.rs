//! What a page may change. `rweb apply` (root) compares the current file with the requested one and
//! refuses any difference outside the allowed keys. Without this, whoever controls rweb could, for
//! example, point apd's `wpa_supplicant = ...` at their own program and get it run as root.
//! The owning daemon's checker still runs afterwards; this is the privilege boundary.

use crate::config::Keys;
use crate::edit;
use crate::pending::Target;
use std::net::Ipv4Addr;
use toml::{Table, Value};

pub const SSH_RULE: &str = "Allow-SSH-WAN";

fn parse(text: &str, what: &str) -> Result<Table, String> {
    toml::from_str::<Table>(text).map_err(|e| format!("{what} is not valid TOML: {}", e.message()))
}

/// Remove a dotted key; prune tables on the way that end up empty. Returns the removed value.
/// Berserk mode in routerd.toml: written by `rweb apply` when the firewall part is confirmed.
pub const STRICT_UNTIL: &str = "dns.blocking.strict_until";

fn take(t: &mut Table, key: &str) -> Option<Value> {
    match key.split_once('.') {
        None => t.remove(key),
        Some((head, rest)) => {
            let sub = t.get_mut(head)?.as_table_mut()?;
            let v = take(sub, rest);
            if sub.is_empty() {
                t.remove(head);
            }
            v
        }
    }
}

fn want_unix(v: Option<Value>, key: &str) -> Result<(), String> {
    match v {
        None => Ok(()),
        Some(Value::Integer(t)) if (1..4_102_444_800).contains(&t) => Ok(()),
        Some(_) => Err(format!("{key} must be a unix time (seconds) before 2100")),
    }
}

fn take_named(t: &mut Table, array: &str, name: &str) -> Vec<Table> {
    let mut out = Vec::new();
    if let Some(Value::Array(a)) = t.get_mut(array) {
        let mut keep = Vec::new();
        for v in a.drain(..) {
            match v {
                Value::Table(tt) if tt.get("name").and_then(Value::as_str) == Some(name) => out.push(tt),
                other => keep.push(other),
            }
        }
        *a = keep;
        if a.is_empty() {
            t.remove(array);
        }
    }
    out
}

fn same(old: &Table, new: &Table, target: Target) -> Result<(), String> {
    if old == new {
        Ok(())
    } else {
        Err(format!(
            "refused: the request changes {} settings that the web page may not change",
            target.label()
        ))
    }
}

fn want_bool(v: Option<Value>, key: &str) -> Result<(), String> {
    match v {
        None | Some(Value::Boolean(_)) => Ok(()),
        Some(_) => Err(format!("{key} must be true or false")),
    }
}

fn want_ssid(v: Option<Value>, key: &str) -> Result<(), String> {
    match v {
        None => Ok(()),
        Some(Value::String(s)) => edit::ssid(&s).map(drop),
        Some(_) => Err(format!("{key} must be a string")),
    }
}

fn want_domains(v: Option<Value>, key: &str) -> Result<(), String> {
    match v {
        None => Ok(()),
        Some(Value::Array(a)) if a.len() <= 1000 => {
            for d in a {
                let s = d.as_str().ok_or_else(|| format!("{key} must list strings"))?;
                if edit::domain(s)? != s {
                    return Err(format!("{key}: {s:?} is not a normalised domain"));
                }
            }
            Ok(())
        }
        Some(_) => Err(format!("{key} must be a list of at most 1000 domains")),
    }
}

/// botd's `allowed_chat_ids`: integers, none 0 (botd refuses 0), no duplicates, a sane number.
fn want_chats(v: Option<Value>) -> Result<(), String> {
    match v {
        None => Ok(()),
        Some(Value::Array(a)) if a.len() <= edit::MAX_CHATS => {
            let mut seen = Vec::new();
            for x in a {
                match x {
                    Value::Integer(i) if i != 0 && !seen.contains(&i) => seen.push(i),
                    _ => return Err("allowed_chat_ids must list distinct non-zero integers".into()),
                }
            }
            Ok(())
        }
        Some(_) => Err(format!("allowed_chat_ids must be a list of at most {} chat ids", edit::MAX_CHATS)),
    }
}

/// apd's band preference: exactly ["5", "2.4"] or ["2.4", "5"] (the Wi-Fi page's two choices).
fn want_bands(v: Option<Value>, key: &str) -> Result<(), String> {
    match v {
        None => Ok(()),
        Some(Value::Array(a)) => {
            let b: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
            if b.len() == a.len() && (b == ["5", "2.4"] || b == ["2.4", "5"]) {
                Ok(())
            } else {
                Err(format!("{key} must be [\"5\", \"2.4\"] or [\"2.4\", \"5\"]"))
            }
        }
        Some(_) => Err(format!("{key} must be a list")),
    }
}

/// sqmd's rates: 0 (that direction not shaped) or 64 kbit/s to 10 Gbit/s (sqmd's own limits).
pub const SQM_MIN_KBIT: i64 = 64;
pub const SQM_MAX_KBIT: i64 = 10_000_000;

fn want_kbit(v: Option<Value>, key: &str) -> Result<(), String> {
    match v {
        None => Ok(()),
        Some(Value::Integer(k)) if k == 0 || (SQM_MIN_KBIT..=SQM_MAX_KBIT).contains(&k) => Ok(()),
        Some(_) => Err(format!("{key} must be 0 or {SQM_MIN_KBIT} to {SQM_MAX_KBIT} kbit/s")),
    }
}

// ------------------------------------------------------------------ Wi-Fi schedule, NTP, LED

/// apd's `[[schedule]]` (Wi-Fi off windows) and `guest.until` (the guest network's time limit).
fn check_ap_schedule(old: &mut Table, new: &mut Table) -> Result<(), String> {
    old.remove("schedule");
    for e in tables(new.remove("schedule"), 16, "schedule")? {
        only_keys(&e, &["networks", "days", "off", "on"], "[[schedule]]")?;
        let nets: Vec<&str> = e.get("networks").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default();
        let n_ok = !nets.is_empty() && nets.len() == e.get("networks").and_then(Value::as_array).map_or(0, |a| a.len()) && nets.iter().all(|n| matches!(*n, "main" | "guest"));
        if !n_ok || (nets.len() == 2 && nets[0] == nets[1]) {
            return Err("schedule.networks must list \"main\" and/or \"guest\"".into());
        }
        let days: Vec<String> = e.get("days").and_then(Value::as_array).map(|a| a.iter().filter_map(|d| d.as_str().map(str::to_string)).collect()).unwrap_or_default();
        if days.iter().any(|d| !rtime::DAY_KEYS.contains(&d.as_str()) && !matches!(d.as_str(), "all" | "weekdays" | "weekend")) {
            return Err("schedule.days must list mon..sun".into());
        }
        rtime::Window::parse(&days, want_str(&e, "off", "a schedule")?, want_str(&e, "on", "a schedule")?)?;
    }
    take(old, "guest.until");
    match take(new, "guest.until") {
        None => Ok(()),
        Some(Value::Integer(u)) if (1..=4_102_444_800).contains(&u) => Ok(()),
        Some(_) => Err("guest.until must be a unix time".into()),
    }
}

/// wand's `[time] servers`: host names or IPv4 addresses, at most 8.
fn check_ntp(old: &mut Table, new: &mut Table) -> Result<(), String> {
    take(old, "time.servers");
    match take(new, "time.servers") {
        None => Ok(()),
        Some(Value::Array(a)) if !a.is_empty() && a.len() <= 8 => {
            for v in a {
                let s = v.as_str().ok_or("time.servers must list names")?;
                if s.parse::<Ipv4Addr>().is_err() && edit::domain(s).ok().as_deref() != Some(s) {
                    return Err(format!("time.servers: {s:?} is not a host name or IPv4 address"));
                }
            }
            Ok(())
        }
        Some(_) => Err("time.servers must list 1 to 8 servers".into()),
    }
}

fn want_level(v: Option<Value>, key: &str) -> Result<(), String> {
    match v {
        None => Ok(()),
        Some(Value::Integer(l)) if (0..=7).contains(&l) => Ok(()),
        Some(_) => Err(format!("{key} must be 0 to 7")),
    }
}

/// ledd's `brightness` and `[night]` (never `socket`: a path).
fn check_led(old: &mut Table, new: &mut Table) -> Result<(), String> {
    take(old, "brightness");
    want_level(take(new, "brightness"), "brightness")?;
    old.remove("night");
    if let Some(n) = new.remove("night") {
        let Value::Table(t) = n else { return Err("night must be a table".into()) };
        only_keys(&t, &["enabled", "days", "from", "to", "brightness"], "[night]")?;
        want_bool(t.get("enabled").cloned(), "night.enabled")?;
        want_level(t.get("brightness").cloned(), "night.brightness")?;
        let days: Vec<String> = t.get("days").and_then(Value::as_array).map(|a| a.iter().filter_map(|d| d.as_str().map(str::to_string)).collect()).unwrap_or_else(|| vec!["all".into()]);
        if days.iter().any(|d| !rtime::DAY_KEYS.contains(&d.as_str()) && d != "all") {
            return Err("night.days must list mon..sun or all".into());
        }
        rtime::Window::parse(&days, t.get("from").and_then(Value::as_str).unwrap_or("22:00"), t.get("to").and_then(Value::as_str).unwrap_or("07:00"))?;
    }
    Ok(())
}

// ------------------------------------------------------------------ device policies (policy.rs)

fn only_keys(t: &Table, keys: &[&str], what: &str) -> Result<(), String> {
    match t.keys().find(|k| !keys.contains(&k.as_str())) {
        Some(k) => Err(format!("refused: {what} may not set {k:?} here")),
        None => Ok(()),
    }
}

fn want_mac_list(v: Option<&Value>, max: usize, what: &str) -> Result<Vec<String>, String> {
    match v {
        None => Ok(vec![]),
        Some(Value::Array(a)) if a.len() <= max => {
            let mut out: Vec<String> = Vec::new();
            for x in a {
                match x.as_str() {
                    Some(m) if crate::policy::is_mac(m) && !out.iter().any(|o| o == m) => out.push(m.to_string()),
                    _ => return Err(format!("{what} must list distinct device MACs (aa:bb:cc:dd:ee:ff)")),
                }
            }
            Ok(out)
        }
        Some(_) => Err(format!("{what} must be a list of at most {max} MACs")),
    }
}

fn tables(v: Option<Value>, max: usize, what: &str) -> Result<Vec<Table>, String> {
    match v {
        None => Ok(vec![]),
        Some(Value::Array(a)) if a.len() <= max => a
            .into_iter()
            .map(|x| match x {
                Value::Table(t) => Ok(t),
                _ => Err(format!("{what} entries must be tables")),
            })
            .collect(),
        Some(_) => Err(format!("{what} must be an array of at most {max} tables")),
    }
}

fn want_str<'a>(t: &'a Table, k: &str, what: &str) -> Result<&'a str, String> {
    t.get(k).and_then(Value::as_str).ok_or_else(|| format!("{what} needs {k}"))
}

fn ipv4_inside(s: &str, nets: &[(Ipv4Addr, u8)]) -> bool {
    nets.iter().any(|(n, p)| edit::ipv4_in(s, *n, *p).is_ok_and(|ip| ip.to_string() == s))
}

/// The page-managed firewall tables: [access], [[profile]], [[ipmac]], [dmz] (rfw checks them
/// again; values never name a file or program).
fn check_device_tables(new: &mut Table, fw: &Table) -> Result<(), String> {
    let nets_of = |zone: &str| -> Vec<(Ipv4Addr, u8)> {
        fw.get("zone").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_table).filter(|z| z.get("name").and_then(Value::as_str) == Some(zone))
            .flat_map(|z| z.get("subnets").and_then(Value::as_array).cloned().unwrap_or_default()).filter_map(|c| {
                let c = c.as_str()?.to_string();
                let (a, p) = c.split_once('/')?;
                Some((a.parse().ok()?, p.parse().ok()?))
            }).collect()
    };
    let (lan, guest) = (nets_of("lan"), nets_of("guest"));
    if let Some(a) = new.remove("access") {
        let Value::Table(t) = a else { return Err("access must be a table".into()) };
        only_keys(&t, &["enabled", "mode", "block", "allow", "zones"], "[access]")?;
        want_bool(t.get("enabled").cloned(), "access.enabled")?;
        if !matches!(t.get("mode").map(|m| m.as_str()), None | Some(Some("block" | "allow"))) {
            return Err("access.mode must be \"block\" or \"allow\"".into());
        }
        want_mac_list(t.get("block"), crate::policy::MAX_ACCESS, "access.block")?;
        want_mac_list(t.get("allow"), crate::policy::MAX_ACCESS, "access.allow")?;
        if let Some(z) = t.get("zones") {
            let ok = z.as_array().is_some_and(|a| !a.is_empty() && a.iter().all(|v| matches!(v.as_str(), Some("lan" | "guest"))));
            if !ok {
                return Err("access.zones must list \"lan\" and/or \"guest\"".into());
            }
        }
    }
    let mut seen: Vec<String> = Vec::new();
    for p in tables(new.remove("profile"), crate::policy::MAX_PROFILES, "profile")? {
        only_keys(&p, &["name", "macs", "paused", "paused_until", "allow"], "[[profile]]")?;
        let name = want_str(&p, "name", "a profile")?;
        if crate::policy::profile_name(name).ok().as_deref() != Some(name) {
            return Err(format!("profile name {name:?} is not allowed"));
        }
        for m in want_mac_list(p.get("macs"), crate::policy::MAX_PROFILE_MACS, "profile.macs")? {
            if seen.contains(&m) {
                return Err(format!("{m} is in two profiles"));
            }
            seen.push(m);
        }
        want_bool(p.get("paused").cloned(), "profile.paused")?;
        match p.get("paused_until") {
            None => {}
            Some(Value::Integer(u)) if (0..=4_102_444_800).contains(u) => {}
            Some(_) => return Err("profile.paused_until must be a unix time".into()),
        }
        for w in tables(p.get("allow").cloned(), crate::policy::MAX_WINDOWS, "profile.allow")? {
            only_keys(&w, &["days", "from", "to"], "[[profile.allow]]")?;
            let days: Vec<String> = w.get("days").and_then(Value::as_array).map(|a| a.iter().filter_map(|d| d.as_str().map(str::to_string)).collect()).unwrap_or_default();
            if days.iter().any(|d| !rtime::DAY_KEYS.contains(&d.as_str())) {
                return Err("profile.allow.days must list mon..sun".into());
            }
            rtime::Window::parse(&days, want_str(&w, "from", "a window")?, want_str(&w, "to", "a window")?)?;
        }
    }
    let mut bound: Vec<(String, String)> = Vec::new();
    for b in tables(new.remove("ipmac"), crate::policy::MAX_IPMAC, "ipmac")? {
        only_keys(&b, &["ip", "mac", "name"], "[[ipmac]]")?;
        let ip = want_str(&b, "ip", "a binding")?.to_string();
        let mac = want_str(&b, "mac", "a binding")?.to_string();
        if !crate::policy::is_mac(&mac) {
            return Err(format!("ipmac: {mac:?} is not a normalised device MAC"));
        }
        if !ipv4_inside(&ip, &lan) && !ipv4_inside(&ip, &guest) {
            return Err(format!("ipmac: {ip} is not a device address of the lan or guest zone"));
        }
        if let Some(n) = b.get("name") {
            edit::entry_name(n.as_str().unwrap_or("<not text>"))?;
        }
        if bound.iter().any(|(i, m)| *i == ip || *m == mac) {
            return Err(format!("ipmac: {ip} or {mac} is bound twice"));
        }
        bound.push((ip, mac));
    }
    if let Some(sv) = new.remove("server") {
        let Value::Table(t) = sv else { return Err("server must be a table".into()) };
        only_keys(&t, &["enabled", "hosts", "allow"], "[server]")?;
        want_bool(t.get("enabled").cloned(), "server.enabled")?;
        want_mac_list(t.get("allow"), crate::policy::MAX_ACCESS, "server.allow")?;
        let hosts: Vec<String> = match t.get("hosts") {
            Some(Value::Array(a)) if a.iter().all(|v| v.as_str().is_some()) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
            _ => return Err("server.hosts must be a list of addresses".into()),
        };
        let inside: Vec<(String, (Ipv4Addr, u8))> = fw
            .get("zone")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_table)
            .filter(|z| !z.get("masq").and_then(Value::as_bool).unwrap_or(false) && !z.get("masq6").and_then(Value::as_bool).unwrap_or(false))
            .flat_map(|z| {
                let name = z.get("name").and_then(Value::as_str).unwrap_or("?").to_string();
                z.get("subnets").and_then(Value::as_array).cloned().unwrap_or_default().into_iter().filter_map(move |c| crate::policy::net_of(c.as_str()?).map(|n| (name.clone(), n)))
            })
            .collect();
        let norm = crate::policy::server_hosts_in(&inside, &hosts).map_err(|e| format!("server.hosts: {e}"))?;
        if norm != hosts {
            return Err("server.hosts must be normalised addresses".into());
        }
    }
    if let Some(b) = new.remove("berserk") {
        let Value::Table(t) = b else { return Err("berserk must be a table".into()) };
        only_keys(&t, &["until"], "[berserk]")?;
        want_unix(t.get("until").cloned(), "berserk.until")?;
    }
    if let Some(d) = new.remove("dmz") {
        let Value::Table(t) = d else { return Err("dmz must be a table".into()) };
        only_keys(&t, &["enabled", "host"], "[dmz]")?;
        want_bool(t.get("enabled").cloned(), "dmz.enabled")?;
        let host = want_str(&t, "host", "[dmz]")?;
        if !ipv4_inside(host, &lan) {
            return Err(format!("dmz.host {host} is not a device address of the lan zone"));
        }
    }
    Ok(())
}

/// The page-managed routerd tables: [[dhcp.static]], [[route]], [[dns.profile]].
fn check_routerd_tables(old: &mut Table, new: &mut Table) -> Result<(), String> {
    take(old, "dhcp.static");
    let lan = new.get("lan_address").and_then(Value::as_str).and_then(|c| {
        let (a, p) = c.split_once('/')?;
        Some((a.parse::<Ipv4Addr>().ok()?, p.parse::<u8>().ok()?))
    });
    let mut seen: Vec<String> = Vec::new();
    for st in tables(take(new, "dhcp.static"), crate::policy::MAX_STATICS, "dhcp.static")? {
        only_keys(&st, &["mac", "ip", "name"], "[[dhcp.static]]")?;
        let mac = want_str(&st, "mac", "a reservation")?.to_ascii_lowercase();
        if crate::policy::mac(&mac).ok().as_deref() != Some(mac.as_str()) {
            return Err(format!("dhcp.static: {mac:?} is not a device MAC"));
        }
        let ip = want_str(&st, "ip", "a reservation")?;
        match lan {
            Some((a, p)) if edit::ipv4_in(ip, a, p).is_ok() => {}
            _ => return Err(format!("dhcp.static: {ip} is not an address of the main LAN")),
        }
        if let Some(n) = st.get("name") {
            crate::policy::host_label(n.as_str().unwrap_or("<not text>"))?;
        }
        for k in [mac.clone(), ip.to_string()] {
            if seen.contains(&k) {
                return Err(format!("dhcp.static: {k} is reserved twice"));
            }
            seen.push(k);
        }
    }
    old.remove("route");
    for rt in tables(new.remove("route"), crate::policy::MAX_ROUTES, "route")? {
        only_keys(&rt, &["dest", "gateway", "lan", "metric"], "[[route]]")?;
        for k in ["dest", "gateway"] {
            let v = want_str(&rt, k, "a route")?;
            if !v.bytes().all(|b| b.is_ascii_hexdigit() || b"./:".contains(&b)) {
                return Err(format!("route.{k} {v:?} is not an address"));
            }
        }
        if !matches!(rt.get("lan").map(|v| v.as_str()), None | Some(Some("lan" | "guest"))) {
            return Err("route.lan must be lan or guest".into());
        }
        match rt.get("metric") {
            None => {}
            Some(Value::Integer(m)) if (0..=65_535).contains(m) => {}
            Some(_) => return Err("route.metric must be 0..65535".into()),
        }
    }
    take(old, "dns.profile");
    for p in tables(take(new, "dns.profile"), crate::policy::MAX_PROFILES, "dns.profile")? {
        only_keys(&p, &["name", "macs", "categories", "block", "allow", "safesearch"], "[[dns.profile]]")?;
        let name = want_str(&p, "name", "a DNS profile")?;
        if crate::policy::profile_name(name).ok().as_deref() != Some(name) {
            return Err(format!("dns.profile name {name:?} is not allowed"));
        }
        want_mac_list(p.get("macs"), crate::policy::MAX_PROFILE_MACS, "dns.profile.macs")?;
        match p.get("categories") {
            None => {}
            Some(Value::Array(a)) if a.iter().all(|c| c.as_str().is_some_and(|c| crate::policy::CATEGORIES.iter().any(|(k, _)| *k == c))) => {}
            Some(_) => return Err("dns.profile.categories must list adult, gambling, social or fakenews".into()),
        }
        want_domains(p.get("block").cloned(), "dns.profile.block")?;
        want_domains(p.get("allow").cloned(), "dns.profile.allow")?;
        want_bool(p.get("safesearch").cloned(), "dns.profile.safesearch")?;
    }
    Ok(())
}

/// `allowed_change(target, current, requested)`: Ok if only permitted keys differ and the new
/// values of those keys are valid.
pub fn allowed_change(target: Target, current: &str, requested: &str, keys: &Keys) -> Result<(), String> {
    let mut old = parse(current, "the current file")?;
    let mut new = parse(requested, "the requested file")?;
    match target {
        Target::Ap => {
            for k in [&keys.ap_ssid, &keys.guest_ssid] {
                take(&mut old, k);
                want_ssid(take(&mut new, k), k)?;
            }
            take(&mut old, &keys.guest_enabled);
            want_bool(take(&mut new, &keys.guest_enabled), &keys.guest_enabled)?;
            take(&mut old, &keys.ap_bands);
            want_bands(take(&mut new, &keys.ap_bands), &keys.ap_bands)?;
            check_ap_schedule(&mut old, &mut new)?;
            same(&old, &new, target)
        }
        Target::Routerd => {
            take(&mut old, &keys.dns_upstreams);
            match take(&mut new, &keys.dns_upstreams) {
                None => {}
                Some(Value::String(s)) if s == "resolv.conf" => {}
                Some(Value::Array(a)) => {
                    let parts: Vec<String> = a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
                    if parts.len() != a.len() {
                        return Err("upstreams must be strings".into());
                    }
                    edit::upstreams(&parts.join(" "))?;
                }
                Some(_) => return Err("upstreams must be \"resolv.conf\" or a list".into()),
            }
            take(&mut old, &keys.adblock_enabled);
            want_bool(take(&mut new, &keys.adblock_enabled), &keys.adblock_enabled)?;
            take(&mut old, &keys.adblock_lans);
            match take(&mut new, &keys.adblock_lans) {
                None => {}
                Some(Value::Array(a)) if a.iter().all(|v| matches!(v.as_str(), Some("lan" | "guest"))) => {}
                Some(_) => return Err(format!("{} must be a list of \"lan\" and/or \"guest\"", keys.adblock_lans)),
            }
            for k in [&keys.adblock_allow, &keys.adblock_deny] {
                take(&mut old, k);
                want_domains(take(&mut new, k), k)?;
            }
            take(&mut old, STRICT_UNTIL);
            want_unix(take(&mut new, STRICT_UNTIL), STRICT_UNTIL)?;
            check_routerd_tables(&mut old, &mut new)?;
            same(&old, &new, target)
        }
        Target::Wand => {
            // the [[wan]] entries may be reordered and enabled/disabled; nothing else
            let strip = |t: &mut Table| -> Result<Vec<Table>, String> {
                let mut wans: Vec<Table> = match t.remove("wan") {
                    None => Vec::new(),
                    Some(Value::Array(a)) => a
                        .into_iter()
                        .map(|v| match v {
                            Value::Table(t) => Ok(t),
                            _ => Err("wan entries must be tables".to_string()),
                        })
                        .collect::<Result<_, _>>()?,
                    Some(_) => return Err("wan must be an array of tables".into()),
                };
                for w in &mut wans {
                    if let Some(e) = w.remove("enabled") {
                        if !e.is_bool() {
                            return Err("enabled must be true or false".into());
                        }
                    }
                }
                wans.sort_by(|a, b| a.get("name").and_then(Value::as_str).cmp(&b.get("name").and_then(Value::as_str)));
                Ok(wans)
            };
            let (ow, nw) = (strip(&mut old)?, strip(&mut new)?);
            if ow != nw {
                return Err("refused: WAN entries may only be reordered or switched on/off here".into());
            }
            check_ntp(&mut old, &mut new)?;
            same(&old, &new, target)
        }
        Target::Firewall => {
            take_named(&mut old, "rule", SSH_RULE);
            for r in take_named(&mut new, "rule", SSH_RULE) {
                if r != ssh_rule() {
                    return Err(format!("refused: rule {SSH_RULE} must be exactly the standard SSH rule"));
                }
            }
            old.remove("redirect");
            match new.remove("redirect") {
                None => {}
                Some(Value::Array(a)) => {
                    if a.len() > 64 {
                        return Err("at most 64 port forwards".into());
                    }
                    let lan = lan_subnet(&new)?;
                    for v in a {
                        let Value::Table(t) = v else { return Err("redirect entries must be tables".into()) };
                        check_redirect(&t, lan)?;
                    }
                }
                Some(_) => return Err("redirect must be an array of tables".into()),
            }
            // [upnp] enabled (the UPnP page); the table may hold nothing else
            take(&mut old, "upnp.enabled");
            want_bool(take(&mut new, "upnp.enabled"), "upnp.enabled")?;
            // the VPN client's zone, its forwardings and IPv6 rule (the VPN page, vpnc.rs)
            crate::vpnc::guard_firewall(&mut old, &mut new)?;
            // access control, parental controls, IP-MAC binding, DMZ (their pages)
            for k in ["access", "profile", "ipmac", "dmz", "server", "berserk"] {
                old.remove(k);
            }
            let zones = new.clone();
            check_device_tables(&mut new, &zones)?;
            same(&old, &new, target)
        }
        Target::Botd => {
            // [telegram] must stay as it is (adding it would switch the Telegram bot on)
            let tg = |t: &Table| t.get("telegram").map(Value::is_table);
            if tg(&old) != Some(true) || tg(&new) != Some(true) {
                return Err("refused: botd.toml must have a [telegram] table before and after the change".into());
            }
            take(&mut old, "telegram.allowed_chat_ids");
            want_chats(take(&mut new, "telegram.allowed_chat_ids"))?;
            same(&old, &new, target)
        }
        Target::Sqm => {
            take(&mut old, "enabled");
            want_bool(take(&mut new, "enabled"), "enabled")?;
            for k in ["download_kbit", "upload_kbit"] {
                take(&mut old, k);
                want_kbit(take(&mut new, k), k)?;
            }
            // the automatic rates: the switch and each direction's range
            take(&mut old, "auto");
            want_bool(take(&mut new, "auto"), "auto")?;
            for dir in ["download", "upload"] {
                let (lo, hi) = (format!("{dir}_min_kbit"), format!("{dir}_max_kbit"));
                let mut end = |k: &str| {
                    take(&mut old, k);
                    match take(&mut new, k) {
                        None => Ok(None),
                        Some(Value::Integer(v)) if (SQM_MIN_KBIT..=SQM_MAX_KBIT).contains(&v) => Ok(Some(v)),
                        Some(_) => Err(format!("{k} must be {SQM_MIN_KBIT} to {SQM_MAX_KBIT} kbit/s")),
                    }
                };
                if let (Some(a), Some(b)) = (end(&lo)?, end(&hi)?) {
                    if a > b {
                        return Err(format!("{lo} is more than {hi}"));
                    }
                }
            }
            same(&old, &new, target)
        }
        Target::Upnp => {
            take(&mut old, "enabled");
            want_bool(take(&mut new, "enabled"), "enabled")?;
            same(&old, &new, target)
        }
        // only `rweb apply`'s VPN client request edits it, with vpnc::guard_wireguard (it needs
        // the standard preshared key path from rweb.toml)
        Target::Wireguard => Err("refused: wireguard.toml is changed only through the VPN client request".into()),
        Target::Ddns => crate::ddns::guard(current, requested),
        Target::Led => {
            check_led(&mut old, &mut new)?;
            same(&old, &new, target)
        }
        Target::Alertd => {
            take(&mut old, "chat_id");
            match take(&mut new, "chat_id") {
                None => {}
                Some(Value::Integer(i)) if i != 0 => {}
                Some(_) => return Err("chat_id must be a non-zero integer".into()),
            }
            same(&old, &new, target)
        }
    }
}

pub fn ssh_rule() -> Table {
    let mut t = Table::new();
    t.insert("name".into(), Value::from(SSH_RULE));
    t.insert("src".into(), Value::from("wan"));
    t.insert("proto".into(), Value::from("tcp"));
    t.insert("dest_port".into(), Value::from(22));
    t
}

/// The lan zone's first subnet in the firewall config (port forwards must point into it).
pub fn lan_subnet(fw: &Table) -> Result<(Ipv4Addr, u8), String> {
    let zones = fw.get("zone").and_then(Value::as_array).ok_or("firewall config has no zones")?;
    let lan = zones
        .iter()
        .filter_map(Value::as_table)
        .find(|z| z.get("name").and_then(Value::as_str) == Some("lan"))
        .ok_or("firewall config has no lan zone")?;
    let cidr = lan
        .get("subnets")
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .ok_or("the lan zone has no subnet")?;
    let (ip, len) = cidr.split_once('/').ok_or("bad lan subnet")?;
    Ok((ip.parse().map_err(|_| "bad lan subnet")?, len.parse().map_err(|_| "bad lan subnet")?))
}

fn check_redirect(t: &Table, (net, prefix): (Ipv4Addr, u8)) -> Result<(), String> {
    const KEYS: [&str; 7] = ["name", "src", "proto", "src_dport", "dest", "dest_ip", "dest_port"];
    if let Some(k) = t.keys().find(|k| !KEYS.contains(&k.as_str())) {
        return Err(format!("refused: port forwards may not set {k:?} here"));
    }
    let s = |k: &str| t.get(k).and_then(Value::as_str).ok_or_else(|| format!("port forward needs {k}"));
    edit::entry_name(s("name")?)?;
    if s("src")? != "wan" || s("dest")? != "lan" {
        return Err("port forwards go from wan to lan only".into());
    }
    if !["tcp", "udp", "tcpudp"].contains(&s("proto")?) {
        return Err("proto must be tcp, udp or tcpudp".into());
    }
    for k in ["src_dport", "dest_port"] {
        match t.get(k).and_then(Value::as_integer) {
            Some(p) if (1..=65535).contains(&p) => {}
            _ => return Err(format!("{k} must be a port 1-65535")),
        }
    }
    edit::ipv4_in(s("dest_ip")?, net, prefix)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys() -> Keys {
        Keys::default()
    }

    const AP: &str = "country = \"IN\"\nssid = \"ardn5\"\nwpa_supplicant = \"/usr/sbin/wpa_supplicant\"\n";

    #[test]
    fn ap_only_ssid_and_guest() {
        let k = keys();
        assert!(allowed_change(Target::Ap, AP, &AP.replace("ardn5", "home"), &k).is_ok());
        let with_guest = format!("{AP}\n[guest]\nenabled = true\nssid = \"guests\"\n");
        assert!(allowed_change(Target::Ap, AP, &with_guest, &k).is_ok());
        assert!(allowed_change(Target::Ap, &with_guest, AP, &k).is_ok());
        // the escalation this guard exists for
        let evil = AP.replace("/usr/sbin/wpa_supplicant", "/var/lib/rweb/evil");
        assert!(allowed_change(Target::Ap, AP, &evil, &k).is_err());
        assert!(allowed_change(Target::Ap, AP, &format!("{AP}psk_file = \"/x\"\n"), &k).is_err());
        assert!(allowed_change(Target::Ap, AP, &AP.replace("ardn5", &"x".repeat(40)), &k).is_err());
        assert!(allowed_change(Target::Ap, AP, &format!("{AP}[guest]\nenabled = \"yes\"\n"), &k).is_err());
        assert!(allowed_change(Target::Ap, AP, "not = [toml", &k).is_err());
    }

    #[test]
    fn ap_bands_only_the_two_orders() {
        let k = keys();
        assert!(allowed_change(Target::Ap, AP, &format!("{AP}bands = [\"2.4\", \"5\"]\n"), &k).is_ok());
        assert!(allowed_change(Target::Ap, AP, &format!("{AP}bands = [\"5\", \"2.4\"]\n"), &k).is_ok());
        let with = format!("{AP}bands = [\"2.4\", \"5\"]\n");
        assert!(allowed_change(Target::Ap, &with, AP, &k).is_ok(), "removing it = apd's default");
        for bad in ["[\"2.4\"]", "[\"5\"]", "[\"6\", \"5\"]", "[\"5\", \"5\"]", "\"5\"", "[5, 2]", "[\"2.4\", \"5\", \"5\"]"] {
            assert!(allowed_change(Target::Ap, AP, &format!("{AP}bands = {bad}\n"), &k).is_err(), "{bad}");
        }
        // the channel lists and width stay as they are
        assert!(allowed_change(Target::Ap, AP, &format!("{AP}channels_5 = [44]\n"), &k).is_err());
        assert!(allowed_change(Target::Ap, AP, &format!("{AP}width_5 = 20\n"), &k).is_err());
    }

    const SQM: &str = "# sqmd\nenabled = false\nwan_interfaces = [\"usb0\", \"enx*\"]\ndownload_kbit = 76500\nupload_kbit = 225000\nqdisc = \"cake\"\nifb = \"ifb4wan\"\n";

    #[test]
    fn sqm_switch_and_rates_only() {
        let k = keys();
        let on = SQM.replace("enabled = false", "enabled = true").replace("76500", "50000").replace("225000", "0");
        assert!(allowed_change(Target::Sqm, SQM, &on, &k).is_ok());
        for bad in ["63", "-1", "10000001", "\"76500\"", "1.5"] {
            assert!(allowed_change(Target::Sqm, SQM, &SQM.replace("76500", bad), &k).is_err(), "{bad}");
        }
        assert!(allowed_change(Target::Sqm, SQM, &SQM.replace("enabled = false", "enabled = 1"), &k).is_err());
        // everything else is refused: interfaces, qdisc, the ifb name
        assert!(allowed_change(Target::Sqm, SQM, &SQM.replace("usb0", "wlan0"), &k).is_err());
        assert!(allowed_change(Target::Sqm, SQM, &SQM.replace("cake", "fq_codel"), &k).is_err());
        assert!(allowed_change(Target::Sqm, SQM, &SQM.replace("ifb4wan", "eth0"), &k).is_err());
        assert!(allowed_change(Target::Sqm, SQM, &format!("{SQM}rtt_ms = 20\n"), &k).is_err());
    }

    #[test]
    fn sqm_automatic_rates() {
        let k = keys();
        let with = |s: &str| allowed_change(Target::Sqm, SQM, &format!("{SQM}{s}"), &k);
        assert_eq!(with("auto = true\ndownload_min_kbit = 20000\ndownload_max_kbit = 250000\nupload_min_kbit = 64\nupload_max_kbit = 64\n"), Ok(()));
        // and back to a file without them
        assert_eq!(allowed_change(Target::Sqm, &format!("{SQM}auto = true\nupload_max_kbit = 9000\n"), SQM, &k), Ok(()));
        for bad in ["auto = 1\n", "download_min_kbit = 0\n", "upload_max_kbit = 10000001\n", "upload_max_kbit = \"9\"\n", "download_min_kbit = 9000\ndownload_max_kbit = 8000\n"] {
            assert!(with(bad).is_err(), "{bad}");
        }
        // whom to ping and how much delay is too much stay out of the page's reach
        assert!(with("auto_ping = [\"10.42.0.7\"]\n").is_err() && with("auto_delay_ms = 500\n").is_err());
    }

    const UPNP: &str = "enabled = false\ninterfaces = [\"wlan0\"]\nexternal_ports = \"1024-65535\"\nmax_mappings = 64\n";

    #[test]
    fn upnp_switch_only() {
        let k = keys();
        assert!(allowed_change(Target::Upnp, UPNP, &UPNP.replace("false", "true"), &k).is_ok());
        assert!(allowed_change(Target::Upnp, UPNP, &UPNP.replace("false", "\"on\""), &k).is_err());
        assert!(allowed_change(Target::Upnp, UPNP, &UPNP.replace("wlan0", "usb0"), &k).is_err());
        assert!(allowed_change(Target::Upnp, UPNP, &UPNP.replace("1024-65535", "1-65535"), &k).is_err());
        assert!(allowed_change(Target::Upnp, UPNP, &UPNP.replace("64", "1024"), &k).is_err());
    }

    const RD: &str = "lan_interface = \"wlan0\"\nlan_address = \"10.42.0.1/24\"\n[dns]\nupstreams = \"resolv.conf\"\ncache_size = 2048\n";

    #[test]
    fn routerd_dns_and_adblock_only() {
        let k = keys();
        let up = RD.replace("\"resolv.conf\"", "[\"1.1.1.1\", \"9.9.9.9:53\"]");
        assert!(allowed_change(Target::Routerd, RD, &up, &k).is_ok());
        let ab = format!("{RD}[dns.blocking]\nenabled = true\nlans = [\"lan\"]\nallow = [\"good.com\"]\ndeny = [\"ads.example.com\"]\n");
        assert!(allowed_change(Target::Routerd, RD, &ab, &k).is_ok());
        assert!(allowed_change(Target::Routerd, RD, &RD.replace("2048", "4096"), &k).is_err());
        assert!(allowed_change(Target::Routerd, RD, &RD.replace("\"resolv.conf\"", "[\"evil.com\"]"), &k).is_err());
        let bad_dom = format!("{RD}[dns.blocking]\ndeny = [\"<x>\"]\n");
        assert!(allowed_change(Target::Routerd, RD, &bad_dom, &k).is_err());
        assert!(allowed_change(Target::Routerd, RD, &RD.replace("wlan0", "eth0"), &k).is_err());
        // only "lan"/"guest" may be listed; other routerd [dns.blocking] keys (lists, response) stay put
        let bad_lans = format!("{RD}[dns.blocking]\nenabled = true\nlans = [\"wan\"]\n");
        assert!(allowed_change(Target::Routerd, RD, &bad_lans, &k).is_err());
        let lists = format!("{RD}[dns.blocking]\nlists = [\"/etc/shadow\"]\n");
        assert!(allowed_change(Target::Routerd, RD, &lists, &k).is_err());
    }

    const WAN: &str = "[[wan]]\nname = \"server\"\ninterface = \"usb0\"\nmethod = \"dhcp\"\n\n[[wan]]\nname = \"ethernet\"\ninterface = \"enx*\"\nmethod = \"dhcp\"\n[failover]\nprobes = [\"1.1.1.1\"]\n";

    #[test]
    fn wand_reorder_and_toggle_only() {
        let k = keys();
        let swapped = "[[wan]]\nname = \"ethernet\"\ninterface = \"enx*\"\nmethod = \"dhcp\"\nenabled = false\n\n[[wan]]\nname = \"server\"\ninterface = \"usb0\"\nmethod = \"dhcp\"\n[failover]\nprobes = [\"1.1.1.1\"]\n";
        assert!(allowed_change(Target::Wand, WAN, swapped, &k).is_ok());
        assert!(allowed_change(Target::Wand, WAN, &WAN.replace("usb0", "eth9"), &k).is_err());
        assert!(allowed_change(Target::Wand, WAN, &WAN.replace("1.1.1.1", "6.6.6.6"), &k).is_err());
        assert!(allowed_change(Target::Wand, WAN, &WAN.replace("method = \"dhcp\"\n\n", "method = \"dhcp\"\nenabled = 3\n\n"), &k).is_err());
    }

    const BOTD: &str = "mac_bytes_shown = 3\n[telegram]\nallowed_chat_ids = [1, -100]\nadmin_user_ids = [1]\ntoken_file = \"/etc/rustino/telegram.token\"\n[discord]\nguild_id = \"1\"\n";

    #[test]
    fn botd_only_the_allowed_chats() {
        let k = keys();
        assert!(allowed_change(Target::Botd, BOTD, &BOTD.replace("[1, -100]", "[1, -100, 7]"), &k).is_ok());
        assert!(allowed_change(Target::Botd, BOTD, &BOTD.replace("[1, -100]", "[]"), &k).is_ok());
        assert!(allowed_change(Target::Botd, BOTD, &BOTD.replace("allowed_chat_ids = [1, -100]\n", ""), &k).is_ok());
        // admins, the token file (a root-read path), other tables: refused
        assert!(allowed_change(Target::Botd, BOTD, &BOTD.replace("admin_user_ids = [1]", "admin_user_ids = [1, 2]"), &k).is_err());
        assert!(allowed_change(Target::Botd, BOTD, &BOTD.replace("/etc/rustino/telegram.token", "/etc/shadow"), &k).is_err());
        assert!(allowed_change(Target::Botd, BOTD, &BOTD.replace("guild_id = \"1\"", "guild_id = \"2\""), &k).is_err());
        // bad values: 0, duplicates, strings, too many
        for bad in ["[1, 0]", "[1, 1]", "[\"1\"]", "5"] {
            assert!(allowed_change(Target::Botd, BOTD, &BOTD.replace("[1, -100]", bad), &k).is_err(), "{bad}");
        }
        let many = format!("[{}]", (1..=101).map(|i| i.to_string()).collect::<Vec<_>>().join(","));
        assert!(allowed_change(Target::Botd, BOTD, &BOTD.replace("[1, -100]", &many), &k).is_err());
        // [telegram] may not appear or disappear
        let none = "mac_bytes_shown = 3\n";
        assert!(allowed_change(Target::Botd, none, "mac_bytes_shown = 3\n[telegram]\nallowed_chat_ids = [5]\n", &k).is_err());
        assert!(allowed_change(Target::Botd, "[telegram]\nallowed_chat_ids = [5]\n", none, &k).is_err());
    }

    #[test]
    fn alertd_only_the_chat() {
        let k = keys();
        let a = "chat_id = 5\nthreshold_c = 45.0\ntoken_file = \"/etc/rustino/telegram.token\"\n";
        assert!(allowed_change(Target::Alertd, a, &a.replace("chat_id = 5", "chat_id = -100"), &k).is_ok());
        assert!(allowed_change(Target::Alertd, "threshold_c = 45.0\n", "chat_id = 9\nthreshold_c = 45.0\n", &k).is_ok());
        assert!(allowed_change(Target::Alertd, a, &a.replace("chat_id = 5", "chat_id = 0"), &k).is_err());
        assert!(allowed_change(Target::Alertd, a, &a.replace("chat_id = 5", "chat_id = \"x\""), &k).is_err());
        assert!(allowed_change(Target::Alertd, a, &a.replace("45.0", "90.0"), &k).is_err());
        assert!(allowed_change(Target::Alertd, a, &a.replace("/etc/rustino/telegram.token", "/root/x"), &k).is_err());
    }

    const FW: &str = "[defaults]\ninput = \"reject\"\n[[zone]]\nname = \"lan\"\ninterfaces = [\"wlan0\"]\nsubnets = [\"10.42.0.0/24\"]\n[[zone]]\nname = \"wan\"\ninterfaces = [\"usb0\"]\n[[rule]]\nname = \"Allow-Ping\"\nsrc = \"wan\"\nproto = \"icmp\"\n[[rule]]\nname = \"Allow-SSH-WAN\"\nsrc = \"wan\"\nproto = \"tcp\"\ndest_port = 22\n";

    #[test]
    fn ap_schedule_ntp_led() {
        let k = keys();
        let ap = format!("{AP}[guest]\nssid = \"g\"\n");
        let sched = format!("{ap}until = 1797300000\n[[schedule]]\nnetworks = [\"guest\"]\ndays = [\"mon\", \"tue\"]\noff = \"23:00\"\non = \"06:00\"\n");
        assert!(allowed_change(Target::Ap, &ap, &sched, &k).is_ok(), "{:?}", allowed_change(Target::Ap, &ap, &sched, &k));
        assert!(allowed_change(Target::Ap, &sched, &ap, &k).is_ok());
        for (from, to) in [("[\"guest\"]", "[\"radio\"]"), ("[\"guest\"]", "[\"guest\", \"guest\"]"), ("[\"guest\"]", "[]"), ("\"23:00\"", "\"11pm\""), ("[\"mon\", \"tue\"]", "[\"x\"]"), ("until = 1797300000", "until = 0"), ("on = \"06:00\"", "on = \"06:00\"\nreboot = true")] {
            assert!(allowed_change(Target::Ap, &ap, &sched.replacen(from, to, 1), &k).is_err(), "{to}");
        }
        let wan = "[[wan]]\nname = \"server\"\ninterface = \"usb0\"\n[time]\nenabled = true\nservers = [\"pool.ntp.org\"]\n";
        assert!(allowed_change(Target::Wand, wan, &wan.replace("[\"pool.ntp.org\"]", "[\"time.cloudflare.com\", \"162.159.200.1\"]"), &k).is_ok());
        for bad in ["[]", "[\"http://x\"]", "[\"a b\"]", "\"pool.ntp.org\""] {
            assert!(allowed_change(Target::Wand, wan, &wan.replace("[\"pool.ntp.org\"]", bad), &k).is_err(), "{bad}");
        }
        assert!(allowed_change(Target::Wand, wan, &wan.replace("enabled = true", "enabled = false"), &k).is_err(), "only the servers");
        let led = "brightness = 7\nsocket = \"/var/run/arduino-router.sock\"\n[night]\nenabled = false\nfrom = \"22:00\"\nto = \"07:00\"\nbrightness = 0\n";
        assert!(allowed_change(Target::Led, led, &led.replace("enabled = false", "enabled = true").replace("brightness = 7", "brightness = 4").replace("22:00", "21:30"), &k).is_ok());
        assert!(allowed_change(Target::Led, "", led, &k).is_err(), "the socket path cannot be added");
        for bad in ["brightness = 8", "brightness = -1", "brightness = \"7\""] {
            assert!(allowed_change(Target::Led, led, &led.replacen("brightness = 7", bad, 1), &k).is_err(), "{bad}");
        }
        assert!(allowed_change(Target::Led, led, &led.replace("/var/run/arduino-router.sock", "/tmp/evil.sock"), &k).is_err());
        assert!(allowed_change(Target::Led, led, &led.replace("from = \"22:00\"", "from = \"22:00\"\nexec = \"x\""), &k).is_err());
    }

    #[test]
    fn berserk_keys() {
        let k = keys();
        for (good, bad) in [("until = 1797291000", "until = 0"), ("until = 5", "until = \"5\""), ("until = 5", "until = 5\nzones = [\"lan\"]"), ("until = 5", "until = 99999999999")] {
            assert!(allowed_change(Target::Firewall, FW, &format!("{FW}[berserk]\n{good}\n"), &k).is_ok(), "{good}");
            assert!(allowed_change(Target::Firewall, FW, &format!("{FW}[berserk]\n{bad}\n"), &k).is_err(), "{bad}");
        }
        let rd = |s: &str| format!("{RD}[dns.blocking]\n{s}\n");
        assert!(allowed_change(Target::Routerd, RD, &rd("strict_until = 1797291000"), &k).is_ok());
        assert!(allowed_change(Target::Routerd, &rd("strict_until = 5"), RD, &k).is_ok(), "and gone again");
        for bad in ["strict_until = -1", "strict_until = \"x\"", "strict_lists = [\"/etc/shadow\"]"] {
            assert!(allowed_change(Target::Routerd, RD, &rd(bad), &k).is_err(), "{bad}");
        }
    }

    #[test]
    fn firewall_server_table() {
        let k = keys();
        let fw = format!("{FW}[[zone]]\nname = \"guest\"\ninterfaces = [\"wlan0g\"]\nsubnets = [\"10.43.0.0/24\"]\n");
        let good = format!("{fw}[server]\nenabled = true\nhosts = [\"10.55.0.0/24\", \"128.0.88.26\"]\nallow = [\"02:00:00:00:00:01\"]\n");
        assert!(allowed_change(Target::Firewall, &fw, &good, &k).is_ok(), "{:?}", allowed_change(Target::Firewall, &fw, &good, &k));
        assert!(allowed_change(Target::Firewall, &good, &fw, &k).is_ok(), "removing it is fine too");
        for (from, to) in [
            ("\"128.0.88.26\"", "\"10.43.0.0/24\""),
            ("\"128.0.88.26\"", "\"10.55.0.7/24\""),
            ("\"128.0.88.26\"", "\"0.0.0.0/0\""),
            ("\"128.0.88.26\"", "\"/etc/passwd\""),
            ("hosts = [\"10.55.0.0/24\", \"128.0.88.26\"]", "hosts = []"),
            ("hosts = [\"10.55.0.0/24\", \"128.0.88.26\"]", "hosts = \"10.55.0.0/24\""),
            ("allow = [\"02:00:00:00:00:01\"]", "allow = [\"FF:FF:FF:FF:FF:FF\"]"),
            ("enabled = true", "enabled = \"yes\""),
            ("enabled = true", "enabled = true\nzones = [\"guest\"]"),
        ] {
            assert!(allowed_change(Target::Firewall, &fw, &good.replacen(from, to, 1), &k).is_err(), "{to}");
        }
    }

    #[test]
    fn firewall_device_tables() {
        let k = keys();
        let fw = format!("{FW}[[zone]]\nname = \"guest\"\ninterfaces = [\"wlan0g\"]\nsubnets = [\"10.43.0.0/24\"]\n");
        let good = format!("{fw}[access]\nenabled = true\nmode = \"block\"\nblock = [\"02:00:00:00:00:01\"]\nallow = []\n[[profile]]\nname = \"kids\"\nmacs = [\"02:00:00:00:00:10\"]\npaused = false\npaused_until = 1797291000\n[[profile.allow]]\ndays = [\"mon\"]\nfrom = \"07:00\"\nto = \"24:00\"\n[[ipmac]]\nip = \"10.43.0.9\"\nmac = \"02:00:00:00:00:09\"\nname = \"tab\"\n[dmz]\nenabled = true\nhost = \"10.42.0.60\"\n");
        assert!(allowed_change(Target::Firewall, &fw, &good, &k).is_ok(), "{:?}", allowed_change(Target::Firewall, &fw, &good, &k));
        assert!(allowed_change(Target::Firewall, &good, &fw, &k).is_ok(), "removing them is fine too");
        for (from, to) in [
            ("block = [\"02:00:00:00:00:01\"]", "block = [\"02:00:00:00:00:01\", \"02:00:00:00:00:01\"]"),
            ("block = [\"02:00:00:00:00:01\"]", "block = [\"AA:BB:CC:DD:EE:01\"]"),
            ("block = [\"02:00:00:00:00:01\"]", "block = [\"ff:ff:ff:ff:ff:ff\"]"),
            ("mode = \"block\"", "mode = \"open\""),
            ("allow = []", "allow = []\nzones = [\"wan\"]"),
            ("allow = []", "allow = []\nlog = \"/tmp/x\""),
            ("name = \"kids\"", "name = \"Kids Room\""),
            ("paused = false", "paused = \"no\""),
            ("paused_until = 1797291000", "paused_until = -1"),
            ("from = \"07:00\"", "from = \"7am\""),
            ("days = [\"mon\"]", "days = [\"funday\"]"),
            ("to = \"24:00\"", "to = \"24:00\"\nchain = \"x\""),
            ("ip = \"10.43.0.9\"", "ip = \"10.55.0.9\""),
            ("name = \"tab\"", "name = \"a;b\""),
            ("host = \"10.42.0.60\"", "host = \"10.43.0.60\""),
            ("host = \"10.42.0.60\"", "host = \"10.42.0.60\"\nports = 1"),
        ] {
            assert!(allowed_change(Target::Firewall, &fw, &good.replacen(from, to, 1), &k).is_err(), "{to}");
        }
        // a MAC in two profiles
        let two = format!("{good}[[profile]]\nname = \"b\"\nmacs = [\"02:00:00:00:00:10\"]\n");
        assert!(allowed_change(Target::Firewall, &fw, &two, &k).unwrap_err().contains("two profiles"));
        // the zones themselves still may not change
        assert!(allowed_change(Target::Firewall, &good, &good.replace("10.43.0.0/24", "10.43.0.0/16"), &k).is_err());
    }

    #[test]
    fn routerd_lan_tables() {
        let k = keys();
        let good = format!("{RD}[[dhcp.static]]\nmac = \"aa:bb:cc:dd:ee:03\"\nip = \"10.42.0.50\"\nname = \"nas\"\n[[route]]\ndest = \"192.168.50.0/24\"\ngateway = \"10.42.0.20\"\nmetric = 100\n[[dns.profile]]\nname = \"kids\"\nmacs = [\"02:00:00:00:00:10\"]\ncategories = [\"adult\"]\nblock = [\"tiktok.com\"]\nallow = []\nsafesearch = true\n");
        assert!(allowed_change(Target::Routerd, RD, &good, &k).is_ok(), "{:?}", allowed_change(Target::Routerd, RD, &good, &k));
        assert!(allowed_change(Target::Routerd, &good, RD, &k).is_ok());
        for (from, to) in [
            ("ip = \"10.42.0.50\"", "ip = \"10.43.0.50\""),
            ("mac = \"aa:bb:cc:dd:ee:03\"", "mac = \"ff:ff:ff:ff:ff:ff\""),
            ("name = \"nas\"", "name = \"n a s\""),
            ("name = \"nas\"", "name = \"nas\"\nlease_seconds = 5"),
            ("gateway = \"10.42.0.20\"", "gateway = \"$(reboot)\""),
            ("metric = 100", "metric = 99999"),
            ("metric = 100", "metric = 100\ntable = 5"),
            ("categories = [\"adult\"]", "categories = [\"/etc/shadow\"]"),
            ("block = [\"tiktok.com\"]", "block = [\"<x>\"]"),
            ("safesearch = true", "safesearch = 1"),
            ("safesearch = true", "safesearch = true\nlists = [\"/x\"]"),
        ] {
            assert!(allowed_change(Target::Routerd, RD, &good.replacen(from, to, 1), &k).is_err(), "{to}");
        }
        let twice = good.replace("[[route]]", "[[dhcp.static]]\nmac = \"aa:bb:cc:dd:ee:03\"\nip = \"10.42.0.51\"\n[[route]]");
        assert!(allowed_change(Target::Routerd, RD, &twice, &k).unwrap_err().contains("twice"));
        // category_dir names a directory: never from the page
        assert!(allowed_change(Target::Routerd, RD, &RD.replace("[dns]\n", "[dns]\ncategory_dir = \"/tmp\"\n"), &k).is_err());
    }

    #[test]
    fn firewall_forwards_and_ssh_toggle_only() {
        let k = keys();
        let no_ssh = FW.replace("[[rule]]\nname = \"Allow-SSH-WAN\"\nsrc = \"wan\"\nproto = \"tcp\"\ndest_port = 22\n", "");
        assert!(allowed_change(Target::Firewall, FW, &no_ssh, &k).is_ok());
        assert!(allowed_change(Target::Firewall, &no_ssh, FW, &k).is_ok());
        let fwd = format!("{FW}[[redirect]]\nname = \"web\"\nsrc = \"wan\"\nproto = \"tcp\"\nsrc_dport = 8080\ndest = \"lan\"\ndest_ip = \"10.42.0.50\"\ndest_port = 80\n");
        assert!(allowed_change(Target::Firewall, FW, &fwd, &k).is_ok());
        assert!(allowed_change(Target::Firewall, FW, &fwd.replace("10.42.0.50", "192.168.0.9"), &k).is_err());
        assert!(allowed_change(Target::Firewall, FW, &fwd.replace("dest = \"lan\"", "dest = \"guest\""), &k).is_err());
        assert!(allowed_change(Target::Firewall, FW, &format!("{fwd}reflection = true\n"), &k).is_err());
        // widening SSH or touching other rules is refused
        assert!(allowed_change(Target::Firewall, FW, &FW.replace("dest_port = 22", "dest_port = 2222"), &k).is_err());
        assert!(allowed_change(Target::Firewall, FW, &FW.replace("input = \"reject\"", "input = \"accept\""), &k).is_err());
        assert!(allowed_change(Target::Firewall, FW, &FW.replace("Allow-Ping", "Allow-Pong"), &k).is_err());
        // [upnp] enabled (the UPnP page), and nothing else in that table
        let up = format!("{FW}[upnp]\nenabled = true\n");
        assert!(allowed_change(Target::Firewall, FW, &up, &k).is_ok());
        assert!(allowed_change(Target::Firewall, &up, FW, &k).is_ok());
        assert!(allowed_change(Target::Firewall, &up, &up.replace("true", "false"), &k).is_ok());
        assert!(allowed_change(Target::Firewall, FW, &format!("{FW}[upnp]\nenabled = \"yes\"\n"), &k).is_err());
        assert!(allowed_change(Target::Firewall, FW, &format!("{FW}[upnp]\nenabled = true\nzone = \"guest\"\n"), &k).is_err());
    }
}
