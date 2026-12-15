//! /etc/rustino/botd.toml (no secrets; 0644). See botd.toml.example for every key.
//!
//! A frontend is configured by its table: `[discord]` (needs application_id, guild_id,
//! channel_id and at least one core role or admin) and `[telegram]` (may be empty: then the bot
//! only answers /start and /id, which is how a chat finds its id). It runs when its token is
//! present too (see secret.rs).

use crate::timefmt;
use serde::Deserialize;
use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

pub const DEFAULT_PATH: &str = "/etc/rustino/botd.toml";
pub const DEFAULT_DISCORD_TOKEN_FILE: &str = "/etc/rustino/discord-bot.token";
pub const DEFAULT_TELEGRAM_TOKEN_FILE: &str = "/etc/rustino/telegram.token";

// ------------------------------------------------------------------ Discord ids

/// A Discord id. In TOML either a string (`"123…"`, as "Copy ID" gives it) or a bare integer.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Snowflake(pub u64);

impl fmt::Debug for Snowflake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl fmt::Display for Snowflake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl Snowflake {
    /// 17 to 20 digits: every Discord id since 2015 (catches a pasted name or a short number).
    pub fn plausible(self) -> bool {
        (10_000_000_000_000_000..=u64::MAX).contains(&self.0)
    }
}

impl<'de> Deserialize<'de> for Snowflake {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl serde::de::Visitor<'_> for V {
            type Value = Snowflake;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a Discord id (digits, as a string or an integer)")
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Snowflake, E> {
                Ok(Snowflake(v))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Snowflake, E> {
                u64::try_from(v).map(Snowflake).map_err(|_| E::custom("a Discord id is never negative"))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Snowflake, E> {
                let v = v.trim();
                if v.is_empty() || v.len() > 20 || !v.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(E::custom(format!("\"{}\" is not a Discord id (digits only)", v.chars().take(24).collect::<String>())));
                }
                v.parse().map(Snowflake).map_err(|_| E::custom("Discord id out of range"))
            }
        }
        d.deserialize_any(V)
    }
}

// ------------------------------------------------------------------ the parsed config

/// Which notifications a frontend posts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Switches {
    pub online: bool,
    pub temperature: bool,
    pub wan: bool,
    pub daily_summary: bool,
    pub new_device: bool,
}

