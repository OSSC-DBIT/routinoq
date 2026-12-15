//! Telegram access requests: chats that sent /start or /id without being in `allowed_chat_ids`.
//! botd keeps the last [`MAX_REQUESTS`] distinct chats (deduplicated by chat id, the chat seen
//! least recently goes first) in its status file, for rweb's Telegram access page, and in
//! `$STATE_DIRECTORY/access-requests.json`, so they survive the restart that allowing a chat
//! causes. Only the chat's id, type, display name, @username, when and how often: never the
//! message text. Names are written by strangers: control and bidi-override characters are removed
//! and they are cut to [`MAX_NAME`] characters (readers escape them).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAX_REQUESTS: usize = 20;
pub const MAX_NAME: usize = 64;

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct AccessRequest {
    pub chat_id: i64,
    /// "private", "group", "supergroup", "channel" or "unknown"
    #[serde(rename = "type")]
    pub kind: String,
    /// "First Last" for a person, the title for a group (cleaned, at most MAX_NAME characters).
    pub name: String,
    /// The @username without the @, if Telegram gave a valid one.
    pub username: Option<String>,
    pub last_seen: u64,
    pub count: u32,
}

/// Telegram's chat type, from a fixed list.
pub fn kind(s: Option<&str>) -> &'static str {
    match s {
        Some("private") => "private",
        Some("group") => "group",
        Some("supergroup") => "supergroup",
        Some("channel") => "channel",
        _ => "unknown",
    }
}

/// A display name for the page: no control characters, no bidi overrides or other invisible
/// formatting that could reorder what is shown next to it, at most MAX_NAME characters.
pub fn clean_name(s: &str) -> String {
    let visible: String = s
        .chars()
        // ZWNJ/ZWJ (U+200C/D) stay: Kannada, Devanagari and other scripts need them
        .filter(|c| !matches!(*c, '\u{200B}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}' | '\u{00AD}'))
        .collect();
    crate::report::clean(&visible, MAX_NAME)
}

/// Telegram usernames: 1-32 of [A-Za-z0-9_]; anything else is dropped.
pub fn username(s: Option<&str>) -> Option<String> {
    s.filter(|u| !u.is_empty() && u.len() <= 32 && u.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).map(str::to_string)
}

/// One more request from `chat_id`. `name` is the raw name (cleaned here).
pub fn record(list: &mut Vec<AccessRequest>, chat_id: i64, chat_kind: Option<&str>, name: &str, user: Option<&str>, now: u64) {
    if chat_id == 0 {
        return;
    }
    let (kind, name, user) = (kind(chat_kind).to_string(), clean_name(name), username(user));
    match list.iter_mut().find(|r| r.chat_id == chat_id) {
        Some(r) => {
            // a later message without a name or type does not erase what is known
            if kind != "unknown" {
                r.kind = kind;
            }
            if !name.is_empty() {
                r.name = name;
            }
            if user.is_some() {
                r.username = user;
            }
            r.last_seen = now.max(r.last_seen);
            r.count = r.count.saturating_add(1);
        }
        None => {
            while list.len() >= MAX_REQUESTS {
                let Some(oldest) = list.iter().enumerate().min_by_key(|(_, r)| r.last_seen).map(|(i, _)| i) else { break };
                list.remove(oldest);
            }
            list.push(AccessRequest { chat_id, kind, name, username: user, last_seen: now, count: 1 });
        }
    }
    list.sort_by(|a, b| b.last_seen.cmp(&a.last_seen).then(a.chat_id.cmp(&b.chat_id)));
}

#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct File {
    version: u32,
    access_requests: Vec<AccessRequest>,
}

/// `$STATE_DIRECTORY/access-requests.json` (None outside systemd: then nothing is kept).
pub fn file_path() -> Option<PathBuf> {
    let d = std::env::var_os("STATE_DIRECTORY")?;
    let first = d.to_string_lossy().split(':').next()?.to_string();
    (!first.is_empty()).then(|| PathBuf::from(first).join("access-requests.json"))
}

/// The saved list (empty if missing or unreadable); every entry is cleaned and bounded again.
pub fn load(path: &Path) -> Vec<AccessRequest> {
    let Ok(text) = std::fs::read(path) else { return Vec::new() };
    if text.len() > 64 * 1024 {
        return Vec::new();
    }
    let f: File = serde_json::from_slice(&text).unwrap_or_default();
    let mut out = Vec::new();
    for r in f.access_requests {
        if r.chat_id == 0 || out.iter().any(|o: &AccessRequest| o.chat_id == r.chat_id) {
            continue;
        }
        out.push(AccessRequest { kind: kind(Some(&r.kind)).to_string(), name: clean_name(&r.name), username: username(r.username.as_deref()), ..r });
    }
    out.sort_by_key(|r| std::cmp::Reverse(r.last_seen));
    out.truncate(MAX_REQUESTS);
    out
}

