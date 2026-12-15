//! wand: the WAN manager of the UNO Q router (OpenWrt's netifd + mwan3 + a time client).
//!
//! It brings the configured WAN links up, runs a DHCPv4 client on each (or applies a static
//! address), keeps one default route per usable WAN with the active one at the lowest metric,
//! fails over on probe failures, writes resolv.conf from the active WAN and keeps the clock
//! right with SNTP. It never touches interfaces that are not configured as WANs (wlan0 is apd's).

// The daemon is Linux only; elsewhere the pure modules are used by the tests alone.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod config;
mod dhcp;
mod dhcp6;
mod failover;
mod ipv6;
mod log;
mod resolv;
mod route;
mod sntp;
mod state;

#[cfg(target_os = "linux")]
mod linux;

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

const USAGE: &str =
    "usage: wand [--config PATH]          run the daemon (default /etc/rustino/wan.toml)
       wand --check-config PATH       validate a config file
       wand --dry-run [--config PATH] show what wand would do here, change nothing
       wand status [--json]           the running daemon's view (from /run/wand/state.json)
       wand wait-online [--timeout S] exit 0 once a WAN is up, or nothing is left to wait for
       wand --version";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        [] => run(Path::new(config::DEFAULT_PATH)),
        ["--config", p] => run(Path::new(p)),
        ["--check-config", p] => check(Path::new(p)),
        ["--dry-run"] => dry_run(Path::new(config::DEFAULT_PATH)),
        ["--dry-run", "--config", p] | ["--config", p, "--dry-run"] => dry_run(Path::new(p)),
        ["status"] => status(false),
        ["status", "--json"] => status(true),
        ["wait-online"] => wait_online(Duration::from_secs(30)),
        ["wait-online", "--timeout", s] => match s.parse::<u64>() {
            Ok(s) => wait_online(Duration::from_secs(s)),
            Err(_) => usage(),
        },
        ["--version"] => {
            println!("wand {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn load(path: &Path) -> Result<config::Config, ExitCode> {
    config::Config::load(path).map_err(|e| {
        eprintln!("{e}");
        ExitCode::from(2)
    })
}

fn check(path: &Path) -> ExitCode {
    match load(path) {
        Ok(c) => {
            println!("ok: {}", c.summary());
            ExitCode::SUCCESS
        }
        Err(code) => code,
    }
}

#[cfg(target_os = "linux")]
fn run(path: &Path) -> ExitCode {
    match load(path) {
        Ok(c) => linux::daemon::run(c),
        Err(code) => code,
    }
}

#[cfg(not(target_os = "linux"))]
fn run(path: &Path) -> ExitCode {
    if let Err(code) = load(path) {
        return code;
    }
    error!(
        "wand manages Linux network interfaces; this build is for tests and --check-config only"
    );
    ExitCode::FAILURE
}

fn dry_run(path: &Path) -> ExitCode {
    let cfg = match load(path) {
        Ok(c) => c,
        Err(code) => return code,
    };
    #[cfg(target_os = "linux")]
    {
        match linux::dryrun::run(&cfg) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        println!("config ok: {}", cfg.summary());
        println!("(not Linux: no interfaces to inspect)");
        ExitCode::SUCCESS
    }
}

fn state_path() -> PathBuf {
    config::state_file()
}

fn status(json: bool) -> ExitCode {
    match state::read(&state_path()) {
        Ok(s) => {
            if json {
                match serde_json::to_string_pretty(&s) {
                    Ok(t) => println!("{t}"),
                    Err(e) => {
                        eprintln!("{e}");
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                print!("{}", state::render(&s));
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

/// For wand-wait-online.service (network-online.target). Succeeds as soon as a WAN is active, or
/// when no WAN with carrier is still acquiring: the USB gadget WAN only appears after adbd has
/// started, and adbd is ordered after network-online.target, so waiting for it here would only
/// add the full timeout to every boot.
fn wait_online(timeout: Duration) -> ExitCode {
    let t0 = Instant::now();
    let path = state_path();
    loop {
        if let Ok(s) = state::read(&path) {
            if s.online_or_settled() {
                match &s.active {
                    Some(a) => println!("online via {a} after {} ms", t0.elapsed().as_millis()),
                    None => println!("no WAN is up and none is acquiring; not waiting"),
                }
                return ExitCode::SUCCESS;
            }
        }
        if t0.elapsed() >= timeout {
            eprintln!("timed out after {} s waiting for a WAN", timeout.as_secs());
            return ExitCode::FAILURE;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
