//! Config edits and input validation.
//!
//! Pages build a candidate file by editing the current one with toml_edit (comments, layout and
//! unknown keys survive). Every value from a form is validated here before it gets near a file;
//! `rweb apply` validates again and also checks that nothing outside the allowed keys changed.

use std::net::{Ipv4Addr, SocketAddr};
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, Value};

pub fn check_key_path(k: &str) -> Result<(), String> {
    if k.is_empty() || k.len() > 128 {
        return Err(format!("key path {k:?}: empty or too long"));
    }
    for part in k.split('.') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            return Err(format!("key path {k:?}: parts must be [A-Za-z0-9_-]+"));
        }
    }
    Ok(())
}

pub fn parse_doc(text: &str) -> Result<DocumentMut, String> {
    text.parse::<DocumentMut>().map_err(|e| format!("not valid TOML: {}", e.message()))
}

fn get_item<'a>(doc: &'a DocumentMut, key: &str) -> Option<&'a Item> {
    let mut parts = key.split('.');
    let mut item = doc.as_item().get(parts.next()?)?;
    for p in parts {
        item = item.get(p)?;
    }
    Some(item)
}

pub fn get_str(doc: &DocumentMut, key: &str) -> Option<String> {
    get_item(doc, key)?.as_str().map(str::to_string)
}

pub fn get_bool(doc: &DocumentMut, key: &str) -> Option<bool> {
    get_item(doc, key)?.as_bool()
}

pub fn get_str_array(doc: &DocumentMut, key: &str) -> Option<Vec<String>> {
    let a = get_item(doc, key)?.as_array()?;
    Some(a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
}

/// Set `key` (dotted) to `value`, creating tables on the way. Fails if a path part is not a table.
pub fn set_value(doc: &mut DocumentMut, key: &str, value: Value) -> Result<(), String> {
    check_key_path(key)?;
    let parts: Vec<&str> = key.split('.').collect();
    let (last, tables) = parts.split_last().ok_or("empty key")?;
    let mut t: &mut Table = doc.as_table_mut();
    for p in tables {
        if !t.contains_key(p) {
            let mut nt = Table::new();
            nt.set_implicit(true);
            t.insert(p, Item::Table(nt));
        }
        t = t
            .get_mut(p)
            .and_then(Item::as_table_mut)
            .ok_or_else(|| format!("{key}: {p} is not a table"))?;
    }
    match t.get_mut(last) {
        Some(item) if item.is_value() => {
            // keep the decoration (comments) of the existing value
            let decor = item.as_value().map(|v| v.decor().clone());
            let mut v = value;
            if let Some(d) = decor {
                *v.decor_mut() = d;
            }
            *item = Item::Value(v);
        }
        Some(_) => return Err(format!("{key} is a table, not a value")),
        None => {
            t.insert(last, Item::Value(value));
        }
    }
    Ok(())
}

/// Set `key` of a table to `value`, keeping the decoration (comment) of a value already there.
pub fn set_value_in(t: &mut Table, key: &str, value: Value) {
    match t.get_mut(key) {
        Some(item) if item.is_value() => {
            let mut v = value;
            if let Some(d) = item.as_value().map(|v| v.decor().clone()) {
                *v.decor_mut() = d;
            }
            *item = Item::Value(v);
        }
        _ => {
            t.insert(key, Item::Value(value));
        }
    }
}

pub fn str_array(items: &[String]) -> Value {
    let mut a = Array::new();
    for i in items {
        a.push(i.as_str());
    }
    Value::Array(a)
}

fn array_of_tables_mut<'a>(doc: &'a mut DocumentMut, name: &str) -> Option<&'a mut ArrayOfTables> {
    doc.as_table_mut().get_mut(name)?.as_array_of_tables_mut()
}

pub fn array_of_tables<'a>(doc: &'a DocumentMut, name: &str) -> Vec<&'a Table> {
    doc.as_table()
        .get(name)
        .and_then(Item::as_array_of_tables)
        .map(|a| a.iter().collect())
        .unwrap_or_default()
}

