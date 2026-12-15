//! The Discord frontend's I/O: the gateway WebSocket (TLS from http.rs, tungstenite for the
//! frames) driven by the state machine in gateway.rs, interaction handling, command
//! registration and the notification sender. Everything that decides is elsewhere and tested;
//! this file only moves bytes.

use super::gateway::{CLOSE_NORMAL, Event, Gateway, Next, Out, Rng};
use super::interaction::{self, APPLICATION_COMMAND, Decision, Interaction};
use super::render;
use super::rest::{self, Rest, RestError};
use crate::app::{App, backoff};
use crate::commands::{self, Access, COMMANDS, Frontend};
use crate::config::DiscordCfg;
use crate::http::{Https, NetError, tls_stream};
use crate::report::Report;
use crate::secret::DiscordToken;
use crate::status::{self, Session};
use crate::timefmt::unix_now;
use crate::{error, info, warn};
use futures_util::{SinkExt, StreamExt};
use serde_json::value::RawValue;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio_rustls::TlsConnector;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::protocol::{CloseFrame, WebSocketConfig};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

const F: Frontend = Frontend::Discord;
const NOTICE_RETRY_FOR: Duration = Duration::from_secs(3600);
type Ws = WebSocketStream<tokio_rustls::client::TlsStream<tokio::net::TcpStream>>;

#[derive(Debug)]
pub enum End {
    Stopped,
    Fatal(String),
}

/// tungstenite's error as a short text. Never its Debug (WriteBufferFull holds the frame,
/// which may be the identify payload with the token).
fn ws_text(e: &WsError) -> String {
    match e {
        WsError::ConnectionClosed | WsError::AlreadyClosed => "connection closed".into(),
        WsError::Io(io) => crate::http::io_kind_text(io),
        WsError::Tls(_) => "TLS error".into(),
        WsError::Capacity(c) => format!("message too large ({c})"),
        WsError::Protocol(p) => format!("WebSocket protocol error ({p})"),
        WsError::WriteBufferFull(_) => "write buffer full".into(),
        WsError::Utf8(_) => "invalid UTF-8".into(),
        WsError::AttackAttempt => "attack attempt detected".into(),
        WsError::Url(_) => "bad gateway URL".into(),
        WsError::Http(r) => format!("HTTP {} during the WebSocket handshake", r.status().as_u16()),
        WsError::HttpFormat(_) => "bad HTTP during the WebSocket handshake".into(),
    }
}

async fn ws_connect(tls: &TlsConnector, url: &str) -> Result<Ws, NetError> {
    let host = url.strip_prefix("wss://").and_then(|r| r.split(['/', '?']).next()).unwrap_or("gateway.discord.gg").to_string();
    let stream = tls_stream(tls, &host, 443).await?;
    let cfg = WebSocketConfig::default().max_message_size(Some(8 << 20)).max_frame_size(Some(8 << 20));
    let hs = tokio_tungstenite::client_async_with_config(url, stream, Some(cfg));
    match tokio::time::timeout(Duration::from_secs(10), hs).await {
        Err(_) => Err(NetError(format!("WebSocket handshake with {host} timed out"))),
        Ok(Err(e)) => Err(NetError(format!("gateway {host}: {}", ws_text(&e)))),
        Ok(Ok((ws, _))) => Ok(ws),
    }
}

struct Shared {
    app: Arc<App>,
    cfg: DiscordCfg,
    rest: Rest<Https>,
    fatal: mpsc::Sender<String>,
}

impl Shared {
    fn fatal_if_unauthorized(&self, e: &RestError) -> bool {
        if e.unauthorized() {
            let _ = self.fatal.try_send(e.to_string());
            true
        } else {
            false
        }
    }
}

