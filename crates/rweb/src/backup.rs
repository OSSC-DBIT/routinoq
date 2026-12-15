//! Backup and restore of the router's settings: one JSON bundle (README "Backup and restore").
//!
//! ```json
//! {"format":"ossc-router-backup","version":1,"created":1797000000,"host":"ossc","rweb":"0.1.0",
//!  "secrets":false,"files":{"etc/rustino/ap.toml":"country = \"IN\"\n...","etc/routerd.toml":"..."}}
//! ```
//!
//! The names are keys of a fixed catalog (`lookup`), never paths: each one maps to a destination
//! from rweb.toml, so a bundle cannot name a file outside the list (no `..`, no absolute path, no
//! link of any kind: JSON has none). Unknown names make the whole bundle invalid. rweb builds the
//! plain backup itself (the configs are 0644); a backup with the secrets, a restore check and a
//! restore are done by `rweb apply` (root), which parses the staged bundle again from scratch.

use crate::config::Config;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

pub const FORMAT: &str = "ossc-router-backup";
/// One file in a bundle, and the whole bundle (an upload is refused above this).
pub const MAX_FILE_BYTES: usize = 256 * 1024;
pub const MAX_BUNDLE_BYTES: usize = 1024 * 1024;
/// Staged uploads and prepared backups are deleted after this.
pub const KEEP_S: u64 = 3600;

/// The daemon a config file belongs to: its checker, and what to restart after a restore.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Daemon {
    Apd,
    Routerd,
    Wand,
    Firewall,
    Botd,
    Alertd,
    Sqmd,
    Upnpd,
    Wgd,
    Mdnsd,
    /// led.toml (the LED page); its `socket` path is kept as installed by the restore's path rule.
    Ledd,
    /// ddns.toml (the Dynamic DNS page).
    Ddnsd,
    /// rweb.toml: backed up, never restored from the page (it says what the page may change and
    /// which programs `rweb apply` runs as root).
    Rweb,
}

impl Daemon {
    pub fn label(self) -> &'static str {
        match self {
            Daemon::Apd => "Wi-Fi (apd)",
            Daemon::Routerd => "DHCP/DNS (routerd)",
            Daemon::Wand => "WAN (wand)",
            Daemon::Firewall => "firewall (rfw)",
            Daemon::Botd => "Telegram/Discord bot (botd)",
            Daemon::Alertd => "temperature alerts (alertd)",
            Daemon::Sqmd => "SQM (sqmd)",
            Daemon::Upnpd => "UPnP (upnpd)",
            Daemon::Wgd => "VPN (wgd)",
            Daemon::Mdnsd => "mDNS (mdnsd)",
            Daemon::Ledd => "LED matrix (ledd)",
            Daemon::Ddnsd => "dynamic DNS (ddnsd)",
            Daemon::Rweb => "this web page (rweb)",
        }
    }

    /// The checker for a candidate file: (program, arguments before the file).
    pub fn checker(self, cfg: &Config) -> Option<(PathBuf, &'static str)> {
        let c = &cfg.commands;
        Some(match self {
            Daemon::Apd => (c.apd.clone(), "--check-config"),
            Daemon::Routerd => (c.routerd.clone(), "--check-config"),
            Daemon::Wand => (c.wand.clone(), "--check-config"),
            Daemon::Firewall => (c.rfw.clone(), "check"),
            Daemon::Botd => (c.botd.clone(), "--check-config"),
            Daemon::Alertd => (c.alertd.clone(), "--check-config"),
            Daemon::Sqmd => (c.sqmd.clone(), "--check-config"),
            Daemon::Upnpd => (c.upnpd.clone(), "--check-config"),
            Daemon::Wgd => (c.wgd.clone(), "--check-config"),
            Daemon::Mdnsd => (c.mdnsd.clone(), "--check-config"),
            Daemon::Ledd => (c.ledd.clone(), "check-config"),
            Daemon::Ddnsd => (c.ddnsd.clone(), "--check-config"),
            Daemon::Rweb => return None,
        })
    }
}