pub fn table_name(t: &Table) -> Option<&str> {
    t.get("name")?.as_str()
}

/// Remove every [[name]] entry whose `name` field equals `entry`; returns how many.
pub fn remove_named(doc: &mut DocumentMut, array: &str, entry: &str) -> usize {
    let Some(a) = array_of_tables_mut(doc, array) else { return 0 };
    let before = a.len();
    a.retain(|t| table_name(t) != Some(entry));
    let removed = before - a.len();
    if a.is_empty() {
        doc.as_table_mut().remove(array);
    }
    removed
}

pub fn append_table(doc: &mut DocumentMut, array: &str, t: Table) -> Result<(), String> {
    let root = doc.as_table_mut();
    if !root.contains_key(array) {
        root.insert(array, Item::ArrayOfTables(ArrayOfTables::new()));
    }
    root.get_mut(array)
        .and_then(Item::as_array_of_tables_mut)
        .ok_or_else(|| format!("{array} exists but is not an array of tables"))?
        .push(t);
    Ok(())
}

/// Move the [[array]] entry called `entry` one place up or down (priority order).
pub fn move_named(doc: &mut DocumentMut, array: &str, entry: &str, up: bool) -> Result<(), String> {
    let a = array_of_tables_mut(doc, array).ok_or_else(|| format!("no [[{array}]] entries"))?;
    let tables: Vec<Table> = a.iter().cloned().collect();
    let i = tables
        .iter()
        .position(|t| table_name(t) == Some(entry))
        .ok_or_else(|| format!("no [[{array}]] named {entry:?}"))?;
    let j = if up { i.checked_sub(1) } else { Some(i + 1).filter(|&j| j < tables.len()) };
    let Some(j) = j else { return Ok(()) }; // already first/last
    let mut tables = tables;
    // the tables keep their place in the file (doc position), which is what Display sorts by:
    // swap the positions too, or the file would come out unchanged
    let (pi, pj) = (tables[i].position(), tables[j].position());
    if let (Some(pi), Some(pj)) = (pi, pj) {
        tables[i].set_position(pj);
        tables[j].set_position(pi);
    }
    tables.swap(i, j);
    a.clear();
    for t in tables {
        a.push(t);
    }
    Ok(())
}

pub fn set_named_field(doc: &mut DocumentMut, array: &str, entry: &str, field: &str, v: Value) -> Result<(), String> {
    let a = array_of_tables_mut(doc, array).ok_or_else(|| format!("no [[{array}]] entries"))?;
    let t = a
        .iter_mut()
        .find(|t| table_name(t) == Some(entry))
        .ok_or_else(|| format!("no [[{array}]] named {entry:?}"))?;
    t.insert(field, Item::Value(v));
    Ok(())
}

// ------------------------------------------------------------------ validators (form input)

/// SSID: 1-32 bytes, no control characters (apd hex-encodes anything unusual).
pub fn ssid(s: &str) -> Result<String, String> {
    let s = s.trim_end_matches(['\r', '\n']);
    if s.is_empty() || s.len() > 32 {
        return Err("the network name must be 1 to 32 bytes".into());
    }
    if s.chars().any(char::is_control) {
        return Err("the network name must not contain control characters".into());
    }
    Ok(s.to_string())
}

/// WPA passphrase: 8-63 printable ASCII, or exactly 64 hex digits.
pub fn psk(s: &str) -> Result<String, String> {
    let hex64 = s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
    let pass = (8..=63).contains(&s.len()) && s.bytes().all(|b| (0x20..0x7f).contains(&b));
    if hex64 || pass {
        Ok(s.to_string())
    } else {
        Err("the password must be 8 to 63 printable ASCII characters (or 64 hex digits)".into())
    }
}

pub fn port(s: &str) -> Result<u16, String> {
    match s.trim().parse::<u16>() {
        Ok(p) if p > 0 => Ok(p),
        _ => Err(format!("{:?} is not a port (1-65535)", s.trim())),
    }
}

