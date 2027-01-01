//! `rweb apply`: the privileged half (root, oneshot, started by rweb-apply.path). For each queued
//! request: check it again, run the owning daemon's checker on a candidate file, keep a backup,
//! install, and reload or restart. A firewall change goes through `rfw apply --confirm N`, so it
//! rolls back by itself unless the admin presses Confirm. Results go to results/<id>.json.
//!
//! All system access goes through `Sys`, so the whole state machine is tested without root.

use crate::config::Config;
use crate::edit;
use crate::guard;
use crate::pending::{self, Envelope, PskWhich, Request, ResultRec, Target};
#[cfg(test)]
use crate::pending::ChatOp;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub trait Sys {
    /// Run a program; (success, last part of stdout+stderr).
    fn run(&mut self, prog: &Path, args: &[&str]) -> (bool, String);
    /// Root-owned config files (trusted locations).
    fn read(&self, path: &Path) -> io::Result<Vec<u8>>;
    fn write(&mut self, path: &Path, data: &[u8], mode: u32) -> io::Result<()>;
    fn copy(&mut self, from: &Path, to: &Path) -> io::Result<()>;
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()>;
    fn remove(&mut self, path: &Path) -> io::Result<()>;

    // Backup and restore (restore.rs). The defaults use the real filesystem.
    fn exists(&self, path: &Path) -> bool {
        path.exists()
    }
    /// File names in a directory.
    fn list(&self, dir: &Path) -> io::Result<Vec<String>> {
        Ok(fs::read_dir(dir)?.flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).collect())
    }
    /// Permission bits of an existing file (None: it does not exist).
    fn mode(&self, path: &Path) -> Option<u32> {
        use std::os::unix::fs::PermissionsExt;
        fs::symlink_metadata(path).ok().filter(|m| m.is_file()).map(|m| m.permissions().mode() & 0o7777)
    }
    /// Owner of a directory (rweb's dynamic user for its state directory).
    fn owner(&self, path: &Path) -> io::Result<(u32, u32)> {
        use std::os::unix::fs::MetadataExt;
        let m = fs::metadata(path)?;
        Ok((m.uid(), m.gid()))
    }
    /// A file in rweb's (untrusted) state directory: no symlinks, no swaps, size-capped.
    fn read_untrusted(&self, path: &Path, max: u64) -> io::Result<Vec<u8>> {
        pending::read_untrusted(path, max)
    }
    /// A new private directory (0700); fails if the name exists.
    fn make_dir(&mut self, path: &Path) -> io::Result<()> {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(path)
    }
    fn remove_tree(&mut self, path: &Path) {
        let _ = fs::remove_dir_all(path);
    }
    /// Write for another owner (a backup for rweb's user, into rweb's state directory).
    fn write_owned(&mut self, path: &Path, data: &[u8], mode: u32, owner: (u32, u32)) -> io::Result<()> {
        pending::write_atomic_owned(path, data, mode, Some(owner))
    }
}

pub struct RealSys;


impl Sys for RealSys {
    fn run(&mut self, prog: &Path, args: &[&str]) -> (bool, String) {
        match std::process::Command::new(prog).args(args).stdin(std::process::Stdio::null()).output() {
            Ok(o) => {
                let mut s = String::from_utf8_lossy(&o.stdout).into_owned();
                s.push_str(&String::from_utf8_lossy(&o.stderr));
                (o.status.success(), tail(&s))
            }
            Err(e) => (false, format!("{}: {e}", prog.display())),
        }
    }
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        fs::read(path)
    }
    fn write(&mut self, path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
        pending::write_atomic(path, data, mode)
    }
    fn copy(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        let data = fs::read(from)?;
        let mode = {
            use std::os::unix::fs::PermissionsExt;
            fs::metadata(from)?.permissions().mode() & 0o777
        };
        pending::write_atomic(to, &data, mode)
    }
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        fs::rename(from, to)
    }
    fn remove(&mut self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }
}

/// Last 600 characters, control characters other than newline dropped.
fn tail(s: &str) -> String {
    let clean: String = s.chars().filter(|c| *c == '\n' || !c.is_control()).collect();
    let clean = clean.trim();
    let n = clean.chars().count();
    if n > 600 { format!("...{}", clean.chars().skip(n - 600).collect::<String>()) } else { clean.to_string() }
}