async fn handle_interaction(sh: Arc<Shared>, raw: Box<RawValue>) {
    let i = match Interaction::parse(raw.get()) {
        Ok(i) => i,
        Err(e) => return sh.app.error(F, &e),
    };
    if i.kind != APPLICATION_COMMAND {
        return;
    }
    let name = i.command().to_string();
    let who = i.user().map(|u| format!("{} ({})", crate::report::clean(&u.username, 32), u.id)).unwrap_or_else(|| "?".into());
    let spec = commands::find(&name);
    let decision = interaction::authorize(&i, &sh.cfg, spec.map_or(Access::Core, |s| s.access));
    let result = match (decision, spec) {
        (Decision::Deny(d), _) => {
            info!("discord: /{name} by {who} refused ({d:?})");
            status::update(sh.app.status(), |s| s.frontend(F).commands_denied += 1);
            sh.rest.callback(i.id, &i.token, &interaction::ephemeral(&interaction::deny_text(d, &sh.cfg))).await
        }
        (Decision::Allow { .. }, None) => {
            sh.rest.callback(i.id, &i.token, &interaction::reply(render::message(&commands::unknown(&name, unix_now())))).await
        }
        (Decision::Allow { admin }, Some(spec)) => {
            let r = if spec.slow {
                match sh.rest.callback(i.id, &i.token, &interaction::deferred()).await {
                    Ok(()) => {
                        let report = commands::execute(spec, &sh.app.ctx, F, admin).await;
                        sh.rest.edit_original(i.id, &i.token, &render::message(&report)).await
                    }
                    Err(e) => Err(e),
                }
            } else {
                let report = commands::execute(spec, &sh.app.ctx, F, admin).await;
                sh.rest.callback(i.id, &i.token, &interaction::reply(render::message(&report))).await
            };
            if r.is_ok() {
                info!("discord: /{name} by {who}: answered");
                status::update(sh.app.status(), |s| s.frontend(F).commands_served += 1);
            }
            r
        }
    };
    // Not fatal even on 401: callback and @original authenticate with the interaction token
    // (an expired one gives 401), not the bot token.
    if let Err(e) = result {
        sh.app.error(F, &format!("reply to /{name}: {e}"));
    }
}

async fn register(sh: Arc<Shared>) {
    let body = interaction::registration(&COMMANDS);
    let mut failures = 0;
    loop {
        match sh.rest.register(sh.cfg.guild_id, &body).await {
            Ok(n) => return info!("discord: {n} slash commands registered in guild {}", sh.cfg.guild_id),
            Err(e) if sh.fatal_if_unauthorized(&e) => return,
            Err(e) if e.retryable() => {
                failures += 1;
                if failures == 1 {
                    sh.app.error(F, &format!("registering commands: {e} (retrying)"));
                }
                tokio::time::sleep(backoff(failures, Duration::from_secs(300))).await;
            }
            Err(e) => {
                return sh.app.error(
                    F,
                    &format!("registering commands: {e} (was the bot invited with the applications.commands scope? see `botd invite-url`)"),
                );
            }
        }
    }
}

async fn notifications(sh: Arc<Shared>, mut rx: mpsc::Receiver<Report>) {
    while let Some(r) = rx.recv().await {
        let body = render::message(&r);
        let until = tokio::time::Instant::now() + NOTICE_RETRY_FOR;
        let mut failures = 0;
        loop {
            match sh.rest.post_message(sh.cfg.channel_id, &body).await {
                Ok(()) => {
                    info!("discord: posted \"{}\"", r.title);
                    status::update(sh.app.status(), |s| s.frontend(F).notifications_sent += 1);
                    break;
                }
                Err(e) if sh.fatal_if_unauthorized(&e) => return,
                Err(e) if e.retryable() && tokio::time::Instant::now() < until => {
                    failures += 1;
                    if failures == 1 {
                        sh.app.error(F, &format!("notification \"{}\": {e} (retrying)", r.title));
                    }
                    let wait = match &e {
                        RestError::RateLimited { retry_after, .. } => (*retry_after).max(Duration::from_secs(1)),
                        _ => backoff(failures, Duration::from_secs(300)),
                    };
                    tokio::time::sleep(wait).await;
                }
                Err(e) => {
                    sh.app.error(F, &format!("notification \"{}\" dropped: {e}", r.title));
                    status::update(sh.app.status(), |s| s.frontend(F).notifications_failed += 1);
                    break;
                }
            }
        }
    }
}

#[derive(Debug)]
enum Stop {
    Shutdown,
    Fatal(String),
    Closed(Option<u16>),
}

struct Conn<'a, S> {
    sh: &'a Arc<Shared>,
    gw: &'a mut Gateway,
    ws: WebSocketStream<S>,
    first_ready: &'a mut bool,
}

