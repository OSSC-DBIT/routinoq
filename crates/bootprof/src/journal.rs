//! Reading `journalctl -o json` output into plain entries.

use serde_json::Value;
use std::io::{self, BufRead, Read};
use std::process::{Command, Stdio};

/// One journal entry, with the fields the tools use.
#[derive(Debug, Clone)]
pub struct Entry {
    pub message: Option<String>,
    pub transport: Option<String>,
    pub identifier: Option<String>,
    pub comm: Option<String>,
    pub hostname: Option<String>,
    pub pid: Option<String>,
    /// `_SOURCE_MONOTONIC_TIMESTAMP` (µs), set for kernel messages (the time the kernel logged them).
    pub source_mono: Option<u64>,
    /// `__MONOTONIC_TIMESTAMP` (µs), the time journald received the entry.
    pub mono: Option<u64>,
}

/// A journal field as text. journalctl writes a field as a JSON string, as an array of byte
/// values when it is not valid UTF-8, or as an array when the field is repeated (first value used).
fn text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(items) if items.iter().all(Value::is_u64) => {
            let bytes: Vec<u8> = items.iter().filter_map(Value::as_u64).map(|b| b.min(255) as u8).collect();
            Some(String::from_utf8_lossy(&bytes).into_owned())
        }
        Value::Array(items) => items.first().and_then(text),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn number(v: &Value) -> Option<u64> {
    text(v).and_then(|s| s.trim().parse().ok())
}

impl Entry {
    pub fn from_json(line: &str) -> Option<Entry> {
        let v: Value = serde_json::from_str(line).ok()?;
        let obj = v.as_object()?;
        let f = |k: &str| obj.get(k).and_then(text);
        Some(Entry {
            message: f("MESSAGE"),
            transport: f("_TRANSPORT"),
            identifier: f("SYSLOG_IDENTIFIER"),
            comm: f("_COMM"),
            hostname: f("_HOSTNAME"),
            pid: f("SYSLOG_PID").or_else(|| f("_PID")),
            source_mono: obj.get("_SOURCE_MONOTONIC_TIMESTAMP").and_then(number),
            mono: obj.get("__MONOTONIC_TIMESTAMP").and_then(number),
        })
    }

    pub fn is_kernel(&self) -> bool {
        self.transport.as_deref() == Some("kernel")
    }

    /// The time `journalctl -o short-monotonic` displays (systemd >= 254 prefers the source
    /// timestamp when the entry has one), in µs.
    pub fn display_us(&self) -> u64 {
        self.source_mono.or(self.mono).unwrap_or(0)
    }

    /// The text `journalctl -o short-monotonic` prints after the timestamp:
    /// `HOST IDENTIFIER[PID]: MESSAGE` (kernel messages: `HOST kernel: MESSAGE`).
    pub fn short_line_tail(&self, msg_line: &str) -> String {
        let host = self.hostname.as_deref().unwrap_or("localhost");
        if self.is_kernel() {
            return format!("{host} kernel: {msg_line}");
        }
        let ident = self.identifier.as_deref().or(self.comm.as_deref()).unwrap_or("unknown");
        match &self.pid {
            Some(pid) => format!("{host} {ident}[{pid}]: {msg_line}"),
            None => format!("{host} {ident}: {msg_line}"),
        }
    }
}

/// Parse journal JSON lines; lines that are not JSON objects are skipped (as the Python tool did).
pub fn parse(reader: impl BufRead) -> io::Result<Vec<Entry>> {
    let mut out = Vec::new();
    for line in reader.lines() {
        let line = line?;
        if let Some(e) = Entry::from_json(&line) {
            out.push(e);
        }
    }
    Ok(out)
}

/// Entries of one boot: from a JSON file ("-" = stdin) or by running `journalctl -b BOOT -o json`.
pub fn load(boot: &str, json: Option<&str>) -> io::Result<Vec<Entry>> {
    match json {
        Some("-") => parse(io::stdin().lock()),
        Some(path) => parse(io::BufReader::new(std::fs::File::open(path)?)),
        None => {
            let mut child = Command::new("journalctl")
                .args(["-b", boot, "-o", "json", "--no-pager"])
                .stdout(Stdio::piped())
                .stderr(Stdio::inherit())
                .spawn()?;
            let mut raw = String::new();
            child.stdout.take().map(|mut s| s.read_to_string(&mut raw)).transpose()?;
            child.wait()?;
            parse(raw.as_bytes())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_as_strings_bytes_and_repeats() {
        let e = Entry::from_json(
            r#"{"MESSAGE":[104,105,255],"_TRANSPORT":"kernel","_SOURCE_MONOTONIC_TIMESTAMP":"1500000",
                "__MONOTONIC_TIMESTAMP":"3600000","SYSLOG_IDENTIFIER":["a","b"],"_HOSTNAME":"board"}"#,
        )
        .unwrap();
        assert_eq!(e.message.as_deref(), Some("hi\u{FFFD}"));
        assert!(e.is_kernel());
        assert_eq!(e.display_us(), 1_500_000);
        assert_eq!(e.identifier.as_deref(), Some("a"));
        assert_eq!(e.short_line_tail("x"), "board kernel: x");
    }

    #[test]
    fn malformed_lines_are_skipped() {
        let v = parse("not json\n[1,2]\n{\"MESSAGE\":\"ok\",\"__MONOTONIC_TIMESTAMP\":\"7\"}\n".as_bytes()).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].display_us(), 7);
        assert_eq!(v[0].short_line_tail("ok"), "localhost unknown: ok");
    }
}
