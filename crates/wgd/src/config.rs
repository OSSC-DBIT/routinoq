//! /etc/rustino/wireguard.toml: interface, address, port, key file and peers. Validated strictly.

use crate::allowed::Net;
use crate::client::{ClientConfig, RawClient};
use crate::keys::Key;
use serde::Deserialize;
use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};

pub const DEFAULT_PATH: &str = "/etc/rustino/wireguard.toml";
pub const DEFAULT_KEY_FILE: &str = "/etc/rustino/wg.key";
/// systemd credential name (LoadCredential=wg-key:/etc/rustino/wg.key).
pub const CREDENTIAL: &str = "wg-key";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    interface: Option<String>,
    address: Option<String>,
    listen_port: Option<u16>,
    mtu: Option<u16>,
    private_key_file: Option<PathBuf>,
    /// host:port that clients should connect to (put into generated client configs)
    public_endpoint: Option<String>,
    /// DNS server(s) put into generated client configs
    client_dns: Option<Vec<String>>,
    /// AllowedIPs put into generated client configs (default: everything through the VPN)
    client_allowed_ips: Option<Vec<String>>,
    #[serde(default, rename = "peer")]
    peers: Vec<RawPeer>,
    /// The VPN client (client.rs): the router connects out to a remote WireGuard server.
    client: Option<RawClient>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPeer {
    name: String,
    public_key: String,
    preshared_key_file: Option<PathBuf>,
    allowed_ips: Vec<String>,
    persistent_keepalive: Option<u16>,
    endpoint: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Peer {
    pub name: String,
    pub public_key: Key,
    pub preshared_key_file: Option<PathBuf>,
    pub allowed_ips: Vec<Net>,
    pub persistent_keepalive: Option<u16>,
    /// host:port for a peer we connect out to (site-to-site / a public hub); None for road warriors
    pub endpoint: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub interface: String,
    pub address: Ipv4Addr,
    pub prefix: u8,
    pub listen_port: u16,
    pub mtu: u16,
    pub private_key_file: Option<PathBuf>,
    pub public_endpoint: Option<String>,
    pub client_dns: Vec<IpAddr>,
    pub client_allowed_ips: Vec<Net>,
    pub peers: Vec<Peer>,
    /// `[client]`: None without the table (the server-only config of before).
    pub client: Option<ClientConfig>,
}

pub fn valid_ifname(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 15
        && s != "."
        && s != ".."
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

pub fn valid_peer_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b))
}

