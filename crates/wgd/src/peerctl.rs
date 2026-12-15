//! `wgd peer add/list/remove`: edit the [[peer]] list of wireguard.toml in place (comments and
//! layout are kept, via toml_edit) and print client configs for the official WireGuard apps.

use crate::allowed::Net;
use crate::config::{self, Config};
use crate::keys::Key;
use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

pub struct AddOptions {
    pub name: String,
    pub ip: Option<Ipv4Addr>,
    pub endpoint: Option<String>,
    pub lan_only: bool,
    pub psk: bool,
}

impl std::fmt::Debug for Added {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Added")
            .field("ip", &self.ip)
            .field("psk_file", &self.psk_file)
            .field("client_config", &"(redacted: contains a private key)")
            .finish()
    }
}

pub struct Added {
    /// The client config (contains the new peer's private key: shown once, never stored).
    pub client_config: String,
    pub ip: Ipv4Addr,
    pub psk_file: Option<PathBuf>,
    pub warnings: Vec<String>,
}

/// The first free host address of the VPN subnet (not the router, not any peer's address).
pub fn next_free_ip(cfg: &Config) -> Option<Ipv4Addr> {
    let net = u32::from(cfg.address) & (u32::MAX << (32 - cfg.prefix));
    let broadcast = net | !(u32::MAX << (32 - cfg.prefix));
    (net + 1..broadcast).map(Ipv4Addr::from).find(|ip| {
        *ip != cfg.address
            && !cfg
                .peers
                .iter()
                .any(|p| p.allowed_ips.iter().any(|n| n.contains(IpAddr::V4(*ip))))
    })
}

fn write_atomic(path: &Path, text: &str, mode: u32) -> std::io::Result<()> {
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode))?;
    }
    let _ = mode;
    std::fs::rename(&tmp, path)
}

fn file_mode(path: &Path) -> u32 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Ok(m) = std::fs::metadata(path) {
            return m.permissions().mode() & 0o777;
        }
    }
    0o644
}

pub fn client_config(
    client_private: &Key,
    client_ip: Ipv4Addr,
    dns: &[IpAddr],
    server_public: &Key,
    psk: Option<&Key>,
    endpoint: &str,
    allowed: &[Net],
) -> String {
    let mut s = String::from("[Interface]\n");
    let _ = writeln!(s, "PrivateKey = {}", client_private.to_base64());
    let _ = writeln!(s, "Address = {client_ip}/32");
    if !dns.is_empty() {
        let d: Vec<String> = dns.iter().map(|d| d.to_string()).collect();
        let _ = writeln!(s, "DNS = {}", d.join(", "));
    }
    s.push_str("\n[Peer]\n");
    let _ = writeln!(s, "PublicKey = {}", server_public.to_base64());
    if let Some(k) = psk {
        let _ = writeln!(s, "PresharedKey = {}", k.to_base64());
    }
    let _ = writeln!(s, "Endpoint = {endpoint}");
    let a: Vec<String> = allowed.iter().map(|n| n.to_string()).collect();
    let _ = writeln!(s, "AllowedIPs = {}", a.join(", "));
    s.push_str("PersistentKeepalive = 25\n");
    s
}

/// Server public key: from the private key (root), else from the running daemon's status file.
pub fn server_public_key(cfg: &Config) -> Result<Key, String> {
    match config::read_secret_key(&cfg.private_key_path()) {
        Ok(k) => Ok(k.public()),
        Err(e) => match crate::status::read(&crate::status::path()) {
            Ok(st) => Key::parse(&st.public_key).map_err(|e| format!("status file public_key: {e}")),
            Err(_) => Err(format!("{e} (run as root, or start wgd first)")),
        },
    }
}

