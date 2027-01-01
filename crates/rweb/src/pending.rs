//! Change requests from the (unprivileged) web page to the (root) `rweb apply`.
//!
//! rweb writes `<state>/tmp/<id>.json` and renames it into `<state>/pending/`; the path unit starts
//! rweb-apply.service, which handles each request and writes `<state>/results/<id>.json`.
//! The state directory belongs to rweb's user, so `rweb apply` treats everything in it as untrusted:
//! fixed sub-directory names that must not be symlinks, strict file names, lstat/fstat checks, size
//! limits, create-new + rename for its own writes (never writing through a planted symlink).

use serde::{Deserialize, Serialize};
use std::fmt;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

pub const MAX_REQUEST_BYTES: u64 = 256 * 1024;
pub const KEEP_RESULTS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Target {
    Ap,
    Routerd,
    Wand,
    Firewall,
    /// /etc/rustino/botd.toml: only `[telegram] allowed_chat_ids` (queued as TelegramChat).
    Botd,
    /// /etc/rustino/alertd.toml: only `chat_id` (queued as AlertChat).
    Alertd,
    /// /etc/rustino/sqm.toml: `enabled`, `download_kbit`, `upload_kbit`.
    Sqm,
    /// /etc/rustino/upnp.toml: `enabled` (queued as Upnp, with firewall.toml's `[upnp] enabled`).
    Upnp,
    /// /etc/rustino/led.toml: `brightness`, `[night]` (ledd).
    Led,
    /// /etc/rustino/wireguard.toml: only `[client]` (queued as VpnClient; wgd reloads).
    Wireguard,
    /// /etc/rustino/ddns.toml (ddnsd): the Dynamic DNS page's keys (queued as Ddns).
    Ddns,
}

impl Target {
    pub fn label(self) -> &'static str {
        match self {
            Target::Ap => "Wi-Fi (apd)",
            Target::Routerd => "DHCP/DNS (routerd)",
            Target::Wand => "WAN (wand)",
            Target::Firewall => "firewall (rfw)",
            Target::Botd => "Telegram bot (botd)",
            Target::Alertd => "temperature alerts (alertd)",
            Target::Sqm => "smart queue management (sqmd)",
            Target::Upnp => "UPnP port mapping (upnpd)",
            Target::Led => "LED matrix (ledd)",
            Target::Wireguard => "VPN (wgd)",
            Target::Ddns => "dynamic DNS (ddnsd)",
        }
    }
}

/// Allow or remove one chat in botd's `[telegram] allowed_chat_ids`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChatOp {
    Allow,
    Remove,
}

/// Access control's two lists (rfw `[access] block` / `allow`); the mode says which is enforced.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AccessList {
    #[default]
    Block,
    Allow,
}

impl AccessList {
    pub fn key(self) -> &'static str {
        match self {
            AccessList::Block => "block",
            AccessList::Allow => "allow",
        }
    }
}

/// One allowed-time window of a parental-control profile, as the page sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowSpec {
    pub days: Vec<String>,
    pub from: String,
    pub to: String,
}

/// One IP-MAC binding to import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IpMacSpec {
    pub ip: String,
    pub mac: String,
    pub name: Option<String>,
}