/// A secret file: checked by its shape (there is no checker program for these).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Secret {
    /// A WPA passphrase (ap.psk, ap-guest.psk): apd restarts.
    Psk,
    /// A WireGuard key (wg.key, wg-psk-NAME): 32 bytes in base64; wgd restarts.
    WgKey,
    /// A bot token (telegram.token: botd and alertd; discord-bot.token: botd). Empty = not configured.
    Token { botd: bool, alertd: bool },
    /// alertd's Discord webhook URL. Empty = not configured.
    Webhook,
    /// rweb.passwd: an argon2 hash (or empty). Used from rweb's next start.
    Passwd,
    /// ddns.secret: one line (a token or password; empty = not configured); ddnsd restarts.
    Ddns,
}

impl Secret {
    pub fn check(self, text: &str) -> Result<(), String> {
        let t = text.trim_end_matches(['\n', '\r']);
        let printable = |s: &str| s.bytes().all(|b| (0x21..0x7f).contains(&b));
        match self {
            Secret::Psk => crate::edit::psk(t).map(drop),
            Secret::WgKey => {
                let ok = t.len() == 44 && t.ends_with('=') && t[..43].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/');
                if ok { Ok(()) } else { Err("not a WireGuard key (44 base64 characters)".into()) }
            }
            Secret::Token { .. } => {
                if t.len() <= 256 && printable(t) { Ok(()) } else { Err("not a token (one line of printable characters, at most 256)".into()) }
            }
            Secret::Webhook => {
                if t.is_empty() || (t.len() <= 512 && t.starts_with("https://") && printable(t)) { Ok(()) } else { Err("not an https:// webhook URL".into()) }
            }
            Secret::Ddns => {
                if t.len() <= 512 && t.chars().all(|c| !c.is_control()) { Ok(()) } else { Err("not a DDNS token or password (one line, at most 512 characters)".into()) }
            }
            Secret::Passwd => {
                if t.is_empty() || (t.len() <= 256 && t.starts_with("$argon2") && printable(t)) { Ok(()) } else { Err("not an argon2 password hash (rweb passwd)".into()) }
            }
        }
    }

    /// What the file is, for the pages.
    pub fn label(self) -> &'static str {
        match self {
            Secret::Psk => "Wi-Fi password",
            Secret::WgKey => "WireGuard key",
            Secret::Token { .. } => "bot token",
            Secret::Webhook => "Discord webhook",
            Secret::Passwd => "admin password hash",
            Secret::Ddns => "dynamic DNS token",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Toml(Daemon),
    Secret(Secret),
}

/// A file the backup may contain: its name in the bundle, where it lives, what it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub name: String,
    pub path: PathBuf,
    pub kind: Kind,
}

impl Item {
    pub fn secret(&self) -> bool {
        matches!(self.kind, Kind::Secret(_))
    }
}

/// The fixed list: every config file of the router's daemons, then the secrets. The peers'
/// `wg-psk-NAME` files are added by `lookup` / `wg_psk_names`.
pub fn catalog(cfg: &Config) -> Vec<Item> {
    let f = &cfg.files;
    let toml = |n: &str, p: &PathBuf, d| Item { name: n.into(), path: p.clone(), kind: Kind::Toml(d) };
    let sec = |n: &str, p: &PathBuf, s| Item { name: n.into(), path: p.clone(), kind: Kind::Secret(s) };
    vec![
        toml("etc/rustino/ap.toml", &f.ap, Daemon::Apd),
        toml("etc/routerd.toml", &f.routerd, Daemon::Routerd),
        toml("etc/rustino/wan.toml", &f.wand, Daemon::Wand),
        toml("etc/rustino/firewall.toml", &f.firewall, Daemon::Firewall),
        toml("etc/rustino/botd.toml", &f.botd, Daemon::Botd),
        toml("etc/rustino/alertd.toml", &f.alertd, Daemon::Alertd),
        toml("etc/rustino/sqm.toml", &f.sqm, Daemon::Sqmd),
        toml("etc/rustino/upnp.toml", &f.upnp, Daemon::Upnpd),
        toml("etc/rustino/wireguard.toml", &f.wireguard, Daemon::Wgd),
        toml("etc/rustino/mdnsd.toml", &f.mdnsd, Daemon::Mdnsd),
        toml("etc/rustino/led.toml", &f.led, Daemon::Ledd),
        toml("etc/rustino/ddns.toml", &f.ddns, Daemon::Ddnsd),
        toml("etc/rustino/rweb.toml", &f.rweb, Daemon::Rweb),
        sec("etc/rustino/ap.psk", &f.lan_psk, Secret::Psk),
        sec("etc/rustino/ap-guest.psk", &f.guest_psk, Secret::Psk),
        sec("etc/rustino/wg.key", &f.wg_key, Secret::WgKey),
        sec("etc/rustino/wgc.key", &f.wgc_key, Secret::WgKey),
        sec("etc/rustino/wgc.psk", &f.wgc_psk, Secret::WgKey),
        sec("etc/rustino/telegram.token", &f.telegram_token, Secret::Token { botd: true, alertd: true }),
        sec("etc/rustino/discord-bot.token", &f.discord_token, Secret::Token { botd: true, alertd: false }),
        sec("etc/rustino/discord.webhook", &f.discord_webhook, Secret::Webhook),
        sec("etc/rustino/ddns.secret", &f.ddns_secret, Secret::Ddns),
        sec("etc/rustino/rweb.passwd", &cfg.passwd_file, Secret::Passwd),
    ]
}

