//! The VPN page's client part (wgd `[client]`): importing a wg-quick `.conf`, the client settings,
//! the edits of wireguard.toml and firewall.toml that `rweb apply` (root) makes, and the guards it
//! runs on them. Pure functions, tested here.
//!
//! The private key and the preshared key are secrets: they travel only inside the queued request
//! (like the Wi-Fi password), are written by root to fixed 0600 files (rweb.toml `[files]`
//! `wgc_key`, `wgc_psk`), never into a TOML file, never into a result, a log or the page, and
//! `Debug` never prints them.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::net::IpAddr;
use toml_edit::{DocumentMut, Item, Table, Value};

/// The firewall zone of the client tunnel and its interface (system/router/firewall-vpnc.toml).
pub const ZONE: &str = "vpnc";
pub const IFACE: &str = "wgc0";
/// Full mode: keeps the LAN's IPv6 off the WAN (the tunnel would be bypassed over IPv6).
pub const V6_RULE: &str = "VPN-client-no-IPv6-around";
/// The largest .conf the page takes.
pub const MAX_CONF: usize = 8 * 1024;

/// `[client]` keys the page writes. Any other key in the table (interface, listen_port,
/// wan_state, private_key_file: set by hand) must stay exactly as it is.
const MANAGED: &[&str] = &[
    "enabled",
    "address",
    "peer_public_key",
    "endpoint",
    "allowed_ips",
    "persistent_keepalive",
    "mode",
    "kill_switch",
    "dns",
    "mtu",
    "preshared_key_file",
];

/// The client's settings, as the page sends them (no secrets).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub addresses: Vec<String>,
    pub peer_public_key: String,
    pub endpoint: String,
    pub allowed_ips: Vec<String>,
    /// 0 = off.
    pub persistent_keepalive: u16,
    pub dns: Vec<String>,
    pub mtu: u16,
    /// "split" or "full".
    pub mode: String,
    pub kill_switch: bool,
    /// The guest network uses the tunnel too (full mode: its internet; split: the remote networks).
    pub guest: bool,
    pub enabled: bool,
}

/// The client's private key: keep the file there is, make a new one (root runs `wgd genkey
/// --file`), or this one (from an imported .conf or the form).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum KeyChoice {
    Keep,
    Generate,
    Set(String),
}

/// The preshared key: keep, remove, or this one.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PskChoice {
    Keep,
    Remove,
    Set(String),
}

impl fmt::Debug for KeyChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            KeyChoice::Keep => "Keep",
            KeyChoice::Generate => "Generate",
            KeyChoice::Set(_) => "Set(<redacted>)",
        })
    }
}

impl fmt::Debug for PskChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            PskChoice::Keep => "Keep",
            PskChoice::Remove => "Remove",
            PskChoice::Set(_) => "Set(<redacted>)",
        })
    }
}

/// One change of the VPN client (queued as `{"kind":"vpn-client","change":{"op":...}}`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum VpnChange {
    /// Set up or replace the client (an imported .conf or the form).
    Set { settings: Settings, private_key: KeyChoice, preshared_key: PskChoice },
    /// Split/full, kill switch, guest network.
    Options { mode: String, kill_switch: bool, guest: bool },
    Enable { enabled: bool },
    /// Remove `[client]` and the vpnc zone (the key files stay, 0600).
    Remove,
}

// ------------------------------------------------------------------ validation

/// A WireGuard key: 44 base64 characters ending in '=' that decode to 32 bytes.
pub fn key(s: &str, what: &str) -> Result<String, String> {
    let s = s.trim();
    let ok = s.len() == 44
        && s.ends_with('=')
        && !s[..43].contains('=')
        && s[..43].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/')
        // 43 characters carry 258 bits: the last one must leave the 2 padding bits zero
        && b"AEIMQUYcgkosw048".contains(&s.as_bytes()[42]);
    if ok { Ok(s.to_string()) } else { Err(format!("{what}: a WireGuard key is 44 base64 characters ending in '='")) }
}

fn cidr(s: &str, what: &str) -> Result<(IpAddr, u8), String> {
    let s = s.trim();
    let (a, p) = match s.split_once('/') {
        Some((a, p)) => (a, Some(p)),
        None => (s, None),
    };
    let ip: IpAddr = a.parse().map_err(|_| format!("{what} {s:?}: not an IP address"))?;
    let max = if ip.is_ipv4() { 32 } else { 128 };
    let prefix = match p {
        Some(p) => p.parse::<u8>().ok().filter(|p| *p <= max).ok_or_else(|| format!("{what} {s:?}: bad prefix length"))?,
        None => max,
    };
    Ok((ip, prefix))
}