/// A device-policy or LAN-table change (policy.rs): `rweb apply` edits the current
/// firewall.toml / routerd.toml itself, so queued clicks never undo each other.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "kebab-case")]
pub enum Change {
    /// `enforce` (the Devices page's Block): also switch the block list on (refused while the
    /// allow list is in force).
    AccessAdd {
        list: AccessList,
        mac: String,
        #[serde(default)]
        enforce: bool,
    },
    AccessRemove { list: AccessList, mac: String },
    AccessMode { enabled: bool, mode: AccessList },
    ProfileAdd { name: String },
    ProfileRemove { name: String },
    ProfileDevice { name: String, mac: String, add: bool },
    ProfileSchedule { name: String, windows: Vec<WindowSpec> },
    ProfilePause { name: String, paused: bool, until: Option<i64> },
    ProfileFilter { name: String, categories: Vec<String>, block: Vec<String>, allow: Vec<String>, safesearch: bool },
    IpMacAdd { ip: String, mac: String, name: Option<String> },
    IpMacImport { pairs: Vec<IpMacSpec> },
    IpMacRemove { ip: String },
    Dmz { enabled: bool, host: String },
    /// Server access (firewall.toml `[server]`): who may reach the upstream server.
    /// `enforce` (the Devices page): also switch the limit on, so that only listed devices get through.
    ServerAdd {
        mac: String,
        #[serde(default)]
        enforce: bool,
    },
    ServerRemove { mac: String },
    ServerMode { enabled: bool },
    ServerHosts { hosts: Vec<String> },
    /// Berserk mode until this unix time (firewall.toml `[berserk] until`); None = stop now.
    /// routerd's strict lists follow when the firewall change is confirmed.
    Berserk { until: Option<i64> },
    StaticAdd { mac: String, ip: String, name: Option<String> },
    StaticRemove { mac: String },
    RouteAdd { dest: String, gateway: String, lan: Option<String>, metric: Option<u32> },
    RouteRemove { dest: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PskWhich {
    Lan,
    Guest,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Request {
    Config { target: Target, content: String },
    Psk { which: PskWhich, psk: String },
    /// `boot_id`: the kernel's boot id when the admin asked (`/proc/sys/kernel/random/boot_id`).
    /// `rweb apply` refuses a reboot or power-off queued in an earlier boot, so a request that
    /// somehow survives can never restart the router again and again. Absent in requests queued by
    /// older versions (then it is not checked).
    Reboot {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        boot_id: Option<String>,
    },
    /// Shut the router down (`systemctl poweroff`). The UNO Q stays powered from USB: it starts
    /// again by itself unless its cable is pulled while the infinity symbol plays.
    PowerOff {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        boot_id: Option<String>,
    },
    FirewallConfirm,
    /// `rweb apply` edits the current botd.toml itself (so two queued clicks never undo each
    /// other), checks it with `botd --check-config` and restarts botd.
    TelegramChat { op: ChatOp, chat_id: i64 },
    /// The chat that gets alertd's temperature alerts (alertd.toml `chat_id`); restarts alertd.
    AlertChat { chat_id: i64 },
    /// UPnP on/off: `rweb apply` edits the current upnp.toml (`enabled`) and firewall.toml
    /// (`[upnp] enabled`, through rfw's rollback), then starts or stops upnpd.
    Upnp { enabled: bool },
    /// Check a staged backup (`<state>/restore/<id>.json`, this request's own id) with every
    /// daemon's checker in a temporary directory; changes nothing.
    RestoreCheck,
    /// Restore the staged backup `staged`: checked again, then installed all or nothing (with
    /// `.prev` copies), services restarted. `rweb apply` checks the admin password itself.
    Restore { staged: String, password: String },
    /// A backup with the secrets (root reads them), written to `<state>/backups/<id>.json` for one
    /// download. `rweb apply` checks the admin password itself.
    Backup { password: String },
    /// Access control, parental controls, IP-MAC binding, DMZ, address reservation, static routes.
    Policy { change: Change },
    /// Load the installed firewall.toml again through rfw's rollback (after a change whose Confirm
    /// never came: rfw rolled it back, the file still has it).
    FirewallReapply,
    /// `timedatectl set-timezone ZONE` (a name from the zone database), then a firewall re-apply
    /// when parental-control times depend on it.
    TimeZone { zone: String },
    /// The scheduled reboot: rweb-reboot.timer on these weekdays at HH:MM (local); `at` None = off.
    RebootSchedule { days: Vec<String>, at: Option<String> },
    /// A new admin password: `rweb apply` checks `current` against rweb.passwd itself and installs
    /// `new_hash` (argon2id, made by the page: the new password never reaches a file), then
    /// restarts rweb.
    AdminPassword { current: String, new_hash: String },
    /// rweb.toml `session_idle_s` (the only key the page changes there), then rweb restarts.
    SessionTimeout { idle_s: u64 },
    /// The VPN client (wgd `[client]`, the vpnc firewall zone, the key files): `rweb apply`
    /// edits the current wireguard.toml and firewall.toml itself (vpnc.rs). Keys are redacted in
    /// Debug.
    VpnClient { change: crate::vpnc::VpnChange },
    /// Dynamic DNS (ddns.rs): `rweb apply` edits the current ddns.toml, writes the secret
    /// (0600) and starts, restarts, stops or reloads ("update now") ddnsd. The secret is redacted
    /// in Debug.
    Ddns { change: crate::ddns::DdnsChange },
}

/// Never print a passphrase, not even in a debug log.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Request::Config { target, content } => write!(f, "Config({target:?}, {} bytes)", content.len()),
            Request::Psk { which, .. } => write!(f, "Psk({which:?}, <redacted>)"),
            Request::Reboot { boot_id } => write!(f, "Reboot(boot {boot_id:?})"),
            Request::PowerOff { boot_id } => write!(f, "PowerOff(boot {boot_id:?})"),
            Request::FirewallConfirm => write!(f, "FirewallConfirm"),
            Request::TelegramChat { op, chat_id } => write!(f, "TelegramChat({op:?}, {chat_id})"),
            Request::AlertChat { chat_id } => write!(f, "AlertChat({chat_id})"),
            Request::Upnp { enabled } => write!(f, "Upnp({enabled})"),
            Request::RestoreCheck => write!(f, "RestoreCheck"),
            Request::Restore { staged, .. } => write!(f, "Restore({staged}, <password redacted>)"),
            Request::Backup { .. } => write!(f, "Backup(<password redacted>)"),
            Request::Policy { change } => write!(f, "Policy({change:?})"),
            Request::FirewallReapply => write!(f, "FirewallReapply"),
            Request::TimeZone { zone } => write!(f, "TimeZone({zone})"),
            Request::RebootSchedule { days, at } => write!(f, "RebootSchedule({days:?}, {at:?})"),
            Request::AdminPassword { .. } => write!(f, "AdminPassword(<redacted>)"),
            Request::SessionTimeout { idle_s } => write!(f, "SessionTimeout({idle_s})"),
            Request::VpnClient { change } => write!(f, "VpnClient({change:?})"),
            Request::Ddns { change } => write!(f, "Ddns({change:?})"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    pub version: u32,
    pub id: String,
    pub created: u64,
    /// What the admin did, for the Changes list ("SSID set to ...").
    pub summary: String,
    #[serde(flatten)]
    pub request: Request,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ResultRec {
    pub version: u32,
    pub id: String,
    pub summary: String,
    pub ok: bool,
    pub message: String,
    pub finished: u64,
    /// A firewall change waiting for Confirm: rolls back at this time (unix s).
    #[serde(default)]
    pub rollback_deadline: Option<u64>,
}

pub fn new_id(now: u64) -> String {
    let mut b = [0u8; 4];
    getrandom::fill(&mut b).expect("OS random number generator failed");
    format!("{now:012}-{}", b.iter().map(|x| format!("{x:02x}")).collect::<String>())
}

/// `000001797178177-0a1b2c3d.json`: the only names `rweb apply` looks at.
pub fn valid_id(id: &str) -> bool {
    let Some((t, r)) = id.split_once('-') else { return false };
    t.len() == 12 && t.bytes().all(|b| b.is_ascii_digit()) && r.len() == 8 && r.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn dirs(state: &Path) -> (PathBuf, PathBuf, PathBuf) {
    (state.join("tmp"), state.join("pending"), state.join("results"))
}

/// Uploaded backups waiting to be checked or restored (`<id>.json`, 0600), and backups with the
/// secrets that `rweb apply` prepared for one download.
pub fn restore_dir(state: &Path) -> PathBuf {
    state.join("restore")
}

pub fn backups_dir(state: &Path) -> PathBuf {
    state.join("backups")
}

/// rweb side: create the sub-directories (0700, results 0755) if needed.
pub fn ensure_dirs(state: &Path) -> io::Result<()> {
    let (t, p, r) = dirs(state);
    for d in [t, p, r, restore_dir(state), backups_dir(state)] {
        if !d.exists() {
            fs::create_dir_all(&d)?;
        }
        fs::set_permissions(&d, fs::Permissions::from_mode(if d.ends_with("results") { 0o755 } else { 0o700 }))?;
    }
    Ok(())
}

/// rweb side: queue a request (the rename makes it appear in pending/ complete).
pub fn submit(state: &Path, env: &Envelope) -> io::Result<()> {
    let (tmp, pending, _) = dirs(state);
    let name = format!("{}.json", env.id);
    let t = tmp.join(&name);
    let text = serde_json::to_vec(env).map_err(io::Error::other)?;
    let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&t)?;
    f.write_all(&text)?;
    f.sync_all()?;
    fs::rename(&t, pending.join(name))
}

/// Requests still waiting (for the Changes page).
pub fn queued(state: &Path) -> Vec<String> {
    let (_, pending, _) = dirs(state);
    let mut v: Vec<String> = fs::read_dir(pending)
        .map(|d| {
            d.flatten()
                .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".json")).map(str::to_string))
                .filter(|id| valid_id(id))
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

/// Latest results first (for the Changes page and the firewall Confirm button).
pub fn results(state: &Path, limit: usize) -> Vec<ResultRec> {
    let (_, _, rdir) = dirs(state);
    let mut v: Vec<ResultRec> = fs::read_dir(rdir)
        .map(|d| {
            d.flatten()
                .filter(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".json")).is_some_and(valid_id))
                .filter_map(|e| read_limited(&e.path(), 64 * 1024).ok())
                .filter_map(|b| serde_json::from_slice(&b).ok())
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a: &ResultRec, b| b.id.cmp(&a.id));
    v.truncate(limit);
    v
}

/// The result of one request; None while `rweb apply` has not handled it.
pub fn result(state: &Path, id: &str) -> Option<ResultRec> {
    if !valid_id(id) {
        return None;
    }
    let (_, _, rdir) = dirs(state);
    serde_json::from_slice(&read_limited(&rdir.join(format!("{id}.json")), 64 * 1024).ok()?).ok()
}

fn read_limited(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let mut f = fs::File::open(path)?;
    let mut b = Vec::new();
    Read::by_ref(&mut f).take(max + 1).read_to_end(&mut b)?;
    if b.len() as u64 > max {
        return Err(io::Error::other("too large"));
    }
    Ok(b)
}

// ------------------------------------------------------------------ root-side safe file access

/// A real directory, not a symlink.
pub fn real_dir(p: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(p)?;
    if m.file_type().is_dir() {
        Ok(())
    } else {
        Err(io::Error::other(format!("{} is not a plain directory", p.display())))
    }
}

/// Read a regular file without following a symlink and without being swapped between the check
/// and the open (lstat and fstat must agree on device and inode), at most `max` bytes.
pub fn read_untrusted(path: &Path, max: u64) -> io::Result<Vec<u8>> {
    let before = fs::symlink_metadata(path)?;
    if !before.file_type().is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    if before.len() > max {
        return Err(io::Error::other("too large"));
    }
    let f = fs::File::open(path)?;
    let after = f.metadata()?;
    if (after.dev(), after.ino()) != (before.dev(), before.ino()) || !after.is_file() {
        return Err(io::Error::other("file changed while opening"));
    }
    let mut b = Vec::new();
    f.take(max + 1).read_to_end(&mut b)?;
    if b.len() as u64 > max {
        return Err(io::Error::other("too large"));
    }
    Ok(b)
}

/// Write `path` atomically: a fresh temp file in the same directory (create_new never follows or
/// reuses an existing name, including a planted symlink), fsync, then rename over the target.
pub fn write_atomic(path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
    write_atomic_owned(path, data, mode, None)
}

/// As write_atomic; `owner` (uid, gid) is set on the open temp file before it is renamed into
/// place (root writing a file for rweb's dynamic user into rweb's state directory).
pub fn write_atomic_owned(path: &Path, data: &[u8], mode: u32, owner: Option<(u32, u32)>) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| io::Error::other("no parent directory"))?;
    let base = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let mut r = [0u8; 6];
    getrandom::fill(&mut r).map_err(|e| io::Error::other(e.to_string()))?;
    let tmp = dir.join(format!(".{base}.rweb-{}", r.iter().map(|x| format!("{x:02x}")).collect::<String>()));
    let res = (|| {
        let mut f = fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
        f.set_permissions(fs::Permissions::from_mode(mode))?;
        if let Some((uid, gid)) = owner {
            std::os::unix::fs::fchown(&f, Some(uid), Some(gid))?;
        }
        f.write_all(data)?;
        f.sync_all()?;
        fs::rename(&tmp, path)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rweb-pending-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn ids() {
        let id = new_id(1_797_178_177);
        assert!(valid_id(&id), "{id}");
        for bad in ["", "1-2", "000001797178177-0A1B2C3D", "../../etc/passwd", "000001797178177-0a1b2c3d.json", "x00001797178-0a1b2c3d"] {
            assert!(!valid_id(bad), "{bad}");
        }
    }

    #[test]
    fn psk_never_in_debug() {
        let r = Request::Psk { which: PskWhich::Lan, psk: "supersecret99".into() };
        assert!(!format!("{r:?}").contains("supersecret"));
        let e = Envelope { version: 1, id: new_id(1), created: 1, summary: "s".into(), request: r };
        assert!(!format!("{e:?}").contains("supersecret"));
    }

    #[test]
    fn passwords_never_in_debug_and_new_requests_on_the_wire() {
        for r in [
            Request::Restore { staged: "000000000001-00000000".into(), password: "hunter2-secret".into() },
            Request::Backup { password: "hunter2-secret".into() },
            Request::AdminPassword { current: "hunter2-secret".into(), new_hash: "$argon2id$hunter2".into() },
        ] {
            assert!(!format!("{r:?}").contains("hunter2"), "{r:?}");
            let e = Envelope { version: 1, id: new_id(1), created: 1, summary: "s".into(), request: r };
            assert!(!format!("{e:?}").contains("hunter2"));
            assert_eq!(serde_json::from_slice::<Envelope>(&serde_json::to_vec(&e).unwrap()).unwrap(), e);
        }
        let u: Envelope = serde_json::from_str(r#"{"version":1,"id":"000000000005-0a0b0c0d","created":5,"summary":"s","kind":"upnp","enabled":true}"#).unwrap();
        assert_eq!(u.request, Request::Upnp { enabled: true });
        let c: Envelope = serde_json::from_str(r#"{"version":1,"id":"000000000005-0a0b0c0d","created":5,"summary":"s","kind":"restore-check"}"#).unwrap();
        assert_eq!(c.request, Request::RestoreCheck);
        let t = serde_json::to_value(Envelope { version: 1, id: "000000000005-0a0b0c0d".into(), created: 5, summary: "s".into(), request: Request::Config { target: Target::Sqm, content: String::new() } }).unwrap();
        assert_eq!(t["target"], "sqm");
    }

    #[test]
    fn policy_requests_on_the_wire() {
        let e = Envelope { version: 1, id: "000000000005-0a0b0c0d".into(), created: 5, summary: "s".into(), request: Request::Policy { change: Change::AccessAdd { list: AccessList::Block, mac: "02:00:00:00:00:01".into(), enforce: false } } };
        let j = serde_json::to_value(&e).unwrap();
        assert_eq!((j["kind"].as_str(), j["change"]["op"].as_str(), j["change"]["list"].as_str()), (Some("policy"), Some("access-add"), Some("block")));
        assert_eq!(serde_json::from_value::<Envelope>(j).unwrap(), e);
        let s: Envelope = serde_json::from_str(r#"{"version":1,"id":"000000000005-0a0b0c0d","created":5,"summary":"s","kind":"policy","change":{"op":"profile-schedule","name":"kids","windows":[{"days":["mon"],"from":"07:00","to":"21:00"}]}}"#).unwrap();
        assert!(matches!(s.request, Request::Policy { change: Change::ProfileSchedule { ref name, ref windows } } if name == "kids" && windows.len() == 1));
        assert!(serde_json::from_str::<Envelope>(r#"{"version":1,"id":"x","created":5,"summary":"s","kind":"policy","change":{"op":"rm-rf","path":"/"}}"#).is_err());
        assert!(serde_json::from_str::<Envelope>(r#"{"version":1,"id":"x","created":5,"summary":"s","kind":"policy","change":{"op":"access-add","list":"grey","mac":"x"}}"#).is_err());
    }

    #[test]
    fn telegram_requests_on_the_wire() {
        let e = Envelope { version: 1, id: "000000000005-0a0b0c0d".into(), created: 5, summary: "s".into(), request: Request::TelegramChat { op: ChatOp::Allow, chat_id: -1001234567890 } };
        let j = serde_json::to_value(&e).unwrap();
        assert_eq!((j["kind"].as_str(), j["op"].as_str(), j["chat_id"].as_i64()), (Some("telegram-chat"), Some("allow"), Some(-1001234567890)));
        assert_eq!(serde_json::from_value::<Envelope>(j).unwrap(), e);
        let a: Envelope = serde_json::from_str(r#"{"version":1,"id":"000000000005-0a0b0c0d","created":5,"summary":"s","kind":"alert-chat","chat_id":42}"#).unwrap();
        assert_eq!(a.request, Request::AlertChat { chat_id: 42 });
        assert!(serde_json::from_str::<Envelope>(r#"{"version":1,"id":"x","created":5,"summary":"s","kind":"telegram-chat","op":"own","chat_id":1}"#).is_err());
        assert!(serde_json::from_str::<Envelope>(r#"{"version":1,"id":"x","created":5,"summary":"s","kind":"alert-chat","chat_id":"1"}"#).is_err());
    }

    #[test]
    fn submit_and_results_roundtrip() {
        let d = tmpdir("rt");
        ensure_dirs(&d).unwrap();
        let e = Envelope {
            version: 1,
            id: new_id(5),
            created: 5,
            summary: "Reboot".into(),
            request: Request::Reboot { boot_id: Some("b".into()) },
        };
        submit(&d, &e).unwrap();
        assert_eq!(queued(&d), vec![e.id.clone()]);
        let text = fs::read(d.join("pending").join(format!("{}.json", e.id))).unwrap();
        let back: Envelope = serde_json::from_slice(&text).unwrap();
        assert_eq!(back, e);
        let r = ResultRec { version: 1, id: e.id.clone(), summary: "Reboot".into(), ok: true, message: "ok".into(), finished: 6, rollback_deadline: None };
        write_atomic(&d.join("results").join(format!("{}.json", e.id)), &serde_json::to_vec(&r).unwrap(), 0o644).unwrap();
        assert_eq!(results(&d, 10), vec![r]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn untrusted_reads_refuse_symlinks_and_big_files() {
        let d = tmpdir("untrusted");
        fs::write(d.join("secret"), "root only").unwrap();
        std::os::unix::fs::symlink(d.join("secret"), d.join("link.json")).unwrap();
        assert!(read_untrusted(&d.join("link.json"), 1024).is_err());
        fs::write(d.join("big.json"), vec![b'x'; 2048]).unwrap();
        assert!(read_untrusted(&d.join("big.json"), 1024).is_err());
        fs::write(d.join("ok.json"), "{}").unwrap();
        assert_eq!(read_untrusted(&d.join("ok.json"), 1024).unwrap(), b"{}");
        std::os::unix::fs::symlink(&d, d.join("dirlink")).unwrap();
        assert!(real_dir(&d.join("dirlink")).is_err());
        assert!(real_dir(&d).is_ok());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn atomic_write_replaces_a_planted_symlink_instead_of_following_it() {
        let d = tmpdir("plant");
        fs::write(d.join("victim"), "untouched").unwrap();
        std::os::unix::fs::symlink(d.join("victim"), d.join("result.json")).unwrap();
        write_atomic(&d.join("result.json"), b"{\"ok\":true}", 0o644).unwrap();
        assert_eq!(fs::read_to_string(d.join("victim")).unwrap(), "untouched");
        assert!(fs::symlink_metadata(d.join("result.json")).unwrap().file_type().is_file());
        fs::remove_dir_all(&d).unwrap();
    }
}
