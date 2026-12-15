//! getUpdates results: parsing (tolerant: an update botd cannot read still advances the offset),
//! command extraction (`/status`, `/status@OSSCRTBot`; commands for other bots are ignored) and
//! the decision what to do.
//!
//! Chats in `allowed_chat_ids` get every Core command; Admin commands also need the sender in
//! `admin_user_ids`. Every other chat gets an answer only to /start and /id ("your chat id is
//! N; ask an admin to allow it"), at most once a minute per chat, and nothing else.

use crate::commands::{self, Spec};
use crate::config::TelegramCfg;
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize, Debug, Clone)]
pub struct From {
    pub id: i64,
    #[serde(default)]
    pub is_bot: bool,
}

#[derive(Deserialize, Debug, Clone, Default)]
pub struct Chat {
    pub id: i64,
    /// "private", "group", "supergroup", "channel"
    #[serde(rename = "type", default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub first_name: Option<String>,
    #[serde(default)]
    pub last_name: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
}

impl Chat {
    /// "First Last" for a person, the title for a group (raw: access::record cleans it).
    pub fn display_name(&self) -> String {
        match &self.title {
            Some(t) if !t.trim().is_empty() => t.clone(),
            _ => [self.first_name.as_deref(), self.last_name.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" "),
        }
    }
}

