//! Discord REST (https://discord.com/api/v10) over a [`Transport`]: the gateway URL, guild command
//! registration, interaction replies and channel messages. Rate limits are respected per route
//! (see ratelimit.rs): a 429 waits `retry_after` (up to 30 s, then gives up with
//! [`RestError::RateLimited`]); 5xx is retried twice. Errors name the route label, never the
//! path (interaction tokens are in paths).

use crate::config::Snowflake;
use crate::http::{Method, Request, Transport};
use crate::ratelimit::{Limiter, retry_after};
use crate::secret::{InteractionToken, Redactor};
use serde::Deserialize;
use serde_json::Value;
use std::fmt;
use std::sync::Mutex;
use tokio::time::{Duration, Instant};

pub const HOST: &str = "discord.com";
pub const API: &str = "/api/v10";
pub const USER_AGENT: &str = concat!("DiscordBot (botd, ", env!("CARGO_PKG_VERSION"), ")");
const MAX_WAIT: Duration = Duration::from_secs(30);
const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq)]
pub enum RestError {
    Net { route: String, msg: String },
    Http { route: String, status: u16, code: Option<u64>, message: String },
    RateLimited { route: String, retry_after: Duration },
}

impl RestError {
    /// The token is wrong or revoked: stop (like gateway close 4004).
    pub fn unauthorized(&self) -> bool {
        matches!(self, RestError::Http { status: 401, .. })
    }
    pub fn retryable(&self) -> bool {
        match self {
            RestError::Net { .. } | RestError::RateLimited { .. } => true,
            RestError::Http { status, .. } => *status >= 500,
        }
    }
}

impl fmt::Display for RestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RestError::Net { route, msg } => write!(f, "{route}: {msg}"),
            RestError::RateLimited { route, retry_after } => write!(f, "{route}: rate limited for {:.1} s", retry_after.as_secs_f64()),
            RestError::Http { route, status, code, message } => {
                write!(f, "{route}: HTTP {status}")?;
                if let Some(c) = code {
                    write!(f, " (code {c})")?;
                }
                if !message.is_empty() {
                    write!(f, " {message}")?;
                }
                match status {
                    401 => write!(f, " (the bot token was rejected)"),
                    403 => write!(f, " (missing permission: can the bot view and post in the channel?)"),
                    _ => Ok(()),
                }
            }
        }
    }
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct SessionStartLimit {
    pub total: u32,
    pub remaining: u32,
    pub reset_after: u64,
}

#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct GatewayBot {
    pub url: String,
    pub session_start_limit: Option<SessionStartLimit>,
}

pub struct Rest<T: Transport> {
    t: T,
    limiter: Mutex<Limiter>,
    app_id: Snowflake,
    redactor: Redactor,
}

impl<T: Transport> Rest<T> {
    pub fn new(t: T, app_id: Snowflake, redactor: Redactor) -> Rest<T> {
        Rest { t, limiter: Mutex::new(Limiter::default()), app_id, redactor }
    }