const WG_PSK: &str = "etc/rustino/wg-psk-";

/// A peer name in `wg-psk-NAME` (wgd's peer names: 1-32 of [A-Za-z0-9_-]).
pub fn valid_peer(n: &str) -> bool {
    !n.is_empty() && n.len() <= 32 && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// The catalog entry for a name in a bundle; None for anything else (refused).
pub fn lookup(cfg: &Config, name: &str) -> Option<Item> {
    if let Some(i) = catalog(cfg).into_iter().find(|i| i.name == name) {
        return Some(i);
    }
    let peer = name.strip_prefix(WG_PSK).filter(|p| valid_peer(p))?;
    let dir = cfg.files.wg_key.parent()?;
    Some(Item { name: name.into(), path: dir.join(format!("wg-psk-{peer}")), kind: Kind::Secret(Secret::WgKey) })
}

/// The `wg-psk-NAME` items for the file names found in wg.key's directory.
pub fn wg_psk_items(cfg: &Config, file_names: &[String]) -> Vec<Item> {
    let mut v: Vec<Item> = file_names.iter().filter_map(|f| f.strip_prefix("wg-psk-")).filter_map(|p| lookup(cfg, &format!("{WG_PSK}{p}"))).collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bundle {
    pub format: String,
    pub version: u32,
    pub created: u64,
    pub host: String,
    pub rweb: String,
    pub secrets: bool,
    pub files: BTreeMap<String, String>,
}

impl Bundle {
    pub fn new(host: &str, now: u64, secrets: bool, files: BTreeMap<String, String>) -> Bundle {
        Bundle { format: FORMAT.into(), version: 1, created: now, host: host.into(), rweb: env!("CARGO_PKG_VERSION").into(), secrets, files }
    }

    pub fn to_json(&self) -> Vec<u8> {
        let mut v = serde_json::to_vec_pretty(self).expect("a bundle serialises");
        v.push(b'\n');
        v
    }
}

/// A name from a bundle, safe to show (bundles come from uploads): printable ASCII, cut short.
pub fn shown(name: &str) -> String {
    let n: String = name.chars().map(|c| if c.is_ascii_graphic() { c } else { '?' }).take(80).collect();
    if name.chars().count() > 80 { format!("{n}...") } else { n }
}

/// Parse and check a bundle (both rweb, on upload, and `rweb apply`, on the staged copy): the
/// format, every name in the catalog, sizes, text, TOML syntax, the secrets' shapes.
pub fn parse(cfg: &Config, bytes: &[u8]) -> Result<(Bundle, Vec<Item>), String> {
    if bytes.len() > MAX_BUNDLE_BYTES {
        return Err(format!("the file is larger than {} KiB: not a backup of this router", MAX_BUNDLE_BYTES / 1024));
    }
    let b: Bundle = serde_json::from_slice(bytes).map_err(|e| format!("not a backup file ({e})"))?;
    if b.format != FORMAT || b.version != 1 {
        return Err(format!("not a backup of this router (format {:?} version {})", shown(&b.format), b.version));
    }
    if b.files.is_empty() {
        return Err("the backup contains no files".into());
    }
    let mut items = Vec::new();
    for (name, text) in &b.files {
        let item = lookup(cfg, name).ok_or_else(|| format!("unknown file {:?} in the backup: nothing was changed", shown(name)))?;
        if text.len() > MAX_FILE_BYTES {
            return Err(format!("{name}: larger than {} KiB", MAX_FILE_BYTES / 1024));
        }
        if text.contains('\0') {
            return Err(format!("{name}: contains a NUL byte"));
        }
        match item.kind {
            Kind::Toml(_) => {
                toml::from_str::<toml::Table>(text).map_err(|e| format!("{name}: not valid TOML: {}", e.message()))?;
            }
            Kind::Secret(s) => s.check(text).map_err(|e| format!("{name}: {e}"))?,
        }
        items.push(item);
    }
    Ok((b, items))
}

// ------------------------------------------------------------------ the path rule

/// Values that are not file or program paths although they contain a '/': IPv4/IPv6 prefixes
/// ("10.42.0.0/24", "fe80::/10"), rates ("25/second").
fn harmless_slash(v: &str) -> bool {
    if let Some((a, p)) = v.split_once('/') {
        let prefix_ok = |max: u8| p.parse::<u8>().is_ok_and(|n| n <= max);
        if a.parse::<std::net::Ipv4Addr>().is_ok() && prefix_ok(32) || a.parse::<std::net::Ipv6Addr>().is_ok() && prefix_ok(128) {
            return true;
        }
        if !a.is_empty() && a.bytes().all(|b| b.is_ascii_digit()) && ["second", "minute", "hour", "day"].contains(&p) {
            return true;
        }
    }
    false
}

/// An mDNS TXT record ("path=/") in mdnsd.toml's `txt` lists: data for clients, never a path.
fn txt_record(name: &str, key: &str, v: &str) -> bool {
    name == "etc/rustino/mdnsd.toml"
        && key.rsplit('.').next().is_some_and(|k| k.starts_with("txt["))
        && v.split_once('=').is_some_and(|(k, _)| !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)))
}

