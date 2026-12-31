//! sqmd: smart queue management for the UNO Q router, the OpenWrt sqm-scripts equivalent. cake
//! (or htb + fq_codel when the kernel has no sch_cake) shapes uploads on the active WAN interface
//! and downloads through an ifb device fed by a mirred redirect from the WAN's ingress, all over
//! rtnetlink tc messages (no `tc` binary). It follows the WAN when the default route moves. With
//! `auto = true` the two rates follow the line (auto.rs).
//!
//!   sqmd [--config PATH]          run (default /etc/rustino/sqm.toml; Linux, CAP_NET_ADMIN)
//!   sqmd --check-config PATH      validate a config
//!   sqmd status [--json]          what the running daemon reports (/run/sqmd/status.json)
//!   sqmd probe                    which kernel pieces (sch_cake, ifb, act_mirred, ...) exist

// On non-Linux hosts only the tools and the tests use the shaping logic; the daemon that drives
// it is Linux only, so unused-code lints would be noise there.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod auto;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod config;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod log;
mod probe;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod shaper;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod status;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod tc;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod wan;

#[cfg(target_os = "linux")]
mod linux;

use config::Config;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: sqmd [--config PATH]            run the shaper (Linux, needs CAP_NET_ADMIN)
       sqmd --check-config PATH        validate a config
       sqmd status [--json]            the running daemon's state and counters
       sqmd probe                      kernel support: sch_cake, sch_htb, fq_codel, ifb, act_mirred, ...
       sqmd --version";

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("sqmd: {msg}");
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["--version"] => {
            println!("sqmd {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["--check-config", p] => match Config::load(Path::new(p)) {
            Ok(c) => {
                println!("ok: {}", c.summary());
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        ["status"] => match status::read(&status::path()) {
            Ok(s) => {
                print!("{}", status::render(&s));
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        ["status", "--json"] => {
            let p = status::path();
            match std::fs::read_to_string(&p) {
                Ok(t) => {
                    print!("{t}");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("{}: {e} (is sqmd running?)", p.display())),
            }
        }
        ["probe"] => {
            print!("{}", probe::report(Path::new("/")));
            ExitCode::SUCCESS
        }
        [] => run(Path::new(config::DEFAULT_PATH)),
        ["--config", p] => run(&PathBuf::from(p)),
        _ => usage(),
    }
}

#[cfg(target_os = "linux")]
fn run(path: &Path) -> ExitCode {
    match Config::load(path) {
        Ok(cfg) => linux::daemon::run(cfg, path),
        Err(e) => {
            error!("config: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn run(_path: &Path) -> ExitCode {
    fail("the shaper runs on Linux only (rtnetlink tc); this build is for the tools and tests")
}
