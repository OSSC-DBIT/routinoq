//! The Telegram Bot API: sendMessage (HTML parse mode), getMe (token check at start) and
//! getUpdates (for `alertd chat-ids`). The token is only in [`Token`] and in the URL inside
//! [`SecretUrl`]; both print `bot***`, and every error passes `Token::redact` as a backstop.

use crate::http::{self, SendError, clip};
use crate::message::Alert;
use crate::secret::{REDACTED, Token};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt;

pub const API_BASE: &str = "https://api.telegram.org";
const HOST: &str = "api.telegram.org";

/// The request URL; Debug and Display hide the token.
#[derive(Clone)]
pub struct SecretUrl {
    full: String,
    shown: String,
}

impl SecretUrl {
    fn new(base: &str, token: &Token, method: &str) -> SecretUrl {
        SecretUrl {
            full: format!("{base}/bot{}/{method}", token.expose()),
            shown: format!("{base}/bot{REDACTED}/{method}"),
        }
    }
    fn expose(&self) -> &str {
        &self.full
    }
}

impl fmt::Debug for SecretUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.shown)
    }
}

impl fmt::Display for SecretUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.shown)
    }
}

/// One Bot API call: POST `url` with a JSON body. Built without any network, so tests can
/// check the URL path and the body.
#[derive(Clone, Debug)]
pub struct Request {
    pub url: SecretUrl,
    pub body: Value,
}

pub fn send_message(base: &str, token: &Token, chat_id: i64, html: &str) -> Request {
    Request {
        url: SecretUrl::new(base, token, "sendMessage"),
        body: json!({
            "chat_id": chat_id,
            "text": html,
            "parse_mode": "HTML",
            "link_preview_options": { "is_disabled": true },
        }),
    }
}

pub fn get_me(base: &str, token: &Token) -> Request {
    Request { url: SecretUrl::new(base, token, "getMe"), body: json!({}) }
}

pub fn get_updates(base: &str, token: &Token) -> Request {
    // no offset: lists what is pending without confirming (consuming) it
    Request {
        url: SecretUrl::new(base, token, "getUpdates"),
        body: json!({ "limit": 100, "timeout": 0 }),
    }
}

#[derive(Deserialize)]
struct Envelope {
    ok: bool,
    result: Option<Value>,
    error_code: Option<u16>,
    description: Option<String>,
    parameters: Option<Parameters>,
}

#[derive(Deserialize)]
struct Parameters {
    retry_after: Option<f64>,
}

/// Telegram's `{"ok":true,"result":...}` / `{"ok":false,"error_code":..,"description":..}`.
pub fn parse_response(status: u16, body: &str) -> Result<Value, SendError> {
    match serde_json::from_str::<Envelope>(body) {
        Ok(Envelope { ok: true, result, .. }) => Ok(result.unwrap_or(Value::Null)),
        Ok(env) => {
            let code = env.error_code.unwrap_or(status);
            let mut description = clip(env.description.as_deref().unwrap_or("error"), 100);
            if code == 401 || code == 404 {
                description.push_str(" (check the bot token)");
            } else if description.to_ascii_lowercase().contains("chat not found") {
                description.push_str(" (check chat_id, and send /start to the bot first)");
            }
            Err(SendError::Rejected {
                code,
                description,
                retry_after: env.parameters.and_then(|p| p.retry_after).and_then(http::seconds),
            })
        }
        Err(_) => Err(SendError::Rejected {
            code: status,
            description: if (200..300).contains(&status) { "unreadable response".into() } else { "HTTP error".into() },
            retry_after: None,
        }),
    }
}

/// A chat that has messaged the bot (for `alertd chat-ids`).
#[derive(Clone, Debug, PartialEq)]
pub struct Chat {
    pub id: i64,
    pub kind: String,
    pub name: String,
    pub username: Option<String>,
}

/// The distinct chats in a getUpdates result, in order of first appearance.
pub fn parse_chats(result: &Value) -> Vec<Chat> {
    let mut out: Vec<Chat> = Vec::new();
    for u in result.as_array().map(Vec::as_slice).unwrap_or_default() {
        let chat = ["message", "edited_message", "channel_post", "my_chat_member", "chat_member"]
            .iter()
            .find_map(|k| u.get(k)?.get("chat"));
        let Some(c) = chat else { continue };
        let Some(id) = c.get("id").and_then(Value::as_i64) else { continue };
        if out.iter().any(|o| o.id == id) {
            continue;
        }
        let s = |k: &str| c.get(k).and_then(Value::as_str).map(|v| clip(v, 64));
        let name = match (s("first_name"), s("last_name"), s("title")) {
            (Some(f), Some(l), _) => format!("{f} {l}"),
            (Some(f), None, _) => f,
            (None, _, Some(t)) => t,
            _ => String::new(),
        };
        out.push(Chat { id, kind: s("type").unwrap_or_default(), name, username: s("username") });
    }
    out
}