/// Names of firewall entries, WANs, peers: short and boring.
pub fn entry_name(s: &str) -> Result<String, String> {
    let s = s.trim();
    if s.is_empty() || s.len() > 32 || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') {
        return Err("names are 1-32 characters: letters, digits, - and _".into());
    }
    Ok(s.to_string())
}

pub fn ipv4_in(s: &str, net: Ipv4Addr, prefix: u8) -> Result<Ipv4Addr, String> {
    let ip: Ipv4Addr = s.trim().parse().map_err(|_| format!("{:?} is not an IPv4 address", s.trim()))?;
    let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - u32::from(prefix)) };
    let (i, n) = (u32::from(ip), u32::from(net) & mask);
    if i & mask != n || i == n || i == n | !mask {
        return Err(format!("{ip} is not a host address in {net}/{prefix}"));
    }
    Ok(ip)
}

/// A domain for allow/deny lists: labels of [a-z0-9-], 1-63 each, 253 total; lower-cased.
pub fn domain(s: &str) -> Result<String, String> {
    let d = s.trim().trim_end_matches('.').to_ascii_lowercase();
    let ok = !d.is_empty()
        && d.len() <= 253
        && d.split('.').all(|l| {
            !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-')
                && l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        });
    if ok { Ok(d) } else { Err(format!("{:?} is not a domain name", s.trim())) }
}

/// One domain per line (blank lines and # comments ignored), at most 1000.
pub fn domain_list(text: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let l = line.split('#').next().unwrap_or("").trim();
        if l.is_empty() {
            continue;
        }
        out.push(domain(l)?);
    }
    if out.len() > 1000 {
        return Err("at most 1000 domains here (use a blocklist file for more)".into());
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// DNS upstreams: "resolv.conf" (follow the WAN) or IPv4[:port] entries separated by spaces/commas.
pub enum Upstreams {
    ResolvConf,
    List(Vec<String>),
}

pub fn upstreams(s: &str) -> Result<Upstreams, String> {
    let s = s.trim();
    if s.is_empty() || s == "resolv.conf" {
        return Ok(Upstreams::ResolvConf);
    }
    let mut out = Vec::new();
    for part in s.split([',', ' ', '\n', '\r', '\t']).filter(|p| !p.is_empty()) {
        if part.parse::<Ipv4Addr>().is_err() && part.parse::<SocketAddr>().map(|a| !a.is_ipv4()).unwrap_or(true) {
            return Err(format!("{part:?} is not an IPv4 address (optionally :port)"));
        }
        out.push(part.to_string());
    }
    if out.is_empty() || out.len() > 4 {
        return Err("give 1 to 4 DNS servers, or resolv.conf".into());
    }
    Ok(Upstreams::List(out))
}

// ------------------------------------------------------------------ Telegram (botd.toml, alertd.toml)

/// At most this many allowed chats (botd has no limit; the page and the guard keep it sane).
pub const MAX_CHATS: usize = 100;

/// A Telegram chat id typed into a form: an integer, negative for groups, never 0 (botd and alertd
/// both refuse 0).
pub fn chat_id(s: &str) -> Result<i64, String> {
    let t = s.trim();
    let digits = t.strip_prefix('-').unwrap_or(t);
    if digits.is_empty() || digits.len() > 19 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        let shown: String = t.chars().take(40).collect();
        return Err(format!("{shown:?} is not a chat id: digits only, with a - in front for groups"));
    }
    match t.parse::<i64>() {
        Ok(0) => Err("0 is not a chat id (send /id to the bot from that chat to learn it)".into()),
        Ok(v) => Ok(v),
        Err(_) => Err(format!("{t} is too large for a chat id")),
    }
}

/// What the Telegram page needs from botd.toml.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct TgConf {
    /// `[telegram]` exists: botd runs its Telegram bot (if the token is there).
    pub table: bool,
    pub allowed: Vec<i64>,
    /// `notify_chat_ids` is set: notifications do not simply follow the allowed list.
    pub notify_explicit: bool,
}

fn int_list(i: &Item) -> Option<Vec<i64>> {
    i.as_array()?.iter().map(|v| v.as_integer()).collect()
}

