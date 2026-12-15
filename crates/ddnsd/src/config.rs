//! /etc/rustino/ddns.toml: which provider, which name, which address families, how often.
//! Validated strictly (unknown keys refused). With `enabled = false` only the values present are
//! checked, so the admin page can save a half-filled form; the provider settings of the other
//! providers may stay in the file (switching back keeps them).

use crate::url::{self, Url};
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_PATH: &str = "/etc/rustino/ddns.toml";
pub const DEFAULT_SECRET: &str = "/etc/rustino/ddns.secret";
/// systemd credential name (LoadCredential=ddns-secret:/etc/rustino/ddns.secret).
pub const CREDENTIAL: &str = "ddns-secret";
pub const DEFAULT_WAN_STATE: &str = "/run/wand/state.json";
pub const DEFAULT_DETECT: [&str; 3] =
    ["https://api.ipify.org", "https://ifconfig.co/ip", "https://www.cloudflare.com/cdn-cgi/trace"];
pub const DUCKDNS_API: &str = "https://www.duckdns.org";
pub const CLOUDFLARE_API: &str = "https://api.cloudflare.com/client/v4";

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[serde(default)]
    enabled: bool,
    provider: Option<String>,
    hostname: Option<String>,
    ipv4: Option<bool>,
    ipv6: Option<bool>,
    interval_s: Option<u64>,
    min_interval_s: Option<u64>,
    force_days: Option<u64>,
    ipv4_detect: Option<Vec<String>>,
    wan_state: Option<PathBuf>,
    duckdns: Option<RawDuck>,
    cloudflare: Option<RawCf>,
    dyndns2: Option<RawDyn>,
    custom: Option<RawCustom>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawDuck {
    api: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawCf {
    zone: Option<String>,
    proxied: Option<bool>,
    ttl: Option<u32>,
    api: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawDyn {
    server: Option<String>,
    username: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawCustom {
    url: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    DuckDns,
    Cloudflare,
    Dyndns2,
    Custom,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::DuckDns => "duckdns",
            Kind::Cloudflare => "cloudflare",
            Kind::Dyndns2 => "dyndns2",
            Kind::Custom => "custom",
        }
    }
    fn parse(s: &str) -> Result<Kind, String> {
        match s {
            "duckdns" => Ok(Kind::DuckDns),
            "cloudflare" => Ok(Kind::Cloudflare),
            "dyndns2" => Ok(Kind::Dyndns2),
            "custom" => Ok(Kind::Custom),
            _ => Err(format!("provider {:?}: use \"duckdns\", \"cloudflare\", \"dyndns2\" or \"custom\"", clip(s))),
        }
    }
}

/// The provider and the settings it needs (only for an enabled config).
#[derive(Clone, Debug, PartialEq)]
pub enum Provider {
    /// `domain` is the DuckDNS sub-domain ("myrouter" of myrouter.duckdns.org).
    DuckDns { domain: String, api: String },
    Cloudflare { zone: String, proxied: bool, ttl: u32, api: String },
    /// `base` is scheme://host[:port] of the update server.
    Dyndns2 { base: String, username: String },
    Custom { url: String },
}

impl Provider {
    pub fn kind(&self) -> Kind {
        match self {
            Provider::DuckDns { .. } => Kind::DuckDns,
            Provider::Cloudflare { .. } => Kind::Cloudflare,
            Provider::Dyndns2 { .. } => Kind::Dyndns2,
            Provider::Custom { .. } => Kind::Custom,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub enabled: bool,
    /// Present when enabled (and when the file names a complete one while disabled).
    pub provider: Option<Provider>,
    /// The provider name as written (also when disabled and incomplete).
    pub provider_name: Option<String>,
    pub hostname: Option<String>,
    pub ipv4: bool,
    pub ipv6: bool,
    pub interval_s: u64,
    pub min_interval_s: u64,
    pub force_days: u64,
    pub ipv4_detect: Vec<String>,
    pub wan_state: PathBuf,
}

fn clip(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).take(64).collect();
    s
}

/// A DNS name: labels of letters, digits and '-', 1-63 characters each, at most 253 in all.
/// Returned lower-case, without a trailing dot.
pub fn dns_name(s: &str) -> Result<String, String> {
    let n = s.trim().trim_end_matches('.').to_ascii_lowercase();
    let ok = !n.is_empty()
        && n.len() <= 253
        && n.split('.').all(|l| {
            !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        });
    if ok { Ok(n) } else { Err(format!("{:?} is not a valid host name", clip(s))) }
}

fn range(name: &str, v: Option<u64>, default: u64, lo: u64, hi: u64) -> Result<u64, String> {
    let v = v.unwrap_or(default);
    if (lo..=hi).contains(&v) { Ok(v) } else { Err(format!("{name} = {v}: use {lo} to {hi}")) }
}

/// A custom URL template: only {hostname} {ipv4} {ipv6} {secret}, none of them in the scheme or
/// host, and the URL with the placeholders filled in must pass the URL rules.
pub fn check_template(t: &str) -> Result<(), String> {
    let mut rest = t;
    while let Some(i) = rest.find('{') {
        let after = &rest[i + 1..];
        let end = after.find('}').ok_or("custom url: an unclosed '{'")?;
        let name = &after[..end];
        if !matches!(name, "hostname" | "ipv4" | "ipv6" | "secret") {
            return Err(format!("custom url: unknown placeholder {{{}}} (use {{hostname}}, {{ipv4}}, {{ipv6}}, {{secret}})", clip(name)));
        }
        rest = &after[end + 1..];
    }
    if rest.contains('}') || t.matches('}').count() != t.matches('{').count() {
        return Err("custom url: unbalanced '}'".into());
    }
    let filled = fill(t, "x", "x", "x", "x");
    let u = Url::parse(&filled).map_err(|e| format!("custom url: {e}"))?;
    // the authority of the template itself must hold no placeholder
    let authority_end = t.find("://").map(|i| i + 3).unwrap_or(0);
    let auth = &t[authority_end..];
    let auth = &auth[..auth.find(['/', '?']).unwrap_or(auth.len())];
    if auth.contains('{') {
        return Err("custom url: placeholders may only appear in the path or query".into());
    }
    let _ = u;
    Ok(())
}

/// Fill a template; every value is percent-encoded.
pub fn fill(t: &str, hostname: &str, ipv4: &str, ipv6: &str, secret: &str) -> String {
    t.replace("{hostname}", &url::encode(hostname))
        .replace("{ipv4}", &url::encode(ipv4))
        .replace("{ipv6}", &url::encode(ipv6))
        .replace("{secret}", &url::encode(secret))
}

/// dyndns2 `server`: "host[:port]" (https), "https://host[:port]" or "http://<loopback>[:port]".
fn dyndns_base(s: &str) -> Result<String, String> {
    let full = if s.contains("://") { s.to_string() } else { format!("https://{s}") };
    let u = Url::parse(&full).map_err(|e| format!("dyndns2 server: {e}"))?;
    if u.path != "/" || u.query.is_some() {
        return Err("dyndns2 server: give only host[:port] (the path /nic/update is fixed)".into());
    }
    Ok(u.origin())
}

fn api_base(name: &str, s: Option<String>, default: &str) -> Result<String, String> {
    let s = s.unwrap_or_else(|| default.to_string());
    let u = Url::parse(&s).map_err(|e| format!("{name}: {e}"))?;
    if u.query.is_some() {
        return Err(format!("{name}: no query allowed"));
    }
    Ok(format!("{}{}", u.origin(), u.path.trim_end_matches('/')))
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let raw: Raw = toml::from_str(text).map_err(|e| e.to_string())?;
        let hostname = raw.hostname.as_deref().map(dns_name).transpose().map_err(|e| format!("hostname: {e}"))?;
        let ipv4 = raw.ipv4.unwrap_or(true);
        let ipv6 = raw.ipv6.unwrap_or(false);
        let interval_s = range("interval_s", raw.interval_s, 300, 60, 86_400)?;
        let min_interval_s = range("min_interval_s", raw.min_interval_s, 60, 30, 3600)?;
        let force_days = range("force_days", raw.force_days, 25, 1, 365)?;
        let ipv4_detect = raw.ipv4_detect.unwrap_or_else(|| DEFAULT_DETECT.iter().map(|s| s.to_string()).collect());
        if ipv4_detect.is_empty() || ipv4_detect.len() > 8 {
            return Err("ipv4_detect: list 1 to 8 URLs".into());
        }
        for u in &ipv4_detect {
            Url::parse(u).map_err(|e| format!("ipv4_detect: {e}"))?;
        }
        let wan_state = raw.wan_state.unwrap_or_else(|| PathBuf::from(DEFAULT_WAN_STATE));
        if !wan_state.is_absolute() {
            return Err("wan_state: use an absolute path".into());
        }

        // provider tables: checked whenever present
        let duck_api = api_base("duckdns api", raw.duckdns.unwrap_or_default().api, DUCKDNS_API)?;
        let cf = raw.cloudflare.unwrap_or_default();
        let cf_zone = cf.zone.as_deref().map(dns_name).transpose().map_err(|e| format!("cloudflare zone: {e}"))?;
        let cf_ttl = cf.ttl.unwrap_or(1);
        if cf_ttl != 1 && !(60..=86_400).contains(&cf_ttl) {
            return Err(format!("cloudflare ttl = {cf_ttl}: use 1 (automatic) or 60 to 86400"));
        }
        let cf_api = api_base("cloudflare api", cf.api, CLOUDFLARE_API)?;
        let dy = raw.dyndns2.unwrap_or_default();
        let dy_base = dy.server.as_deref().map(dyndns_base).transpose()?;
        if let Some(u) = &dy.username {
            if u.is_empty() || u.len() > 128 || u.contains(':') || u.chars().any(char::is_control) {
                return Err("dyndns2 username: 1-128 characters, no ':' or control characters".into());
            }
        }
        let custom_url = raw.custom.unwrap_or_default().url;
        if let Some(t) = &custom_url {
            check_template(t)?;
        }

        let kind = raw.provider.as_deref().map(Kind::parse).transpose()?;
        let provider = match kind {
            None => None,
            Some(k) => {
                let complete = |missing: &str| -> Result<Option<Provider>, String> {
                    if raw.enabled { Err(format!("provider {}: {missing}", k.name())) } else { Ok(None) }
                };
                match k {
                    Kind::DuckDns => match &hostname {
                        Some(h) => {
                            let sub = h.strip_suffix(".duckdns.org").unwrap_or(h);
                            if sub.contains('.') {
                                return Err(format!("hostname {h:?}: DuckDNS names are NAME or NAME.duckdns.org"));
                            }
                            Some(Provider::DuckDns { domain: sub.to_string(), api: duck_api })
                        }
                        None => complete("set hostname")?,
                    },
                    Kind::Cloudflare => match (&cf_zone, &hostname) {
                        (Some(z), Some(h)) => {
                            if h != z && !h.ends_with(&format!(".{z}")) {
                                return Err(format!("hostname {h:?} is not in the cloudflare zone {z:?}"));
                            }
                            Some(Provider::Cloudflare { zone: z.clone(), proxied: cf.proxied.unwrap_or(false), ttl: cf_ttl, api: cf_api })
                        }
                        _ => complete("set hostname and [cloudflare] zone")?,
                    },
                    Kind::Dyndns2 => match (&dy_base, &dy.username, &hostname) {
                        (Some(b), Some(u), Some(_)) => Some(Provider::Dyndns2 { base: b.clone(), username: u.clone() }),
                        _ => complete("set hostname, [dyndns2] server and username")?,
                    },
                    Kind::Custom => match (&custom_url, &hostname) {
                        (Some(u), Some(_)) => Some(Provider::Custom { url: u.clone() }),
                        _ => complete("set hostname and [custom] url")?,
                    },
                }
            }
        };
        if raw.enabled {
            if provider.is_none() {
                return Err("enabled = true needs a provider".into());
            }
            if !ipv4 && !ipv6 {
                return Err("enable ipv4, ipv6 or both".into());
            }
        }
        Ok(Config {
            enabled: raw.enabled,
            provider,
            provider_name: raw.provider,
            hostname,
            ipv4,
            ipv6,
            interval_s,
            min_interval_s,
            force_days,
            ipv4_detect,
            wan_state,
        })
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn families(&self) -> &'static str {
        match (self.ipv4, self.ipv6) {
            (true, true) => "ipv4+ipv6",
            (true, false) => "ipv4",
            (false, true) => "ipv6",
            (false, false) => "none",
        }
    }

    /// One line for --check-config and the start log.
    pub fn summary(&self) -> String {
        match (&self.provider, &self.hostname) {
            (Some(p), Some(h)) if self.enabled => {
                format!("{} {h} {}, check every {} s, refresh every {} days", p.kind().name(), self.families(), self.interval_s, self.force_days)
            }
            _ => format!(
                "disabled (provider {}, hostname {})",
                self.provider_name.as_deref().map(clip).unwrap_or_else(|| "none".into()),
                self.hostname.as_deref().unwrap_or("none")
            ),
        }
    }

    /// The settings that decide what is published where (not the timings): part of the
    /// persisted fingerprint, so a change there means a fresh update.
    pub fn identity(&self) -> String {
        format!("{:?}|{:?}|{}|{}", self.provider, self.hostname, self.ipv4, self.ipv6)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_and_disabled() {
        let c = Config::parse("").unwrap();
        assert!(!c.enabled);
        assert!(c.ipv4 && !c.ipv6);
        assert_eq!((c.interval_s, c.min_interval_s, c.force_days), (300, 60, 25));
        assert_eq!(c.ipv4_detect.len(), 3);
        assert_eq!(c.wan_state, PathBuf::from(DEFAULT_WAN_STATE));
        assert!(c.summary().starts_with("disabled"), "{}", c.summary());
        // disabled and incomplete is fine (the page saves half a form)
        let c = Config::parse("provider = \"cloudflare\"\nhostname = \"r.example.org\"\n").unwrap();
        assert!(c.provider.is_none());
        assert!(c.summary().contains("cloudflare"));
    }

    #[test]
    fn shipped_example_parses() {
        let c = Config::parse(include_str!("../ddns.toml.example")).unwrap();
        assert!(!c.enabled);
    }

    #[test]
    fn providers() {
        let c = Config::parse("enabled = true\nprovider = \"duckdns\"\nhostname = \"MyRouter.duckdns.org\"\n").unwrap();
        assert_eq!(c.provider, Some(Provider::DuckDns { domain: "myrouter".into(), api: DUCKDNS_API.into() }));
        assert!(c.summary().starts_with("duckdns myrouter.duckdns.org ipv4"), "{}", c.summary());
        let c = Config::parse("enabled = true\nprovider = \"duckdns\"\nhostname = \"myrouter\"\nipv6 = true\n").unwrap();
        assert_eq!(c.families(), "ipv4+ipv6");
        let c = Config::parse("enabled = true\nprovider = \"cloudflare\"\nhostname = \"r.example.org\"\n[cloudflare]\nzone = \"example.org\"\nproxied = true\nttl = 120\n").unwrap();
        assert_eq!(c.provider, Some(Provider::Cloudflare { zone: "example.org".into(), proxied: true, ttl: 120, api: CLOUDFLARE_API.into() }));
        let c = Config::parse("enabled = true\nprovider = \"dyndns2\"\nhostname = \"r.ddns.net\"\n[dyndns2]\nserver = \"dynupdate.no-ip.com\"\nusername = \"me@example.org\"\n").unwrap();
        assert_eq!(c.provider, Some(Provider::Dyndns2 { base: "https://dynupdate.no-ip.com".into(), username: "me@example.org".into() }));
        let c = Config::parse("enabled = true\nprovider = \"dyndns2\"\nhostname = \"r.ddns.net\"\n[dyndns2]\nserver = \"http://127.0.0.1:8080\"\nusername = \"u\"\n").unwrap();
        assert_eq!(c.provider, Some(Provider::Dyndns2 { base: "http://127.0.0.1:8080".into(), username: "u".into() }));
        let c = Config::parse("enabled = true\nprovider = \"custom\"\nhostname = \"r.example.org\"\n[custom]\nurl = \"https://x.example/u?h={hostname}&ip={ipv4}&k={secret}\"\n").unwrap();
        assert!(matches!(c.provider, Some(Provider::Custom { .. })));
        // other providers' tables may stay in the file
        assert!(Config::parse("enabled = true\nprovider = \"duckdns\"\nhostname = \"a\"\n[cloudflare]\nzone = \"example.org\"\n[dyndns2]\nserver = \"x.example\"\n").is_ok());
    }

    #[test]
    fn rejects_bad_values() {
        for bad in [
            "enabled = true",
            "enabled = true\nprovider = \"duckdns\"",
            "enabled = true\nprovider = \"duckdns\"\nhostname = \"a.b.example\"",
            "enabled = true\nprovider = \"duckdns\"\nhostname = \"a\"\nipv4 = false",
            "provider = \"noip\"",
            "hostname = \"bad_name\"",
            "hostname = \"-a.example\"",
            "interval_s = 10",
            "interval_s = 100000",
            "min_interval_s = 5",
            "force_days = 0",
            "force_days = 400",
            "ipv4_detect = []",
            "ipv4_detect = [\"http://api.ipify.org\"]",
            "ipv4_detect = [\"https://user:pw@x.example\"]",
            "wan_state = \"run/wand/state.json\"",
            "unknown = 1",
            "[cloudflare]\nttl = 30",
            "[cloudflare]\nzone = \"bad zone\"",
            "[cloudflare]\napi = \"http://api.cloudflare.com\"",
            "[cloudflare]\nextra = 1",
            "[dyndns2]\nserver = \"http://dynupdate.no-ip.com\"",
            "[dyndns2]\nserver = \"x.example/nic/update\"",
            "[dyndns2]\nusername = \"a:b\"",
            "[dyndns2]\nusername = \"\"",
            "[custom]\nurl = \"http://x.example/?k={secret}\"",
            "[custom]\nurl = \"https://x.example/?k={password}\"",
            "[custom]\nurl = \"https://{hostname}/update\"",
            "[custom]\nurl = \"https://x.example/?k={secret\"",
            "[custom]\nurl = \"https://x.example/?k=}\"",
            "enabled = true\nprovider = \"cloudflare\"\nhostname = \"r.other.org\"\n[cloudflare]\nzone = \"example.org\"",
            "enabled = true\nprovider = \"dyndns2\"\nhostname = \"r.ddns.net\"\n[dyndns2]\nserver = \"x.example\"",
        ] {
            assert!(Config::parse(bad).is_err(), "accepted: {bad}");
        }
    }

    #[test]
    fn templates() {
        assert!(check_template("https://x.example/u?h={hostname}&a={ipv4}&b={ipv6}&s={secret}").is_ok());
        assert!(check_template("http://127.0.0.1:9/u/{secret}").is_ok());
        assert_eq!(fill("https://x/u?h={hostname}&s={secret}&a={ipv4}", "a.b", "1.2.3.4", "", "p&w=d"), "https://x/u?h=a.b&s=p%26w%3Dd&a=1.2.3.4");
        let e = check_template("https://x.example/?{tok}").unwrap_err();
        assert!(e.contains("unknown placeholder"), "{e}");
    }
}
