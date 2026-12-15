//! rweb-log: the System log page's read-only journal reader. Started by rweb-log.socket
//! (Accept=yes, socket root:rweb-logs 0660) with the connection as stdin and stdout, in its own
//! unit: a dynamic user in group systemd-journal, no capabilities, no network.
//!
//!   rweb-log [--journalctl PATH]
//!
//! It reads one request line (src/logreq.rs), checks it again, runs journalctl with fixed
//! options (no shell, a cleared environment, a deadline) and answers with the cleaned lines and a
//! final status line.

// shared with rweb (the request's line() is rweb's side)
#[path = "../../logreq.rs"]
#[allow(dead_code)]
mod logreq;

use logreq::{END, LogReq};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Command, ExitCode, Stdio};
use std::time::{Duration, Instant};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let journalctl = match args.as_slice() {
        [] => PathBuf::from("/usr/bin/journalctl"),
        [k, v] if k == "--journalctl" && v.starts_with('/') => PathBuf::from(v),
        _ => {
            eprintln!("usage: rweb-log [--journalctl PATH]   (reads one request line on stdin: log UNIT PRIORITY LINES)");
            return ExitCode::from(2);
        }
    };
    let mut line = String::new();
    let _ = std::io::stdin().lock().take(logreq::MAX_REQUEST as u64 + 1).read_line(&mut line);
    let out = std::io::stdout();
    let mut out = out.lock();
    let r = LogReq::parse(&line).and_then(|req| run(&journalctl, &req, &mut out));
    let _ = match r {
        Ok(()) => writeln!(out, "{END}ok"),
        Err(e) => writeln!(out, "{END}fail: {}", logreq::clean(&e)),
    };
    let _ = out.flush();
    ExitCode::SUCCESS
}

fn run(journalctl: &std::path::Path, req: &LogReq, out: &mut impl Write) -> Result<(), String> {
    let mut child = Command::new(journalctl)
        .args(req.journal_args())
        .env_clear()
        .env("LC_ALL", "C")
        .env("SYSTEMD_COLORS", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("{}: {e}", journalctl.display()))?;
    let stdout = child.stdout.take().ok_or("no output")?;
    // the reader runs in a thread so the deadline below holds even if journalctl hangs
    let max = req.lines.min(logreq::MAX_LINES) as usize;
    let reader = std::thread::spawn(move || {
        let mut lines = Vec::new();
        for l in BufReader::new(stdout).lines().map_while(Result::ok) {
            if lines.len() >= max {
                break;
            }
            lines.push(logreq::clean(&l));
        }
        lines
    });
    let deadline = Instant::now() + Duration::from_secs(logreq::TIMEOUT_S - 3);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break Some(s),
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let lines = reader.join().unwrap_or_default();
    for l in &lines {
        let _ = writeln!(out, "{l}");
    }
    match status {
        None => Err("journalctl took too long".into()),
        Some(s) if !s.success() && lines.is_empty() => Err(format!("journalctl failed ({s})")),
        Some(_) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in journalctl that prints its arguments and a hostile line.
    #[test]
    fn runs_the_fixed_command_and_cleans_lines() {
        let d = std::env::temp_dir().join(format!("rweb-log-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let fake = d.join("journalctl");
        std::fs::write(&fake, "#!/bin/sh\necho \"args: $*\"\nprintf 'evil \\033[31mred\\n'\necho \"env: ${HOME:-none}\"\n").unwrap();
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut out = Vec::new();
        run(&fake, &LogReq::new("apd", "err", 100).unwrap(), &mut out).unwrap();
        let t = String::from_utf8(out).unwrap();
        assert!(t.starts_with("args: --no-pager --quiet --output short-iso --lines 100 --priority err --unit apd.service\n"), "{t}");
        assert!(t.contains("evil \u{FFFD}[31mred") && t.contains("env: none"), "escape cleaned, environment cleared: {t}");
        let mut out = Vec::new();
        assert!(run(&d.join("missing"), &LogReq::new("apd", "err", 100).unwrap(), &mut out).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
