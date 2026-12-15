//! ledd: the LED matrix's brightness and night mode for the UNO Q router. Talks to the MCU sketch
//! (system/mcu-matrix/ossc_matrix: `led_level`, `led_get`) through the arduino-router's unix
//! socket with MessagePack-RPC.
//!
//!   ledd set N [--socket PATH]     one call: level 0 (off) .. 7 (full)
//!   ledd get [--socket PATH]       the level the MCU shows now
//!   ledd run [--config PATH]       the daemon (ledd.service): night mode from /etc/rustino/led.toml
//!   ledd check-config PATH         validate led.toml, print what it would do now
//!   ledd example                   the default led.toml

mod config;
mod daemon;
mod level;
mod log;
mod rpc;

use config::{Config, DEFAULT_PATH, DEFAULT_SOCKET};
use daemon::{Daemon, Did, Mcu};
use rpc::RpcError;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const USAGE: &str = "usage: ledd set N [--socket PATH]     set the matrix to level N (0 = off .. 7 = full)
       ledd get [--socket PATH]       the level the matrix shows now
       ledd run [--config PATH]       daemon: brightness and night mode from /etc/rustino/led.toml
       ledd check-config PATH         validate a led.toml
       ledd example                   print the default led.toml
       ledd --version";

const TIMEOUT: Duration = Duration::from_secs(3);

struct Socket(PathBuf);

impl Mcu for Socket {
    fn set(&mut self, level: u8) -> Result<i64, RpcError> {
        rpc::call(&self.0, rpc::SET, &[i64::from(level)], TIMEOUT)
    }
    fn get(&mut self) -> Result<i64, RpcError> {
        rpc::call(&self.0, rpc::GET, &[], TIMEOUT)
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let sock = |rest: &[&str]| -> Option<PathBuf> {
        match rest {
            [] => Some(PathBuf::from(std::env::var("ARDUINO_ROUTER_SOCKET").unwrap_or_else(|_| DEFAULT_SOCKET.into()))),
            ["--socket", p] => Some(PathBuf::from(p)),
            _ => None,
        }
    };
    match a.as_slice() {
        ["set", n, rest @ ..] => match (n.parse::<u8>().ok().filter(|l| *l <= config::MAX_LEVEL), sock(rest)) {
            (Some(l), Some(s)) => one(rpc::call(&s, rpc::SET, &[i64::from(l)], TIMEOUT)),
            (None, _) => {
                eprintln!("ledd: the level is 0 (off) to 7 (full)");
                ExitCode::from(2)
            }
            _ => usage(),
        },
        ["get", rest @ ..] => match sock(rest) {
            Some(s) => one(rpc::call(&s, rpc::GET, &[], TIMEOUT)),
            None => usage(),
        },
        ["run"] => run(Path::new(DEFAULT_PATH)),
        ["run", "--config", p] => run(Path::new(p)),
        ["check-config", p] => match Config::load(Path::new(p)) {
            Ok(c) => {
                println!("ok: {}", c.summary());
                let tz = rtime::Tz::system();
                let now = rtime::now_unix();
                let w = level::wanted(&c, &tz, now);
                println!(
                    "now ({}): level {}{}; next change {}",
                    tz.name,
                    w.level,
                    if w.night { " (night)" } else { "" },
                    w.next_change.map_or("none within 8 days".to_string(), |t| tz.local(t).civil.ymd_hms())
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("ledd: {e}");
                ExitCode::from(2)
            }
        },
        ["example"] => {
            print!("{}", config::EXAMPLE);
            ExitCode::SUCCESS
        }
        ["--version"] => {
            println!("ledd {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn one(r: Result<i64, RpcError>) -> ExitCode {
    match r {
        Ok(l) => {
            println!("level {l}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("ledd: {e}");
            ExitCode::FAILURE
        }
    }
}

fn status_path() -> PathBuf {
    std::env::var_os("RUNTIME_DIRECTORY")
        .and_then(|d| d.to_string_lossy().split(':').next().filter(|s| !s.is_empty()).map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("/run/ledd"))
        .join("status.json")
}

fn run(path: &Path) -> ExitCode {
    let cfg = match Config::load(path) {
        Ok(c) => c,
        Err(e) => {
            error!("config: {e}");
            return ExitCode::from(2);
        }
    };
    let (term, hup) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
    for (sig, flag) in [(signal_hook::consts::SIGTERM, &term), (signal_hook::consts::SIGINT, &term), (signal_hook::consts::SIGHUP, &hup)] {
        if let Err(e) = signal_hook::flag::register(sig, flag.clone()) {
            error!("signal handler: {e}");
            return ExitCode::FAILURE;
        }
    }
    let status = status_path();
    info!("ledd {} starting: {}", env!("CARGO_PKG_VERSION"), cfg.summary());
    let mut mcu = Socket(cfg.socket.clone());
    let mut d = Daemon::new(cfg);
    let mut tz = rtime::Tz::system();
    let mut tz_checked = 0i64;
    let mut last_written: Option<(i64, daemon::Status)> = None;
    let mut last_error = String::new();
    while !term.load(Ordering::Relaxed) {
        let now = rtime::now_unix();
        if hup.swap(false, Ordering::Relaxed) {
            match Config::load(path) {
                Ok(c) => {
                    info!("SIGHUP: reloaded: {}", c.summary());
                    mcu = Socket(c.socket.clone());
                    d.reconfigure(c);
                }
                Err(e) => warn!("SIGHUP: not reloaded: {e}"),
            }
        }
        if now.abs_diff(tz_checked) >= 10 {
            tz_checked = now;
            let t = rtime::Tz::system();
            if t != tz {
                info!("time zone now {}", t.name);
                tz = t;
            }
        }
        match d.step(&mut mcu, &tz, now) {
            Did::Sent(l) => {
                info!("matrix level {l}{}", if d.want.night { " (night)" } else { "" });
                last_error.clear();
            }
            Did::Failed(e) if e != last_error => {
                warn!("{e}; retrying");
                last_error = e;
            }
            _ => {}
        }
        let st = d.status(now);
        let changed = last_written.as_ref().is_none_or(|(t, s)| now - t >= 5 || (s.level, s.wanted, &s.mcu) != (st.level, st.wanted, &st.mcu));
        if changed {
            if let Err(e) = daemon::write_atomic(&status, &daemon::render(&st)) {
                debug!("{}: {e}", status.display());
            }
            last_written = Some((now, st));
        }
        for _ in 0..5 {
            if term.load(Ordering::Relaxed) || hup.load(Ordering::Relaxed) {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
    let _ = std::fs::remove_file(&status);
    info!("stopped");
    ExitCode::SUCCESS
}