/// A DNS name or an IP literal, port 1-65535: "vpn.example.org:51820", "[2001:db8::1]:51820".
pub fn endpoint(s: &str) -> Result<String, String> {
    let s = s.trim();
    let bad = || format!("endpoint {:?}: use host:port, e.g. vpn.example.org:51820", s.chars().take(80).collect::<String>());
    let (host, port) = s.rsplit_once(':').ok_or_else(bad)?;
    port.parse::<u16>().ok().filter(|p| *p != 0).ok_or_else(bad)?;
    let h = host.strip_prefix('[').and_then(|h| h.strip_suffix(']'));
    match h {
        Some(v6) => {
            v6.parse::<std::net::Ipv6Addr>().map_err(|_| bad())?;
        }
        None => {
            if host.parse::<std::net::Ipv4Addr>().is_err() {
                let name_ok = !host.is_empty()
                    && host.len() <= 253
                    && host.split('.').all(|l| !l.is_empty() && l.len() <= 63 && !l.starts_with('-') && !l.ends_with('-') && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'));
                if !name_ok {
                    return Err(bad());
                }
            }
        }
    }
    Ok(s.to_string())
}

impl Settings {
    /// Check and normalise (trimmed, at most 64 networks, ...); the same rules wgd applies, so a
    /// mistake is reported on the page, not only after `wgd --check-config` refused it.
    pub fn validate(mut self) -> Result<Settings, String> {
        if self.addresses.is_empty() || self.addresses.len() > 2 {
            return Err("Address: give the tunnel's IPv4 address (and optionally an IPv6 one), e.g. 10.77.0.2/32".into());
        }
        let mut fam = (0, 0);
        for a in &mut self.addresses {
            if !a.contains('/') {
                return Err(format!("Address {a:?}: add the prefix length, e.g. {a}/32"));
            }
            let (ip, p) = cidr(a, "Address")?;
            let ok = match ip {
                IpAddr::V4(_) => (8..=32).contains(&p),
                IpAddr::V6(_) => (48..=128).contains(&p),
            };
            if !ok || ip.is_unspecified() || ip.is_multicast() || ip.is_loopback() {
                return Err(format!("Address {a:?}: a unicast address with /8-/32 (IPv4) or /48-/128 (IPv6)"));
            }
            if ip.is_ipv4() { fam.0 += 1 } else { fam.1 += 1 }
            *a = format!("{ip}/{p}");
        }
        if fam.0 > 1 || fam.1 > 1 {
            return Err("Address: at most one IPv4 and one IPv6 address".into());
        }
        self.peer_public_key = key(&self.peer_public_key, "Server public key")?;
        self.endpoint = endpoint(&self.endpoint)?;
        if self.allowed_ips.is_empty() || self.allowed_ips.len() > 64 {
            return Err("Allowed IPs: 1 to 64 networks".into());
        }
        for n in &mut self.allowed_ips {
            let (ip, p) = cidr(n, "Allowed IPs")?;
            *n = format!("{ip}/{p}");
        }
        if self.dns.len() > 4 {
            return Err("DNS: at most 4 servers".into());
        }
        for d in &mut self.dns {
            *d = d.trim().parse::<IpAddr>().map_err(|_| format!("DNS {d:?}: not an IP address"))?.to_string();
        }
        if !(1280..=1500).contains(&self.mtu) {
            return Err(format!("MTU {}: 1280 to 1500 (1420 is the WireGuard default)", self.mtu));
        }
        let default = |v6: bool| self.allowed_ips.iter().any(|n| n.ends_with("/0") && n.contains(':') == v6);
        match self.mode.as_str() {
            "split" => {
                if self.allowed_ips.iter().all(|n| n.ends_with("/0")) {
                    return Err("Split mode routes only the remote networks, and Allowed IPs has none (0.0.0.0/0 is the whole internet): choose Full, or list the remote networks".into());
                }
            }
            "full" => {
                let v4 = fam.0 == 1 && default(false);
                let v6 = fam.1 == 1 && default(true);
                if !v4 && !v6 {
                    return Err("Full mode needs 0.0.0.0/0 in Allowed IPs (with an IPv4 address): the server must accept the whole internet".into());
                }
            }
            _ => return Err("mode must be split or full".into()),
        }
        if self.mode == "split" {
            self.kill_switch = false;
        }
        Ok(self)
    }
}

// ------------------------------------------------------------------ wg-quick .conf import

/// What a .conf gave: the settings (mode from AllowedIPs: full when it has 0.0.0.0/0 or ::/0),
/// the keys, and what was ignored (scripts are never run).
#[derive(Clone, PartialEq)]
pub struct Imported {
    pub settings: Settings,
    pub private_key: String,
    pub preshared_key: Option<String>,
    pub ignored: Vec<String>,
}

impl fmt::Debug for Imported {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Imported").field("settings", &self.settings).field("ignored", &self.ignored).finish_non_exhaustive()
    }
}

fn list(v: &str) -> Vec<String> {
    v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
}

