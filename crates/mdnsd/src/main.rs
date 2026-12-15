//! mdnsd: the mDNS / DNS-SD responder of the UNO Q router (replaces avahi-daemon). It answers for
//! <hostname>.local with the address of the interface each query arrived on, publishes reverse
//! PTRs and DNS-SD services (_ssh._tcp, _http._tcp), probes and announces, renames on conflicts and
//! says goodbye on SIGTERM. A responder only: it does not browse or cache for local programs.
//!
//!   mdnsd [--config PATH]          run (default /etc/rustino/mdnsd.toml; Linux)
//!   mdnsd --check-config [PATH]    validate the config and show what would be published
//!   mdnsd --version

// On non-Linux hosts only the tests use the protocol core; the daemon that drives it is Linux
// only, so unused-code lints would be noise there.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod config;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod engine;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod log;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod netaddr;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod records;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod wire;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(test)]
mod engine_tests;

use config::Config;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: mdnsd [--config PATH]           run the responder (Linux)
       mdnsd --check-config [PATH]     validate a config (default /etc/rustino/mdnsd.toml)
       mdnsd --version";

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("mdnsd: {msg}");
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["--version"] => {
            println!("mdnsd {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["--check-config"] => check_config(Path::new(config::DEFAULT_PATH)),
        ["--check-config", p] => check_config(Path::new(p)),
        [] => run(&PathBuf::from(config::DEFAULT_PATH)),
        ["--config", p] => run(&PathBuf::from(p)),
        _ => usage(),
    }
}

fn check_config(path: &Path) -> ExitCode {
    let cfg = match Config::load(path) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    println!("ok: {}", cfg.summary());
    let engine = engine::Engine::new(cfg.hostname.clone(), cfg.services.clone(), 1);
    let id = engine.identity();
    println!("  {}.local  A/AAAA: the addresses of the interface each query arrives on (and their reverse PTRs)", id.host);
    for s in &id.services {
        if let (Some(inst), Some(t)) = (records::instance_name(s), records::type_name(&s.stype)) {
            let txt = wire::RData::Txt(s.txt.clone());
            println!("  {t}  PTR {inst}");
            println!("  {inst}  SRV 0 0 {} {}.local  TXT {txt}", s.port, id.host);
        }
    }
    for n in cfg.notes() {
        println!("note: {n}");
    }
    ExitCode::SUCCESS
}

#[cfg(target_os = "linux")]
fn run(path: &Path) -> ExitCode {
    match Config::load(path) {
        Ok(cfg) => linux::daemon::run(cfg),
        Err(e) => {
            error!("config: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn run(_path: &Path) -> ExitCode {
    fail("the responder runs on Linux only (SO_BINDTODEVICE, rtnetlink); this build is for --check-config and the tests")
}
