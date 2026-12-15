//! rweb: the UNO Q router's web admin page (an OpenWrt LuCI equivalent), unprivileged.
//!
//!   rweb [--config PATH]          serve the page (rweb.service; DynamicUser, LAN address only)
//!   rweb apply [--config PATH]    apply queued changes (rweb-apply.service, root, oneshot)
//!   rweb passwd [--file PATH]     set the admin password (root; argon2id hash, 0640)
//!   rweb check-config PATH        validate rweb.toml
//!   rweb ensure-passwd-file PATH  create an empty password file if none exists (unit ExecStartPre)
//!   rweb example                  print the default rweb.toml

mod apply;
mod backup;
mod auth;
mod chart;
mod config;
// shared with src/bin/rweb-diag (the request parser and its limits are the helper's side)
#[allow(dead_code)]
mod diag;
mod edit;
mod guard;
mod html;
mod icons;
// shared with src/bin/rweb-log (the parser and journalctl arguments are the helper's side)
#[allow(dead_code)]
mod logreq;
mod pages;
mod netpages;
mod pending;
mod policy;
mod policypages;
mod restore;
mod sample;
mod server;
mod stats;
mod status;
mod sysapply;
mod syspages;
mod telegram;
mod tools;
mod ui;
mod ddns;
mod ddnspages;
mod vpnc;
mod vpnpages;

use config::Config;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

const USAGE: &str = "usage: rweb [--config PATH]           serve the admin page
       rweb apply [--config PATH]     apply queued changes (root)
       rweb passwd [--file PATH]      set the admin password (root)
       rweb check-config PATH         validate rweb.toml
       rweb ensure-passwd-file PATH   create an empty password file if missing
       rweb example                   print the default rweb.toml
       rweb --version";

fn load(path: &Path) -> Result<Config, ExitCode> {
    Config::load(path).map_err(|e| {
        eprintln!("rweb: config: {e}");
        ExitCode::from(2)
    })
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let default = Path::new(config::DEFAULT_PATH);
    match a.as_slice() {
        [] => serve(default),
        ["--config", p] => serve(Path::new(p)),
        ["apply"] => apply(default),
        ["apply", "--config", p] => apply(Path::new(p)),
        ["passwd"] => match load(default) {
            Ok(c) => passwd(&c.passwd_file),
            Err(e) => e,
        },
        ["passwd", "--file", p] => passwd(Path::new(p)),
        ["check-config", p] => match load(Path::new(p)) {
            Ok(c) => {
                println!("ok: listen {} (hosts {}), state {}, passwd {}", c.listen, c.allowed_hosts.join(","), c.state_dir.display(), c.passwd_file.display());
                if c.stats.enabled {
                    println!("ok: stats every {} s, saved to {}", c.stats.interval_s, c.stats_file(&c.effective_state_dir()).display());
                } else {
                    println!("ok: stats off");
                }
                ExitCode::SUCCESS
            }
            Err(e) => e,
        },
        ["ensure-passwd-file", p] => ensure_passwd_file(Path::new(p)),
        ["example"] => {
            print!("{}", config::EXAMPLE);
            ExitCode::SUCCESS
        }
        ["--version"] => {
            println!("rweb {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn read_hash(path: &Path) -> Option<String> {
    let t = std::fs::read_to_string(path).ok()?;
    let h = t.trim();
    h.starts_with("$argon2").then(|| h.to_string())
}

fn serve(path: &Path) -> ExitCode {
    let cfg = match load(path) {
        Ok(c) => c,
        Err(e) => return e,
    };
    let state = cfg.effective_state_dir();
    if let Err(e) = pending::ensure_dirs(&state) {
        eprintln!("rweb: state directory {}: {e}", state.display());
        return ExitCode::FAILURE;
    }
    let hash = read_hash(&cfg.effective_passwd_file());
    let app = Arc::new(server::App::new(cfg, state, hash));
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("rweb: runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    match rt.block_on(server::serve(app)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rweb: {e}");
            ExitCode::FAILURE
        }
    }
}

fn apply(path: &Path) -> ExitCode {
    let cfg = match load(path) {
        Ok(c) => c,
        Err(e) => return e,
    };
    // not $STATE_DIRECTORY: this runs as root in its own unit, on rweb's state directory
    let state: PathBuf = cfg.state_dir.clone();
    match apply::process_dir(&cfg, &state, &mut apply::RealSys, status::now_unix()) {
        Ok(n) => {
            println!("rweb apply: {n} request(s) handled");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("rweb apply: {}: {e}", state.display());
            ExitCode::FAILURE
        }
    }
}

fn passwd(path: &Path) -> ExitCode {
    let first = match rpassword::prompt_password("New admin password for the router page: ") {
        Ok(p) => p,
        Err(e) => {
            eprintln!("rweb passwd: {e}");
            return ExitCode::FAILURE;
        }
    };
    if let Err(e) = auth::check_new_password(&first) {
        eprintln!("rweb passwd: {e}");
        return ExitCode::from(2);
    }
    match rpassword::prompt_password("Repeat it: ") {
        Ok(p) if p == first => {}
        _ => {
            eprintln!("rweb passwd: the passwords differ");
            return ExitCode::from(2);
        }
    }
    let hash = match auth::hash_password(&first) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("rweb passwd: {e}");
            return ExitCode::FAILURE;
        }
    };
    match pending::write_atomic(path, format!("{hash}\n").as_bytes(), 0o640) {
        Ok(()) => {
            println!("saved {}. Restart the page: sudo systemctl restart rweb", path.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("rweb passwd: writing {}: {e} (run it with sudo)", path.display());
            ExitCode::FAILURE
        }
    }
}

fn ensure_passwd_file(path: &Path) -> ExitCode {
    if path.exists() {
        return ExitCode::SUCCESS;
    }
    match pending::write_atomic(path, b"", 0o640) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rweb: creating {}: {e}", path.display());
            ExitCode::FAILURE
        }
    }
}