/// Parse a wg-quick config ([Interface] PrivateKey/Address/DNS/MTU, one [Peer] PublicKey/
/// PresharedKey/Endpoint/AllowedIPs/PersistentKeepalive). Strict: one [Interface], exactly one
/// [Peer], no duplicate keys, nothing outside a section; PostUp/PreDown/Table/... are noted and
/// ignored.
pub fn parse_conf(text: &str) -> Result<Imported, String> {
    if text.len() > MAX_CONF {
        return Err(format!("the config is larger than {} KiB; a WireGuard client config is a few lines", MAX_CONF / 1024));
    }
    if text.contains('\0') {
        return Err("this is not a text file".into());
    }
    #[derive(PartialEq, Clone, Copy)]
    enum Sec {
        None,
        Interface,
        Peer,
    }
    let mut sec = Sec::None;
    let (mut interfaces, mut peers) = (0, 0);
    let mut seen: Vec<(u8, String)> = Vec::new();
    let mut private_key = None;
    let mut addresses = Vec::new();
    let mut dns = Vec::new();
    let mut mtu = None;
    let mut public_key = None;
    let mut psk = None;
    let mut endpoint_s = None;
    let mut allowed = Vec::new();
    let mut keepalive = None;
    let mut ignored = Vec::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        let line = line.trim_start_matches('\u{feff}');
        if line.is_empty() {
            continue;
        }
        let at = n + 1;
        if line.starts_with('[') {
            sec = match line.to_ascii_lowercase().as_str() {
                "[interface]" => {
                    interfaces += 1;
                    Sec::Interface
                }
                "[peer]" => {
                    peers += 1;
                    Sec::Peer
                }
                _ => return Err(format!("line {at}: unknown section {:?} (only [Interface] and [Peer])", line.chars().take(40).collect::<String>())),
            };
            if interfaces > 1 {
                return Err(format!("line {at}: a second [Interface]"));
            }
            if peers > 1 {
                return Err(format!("line {at}: a second [Peer]: the router connects to one server (split the file, or use the first peer only)"));
            }
            continue;
        }
        let (k, v) = line.split_once('=').ok_or_else(|| format!("line {at}: expected Key = Value"))?;
        let (k, v) = (k.trim(), v.trim());
        if sec == Sec::None {
            return Err(format!("line {at}: {k} outside a section (the file starts with [Interface])"));
        }
        let lk = k.to_ascii_lowercase();
        let sid = if sec == Sec::Interface { 0 } else { 1 };
        if seen.iter().any(|(s, x)| *s == sid && *x == lk) && !matches!(lk.as_str(), "address" | "dns" | "allowedips") {
            return Err(format!("line {at}: {k} given twice"));
        }
        seen.push((sid, lk.clone()));
        match (sec, lk.as_str()) {
            (Sec::Interface, "privatekey") => private_key = Some(key(v, "PrivateKey")?),
            (Sec::Interface, "address") => addresses.extend(list(v)),
            (Sec::Interface, "dns") => {
                for d in list(v) {
                    // wg-quick also takes search domains here; only addresses are used
                    if d.parse::<IpAddr>().is_ok() {
                        dns.push(d);
                    } else {
                        ignored.push(format!("DNS search domain {}", d.chars().take(60).collect::<String>()));
                    }
                }
            }
            (Sec::Interface, "mtu") => mtu = Some(v.parse::<u16>().map_err(|_| format!("line {at}: MTU {v:?} is not a number"))?),
            (Sec::Interface, "listenport" | "table" | "fwmark" | "saveconfig" | "preup" | "postup" | "predown" | "postdown") => {
                ignored.push(format!("{k} (the router sets up the interface itself; scripts are never run)"));
            }
            (Sec::Peer, "publickey") => public_key = Some(key(v, "PublicKey")?),
            (Sec::Peer, "presharedkey") => psk = Some(key(v, "PresharedKey")?),
            (Sec::Peer, "endpoint") => endpoint_s = Some(endpoint(v)?),
            (Sec::Peer, "allowedips") => allowed.extend(list(v)),
            (Sec::Peer, "persistentkeepalive") => {
                keepalive = Some(if v.eq_ignore_ascii_case("off") { 0 } else { v.parse::<u16>().map_err(|_| format!("line {at}: PersistentKeepalive {v:?} is not a number"))? })
            }
            (_, _) => return Err(format!("line {at}: unknown key {:?} in [{}]", k.chars().take(40).collect::<String>(), if sec == Sec::Interface { "Interface" } else { "Peer" })),
        }
    }
    if interfaces == 0 {
        return Err("no [Interface] section: is this a WireGuard config?".into());
    }
    if peers == 0 {
        return Err("no [Peer] section: the server's public key and endpoint are missing".into());
    }
    let private_key = private_key.ok_or("[Interface] has no PrivateKey")?;
    let peer_public_key = public_key.ok_or("[Peer] has no PublicKey")?;
    let endpoint_s = endpoint_s.ok_or("[Peer] has no Endpoint: the router must know where the server is")?;
    if addresses.is_empty() {
        return Err("[Interface] has no Address".into());
    }
    if allowed.is_empty() {
        return Err("[Peer] has no AllowedIPs".into());
    }
    let full = allowed.iter().any(|a| a.trim().ends_with("/0"));
    let settings = Settings {
        addresses,
        peer_public_key,
        endpoint: endpoint_s,
        allowed_ips: allowed,
        persistent_keepalive: keepalive.unwrap_or(25),
        dns,
        mtu: mtu.unwrap_or(1420),
        mode: if full { "full" } else { "split" }.into(),
        kill_switch: false,
        guest: false,
        enabled: true,
    }
    .validate()?;
    Ok(Imported { settings, private_key, preshared_key: psk, ignored })
}

// ------------------------------------------------------------------ reading the current state

/// The client as configured in wireguard.toml (None: no `[client]`).
#[derive(Clone, Debug, PartialEq)]
pub struct Current {
    pub settings: Settings,
    pub has_psk: bool,
    /// Set by hand to something else than wgc0: the page does not manage it.
    pub interface: String,
}

fn strs(t: &Table, k: &str) -> Vec<String> {
    match t.get(k) {
        Some(i) => match i.as_value() {
            Some(Value::String(s)) => vec![s.value().clone()],
            Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
            _ => Vec::new(),
        },
        None => Vec::new(),
    }
}

/// The `[client]` table and whether the vpnc zone lets the guest network in (firewall.toml).
pub fn current(wg: &DocumentMut, fw: Option<&DocumentMut>) -> Option<Current> {
    let t = wg.get("client")?.as_table()?;
    let s = |k: &str| t.get(k).and_then(Item::as_str).map(str::to_string).unwrap_or_default();
    let guest = fw.is_some_and(|f| {
        crate::edit::array_of_tables(f, "forwarding").iter().any(|x| x.get("src").and_then(Item::as_str) == Some("guest") && x.get("dest").and_then(Item::as_str) == Some(ZONE))
    });
    Some(Current {
        settings: Settings {
            addresses: strs(t, "address"),
            peer_public_key: s("peer_public_key"),
            endpoint: s("endpoint"),
            allowed_ips: strs(t, "allowed_ips"),
            persistent_keepalive: t.get("persistent_keepalive").and_then(Item::as_integer).map_or(25, |v| v.clamp(0, 65535) as u16),
            dns: strs(t, "dns"),
            mtu: t.get("mtu").and_then(Item::as_integer).map_or(1420, |v| v.clamp(0, 65535) as u16),
            mode: t.get("mode").and_then(Item::as_str).unwrap_or("split").to_string(),
            kill_switch: t.get("kill_switch").and_then(Item::as_bool).unwrap_or(false),
            guest,
            enabled: t.get("enabled").and_then(Item::as_bool).unwrap_or(true),
        },
        has_psk: t.contains_key("preshared_key_file"),
        interface: t.get("interface").and_then(Item::as_str).unwrap_or(IFACE).to_string(),
    })
}

// ------------------------------------------------------------------ edits (root, on the current files)

