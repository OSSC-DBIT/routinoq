//! rdash: the router's dashboard for the monitor of the server that feeds it. Read-only, no login, no names
//! and no addresses; the admin page is rweb and stays closed to the server (crates/rdash/README.md).
//!
//!   rdash [--config PATH]      serve the dashboard (rdash.service)
//!   rdash check-config PATH    validate rdash.toml
//!   rdash example              print the default rdash.toml

mod config;
mod gate;
mod sample;
mod server;
mod status;
#[cfg(test)]
mod tests;

use config::Config;
use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

const USAGE: &str = "usage: rdash [--config PATH]     serve the dashboard
       rdash check-config PATH   validate rdash.toml
       rdash example             print the default rdash.toml
       rdash --version";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    match a.as_slice() {
        [] => serve(Path::new(config::DEFAULT_PATH)),
        ["--config", p] => serve(Path::new(p)),
        ["check-config", p] => match Config::load(Path::new(p)) {
            Ok(c) => {
                println!("ok: listen {}, allow {}", c.listen, c.allow.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", "));
                ExitCode::SUCCESS
            }
            Err(e) => bad(&e),
        },
        ["example"] => {
            print!("{}", config::EXAMPLE);
            ExitCode::SUCCESS
        }
        ["--version"] => {
            println!("rdash {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn bad(e: &str) -> ExitCode {
    eprintln!("rdash: config: {e}");
    ExitCode::from(2)
}

fn serve(path: &Path) -> ExitCode {
    let cfg = match Config::load(path) {
        Ok(c) => c,
        Err(e) => return bad(&e),
    };
    let run = || -> std::io::Result<()> {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        rt.block_on(server::serve(Arc::new(server::App::new(cfg))))
    };
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rdash: {e}");
            ExitCode::FAILURE
        }
    }
}
