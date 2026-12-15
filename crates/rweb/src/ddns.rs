//! The Dynamic DNS page's logic (ddnsd, crates/ddnsd): the settings the page may change in
//! /etc/rustino/ddns.toml, the edit `rweb apply` (root) makes on the current file, its guard, and
//! the secret (DuckDNS token, Cloudflare API token, dyndns2 password, the custom URL's {secret}).
//!
//! The secret travels only inside the queued request, is written by root to
//! /etc/rustino/ddns.secret (0600; ddnsd gets it as the credential `ddns-secret`), never into
//! ddns.toml, a result, a log or the page. A change of where updates go (provider, custom URL,
//! dyndns2 server, Cloudflare zone) needs the secret again: otherwise whoever holds the page could
//! send the stored token to a server of theirs.

use serde::{Deserialize, Serialize};
use std::fmt;
use toml_edit::{DocumentMut, Item, Table, Value};

pub const PROVIDERS: &[(&str, &str)] = &[
    ("duckdns", "DuckDNS"),
    ("cloudflare", "Cloudflare"),
    ("dyndns2", "dyndns2 (No-IP, Dynu, others)"),
    ("custom", "Custom URL"),
];

/// What the page sets (no secret).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub enabled: bool,
    pub provider: String,
    pub hostname: String,
    pub ipv4: bool,
    pub ipv6: bool,
    pub interval_s: u64,
    pub force_days: u64,
    /// cloudflare
    pub zone: String,
    pub proxied: bool,
    pub ttl: u32,
    /// dyndns2
    pub server: String,
    pub username: String,
    /// custom
    pub url: String,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SecretChoice {
    Keep,
    Set(String),
}

impl fmt::Debug for SecretChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            SecretChoice::Keep => "Keep",
            SecretChoice::Set(_) => "Set(<redacted>)",
        })
    }
}

/// One change (queued as `{"kind":"ddns","change":{"op":...}}`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum DdnsChange {
    Set { settings: Settings, secret: SecretChoice },
    Enable { enabled: bool },
    /// "Update now": `systemctl reload ddnsd` (SIGHUP: detect and update even without a change,
    /// and try again after a refusal such as badauth).
    UpdateNow,
}

fn clip(s: &str) -> String {
    s.chars().take(60).collect()
}

/// A DNS name as ddnsd takes it (labels of letters, digits, '-'), lower-case, no trailing dot.
pub fn dns_name(s: &str, what: &str) -> Result<String, String> {
    let n = s.trim().trim_end_matches('.').to_ascii_lowercase();
    let ok = !n.is_empty()
        && n.len() <= 253
        && n.split('.').all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'));
    if ok { Ok(n) } else { Err(format!("{what} {:?} is not a valid host name", clip(s))) }
}

/// The secret: one line of printable characters, at most 512.
pub fn secret(s: &str) -> Result<String, String> {
    let s = s.trim();
    if s.is_empty() || s.len() > 512 || s.chars().any(|c| c.is_control()) {
        return Err("the token or password must be one line of up to 512 characters".into());
    }
    Ok(s.to_string())
}

fn https_url(u: &str, what: &str) -> Result<(), String> {
    let rest = u.strip_prefix("https://").ok_or_else(|| format!("{what}: use an https:// address"))?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.contains('{') || host.contains('@') || u.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(format!("{what}: {:?} is not a usable https address", clip(u)));
    }
    Ok(())
}