impl<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send> Conn<'_, S> {
    fn sync_status(&self) {
        let (phase, resumable, seq, stats, latency) = (self.gw.phase(), self.gw.resumable(), self.gw.seq(), self.gw.stats.clone(), self.gw.latency_ms);
        status::update(self.sh.app.status(), |s| {
            let f = s.frontend(F);
            f.state = phase.name().into();
            f.latency_ms = latency;
            f.session = Some(Session { resumable, seq, identifies: stats.identifies, resumes: stats.resumes, reconnects: stats.reconnects });
        });
    }

    async fn close(&mut self, code: u16) {
        let frame = CloseFrame { code: CloseCode::from(code), reason: "".into() };
        let _ = tokio::time::timeout(Duration::from_secs(2), self.ws.close(Some(frame))).await;
    }

    /// Execute the machine's outputs; Some(stop) ends the connection.
    async fn exec(&mut self, outs: Vec<Out>) -> Option<Stop> {
        for o in outs {
            match o {
                Out::Send(frame) => {
                    if let Err(e) = self.ws.send(Message::text(frame.text)).await {
                        self.sh.app.error(F, &format!("gateway send: {}", ws_text(&e)));
                        return Some(Stop::Closed(None));
                    }
                }
                Out::Close(code) => {
                    self.close(code).await;
                    return Some(Stop::Closed(None));
                }
                Out::Event(e) => self.event(e),
            }
        }
        None
    }

    fn event(&mut self, e: Event) {
        let app = &self.sh.app;
        let connected_now = matches!(e, Event::Ready { .. } | Event::Resumed);
        match e {
            Event::Ready { user, user_id } => {
                info!("discord: gateway ready as {user} ({user_id})");
                status::update(app.status(), |s| {
                    let f = s.frontend(F);
                    f.connected = true;
                    f.since = Some(unix_now());
                    f.bot_user = Some(user.clone());
                });
                if !*self.first_ready {
                    *self.first_ready = true;
                    app.first_ready(F);
                }
            }
            Event::Resumed => {
                info!("discord: session resumed");
                status::update(app.status(), |s| {
                    let f = s.frontend(F);
                    f.connected = true;
                    f.since = Some(unix_now());
                });
            }
            Event::Interaction(raw) => {
                tokio::spawn(handle_interaction(self.sh.clone(), raw));
            }
            Event::GuildCreate { id, channel_ids } => {
                if id == self.sh.cfg.guild_id.to_string() && !channel_ids.contains(&self.sh.cfg.channel_id.to_string()) {
                    warn!(
                        "discord: channel {} is not visible to the bot in guild {id}; add the bot (or its role) to the private channel's permissions",
                        self.sh.cfg.channel_id
                    );
                }
            }
            Event::Ack { latency_ms } => crate::debug!("discord: heartbeat ack after {latency_ms} ms"),
        }
        self.sync_status();
        if connected_now {
            app.write_status();
        }
    }

    async fn drive(&mut self, shutdown: &mut watch::Receiver<bool>, fatal: &mut mpsc::Receiver<String>) -> Stop {
        let base = self.sh.app.mono_base();
        let mut close_code = None;
        loop {
            let deadline = self.gw.next_deadline().map(|ms| base + Duration::from_millis(ms));
            let timer = async {
                match deadline {
                    Some(t) => tokio::time::sleep_until(t).await,
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                msg = self.ws.next() => match msg {
                    Some(Ok(Message::Text(t))) => {
                        status::update(self.sh.app.status(), |s| s.frontend(F).last_event = Some(unix_now()));
                        let outs = self.gw.on_text(t.as_str(), self.sh.app.mono_ms());
                        if let Some(stop) = self.exec(outs).await {
                            return stop;
                        }
                    }
                    Some(Ok(Message::Close(frame))) => close_code = frame.map(|f| u16::from(f.code)),
                    Some(Ok(_)) => {}
                    Some(Err(e)) => {
                        crate::debug!("discord: gateway read: {}", ws_text(&e));
                        return Stop::Closed(close_code);
                    }
                    None => return Stop::Closed(close_code),
                },
                _ = timer => {
                    let outs = self.gw.on_tick(self.sh.app.mono_ms());
                    if let Some(stop) = self.exec(outs).await {
                        return stop;
                    }
                }
                _ = crate::app::stopped(shutdown) => {
                    self.close(CLOSE_NORMAL).await;
                    return Stop::Shutdown;
                }
                Some(f) = fatal.recv() => {
                    self.close(CLOSE_NORMAL).await;
                    return Stop::Fatal(f);
                }
            }
        }
    }
}