/// "host:port" or "[v6]:port" with a non-zero port; the host is resolved later (it may be a name).
pub fn valid_endpoint(s: &str) -> bool {
    let Some((host, port)) = s.rsplit_once(':') else { return false };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    !host.is_empty()
        && !host.contains(char::is_whitespace)
        && port.parse::<u16>().is_ok_and(|p| p != 0)
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let raw: Raw = toml::from_str(text).map_err(|e| e.to_string())?;
        let interface = raw.interface.unwrap_or_else(|| "wg0".into());
        if !valid_ifname(&interface) {
            return Err(format!("interface {interface:?}: not a valid interface name"));
        }
        let addr_s = raw.address.unwrap_or_else(|| "10.44.0.1/24".into());
        let (a, p) = addr_s
            .split_once('/')
            .ok_or_else(|| format!("address {addr_s:?}: use address/prefix, e.g. 10.44.0.1/24"))?;
        let address: Ipv4Addr = a.parse().map_err(|_| format!("address {addr_s:?}: not an IPv4 address"))?;
        let prefix: u8 = p.parse().map_err(|_| format!("address {addr_s:?}: bad prefix"))?;
        if !(8..=30).contains(&prefix) {
            return Err(format!("address {addr_s:?}: prefix must be /8 to /30"));
        }
        let host_bits = !(u32::MAX << (32 - prefix));
        let host = u32::from(address) & host_bits;
        if host == 0 || host == host_bits {
            return Err(format!("address {addr_s:?}: that is the network or broadcast address"));
        }
        let listen_port = raw.listen_port.unwrap_or(51820);
        if listen_port == 0 {
            return Err("listen_port must not be 0".into());
        }
        let mtu = raw.mtu.unwrap_or(1420);
        if !(1280..=1500).contains(&mtu) {
            return Err(format!("mtu {mtu}: use 1280 to 1500 (1420 is the WireGuard default)"));
        }
        if let Some(e) = &raw.public_endpoint {
            if !valid_endpoint(e) {
                return Err(format!("public_endpoint {e:?}: use host:port"));
            }
        }
        let client_dns = raw
            .client_dns
            .unwrap_or_else(|| vec!["10.42.0.1".into()])
            .iter()
            .map(|s| s.parse::<IpAddr>().map_err(|_| format!("client_dns {s:?}: not an IP address")))
            .collect::<Result<Vec<_>, _>>()?;
        let client_allowed_ips = raw
            .client_allowed_ips
            .unwrap_or_else(|| vec!["0.0.0.0/0".into()])
            .iter()
            .map(|s| s.parse::<Net>().map_err(|e| format!("client_allowed_ips: {e}")))
            .collect::<Result<Vec<_>, _>>()?;
        if client_allowed_ips.is_empty() {
            return Err("client_allowed_ips must not be empty".into());
        }

        let mut names = HashSet::new();
        let mut keys = HashSet::new();
        let mut peers: Vec<Peer> = Vec::new();
        for rp in raw.peers {
            let ctx = format!("peer {:?}", rp.name);
            if !valid_peer_name(&rp.name) {
                return Err(format!("{ctx}: names are 1-32 letters, digits, '-' or '_'"));
            }
            if !names.insert(rp.name.clone()) {
                return Err(format!("{ctx}: duplicate name"));
            }
            let public_key = Key::parse(&rp.public_key).map_err(|e| format!("{ctx}: public_key: {e}"))?;
            if !keys.insert(public_key) {
                return Err(format!("{ctx}: public_key is used by another peer"));
            }
            if rp.allowed_ips.is_empty() {
                return Err(format!("{ctx}: allowed_ips must list at least one network"));
            }
            let allowed_ips = rp
                .allowed_ips
                .iter()
                .map(|s| s.parse::<Net>().map_err(|e| format!("{ctx}: allowed_ips: {e}")))
                .collect::<Result<Vec<_>, _>>()?;
            for a in &allowed_ips {
                if a.is_ipv4() && a.contains(IpAddr::V4(address)) && a.prefix > prefix {
                    return Err(format!("{ctx}: allowed_ips {a} contains the router's own address {address}"));
                }
                for other in &peers {
                    if let Some(o) = other.allowed_ips.iter().find(|o| *o == a) {
                        return Err(format!(
                            "{ctx}: allowed_ips {a} is already routed to peer {:?} ({o})",
                            other.name
                        ));
                    }
                }
            }
            let persistent_keepalive = match rp.persistent_keepalive {
                None | Some(0) => None,
                Some(s) => Some(s),
            };
            if let Some(e) = &rp.endpoint {
                if !valid_endpoint(e) {
                    return Err(format!("{ctx}: endpoint {e:?}: use host:port"));
                }
            }
            peers.push(Peer {
                name: rp.name,
                public_key,
                preshared_key_file: rp.preshared_key_file,
                allowed_ips,
                persistent_keepalive,
                endpoint: rp.endpoint,
            });
        }
        let server_net = Net::new(IpAddr::V4(address), prefix).expect("prefix validated");
        let client = match raw.client {
            Some(rc) => Some(ClientConfig::from_raw(rc, &interface, server_net)?),
            None => None,
        };
        if let Some(c) = &client {
            for p in &peers {
                if let Some(a) = c.allowed_ips.iter().find(|a| a.prefix > 0 && p.allowed_ips.iter().any(|n| n.prefix > 0 && (n.contains(a.addr) || a.contains(n.addr)))) {
                    return Err(format!("[client] allowed_ips {a} overlaps peer {:?}'s allowed IPs", p.name));
                }
            }
        }
        Ok(Config {
            interface,
            address,
            prefix,
            listen_port,
            mtu,
            private_key_file: raw.private_key_file,
            public_endpoint: raw.public_endpoint,
            client_dns,
            client_allowed_ips,
            peers,
            client,
        })
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The VPN subnet, e.g. 10.44.0.0/24.
    pub fn subnet(&self) -> Net {
        Net::new(IpAddr::V4(self.address), self.prefix).expect("prefix validated")
    }

    /// Where the private key is read from: private_key_file, else the systemd credential, else
    /// the default file.
    pub fn private_key_path(&self) -> PathBuf {
        if let Some(p) = &self.private_key_file {
            return p.clone();
        }
        if let Some(dir) = std::env::var_os("CREDENTIALS_DIRECTORY") {
            let p = Path::new(&dir).join(CREDENTIAL);
            if p.exists() {
                return p;
            }
        }
        PathBuf::from(DEFAULT_KEY_FILE)
    }

    pub fn summary(&self) -> String {
        let mut s = format!(
            "{} {}/{} port {} mtu {}, {} peer{}",
            self.interface,
            self.address,
            self.prefix,
            self.listen_port,
            self.mtu,
            self.peers.len(),
            if self.peers.len() == 1 { "" } else { "s" }
        );
        if let Some(c) = &self.client {
            s.push_str("; ");
            s.push_str(&c.summary());
        }
        s
    }
}

