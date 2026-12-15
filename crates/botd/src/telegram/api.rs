//! The Telegram Bot API (https://api.telegram.org/bot<token>/<method>): getMe, getUpdates (long
//! polling), sendMessage (HTML), sendChatAction, setMyCommands. The token is in the request path
//! only; requests are labelled `telegram <method>` and errors carry Telegram's description
//! (redacted), never the URL.

use crate::http::{Method, Request, Transport};
use crate::secret::{Redactor, TelegramToken};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt;
use std::time::Duration;

pub const HOST: &str = "api.telegram.org";
pub const USER_AGENT: &str = concat!("botd/", env!("CARGO_PKG_VERSION"));
/// getUpdates waits up to this long for an update (server side).
pub const POLL_S: u64 = 50;
const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug, PartialEq)]
pub enum TgError {
    Net { route: String, msg: String },
    Api { route: String, code: u16, description: String, retry_after: Option<u64> },
}

impl TgError {
    pub fn code(&self) -> Option<u16> {
        match self {
            TgError::Api { code, .. } => Some(*code),
            TgError::Net { .. } => None,
        }
    }
    /// 401 (bad token) or 404 (no such bot): retrying cannot help.
    pub fn token_rejected(&self) -> bool {
        matches!(self.code(), Some(401) | Some(404))
    }
    pub fn retry_after(&self) -> Option<u64> {
        match self {
            TgError::Api { retry_after, .. } => *retry_after,
            TgError::Net { .. } => None,
        }
    }
    pub fn retryable(&self) -> bool {
        match self {
            TgError::Net { .. } => true,
            TgError::Api { code, .. } => *code == 429 || *code == 409 || *code >= 500,
        }
    }
}

impl fmt::Display for TgError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TgError::Net { route, msg } => write!(f, "{route}: {msg}"),
            TgError::Api { route, code, description, .. } => {
                write!(f, "{route}: {code} {description}")?;
                match code {
                    401 | 404 => write!(f, " (check the bot token from @BotFather)"),
                    409 if description.contains("webhook") => write!(f, " (a webhook is set for this bot; botd uses getUpdates)"),
                    409 => write!(f, " (another program polls this bot, e.g. `alertd chat-ids`; it stops when that ends)"),
                    _ => Ok(()),
                }
            }
        }
    }
}

#[derive(Deserialize)]
struct Envelope {
    ok: bool,
    result: Option<Value>,
    error_code: Option<u16>,
    description: Option<String>,
    parameters: Option<Params>,
}

#[derive(Deserialize)]
struct Params {
    retry_after: Option<u64>,
}

/// Telegram's answer -> its `result`, or the error.
pub fn parse_response(route: &str, status: u16, body: &[u8], r: &Redactor) -> Result<Value, TgError> {
    let env: Option<Envelope> = serde_json::from_slice(body).ok();
    match env {
        Some(Envelope { ok: true, result, .. }) => Ok(result.unwrap_or(Value::Null)),
        Some(e) => Err(TgError::Api {
            route: route.to_string(),
            code: e.error_code.unwrap_or(status),
            description: crate::report::clean(&r.redact(e.description.as_deref().unwrap_or("error")), 160),
            retry_after: e.parameters.and_then(|p| p.retry_after).map(|s| s.min(3600)),
        }),
        None => Err(TgError::Api { route: route.to_string(), code: status, description: "answer is not JSON".into(), retry_after: None }),
    }
}

pub struct Api<T: Transport> {
    t: T,
    token: TelegramToken,
    redactor: Redactor,
}

impl<T: Transport> Api<T> {
    pub fn new(t: T, token: TelegramToken, redactor: Redactor) -> Api<T> {
        Api { t, token, redactor }
    }

    #[cfg(test)]
    pub fn transport(&self) -> &T {
        &self.t
    }

    pub async fn call(&self, method: &str, body: &Value, timeout: Duration) -> Result<Value, TgError> {
        let route = format!("telegram {method}");
        let req = Request::new(Method::Post, format!("/bot{}/{method}", self.token.expose()), route.clone(), Some(body));
        let resp = self.t.send(&req, timeout).await.map_err(|e| TgError::Net { route: route.clone(), msg: self.redactor.redact(&e.0) })?;
        parse_response(&route, resp.status, &resp.body, &self.redactor)
    }

    /// The bot's @username (also checks the token).
    pub async fn get_me(&self) -> Result<String, TgError> {
        let v = self.call("getMe", &json!({}), TIMEOUT).await?;
        Ok(crate::report::clean(v.get("username").and_then(Value::as_str).unwrap_or(""), 64))
    }

    pub async fn get_updates(&self, offset: Option<i64>) -> Result<Value, TgError> {
        let mut body = json!({"timeout": POLL_S, "allowed_updates": ["message"], "limit": 50});
        if let Some(o) = offset {
            body["offset"] = json!(o);
        }
        self.call("getUpdates", &body, Duration::from_secs(POLL_S + 15)).await
    }

    /// One HTML message (at most 4096 characters; see render::chunks). A 429 with a short
    /// retry_after is waited out twice at most.
    pub async fn send_message(&self, chat: i64, html: &str, reply_to: Option<i64>) -> Result<(), TgError> {
        let mut body = json!({
            "chat_id": chat,
            "text": html,
            "parse_mode": "HTML",
            "link_preview_options": {"is_disabled": true},
        });
        if let Some(m) = reply_to {
            body["reply_parameters"] = json!({"message_id": m, "allow_sending_without_reply": true});
        }
        let mut tries = 0;
        loop {
            match self.call("sendMessage", &body, TIMEOUT).await {
                Err(e) if e.code() == Some(429) && tries < 2 && e.retry_after().unwrap_or(1) <= 30 => {
                    tries += 1;
                    tokio::time::sleep(Duration::from_secs(e.retry_after().unwrap_or(1))).await;
                }
                r => return r.map(drop),
            }
        }
    }