pub fn telegram_conf(doc: &DocumentMut) -> Result<TgConf, String> {
    let Some(item) = doc.as_table().get("telegram") else { return Ok(TgConf::default()) };
    let t = item.as_table_like().ok_or("botd.toml: telegram is not a table")?;
    let allowed = match t.get("allowed_chat_ids") {
        None => Vec::new(),
        Some(i) => int_list(i).ok_or("botd.toml: telegram.allowed_chat_ids must be a list of integers")?,
    };
    Ok(TgConf { table: true, allowed, notify_explicit: t.contains_key("notify_chat_ids") })
}

/// botd.toml with chat `id` added to or removed from `[telegram] allowed_chat_ids`; everything
/// else (comments, layout, other keys) stays as it is. Run by the page (to report errors at once)
/// and again by `rweb apply` on the current file.
pub fn telegram_chats(text: &str, op: crate::pending::ChatOp, id: i64) -> Result<String, String> {
    use crate::pending::ChatOp;
    if id == 0 {
        return Err("0 is not a chat id".into());
    }
    let mut doc = parse_doc(text)?;
    let tg = doc
        .as_table_mut()
        .get_mut("telegram")
        .ok_or("botd.toml has no [telegram] table, so botd's Telegram bot is off: set it up there first")?
        .as_table_like_mut()
        .ok_or("botd.toml: telegram is not a table")?;
    match tg.get_mut("allowed_chat_ids") {
        None => {
            if op == ChatOp::Remove {
                return Err(format!("chat {id} is not in the allowed list"));
            }
            let mut a = Array::new();
            a.push(id);
            tg.insert("allowed_chat_ids", Item::Value(Value::Array(a)));
        }
        Some(item) => {
            let a = item.as_array_mut().ok_or("botd.toml: telegram.allowed_chat_ids must be a list")?;
            if a.iter().any(|v| v.as_integer().is_none()) {
                return Err("botd.toml: telegram.allowed_chat_ids must list integers only".into());
            }
            let has = a.iter().any(|v| v.as_integer() == Some(id));
            match op {
                ChatOp::Allow if has => return Err(format!("chat {id} is already allowed")),
                ChatOp::Allow if a.len() >= MAX_CHATS => return Err(format!("at most {MAX_CHATS} allowed chats")),
                ChatOp::Allow => a.push(id),
                ChatOp::Remove if !has => return Err(format!("chat {id} is not in the allowed list")),
                ChatOp::Remove => {
                    // the first element's spacing (multi-line or not) goes to the new first one
                    let first = a.get(0).map(|v| v.decor().clone());
                    a.retain(|v| v.as_integer() != Some(id));
                    if let (Some(d), Some(v)) = (first, a.get_mut(0)) {
                        *v.decor_mut() = d;
                    }
                }
            }
        }
    }
    Ok(doc.to_string())
}

/// alertd.toml's `chat_id` (None: not set, alerts are only logged).
pub fn alert_chat(doc: &DocumentMut) -> Result<Option<i64>, String> {
    match doc.as_table().get("chat_id") {
        None => Ok(None),
        Some(i) => i.as_integer().map(Some).ok_or_else(|| "alertd.toml: chat_id must be an integer".to_string()),
    }
}

