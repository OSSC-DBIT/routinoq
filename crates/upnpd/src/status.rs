//! /run/upnpd/status.json: the contract in docs/status-files.md (read by rweb and `upnpd status`).
//! Descriptions are written by LAN clients: cleaned (no control or bidi characters, at most 64
//! characters) and JSON-escaped here, but readers must still HTML-escape them.

use crate::mapping::Mapping;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Status {
    pub version: u32,
    pub updated: u64,
    pub enabled: bool,
    /// "disabled" | "running" | "no wan" | "stopped"
    pub state: String,
    pub wan_interface: Option<String>,
    /// what clients are told (the WAN address, or `external_ip` from the config)
    pub external_ip: Option<String>,
    pub interfaces: Vec<Iface>,
    pub http_port: u16,
    pub igd_version: u8,
    pub upnp: bool,
    pub natpmp: bool,
    pub pcp: bool,
    pub mappings: Vec<MapEntry>,
    pub limits: LimitInfo,
    pub counters: Counters,
    /// "ok" or "error: <short text>" (the last nftables update)
    pub firewall: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Iface {
    pub name: String,
    /// "10.42.0.1/24", or null while it has none
    pub address: Option<String>,
    /// "ok" | "down" | "missing" | "no address" | "error: ..."
    pub state: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct MapEntry {
    /// "TCP" | "UDP"
    pub protocol: String,
    pub external_port: u16,
    pub internal_ip: String,
    pub internal_port: u16,
    pub description: String,
    pub enabled: bool,
    pub expires_in: u64,
    /// unix time of expiry
    pub expires: u64,
    /// "upnp" | "natpmp" | "pcp"
    pub source: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct LimitInfo {
    pub max_mappings: usize,
    pub max_per_client: usize,
    pub min_lease_s: u32,
    pub max_lease_s: u32,
    pub external_ports: String,
    pub internal_ports: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct Counters {
    pub requests: u64,
    pub mappings_added: u64,
    pub refused: u64,
    pub rate_limited: u64,
    pub expired: u64,
}

pub fn entry(m: &Mapping, now: u64, unix_now: u64) -> MapEntry {
    let left = m.expires.saturating_sub(now);
    MapEntry {
        protocol: m.proto.name().into(),
        external_port: m.ext_port,
        internal_ip: m.client.to_string(),
        internal_port: m.int_port,
        description: m.description.clone(),
        enabled: m.enabled,
        expires_in: left,
        expires: unix_now + left,
        source: m.source.name().into(),
    }
}

/// $RUNTIME_DIRECTORY (systemd's RuntimeDirectory=upnpd) or /run/upnpd; UPNPD_STATUS overrides the file.
pub fn path() -> PathBuf {
    if let Some(p) = std::env::var_os("UPNPD_STATUS") {
        return PathBuf::from(p);
    }
    runtime_dir().join("status.json")
}

pub fn runtime_dir() -> PathBuf {
    std::env::var_os("RUNTIME_DIRECTORY")
        .and_then(|d| d.to_string_lossy().split(':').next().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/run/upnpd"))
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Write atomically (temp file + rename), mode 0644.
pub fn write(path: &Path, s: &Status) -> std::io::Result<()> {
    let json = serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&json)?;
        f.write_all(b"\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o644))?;
        }
    }
    std::fs::rename(&tmp, path)
}

pub fn read(path: &Path) -> Result<Status, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e} (is upnpd running?)", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn render(s: &Status) -> String {
    let mut out = format!(
        "upnpd {} (updated {} s ago)  wan {} external {}  firewall {}\n",
        s.state,
        unix_now().saturating_sub(s.updated),
        s.wan_interface.as_deref().unwrap_or("-"),
        s.external_ip.as_deref().unwrap_or("-"),
        s.firewall
    );
    for i in &s.interfaces {
        out.push_str(&format!("  serving {} {} ({})\n", i.name, i.address.as_deref().unwrap_or("-"), i.state));
    }
    out.push_str(&format!(
        "  {} mapping(s) (max {}, {} per client); requests {}, refused {}, rate-limited {}, expired {}\n",
        s.mappings.len(),
        s.limits.max_mappings,
        s.limits.max_per_client,
        s.counters.requests,
        s.counters.refused,
        s.counters.rate_limited,
        s.counters.expired
    ));
    for m in &s.mappings {
        // descriptions come from LAN clients: printable characters only on the terminal
        let d: String = m.description.chars().filter(|c| !c.is_control()).collect();
        out.push_str(&format!(
            "  {} {:>5} -> {}:{:<5} {:>5} s  {:<6} {}{}\n",
            m.protocol,
            m.external_port,
            m.internal_ip,
            m.internal_port,
            m.expires_in,
            m.source,
            d,
            if m.enabled { "" } else { " (disabled)" }
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::{Proto, Source};
    use std::net::Ipv4Addr;

    #[test]
    fn round_trip_escaping_and_render() {
        let m = Mapping {
            proto: Proto::Udp,
            ext_port: 3074,
            client: Ipv4Addr::new(10, 42, 0, 105),
            int_port: 3074,
            description: "<script>\"x\"</script>".into(),
            enabled: true,
            expires: 1100,
            source: Source::Pcp,
            nonce: None,
        };
        let s = Status {
            version: 1,
            updated: unix_now(),
            enabled: true,
            state: "running".into(),
            wan_interface: Some("usb0".into()),
            external_ip: Some("10.55.0.23".into()),
            interfaces: vec![Iface { name: "wlan0".into(), address: Some("10.42.0.1/24".into()), state: "ok".into() }],
            http_port: 5000,
            igd_version: 1,
            upnp: true,
            natpmp: true,
            pcp: true,
            mappings: vec![entry(&m, 1000, 5000)],
            limits: LimitInfo::default(),
            counters: Counters::default(),
            firewall: "ok".into(),
        };
        assert_eq!((s.mappings[0].expires_in, s.mappings[0].expires), (100, 5100));
        let dir = std::env::temp_dir().join(format!("upnpd-status-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("status.json");
        write(&p, &s).unwrap();
        let raw = std::fs::read_to_string(&p).unwrap();
        assert!(raw.contains(r#""description": "<script>\"x\"</script>""#), "JSON-escaped: {raw}");
        assert_eq!(read(&p).unwrap(), s);
        std::fs::remove_dir_all(&dir).unwrap();
        let r = render(&s);
        assert!(r.contains("UDP  3074 -> 10.42.0.105:3074") && r.contains("pcp"), "{r}");
    }
}
