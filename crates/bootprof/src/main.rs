//! bootprof: boot timing from the systemd journal, for the UNO Q (replaces system/boot-report and
//! system/boot-drivers.py).
//!
//!   bootprof report  [BOOT] [--json FILE|-]               milestones: +s after userspace start, @s after power-on
//!   bootprof drivers [BOOT] [--json FILE|-] [--root DIR]  kernel/driver timeline, firmware, remoteprocs, modules
//!
//! BOOT is as for `journalctl -b` (default 0). Without --json the journal is read with
//! `journalctl -b BOOT -o json`; with --json the export is read from FILE (or stdin for "-").

mod drivers;
mod journal;
mod pyfmt;
mod report;

use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "usage: bootprof report  [BOOT] [--json FILE|-]
       bootprof drivers [BOOT] [--json FILE|-] [--root DIR]";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().map(String::as_str) else {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    };
    let (mut boot, mut json, mut root) = ("0".to_string(), None, PathBuf::from("/"));
    let mut it = args[1..].iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--json" => match it.next() {
                Some(v) => json = Some(v.clone()),
                None => return usage(),
            },
            "--root" if cmd == "drivers" => match it.next() {
                Some(v) => root = PathBuf::from(v),
                None => return usage(),
            },
            // a boot offset (0, -1, ...) or a boot ID
            b if !b.starts_with("--") => boot = b.to_string(),
            _ => return usage(),
        }
    }
    let entries = match journal::load(&boot, json.as_deref()) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("bootprof: reading the journal: {e}");
            return ExitCode::FAILURE;
        }
    };
    match cmd {
        "report" => match report::run(&boot, &entries) {
            Ok(out) => {
                out_ok(out.as_bytes());
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("{e}");
                ExitCode::FAILURE
            }
        },
        "drivers" => {
            out_ok(drivers::run(&entries, &root).as_bytes());
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

/// Write to stdout; a closed pipe (`| head`) is not an error worth a panic.
fn out_ok(b: &[u8]) {
    use std::io::Write;
    let mut o = std::io::stdout().lock();
    let _ = o.write_all(b).and_then(|()| o.flush());
}
