//! /etc/rustino/mdnsd.toml: host name, interfaces, IPv6, services. Validated strictly.

use crate::engine::{ServiceConf, instance_label};
use crate::wire::Name;
use serde::Deserialize;
use std::path::Path;

pub const DEFAULT_PATH: &str = "/etc/rustino/mdnsd.toml";
/// Room kept in a host label for a conflict suffix ("-99").
const HOST_MAX: usize = 60;
/// Room kept in an instance label for a conflict suffix (" (99)").
const INSTANCE_MAX: usize = 58;
/// RFC 6763 §6.2: TXT records should stay small; 1300 bytes is the stated upper bound.
const TXT_MAX: usize = 1300;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    /// host label; default: /etc/hostname (its first label)
    hostname: Option<String>,
    /// interfaces to answer on; default ["wlan0"]
    interfaces: Option<Vec<String>>,
    /// also listen on [ff02::fb]:5353 and publish AAAA records; default true
    ipv6: Option<bool>,
    #[serde(default, rename = "service")]
    services: Vec<RawService>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawService {
    name: String,
    #[serde(rename = "type")]
    stype: String,
    port: u16,
    #[serde(default)]
    txt: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub hostname: String,
    /// where the host name came from, for messages
    pub hostname_from: String,
    pub interfaces: Vec<String>,
    pub ipv6: bool,
    pub services: Vec<ServiceConf>,
}