fn str_list(v: &[String]) -> Value {
    crate::edit::str_array(v)
}

/// Write the managed keys of `[client]` (other keys in the table stay as they are).
/// `psk_file`: the standard preshared key path when there is one.
pub fn set_client(doc: &mut DocumentMut, s: &Settings, psk_file: Option<&str>) -> Result<(), String> {
    let root = doc.as_table_mut();
    if !root.contains_key("client") {
        root.insert("client", Item::Table(Table::new()));
    }
    let t = root.get_mut("client").and_then(Item::as_table_mut).ok_or("`client` in wireguard.toml is not a table")?;
    if t.get("interface").and_then(Item::as_str).is_some_and(|i| i != IFACE) {
        return Err("this [client] uses another interface than wgc0 (set by hand): change it on the board".into());
    }
    let mut set = |k: &str, v: Value| crate::edit::set_value_in(t, k, v);
    set("enabled", Value::from(s.enabled));
    set("address", str_list(&s.addresses));
    set("peer_public_key", Value::from(s.peer_public_key.as_str()));
    set("endpoint", Value::from(s.endpoint.as_str()));
    set("allowed_ips", str_list(&s.allowed_ips));
    set("persistent_keepalive", Value::from(i64::from(s.persistent_keepalive)));
    set("mode", Value::from(s.mode.as_str()));
    set("kill_switch", Value::from(s.kill_switch && s.mode == "full"));
    if s.dns.is_empty() {
        t.remove("dns");
    } else {
        crate::edit::set_value_in(t, "dns", str_list(&s.dns));
    }
    crate::edit::set_value_in(t, "mtu", Value::from(i64::from(s.mtu)));
    match psk_file {
        Some(p) => crate::edit::set_value_in(t, "preshared_key_file", Value::from(p)),
        None => {
            t.remove("preshared_key_file");
        }
    }
    Ok(())
}

/// The firewall's part: the vpnc zone, lan -> vpnc (and guest -> vpnc), and in full mode
/// `full_tunnel` plus the IPv6 rule; `None` removes all of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FwWant {
    pub full: bool,
    pub guest: bool,
}

fn s_of<'a>(t: &'a Table, k: &str) -> Option<&'a str> {
    t.get(k).and_then(Item::as_str)
}

fn retain(doc: &mut DocumentMut, array: &str, keep: impl Fn(&Table) -> bool) {
    let root = doc.as_table_mut();
    if let Some(a) = root.get_mut(array).and_then(Item::as_array_of_tables_mut) {
        a.retain(|t| keep(t));
        if a.is_empty() {
            root.remove(array);
        }
    }
}

pub fn set_firewall(doc: &mut DocumentMut, want: Option<FwWant>) -> Result<(), String> {
    retain(doc, "zone", |t| s_of(t, "name") != Some(ZONE));
    retain(doc, "forwarding", |t| s_of(t, "dest") != Some(ZONE) && s_of(t, "src") != Some(ZONE));
    retain(doc, "rule", |t| s_of(t, "name") != Some(V6_RULE));
    let Some(w) = want else { return Ok(()) };
    let mut z = Table::new();
    z.insert("name", toml_edit::value(ZONE));
    z.insert("interfaces", Item::Value(str_list(&[IFACE.to_string()])));
    z.insert("input", toml_edit::value("drop"));
    z.insert("output", toml_edit::value("accept"));
    z.insert("forward", toml_edit::value("reject"));
    z.insert("masq", toml_edit::value(true));
    if w.full {
        let mut src = vec!["lan".to_string()];
        if w.guest {
            src.push("guest".into());
        }
        z.insert("full_tunnel", Item::Value(str_list(&src)));
    }
    z.insert("mss_clamp", toml_edit::value(true));
    crate::edit::append_table(doc, "zone", z)?;
    for src in ["lan", "guest"].iter().filter(|s| **s == "lan" || w.guest) {
        let mut f = Table::new();
        f.insert("src", toml_edit::value(*src));
        f.insert("dest", toml_edit::value(ZONE));
        crate::edit::append_table(doc, "forwarding", f)?;
    }
    if w.full {
        let mut r = Table::new();
        r.insert("name", toml_edit::value(V6_RULE));
        r.insert("src", toml_edit::value("lan"));
        r.insert("dest", toml_edit::value("wan"));
        r.insert("family", toml_edit::value("ipv6"));
        r.insert("target", toml_edit::value("reject"));
        crate::edit::append_table(doc, "rule", r)?;
    }
    Ok(())
}

/// Does firewall.toml have the guest zone (a guest -> vpnc forwarding needs it)?
pub fn has_guest_zone(fw: &DocumentMut) -> bool {
    crate::edit::array_of_tables(fw, "zone").iter().any(|t| s_of(t, "name") == Some("guest"))
}

// ------------------------------------------------------------------ guards (root)

use toml::Value as TV;

fn tv_strs(v: &TV) -> Option<Vec<&str>> {
    match v {
        TV::String(s) => Some(vec![s.as_str()]),
        TV::Array(a) => a.iter().map(TV::as_str).collect(),
        _ => None,
    }
}

