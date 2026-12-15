//! The daemon: load the tokens, start the frontends that are configured, the notifier loop and
//! the status writer; stop cleanly on SIGTERM/SIGINT. Exit 0 on a signal, 78 when every
//! configured frontend stopped for good (rejected token, disallowed intents) or none can start.

use crate::app::{App, EXIT_FATAL};
use crate::commands::{Ctx, Frontend};
use crate::config::Config;
use crate::notify::{Notifier, union, wanted};
use crate::secret::{self, DiscordToken, Redactor, TelegramToken};
use crate::sources::Sources;
use crate::status::{self, Status};
use crate::timefmt::unix_now;
use crate::{error, info, warn};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, watch};

pub struct Tokens {
    pub discord: Option<DiscordToken>,
    pub telegram: Option<TelegramToken>,
    /// What was found, for the log / --check-config (never a token).
    pub notes: Vec<String>,
    /// A token file exists but is unusable (bad mode, bad format).
    pub errors: Vec<String>,
}

pub fn load_tokens(cfg: &Config) -> Tokens {
    let creds = secret::creds_dir();
    let mut t = Tokens { discord: None, telegram: None, notes: Vec::new(), errors: Vec::new() };
    if let Some(d) = &cfg.discord {
        match secret::load(creds.as_deref(), secret::DISCORD_CREDENTIAL, &d.token_file, DiscordToken::parse) {
            Ok(Some((tok, src))) => {
                let id = tok.bot_user_id();
                let check = match id {
                    Some(i) if i == d.application_id.0 => "matches application_id".to_string(),
                    Some(i) => format!("bot user {i} differs from application_id {}: is it the right app?", d.application_id),
                    None => "bot user id not decodable".to_string(),
                };
                t.notes.push(format!("discord token from {src}: ok ({check})"));
                t.discord = Some(tok);
            }
            Ok(None) => t.notes.push(format!("discord: no token in {} (empty or missing): Discord stays off", d.token_file.display())),
            Err(e) if e.contains("not readable as this user") => t.notes.push(format!("discord token: {e} (checked again at start)")),
            Err(e) => t.errors.push(format!("discord token: {e}")),
        }
    }
    if let Some(c) = &cfg.telegram {
        match secret::load(creds.as_deref(), secret::TELEGRAM_CREDENTIAL, &c.token_file, TelegramToken::parse) {
            Ok(Some((tok, src))) => {
                t.notes.push(format!("telegram token from {src}: ok (bot id {})", tok.bot_id()));
                t.telegram = Some(tok);
            }
            Ok(None) => t.notes.push(format!("telegram: no token in {} (empty or missing): Telegram stays off", c.token_file.display())),
            Err(e) if e.contains("not readable as this user") => t.notes.push(format!("telegram token: {e} (checked again at start)")),
            Err(e) => t.errors.push(format!("telegram token: {e}")),
        }
    }
    t
}

pub fn redactor(t: &Tokens) -> Redactor {
    let mut r = Redactor::default();
    if let Some(d) = &t.discord {
        r = r.with_discord(d);
    }
    if let Some(tg) = &t.telegram {
        r = r.with_telegram(tg);
    }
    r
}

/// A panic's log line: the payload text through the redactor.
pub fn panic_text(payload: &(dyn std::any::Any + Send), at: Option<(&str, u32)>, r: &Redactor) -> String {
    let msg = payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".into());
    let at = at.map(|(f, l)| format!(" at {f}:{l}")).unwrap_or_default();
    format!("panic{at}: {}", r.redact(&msg))
}

/// Panics go to the log through the redactor (the default hook would print the raw message).
pub fn install_panic_hook(r: Redactor) {
    std::panic::set_hook(Box::new(move |info| {
        let line = panic_text(info.payload(), info.location().map(|l| (l.file(), l.line())), &r);
        crate::log::emit(crate::log::ERR, format_args!("{line}"));
    }));
}