pub fn add(path: &Path, server_public: &Key, opt: &AddOptions) -> Result<Added, String> {
    if !config::valid_peer_name(&opt.name) {
        return Err(format!("peer name {:?}: use 1-32 letters, digits, '-' or '_'", opt.name));
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let cfg = Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    if cfg.peers.iter().any(|p| p.name == opt.name) {
        return Err(format!("a peer named {:?} already exists", opt.name));
    }
    let ip = match opt.ip {
        Some(ip) => {
            if !cfg.subnet().contains(IpAddr::V4(ip)) || ip == cfg.address {
                return Err(format!("{ip} is not a free host address in {}", cfg.subnet()));
            }
            if cfg.peers.iter().any(|p| p.allowed_ips.iter().any(|n| n.contains(IpAddr::V4(ip)))) {
                return Err(format!("{ip} is already used by another peer"));
            }
            ip
        }
        None => next_free_ip(&cfg).ok_or_else(|| format!("no free address left in {}", cfg.subnet()))?,
    };
    let mut warnings = Vec::new();
    let endpoint = match opt.endpoint.as_ref().or(cfg.public_endpoint.as_ref()) {
        Some(e) if config::valid_endpoint(e) => e.clone(),
        Some(e) => return Err(format!("endpoint {e:?}: use host:port")),
        None => {
            warnings.push(
                "no endpoint known: replace ROUTER_PUBLIC_ADDRESS in the client config, or set \
                 public_endpoint in the config / pass --endpoint HOST:PORT"
                    .into(),
            );
            format!("ROUTER_PUBLIC_ADDRESS:{}", cfg.listen_port)
        }
    };

    let client_private = Key::generate_private().map_err(|e| e.to_string())?;
    let psk = if opt.psk { Some(Key::generate_psk().map_err(|e| e.to_string())?) } else { None };
    let psk_file = psk.as_ref().map(|_| {
        path.parent()
            .unwrap_or(Path::new("/etc/rustino"))
            .join(format!("wg-psk-{}", opt.name))
    });

    let mut doc: DocumentMut = text.parse().map_err(|e| format!("{}: {e}", path.display()))?;
    if !doc.contains_key("peer") {
        doc.insert("peer", Item::ArrayOfTables(ArrayOfTables::new()));
    }
    let aot = doc
        .get_mut("peer")
        .and_then(Item::as_array_of_tables_mut)
        .ok_or("`peer` in the config is not a [[peer]] list")?;
    let mut t = Table::new();
    t["name"] = value(opt.name.as_str());
    t["public_key"] = value(client_private.public().to_base64());
    let mut ips = Array::new();
    ips.push(format!("{ip}/32"));
    t["allowed_ips"] = value(ips);
    if let Some(f) = &psk_file {
        t["preshared_key_file"] = value(f.to_string_lossy().as_ref());
    }
    aot.push(t);
    let new_text = doc.to_string();
    Config::parse(&new_text).map_err(|e| format!("internal: the edited config does not validate: {e}"))?;

    // The preshared key file first (0600, never overwritten), then the config.
    if let (Some(k), Some(f)) = (&psk, &psk_file) {
        write_secret_new(f, &format!("{}\n", k.to_base64()))?;
    }
    write_atomic(path, &new_text, file_mode(path)).map_err(|e| format!("{}: {e}", path.display()))?;

    let allowed = if opt.lan_only {
        vec![Net::new(IpAddr::V4(Ipv4Addr::new(10, 42, 0, 0)), 24).expect("valid"), cfg.subnet()]
    } else {
        cfg.client_allowed_ips.clone()
    };
    let client_config =
        client_config(&client_private, ip, &cfg.client_dns, server_public, psk.as_ref(), &endpoint, &allowed);
    Ok(Added { client_config, ip, psk_file, warnings })
}

fn write_secret_new(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    f.write_all(text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))
}