pub(crate) fn with_suffix(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

pub struct Outcome {
    pub result: ResultRec,
    /// Run after the request is forgotten: `systemctl reboot` or `systemctl poweroff`.
    pub power_after: Option<Power>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Power {
    Reboot,
    PowerOff,
}

impl Power {
    fn verb(self) -> &'static str {
        match self {
            Power::Reboot => "reboot",
            Power::PowerOff => "poweroff",
        }
    }
}

/// The kernel's id of this boot (a fresh UUID at every start).
pub const BOOT_ID: &str = "/proc/sys/kernel/random/boot_id";

/// A reboot or power-off queued in an earlier boot is refused (see `Request::Reboot`).
fn same_boot(sys: &dyn Sys, queued: Option<&str>) -> Result<(), String> {
    let (Some(q), Ok(now)) = (queued, sys.read(Path::new(BOOT_ID))) else {
        return Ok(());
    };
    if String::from_utf8_lossy(&now).trim() == q.trim() {
        Ok(())
    } else {
        Err("asked for before the router last started; not done again (ask again if still wanted)".into())
    }
}

pub(crate) fn unit_active(cfg: &Config, sys: &mut dyn Sys, unit: &str) -> bool {
    sys.run(&cfg.commands.systemctl, &["is-active", "--quiet", unit]).0
}

pub(crate) fn restart_if_running(cfg: &Config, sys: &mut dyn Sys, unit: &str) -> Result<String, String> {
    if !unit_active(cfg, sys, unit) {
        return Ok(format!("{unit} is not running; the new settings apply when it starts"));
    }
    match sys.run(&cfg.commands.systemctl, &["restart", unit]) {
        (true, _) => Ok(format!("{unit} restarted")),
        (false, out) => Err(format!("{unit} restart failed: {out}")),
    }
}

pub(crate) fn reload_if_running(cfg: &Config, sys: &mut dyn Sys, unit: &str) -> Result<String, String> {
    if !unit_active(cfg, sys, unit) {
        return Ok(format!("{unit} is not running; the new settings apply when it starts"));
    }
    match sys.run(&cfg.commands.systemctl, &["reload", unit]) {
        (true, _) => Ok(format!("{unit} reloaded")),
        (false, out) => Err(format!("{unit} reload failed: {out}")),
    }
}

/// botd.service allows 5 starts in 300 s (StartLimitBurst), and a manual restart counts: a few
/// quick Allow/Remove clicks would leave botd stopped. `reset-failed` clears that counter first.
pub(crate) fn restart_resetting_limit(cfg: &Config, sys: &mut dyn Sys, unit: &str) -> Result<String, String> {
    if !unit_active(cfg, sys, unit) {
        return Ok(format!("{unit} is not running; the new settings apply when it starts"));
    }
    let _ = sys.run(&cfg.commands.systemctl, &["reset-failed", unit]);
    match sys.run(&cfg.commands.systemctl, &["restart", unit]) {
        (true, _) => Ok(format!("{unit} restarted")),
        (false, out) => Err(format!("{unit} restart failed: {out}")),
    }
}

/// sqmd and upnpd: the unit runs exactly while the config says `enabled = true`. On: reload a
/// running daemon (it reads the new config), else enable and start it. Off: stop and disable it
/// (both remove what they set up: the qdiscs, upnpd's nft table).
pub(crate) fn switch_unit(cfg: &Config, sys: &mut dyn Sys, unit: &str, on: bool) -> Result<String, String> {
    let sc = cfg.commands.systemctl.clone();
    if on && unit_active(cfg, sys, unit) {
        return match sys.run(&sc, &["reload", unit]) {
            (true, _) => Ok(format!("{unit} reloaded")),
            (false, out) => Err(format!("{unit} reload failed: {out}")),
        };
    }
    let _ = sys.run(&sc, &["reset-failed", unit]);
    let args: [&str; 3] = if on { ["enable", "--now", unit] } else { ["disable", "--now", unit] };
    match sys.run(&sc, &args) {
        (true, _) => Ok(format!("{unit} {}", if on { "enabled and started" } else { "stopped and disabled" })),
        (false, out) => Err(format!("{unit} could not be {}: {out}", if on { "started" } else { "stopped" })),
    }
}

/// `enabled` of a sqm.toml / upnp.toml (absent: false, as in both daemons).
pub(crate) fn enabled_in(text: &str) -> bool {
    toml::from_str::<toml::Table>(text).ok().and_then(|t| t.get("enabled").and_then(toml::Value::as_bool)).unwrap_or(false)
}

/// rfw's rollback watcher runs in its own scope unit so it survives this oneshot service ending
/// (systemd kills a oneshot's leftovers); without a Confirm within firewall_confirm_s it restores
/// the previous ruleset.
pub(crate) fn activate_firewall(cfg: &Config, sys: &mut dyn Sys, id: &str, path: &Path, now: u64, deadline: &mut Option<u64>) -> Result<String, String> {
    let secs = cfg.firewall_confirm_s.to_string();
    let fwp = path.to_string_lossy().into_owned();
    let rfw = cfg.commands.rfw.to_string_lossy().into_owned();
    let unit = format!("rweb-rfw-{id}");
    let args = ["--scope", "--quiet", "--collect", "--unit", &unit, &rfw, "--config", &fwp, "apply", "--confirm", &secs];
    match sys.run(&cfg.commands.systemd_run, &args) {
        (true, _) => {
            *deadline = Some(now + cfg.firewall_confirm_s);
            Ok(format!("firewall applied; it rolls back in {} s unless you press Confirm", cfg.firewall_confirm_s))
        }
        (false, out) => Err(format!("rfw apply failed (the running firewall is unchanged): {out}")),
    }
}

/// UPnP on or off: upnp.toml `enabled` and firewall.toml `[upnp] enabled`, both edited here on the
/// current files. On: the firewall first (upnpd's mappings need it), then upnpd. Off: upnpd
/// first. upnpd's unit follows `enabled` even when the file already said so.
fn upnp_switch(cfg: &Config, sys: &mut dyn Sys, id: &str, on: bool, now: u64, deadline: &mut Option<u64>) -> Result<String, String> {
    let set = |text: &str, key: &str| -> Result<String, String> {
        let mut d = edit::parse_doc(text)?;
        edit::set_value(&mut d, key, toml_edit::Value::from(on))?;
        Ok(d.to_string())
    };
    let up_cur = current_text(sys, &cfg.files.upnp, Target::Upnp)?;
    let up_new = set(&up_cur, "enabled")?;
    let fw = match current_text(sys, &cfg.files.firewall, Target::Firewall) {
        // without [upnp] in the file, "off" is already the case
        Ok(cur) if !on && toml::from_str::<toml::Table>(&cur).ok().is_some_and(|t| !t.contains_key("upnp")) => None,
        Ok(cur) => Some((set(&cur, "upnp.enabled")?, cur)),
        Err(_) => None, // rfw not deployed: nothing filters the forward path
    };
    let mut msgs = Vec::new();
    let mut fw_step = |sys: &mut dyn Sys, msgs: &mut Vec<String>| -> Result<(), String> {
        if let Some((new, cur)) = &fw {
            if new != cur {
                msgs.push(format!("firewall: {}", apply_config(cfg, sys, id, Target::Firewall, new, now, deadline)?));
            }
        }
        Ok(())
    };
    if on {
        fw_step(sys, &mut msgs)?;
    }
    if up_new != up_cur {
        msgs.push(apply_config(cfg, sys, id, Target::Upnp, &up_new, now, &mut None)?);
    } else {
        msgs.push(switch_unit(cfg, sys, &cfg.commands.upnpd_unit, on)?);
    }
    if !on {
        fw_step(sys, &mut msgs)?;
    }
    if fw.is_none() && on && !sys.exists(&cfg.files.firewall) {
        msgs.push("(rfw is not deployed: no firewall.toml to change)".into());
    }
    Ok(msgs.join("; "))
}

/// A device-policy or LAN-table change, made here on the current files (policy.rs): the firewall
/// first (through rfw's rollback: the page shows Confirm), then routerd (restarted).
fn policy_change(cfg: &Config, sys: &mut dyn Sys, id: &str, change: &crate::pending::Change, now: u64, deadline: &mut Option<u64>) -> Result<String, String> {
    let read = |sys: &dyn Sys, path: &Path, t: Target| -> Result<Option<String>, String> {
        match sys.read(path) {
            Ok(b) => String::from_utf8(b).map(Some).map_err(|_| format!("{} is not UTF-8", path.display())),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {}: {e}", t.label(), path.display())),
        }
    };
    let fw = if change.touches_firewall() || matches!(change, crate::pending::Change::ProfileFilter { .. }) { read(sys, &cfg.files.firewall, Target::Firewall)? } else { None };
    let rd = if change.touches_routerd() { read(sys, &cfg.files.routerd, Target::Routerd)? } else { None };
    let plan = crate::policy::plan(fw.as_deref(), rd.as_deref(), change)?;
    if let crate::pending::Change::Berserk { until: Some(t) } = change {
        berserk_ready(cfg, sys, *t, now)?;
    }
    let mut msgs = Vec::new();
    if let Some(new) = &plan.firewall {
        msgs.push(format!("firewall: {}", apply_config(cfg, sys, id, Target::Firewall, new, now, deadline)?));
    }
    if let Some(new) = &plan.routerd {
        match apply_config(cfg, sys, id, Target::Routerd, new, now, &mut None) {
            Ok(m) => msgs.push(format!("routerd: {m}")),
            Err(e) if plan.firewall.is_some() => return Err(format!("{}; but routerd: {e}", msgs.join("; "))),
            Err(e) => return Err(e),
        }
    }
    Ok(format!("{}: {}", plan.summary, msgs.join("; ")))
}

/// Berserk mode's DNS part comes only after the Confirm, so everything it needs is checked before
/// the firewall changes: the end, the lists, and a routerd that knows the key.
fn berserk_ready(cfg: &Config, sys: &mut dyn Sys, until: i64, now: u64) -> Result<(), String> {
    let left = until - now as i64;
    if left <= 0 || left > cfg.berserk_s as i64 {
        return Err("Berserk mode: that end is over already or too far away; start it again".into());
    }
    if !sys.list(&cfg.files.strict_lists).is_ok_and(|n| n.iter().any(|f| f.ends_with(".txt"))) {
        return Err("Berserk mode needs its strict lists: run \"sudo deploy blocklists\" on the router once".into());
    }
    let new = strict_until(&current_text(sys, &cfg.files.routerd, Target::Routerd)?, Some(until))?;
    let cand = with_suffix(&cfg.files.routerd, ".rweb-new");
    sys.write(&cand, new.as_bytes(), 0o644).map_err(|e| format!("writing {}: {e}", cand.display()))?;
    let (ok, out) = sys.run(&cfg.commands.routerd, &["--check-config", &cand.to_string_lossy()]);
    let _ = sys.remove(&cand);
    if ok { Ok(()) } else { Err(format!("Berserk mode: routerd refuses its part ({out}); is it older than this page?")) }
}

/// routerd.toml with Berserk mode's end set, or gone.
fn strict_until(rd: &str, until: Option<i64>) -> Result<String, String> {
    let mut d = edit::parse_doc(rd)?;
    match until {
        Some(t) => edit::set_value(&mut d, guard::STRICT_UNTIL, toml_edit::Value::from(t))?,
        None => {
            if let Some(b) = d.get_mut("dns").and_then(|i| i.as_table_mut()).and_then(|t| t.get_mut("blocking")).and_then(|i| i.as_table_mut()) {
                b.remove("strict_until");
            }
        }
    }
    Ok(d.to_string())
}

/// After a confirmed firewall change: routerd's strict lists follow the firewall's Berserk mode, on
/// or off. None: nothing to do (also when it is over on both sides: no restart for that).
fn berserk_follows(cfg: &Config, sys: &mut dyn Sys, id: &str, now: u64) -> Option<String> {
    let ahead = |t: &i64| *t > now as i64;
    let fw = current_text(sys, &cfg.files.firewall, Target::Firewall).ok()?;
    let saved = crate::policy::berserk(&edit::parse_doc(&fw).ok()?);
    let want = saved.filter(ahead);
    let rd = current_text(sys, &cfg.files.routerd, Target::Routerd).ok()?;
    let have = edit::parse_doc(&rd).ok()?.get("dns")?.get("blocking").and_then(|b| b.get("strict_until")).and_then(|v| v.as_integer());
    // over on both sides is left alone, but once it is cleared from the firewall its last trace goes here too
    if want == have.filter(ahead) && (saved.is_some() || have.is_none()) {
        return None;
    }
    let r = strict_until(&rd, want).and_then(|new| apply_config(cfg, sys, id, Target::Routerd, &new, now, &mut None));
    Some(match r {
        Ok(_) if want.is_some() => "Berserk mode is on".into(),
        Ok(_) => "Berserk mode is off".into(),
        Err(e) => format!("but Berserk mode's DNS part failed: {e}"),
    })
}

/// A secret file as it was before a change (None: there was none), to put back on failure.
struct Saved {
    path: PathBuf,
    data: Option<Vec<u8>>,
}

fn restore_secrets(sys: &mut dyn Sys, saved: Vec<Saved>) {
    for s in saved {
        let _ = match s.data {
            Some(d) => sys.write(&s.path, &d, 0o600),
            None => sys.remove(&s.path),
        };
    }
}

/// The VPN client (vpnc.rs): edit the current wireguard.toml (`[client]`) and firewall.toml (the
/// vpnc zone) here, write the keys root-only, check everything, then switch: on or set up =
/// firewall first (rfw's rollback: the VPN page shows Confirm), then wgd (reload); off or removed
/// = wgd first, then the firewall. A failed check puts the old key files back.
fn vpn_client(cfg: &Config, sys: &mut dyn Sys, id: &str, change: &crate::vpnc::VpnChange, now: u64, deadline: &mut Option<u64>) -> Result<String, String> {
    use crate::vpnc::{self, FwWant, KeyChoice, PskChoice, VpnChange};
    let wg_text = current_text(sys, &cfg.files.wireguard, Target::Wireguard).map_err(|e| format!("{e}; deploy the VPN first (sudo deploy vpn)"))?;
    let mut wg = edit::parse_doc(&wg_text)?;
    let fw_text = match sys.read(&cfg.files.firewall) {
        Ok(b) => Some(String::from_utf8(b).map_err(|_| format!("{} is not UTF-8", cfg.files.firewall.display()))?),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{}: {e}", cfg.files.firewall.display())),
    };
    let mut fw = fw_text.as_deref().map(edit::parse_doc).transpose()?;
    let cur = vpnc::current(&wg, fw.as_ref());
    let psk_path = cfg.files.wgc_psk.to_string_lossy().into_owned();
    let key_path = cfg.files.wgc_key.to_string_lossy().into_owned();
    let (settings, key, psk, summary) = match change {
        VpnChange::Remove => {
            wg.as_table_mut().remove("client").ok_or("there is no VPN client to remove")?;
            let mut msgs = vec![format!("wgd: {}", apply_config(cfg, sys, id, Target::Wireguard, &wg.to_string(), now, &mut None)?)];
            if let Some(f) = fw.as_mut() {
                vpnc::set_firewall(f, None)?;
                let new = f.to_string();
                if Some(&new) != fw_text.as_ref() {
                    msgs.push(format!("firewall: {}", apply_config(cfg, sys, id, Target::Firewall, &new, now, deadline)?));
                }
            }
            return Ok(format!("VPN client removed (the key files stay, 0600); {}", msgs.join("; ")));
        }
        VpnChange::Set { settings, private_key, preshared_key } => (settings.clone(), private_key.clone(), preshared_key.clone(), "set up"),
        VpnChange::Options { mode, kill_switch, guest } => {
            let c = cur.as_ref().ok_or("there is no VPN client yet: import a config first")?;
            let mut s = c.settings.clone();
            s.mode = mode.clone();
            s.kill_switch = *kill_switch;
            s.guest = *guest;
            (s, KeyChoice::Keep, PskChoice::Keep, "options changed")
        }
        VpnChange::Enable { enabled } => {
            let c = cur.as_ref().ok_or("there is no VPN client yet: import a config first")?;
            let mut s = c.settings.clone();
            s.enabled = *enabled;
            (s, KeyChoice::Keep, PskChoice::Keep, if *enabled { "switched on" } else { "switched off" })
        }
    };
    let settings = settings.validate()?;
    if settings.guest && !fw.as_ref().is_some_and(vpnc::has_guest_zone) {
        return Err("there is no guest network zone in the firewall: switch \"guest network too\" off".into());
    }
    // ---- the key files (old contents kept in memory: put back if a check fails)
    let mut saved = Vec::new();
    let mut notes = Vec::new();
    let save = |sys: &dyn Sys, p: &Path| Saved { path: p.to_path_buf(), data: sys.read(p).ok() };
    match &key {
        KeyChoice::Set(k) => {
            let k = vpnc::key(k, "private key")?;
            saved.push(save(sys, &cfg.files.wgc_key));
            sys.write(&cfg.files.wgc_key, format!("{k}\n").as_bytes(), 0o600).map_err(|e| format!("writing {key_path}: {e}"))?;
        }
        KeyChoice::Generate => {
            saved.push(save(sys, &cfg.files.wgc_key));
            match sys.run(&cfg.commands.wgd, &["genkey", "--file", &key_path, "--force"]) {
                (true, public) => notes.push(format!("new key pair; the router's public key (give it to the server): {}", public.trim())),
                (false, out) => {
                    restore_secrets(sys, saved);
                    return Err(format!("wgd genkey: {out}"));
                }
            }
        }
        KeyChoice::Keep if !sys.exists(&cfg.files.wgc_key) => {
            saved.push(save(sys, &cfg.files.wgc_key));
            match sys.run(&cfg.commands.wgd, &["genkey", "--file", &key_path]) {
                (true, public) => notes.push(format!("new key pair; the router's public key (give it to the server): {}", public.trim())),
                (false, out) => return Err(format!("wgd genkey: {out}")),
            }
        }
        KeyChoice::Keep => {}
    }
    let had_psk = cur.as_ref().is_some_and(|c| c.has_psk);
    let psk_file = match &psk {
        PskChoice::Set(k) => {
            let k = match vpnc::key(k, "preshared key") {
                Ok(k) => k,
                Err(e) => {
                    restore_secrets(sys, saved);
                    return Err(e);
                }
            };
            saved.push(save(sys, &cfg.files.wgc_psk));
            if let Err(e) = sys.write(&cfg.files.wgc_psk, format!("{k}\n").as_bytes(), 0o600) {
                restore_secrets(sys, saved);
                return Err(format!("writing {psk_path}: {e}"));
            }
            Some(psk_path.as_str())
        }
        PskChoice::Keep if had_psk => Some(psk_path.as_str()),
        PskChoice::Keep | PskChoice::Remove => None,
    };
    // ---- the new files
    let fail = |sys: &mut dyn Sys, saved: Vec<Saved>, e: String| -> Result<String, String> {
        restore_secrets(sys, saved);
        Err(e)
    };
    if let Err(e) = vpnc::set_client(&mut wg, &settings, psk_file) {
        return fail(sys, saved, e);
    }
    let new_wg = wg.to_string();
    let new_fw = match fw.as_mut() {
        Some(f) => {
            let want = FwWant { full: settings.enabled && settings.mode == "full", guest: settings.guest };
            if let Err(e) = vpnc::set_firewall(f, Some(want)) {
                return fail(sys, saved, e);
            }
            let t = f.to_string();
            (Some(&t) != fw_text.as_ref()).then_some(t)
        }
        None => None,
    };
    // check wgd's side before anything is switched (apply_config checks again when it installs)
    let cand = with_suffix(&cfg.files.wireguard, ".rweb-new");
    if let Err(e) = crate::vpnc::guard_wireguard(&wg_text, &new_wg, &psk_path) {
        return fail(sys, saved, e);
    }
    if let Err(e) = sys.write(&cand, new_wg.as_bytes(), 0o644) {
        return fail(sys, saved, format!("writing {}: {e}", cand.display()));
    }
    let (ok, out) = sys.run(&cfg.commands.wgd, &["--check-config", &cand.to_string_lossy()]);
    let _ = sys.remove(&cand);
    if !ok {
        return fail(sys, saved, format!("{} rejected the change: {}", Target::Wireguard.label(), redact_keys(&out)));
    }
    let on = settings.enabled;
    let mut msgs = Vec::new();
    let fw_step = |sys: &mut dyn Sys, msgs: &mut Vec<String>, deadline: &mut Option<u64>| -> Result<(), String> {
        if let Some(t) = &new_fw {
            msgs.push(format!("firewall: {}", apply_config(cfg, sys, id, Target::Firewall, t, now, deadline)?));
        }
        Ok(())
    };
    if on {
        if let Err(e) = fw_step(sys, &mut msgs, deadline) {
            return fail(sys, saved, e);
        }
    }
    msgs.push(format!("wgd: {}", apply_config(cfg, sys, id, Target::Wireguard, &new_wg, now, &mut None)?));
    if !on {
        fw_step(sys, &mut msgs, deadline)?;
    }
    if matches!(psk, PskChoice::Remove) && had_psk {
        let _ = sys.remove(&cfg.files.wgc_psk);
    }
    if fw.is_none() {
        msgs.push("(rfw is not deployed: no firewall zone for the tunnel)".into());
    }
    notes.extend(msgs);
    Ok(format!("VPN client {summary} ({} mode{}{}); {}", settings.mode, if settings.kill_switch { ", kill switch" } else { "" }, if on { "" } else { ", off" }, notes.join("; ")))
}

/// ddnsd follows `enabled`: on = restart it (a new config or secret is read at start; reload
/// only means "update now"), or enable and start it; off = stop and disable it.
fn ddns_unit(cfg: &Config, sys: &mut dyn Sys, on: bool) -> Result<String, String> {
    let (sc, unit) = (cfg.commands.systemctl.clone(), cfg.commands.ddnsd_unit.clone());
    let _ = sys.run(&sc, &["reset-failed", &unit]);
    if on && unit_active(cfg, sys, &unit) {
        return match sys.run(&sc, &["restart", &unit]) {
            (true, _) => Ok(format!("{unit} restarted")),
            (false, out) => Err(format!("{unit} restart failed: {out}")),
        };
    }
    switch_unit(cfg, sys, &unit, on)
}

/// Dynamic DNS (ddns.rs): the settings on the current ddns.toml, the secret (0600, written only
/// after ddnsd's checker accepted the config; put back if anything fails), the unit.
fn ddns_change(cfg: &Config, sys: &mut dyn Sys, id: &str, change: &crate::ddns::DdnsChange, now: u64) -> Result<String, String> {
    use crate::ddns::{self, DdnsChange, SecretChoice};
    let cur = current_text(sys, &cfg.files.ddns, Target::Ddns).map_err(|e| format!("{e}; on the board: sudo deploy ddns"))?;
    let unit = cfg.commands.ddnsd_unit.clone();
    let (new, secret) = match change {
        DdnsChange::UpdateNow => {
            if !unit_active(cfg, sys, &unit) {
                return Err(format!("{unit} is not running: switch Dynamic DNS on first"));
            }
            return match sys.run(&cfg.commands.systemctl, &["reload", &unit]) {
                (true, _) => Ok("ddnsd: update now (it checks the address and updates even without a change)".into()),
                (false, out) => Err(format!("{unit} reload failed: {out}")),
            };
        }
        DdnsChange::Enable { enabled } => {
            let mut d = edit::parse_doc(&cur)?;
            let mut s = ddns::current(&d);
            if *enabled && s.provider.is_empty() {
                return Err("set Dynamic DNS up first (provider, host name, token)".into());
            }
            s.enabled = *enabled;
            if *enabled {
                s.validate()?;
            }
            edit::set_value(&mut d, "enabled", toml_edit::Value::from(*enabled))?;
            (d.to_string(), SecretChoice::Keep)
        }
        DdnsChange::Set { settings, secret } => {
            let s = settings.clone().validate()?;
            let mut d = edit::parse_doc(&cur)?;
            ddns::set(&mut d, &s)?;
            (d.to_string(), secret.clone())
        }
    };
    ddns::guard(&cur, &new)?;
    let had = sys.read(&cfg.files.ddns_secret).ok().filter(|b| !b.iter().all(u8::is_ascii_whitespace));
    if matches!(secret, SecretChoice::Keep) && ddns::destination_changed(&cur, &new) {
        return Err("a new provider, server, zone or URL needs the token or password again (the stored one is never sent somewhere new)".into());
    }
    if matches!(secret, SecretChoice::Keep) && had.is_none() && crate::apply::enabled_in(&new) {
        return Err("enter the token or password (none is stored yet)".into());
    }
    let saved = Saved { path: cfg.files.ddns_secret.clone(), data: sys.read(&cfg.files.ddns_secret).ok() };
    if let SecretChoice::Set(v) = &secret {
        let v = ddns::secret(v)?;
        sys.write(&cfg.files.ddns_secret, format!("{v}\n").as_bytes(), 0o600).map_err(|e| format!("writing {}: {e}", cfg.files.ddns_secret.display()))?;
    }
    if new == cur {
        // only the secret changed: ddnsd reads it at start
        return match &secret {
            SecretChoice::Set(_) if crate::apply::enabled_in(&new) => ddns_unit(cfg, sys, true).map(|m| format!("secret saved; {m}")),
            SecretChoice::Set(_) => Ok("secret saved".into()),
            SecretChoice::Keep => Ok("no change".into()),
        };
    }
    match apply_config(cfg, sys, id, Target::Ddns, &new, now, &mut None) {
        Ok(m) => Ok(format!("{}{m}", if matches!(secret, SecretChoice::Set(_)) { "secret saved; " } else { "" })),
        Err(e) => {
            if matches!(secret, SecretChoice::Set(_)) && !e.contains(" saved ") {
                restore_secrets(sys, vec![saved]);
            }
            Err(e)
        }
    }
}

/// Checker output must never carry a key into a result: drop anything that looks like one.
fn redact_keys(s: &str) -> String {
    s.split_whitespace()
        .map(|w| if w.len() >= 43 && w.trim_end_matches(['.', ',', ')']).ends_with('=') { "<key>" } else { w })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Handle one request. Never panics; every failure becomes ok=false with a readable message.
pub fn handle(cfg: &Config, sys: &mut dyn Sys, env: &Envelope, now: u64) -> Outcome {
    let mut res = ResultRec {
        version: 1,
        id: env.id.clone(),
        summary: env.summary.chars().take(200).collect(),
        ok: false,
        message: String::new(),
        finished: now,
        rollback_deadline: None,
    };
    let mut power_after = None;
    let r: Result<String, String> = match &env.request {
        Request::Config { target, content } => apply_config(cfg, sys, &env.id, *target, content, now, &mut res.rollback_deadline),
        Request::Psk { which, psk } => (|| {
            edit::psk(psk)?;
            let path = match which {
                PskWhich::Lan => &cfg.files.lan_psk,
                PskWhich::Guest => &cfg.files.guest_psk,
            };
            sys.write(path, psk.as_bytes(), 0o600).map_err(|e| format!("writing {}: {e}", path.display()))?;
            let r = restart_if_running(cfg, sys, &cfg.commands.apd_unit)?;
            Ok(format!("Wi-Fi password saved; {r}"))
        })(),
        Request::Reboot { boot_id } => same_boot(sys, boot_id.as_deref()).map(|()| {
            power_after = Some(Power::Reboot);
            "rebooting now".into()
        }),
        Request::PowerOff { boot_id } => same_boot(sys, boot_id.as_deref()).map(|()| {
            power_after = Some(Power::PowerOff);
            "shutting down now: unplug the router's USB-C cable while the infinity symbol plays, otherwise it starts again by itself".into()
        }),
        Request::FirewallConfirm => match sys.run(&cfg.commands.rfw, &["confirm"]) {
            (true, out) => {
                let m = if out.is_empty() { "firewall change confirmed".to_string() } else { out };
                // the firewall is confirmed whatever happens to the DNS part: the message tells
                Ok(match berserk_follows(cfg, sys, &env.id, now) {
                    Some(b) => format!("{m}; {b}"),
                    None => m,
                })
            }
            (false, out) => Err(format!("confirm failed: {out}")),
        },
        // root edits the current file itself: two queued clicks never undo each other
        Request::TelegramChat { op, chat_id } => current_text(sys, &cfg.files.botd, Target::Botd)
            .and_then(|cur| edit::telegram_chats(&cur, *op, *chat_id))
            .and_then(|new| apply_config(cfg, sys, &env.id, Target::Botd, &new, now, &mut res.rollback_deadline)),
        Request::AlertChat { chat_id } => current_text(sys, &cfg.files.alertd, Target::Alertd)
            .and_then(|cur| edit::set_alert_chat(&cur, *chat_id))
            .and_then(|new| apply_config(cfg, sys, &env.id, Target::Alertd, &new, now, &mut res.rollback_deadline)),
        Request::Upnp { enabled } => upnp_switch(cfg, sys, &env.id, *enabled, now, &mut res.rollback_deadline),
        Request::RestoreCheck => crate::restore::check(cfg, sys, &env.id),
        Request::Restore { staged, password } => crate::restore::restore(cfg, sys, &env.id, staged, password, now, &mut res.rollback_deadline),
        Request::Backup { password } => crate::restore::backup_with_secrets(cfg, sys, &env.id, password, now),
        Request::Policy { change } => policy_change(cfg, sys, &env.id, change, now, &mut res.rollback_deadline),
        Request::FirewallReapply => {
            let p = cfg.files.firewall.clone();
            activate_firewall(cfg, sys, &env.id, &p, now, &mut res.rollback_deadline)
        }
        Request::TimeZone { zone } => crate::sysapply::time_zone(cfg, sys, &env.id, zone, now, &mut res.rollback_deadline),
        Request::RebootSchedule { days, at } => crate::sysapply::reboot_schedule(cfg, sys, days, at.as_deref()),
        Request::AdminPassword { current, new_hash } => crate::sysapply::admin_password(cfg, sys, current, new_hash),
        Request::SessionTimeout { idle_s } => crate::sysapply::session_timeout(cfg, sys, *idle_s),
        Request::VpnClient { change } => vpn_client(cfg, sys, &env.id, change, now, &mut res.rollback_deadline),
        Request::Ddns { change } => ddns_change(cfg, sys, &env.id, change, now),
    };
    match r {
        Ok(m) => {
            res.ok = true;
            res.message = m;
        }
        Err(m) => {
            res.message = m;
            res.rollback_deadline = None;
        }
    }
    Outcome { result: res, power_after }
}

pub(crate) fn current_text(sys: &dyn Sys, path: &Path, target: Target) -> Result<String, String> {
    let b = sys.read(path).map_err(|e| format!("{} is not installed ({}: {e})", target.label(), path.display()))?;
    String::from_utf8(b).map_err(|_| format!("{} is not UTF-8", path.display()))
}

fn apply_config(
    cfg: &Config,
    sys: &mut dyn Sys,
    id: &str,
    target: Target,
    content: &str,
    now: u64,
    deadline: &mut Option<u64>,
) -> Result<String, String> {
    if content.len() as u64 > pending::MAX_REQUEST_BYTES {
        return Err("config too large".into());
    }
    let path = match target {
        Target::Ap => &cfg.files.ap,
        Target::Routerd => &cfg.files.routerd,
        Target::Wand => &cfg.files.wand,
        Target::Firewall => &cfg.files.firewall,
        Target::Botd => &cfg.files.botd,
        Target::Alertd => &cfg.files.alertd,
        Target::Sqm => &cfg.files.sqm,
        Target::Upnp => &cfg.files.upnp,
        Target::Led => &cfg.files.led,
        Target::Wireguard => &cfg.files.wireguard,
        Target::Ddns => &cfg.files.ddns,
    };
    let current = sys
        .read(path)
        .map_err(|e| format!("{} is not installed ({}: {e})", target.label(), path.display()))?;
    let current = String::from_utf8(current).map_err(|_| format!("{} is not UTF-8", path.display()))?;
    match target {
        Target::Wireguard => crate::vpnc::guard_wireguard(&current, content, &cfg.files.wgc_psk.to_string_lossy())?,
        _ => guard::allowed_change(target, &current, content, &cfg.keys)?,
    }
    if current == content {
        return Ok("no change".into());
    }

    let candidate = with_suffix(path, ".rweb-new");
    sys.write(&candidate, content.as_bytes(), 0o644).map_err(|e| format!("writing {}: {e}", candidate.display()))?;
    let cand = candidate.to_string_lossy().into_owned();
    let (prog, args): (&Path, Vec<&str>) = match target {
        Target::Ap => (&cfg.commands.apd, vec!["--check-config", &cand]),
        Target::Routerd => (&cfg.commands.routerd, vec!["--check-config", &cand]),
        Target::Wand => (&cfg.commands.wand, vec!["--check-config", &cand]),
        Target::Firewall => (&cfg.commands.rfw, vec!["check", &cand]),
        Target::Botd => (&cfg.commands.botd, vec!["--check-config", &cand]),
        Target::Alertd => (&cfg.commands.alertd, vec!["--check-config", &cand]),
        Target::Sqm => (&cfg.commands.sqmd, vec!["--check-config", &cand]),
        Target::Upnp => (&cfg.commands.upnpd, vec!["--check-config", &cand]),
        Target::Led => (&cfg.commands.ledd, vec!["check-config", &cand]),
        Target::Wireguard => (&cfg.commands.wgd, vec!["--check-config", &cand]),
        Target::Ddns => (&cfg.commands.ddnsd, vec!["--check-config", &cand]),
    };
    let (ok, out) = sys.run(prog, &args);
    if !ok {
        let _ = sys.remove(&candidate);
        return Err(format!("{} rejected the change: {out}", target.label()));
    }
    let backup = with_suffix(path, ".rweb-bak");
    sys.copy(path, &backup).map_err(|e| format!("backup to {}: {e}", backup.display()))?;
    sys.rename(&candidate, path).map_err(|e| format!("installing {}: {e}", path.display()))?;

    let installed = format!("saved {} (previous version: {})", path.display(), backup.display());
    let activated = match target {
        Target::Ap => restart_if_running(cfg, sys, &cfg.commands.apd_unit),
        Target::Routerd => restart_if_running(cfg, sys, &cfg.commands.routerd_unit),
        Target::Wand => restart_if_running(cfg, sys, &cfg.commands.wand_unit),
        Target::Botd => restart_resetting_limit(cfg, sys, &cfg.commands.botd_unit),
        Target::Alertd => restart_resetting_limit(cfg, sys, &cfg.commands.alertd_unit),
        Target::Sqm => switch_unit(cfg, sys, &cfg.commands.sqmd_unit, enabled_in(content)),
        Target::Upnp => switch_unit(cfg, sys, &cfg.commands.upnpd_unit, enabled_in(content)),
        Target::Led => restart_if_running(cfg, sys, &cfg.commands.ledd_unit),
        Target::Firewall => activate_firewall(cfg, sys, id, path, now, deadline),
        // wgd re-reads it on SIGHUP: the client restarts, the server's peers keep their sessions
        Target::Wireguard => reload_if_running(cfg, sys, &cfg.commands.wgd_unit),
        // a new config needs a restart (SIGHUP is "update now"); the unit runs while enabled
        Target::Ddns => ddns_unit(cfg, sys, enabled_in(content)),
    };
    match activated {
        Ok(m) => Ok(format!("{installed}; {m}")),
        Err(m) => Err(format!("{installed}, but {m}")),
    }
}

/// Process everything queued in `<state>/pending`. Returns how many requests were handled.
pub fn process_dir(cfg: &Config, state: &Path, sys: &mut dyn Sys, now: u64) -> io::Result<usize> {
    let (_, pdir, rdir) = pending::dirs(state);
    pending::real_dir(&pdir)?;
    pending::real_dir(&rdir)?;
    let mut ids: Vec<String> = fs::read_dir(&pdir)?
        .flatten()
        .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".json")).map(str::to_string))
        .filter(|id| pending::valid_id(id))
        .collect();
    ids.sort();
    let mut n = 0;
    let mut power = None;
    for id in ids.into_iter().take(32) {
        let file = pdir.join(format!("{id}.json"));
        let outcome = match pending::read_untrusted(&file, pending::MAX_REQUEST_BYTES + 4096)
            .map_err(|e| e.to_string())
            .and_then(|b| serde_json::from_slice::<Envelope>(&b).map_err(|e| format!("unreadable request: {e}")))
        {
            Ok(env) if env.id == id && env.version == 1 => handle(cfg, sys, &env, now),
            Ok(_) => bad(&id, "request id or version mismatch", now),
            Err(e) => bad(&id, &e, now),
        };
        // the result first, then forget the request: a crash in between re-runs it, never loses it
        let text = serde_json::to_vec_pretty(&outcome.result).map_err(io::Error::other)?;
        pending::write_atomic(&rdir.join(format!("{id}.json")), &text, 0o644)?;
        let removed = fs::remove_file(&file);
        if let Some(p) = outcome.power_after {
            // A reboot whose request is still queued would run again at every boot: act only once
            // the request is gone for good (removed, and the removal on disk).
            match removed.and_then(|()| fs::File::open(&pdir)?.sync_all()) {
                Ok(()) => power = Some(p),
                Err(e) => eprintln!("rweb apply: not doing the {}: could not forget request {id}: {e}", p.verb()),
            }
        }
        n += 1;
    }
    prune_results(&rdir);
    if let Some(p) = power {
        sys.run(&cfg.commands.systemctl, &[p.verb()]);
    }
    Ok(n)
}