    pub async fn typing(&self, chat: i64) -> Result<(), TgError> {
        self.call("sendChatAction", &json!({"chat_id": chat, "action": "typing"}), TIMEOUT).await.map(drop)
    }

    pub async fn set_commands(&self, commands: &Value) -> Result<(), TgError> {
        self.call("setMyCommands", &json!({"commands": commands}), TIMEOUT).await.map(drop)
    }
}

/// The command menu: the Core commands plus /id (admin commands are not advertised).
pub fn menu(commands: &[crate::commands::Spec]) -> Value {
    let mut v: Vec<Value> = commands
        .iter()
        .filter(|c| !c.admin())
        .map(|c| json!({"command": c.name, "description": c.description}))
        .collect();
    v.push(json!({"command": "id", "description": "Show this chat's id (to get it allowed)"}));
    Value::Array(v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::{Fake, reply};
    use crate::secret::tests::{TELEGRAM_FAKE, TELEGRAM_SECRET, redactor};

    fn api(f: Fake) -> Api<Fake> {
        Api::new(f, TelegramToken::parse(TELEGRAM_FAKE).unwrap(), redactor())
    }

    #[test]
    fn responses() {
        let r = redactor();
        assert_eq!(parse_response("telegram getMe", 200, br#"{"ok":true,"result":{"id":1,"username":"OSSCRTBot"}}"#, &r).unwrap()["username"], "OSSCRTBot");
        let e = parse_response("telegram getUpdates", 409, br#"{"ok":false,"error_code":409,"description":"Conflict: terminated by other getUpdates request; make sure that only one bot instance is running"}"#, &r).unwrap_err();
        assert_eq!(e.code(), Some(409));
        assert!(e.retryable() && !e.token_rejected());
        assert!(e.to_string().ends_with("(another program polls this bot, e.g. `alertd chat-ids`; it stops when that ends)"), "{e}");
        let e = parse_response("telegram getUpdates", 409, br#"{"ok":false,"error_code":409,"description":"Conflict: can't use getUpdates method while webhook is active; use deleteWebhook to delete the webhook first"}"#, &r).unwrap_err();
        assert!(e.to_string().contains("a webhook is set"), "{e}");
        let e = parse_response("telegram sendMessage", 429, br#"{"ok":false,"error_code":429,"description":"Too Many Requests: retry after 7","parameters":{"retry_after":7}}"#, &r).unwrap_err();
        assert_eq!(e.retry_after(), Some(7));
        let e = parse_response("telegram getMe", 401, br#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#, &r).unwrap_err();
        assert!(e.token_rejected() && !e.retryable());
        assert_eq!(e.to_string(), "telegram getMe: 401 Unauthorized (check the bot token from @BotFather)");
        let e = parse_response("telegram getMe", 502, b"<html>Bad Gateway</html>", &r).unwrap_err();
        assert!(e.retryable() && e.to_string().contains("502 answer is not JSON"));
        let e = parse_response("telegram x", 400, format!(r#"{{"ok":false,"error_code":400,"description":"bad {TELEGRAM_FAKE}"}}"#).as_bytes(), &r).unwrap_err();
        assert!(!e.to_string().contains(TELEGRAM_SECRET), "{e}");
    }

    #[tokio::test(start_paused = true)]
    async fn requests_and_429_retry() {
        let a = api(Fake::new(vec![
            reply(200, r#"{"ok":true,"result":{"username":"OSSCRTBot"}}"#),
            reply(200, r#"{"ok":true,"result":[]}"#),
            reply(429, r#"{"ok":false,"error_code":429,"description":"Too Many Requests: retry after 3","parameters":{"retry_after":3}}"#),
            reply(200, r#"{"ok":true,"result":{}}"#),
            Err(crate::http::NetError(format!("connect: /bot{TELEGRAM_FAKE}/x"))),
        ]));
        assert_eq!(a.get_me().await.unwrap(), "OSSCRTBot");
        a.get_updates(Some(42)).await.unwrap();
        let t0 = tokio::time::Instant::now();
        a.send_message(-100, "<b>x</b>", Some(7)).await.unwrap();
        assert!(t0.elapsed() >= Duration::from_secs(3));
        let e = a.typing(5).await.unwrap_err();
        assert!(!e.to_string().contains(TELEGRAM_SECRET) && e.to_string().contains("/bot[telegram token]/x"), "{e}");
        let seen = a.transport().seen();
        assert_eq!(seen[0].1, format!("/bot{TELEGRAM_FAKE}/getMe"));
        assert_eq!(seen[0].2, "telegram getMe");
        assert_eq!(seen[1].3.as_ref().unwrap(), &json!({"timeout": 50, "allowed_updates": ["message"], "limit": 50, "offset": 42}));
        let send = seen[2].3.as_ref().unwrap();
        assert_eq!(send["parse_mode"], "HTML");
        assert_eq!(send["reply_parameters"]["message_id"], 7);
        assert_eq!(seen[3].2, "telegram sendMessage", "the retry");
        assert!(seen.iter().all(|(_, _, route, _)| !route.contains(TELEGRAM_SECRET)));
    }

    #[test]
    fn command_menu() {
        let m = menu(&crate::commands::COMMANDS);
        let names: Vec<&str> = m.as_array().unwrap().iter().map(|c| c["command"].as_str().unwrap()).collect();
        assert_eq!(names, ["status", "temp", "clients", "network", "dns", "vpn", "alerts", "help", "id"]);
    }
}
