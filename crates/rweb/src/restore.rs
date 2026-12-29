//! The root half of backup and restore (`rweb apply`). rweb stages an uploaded bundle as
//! `<state>/restore/<id>.json`; everything there is untrusted, so it is read without following
//! links and parsed again from scratch against the fixed catalog (backup.rs).
//!
//! - **check** (`RestoreCheck`): every changed TOML file goes to a private temporary directory
//!   (`/tmp` is private to rweb-apply.service) and through its daemon's checker; nothing else.
//! - **restore** (`Restore`): the admin password is checked against rweb.passwd here, then the
//!   same checks; only if all pass, every changed file is installed (`<file>.prev` keeps the old
//!   one), all or nothing: a failed install puts back the files already replaced. Then the
//!   daemons concerned restart; the firewall goes through rfw's rollback (Confirm).
//! - **backup with the secrets** (`Backup`): the password, then the catalog with the 0600 files,
//!   into `<state>/backups/<id>.json` (0600, owned by rweb's user) for one download.

use crate::apply::{self, Sys};
use crate::auth;
use crate::backup::{self, Daemon, Item, Kind, Secret};
use crate::config::Config;
use crate::pending;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// A file the restore would write.
struct Planned {
    item: Item,
    content: String,
    /// The installed file now (None: it does not exist yet).
    current: Option<Vec<u8>>,
}

/// The admin password, checked against rweb.passwd by root itself: the unprivileged page alone
/// can neither restore nor read the secrets.
fn verify_password(cfg: &Config, sys: &dyn Sys, password: &str) -> Result<(), String> {
    let hash = sys.read(&cfg.passwd_file).ok().and_then(|b| String::from_utf8(b).ok()).map(|t| t.trim().to_string()).unwrap_or_default();
    if !hash.starts_with("$argon2") {
        return Err("no admin password is set (sudo rweb passwd): nothing was changed".into());
    }
    if password.is_empty() || password.len() > 256 || !auth::verify_password(&hash, password) {
        return Err("wrong admin password: nothing was changed".into());
    }
    Ok(())
}

fn staged_path(cfg: &Config, staged: &str) -> Result<PathBuf, String> {
    if !pending::valid_id(staged) {
        return Err("bad staged backup id".into());
    }
    let dir = pending::restore_dir(&cfg.state_dir);
    pending::real_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    Ok(dir.join(format!("{staged}.json")))
}

/// Read and check the staged bundle; the files a restore would change, and notes on the rest.
fn plan(cfg: &Config, sys: &dyn Sys, staged: &str) -> Result<(Vec<Planned>, Vec<String>), String> {
    let path = staged_path(cfg, staged)?;
    let bytes = sys.read_untrusted(&path, backup::MAX_BUNDLE_BYTES as u64).map_err(|e| format!("the uploaded backup is gone or unreadable ({e}); upload it again"))?;
    let (bundle, items) = backup::parse(cfg, &bytes)?;
    let mut planned = Vec::new();
    let mut notes = Vec::new();
    for item in items {
        let content = bundle.files.get(&item.name).cloned().unwrap_or_default();
        if item.kind == Kind::Toml(Daemon::Rweb) {
            notes.push(format!("{}: not restored from the web page (it says what the page may change)", item.name));
            continue;
        }
        let current = sys.read(&item.path).ok();
        if current.as_deref() == Some(content.as_bytes()) {
            notes.push(format!("{}: unchanged", item.name));
            continue;
        }
        if let Kind::Toml(d) = item.kind {
            // a daemon that is not installed here: its file is skipped, not written
            if current.is_none() && d.checker(cfg).is_some_and(|(prog, _)| !sys.exists(&prog)) {
                notes.push(format!("{}: skipped, {} is not installed here", item.name, d.label()));
                continue;
            }
            let cur = current.as_ref().and_then(|b| std::str::from_utf8(b).ok());
            backup::path_rule(cfg, &item.name, cur, &content)?;
        }
        planned.push(Planned { item, content, current });
    }
    Ok((planned, notes))
}