pub fn valid_ifname(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 15
        && s != "."
        && s != ".."
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// A DNS host label (letters, digits, '-'; not at either end), short enough for "-NN".
pub fn valid_host_label(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= HOST_MAX
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !s.starts_with('-')
        && !s.ends_with('-')
}

/// "_ssh._tcp": RFC 6335 service name (1-15 of a-z, 0-9, '-', at least one letter, no '-' at
/// either end or doubled) and _tcp or _udp.
fn parse_service_type(s: &str) -> Result<Name, String> {
    let bad = || format!("type {s:?}: use _name._tcp or _name._udp (e.g. \"_ssh._tcp\")");
    let (svc, proto) = s.split_once('.').ok_or_else(bad)?;
    let name = svc.strip_prefix('_').ok_or_else(bad)?;
    let ok = (1..=15).contains(&name.len())
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && name.bytes().any(|b| b.is_ascii_lowercase())
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--");
    if !ok || !(proto == "_tcp" || proto == "_udp") {
        return Err(bad());
    }
    Name::dotted(s).map_err(|_| bad())
}

/// The first label of /etc/hostname (or the kernel's host name).
fn system_hostname() -> Result<(String, String), String> {
    for f in ["/etc/hostname", "/proc/sys/kernel/hostname"] {
        if let Ok(t) = std::fs::read_to_string(f) {
            let first = t.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#')).unwrap_or("");
            let label = first.split('.').next().unwrap_or("");
            if !label.is_empty() {
                return Ok((label.to_string(), f.to_string()));
            }
        }
    }
    Err("no hostname in the config, and /etc/hostname is missing or empty".into())
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        Config::parse_with(text, system_hostname)
    }

    fn parse_with(text: &str, sys_host: impl FnOnce() -> Result<(String, String), String>) -> Result<Config, String> {
        let raw: Raw = toml::from_str(text).map_err(|e| e.to_string())?;
        let (hostname, hostname_from) = match raw.hostname {
            Some(h) => (h, "the config".to_string()),
            None => sys_host()?,
        };
        if !valid_host_label(&hostname) {
            return Err(format!(
                "hostname {hostname:?} (from {hostname_from}): use 1-{HOST_MAX} letters, digits and '-' (no dots, no '-' at either end)"
            ));
        }
        let interfaces = raw.interfaces.unwrap_or_else(|| vec!["wlan0".into()]);
        if interfaces.is_empty() {
            return Err("interfaces must list at least one interface (e.g. [\"wlan0\"])".into());
        }
        for (i, n) in interfaces.iter().enumerate() {
            if !valid_ifname(n) {
                return Err(format!("interfaces: {n:?} is not a valid interface name"));
            }
            if interfaces[..i].contains(n) {
                return Err(format!("interfaces: {n:?} is listed twice"));
            }
        }
        let mut services: Vec<ServiceConf> = Vec::new();
        let mut seen: Vec<(String, Name)> = Vec::new();
        for rs in raw.services {
            let ctx = format!("service {:?}", rs.name);
            let stype = parse_service_type(&rs.stype).map_err(|e| format!("{ctx}: {e}"))?;
            if rs.name.trim().is_empty() || rs.name.chars().any(char::is_control) {
                return Err(format!("{ctx}: name must be non-empty text without control characters"));
            }
            let rest = rs.name.replace("{hostname}", "");
            if rest.contains('{') || rest.contains('}') {
                return Err(format!("{ctx}: the only placeholder in a name is {{hostname}}"));
            }
            let rendered = instance_label(&rs.name, &hostname, 1);
            let full = rs.name.replace("{hostname}", &hostname);
            if full.len() > INSTANCE_MAX {
                return Err(format!("{ctx}: \"{full}\" is {} bytes; at most {INSTANCE_MAX}", full.len()));
            }
            if rs.port == 0 {
                return Err(format!("{ctx}: port must be 1-65535"));
            }
            let mut txt: Vec<Vec<u8>> = Vec::new();
            let mut keys: Vec<String> = Vec::new();
            for t in &rs.txt {
                let key = t.split('=').next().unwrap_or("");
                if key.is_empty() || !key.bytes().all(|b| (0x20..=0x7E).contains(&b)) {
                    return Err(format!("{ctx}: txt {t:?}: use key=value or key, with a printable ASCII key"));
                }
                if t.len() > 255 {
                    return Err(format!("{ctx}: txt {t:?}: at most 255 bytes per entry"));
                }
                let k = key.to_ascii_lowercase();
                if keys.contains(&k) {
                    return Err(format!("{ctx}: txt key {key:?} appears twice"));
                }
                keys.push(k);
                txt.push(t.as_bytes().to_vec());
            }
            if txt.iter().map(|t| t.len() + 1).sum::<usize>() > TXT_MAX {
                return Err(format!("{ctx}: txt is over {TXT_MAX} bytes"));
            }
            let key = (rendered.to_lowercase(), stype.clone());
            if seen.contains(&key) {
                return Err(format!("{ctx}: two services named \"{rendered}\" of type {}", rs.stype));
            }
            seen.push(key);
            services.push(ServiceConf { template: rs.name, stype, port: rs.port, txt });
        }
        Ok(Config { hostname, hostname_from, interfaces, ipv6: raw.ipv6.unwrap_or(true), services })
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn summary(&self) -> String {
        let services: Vec<String> = self
            .services
            .iter()
            .map(|s| format!("\"{}\" ({} port {})", instance_label(&s.template, &self.hostname, 1), s.stype, s.port))
            .collect();
        format!(
            "{}.local (host name from {}) on {}, ipv6 {}; services: {}",
            self.hostname,
            self.hostname_from,
            self.interfaces.join(", "),
            if self.ipv6 { "on" } else { "off" },
            if services.is_empty() { "none".into() } else { services.join(", ") }
        )
    }

    /// Advice for interfaces the shipped firewall closes to mDNS.
    pub fn notes(&self) -> Vec<String> {
        let mut v = Vec::new();
        for i in &self.interfaces {
            if i == "usb0" || i.starts_with("enx") {
                v.push(format!(
                    "{i} is in rfw's wan zone, which rejects UDP 5353: add an Allow-mDNS-WAN rule (see crates/mdnsd/README.md)"
                ));
            } else if i == "wlan0g" {
                v.push(format!(
                    "{i} is rfw's isolated guest zone: it rejects UDP 5353 and rfw refuses rules that open it, so guests cannot reach mdnsd"
                ));
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(t: &str) -> Result<Config, String> {
        Config::parse_with(t, || Ok(("OSSC".into(), "/etc/hostname".into())))
    }

    #[test]
    fn the_example_parses() {
        let c = parse(include_str!("../mdnsd.toml.example")).unwrap();
        assert_eq!(c.hostname, "OSSC");
        assert_eq!(c.interfaces, vec!["wlan0"]);
        assert!(c.ipv6);
        assert_eq!(c.services.len(), 2);
        assert_eq!(instance_label(&c.services[0].template, &c.hostname, 1), "OSSC SSH");
        assert_eq!(c.services[0].stype.to_string(), "_ssh._tcp");
        assert_eq!(c.services[0].port, 22);
        assert_eq!(c.services[1].port, 80);
        assert!(c.summary().contains("\"OSSC SSH\" (_ssh._tcp port 22)"), "{}", c.summary());
    }

    #[test]
    fn defaults() {
        let c = parse("").unwrap();
        assert_eq!((c.hostname.as_str(), c.hostname_from.as_str()), ("OSSC", "/etc/hostname"));
        assert_eq!(c.interfaces, vec!["wlan0"]);
        assert!(c.services.is_empty());
        let c = parse("hostname = \"router-1\"\nipv6 = false\ninterfaces = [\"wlan0\", \"usb0\"]").unwrap();
        assert_eq!(c.hostname, "router-1");
        assert!(!c.ipv6);
        assert_eq!(c.notes().len(), 1);
    }

    #[test]
    fn rejects_bad_values() {
        for (t, want) in [
            ("hostname = \"a.b\"", "hostname"),
            ("hostname = \"-x\"", "hostname"),
            ("interfaces = []", "at least one"),
            ("interfaces = [\"wlan0\", \"wlan0\"]", "twice"),
            ("interfaces = [\"../x\"]", "not a valid"),
            ("bogus = 1", "unknown field"),
            ("[[service]]\nname = \"x\"\ntype = \"ssh._tcp\"\nport = 22", "type"),
            ("[[service]]\nname = \"x\"\ntype = \"_ssh._sctp\"\nport = 22", "type"),
            ("[[service]]\nname = \"x\"\ntype = \"_SSH._tcp\"\nport = 22", "type"),
            ("[[service]]\nname = \"x\"\ntype = \"_a-very-long-service-name._tcp\"\nport = 22", "type"),
            ("[[service]]\nname = \"x\"\ntype = \"_ssh._tcp\"\nport = 0", "port"),
            ("[[service]]\nname = \"{host}\"\ntype = \"_ssh._tcp\"\nport = 22", "placeholder"),
            ("[[service]]\nname = \"\"\ntype = \"_ssh._tcp\"\nport = 22", "non-empty"),
            ("[[service]]\nname = \"x\"\ntype = \"_ssh._tcp\"\nport = 22\ntxt = [\"=v\"]", "txt"),
            ("[[service]]\nname = \"x\"\ntype = \"_ssh._tcp\"\nport = 22\ntxt = [\"a=1\", \"A=2\"]", "twice"),
            ("[[service]]\nname = \"x\"\ntype = \"_ssh._tcp\"\nport = 1\n[[service]]\nname = \"X\"\ntype = \"_ssh._tcp\"\nport = 2", "two services"),
        ] {
            let e = parse(t).unwrap_err();
            assert!(e.contains(want), "{t:?}: {e}");
        }
        let long = format!("[[service]]\nname = \"{}\"\ntype = \"_ssh._tcp\"\nport = 22", "x".repeat(59));
        assert!(parse(&long).unwrap_err().contains("at most"));
        // same name, different type: fine
        parse("[[service]]\nname = \"x\"\ntype = \"_ssh._tcp\"\nport = 1\n[[service]]\nname = \"x\"\ntype = \"_sftp-ssh._tcp\"\nport = 1").unwrap();
    }
}
