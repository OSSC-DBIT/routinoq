//! /run/botd/status.json: the contract in docs/status-files.md (read by `botd status`, `/bot`,
//! rweb's Telegram access page and anyone else). Rewritten every 5 s, on connection state changes
//! and on access requests. Never contains a token, a session id or message text; error texts pass
//! the redactor first. Chat ids appear only in `telegram_allowed` (the config botd runs with) and
//! `access_requests` (chats that asked for access with /start or /id).

use crate::commands::Frontend;
use crate::secret::Redactor;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Status {
    pub version: u32,
    pub updated: u64,
    pub pid: u32,
    pub started: u64,
    /// null when the frontend is not configured (no table or no token).
    pub discord: Option<FrontendStatus>,
    pub telegram: Option<FrontendStatus>,
    /// This run's "router online" post (the restart rule uses a stamp in StateDirectory=).
    pub last_online_post: Option<u64>,
    /// `[telegram] allowed_chat_ids` as botd runs with it (empty without a [telegram] table).
    pub telegram_allowed: Vec<i64>,
    /// The last 20 distinct chats that sent /start or /id without being allowed, newest first.
    pub access_requests: Vec<crate::telegram::access::AccessRequest>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct FrontendStatus {
    /// discord: starting, connecting, identifying, resuming, ready, backoff, fatal, stopped;
    /// telegram: starting, polling, backoff, fatal, stopped
    pub state: String,
    pub connected: bool,
    /// When the current connection became ready (Unix s).
    pub since: Option<u64>,
    /// Discord gateway session counters (no session id).
    pub session: Option<Session>,
    pub bot_user: Option<String>,
    pub latency_ms: Option<u64>,
    /// Last gateway event / Telegram update received (Unix s).
    pub last_event: Option<u64>,
    pub last_error: Option<ErrorEntry>,
    pub commands_served: u64,
    pub commands_denied: u64,
    pub notifications_sent: u64,
    pub notifications_failed: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct Session {
    pub resumable: bool,
    pub seq: Option<u64>,
    pub identifies: u32,
    pub resumes: u32,
    pub reconnects: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct ErrorEntry {
    pub time: u64,
    pub message: String,
}

pub type Shared = Arc<Mutex<Status>>;

pub fn shared(s: Status) -> Shared {
    Arc::new(Mutex::new(s))
}

impl Status {
    pub fn frontend(&mut self, f: Frontend) -> &mut FrontendStatus {
        let slot = match f {
            Frontend::Discord => &mut self.discord,
            Frontend::Telegram => &mut self.telegram,
        };
        slot.get_or_insert_with(|| FrontendStatus { state: "starting".into(), ..Default::default() })
    }
}

impl FrontendStatus {
    /// Record an error (redacted, one line, at most 200 characters).
    pub fn error(&mut self, now: u64, msg: &str, r: &Redactor) {
        self.last_error = Some(ErrorEntry { time: now, message: crate::report::clean(&r.redact(msg), 200) });
    }
}

/// Run `f` on the shared status (a poisoned lock is recovered: the status is only counters).
pub fn update<R>(s: &Shared, f: impl FnOnce(&mut Status) -> R) -> R {
    let mut g = s.lock().unwrap_or_else(|p| p.into_inner());
    f(&mut g)
}

/// $BOTD_STATUS, else the default.
pub fn default_path() -> PathBuf {
    std::env::var_os("BOTD_STATUS").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/run/botd/status.json"))
}

/// Write atomically (temp file + rename), mode 0644.
pub fn write(path: &Path, s: &Status) -> std::io::Result<()> {
    let json = serde_json::to_vec_pretty(s).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(&json)?;
        f.write_all(b"\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o644))?;
        }
    }
    std::fs::rename(&tmp, path)
}

pub fn read(path: &Path) -> Result<Status, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e} (is botd running?)", path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn render(s: &Status, now: u64) -> String {
    use crate::timefmt::{ago, dur};
    let mut out = format!(
        "botd pid {} up {} (updated {})\n",
        s.pid,
        dur(now.saturating_sub(s.started)),
        ago(s.updated, now)
    );
    for (name, f) in [("discord", &s.discord), ("telegram", &s.telegram)] {
        let Some(f) = f else {
            out.push_str(&format!("{name}: not configured\n"));
            continue;
        };
        out.push_str(&format!(
            "{name}: {}{}{}{}\n",
            f.state,
            f.bot_user.as_deref().map(|u| format!(" as {u}")).unwrap_or_default(),
            f.since.map(|t| format!(", connected {}", ago(t, now))).unwrap_or_default(),
            f.latency_ms.map(|l| format!(", latency {l} ms")).unwrap_or_default(),
        ));
        out.push_str(&format!(
            "  commands {} served, {} denied; notifications {} sent, {} failed; last event {}\n",
            f.commands_served,
            f.commands_denied,
            f.notifications_sent,
            f.notifications_failed,
            f.last_event.map(|t| ago(t, now)).unwrap_or_else(|| "never".into())
        ));
        if let Some(sess) = &f.session {
            out.push_str(&format!(
                "  session: {} identify, {} resume, {} reconnect{}\n",
                sess.identifies,
                sess.resumes,
                sess.reconnects,
                if sess.resumable { ", resumable" } else { "" }
            ));
        }
        if let Some(e) = &f.last_error {
            out.push_str(&format!("  last error {}: {}\n", ago(e.time, now), e.message));
        }
    }
    if s.telegram.is_some() || !s.access_requests.is_empty() {
        out.push_str(&format!("telegram access: {} chat(s) allowed, {} request(s)\n", s.telegram_allowed.len(), s.access_requests.len()));
        for r in s.access_requests.iter().take(5) {
            let allowed = if s.telegram_allowed.contains(&r.chat_id) { ", allowed now" } else { "" };
            out.push_str(&format!("  {} {} ({}{}) asked {}x, last {}{allowed}\n", r.chat_id, r.name, r.kind, r.username.as_deref().map(|u| format!(" @{u}")).unwrap_or_default(), r.count, ago(r.last_seen, now)));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::tests::{DISCORD_FAKE, DISCORD_MAC, redactor, tmpdir};

    fn sample() -> Status {
        let mut s = Status { version: 1, updated: 1000, pid: 42, started: 400, ..Default::default() };
        let d = s.frontend(Frontend::Discord);
        d.state = "ready".into();
        d.connected = true;
        d.since = Some(900);
        d.bot_user = Some("OSSC Router".into());
        d.latency_ms = Some(87);
        d.session = Some(Session { resumable: true, seq: Some(12), identifies: 1, resumes: 2, reconnects: 2 });
        d.commands_served = 5;
        d.error(950, &format!("gateway: Authorization: Bot {DISCORD_FAKE}\nfailed"), &redactor());
        s.frontend(Frontend::Telegram).state = "polling".into();
        s.telegram_allowed = vec![5550001];
        crate::telegram::access::record(&mut s.access_requests, 7770007, Some("private"), "Stranger", Some("stranger_1"), 980);
        crate::telegram::access::record(&mut s.access_requests, 7770007, Some("private"), "Stranger", Some("stranger_1"), 990);
        s
    }

    #[test]
    fn contract_field_names() {
        let v = serde_json::to_value(sample()).unwrap();
        for k in ["version", "updated", "pid", "started", "discord", "telegram", "last_online_post", "telegram_allowed", "access_requests"] {
            assert!(v.get(k).is_some(), "{k}");
        }
        for k in [
            "state",
            "connected",
            "since",
            "session",
            "bot_user",
            "latency_ms",
            "last_event",
            "last_error",
            "commands_served",
            "commands_denied",
            "notifications_sent",
            "notifications_failed",
        ] {
            assert!(v["discord"].get(k).is_some(), "{k}");
        }
        for k in ["resumable", "seq", "identifies", "resumes", "reconnects"] {
            assert!(v["discord"]["session"].get(k).is_some(), "{k}");
        }
        assert_eq!(v["discord"]["last_error"]["time"], 950);
        let text = v.to_string();
        assert!(!text.contains(DISCORD_MAC), "{text}");
        assert!(text.contains("Bot [discord token] failed"), "redacted, one line: {text}");
        assert!(!text.contains("session_id"));
        assert_eq!(v["telegram_allowed"], serde_json::json!([5550001]));
        assert_eq!(v["access_requests"][0], serde_json::json!({"chat_id":7770007,"type":"private","name":"Stranger","username":"stranger_1","last_seen":990,"count":2}));
        // older readers and files: the new fields may be missing
        let old: Status = serde_json::from_str(r#"{"version":1,"updated":5}"#).unwrap();
        assert!(old.access_requests.is_empty() && old.telegram_allowed.is_empty());
        // readers ignore unknown fields and tolerate missing ones
        let back: Status = serde_json::from_str(r#"{"version":1,"updated":5,"future":true,"discord":{"state":"ready"}}"#).unwrap();
        assert_eq!(back.discord.unwrap().state, "ready");
    }

    #[test]
    fn write_read_render() {
        let d = tmpdir("status");
        let f = d.join("status.json");
        write(&f, &sample()).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o644);
        }
        let back = read(&f).unwrap();
        assert_eq!(back, sample());
        let text = render(&back, 1000);
        assert!(text.contains("discord: ready as OSSC Router, connected 100 s ago, latency 87 ms"), "{text}");
        assert!(text.contains("session: 1 identify, 2 resume, 2 reconnect, resumable"), "{text}");
        assert!(text.contains("telegram: polling"), "{text}");
        assert!(text.contains("last error 50 s ago"), "{text}");
        assert!(text.contains("telegram access: 1 chat(s) allowed, 1 request(s)") && text.contains("7770007 Stranger (private @stranger_1) asked 2x, last 10 s ago"), "{text}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
