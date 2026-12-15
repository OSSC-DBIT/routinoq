//! The Telegram frontend: getMe, setMyCommands, then long polling with getUpdates (offset
//! tracking, allowed_updates ["message"]); each command runs in its own task. Errors back off:
//! 409 (another getUpdates client, e.g. `alertd chat-ids`, or a webhook) at least 10 s, 429 as
//! long as Telegram asks, others 2 s doubling to 5 min; 401/404 (token rejected) stop the
//! frontend. Notifications go to `notify_chat_ids`, each retried for up to an hour.

use super::api::{Api, TgError, menu};
use super::render::chunks;
use super::update::{Action, Message, chat_id_text, decide, next_offset, parse_updates};
use crate::app::{App, backoff};
use crate::commands::{self, COMMANDS, Frontend};
use crate::config::TelegramCfg;
use crate::http::Transport;
use crate::report::Report;
use crate::status;
use crate::timefmt::{SANE_UNIX, unix_now};
use crate::info;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};

const F: Frontend = Frontend::Telegram;
/// Commands older than this (by the message date) are not answered (e.g. sent while botd was down).
const MAX_AGE_S: u64 = 300;
/// /id and /start replies to chats that are not allowed: at most one per chat per minute.
const ID_COOLDOWN: Duration = Duration::from_secs(60);
const NOTICE_RETRY_FOR: Duration = Duration::from_secs(3600);

#[derive(Debug, PartialEq)]
pub enum End {
    Stopped,
    Fatal(String),
}

/// What to do after a failed call: wait, or stop.
pub fn after_error(e: &TgError, failures: u32) -> Result<Duration, String> {
    if e.token_rejected() {
        return Err(format!("{e}; Telegram stays off until botd is restarted with a new token"));
    }
    let base = backoff(failures, Duration::from_secs(300));
    Ok(match e.code() {
        Some(409) => base.max(Duration::from_secs(10)),
        Some(429) => Duration::from_secs(e.retry_after().unwrap_or(5).clamp(1, 3600)),
        _ => base,
    })
}

async fn sleep_or_stop(d: Duration, shutdown: &mut watch::Receiver<bool>) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(d) => false,
        _ = crate::app::stopped(shutdown) => true,
    }
}

async fn send_report<T: Transport>(api: &Api<T>, app: &App, chat: i64, r: &Report, reply_to: Option<i64>) -> Result<(), TgError> {
    for (i, c) in chunks(r, app.cfg.utc_offset_s).iter().enumerate() {
        api.send_message(chat, c, if i == 0 { reply_to } else { None }).await?;
    }
    Ok(())
}

async fn handle<T: Transport>(app: Arc<App>, api: Arc<Api<T>>, m: Message, action: Action, fatal: mpsc::Sender<String>) {
    let chat = m.chat.id;
    let now = unix_now();
    let (result, served, what) = match action {
        Action::Ignore => return,
        Action::Run { spec, admin } => {
            if spec.slow {
                let _ = api.typing(chat).await;
            }
            let r = commands::execute(spec, &app.ctx, F, admin).await;
            (send_report(&api, &app, chat, &r, Some(m.message_id)).await, true, format!("/{}", spec.name))
        }
        Action::Help { admin } => {
            (send_report(&api, &app, chat, &crate::views::help(F, admin, now), Some(m.message_id)).await, true, "/start".into())
        }
        Action::ChatId { allowed } => {
            let html = super::render::escape(&chat_id_text(chat, allowed));
            (api.send_message(chat, &html, Some(m.message_id)).await, allowed, "/id".into())
        }
        Action::AdminOnly => (
            api.send_message(chat, "This command is for the router admins only.", Some(m.message_id)).await,
            false,
            "admin command".into(),
        ),
        Action::Unknown(c) => (send_report(&api, &app, chat, &commands::unknown(&c, now), Some(m.message_id)).await, false, format!("/{c}")),
    };
    status::update(app.status(), |s| {
        let f = s.frontend(F);
        if served {
            f.commands_served += 1;
        } else {
            f.commands_denied += 1;
        }
    });
    match result {
        Ok(()) => info!("telegram: {what} in chat {chat}: answered"),
        Err(e) if e.token_rejected() => {
            let _ = fatal.send(e.to_string()).await;
        }
        Err(e) => app.error(F, &format!("reply to {what}: {e}")),
    }
}