#[derive(Deserialize, Debug, Clone)]
pub struct Message {
    pub message_id: i64,
    pub from: Option<From>,
    pub chat: Chat,
    #[serde(default)]
    pub date: u64,
    pub text: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Update {
    pub update_id: i64,
    pub message: Option<Message>,
}

/// Each element on its own: a malformed one keeps its update_id (for the offset) and no message.
pub fn parse_updates(result: &Value) -> Vec<Update> {
    result
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|u| {
                    let update_id = u.get("update_id")?.as_i64()?;
                    let message = u.get("message").and_then(|m| serde_json::from_value::<Message>(m.clone()).ok());
                    Some(Update { update_id, message })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The next offset: one past the highest update_id seen.
pub fn next_offset(current: Option<i64>, updates: &[Update]) -> Option<i64> {
    updates.iter().map(|u| u.update_id + 1).chain(current).max()
}

/// `/Status@OSSCRTBot extra words` -> `status` (for us), None for other bots or no command.
pub fn command(text: &str, bot_username: &str) -> Option<String> {
    let first = text.split_whitespace().next()?;
    let body = first.strip_prefix('/')?;
    let (name, target) = match body.split_once('@') {
        Some((n, t)) => (n, Some(t)),
        None => (body, None),
    };
    if let Some(t) = target {
        if bot_username.is_empty() || !t.eq_ignore_ascii_case(bot_username) {
            return None;
        }
    }
    let name = name.to_ascii_lowercase();
    (!name.is_empty() && name.len() <= 32 && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')).then_some(name)
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Run { spec: &'static Spec, admin: bool },
    /// /start in an allowed chat.
    Help { admin: bool },
    /// /id (anyone), /start (not allowed): the chat id and nothing else.
    ChatId { allowed: bool },
    AdminOnly,
    Unknown(String),
    Ignore,
}

pub fn decide(cfg: &TelegramCfg, m: &Message, bot_username: &str) -> Action {
    if m.from.as_ref().is_some_and(|f| f.is_bot) {
        return Action::Ignore;
    }
    let Some(cmd) = m.text.as_deref().and_then(|t| command(t, bot_username)) else {
        return Action::Ignore;
    };
    let allowed = cfg.allowed_chat_ids.contains(&m.chat.id);
    let admin = allowed && m.from.as_ref().is_some_and(|f| cfg.admin_user_ids.contains(&f.id));
    match cmd.as_str() {
        "id" => Action::ChatId { allowed },
        "start" if allowed => Action::Help { admin },
        "start" => Action::ChatId { allowed: false },
        _ if !allowed => Action::Ignore,
        _ => match commands::find(&cmd) {
            Some(spec) if spec.admin() && !admin => Action::AdminOnly,
            Some(spec) => Action::Run { spec, admin },
            None => Action::Unknown(cmd),
        },
    }
}

pub fn chat_id_text(chat: i64, allowed: bool) -> String {
    if allowed {
        format!("This chat's id is {chat}; it is allowed to use the OSSC router bot.")
    } else {
        format!("Your chat id is {chat}; ask an admin to allow it.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tests::sample;

    const UPDATES: &str = r#"{"ok":true,"result":[
      {"update_id":900001,"message":{"message_id":11,"from":{"id":5550001,"is_bot":false,"first_name":"Pavan","username":"pavan"},
        "chat":{"id":5550001,"first_name":"Pavan","type":"private"},"date":1797224690,"text":"/status","entities":[{"offset":0,"length":7,"type":"bot_command"}]}},
      {"update_id":900002,"message":{"message_id":12,"from":{"id":7770007,"is_bot":false,"first_name":"Stranger"},
        "chat":{"id":7770007,"type":"private"},"date":1797224691,"text":"/id"}},
      {"update_id":900003,"message":{"message_id":13,"from":{"id":7770007,"is_bot":false},"chat":{"id":7770007,"type":"private"},"date":1797224692,"text":"/status"}},
      {"update_id":900004,"edited_message":{"message_id":12,"chat":{"id":1,"type":"private"},"date":1,"text":"/status"}},
      {"update_id":900005,"message":{"message_id":"not a number","chat":{}}},
      {"update_id":900006,"message":{"message_id":14,"from":{"id":5550001,"is_bot":false},"chat":{"id":-1001234567890,"type":"supergroup","title":"OSSC core"},
        "date":1797224693,"text":"/bot@OSSCRTBot"}},
      {"update_id":900007,"message":{"message_id":15,"from":{"id":8880008,"is_bot":false},"chat":{"id":-1001234567890,"type":"supergroup"},
        "date":1797224694,"text":"/bot@osscrtbot"}},
      {"update_id":900008,"message":{"message_id":16,"from":{"id":8880008,"is_bot":false},"chat":{"id":-1001234567890,"type":"supergroup"},
        "date":1797224695,"text":"/temp@SomeOtherBot"}},
      {"update_id":900009,"message":{"message_id":17,"from":{"id":9990009,"is_bot":true},"chat":{"id":5550001,"type":"private"},"date":1797224696,"text":"/status"}}
    ]}"#;

    fn updates() -> Vec<Update> {
        let v: Value = serde_json::from_str(UPDATES).unwrap();
        parse_updates(&v["result"])
    }

    #[test]
    fn parse_and_offset() {
        let u = updates();
        assert_eq!(u.len(), 9);
        assert_eq!(u[0].message.as_ref().unwrap().text.as_deref(), Some("/status"));
        assert!(u[3].message.is_none(), "edited_message is not handled");
        assert!(u[4].message.is_none(), "malformed message, update kept for the offset");
        assert_eq!(next_offset(None, &u), Some(900_010));
        assert_eq!(next_offset(Some(5), &[]), Some(5));
        assert_eq!(next_offset(None, &[]), None);
        assert!(parse_updates(&Value::Null).is_empty());
    }

    #[test]
    fn commands_and_mentions() {
        assert_eq!(command("/status", "OSSCRTBot").as_deref(), Some("status"));
        assert_eq!(command("/Status@OSSCRTBot please", "OSSCRTBot").as_deref(), Some("status"));
        assert_eq!(command("/status@osscrtbot", "OSSCRTBot").as_deref(), Some("status"));
        assert_eq!(command("/status@OtherBot", "OSSCRTBot"), None);
        assert_eq!(command("/status@x", ""), None, "unknown own name: only plain commands");
        assert_eq!(command("hello /status", "OSSCRTBot"), None);
        assert_eq!(command("/", "OSSCRTBot"), None);
        assert_eq!(command("/sta-tus", "OSSCRTBot"), None);
        assert_eq!(command("", "OSSCRTBot"), None);
    }

    #[test]
    fn decisions() {
        let cfg = sample().telegram.unwrap();
        let d: Vec<Action> = updates().iter().map(|u| u.message.as_ref().map_or(Action::Ignore, |m| decide(&cfg, m, "OSSCRTBot"))).collect();
        assert_eq!(d[0], Action::Run { spec: commands::find("status").unwrap(), admin: true }, "allowed private chat of an admin");
        assert_eq!(d[1], Action::ChatId { allowed: false }, "/id answers anyone");
        assert_eq!(d[2], Action::Ignore, "nothing else for strangers");
        assert_eq!(d[3], Action::Ignore);
        assert_eq!(d[4], Action::Ignore);
        assert_eq!(d[5], Action::Run { spec: commands::find("bot").unwrap(), admin: true }, "admin in an allowed group");
        assert_eq!(d[6], Action::AdminOnly, "allowed group, not an admin");
        assert_eq!(d[7], Action::Ignore, "addressed to another bot");
        assert_eq!(d[8], Action::Ignore, "bots are ignored");
        let m = |chat: i64, from: i64, text: &str| Message { message_id: 1, from: Some(From { id: from, is_bot: false }), chat: Chat { id: chat, ..Default::default() }, date: 0, text: Some(text.into()) };
        assert_eq!(decide(&cfg, &m(7770007, 7770007, "/start"), "b"), Action::ChatId { allowed: false });
        assert_eq!(decide(&cfg, &m(5550001, 5550001, "/start"), "b"), Action::Help { admin: true });
        assert_eq!(decide(&cfg, &m(-1001234567890, 8880008, "/start"), "b"), Action::Help { admin: false });
        assert_eq!(decide(&cfg, &m(5550001, 5550001, "/id"), "b"), Action::ChatId { allowed: true });
        assert_eq!(decide(&cfg, &m(5550001, 5550001, "/reboot"), "b"), Action::Unknown("reboot".into()));
        assert_eq!(decide(&cfg, &m(7770007, 7770007, "/reboot"), "b"), Action::Ignore);
        // an admin id in a chat that is not allowed gets nothing more than anyone
        assert_eq!(decide(&cfg, &m(7770007, 5550001, "/status"), "b"), Action::Ignore);
        assert_eq!(chat_id_text(7770007, false), "Your chat id is 7770007; ask an admin to allow it.");
        assert_eq!(chat_id_text(-100123, true), "This chat's id is -100123; it is allowed to use the OSSC router bot.");
    }

    #[test]
    fn chat_names_for_access_requests() {
        let u = updates();
        let private = &u[0].message.as_ref().unwrap().chat;
        assert_eq!((private.kind.as_deref(), private.display_name()), (Some("private"), "Pavan".to_string()));
        let group = &u[5].message.as_ref().unwrap().chat;
        assert_eq!((group.kind.as_deref(), group.display_name()), (Some("supergroup"), "OSSC core".to_string()));
        let c = Chat { id: 1, first_name: Some("A".into()), last_name: Some("B".into()), ..Default::default() };
        assert_eq!(c.display_name(), "A B");
        assert_eq!(Chat::default().display_name(), "");
    }
}
