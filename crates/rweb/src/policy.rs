//! Device policies and LAN tables the TP-Link-style pages change: access control, parental
//! controls (rfw `[[profile]]` + routerd `[[dns.profile]]`), IP-MAC binding, DMZ (firewall.toml),
//! address reservation (`[[dhcp.static]]`) and static routes (`[[route]]`, routerd.toml).
//!
//! Every page click is queued as an intent (`pending::Change`), never as a whole file: `rweb
//! apply` (root) runs `plan` on the *current* files, so two quick clicks never undo each other.
//! The page runs the same `plan` first to report a mistake at once. The edits keep comments and
//! layout (toml_edit); `guard` checks the result again before anything is installed.

use crate::edit;
use crate::pending::{AccessList, Change, WindowSpec};
use std::net::{IpAddr, Ipv4Addr};
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, Value};

pub const MAX_ACCESS: usize = 256;
pub const MAX_PROFILES: usize = 16;
pub const MAX_PROFILE_MACS: usize = 64;
pub const MAX_WINDOWS: usize = 28;
pub const MAX_IPMAC: usize = 128;
pub const MAX_STATICS: usize = 128;
pub const MAX_ROUTES: usize = 32;
pub const MAX_DNS_LIST: usize = 1000;
pub const MAX_SERVER_HOSTS: usize = 16;
/// The server's addresses when the page first writes `[server]`: the USB link (10.55.0.0/24) and
/// the private ranges Docker uses for its networks, and NetBird's and Tailscale's (100.64.0.0/10): Linux answers on
/// any address it has, whatever cable the packet came in on. The server's other addresses (its college
/// address) are added on the page: Docker publishes ports on every address a host has.
pub const DEFAULT_SERVER_HOSTS: [&str; 4] = ["10.55.0.0/24", "172.16.0.0/12", "192.168.0.0/16", "100.64.0.0/10"];
/// routerd's fixed content categories (lists downloaded by `deploy blocklists`).
pub const CATEGORIES: [(&str, &str); 4] = [("adult", "Adult content"), ("gambling", "Gambling"), ("social", "Social networks"), ("fakenews", "Fake news")];

// ------------------------------------------------------------------ validators

/// A device MAC as rfw and routerd want it: lower-case `aa:bb:cc:dd:ee:ff`, unicast, not zero.
pub fn mac(s: &str) -> Result<String, String> {
    let t = s.trim();
    let parts: Vec<&str> = t.split([':', '-']).collect();
    let shown: String = t.chars().take(24).collect();
    if parts.len() != 6 || parts.iter().any(|p| p.len() != 2 || !p.bytes().all(|b| b.is_ascii_hexdigit())) {
        return Err(format!("{shown:?} is not a MAC address (like aa:bb:cc:dd:ee:ff)"));
    }
    let b: Vec<u8> = parts.iter().map(|p| u8::from_str_radix(p, 16).unwrap_or(0)).collect();
    if b[0] & 1 == 1 {
        return Err(format!("{shown} is a multicast or broadcast address, not a device"));
    }
    if b.iter().all(|x| *x == 0) {
        return Err(format!("{shown} is not a device address"));
    }
    Ok(b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(":"))
}

/// Whether `s` is already the normalised form (the guard's check on files).
pub fn is_mac(s: &str) -> bool {
    mac(s).is_ok_and(|m| m == s)
}

/// A profile name: 1-32 lower-case letters, digits, `-` and `_` (routerd's rule; it also ends up
/// in nft comments). Upper case is folded.
pub fn profile_name(s: &str) -> Result<String, String> {
    let n = s.trim().to_ascii_lowercase();
    if n.is_empty() || n.len() > 32 || !n.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_') {
        return Err("profile names are 1-32 characters: letters, digits, - and _".into());
    }
    Ok(n)
}

/// A DHCP host name for a reservation: a DNS label (routerd answers <name>.lan).
pub fn host_label(s: &str) -> Result<String, String> {
    let l = s.trim().to_ascii_lowercase();
    if l.is_empty() || l.len() > 63 || l.starts_with('-') || l.ends_with('-') || !l.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        return Err(format!("{:?}: names are 1-63 letters, digits and - (not at the start or end)", s.trim().chars().take(40).collect::<String>()));
    }
    Ok(l)
}

/// Validated windows (rtime) from the page's specs.
pub fn windows(specs: &[WindowSpec]) -> Result<Vec<rtime::Window>, String> {
    if specs.len() > MAX_WINDOWS {
        return Err(format!("at most {MAX_WINDOWS} time windows"));
    }
    specs.iter().map(|w| rtime::Window::parse(&w.days, &w.from, &w.to)).collect()
}

/// An IPv4 subnet from a CIDR string.
pub fn net_of(cidr: &str) -> Option<(Ipv4Addr, u8)> {
    let (a, p) = cidr.split_once('/')?;
    let ip: Ipv4Addr = a.parse().ok()?;
    let p: u8 = p.parse().ok().filter(|p| *p <= 32)?;
    let mask = if p == 0 { 0 } else { u32::MAX << (32 - u32::from(p)) };
    Some((Ipv4Addr::from(u32::from(ip) & mask), p))
}

fn in_net(ip: Ipv4Addr, (net, p): (Ipv4Addr, u8)) -> bool {
    edit::ipv4_in(&ip.to_string(), net, p).is_ok()
}

// ------------------------------------------------------------------ document helpers

fn aot<'a>(doc: &'a DocumentMut, path: &[&str]) -> Vec<&'a Table> {
    let mut item = doc.as_item();
    for p in path {
        match item.get(p) {
            Some(i) => item = i,
            None => return Vec::new(),
        }
    }
    item.as_array_of_tables().map(|a| a.iter().collect()).unwrap_or_default()
}

/// The array of tables at `path` ("profile", "dhcp.static" ...), created if missing.
fn aot_mut<'a>(doc: &'a mut DocumentMut, path: &[&str]) -> Result<&'a mut ArrayOfTables, String> {
    let (last, parents) = path.split_last().ok_or("empty path")?;
    let mut t: &mut Table = doc.as_table_mut();
    for p in parents {
        if !t.contains_key(p) {
            let mut nt = Table::new();
            nt.set_implicit(true);
            t.insert(p, Item::Table(nt));
        }
        t = t.get_mut(p).and_then(Item::as_table_mut).ok_or_else(|| format!("{p} is not a table"))?;
    }
    if !t.contains_key(last) {
        t.insert(last, Item::ArrayOfTables(ArrayOfTables::new()));
    }
    t.get_mut(last).and_then(Item::as_array_of_tables_mut).ok_or_else(|| format!("{} is not an array of tables", path.join(".")))
}

/// Drop an empty array of tables (so a file without entries looks as before).
fn prune(doc: &mut DocumentMut, path: &[&str]) {
    let Some((last, parents)) = path.split_last() else { return };
    let mut t: &mut Table = doc.as_table_mut();
    for p in parents {
        match t.get_mut(p).and_then(Item::as_table_mut) {
            Some(n) => t = n,
            None => return,
        }
    }
    if t.get(last).and_then(Item::as_array_of_tables).is_some_and(|a| a.is_empty()) {
        t.remove(last);
    }
}

fn str_of<'a>(t: &'a Table, k: &str) -> Option<&'a str> {
    t.get(k).and_then(Item::as_str)
}

