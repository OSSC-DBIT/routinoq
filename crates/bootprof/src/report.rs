//! `bootprof report`: when each boot milestone happened (port of system/boot-report).
//!
//! "+s" = seconds after userspace start (systemd taking over from the kernel);
//! "@s" = seconds after power-on (adds the firmware and boot-loader time).
//! Both come from the boot's own "Startup finished in ..." line, so past boots work too.

use crate::journal::Entry;
use regex_lite::Regex;
use std::fmt::Write;

/// The milestones of system/boot-report, plus the WAN lines and the apd form of "AP up".
const MILESTONES: &[(&str, &str)] = &[
    ("filesystems ready", r"Reached target local-fs.target"),
    ("modem DSP up (runs Wi-Fi fw)", r"remote processor modem is now up"),
    ("Wi-Fi firmware handshake", r"ath10k_snoc .*qmi chip_id"),
    ("Wi-Fi chip ready (wlan0)", r"ath10k_snoc .*wcn3990 hw1.0 target"),
    ("ssh listening", r"Started ssh.service"),
    (WAN_CARRIER, r"device \(([^)]+)\): carrier: link connected"),
    (WAN_UP, r"device \(([^)]+)\): state change: .* -> activated"),
    ("default target reached", r"Reached target (multi-user|graphical).target"),
    ("access point up", r"AP-ENABLED|AP up on ch"),
    ("Wi-Fi client connected", r"device \(wlan0\): state change: .* -> activated"),
];
const WAN_CARRIER: &str = "WAN carrier";
const WAN_UP: &str = "WAN up (address)";

/// A NetworkManager device that is the WAN: anything but the Wi-Fi, its P2P device and loopback.
fn is_wan_device(dev: &str) -> bool {
    !(dev.starts_with("wlan") || dev.starts_with("p2p-dev-") || dev == "lo")
}

/// The firmware/loader/kernel parts of "Startup finished in 4.534s (firmware) + ... (kernel) ...".
/// Like boot-report's `grep -oE '[0-9.]+s \(part\)'`, but a "1min 2.345s (kernel)" also counts the
/// minutes (the shell version would have read 2.345).
pub fn startup_part(sf: &str, part: &str) -> Option<f64> {
    let re = Regex::new(&format!(r"(?:([0-9]+)min )?([0-9.]+)s \({part}\)")).ok()?;
    let c = re.captures(sf)?;
    let secs: f64 = c.get(2)?.as_str().parse().ok()?;
    let mins: f64 = c.get(1).map_or(Some(0.0), |m| m.as_str().parse().ok())?;
    Some(mins * 60.0 + secs)
}

/// The journal's "Startup finished in ..." line of the system manager (the first one).
pub fn startup_finished(entries: &[Entry]) -> Option<String> {
    entries.iter().find_map(|e| {
        let m = e.message.as_deref()?;
        m.find("Startup finished in").map(|i| m[i..].lines().next().unwrap_or("").to_string())
    })
}

/// Time (s, as journalctl prints it: 6 decimals) of the first entry, in journal order, one of whose
/// displayed lines matches `re`, with the capture-group check for the WAN milestones.
fn first(entries: &[Entry], re: &Regex, wan: bool) -> Option<(f64, Option<String>)> {
    for e in entries {
        let Some(msg) = e.message.as_deref() else { continue };
        for line in msg.lines() {
            let shown = e.short_line_tail(line);
            let Some(c) = re.captures(&shown) else { continue };
            let dev = c.get(1).map(|d| d.as_str().to_string());
            if wan && !dev.as_deref().is_some_and(is_wan_device) {
                continue;
            }
            let us = e.display_us();
            // journalctl prints "%llu.%06llu"; boot-report parsed that text back into a number
            let t: f64 = format!("{}.{:06}", us / 1_000_000, us % 1_000_000).parse().unwrap_or(0.0);
            return Some((t, if wan { dev } else { None }));
        }
    }
    None
}

pub fn run(boot: &str, entries: &[Entry]) -> Result<String, String> {
    let sf = startup_finished(entries)
        .ok_or_else(|| format!("boot {boot}: no 'Startup finished' line (boot not finished, or no journal)"))?;
    let kr = startup_part(&sf, "kernel").ok_or_else(|| format!("boot {boot}: cannot parse: {sf}"))?;
    let fw = startup_part(&sf, "firmware").unwrap_or(0.0);
    let ld = startup_part(&sf, "loader").unwrap_or(0.0);

    let mut out = format!("boot {boot}: {sf}\n");
    for (name, pat) in MILESTONES {
        let wan = *name == WAN_CARRIER || *name == WAN_UP;
        let re = Regex::new(pat).map_err(|e| format!("pattern {pat}: {e}"))?;
        match first(entries, &re, wan) {
            None => {
                let _ = writeln!(out, "  {name:<30} {:>8}", "-");
            }
            Some((t, dev)) => {
                let _ = write!(out, "  {name:<30} {:+7.1}   @{:6.1}", t - kr, fw + ld + t);
                if let Some(d) = dev {
                    let _ = write!(out, "  {d}");
                }
                out.push('\n');
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(us: u64, msg: &str, kernel: bool) -> Entry {
        Entry {
            message: Some(msg.into()),
            transport: Some(if kernel { "kernel" } else { "journal" }.into()),
            identifier: Some(if kernel { "kernel" } else { "systemd" }.into()),
            comm: None,
            hostname: Some("board".into()),
            pid: if kernel { None } else { Some("1".into()) },
            source_mono: kernel.then_some(us),
            mono: Some(if kernel { us + 2_000_000 } else { us }),
        }
    }

    #[test]
    fn startup_parts() {
        let sf = "Startup finished in 4.534s (firmware) + 1.382s (loader) + 3.978s (kernel) + 12.111s (userspace) = 22.007s.";
        assert_eq!(startup_part(sf, "firmware"), Some(4.534));
        assert_eq!(startup_part(sf, "loader"), Some(1.382));
        assert_eq!(startup_part(sf, "kernel"), Some(3.978));
        assert_eq!(startup_part("Startup finished in 1min 2.5s (kernel) + 1s (userspace)", "kernel"), Some(62.5));
        assert_eq!(startup_part("Startup finished in 3.1s (kernel)", "firmware"), None);
    }

    #[test]
    fn report_lines_and_wan() {
        let es = vec![
            entry(3_000_000, "Startup finished in 4.000s (firmware) + 1.000s (loader) + 3.000s (kernel) + 9.000s (userspace) = 17.000s.", false),
            entry(10_000_000, "Reached target local-fs.target - Local File Systems.", false),
            entry(11_000_000, "<info>  [1.2] device (wlan0): carrier: link connected", false),
            entry(12_000_000, "<info>  [1.3] device (enx001122): carrier: link connected", false),
            entry(15_500_000, "<info>  [1.4] device (enx001122): state change: secondaries -> activated (reason 'none')", false),
            entry(16_000_000, "apd: AP up on ch 36 (5180 MHz)", false),
        ];
        let r = run("0", &es).unwrap();
        let lines: Vec<&str> = r.lines().collect();
        assert_eq!(lines[1], "  filesystems ready                 +7.0   @  15.0");
        assert!(lines.contains(&"  WAN carrier                       +9.0   @  17.0  enx001122"));
        assert!(lines.contains(&"  WAN up (address)                 +12.5   @  20.5  enx001122"));
        assert!(lines.contains(&"  access point up                  +13.0   @  21.0"));
        assert!(lines.contains(&"  ssh listening                         -"));
        assert!(run("0", &es[1..]).unwrap_err().contains("no 'Startup finished' line"));
    }
}
