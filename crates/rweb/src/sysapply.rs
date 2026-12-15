//! `rweb apply` (root) for the System pages: the time zone, the scheduled reboot, the admin
//! password and the session timeout. Like apply.rs, all system access goes through `Sys`.

use crate::apply::{Sys, activate_firewall, restart_if_running, with_suffix};
use crate::config::Config;
use crate::edit;
use std::path::Path;

/// `timedatectl set-timezone ZONE` for a zone that exists in the zone database; then the
/// firewall is applied again when parental-control times depend on the zone (rfw converts them
/// to UTC when it loads them), and ledd restarts (its night mode follows the clock).
pub fn time_zone(cfg: &Config, sys: &mut dyn Sys, id: &str, zone: &str, now: u64, deadline: &mut Option<u64>) -> Result<String, String> {
    if !rtime::valid_name(zone) {
        return Err(format!("{zone:?} is not a time zone name"));
    }
    let file = cfg.status.zoneinfo.join(zone);
    let bytes = sys.read(&file).map_err(|_| format!("{zone} is not in the zone database ({})", cfg.status.zoneinfo.display()))?;
    rtime::Tz::parse(&bytes, zone).map_err(|e| format!("{zone}: {e}"))?;
    let tdc = cfg.commands.timedatectl.clone();
    match sys.run(&tdc, &["set-timezone", zone]) {
        (true, _) => {}
        (false, out) => return Err(format!("timedatectl set-timezone failed: {out}")),
    }
    let mut msgs = vec![format!("time zone set to {zone}")];
    let fw = sys.read(&cfg.files.firewall).ok().and_then(|b| String::from_utf8(b).ok());
    let timed = fw.as_deref().and_then(|t| edit::parse_doc(t).ok()).is_some_and(|d| crate::policy::profiles(&d, None).iter().any(|p| !p.windows.is_empty() && !p.macs.is_empty()));
    if timed {
        match activate_firewall(cfg, sys, id, &cfg.files.firewall, now, deadline) {
            Ok(m) => msgs.push(format!("parental-control times re-applied: {m}")),
            Err(e) => msgs.push(format!("but the firewall could not be re-applied ({e}): parental-control times still use the old zone until rfw applies again")),
        }
    }
    if let Ok(m) = restart_if_running(cfg, sys, &cfg.commands.ledd_unit) {
        if m.ends_with("restarted") {
            msgs.push(m);
        }
    }
    msgs.push("apd notices the new zone within 10 s".into());
    Ok(msgs.join("; "))
}

/// The OnCalendar= value and the comment rweb reads back: `Mon,Wed *-*-* 04:00:00`.
pub fn on_calendar(days: &[String], at: &str) -> Result<String, String> {
    let d = rtime::Days::parse(days)?;
    let m = rtime::parse_hm(at, false)?;
    let names: Vec<&str> = (0..7u8).filter(|i| d.has(*i)).map(|i| rtime::DAY_SHORT[usize::from(i)]).collect();
    let day_part = if d == rtime::Days::ALL { String::new() } else { format!("{} ", names.join(",")) };
    Ok(format!("{day_part}*-*-* {:02}:{:02}:00", m / 60, m % 60))
}

/// The board has no RTC: each boot starts with an old clock, and when wand sets the real time the
/// clock jumps past the scheduled time, which systemd counts as elapsed. Without the uptime guard the
/// timer fired again ~13 s into every boot: a reboot loop (seen on the board 2026-12-15). The guard
/// skips any run in the first 15 minutes after boot; the next scheduled day reboots normally.
pub const REBOOT_SERVICE: &str = "# rweb-reboot.service: the scheduled reboot set on the router's web page (System). Written by `rweb apply`.\n[Unit]\nDescription=Scheduled reboot (router web page)\n\n[Service]\nType=oneshot\n# never in the first 15 min after boot (no RTC: the clock jumps past the scheduled time at boot)\nExecCondition=/bin/sh -c 'test \"$(cut -d. -f1 /proc/uptime)\" -ge 900'\nExecStart=/usr/bin/systemctl reboot\n";