/// wireguard.toml: only `[client]` may differ; its managed keys must be valid, its other keys
/// (interface, listen_port, wan_state, private_key_file) unchanged, and `preshared_key_file`
/// absent or the standard file. Everything else in the file byte-for-byte the same value.
pub fn guard_wireguard(current: &str, requested: &str, psk_path: &str) -> Result<(), String> {
    let parse = |t: &str, w: &str| toml::from_str::<toml::Table>(t).map_err(|e| format!("{w} is not valid TOML: {}", e.message()));
    let mut old = parse(current, "the current wireguard.toml")?;
    let mut new = parse(requested, "the requested wireguard.toml")?;
    let oc = old.remove("client");
    let nc = new.remove("client");
    if old != new {
        return Err("refused: the request changes wireguard.toml settings outside [client]".into());
    }
    let Some(nc) = nc else { return Ok(()) };
    let TV::Table(mut nc) = nc else { return Err("[client] must be a table".into()) };
    let mut oc = match oc {
        Some(TV::Table(t)) => t,
        Some(_) => return Err("the current [client] is not a table".into()),
        None => toml::Table::new(),
    };
    // keys the page never writes: unchanged
    for k in MANAGED {
        oc.remove(*k);
    }
    let mut un = nc.clone();
    for k in MANAGED {
        un.remove(*k);
    }
    if oc != un {
        return Err("refused: the request changes [client] keys the web page may not change (interface, listen_port, wan_state, private_key_file)".into());
    }
    if let Some(p) = nc.remove("preshared_key_file") {
        if p.as_str() != Some(psk_path) {
            return Err(format!("refused: [client] preshared_key_file may only be {psk_path}"));
        }
    }
    let get = |t: &mut toml::Table, k: &str| t.remove(k);
    let bool_of = |v: Option<TV>, k: &str, default: bool| -> Result<bool, String> {
        match v {
            None => Ok(default),
            Some(TV::Boolean(b)) => Ok(b),
            Some(_) => Err(format!("[client] {k} must be true or false")),
        }
    };
    let enabled = bool_of(get(&mut nc, "enabled"), "enabled", true)?;
    let addresses: Vec<String> = get(&mut nc, "address").as_ref().and_then(tv_strs).ok_or("[client] address must be a string or a list")?.into_iter().map(str::to_string).collect();
    let peer_public_key = get(&mut nc, "peer_public_key").and_then(|v| v.as_str().map(str::to_string)).ok_or("[client] peer_public_key must be a string")?;
    let endpoint_s = get(&mut nc, "endpoint").and_then(|v| v.as_str().map(str::to_string)).ok_or("[client] endpoint must be a string")?;
    let allowed_ips: Vec<String> = get(&mut nc, "allowed_ips").as_ref().and_then(tv_strs).ok_or("[client] allowed_ips must be a list")?.into_iter().map(str::to_string).collect();
    let persistent_keepalive = match get(&mut nc, "persistent_keepalive") {
        None => 25,
        Some(TV::Integer(i)) => u16::try_from(i).map_err(|_| "[client] persistent_keepalive: 0-65535")?,
        Some(_) => return Err("[client] persistent_keepalive must be a number".into()),
    };
    let dns: Vec<String> = match get(&mut nc, "dns") {
        None => Vec::new(),
        Some(v) => tv_strs(&v).ok_or("[client] dns must be a list")?.into_iter().map(str::to_string).collect(),
    };
    let mtu = match get(&mut nc, "mtu") {
        None => 1420,
        Some(TV::Integer(i)) => u16::try_from(i).map_err(|_| "[client] mtu: 1280-1500")?,
        Some(_) => return Err("[client] mtu must be a number".into()),
    };
    let mode = match get(&mut nc, "mode") {
        None => "split".to_string(),
        Some(TV::String(m)) => m,
        Some(_) => return Err("[client] mode must be \"split\" or \"full\"".into()),
    };
    let kill_switch = bool_of(get(&mut nc, "kill_switch"), "kill_switch", false)?;
    if kill_switch && mode != "full" {
        return Err("[client] kill_switch is only for full mode".into());
    }
    Settings { addresses, peer_public_key, endpoint: endpoint_s, allowed_ips, persistent_keepalive, dns, mtu, mode, kill_switch, guest: false, enabled }.validate()?;
    Ok(())
}

fn fw_str<'a>(t: &'a toml::Table, k: &str) -> Option<&'a str> {
    t.get(k).and_then(TV::as_str)
}

fn take_array(t: &mut toml::Table, array: &str, pick: impl Fn(&toml::Table) -> bool) -> Vec<toml::Table> {
    let mut out = Vec::new();
    if let Some(TV::Array(a)) = t.get_mut(array) {
        let mut keep = Vec::new();
        for v in a.drain(..) {
            match v {
                TV::Table(x) if pick(&x) => out.push(x),
                other => keep.push(other),
            }
        }
        *a = keep;
        if a.is_empty() {
            t.remove(array);
        }
    }
    out
}

