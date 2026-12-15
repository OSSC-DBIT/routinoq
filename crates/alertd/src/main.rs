//! alertd: temperature alerts for the UNO Q router over Telegram and/or Discord. Reads the
//! thermal zones every few seconds; when the CPU stays at/above the threshold for the sustain
//! period it alerts (and repeats while hot), and says "back to normal" once it has cooled down.
//!
//!   alertd [--config PATH]          run (default /etc/rustino/alertd.toml)
//!   alertd --check-config PATH      validate the config and the secret files
//!   alertd test [--config PATH]     send a test message to every configured channel now
//!   alertd chat-ids [--config PATH] list the Telegram chats that messaged the bot
//!   alertd status                   print /run/alertd/status.json

mod config;
mod daemon;
mod discord;
mod http;
mod log;
mod message;
mod monitor;
mod secret;
mod sender;
mod status;
mod telegram;
mod thermal;

use config::Config;
use http::SendError;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

const USAGE: &str = "usage: alertd [--config PATH]           run the monitor
       alertd --check-config PATH        validate a config and the secret files
       alertd test [--config PATH]       send a test message to every configured channel now
       alertd chat-ids [--config PATH]   list the Telegram chats that sent /start to the bot
       alertd status                     print the status file
       alertd --version";

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("alertd: {msg}");
    ExitCode::FAILURE
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let default = Path::new(config::DEFAULT_PATH);
    match args.as_slice() {
        [] => daemon::run(default),
        ["--config", p] => daemon::run(Path::new(p)),
        ["--check-config", p] => check_config(Path::new(p)),
        ["test"] => test(default),
        ["test", "--config", p] => test(Path::new(p)),
        ["chat-ids"] => chat_ids(default),
        ["chat-ids", "--config", p] => chat_ids(Path::new(p)),
        ["status"] => {
            let p = status::path();
            match std::fs::read_to_string(&p) {
                Ok(t) => {
                    print!("{t}");
                    ExitCode::SUCCESS
                }
                Err(e) => fail(format!("{}: {e} (is alertd running?)", p.display())),
            }
        }
        ["--version"] => {
            println!("alertd {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}

/// How a channel's secret looks, for --check-config. Never fails: a missing or broken secret
/// only disables that channel (the daemon keeps running), so ExecStartPre must not stop it.
fn describe<T>(name: &str, file: &Path, r: Result<Option<(T, secret::Source)>, String>) -> Option<T> {
    match r {
        Ok(Some((t, src))) => {
            println!("{name}: secret from {src}: ok");
            Some(t)
        }
        Ok(None) => {
            println!("{name}: not configured (no secret in {})", file.display());
            None
        }
        Err(e) if e.contains("not readable as this user") => {
            println!("{name}: {} is not readable as this user (the service gets it as a credential)", file.display());
            None
        }
        Err(e) => {
            println!("{name}: warning: {e} (alertd runs, but reports this channel as an error)");
            None
        }
    }
}

fn check_config(path: &Path) -> ExitCode {
    let cfg = match Config::load(path) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    println!("ok: {}", cfg.summary());
    if describe("telegram", &cfg.token_file, secret::load_token(&cfg.token_file)).is_some() && cfg.chat_id.is_none() {
        println!("telegram: no chat_id yet: run `sudo alertd chat-ids` after sending /start to the bot");
    }
    describe("discord", &cfg.discord_webhook_file, secret::load_webhook(&cfg.discord_webhook_file));
    ExitCode::SUCCESS
}

/// Up to 3 tries for the interactive commands (1 s, then 3 s, or the server's retry_after up to
/// 10 s).
fn with_retries<T>(f: impl Fn() -> Result<T, SendError>) -> Result<T, SendError> {
    let mut last = None;
    for wait in [0, 1, 3] {
        if let Some(e) = &last {
            let hint: Option<Duration> = SendError::retry_after(e);
            std::thread::sleep(hint.unwrap_or_default().clamp(Duration::from_secs(wait), Duration::from_secs(10)));
        }
        match f() {
            Ok(v) => return Ok(v),
            Err(e) if e.retryable() => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.expect("at least one try"))
}

fn test(path: &Path) -> ExitCode {
    let cfg = match Config::load(path) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let sources = message::Sources::default();
    let tag = cfg.tag.clone().unwrap_or_else(|| message::default_tag(&message::hostname(&sources)));
    let reading = thermal::select(&thermal::read_zones(Path::new(thermal::SYS_CLASS_THERMAL)), &cfg.zones);
    let facts = message::gather(&sources);
    let cx = message::Context {
        tag: &tag,
        reading: reading.as_ref(),
        threshold_c: cfg.threshold_c,
        clear_c: cfg.clear_c(),
        info: &facts,
    };
    let alert = message::compose(message::Kind::Test, &cx);
    let (mut configured, mut failed) = (0, 0);
    let mut report = |name: &str, r: Result<(), SendError>| {
        configured += 1;
        match r {
            Ok(()) => println!("{name}: ok, test message sent"),
            Err(e) => {
                failed += 1;
                println!("{name}: error: {e}");
            }
        }
    };
    match secret::load_token(&cfg.token_file) {
        Ok(Some((token, _))) => match cfg.chat_id {
            Some(chat) => {
                let ch = telegram::Channel { client: telegram::Client::new(token), chat_id: chat };
                report("telegram", with_retries(|| sender::Channel::deliver(&ch, &alert)));
            }
            None => println!("telegram: not configured: no chat_id in {} (run `sudo alertd chat-ids`)", path.display()),
        },
        Ok(None) => println!("telegram: not configured (no bot token in {})", cfg.token_file.display()),
        Err(e) => report("telegram", Err(SendError::Network(e))),
    }
    match secret::load_webhook(&cfg.discord_webhook_file) {
        Ok(Some((hook, _))) => {
            let ch = discord::Channel { client: discord::Client::new(hook), username: tag.clone() };
            report("discord", with_retries(|| sender::Channel::deliver(&ch, &alert)));
        }
        Ok(None) => println!("discord: not configured (no webhook URL in {})", cfg.discord_webhook_file.display()),
        Err(e) => report("discord", Err(SendError::Network(e))),
    }
    if configured == 0 {
        return fail("no channel is configured; see crates/alertd/README.md");
    }
    if failed > 0 { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

fn chat_ids(path: &Path) -> ExitCode {
    // works before a config exists (that is when you need it)
    let cfg = match Config::load_or_default(path) {
        Ok((c, _)) => c,
        Err(e) => return fail(e),
    };
    let token = match secret::load_token(&cfg.token_file) {
        Ok(Some((t, _))) => t,
        Ok(None) => {
            return fail(format!(
                "no bot token in {}: put the token from @BotFather there (0600, root); see crates/alertd/README.md",
                cfg.token_file.display()
            ));
        }
        Err(e) => return fail(e),
    };
    let client = telegram::Client::new(token);
    let bot = match with_retries(|| client.get_me()) {
        Ok(u) => u,
        Err(e) => return fail(e),
    };
    println!("bot: @{bot}");
    let chats = match with_retries(|| client.chats()) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    if chats.is_empty() {
        println!(
            "no chats yet: open https://t.me/{bot} in Telegram, press Start (or send /start), then run this again\n\
             (Telegram keeps these updates for 24 hours)"
        );
        return ExitCode::SUCCESS;
    }
    for c in &chats {
        let user = c.username.as_deref().map(|u| format!(" @{u}")).unwrap_or_default();
        println!("chat_id = {:<16} # {} {}{}", c.id, c.kind, c.name, user);
    }
    let cfg_path: PathBuf = path.to_path_buf();
    println!(
        "\nput the chat_id line into {}, then: sudo alertd test && sudo systemctl restart alertd",
        cfg_path.display()
    );
    ExitCode::SUCCESS
}
