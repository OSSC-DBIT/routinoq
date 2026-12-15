//! The secrets: the Discord bot token, the Telegram bot token, and Discord interaction tokens
//! (valid 15 minutes; they sit in the callback/follow-up URL path). None may reach a log line, an
//! error, Debug output, a panic message or the status file. Each lives only inside its type, whose
//! Debug and Display print a placeholder, and leaves it only through `expose()` when a request is
//! built. Request paths that contain one are never logged (see `http::Request`), and every error
//! text passes a [`Redactor`] as a backstop.
//!
//! Tokens are read like alertd's: `$CREDENTIALS_DIRECTORY/<credential>` if it exists (systemd
//! LoadCredential=; systemd controls its access), else a file that must be mode 0600. A missing
//! or empty file means "this frontend is not configured" (LoadCredential= needs the file to exist,
//! so the deploy steps leave an empty 0600 placeholder).

use std::fmt;
use std::path::{Path, PathBuf};

pub const DISCORD_CREDENTIAL: &str = "discord-bot-token";
pub const TELEGRAM_CREDENTIAL: &str = "telegram-token";
pub const DISCORD_REDACTED: &str = "[discord token]";
pub const TELEGRAM_REDACTED: &str = "[telegram token]";

fn token_chars(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// ------------------------------------------------------------------ Discord bot token

#[derive(Clone, PartialEq, Eq)]
pub struct DiscordToken(String);

impl fmt::Debug for DiscordToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(DISCORD_REDACTED)
    }
}

impl fmt::Display for DiscordToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(DISCORD_REDACTED)
    }
}

impl DiscordToken {
    /// `<base64 bot user id>.<timestamp>.<hmac>` as the Developer Portal's "Reset Token" shows it
    /// (a leading `Bot ` is accepted). Only `A-Z a-z 0-9 _ -` in each part, so the Authorization
    /// header and the identify frame can always be built; the error never contains the input.
    pub fn parse(s: &str) -> Result<DiscordToken, String> {
        const HINT: &str = "not a Discord bot token (expected three dot-separated parts, as the Developer \
                            Portal > Bot > Reset Token shows it)";
        let s = s.trim();
        let s = s.strip_prefix("Bot ").unwrap_or(s).trim();
        let parts: Vec<&str> = s.split('.').collect();
        match parts.as_slice() {
            [id, ts, mac]
                if (16..=40).contains(&id.len())
                    && (4..=12).contains(&ts.len())
                    && (20..=120).contains(&mac.len())
                    && parts.iter().all(|p| token_chars(p)) =>
            {
                Ok(DiscordToken(s.to_string()))
            }
            _ => Err(HINT.into()),
        }
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }

    /// The bot's user id, decoded from the token's first part (not secret; for --check-config).
    pub fn bot_user_id(&self) -> Option<u64> {
        use base64::Engine;
        use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
        let first = self.0.split('.').next()?;
        let cfg = GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent);
        let bytes = GeneralPurpose::new(&base64::alphabet::URL_SAFE, cfg)
            .decode(first)
            .or_else(|_| GeneralPurpose::new(&base64::alphabet::STANDARD, cfg).decode(first))
            .ok()?;
        std::str::from_utf8(&bytes).ok()?.parse().ok()
    }

    fn secrets(&self) -> Vec<String> {
        let mut v = vec![self.0.clone()];
        if let Some(mac) = self.0.rsplit('.').next() {
            v.push(mac.to_string());
        }
        v
    }
}

// ------------------------------------------------------------------ Telegram bot token

#[derive(Clone, PartialEq, Eq)]
pub struct TelegramToken(String);

impl fmt::Debug for TelegramToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(TELEGRAM_REDACTED)
    }
}

impl fmt::Display for TelegramToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(TELEGRAM_REDACTED)
    }
}

