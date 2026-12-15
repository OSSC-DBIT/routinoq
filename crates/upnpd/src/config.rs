//! /etc/rustino/upnp.toml: off by default, LAN interfaces only, and miniupnpd-style secure-mode
//! limits. Validated strictly (unknown keys are errors).

use crate::mapping::{DEFAULT_DENY, Limits};
use nl80211::route::{name_matches, valid_pattern};
use serde::Deserialize;
use std::net::Ipv4Addr;
use std::path::Path;

pub const DEFAULT_PATH: &str = "/etc/rustino/upnp.toml";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    enabled: Option<bool>,
    interfaces: Option<Vec<String>>,
    wan_interfaces: Option<Vec<String>>,
    http_port: Option<u16>,
    igd_version: Option<u8>,
    upnp: Option<bool>,
    natpmp: Option<bool>,
    pcp: Option<bool>,
    external_ip: Option<String>,
    max_mappings: Option<usize>,
    max_per_client: Option<usize>,
    min_lease_s: Option<u32>,
    max_lease_s: Option<u32>,
    external_ports: Option<String>,
    internal_ports: Option<String>,
    deny_external_ports: Option<Vec<u16>>,
    rate_limit_per_s: Option<u32>,
    rate_limit_burst: Option<u32>,
    notify_interval_s: Option<u32>,
    friendly_name: Option<String>,
    uuid_seed: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub enabled: bool,
    /// LAN interfaces served (SSDP, HTTP, NAT-PMP/PCP sockets are bound to these only)
    pub interfaces: Vec<String>,
    pub wan_interfaces: Vec<String>,
    pub http_port: u16,
    pub igd_version: u8,
    pub upnp: bool,
    pub natpmp: bool,
    pub pcp: bool,
    /// reported instead of the WAN interface's own address (e.g. the upstream's public address)
    pub external_ip: Option<Ipv4Addr>,
    pub limits: Limits,
    pub rate_limit_per_s: u32,
    pub rate_limit_burst: u32,
    pub notify_interval_s: u32,
    pub friendly_name: String,
    /// seed for the device UUIDs (default: /etc/machine-id)
    pub uuid_seed: Option<String>,
}

