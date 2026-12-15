//! upnpd: automatic port forwarding for the UNO Q router, the OpenWrt miniupnpd equivalent.
//! UPnP IGD v1/v2 (SSDP discovery, description documents, SOAP control), NAT-PMP and PCP, on the
//! LAN interfaces only, in secure mode, with the mappings in its own nftables table.
//!
//!   upnpd [--config PATH]         run (default /etc/rustino/upnp.toml; Linux)
//!   upnpd --check-config PATH     validate a config
//!   upnpd status [--json]         the running daemon's mappings (/run/upnpd/status.json)
//!   upnpd ruleset [WAN]           print the nftables table upnpd would load with no mappings

// On non-Linux hosts only the tools and the tests use the protocol code; the daemon that drives
// it is Linux only, so unused-code lints would be noise there.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod config;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod desc;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod http;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod igd;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod log;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod mapping;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod nft;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod pmp;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod ports;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod ratelimit;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod soap;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod ssdp;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod status;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod xml;

#[cfg(target_os = "linux")]
mod linux;

use config::Config;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: upnpd [--config PATH]           run (Linux, needs CAP_NET_ADMIN for nftables)
       upnpd --check-config PATH       validate a config
       upnpd status [--json]           the running daemon's state and mappings
       upnpd ruleset [WAN]             the nftables table it loads (no mappings), for nft -c -f
       upnpd --version";

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("upnpd: {msg}");
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["--version"] => {
            println!("upnpd {}", env!("CARGO_PKG_VERSION"));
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
                Err(e) => fail(format!("{}: {e} (is upnpd running?)", p.display())),
            }
        }
        ["ruleset"] => {
            print!("{}", nft::ruleset(Some("usb0"), &[]));
            ExitCode::SUCCESS
        }
        ["ruleset", wan] if config::valid_ifname(wan) => {
            print!("{}", nft::ruleset(Some(wan), &[]));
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
    fail("the daemon runs on Linux only (sockets bound to LAN interfaces, nftables); this build is for the tools and tests")
}