/// A string that names a file, a program or a URL: anything with a '/' but the harmless shapes.
pub fn path_like(v: &str) -> bool {
    v.contains('/') && !harmless_slash(v)
}

fn flatten(prefix: &str, v: &toml::Value, out: &mut BTreeMap<String, toml::Value>) {
    match v {
        toml::Value::Table(t) => {
            for (k, x) in t {
                flatten(&if prefix.is_empty() { k.clone() } else { format!("{prefix}.{k}") }, x, out);
            }
        }
        toml::Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                flatten(&format!("{prefix}[{i}]"), x, out);
            }
            if a.is_empty() {
                out.insert(prefix.to_string(), v.clone());
            }
        }
        other => {
            out.insert(prefix.to_string(), other.clone());
        }
    }
}

/// Every leaf of a TOML document by its dotted key ("guest.ssid", "wan[1].enabled").
pub fn leaves(text: &str) -> BTreeMap<String, toml::Value> {
    let mut out = BTreeMap::new();
    if let Ok(t) = toml::from_str::<toml::Table>(text) {
        flatten("", &toml::Value::Table(t), &mut out);
    }
    out
}

/// The router's standard secret files: a restored config may point at these.
fn standard_secret(cfg: &Config, v: &str) -> bool {
    let f = &cfg.files;
    [&f.lan_psk, &f.guest_psk, &f.wg_key, &f.wgc_key, &f.wgc_psk, &f.ddns_secret, &f.telegram_token, &f.discord_token, &f.discord_webhook].iter().any(|p| p.as_os_str() == v)
        || v.rsplit_once('/').is_some_and(|(d, n)| f.wg_key.parent().is_some_and(|p| p.as_os_str() == d) && n.strip_prefix("wg-psk-").is_some_and(valid_peer))
}