impl Settings {
    /// The page's checks (ddnsd --check-config, run by root on the result, is the authority).
    pub fn validate(mut self) -> Result<Settings, String> {
        if !PROVIDERS.iter().any(|(k, _)| *k == self.provider) {
            return Err("choose a provider".into());
        }
        self.hostname = dns_name(&self.hostname, "Host name")?;
        if !self.ipv4 && !self.ipv6 {
            return Err("publish IPv4, IPv6 or both".into());
        }
        if !(60..=86_400).contains(&self.interval_s) {
            return Err("check every 1 minute to 24 hours".into());
        }
        if !(1..=365).contains(&self.force_days) {
            return Err("refresh every 1 to 365 days".into());
        }
        match self.provider.as_str() {
            "duckdns" => {
                let sub = self.hostname.strip_suffix(".duckdns.org").unwrap_or(&self.hostname);
                if sub.contains('.') {
                    return Err("DuckDNS: the host name is NAME or NAME.duckdns.org".into());
                }
            }
            "cloudflare" => {
                self.zone = dns_name(&self.zone, "Zone")?;
                if self.hostname != self.zone && !self.hostname.ends_with(&format!(".{}", self.zone)) {
                    return Err(format!("Cloudflare: {} is not in the zone {}", self.hostname, self.zone));
                }
                if self.ttl != 1 && !(60..=86_400).contains(&self.ttl) {
                    return Err("Cloudflare TTL: 1 (automatic) or 60 to 86400 seconds".into());
                }
            }
            "dyndns2" => {
                let s = self.server.trim().trim_start_matches("https://").trim_end_matches('/').to_ascii_lowercase();
                let (host, port) = match s.rsplit_once(':') {
                    Some((h, p)) => (h.to_string(), Some(p.to_string())),
                    None => (s.clone(), None),
                };
                dns_name(&host, "Server")?;
                if port.is_some_and(|p| p.parse::<u16>().map_or(true, |p| p == 0)) {
                    return Err("Server: host[:port]".into());
                }
                self.server = s;
                self.username = self.username.trim().to_string();
                if self.username.is_empty() || self.username.len() > 128 || self.username.contains(':') || self.username.chars().any(char::is_control) {
                    return Err("Username: 1-128 characters, no ':'".into());
                }
            }
            "custom" => {
                self.url = self.url.trim().to_string();
                https_url(&self.url, "URL")?;
                let mut rest = self.url.as_str();
                while let Some(i) = rest.find('{') {
                    let after = &rest[i + 1..];
                    let end = after.find('}').ok_or("URL: an unclosed '{'")?;
                    if !matches!(&after[..end], "hostname" | "ipv4" | "ipv6" | "secret") {
                        return Err(format!("URL: unknown placeholder {{{}}} (use {{hostname}}, {{ipv4}}, {{ipv6}}, {{secret}})", clip(&after[..end])));
                    }
                    rest = &after[end + 1..];
                }
            }
            _ => {}
        }
        Ok(self)
    }

    /// Where updates go: a change of any of these needs the secret again.
    pub fn destination(&self) -> String {
        match self.provider.as_str() {
            "cloudflare" => format!("cloudflare {}", self.zone),
            "dyndns2" => format!("dyndns2 {}", self.server),
            "custom" => format!("custom {}", self.url),
            p => p.to_string(),
        }
    }
}

// ------------------------------------------------------------------ the current file

fn g_str(t: &Table, k: &str) -> String {
    t.get(k).and_then(Item::as_str).unwrap_or("").to_string()
}

fn sub<'a>(d: &'a DocumentMut, k: &str) -> Option<&'a Table> {
    d.get(k).and_then(Item::as_table)
}

/// The settings in ddns.toml (defaults where a key is missing).
pub fn current(d: &DocumentMut) -> Settings {
    let t = d.as_table();
    let int = |t: Option<&Table>, k: &str, def: i64| t.and_then(|t| t.get(k)).and_then(Item::as_integer).unwrap_or(def);
    let cf = sub(d, "cloudflare");
    let dy = sub(d, "dyndns2");
    let cu = sub(d, "custom");
    Settings {
        enabled: t.get("enabled").and_then(Item::as_bool).unwrap_or(false),
        provider: g_str(t, "provider"),
        hostname: g_str(t, "hostname"),
        ipv4: t.get("ipv4").and_then(Item::as_bool).unwrap_or(true),
        ipv6: t.get("ipv6").and_then(Item::as_bool).unwrap_or(false),
        interval_s: int(Some(t), "interval_s", 300).max(0) as u64,
        force_days: int(Some(t), "force_days", 25).max(0) as u64,
        zone: cf.map(|c| g_str(c, "zone")).unwrap_or_default(),
        proxied: cf.and_then(|c| c.get("proxied")).and_then(Item::as_bool).unwrap_or(false),
        ttl: int(cf, "ttl", 1).clamp(0, i64::from(u32::MAX)) as u32,
        server: dy.map(|c| g_str(c, "server")).unwrap_or_default(),
        username: dy.map(|c| g_str(c, "username")).unwrap_or_default(),
        url: cu.map(|c| g_str(c, "url")).unwrap_or_default(),
    }
}

fn table_mut<'a>(d: &'a mut DocumentMut, k: &str) -> Result<&'a mut Table, String> {
    let root = d.as_table_mut();
    if !root.contains_key(k) {
        root.insert(k, Item::Table(Table::new()));
    }
    root.get_mut(k).and_then(Item::as_table_mut).ok_or_else(|| format!("`{k}` in ddns.toml is not a table"))
}