pub fn run(cfg: Config) -> ExitCode {
    let tokens = load_tokens(&cfg);
    for n in &tokens.notes {
        info!("{n}");
    }
    for e in &tokens.errors {
        error!("{e}");
    }
    if tokens.discord.is_none() && tokens.telegram.is_none() {
        error!("no frontend can start (no usable Discord or Telegram token): nothing to do");
        return ExitCode::from(EXIT_FATAL);
    }
    let red = redactor(&tokens);
    install_panic_hook(red.clone());
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            error!("tokio runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    rt.block_on(main_loop(cfg, tokens, red))
}

async fn main_loop(cfg: Config, tokens: Tokens, red: Redactor) -> ExitCode {
    let status_path = cfg.paths.status.clone();
    let mut st = Status { version: 1, pid: std::process::id(), started: unix_now(), ..Default::default() };
    st.telegram_allowed = cfg.telegram.as_ref().map(|t| t.allowed_chat_ids.clone()).unwrap_or_default();
    let access_file = crate::telegram::access::file_path();
    if let Some(p) = &access_file {
        st.access_requests = crate::telegram::access::load(p);
    }
    if tokens.discord.is_some() {
        st.frontend(Frontend::Discord);
    }
    if tokens.telegram.is_some() {
        st.frontend(Frontend::Telegram);
    }
    let ctx = Ctx {
        sources: Sources::from_config(&cfg),
        probe_addr: cfg.internet_probe,
        probe_timeout: Duration::from_millis(cfg.probe_timeout_ms),
        mac_bytes: cfg.mac_bytes_shown,
        status: status::shared(st),
    };
    let (dq_tx, dq_rx) = mpsc::channel(32);
    let (tq_tx, tq_rx) = mpsc::channel(32);
    let app = Arc::new(App::new(
        cfg.clone(),
        ctx,
        red,
        status_path,
        crate::app::online_stamp_path(),
        tokens.discord.as_ref().map(|_| dq_tx),
        tokens.telegram.as_ref().map(|_| tq_tx),
    )
    .with_access_file(access_file));
    app.write_status();

    let (stop_tx, stop_rx) = watch::channel(false);
    tokio::spawn(async move {
        use tokio::signal::unix::{SignalKind, signal};
        let (Ok(mut term), Ok(mut int)) = (signal(SignalKind::terminate()), signal(SignalKind::interrupt())) else {
            return warn!("signals: cannot install handlers");
        };
        tokio::select! {
            _ = term.recv() => info!("SIGTERM: stopping"),
            _ = int.recv() => info!("SIGINT: stopping"),
        }
        let _ = stop_tx.send(true);
    });

    // status file every 5 s
    let writer = {
        let app = app.clone();
        tokio::spawn(async move {
            let mut t = tokio::time::interval(Duration::from_secs(5));
            t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                t.tick().await;
                app.write_status();
                app.persist_access(false);
            }
        })
    };

    // notifications: compare snapshots every 5 s
    let notifier = {
        let app = app.clone();
        let sw: Vec<_> = [Frontend::Discord, Frontend::Telegram].iter().filter_map(|f| app.switches(*f)).collect();
        tokio::spawn(async move {
            let mut n = Notifier::new(app.cfg.detect.clone(), app.cfg.utc_offset_s, union(&sw));
            let mut t = tokio::time::interval(Duration::from_secs(5));
            t.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                t.tick().await;
                let snap = app.ctx.sources.snapshot(unix_now());
                for notice in n.step(&snap, app.mono_ms() / 1000) {
                    let report = crate::views::notice(&notice, &snap, app.cfg.mac_bytes_shown);
                    info!("notice: {}", report.title);
                    for f in [Frontend::Discord, Frontend::Telegram] {
                        if app.switches(f).is_some_and(|sw| wanted(&sw, notice.kind())) {
                            app.queue(f, report.clone());
                        }
                    }
                }
            }
        })
    };

    let mut fronts = tokio::task::JoinSet::new();
    if let (Some(dc), Some(tok)) = (cfg.discord.clone(), tokens.discord.clone()) {
        let (app, stop) = (app.clone(), stop_rx.clone());
        fronts.spawn(async move {
            let end = crate::discord::run::run(app, dc, tok, dq_rx, stop).await;
            (Frontend::Discord, matches!(end, crate::discord::run::End::Fatal(_)))
        });
    }
    if let (Some(tc), Some(tok)) = (cfg.telegram.clone(), tokens.telegram.clone()) {
        let (app, stop) = (app.clone(), stop_rx.clone());
        let red = app.redactor.clone();
        fronts.spawn(async move {
            let https = match crate::http::Https::new(crate::telegram::api::HOST, crate::http::tls_connector(), None, crate::telegram::api::USER_AGENT) {
                Ok(h) => h,
                Err(e) => {
                    app.error(Frontend::Telegram, &e);
                    return (Frontend::Telegram, true);
                }
            };
            let api = Arc::new(crate::telegram::api::Api::new(https, tok, red));
            let end = crate::telegram::run::run(app, tc, api, tq_rx, stop).await;
            (Frontend::Telegram, matches!(end, crate::telegram::run::End::Fatal(_)))
        });
    }
    info!(
        "botd {} running: discord {}, telegram {}",
        env!("CARGO_PKG_VERSION"),
        if tokens.discord.is_some() { "on" } else { "off" },
        if tokens.telegram.is_some() { "on" } else { "off" }
    );

    let mut fatal = 0;
    while let Some(r) = fronts.join_next().await {
        match r {
            Ok((f, true)) => {
                fatal += 1;
                error!("{}: stopped for good (see the error above); the other frontend keeps running", f.name());
            }
            Ok((_, false)) => {}
            Err(e) => error!("frontend task: {}", if e.is_panic() { "panicked" } else { "cancelled" }),
        }
        app.write_status();
    }
    notifier.abort();
    writer.abort();
    app.write_status();
    app.persist_access(true);
    if *stop_rx.borrow() {
        info!("stopped");
        ExitCode::SUCCESS
    } else if fatal > 0 {
        ExitCode::from(EXIT_FATAL)
    } else {
        ExitCode::FAILURE
    }
}

