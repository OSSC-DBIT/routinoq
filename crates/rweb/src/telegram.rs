//! The Telegram access page: who may use botd's Telegram bot, who asked, and which chat gets
//! alertd's temperature alerts. rweb reads botd.toml and alertd.toml (both 0644) and botd's status
//! file; changes are queued (`Request::TelegramChat`, `Request::AlertChat`) and made by `rweb apply`
//! (root). "Ignore" only hides a request here: the ignored ids live in rweb's state directory.

use crate::edit::TgConf;
use crate::html::{dur, strip_emoji};
use crate::status::{AccessRequest, BOTD_FRESH_S, BotdStatus, Loaded};
use crate::ui::{self, Btn, Tone, badge, card, empty, error_box, field, form, group, note, row, row_html, warn};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Locally ignored requests: chat id -> when (unix s). A chat that asks again later shows again.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Ignored {
    pub version: u32,
    pub ignored: BTreeMap<i64, u64>,
}

const MAX_IGNORED: usize = 200;

pub fn ignored_path(state: &Path) -> PathBuf {
    state.join("telegram-ignored.json")
}

pub fn load_ignored(state: &Path) -> Ignored {
    std::fs::read(ignored_path(state)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Hide `chat` until it asks again; keeps the newest MAX_IGNORED entries.
pub fn ignore(state: &Path, chat: i64, now: u64) -> std::io::Result<()> {
    let mut ig = load_ignored(state);
    ig.version = 1;
    ig.ignored.insert(chat, now);
    while ig.ignored.len() > MAX_IGNORED {
        let oldest = ig.ignored.iter().min_by_key(|(_, t)| **t).map(|(k, _)| *k);
        match oldest {
            Some(k) => ig.ignored.remove(&k),
            None => break,
        };
    }
    let text = serde_json::to_vec(&ig).map_err(std::io::Error::other)?;
    crate::pending::write_atomic(&ignored_path(state), &text, 0o600)
}

/// Everything the page shows.
pub struct View<'a> {
    pub now: u64,
    /// botd.toml: Err(None) missing, Err(Some(why)) unreadable.
    pub botd: Result<TgConf, Option<String>>,
    /// alertd.toml's chat_id: Err(None) missing (alertd not installed).
    pub alertd: Result<Option<i64>, Option<String>>,
    pub status: &'a Loaded<BotdStatus>,
    pub ignored: &'a Ignored,
    pub botd_path: &'a Path,
}

/// A stranger's display name: cleaned by botd, escaped by the caller; emoji stripped here.
fn name_of(r: &AccessRequest) -> String {
    let n = strip_emoji(&r.name);
    let n: String = n.chars().filter(|c| !c.is_control()).take(64).collect();
    if n.trim().is_empty() { "Unknown chat".into() } else { n }
}

fn username(r: &AccessRequest) -> Option<String> {
    r.username.as_deref().filter(|u| !u.is_empty() && u.len() <= 32 && u.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')).map(|u| format!("@{u}"))
}

fn kind_of(id: i64, r: Option<&AccessRequest>) -> &'static str {
    match r.map(|r| r.kind.as_str()) {
        Some("private") => "private chat",
        Some("group") => "group",
        Some("supergroup") => "supergroup",
        Some("channel") => "channel",
        _ if id < 0 => "group",
        _ => "private chat",
    }
}

impl View<'_> {
    fn requests(&self) -> &[AccessRequest] {
        self.status.ok().map(|s| s.access_requests.as_slice()).unwrap_or(&[])
    }

    fn known(&self, id: i64) -> Option<&AccessRequest> {
        self.requests().iter().find(|r| r.chat_id == id)
    }

    fn allowed(&self) -> &[i64] {
        self.botd.as_ref().map(|c| c.allowed.as_slice()).unwrap_or(&[])
    }

    /// Requests from chats that are not allowed and not ignored since they last asked; newest first.
    pub fn pending(&self) -> Vec<&AccessRequest> {
        let mut v: Vec<&AccessRequest> = self
            .requests()
            .iter()
            .filter(|r| r.chat_id != 0 && !self.allowed().contains(&r.chat_id))
            .filter(|r| self.ignored.ignored.get(&r.chat_id).is_none_or(|at| r.last_seen > *at))
            .collect();
        v.sort_by_key(|r| std::cmp::Reverse(r.last_seen));
        v
    }

    fn alert_chat(&self) -> Option<i64> {
        self.alertd.as_ref().ok().copied().flatten()
    }

    fn bot_name(&self) -> String {
        self.status.ok().and_then(|s| s.telegram.as_ref()).and_then(|t| t.bot_user.clone()).filter(|u| u.len() <= 40).unwrap_or_else(|| "the bot".into())
    }
}

fn chat_label(v: &View, id: i64) -> String {
    v.known(id).map(name_of).unwrap_or_else(|| format!("Chat {id}"))
}