/// A restore never changes which files or programs a daemon uses: every path-like value in the
/// restored file must be in the current file at the same key, or be one of the standard secret
/// files. Removing one is fine (the daemon's root-chosen default applies). This keeps the
/// guard's promise (README "Security model") for whole-file restores: whoever controls the page
/// cannot point a root daemon at a program or file of theirs.
pub fn path_rule(cfg: &Config, name: &str, current: Option<&str>, new: &str) -> Result<(), String> {
    let cur = current.map(leaves).unwrap_or_default();
    for (k, v) in leaves(new) {
        let Some(s) = v.as_str() else { continue };
        if !path_like(s) || txt_record(name, &k, s) || cur.get(&k).and_then(|c| c.as_str()) == Some(s) || standard_secret(cfg, s) {
            continue;
        }
        return Err(format!(
            "{name}: {k} = {:?} is a path that differs from this router's; a restore from the web page never changes file or program paths (edit it on the board)",
            s.chars().take(80).collect::<String>()
        ));
    }
    Ok(())
}

// ------------------------------------------------------------------ the diff summary

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    New,
    Unchanged,
    Changed,
    /// A secret whose current content rweb cannot read (0600 root).
    Secret,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileDiff {
    pub change: Change,
    /// Dotted keys that differ: ("guest.ssid", "changed" | "added" | "removed").
    pub keys: Vec<(String, &'static str)>,
    pub added: usize,
    pub removed: usize,
}

/// Lines only in `b` and only in `a` (a multiset count: enough for a summary).
fn line_counts(a: &str, b: &str) -> (usize, usize) {
    let mut m: BTreeMap<&str, i64> = BTreeMap::new();
    for l in a.lines() {
        *m.entry(l).or_default() -= 1;
    }
    for l in b.lines() {
        *m.entry(l).or_default() += 1;
    }
    let added = m.values().filter(|v| **v > 0).map(|v| *v as usize).sum();
    let removed = m.values().filter(|v| **v < 0).map(|v| (-*v) as usize).sum();
    (added, removed)
}

/// What a restore would do to one TOML file (`current` None: it does not exist yet).
pub fn diff(current: Option<&str>, new: &str) -> FileDiff {
    let Some(cur) = current else {
        return FileDiff { change: Change::New, keys: Vec::new(), added: new.lines().count(), removed: 0 };
    };
    if cur == new {
        return FileDiff { change: Change::Unchanged, keys: Vec::new(), added: 0, removed: 0 };
    }
    let (a, b) = (leaves(cur), leaves(new));
    let mut keys = Vec::new();
    for (k, v) in &b {
        match a.get(k) {
            None => keys.push((k.clone(), "added")),
            Some(x) if x != v => keys.push((k.clone(), "changed")),
            _ => {}
        }
    }
    for k in a.keys().filter(|k| !b.contains_key(*k)) {
        keys.push((k.clone(), "removed"));
    }
    let (added, removed) = line_counts(cur, new);
    FileDiff { change: Change::Changed, keys, added, removed }
}

// ------------------------------------------------------------------ download name, upload parsing

/// "2026-12-14 09:30" (UTC) from unix seconds (days from the civil-from-days algorithm).
pub fn utc(t: u64) -> (i64, u32, u32, u32, u32) {
    let days = (t / 86_400) as i64;
    let secs = t % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, (secs / 3600) as u32, ((secs % 3600) / 60) as u32)
}

/// ossc-backup-HOST-20261214-0930.json (the host cut to safe characters).
pub fn file_name(host: &str, now: u64, secrets: bool) -> String {
    let h: String = host.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(32).collect();
    let (y, m, d, hh, mm) = utc(now);
    format!("ossc-backup-{}-{y:04}{m:02}{d:02}-{hh:02}{mm:02}{}.json", if h.is_empty() { "router" } else { &h }, if secrets { "-with-secrets" } else { "" })
}

/// One part of a multipart/form-data body.
#[derive(Debug, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub filename: Option<String>,
    pub data: Vec<u8>,
}

fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || hay.len() < needle.len() {
        return None;
    }
    (from..=hay.len() - needle.len()).find(|&i| &hay[i..i + needle.len()] == needle)
}