/// Written atomically (temp file + rename), mode 0600 (botd's own state).
pub fn save(path: &Path, list: &[AccessRequest]) -> std::io::Result<()> {
    use std::io::Write;
    let json = serde_json::to_vec(&File { version: 1, access_requests: list.to_vec() }).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        f.write_all(&json)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::tests::tmpdir;

    #[test]
    fn dedupe_count_and_newest_first() {
        let mut l = Vec::new();
        record(&mut l, 7770007, Some("private"), "Stranger", Some("stranger_1"), 100);
        record(&mut l, -1001234567890, Some("supergroup"), "OSSC core", None, 110);
        record(&mut l, 7770007, Some("private"), "Stranger Renamed", Some("stranger_1"), 120);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0], AccessRequest { chat_id: 7770007, kind: "private".into(), name: "Stranger Renamed".into(), username: Some("stranger_1".into()), last_seen: 120, count: 2 });
        assert_eq!((l[1].chat_id, l[1].kind.as_str(), l[1].count), (-1001234567890, "supergroup", 1));
        record(&mut l, 7770007, None, "", None, 125);
        assert_eq!((l[0].name.as_str(), l[0].kind.as_str(), l[0].username.as_deref(), l[0].count), ("Stranger Renamed", "private", Some("stranger_1"), 3));
        record(&mut l, 0, None, "zero", None, 130);
        assert_eq!(l.len(), 2, "chat 0 is never recorded");
    }

    #[test]
    fn bounded_to_the_most_recent_chats() {
        let mut l = Vec::new();
        for i in 0..50i64 {
            record(&mut l, 1000 + i, Some("private"), "x", None, 100 + i as u64);
        }
        assert_eq!(l.len(), MAX_REQUESTS);
        assert_eq!(l[0].chat_id, 1049);
        assert!(l.iter().all(|r| r.chat_id >= 1030), "the least recently seen went first");
        // an old chat asking again comes back to the top without growing the list
        record(&mut l, 1035, Some("private"), "x", None, 999);
        assert_eq!((l.len(), l[0].chat_id, l[0].count), (MAX_REQUESTS, 1035, 2));
    }

    #[test]
    fn stranger_supplied_text_is_cleaned() {
        let mut l = Vec::new();
        let evil = format!("<b>Evil</b>\n\u{202E}gnp.exe\u{200B} {}", "x".repeat(200));
        record(&mut l, 5, Some("<script>"), &evil, Some("bad name!"), 1);
        let r = &l[0];
        assert_eq!(r.kind, "unknown");
        assert_eq!(r.username, None);
        assert!(!r.name.contains('\n') && !r.name.contains('\u{202E}') && !r.name.contains('\u{200B}'), "{:?}", r.name);
        assert!(r.name.chars().count() <= MAX_NAME + 1 && r.name.ends_with('…'), "{:?}", r.name);
        assert!(r.name.starts_with("<b>Evil</b> gnp.exe"), "escaping is the reader's job: {:?}", r.name);
        assert_eq!(clean_name("\u{0915}\u{094D}\u{200D}\u{0937}\u{200C}a"), "\u{0915}\u{094D}\u{200D}\u{0937}\u{200C}a", "joiners in Indic names stay");
        assert_eq!(username(Some("ossc_core_2")), Some("ossc_core_2".into()));
        assert_eq!(username(Some(&"a".repeat(33))), None);
        // the JSON for rweb carries no message text: only these fields
        let v = serde_json::to_value(r).unwrap();
        let mut keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["chat_id", "count", "last_seen", "name", "type", "username"]);
    }

    #[test]
    fn saved_and_loaded() {
        let d = tmpdir("access");
        let p = d.join("access-requests.json");
        assert!(load(&p).is_empty());
        let mut l = Vec::new();
        record(&mut l, 7770007, Some("private"), "Stranger", Some("stranger_1"), 100);
        record(&mut l, -5, Some("group"), "Group", None, 200);
        save(&p, &l).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        }
        assert_eq!(load(&p), l);
        // a tampered or broken file is cleaned again or ignored
        std::fs::write(&p, r#"{"version":1,"access_requests":[{"chat_id":0},{"chat_id":3,"type":"evil","name":"a\nb","username":"x y"},{"chat_id":3}]}"#).unwrap();
        let back = load(&p);
        assert_eq!(back.len(), 1);
        assert_eq!((back[0].kind.as_str(), back[0].name.as_str(), back[0].username.clone()), ("unknown", "a b", None));
        std::fs::write(&p, "{broken").unwrap();
        assert!(load(&p).is_empty());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