pub fn reboot_timer_text(days: &[String], at: &str) -> Result<String, String> {
    let cal = on_calendar(days, at)?;
    let keys = rtime::Days::parse(days)?.keys().join(",");
    Ok(format!(
        "# rweb-reboot.timer: the scheduled reboot set on the router's web page (System). Written by `rweb apply`.\n# rweb: days={keys} at={at}\n[Unit]\nDescription=Scheduled reboot (router web page)\n\n[Timer]\nOnCalendar={cal}\n# a reboot missed while the router was off is not made up at boot\nPersistent=false\nAccuracySec=1min\n\n[Install]\nWantedBy=timers.target\n"
    ))
}

/// The schedule written in the timer file: (days, "HH:MM").
pub fn read_reboot_timer(text: &str) -> Option<(Vec<String>, String)> {
    let l = text.lines().find_map(|l| l.strip_prefix("# rweb: "))?;
    let mut days = None;
    let mut at = None;
    for part in l.split_whitespace() {
        if let Some(d) = part.strip_prefix("days=") {
            days = Some(d.split(',').map(str::to_string).collect::<Vec<_>>());
        } else if let Some(a) = part.strip_prefix("at=") {
            at = Some(a.to_string());
        }
    }
    let (days, at) = (days?, at?);
    rtime::Days::parse(&days).ok()?;
    rtime::parse_hm(&at, false).ok()?;
    Some((days, at))
}

pub fn reboot_schedule(cfg: &Config, sys: &mut dyn Sys, days: &[String], at: Option<&str>) -> Result<String, String> {
    let sc = cfg.commands.systemctl.clone();
    let unit = cfg.files.reboot_timer.file_name().and_then(|n| n.to_str()).unwrap_or("rweb-reboot.timer").to_string();
    match at {
        Some(at) => {
            let timer = reboot_timer_text(days, at)?;
            sys.write(&cfg.files.reboot_service, REBOOT_SERVICE.as_bytes(), 0o644).map_err(|e| format!("writing {}: {e}", cfg.files.reboot_service.display()))?;
            sys.write(&cfg.files.reboot_timer, timer.as_bytes(), 0o644).map_err(|e| format!("writing {}: {e}", cfg.files.reboot_timer.display()))?;
            let _ = sys.run(&sc, &["daemon-reload"]);
            match sys.run(&sc, &["enable", "--now", &unit]) {
                (true, _) => {}
                (false, out) => return Err(format!("{unit} could not be enabled: {out}")),
            }
            // a changed time: the running timer picks it up when restarted
            let _ = sys.run(&sc, &["restart", &unit]);
            Ok(format!("scheduled reboot: {} at {at} ({})", rtime::Days::parse(days)?.label(), on_calendar(days, at)?))
        }
        None => {
            let _ = sys.run(&sc, &["disable", "--now", &unit]);
            for p in [&cfg.files.reboot_timer, &cfg.files.reboot_service] {
                if sys.exists(p) {
                    let _ = sys.remove(p);
                }
            }
            let _ = sys.run(&sc, &["daemon-reload"]);
            Ok("scheduled reboot off".into())
        }
    }
}

/// The admin password: the current one checked here against rweb.passwd, the new argon2id hash
/// (made by the page) installed 0640, rweb restarted (it reads the credential at start; every
/// session ends).
pub fn admin_password(cfg: &Config, sys: &mut dyn Sys, current: &str, new_hash: &str) -> Result<String, String> {
    let have = sys.read(&cfg.passwd_file).map_err(|e| format!("{}: {e}", cfg.passwd_file.display()))?;
    let have = String::from_utf8_lossy(&have).trim().to_string();
    if !have.starts_with("$argon2") || current.len() > 256 || !crate::auth::verify_password(&have, current) {
        return Err("the current admin password is wrong: nothing changed".into());
    }
    let h = new_hash.trim();
    if !h.starts_with("$argon2id$") || h.len() > 200 || h.contains(char::is_whitespace) {
        return Err("the new password's hash is not an argon2id hash".into());
    }
    if crate::auth::verify_password(h, current) {
        return Err("the new password is the current one".into());
    }
    sys.write(&cfg.passwd_file, format!("{h}\n").as_bytes(), 0o640).map_err(|e| format!("writing {}: {e}", cfg.passwd_file.display()))?;
    let r = restart_if_running(cfg, sys, &cfg.commands.rweb_unit)?;
    Ok(format!("admin password changed; {r} (log in again)"))
}