/// `botd register`: the Discord slash commands and the Telegram command menu, once.
pub fn register(cfg: &Config) -> ExitCode {
    let tokens = load_tokens(cfg);
    for e in &tokens.errors {
        eprintln!("botd: {e}");
    }
    let red = redactor(&tokens);
    install_panic_hook(red.clone());
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            eprintln!("botd: tokio runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    let mut ok = true;
    let mut any = false;
    rt.block_on(async {
        if let (Some(dc), Some(tok)) = (&cfg.discord, &tokens.discord) {
            any = true;
            let auth = format!("Bot {}", tok.expose());
            match crate::http::Https::new(crate::discord::rest::HOST, crate::http::tls_connector(), Some(&auth), crate::discord::rest::USER_AGENT) {
                Ok(h) => {
                    let rest = crate::discord::rest::Rest::new(h, dc.application_id, red.clone());
                    match rest.register(dc.guild_id, &crate::discord::interaction::registration(&crate::commands::COMMANDS)).await {
                        Ok(n) => println!("discord: {n} slash commands registered in guild {}", dc.guild_id),
                        Err(e) => {
                            ok = false;
                            eprintln!("botd: discord: {}", red.redact(&e.to_string()));
                        }
                    }
                }
                Err(e) => {
                    ok = false;
                    eprintln!("botd: discord: {e}");
                }
            }
        }
        if let Some(tok) = &tokens.telegram {
            any = true;
            match crate::http::Https::new(crate::telegram::api::HOST, crate::http::tls_connector(), None, crate::telegram::api::USER_AGENT) {
                Ok(h) => {
                    let api = crate::telegram::api::Api::new(h, tok.clone(), red.clone());
                    match api.set_commands(&crate::telegram::api::menu(&crate::commands::COMMANDS)).await {
                        Ok(()) => println!("telegram: command menu set"),
                        Err(e) => {
                            ok = false;
                            eprintln!("botd: {}", red.redact(&e.to_string()));
                        }
                    }
                }
                Err(e) => {
                    ok = false;
                    eprintln!("botd: telegram: {e}");
                }
            }
        }
    });
    if !any {
        eprintln!("botd: no usable token: nothing to register");
        for n in &tokens.notes {
            eprintln!("  {n}");
        }
        return ExitCode::FAILURE;
    }
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secret::tests::{DISCORD_FAKE, TELEGRAM_FAKE, tmpdir};

    #[test]
    fn panics_are_redacted() {
        let r = crate::secret::tests::redactor();
        let p: Box<dyn std::any::Any + Send> = Box::new(format!("called unwrap on Err(Bot {DISCORD_FAKE}) for /bot{TELEGRAM_FAKE}/x"));
        let line = panic_text(&*p, Some(("src/x.rs", 7)), &r);
        assert_eq!(line, "panic at src/x.rs:7: called unwrap on Err(Bot [discord token]) for /bot[telegram token]/x");
        let p: Box<dyn std::any::Any + Send> = Box::new("static text");
        assert_eq!(panic_text(&*p, None, &r), "panic: static text");
        let p: Box<dyn std::any::Any + Send> = Box::new(42u8);
        assert_eq!(panic_text(&*p, None, &r), "panic: panic");
        // and through a real panic
        let caught = std::panic::catch_unwind(|| panic!("token {}", DISCORD_FAKE)).unwrap_err();
        assert!(!panic_text(&*caught, None, &r).contains(crate::secret::tests::DISCORD_MAC));
    }

    #[cfg(unix)]
    #[test]
    fn tokens_from_files() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmpdir("tokens");
        let mut cfg = crate::config::tests::sample();
        let df = d.join("discord-bot.token");
        let tf = d.join("telegram.token");
        cfg.discord.as_mut().unwrap().token_file = df.clone();
        cfg.telegram.as_mut().unwrap().token_file = tf.clone();
        let t = load_tokens(&cfg);
        assert!(t.discord.is_none() && t.telegram.is_none() && t.errors.is_empty());
        assert!(t.notes.iter().any(|n| n.contains("Discord stays off")));
        std::fs::write(&df, DISCORD_FAKE).unwrap();
        std::fs::set_permissions(&df, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(&tf, "").unwrap();
        let t = load_tokens(&cfg);
        assert!(t.discord.is_some() && t.telegram.is_none());
        assert!(t.notes[0].contains("matches application_id"), "{:?}", t.notes);
        std::fs::write(&tf, TELEGRAM_FAKE).unwrap();
        std::fs::set_permissions(&tf, std::fs::Permissions::from_mode(0o640)).unwrap();
        let t = load_tokens(&cfg);
        assert_eq!(t.errors.len(), 1);
        assert!(t.errors[0].contains("chmod 600"));
        let all = format!("{:?} {:?}", t.notes, t.errors);
        assert!(!all.contains(DISCORD_FAKE) && !all.contains(TELEGRAM_FAKE));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