    fn limiter(&self) -> std::sync::MutexGuard<'_, Limiter> {
        self.limiter.lock().unwrap_or_else(|p| p.into_inner())
    }

    async fn call(&self, method: Method, path: String, route: String, body: Option<&Value>) -> Result<Vec<u8>, RestError> {
        let req = Request::new(method, format!("{API}{path}"), route.clone(), body);
        for attempt in 0..4u32 {
            let wait = self.limiter().wait(&route, Instant::now());
            if let Some(w) = wait {
                if w > MAX_WAIT {
                    return Err(RestError::RateLimited { route, retry_after: w });
                }
                tokio::time::sleep(w).await;
            }
            let resp = self
                .t
                .send(&req, TIMEOUT)
                .await
                .map_err(|e| RestError::Net { route: route.clone(), msg: self.redactor.redact(&e.0) })?;
            let now = Instant::now();
            self.limiter().update(&route, &resp.rate, now);
            match resp.status {
                200..=299 => return Ok(resp.body),
                429 => {
                    let (ra, global) = retry_after(&resp.body, &resp.rate);
                    self.limiter().limited(&route, ra, global, now);
                    if ra > MAX_WAIT {
                        return Err(RestError::RateLimited { route, retry_after: ra });
                    }
                }
                500 | 502 | 503 | 504 if attempt < 2 => tokio::time::sleep(Duration::from_secs(u64::from(attempt) + 1)).await,
                status => {
                    #[derive(Deserialize)]
                    struct E {
                        code: Option<u64>,
                        message: Option<String>,
                    }
                    let e: Option<E> = serde_json::from_slice(&resp.body).ok();
                    let message = e.as_ref().and_then(|e| e.message.as_deref()).map(|m| crate::report::clean(&self.redactor.redact(m), 120)).unwrap_or_default();
                    return Err(RestError::Http { route, status, code: e.and_then(|e| e.code), message });
                }
            }
        }
        Err(RestError::RateLimited { route, retry_after: Duration::from_secs(1) })
    }

    fn json(route: &str, body: &[u8]) -> Result<Value, RestError> {
        serde_json::from_slice(body).map_err(|_| RestError::Net { route: route.to_string(), msg: "response is not JSON".into() })
    }

    /// GET /gateway/bot: the gateway URL and the identify budget (also checks the token).
    pub async fn gateway_bot(&self) -> Result<GatewayBot, RestError> {
        let route = "GET /gateway/bot".to_string();
        let body = self.call(Method::Get, "/gateway/bot".into(), route.clone(), None).await?;
        serde_json::from_slice(&body).map_err(|_| RestError::Net { route, msg: "unexpected /gateway/bot answer".into() })
    }

    /// PUT the whole command list for the guild (idempotent: the same list changes nothing).
    pub async fn register(&self, guild: Snowflake, commands: &Value) -> Result<usize, RestError> {
        let route = format!("PUT /applications/guilds/{guild}/commands");
        let body = self.call(Method::Put, format!("/applications/{}/guilds/{guild}/commands", self.app_id), route.clone(), Some(commands)).await?;
        Ok(Self::json(&route, &body)?.as_array().map_or(0, Vec::len))
    }

    /// POST /interactions/{id}/{token}/callback
    pub async fn callback(&self, id: Snowflake, token: &InteractionToken, body: &Value) -> Result<(), RestError> {
        let route = format!("POST /interactions/{id}/callback");
        self.call(Method::Post, format!("/interactions/{id}/{}/callback", token.path_segment()), route, Some(body)).await.map(drop)
    }

    /// PATCH /webhooks/{app}/{token}/messages/@original: the deferred reply's content.
    pub async fn edit_original(&self, id: Snowflake, token: &InteractionToken, body: &Value) -> Result<(), RestError> {
        let route = format!("PATCH /webhooks/interaction/{id}/@original");
        self.call(Method::Patch, format!("/webhooks/{}/{}/messages/@original", self.app_id, token.path_segment()), route, Some(body)).await.map(drop)
    }

    /// POST /channels/{id}/messages
    pub async fn post_message(&self, channel: Snowflake, body: &Value) -> Result<(), RestError> {
        let route = format!("POST /channels/{channel}/messages");
        self.call(Method::Post, format!("/channels/{channel}/messages"), route, Some(body)).await.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::{Fake, reply};
    use crate::http::{NetError, RateHeaders, Response};
    use crate::secret::tests::{DISCORD_FAKE, DISCORD_MAC, redactor};
    use serde_json::json;

    fn rest(replies: Vec<Result<Response, NetError>>) -> Rest<Fake> {
        Rest::new(Fake::new(replies), Snowflake(123_456_789_012_345_678), redactor())
    }

    fn limited(body: &str) -> Result<Response, NetError> {
        Ok(Response { status: 429, rate: RateHeaders::default(), body: body.as_bytes().to_vec() })
    }

    #[tokio::test(start_paused = true)]
    async fn paths_routes_and_bodies() {
        let r = rest(vec![reply(200, r#"{"url":"wss://gateway.discord.gg","shards":1,"session_start_limit":{"total":1000,"remaining":999,"reset_after":14400000,"max_concurrency":1}}"#), reply(200, "[{},{}]"), reply(204, ""), reply(200, "{}"), reply(200, "{}")]);
        let g = r.gateway_bot().await.unwrap();
        assert_eq!(g.url, "wss://gateway.discord.gg");
        assert_eq!(g.session_start_limit.unwrap().remaining, 999);
        assert_eq!(r.register(Snowflake(1), &json!([{"name": "a"}, {"name": "b"}])).await.unwrap(), 2);
        let tok = InteractionToken::parse("aW50ZXJhY3Rpb24.tok-en_1").unwrap();
        r.callback(Snowflake(9), &tok, &json!({"type": 5})).await.unwrap();
        r.edit_original(Snowflake(9), &tok, &json!({"content": "x"})).await.unwrap();
        r.post_message(Snowflake(77), &json!({"content": "y"})).await.unwrap();
        let seen = r.t.seen();
        let paths: Vec<(Method, &str, &str)> = seen.iter().map(|(m, p, r, _)| (*m, p.as_str(), r.as_str())).collect();
        assert_eq!(
            paths,
            [
                (Method::Get, "/api/v10/gateway/bot", "GET /gateway/bot"),
                (Method::Put, "/api/v10/applications/123456789012345678/guilds/1/commands", "PUT /applications/guilds/1/commands"),
                (Method::Post, "/api/v10/interactions/9/aW50ZXJhY3Rpb24.tok-en_1/callback", "POST /interactions/9/callback"),
                (Method::Patch, "/api/v10/webhooks/123456789012345678/aW50ZXJhY3Rpb24.tok-en_1/messages/@original", "PATCH /webhooks/interaction/9/@original"),
                (Method::Post, "/api/v10/channels/77/messages", "POST /channels/77/messages"),
            ]
        );
        assert!(seen.iter().all(|(_, _, route, _)| !route.contains("tok-en")), "route labels carry no token");
        assert_eq!(seen[2].3, Some(json!({"type": 5})));
    }

    #[tokio::test(start_paused = true)]
    async fn retries_429_after_retry_after() {
        let r = rest(vec![limited(r#"{"message":"You are being rate limited.","retry_after":2.5,"global":false}"#), reply(200, "{}")]);
        let t0 = Instant::now();
        r.post_message(Snowflake(77), &json!({})).await.unwrap();
        assert!(t0.elapsed() >= Duration::from_millis(2500), "{:?}", t0.elapsed());
        assert_eq!(r.t.seen().len(), 2);
        // the bucket is remembered: a request right after waits for its reset too
        let r = rest(vec![
            Ok(Response { status: 200, rate: RateHeaders { remaining: Some(0), reset_after: Some(4.0), ..Default::default() }, body: b"{}".to_vec() }),
            reply(200, "{}"),
            reply(200, "{}"),
        ]);
        r.post_message(Snowflake(77), &json!({})).await.unwrap();
        let t0 = Instant::now();
        r.post_message(Snowflake(77), &json!({})).await.unwrap();
        assert!(t0.elapsed() >= Duration::from_secs(4));
        let t1 = Instant::now();
        r.post_message(Snowflake(78), &json!({})).await.unwrap();
        assert!(t1.elapsed() < Duration::from_millis(10), "another channel's bucket is free");
    }

    #[tokio::test(start_paused = true)]
    async fn long_429_and_global() {
        let r = rest(vec![limited(r#"{"retry_after":120,"global":true}"#)]);
        let e = r.post_message(Snowflake(77), &json!({})).await.unwrap_err();
        assert!(matches!(e, RestError::RateLimited { .. }) && e.retryable(), "{e}");
        // the global limit now blocks every route: no request is sent
        let e = r.callback(Snowflake(1), &InteractionToken::parse("t").unwrap(), &json!({})).await.unwrap_err();
        assert!(matches!(e, RestError::RateLimited { .. }));
        assert_eq!(r.t.seen().len(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn errors_are_labelled_and_redacted() {
        let r = rest(vec![
            reply(401, r#"{"message":"401: Unauthorized","code":0}"#),
            reply(403, r#"{"message":"Missing Access","code":50001}"#),
            Err(NetError(format!("connect: Bot {DISCORD_FAKE}"))),
            reply(503, "upstream"),
            reply(503, "upstream"),
            reply(503, "upstream"),
            reply(400, &format!(r#"{{"message":"echo {DISCORD_FAKE}","code":50035}}"#)),
        ]);
        let e = r.gateway_bot().await.unwrap_err();
        assert!(e.unauthorized() && !e.retryable());
        assert_eq!(e.to_string(), "GET /gateway/bot: HTTP 401 (code 0) 401: Unauthorized (the bot token was rejected)");
        let e = r.post_message(Snowflake(77), &json!({})).await.unwrap_err();
        assert_eq!(e.to_string(), "POST /channels/77/messages: HTTP 403 (code 50001) Missing Access (missing permission: can the bot view and post in the channel?)");
        let e = r.post_message(Snowflake(77), &json!({})).await.unwrap_err();
        assert!(e.retryable());
        assert_eq!(e.to_string(), "POST /channels/77/messages: connect: Bot [discord token]");
        let e = r.post_message(Snowflake(77), &json!({})).await.unwrap_err();
        assert!(matches!(e, RestError::Http { status: 503, .. }) && e.retryable(), "two retries, then the error: {e}");
        let e = r.post_message(Snowflake(77), &json!({})).await.unwrap_err();
        assert!(!e.to_string().contains(DISCORD_MAC), "{e}");
        assert_eq!(r.t.left(), 0);
    }
}