/// Write the page's keys into the current file (comments and the keys the page does not manage,
/// such as ipv4_detect, wan_state or an API base for tests, stay as they are).
pub fn set(d: &mut DocumentMut, s: &Settings) -> Result<(), String> {
    let root = d.as_table_mut();
    let mut put = |k: &str, v: Value| crate::edit::set_value_in(root, k, v);
    put("enabled", Value::from(s.enabled));
    put("provider", Value::from(s.provider.as_str()));
    put("hostname", Value::from(s.hostname.as_str()));
    put("ipv4", Value::from(s.ipv4));
    put("ipv6", Value::from(s.ipv6));
    put("interval_s", Value::from(s.interval_s as i64));
    put("force_days", Value::from(s.force_days as i64));
    match s.provider.as_str() {
        "cloudflare" => {
            let t = table_mut(d, "cloudflare")?;
            crate::edit::set_value_in(t, "zone", Value::from(s.zone.as_str()));
            crate::edit::set_value_in(t, "proxied", Value::from(s.proxied));
            crate::edit::set_value_in(t, "ttl", Value::from(i64::from(s.ttl)));
        }
        "dyndns2" => {
            let t = table_mut(d, "dyndns2")?;
            crate::edit::set_value_in(t, "server", Value::from(s.server.as_str()));
            crate::edit::set_value_in(t, "username", Value::from(s.username.as_str()));
        }
        "custom" => {
            let t = table_mut(d, "custom")?;
            crate::edit::set_value_in(t, "url", Value::from(s.url.as_str()));
        }
        _ => {}
    }
    Ok(())
}

// ------------------------------------------------------------------ guard (root)

/// ddns.toml: only these keys may differ, each of the right type (ddnsd --check-config then
/// checks the values). Everything else must stay as it is: the address echo URLs, wand's state
/// path, the API bases.
pub fn guard(current: &str, requested: &str) -> Result<(), String> {
    use toml::Value as TV;
    let parse = |t: &str, w: &str| toml::from_str::<toml::Table>(t).map_err(|e| format!("{w} is not valid TOML: {}", e.message()));
    let mut old = parse(current, "the current ddns.toml")?;
    let mut new = parse(requested, "the requested ddns.toml")?;
    let typed = |v: Option<TV>, k: &str, want: &str| -> Result<(), String> {
        let ok = matches!((&v, want), (None, _) | (Some(TV::Boolean(_)), "bool") | (Some(TV::Integer(_)), "int") | (Some(TV::String(_)), "str"));
        if ok { Ok(()) } else { Err(format!("{k} must be a {want}")) }
    };
    for (k, ty) in [("enabled", "bool"), ("provider", "str"), ("hostname", "str"), ("ipv4", "bool"), ("ipv6", "bool"), ("interval_s", "int"), ("force_days", "int")] {
        old.remove(k);
        typed(new.remove(k), k, ty)?;
    }
    for (table, keys) in [("cloudflare", &[("zone", "str"), ("proxied", "bool"), ("ttl", "int")][..]), ("dyndns2", &[("server", "str"), ("username", "str")][..]), ("custom", &[("url", "str")][..])] {
        for t in [&mut old, &mut new] {
            if let Some(TV::Table(_)) = t.get(table) {
            } else if t.contains_key(table) {
                return Err(format!("[{table}] must be a table"));
            }
        }
        let take = |t: &mut toml::Table, k: &str| -> Option<TV> {
            let v = t.get_mut(table).and_then(TV::as_table_mut).and_then(|x| x.remove(k));
            if t.get(table).and_then(TV::as_table).is_some_and(toml::Table::is_empty) {
                t.remove(table);
            }
            v
        };
        for (k, ty) in keys {
            take(&mut old, k);
            typed(take(&mut new, k), &format!("{table}.{k}"), ty)?;
        }
    }
    if old != new {
        return Err("refused: the request changes ddns.toml settings that the web page may not change".into());
    }
    if let Ok(t) = toml::from_str::<toml::Table>(requested) {
        if let Some(TV::String(u)) = t.get("custom").and_then(TV::as_table).and_then(|c| c.get("url")) {
            if !u.starts_with("https://") {
                return Err("refused: the custom URL must be https".into());
            }
        }
    }
    Ok(())
}

/// Root: did the destination change (then the request must carry the secret)?
pub fn destination_changed(current: &str, requested: &str) -> bool {
    let d = |t: &str| t.parse::<DocumentMut>().map(|d| current_dest(&d)).unwrap_or_default();
    d(current) != d(requested)
}