/// A strict multipart/form-data reader for the restore upload (the browser's file form): the
/// boundary from the Content-Type, then parts with a Content-Disposition name. At most 8 parts.
pub fn multipart(content_type: &str, body: &[u8]) -> Result<Vec<Part>, String> {
    let ct = content_type.trim();
    if !ct.to_ascii_lowercase().starts_with("multipart/form-data") {
        return Err("expected a file upload (multipart/form-data)".into());
    }
    let boundary = ct
        .split(';')
        .filter_map(|p| p.trim().split_once('='))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("boundary"))
        .map(|(_, v)| v.trim().trim_matches('"').to_string())
        .filter(|b| !b.is_empty() && b.len() <= 70)
        .ok_or("the upload has no multipart boundary")?;
    let delim = format!("--{boundary}").into_bytes();
    let mut pos = find(body, &delim, 0).ok_or("the upload is not multipart/form-data")? + delim.len();
    let mut parts = Vec::new();
    loop {
        if body.get(pos..pos + 2) == Some(b"--") {
            return Ok(parts);
        }
        if body.get(pos..pos + 2) != Some(b"\r\n") {
            return Err("malformed multipart body".into());
        }
        pos += 2;
        let head_end = find(body, b"\r\n\r\n", pos).ok_or("malformed multipart part")?;
        let head = std::str::from_utf8(&body[pos..head_end]).map_err(|_| "malformed multipart headers")?;
        let mut next = delim.clone();
        next.splice(0..0, b"\r\n".iter().copied());
        let data_end = find(body, &next, head_end + 4).ok_or("malformed multipart body (no closing boundary)")?;
        let mut name = None;
        let mut filename = None;
        for line in head.split("\r\n") {
            let Some((k, v)) = line.split_once(':') else { continue };
            if !k.trim().eq_ignore_ascii_case("content-disposition") {
                continue;
            }
            for p in v.split(';').skip(1) {
                if let Some((pk, pv)) = p.trim().split_once('=') {
                    let pv = pv.trim().trim_matches('"').to_string();
                    match pk.trim() {
                        "name" => name = Some(pv),
                        "filename" => filename = Some(pv),
                        _ => {}
                    }
                }
            }
        }
        parts.push(Part { name: name.ok_or("a multipart part has no name")?, filename, data: body[head_end + 4..data_end].to_vec() });
        if parts.len() > 8 {
            return Err("too many parts in the upload".into());
        }
        pos = data_end + next.len();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::default()
    }

    fn bundle(files: &[(&str, &str)]) -> Vec<u8> {
        Bundle::new("ossc", 1_797_000_000, false, files.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()).to_json()
    }

    #[test]
    fn names_are_catalog_keys_never_paths() {
        let c = cfg();
        assert_eq!(lookup(&c, "etc/rustino/ap.toml").unwrap().path, PathBuf::from("/etc/rustino/ap.toml"));
        assert_eq!(lookup(&c, "etc/routerd.toml").unwrap().path, PathBuf::from("/etc/routerd.toml"));
        assert_eq!(lookup(&c, "etc/rustino/wg-psk-phone").unwrap().path, PathBuf::from("/etc/rustino/wg-psk-phone"));
        for bad in [
            "/etc/shadow",
            "etc/rustino/../shadow",
            "etc/rustino/ap.toml/../../shadow",
            "../etc/rustino/ap.toml",
            "./etc/rustino/ap.toml",
            "etc/rustino//ap.toml",
            "etc/rustino/wg-psk-../../x",
            "etc/rustino/wg-psk-",
            "etc/rustino/wg-psk-a/b",
            "etc/rustino/sudoers.toml",
            "etc/rustino/AP.TOML",
            "",
        ] {
            assert!(lookup(&c, bad).is_none(), "{bad}");
        }
        // every catalog name is unique and maps under the configured paths
        let names: Vec<String> = catalog(&c).into_iter().map(|i| i.name).collect();
        let mut d = names.clone();
        d.dedup();
        assert_eq!(names, d);
        let items = wg_psk_items(&c, &["wg-psk-phone".into(), "wg.key".into(), "wg-psk-../x".into(), "wg-psk-lap_top".into()]);
        assert_eq!(items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["etc/rustino/wg-psk-lap_top", "etc/rustino/wg-psk-phone"]);
    }

    #[test]
    fn parse_refuses_unknown_names_bad_content_and_other_formats() {
        let c = cfg();
        let (b, items) = parse(&c, &bundle(&[("etc/rustino/ap.toml", "ssid = \"x\"\n"), ("etc/rustino/ap.psk", "goodpassword1\n")])).unwrap();
        assert_eq!((b.files.len(), items.len(), b.host.as_str()), (2, 2, "ossc"));
        for (files, want) in [
            (vec![("etc/rustino/../../root/.ssh/authorized_keys", "x")], "unknown file"),
            (vec![("/etc/shadow", "x")], "unknown file"),
            (vec![("etc/rustino/ap.toml", "ssid = ")], "not valid TOML"),
            (vec![("etc/rustino/ap.toml", "ssid = \"a\0b\"")], "NUL"),
            (vec![("etc/rustino/ap.psk", "short")], "8 to 63"),
            (vec![("etc/rustino/wg.key", "not a key")], "WireGuard"),
            (vec![("etc/rustino/discord.webhook", "http://evil.example/x")], "https"),
            (vec![("etc/rustino/rweb.passwd", "plaintext")], "argon2"),
            (vec![("etc/rustino/telegram.token", "has space")], "token"),
        ] {
            let e = parse(&c, &bundle(&files)).unwrap_err();
            assert!(e.contains(want), "{files:?}: {e}");
        }
        assert!(parse(&c, b"{not json").unwrap_err().contains("not a backup file"));
        let other = String::from_utf8(bundle(&[("etc/rustino/ap.toml", "x = 1")])).unwrap().replace(FORMAT, "something-else");
        assert!(parse(&c, other.as_bytes()).unwrap_err().contains("not a backup of this router"));
        let extra = String::from_utf8(bundle(&[("etc/rustino/ap.toml", "x = 1")])).unwrap().replacen('{', "{\"symlinks\":{},", 1);
        assert!(parse(&c, extra.as_bytes()).is_err(), "unknown top-level fields are refused");
        assert!(parse(&c, &bundle(&[])).unwrap_err().contains("no files"));
        assert!(parse(&c, &vec![b' '; MAX_BUNDLE_BYTES + 1]).unwrap_err().contains("larger"));
        let big = "x".repeat(MAX_FILE_BYTES + 1);
        assert!(parse(&c, &bundle(&[("etc/rustino/ap.psk", &big)])).unwrap_err().contains("larger"));
        // the empty secrets mean "not configured"
        assert!(parse(&c, &bundle(&[("etc/rustino/telegram.token", ""), ("etc/rustino/rweb.passwd", ""), ("etc/rustino/discord.webhook", "\n")])).is_ok());
        assert!(parse(&c, &bundle(&[("etc/rustino/wg.key", &format!("{}=\n", "A".repeat(43)))])).is_ok());
    }

    #[test]
    fn path_rule_keeps_programs_and_files_as_they_are() {
        let c = cfg();
        let cur = "ssid = \"x\"\nwpa_supplicant = \"/usr/sbin/wpa_supplicant\"\n[guest]\npsk_file = \"/etc/rustino/ap-guest.psk\"\n";
        assert!(path_rule(&c, "ap.toml", Some(cur), cur).is_ok());
        assert!(path_rule(&c, "ap.toml", Some(cur), "ssid = \"y\"\n").is_ok(), "removing one means the default");
        for evil in [
            cur.replace("/usr/sbin/wpa_supplicant", "/var/lib/private/rweb/evil"),
            cur.replace("/usr/sbin/wpa_supplicant", "var/lib/private/rweb/evil"),
            cur.replace("/usr/sbin/wpa_supplicant", "../../tmp/x"),
            format!("{cur}runtime_dir = \"/tmp/x\"\n"),
            "[telegram]\napi = \"https://evil.example\"\n".to_string(),
            "[dns.blocking]\nlists = [\"/etc/shadow\"]\n".to_string(),
        ] {
            assert!(path_rule(&c, "f", Some(cur), &evil).is_err(), "{evil}");
        }
        // standard secret files, CIDRs, rates and TXT records are not paths to protect
        assert!(path_rule(&c, "f", Some(""), "psk_file = \"/etc/rustino/ap.psk\"\n[[peer]]\npreshared_key_file = \"/etc/rustino/wg-psk-phone\"\n").is_ok());
        assert!(path_rule(&c, "f", Some(""), "[[peer]]\npreshared_key_file = \"/etc/rustino/wg-psk-../x\"\n").is_err());
        assert!(path_rule(&c, "f", None, "subnets = [\"10.42.0.0/24\", \"fe80::/10\"]\nlimit = \"10/second\"\naddress = \"10.44.0.1/24\"\n").is_ok());
        // TXT records only in mdnsd.toml's txt lists
        assert!(path_rule(&c, "etc/rustino/mdnsd.toml", None, "[[service]]\nname = \"x\"\ntxt = [\"path=/\"]\n").is_ok());
        assert!(path_rule(&c, "etc/rustino/ap.toml", None, "txt = [\"path=/\"]\n").is_err());
        assert!(path_rule(&c, "etc/rustino/mdnsd.toml", None, "[[service]]\nprogram = \"x=/tmp/evil\"\n").is_err());
        assert!(path_like("http://x") && path_like("/x") && path_like("a/b") && !path_like("10.0.0.0/8") && !path_like("x"));
        assert!(path_like("10.0.0.0/33") && path_like("5/fortnight") && path_like("http://a=b/") && path_like("path=/"));
    }

    #[test]
    fn diff_summary() {
        let a = "ssid = \"x\"\n[guest]\nenabled = true\n[[wan]]\nname = \"a\"\n";
        let b = "ssid = \"y\"\n[guest]\nenabled = true\nssid = \"g\"\n[[wan]]\nname = \"a\"\nenabled = false\n";
        let d = diff(Some(a), b);
        assert_eq!(d.change, Change::Changed);
        assert_eq!(d.keys, vec![("guest.ssid".to_string(), "added"), ("ssid".to_string(), "changed"), ("wan[0].enabled".to_string(), "added")]);
        assert_eq!((d.added, d.removed), (3, 1));
        assert_eq!(diff(Some(a), a).change, Change::Unchanged);
        assert_eq!(diff(None, a).change, Change::New);
        let gone = diff(Some(b), a);
        assert!(gone.keys.contains(&("guest.ssid".to_string(), "removed")));
    }

    #[test]
    fn multipart_upload() {
        let body = b"--XyZ\r\nContent-Disposition: form-data; name=\"csrf\"\r\n\r\nabc\r\n--XyZ\r\nContent-Disposition: form-data; name=\"file\"; filename=\"b.json\"\r\nContent-Type: application/json\r\n\r\n{\"a\":\"--Xy\"}\r\n--XyZ--\r\n";
        let p = multipart("multipart/form-data; boundary=XyZ", body).unwrap();
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].name.as_str(), p[0].data.as_slice()), ("csrf", b"abc".as_slice()));
        assert_eq!((p[1].filename.as_deref(), p[1].data.as_slice()), (Some("b.json"), b"{\"a\":\"--Xy\"}".as_slice()));
        assert!(multipart("application/x-www-form-urlencoded", body).is_err());
        assert!(multipart("multipart/form-data", body).is_err());
        assert!(multipart("multipart/form-data; boundary=XyZ", b"--XyZ\r\nContent-Disposition: form-data; name=\"a\"\r\n\r\nno end").is_err());
        assert!(multipart("multipart/form-data; boundary=\"XyZ\"", body).is_ok());
    }

    #[test]
    fn names_and_dates() {
        assert_eq!(utc(0), (1970, 1, 1, 0, 0));
        assert_eq!(utc(1_797_000_000), (2026, 12, 11, 14, 40));
        assert_eq!(file_name("ossc<x>", 1_797_000_000, false), "ossc-backup-osscx-20261211-1440.json");
        assert_eq!(file_name("", 0, true), "ossc-backup-router-19700101-0000-with-secrets.json");
        assert_eq!(shown("a\nb"), "a?b");
    }
}