impl Switches {
    fn names(&self) -> String {
        let on: Vec<&str> = [
            (self.online, "online"),
            (self.temperature, "temperature"),
            (self.wan, "wan"),
            (self.daily_summary, "daily summary"),
            (self.new_device, "new device"),
        ]
        .iter()
        .filter(|(b, _)| *b)
        .map(|(_, n)| *n)
        .collect();
        if on.is_empty() { "none".into() } else { on.join(", ") }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct DiscordCfg {
    pub application_id: Snowflake,
    pub guild_id: Snowflake,
    pub channel_id: Snowflake,
    pub core_role_ids: Vec<Snowflake>,
    pub admin_user_ids: Vec<Snowflake>,
    pub token_file: PathBuf,
    pub notify: Switches,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TelegramCfg {
    pub allowed_chat_ids: Vec<i64>,
    pub admin_user_ids: Vec<i64>,
    /// Where notifications go (default: every allowed chat).
    pub notify_chat_ids: Vec<i64>,
    pub token_file: PathBuf,
    pub notify: Switches,
}

/// How state changes are detected (shared by both frontends).
#[derive(Clone, Debug, PartialEq)]
pub struct Detect {
    pub wan_debounce_s: u64,
    /// Minutes after local midnight.
    pub daily_summary_min: u32,
    pub new_device_debounce_s: u64,
    pub new_device_guests: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Paths {
    pub apd_status: PathBuf,
    pub routerd_status: PathBuf,
    pub wand_state: PathBuf,
    pub wgd_status: PathBuf,
    pub alertd_status: PathBuf,
    pub proc: PathBuf,
    pub sys: PathBuf,
    pub status: PathBuf,
}

impl Default for Paths {
    fn default() -> Self {
        Paths {
            apd_status: "/run/apd/status.json".into(),
            routerd_status: "/run/routerd/status.json".into(),
            wand_state: "/run/wand/state.json".into(),
            wgd_status: "/run/wgd/status.json".into(),
            alertd_status: "/run/alertd/status.json".into(),
            proc: "/proc".into(),
            sys: "/sys".into(),
            status: "/run/botd/status.json".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub discord: Option<DiscordCfg>,
    pub telegram: Option<TelegramCfg>,
    /// How many trailing bytes of a MAC address replies show (0 = none, 6 = all).
    pub mac_bytes_shown: u8,
    pub utc_offset_s: i32,
    pub internet_probe: SocketAddr,
    pub probe_timeout_ms: u64,
    pub wan_interfaces: Vec<String>,
    pub detect: Detect,
    pub paths: Paths,
}

// ------------------------------------------------------------------ raw TOML

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct Raw {
    mac_bytes_shown: Option<i64>,
    utc_offset: Option<String>,
    internet_probe: Option<String>,
    probe_timeout_ms: Option<u64>,
    wan_interfaces: Option<Vec<String>>,
    notify: Option<RawDetect>,
    paths: Option<RawPaths>,
    discord: Option<RawDiscord>,
    telegram: Option<RawTelegram>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawDetect {
    wan_debounce_s: Option<u64>,
    daily_summary_time: Option<String>,
    new_device_debounce_s: Option<u64>,
    new_device_guests: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawSwitches {
    online: Option<bool>,
    temperature: Option<bool>,
    wan: Option<bool>,
    daily_summary: Option<bool>,
    new_device: Option<bool>,
}

impl RawSwitches {
    fn apply(self, d: Switches) -> Switches {
        Switches {
            online: self.online.unwrap_or(d.online),
            temperature: self.temperature.unwrap_or(d.temperature),
            wan: self.wan.unwrap_or(d.wan),
            daily_summary: self.daily_summary.unwrap_or(d.daily_summary),
            new_device: self.new_device.unwrap_or(d.new_device),
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawDiscord {
    application_id: Option<Snowflake>,
    guild_id: Option<Snowflake>,
    channel_id: Option<Snowflake>,
    core_role_ids: Option<Vec<Snowflake>>,
    admin_user_ids: Option<Vec<Snowflake>>,
    token_file: Option<PathBuf>,
    notify: Option<RawSwitches>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawTelegram {
    allowed_chat_ids: Option<Vec<i64>>,
    admin_user_ids: Option<Vec<i64>>,
    notify_chat_ids: Option<Vec<i64>>,
    token_file: Option<PathBuf>,
    notify: Option<RawSwitches>,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawPaths {
    apd_status: Option<PathBuf>,
    routerd_status: Option<PathBuf>,
    wand_state: Option<PathBuf>,
    wgd_status: Option<PathBuf>,
    alertd_status: Option<PathBuf>,
    proc: Option<PathBuf>,
    sys: Option<PathBuf>,
    status: Option<PathBuf>,
}

pub const DISCORD_DEFAULTS: Switches =
    Switches { online: true, temperature: true, wan: true, daily_summary: false, new_device: false };
/// Temperature is off on Telegram: alertd already sends those alerts to the same bot.
pub const TELEGRAM_DEFAULTS: Switches =
    Switches { online: true, temperature: false, wan: true, daily_summary: false, new_device: false };

fn absolute(name: &str, p: Option<PathBuf>, default: PathBuf) -> Result<PathBuf, String> {
    let p = p.unwrap_or(default);
    if p.is_absolute() {
        Ok(p)
    } else {
        Err(format!("{name} \"{}\" must be an absolute path", p.display()))
    }
}

fn valid_pattern(p: &str) -> bool {
    let body = p.strip_suffix('*').unwrap_or(p);
    !body.is_empty() && body.len() <= 15 && body.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// `usb0` matches itself; `enx*` matches every name starting with `enx`.
pub fn iface_matches(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => name.starts_with(prefix),
        None => name == pattern,
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        let raw: Raw = toml::from_str(text).map_err(|e| e.to_string().trim().replace('\n', " "))?;
        let mac_bytes_shown = raw.mac_bytes_shown.unwrap_or(3);
        if !(0..=6).contains(&mac_bytes_shown) {
            return Err(format!("mac_bytes_shown {mac_bytes_shown}: use 0 (hide) to 6 (full address)"));
        }
        let utc_offset_s = timefmt::parse_offset(raw.utc_offset.as_deref().unwrap_or("+05:30"))?;
        let probe = raw.internet_probe.unwrap_or_else(|| "1.1.1.1:443".into());
        let internet_probe: SocketAddr = probe
            .parse()
            .map_err(|_| format!("internet_probe \"{probe}\": use IP:port, e.g. 1.1.1.1:443 (no host names)"))?;
        let probe_timeout_ms = raw.probe_timeout_ms.unwrap_or(1500);
        if !(100..=5000).contains(&probe_timeout_ms) {
            return Err(format!("probe_timeout_ms {probe_timeout_ms}: use 100 to 5000"));
        }
        let wan_interfaces = raw.wan_interfaces.unwrap_or_else(|| vec!["usb0".into(), "enx*".into()]);
        if wan_interfaces.is_empty() {
            return Err("wan_interfaces is empty (default: [\"usb0\", \"enx*\"])".into());
        }
        if let Some(bad) = wan_interfaces.iter().find(|p| !valid_pattern(p)) {
            return Err(format!("wan_interfaces: \"{bad}\" is not an interface name or prefix* pattern"));
        }

        let d = raw.notify.unwrap_or_default();
        let wan_debounce_s = d.wan_debounce_s.unwrap_or(20);
        if wan_debounce_s > 600 {
            return Err(format!("notify.wan_debounce_s {wan_debounce_s}: use 0 to 600"));
        }
        let new_device_debounce_s = d.new_device_debounce_s.unwrap_or(60);
        if new_device_debounce_s > 3600 {
            return Err(format!("notify.new_device_debounce_s {new_device_debounce_s}: use 0 to 3600"));
        }
        let daily_summary_min = timefmt::parse_hm(d.daily_summary_time.as_deref().unwrap_or("21:00"))
            .map_err(|e| format!("notify.daily_summary_{e}"))?;
        let detect = Detect {
            wan_debounce_s,
            daily_summary_min,
            new_device_debounce_s,
            new_device_guests: d.new_device_guests.unwrap_or(false),
        };

        let p = raw.paths.unwrap_or_default();
        let def = Paths::default();
        let paths = Paths {
            apd_status: absolute("paths.apd_status", p.apd_status, def.apd_status)?,
            routerd_status: absolute("paths.routerd_status", p.routerd_status, def.routerd_status)?,
            wand_state: absolute("paths.wand_state", p.wand_state, def.wand_state)?,
            wgd_status: absolute("paths.wgd_status", p.wgd_status, def.wgd_status)?,
            alertd_status: absolute("paths.alertd_status", p.alertd_status, def.alertd_status)?,
            proc: absolute("paths.proc", p.proc, def.proc)?,
            sys: absolute("paths.sys", p.sys, def.sys)?,
            status: absolute("paths.status", p.status, def.status)?,
        };

        let discord = raw.discord.map(parse_discord).transpose()?;
        let telegram = raw.telegram.map(parse_telegram).transpose()?;
        if discord.is_none() && telegram.is_none() {
            return Err("neither [discord] nor [telegram] is configured: nothing to do".into());
        }
        Ok(Config {
            discord,
            telegram,
            mac_bytes_shown: mac_bytes_shown as u8,
            utc_offset_s,
            internet_probe,
            probe_timeout_ms,
            wan_interfaces,
            detect,
            paths,
        })
    }

    pub fn summary(&self) -> String {
        let mut out = Vec::new();
        match &self.discord {
            Some(d) => out.push(format!(
                "discord: guild {}, channel {}, {} core role(s), {} admin(s); notify: {}",
                d.guild_id,
                d.channel_id,
                d.core_role_ids.len(),
                d.admin_user_ids.len(),
                d.notify.names()
            )),
            None => out.push("discord: not configured (no [discord] table)".into()),
        }
        match &self.telegram {
            Some(t) if t.allowed_chat_ids.is_empty() => out.push(
                "telegram: no allowed_chat_ids yet: the bot only answers /start and /id (send /id to it to learn a chat id)".into(),
            ),
            Some(t) => out.push(format!(
                "telegram: {} allowed chat(s), {} admin(s), notifications to {} chat(s): {}",
                t.allowed_chat_ids.len(),
                t.admin_user_ids.len(),
                t.notify_chat_ids.len(),
                t.notify.names()
            )),
            None => out.push("telegram: not configured (no [telegram] table)".into()),
        }
        out.push(format!(
            "WAN {} (debounce {} s), internet probe {} ({} ms), MACs show {} byte(s), local time {}, daily summary at {:02}:{:02}",
            self.wan_interfaces.join(","),
            self.detect.wan_debounce_s,
            self.internet_probe,
            self.probe_timeout_ms,
            self.mac_bytes_shown,
            timefmt::offset_label(self.utc_offset_s),
            self.detect.daily_summary_min / 60,
            self.detect.daily_summary_min % 60
        ));
        out.join("\n")
    }
}

fn parse_discord(r: RawDiscord) -> Result<DiscordCfg, String> {
    let need = |v: Option<Snowflake>, name: &str, hint: &str| -> Result<Snowflake, String> {
        let v = v.ok_or_else(|| format!("discord.{name} is missing ({hint})"))?;
        if !v.plausible() {
            return Err(format!("discord.{name} {v}: not a Discord id (17-20 digits; {hint})"));
        }
        Ok(v)
    };
    let application_id = need(r.application_id, "application_id", "Developer Portal > your app > General Information")?;
    let guild_id = need(r.guild_id, "guild_id", "Developer Mode on, right-click the server > Copy Server ID")?;
    let channel_id = need(r.channel_id, "channel_id", "right-click the private channel > Copy Channel ID")?;
    let core_role_ids = r.core_role_ids.unwrap_or_default();
    let admin_user_ids = r.admin_user_ids.unwrap_or_default();
    for (list, name) in [(&core_role_ids, "core_role_ids"), (&admin_user_ids, "admin_user_ids")] {
        if let Some(bad) = list.iter().find(|s| !s.plausible()) {
            return Err(format!("discord.{name}: {bad} is not a Discord id (17-20 digits)"));
        }
    }
    if core_role_ids.contains(&guild_id) {
        return Err("discord.core_role_ids contains the guild id, which is the @everyone role: that would let every member in".into());
    }
    if core_role_ids.is_empty() && admin_user_ids.is_empty() {
        return Err("discord: core_role_ids and admin_user_ids are both empty, so nobody could use the bot".into());
    }
    if channel_id == guild_id {
        return Err("discord.channel_id equals guild_id: copy the private channel's id".into());
    }
    Ok(DiscordCfg {
        application_id,
        guild_id,
        channel_id,
        core_role_ids,
        admin_user_ids,
        token_file: absolute("discord.token_file", r.token_file, DEFAULT_DISCORD_TOKEN_FILE.into())?,
        notify: r.notify.unwrap_or_default().apply(DISCORD_DEFAULTS),
    })
}

fn parse_telegram(r: RawTelegram) -> Result<TelegramCfg, String> {
    let allowed_chat_ids = r.allowed_chat_ids.unwrap_or_default();
    let admin_user_ids = r.admin_user_ids.unwrap_or_default();
    let notify_chat_ids = r.notify_chat_ids.unwrap_or_else(|| allowed_chat_ids.clone());
    for (list, name) in [(&allowed_chat_ids, "allowed_chat_ids"), (&admin_user_ids, "admin_user_ids"), (&notify_chat_ids, "notify_chat_ids")] {
        if list.contains(&0) {
            return Err(format!("telegram.{name} contains 0 (send /id to the bot to learn the real id)"));
        }
    }
    if let Some(bad) = admin_user_ids.iter().find(|i| **i < 0) {
        return Err(format!("telegram.admin_user_ids: {bad} is a group id; admins are users (positive ids)"));
    }
    Ok(TelegramCfg {
        allowed_chat_ids,
        admin_user_ids,
        notify_chat_ids,
        token_file: absolute("telegram.token_file", r.token_file, DEFAULT_TELEGRAM_TOKEN_FILE.into())?,
        notify: r.notify.unwrap_or_default().apply(TELEGRAM_DEFAULTS),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub const APP: u64 = 123_456_789_012_345_678;
    pub const GUILD: u64 = 111_111_111_111_111_111;
    pub const CHANNEL: u64 = 222_222_222_222_222_222;
    pub const CORE_ROLE: u64 = 333_333_333_333_333_333;
    pub const ADMIN: u64 = 444_444_444_444_444_444;

    pub fn sample_toml() -> String {
        format!(
            r#"
[discord]
application_id = "{APP}"
guild_id = {GUILD}
channel_id = "{CHANNEL}"
core_role_ids = ["{CORE_ROLE}"]
admin_user_ids = [{ADMIN}]

[telegram]
allowed_chat_ids = [5550001, -1001234567890]
admin_user_ids = [5550001]
"#
        )
    }

    pub fn sample() -> Config {
        Config::parse(&sample_toml()).unwrap()
    }

    #[test]
    fn defaults() {
        let c = sample();
        let d = c.discord.as_ref().unwrap();
        assert_eq!(d.application_id, Snowflake(APP));
        assert_eq!(d.guild_id, Snowflake(GUILD), "bare integer accepted");
        assert_eq!(d.core_role_ids, vec![Snowflake(CORE_ROLE)]);
        assert_eq!(d.token_file, PathBuf::from(DEFAULT_DISCORD_TOKEN_FILE));
        assert_eq!(d.notify, DISCORD_DEFAULTS);
        let t = c.telegram.as_ref().unwrap();
        assert_eq!(t.notify_chat_ids, vec![5550001, -1001234567890], "defaults to the allowed chats");
        assert_eq!(t.notify, TELEGRAM_DEFAULTS);
        assert!(!t.notify.temperature && t.notify.online && t.notify.wan);
        assert_eq!(t.token_file, PathBuf::from(DEFAULT_TELEGRAM_TOKEN_FILE));
        assert_eq!(c.mac_bytes_shown, 3);
        assert_eq!(c.utc_offset_s, 19_800);
        assert_eq!(c.internet_probe.to_string(), "1.1.1.1:443");
        assert_eq!(c.wan_interfaces, vec!["usb0", "enx*"]);
        assert_eq!(c.detect, Detect { wan_debounce_s: 20, daily_summary_min: 1260, new_device_debounce_s: 60, new_device_guests: false });
        assert_eq!(c.paths, Paths::default());
        let s = c.summary();
        assert!(s.contains("1 core role(s), 1 admin(s)") && s.contains("2 allowed chat(s)"), "{s}");
    }

    #[test]
    fn telegram_only_and_empty_table() {
        let c = Config::parse("[telegram]\n").unwrap();
        assert!(c.discord.is_none());
        let t = c.telegram.unwrap();
        assert!(t.allowed_chat_ids.is_empty() && t.notify_chat_ids.is_empty());
        assert!(Config::parse("[telegram]\n").unwrap().summary().contains("only answers /start and /id"));
    }

    #[test]
    fn everything_set() {
        let text = format!(
            r#"
mac_bytes_shown = 6
utc_offset = "-03:00"
internet_probe = "9.9.9.9:53"
probe_timeout_ms = 800
wan_interfaces = ["eth1"]
[notify]
wan_debounce_s = 5
daily_summary_time = "07:30"
new_device_debounce_s = 0
new_device_guests = true
[paths]
apd_status = "/tmp/a.json"
proc = "/tmp/proc"
status = "/tmp/botd.json"
[discord]
application_id = "{APP}"
guild_id = "{GUILD}"
channel_id = "{CHANNEL}"
admin_user_ids = ["{ADMIN}"]
token_file = "/root/d.token"
[discord.notify]
daily_summary = true
temperature = false
[telegram]
allowed_chat_ids = [1]
notify_chat_ids = [-1009]
[telegram.notify]
temperature = true
new_device = true
"#
        );
        let c = Config::parse(&text).unwrap();
        assert_eq!(c.mac_bytes_shown, 6);
        assert_eq!(c.utc_offset_s, -10_800);
        assert_eq!(c.probe_timeout_ms, 800);
        assert_eq!(c.detect.daily_summary_min, 450);
        assert!(c.detect.new_device_guests);
        assert_eq!(c.paths.apd_status, PathBuf::from("/tmp/a.json"));
        assert_eq!(c.paths.routerd_status, PathBuf::from("/run/routerd/status.json"));
        let d = c.discord.unwrap();
        assert!(d.core_role_ids.is_empty());
        assert!(d.notify.daily_summary && !d.notify.temperature && d.notify.online);
        let t = c.telegram.unwrap();
        assert_eq!(t.notify_chat_ids, vec![-1009]);
        assert!(t.notify.temperature && t.notify.new_device);
    }

    #[test]
    fn rejects() {
        let base = sample_toml();
        let with = |extra: &str| format!("{extra}\n{base}");
        for (text, want) in [
            (String::new(), "nothing to do"),
            ("bogus = 1\n[telegram]".to_string(), "unknown field"),
            (with("mac_bytes_shown = 7"), "mac_bytes_shown"),
            (with("utc_offset = \"IST\""), "utc_offset"),
            (with("internet_probe = \"one.one.one.one:443\""), "no host names"),
            (with("probe_timeout_ms = 50"), "probe_timeout_ms"),
            (with("wan_interfaces = []"), "empty"),
            (with("wan_interfaces = [\"usb0; rm\"]"), "pattern"),
            (with("wan_interfaces = [\"*\"]"), "pattern"),
            (format!("[notify]\nwan_debounce_s = 601\n{base}"), "wan_debounce_s"),
            (format!("[notify]\ndaily_summary_time = \"25:00\"\n{base}"), "daily_summary_time"),
            (format!("[paths]\nproc = \"proc\"\n{base}"), "absolute"),
            (format!("[discord]\nguild_id = \"{GUILD}\"\nchannel_id = \"{CHANNEL}\"\nadmin_user_ids = [\"{ADMIN}\"]"), "application_id is missing"),
            (format!("[discord]\napplication_id = \"12345\"\nguild_id = \"{GUILD}\"\nchannel_id = \"{CHANNEL}\"\nadmin_user_ids = [\"{ADMIN}\"]"), "17-20 digits"),
            (format!("[discord]\napplication_id = \"Pavan\"\nguild_id = \"{GUILD}\"\nchannel_id = \"{CHANNEL}\""), "not a Discord id"),
            (format!("[discord]\napplication_id = -5\nguild_id = \"{GUILD}\"\nchannel_id = \"{CHANNEL}\""), "never negative"),
            (format!("[discord]\napplication_id = \"{APP}\"\nguild_id = \"{GUILD}\"\nchannel_id = \"{CHANNEL}\""), "nobody could use"),
            (format!("[discord]\napplication_id = \"{APP}\"\nguild_id = \"{GUILD}\"\nchannel_id = \"{CHANNEL}\"\ncore_role_ids = [\"{GUILD}\"]"), "@everyone"),
            (format!("[discord]\napplication_id = \"{APP}\"\nguild_id = \"{GUILD}\"\nchannel_id = \"{GUILD}\"\nadmin_user_ids = [\"{ADMIN}\"]"), "channel_id equals"),
            (format!("[discord]\napplication_id = \"{APP}\"\nguild_id = \"{GUILD}\"\nchannel_id = \"{CHANNEL}\"\nadmin_user_ids = [\"{ADMIN}\"]\ntoken_file = \"x.token\""), "absolute"),
            ("[telegram]\nallowed_chat_ids = [0]".to_string(), "contains 0"),
            ("[telegram]\nadmin_user_ids = [-100]".to_string(), "group id"),
            ("[telegram]\nallowed_chat_ids = [\"x\"]".to_string(), "invalid type"),
            ("[telegram]\n[telegram.notify]\nloud = true".to_string(), "unknown field"),
        ] {
            let e = Config::parse(&text).unwrap_err();
            assert!(e.contains(want), "want {want:?} in: {e}\n--- config:\n{text}");
        }
    }

    #[test]
    fn example_file() {
        let ex = include_str!("../botd.toml.example");
        let e = Config::parse(ex).unwrap_err();
        assert!(e.contains("17-20 digits"), "the placeholders must be replaced: {e}");
        let filled = ex
            .replacen("\"000000000000000000\"", &format!("\"{APP}\""), 1)
            .replacen("\"000000000000000000\"", &format!("\"{GUILD}\""), 1)
            .replacen("\"000000000000000000\"", &format!("\"{CHANNEL}\""), 1)
            .replacen("\"000000000000000000\"", &format!("\"{CORE_ROLE}\""), 1);
        let c = Config::parse(&filled).unwrap();
        assert_eq!(c.discord.unwrap().notify, DISCORD_DEFAULTS);
        assert_eq!(c.telegram.unwrap().notify, TELEGRAM_DEFAULTS);
        assert_eq!(c.paths, Paths::default());
    }

    #[test]
    fn iface_patterns() {
        assert!(iface_matches("usb0", "usb0"));
        assert!(!iface_matches("usb0", "usb01"));
        assert!(iface_matches("enx*", "enx00e04c680001"));
        assert!(!iface_matches("enx*", "eth0"));
    }
}