fn current_dest(d: &DocumentMut) -> String {
    let s = current(d);
    if s.provider.is_empty() { String::new() } else { s.destination() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(provider: &str) -> Settings {
        Settings {
            enabled: true,
            provider: provider.into(),
            hostname: " MyRouter.duckdns.org. ".into(),
            ipv4: true,
            ipv6: false,
            interval_s: 300,
            force_days: 25,
            zone: "example.org".into(),
            proxied: false,
            ttl: 1,
            server: "dynupdate.no-ip.com".into(),
            username: "me@example.org".into(),
            url: "https://example.com/update?host={hostname}&ip={ipv4}&token={secret}".into(),
        }
    }

    const EX: &str = "# /etc/rustino/ddns.toml\nenabled = false\n# echo services\nipv4_detect = [\"https://api.ipify.org\"]\n";

    #[test]
    fn validation_per_provider() {
        assert_eq!(s("duckdns").validate().unwrap().hostname, "myrouter.duckdns.org");
        let mut d = s("duckdns");
        d.hostname = "a.b.duckdns.org".into();
        assert!(d.validate().is_err());
        let mut c = s("cloudflare");
        c.hostname = "router.example.org".into();
        assert!(c.clone().validate().is_ok());
        c.hostname = "router.other.org".into();
        assert!(c.clone().validate().unwrap_err().contains("not in the zone"));
        c.hostname = "router.example.org".into();
        c.ttl = 30;
        assert!(c.validate().is_err());
        let mut y = s("dyndns2");
        y.hostname = "me.ddns.net".into();
        y.server = "https://api.dynu.com/".into();
        assert_eq!(y.clone().validate().unwrap().server, "api.dynu.com");
        y.username = "a:b".into();
        assert!(y.validate().is_err());
        let mut u = s("custom");
        u.hostname = "router.example.org".into();
        assert!(u.clone().validate().is_ok());
        for bad in ["http://example.com/?ip={ipv4}", "https://{hostname}/x", "https://example.com/?x={token}", "https://ex ample.com/", "https://u@example.com/"] {
            u.url = bad.into();
            assert!(u.clone().validate().is_err(), "{bad}");
        }
        let mut n = s("duckdns");
        n.ipv4 = false;
        assert!(n.validate().is_err());
        let mut n = s("nope");
        n.hostname = "x.org".into();
        assert!(n.validate().is_err());
        let mut n = s("duckdns");
        n.interval_s = 5;
        assert!(n.validate().is_err());
    }

    #[test]
    fn edit_keeps_comments_and_unmanaged_keys_and_the_guard_agrees() {
        let mut d: DocumentMut = EX.parse().unwrap();
        let mut c = s("cloudflare");
        c.hostname = "router.example.org".into();
        let c = c.validate().unwrap();
        set(&mut d, &c).unwrap();
        let t = d.to_string();
        assert!(t.contains("# echo services\nipv4_detect = [\"https://api.ipify.org\"]"), "{t}");
        assert!(t.contains("[cloudflare]\nzone = \"example.org\""), "{t}");
        assert!(!t.contains("token") && !t.contains("secret"), "never the secret: {t}");
        // the file keeps only the chosen provider's fields (other providers' form fields are not saved)
        let back = current(&d);
        assert_eq!((back.provider.as_str(), back.hostname.as_str(), back.zone.as_str(), back.ttl, back.enabled), ("cloudflare", "router.example.org", "example.org", 1, true));
        assert_eq!((back.server.as_str(), back.username.as_str(), back.url.as_str()), ("", "", ""));
        guard(EX, &t).unwrap();
        assert!(destination_changed(EX, &t));
        // switching to custom keeps the cloudflare table (ddnsd ignores the other providers' tables)
        let mut u = s("custom");
        u.hostname = "router.example.org".into();
        set(&mut d, &u.validate().unwrap()).unwrap();
        let t2 = d.to_string();
        guard(&t, &t2).unwrap();
        assert!(destination_changed(&t, &t2));
        // only enabled: same destination
        let off = t2.replace("enabled = true", "enabled = false");
        assert!(!destination_changed(&t2, &off));
        // what the page may not change
        for bad in [
            t2.replace("ipv4_detect = [\"https://api.ipify.org\"]", "ipv4_detect = [\"https://evil.example/\"]"),
            format!("{t2}wan_state = \"/etc/shadow\"\n"),
            t2.replace("[cloudflare]\n", "[cloudflare]\napi = \"https://evil.example\"\n"),
            t2.replace("https://example.com/update", "http://example.com/update"),
            t2.replace("enabled = true", "enabled = \"yes\""),
            format!("{t2}[duckdns]\napi = \"https://evil.example\"\n"),
        ] {
            assert!(guard(&t2, &bad).is_err(), "accepted:\n{bad}");
        }
    }

    #[test]
    fn secrets_are_never_printed() {
        let c = DdnsChange::Set { settings: s("duckdns"), secret: SecretChoice::Set("tok-123-secret".into()) };
        let r = crate::pending::Request::Ddns { change: c };
        assert!(!format!("{r:?}").contains("tok-123-secret"));
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"kind\":\"ddns\"") && json.contains("tok-123-secret"));
        assert!(secret("a\nb").is_err() && secret("").is_err() && secret(&"x".repeat(513)).is_err());
        assert_eq!(secret("  tok \n").unwrap(), "tok");
    }
}