/// Read a key file. Secret files must not be readable by group or others (like ssh refuses
/// loose private keys); systemd credentials are exempt (systemd controls their access).
pub fn read_secret_key(path: &Path) -> Result<Key, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let from_credentials = std::env::var_os("CREDENTIALS_DIRECTORY")
            .is_some_and(|d| path.starts_with(Path::new(&d)));
        let mode = meta.permissions().mode();
        if !from_credentials && mode & 0o077 != 0 {
            return Err(format!(
                "{}: mode {:o} lets other users read the key; chmod 600 it",
                path.display(),
                mode & 0o777
            ));
        }
    }
    let _ = meta;
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Key::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PK1: &str = "HIgo9xNzJMWLKASShiTqIybxZ0U3wGLiUeJ1PKf8ykw=";
    const PK2: &str = "xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=";

    #[test]
    fn defaults() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.interface, "wg0");
        assert_eq!(c.address, Ipv4Addr::new(10, 44, 0, 1));
        assert_eq!(c.prefix, 24);
        assert_eq!(c.listen_port, 51820);
        assert_eq!(c.mtu, 1420);
        assert_eq!(c.subnet().to_string(), "10.44.0.0/24");
        assert_eq!(c.client_dns, vec!["10.42.0.1".parse::<IpAddr>().unwrap()]);
        assert_eq!(c.client_allowed_ips[0].to_string(), "0.0.0.0/0");
        assert!(c.peers.is_empty());
        assert!(c.summary().contains("0 peers"));
    }

    #[test]
    fn full_config() {
        let c = Config::parse(&format!(
            r#"
interface = "wg0"
address = "10.44.0.1/24"
listen_port = 51821
public_endpoint = "vpn.example.org:51821"
[[peer]]
name = "phone"
public_key = "{PK1}"
allowed_ips = ["10.44.0.2/32"]
[[peer]]
name = "hub"
public_key = "{PK2}"
allowed_ips = ["10.44.0.3/32", "192.168.50.0/24"]
persistent_keepalive = 25
endpoint = "203.0.113.9:51820"
"#
        ))
        .unwrap();
        assert_eq!(c.peers.len(), 2);
        assert_eq!(c.peers[1].persistent_keepalive, Some(25));
        assert_eq!(c.peers[1].allowed_ips[1].to_string(), "192.168.50.0/24");
        assert_eq!(c.listen_port, 51821);
    }

    #[test]
    fn rejects_bad_values() {
        let peer = |name: &str, key: &str, ips: &str| {
            format!("[[peer]]\nname = \"{name}\"\npublic_key = \"{key}\"\nallowed_ips = [{ips}]\n")
        };
        let bad = [
            "interface = \"wg0/x\"".to_string(),
            "interface = \"averyveryverylongname\"".into(),
            "address = \"10.44.0.1\"".into(),
            "address = \"10.44.0.0/24\"".into(),
            "address = \"10.44.0.255/24\"".into(),
            "address = \"10.44.0.1/31\"".into(),
            "listen_port = 0".into(),
            "mtu = 9000".into(),
            "public_endpoint = \"no-port\"".into(),
            "client_dns = [\"x\"]".into(),
            "client_allowed_ips = []".into(),
            "unknown = 1".into(),
            peer("bad name", PK1, "\"10.44.0.2/32\""),
            peer("a", "short", "\"10.44.0.2/32\""),
            peer("a", PK1, ""),
            peer("a", PK1, "\"10.44.0.300/32\""),
            peer("a", PK1, "\"10.44.0.1/32\""),
            format!("{}{}", peer("a", PK1, "\"10.44.0.2/32\""), peer("a", PK2, "\"10.44.0.3/32\"")),
            format!("{}{}", peer("a", PK1, "\"10.44.0.2/32\""), peer("b", PK1, "\"10.44.0.3/32\"")),
            format!("{}{}", peer("a", PK1, "\"10.44.0.2/32\""), peer("b", PK2, "\"10.44.0.2/32\"")),
            format!("{}endpoint = \"host\"\n", peer("a", PK1, "\"10.44.0.2/32\"")),
        ];
        for b in bad {
            assert!(Config::parse(&b).is_err(), "accepted: {b}");
        }
    }

    #[test]
    fn shipped_example_parses() {
        let c = Config::parse(include_str!("../wireguard.toml.example")).unwrap();
        assert_eq!(c.interface, "wg0");
        assert_eq!(c.subnet().to_string(), "10.44.0.0/24");
        assert!(c.peers.is_empty());
    }

    /// The deployed config (from `deploy vpn`: the example with peers added by `wgd peer add`)
    /// loads exactly as before: no client, the same server values.
    #[test]
    fn server_only_configs_are_unchanged() {
        let deployed = format!(
            "{}\n[[peer]]\nname = \"phone\"\npublic_key = \"{PK1}\"\nallowed_ips = [\"10.44.0.2/32\"]\npreshared_key_file = \"/etc/rustino/wg-psk-phone\"\n",
            include_str!("../wireguard.toml.example")
        );
        let c = Config::parse(&deployed).unwrap();
        assert!(c.client.is_none());
        assert_eq!((c.interface.as_str(), c.listen_port, c.mtu, c.peers.len()), ("wg0", 51820, 1420, 1));
        assert_eq!(c.summary(), "wg0 10.44.0.1/24 port 51820 mtu 1420, 1 peer");
    }

    #[test]
    fn client_table() {
        let base = format!("[client]\naddress = \"10.77.0.2/32\"\npeer_public_key = \"{PK2}\"\nendpoint = \"vpn.example.org:51820\"\n");
        let c = Config::parse(&format!("{base}allowed_ips = [\"0.0.0.0/0\"]\nmode = \"full\"\nkill_switch = true\n")).unwrap();
        let cl = c.client.as_ref().unwrap();
        assert_eq!(cl.interface, "wgc0");
        assert!(cl.kill_switch_on());
        assert!(c.summary().contains("client wgc0 10.77.0.2/32 to vpn.example.org:51820 (full mode, kill switch)"), "{}", c.summary());
        // the server's peers and the client's remote networks must not overlap
        let clash = format!("[[peer]]\nname = \"hub\"\npublic_key = \"{PK1}\"\nallowed_ips = [\"10.44.0.3/32\", \"172.30.0.0/24\"]\n{base}allowed_ips = [\"172.30.0.0/16\"]\n");
        assert!(Config::parse(&clash).unwrap_err().contains("overlaps peer"));
        // the example's commented [client] block parses once uncommented
        let (head, tail) = include_str!("../wireguard.toml.example").split_once("# [client]\n").unwrap();
        let tail: Vec<&str> = tail.lines().map(|l| l.strip_prefix("# ").unwrap_or(l)).collect();
        let c = Config::parse(&format!("{head}[client]\n{}\n", tail.join("\n"))).unwrap();
        assert_eq!(c.client.unwrap().mode, crate::client::Mode::Split);
    }

    #[test]
    fn keepalive_zero_means_off() {
        let c = Config::parse(&format!(
            "[[peer]]\nname = \"a\"\npublic_key = \"{PK1}\"\nallowed_ips = [\"10.44.0.2/32\"]\npersistent_keepalive = 0\n"
        ))
        .unwrap();
        assert_eq!(c.peers[0].persistent_keepalive, None);
    }

    #[test]
    fn endpoint_syntax() {
        assert!(valid_endpoint("1.2.3.4:51820"));
        assert!(valid_endpoint("vpn.example.org:443"));
        assert!(valid_endpoint("[2001:db8::1]:51820"));
        assert!(!valid_endpoint("1.2.3.4"));
        assert!(!valid_endpoint("1.2.3.4:0"));
        assert!(!valid_endpoint(":51820"));
        assert!(!valid_endpoint("a b:1"));
    }

    #[cfg(unix)]
    #[test]
    fn key_file_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("wgd-key-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("wg.key");
        std::fs::write(&f, format!("{PK1}\n")).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read_secret_key(&f).unwrap_err().contains("chmod 600"));
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(read_secret_key(&f).unwrap(), Key::parse(PK1).unwrap());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