/// Remove a peer; returns its preshared key file (deleted too, if it sits next to the config).
pub fn remove(path: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut doc: DocumentMut = text.parse().map_err(|e| format!("{}: {e}", path.display()))?;
    let aot = doc
        .get_mut("peer")
        .and_then(Item::as_array_of_tables_mut)
        .ok_or_else(|| format!("no peer named {name:?}"))?;
    let pos = aot
        .iter()
        .position(|t| t.get("name").and_then(Item::as_str) == Some(name))
        .ok_or_else(|| format!("no peer named {name:?}"))?;
    let psk = aot
        .get(pos)
        .and_then(|t| t.get("preshared_key_file"))
        .and_then(Item::as_str)
        .map(PathBuf::from);
    aot.remove(pos);
    if aot.is_empty() {
        doc.remove("peer");
    }
    let new_text = doc.to_string();
    Config::parse(&new_text).map_err(|e| format!("internal: the edited config does not validate: {e}"))?;
    write_atomic(path, &new_text, file_mode(path)).map_err(|e| format!("{}: {e}", path.display()))?;
    if let Some(f) = &psk {
        if f.parent() == path.parent() {
            let _ = std::fs::remove_file(f);
        }
    }
    Ok(psk)
}

pub fn list(cfg: &Config, status: Option<&crate::status::Status>) -> String {
    if cfg.peers.is_empty() {
        return "no peers (add one with: sudo wgd peer add NAME --qr)\n".into();
    }
    let mut s = String::new();
    for p in &cfg.peers {
        let st = status.and_then(|st| st.peers.iter().find(|e| e.public_key == p.public_key.to_base64()));
        let hs = st
            .and_then(|e| e.last_handshake_s)
            .map_or("no handshake yet".to_string(), |h| format!("handshake {h} s ago"));
        let ips: Vec<String> = p.allowed_ips.iter().map(|n| n.to_string()).collect();
        let _ = writeln!(
            s,
            "{:<16} {}  {}  {}{}",
            p.name,
            ips.join(","),
            p.public_key.to_base64(),
            hs,
            if p.preshared_key_file.is_some() { "  (psk)" } else { "" }
        );
    }
    s
}

