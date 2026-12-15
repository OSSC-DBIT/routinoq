//! Discord through a channel webhook (no bot account, no gateway connection): POST the webhook
//! URL with `{"content", "username", "embeds", "allowed_mentions"}`; 204 (or 200) is success.
//! GET on the same URL returns the webhook's name, which checks the URL at start. The URL is a
//! secret ([`Webhook`] prints `discord webhook …/1234`); every error passes `Webhook::redact`.

use crate::http::{self, SendError, clip};
use crate::message::Alert;
use crate::secret::Webhook;
use serde::Deserialize;
use serde_json::Value;
use std::time::Duration;

#[derive(Deserialize)]
struct ErrorBody {
    message: Option<String>,
    retry_after: Option<f64>,
    global: Option<bool>,
}

/// Discord's answer. `retry_after_header`: the Retry-After header, used when the body has none.
pub fn parse_response(status: u16, retry_after_header: Option<Duration>, body: &str) -> Result<Value, SendError> {
    if (200..300).contains(&status) {
        return Ok(serde_json::from_str(body).unwrap_or(Value::Null));
    }
    let err: Option<ErrorBody> = serde_json::from_str(body).ok();
    let retry_after = err.as_ref().and_then(|e| e.retry_after).and_then(http::seconds).or(retry_after_header);
    let mut description = clip(err.as_ref().and_then(|e| e.message.as_deref()).unwrap_or("HTTP error"), 100);
    match status {
        429 if err.as_ref().and_then(|e| e.global) == Some(true) => description.push_str(" (global rate limit)"),
        401 | 403 | 404 => description.push_str(" (check the webhook URL; it may have been deleted)"),
        _ => {}
    }
    Err(SendError::Rejected { code: status, description, retry_after })
}

pub struct Client {
    agent: ureq::Agent,
    hook: Webhook,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("discord::Client").field("hook", &self.hook).finish()
    }
}

impl Client {
    pub fn new(hook: Webhook) -> Client {
        Client { agent: http::agent(), hook }
    }

    fn redact(&self, e: SendError) -> SendError {
        e.map_text(|s| self.hook.redact(s))
    }

    /// Execute the webhook with a body from `message::discord_body`. One try, no retries.
    pub fn execute(&self, body: &Value) -> Result<(), SendError> {
        http::post_json(&self.agent, self.hook.expose(), self.hook.host(), body)
            .and_then(|r| parse_response(r.status, r.retry_after, &r.body))
            .map(drop)
            .map_err(|e| self.redact(e))
    }

    /// The webhook's name (checks the URL).
    pub fn name(&self) -> Result<String, SendError> {
        let v = http::get(&self.agent, self.hook.expose(), self.hook.host())
            .and_then(|r| parse_response(r.status, r.retry_after, &r.body))
            .map_err(|e| self.redact(e))?;
        Ok(v.get("name").and_then(Value::as_str).map(|s| clip(s, 80)).unwrap_or_default())
    }
}

/// Discord as an alert channel. `username` is the name the message is posted under.
#[derive(Debug)]
pub struct Channel {
    pub client: Client,
    pub username: String,
}

impl crate::sender::Channel for Channel {
    fn name(&self) -> &'static str {
        "discord"
    }
    fn probe(&self) -> Result<String, SendError> {
        self.client.name().map(|n| format!("webhook \"{n}\" ({:?})", self.client.hook))
    }
    fn deliver(&self, alert: &Alert) -> Result<(), SendError> {
        self.client.execute(&crate::message::discord_body(alert, &self.username))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::tests::{HOOK_TOKEN, hook_url};

    #[test]
    fn success_and_errors() {
        assert_eq!(parse_response(204, None, "").unwrap(), Value::Null);
        assert_eq!(parse_response(200, None, r#"{"id":"1","name":"alerts"}"#).unwrap()["name"], "alerts");
        let e = parse_response(404, None, r#"{"message": "Unknown Webhook", "code": 10015}"#).unwrap_err();
        assert_eq!(e.to_string(), "404 Unknown Webhook (check the webhook URL; it may have been deleted)");
        assert!(!e.retryable());
        let e = parse_response(400, None, r#"{"message":"Cannot send an empty message","code":50006}"#).unwrap_err();
        assert!(!e.retryable());
        let e = parse_response(503, None, "upstream connect error").unwrap_err();
        assert_eq!(e.to_string(), "503 HTTP error");
        assert!(e.retryable());
    }

    #[test]
    fn rate_limit_429() {
        // the body's float seconds win, rounded up
        let e = parse_response(
            429,
            Some(Duration::from_secs(9)),
            r#"{"message": "You are being rate limited.", "retry_after": 0.529, "global": false}"#,
        )
        .unwrap_err();
        assert!(e.retryable());
        assert_eq!(e.retry_after(), Some(Duration::from_secs(1)));
        assert_eq!(e.to_string(), "429 You are being rate limited.");
        // no body: the Retry-After header
        let e = parse_response(429, Some(Duration::from_secs(4)), "").unwrap_err();
        assert_eq!(e.retry_after(), Some(Duration::from_secs(4)));
        let e = parse_response(429, None, r#"{"message":"x","retry_after":30,"global":true}"#).unwrap_err();
        assert_eq!(e.retry_after(), Some(Duration::from_secs(30)));
        assert!(e.to_string().contains("global rate limit"));
    }

    #[test]
    fn client_debug_and_errors_hide_the_url() {
        let hook = Webhook::parse(&hook_url()).unwrap();
        let c = Client::new(hook);
        let dbg = format!("{c:?}");
        assert!(!dbg.contains(HOOK_TOKEN) && dbg.contains("discord webhook …/1234"), "{dbg}");
        let e = c.redact(SendError::Network(format!("bad uri: {}", hook_url())));
        assert_eq!(e.to_string(), "bad uri: discord webhook …/1234");
        let ch = Channel { client: c, username: "OSSC Router".into() };
        assert!(!format!("{ch:?}").contains(HOOK_TOKEN));
    }
}
