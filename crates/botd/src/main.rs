//! botd: the OSSC router's bot for Discord and Telegram. Posts router notifications (online,
//! temperature, WAN down/up, optional daily summary and new Wi-Fi devices) and answers read-only
//! commands (/status /temp /clients /network /dns /vpn /alerts /help, admins: /bot) for core
//! members only. Outbound connections only; runs as an unprivileged transient user.
//!
//!   botd [--config PATH]               run (default /etc/rustino/botd.toml)
//!   botd --check-config PATH           validate the config and the token files
//!   botd invite-url [--config PATH]    the Discord OAuth2 URL that adds the bot to the server
//!   botd register [--config PATH]      register the Discord slash commands / Telegram menu once
//!   botd status [--json]               show /run/botd/status.json

mod app;
mod commands;
mod config;
mod daemon;
mod discord;
mod http;
mod log;
mod notify;
mod ratelimit;
mod report;
mod secret;
mod sources;
mod status;
mod telegram;
mod timefmt;
mod views;

use config::Config;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: botd [--config PATH]                  run the bot (default /etc/rustino/botd.toml)
       botd --check-config PATH            validate the config and the token files
       botd invite-url [--config PATH]     print the Discord URL that adds the bot to the server
       botd register [--config PATH]       register the slash commands (Discord) / menu (Telegram) once
       botd status [--json]                show /run/botd/status.json
       botd --version";

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("botd: {msg}");
    ExitCode::FAILURE
}

/// `[--config PATH]` and nothing else.
fn config_arg(args: &[String]) -> Option<PathBuf> {
    match args {
        [] => Some(PathBuf::from(config::DEFAULT_PATH)),
        [flag, p] if flag == "--config" => Some(PathBuf::from(p)),
        _ => None,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") if args.len() == 1 => {
            println!("botd {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("--help") | Some("-h") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Some("--check-config") if args.len() == 2 => check_config(Path::new(&args[1])),
        Some("invite-url") => match config_arg(&args[1..]) {
            Some(p) => match Config::load(&p) {
                Ok(Config { discord: Some(d), .. }) => {
                    println!("{}", discord::invite_url(&d));
                    ExitCode::SUCCESS
                }
                Ok(_) => fail(format!("{}: no [discord] table", p.display())),
                Err(e) => fail(e),
            },
            None => usage(),
        },
        Some("register") => match config_arg(&args[1..]) {
            Some(p) => match Config::load(&p) {
                Ok(c) => daemon::register(&c),
                Err(e) => fail(e),
            },
            None => usage(),
        },
        Some("status") => {
            let json = match &args[1..] {
                [] => false,
                [f] if f == "--json" => true,
                _ => return usage(),
            };
            let path = status::default_path();
            if json {
                return match std::fs::read_to_string(&path) {
                    Ok(t) => {
                        print!("{t}");
                        ExitCode::SUCCESS
                    }
                    Err(e) => fail(format!("{}: {e} (is botd running?)", path.display())),
                };
            }
            match status::read(&path) {
                Ok(s) => {
                    print!("{}", status::render(&s, timefmt::unix_now()));
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        _ => match config_arg(&args) {
            Some(p) => match Config::load(&p) {
                Ok(c) => daemon::run(c),
                Err(e) => {
                    error!("config: {e}");
                    ExitCode::from(2)
                }
            },
            None => usage(),
        },
    }
}

/// Fails only on a config error or a token file that exists but is unusable; a missing or empty
/// token just leaves that frontend off.
fn check_config(path: &Path) -> ExitCode {
    let cfg = match Config::load(path) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    println!("ok: {}", cfg.summary().replace('\n', "\n    "));
    let t = daemon::load_tokens(&cfg);
    for n in &t.notes {
        println!("{n}");
    }
    for e in &t.errors {
        eprintln!("botd: {e}");
    }
    if t.errors.is_empty() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