pub struct Client {
    agent: ureq::Agent,
    token: Token,
    base: String,
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("telegram::Client").field("base", &self.base).field("token", &self.token).finish()
    }
}

impl Client {
    pub fn new(token: Token) -> Client {
        Client::with_base(token, API_BASE)
    }

    pub(crate) fn with_base(token: Token, base: &str) -> Client {
        Client { agent: http::agent(), token, base: base.trim_end_matches('/').to_string() }
    }

    /// One HTTPS POST, no retries (the sender thread and `alertd test` retry).
    pub fn call(&self, req: &Request) -> Result<Value, SendError> {
        let r = http::post_json(&self.agent, req.url.expose(), HOST, &req.body)
            .and_then(|reply| parse_response(reply.status, &reply.body));
        r.map_err(|e| e.map_text(|s| self.token.redact(s)))
    }

    pub fn send_message(&self, chat_id: i64, html: &str) -> Result<(), SendError> {
        self.call(&send_message(&self.base, &self.token, chat_id, html)).map(drop)
    }

    /// The bot's @username (checks the token).
    pub fn get_me(&self) -> Result<String, SendError> {
        let v = self.call(&get_me(&self.base, &self.token))?;
        Ok(v.get("username").and_then(Value::as_str).map(|s| clip(s, 64)).unwrap_or_default())
    }

    pub fn chats(&self) -> Result<Vec<Chat>, SendError> {
        Ok(parse_chats(&self.call(&get_updates(&self.base, &self.token))?))
    }
}

/// Telegram as an alert channel: one client, one chat.
#[derive(Debug)]
pub struct Channel {
    pub client: Client,
    pub chat_id: i64,
}

