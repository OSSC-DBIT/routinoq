//! rfw: the UNO Q router firewall. Zones, forwardings, rules and port forwards from
//! /etc/rustino/firewall.toml (firewall4's model), compiled to one nftables table (inet rustino)
//! and applied atomically, with optional apply-with-rollback for changes made over SSH.

mod config;
mod net;
mod nft;
mod rollback;
mod ruleset;
mod status;
mod sysctl;

use config::{Config, DEFAULT_PATH};
use nft::NftError;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const USAGE: &str = "usage: rfw [--config PATH] COMMAND
  check [PATH]           validate the config; as root also check the ruleset with nft -c
  show                   print the generated nftables ruleset
  apply [--confirm SEC]  load it atomically; with --confirm, roll back automatically unless
                         `rfw confirm` runs within SEC seconds (run that from a NEW ssh session)
  confirm                keep the rules of a pending `apply --confirm`
  status [--all]         rule counters, and any pending or last rollback
  sysctl                 set the router sysctls (forwarding, rp_filter, redirects, ...)
  stop                   remove rfw's table: no firewall and no NAT until the next apply
  example                print the default config (used when /etc/rustino/firewall.toml is absent)";

/// Print without panicking when stdout is gone (an SSH session that dropped).
macro_rules! say {
    ($($t:tt)*) => {{ let _ = writeln!(std::io::stdout(), $($t)*); }};
}
macro_rules! warn {
    ($($t:tt)*) => {{ let _ = writeln!(std::io::stderr(), $($t)*); }};
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut config_path: Option<PathBuf> = None;
    if args.first().map(String::as_str) == Some("--config") {
        if args.len() < 2 {
            warn!("{USAGE}");
            return ExitCode::from(2);
        }
        config_path = Some(PathBuf::from(args.remove(1)));
        args.remove(0);
    }
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["check"] => check(config_path.as_deref()),
        ["check", p] => check(Some(Path::new(p))),
        ["show"] => with_config(config_path.as_deref(), |c, _, clock| {
            let _ = std::io::stdout().write_all(ruleset::generate_at(c, clock).as_bytes());
            ExitCode::SUCCESS
        }),
        ["apply"] => apply(config_path.as_deref(), None),
        ["apply", "--confirm", s] => match s.parse::<u64>() {
            Ok(n) if (10..=3600).contains(&n) => apply(config_path.as_deref(), Some(n)),
            _ => {
                warn!("--confirm takes 10..3600 seconds");
                ExitCode::from(2)
            }
        },
        ["confirm"] => confirm(),
        ["status"] => status(false),
        ["status", "--all"] => status(true),
        ["sysctl"] => with_config(config_path.as_deref(), |c, _, _| sysctl_cmd(c)),
        ["stop"] => stop(),
        ["example"] => {
            let _ = std::io::stdout().write_all(config::EXAMPLE.as_bytes());
            ExitCode::SUCCESS
        }
        ["__watch", token, deadline] => watch(token, deadline),
        _ => {
            warn!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// The config and the clock its ruleset is generated for: now, but never before the config
/// file's modification time (no RTC: early at boot the clock can be far behind; parental
/// controls' daylight-saving periods start from this time).
fn with_config(path: Option<&Path>, f: impl FnOnce(&Config, &str, &ruleset::Clock) -> ExitCode) -> ExitCode {
    let (p, explicit) = match path {
        Some(p) => (p, true),
        None => (Path::new(DEFAULT_PATH), false),
    };
    match Config::load(p, explicit) {
        Ok((cfg, source)) => {
            let floor = std::fs::metadata(p).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
            let clock = ruleset::Clock::system(&cfg, floor);
            f(&cfg, &source, &clock)
        }
        Err(e) => {
            warn!("rfw: invalid config: {e}");
            ExitCode::from(2)
        }
    }
}

fn check(path: Option<&Path>) -> ExitCode {
    with_config(path, |cfg, source, clock| {
        say!(
            "config ok ({source}): {} zones, {} forwardings, {} rules, {} port forwards",
            cfg.zones.len(),
            cfg.forwardings.len(),
            cfg.rules.len(),
            cfg.redirects.len()
        );
        for z in &cfg.zones {
            let ifs: Vec<String> = z.interfaces.iter().map(|i| i.to_string()).collect();
            say!(
                "  zone {:<6} {:<22} input {:<6} forward {:<6}{}{}{}",
                z.name,
                ifs.join(","),
                z.input.name(),
                z.forward.name(),
                if z.masq { " masq" } else { "" },
                if z.masq6 { " masq6" } else { "" },
                if z.isolated { " isolated" } else { "" }
            );
        }
        if cfg.upnp {
            say!("  upnp: connections that upnpd DNATs from wan are accepted to lan ([upnp] enabled)");
        }
        for line in device_summary(cfg, clock) {
            say!("  {line}");
        }
        match nft::check(&ruleset::generate_at(cfg, clock)) {
            Ok(()) => {
                say!("nft -c: ruleset accepted by the kernel");
                ExitCode::SUCCESS
            }
            Err(NftError::NeedsRoot) => {
                say!("nft -c: skipped (needs root)");
                ExitCode::SUCCESS
            }
            Err(NftError::NotInstalled) => {
                say!("nft -c: skipped ({} not installed)", nft::NFT);
                ExitCode::SUCCESS
            }
            Err(e) => {
                warn!("nft -c: the ruleset was rejected:\n{e}");
                ExitCode::FAILURE
            }
        }
    })
}

fn apply(path: Option<&Path>, confirm: Option<u64>) -> ExitCode {
    with_config(path, |cfg, source, clock| {
        let text = ruleset::generate_at(cfg, clock);
        let state = rollback::default_state();
        let Some(secs) = confirm else {
            state.cancel();
            return match nft::apply(&text) {
                Ok(()) => {
                    say!("rfw: firewall applied ({source})");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    warn!("rfw: apply failed, the running firewall is unchanged: {e}");
                    ExitCode::FAILURE
                }
            };
        };
        let previous = match nft::snapshot() {
            Ok(s) => s,
            Err(e) => {
                warn!("rfw: cannot save the running firewall for rollback: {e}");
                return ExitCode::FAILURE;
            }
        };
        let pending = rollback::Pending { token: format!("{}-{}", std::process::id(), now_secs()), deadline: now_secs() + secs };
        if let Err(e) = state.begin(&previous, &pending) {
            warn!("rfw: {}: {e}", rollback::run_dir().display());
            return ExitCode::FAILURE;
        }
        if let Err(e) = nft::apply(&text) {
            state.cancel();
            warn!("rfw: apply failed, the running firewall is unchanged: {e}");
            return ExitCode::FAILURE;
        }
        if let Err(e) = spawn_watcher(&pending) {
            // without a watcher there is no rollback: undo now rather than risk a lockout
            let undo = nft::apply(&previous);
            state.cancel();
            warn!("rfw: cannot start the rollback watcher ({e}); restored the previous firewall: {undo:?}");
            return ExitCode::FAILURE;
        }
        say!("rfw: firewall applied ({source}). It rolls back in {secs} s unless confirmed.");
        say!("     Open a NEW ssh session to the board and run: sudo rfw confirm");
        ExitCode::SUCCESS
    })
}

/// `rfw check`'s lines about access control, parental controls, DMZ and IP-MAC binding.
fn device_summary(cfg: &Config, clock: &ruleset::Clock) -> Vec<String> {
    let mut v = Vec::new();
    if let Some(a) = &cfg.access {
        v.push(format!(
            "access control: {} {} device(s) on {}",
            if a.mode == config::AccessMode::Block { "block" } else { "allow only" },
            a.macs.len(),
            a.zones.join(", ")
        ));
    }
    if let Some(t) = cfg.berserk {
        v.push(if t > clock.now { format!("Berserk mode for {} more min: no other DNS server, no Private DNS, no DNS over HTTPS", (t - clock.now + 59) / 60) } else { "Berserk mode: over".into() });
    }
    let restricting: Vec<&config::Profile> = cfg.profiles.iter().filter(|p| p.restricts()).collect();
    if !restricting.is_empty() {
        let (off, dst, abbr) = clock.tz.at(clock.now);
        v.push(format!(
            "parental controls: {} profile(s) with limits; time zone {} ({}{}, {}), times given to nft in UTC",
            restricting.len(),
            clock.tz.name,
            rtime::Tz::offset_label(off),
            if dst { " daylight saving" } else { "" },
            abbr
        ));
        if std::fs::read_to_string("/etc/adjtime").is_ok_and(|t| t.lines().nth(2).is_some_and(|l| l.trim() == "LOCAL")) {
            v.push("warning: /etc/adjtime says the RTC runs in local time: the kernel then counts meta day in local time while rfw writes UTC".into());
        }
    }
    if let Some(h) = cfg.dmz {
        v.push(format!("dmz: unsolicited WAN TCP/UDP (except the router's own services) goes to {h}"));
    }
    if !cfg.ipmac.is_empty() {
        v.push(format!("ip-mac binding: {} pair(s)", cfg.ipmac.len()));
    }
    v
}

/// The watcher runs in its own process group with no terminal, so an SSH drop, sudo relaying
/// SIGHUP, or Ctrl-C in the old session cannot stop it.
fn spawn_watcher(p: &rollback::Pending) -> std::io::Result<()> {
    use std::process::{Command, Stdio};
    let exe = std::env::current_exe()?;
    let mut cmd = Command::new(exe);
    cmd.args(["__watch", &p.token, &p.deadline.to_string()]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn().map(|_| ())
}

fn kmsg(text: &str) {
    // best effort: shows up in `journalctl -k`
    let _ = std::fs::OpenOptions::new().write(true).open("/dev/kmsg").and_then(|mut f| f.write_all(format!("<4>rfw: {text}\n").as_bytes()));
}

fn watch(token: &str, deadline: &str) -> ExitCode {
    let Ok(deadline) = deadline.parse::<u64>() else { return ExitCode::from(2) };
    let hup = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let _ = signal_hook::flag::register(signal_hook::consts::SIGHUP, hup);
    let mine = rollback::Pending { token: token.to_string(), deadline };
    let state = rollback::default_state();
    let out = state.watch(&mine, now_secs, std::thread::sleep, |snap| nft::apply(snap).map_err(|e| e.to_string()));
    match out {
        rollback::Outcome::Confirmed => kmsg("new firewall confirmed"),
        rollback::Outcome::RolledBack => kmsg("firewall NOT confirmed in time: previous ruleset restored"),
        rollback::Outcome::RollbackFailed(e) => kmsg(&format!("ROLLBACK FAILED: {e}")),
        rollback::Outcome::Superseded => {}
    }
    ExitCode::SUCCESS
}

fn confirm() -> ExitCode {
    let state = rollback::default_state();
    match state.confirm() {
        Ok(p) => {
            // the watcher checks twice a second; report what it did
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(250));
                if state.pending().map(|c| c.token) != Some(p.token.clone()) {
                    break;
                }
            }
            say!("rfw: {}", state.last_result().map(|r| r.split_once(' ').map_or(r.clone(), |x| x.1.to_string())).unwrap_or_else(|| "confirmed".into()));
            ExitCode::SUCCESS
        }
        Err(e) => {
            warn!("rfw: {e}");
            ExitCode::FAILURE
        }
    }
}

fn status(all: bool) -> ExitCode {
    let state = rollback::default_state();
    if let Some(p) = state.pending() {
        say!("pending: apply --confirm, rolls back in {} s unless `sudo rfw confirm`", p.deadline.saturating_sub(now_secs()));
    }
    if let Some(r) = state.last_result() {
        say!("last confirm/rollback: {r}");
    }
    match nft::list_json() {
        Ok(Some(json)) => match status::parse(&json) {
            Ok(c) => {
                let _ = std::io::stdout().write_all(status::render(&c, all).as_bytes());
                ExitCode::SUCCESS
            }
            Err(e) => {
                warn!("rfw: {e}");
                ExitCode::FAILURE
            }
        },
        Ok(None) => {
            say!("rfw: table inet rustino is not loaded (no rfw firewall, no rfw NAT)");
            ExitCode::FAILURE
        }
        Err(e) => {
            warn!("rfw: {e}");
            ExitCode::FAILURE
        }
    }
}

fn sysctl_cmd(cfg: &Config) -> ExitCode {
    let root = Path::new(sysctl::PROC_SYS);
    let plan = sysctl::plan(cfg, &sysctl::interfaces(root));
    let mut failed = false;
    for (st, out) in sysctl::apply(root, &plan) {
        let k = sysctl::dotted(&st.key);
        match out {
            sysctl::Outcome::Set { old } => say!("{k} = {} (was {old})", st.value),
            sysctl::Outcome::Unchanged => say!("{k} = {}", st.value),
            sysctl::Outcome::Absent => say!("{k}: not present, skipped"),
            sysctl::Outcome::Failed(e) => {
                failed = true;
                warn!("{k}: {e}");
            }
        }
    }
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

fn stop() -> ExitCode {
    rollback::default_state().cancel();
    match nft::remove() {
        Ok(()) => {
            say!("rfw: table inet rustino removed (no rfw firewall or NAT until the next apply)");
            ExitCode::SUCCESS
        }
        Err(e) => {
            warn!("rfw: {e}");
            ExitCode::FAILURE
        }
    }
}