impl TelegramToken {
    /// `<bot id>:<secret>` as @BotFather prints it (the same rules as alertd), so the request
    /// path built from it is always valid.
    pub fn parse(s: &str) -> Result<TelegramToken, String> {
        const HINT: &str = "not a Telegram bot token (expected <digits>:<letters, digits, _ or ->, as @BotFather prints it)";
        let s = s.trim();
        let Some((id, secret)) = s.split_once(':') else {
            return Err(HINT.into());
        };
        let id_ok = (1..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit());
        if id_ok && (20..=128).contains(&secret.len()) && token_chars(secret) {
            Ok(TelegramToken(s.to_string()))
        } else {
            Err(HINT.into())
        }
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }

    pub fn bot_id(&self) -> &str {
        self.0.split(':').next().unwrap_or("")
    }

    fn secrets(&self) -> Vec<String> {
        let mut v = vec![self.0.clone()];
        if let Some((_, secret)) = self.0.split_once(':') {
            v.push(secret.to_string());
        }
        v
    }
}

// ------------------------------------------------------------------ Discord interaction token

/// The token of one interaction (callback + follow-up URLs, valid 15 minutes).
#[derive(Clone, PartialEq, Eq)]
pub struct InteractionToken(String);

impl fmt::Debug for InteractionToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[interaction token]")
    }
}

impl InteractionToken {
    /// Any non-empty printable token of at most 1000 bytes (Discord does not document its
    /// alphabet; [`InteractionToken::path_segment`] encodes it for the URL).
    pub fn parse(s: &str) -> Result<InteractionToken, String> {
        if !s.is_empty() && s.len() <= 1000 && !s.chars().any(|c| c.is_control() || c == ' ') {
            Ok(InteractionToken(s.to_string()))
        } else {
            Err("interaction token is empty, too long or has control characters".into())
        }
    }

    /// The token as one URL path segment: unreserved characters as they are, the rest
    /// percent-encoded.
    pub(crate) fn path_segment(&self) -> String {
        let mut out = String::with_capacity(self.0.len());
        for b in self.0.bytes() {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                out.push(b as char);
            } else {
                out.push_str(&format!("%{b:02X}"));
            }
        }
        out
    }
}

impl<'de> serde::Deserialize<'de> for InteractionToken {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let s = String::deserialize(d)?;
        InteractionToken::parse(&s).map_err(serde::de::Error::custom)
    }
}

// ------------------------------------------------------------------ redaction backstop

/// Replaces every known secret in a text. Cheap to clone; built once at start.
#[derive(Clone, Default)]
pub struct Redactor {
    secrets: Vec<(String, &'static str)>,
}

impl fmt::Debug for Redactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Redactor({} secrets)", self.secrets.len())
    }
}

impl Redactor {
    pub fn with_discord(mut self, t: &DiscordToken) -> Self {
        self.secrets.extend(t.secrets().into_iter().map(|s| (s, DISCORD_REDACTED)));
        self
    }

    pub fn with_telegram(mut self, t: &TelegramToken) -> Self {
        self.secrets.extend(t.secrets().into_iter().map(|s| (s, TELEGRAM_REDACTED)));
        self
    }

    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_string();
        // longest first, so the full token goes before its parts
        let mut s: Vec<&(String, &str)> = self.secrets.iter().collect();
        s.sort_by_key(|(k, _)| std::cmp::Reverse(k.len()));
        for (secret, label) in s {
            if !secret.is_empty() && out.contains(secret.as_str()) {
                out = out.replace(secret.as_str(), label);
            }
        }
        out
    }
}

// ------------------------------------------------------------------ loading

/// Where a secret came from, for messages (never the secret).
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Credential(&'static str),
    File(PathBuf),
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Source::Credential(name) => write!(f, "systemd credential {name}"),
            Source::File(p) => write!(f, "{}", p.display()),
        }
    }
}

/// The systemd credential `credential` if present, else `file` (mode 0600). Ok(None): not
/// configured (no file, or an empty one). `creds_dir`: $CREDENTIALS_DIRECTORY (injected for tests).
pub fn load<T>(
    creds_dir: Option<&Path>,
    credential: &'static str,
    file: &Path,
    parse: fn(&str) -> Result<T, String>,
) -> Result<Option<(T, Source)>, String> {
    if let Some(dir) = creds_dir {
        let p = dir.join(credential);
        if p.exists() {
            return read(&p, false, parse).map(|t| t.map(|t| (t, Source::Credential(credential))));
        }
    }
    match std::fs::metadata(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => read(file, true, parse).map(|t| t.map(|t| (t, Source::File(file.to_path_buf())))),
    }
}