async fn notifications<T: Transport>(app: Arc<App>, api: Arc<Api<T>>, chats: Vec<i64>, mut rx: mpsc::Receiver<Report>, fatal: mpsc::Sender<String>) {
    while let Some(r) = rx.recv().await {
        for &chat in &chats {
            let until = tokio::time::Instant::now() + NOTICE_RETRY_FOR;
            let mut failures = 0;
            loop {
                match send_report(&api, &app, chat, &r, None).await {
                    Ok(()) => {
                        status::update(app.status(), |s| s.frontend(F).notifications_sent += 1);
                        info!("telegram: posted \"{}\"", r.title);
                        break;
                    }
                    Err(e) if e.token_rejected() => {
                        let _ = fatal.send(e.to_string()).await;
                        return;
                    }
                    Err(e) if e.retryable() && tokio::time::Instant::now() < until => {
                        failures += 1;
                        if failures == 1 {
                            app.error(F, &format!("notification \"{}\": {e} (retrying)", r.title));
                        }
                        let wait = after_error(&e, failures).unwrap_or(Duration::from_secs(60)).min(Duration::from_secs(300));
                        tokio::time::sleep(wait).await;
                    }
                    Err(e) => {
                        app.error(F, &format!("notification \"{}\" dropped: {e}", r.title));
                        status::update(app.status(), |s| s.frontend(F).notifications_failed += 1);
                        break;
                    }
                }
            }
        }
    }
}

async fn register_menu<T: Transport>(app: Arc<App>, api: Arc<Api<T>>) {
    let mut failures = 0;
    loop {
        match api.set_commands(&menu(&COMMANDS)).await {
            Ok(()) => {
                info!("telegram: command menu set");
                return;
            }
            Err(e) => {
                failures += 1;
                if !e.retryable() || failures > 20 {
                    app.error(F, &format!("setMyCommands: {e}"));
                    return;
                }
                tokio::time::sleep(after_error(&e, failures).unwrap_or(Duration::from_secs(60))).await;
            }
        }
    }
}