fn bad(id: &str, msg: &str, now: u64) -> Outcome {
    Outcome {
        result: ResultRec { version: 1, id: id.into(), summary: "(unreadable request)".into(), ok: false, message: msg.into(), finished: now, rollback_deadline: None },
        power_after: None,
    }
}

fn prune_results(rdir: &Path) {
    let mut ids: Vec<String> = fs::read_dir(rdir)
        .map(|d| {
            d.flatten()
                .filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".json")).map(str::to_string))
                .filter(|id| pending::valid_id(id))
                .collect()
        })
        .unwrap_or_default();
    ids.sort();
    if ids.len() > pending::KEEP_RESULTS {
        for id in &ids[..ids.len() - pending::KEEP_RESULTS] {
            let _ = fs::remove_file(rdir.join(format!("{id}.json")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// In-memory filesystem + scripted command results.
    #[derive(Default)]
    struct Fake {
        files: HashMap<PathBuf, (Vec<u8>, u32)>,
        calls: Vec<String>,
        fail: Vec<String>, // command lines (prefix match) that fail
        active: bool,
    }

    impl Sys for Fake {
        fn run(&mut self, prog: &Path, args: &[&str]) -> (bool, String) {
            let line = format!("{} {}", prog.display(), args.join(" "));
            self.calls.push(line.clone());
            if line.contains("is-active") {
                return (self.active, String::new());
            }
            let failed = self.fail.iter().any(|f| line.starts_with(f.as_str()));
            (!failed, if failed { "checker: bad value".into() } else { String::new() })
        }
        fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
            self.files.get(path).map(|f| f.0.clone()).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
        fn write(&mut self, path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
            self.files.insert(path.into(), (data.to_vec(), mode));
            Ok(())
        }
        fn copy(&mut self, from: &Path, to: &Path) -> io::Result<()> {
            let f = self.files.get(from).cloned().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            self.files.insert(to.into(), f);
            Ok(())
        }
        fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
            let f = self.files.remove(from).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            self.files.insert(to.into(), f);
            Ok(())
        }
        fn remove(&mut self, path: &Path) -> io::Result<()> {
            self.files.remove(path);
            Ok(())
        }
        fn list(&self, dir: &Path) -> io::Result<Vec<String>> {
            Ok(self.files.keys().filter(|p| p.parent() == Some(dir)).filter_map(|p| p.file_name()?.to_str().map(str::to_string)).collect())
        }
    }

    const AP: &str = "country = \"IN\"\nssid = \"ardn5\"\n";

    fn env(req: Request) -> Envelope {
        Envelope { version: 1, id: pending::new_id(100), created: 100, summary: "test".into(), request: req }
    }

    fn fake() -> Fake {
        let mut f = Fake { active: true, ..Default::default() };
        f.files.insert(PathBuf::from("/etc/rustino/ap.toml"), (AP.as_bytes().to_vec(), 0o644));
        f
    }

    #[test]
    fn config_change_checked_backed_up_installed_restarted() {
        let cfg = Config::default();
        let mut s = fake();
        let new = AP.replace("ardn5", "home");
        let o = handle(&cfg, &mut s, &env(Request::Config { target: Target::Ap, content: new.clone() }), 200);
        assert!(o.result.ok, "{}", o.result.message);
        assert_eq!(s.files[Path::new("/etc/rustino/ap.toml")].0, new.as_bytes());
        assert_eq!(s.files[Path::new("/etc/rustino/ap.toml.rweb-bak")].0, AP.as_bytes());
        assert!(!s.files.contains_key(Path::new("/etc/rustino/ap.toml.rweb-new")));
        assert_eq!(
            s.calls,
            [
                "/usr/local/bin/apd --check-config /etc/rustino/ap.toml.rweb-new",
                "/usr/bin/systemctl is-active --quiet apd.service",
                "/usr/bin/systemctl restart apd.service"
            ]
        );
    }

    #[test]
    fn checker_failure_leaves_the_file_alone() {
        let cfg = Config::default();
        let mut s = fake();
        s.fail.push("/usr/local/bin/apd --check-config".into());
        let o = handle(&cfg, &mut s, &env(Request::Config { target: Target::Ap, content: AP.replace("ardn5", "x") }), 200);
        assert!(!o.result.ok);
        assert!(o.result.message.contains("rejected"));
        assert_eq!(s.files[Path::new("/etc/rustino/ap.toml")].0, AP.as_bytes());
        assert!(!s.files.contains_key(Path::new("/etc/rustino/ap.toml.rweb-new")));
        assert!(!s.calls.iter().any(|c| c.contains("restart")));
    }

    #[test]
    fn guard_blocks_before_any_write() {
        let cfg = Config::default();
        let mut s = fake();
        let evil = format!("{AP}wpa_supplicant = \"/tmp/evil\"\n");
        let o = handle(&cfg, &mut s, &env(Request::Config { target: Target::Ap, content: evil }), 200);
        assert!(!o.result.ok && o.result.message.contains("refused"));
        assert!(s.calls.is_empty());
        assert_eq!(s.files.len(), 1);
    }

    #[test]
    fn missing_target_and_stopped_service() {
        let cfg = Config::default();
        let mut s = fake();
        let o = handle(&cfg, &mut s, &env(Request::Config { target: Target::Wand, content: "x = 1".into() }), 200);
        assert!(!o.result.ok && o.result.message.contains("not installed"));
        s.active = false;
        let o = handle(&cfg, &mut s, &env(Request::Config { target: Target::Ap, content: AP.replace("ardn5", "y") }), 200);
        assert!(o.result.ok && o.result.message.contains("not running"), "{}", o.result.message);
    }

    #[test]
    fn firewall_goes_through_rollback() {
        let cfg = Config::default();
        let fw = "[[zone]]\nname = \"lan\"\nsubnets = [\"10.42.0.0/24\"]\n[[rule]]\nname = \"Allow-SSH-WAN\"\nsrc = \"wan\"\nproto = \"tcp\"\ndest_port = 22\n";
        let mut s = fake();
        s.files.insert(PathBuf::from("/etc/rustino/firewall.toml"), (fw.as_bytes().to_vec(), 0o644));
        let new = fw.replace("[[rule]]\nname = \"Allow-SSH-WAN\"\nsrc = \"wan\"\nproto = \"tcp\"\ndest_port = 22\n", "");
        let o = handle(&cfg, &mut s, &env(Request::Config { target: Target::Firewall, content: new }), 1000);
        assert!(o.result.ok, "{}", o.result.message);
        assert_eq!(o.result.rollback_deadline, Some(1120));
        assert!(s.calls.contains(&"/usr/local/bin/rfw check /etc/rustino/firewall.toml.rweb-new".to_string()));
        let scope = s.calls.iter().find(|c| c.starts_with("/usr/bin/systemd-run --scope")).unwrap();
        assert!(scope.ends_with("/usr/local/bin/rfw --config /etc/rustino/firewall.toml apply --confirm 120"), "{scope}");
        let c = handle(&cfg, &mut s, &env(Request::FirewallConfirm), 1010);
        assert!(c.result.ok);
        assert_eq!(s.calls.last().unwrap(), "/usr/local/bin/rfw confirm");
    }

    #[test]
    fn berserk_dns_part_only_after_confirm() {
        let cfg = Config::default();
        let (fwp, rdp) = (cfg.files.firewall.clone(), cfg.files.routerd.clone());
        let fw = "[[zone]]\nname = \"lan\"\nsubnets = [\"10.42.0.0/24\"]\n";
        let rd = "lan_interface = \"wlan0\"\n[dns]\nupstreams = \"resolv.conf\"\n[dns.blocking]\nenabled = true\n";
        let mut s = fake();
        s.files.insert(fwp.clone(), (fw.as_bytes().to_vec(), 0o644));
        s.files.insert(rdp.clone(), (rd.as_bytes().to_vec(), 0o644));
        let text = |s: &Fake, p: &Path| String::from_utf8(s.files[p].0.clone()).unwrap();
        let ask = |until| env(Request::Policy { change: crate::pending::Change::Berserk { until } });
        let go = |s: &mut Fake, until| handle(&cfg, s, &ask(until), 1000).result;
        // no lists, a wrong end, an old routerd: refused with nothing changed
        assert!(go(&mut s, Some(4600)).message.contains("deploy blocklists"));
        s.files.insert(cfg.files.strict_lists.join("proplus.txt"), (b"a.example\n".to_vec(), 0o644));
        for t in [1000, 4601] {
            assert!(go(&mut s, Some(t)).message.contains("too far away"), "{t}");
        }
        s.fail = vec!["/usr/local/bin/routerd --check-config".into()];
        let r = go(&mut s, Some(4600));
        assert!(!r.ok && r.message.contains("routerd refuses"), "{}", r.message);
        assert_eq!((text(&s, &fwp), text(&s, &rdp)), (fw.to_string(), rd.to_string()));
        s.fail.clear();
        // on: the firewall first, with its rollback; routerd only with the Confirm
        let r = go(&mut s, Some(4600));
        assert!(r.ok && r.rollback_deadline == Some(1120), "{}", r.message);
        assert!(text(&s, &fwp).contains("[berserk]\nuntil = 4600"));
        assert_eq!(text(&s, &rdp), rd);
        let c = handle(&cfg, &mut s, &env(Request::FirewallConfirm), 1010).result;
        assert!(c.ok && c.message.ends_with("Berserk mode is on"), "{}", c.message);
        assert_eq!(text(&s, &rdp), format!("{rd}strict_until = 4600\n"));
        assert_eq!(s.calls.last().unwrap(), "/usr/bin/systemctl restart routerd.service");
        // another confirmed change leaves it alone
        let n = s.calls.len();
        assert!(handle(&cfg, &mut s, &env(Request::FirewallConfirm), 1020).result.ok);
        assert_eq!(s.calls.len(), n + 1);
        // stop: routerd follows the Confirm again
        assert!(go(&mut s, None).ok);
        assert!(text(&s, &rdp).contains("strict_until"));
        assert!(handle(&cfg, &mut s, &env(Request::FirewallConfirm), 1030).result.message.ends_with("Berserk mode is off"));
        assert_eq!((text(&s, &fwp), text(&s, &rdp)), (fw.to_string(), rd.to_string()));
        // over on its own: a later Confirm restarts nothing for it
        s.files.insert(fwp.clone(), (format!("{fw}[berserk]\nuntil = 4600\n").into_bytes(), 0o644));
        s.files.insert(rdp.clone(), (format!("{rd}strict_until = 4600\n").into_bytes(), 0o644));
        let n = s.calls.len();
        assert!(handle(&cfg, &mut s, &env(Request::FirewallConfirm), 5000).result.ok);
        assert_eq!(s.calls.len(), n + 1);
        // and clearing it afterwards leaves both files as they were (an older rfw or routerd can load them)
        assert!(handle(&cfg, &mut s, &ask(None), 5000).result.ok);
        assert!(handle(&cfg, &mut s, &env(Request::FirewallConfirm), 5010).result.ok);
        assert_eq!((text(&s, &fwp), text(&s, &rdp)), (fw.to_string(), rd.to_string()));
        // the DNS part fails: said so, the firewall stays confirmed
        s.files.insert(fwp, (format!("{fw}[berserk]\nuntil = 9000\n").into_bytes(), 0o644));
        s.fail = vec!["/usr/local/bin/routerd".into()];
        let c = handle(&cfg, &mut s, &env(Request::FirewallConfirm), 6000).result;
        assert!(c.ok && c.message.contains("DNS part failed"), "{}", c.message);
    }

    #[test]
    fn psk_written_0600_and_validated() {
        let cfg = Config::default();
        let mut s = fake();
        let o = handle(&cfg, &mut s, &env(Request::Psk { which: PskWhich::Guest, psk: "guestpass123".into() }), 5);
        assert!(o.result.ok);
        assert!(!o.result.message.contains("guestpass123"));
        assert_eq!(s.files[Path::new("/etc/rustino/ap-guest.psk")], (b"guestpass123".to_vec(), 0o600));
        let o = handle(&cfg, &mut s, &env(Request::Psk { which: PskWhich::Lan, psk: "short".into() }), 5);
        assert!(!o.result.ok);
        assert!(!s.files.contains_key(Path::new("/etc/rustino/ap.psk")));
    }

    #[test]
    fn reboot_flag() {
        let cfg = Config::default();
        let mut s = fake();
        let o = handle(&cfg, &mut s, &env(Request::Reboot { boot_id: None }), 5);
        assert!(o.result.ok && o.power_after == Some(Power::Reboot));
        assert!(s.calls.is_empty());
        let o = handle(&cfg, &mut s, &env(Request::PowerOff { boot_id: None }), 5);
        assert!(o.result.ok && o.power_after == Some(Power::PowerOff));
        assert!(o.result.message.contains("unplug"));
        assert!(s.calls.is_empty());
    }

    #[test]
    fn power_requests_from_an_earlier_boot_are_refused() {
        let cfg = Config::default();
        let mut s = fake();
        s.files.insert(PathBuf::from(BOOT_ID), (b"1111-aaaa\n".to_vec(), 0o444));
        for r in [Request::Reboot { boot_id: Some("0000-old".into()) }, Request::PowerOff { boot_id: Some("0000-old".into()) }] {
            let o = handle(&cfg, &mut s, &env(r), 5);
            assert!(!o.result.ok && o.power_after.is_none(), "{}", o.result.message);
            assert!(o.result.message.contains("before the router last started"));
        }
        let o = handle(&cfg, &mut s, &env(Request::Reboot { boot_id: Some("1111-aaaa".into()) }), 5);
        assert!(o.result.ok && o.power_after == Some(Power::Reboot));
        // an old-style request (no boot id) still works
        let old: Envelope = serde_json::from_str(r#"{"version":1,"id":"000000000100-00000000","created":100,"summary":"Reboot","kind":"reboot"}"#).unwrap();
        assert_eq!(old.request, Request::Reboot { boot_id: None });
        assert!(handle(&cfg, &mut s, &old, 5).power_after.is_some());
        assert!(s.calls.is_empty());
    }

    #[test]
    fn process_dir_powers_off_once_the_request_is_gone() {
        let d = std::env::temp_dir().join(format!("rweb-apply-power-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        pending::ensure_dirs(&d).unwrap();
        let cfg = Config::default();
        let mut s = fake();
        pending::submit(&d, &env(Request::PowerOff { boot_id: None })).unwrap();
        assert_eq!(process_dir(&cfg, &d, &mut s, 300).unwrap(), 1);
        assert_eq!(pending::queued(&d), Vec::<String>::new());
        assert_eq!(s.calls.iter().filter(|c| c.ends_with(" poweroff")).count(), 1, "{:?}", s.calls);
        assert!(!s.calls.iter().any(|c| c.ends_with(" reboot")));
        // nothing queued: nothing happens
        s.calls.clear();
        assert_eq!(process_dir(&cfg, &d, &mut s, 301).unwrap(), 0);
        assert!(s.calls.is_empty());
        // a reboot request that cannot be removed (it would run again at every boot): no reboot
        pending::submit(&d, &env(Request::Reboot { boot_id: None })).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(d.join("pending"), fs::Permissions::from_mode(0o555)).unwrap();
        let can_remove = fs::File::create(d.join("pending/probe")).is_ok(); // root ignores the mode
        process_dir(&cfg, &d, &mut s, 302).unwrap();
        fs::set_permissions(d.join("pending"), fs::Permissions::from_mode(0o755)).unwrap();
        if !can_remove {
            assert!(!s.calls.iter().any(|c| c.ends_with(" reboot")), "{:?}", s.calls);
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn process_dir_end_to_end_with_hostile_entries() {
        let d = std::env::temp_dir().join(format!("rweb-apply-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        pending::ensure_dirs(&d).unwrap();
        let mut cfg = Config::default();
        cfg.files.ap = d.join("ap.toml");
        fs::write(&cfg.files.ap, AP).unwrap();
        let mut s = fake();
        s.files.insert(cfg.files.ap.clone(), (AP.as_bytes().to_vec(), 0o644));
        let good = env(Request::Config { target: Target::Ap, content: AP.replace("ardn5", "z") });
        pending::submit(&d, &good).unwrap();
        // garbage, a symlink to a secret, and a name that is not an id
        fs::write(d.join("pending/000000000001-00000000.json"), "{oops").unwrap();
        fs::write(d.join("secret"), "root secret").unwrap();
        std::os::unix::fs::symlink(d.join("secret"), d.join("pending/000000000002-00000000.json")).unwrap();
        fs::write(d.join("pending/evil.json"), "{}").unwrap();
        let n = process_dir(&cfg, &d, &mut s, 300).unwrap();
        assert_eq!(n, 3);
        let res = pending::results(&d, 10);
        let ok = res.iter().find(|r| r.id == good.id).unwrap();
        assert!(ok.ok, "{}", ok.message);
        let sym = res.iter().find(|r| r.id == "000000000002-00000000").unwrap();
        assert!(!sym.ok && !sym.message.contains("root secret"));
        assert!(d.join("pending/evil.json").exists()); // never touched
        assert_eq!(pending::queued(&d), Vec::<String>::new());
        fs::remove_dir_all(&d).unwrap();
    }

    /// The real filesystem (temp copies of the configs) with scripted commands: what `rweb apply`
    /// does on the board, minus running botd/alertd/systemctl.
    struct Disk {
        calls: Vec<String>,
        fail: Vec<String>,
    }

    impl Sys for Disk {
        fn run(&mut self, prog: &Path, args: &[&str]) -> (bool, String) {
            let line = format!("{} {}", prog.display(), args.join(" "));
            self.calls.push(line.clone());
            let failed = self.fail.iter().any(|f| line.starts_with(f.as_str()));
            (!failed, if failed { "botd: config: telegram.allowed_chat_ids contains 0".into() } else { String::new() })
        }
        fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
            RealSys.read(path)
        }
        fn write(&mut self, path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
            RealSys.write(path, data, mode)
        }
        fn copy(&mut self, from: &Path, to: &Path) -> io::Result<()> {
            RealSys.copy(from, to)
        }
        fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
            RealSys.rename(from, to)
        }
        fn remove(&mut self, path: &Path) -> io::Result<()> {
            RealSys.remove(path)
        }
    }

    const BOTD: &str = "# /etc/rustino/botd.toml\nmac_bytes_shown = 3\n\n[telegram]\n# chats that may use the bot\nallowed_chat_ids = [5550001] # core members\nadmin_user_ids = [5550001]\n\n[telegram.notify]\ntemperature = false\n";
    const ALERTD: &str = "# /etc/rustino/alertd.toml\n# Telegram chat to alert\nchat_id = 5550001\nthreshold_c = 45.0\n";

    fn disk_cfg(d: &Path) -> Config {
        let mut cfg = Config::default();
        cfg.files.botd = d.join("botd.toml");
        cfg.files.alertd = d.join("alertd.toml");
        fs::write(&cfg.files.botd, BOTD).unwrap();
        fs::write(&cfg.files.alertd, ALERTD).unwrap();
        cfg
    }

    #[test]
    fn telegram_chat_and_alert_chat_on_real_files() {
        let d = std::env::temp_dir().join(format!("rweb-apply-tg-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        let cfg = disk_cfg(&d);
        let mut s = Disk { calls: vec![], fail: vec![] };
        // allow a group: comments kept, checker run on the candidate, backup, botd restarted
        let o = handle(&cfg, &mut s, &env(Request::TelegramChat { op: ChatOp::Allow, chat_id: -1001234567890 }), 200);
        assert!(o.result.ok, "{}", o.result.message);
        let now = fs::read_to_string(&cfg.files.botd).unwrap();
        assert_eq!(now, BOTD.replace("[5550001] # core", "[5550001, -1001234567890] # core"));
        assert_eq!(fs::read_to_string(d.join("botd.toml.rweb-bak")).unwrap(), BOTD, "the previous version is kept");
        assert!(!d.join("botd.toml.rweb-new").exists());
        let cand = format!("/usr/local/bin/botd --check-config {}", d.join("botd.toml.rweb-new").display());
        assert_eq!(
            s.calls,
            [cand.as_str(), "/usr/bin/systemctl is-active --quiet botd.service", "/usr/bin/systemctl reset-failed botd.service", "/usr/bin/systemctl restart botd.service"]
        );
        assert!(o.result.message.contains("botd.service restarted"), "{}", o.result.message);
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(fs::metadata(&cfg.files.botd).unwrap().permissions().mode() & 0o777, 0o644, "stays world-readable for rweb and botd");
        }
        // the same click queued twice: the second one fails cleanly, nothing changes
        s.calls.clear();
        let again = handle(&cfg, &mut s, &env(Request::TelegramChat { op: ChatOp::Allow, chat_id: -1001234567890 }), 201);
        assert!(!again.result.ok && again.result.message.contains("already allowed") && s.calls.is_empty());
        // remove: the other chat stays
        let o = handle(&cfg, &mut s, &env(Request::TelegramChat { op: ChatOp::Remove, chat_id: 5550001 }), 202);
        assert!(o.result.ok, "{}", o.result.message);
        assert!(fs::read_to_string(&cfg.files.botd).unwrap().contains("allowed_chat_ids = [-1001234567890] # core members"));
        // botd's checker refuses: the installed file is untouched, no restart
        let before = fs::read_to_string(&cfg.files.botd).unwrap();
        s.calls.clear();
        s.fail.push("/usr/local/bin/botd --check-config".into());
        let o = handle(&cfg, &mut s, &env(Request::TelegramChat { op: ChatOp::Allow, chat_id: 42 }), 203);
        assert!(!o.result.ok && o.result.message.contains("rejected the change"), "{}", o.result.message);
        assert_eq!(fs::read_to_string(&cfg.files.botd).unwrap(), before);
        assert!(!d.join("botd.toml.rweb-new").exists() && !s.calls.iter().any(|c| c.contains("restart")));
        // invalid ids never reach a file
        let o = handle(&cfg, &mut s, &env(Request::TelegramChat { op: ChatOp::Allow, chat_id: 0 }), 204);
        assert!(!o.result.ok);
        // alertd: the chat for temperature alerts; its comment stays, alertd restarts
        s.fail.clear();
        s.calls.clear();
        let o = handle(&cfg, &mut s, &env(Request::AlertChat { chat_id: -1001234567890 }), 205);
        assert!(o.result.ok, "{}", o.result.message);
        assert_eq!(fs::read_to_string(&cfg.files.alertd).unwrap(), ALERTD.replace("chat_id = 5550001", "chat_id = -1001234567890"));
        assert_eq!(fs::read_to_string(d.join("alertd.toml.rweb-bak")).unwrap(), ALERTD);
        assert!(s.calls[0].starts_with("/usr/local/bin/alertd --check-config ") && s.calls.last().unwrap() == "/usr/bin/systemctl restart alertd.service", "{:?}", s.calls);
        assert!(s.calls.contains(&"/usr/bin/systemctl reset-failed alertd.service".to_string()), "{:?}", s.calls);
        let o = handle(&cfg, &mut s, &env(Request::AlertChat { chat_id: 0 }), 206);
        assert!(!o.result.ok);
        // botd.toml without [telegram]: refused, file unchanged
        fs::write(&cfg.files.botd, "mac_bytes_shown = 3\n").unwrap();
        let o = handle(&cfg, &mut s, &env(Request::TelegramChat { op: ChatOp::Allow, chat_id: 7 }), 207);
        assert!(!o.result.ok && o.result.message.contains("[telegram]"), "{}", o.result.message);
        assert_eq!(fs::read_to_string(&cfg.files.botd).unwrap(), "mac_bytes_shown = 3\n");
        // a full-file Config request for botd.toml still goes through the guard
        fs::write(&cfg.files.botd, BOTD).unwrap();
        let evil = BOTD.replace("admin_user_ids = [5550001]", "admin_user_ids = [666]");
        let o = handle(&cfg, &mut s, &env(Request::Config { target: Target::Botd, content: evil }), 208);
        assert!(!o.result.ok && o.result.message.contains("refused"), "{}", o.result.message);
        // missing files
        fs::remove_file(&cfg.files.alertd).unwrap();
        let o = handle(&cfg, &mut s, &env(Request::AlertChat { chat_id: 5 }), 209);
        assert!(!o.result.ok && o.result.message.contains("not installed"), "{}", o.result.message);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn process_dir_refuses_symlinked_dirs() {
        let d = std::env::temp_dir().join(format!("rweb-apply-sym-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("elsewhere")).unwrap();
        fs::create_dir_all(d.join("results")).unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere"), d.join("pending")).unwrap();
        let cfg = Config::default();
        assert!(process_dir(&cfg, &d, &mut fake(), 1).is_err());
        fs::remove_dir_all(&d).unwrap();
    }

    // ------------------------------------------------------------------ VPN client

    /// In memory, with `exists` answered from the map and `wgd genkey` printing a public key.
    #[derive(Default)]
    struct VFake {
        files: HashMap<PathBuf, (Vec<u8>, u32)>,
        calls: Vec<String>,
        fail: Vec<String>,
        active: bool,
    }

    impl Sys for VFake {
        fn run(&mut self, prog: &Path, args: &[&str]) -> (bool, String) {
            let line = format!("{} {}", prog.display(), args.join(" "));
            self.calls.push(line.clone());
            if line.contains("is-active") {
                return (self.active, String::new());
            }
            if self.fail.iter().any(|f| line.starts_with(f.as_str())) {
                return (false, format!("wgd: [client] endpoint: bad value; key {} leaked", crate::vpnc::tests::PRIV));
            }
            if args.first() == Some(&"genkey") {
                self.files.insert(PathBuf::from(args[2]), (b"generated-private\n".to_vec(), 0o600));
                return (true, "GENERATEDPUBLICKEYxxxxxxxxxxxxxxxxxxxxxxxxx=\n".into());
            }
            (true, String::new())
        }
        fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
            self.files.get(path).map(|f| f.0.clone()).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
        fn write(&mut self, path: &Path, data: &[u8], mode: u32) -> io::Result<()> {
            self.files.insert(path.into(), (data.to_vec(), mode));
            Ok(())
        }
        fn copy(&mut self, from: &Path, to: &Path) -> io::Result<()> {
            let f = self.files.get(from).cloned().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            self.files.insert(to.into(), f);
            Ok(())
        }
        fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
            let f = self.files.remove(from).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            self.files.insert(to.into(), f);
            Ok(())
        }
        fn remove(&mut self, path: &Path) -> io::Result<()> {
            self.files.remove(path).map(drop).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
        fn exists(&self, path: &Path) -> bool {
            self.files.contains_key(path)
        }
    }

    const WG0: &str = "interface = \"wg0\"\naddress = \"10.44.0.1/24\"\nlisten_port = 51820\n";
    const FW0: &str = "[[zone]]\nname = \"lan\"\ninterfaces = [\"wlan0\"]\nsubnets = [\"10.42.0.0/24\"]\n[[zone]]\nname = \"guest\"\ninterfaces = [\"wlan0g\"]\n[[zone]]\nname = \"wan\"\ninterfaces = [\"usb0\"]\nmasq = true\n";

    fn vfake() -> VFake {
        let cfg = Config::default();
        let mut f = VFake { active: true, ..Default::default() };
        f.files.insert(cfg.files.wireguard.clone(), (WG0.as_bytes().to_vec(), 0o644));
        f.files.insert(cfg.files.firewall.clone(), (FW0.as_bytes().to_vec(), 0o644));
        f
    }

    fn imported(mode: &str) -> crate::vpnc::VpnChange {
        use crate::vpnc::{KeyChoice, PskChoice, Settings, VpnChange, tests::{PRIV, PSK, SERVER}};
        VpnChange::Set {
            settings: Settings {
                addresses: vec!["10.77.0.2/32".into()],
                peer_public_key: SERVER.into(),
                endpoint: "vpn.example.org:51820".into(),
                allowed_ips: if mode == "full" { vec!["0.0.0.0/0".into()] } else { vec!["172.30.0.0/24".into()] },
                persistent_keepalive: 25,
                dns: vec![],
                mtu: 1420,
                mode: mode.into(),
                kill_switch: mode == "full",
                guest: false,
                enabled: true,
            },
            private_key: KeyChoice::Set(PRIV.into()),
            preshared_key: PskChoice::Set(PSK.into()),
        }
    }

    fn text(f: &VFake, p: &Path) -> String {
        String::from_utf8(f.files[p].0.clone()).unwrap()
    }

    #[test]
    fn vpn_client_import_full_mode() {
        use crate::vpnc::tests::{PRIV, PSK};
        let cfg = Config::default();
        let mut f = vfake();
        let o = handle(&cfg, &mut f, &env(Request::VpnClient { change: imported("full") }), 100);
        assert!(o.result.ok, "{}", o.result.message);
        // keys: root-only files with exactly the key, never in a TOML file or the result
        assert_eq!(f.files[&cfg.files.wgc_key], (format!("{PRIV}\n").into_bytes(), 0o600));
        assert_eq!(f.files[&cfg.files.wgc_psk], (format!("{PSK}\n").into_bytes(), 0o600));
        let wg = text(&f, &cfg.files.wireguard);
        let fw = text(&f, &cfg.files.firewall);
        for t in [&wg, &fw, &o.result.message, &o.result.summary] {
            assert!(!t.contains(PRIV) && !t.contains(PSK), "{t}");
        }
        assert!(wg.starts_with(WG0) && wg.contains("[client]") && wg.contains("mode = \"full\"") && wg.contains("kill_switch = true"), "{wg}");
        assert!(wg.contains("preshared_key_file = \"/etc/rustino/wgc.psk\""));
        assert!(fw.contains("name = \"vpnc\"") && fw.contains("full_tunnel = [\"lan\"]") && fw.contains("VPN-client-no-IPv6-around"), "{fw}");
        // order: check wgd's side, the firewall through rfw's rollback, then wgd reloads
        let c = &f.calls;
        let pos = |p: &str| c.iter().position(|x| x.starts_with(p)).unwrap_or_else(|| panic!("{p} not in {c:?}"));
        assert!(pos("/usr/local/bin/wgd --check-config") < pos("/usr/local/bin/rfw check"));
        assert!(pos("/usr/bin/systemd-run") < pos("/usr/bin/systemctl reload wgd.service"), "{c:?}");
        assert!(o.result.rollback_deadline.is_some(), "the VPN page shows Confirm");
        assert!(o.result.message.contains("wgd.service reloaded"), "{}", o.result.message);
        // switch to split: full_tunnel and the IPv6 rule go, the keys stay
        f.calls.clear();
        let mut s = f.files.clone();
        let o = handle(&cfg, &mut f, &env(Request::VpnClient { change: crate::vpnc::VpnChange::Options { mode: "split".into(), kill_switch: false, guest: true } }), 101);
        assert!(!o.result.ok && o.result.message.contains("Split mode"), "0.0.0.0/0 alone cannot be split: {}", o.result.message);
        s.retain(|_, _| true);
        // off: wgd first, then the firewall (no full_tunnel while off)
        f.calls.clear();
        let o = handle(&cfg, &mut f, &env(Request::VpnClient { change: crate::vpnc::VpnChange::Enable { enabled: false } }), 102);
        assert!(o.result.ok, "{}", o.result.message);
        assert!(text(&f, &cfg.files.wireguard).contains("enabled = false"));
        let fw = text(&f, &cfg.files.firewall);
        assert!(fw.contains("name = \"vpnc\"") && !fw.contains("full_tunnel") && !fw.contains("VPN-client-no-IPv6"), "{fw}");
        let c = &f.calls;
        let reload = c.iter().position(|x| x == "/usr/bin/systemctl reload wgd.service").unwrap();
        let fwapply = c.iter().position(|x| x.starts_with("/usr/bin/systemd-run")).unwrap();
        assert!(reload < fwapply, "off: wgd first: {c:?}");
        assert_eq!(f.files[&cfg.files.wgc_key].0, format!("{PRIV}\n").into_bytes(), "the key stays");
        // remove: [client] and the zone go, the key files stay
        let o = handle(&cfg, &mut f, &env(Request::VpnClient { change: crate::vpnc::VpnChange::Remove }), 103);
        assert!(o.result.ok, "{}", o.result.message);
        assert_eq!(text(&f, &cfg.files.wireguard).trim_end(), WG0.trim_end());
        assert!(!text(&f, &cfg.files.firewall).contains("vpnc"));
        assert!(f.files.contains_key(&cfg.files.wgc_key) && f.files.contains_key(&cfg.files.wgc_psk));
        let o = handle(&cfg, &mut f, &env(Request::VpnClient { change: crate::vpnc::VpnChange::Remove }), 104);
        assert!(!o.result.ok);
    }

    #[test]
    fn vpn_client_failed_check_puts_the_old_keys_back() {
        use crate::vpnc::tests::PRIV;
        let cfg = Config::default();
        let mut f = vfake();
        f.files.insert(cfg.files.wgc_key.clone(), (b"OLDKEY\n".to_vec(), 0o600));
        f.fail.push("/usr/local/bin/wgd --check-config".into());
        let o = handle(&cfg, &mut f, &env(Request::VpnClient { change: imported("split") }), 100);
        assert!(!o.result.ok && o.result.message.contains("rejected the change"), "{}", o.result.message);
        assert!(!o.result.message.contains(PRIV), "checker output is redacted: {}", o.result.message);
        assert_eq!(f.files[&cfg.files.wgc_key].0, b"OLDKEY\n".to_vec(), "old key back");
        assert!(!f.files.contains_key(&cfg.files.wgc_psk), "the new preshared key is gone again");
        assert_eq!(text(&f, &cfg.files.wireguard), WG0);
        assert_eq!(text(&f, &cfg.files.firewall), FW0);
        assert!(!f.calls.iter().any(|c| c.contains("systemd-run") || c.contains("reload")), "{:?}", f.calls);
    }

    #[test]
    fn vpn_client_form_without_a_key_makes_one_and_says_the_public_key() {
        use crate::vpnc::{KeyChoice, PskChoice, VpnChange};
        let cfg = Config::default();
        let mut f = vfake();
        let VpnChange::Set { settings, .. } = imported("split") else { unreachable!() };
        let o = handle(&cfg, &mut f, &env(Request::VpnClient { change: VpnChange::Set { settings: settings.clone(), private_key: KeyChoice::Keep, preshared_key: PskChoice::Keep } }), 100);
        assert!(o.result.ok, "{}", o.result.message);
        assert!(f.calls.iter().any(|c| c == &format!("/usr/local/bin/wgd genkey --file {}", cfg.files.wgc_key.display())), "{:?}", f.calls);
        assert!(o.result.message.contains("GENERATEDPUBLICKEY"), "{}", o.result.message);
        assert!(!text(&f, &cfg.files.wireguard).contains("preshared_key_file"));
        // a split client: the zone, no marking
        let fw = text(&f, &cfg.files.firewall);
        assert!(fw.contains("name = \"vpnc\"") && !fw.contains("full_tunnel"));
        // a new key pair on request (--force), and guest needs a guest zone
        f.calls.clear();
        let mut s2 = settings.clone();
        s2.guest = true;
        let o = handle(&cfg, &mut f, &env(Request::VpnClient { change: VpnChange::Set { settings: s2, private_key: KeyChoice::Generate, preshared_key: PskChoice::Keep } }), 101);
        assert!(o.result.ok, "{}", o.result.message);
        assert!(f.calls.iter().any(|c| c.ends_with("--force")));
        assert!(text(&f, &cfg.files.firewall).contains("src = \"guest\""));
        // wgd not deployed: a clear error
        let mut g = VFake::default();
        let o = handle(&cfg, &mut g, &env(Request::VpnClient { change: imported("split") }), 102);
        assert!(!o.result.ok && o.result.message.contains("deploy vpn"), "{}", o.result.message);
        assert!(g.files.is_empty(), "no key written");
    }

    // ------------------------------------------------------------------ Dynamic DNS

    fn dsettings(provider: &str) -> crate::ddns::Settings {
        crate::ddns::Settings {
            enabled: true, provider: provider.into(), hostname: "myrouter.duckdns.org".into(), ipv4: true, ipv6: false,
            interval_s: 300, force_days: 25, zone: String::new(), proxied: false, ttl: 1, server: "dynupdate.no-ip.com".into(),
            username: "me".into(), url: String::new(),
        }
    }

    #[test]
    fn ddns_set_secret_unit_and_guards() {
        use crate::ddns::{DdnsChange, SecretChoice};
        let cfg = Config::default();
        let mut f = VFake { active: false, ..Default::default() };
        f.files.insert(cfg.files.ddns.clone(), (b"# ddns\nenabled = false\n".to_vec(), 0o644));
        f.files.insert(cfg.files.ddns_secret.clone(), (Vec::new(), 0o600));
        // on without a token: refused
        let o = handle(&cfg, &mut f, &env(Request::Ddns { change: DdnsChange::Set { settings: dsettings("duckdns"), secret: SecretChoice::Keep } }), 1);
        assert!(!o.result.ok && o.result.message.contains("token"), "{}", o.result.message);
        let o = handle(&cfg, &mut f, &env(Request::Ddns { change: DdnsChange::Set { settings: dsettings("duckdns"), secret: SecretChoice::Set("tok-777".into()) } }), 2);
        assert!(o.result.ok, "{}", o.result.message);
        assert_eq!(f.files[&cfg.files.ddns_secret], (b"tok-777\n".to_vec(), 0o600));
        let t = text(&f, &cfg.files.ddns);
        assert!(t.starts_with("# ddns\n") && t.contains("provider = \"duckdns\"") && !t.contains("tok-777"), "{t}");
        assert!(!o.result.message.contains("tok-777"));
        assert!(f.calls.iter().any(|c| c.contains("ddnsd --check-config")) && f.calls.iter().any(|c| c.ends_with("enable --now ddnsd.service")), "{:?}", f.calls);
        // another provider without the token again: refused (never send the stored token elsewhere)
        let o = handle(&cfg, &mut f, &env(Request::Ddns { change: DdnsChange::Set { settings: { let mut s = dsettings("dyndns2"); s.hostname = "me.ddns.net".into(); s }, secret: SecretChoice::Keep } }), 3);
        assert!(!o.result.ok && o.result.message.contains("again"), "{}", o.result.message);
        // running: a change restarts it, update now reloads, off disables
        f.active = true;
        f.calls.clear();
        let mut s2 = dsettings("duckdns");
        s2.ipv6 = true;
        let o = handle(&cfg, &mut f, &env(Request::Ddns { change: DdnsChange::Set { settings: s2, secret: SecretChoice::Keep } }), 4);
        assert!(o.result.ok && f.calls.iter().any(|c| c.ends_with("restart ddnsd.service")), "{} {:?}", o.result.message, f.calls);
        let o = handle(&cfg, &mut f, &env(Request::Ddns { change: DdnsChange::UpdateNow }), 5);
        assert!(o.result.ok && f.calls.iter().any(|c| c.ends_with("reload ddnsd.service")));
        f.calls.clear();
        let o = handle(&cfg, &mut f, &env(Request::Ddns { change: DdnsChange::Enable { enabled: false } }), 6);
        assert!(o.result.ok && f.calls.iter().any(|c| c.ends_with("disable --now ddnsd.service")), "{:?}", f.calls);
        assert!(text(&f, &cfg.files.ddns).contains("enabled = false"));
        // a checker refusal puts the old secret back
        f.fail.push("/usr/local/bin/ddnsd --check-config".into());
        let o = handle(&cfg, &mut f, &env(Request::Ddns { change: DdnsChange::Set { settings: dsettings("duckdns"), secret: SecretChoice::Set("tok-888".into()) } }), 7);
        assert!(!o.result.ok);
        assert_eq!(f.files[&cfg.files.ddns_secret].0, b"tok-777\n".to_vec());
        // not installed
        let mut g = VFake::default();
        assert!(!handle(&cfg, &mut g, &env(Request::Ddns { change: DdnsChange::UpdateNow }), 8).result.ok);
    }
}
