//! The System log page's request to its helper (rweb-log.socket, src/bin/rweb-log): one line
//! `log UNIT PRIORITY LINES`, the answer text lines and a final line starting with END (shared by
//! both sides, like diag.rs). The helper turns it into fixed journalctl options: the unit names
//! and priorities are keys of fixed tables here, never text from the page.

pub const END: char = '\u{1e}';
pub const MAX_REQUEST: usize = 120;
pub const MAX_LINE: usize = 400;
pub const MAX_LINES: u32 = 1000;
pub const TIMEOUT_S: u64 = 15;

/// (key, label, journalctl selection): the router's services, the kernel, all of them.
pub const UNITS: &[(&str, &str)] = &[
    ("all", "All router services"),
    ("kernel", "Kernel (Wi-Fi driver, firewall rollbacks)"),
    ("rfw", "Firewall (rfw)"),
    ("routerd", "DHCP and DNS (routerd)"),
    ("apd", "Wi-Fi (apd)"),
    ("wand", "Uplinks and time (wand)"),
    ("wgd", "VPN (wgd)"),
    ("rweb", "This web page (rweb)"),
    ("rweb-apply", "Changes made by the page (rweb-apply)"),
    ("sqmd", "SQM (sqmd)"),
    ("upnpd", "UPnP (upnpd)"),
    ("mdnsd", "mDNS (mdnsd)"),
    ("alertd", "Temperature alerts (alertd)"),
    ("botd", "Telegram bot (botd)"),
    ("ledd", "LED matrix (ledd)"),
];

/// (key, label): journalctl -p (that priority and more urgent).
pub const PRIOS: &[(&str, &str)] = &[("info", "Everything"), ("notice", "Notices, warnings, errors"), ("warning", "Warnings and errors"), ("err", "Errors only")];

pub const LINE_CHOICES: &[u32] = &[100, 200, 500, 1000];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogReq {
    pub unit: String,
    pub prio: String,
    pub lines: u32,
}

impl LogReq {
    pub fn new(unit: &str, prio: &str, lines: u32) -> Result<LogReq, String> {
        if !UNITS.iter().any(|(k, _)| *k == unit) {
            return Err("choose a service from the list".into());
        }
        if !PRIOS.iter().any(|(k, _)| *k == prio) {
            return Err("choose a level from the list".into());
        }
        if !LINE_CHOICES.contains(&lines) {
            return Err("choose how many lines".into());
        }
        Ok(LogReq { unit: unit.into(), prio: prio.into(), lines })
    }

    pub fn line(&self) -> String {
        format!("log {} {} {}", self.unit, self.prio, self.lines)
    }

    pub fn parse(line: &str) -> Result<LogReq, String> {
        if line.len() > MAX_REQUEST {
            return Err("request too long".into());
        }
        let p: Vec<&str> = line.trim_end_matches(['\r', '\n']).split(' ').collect();
        match p.as_slice() {
            ["log", u, pr, n] => LogReq::new(u, pr, n.parse().map_err(|_| "bad line count".to_string())?),
            _ => Err("bad request".into()),
        }
    }

    /// The journalctl arguments: fixed options, the unit's own selection.
    pub fn journal_args(&self) -> Vec<String> {
        let mut a: Vec<String> = ["--no-pager", "--quiet", "--output", "short-iso", "--lines"].iter().map(|s| s.to_string()).collect();
        a.push(self.lines.to_string());
        a.push("--priority".into());
        a.push(self.prio.clone());
        match self.unit.as_str() {
            "kernel" => a.push("--dmesg".into()),
            "all" => {
                for (k, _) in UNITS.iter().filter(|(k, _)| !matches!(*k, "all" | "kernel")) {
                    a.push("--unit".into());
                    a.push(format!("{k}.service"));
                }
            }
            u => {
                a.push("--unit".into());
                a.push(format!("{u}.service"));
            }
        }
        a
    }
}

/// A line as the page may show it: control characters replaced, at most MAX_LINE characters.
pub fn clean(line: &str) -> String {
    let s: String = line.chars().map(|c| if c.is_control() { '\u{FFFD}' } else { c }).collect();
    if s.chars().count() > MAX_LINE { format!("{}...", s.chars().take(MAX_LINE).collect::<String>()) } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_fixed_choices() {
        let r = LogReq::new("routerd", "warning", 200).unwrap();
        assert_eq!(r.line(), "log routerd warning 200");
        assert_eq!(LogReq::parse(&r.line()).unwrap(), r);
        assert_eq!(r.journal_args(), ["--no-pager", "--quiet", "--output", "short-iso", "--lines", "200", "--priority", "warning", "--unit", "routerd.service"]);
        assert!(LogReq::new("kernel", "err", 100).unwrap().journal_args().contains(&"--dmesg".to_string()));
        let all = LogReq::new("all", "info", 1000).unwrap().journal_args();
        assert!(all.contains(&"rfw.service".to_string()) && all.contains(&"rweb-apply.service".to_string()) && !all.contains(&"all.service".to_string()));
        for bad in ["log sshd info 100", "log routerd debug 100", "log routerd info 99", "log routerd info 100 extra", "log ../x info 100", "log -k info 100", "show routerd info 100", &format!("log {} info 100", "x".repeat(200))] {
            assert!(LogReq::parse(bad).is_err(), "{bad}");
        }
        assert_eq!(clean("a\u{1b}[31mb"), "a\u{FFFD}[31mb");
        assert!(clean(&"x".repeat(500)).ends_with("..."));
    }
}