/// The client config as a terminal QR code (two rows per character; light-on-dark friendly).
pub fn qr(text: &str) -> Result<String, String> {
    use qrcode::render::unicode::Dense1x2;
    let code = qrcode::QrCode::new(text.as_bytes()).map_err(|e| format!("QR code: {e}"))?;
    Ok(code
        .render::<Dense1x2>()
        .dark_color(Dense1x2::Light)
        .light_color(Dense1x2::Dark)
        .build())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SERVER_PUB: &str = "HIgo9xNzJMWLKASShiTqIybxZ0U3wGLiUeJ1PKf8ykw=";

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("wgd-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn golden_client_config() {
        let k = Key([1u8; 32]);
        let s = Key::parse(SERVER_PUB).unwrap();
        let text = client_config(
            &k,
            Ipv4Addr::new(10, 44, 0, 2),
            &["10.42.0.1".parse().unwrap()],
            &s,
            Some(&Key([2u8; 32])),
            "vpn.example.org:51820",
            &["0.0.0.0/0".parse().unwrap()],
        );
        assert_eq!(
            text,
            format!(
                "[Interface]\nPrivateKey = {}\nAddress = 10.44.0.2/32\nDNS = 10.42.0.1\n\n[Peer]\n\
                 PublicKey = {SERVER_PUB}\nPresharedKey = {}\nEndpoint = vpn.example.org:51820\n\
                 AllowedIPs = 0.0.0.0/0\nPersistentKeepalive = 25\n",
                Key([1u8; 32]).to_base64(),
                Key([2u8; 32]).to_base64()
            )
        );
    }

    #[test]
    fn add_list_remove_keeps_comments() {
        let d = tmpdir("peers");
        let f = d.join("wireguard.toml");
        std::fs::write(
            &f,
            "# my VPN\ninterface = \"wg0\"\naddress = \"10.44.0.1/24\"\n# clients connect here\npublic_endpoint = \"vpn.example.org:51820\"\n",
        )
        .unwrap();
        let server = Key::parse(SERVER_PUB).unwrap();
        let opt = |name: &str| AddOptions { name: name.into(), ip: None, endpoint: None, lan_only: false, psk: false };

        let a = add(&f, &server, &opt("phone")).unwrap();
        assert_eq!(a.ip, Ipv4Addr::new(10, 44, 0, 2));
        assert!(a.client_config.contains("Endpoint = vpn.example.org:51820"));
        assert!(a.client_config.contains("AllowedIPs = 0.0.0.0/0"));
        assert!(a.warnings.is_empty());
        let mut o = opt("laptop");
        o.psk = true;
        o.lan_only = true;
        let b = add(&f, &server, &o).unwrap();
        assert_eq!(b.ip, Ipv4Addr::new(10, 44, 0, 3));
        assert!(b.client_config.contains("AllowedIPs = 10.42.0.0/24, 10.44.0.0/24"));
        assert!(b.client_config.contains("PresharedKey = "));
        let psk = b.psk_file.clone().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&psk).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert!(add(&f, &server, &opt("phone")).unwrap_err().contains("already exists"));
        let mut taken = opt("other");
        taken.ip = Some(Ipv4Addr::new(10, 44, 0, 2));
        assert!(add(&f, &server, &taken).unwrap_err().contains("already used"));
        let mut outside = opt("other");
        outside.ip = Some(Ipv4Addr::new(10, 45, 0, 2));
        assert!(add(&f, &server, &outside).is_err());
        assert!(add(&f, &server, &opt("bad name")).is_err());

        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.contains("# my VPN") && text.contains("# clients connect here"));
        let cfg = Config::parse(&text).unwrap();
        assert_eq!(cfg.peers.len(), 2);
        assert!(list(&cfg, None).contains("phone"));

        assert_eq!(remove(&f, "laptop").unwrap(), Some(psk.clone()));
        assert!(!psk.exists(), "psk file next to the config is deleted");
        assert!(remove(&f, "laptop").is_err());
        let cfg = Config::parse(&std::fs::read_to_string(&f).unwrap()).unwrap();
        assert_eq!(cfg.peers.len(), 1);
        // the freed address is handed out again
        assert_eq!(add(&f, &server, &opt("tablet")).unwrap().ip, Ipv4Addr::new(10, 44, 0, 3));
        remove(&f, "phone").unwrap();
        remove(&f, "tablet").unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(!text.contains("[[peer]]"));
        assert!(Config::parse(&text).unwrap().peers.is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn missing_endpoint_gives_placeholder_and_warning() {
        let d = tmpdir("noep");
        let f = d.join("wireguard.toml");
        std::fs::write(&f, "listen_port = 51999\n").unwrap();
        let a = add(
            &f,
            &Key::parse(SERVER_PUB).unwrap(),
            &AddOptions { name: "x".into(), ip: None, endpoint: None, lan_only: false, psk: false },
        )
        .unwrap();
        assert!(a.client_config.contains("Endpoint = ROUTER_PUBLIC_ADDRESS:51999"));
        assert_eq!(a.warnings.len(), 1);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn subnet_exhaustion() {
        let mut cfg = Config::parse("address = \"10.44.0.1/30\"").unwrap();
        assert_eq!(next_free_ip(&cfg), Some(Ipv4Addr::new(10, 44, 0, 2)));
        cfg.peers.push(crate::config::Peer {
            name: "a".into(),
            public_key: Key::parse(SERVER_PUB).unwrap(),
            preshared_key_file: None,
            allowed_ips: vec!["10.44.0.2/32".parse().unwrap()],
            persistent_keepalive: None,
            endpoint: None,
        });
        assert_eq!(next_free_ip(&cfg), None);
    }

    #[test]
    fn qr_renders() {
        let q = qr("[Interface]\nPrivateKey = x\n").unwrap();
        assert!(q.lines().count() > 10);
    }
}