fn strs(t: &Table, k: &str) -> Vec<String> {
    t.get(k).and_then(Item::as_array).map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

fn str_array(items: &[String]) -> Item {
    let mut a = Array::new();
    for i in items {
        a.push(i.as_str());
    }
    Item::Value(Value::Array(a))
}

fn val<V: Into<Value>>(v: V) -> Item {
    Item::Value(v.into())
}

// ------------------------------------------------------------------ views (what the pages show)

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AccessConf {
    pub present: bool,
    pub enabled: bool,
    pub mode: AccessList,
    pub block: Vec<String>,
    pub allow: Vec<String>,
}

impl AccessConf {
    /// The enforced list's MACs and the mode, when on.
    pub fn enforced(&self) -> Option<(AccessList, &[String])> {
        (self.present && self.enabled).then(|| (self.mode, if self.mode == AccessList::Allow { &self.allow[..] } else { &self.block[..] }))
    }

    pub fn list(&self, l: AccessList) -> &[String] {
        if l == AccessList::Allow { &self.allow } else { &self.block }
    }
}

pub fn access(fw: &DocumentMut) -> AccessConf {
    let Some(t) = fw.as_table().get("access").and_then(Item::as_table) else { return AccessConf::default() };
    AccessConf {
        present: true,
        enabled: t.get("enabled").and_then(Item::as_bool).unwrap_or(true),
        mode: if str_of(t, "mode") == Some("allow") { AccessList::Allow } else { AccessList::Block },
        block: strs(t, "block"),
        allow: strs(t, "allow"),
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DnsFilter {
    pub categories: Vec<String>,
    pub block: Vec<String>,
    pub allow: Vec<String>,
    pub safesearch: bool,
}

impl DnsFilter {
    pub fn is_empty(&self) -> bool {
        self.categories.is_empty() && self.block.is_empty() && self.allow.is_empty() && !self.safesearch
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProfileConf {
    pub name: String,
    pub macs: Vec<String>,
    pub windows: Vec<rtime::Window>,
    pub paused: bool,
    pub paused_until: Option<i64>,
    /// routerd's `[[dns.profile]]` of the same name (None: no content filter).
    pub filter: Option<DnsFilter>,
}

impl ProfileConf {
    /// Why the profile's devices have no internet at `now` (None: they have).
    pub fn blocked_why(&self, tz: &rtime::Tz, now: i64) -> Option<String> {
        if self.paused {
            return Some("paused".into());
        }
        if let Some(u) = self.paused_until.filter(|u| *u > now) {
            return Some(format!("paused until {}", local_when(tz, u, now)));
        }
        if !self.windows.is_empty() && !rtime::active_at(&self.windows, tz, now) {
            let next = rtime::next_change(&self.windows, tz, now).map(|t| format!("; allowed again {}", local_when(tz, t, now))).unwrap_or_default();
            return Some(format!("outside its allowed time{next}"));
        }
        None
    }
}

/// "20:00" today, "Tue 07:00" within a week, else a date (local time).
pub fn local_when(tz: &rtime::Tz, t: i64, now: i64) -> String {
    let l = tz.local(t).civil;
    let n = tz.local(now).civil;
    if (l.year, l.month, l.day) == (n.year, n.month, n.day) {
        l.hm()
    } else if t - now < 6 * 86_400 && t > now {
        format!("{} {}", rtime::DAY_SHORT[usize::from(l.weekday)], l.hm())
    } else {
        format!("{:04}-{:02}-{:02} {}", l.year, l.month, l.day, l.hm())
    }
}

pub fn profiles(fw: &DocumentMut, rd: Option<&DocumentMut>) -> Vec<ProfileConf> {
    let filters: Vec<(String, DnsFilter)> = rd
        .map(|d| {
            aot(d, &["dns", "profile"])
                .iter()
                .filter_map(|t| {
                    Some((
                        str_of(t, "name")?.to_string(),
                        DnsFilter { categories: strs(t, "categories"), block: strs(t, "block"), allow: strs(t, "allow"), safesearch: t.get("safesearch").and_then(Item::as_bool).unwrap_or(false) },
                    ))
                })
                .collect()
        })
        .unwrap_or_default();
    aot(fw, &["profile"])
        .iter()
        .filter_map(|t| {
            let name = str_of(t, "name")?.to_string();
            let windows = t
                .get("allow")
                .and_then(Item::as_array_of_tables)
                .map(|a| a.iter().filter_map(|w| rtime::Window::parse(&strs(w, "days"), str_of(w, "from")?, str_of(w, "to")?).ok()).collect())
                .unwrap_or_default();
            let filter = filters.iter().find(|(n, _)| *n == name).map(|(_, f)| f.clone());
            Some(ProfileConf {
                macs: strs(t, "macs"),
                windows,
                paused: t.get("paused").and_then(Item::as_bool).unwrap_or(false),
                paused_until: t.get("paused_until").and_then(Item::as_integer).filter(|u| *u > 0),
                filter,
                name,
            })
        })
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct IpMacConf {
    pub ip: String,
    pub mac: String,
    pub name: Option<String>,
}

pub fn ipmac(fw: &DocumentMut) -> Vec<IpMacConf> {
    aot(fw, &["ipmac"])
        .iter()
        .filter_map(|t| Some(IpMacConf { ip: str_of(t, "ip")?.to_string(), mac: str_of(t, "mac")?.to_string(), name: str_of(t, "name").map(str::to_string) }))
        .collect()
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ServerConf {
    pub present: bool,
    pub enabled: bool,
    pub hosts: Vec<String>,
    pub allow: Vec<String>,
}

impl ServerConf {
    pub fn on(&self) -> bool {
        self.present && self.enabled
    }
}

/// The end of Berserk mode in firewall.toml (it may be over already).
pub fn berserk(fw: &DocumentMut) -> Option<i64> {
    fw.as_table().get("berserk").and_then(Item::as_table).and_then(|t| t.get("until")).and_then(Item::as_integer)
}

pub fn server(fw: &DocumentMut) -> ServerConf {
    let Some(t) = fw.as_table().get("server").and_then(Item::as_table) else { return ServerConf::default() };
    ServerConf { present: true, enabled: t.get("enabled").and_then(Item::as_bool).unwrap_or(true), hosts: strs(t, "hosts"), allow: strs(t, "allow") }
}

/// The IPv4 subnets of the router's own zones (not the upstream ones): server addresses must
/// not overlap them.
fn inside_nets(fw: &DocumentMut) -> Vec<(String, (Ipv4Addr, u8))> {
    aot(fw, &["zone"])
        .iter()
        .filter(|z| !z.get("masq").and_then(Item::as_bool).unwrap_or(false) && !z.get("masq6").and_then(Item::as_bool).unwrap_or(false))
        .flat_map(|z| {
            let name = str_of(z, "name").unwrap_or("?").to_string();
            strs(z, "subnets").into_iter().filter_map(move |c| net_of(&c).map(|n| (name.clone(), n)))
        })
        .collect()
}

/// The server's addresses as typed (one per line or comma): IPv4 hosts or prefixes behind the
/// WAN, normalised ("10.55.0.7/24" -> "10.55.0.0/24", "/32" dropped), like rfw checks them.
pub fn server_hosts(fw: &DocumentMut, list: &[String]) -> Result<Vec<String>, String> {
    server_hosts_in(&inside_nets(fw), list)
}

/// `server_hosts` against the given internal networks (zone name, subnet).
pub fn server_hosts_in(inside: &[(String, (Ipv4Addr, u8))], list: &[String]) -> Result<Vec<String>, String> {
    // two prefixes overlap when the shorter one contains the other's network address
    let overlap = |a: (Ipv4Addr, u8), b: (Ipv4Addr, u8)| {
        let p = a.1.min(b.1);
        let mask = if p == 0 { 0 } else { u32::MAX << (32 - u32::from(p)) };
        u32::from(a.0) & mask == u32::from(b.0) & mask
    };
    let mut out: Vec<(String, (Ipv4Addr, u8))> = Vec::new();
    for h in list.iter().map(|h| h.trim()).filter(|h| !h.is_empty()) {
        let n = if h.contains('/') { net_of(h) } else { h.parse::<Ipv4Addr>().ok().map(|ip| (ip, 32)) }.ok_or_else(|| format!("{h:?} is not an IPv4 address or prefix"))?;
        if n.1 < 8 {
            return Err(format!("{h}: too wide (at least a /8)"));
        }
        if let Some((z, _)) = inside.iter().find(|(_, z)| overlap(n, *z)) {
            return Err(format!("{h} overlaps the router's {z} network: only addresses behind the WAN"));
        }
        let text = if n.1 == 32 { n.0.to_string() } else { format!("{}/{}", n.0, n.1) };
        if let Some((o, _)) = out.iter().find(|(_, o)| overlap(n, *o)) {
            return Err(format!("{text} overlaps {o}"));
        }
        out.push((text, n));
    }
    if out.is_empty() {
        return Err("list at least one address of the server".into());
    }
    if out.len() > MAX_SERVER_HOSTS {
        return Err(format!("at most {MAX_SERVER_HOSTS} addresses"));
    }
    Ok(out.into_iter().map(|(t, _)| t).collect())
}

/// `[server]`, created (off, with the default addresses) when absent.
fn server_table(d: &mut DocumentMut) -> Result<&mut Table, String> {
    let fresh = !d.as_table().contains_key("server");
    let t = d.as_table_mut().entry("server").or_insert(Item::Table(Table::new())).as_table_mut().ok_or("server is not a table")?;
    if fresh {
        t.insert("enabled", val(false));
        t.insert("hosts", str_array(&DEFAULT_SERVER_HOSTS.map(String::from)));
        t.insert("allow", Item::Value(Value::Array(Array::new())));
    }
    Ok(t)
}

/// (enabled, host)
pub fn dmz(fw: &DocumentMut) -> (bool, Option<String>) {
    match fw.as_table().get("dmz").and_then(Item::as_table) {
        Some(t) => (t.get("enabled").and_then(Item::as_bool).unwrap_or(false), str_of(t, "host").map(str::to_string)),
        None => (false, None),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StaticConf {
    pub mac: String,
    pub ip: String,
    pub name: Option<String>,
}

pub fn statics(rd: &DocumentMut) -> Vec<StaticConf> {
    aot(rd, &["dhcp", "static"])
        .iter()
        .filter_map(|t| Some(StaticConf { mac: str_of(t, "mac")?.to_ascii_lowercase(), ip: str_of(t, "ip")?.to_string(), name: str_of(t, "name").map(str::to_string) }))
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouteConf {
    pub dest: String,
    pub gateway: String,
    pub lan: Option<String>,
    pub metric: Option<i64>,
}

pub fn routes(rd: &DocumentMut) -> Vec<RouteConf> {
    aot(rd, &["route"])
        .iter()
        .filter_map(|t| {
            Some(RouteConf { dest: str_of(t, "dest")?.to_string(), gateway: str_of(t, "gateway")?.to_string(), lan: str_of(t, "lan").map(str::to_string), metric: t.get("metric").and_then(Item::as_integer) })
        })
        .collect()
}

/// routerd's main LAN: the router's address, the subnet, the DHCP pool.
pub type LanInfo = (Ipv4Addr, (Ipv4Addr, u8), Option<(Ipv4Addr, Ipv4Addr)>);

pub fn routerd_lan(rd: &DocumentMut) -> Option<LanInfo> {
    let addr = rd.get("lan_address")?.as_str()?;
    let ip: Ipv4Addr = addr.split('/').next()?.parse().ok()?;
    let net = net_of(addr)?;
    let pool = rd.get("dhcp").and_then(|d| Some((d.get("pool_start")?.as_str()?.parse().ok()?, d.get("pool_end")?.as_str()?.parse().ok()?)));
    Some((ip, net, pool))
}

/// The firewall's lan and guest IPv4 subnets (DMZ and IP-MAC binding addresses must be inside).
pub fn fw_subnets(fw: &DocumentMut, zone: &str) -> Vec<(Ipv4Addr, u8)> {
    aot(fw, &["zone"]).iter().filter(|z| str_of(z, "name") == Some(zone)).flat_map(|z| strs(z, "subnets")).filter_map(|c| net_of(&c)).collect()
}

// ------------------------------------------------------------------ the changes

/// What a change does to the two files: the new texts (None: that file is not changed) and a
/// line for the Changes list.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub firewall: Option<String>,
    pub routerd: Option<String>,
    pub summary: String,
}

impl Change {
    pub fn touches_firewall(&self) -> bool {
        !matches!(self, Change::ProfileFilter { .. } | Change::StaticAdd { .. } | Change::StaticRemove { .. } | Change::RouteAdd { .. } | Change::RouteRemove { .. })
    }

    pub fn touches_routerd(&self) -> bool {
        matches!(
            self,
            Change::ProfileFilter { .. } | Change::ProfileRemove { .. } | Change::ProfileDevice { .. } | Change::StaticAdd { .. } | Change::StaticRemove { .. } | Change::RouteAdd { .. } | Change::RouteRemove { .. }
        )
    }
}

fn find_profile<'a>(doc: &'a mut DocumentMut, name: &str) -> Result<&'a mut Table, String> {
    aot_mut(doc, &["profile"])?.iter_mut().find(|t| str_of(t, "name") == Some(name)).ok_or_else(|| format!("there is no profile called {name}"))
}

fn list_mut<'a>(t: &'a mut Table, key: &str) -> Result<&'a mut Array, String> {
    if !t.contains_key(key) {
        t.insert(key, Item::Value(Value::Array(Array::new())));
    }
    t.get_mut(key).and_then(Item::as_array_mut).ok_or_else(|| format!("{key} is not a list"))
}

fn has(a: &Array, s: &str) -> bool {
    a.iter().any(|v| v.as_str() == Some(s))
}

/// Keep a list's layout when an element goes (the first element's spacing moves on).
fn remove_from(a: &mut Array, s: &str) -> bool {
    let first = a.get(0).map(|v| v.decor().clone());
    let before = a.len();
    a.retain(|v| v.as_str() != Some(s));
    if let (Some(d), Some(v)) = (first, a.get_mut(0)) {
        *v.decor_mut() = d;
    }
    a.len() != before
}

fn dns_profile_mut<'a>(rd: &'a mut DocumentMut, name: &str) -> Option<&'a mut Table> {
    rd.get_mut("dns")?.as_table_mut()?.get_mut("profile")?.as_array_of_tables_mut()?.iter_mut().find(|t| str_of(t, "name") == Some(name))
}

/// The new files for `change`, from the current ones. `fw`/`rd` are None when that file does
/// not exist (rfw or routerd not installed); a change that needs it fails then.
pub fn plan(fw: Option<&str>, rd: Option<&str>, change: &Change) -> Result<Plan, String> {
    let need = |t: Option<&str>, what: &str| -> Result<DocumentMut, String> { edit::parse_doc(t.ok_or_else(|| format!("{what} is not installed"))?) };
    let mut f = if change.touches_firewall() { Some(need(fw, "the firewall (rfw, firewall.toml)")?) } else { None };
    let mut r = match (change.touches_routerd(), rd) {
        (true, Some(t)) => Some(edit::parse_doc(t)?),
        (true, None) if matches!(change, Change::ProfileRemove { .. } | Change::ProfileDevice { .. }) => None,
        (true, None) => return Err("routerd's config (routerd.toml) is not installed".into()),
        _ => None,
    };
    let summary = match change {
        Change::AccessAdd { list, mac: m, enforce } => {
            let m = mac(m)?;
            let d = f.as_mut().ok_or("no firewall")?;
            let cur = access(d);
            let enforce = *enforce && *list == AccessList::Block;
            if enforce && cur.enforced().is_some_and(|(l, _)| l == AccessList::Allow) {
                return Err("the allow list is in force: take the device off the allow list (Access control) instead".into());
            }
            let enforced_now = cur.enforced().is_some_and(|(l, _)| l == AccessList::Block);
            let listed = cur.list(*list).contains(&m);
            if listed && (!enforce || enforced_now) {
                return Err(format!("{m} is already on the {} list", list.key()));
            }
            let t = d.as_table_mut().entry("access").or_insert(Item::Table(Table::new())).as_table_mut().ok_or("access is not a table")?;
            if !cur.present {
                // a first block entry switches the block list on; an allow entry is only kept
                t.insert("enabled", val(*list == AccessList::Block));
                t.insert("mode", val(list.key()));
            } else if enforce && !enforced_now {
                edit::set_value_in(t, "enabled", Value::from(true));
                edit::set_value_in(t, "mode", Value::from("block"));
            }
            let a = list_mut(t, list.key())?;
            if !listed {
                if a.len() >= MAX_ACCESS {
                    return Err(format!("at most {MAX_ACCESS} devices per list"));
                }
                a.push(m.as_str());
            }
            if enforce && !enforced_now && cur.present { format!("Access control: block list on, {m} blocked") } else { format!("Access control: {m} added to the {} list", list.key()) }
        }
        Change::AccessRemove { list, mac: m } => {
            let m = mac(m)?;
            let d = f.as_mut().ok_or("no firewall")?;
            let cur = access(d);
            if !cur.list(*list).contains(&m) {
                return Err(format!("{m} is not on the {} list", list.key()));
            }
            if *list == AccessList::Allow && cur.enforced().is_some_and(|(l, macs)| l == AccessList::Allow && macs.len() == 1) {
                return Err("that is the last device on the allow list: with allow mode on, nobody could use the network; switch access control off first".into());
            }
            let t = d.as_table_mut().get_mut("access").and_then(Item::as_table_mut).ok_or("no [access]")?;
            remove_from(list_mut(t, list.key())?, &m);
            format!("Access control: {m} removed from the {} list", list.key())
        }
        Change::AccessMode { enabled, mode } => {
            let d = f.as_mut().ok_or("no firewall")?;
            let cur = access(d);
            if *enabled && *mode == AccessList::Allow && cur.allow.is_empty() {
                return Err("the allow list is empty: add your own device (and every other device that may use the network) first".into());
            }
            if cur.present && cur.enabled == *enabled && (cur.mode == *mode || !enabled) {
                return Err(if *enabled { format!("the {} list is already in force", mode.key()) } else { "access control is already off".to_string() });
            }
            if !cur.present && !enabled {
                return Err("access control is already off".into());
            }
            let t = d.as_table_mut().entry("access").or_insert(Item::Table(Table::new())).as_table_mut().ok_or("access is not a table")?;
            edit::set_value_in(t, "enabled", Value::from(*enabled));
            if *enabled {
                edit::set_value_in(t, "mode", Value::from(mode.key()));
            }
            if *enabled { format!("Access control: {} list in force", mode.key()) } else { "Access control off".into() }
        }
        Change::ProfileAdd { name } => {
            let n = profile_name(name)?;
            let d = f.as_mut().ok_or("no firewall")?;
            let ps = profiles(d, None);
            if ps.iter().any(|p| p.name.eq_ignore_ascii_case(&n)) {
                return Err(format!("a profile called {n} exists"));
            }
            if ps.len() >= MAX_PROFILES {
                return Err(format!("at most {MAX_PROFILES} profiles"));
            }
            let mut t = Table::new();
            t.insert("name", val(n.as_str()));
            t.insert("macs", Item::Value(Value::Array(Array::new())));
            aot_mut(d, &["profile"])?.push(t);
            format!("Parental controls: profile {n} added")
        }
        Change::ProfileRemove { name } => {
            let d = f.as_mut().ok_or("no firewall")?;
            let a = aot_mut(d, &["profile"])?;
            let before = a.len();
            a.retain(|t| str_of(t, "name") != Some(name.as_str()));
            if a.len() == before {
                return Err(format!("there is no profile called {name}"));
            }
            prune(d, &["profile"]);
            if let Some(rd) = r.as_mut() {
                if let Some(a) = rd.get_mut("dns").and_then(Item::as_table_mut).and_then(|t| t.get_mut("profile")).and_then(Item::as_array_of_tables_mut) {
                    a.retain(|t| str_of(t, "name") != Some(name.as_str()));
                }
                prune(rd, &["dns", "profile"]);
            }
            format!("Parental controls: profile {name} removed")
        }
        Change::ProfileDevice { name, mac: m, add } => {
            let m = mac(m)?;
            let d = f.as_mut().ok_or("no firewall")?;
            if *add {
                if let Some(o) = profiles(d, None).iter().find(|p| p.macs.contains(&m)) {
                    return Err(format!("{m} is already in profile {} (a device belongs to one profile)", o.name));
                }
            }
            let t = find_profile(d, name)?;
            let a = list_mut(t, "macs")?;
            if *add {
                if a.len() >= MAX_PROFILE_MACS {
                    return Err(format!("at most {MAX_PROFILE_MACS} devices per profile"));
                }
                a.push(m.as_str());
            } else if !remove_from(a, &m) {
                return Err(format!("{m} is not in profile {name}"));
            }
            if let Some(dp) = r.as_mut().and_then(|rd| dns_profile_mut(rd, name)) {
                let a = list_mut(dp, "macs")?;
                if *add {
                    if !has(a, &m) {
                        a.push(m.as_str());
                    }
                } else {
                    remove_from(a, &m);
                }
            } else {
                r = None; // routerd has no filter for this profile: its file stays as it is
            }
            format!("Parental controls: {m} {} profile {name}", if *add { "added to" } else { "removed from" })
        }
        Change::ProfileSchedule { name, windows: specs } => {
            let ws = windows(specs)?;
            let d = f.as_mut().ok_or("no firewall")?;
            let t = find_profile(d, name)?;
            if ws.is_empty() {
                t.remove("allow");
            } else {
                let mut a = ArrayOfTables::new();
                for (w, spec) in ws.iter().zip(specs) {
                    let mut wt = Table::new();
                    wt.insert("days", str_array(&w.days.keys().iter().map(|s| s.to_string()).collect::<Vec<_>>()));
                    wt.insert("from", val(rtime::fmt_hm(w.from)));
                    wt.insert("to", val(if spec.to.trim() == "24:00" { "24:00".to_string() } else { rtime::fmt_hm(w.to % 1440) }));
                    a.push(wt);
                }
                t.insert("allow", Item::ArrayOfTables(a));
            }
            if ws.is_empty() { format!("Parental controls: {name} has no time limit") } else { format!("Parental controls: {name} allowed {}", ws.iter().map(|w| w.label()).collect::<Vec<_>>().join("; ")) }
        }
        Change::ProfilePause { name, paused, until } => {
            let d = f.as_mut().ok_or("no firewall")?;
            let t = find_profile(d, name)?;
            if let Some(u) = until {
                if *u <= 0 || *u > 4_102_444_800 {
                    return Err("pause until: a time before 2100".into());
                }
            }
            edit::set_value_in(t, "paused", Value::from(*paused));
            match until {
                Some(u) => edit::set_value_in(t, "paused_until", Value::from(*u)),
                None => {
                    t.remove("paused_until");
                }
            }
            match (paused, until) {
                (true, _) => format!("Parental controls: {name} paused"),
                (false, Some(_)) => format!("Parental controls: {name} paused for a while"),
                (false, None) => format!("Parental controls: {name} resumed"),
            }
        }
        Change::ProfileFilter { name, categories, block, allow, safesearch } => {
            let fw_doc = need(fw, "the firewall (rfw, firewall.toml)")?;
            let p = profiles(&fw_doc, None).into_iter().find(|p| p.name == *name).ok_or_else(|| format!("there is no profile called {name}"))?;
            for c in categories {
                if !CATEGORIES.iter().any(|(k, _)| k == c) {
                    return Err(format!("{c:?} is not a category"));
                }
            }
            let norm = |l: &[String], what: &str| -> Result<Vec<String>, String> {
                let v = edit::domain_list(&l.join("\n"))?;
                if v.len() > MAX_DNS_LIST {
                    return Err(format!("{what}: at most {MAX_DNS_LIST} domains"));
                }
                Ok(v)
            };
            let filt = DnsFilter { categories: categories.clone(), block: norm(block, "always block")?, allow: norm(allow, "never block")?, safesearch: *safesearch };
            let rd = r.as_mut().ok_or("routerd's config is not installed")?;
            let exists = dns_profile_mut(rd, name).is_some();
            if filt.is_empty() {
                if !exists {
                    return Err(format!("{name} has no content filter to remove"));
                }
                if let Some(a) = rd.get_mut("dns").and_then(Item::as_table_mut).and_then(|t| t.get_mut("profile")).and_then(Item::as_array_of_tables_mut) {
                    a.retain(|t| str_of(t, "name") != Some(name.as_str()));
                }
                prune(rd, &["dns", "profile"]);
            } else {
                if !exists {
                    let mut t = Table::new();
                    t.insert("name", val(name.as_str()));
                    aot_mut(rd, &["dns", "profile"])?.push(t);
                }
                let t = dns_profile_mut(rd, name).ok_or("dns profile")?;
                t.insert("macs", str_array(&p.macs));
                t.insert("categories", str_array(&filt.categories));
                t.insert("block", str_array(&filt.block));
                t.insert("allow", str_array(&filt.allow));
                t.insert("safesearch", val(filt.safesearch));
            }
            if filt.is_empty() { format!("Parental controls: {name} content filter off") } else { format!("Parental controls: {name} content filter ({} categories, {} blocked, {} allowed{})", filt.categories.len(), filt.block.len(), filt.allow.len(), if filt.safesearch { ", SafeSearch" } else { "" }) }
        }
        Change::IpMacAdd { ip, mac: m, name } => {
            let d = f.as_mut().ok_or("no firewall")?;
            let (ip, m) = ipmac_check(d, ip, m, None)?;
            let name = name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(edit::entry_name).transpose()?;
            let mut t = Table::new();
            t.insert("ip", val(ip.to_string()));
            t.insert("mac", val(m.as_str()));
            if let Some(n) = &name {
                t.insert("name", val(n.as_str()));
            }
            aot_mut(d, &["ipmac"])?.push(t);
            format!("IP-MAC binding: {ip} bound to {m}")
        }
        Change::IpMacImport { pairs } => {
            let d = f.as_mut().ok_or("no firewall")?;
            if pairs.is_empty() {
                return Err("no devices to bind".into());
            }
            let mut n = 0;
            for p in pairs {
                let (ip, m) = ipmac_check(d, &p.ip, &p.mac, None)?;
                let name = p.name.as_deref().map(str::trim).filter(|n| !n.is_empty()).and_then(|n| edit::entry_name(n).ok());
                let mut t = Table::new();
                t.insert("ip", val(ip.to_string()));
                t.insert("mac", val(m.as_str()));
                if let Some(nm) = name {
                    t.insert("name", val(nm.as_str()));
                }
                aot_mut(d, &["ipmac"])?.push(t);
                n += 1;
            }
            format!("IP-MAC binding: {} bound", crate::ui::count(n, "current device"))
        }
        Change::IpMacRemove { ip } => {
            let d = f.as_mut().ok_or("no firewall")?;
            let a = aot_mut(d, &["ipmac"])?;
            let before = a.len();
            a.retain(|t| str_of(t, "ip") != Some(ip.as_str()));
            if a.len() == before {
                return Err(format!("{ip} is not bound"));
            }
            prune(d, &["ipmac"]);
            format!("IP-MAC binding: {ip} unbound")
        }
        Change::Dmz { enabled, host } => {
            let d = f.as_mut().ok_or("no firewall")?;
            let host = host.trim();
            let lan = fw_subnets(d, "lan");
            let h: Option<Ipv4Addr> = if host.is_empty() {
                None
            } else {
                let ip: Ipv4Addr = host.parse().map_err(|_| format!("{host:?} is not an IPv4 address"))?;
                if !lan.iter().any(|n| in_net(ip, *n)) {
                    return Err(format!("{ip} is not a device address on the main network"));
                }
                Some(ip)
            };
            if *enabled && h.is_none() {
                return Err("choose the DMZ host (a device on the main network) first".into());
            }
            let (cur_on, cur_host) = dmz(d);
            if cur_on == *enabled && cur_host.as_deref() == h.map(|x| x.to_string()).as_deref().or(cur_host.as_deref()) {
                return Err(if *enabled { "the DMZ already points there".to_string() } else { "the DMZ is already off".to_string() });
            }
            let t = d.as_table_mut().entry("dmz").or_insert(Item::Table(Table::new())).as_table_mut().ok_or("dmz is not a table")?;
            edit::set_value_in(t, "enabled", Value::from(*enabled));
            if let Some(h) = h {
                edit::set_value_in(t, "host", Value::from(h.to_string()));
            }
            if *enabled { format!("DMZ on: {} gets all unsolicited WAN traffic", h.map(|x| x.to_string()).unwrap_or_default()) } else { "DMZ off".into() }
        }
        Change::ServerAdd { mac: m, enforce } => {
            let m = mac(m)?;
            let d = f.as_mut().ok_or("no firewall")?;
            let cur = server(d);
            let switch = *enforce && !cur.on();
            if cur.allow.contains(&m) {
                if !switch {
                    return Err(format!("{m} may reach the server already"));
                }
            } else {
                let a = list_mut(server_table(d)?, "allow")?;
                if a.len() >= MAX_ACCESS {
                    return Err(format!("at most {MAX_ACCESS} devices"));
                }
                a.push(m.as_str());
            }
            if switch {
                edit::set_value_in(server_table(d)?, "enabled", Value::from(true));
            }
            format!("Server access: {m} may reach the server{}", if switch { ", every other device no longer" } else { "" })
        }
        Change::ServerRemove { mac: m } => {
            let m = mac(m)?;
            let d = f.as_mut().ok_or("no firewall")?;
            if !server(d).allow.contains(&m) {
                return Err(format!("{m} is not on the server list"));
            }
            remove_from(list_mut(server_table(d)?, "allow")?, &m);
            format!("Server access: {m} taken off the server list")
        }
        Change::ServerMode { enabled } => {
            let d = f.as_mut().ok_or("no firewall")?;
            let cur = server(d);
            if cur.on() == *enabled {
                return Err(if *enabled { "server access is already on".into() } else { "server access is already off".into() });
            }
            edit::set_value_in(server_table(d)?, "enabled", Value::from(*enabled));
            if *enabled { format!("Server access on: only {} the server", if cur.allow.len() == 1 { "the 1 listed device reaches".to_string() } else { format!("the {} listed devices reach", cur.allow.len()) }) } else { "Server access off: every device reaches the server".into() }
        }
        Change::ServerHosts { hosts } => {
            let d = f.as_mut().ok_or("no firewall")?;
            let list = server_hosts(d, hosts)?;
            if server(d).hosts == list {
                return Err("those are the server's addresses already".into());
            }
            server_table(d)?.insert("hosts", str_array(&list));
            format!("Server access: the server's addresses are {}", list.join(", "))
        }
        Change::Berserk { until } => {
            let d = f.as_mut().ok_or("no firewall")?;
            match until {
                Some(t) if berserk(d).is_some_and(|c| c >= *t) => return Err("Berserk mode is on already".into()),
                Some(t) => {
                    edit::set_value(d, "berserk.until", Value::from(*t))?;
                    "Berserk mode on".into()
                }
                None => {
                    d.as_table_mut().remove("berserk").ok_or("Berserk mode is off already")?;
                    "Berserk mode off".into()
                }
            }
        }
        Change::StaticAdd { mac: m, ip, name } => {
            let m = mac(m)?;
            let d = r.as_mut().ok_or("no routerd")?;
            let (router, net, _) = routerd_lan(d).ok_or("routerd.toml has no lan_address")?;
            let ipa = edit::ipv4_in(ip, net.0, net.1)?;
            if ipa == router {
                return Err(format!("{ipa} is the router itself"));
            }
            let name = name.as_deref().map(str::trim).filter(|n| !n.is_empty()).map(host_label).transpose()?;
            let cur = statics(d);
            if cur.len() >= MAX_STATICS {
                return Err(format!("at most {MAX_STATICS} reservations"));
            }
            if let Some(c) = cur.iter().find(|c| c.mac == m) {
                return Err(format!("{m} already has {} reserved: remove that first", c.ip));
            }
            if let Some(c) = cur.iter().find(|c| c.ip == ipa.to_string()) {
                return Err(format!("{ipa} is already reserved for {}", c.mac));
            }
            if let Some(n) = &name {
                if cur.iter().any(|c| c.name.as_deref() == Some(n.as_str())) {
                    return Err(format!("the name {n} is already used by another reservation"));
                }
                if d.get("router_name").and_then(|v| v.as_str()).unwrap_or("router") == n {
                    return Err(format!("{n} is the router's own name"));
                }
            }
            let mut t = Table::new();
            t.insert("mac", val(m.as_str()));
            t.insert("ip", val(ipa.to_string()));
            if let Some(n) = &name {
                t.insert("name", val(n.as_str()));
            }
            aot_mut(d, &["dhcp", "static"])?.push(t);
            format!("Address reservation: {ipa} for {m}{}", name.map(|n| format!(" ({n})")).unwrap_or_default())
        }
        Change::StaticRemove { mac: m } => {
            let m = mac(m)?;
            let d = r.as_mut().ok_or("no routerd")?;
            let a = aot_mut(d, &["dhcp", "static"])?;
            let before = a.len();
            a.retain(|t| str_of(t, "mac").map(str::to_ascii_lowercase).as_deref() != Some(m.as_str()));
            if a.len() == before {
                return Err(format!("{m} has no reservation"));
            }
            prune(d, &["dhcp", "static"]);
            format!("Address reservation for {m} removed")
        }
        Change::RouteAdd { dest, gateway, lan, metric } => {
            let d = r.as_mut().ok_or("no routerd")?;
            let rt = route_check(d, dest, gateway, lan.as_deref(), *metric)?;
            let mut t = Table::new();
            t.insert("dest", val(rt.dest.as_str()));
            t.insert("gateway", val(rt.gateway.as_str()));
            if let Some(l) = &rt.lan {
                t.insert("lan", val(l.as_str()));
            }
            if let Some(m) = rt.metric {
                t.insert("metric", val(m));
            }
            aot_mut(d, &["route"])?.push(t);
            format!("Static route: {} via {}", rt.dest, rt.gateway)
        }
        Change::RouteRemove { dest } => {
            let d = r.as_mut().ok_or("no routerd")?;
            let a = aot_mut(d, &["route"])?;
            let before = a.len();
            a.retain(|t| str_of(t, "dest") != Some(dest.as_str()));
            if a.len() == before {
                return Err(format!("there is no route to {dest}"));
            }
            prune(d, &["route"]);
            format!("Static route to {dest} removed")
        }
    };
    let changed = |new: Option<DocumentMut>, old: Option<&str>| -> Option<String> {
        let n = new?.to_string();
        (Some(n.as_str()) != old).then_some(n)
    };
    let firewall = changed(f, fw);
    let routerd = changed(r, rd);
    if firewall.is_none() && routerd.is_none() {
        return Err("nothing would change".into());
    }
    Ok(Plan { firewall, routerd, summary })
}

fn ipmac_check(d: &DocumentMut, ip: &str, m: &str, _skip: Option<&str>) -> Result<(Ipv4Addr, String), String> {
    let m = mac(m)?;
    let ipa: Ipv4Addr = ip.trim().parse().map_err(|_| format!("{:?} is not an IPv4 address", ip.trim()))?;
    let nets: Vec<(Ipv4Addr, u8)> = fw_subnets(d, "lan").into_iter().chain(fw_subnets(d, "guest")).collect();
    if !nets.iter().any(|n| in_net(ipa, *n)) {
        return Err(format!("{ipa} is not a device address on the main or guest network"));
    }
    let cur = ipmac(d);
    if cur.len() >= MAX_IPMAC {
        return Err(format!("at most {MAX_IPMAC} bindings"));
    }
    if cur.iter().any(|c| c.ip == ipa.to_string()) {
        return Err(format!("{ipa} is already bound"));
    }
    if let Some(c) = cur.iter().find(|c| c.mac == m) {
        return Err(format!("{m} is already bound to {}", c.ip));
    }
    Ok((ipa, m))
}

/// A static route as routerd takes it: IPv4/IPv6 CIDR with host bits zero, not a default route,
/// not inside a LAN; an IPv4 gateway inside routerd's LAN (not the router); an IPv6 link-local
/// gateway needs its LAN.
pub fn route_check(d: &DocumentMut, dest: &str, gateway: &str, lan: Option<&str>, metric: Option<u32>) -> Result<RouteConf, String> {
    let dest = dest.trim();
    let (a, p) = dest.split_once('/').ok_or_else(|| format!("{dest:?}: give a network with its prefix length, like 192.168.50.0/24"))?;
    let addr: IpAddr = a.parse().map_err(|_| format!("{a:?} is not an IP address"))?;
    let max = if addr.is_ipv4() { 32 } else { 128 };
    let p: u8 = p.parse().ok().filter(|p| *p <= max).ok_or_else(|| format!("{dest:?}: the prefix length is 0 to {max}"))?;
    if p == 0 {
        return Err("a default route is not a static route here (the uplinks are on the Network page)".into());
    }
    let host_bits_zero = match addr {
        IpAddr::V4(v) => p == 32 || u32::from(v) & (u32::MAX >> p) == 0,
        IpAddr::V6(v) => p == 128 || u128::from(v) & (u128::MAX >> p) == 0,
    };
    if !host_bits_zero {
        return Err(format!("{dest}: the host part must be zero (the network address)"));
    }
    let (router, net, _) = routerd_lan(d).ok_or("routerd.toml has no lan_address")?;
    let gw: IpAddr = gateway.trim().parse().map_err(|_| format!("{:?} is not an IP address", gateway.trim()))?;
    if gw.is_ipv4() != addr.is_ipv4() {
        return Err("the gateway must be the same IP version as the network".into());
    }
    let lan = lan.map(str::trim).filter(|l| !l.is_empty());
    if let Some(l) = lan {
        if !matches!(l, "lan" | "guest") {
            return Err("the LAN is lan or guest".into());
        }
    }
    match (addr, gw) {
        (IpAddr::V4(dv), IpAddr::V4(g)) => {
            if !in_net(g, net) || g == router {
                return Err(format!("the gateway {g} must be another device on the main network ({}/{})", net.0, net.1));
            }
            let mask = |p: u8| if p == 0 { 0 } else { u32::MAX << (32 - u32::from(p)) };
            let (dn, dm) = (u32::from(dv), mask(p));
            let (ln, lm) = (u32::from(net.0), mask(net.1));
            if dn & lm == ln || ln & dm == dn {
                return Err(format!("{dest} overlaps the main network"));
            }
        }
        (IpAddr::V6(_), IpAddr::V6(g)) => {
            if (g.segments()[0] & 0xffc0) == 0xfe80 && lan.is_none() {
                return Err("a link-local gateway (fe80::) needs its LAN (lan or guest)".into());
            }
        }
        _ => unreachable!("checked above"),
    }
    if let Some(m) = metric {
        if m > 65_535 {
            return Err("the metric is 0 to 65535".into());
        }
    }
    let cur = routes(d);
    if cur.len() >= MAX_ROUTES {
        return Err(format!("at most {MAX_ROUTES} static routes"));
    }
    let norm = format!("{addr}/{p}");
    if cur.iter().any(|c| c.dest == norm) {
        return Err(format!("there is already a route to {norm}"));
    }
    Ok(RouteConf { dest: norm, gateway: gw.to_string(), lan: lan.map(str::to_string), metric: metric.map(i64::from) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pending::IpMacSpec;

    pub const FW: &str = "# firewall\n[[zone]]\nname = \"lan\"\ninterfaces = [\"wlan0\"]\nsubnets = [\"10.42.0.0/24\", \"fc00::/7\"]\n[[zone]]\nname = \"guest\"\ninterfaces = [\"wlan0g\"]\nsubnets = [\"10.43.0.0/24\"]\n[[zone]]\nname = \"wan\"\ninterfaces = [\"usb0\"]\nmasq = true\n";
    pub const RD: &str = "# routerd\nlan_interface = \"wlan0\"\nlan_address = \"10.42.0.1/24\"\n[dhcp]\npool_start = \"10.42.0.100\"\npool_end = \"10.42.0.199\"\n[dns]\nupstreams = \"resolv.conf\"\n";

    fn p(fw: &str, rd: &str, c: Change) -> Result<Plan, String> {
        plan(Some(fw), Some(rd), &c)
    }

    fn fw_after(fw: &str, c: Change) -> String {
        p(fw, RD, c).unwrap().firewall.unwrap()
    }

    #[test]
    fn server_access() {
        // the first change writes [server], off, with the default addresses
        let a = fw_after(FW, Change::ServerAdd { mac: "02:00:00:00:00:E1".into(), enforce: false });
        assert!(a.contains("[server]\nenabled = false\nhosts = [\"10.55.0.0/24\", \"172.16.0.0/12\", \"192.168.0.0/16\", \"100.64.0.0/10\"]\nallow = [\"02:00:00:00:00:e1\"]"), "{a}");
        // from the Devices page: the first device also closes the server to all others
        let first = fw_after(FW, Change::ServerAdd { mac: "02:00:00:00:00:e1".into(), enforce: true });
        assert!(first.contains("[server]\nenabled = true") && first.contains("allow = [\"02:00:00:00:00:e1\"]"), "{first}");
        assert!(p(&first, RD, Change::ServerAdd { mac: "02:00:00:00:00:e1".into(), enforce: true }).unwrap_err().contains("already"));
        // listed while the limit was off: it goes on, and the device is listed once
        let again = fw_after(&a, Change::ServerAdd { mac: "02:00:00:00:00:e1".into(), enforce: true });
        assert!(again.contains("[server]\nenabled = true") && again.matches("02:00:00:00:00:e1").count() == 1, "{again}");
        assert!(p(&a, RD, Change::ServerAdd { mac: "02:00:00:00:00:e1".into(), enforce: false }).unwrap_err().contains("already"));
        let on = fw_after(&a, Change::ServerMode { enabled: true });
        assert!(on.contains("[server]\nenabled = true"), "{on}");
        assert!(p(&on, RD, Change::ServerMode { enabled: true }).unwrap_err().contains("already on"));
        assert!(p(FW, RD, Change::ServerMode { enabled: false }).unwrap_err().contains("already off"));
        // on with nobody listed is allowed: nobody reaches the server then
        assert!(fw_after(FW, Change::ServerMode { enabled: true }).contains("enabled = true\nhosts = [") );
        let gone = fw_after(&on, Change::ServerRemove { mac: "02:00:00:00:00:e1".into() });
        assert!(gone.contains("allow = []"), "{gone}");
        assert!(p(&gone, RD, Change::ServerRemove { mac: "02:00:00:00:00:e1".into() }).unwrap_err().contains("not on"));
        // the addresses may come first: that alone limits nothing yet, and Allow keeps them
        let pre = fw_after(FW, Change::ServerHosts { hosts: vec!["10.55.0.0/24".into(), "128.0.88.26".into()] });
        assert!(pre.contains("[server]\nenabled = false\nhosts = [\"10.55.0.0/24\", \"128.0.88.26\"]"), "{pre}");
        let then = fw_after(&pre, Change::ServerAdd { mac: "02:00:00:00:00:e1".into(), enforce: true });
        assert!(then.contains("[server]\nenabled = true\nhosts = [\"10.55.0.0/24\", \"128.0.88.26\"]"), "{then}");
        // addresses: normalised, behind the WAN only
        let h = fw_after(&on, Change::ServerHosts { hosts: vec!["10.55.0.9/24".into(), " 128.0.88.26 ".into(), "172.16.0.0/12".into()] });
        assert!(h.contains("hosts = [\"10.55.0.0/24\", \"128.0.88.26\", \"172.16.0.0/12\"]"), "{h}");
        for (bad, why) in [
            (vec!["10.42.0.0/16"], "overlaps the router's lan"),
            (vec!["10.43.0.9"], "overlaps the router's guest"),
            (vec!["0.0.0.0/0"], "too wide"),
            (vec!["172.16.0.0/12", "172.17.0.1"], "overlaps 172.16.0.0/12"),
            (vec!["server"], "not an IPv4"),
            (vec![], "at least one"),
        ] {
            let e = p(&on, RD, Change::ServerHosts { hosts: bad.iter().map(|s| s.to_string()).collect() }).unwrap_err();
            assert!(e.contains(why), "{bad:?}: {e}");
        }
        assert_eq!(p(FW, RD, Change::ServerAdd { mac: "02:00:00:00:00:05".into(), enforce: false }).unwrap().routerd, None);
    }

    #[test]
    fn berserk_on_and_off() {
        let on = fw_after(FW, Change::Berserk { until: Some(2000) });
        assert!(on.contains("[berserk]\nuntil = 2000"), "{on}");
        assert_eq!(berserk(&edit::parse_doc(&on).unwrap()), Some(2000));
        assert!(p(&on, RD, Change::Berserk { until: Some(2000) }).unwrap_err().contains("on already"));
        assert!(fw_after(&on, Change::Berserk { until: Some(5600) }).contains("until = 5600"), "a later end replaces it");
        assert!(!fw_after(&on, Change::Berserk { until: None }).contains("berserk"));
        assert!(p(FW, RD, Change::Berserk { until: None }).unwrap_err().contains("off already"));
        // routerd's part waits for the Confirm (rweb apply)
        assert_eq!(p(FW, RD, Change::Berserk { until: Some(2000) }).unwrap().routerd, None);
    }

    #[test]
    fn macs() {
        assert_eq!(mac(" AA-BB-CC-DD-EE-01 "), Ok("aa:bb:cc:dd:ee:01".into()));
        for bad in ["", "aa:bb", "01:00:5e:00:00:01", "ff:ff:ff:ff:ff:ff", "00:00:00:00:00:00", "aa:bb:cc:dd:ee:zz", "<script>", "aa:bb:cc:dd:ee:01:02"] {
            assert!(mac(bad).is_err(), "{bad}");
        }
        assert!(is_mac("aa:bb:cc:dd:ee:01") && !is_mac("AA:BB:CC:DD:EE:01"));
    }

    #[test]
    fn access_lists_and_mode() {
        let a = fw_after(FW, Change::AccessAdd { list: AccessList::Block, mac: "AA:BB:CC:DD:EE:01".into(), enforce: false });
        assert!(a.contains("[access]\nenabled = true\nmode = \"block\"\nblock = [\"aa:bb:cc:dd:ee:01\"]"), "{a}");
        assert!(a.starts_with("# firewall\n"), "comments kept");
        let a2 = fw_after(&a, Change::AccessAdd { list: AccessList::Block, mac: "aa:bb:cc:dd:ee:02".into(), enforce: false });
        assert!(a2.contains("block = [\"aa:bb:cc:dd:ee:01\", \"aa:bb:cc:dd:ee:02\"]"), "{a2}");
        assert!(p(&a2, RD, Change::AccessAdd { list: AccessList::Block, mac: "aa:bb:cc:dd:ee:02".into(), enforce: false }).unwrap_err().contains("already"));
        let r = fw_after(&a2, Change::AccessRemove { list: AccessList::Block, mac: "aa:bb:cc:dd:ee:01".into() });
        assert!(r.contains("block = [\"aa:bb:cc:dd:ee:02\"]"), "{r}");
        assert!(p(&r, RD, Change::AccessRemove { list: AccessList::Block, mac: "aa:bb:cc:dd:ee:09".into() }).unwrap_err().contains("not on"));
        // an allow entry on a fresh file is kept, not enforced
        let al = fw_after(FW, Change::AccessAdd { list: AccessList::Allow, mac: "02:00:00:00:00:01".into(), enforce: false });
        assert!(al.contains("enabled = false\nmode = \"allow\"\nallow = [\"02:00:00:00:00:01\"]"), "{al}");
        // allow mode needs a list, and its last entry cannot go while it is on
        assert!(p(FW, RD, Change::AccessMode { enabled: true, mode: AccessList::Allow }).unwrap_err().contains("allow list is empty"));
        let on = fw_after(&al, Change::AccessMode { enabled: true, mode: AccessList::Allow });
        assert!(on.contains("enabled = true\nmode = \"allow\""), "{on}");
        assert!(p(&on, RD, Change::AccessRemove { list: AccessList::Allow, mac: "02:00:00:00:00:01".into() }).unwrap_err().contains("last device"));
        assert!(p(&on, RD, Change::AccessMode { enabled: true, mode: AccessList::Allow }).unwrap_err().contains("already in force"));
        let off = fw_after(&on, Change::AccessMode { enabled: false, mode: AccessList::Allow });
        assert!(off.contains("enabled = false") && off.contains("allow = [\"02:00:00:00:00:01\"]"), "off keeps the lists: {off}");
        assert!(p(FW, RD, Change::AccessMode { enabled: false, mode: AccessList::Block }).unwrap_err().contains("already off"));
        assert!(p(FW, RD, Change::AccessAdd { list: AccessList::Block, mac: "01:00:5e:00:00:01".into(), enforce: false }).is_err());
        // the Devices page's Block switches the block list on; refused while the allow list is in force
        let e = fw_after(&off, Change::AccessAdd { list: AccessList::Block, mac: "02:00:00:00:00:07".into(), enforce: true });
        assert!(e.contains("enabled = true\nmode = \"block\"") && e.contains("\"02:00:00:00:00:07\""), "{e}");
        assert!(p(&on, RD, Change::AccessAdd { list: AccessList::Block, mac: "02:00:00:00:00:07".into(), enforce: true }).unwrap_err().contains("allow list is in force"));
        // already listed but off: Block only switches it on
        let listed = fw_after(&a2, Change::AccessMode { enabled: false, mode: AccessList::Block });
        let again = fw_after(&listed, Change::AccessAdd { list: AccessList::Block, mac: "02:00:00:00:00:a1".replace("a1", "02").replace("02:00:00:00:00:02", "aa:bb:cc:dd:ee:02"), enforce: true });
        assert!(again.contains("enabled = true") && again.matches("aa:bb:cc:dd:ee:02").count() == 1, "{again}");
        // routerd is never touched by access control
        assert_eq!(p(FW, RD, Change::AccessAdd { list: AccessList::Block, mac: "02:00:00:00:00:05".into(), enforce: false }).unwrap().routerd, None);
    }

    fn ws(days: &[&str], from: &str, to: &str) -> WindowSpec {
        WindowSpec { days: days.iter().map(|s| s.to_string()).collect(), from: from.into(), to: to.into() }
    }

    #[test]
    fn profiles_schedule_pause_filter() {
        let a = fw_after(FW, Change::ProfileAdd { name: "kids".into() });
        assert!(a.contains("[[profile]]\nname = \"kids\"\nmacs = []"), "{a}");
        assert!(p(&a, RD, Change::ProfileAdd { name: "Kids".into() }).unwrap_err().contains("exists"));
        assert!(p(&a, RD, Change::ProfileAdd { name: "bad name".into() }).is_err());
        let a = fw_after(&a, Change::ProfileDevice { name: "kids".into(), mac: "02:00:00:00:00:10".into(), add: true });
        assert!(a.contains("macs = [\"02:00:00:00:00:10\"]"), "{a}");
        let b = fw_after(&a, Change::ProfileAdd { name: "teens".into() });
        assert!(p(&b, RD, Change::ProfileDevice { name: "teens".into(), mac: "02:00:00:00:00:10".into(), add: true }).unwrap_err().contains("already in profile kids"));
        assert!(p(&b, RD, Change::ProfileDevice { name: "nobody".into(), mac: "02:00:00:00:00:11".into(), add: true }).unwrap_err().contains("no profile"));
        // the schedule: nested [[profile.allow]] tables, the page's 24:00 kept
        let s = fw_after(&b, Change::ProfileSchedule { name: "kids".into(), windows: vec![ws(&["mon", "tue", "wed", "thu", "fri"], "07:00", "21:00"), ws(&["sat", "sun"], "09:00", "24:00")] });
        assert!(s.contains("[[profile.allow]]\ndays = [\"mon\", \"tue\", \"wed\", \"thu\", \"fri\"]\nfrom = \"07:00\"\nto = \"21:00\""), "{s}");
        assert!(s.contains("to = \"24:00\""), "{s}");
        let parsed = profiles(&edit::parse_doc(&s).unwrap(), None);
        assert_eq!(parsed[0].windows.len(), 2);
        assert!(p(&s, RD, Change::ProfileSchedule { name: "kids".into(), windows: vec![ws(&["mon"], "08:00", "08:00")] }).is_err());
        let none = fw_after(&s, Change::ProfileSchedule { name: "kids".into(), windows: vec![] });
        assert!(!none.contains("profile.allow"), "{none}");
        // pause and resume
        let pz = fw_after(&s, Change::ProfilePause { name: "kids".into(), paused: false, until: Some(1_797_291_000) });
        assert!(pz.contains("paused = false\npaused_until = 1797291000"), "{pz}");
        let res = fw_after(&pz, Change::ProfilePause { name: "kids".into(), paused: false, until: None });
        assert!(!res.contains("paused_until") && res.contains("paused = false"), "{res}");
        // the content filter lives in routerd, with the profile's devices
        let f = p(&s, RD, Change::ProfileFilter { name: "kids".into(), categories: vec!["adult".into()], block: vec!["TikTok.com".into()], allow: vec![], safesearch: true }).unwrap();
        assert!(f.firewall.is_none());
        let rd = f.routerd.unwrap();
        assert!(rd.contains("[[dns.profile]]\nname = \"kids\"\nmacs = [\"02:00:00:00:00:10\"]\ncategories = [\"adult\"]\nblock = [\"tiktok.com\"]\nallow = []\nsafesearch = true"), "{rd}");
        assert!(rd.starts_with("# routerd\n"));
        let ps = profiles(&edit::parse_doc(&s).unwrap(), Some(&edit::parse_doc(&rd).unwrap()));
        assert!(ps[0].filter.as_ref().is_some_and(|f| f.safesearch && f.categories == ["adult"]));
        assert!(p(&s, RD, Change::ProfileFilter { name: "kids".into(), categories: vec!["../etc".into()], block: vec![], allow: vec![], safesearch: false }).unwrap_err().contains("not a category"));
        // a device added later reaches routerd's profile too; removing the profile removes both
        let both = p(&s, &rd, Change::ProfileDevice { name: "kids".into(), mac: "02:00:00:00:00:12".into(), add: true }).unwrap();
        assert!(both.routerd.as_ref().unwrap().contains("macs = [\"02:00:00:00:00:10\", \"02:00:00:00:00:12\"]"), "{both:?}");
        let gone = p(&s, &rd, Change::ProfileRemove { name: "kids".into() }).unwrap();
        assert!(!gone.firewall.unwrap().contains("name = \"kids\"") && !gone.routerd.unwrap().contains("dns.profile"));
        // without a filter, routerd's file is left alone
        assert!(p(&s, RD, Change::ProfileDevice { name: "kids".into(), mac: "02:00:00:00:00:13".into(), add: true }).unwrap().routerd.is_none());
        let off = p(&s, &rd, Change::ProfileFilter { name: "kids".into(), categories: vec![], block: vec![], allow: vec![], safesearch: false }).unwrap();
        assert!(!off.routerd.unwrap().contains("dns.profile"));
    }

    #[test]
    fn blocked_why() {
        let k = rtime::Tz::fixed("Asia/Kolkata", 19_800);
        // Monday 2026-12-14 18:00 UTC = 23:30 IST
        let now = 1_797_271_200;
        let mut pc = ProfileConf { name: "k".into(), macs: vec!["02:00:00:00:00:01".into()], windows: vec![rtime::Window::parse(&["mon"], "07:00", "21:00").unwrap()], ..Default::default() };
        assert_eq!(pc.blocked_why(&k, now).as_deref(), Some("outside its allowed time; allowed again 2026-12-21 07:00"), "next Monday is more than 6 days away: the date");
        pc.windows = vec![rtime::Window::parse(&["weekdays"], "07:00", "21:00").unwrap()];
        assert_eq!(pc.blocked_why(&k, now).as_deref(), Some("outside its allowed time; allowed again Tue 07:00"));
        pc.paused_until = Some(now + 600);
        assert_eq!(pc.blocked_why(&k, now).as_deref(), Some("paused until 23:40"));
        pc.paused = true;
        assert_eq!(pc.blocked_why(&k, now).as_deref(), Some("paused"));
        let free = ProfileConf { windows: vec![rtime::Window::parse(&["all"], "00:00", "24:00").unwrap()], ..pc.clone() };
        assert_eq!(ProfileConf { paused: false, paused_until: None, ..free }.blocked_why(&k, now), None);
    }

    #[test]
    fn ipmac_and_dmz() {
        let a = fw_after(FW, Change::IpMacAdd { ip: "10.42.0.50".into(), mac: "02:00:00:00:00:50".into(), name: Some("nas".into()) });
        assert!(a.contains("[[ipmac]]\nip = \"10.42.0.50\"\nmac = \"02:00:00:00:00:50\"\nname = \"nas\""), "{a}");
        assert!(p(&a, RD, Change::IpMacAdd { ip: "10.42.0.50".into(), mac: "02:00:00:00:00:51".into(), name: None }).unwrap_err().contains("already bound"));
        assert!(p(&a, RD, Change::IpMacAdd { ip: "10.42.0.51".into(), mac: "02:00:00:00:00:50".into(), name: None }).unwrap_err().contains("already bound to"));
        assert!(p(FW, RD, Change::IpMacAdd { ip: "10.55.0.5".into(), mac: "02:00:00:00:00:50".into(), name: None }).is_err());
        let i = fw_after(&a, Change::IpMacImport { pairs: vec![IpMacSpec { ip: "10.42.0.105".into(), mac: "02:00:00:00:00:a5".into(), name: Some("phone".into()) }, IpMacSpec { ip: "10.43.0.120".into(), mac: "02:00:00:00:00:b0".into(), name: Some("bad name!".into()) }] });
        assert_eq!(ipmac(&edit::parse_doc(&i).unwrap()).len(), 3);
        assert!(i.contains("ip = \"10.43.0.120\"\nmac = \"02:00:00:00:00:b0\"\n") && !i.contains("bad name"), "an unusable name is dropped: {i}");
        let r = fw_after(&i, Change::IpMacRemove { ip: "10.42.0.50".into() });
        assert!(!r.contains("10.42.0.50"));
        // DMZ: a main-network host; off keeps it
        let d = fw_after(FW, Change::Dmz { enabled: true, host: "10.42.0.60".into() });
        assert!(d.contains("[dmz]\nenabled = true\nhost = \"10.42.0.60\""), "{d}");
        assert!(p(&d, RD, Change::Dmz { enabled: true, host: "10.42.0.60".into() }).unwrap_err().contains("already"));
        let off = fw_after(&d, Change::Dmz { enabled: false, host: String::new() });
        assert!(off.contains("enabled = false\nhost = \"10.42.0.60\""), "{off}");
        assert!(p(FW, RD, Change::Dmz { enabled: true, host: "10.43.0.5".into() }).unwrap_err().contains("main network"));
        assert!(p(FW, RD, Change::Dmz { enabled: true, host: String::new() }).unwrap_err().contains("choose"));
    }

    #[test]
    fn reservations() {
        let a = p(FW, RD, Change::StaticAdd { mac: "AA:BB:CC:DD:EE:03".into(), ip: "10.42.0.50".into(), name: Some("NAS".into()) }).unwrap();
        assert!(a.firewall.is_none());
        let rd = a.routerd.unwrap();
        assert!(rd.contains("[[dhcp.static]]\nmac = \"aa:bb:cc:dd:ee:03\"\nip = \"10.42.0.50\"\nname = \"nas\""), "{rd}");
        let in_pool = p(FW, &rd, Change::StaticAdd { mac: "02:00:00:00:00:04".into(), ip: "10.42.0.150".into(), name: None }).unwrap().routerd.unwrap();
        assert_eq!(statics(&edit::parse_doc(&in_pool).unwrap()).len(), 2, "inside the pool is fine (routerd skips it)");
        for (c, want) in [
            (Change::StaticAdd { mac: "02:00:00:00:00:09".into(), ip: "10.42.0.50".into(), name: None }, "already reserved"),
            (Change::StaticAdd { mac: "aa:bb:cc:dd:ee:03".into(), ip: "10.42.0.51".into(), name: None }, "already has"),
            (Change::StaticAdd { mac: "02:00:00:00:00:09".into(), ip: "10.42.0.1".into(), name: None }, "router itself"),
            (Change::StaticAdd { mac: "02:00:00:00:00:09".into(), ip: "10.43.0.5".into(), name: None }, "not a host address"),
            (Change::StaticAdd { mac: "02:00:00:00:00:09".into(), ip: "10.42.0.52".into(), name: Some("nas".into()) }, "already used"),
            (Change::StaticAdd { mac: "02:00:00:00:00:09".into(), ip: "10.42.0.52".into(), name: Some("router".into()) }, "router's own name"),
            (Change::StaticAdd { mac: "02:00:00:00:00:09".into(), ip: "10.42.0.52".into(), name: Some("a b".into()) }, "names are"),
            (Change::StaticRemove { mac: "02:00:00:00:00:09".into() }, "no reservation"),
        ] {
            assert!(p(FW, &rd, c).unwrap_err().contains(want), "{want}");
        }
        let gone = p(FW, &rd, Change::StaticRemove { mac: "AA:BB:CC:DD:EE:03".into() }).unwrap().routerd.unwrap();
        assert!(!gone.contains("dhcp.static"), "{gone}");
    }

    #[test]
    fn static_routes() {
        let a = p(FW, RD, Change::RouteAdd { dest: "192.168.50.0/24".into(), gateway: "10.42.0.20".into(), lan: None, metric: Some(50) }).unwrap().routerd.unwrap();
        assert!(a.contains("[[route]]\ndest = \"192.168.50.0/24\"\ngateway = \"10.42.0.20\"\nmetric = 50"), "{a}");
        let v6 = p(FW, &a, Change::RouteAdd { dest: "fd00:50::/64".into(), gateway: "fe80::1".into(), lan: Some("lan".into()), metric: None }).unwrap().routerd.unwrap();
        assert_eq!(routes(&edit::parse_doc(&v6).unwrap()).len(), 2);
        for (d, g, l, want) in [
            ("192.168.50.0/24", "10.42.0.21", None, "already a route"),
            ("192.168.50.1/24", "10.42.0.20", None, "host part"),
            ("0.0.0.0/0", "10.42.0.20", None, "default route"),
            ("10.42.0.0/25", "10.42.0.20", None, "overlaps"),
            ("10.0.0.0/8", "10.42.0.20", None, "overlaps"),
            ("192.168.60.0/24", "10.42.0.1", None, "another device"),
            ("192.168.60.0/24", "10.43.0.20", None, "another device"),
            ("192.168.60.0/24", "fe80::1", None, "same IP version"),
            ("fd00:60::/64", "fe80::1", None, "link-local"),
            ("fd00:60::/64", "fe80::1", Some("wan"), "lan or guest"),
            ("192.168.60.0", "10.42.0.20", None, "prefix length"),
        ] {
            let e = p(FW, &a, Change::RouteAdd { dest: d.into(), gateway: g.into(), lan: l.map(str::to_string), metric: None }).unwrap_err();
            assert!(e.contains(want), "{d} via {g}: {e}");
        }
        assert!(p(FW, &a, Change::RouteAdd { dest: "192.168.70.0/24".into(), gateway: "10.42.0.20".into(), lan: None, metric: Some(70_000) }).unwrap_err().contains("metric"));
        let gone = p(FW, &v6, Change::RouteRemove { dest: "192.168.50.0/24".into() }).unwrap().routerd.unwrap();
        assert!(!gone.contains("192.168.50.0") && gone.contains("fd00:50::/64"));
    }

    #[test]
    fn missing_files() {
        assert!(plan(None, Some(RD), &Change::AccessAdd { list: AccessList::Block, mac: "02:00:00:00:00:01".into(), enforce: false }).unwrap_err().contains("not installed"));
        assert!(plan(Some(FW), None, &Change::StaticAdd { mac: "02:00:00:00:00:01".into(), ip: "10.42.0.9".into(), name: None }).unwrap_err().contains("not installed"));
        // a profile change without routerd still works (no filter to keep in step)
        let a = fw_after(FW, Change::ProfileAdd { name: "k".into() });
        assert!(plan(Some(&a), None, &Change::ProfileDevice { name: "k".into(), mac: "02:00:00:00:00:01".into(), add: true }).unwrap().firewall.is_some());
    }
}