/// Session idle timeout limits (5 min to 12 h; never above session_max_s).
pub const IDLE_MIN_S: u64 = 300;
pub const IDLE_MAX_S: u64 = 12 * 3600;

/// The example's own comment on `session_idle_s` ("# log out after 30 min without a request")
/// follows the new value; any other comment is the admin's and stays as written.
fn refresh_idle_comment(text: &str, idle_s: u64) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        if t.starts_with("session_idle_s") {
            if let Some(i) = line.find("# log out after ") {
                let rest = &line[i + "# log out after ".len()..];
                if let Some(j) = rest.find(" min") {
                    if rest[..j].chars().all(|c| c.is_ascii_digit()) && j > 0 {
                        out.push_str(&line[..i]);
                        out.push_str(&format!("# log out after {} min", idle_s / 60));
                        out.push_str(&rest[j + " min".len()..]);
                        continue;
                    }
                }
            }
        }
        out.push_str(line);
    }
    out
}

/// rweb.toml's `session_idle_s`, edited here on the current file (comments kept), checked with
/// `rweb check-config`, rweb restarted.
pub fn session_timeout(cfg: &Config, sys: &mut dyn Sys, idle_s: u64) -> Result<String, String> {
    if !(IDLE_MIN_S..=IDLE_MAX_S).contains(&idle_s) || idle_s > cfg.session_max_s {
        return Err(format!("the timeout is {} to {} minutes", IDLE_MIN_S / 60, IDLE_MAX_S.min(cfg.session_max_s) / 60));
    }
    let path: &Path = &cfg.files.rweb;
    let cur = match sys.read(path) {
        Ok(b) => String::from_utf8(b).map_err(|_| format!("{} is not UTF-8", path.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "# /etc/rustino/rweb.toml: rweb (see rweb example)\n".to_string(),
        Err(e) => return Err(format!("{}: {e}", path.display())),
    };
    let mut doc = edit::parse_doc(&cur)?;
    edit::set_value(&mut doc, "session_idle_s", toml_edit::Value::from(idle_s as i64))?;
    let new = refresh_idle_comment(&doc.to_string(), idle_s);
    // only that key may differ
    let strip = |t: &str| -> Result<toml::Table, String> {
        let mut x: toml::Table = toml::from_str(t).map_err(|e| e.message().to_string())?;
        x.remove("session_idle_s");
        Ok(x)
    };
    if strip(&cur)? != strip(&new)? {
        return Err("refused: rweb.toml would change elsewhere".into());
    }
    if new == cur {
        return Err("the session timeout is already that".into());
    }
    let cand = with_suffix(path, ".rweb-new");
    sys.write(&cand, new.as_bytes(), 0o644).map_err(|e| format!("writing {}: {e}", cand.display()))?;
    let c = cand.to_string_lossy().into_owned();
    let (ok, out) = sys.run(&cfg.commands.rweb, &["check-config", &c]);
    if !ok {
        let _ = sys.remove(&cand);
        return Err(format!("rweb check-config refused it: {out}"));
    }
    if sys.exists(path) {
        let _ = sys.copy(path, &with_suffix(path, ".rweb-bak"));
    }
    sys.rename(&cand, path).map_err(|e| format!("installing {}: {e}", path.display()))?;
    let r = restart_if_running(cfg, sys, &cfg.commands.rweb_unit)?;
    Ok(format!("sessions now end after {} min without a request; {r} (log in again)", idle_s / 60))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::io;
    use std::path::PathBuf;

    #[derive(Default)]
    struct Fake {
        files: HashMap<PathBuf, Vec<u8>>,
        calls: Vec<String>,
        fail: Vec<String>,
        active: Vec<String>,
    }

    impl Sys for Fake {
        fn run(&mut self, prog: &Path, args: &[&str]) -> (bool, String) {
            let line = format!("{} {}", prog.display(), args.join(" "));
            self.calls.push(line.clone());
            if args.first() == Some(&"is-active") {
                return (self.active.iter().any(|u| args.contains(&u.as_str())), String::new());
            }
            let f = self.fail.iter().any(|x| line.starts_with(x.as_str()));
            (!f, if f { "bad".into() } else { String::new() })
        }
        fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
            self.files.get(path).cloned().ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
        }
        fn write(&mut self, path: &Path, data: &[u8], _mode: u32) -> io::Result<()> {
            self.files.insert(path.into(), data.to_vec());
            Ok(())
        }
        fn copy(&mut self, from: &Path, to: &Path) -> io::Result<()> {
            let d = self.read(from)?;
            self.files.insert(to.into(), d);
            Ok(())
        }
        fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
            let d = self.files.remove(from).ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
            self.files.insert(to.into(), d);
            Ok(())
        }
        fn remove(&mut self, path: &Path) -> io::Result<()> {
            self.files.remove(path);
            Ok(())
        }
        fn exists(&self, path: &Path) -> bool {
            self.files.contains_key(path)
        }
    }

    fn kolkata() -> Vec<u8> {
        std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/../rtime/testdata/Asia_Kolkata.tzif")).unwrap()
    }

    #[test]
    fn time_zone_checked_set_and_firewall_reapplied() {
        let cfg = Config::default();
        let mut s = Fake::default();
        s.files.insert(PathBuf::from("/usr/share/zoneinfo/Asia/Kolkata"), kolkata());
        let mut dl = None;
        // no parental times: only timedatectl
        let m = time_zone(&cfg, &mut s, "000000000001-00000000", "Asia/Kolkata", 100, &mut dl).unwrap();
        assert!(m.starts_with("time zone set to Asia/Kolkata"), "{m}");
        assert_eq!(s.calls, ["/usr/bin/timedatectl set-timezone Asia/Kolkata", "/usr/bin/systemctl is-active --quiet ledd.service"]);
        assert_eq!(dl, None);
        // with a profile that has times: the firewall goes through rfw's rollback again
        s.files.insert(PathBuf::from("/etc/rustino/firewall.toml"), b"[[profile]]\nname = \"k\"\nmacs = [\"02:00:00:00:00:01\"]\n[[profile.allow]]\ndays = [\"mon\"]\nfrom = \"07:00\"\nto = \"21:00\"\n".to_vec());
        s.calls.clear();
        let m = time_zone(&cfg, &mut s, "000000000001-00000000", "Asia/Kolkata", 100, &mut dl).unwrap();
        assert!(m.contains("parental-control times re-applied") && dl == Some(220), "{m}");
        assert!(s.calls.iter().any(|c| c.starts_with("/usr/bin/systemd-run --scope") && c.ends_with("apply --confirm 120")), "{:?}", s.calls);
        for bad in ["../../etc/passwd", "Asia/Nowhere", "", "Asia Kolkata"] {
            assert!(time_zone(&cfg, &mut s, "x", bad, 100, &mut dl).is_err(), "{bad}");
        }
        s.fail.push("/usr/bin/timedatectl".into());
        assert!(time_zone(&cfg, &mut s, "x", "Asia/Kolkata", 100, &mut dl).unwrap_err().contains("timedatectl"));
    }

    #[test]
    fn reboot_timer_written_enabled_and_removed() {
        let cfg = Config::default();
        let mut s = Fake::default();
        let d: Vec<String> = vec!["sun".into(), "wed".into()];
        let m = reboot_schedule(&cfg, &mut s, &d, Some("04:30")).unwrap();
        assert!(m.contains("Wed, Sun at 04:30") && m.contains("Wed,Sun *-*-* 04:30:00"), "{m}");
        let t = String::from_utf8(s.files[Path::new("/etc/systemd/system/rweb-reboot.timer")].clone()).unwrap();
        assert!(t.contains("OnCalendar=Wed,Sun *-*-* 04:30:00") && t.contains("Persistent=false"), "{t}");
        assert_eq!(read_reboot_timer(&t), Some((vec!["wed".to_string(), "sun".to_string()], "04:30".to_string())));
        assert!(s.files.contains_key(Path::new("/etc/systemd/system/rweb-reboot.service")));
        assert!(s.calls.contains(&"/usr/bin/systemctl enable --now rweb-reboot.timer".to_string()));
        assert_eq!(on_calendar(&["all".into()], "03:00").unwrap(), "*-*-* 03:00:00");
        assert!(reboot_schedule(&cfg, &mut s, &d, Some("25:00")).is_err());
        assert!(reboot_schedule(&cfg, &mut s, &["funday".into()], Some("04:00")).is_err());
        let m = reboot_schedule(&cfg, &mut s, &[], None).unwrap();
        assert_eq!(m, "scheduled reboot off");
        assert!(!s.files.contains_key(Path::new("/etc/systemd/system/rweb-reboot.timer")));
        assert!(s.calls.contains(&"/usr/bin/systemctl disable --now rweb-reboot.timer".to_string()));
        assert_eq!(read_reboot_timer("# rweb: days=funday at=04:00"), None);
    }

    #[test]
    fn idle_comment_follows_the_value_but_not_a_custom_one() {
        let t = "listen = \"x\"\nsession_idle_s = 3600                    # log out after 30 min without a request\n";
        assert_eq!(refresh_idle_comment(t, 3600), "listen = \"x\"\nsession_idle_s = 3600                    # log out after 60 min without a request\n");
        let mine = "session_idle_s = 3600 # half an hour\n";
        assert_eq!(refresh_idle_comment(mine, 3600), mine);
    }

    #[test]
    fn reboot_service_never_runs_right_after_boot() {
        assert!(REBOOT_SERVICE.contains("ExecCondition=/bin/sh -c 'test \"$(cut -d. -f1 /proc/uptime)\" -ge 900'"));
        assert!(REBOOT_SERVICE.find("ExecCondition").unwrap() < REBOOT_SERVICE.find("ExecStart").unwrap());
    }

    #[test]
    fn admin_password_needs_the_current_one() {
        let cfg = Config::default();
        let mut s = Fake { active: vec!["rweb.service".into()], ..Default::default() };
        let cur = crate::auth::hash_password("the old password").unwrap();
        s.files.insert(cfg.passwd_file.clone(), format!("{cur}\n").into_bytes());
        let new = crate::auth::hash_password("a brand new password").unwrap();
        assert!(admin_password(&cfg, &mut s, "wrong password", &new).unwrap_err().contains("wrong"));
        assert!(admin_password(&cfg, &mut s, "the old password", "not a hash").is_err());
        assert!(admin_password(&cfg, &mut s, "the old password", &cur).unwrap_err().contains("current one"));
        let m = admin_password(&cfg, &mut s, "the old password", &new).unwrap();
        assert!(m.contains("rweb.service restarted"), "{m}");
        let have = String::from_utf8(s.files[&cfg.passwd_file].clone()).unwrap();
        assert!(crate::auth::verify_password(have.trim(), "a brand new password"));
    }

    #[test]
    fn session_timeout_only_that_key() {
        let cfg = Config::default();
        let mut s = Fake::default();
        s.files.insert(cfg.files.rweb.clone(), b"# mine\nlisten = \"10.42.0.1:80\"\nsession_idle_s = 1800 # half an hour\n".to_vec());
        let m = session_timeout(&cfg, &mut s, 3600).unwrap();
        assert!(m.contains("60 min"), "{m}");
        assert_eq!(String::from_utf8(s.files[&cfg.files.rweb].clone()).unwrap(), "# mine\nlisten = \"10.42.0.1:80\"\nsession_idle_s = 3600 # half an hour\n");
        assert!(s.calls.iter().any(|c| c.starts_with("/usr/local/bin/rweb check-config ")));
        assert!(session_timeout(&cfg, &mut s, 60).is_err() && session_timeout(&cfg, &mut s, 13 * 3600).is_err());
        assert!(session_timeout(&cfg, &mut s, 3600).unwrap_err().contains("already"));
        // a missing rweb.toml is created with just that key
        let mut s = Fake::default();
        session_timeout(&cfg, &mut s, 900).unwrap();
        assert!(String::from_utf8(s.files[&cfg.files.rweb].clone()).unwrap().contains("session_idle_s = 900"));
        let mut s = Fake { fail: vec!["/usr/local/bin/rweb check-config".into()], ..Default::default() };
        assert!(session_timeout(&cfg, &mut s, 900).unwrap_err().contains("refused"));
        assert!(!s.files.contains_key(&cfg.files.rweb));
    }
}
