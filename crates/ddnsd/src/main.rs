//! ddnsd: dynamic DNS for the UNO Q router. Finds the public IPv4 address (HTTPS echo services)
//! and the WAN's global IPv6 address (wand), and publishes them at DuckDNS, Cloudflare, a dyndns2
//! provider (No-IP, Dynu, ...) or a custom URL: only on a change, refreshed every few weeks,
//! with backoff on errors and a full stop on answers like "badauth".
//!
//!   ddnsd [--config PATH] [--secret PATH]   run (default /etc/rustino/ddns.toml)
//!   ddnsd --check-config PATH               validate the config (the secret is not needed)
//!   ddnsd status [--json]                   print /run/ddnsd/status.json
//!   ddnsd --version

mod config;
mod daemon;
mod detect;
mod http;
mod log;
mod machine;
mod persist;
mod provider;
mod secret;
mod status;
mod url;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: ddnsd [--config PATH] [--secret PATH]   run (default config /etc/rustino/ddns.toml)
       ddnsd --check-config PATH                validate a config
       ddnsd status [--json]                    print the status file
       ddnsd --version";

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("ddnsd: {msg}");
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        ["--version"] => {
            println!("ddnsd {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        ["--check-config", p] => match config::Config::load(Path::new(p)) {
            Ok(c) => {
                println!("ok: {}", c.summary());
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        ["status"] | ["status", "--json"] => {
            let p = status::path();
            let text = match std::fs::read_to_string(&p) {
                Ok(t) => t,
                Err(e) => return fail(format!("{}: {e} (is ddnsd running?)", p.display())),
            };
            if a.len() == 2 {
                print!("{text}");
                return ExitCode::SUCCESS;
            }
            match serde_json::from_str::<status::Status>(&text) {
                Ok(s) => {
                    print!("{}", status::render(&s, status::unix_now()));
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("{}: {e}", p.display())),
            }
        }
        _ => {
            let mut cfg = PathBuf::from(config::DEFAULT_PATH);
            let mut secret: Option<PathBuf> = None;
            let mut it = a.iter();
            while let Some(x) = it.next() {
                match (*x, it.next()) {
                    ("--config", Some(p)) => cfg = PathBuf::from(p),
                    ("--secret", Some(p)) => secret = Some(PathBuf::from(p)),
                    _ => return usage(),
                }
            }
            daemon::run(&cfg, secret.as_deref())
        }
    }
}