pub async fn run(app: Arc<App>, cfg: DiscordCfg, token: DiscordToken, notices: mpsc::Receiver<Report>, mut shutdown: watch::Receiver<bool>) -> End {
    let tls = crate::http::tls_connector();
    let https = match Https::new(rest::HOST, tls.clone(), Some(&format!("Bot {}", token.expose())), rest::USER_AGENT) {
        Ok(h) => h,
        Err(e) => return End::Fatal(e),
    };
    let (fatal_tx, mut fatal_rx) = mpsc::channel::<String>(4);
    let sh = Arc::new(Shared { rest: Rest::new(https, cfg.application_id, app.redactor.clone()), app: app.clone(), cfg: cfg.clone(), fatal: fatal_tx });
    let set_state = |state: &str| {
        status::update(app.status(), |s| s.frontend(F).state = state.into());
        app.write_status();
    };

    // The gateway URL and the identify budget; also checks the token before connecting.
    let mut base_url = super::gateway::DEFAULT_URL.to_string();
    let gb = tokio::select! {
        r = sh.rest.gateway_bot() => r,
        _ = crate::app::stopped(&mut shutdown) => return End::Stopped,
    };
    match gb {
        Ok(g) => {
            base_url = g.url;
            if let Some(l) = g.session_start_limit {
                if l.remaining == 0 {
                    let wait = Duration::from_millis(l.reset_after.min(86_400_000));
                    warn!("discord: identify budget used up ({} per day); waiting {} s", l.total, wait.as_secs());
                    set_state("backoff");
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = crate::app::stopped(&mut shutdown) => return End::Stopped,
                    }
                }
            }
        }
        Err(e) if e.unauthorized() => {
            set_state("fatal");
            let msg = format!("{e}: reset the token in the Developer Portal and update the token file");
            app.error(F, &msg);
            return End::Fatal(msg);
        }
        // no network yet (boot), DNS, clock not set...: the gateway loop retries
        Err(e) => app.error(F, &format!("{e} (using the default gateway)")),
    }

    let tasks = [tokio::spawn(register(sh.clone())), tokio::spawn(notifications(sh.clone(), notices))];
    let mut gw = Gateway::new(token, &base_url, Rng::seeded());
    let mut first_ready = false;
    let end = 'outer: loop {
        let (url, resume) = gw.connect_url();
        set_state(if resume { "resuming" } else { "connecting" });
        let conn = tokio::select! {
            r = ws_connect(&tls, &url) => r,
            _ = crate::app::stopped(&mut shutdown) => break End::Stopped,
            Some(f) = fatal_rx.recv() => break End::Fatal(f),
        };
        let next = match conn {
            Err(e) => {
                app.error(F, &e.0);
                gw.on_closed(None, app.mono_ms())
            }
            Ok(ws) => {
                gw.on_open(app.mono_ms());
                let mut c = Conn { sh: &sh, gw: &mut gw, ws, first_ready: &mut first_ready };
                let stop = c.drive(&mut shutdown, &mut fatal_rx).await;
                status::update(app.status(), |s| s.frontend(F).connected = false);
                app.write_status();
                match stop {
                    Stop::Shutdown => break End::Stopped,
                    Stop::Fatal(f) => break End::Fatal(f),
                    Stop::Closed(code) => {
                        if let Some(c) = code {
                            info!("discord: gateway closed with {c}");
                        }
                        gw.on_closed(code, app.mono_ms())
                    }
                }
            }
        };
        match next {
            Next::Fatal { code, reason } => break 'outer End::Fatal(format!("gateway closed with {code}: {reason}")),
            Next::Reconnect { delay_ms, resume, .. } => {
                set_state("backoff");
                crate::debug!("discord: reconnecting in {delay_ms} ms ({})", if resume { "resume" } else { "identify" });
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_millis(delay_ms)) => {}
                    _ = crate::app::stopped(&mut shutdown) => break End::Stopped,
                    Some(f) = fatal_rx.recv() => break End::Fatal(f),
                }
            }
        }
    };
    for t in &tasks {
        t.abort();
    }
    match &end {
        End::Fatal(f) => {
            set_state("fatal");
            error!("discord: {}", app.redactor.redact(f));
            app.error(F, f);
        }
        End::Stopped => set_state("stopped"),
    }
    status::update(app.status(), |s| s.frontend(F).connected = false);
    end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::tests::{DISCORD_FAKE, redactor, tmpdir};
    use serde_json::{Value, json};

    fn setup(dir: &std::path::Path) -> (Arc<Shared>, mpsc::Receiver<Report>, mpsc::Receiver<String>) {
        let mut cfg = crate::config::tests::sample();
        cfg.paths.status = dir.join("status.json");
        let (q_tx, q_rx) = mpsc::channel(8);
        let ctx = commands::tests::ctx("127.0.0.1:9".parse().unwrap());
        let app = Arc::new(App::new(cfg.clone(), ctx, redactor(), dir.join("status.json"), None, Some(q_tx), None));
        let dc = cfg.discord.unwrap();
        // never used here: no interaction arrives, so no REST request is made
        let https = Https::new(rest::HOST, crate::http::tls_connector(), Some(&format!("Bot {DISCORD_FAKE}")), rest::USER_AGENT).unwrap();
        let (fatal_tx, fatal_rx) = mpsc::channel(4);
        (Arc::new(Shared { rest: Rest::new(https, dc.application_id, redactor()), app, cfg: dc, fatal: fatal_tx }), q_rx, fatal_rx)
    }

    async fn recv_json<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(ws: &mut WebSocketStream<S>) -> Value {
        loop {
            match ws.next().await.unwrap().unwrap() {
                Message::Text(t) => return serde_json::from_str(t.as_str()).unwrap(),
                Message::Close(f) => return json!({"close": f.map(|f| u16::from(f.code))}),
                _ => {}
            }
        }
    }

    /// The I/O loop against a fake gateway on loopback (plain WebSocket, real time, ~1 s).
    #[tokio::test]
    async fn drive_against_a_fake_gateway() {
        let dir = tmpdir("gw-loop");
        let (sh, mut queue, mut fatal_rx) = setup(&dir);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            let mut seen = Vec::new();
            ws.send(Message::text(r#"{"op":10,"d":{"heartbeat_interval":1000},"s":null,"t":null}"#)).await.unwrap();
            seen.push(recv_json(&mut ws).await); // identify
            ws.send(Message::text(r#"{"op":0,"s":1,"t":"READY","d":{"session_id":"s1","resume_gateway_url":"wss://gateway-us-east1-b.discord.gg","user":{"id":"123456789012345678","username":"OSSC Router"}}}"#)).await.unwrap();
            ws.send(Message::text(r#"{"op":0,"s":2,"t":"GUILD_CREATE","d":{"id":"111111111111111111","channels":[{"id":"5"}]}}"#)).await.unwrap();
            seen.push(recv_json(&mut ws).await); // the jittered first heartbeat
            ws.send(Message::text(r#"{"op":11}"#)).await.unwrap();
            ws.send(Message::text(r#"{"op":1,"d":null}"#)).await.unwrap();
            seen.push(recv_json(&mut ws).await); // heartbeat on request
            ws.send(Message::text(r#"{"op":11}"#)).await.unwrap();
            ws.send(Message::text(r#"{"op":7,"d":null}"#)).await.unwrap();
            seen.push(recv_json(&mut ws).await); // the client's close
            seen
        });
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (ws, _) = tokio_tungstenite::client_async(format!("ws://{addr}/?v=10&encoding=json"), tcp).await.unwrap();
        let mut gw = Gateway::new(DiscordToken::parse(DISCORD_FAKE).unwrap(), super::super::gateway::DEFAULT_URL, Rng::new(7));
        gw.on_open(sh.app.mono_ms());
        let mut first_ready = false;
        let (_stop_tx, mut stop_rx) = watch::channel(false);
        let stop = {
            let mut c = Conn { sh: &sh, gw: &mut gw, ws, first_ready: &mut first_ready };
            tokio::time::timeout(Duration::from_secs(10), c.drive(&mut stop_rx, &mut fatal_rx)).await.unwrap()
        };
        assert!(matches!(stop, Stop::Closed(None)), "{stop:?}");
        let seen = server.await.unwrap();
        assert_eq!(seen[0]["op"], 2);
        assert_eq!(seen[0]["d"]["token"], DISCORD_FAKE);
        assert_eq!(seen[0]["d"]["intents"], 1);
        assert_eq!(seen[1], json!({"op": 1, "d": 2}), "heartbeat with the last seq (GUILD_CREATE)");
        assert_eq!(seen[2], json!({"op": 1, "d": 2}));
        assert_eq!(seen[3], json!({"close": 4000}), "op 7: close with a resumable code");
        assert!(first_ready);
        // then the machine resumes, at once
        assert!(matches!(gw.on_closed(None, sh.app.mono_ms()), Next::Reconnect { resume: true, delay_ms: 0, .. }));
        let st = sh.app.status().lock().unwrap().clone();
        let d = st.discord.unwrap();
        assert_eq!(d.bot_user.as_deref(), Some("OSSC Router"));
        assert_eq!(d.session.as_ref().unwrap().identifies, 1);
        assert!(d.latency_ms.is_some() && d.last_event.is_some());
        assert!(st.last_online_post.is_some());
        assert_eq!(queue.try_recv().unwrap().title, "Router online", "queued once, at the first READY");
        assert!(queue.try_recv().is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The server closes with 4004 (bad token): the code reaches the machine, which gives up.
    #[tokio::test]
    async fn server_close_code_is_seen() {
        let dir = tmpdir("gw-4004");
        let (sh, _queue, mut fatal_rx) = setup(&dir);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            ws.send(Message::text(r#"{"op":10,"d":{"heartbeat_interval":45000}}"#)).await.unwrap();
            let _identify = recv_json(&mut ws).await;
            let frame = CloseFrame { code: CloseCode::from(4004), reason: "Authentication failed.".into() };
            ws.close(Some(frame)).await.unwrap();
            while ws.next().await.is_some() {}
        });
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (ws, _) = tokio_tungstenite::client_async(format!("ws://{addr}/"), tcp).await.unwrap();
        let mut gw = Gateway::new(DiscordToken::parse(DISCORD_FAKE).unwrap(), super::super::gateway::DEFAULT_URL, Rng::new(7));
        gw.on_open(sh.app.mono_ms());
        let mut first_ready = false;
        let (_stop_tx, mut stop_rx) = watch::channel(false);
        let stop = {
            let mut c = Conn { sh: &sh, gw: &mut gw, ws, first_ready: &mut first_ready };
            tokio::time::timeout(Duration::from_secs(10), c.drive(&mut stop_rx, &mut fatal_rx)).await.unwrap()
        };
        assert!(matches!(stop, Stop::Closed(Some(4004))), "{stop:?}");
        assert!(matches!(gw.on_closed(Some(4004), sh.app.mono_ms()), Next::Fatal { code: 4004, .. }));
        server.await.unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn shutdown_closes_normally() {
        let dir = tmpdir("gw-stop");
        let (sh, _queue, mut fatal_rx) = setup(&dir);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut ws = tokio_tungstenite::accept_async(tcp).await.unwrap();
            ws.send(Message::text(r#"{"op":10,"d":{"heartbeat_interval":45000}}"#)).await.unwrap();
            let identify = recv_json(&mut ws).await;
            (identify, recv_json(&mut ws).await)
        });
        let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
        let (ws, _) = tokio_tungstenite::client_async(format!("ws://{addr}/"), tcp).await.unwrap();
        let mut gw = Gateway::new(DiscordToken::parse(DISCORD_FAKE).unwrap(), super::super::gateway::DEFAULT_URL, Rng::new(7));
        gw.on_open(sh.app.mono_ms());
        let mut first_ready = false;
        let (stop_tx, mut stop_rx) = watch::channel(false);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let _ = stop_tx.send(true);
        });
        let mut c = Conn { sh: &sh, gw: &mut gw, ws, first_ready: &mut first_ready };
        let stop = tokio::time::timeout(Duration::from_secs(10), c.drive(&mut stop_rx, &mut fatal_rx)).await.unwrap();
        assert!(matches!(stop, Stop::Shutdown), "{stop:?}");
        let (identify, close) = server.await.unwrap();
        assert_eq!(identify["op"], 2);
        assert_eq!(close, json!({"close": 1000}), "a clean stop ends the session");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn ws_errors_never_show_frames() {
        let identify = Message::text(format!("{{\"op\":2,\"d\":{{\"token\":\"{}\"}}}}", crate::secret::tests::DISCORD_FAKE));
        let e = WsError::WriteBufferFull(Box::new(identify));
        assert_eq!(ws_text(&e), "write buffer full");
        assert_eq!(ws_text(&WsError::ConnectionClosed), "connection closed");
        assert_eq!(ws_text(&WsError::Io(std::io::Error::from(std::io::ErrorKind::ConnectionReset))), "connection reset");
    }
}