/// alertd.toml with `chat_id = id` (its comment and position kept when it was set before).
pub fn set_alert_chat(text: &str, id: i64) -> Result<String, String> {
    if id == 0 {
        return Err("0 is not a chat id".into());
    }
    let mut doc = parse_doc(text)?;
    if alert_chat(&doc)? == Some(id) {
        return Err(format!("chat {id} already gets the temperature alerts"));
    }
    set_value(&mut doc, "chat_id", Value::from(id))?;
    Ok(doc.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "# top comment\nssid = \"old\" # keep me\n\n[dns]\nupstreams = \"resolv.conf\"\n\n[[wan]]\nname = \"server\"\ninterface = \"usb0\"\n\n[[wan]]\nname = \"ethernet\"\ninterface = \"enx*\"\n";

    #[test]
    fn set_keeps_comments_and_creates_tables() {
        let mut d = parse_doc(DOC).unwrap();
        set_value(&mut d, "ssid", Value::from("new")).unwrap();
        set_value(&mut d, "guest.enabled", Value::from(true)).unwrap();
        let t = d.to_string();
        assert!(t.contains("# top comment"));
        assert!(t.contains("ssid = \"new\" # keep me"), "{t}");
        assert_eq!(get_bool(&d, "guest.enabled"), Some(true));
        assert!(set_value(&mut d, "dns.upstreams.x", Value::from(1)).is_err());
    }

    #[test]
    fn move_and_toggle_named() {
        let mut d = parse_doc(DOC).unwrap();
        move_named(&mut d, "wan", "ethernet", true).unwrap();
        let names: Vec<_> = array_of_tables(&d, "wan").iter().filter_map(|t| table_name(t)).collect();
        assert_eq!(names, ["ethernet", "server"]);
        // the file itself changes, comments and all (the page queues the whole file)
        let t = d.to_string();
        assert!(t.find("name = \"ethernet\"").unwrap() < t.find("name = \"server\"").unwrap(), "{t}");
        assert!(t.contains("# top comment") && t.contains("[dns]"));
        move_named(&mut d, "wan", "ethernet", true).unwrap(); // already first: no-op
        set_named_field(&mut d, "wan", "server", "enabled", Value::from(false)).unwrap();
        assert!(d.to_string().contains("enabled = false"));
        assert!(move_named(&mut d, "wan", "nope", true).is_err());
    }

    #[test]
    fn remove_and_append() {
        let mut d = parse_doc(DOC).unwrap();
        assert_eq!(remove_named(&mut d, "wan", "server"), 1);
        assert_eq!(remove_named(&mut d, "wan", "ethernet"), 1);
        assert!(!d.to_string().contains("[[wan]]"));
        let mut t = Table::new();
        t.insert("name", Item::Value(Value::from("x")));
        append_table(&mut d, "redirect", t).unwrap();
        assert!(d.to_string().contains("[[redirect]]"));
    }

    #[test]
    fn validators() {
        assert!(ssid("").is_err());
        assert!(ssid(&"a".repeat(33)).is_err());
        assert!(ssid("bad\u{7}").is_err());
        assert_eq!(ssid("Café 5G").unwrap(), "Café 5G");
        assert!(psk("short").is_err());
        assert!(psk("goodpassword").is_ok());
        assert!(psk("tab\tpassword").is_err());
        assert!(psk(&"ab".repeat(32)).is_ok());
        assert!(port("0").is_err() && port("65536").is_err() && port("8080").is_ok());
        let net: Ipv4Addr = "10.42.0.0".parse().unwrap();
        assert!(ipv4_in("10.42.0.50", net, 24).is_ok());
        assert!(ipv4_in("10.42.0.0", net, 24).is_err());
        assert!(ipv4_in("10.42.0.255", net, 24).is_err());
        assert!(ipv4_in("10.43.0.5", net, 24).is_err());
        assert_eq!(domain("Ads.Example.COM.").unwrap(), "ads.example.com");
        assert!(domain("bad_domain.com").is_err() && domain("-x.com").is_err() && domain("<script>").is_err());
        assert_eq!(domain_list("b.com\n# c\na.com\na.com\n\n").unwrap(), ["a.com", "b.com"]);
        assert!(matches!(upstreams("resolv.conf").unwrap(), Upstreams::ResolvConf));
        assert!(matches!(upstreams("1.1.1.1, 9.9.9.9:53").unwrap(), Upstreams::List(l) if l.len() == 2));
        assert!(upstreams("evil.com").is_err() && upstreams("::1").is_err());
        assert!(entry_name("Web-1").is_ok() && entry_name("a b").is_err() && entry_name("<x>").is_err());
        assert_eq!(chat_id(" 5550001 "), Ok(5550001));
        assert_eq!(chat_id("-1001234567890"), Ok(-1001234567890));
        for bad in ["", "-", "0", "-0", "12a", "1.5", "+5", "--5", "99999999999999999999", "<script>", "5 5"] {
            assert!(chat_id(bad).is_err(), "{bad:?}");
        }
        assert!(chat_id("9223372036854775808").unwrap_err().contains("too large"));
    }

    const BOTD: &str = "# botd config\nmac_bytes_shown = 3\n\n[telegram]\n# who may use the bot\nallowed_chat_ids = [5550001, -1001234567890] # core\nadmin_user_ids = [5550001]\n\n[telegram.notify]\nonline = true\n";

    #[test]
    fn telegram_chats_edit_keeps_everything_else() {
        use crate::pending::ChatOp::{Allow, Remove};
        let added = telegram_chats(BOTD, Allow, 7770007).unwrap();
        assert!(added.contains("allowed_chat_ids = [5550001, -1001234567890, 7770007] # core"), "{added}");
        assert!(added.contains("# botd config") && added.contains("# who may use the bot") && added.contains("[telegram.notify]\nonline = true"));
        assert_eq!(telegram_conf(&parse_doc(&added).unwrap()).unwrap().allowed, vec![5550001, -1001234567890, 7770007]);
        let removed = telegram_chats(&added, Remove, 5550001).unwrap();
        assert!(removed.contains("allowed_chat_ids = [-1001234567890, 7770007] # core"), "{removed}");
        assert!(telegram_chats(BOTD, Allow, 5550001).unwrap_err().contains("already allowed"));
        assert!(telegram_chats(BOTD, Remove, 42).unwrap_err().contains("not in the allowed list"));
        assert!(telegram_chats(BOTD, Allow, 0).is_err());
        // no [telegram]: refused (adding it would switch the Telegram bot on)
        assert!(telegram_chats("mac_bytes_shown = 3\n", Allow, 1).unwrap_err().contains("no [telegram] table"));
        // no list yet: created
        let fresh = telegram_chats("[telegram]\nadmin_user_ids = []\n", Allow, -5).unwrap();
        assert_eq!(telegram_conf(&parse_doc(&fresh).unwrap()).unwrap(), TgConf { table: true, allowed: vec![-5], notify_explicit: false });
        assert!(telegram_chats("[telegram]\nallowed_chat_ids = [\"x\"]\n", Allow, 1).is_err());
        // multi-line lists stay multi-line
        let ml = "[telegram]\nallowed_chat_ids = [\n  1,\n  2,\n]\n";
        let out = telegram_chats(ml, Remove, 1).unwrap();
        assert!(out.contains("[\n  2,\n]"), "{out}");
        let full: String = format!("[telegram]\nallowed_chat_ids = [{}]\n", (1..=MAX_CHATS as i64).map(|i| i.to_string()).collect::<Vec<_>>().join(", "));
        assert!(telegram_chats(&full, Allow, -1).unwrap_err().contains("at most"));
        assert!(telegram_conf(&parse_doc("[telegram]\nnotify_chat_ids = [1]\n").unwrap()).unwrap().notify_explicit);
    }

    #[test]
    fn alert_chat_edit() {
        let a = "# alertd\n# Telegram chat to alert\nchat_id = 5550001 # me\nthreshold_c = 45.0\n";
        let out = set_alert_chat(a, -1001234567890).unwrap();
        assert_eq!(out, "# alertd\n# Telegram chat to alert\nchat_id = -1001234567890 # me\nthreshold_c = 45.0\n");
        assert_eq!(alert_chat(&parse_doc(&out).unwrap()), Ok(Some(-1001234567890)));
        assert!(set_alert_chat(a, 5550001).unwrap_err().contains("already"));
        assert!(set_alert_chat(a, 0).is_err());
        let unset = set_alert_chat("# only comments\nthreshold_c = 50\n", 7).unwrap();
        assert_eq!(alert_chat(&parse_doc(&unset).unwrap()), Ok(Some(7)));
        assert!(unset.contains("# only comments") && unset.contains("threshold_c = 50"));
        assert!(alert_chat(&parse_doc("chat_id = \"@me\"").unwrap()).is_err());
    }
}
