//! The two secrets: the Telegram bot token and the Discord webhook URL (its last path segment is
//! a token). Neither may reach a log line, an error, Debug output or the status file. Each lives
//! only inside its type, whose Debug and Display print a redacted form, and leaves it only
//! through `expose()` when the request URL is built.
//!
//! Both are read the same way: `$CREDENTIALS_DIRECTORY/<credential>` if it exists (systemd
//! LoadCredential=; systemd controls its access), else a file that must be mode 0600. A missing
//! or empty file means "not configured": the deploy steps create empty 0600 placeholders so
//! LoadCredential= (which fails the unit when its source is missing) always has a file.

use std::fmt;
use std::path::{Path, PathBuf};

pub const TELEGRAM_CREDENTIAL: &str = "telegram-token";
pub const DISCORD_CREDENTIAL: &str = "discord-webhook";
pub const REDACTED: &str = "bot***";

// ------------------------------------------------------------------ Telegram bot token

#[derive(Clone, PartialEq, Eq)]
pub struct Token(String);

impl fmt::Debug for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl fmt::Display for Token {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl Token {
    /// `<bot id>:<secret>` as @BotFather prints it, e.g. `123456789:AAH...` (35 characters after
    /// the colon today). Surrounding whitespace is ignored. The error never contains the input.
    /// Checking the characters here also means the URL built from it is always valid, so the HTTP
    /// client can never fail with a "bad URI" error that would echo it.
    pub fn parse(s: &str) -> Result<Token, String> {
        const HINT: &str = "not a bot token (expected <digits>:<letters, digits, _ or ->, as @BotFather prints it)";
        let s = s.trim();
        let Some((id, secret)) = s.split_once(':') else {
            return Err(HINT.into());
        };
        let id_ok = (1..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit());
        if id_ok && token_chars(secret) {
            Ok(Token(s.to_string()))
        } else {
            Err(HINT.into())
        }
    }

    /// The raw token, for the request URL only.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }

    /// Backstop for any text that leaves the process: the token (and its secret half on its
    /// own) becomes `bot***`.
    pub fn redact(&self, text: &str) -> String {
        let mut out = text.replace(&self.0, REDACTED);
        if let Some((_, secret)) = self.0.split_once(':') {
            out = out.replace(secret, "***");
        }
        out
    }
}

fn token_chars(s: &str) -> bool {
    (20..=128).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

// ------------------------------------------------------------------ Discord webhook URL

/// Hosts Discord serves webhooks on (the URL Discord's "Copy Webhook URL" gives, old and beta).
pub const DISCORD_HOSTS: &[&str] = &[
    "discord.com",
    "ptb.discord.com",
    "canary.discord.com",
    "discordapp.com",
    "ptb.discordapp.com",
    "canary.discordapp.com",
];

/// `https://discord.com/api/webhooks/<id>/<token>`. Debug and Display print
/// `discord webhook …/<first 4 digits of the id>`.
#[derive(Clone, PartialEq, Eq)]
pub struct Webhook {
    url: String,
    host: String,
    id: String,
    token: String,
}

impl fmt::Debug for Webhook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "discord webhook …/{}", &self.id[..4])
    }
}

impl fmt::Display for Webhook {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

impl Webhook {
    /// Only `https://<discord host>/api[/v<N>]/webhooks/<id>/<token>`: no port, user info, query
    /// or fragment. The error never contains the input.
    pub fn parse(s: &str) -> Result<Webhook, String> {
        const HINT: &str = "not a Discord webhook URL (expected https://discord.com/api/webhooks/<id>/<token>)";
        let s = s.trim();
        let rest = s.strip_prefix("https://").ok_or(HINT)?;
        let (host, path) = rest.split_once('/').ok_or(HINT)?;
        let host = host.to_ascii_lowercase();
        if !DISCORD_HOSTS.contains(&host.as_str()) {
            return Err(HINT.into());
        }
        let parts: Vec<&str> = path.split('/').collect();
        let (id, token) = match parts.as_slice() {
            ["api", "webhooks", id, token] => (*id, *token),
            ["api", v, "webhooks", id, token]
                if v.len() >= 2 && v.starts_with('v') && v[1..].bytes().all(|b| b.is_ascii_digit()) =>
            {
                (*id, *token)
            }
            _ => return Err(HINT.into()),
        };
        let id_ok = (17..=20).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_digit());
        if !id_ok || !token_chars(token) {
            return Err(HINT.into());
        }
        Ok(Webhook {
            url: format!("https://{host}/{path}"),
            host,
            id: id.to_string(),
            token: token.to_string(),
        })
    }