pub fn creds_dir() -> Option<PathBuf> {
    std::env::var_os("CREDENTIALS_DIRECTORY").map(PathBuf::from)
}

fn read<T>(path: &Path, check_mode: bool, parse: fn(&str) -> Result<T, String>) -> Result<Option<T>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let text = std::fs::read_to_string(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            format!("{}: not readable as this user (run with sudo)", path.display())
        } else {
            // io errors carry no file content
            format!("{}: {e}", path.display())
        }
    })?;
    // an empty placeholder holds nothing secret, whatever its mode
    if text.trim().is_empty() {
        return Ok(None);
    }
    #[cfg(unix)]
    if check_mode {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(format!(
                "{}: mode {:o} lets other users read the token; chmod 600 it",
                path.display(),
                mode & 0o777
            ));
        }
    }
    let _ = (meta, check_mode);
    parse(&text).map(Some).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Shaped like real tokens (made up). The first part is base64("123456789012345678").
    // Assembled with concat! so that no complete token-shaped literal is in the source (secret scanners flag it).
    pub const DISCORD_FAKE: &str = concat!("MTIzNDU2Nzg5MDEyMzQ1Njc4", ".GfAkE1.", "Zx9fakeHmacPart_0123456789-abcdefghijk");
    pub const DISCORD_MAC: &str = "Zx9fakeHmacPart_0123456789-abcdefghijk";
    pub const TELEGRAM_FAKE: &str = "7123456789:AAHfake-Secret_0123456789abcdefghijk";
    pub const TELEGRAM_SECRET: &str = "AAHfake-Secret_0123456789abcdefghijk";

    pub fn tmpdir(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!(
            "botd-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    pub fn redactor() -> Redactor {
        Redactor::default()
            .with_discord(&DiscordToken::parse(DISCORD_FAKE).unwrap())
            .with_telegram(&TelegramToken::parse(TELEGRAM_FAKE).unwrap())
    }

    #[test]
    fn discord_token_parse() {
        let t = DiscordToken::parse(&format!("  {DISCORD_FAKE}\n")).unwrap();
        assert_eq!(t.expose(), DISCORD_FAKE);
        assert_eq!(DiscordToken::parse(&format!("Bot {DISCORD_FAKE}")).unwrap().expose(), DISCORD_FAKE);
        assert_eq!(t.bot_user_id(), Some(123_456_789_012_345_678));
        for bad in [
            "",
            "abc",
            "MTIzNDU2Nzg5MDEyMzQ1Njc4.GfAkE1",
            "MTIzNDU2Nzg5MDEyMzQ1Njc4.GfAkE1.short",
            concat!("MTIzNDU2Nzg5MDEyMzQ1Njc4", ".GfAkE1.", "Zx9fakeHmacPart 0123456789-abcdefghijk"),
            concat!("MTIzNDU2Nzg5MDEyMzQ1Njc4", ".GfAkE1.", "Zx9fakeHmacPart_0123456789-abcdefghijk\r\nX: y"),
            concat!("MTIzNDU2Nzg5MDEyMzQ1Njc4", ".GfAkE1.", "Zx9fakeHmacPart_0123456789-abcdefghijk.x"),
            TELEGRAM_FAKE,
        ] {
            let e = DiscordToken::parse(bad).unwrap_err();
            assert!(bad.len() < 8 || !e.contains(bad), "error echoes the input: {e}");
        }
    }

    #[test]
    fn telegram_token_parse() {
        let t = TelegramToken::parse(&format!("{TELEGRAM_FAKE}\n")).unwrap();
        assert_eq!(t.expose(), TELEGRAM_FAKE);
        assert_eq!(t.bot_id(), "7123456789");
        for bad in ["", "123456", ":AAHfake-Secret_0123456789abcdefghijk", "12a:AAHfake-Secret_0123456789abcdefghijk", "123:short", "123:AAHfake/Secret?0123456789abcdefghijk"] {
            assert!(TelegramToken::parse(bad).is_err(), "{bad}");
        }
        assert!(TelegramToken::parse(DISCORD_FAKE).is_err());
    }

    #[test]
    fn debug_display_and_redact() {
        let d = DiscordToken::parse(DISCORD_FAKE).unwrap();
        let t = TelegramToken::parse(TELEGRAM_FAKE).unwrap();
        let it = InteractionToken::parse("aW50ZXJhY3Rpb246MTIzNDU2Nzg5.abc-def_ghi").unwrap();
        for s in [
            format!("{d:?} {d} {:?} {:#?}", Some(&d), vec![d.clone()]),
            format!("{t:?} {t} {:?}", Some(&t)),
            format!("{it:?}"),
        ] {
            assert!(!s.contains(DISCORD_MAC) && !s.contains(TELEGRAM_SECRET) && !s.contains("aW50ZXJh"), "{s}");
        }
        let r = redactor();
        let line = format!(
            "GET https://api.telegram.org/bot{TELEGRAM_FAKE}/getUpdates failed; Authorization: Bot {DISCORD_FAKE}; mac {DISCORD_MAC}; secret {TELEGRAM_SECRET}"
        );
        let out = r.redact(&line);
        assert!(!out.contains(DISCORD_MAC) && !out.contains(TELEGRAM_SECRET), "{out}");
        assert!(out.contains("/bot[telegram token]/getUpdates"), "{out}");
        assert!(out.contains("Bot [discord token]"), "{out}");
        assert_eq!(format!("{r:?}"), "Redactor(4 secrets)");
    }

    #[cfg(unix)]
    #[test]
    fn load_credential_file_mode_empty_missing() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmpdir("secret");
        let f = d.join("discord-bot.token");
        assert_eq!(load(None, DISCORD_CREDENTIAL, &f, DiscordToken::parse).unwrap(), None);
        std::fs::write(&f, format!("{DISCORD_FAKE}\n")).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = load(None, DISCORD_CREDENTIAL, &f, DiscordToken::parse).unwrap_err();
        assert!(e.contains("chmod 600") && !e.contains(DISCORD_MAC), "{e}");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        let (t, src) = load(None, DISCORD_CREDENTIAL, &f, DiscordToken::parse).unwrap().unwrap();
        assert_eq!(t.expose(), DISCORD_FAKE);
        assert_eq!(src, Source::File(f.clone()));
        std::fs::write(&f, "\n").unwrap();
        assert_eq!(load(None, DISCORD_CREDENTIAL, &f, DiscordToken::parse).unwrap(), None, "empty = not configured");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(load(None, DISCORD_CREDENTIAL, &f, DiscordToken::parse).unwrap(), None, "an empty placeholder may be 0644");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(&f, "garbage-that-is-not-a-token-1234567890\n").unwrap();
        let e = load(None, DISCORD_CREDENTIAL, &f, DiscordToken::parse).unwrap_err();
        assert!(e.contains("not a Discord bot token") && !e.contains("garbage"), "{e}");

        // the credential wins and is not mode-checked (systemd owns its access)
        let creds = d.join("creds");
        std::fs::create_dir_all(&creds).unwrap();
        std::fs::write(creds.join(TELEGRAM_CREDENTIAL), TELEGRAM_FAKE).unwrap();
        std::fs::set_permissions(creds.join(TELEGRAM_CREDENTIAL), std::fs::Permissions::from_mode(0o644)).unwrap();
        let (t, src) = load(Some(&creds), TELEGRAM_CREDENTIAL, &d.join("none"), TelegramToken::parse).unwrap().unwrap();
        assert_eq!(t.expose(), TELEGRAM_FAKE);
        assert_eq!(src.to_string(), "systemd credential telegram-token");
        std::fs::write(creds.join(TELEGRAM_CREDENTIAL), "").unwrap();
        assert_eq!(load(Some(&creds), TELEGRAM_CREDENTIAL, &d.join("none"), TelegramToken::parse).unwrap(), None);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