/// Every changed TOML file through its daemon's checker, in a private temporary directory.
fn check_all(cfg: &Config, sys: &mut dyn Sys, id: &str, planned: &[Planned]) -> Result<Vec<String>, String> {
    let tmp = std::env::temp_dir().join(format!("rweb-restore-{id}"));
    sys.remove_tree(&tmp);
    sys.make_dir(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let mut lines = Vec::new();
    let mut failed = Vec::new();
    for (i, p) in planned.iter().enumerate() {
        match p.item.kind {
            Kind::Toml(d) => {
                let Some((prog, arg)) = d.checker(cfg) else { continue };
                let base = p.item.path.file_name().and_then(|n| n.to_str()).unwrap_or("config.toml");
                let cand = tmp.join(format!("{i}-{base}"));
                if let Err(e) = sys.write(&cand, p.content.as_bytes(), 0o600) {
                    failed.push(format!("{}: cannot write a candidate: {e}", p.item.name));
                    continue;
                }
                let c = cand.to_string_lossy().into_owned();
                match sys.run(&prog, &[arg, &c]) {
                    (true, _) => lines.push(format!("{}: {} accepts it", p.item.name, d.label())),
                    (false, out) => failed.push(format!("{}: {} rejects it: {out}", p.item.name, d.label())),
                }
            }
            Kind::Secret(s) => lines.push(format!("{}: a valid {}", p.item.name, s.label())),
        }
    }
    sys.remove_tree(&tmp);
    if failed.is_empty() { Ok(lines) } else { Err(format!("nothing was changed. {}", failed.join("; "))) }
}

fn summary(planned: &[Planned], notes: &[String], checks: &[String]) -> String {
    let mut parts: Vec<String> = checks.to_vec();
    parts.extend(notes.iter().filter(|n| !n.ends_with(": unchanged")).cloned());
    format!("{} to restore. {}", crate::ui::count(planned.len(), "file"), parts.join("; "))
}

/// `RestoreCheck`: the checks only (this request's id is the staged bundle's).
pub fn check(cfg: &Config, sys: &mut dyn Sys, id: &str) -> Result<String, String> {
    let (planned, notes) = plan(cfg, sys, id)?;
    let checks = check_all(cfg, sys, id, &planned)?;
    Ok(summary(&planned, &notes, &checks))
}

fn mode_for(item: &Item, current: Option<u32>) -> u32 {
    current.unwrap_or(match item.kind {
        Kind::Toml(_) => 0o644,
        Kind::Secret(Secret::Passwd) => 0o640,
        Kind::Secret(_) => 0o600,
    })
}

/// Install every planned file, all or nothing.
fn install_all(sys: &mut dyn Sys, planned: &[Planned]) -> Result<(), String> {
    let mut done: Vec<(&Planned, bool)> = Vec::new();
    for p in planned {
        let path = &p.item.path;
        let new = apply::with_suffix(path, ".rweb-new");
        let prev = apply::with_suffix(path, ".prev");
        let mode = mode_for(&p.item, sys.mode(path));
        let step = (|| -> std::io::Result<()> {
            sys.write(&new, p.content.as_bytes(), mode)?;
            if p.current.is_some() {
                sys.copy(path, &prev)?;
            }
            sys.rename(&new, path)
        })();
        if let Err(e) = step {
            let _ = sys.remove(&new);
            for (q, had) in done.iter().rev() {
                let qp = &q.item.path;
                let _ = if *had { sys.copy(&apply::with_suffix(qp, ".prev"), qp) } else { sys.remove(qp) };
            }
            return Err(format!("installing {}: {e}; the files already restored were put back, nothing changed", path.display()));
        }
        done.push((p, p.current.is_some()));
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Effect {
    Restart(String),
    RestartLimit(String),
    Switch(String, bool),
    Firewall(PathBuf),
    Passwd,
}

fn effects(cfg: &Config, p: &Planned) -> Vec<Effect> {
    let c = &cfg.commands;
    match p.item.kind {
        Kind::Toml(d) => match d {
            Daemon::Apd => vec![Effect::Restart(c.apd_unit.clone())],
            Daemon::Routerd => vec![Effect::Restart(c.routerd_unit.clone())],
            Daemon::Wand => vec![Effect::Restart(c.wand_unit.clone())],
            Daemon::Wgd => vec![Effect::Restart(c.wgd_unit.clone())],
            Daemon::Mdnsd => vec![Effect::Restart(c.mdnsd_unit.clone())],
            Daemon::Ledd => vec![Effect::Restart(c.ledd_unit.clone())],
            Daemon::Ddnsd => vec![Effect::Restart(c.ddnsd_unit.clone())],
            Daemon::Botd => vec![Effect::RestartLimit(c.botd_unit.clone())],
            Daemon::Alertd => vec![Effect::RestartLimit(c.alertd_unit.clone())],
            Daemon::Sqmd => vec![Effect::Switch(c.sqmd_unit.clone(), apply::enabled_in(&p.content))],
            Daemon::Upnpd => vec![Effect::Switch(c.upnpd_unit.clone(), apply::enabled_in(&p.content))],
            Daemon::Firewall => vec![Effect::Firewall(p.item.path.clone())],
            Daemon::Rweb => vec![],
        },
        Kind::Secret(s) => match s {
            Secret::Psk => vec![Effect::Restart(c.apd_unit.clone())],
            Secret::WgKey => vec![Effect::Restart(c.wgd_unit.clone())],
            Secret::Ddns => vec![Effect::Restart(c.ddnsd_unit.clone())],
            Secret::Token { botd, alertd } => {
                let mut v = Vec::new();
                if botd {
                    v.push(Effect::RestartLimit(c.botd_unit.clone()));
                }
                if alertd {
                    v.push(Effect::RestartLimit(c.alertd_unit.clone()));
                }
                v
            }
            Secret::Webhook => vec![Effect::RestartLimit(c.alertd_unit.clone())],
            Secret::Passwd => vec![Effect::Passwd],
        },
    }
}

/// `Restore`: password, checks, install, restarts. The staged bundle is removed once restored.
pub fn restore(cfg: &Config, sys: &mut dyn Sys, id: &str, staged: &str, password: &str, now: u64, deadline: &mut Option<u64>) -> Result<String, String> {
    verify_password(cfg, sys, password)?;
    let (planned, notes) = plan(cfg, sys, staged)?;
    let staged_file = staged_path(cfg, staged)?;
    if planned.is_empty() {
        let _ = sys.remove(&staged_file);
        return Ok(format!("nothing to restore: {}", notes.join("; ")));
    }
    check_all(cfg, sys, id, &planned)?;
    install_all(sys, &planned)?;
    let _ = sys.remove(&staged_file);
    let mut fx: Vec<Effect> = planned.iter().flat_map(|p| effects(cfg, p)).collect();
    fx.sort();
    fx.dedup();
    let mut msgs = vec![format!("restored {} (previous versions: <file>.prev)", crate::ui::count(planned.len(), "file"))];
    let mut failed = Vec::new();
    for e in fx {
        let r = match &e {
            Effect::Restart(u) => apply::restart_if_running(cfg, sys, u),
            Effect::RestartLimit(u) => apply::restart_resetting_limit(cfg, sys, u),
            Effect::Switch(u, on) => apply::switch_unit(cfg, sys, u, *on),
            Effect::Firewall(p) => apply::activate_firewall(cfg, sys, id, p, now, deadline),
            Effect::Passwd => Ok("the restored admin password applies after rweb restarts (sudo systemctl restart rweb)".into()),
        };
        match r {
            Ok(m) => msgs.push(m),
            Err(m) => failed.push(m),
        }
    }
    if failed.is_empty() {
        Ok(msgs.join("; "))
    } else {
        *deadline = None;
        Err(format!("{}, but {}", msgs.join("; "), failed.join("; ")))
    }
}

/// `Backup`: the full catalog with the secrets, for one download by rweb.
pub fn backup_with_secrets(cfg: &Config, sys: &mut dyn Sys, id: &str, password: &str, now: u64) -> Result<String, String> {
    verify_password(cfg, sys, password)?;
    let mut items = backup::catalog(cfg);
    if let Some(dir) = cfg.files.wg_key.parent() {
        if let Ok(names) = sys.list(dir) {
            items.extend(backup::wg_psk_items(cfg, &names));
        }
    }
    let mut files = BTreeMap::new();
    for it in &items {
        let Ok(b) = sys.read(&it.path) else { continue };
        match String::from_utf8(b) {
            Ok(t) if t.len() <= backup::MAX_FILE_BYTES => {
                files.insert(it.name.clone(), t);
            }
            _ => {}
        }
    }
    if files.is_empty() {
        return Err("no settings files found".into());
    }
    let secrets = items.iter().filter(|i| i.secret() && files.contains_key(&i.name)).count();
    let n = files.len();
    let host = crate::status::hostname(&cfg.status.proc_root).unwrap_or_else(|| "router".into());
    let data = backup::Bundle::new(&host, now, true, files).to_json();
    let dir = pending::backups_dir(&cfg.state_dir);
    pending::real_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let owner = sys.owner(&cfg.state_dir).map_err(|e| format!("{}: {e}", cfg.state_dir.display()))?;
    sys.write_owned(&dir.join(format!("{id}.json")), &data, 0o600, owner).map_err(|e| format!("writing the backup: {e}"))?;
    Ok(format!("backup ready for one download within {} min ({n} files, {secrets} of them secret)", backup::KEEP_S / 60))
}

/// Removes staged uploads and prepared backups older than backup::KEEP_S (rweb side, on page loads).
pub fn prune(state: &Path, now: u64) {
    for dir in [pending::restore_dir(state), pending::backups_dir(state)] {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_none_or(|d| now.saturating_sub(d.as_secs()) > backup::KEEP_S);
            if old {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}