    /// The raw URL, for the request only.
    pub(crate) fn expose(&self) -> &str {
        &self.url
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    /// Backstop for any text that leaves the process.
    pub fn redact(&self, text: &str) -> String {
        text.replace(&self.url, &self.to_string()).replace(&self.token, "***")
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

/// Load a secret: the systemd credential `credential` if present, else `file` (mode 0600).
/// Ok(None): not configured (no file, or an empty one).
pub fn load<T>(
    credential: &'static str,
    file: &Path,
    parse: fn(&str) -> Result<T, String>,
) -> Result<Option<(T, Source)>, String> {
    if let Some(dir) = std::env::var_os("CREDENTIALS_DIRECTORY") {
        let p = Path::new(&dir).join(credential);
        if p.exists() {
            return read(&p, false, parse).map(|t| t.map(|t| (t, Source::Credential(credential))));
        }
    }
    match std::fs::metadata(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => read(file, true, parse).map(|t| t.map(|t| (t, Source::File(file.to_path_buf())))),
    }
}

pub fn load_token(file: &Path) -> Result<Option<(Token, Source)>, String> {
    load(TELEGRAM_CREDENTIAL, file, Token::parse)
}

pub fn load_webhook(file: &Path) -> Result<Option<(Webhook, Source)>, String> {
    load(DISCORD_CREDENTIAL, file, Webhook::parse)
}

fn read<T>(path: &Path, check_mode: bool, parse: fn(&str) -> Result<T, String>) -> Result<Option<T>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(unix)]
    if check_mode {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(format!(
                "{}: mode {:o} lets other users read the secret; chmod 600 it",
                path.display(),
                mode & 0o777
            ));
        }
    }
    let _ = (meta, check_mode);
    let text = std::fs::read_to_string(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            format!("{}: not readable as this user (run with sudo)", path.display())
        } else {
            // io errors carry no file content
            format!("{}: {e}", path.display())
        }
    })?;
    if text.trim().is_empty() {
        return Ok(None);
    }
    parse(&text).map(Some).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Shaped like real secrets (made up).
    pub const FAKE: &str = "7123456789:AAHfake-Secret_0123456789abcdefghijk";
    pub const HOOK_TOKEN: &str = "Zx9fakeWebhookToken_0123456789-abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLM";
    pub fn hook_url() -> String {
        format!("https://discord.com/api/webhooks/123456789012345678/{HOOK_TOKEN}")
    }

    pub fn tmpdir(name: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir().join(format!(
            "alertd-{name}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn token_parse_accepts_botfather_format() {
        let t = Token::parse(&format!("  {FAKE}\n")).unwrap();
        assert_eq!(t.expose(), FAKE);
        for bad in [
            "",
            "123456",
            ":AAHfake-Secret_0123456789abcdefghijk",
            "12a:AAHfake-Secret_0123456789abcdefghijk",
            "123:short",
            "123:AAHfake Secret 0123456789abcdefghijk",
            "123:AAHfake/Secret?0123456789abcdefghijk",
            "123:AAHfake-Secret_0123456789abcdefghijk:x",
        ] {
            let e = Token::parse(bad).unwrap_err();
            if bad.len() > 3 {
                assert!(!e.contains(bad), "error echoes the input: {e}");
            }
        }
    }

    #[test]
    fn token_debug_display_and_redact() {
        let t = Token::parse(FAKE).unwrap();
        let (_, secret) = FAKE.split_once(':').unwrap();
        for s in [format!("{t:?}"), format!("{t}"), format!("{:?}", Some(&t)), format!("{:#?}", vec![t.clone()])] {
            assert!(!s.contains(secret), "{s}");
            assert!(s.contains(REDACTED), "{s}");
        }
        let line = format!("GET https://api.telegram.org/bot{FAKE}/getMe failed; secret {secret}");
        let r = t.redact(&line);
        assert!(!r.contains(secret), "{r}");
        assert!(r.contains("/botbot***/getMe"), "{r}");
    }

    #[test]
    fn webhook_url_validation() {
        let w = Webhook::parse(&format!(" {}\n", hook_url())).unwrap();
        assert_eq!(w.expose(), hook_url());
        assert_eq!(w.host(), "discord.com");
        for ok in [
            format!("https://discordapp.com/api/webhooks/123456789012345678/{HOOK_TOKEN}"),
            format!("https://ptb.discord.com/api/webhooks/12345678901234567/{HOOK_TOKEN}"),
            format!("https://canary.discord.com/api/webhooks/12345678901234567890/{HOOK_TOKEN}"),
            format!("https://Canary.DiscordApp.com/api/webhooks/123456789012345678/{HOOK_TOKEN}"),
            format!("https://discord.com/api/v10/webhooks/123456789012345678/{HOOK_TOKEN}"),
        ] {
            assert!(Webhook::parse(&ok).is_ok(), "rejected: {ok}");
        }
        assert_eq!(
            Webhook::parse(&format!("https://Discord.com/api/webhooks/123456789012345678/{HOOK_TOKEN}")).unwrap().expose(),
            hook_url(),
            "host is normalised"
        );
        for bad in [
            format!("http://discord.com/api/webhooks/123456789012345678/{HOOK_TOKEN}"),
            format!("https://discord.com.evil.example/api/webhooks/123456789012345678/{HOOK_TOKEN}"),
            format!("https://evil.example/api/webhooks/123456789012345678/{HOOK_TOKEN}"),
            format!("https://xdiscord.com/api/webhooks/123456789012345678/{HOOK_TOKEN}"),
            format!("https://discord.com:8443/api/webhooks/123456789012345678/{HOOK_TOKEN}"),
            format!("https://user@discord.com/api/webhooks/123456789012345678/{HOOK_TOKEN}"),
            format!("https://discord.com/api/webhooks/123456789012345678/{HOOK_TOKEN}?wait=true"),
            format!("https://discord.com/api/webhooks/123456789012345678/{HOOK_TOKEN}#x"),
            format!("https://discord.com/api/webhooks/123456789012345678/{HOOK_TOKEN}/"),
            format!("https://discord.com/api/webhooks/123456789012345678/{HOOK_TOKEN}/slack"),
            format!("https://discord.com/api/webhooks/12345/{HOOK_TOKEN}"),
            format!("https://discord.com/api/webhooks/1234567890123456ab/{HOOK_TOKEN}"),
            "https://discord.com/api/webhooks/123456789012345678/short".to_string(),
            format!("https://discord.com/api/vx/webhooks/123456789012345678/{HOOK_TOKEN}"),
            format!("https://discord.com/webhooks/123456789012345678/{HOOK_TOKEN}"),
            format!("https://discord.com/api/channels/123456789012345678/{HOOK_TOKEN}"),
            "https://discord.com".to_string(),
            String::new(),
        ] {
            let e = Webhook::parse(&bad).unwrap_err();
            assert!(!e.contains(HOOK_TOKEN) && !e.contains("123456789012345678"), "echoes input: {e}");
        }
    }

    #[test]
    fn webhook_debug_display_and_redact() {
        let w = Webhook::parse(&hook_url()).unwrap();
        for s in [format!("{w:?}"), format!("{w}"), format!("{:?}", Some(&w))] {
            assert!(!s.contains(HOOK_TOKEN) && !s.contains("123456789012345678"), "{s}");
            assert!(s.contains("discord webhook …/1234"), "{s}");
        }
        let r = w.redact(&format!("POST {} failed; token {HOOK_TOKEN}", hook_url()));
        assert_eq!(r, "POST discord webhook …/1234 failed; token ***");
    }

    #[cfg(unix)]
    #[test]
    fn file_mode_empty_and_missing() {
        use std::os::unix::fs::PermissionsExt;
        let d = tmpdir("secret");
        let f = d.join("telegram.token");
        assert_eq!(load_token(&f).unwrap(), None, "missing file: not configured");
        std::fs::write(&f, format!("{FAKE}\n")).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = load_token(&f).unwrap_err();
        assert!(e.contains("chmod 600") && !e.contains(FAKE), "{e}");
        // a systemd credential is not mode-checked (systemd owns its access)
        assert_eq!(read(&f, false, Token::parse).unwrap().unwrap().expose(), FAKE);
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        let (t, src) = load_token(&f).unwrap().unwrap();
        assert_eq!(t.expose(), FAKE);
        assert_eq!(src, Source::File(f.clone()));
        assert_eq!(src.to_string(), f.display().to_string());
        assert_eq!(Source::Credential(TELEGRAM_CREDENTIAL).to_string(), "systemd credential telegram-token");
        std::fs::write(&f, " \n").unwrap();
        assert_eq!(load_token(&f).unwrap(), None, "empty placeholder: not configured");
        std::fs::write(&f, "not-a-token-at-all-but-quite-long-xyz\n").unwrap();
        let e = load_token(&f).unwrap_err();
        assert!(e.contains("not a bot token") && !e.contains("not-a-token-at-all"), "{e}");

        let h = d.join("discord.webhook");
        std::fs::write(&h, "").unwrap();
        std::fs::set_permissions(&h, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(load_webhook(&h).unwrap(), None);
        std::fs::write(&h, format!("{}\n", hook_url())).unwrap();
        assert_eq!(load_webhook(&h).unwrap().unwrap().0.expose(), hook_url());
        std::fs::write(&h, format!("https://evil.example/api/webhooks/123456789012345678/{HOOK_TOKEN}\n")).unwrap();
        let e = load_webhook(&h).unwrap_err();
        assert!(e.contains("not a Discord webhook URL") && !e.contains(HOOK_TOKEN), "{e}");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