impl crate::sender::Channel for Channel {
    fn name(&self) -> &'static str {
        "telegram"
    }
    fn probe(&self) -> Result<String, SendError> {
        self.client.get_me().map(|u| format!("bot @{u}, chat {}", self.chat_id))
    }
    fn deliver(&self, alert: &Alert) -> Result<(), SendError> {
        self.client.send_message(self.chat_id, &crate::message::telegram_html(alert))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::tests::FAKE;
    use std::time::Duration;

    fn token() -> Token {
        Token::parse(FAKE).unwrap()
    }

    fn secret() -> &'static str {
        FAKE.split_once(':').unwrap().1
    }

    #[test]
    fn send_message_request() {
        let r = send_message(API_BASE, &token(), -100123, "<b>OSSC Router</b>: a &amp; b");
        assert_eq!(r.url.expose(), format!("https://api.telegram.org/bot{FAKE}/sendMessage"));
        let mut keys: Vec<&str> = r.body.as_object().unwrap().keys().map(String::as_str).collect();
        keys.sort();
        assert_eq!(keys, ["chat_id", "link_preview_options", "parse_mode", "text"]);
        assert_eq!(r.body["chat_id"], -100123);
        assert_eq!(r.body["text"], "<b>OSSC Router</b>: a &amp; b");
        assert_eq!(r.body["parse_mode"], "HTML");
        assert_eq!(r.body["link_preview_options"]["is_disabled"], true);
        // the body never carries the token; Debug of the whole request hides it
        let dbg = format!("{r:?} {} {}", r.url, r.body);
        assert!(!dbg.contains(secret()), "{dbg}");
        assert!(dbg.contains("https://api.telegram.org/botbot***/sendMessage"), "{dbg}");
    }

    #[test]
    fn other_requests() {
        let t = token();
        let r = get_me("https://example.test", &t);
        assert_eq!(r.url.expose(), format!("https://example.test/bot{FAKE}/getMe"));
        assert_eq!(r.body, json!({}));
        let r = get_updates(API_BASE, &t);
        assert!(r.url.expose().ends_with("/getUpdates"));
        assert_eq!(r.body["limit"], 100);
        assert!(r.body.get("offset").is_none(), "must not confirm (consume) updates");
    }

    #[test]
    fn responses_and_errors() {
        assert_eq!(parse_response(200, r#"{"ok":true,"result":{"message_id":5}}"#).unwrap()["message_id"], 5);
        let e = parse_response(401, r#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#).unwrap_err();
        assert_eq!(e.to_string(), "401 Unauthorized (check the bot token)");
        assert!(!e.retryable());
        let e = parse_response(400, r#"{"ok":false,"error_code":400,"description":"Bad Request: chat not found"}"#)
            .unwrap_err();
        assert_eq!(e.to_string(), "400 Bad Request: chat not found (check chat_id, and send /start to the bot first)");
        assert!(!e.retryable());
        let e = parse_response(
            429,
            r#"{"ok":false,"error_code":429,"description":"Too Many Requests: retry after 7","parameters":{"retry_after":7}}"#,
        )
        .unwrap_err();
        assert!(e.retryable());
        assert_eq!(e.retry_after(), Some(Duration::from_secs(7)));
        let e = parse_response(502, "<html>Bad Gateway</html>").unwrap_err();
        assert_eq!(e, SendError::Rejected { code: 502, description: "HTTP error".into(), retry_after: None });
        assert!(e.retryable());
        assert!(parse_response(200, "garbage").is_err());
    }

    #[test]
    fn chats_from_get_updates() {
        let result = json!([
            {"update_id": 1, "message": {"message_id": 1, "text": "/start",
              "chat": {"id": 987654321, "type": "private", "first_name": "Pavan", "username": "pavan_g"}}},
            {"update_id": 2, "message": {"chat": {"id": 987654321, "type": "private", "first_name": "Pavan"}}},
            {"update_id": 3, "my_chat_member": {"chat": {"id": -1001234, "type": "supergroup", "title": "Home"}}},
            {"update_id": 4, "edited_message": {"chat": {"id": 5, "type": "private", "first_name": "A", "last_name": "B"}}},
            {"update_id": 5, "callback_query": {"id": "x"}},
            {"update_id": 6, "message": {"chat": {"type": "private"}}}
        ]);
        let c = parse_chats(&result);
        assert_eq!(
            c,
            vec![
                Chat { id: 987654321, kind: "private".into(), name: "Pavan".into(), username: Some("pavan_g".into()) },
                Chat { id: -1001234, kind: "supergroup".into(), name: "Home".into(), username: None },
                Chat { id: 5, kind: "private".into(), name: "A B".into(), username: None },
            ]
        );
        assert!(parse_chats(&json!(null)).is_empty());
        assert!(parse_chats(&json!([])).is_empty());
    }

    #[test]
    fn redaction_of_errors_and_debug() {
        let t = token();
        let leaky = format!("bad uri: https://api.telegram.org/bot{FAKE}/sendMessage");
        let e = SendError::Network(leaky.clone()).map_text(|s| t.redact(s));
        assert!(!e.to_string().contains(secret()) && !format!("{e:?}").contains(secret()));
        let e = SendError::Rejected { code: 400, description: leaky, retry_after: None }.map_text(|s| t.redact(s));
        assert!(!e.to_string().contains(secret()) && !format!("{e:?}").contains(secret()));
        let ch = Channel { client: Client::new(t), chat_id: 42 };
        let dbg = format!("{ch:?}");
        assert!(!dbg.contains(secret()) && dbg.contains(REDACTED), "{dbg}");
    }

    /// The real client against a local endpoint that does not speak TLS: proves the ring
    /// provider and the roots are wired (a missing provider panics at the first request) and
    /// that the error text carries no token. No traffic leaves the machine.
    #[test]
    fn real_https_call_fails_cleanly_without_the_token() {
        let (port, server) = crate::http::tests::not_tls_server(2);
        let c = Client::with_base(token(), &format!("https://127.0.0.1:{port}"));
        for e in [c.send_message(1, "x").unwrap_err(), c.get_me().unwrap_err()] {
            let (text, dbg) = (e.to_string(), format!("{e:?}"));
            assert!(matches!(e, SendError::Network(_)), "{dbg}");
            assert!(e.retryable());
            assert!(!text.contains(secret()) && !dbg.contains(secret()), "{dbg}");
            assert!(!text.contains("/bot"), "{text}");
        }
        server.join().unwrap();
        // plain http is refused before any connection is made
        let c = Client::with_base(token(), "http://127.0.0.1:9");
        let e = c.get_me().unwrap_err();
        assert!(!e.to_string().contains(secret()), "{e}");
    }
}