pub fn page(v: &View, csrf: &str, err: Option<&str>) -> String {
    let mut out = String::new();
    if let Some(e) = err {
        out.push_str(&error_box(e));
    }
    // ---- the bot
    let mut st = String::from("<div class=\"card\">");
    match v.status {
        Loaded::Ok(s, mtime) => {
            let at = if s.updated > 0 { s.updated } else { mtime.unwrap_or(0) };
            let fresh = v.now.saturating_sub(at) <= BOTD_FRESH_S;
            let tg = s.telegram.as_ref();
            let state = match (fresh, tg) {
                (false, _) => format!("not running (last update {} ago)", dur(v.now.saturating_sub(at))),
                (true, None) => "running, Telegram not configured (no [telegram] table or no token)".into(),
                (true, Some(t)) => format!("{}{}", t.state, if t.connected { ", connected" } else { "" }),
            };
            let on = fresh && tg.is_some_and(|t| t.connected);
            st.push_str(&row_html(Some("send"), &format!("Telegram bot {}", v.bot_name()), Some(&state), &if on { badge("online", Tone::Solid, true) } else { badge("offline", Tone::Line, false) }));
            if let (Some(running), Ok(conf)) = (&s.telegram_allowed, &v.botd) {
                if fresh && running != &conf.allowed {
                    st.push_str(&row(Some("refresh-cw"), "Restart pending", Some("The bot still runs with an older allowed list; it restarts when the change is applied."), None));
                }
            }
        }
        Loaded::Missing => st.push_str(&row_html(Some("send"), "Telegram bot", Some("botd is not running (no status file at /run/botd/status.json)"), &badge("offline", Tone::Line, false))),
        Loaded::Bad(e) => st.push_str(&row_html(Some("send"), "Telegram bot", Some(&format!("botd's status file is unreadable: {e}")), &badge("unknown", Tone::Line, false))),
    }
    let conf_line = match &v.botd {
        Ok(c) if c.table => format!("{} allowed in {}", ui::count(c.allowed.len(), "chat"), v.botd_path.display()),
        Ok(_) => format!("{} has no [telegram] table: the Telegram bot is off", v.botd_path.display()),
        Err(None) => format!("{} does not exist (botd is not installed)", v.botd_path.display()),
        Err(Some(e)) => format!("{} is not readable: {e}", v.botd_path.display()),
    };
    st.push_str(&row(Some("settings-2"), "Configuration", Some(&conf_line), None));
    st.push_str("</div>");
    out.push_str(&group("Bot", &st, None));

    let editable = matches!(&v.botd, Ok(c) if c.table);
    // ---- requests
    let pending = v.pending();
    let req = if pending.is_empty() {
        card(&empty(
            "inbox",
            "No one is waiting",
            Some(&format!("Ask the person to send /start to {} from the chat that should get access; it shows up here.", v.bot_name())),
        ))
    } else {
        let mut c = String::from("<div class=\"card\">");
        for r in &pending {
            let mut detail = vec![kind_of(r.chat_id, Some(r)).to_string(), format!("id {}", r.chat_id)];
            if let Some(u) = username(r) {
                detail.insert(0, u);
            }
            detail.push(format!("asked {} time{}, last {} ago", r.count.max(1), if r.count == 1 { "" } else { "s" }, dur(v.now.saturating_sub(r.last_seen))));
            let id = r.chat_id.to_string();
            let mut acts = String::new();
            if editable {
                acts.push_str(&form("/telegram/allow", csrf, "inline", &format!("{}{}", ui::hidden("chat_id", &id), ui::button("Allow", Btn::Primary, Some("check"), true))));
            }
            acts.push_str(&form("/telegram/ignore", csrf, "inline", &format!("{}{}", ui::hidden("chat_id", &id), ui::button("Ignore", Btn::Ghost, Some("eye-off"), true))));
            c.push_str(&row_html(Some(if r.chat_id < 0 { "users" } else { "user" }), &name_of(r), Some(&detail.join(" · ")), &acts));
        }
        c.push_str("</div>");
        c
    };
    out.push_str(&group(&format!("Asking for access ({})", pending.len()), &req, Some("Chats that sent /start or /id to the bot without being allowed (the last 20 are kept). Ignore only hides one here.")));

    // ---- allowed chats
    let alert = v.alert_chat();
    let mut sheets = String::new();
    let allowed = match &v.botd {
        Ok(c) if c.table && c.allowed.is_empty() => card(&empty("users", "No chat is allowed yet", Some("Allow a request above, or add a chat by its id below."))),
        Ok(c) if c.table => {
            let mut o = String::from("<div class=\"card\">");
            for id in &c.allowed {
                let label = chat_label(v, *id);
                let mut detail = vec![kind_of(*id, v.known(*id)).to_string(), format!("id {id}")];
                if let Some(u) = v.known(*id).and_then(username) {
                    detail.insert(0, u);
                }
                let mut right = String::new();
                if alert == Some(*id) {
                    right.push_str(&badge("temperature alerts", Tone::Solid, false));
                    right.push_str("<button class=\"btn btn-g btn-sm\" disabled title=\"Choose another chat for the temperature alerts first\"><span>Remove</span></button>");
                } else {
                    let sid = format!("rm{}", if *id < 0 { format!("n{}", id.unsigned_abs()) } else { id.to_string() });
                    right.push_str(&ui::sheet_link(&sid, "Remove", Btn::Ghost, Some("user-x"), true));
                    let _ = write!(
                        sheets,
                        "{}",
                        ui::sheet(
                            &sid,
                            &format!("Remove {label}?"),
                            &format!("Chat {id} can no longer use the bot's commands. The bot restarts to apply it."),
                            &form("/telegram/remove", csrf, "", &format!("{}{}", ui::hidden("chat_id", &id.to_string()), ui::button("Remove access", Btn::Destructive, Some("user-x"), false))),
                        )
                    );
                }
                o.push_str(&row_html(Some(if *id < 0 { "users" } else { "user" }), &label, Some(&detail.join(" · ")), &right));
            }
            o.push_str("</div>");
            o
        }
        Ok(_) => warn("botd.toml has no [telegram] table, so the Telegram bot is off. Add [telegram] there (see crates/botd/README.md), then chats can be allowed here."),
        Err(None) => note("botd is not installed: there is no botd.toml."),
        Err(Some(e)) => error_box(&format!("botd.toml is not readable: {e}")),
    };
    let notify_note = match &v.botd {
        Ok(c) if c.notify_explicit => "notify_chat_ids is set in botd.toml: notifications go to the chats listed there, whatever is allowed here.",
        _ => "Allowed chats also get the bot's notifications (notify_chat_ids is not set, so it follows this list).",
    };
    out.push_str(&group(&format!("Allowed chats ({})", v.allowed().len()), &allowed, Some(notify_note)));
    out.push_str(&sheets);

    // ---- add by id
    if editable {
        let add = form(
            "/telegram/add",
            csrf,
            "card",
            &format!(
                "{}{}",
                field(
                    "Chat id",
                    &ui::input("text", "chat_id", "", " inputmode=\"numeric\" pattern=\"-?[0-9]{1,19}\" required autocomplete=\"off\" placeholder=\"5550001 or -1001234567890\""),
                    Some("A person's id is positive, a group's negative. Sending /id to the bot in that chat shows it."),
                ),
                ui::actions(&ui::button("Allow this chat", Btn::Primary, Some("user-plus"), false))
            ),
        );
        out.push_str(&group("Add a chat by id", &add, None));
    }

    // ---- temperature alerts (alertd)
    let alerts = match &v.alertd {
        Err(None) => note("alertd is not installed: there is no alertd.toml."),
        Err(Some(e)) => error_box(&format!("alertd.toml is not readable: {e}")),
        Ok(cur) => {
            let now_line = match cur {
                Some(id) => format!("{} (id {id}){}", chat_label(v, *id), if v.allowed().contains(id) { "" } else { ", not in the allowed list" }),
                None => "none: alerts are only logged".into(),
            };
            let mut opts: Vec<(String, String, bool)> = v.allowed().iter().map(|id| (id.to_string(), format!("{} ({id})", chat_label(v, *id)), *cur == Some(*id))).collect();
            if let Some(id) = cur.filter(|id| !v.allowed().contains(id)) {
                opts.insert(0, (id.to_string(), format!("{} ({id}), current", chat_label(v, id)), true));
            }
            let mut c = row(Some("bell"), "Alerts go to", Some(&now_line), None);
            if opts.is_empty() {
                c.push_str(&row(Some("info"), "Allow a chat first", Some("The alerts chat is chosen from the allowed chats."), None));
                card(&c)
            } else {
                c.push_str(&field("Chat for temperature alerts", &ui::select("chat_id", &opts), Some("The alerts restart to use it.")));
                c.push_str(&ui::actions(&ui::button("Save", Btn::Primary, Some("save"), false)));
                form("/telegram/alerts", csrf, "card", &c)
            }
        }
    };
    out.push_str(&group("Temperature alerts", &alerts, None));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::status::BotFrontend;

    fn status(reqs: Vec<AccessRequest>, now: u64) -> Loaded<BotdStatus> {
        Loaded::Ok(
            BotdStatus {
                version: 1,
                updated: now,
                telegram: Some(BotFrontend { state: "polling".into(), connected: true, bot_user: Some("@OSSCRTBot".into()) }),
                access_requests: reqs,
                telegram_allowed: Some(vec![5550001]),
            },
            Some(now),
        )
    }

    fn req(id: i64, name: &str, seen: u64) -> AccessRequest {
        AccessRequest { chat_id: id, kind: if id < 0 { "supergroup".into() } else { "private".into() }, name: name.into(), username: Some("stranger_1".into()), last_seen: seen, count: 2 }
    }

    #[test]
    fn pending_requests_and_allowed_list() {
        let now = 10_000;
        let st = status(vec![req(7770007, "Stranger \u{1F600}", now - 60), req(5550001, "Pavan", now - 30), req(-1009, "Core group", now - 10), req(4440004, "Ignored one", now - 500)], now);
        let mut ig = Ignored::default();
        ig.ignored.insert(4440004, now - 100);
        let v = View {
            now,
            botd: Ok(TgConf { table: true, allowed: vec![5550001], notify_explicit: false }),
            alertd: Ok(Some(5550001)),
            status: &st,
            ignored: &ig,
            botd_path: Path::new("/etc/rustino/botd.toml"),
        };
        let p: Vec<i64> = v.pending().iter().map(|r| r.chat_id).collect();
        assert_eq!(p, vec![-1009, 7770007], "allowed and ignored ones are not pending; newest first");
        let html = page(&v, "tok", None);
        assert!(html.contains("<b>Stranger</b>") && !html.contains('\u{1F600}'), "emoji stripped: {html}");
        assert!(html.contains("@stranger_1 · private chat · id 7770007 · asked 2 times, last 60 s ago"), "{html}");
        assert!(html.contains("action=\"/telegram/allow\"") && html.contains("name=\"chat_id\" value=\"-1009\""));
        assert!(html.contains("Asking for access (2)") && html.contains("Allowed chats (1)"));
        // the alerts chat cannot be removed until another one gets the alerts
        assert!(html.contains("<b>Pavan</b>") && html.contains("temperature alerts</span><button class=\"btn btn-g btn-sm\" disabled"), "{html}");
        assert!(html.contains("<option value=\"5550001\" selected>Pavan (5550001)</option>"), "{html}");
        // asks again after being ignored: shows again
        let mut ig2 = Ignored::default();
        ig2.ignored.insert(7770007, now - 120);
        let v2 = View { ignored: &ig2, ..v };
        assert!(v2.pending().iter().any(|r| r.chat_id == 7770007));
    }

    #[test]
    fn states_without_botd_or_telegram() {
        let now = 50;
        let none = Loaded::Missing;
        let ig = Ignored::default();
        let v = View { now, botd: Err(None), alertd: Err(None), status: &none, ignored: &ig, botd_path: Path::new("/etc/rustino/botd.toml") };
        let html = page(&v, "t", Some("boom"));
        assert!(html.contains("botd is not running") && html.contains("botd is not installed") && html.contains("alertd is not installed") && html.contains("<p>boom</p>"), "{html}");
        assert!(!html.contains("/telegram/add") && !html.contains("/telegram/allow"));
        let v = View { botd: Ok(TgConf::default()), alertd: Ok(None), ..v };
        let html = page(&v, "t", None);
        assert!(html.contains("no [telegram] table") && !html.contains("/telegram/add"), "{html}");
        assert!(html.contains("none: alerts are only logged") && html.contains("Allow a chat first"));
    }

    #[test]
    fn hostile_names_are_escaped() {
        for h in crate::pages::tests::HOSTILE {
            let now = 100;
            let mut r = req(7770007, h, now);
            r.username = Some(h.into());
            r.kind = h.into();
            let st = status(vec![r], now);
            let ig = Ignored::default();
            let v = View { now, botd: Ok(TgConf { table: true, allowed: vec![7770007, -5], notify_explicit: true }), alertd: Ok(Some(-5)), status: &st, ignored: &ig, botd_path: Path::new(h) };
            let html = page(&v, h, Some(h));
            crate::pages::tests::assert_clean(&html, h);
            assert!(!html.contains(&format!("@{h}")), "a hostile username is dropped");
        }
    }

    #[test]
    fn ignored_file_roundtrip_and_bound() {
        let d = std::env::temp_dir().join(format!("rweb-tg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        ignore(&d, 7, 100).unwrap();
        ignore(&d, -9, 200).unwrap();
        let ig = load_ignored(&d);
        assert_eq!(ig.ignored.get(&7), Some(&100));
        assert_eq!(ig.ignored.get(&-9), Some(&200));
        for i in 0..250 {
            ignore(&d, 1000 + i, 300 + i as u64).unwrap();
        }
        let ig = load_ignored(&d);
        assert_eq!(ig.ignored.len(), MAX_IGNORED);
        assert!(!ig.ignored.contains_key(&7), "the oldest went first");
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(ignored_path(&d)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        std::fs::write(ignored_path(&d), "{broken").unwrap();
        assert_eq!(load_ignored(&d), Ignored::default());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