pub async fn run<T: Transport + 'static>(
    app: Arc<App>,
    cfg: TelegramCfg,
    api: Arc<Api<T>>,
    notices: mpsc::Receiver<Report>,
    mut shutdown: watch::Receiver<bool>,
) -> End {
    let set = |state: &str, connected: bool| {
        let changed = status::update(app.status(), |s| {
            let f = s.frontend(F);
            let changed = f.state != state || f.connected != connected;
            f.state = state.into();
            if connected && !f.connected {
                f.since = Some(unix_now());
            }
            f.connected = connected;
            changed
        });
        if changed {
            app.write_status();
        }
    };
    // getMe: checks the token and gives the @name for /cmd@name in groups
    let mut failures = 0;
    let username = loop {
        let r = tokio::select! {
            r = api.get_me() => r,
            _ = crate::app::stopped(&mut shutdown) => return End::Stopped,
        };
        match r {
            Ok(u) => break u,
            Err(e) => {
                failures += 1;
                match after_error(&e, failures) {
                    Err(fatal) => {
                        set("fatal", false);
                        app.error(F, &fatal);
                        return End::Fatal(fatal);
                    }
                    Ok(wait) => {
                        set("backoff", false);
                        if failures == 1 || failures % 10 == 0 {
                            app.error(F, &format!("{e} (retrying in {} s)", wait.as_secs()));
                        }
                        if sleep_or_stop(wait, &mut shutdown).await {
                            return End::Stopped;
                        }
                    }
                }
            }
        }
    };
    info!("telegram: connected as @{username}; {} allowed chat(s)", cfg.allowed_chat_ids.len());
    status::update(app.status(), |s| s.frontend(F).bot_user = Some(format!("@{username}")));
    set("polling", true);

    let (fatal_tx, mut fatal_rx) = mpsc::channel::<String>(4);
    let tasks = [
        tokio::spawn(register_menu(app.clone(), api.clone())),
        tokio::spawn(notifications(app.clone(), api.clone(), cfg.notify_chat_ids.clone(), notices, fatal_tx.clone())),
    ];
    app.first_ready(F);

    let mut offset: Option<i64> = None;
    let mut failures = 0u32;
    let mut cooldown: HashMap<i64, tokio::time::Instant> = HashMap::new();
    let end = loop {
        let r = tokio::select! {
            r = api.get_updates(offset) => r,
            _ = crate::app::stopped(&mut shutdown) => break End::Stopped,
            Some(f) = fatal_rx.recv() => break End::Fatal(f),
        };
        let result = match r {
            Ok(v) => v,
            Err(e) => {
                failures += 1;
                match after_error(&e, failures) {
                    Err(fatal) => break End::Fatal(fatal),
                    Ok(wait) => {
                        set("backoff", false);
                        if failures == 1 || failures % 10 == 0 || e.code() == Some(409) && failures <= 3 {
                            app.error(F, &format!("{e} (retrying in {} s)", wait.as_secs()));
                        }
                        if sleep_or_stop(wait, &mut shutdown).await {
                            break End::Stopped;
                        }
                        continue;
                    }
                }
            }
        };
        if failures > 0 {
            info!("telegram: polling again");
        }
        failures = 0;
        set("polling", true);
        let updates = parse_updates(&result);
        offset = next_offset(offset, &updates);
        if !updates.is_empty() {
            status::update(app.status(), |s| s.frontend(F).last_event = Some(unix_now()));
        }
        let now = unix_now();
        for u in updates {
            let Some(m) = u.message else { continue };
            if now >= SANE_UNIX && m.date > 0 && now.saturating_sub(m.date) > MAX_AGE_S {
                continue;
            }
            let action = decide(&cfg, &m, &username);
            if let Action::ChatId { allowed: false } = action {
                app.access_request(&m.chat, now);
                let t = tokio::time::Instant::now();
                if cooldown.get(&m.chat.id).is_some_and(|last| t.duration_since(*last) < ID_COOLDOWN) {
                    continue;
                }
                if cooldown.len() > 1000 {
                    cooldown.retain(|_, last| t.duration_since(*last) < ID_COOLDOWN);
                }
                cooldown.insert(m.chat.id, t);
            }
            if action != Action::Ignore {
                tokio::spawn(handle(app.clone(), api.clone(), m, action, fatal_tx.clone()));
            }
        }
    };
    for t in &tasks {
        t.abort();
    }
    match &end {
        End::Fatal(f) => {
            set("fatal", false);
            app.error(F, f);
        }
        End::Stopped => set("stopped", false),
    }
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::tests::sample;
    use crate::http::tests::{Fake, reply};
    use crate::secret::TelegramToken;
    use crate::secret::tests::{TELEGRAM_FAKE, redactor, tmpdir};

    fn app(dir: &std::path::Path) -> (Arc<App>, mpsc::Receiver<Report>) {
        let (tx, rx) = mpsc::channel(8);
        let mut cfg = sample();
        cfg.paths.status = dir.join("status.json");
        let ctx = commands::tests::ctx("127.0.0.1:9".parse().unwrap());
        (Arc::new(App::new(cfg, ctx, redactor(), dir.join("status.json"), None, None, Some(tx)).with_access_file(Some(dir.join("access.json")))), rx)
    }

    fn api(f: Fake) -> Arc<Api<Fake>> {
        Arc::new(Api::new(f, TelegramToken::parse(TELEGRAM_FAKE).unwrap(), redactor()))
    }

    #[test]
    fn error_policy() {
        let api_err = |code: u16, ra: Option<u64>| TgError::Api { route: "telegram getUpdates".into(), code, description: "x".into(), retry_after: ra };
        assert!(after_error(&api_err(401, None), 1).is_err());
        assert!(after_error(&api_err(404, None), 1).is_err());
        assert_eq!(after_error(&api_err(409, None), 1), Ok(Duration::from_secs(10)), "409: at least 10 s");
        assert_eq!(after_error(&api_err(409, None), 6), Ok(Duration::from_secs(64)));
        assert_eq!(after_error(&api_err(429, Some(37)), 1), Ok(Duration::from_secs(37)), "429: as long as asked");
        assert_eq!(after_error(&api_err(429, None), 9), Ok(Duration::from_secs(5)));
        assert_eq!(after_error(&api_err(502, None), 1), Ok(Duration::from_secs(2)));
        assert_eq!(after_error(&api_err(502, None), 30), Ok(Duration::from_secs(300)), "capped");
        assert_eq!(after_error(&TgError::Net { route: "r".into(), msg: "m".into() }, 3), Ok(Duration::from_secs(8)));
    }

    /// A whole session against a scripted API: getMe fails once, a 409, a 429, then updates
    /// from an allowed chat and a stranger; a queued notification; then shutdown.
    #[tokio::test(start_paused = true)]
    async fn polling_session() {
        let now = unix_now();
        let updates = format!(
            r#"{{"ok":true,"result":[
              {{"update_id":10,"message":{{"message_id":1,"from":{{"id":5550001,"is_bot":false}},"chat":{{"id":5550001,"type":"private"}},"date":{now},"text":"/temp"}}}},
              {{"update_id":11,"message":{{"message_id":2,"from":{{"id":7770007,"is_bot":false}},"chat":{{"id":7770007,"type":"private","first_name":"Stranger"}},"date":{now},"text":"/id"}}}},
              {{"update_id":12,"message":{{"message_id":3,"from":{{"id":7770007,"is_bot":false}},"chat":{{"id":7770007,"type":"private"}},"date":{now},"text":"/id"}}}},
              {{"update_id":13,"message":{{"message_id":4,"from":{{"id":7770007,"is_bot":false}},"chat":{{"id":7770007,"type":"private"}},"date":{now},"text":"/clients"}}}},
              {{"update_id":14,"message":{{"message_id":5,"from":{{"id":5550001,"is_bot":false}},"chat":{{"id":5550001,"type":"private"}},"date":{},"text":"/status"}}}}
            ]}}"#,
            now - 3600
        );
        let ok = r#"{"ok":true,"result":true}"#;
        let fake = Fake::routed(vec![
            ("telegram getMe", reply(502, "bad gateway")),
            ("telegram getMe", reply(200, r#"{"ok":true,"result":{"id":7123456789,"is_bot":true,"username":"OSSCRTBot"}}"#)),
            ("telegram setMyCommands", reply(200, ok)),
            ("telegram getUpdates", reply(409, r#"{"ok":false,"error_code":409,"description":"Conflict: terminated by other getUpdates request"}"#)),
            ("telegram getUpdates", reply(429, r#"{"ok":false,"error_code":429,"description":"Too Many Requests","parameters":{"retry_after":7}}"#)),
            ("telegram getUpdates", reply(200, &updates)),
            // online x2 chats, /temp, /id, WAN down x2 chats
            ("telegram sendMessage", reply(200, ok)),
            ("telegram sendMessage", reply(200, ok)),
            ("telegram sendMessage", reply(200, ok)),
            ("telegram sendMessage", reply(200, ok)),
            ("telegram sendMessage", reply(200, ok)),
            ("telegram sendMessage", reply(200, ok)),
        ]);
        let dir = tmpdir("tg-session");
        let (app, rx) = app(&dir);
        let api = api(fake);
        let (stop_tx, stop_rx) = watch::channel(false);
        let t0 = tokio::time::Instant::now();
        let task = tokio::spawn(run(app.clone(), app.cfg.telegram.clone().unwrap(), api.clone(), rx, stop_rx));
        tokio::time::sleep(Duration::from_secs(30)).await;
        app.queue(F, crate::views::notice(&crate::notify::Notice::WanDown { iface: Some("usb0".into()), since: now }, &crate::sources::tests::fixture(), 3));
        tokio::time::sleep(Duration::from_secs(5)).await;
        stop_tx.send(true).unwrap();
        assert_eq!(task.await.unwrap(), End::Stopped);
        assert!(t0.elapsed() >= Duration::from_secs(19), "2 s + 10 s + 7 s of backoff");

        let seen = api.transport().seen();
        let sends: Vec<(i64, String)> = seen
            .iter()
            .filter(|(_, _, route, _)| route == "telegram sendMessage")
            .map(|(_, _, _, b)| {
                let b = b.as_ref().unwrap();
                (b["chat_id"].as_i64().unwrap(), b["text"].as_str().unwrap().to_string())
            })
            .collect();
        let to = |chat: i64| sends.iter().filter(|(c, _)| *c == chat).map(|(_, t)| t.clone()).collect::<Vec<_>>();
        // the allowed chat: "router online", /temp answered (the hour-old /status is not), the WAN notice
        let mine = to(5550001);
        assert_eq!(mine.len(), 3, "{mine:?}");
        assert!(mine[0].starts_with("<b>Router online</b>"), "{mine:?}");
        assert_eq!(mine.iter().filter(|t| t.starts_with("<b>Temperatures</b>")).count(), 1, "{mine:?}");
        assert!(mine.iter().all(|t| !t.contains("· status")), "old command skipped");
        assert_eq!(mine.iter().filter(|t| t.starts_with("<b>[!] WAN down</b>")).count(), 1, "{mine:?}");
        // the stranger: one chat-id reply (the second /id is within the cooldown), no /clients
        assert_eq!(to(7770007), ["Your chat id is 7770007; ask an admin to allow it."]);
        // notifications also go to the allowed group
        assert_eq!(to(-1001234567890).len(), 2);
        // the offset advanced past the last update
        let polls: Vec<&Option<serde_json::Value>> = seen.iter().filter(|(_, _, r, _)| r == "telegram getUpdates").map(|(_, _, _, b)| b).collect();
        assert!(polls.len() >= 4);
        assert_eq!(polls[3].as_ref().unwrap()["offset"], 15);
        assert!(seen.iter().any(|(_, _, r, _)| r == "telegram setMyCommands"));
        let st = app.status().lock().unwrap().clone();
        let tg = st.telegram.unwrap();
        assert_eq!(tg.bot_user.as_deref(), Some("@OSSCRTBot"));
        assert_eq!(tg.state, "stopped");
        assert_eq!((tg.commands_served, tg.commands_denied), (1, 1));
        assert_eq!(tg.notifications_sent, 4, "two notices to two chats");
        assert!(st.last_online_post.is_some(), "online posted at first connect");
        // the stranger's two /id: one access request, counted twice, no message text; the
        // allowed chat's commands are not requests
        assert_eq!(st.access_requests.len(), 1, "{:?}", st.access_requests);
        let r = &st.access_requests[0];
        assert_eq!((r.chat_id, r.kind.as_str(), r.count), (7770007, "private", 2));
        assert_eq!(r.name, "Stranger");
        let on_disk = std::fs::read_to_string(dir.join("status.json")).unwrap();
        assert!(on_disk.contains("\"access_requests\"") && on_disk.contains("7770007") && !on_disk.contains("/id"), "{on_disk}");
        // saved for the restart that allowing a chat causes
        app.persist_access(true);
        assert_eq!(crate::telegram::access::load(&dir.join("access.json")), st.access_requests);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn rejected_token_is_fatal() {
        let dir = tmpdir("tg-fatal");
        let (app, rx) = app(&dir);
        let api = api(Fake::routed(vec![("telegram getMe", reply(401, r#"{"ok":false,"error_code":401,"description":"Unauthorized"}"#))]));
        let (_stop_tx, stop_rx) = watch::channel(false);
        match run(app.clone(), app.cfg.telegram.clone().unwrap(), api, rx, stop_rx).await {
            End::Fatal(f) => assert!(f.contains("401 Unauthorized") && !f.contains(TELEGRAM_FAKE), "{f}"),
            e => panic!("{e:?}"),
        }
        assert_eq!(app.status().lock().unwrap().telegram.as_ref().unwrap().state, "fatal");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