pub fn valid_ifname(s: &str) -> bool {
    !s.is_empty() && s.len() <= 15 && s != "." && s != ".." && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

fn range(name: &str, v: Option<String>, default: (u16, u16)) -> Result<(u16, u16), String> {
    let Some(v) = v else { return Ok(default) };
    let bad = || format!("{name} {v:?}: use LOW-HIGH, e.g. \"1024-65535\"");
    let (a, b) = v.split_once('-').ok_or_else(bad)?;
    let (lo, hi): (u16, u16) = (a.trim().parse().map_err(|_| bad())?, b.trim().parse().map_err(|_| bad())?);
    if lo == 0 || lo > hi {
        return Err(bad());
    }
    Ok((lo, hi))
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let raw: Raw = toml::from_str(text).map_err(|e| e.to_string())?;
        let interfaces = raw.interfaces.unwrap_or_else(|| vec!["wlan0".into()]);
        let wan_interfaces = raw.wan_interfaces.unwrap_or_else(|| vec!["usb0".into(), "enx*".into()]);
        if interfaces.is_empty() || interfaces.len() > 8 {
            return Err("interfaces: list 1 to 8 LAN interfaces".into());
        }
        for i in &interfaces {
            if !valid_ifname(i) {
                return Err(format!("interfaces: {i:?} is not an interface name"));
            }
            if wan_interfaces.iter().any(|p| name_matches(p, i)) {
                return Err(format!("interfaces: {i} is a WAN interface; upnpd serves the LAN only"));
            }
        }
        for p in &wan_interfaces {
            if !valid_pattern(p) {
                return Err(format!("wan_interfaces: {p:?} is not an interface name or NAME* pattern"));
            }
        }
        if wan_interfaces.is_empty() {
            return Err("wan_interfaces must not be empty".into());
        }
        let http_port = raw.http_port.unwrap_or(5000);
        if http_port < 1024 {
            return Err(format!("http_port {http_port}: use 1024 or above (upnpd runs without privileges to bind lower ports)"));
        }
        if [1900, 5350, 5351].contains(&http_port) {
            return Err(format!("http_port {http_port}: taken by SSDP / NAT-PMP"));
        }
        let igd_version = raw.igd_version.unwrap_or(1);
        if !(1..=2).contains(&igd_version) {
            return Err("igd_version: 1 or 2".into());
        }
        let external_ip = match raw.external_ip.as_deref().map(str::trim) {
            None | Some("") => None,
            Some(s) => Some(s.parse::<Ipv4Addr>().map_err(|_| format!("external_ip {s:?}: not an IPv4 address"))?),
        };
        let max_mappings = raw.max_mappings.unwrap_or(64);
        let max_per_client = raw.max_per_client.unwrap_or(16);
        if !(1..=1024).contains(&max_mappings) || max_per_client == 0 || max_per_client > max_mappings {
            return Err("max_mappings: 1 to 1024; max_per_client: 1 to max_mappings".into());
        }
        let min_lease = raw.min_lease_s.unwrap_or(120);
        let max_lease = raw.max_lease_s.unwrap_or(3600);
        if min_lease == 0 || min_lease > max_lease || max_lease > 86_400 {
            return Err("min_lease_s / max_lease_s: 1 <= min <= max <= 86400".into());
        }
        let ext_ports = range("external_ports", raw.external_ports, (1024, 65535))?;
        let int_ports = range("internal_ports", raw.internal_ports, (1024, 65535))?;
        let mut deny = raw.deny_external_ports.unwrap_or_else(|| DEFAULT_DENY.to_vec());
        // the HTTP port is never mapped either (it is ours, on the LAN side)
        if !deny.contains(&http_port) {
            deny.push(http_port);
        }
        deny.sort_unstable();
        deny.dedup();
        let rate = raw.rate_limit_per_s.unwrap_or(10);
        let burst = raw.rate_limit_burst.unwrap_or(40);
        if rate == 0 || rate > 1000 || burst == 0 || burst > 10_000 {
            return Err("rate_limit_per_s: 1 to 1000, rate_limit_burst: 1 to 10000".into());
        }
        let notify = raw.notify_interval_s.unwrap_or(600);
        if !(30..=1800).contains(&notify) {
            return Err("notify_interval_s: 30 to 1800 (announcements are valid for 1800 s)".into());
        }
        let friendly_name = raw.friendly_name.unwrap_or_else(|| "OSSC Router".into());
        if friendly_name.is_empty() || friendly_name.chars().count() > 64 || friendly_name.chars().any(char::is_control) {
            return Err("friendly_name: 1 to 64 printable characters".into());
        }
        let upnp = raw.upnp.unwrap_or(true);
        let natpmp = raw.natpmp.unwrap_or(true);
        let pcp = raw.pcp.unwrap_or(true);
        if !upnp && !natpmp && !pcp {
            return Err("upnp, natpmp and pcp are all off: use enabled = false instead".into());
        }
        Ok(Config {
            enabled: raw.enabled.unwrap_or(false),
            interfaces,
            wan_interfaces,
            http_port,
            igd_version,
            upnp,
            natpmp,
            pcp,
            external_ip,
            limits: Limits { max_mappings, max_per_client, min_lease, max_lease, ext_ports, int_ports, deny_ext_ports: deny },
            rate_limit_per_s: rate,
            rate_limit_burst: burst,
            notify_interval_s: notify,
            friendly_name,
            uuid_seed: raw.uuid_seed.filter(|s| !s.is_empty()),
        })
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn summary(&self) -> String {
        if !self.enabled {
            return "disabled".into();
        }
        let protos: Vec<&str> = [("UPnP IGDv1", self.upnp && self.igd_version == 1), ("UPnP IGDv2", self.upnp && self.igd_version == 2), ("NAT-PMP", self.natpmp), ("PCP", self.pcp)]
            .iter()
            .filter(|(_, on)| *on)
            .map(|(n, _)| *n)
            .collect();
        let l = &self.limits;
        format!(
            "{} on {} (http {}), wan {}, max {} mappings ({} per client), leases {}-{} s, external ports {}-{}",
            protos.join(" + "),
            self.interfaces.join(","),
            self.http_port,
            self.wan_interfaces.join(","),
            l.max_mappings,
            l.max_per_client,
            l.min_lease,
            l.max_lease,
            l.ext_ports.0,
            l.ext_ports.1
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let c = Config::parse("").unwrap();
        assert!(!c.enabled, "off by default");
        assert_eq!(c.interfaces, vec!["wlan0"], "LAN only, not the guest network");
        assert_eq!((c.http_port, c.igd_version, c.upnp, c.natpmp, c.pcp), (5000, 1, true, true, true));
        assert_eq!((c.limits.max_mappings, c.limits.max_per_client, c.limits.min_lease, c.limits.max_lease), (64, 16, 120, 3600));
        assert_eq!((c.limits.ext_ports, c.limits.int_ports), ((1024, 65535), (1024, 65535)));
        for p in [22, 53, 80, 443, 5000, 51820] {
            assert!(c.limits.deny_ext_ports.contains(&p), "{p}");
        }
        assert_eq!(c.external_ip, None);
        assert_eq!(c.summary(), "disabled");
    }

    #[test]
    fn the_shipped_example_is_valid() {
        let c = Config::parse(include_str!("../upnp.toml.example")).unwrap();
        assert_eq!(c, Config::parse("").unwrap(), "the example spells out the defaults");
    }

    #[test]
    fn rejects_bad_configs() {
        for (bad, why) in [
            ("interfaces = [\"usb0\"]\n", "the WAN"),
            ("interfaces = [\"enx001122334455\"]\n", "a WAN pattern"),
            ("interfaces = []\n", "none"),
            ("interfaces = [\"a/b\"]\n", "bad name"),
            ("http_port = 80\n", "privileged port"),
            ("http_port = 5351\n", "NAT-PMP's port"),
            ("igd_version = 3\n", "IGD version"),
            ("external_ip = \"router\"\n", "not an address"),
            ("max_mappings = 0\n", "no mappings"),
            ("max_per_client = 100\nmax_mappings = 10\n", "per client above total"),
            ("min_lease_s = 0\n", "zero lease"),
            ("min_lease_s = 7200\n", "min above max"),
            ("max_lease_s = 100000\n", "over a day"),
            ("external_ports = \"2000\"\n", "not a range"),
            ("external_ports = \"3000-2000\"\n", "reversed"),
            ("internal_ports = \"0-100\"\n", "port 0"),
            ("rate_limit_per_s = 0\n", "no rate"),
            ("notify_interval_s = 5\n", "too often"),
            ("friendly_name = \"\"\n", "empty name"),
            ("upnp = false\nnatpmp = false\npcp = false\n", "nothing on"),
            ("secure_mode = false\n", "unknown key (secure mode cannot be switched off)"),
        ] {
            assert!(Config::parse(bad).is_err(), "{why}: {bad}");
        }
        let c = Config::parse("enabled = true\nigd_version = 2\nnatpmp = false\nexternal_ip = \"198.51.100.7\"\nexternal_ports = \"20000-30000\"\n").unwrap();
        assert_eq!(c.external_ip, Some(Ipv4Addr::new(198, 51, 100, 7)));
        assert!(c.summary().starts_with("UPnP IGDv2 + PCP on wlan0"), "{}", c.summary());
    }
}
