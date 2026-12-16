//! apd: the UNO Q router's Wi-Fi access point manager. Takes wlan0 over from NetworkManager:
//! sets the country, scans (this chip keeps 5 GHz channels "no-IR" until it hears a beacon there),
//! picks the best channel that may beacon (5 GHz first, 2.4 GHz fallback), runs wpa_supplicant
//! in AP mode, adds the LAN address, and supervises. DHCP/DNS stay with routerd.
//!
//!   apd [--config PATH]          run (default /etc/rustino/ap.toml)
//!   apd --check-config PATH      validate the config and the passphrase file
//!   apd --dry-run [--config P]   country + scan + channel choice; print the plan and the
//!                                generated config (passphrase redacted); change nothing else

// The daemon is Linux only; the macOS build exists for the tests and --check-config.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod config;
mod log;
mod native;
mod schedule;
mod select;
mod status;
mod watchdog;
mod wpa;

#[cfg(target_os = "linux")]
mod run;

use config::{Config, Psk};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: apd [--config PATH]
       apd --check-config PATH
       apd --dry-run [--config PATH]
       apd --version";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let (mode, path) = match args.as_slice() {
        [] => ("run", config::DEFAULT_PATH),
        ["--config", p] => ("run", *p),
        ["--check-config", p] => ("check", *p),
        ["--dry-run"] => ("dry", config::DEFAULT_PATH),
        ["--dry-run", "--config", p] | ["--config", p, "--dry-run"] => ("dry", *p),
        ["--version"] => {
            println!("apd {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let path = PathBuf::from(path);
    let cfg = match Config::load(&path) {
        Ok(c) => c,
        Err(e) => {
            error!("config: {e}");
            return ExitCode::from(2);
        }
    };
    let psk_path = cfg.psk_path();
    let psk = Psk::load(&psk_path);
    // The guest AP is optional: an unusable guest passphrase turns the guest off with a warning
    // and never stops the main AP (nor fails --check-config, which runs as ExecStartPre).
    let guest_psk: Option<Result<Psk, String>> = cfg.guest.as_ref().map(|g| {
        let p = g.psk_path();
        Psk::load(&p).and_then(|k| {
            if g.security == config::Security::Wpa2Wpa3 && matches!(k, Psk::Hex(_)) {
                Err(format!(
                    "{}: wpa2-wpa3 needs a passphrase, not a raw 64-hex PSK",
                    p.display()
                ))
            } else {
                Ok(k)
            }
        })
    });
    match mode {
        "check" => match psk {
            Ok(p) => {
                let kind = if matches!(p, Psk::Hex(_)) {
                    "raw 64-hex PSK"
                } else {
                    "passphrase"
                };
                println!("ok: {}; {kind} from {}", cfg.summary(), psk_path.display());
                match &guest_psk {
                    Some(Ok(_)) => println!("guest passphrase ok"),
                    Some(Err(e)) => {
                        println!(
                            "warning: guest passphrase not usable ({e}); the guest AP will stay off"
                        )
                    }
                    None => {}
                }
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!(
                    "config ok ({}), but the passphrase is not usable: {e}",
                    cfg.summary()
                );
                ExitCode::FAILURE
            }
        },
        "dry" => platform_dry_run(&cfg, psk),
        _ => match psk {
            Ok(p) => {
                let guest = match guest_psk {
                    Some(Ok(k)) => Some(k),
                    Some(Err(e)) => {
                        warn!("guest passphrase: {e}; the guest AP stays off");
                        None
                    }
                    None => None,
                };
                platform_run(cfg, p, guest)
            }
            Err(e) => {
                error!("passphrase: {e}");
                ExitCode::from(2)
            }
        },
    }
}

#[cfg(target_os = "linux")]
fn platform_run(cfg: Config, psk: Psk, guest_psk: Option<Psk>) -> ExitCode {
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    let term = Arc::new(AtomicBool::new(false));
    for sig in [signal_hook::consts::SIGTERM, signal_hook::consts::SIGINT] {
        if let Err(e) = signal_hook::flag::register(sig, term.clone()) {
            error!("signal handler: {e}");
            return ExitCode::FAILURE;
        }
    }
    info!(
        "apd {} starting: {}",
        env!("CARGO_PKG_VERSION"),
        cfg.summary()
    );
    match run::daemon(cfg, psk, guest_psk, term) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(target_os = "linux")]
fn platform_dry_run(cfg: &Config, psk: Result<Psk, String>) -> ExitCode {
    match run::dry_run(cfg, psk) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            error!("{e}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn platform_run(_: Config, _: Psk, _: Option<Psk>) -> ExitCode {
    error!(
        "apd drives the Linux kernel (nl80211/rtnetlink); this build is for tests and --check-config"
    );
    ExitCode::FAILURE
}

#[cfg(not(target_os = "linux"))]
fn platform_dry_run(_: &Config, _: Result<Psk, String>) -> ExitCode {
    platform_run(
        Config::parse("country = \"IN\"\nssid = \"x\"").expect("static config"),
        Psk::Hex("0".repeat(64)),
        None,
    )
}
