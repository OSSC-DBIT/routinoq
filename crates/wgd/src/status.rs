//! /run/wgd/status.json: the contract in docs/status-files.md (read by rweb and `wgd status`).

use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Status {
    pub version: u32,
    pub updated: u64,
    pub interface: String,
    pub address: String,
    pub listen_port: u16,
    pub public_key: String,
    pub peers: Vec<PeerEntry>,
    /// The VPN client (`[client]` in the config); absent without one, so the file of a server-only
    /// config is exactly as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub client: Option<ClientStatus>,
}

/// The VPN client's part of the status file (docs/status-files.md). Never contains a private or
/// preshared key; `public_key` is the router's own client key (the remote server needs it).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(default)]
pub struct ClientStatus {
    pub enabled: bool,
    pub interface: String,
    pub addresses: Vec<String>,
    /// disabled, no endpoint, connecting, up, down, error
    pub state: String,
    /// The configured endpoint (host:port) and the address it resolved to.
    pub endpoint: String,
    pub endpoint_address: Option<String>,
    pub public_key: Option<String>,
    pub peer_public_key: String,
    pub last_handshake_s: Option<u64>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    /// split or full
    pub mode: String,
    pub kill_switch: bool,
    /// The kill switch is on and the tunnel is not up: the LAN's internet traffic is dropped.
    pub kill_switch_active: bool,
    pub allowed_ips: Vec<String>,
    /// The routes wgd has installed for the client ("0.0.0.0/0 tos 0x1c", "172.30.0.0/24", ...).
    pub routes: Vec<String>,
    pub dns: Vec<String>,
    pub mtu: u16,
    pub since: Option<u64>,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct PeerEntry {
    pub name: String,
    pub public_key: String,
    pub allowed_ips: Vec<String>,
    pub endpoint: Option<String>,
    pub last_handshake_s: Option<u64>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
}

impl From<crate::core::PeerStatus> for PeerEntry {
    fn from(p: crate::core::PeerStatus) -> Self {
        PeerEntry {
            name: p.name,
            public_key: p.public_key,
            allowed_ips: p.allowed_ips,
            endpoint: p.endpoint,
            last_handshake_s: p.last_handshake_s,
            rx_bytes: p.rx_bytes,
            tx_bytes: p.tx_bytes,
        }
    }
}

/// $RUNTIME_DIRECTORY (systemd's RuntimeDirectory=wgd) or /run/wgd; WGD_STATUS overrides the file.
pub fn path() -> PathBuf {
    if let Some(p) = std::env::var_os("WGD_STATUS") {
        return PathBuf::from(p);
    }
    let dir = std::env::var_os("RUNTIME_DIRECTORY")
        .and_then(|d| d.to_string_lossy().split(':').next().map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/run/wgd"));
    dir.join("status.json")
}

pub fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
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
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e} (is wgd running?)", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

fn ago(s: Option<u64>) -> String {
    match s {
        None => "never".into(),
        Some(s) if s < 120 => format!("{s} s ago"),
        Some(s) if s < 7200 => format!("{} min ago", s / 60),
        Some(s) => format!("{} h ago", s / 3600),
    }
}

fn bytes(n: u64) -> String {
    match n {
        n if n >= 1 << 30 => format!("{:.1} GiB", n as f64 / (1u64 << 30) as f64),
        n if n >= 1 << 20 => format!("{:.1} MiB", n as f64 / (1u64 << 20) as f64),
        n if n >= 1 << 10 => format!("{:.1} KiB", n as f64 / 1024.0),
        n => format!("{n} B"),
    }
}

fn render_client(c: &ClientStatus) -> String {
    let mut out = format!(
        "client {} {}: {}{}\n  endpoint {}{}  mode {}{}\n",
        c.interface,
        c.addresses.join(" "),
        c.state,
        if c.kill_switch_active { " (kill switch: the LAN's internet is blocked)" } else { "" },
        c.endpoint,
        c.endpoint_address.as_deref().map(|a| format!(" ({a})")).unwrap_or_default(),
        c.mode,
        if c.kill_switch { ", kill switch" } else { "" }
    );
    if let Some(k) = &c.public_key {
        out.push_str(&format!("  public key {k} (give this to the server)\n"));
    }
    out.push_str(&format!(
        "  handshake {}  received {}  sent {}\n  routes {}\n",
        ago(c.last_handshake_s),
        bytes(c.rx_bytes),
        bytes(c.tx_bytes),
        if c.routes.is_empty() { "(none)".to_string() } else { c.routes.join(", ") }
    ));
    if let Some(e) = &c.error {
        out.push_str(&format!("  error: {e}\n"));
    }
    out
}

pub fn render(s: &Status) -> String {
    let mut out = format!(
        "interface {} {} port {} (updated {})\n  public key {}\n",
        s.interface,
        s.address,
        s.listen_port,
        ago(Some(unix_now().saturating_sub(s.updated))),
        s.public_key
    );
    if s.peers.is_empty() {
        out.push_str("  no peers\n");
    }
    for p in &s.peers {
        out.push_str(&format!(
            "peer {}  {}\n  allowed {}  endpoint {}\n  handshake {}  received {}  sent {}\n",
            p.name,
            p.public_key,
            p.allowed_ips.join(", "),
            p.endpoint.as_deref().unwrap_or("(none yet)"),
            ago(p.last_handshake_s),
            bytes(p.rx_bytes),
            bytes(p.tx_bytes)
        ));
    }
    if let Some(c) = &s.client {
        out.push_str(&render_client(c));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Status {
        Status {
            version: 1,
            updated: unix_now(),
            interface: "wg0".into(),
            address: "10.44.0.1/24".into(),
            listen_port: 51820,
            public_key: "HIgo9xNzJMWLKASShiTqIybxZ0U3wGLiUeJ1PKf8ykw=".into(),
            peers: vec![PeerEntry {
                name: "phone".into(),
                public_key: "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=".into(),
                allowed_ips: vec!["10.44.0.2/32".into()],
                endpoint: Some("203.0.113.7:40000".into()),
                last_handshake_s: Some(12),
                rx_bytes: 2048,
                tx_bytes: 3 << 20,
            }],
            client: None,
        }
    }

    #[test]
    fn contract_field_names() {
        let v: serde_json::Value = serde_json::to_value(sample()).unwrap();
        for k in ["version", "updated", "interface", "address", "listen_port", "public_key", "peers"] {
            assert!(v.get(k).is_some(), "{k}");
        }
        let p = &v["peers"][0];
        for k in ["name", "public_key", "allowed_ips", "endpoint", "last_handshake_s", "rx_bytes", "tx_bytes"] {
            assert!(p.get(k).is_some(), "{k}");
        }
        assert_eq!(v["version"], 1);
    }

    #[test]
    fn server_only_status_has_no_client_key_and_old_files_still_read() {
        let v: serde_json::Value = serde_json::to_value(sample()).unwrap();
        assert!(v.get("client").is_none(), "a server-only config writes the file as before");
        let old = r#"{"version":1,"updated":1,"interface":"wg0","address":"10.44.0.1/24","listen_port":51820,"public_key":"k","peers":[]}"#;
        assert!(serde_json::from_str::<Status>(old).unwrap().client.is_none());
    }

    #[test]
    fn client_status_fields_and_render() {
        let mut s = sample();
        s.client = Some(ClientStatus {
            enabled: true,
            interface: "wgc0".into(),
            addresses: vec!["10.77.0.2/32".into()],
            state: "up".into(),
            endpoint: "vpn.example.org:51820".into(),
            endpoint_address: Some("203.0.113.10:51820".into()),
            public_key: Some("xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=".into()),
            peer_public_key: "HIgo9xNzJMWLKASShiTqIybxZ0U3wGLiUeJ1PKf8ykw=".into(),
            last_handshake_s: Some(4),
            rx_bytes: 10,
            tx_bytes: 20,
            mode: "full".into(),
            kill_switch: true,
            kill_switch_active: false,
            allowed_ips: vec!["0.0.0.0/0".into()],
            routes: vec!["0.0.0.0/0 tos 0x1c".into()],
            dns: vec!["10.77.0.1".into()],
            mtu: 1420,
            since: Some(1),
            error: None,
        });
        let v: serde_json::Value = serde_json::to_value(&s).unwrap();
        for k in ["enabled", "interface", "addresses", "state", "endpoint", "endpoint_address", "public_key", "peer_public_key",
                  "last_handshake_s", "rx_bytes", "tx_bytes", "mode", "kill_switch", "kill_switch_active", "routes", "dns", "error"] {
            assert!(v["client"].get(k).is_some(), "{k}");
        }
        let text = render(&s);
        assert!(text.contains("client wgc0 10.77.0.2/32: up"), "{text}");
        assert!(text.contains("give this to the server"));
        assert!(text.contains("0.0.0.0/0 tos 0x1c"));
    }

    #[test]
    fn write_read_render() {
        let dir = std::env::temp_dir().join(format!("wgd-status-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("status.json");
        write(&f, &sample()).unwrap();
        let back = read(&f).unwrap();
        assert_eq!(back, sample().clone_with_updated(back.updated));
        let text = render(&back);
        assert!(text.contains("peer phone"));
        assert!(text.contains("12 s ago"));
        assert!(text.contains("3.0 MiB"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    impl Status {
        fn clone_with_updated(mut self, u: u64) -> Status {
            self.updated = u;
            self
        }
    }
}
