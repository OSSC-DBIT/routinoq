//! /etc/rustino/alertd.toml: the Telegram chat id, thresholds, timing and zones. Every key is
//! optional and validated strictly. No secrets here: the bot token and the Discord webhook URL
//! are separate 0600 files (systemd credentials). A missing `chat_id` is not an error: the daemon
//! runs, logs alerts and reports `"telegram": "not configured"` (it must never fail its
//! ExecStartPre over it).

use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_PATH: &str = "/etc/rustino/alertd.toml";
pub const DEFAULT_TOKEN_FILE: &str = "/etc/rustino/telegram.token";
pub const DEFAULT_WEBHOOK_FILE: &str = "/etc/rustino/discord.webhook";

/// TOML integers and floats both work for the temperatures (`threshold_c = 50` or `50.0`).
#[derive(Deserialize, Clone, Copy)]
#[serde(untagged)]
enum Number {
    Int(i64),
    Float(f64),
}

impl Number {
    fn get(self) -> f64 {
        match self {
            Number::Int(i) => i as f64,
            Number::Float(f) => f,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Raw {
    chat_id: Option<i64>,
    token_file: Option<PathBuf>,
    discord_webhook_file: Option<PathBuf>,
    interval_s: Option<u64>,
    threshold_c: Option<Number>,
    hysteresis_c: Option<Number>,
    sustain_s: Option<u64>,
    repeat_min: Option<u64>,
    zones: Option<Vec<String>>,
    tag: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Telegram chat to alert (a user id; groups are negative). None: alerts are only logged.
    pub chat_id: Option<i64>,
    /// Read when no systemd credential `telegram-token` is present (must be mode 0600).
    pub token_file: PathBuf,
    /// Read when no systemd credential `discord-webhook` is present (must be mode 0600).
    pub discord_webhook_file: PathBuf,
    pub interval: Duration,
    pub threshold_c: f64,
    pub hysteresis_c: f64,
    pub sustain: Duration,
    /// None: one alert per hot period, no repeats (`repeat_min = 0`).
    pub repeat: Option<Duration>,
    /// Thermal zone types to watch; `prefix*` matches by prefix.
    pub zones: Vec<String>,
    /// Message prefix; None means "<hostname> Router".
    pub tag: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config::parse("").expect("the defaults are valid")
    }
}

fn valid_pattern(p: &str) -> bool {
    let body = p.strip_suffix('*').unwrap_or(p);
    !body.is_empty()
        && p.len() <= 64
        && body.bytes().all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let raw: Raw = toml::from_str(text).map_err(|e| e.to_string())?;
        if raw.chat_id == Some(0) {
            return Err("chat_id must not be 0 (run `sudo alertd chat-ids` to find yours)".into());
        }
        let token_file = raw.token_file.unwrap_or_else(|| PathBuf::from(DEFAULT_TOKEN_FILE));
        let discord_webhook_file = raw.discord_webhook_file.unwrap_or_else(|| PathBuf::from(DEFAULT_WEBHOOK_FILE));
        for (k, p) in [("token_file", &token_file), ("discord_webhook_file", &discord_webhook_file)] {
            if !p.is_absolute() {
                return Err(format!("{k} {}: use an absolute path", p.display()));
            }
        }
        let interval_s = raw.interval_s.unwrap_or(10);
        if !(1..=300).contains(&interval_s) {
            return Err(format!("interval_s {interval_s}: use 1 to 300"));
        }
        let threshold_c = raw.threshold_c.map_or(45.0, Number::get);
        if !threshold_c.is_finite() || !(20.0..=120.0).contains(&threshold_c) {
            return Err(format!("threshold_c {threshold_c}: use 20 to 120 (°C)"));
        }
        let hysteresis_c = raw.hysteresis_c.map_or(3.0, Number::get);
        if !hysteresis_c.is_finite() || !(0.0..=20.0).contains(&hysteresis_c) {
            return Err(format!("hysteresis_c {hysteresis_c}: use 0 to 20 (°C)"));
        }
        let sustain_s = raw.sustain_s.unwrap_or(120);
        if sustain_s > 3600 {
            return Err(format!("sustain_s {sustain_s}: use 0 to 3600"));
        }
        let repeat_min = raw.repeat_min.unwrap_or(30);
        if repeat_min > 1440 {
            return Err(format!("repeat_min {repeat_min}: use 0 (no repeats) to 1440"));
        }
        let zones = raw.zones.unwrap_or_else(|| vec!["cpuss*".into()]);
        if zones.is_empty() {
            return Err("zones must not be empty (leave it out for the default [\"cpuss*\"])".into());
        }
        if let Some(z) = zones.iter().find(|z| !valid_pattern(z)) {
            return Err(format!(
                "zones {z:?}: a thermal zone type like \"cpuss1-thermal\", or a prefix ending in '*'"
            ));
        }
        if let Some(t) = &raw.tag {
            if t.trim().is_empty() || t.chars().count() > 64 || t.chars().any(char::is_control) {
                return Err(format!("tag {t:?}: 1 to 64 characters, no control characters"));
            }
        }
        Ok(Config {
            chat_id: raw.chat_id,
            token_file,
            discord_webhook_file,
            interval: Duration::from_secs(interval_s),
            threshold_c,
            hysteresis_c,
            sustain: Duration::from_secs(sustain_s),
            repeat: (repeat_min > 0).then(|| Duration::from_secs(repeat_min * 60)),
            zones,
            tag: raw.tag.map(|t| t.trim().to_string()),
        })
    }

    /// Strict: the file must exist (for --check-config, `test`, `chat-ids`).
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// For the daemon: a missing file means the defaults (and "not configured"), with a warning.
    pub fn load_or_default(path: &Path) -> Result<(Config, Option<String>), String> {
        match std::fs::read_to_string(path) {
            Ok(text) => Config::parse(&text).map(|c| (c, None)).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok((
                Config::default(),
                Some(format!("{} does not exist; using the defaults", path.display())),
            )),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    /// The temperature below which a hot board counts as cooling down.
    pub fn clear_c(&self) -> f64 {
        self.threshold_c - self.hysteresis_c
    }

    pub fn summary(&self) -> String {
        format!(
            "alert at >= {:.1} °C for {} s, clear below {:.1} °C, {}, sample every {} s, zones {}, telegram chat {}",
            self.threshold_c,
            self.sustain.as_secs(),
            self.clear_c(),
            match self.repeat {
                Some(r) => format!("repeat every {} min", r.as_secs() / 60),
                None => "no repeats".into(),
            },
            self.interval.as_secs(),
            self.zones.join(","),
            self.chat_id.map_or_else(|| "not configured".to_string(), |c| c.to_string()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.chat_id, None);
        assert_eq!(c.token_file, PathBuf::from(DEFAULT_TOKEN_FILE));
        assert_eq!(c.interval, Duration::from_secs(10));
        assert_eq!(c.threshold_c, 45.0);
        assert_eq!(c.hysteresis_c, 3.0);
        assert_eq!(c.clear_c(), 42.0);
        assert_eq!(c.sustain, Duration::from_secs(120));
        assert_eq!(c.repeat, Some(Duration::from_secs(1800)));
        assert_eq!(c.zones, vec!["cpuss*".to_string()]);
        assert_eq!(c.tag, None);
        assert_eq!(c, Config::default());
        assert_eq!(c.discord_webhook_file, PathBuf::from(DEFAULT_WEBHOOK_FILE));
        assert!(c.summary().contains("telegram chat not configured"));
    }

    #[test]
    fn full_config() {
        let c = Config::parse(
            r#"
chat_id = -1001234567890
token_file = "/root/tg.token"
discord_webhook_file = "/root/discord.webhook"
interval_s = 5
threshold_c = 50
hysteresis_c = 2.5
sustain_s = 0
repeat_min = 0
zones = ["cpuss0-thermal", "video*"]
tag = " Lab Router "
"#,
        )
        .unwrap();
        assert_eq!(c.chat_id, Some(-1001234567890));
        assert_eq!(c.token_file, PathBuf::from("/root/tg.token"));
        assert_eq!(c.discord_webhook_file, PathBuf::from("/root/discord.webhook"));
        assert_eq!(c.interval, Duration::from_secs(5));
        assert_eq!(c.threshold_c, 50.0);
        assert_eq!(c.hysteresis_c, 2.5);
        assert_eq!(c.sustain, Duration::ZERO);
        assert_eq!(c.repeat, None);
        assert_eq!(c.zones.len(), 2);
        assert_eq!(c.tag.as_deref(), Some("Lab Router"));
        assert!(c.summary().contains("no repeats"));
    }

    #[test]
    fn rejects_bad_values() {
        for bad in [
            "chat_id = 0",
            "chat_id = \"@me\"",
            "chat_id = 1.5",
            "token_file = \"relative.token\"",
            "discord_webhook_file = \"discord.webhook\"",
            "discord_webhook = \"https://discord.com/api/webhooks/1/x\"",
            "interval_s = 0",
            "interval_s = 301",
            "interval_s = -1",
            "threshold_c = 5",
            "threshold_c = 200.0",
            "threshold_c = nan",
            "threshold_c = \"45\"",
            "hysteresis_c = -1",
            "hysteresis_c = 25",
            "sustain_s = 3601",
            "repeat_min = 1441",
            "zones = []",
            "zones = [\"\"]",
            "zones = [\"*\"]",
            "zones = [\"cpu*ss\"]",
            "zones = [\"../x\"]",
            "tag = \"\"",
            "tag = \"a\\nb\"",
            "token = \"123:abc\"",
            "unknown = 1",
        ] {
            assert!(Config::parse(bad).is_err(), "accepted: {bad}");
        }
    }

    #[test]
    fn shipped_example_parses() {
        let c = Config::parse(include_str!("../alertd.toml.example")).unwrap();
        assert_eq!(c.chat_id, None, "shipped commented out: no alerts to a made-up chat");
        assert_eq!(c.threshold_c, 45.0);
        assert_eq!(c.zones, vec!["cpuss*".to_string()]);
    }

    #[test]
    fn missing_file_means_defaults() {
        let p = std::env::temp_dir().join(format!("alertd-no-such-{}.toml", std::process::id()));
        let (c, warn) = Config::load_or_default(&p).unwrap();
        assert_eq!(c, Config::default());
        assert!(warn.unwrap().contains("does not exist"));
        assert!(Config::load(&p).is_err());
    }
}