/// firewall.toml: the vpnc zone (exactly the shape `set_firewall` writes), forwardings into it
/// from lan or guest, and the IPv6 rule may come and go; nothing else (called by guard.rs on
/// both tables before it compares the rest).
pub fn guard_firewall(old: &mut toml::Table, new: &mut toml::Table) -> Result<(), String> {
    take_array(old, "zone", |z| fw_str(z, "name") == Some(ZONE));
    take_array(old, "forwarding", |f| fw_str(f, "dest") == Some(ZONE));
    take_array(old, "rule", |r| fw_str(r, "name") == Some(V6_RULE));
    let zones = take_array(new, "zone", |z| fw_str(z, "name") == Some(ZONE));
    let fwds = take_array(new, "forwarding", |f| fw_str(f, "dest") == Some(ZONE));
    let rules = take_array(new, "rule", |r| fw_str(r, "name") == Some(V6_RULE));
    if zones.len() > 1 || rules.len() > 1 {
        return Err("refused: the vpnc zone or its IPv6 rule twice".into());
    }
    let mut guest = false;
    for f in &fwds {
        let keys: Vec<&str> = f.keys().map(String::as_str).collect();
        match (fw_str(f, "src"), keys.len()) {
            (Some("lan"), 2) => {}
            (Some("guest"), 2) => guest = true,
            _ => return Err("refused: only lan -> vpnc and guest -> vpnc forwardings".into()),
        }
    }
    match zones.first() {
        None if !fwds.is_empty() || !rules.is_empty() => return Err("refused: vpnc forwardings or rules without the vpnc zone".into()),
        None => return Ok(()),
        Some(z) => {
            let full = z.get("full_tunnel").map(|v| tv_strs(v).unwrap_or_default());
            let mut doc = DocumentMut::new();
            set_firewall(&mut doc, Some(FwWant { full: full.is_some(), guest })).map_err(|e| format!("internal: {e}"))?;
            let want: toml::Table = toml::from_str(&doc.to_string()).map_err(|e| format!("internal: {e}"))?;
            let want_zone = want.get("zone").and_then(TV::as_array).and_then(|a| a.first()).and_then(TV::as_table).cloned().unwrap_or_default();
            if *z != want_zone {
                return Err("refused: the vpnc zone must be exactly the standard one (wgc0, input drop, masquerade, MSS clamping; full_tunnel lan or lan + guest)".into());
            }
            let want_rule = want.get("rule").and_then(TV::as_array).and_then(|a| a.first()).and_then(TV::as_table).cloned();
            if rules.first().cloned() != want_rule && !(rules.is_empty() && want_rule.is_some()) {
                return Err("refused: the IPv6 rule of the VPN client must be exactly the standard one".into());
            }
            if !fwds.iter().any(|f| fw_str(f, "src") == Some("lan")) {
                return Err("refused: the vpnc zone needs lan -> vpnc".into());
            }
        }
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const SERVER: &str = "HIgo9xNzJMWLKASShiTqIybxZ0U3wGLiUeJ1PKf8ykw=";
    pub const PRIV: &str = "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBmk=";
    pub const PSK: &str = "FpCyhws9cxwWoV4xELtfJvjJN+zQVRPISllRWgeopVE=";

    fn provider() -> String {
        format!(
            "# from the provider\r\n\u{feff}[Interface]\r\nPrivateKey = {PRIV}\r\nAddress = 10.77.0.2/32, fd00:77::2/128\r\nDNS = 10.77.0.1, vpn.lan\r\nPostUp = iptables -A FORWARD -j ACCEPT\r\n\r\n[Peer]\r\nPublicKey = {SERVER}\r\nPresharedKey = {PSK}\r\nEndpoint = vpn.example.org:51820\r\nAllowedIPs = 0.0.0.0/0, ::/0\r\nPersistentKeepalive = 15\r\n"
        )
    }

    #[test]
    fn import_a_providers_full_tunnel_config() {
        let i = parse_conf(&provider()).unwrap();
        assert_eq!(i.private_key, PRIV);
        assert_eq!(i.preshared_key.as_deref(), Some(PSK));
        let s = &i.settings;
        assert_eq!(s.addresses, ["10.77.0.2/32", "fd00:77::2/128"]);
        assert_eq!(s.dns, ["10.77.0.1"]);
        assert_eq!(s.allowed_ips, ["0.0.0.0/0", "::/0"]);
        assert_eq!((s.mode.as_str(), s.persistent_keepalive, s.mtu), ("full", 15, 1420));
        assert!(i.ignored.iter().any(|x| x.starts_with("PostUp")), "{:?}", i.ignored);
        assert!(i.ignored.iter().any(|x| x.contains("vpn.lan")));
        let dbg = format!("{i:?}");
        assert!(!dbg.contains(PRIV) && !dbg.contains(PSK), "{dbg}");
    }

    #[test]
    fn import_a_split_config_and_defaults() {
        let c = format!("[Interface]\nAddress = 10.77.0.2/24\nPrivateKey = {PRIV}\nMTU = 1380\n[Peer]\nPublicKey = {SERVER}\nAllowedIPs = 10.77.0.0/24\nAllowedIPs = 172.30.0.0/24\nEndpoint = 198.51.100.10:51820\n");
        let i = parse_conf(&c).unwrap();
        assert_eq!(i.settings.mode, "split");
        assert_eq!(i.settings.allowed_ips, ["10.77.0.0/24", "172.30.0.0/24"]);
        assert_eq!((i.settings.persistent_keepalive, i.settings.mtu), (25, 1380), "keepalive defaults to 25 behind NAT");
        assert_eq!(i.preshared_key, None);
        assert!(i.ignored.is_empty());
    }

    #[test]
    fn bad_configs_are_refused_with_a_reason() {
        let ok = format!("[Interface]\nPrivateKey = {PRIV}\nAddress = 10.77.0.2/32\n[Peer]\nPublicKey = {SERVER}\nEndpoint = vpn.example.org:51820\nAllowedIPs = 0.0.0.0/0\n");
        assert!(parse_conf(&ok).is_ok());
        let cases: Vec<(String, &str)> = vec![
            (String::new(), "no [Interface]"),
            ("just some text\n".into(), "expected Key = Value"),
            (format!("PrivateKey = {PRIV}\n{ok}"), "outside a section"),
            (ok.replace("[Peer]", "[Peer]\nPublicKey = x\n[Peer]"), "PublicKey"),
            (format!("{ok}[Peer]\nPublicKey = {SERVER}\n"), "a second [Peer]"),
            (format!("{ok}[Interface]\n"), "a second [Interface]"),
            (ok.replace(&format!("PrivateKey = {PRIV}\n"), ""), "no PrivateKey"),
            (ok.replace(&format!("PublicKey = {SERVER}\n"), ""), "no PublicKey"),
            (ok.replace("Endpoint = vpn.example.org:51820\n", ""), "no Endpoint"),
            (ok.replace("Address = 10.77.0.2/32\n", ""), "no Address"),
            (ok.replace("AllowedIPs = 0.0.0.0/0\n", ""), "no AllowedIPs"),
            (ok.replace(PRIV, "notakey"), "WireGuard key"),
            (ok.replace(PRIV, "yAnz5TF+lXXJte14tji3zlMNq+hd2rYUIgJBgB3fBml="), "WireGuard key"),
            (ok.replace("vpn.example.org:51820", "vpn.example.org"), "host:port"),
            (ok.replace("vpn.example.org:51820", "bad host:1"), "host:port"),
            (ok.replace("0.0.0.0/0", "0.0.0.0/33"), "prefix"),
            (ok.replace("Address = 10.77.0.2/32", "Address = 10.77.0.2/32\nAddress = 10.77.0.3/32"), "at most one IPv4"),
            (ok.replace("[Peer]", "Bogus = 1\n[Peer]"), "unknown key"),
            (ok.replace("[Peer]", "[Wat]"), "unknown section"),
            (ok.replace("MTU", "x").replace("Address = 10.77.0.2/32", "Address = 10.77.0.2/32\nMTU = big"), "MTU"),
            (ok.replace("AllowedIPs = 0.0.0.0/0", "AllowedIPs = 0.0.0.0/0\nPersistentKeepalive = soon"), "PersistentKeepalive"),
            (ok.replace(&format!("PrivateKey = {PRIV}"), &format!("PrivateKey = {PRIV}\nPrivateKey = {PRIV}")), "twice"),
            (format!("{ok}\0"), "not a text file"),
            (format!("{ok}{}", "#".repeat(MAX_CONF)), "larger than"),
            // a 0.0.0.0/0 config forced to split mode by validation is the page's job; here: Address without a prefix
            (ok.replace("10.77.0.2/32", "10.77.0.2"), "prefix length"),
        ];
        for (text, why) in cases {
            let e = parse_conf(&text).unwrap_err();
            assert!(e.contains(why), "{why:?} not in {e:?} for {text:?}");
            assert!(!e.contains(PRIV), "an error never repeats the key: {e}");
        }
    }

    fn settings(mode: &str, allowed: &[&str]) -> Settings {
        Settings {
            addresses: vec![" 10.77.0.2/32 ".into()],
            peer_public_key: format!(" {SERVER}\n"),
            endpoint: " vpn.example.org:51820 ".into(),
            allowed_ips: allowed.iter().map(|s| s.to_string()).collect(),
            persistent_keepalive: 25,
            dns: vec![],
            mtu: 1420,
            mode: mode.into(),
            kill_switch: true,
            guest: false,
            enabled: true,
        }
    }

    #[test]
    fn settings_rules_match_wgd() {
        let s = settings("split", &["172.30.0.5/24"]).validate().unwrap();
        assert_eq!(s.addresses, ["10.77.0.2/32"]);
        assert_eq!(s.peer_public_key, SERVER);
        assert_eq!(s.allowed_ips, ["172.30.0.5/24"], "kept as written (wgd masks host bits)");
        assert!(!s.kill_switch, "the kill switch is only for full mode");
        assert!(settings("split", &["0.0.0.0/0"]).validate().unwrap_err().contains("Split mode"));
        assert!(settings("full", &["172.30.0.0/24"]).validate().unwrap_err().contains("Full mode needs 0.0.0.0/0"));
        assert!(settings("full", &["0.0.0.0/0"]).validate().unwrap().kill_switch);
        assert!(settings("tunnel", &["0.0.0.0/0"]).validate().is_err());
        let mut m = settings("full", &["0.0.0.0/0"]);
        m.mtu = 9000;
        assert!(m.validate().is_err());
        let mut d = settings("full", &["0.0.0.0/0"]);
        d.dns = vec!["dns.example".into()];
        assert!(d.validate().is_err());
        for ep in ["vpn.example.org:51820", "198.51.100.10:51820", "[2001:db8::1]:443"] {
            assert!(endpoint(ep).is_ok(), "{ep}");
        }
        for ep in ["vpn.example.org", ":1", "h:0", "h:99999", "-bad-.org:1", "a b:1", "[::1:1"] {
            assert!(endpoint(ep).is_err(), "{ep}");
        }
    }

    const WG: &str = "# /etc/rustino/wireguard.toml\ninterface = \"wg0\"\naddress = \"10.44.0.1/24\"\nlisten_port = 51820\nclient_dns = [\"10.42.0.1\"]\n\n[[peer]]\nname = \"phone\"\npublic_key = \"xTIBA5rboUvnH4htodjb6e697QjLERt1NAB4mZqp8Dg=\"\nallowed_ips = [\"10.44.0.2/32\"]\n";

    #[test]
    fn client_table_round_trip_keeps_the_rest() {
        let mut d: DocumentMut = WG.parse().unwrap();
        let s = settings("full", &["0.0.0.0/0"]).validate().unwrap();
        set_client(&mut d, &s, Some("/etc/rustino/wgc.psk")).unwrap();
        let text = d.to_string();
        assert!(text.starts_with(WG.trim_end()), "the server part is untouched:\n{text}");
        assert!(!text.contains("private"), "never a key or a key path the page chose: {text}");
        let cur = current(&d, None).unwrap();
        assert_eq!(cur.settings, s);
        assert!(cur.has_psk);
        guard_wireguard(WG, &text, "/etc/rustino/wgc.psk").unwrap();
        // without the preshared key, and a hand-set key not managed by the page stays
        let hand = format!("{text}listen_port = 51900\n");
        let mut d: DocumentMut = hand.parse().unwrap();
        let mut s2 = s.clone();
        s2.dns = vec!["10.77.0.1".into()];
        set_client(&mut d, &s2, None).unwrap();
        let t2 = d.to_string();
        assert!(t2.contains("listen_port = 51900") && !t2.contains("preshared_key_file") && t2.contains("dns = [\"10.77.0.1\"]"), "{t2}");
        guard_wireguard(&hand, &t2, "/etc/rustino/wgc.psk").unwrap();
        // another interface set by hand: the page does not manage it
        let mut d: DocumentMut = format!("{WG}[client]\ninterface = \"wgc7\"\n").parse().unwrap();
        assert!(set_client(&mut d, &s, None).is_err());
    }

    #[test]
    fn guard_refuses_what_the_page_may_not_change() {
        let mut d: DocumentMut = WG.parse().unwrap();
        set_client(&mut d, &settings("split", &["172.30.0.0/24"]).validate().unwrap(), None).unwrap();
        let good = d.to_string();
        let psk = "/etc/rustino/wgc.psk";
        assert!(guard_wireguard(WG, &good, psk).is_ok());
        assert!(guard_wireguard(&good, WG, psk).is_ok(), "removing [client] is fine");
        let bad = [
            good.replace("listen_port = 51820", "listen_port = 1"),
            good.replace("allowed_ips = [\"10.44.0.2/32\"]", "allowed_ips = [\"0.0.0.0/0\"]"),
            format!("{good}private_key_file = \"/root/.ssh/id_ed25519\"\n"),
            format!("{good}preshared_key_file = \"/etc/shadow\"\n"),
            format!("{good}interface = \"wg0\"\n"),
            format!("{good}wan_state = \"/tmp/x\"\n"),
            good.replace("mode = \"split\"", "mode = \"full\""),
            good.replace("mode = \"split\"", "mode = \"split\"\nkill_switch = true").replace("kill_switch = false\n", ""),
            good.replace(SERVER, "nokey"),
            good.replace("vpn.example.org:51820", "vpn.example.org"),
            good.replace("mtu = 1420", "mtu = \"big\""),
            good.replace("enabled = true", "enabled = \"yes\""),
        ];
        for b in bad {
            assert!(guard_wireguard(WG, &b, psk).is_err(), "accepted:\n{b}");
        }
    }

    const FW: &str = "[[zone]]\nname = \"lan\"\ninterfaces = [\"wlan0\"]\nsubnets = [\"10.42.0.0/24\"]\n[[zone]]\nname = \"guest\"\ninterfaces = [\"wlan0g\"]\n[[zone]]\nname = \"wan\"\ninterfaces = [\"usb0\"]\nmasq = true\n[[forwarding]]\nsrc = \"lan\"\ndest = \"wan\"\n";

    #[test]
    fn firewall_zone_add_remove_and_the_snippet() {
        let mut d: DocumentMut = FW.parse().unwrap();
        set_firewall(&mut d, Some(FwWant { full: false, guest: false })).unwrap();
        let split = d.to_string();
        // exactly system/router/firewall-vpnc.toml (the deploy/test snippet)
        let snip: toml::Table = toml::from_str(include_str!("../../../system/router/firewall-vpnc.toml")).unwrap();
        let got: toml::Table = toml::from_str(&split).unwrap();
        let zone = |t: &toml::Table| t["zone"].as_array().unwrap().iter().find(|z| z["name"].as_str() == Some(ZONE)).cloned();
        assert_eq!(zone(&got), zone(&snip));
        assert!(got["forwarding"].as_array().unwrap().contains(&snip["forwarding"].as_array().unwrap()[0]));
        assert!(has_guest_zone(&d));
        // full + guest: full_tunnel, guest -> vpnc, the IPv6 rule; again: no duplicates
        set_firewall(&mut d, Some(FwWant { full: true, guest: true })).unwrap();
        set_firewall(&mut d, Some(FwWant { full: true, guest: true })).unwrap();
        let full = d.to_string();
        assert_eq!(full.matches("name = \"vpnc\"").count(), 1);
        assert!(full.contains("full_tunnel = [\"lan\", \"guest\"]"), "{full}");
        assert_eq!(full.matches("dest = \"vpnc\"").count(), 2);
        assert_eq!(full.matches(V6_RULE).count(), 1);
        // the guard accepts every shape the page writes, and its removal
        let k = crate::config::Keys::default();
        for t in [&split, &full] {
            crate::guard::allowed_change(crate::pending::Target::Firewall, FW, t, &k).unwrap();
            crate::guard::allowed_change(crate::pending::Target::Firewall, t, FW, &k).unwrap();
        }
        set_firewall(&mut d, None).unwrap();
        assert_eq!(toml::from_str::<toml::Table>(&d.to_string()).unwrap(), toml::from_str::<toml::Table>(FW).unwrap(), "removed cleanly");
        // and nothing else
        for bad in [
            split.replace("input = \"drop\"", "input = \"accept\""),
            split.replace("interfaces = [\"wgc0\"]", "interfaces = [\"wlan0g\"]"),
            split.replace("masq = true\nmss_clamp", "masq = true\nsubnets = [\"0.0.0.0/0\"]\nmss_clamp"),
            full.replace("full_tunnel = [\"lan\", \"guest\"]", "full_tunnel = [\"lan\", \"wan\"]"),
            format!("{split}[[forwarding]]\nsrc = \"vpnc\"\ndest = \"lan\"\n"),
            format!("{split}[[forwarding]]\nsrc = \"wan\"\ndest = \"vpnc\"\n"),
            full.replace("target = \"reject\"", "target = \"accept\""),
            format!("{FW}[[forwarding]]\nsrc = \"lan\"\ndest = \"vpnc\"\n"),
        ] {
            assert!(crate::guard::allowed_change(crate::pending::Target::Firewall, FW, &bad, &k).is_err(), "accepted:\n{bad}");
        }
    }

    #[test]
    fn requests_never_print_keys() {
        let c = VpnChange::Set { settings: settings("full", &["0.0.0.0/0"]), private_key: KeyChoice::Set(PRIV.into()), preshared_key: PskChoice::Set(PSK.into()) };
        let r = crate::pending::Request::VpnClient { change: c.clone() };
        let dbg = format!("{r:?}");
        assert!(!dbg.contains(PRIV) && !dbg.contains(PSK) && dbg.contains("<redacted>"), "{dbg}");
        // the queued JSON does carry them (root needs them), in the 0700 pending directory only
        let json = serde_json::to_string(&r).unwrap();
        assert!(json.contains("\"kind\":\"vpn-client\"") && json.contains(PRIV));
        let back: crate::pending::Request = serde_json::from_str(&json).unwrap();
        assert_eq!(back, r);
    }
}
