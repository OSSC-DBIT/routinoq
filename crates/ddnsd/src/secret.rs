//! The one secret: the DuckDNS token, Cloudflare API token, dyndns2 password or the custom
//! template's {secret}. It lives only inside `Secret`, whose Debug and Display print `***`, and
//! leaves it through `expose()` when a request is built. Every text that leaves the process
//! (log lines, status, errors) also goes through `redact()` as a backstop.
//!
//! Read from `--secret PATH` (tests), else `$CREDENTIALS_DIRECTORY/ddns-secret` (systemd
//! LoadCredential=; systemd controls its access), else /etc/rustino/ddns.secret, which must not
//! be readable by group or others. A missing or empty file means "not configured": `deploy ddns`
//! creates an empty 0600 placeholder because LoadCredential= fails the unit without a file.

use crate::config::{CREDENTIAL, DEFAULT_SECRET};
use std::fmt;
use std::path::{Path, PathBuf};

pub const REDACTED: &str = "***";

#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl fmt::Display for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(REDACTED)
    }
}

impl Secret {
    /// One line, 1-256 printable characters (surrounding whitespace ignored). The error never
    /// contains the input.
    pub fn parse(s: &str) -> Result<Secret, String> {
        let s = s.trim();
        if s.is_empty() || s.chars().count() > 256 || s.chars().any(char::is_control) {
            return Err("the secret must be one line of 1-256 printable characters".into());
        }
        Ok(Secret(s.to_string()))
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }

    /// Replace the secret (raw and percent-encoded) in `text` by `***`.
    pub fn redact(&self, text: &str) -> String {
        let enc = crate::url::encode(&self.0);
        let mut out = text.replace(&self.0, REDACTED);
        if enc != self.0 {
            out = out.replace(&enc, REDACTED);
        }
        out
    }
}

/// Where the secret was read from (for messages; never the secret).
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Credential,
    File(PathBuf),
}

impl fmt::Display for Source {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Source::Credential => write!(f, "systemd credential {CREDENTIAL}"),
            Source::File(p) => write!(f, "{}", p.display()),
        }
    }
}

/// Ok(None): not configured (no file, or an empty one).
pub fn load(explicit: Option<&Path>) -> Result<Option<(Secret, Source)>, String> {
    if let Some(p) = explicit {
        return read(p, true).map(|s| s.map(|s| (s, Source::File(p.to_path_buf()))));
    }
    if let Some(dir) = std::env::var_os("CREDENTIALS_DIRECTORY") {
        let p = Path::new(&dir).join(CREDENTIAL);
        if p.exists() {
            return read(&p, false).map(|s| s.map(|s| (s, Source::Credential)));
        }
    }
    let f = Path::new(DEFAULT_SECRET);
    match std::fs::metadata(f) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        _ => read(f, true).map(|s| s.map(|s| (s, Source::File(f.to_path_buf())))),
    }
}

fn read(path: &Path, check_mode: bool) -> Result<Option<Secret>, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    #[cfg(unix)]
    if check_mode {
        use std::os::unix::fs::PermissionsExt;
        let mode = meta.permissions().mode();
        if mode & 0o077 != 0 {
            return Err(format!("{}: mode {:o} lets other users read the secret; chmod 600 it", path.display(), mode & 0o777));
        }
    }
    let _ = (meta, check_mode);
    let text = std::fs::read_to_string(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::PermissionDenied {
            format!("{}: not readable as this user", path.display())
        } else {
            format!("{}: {e}", path.display())
        }
    })?;
    if text.trim().is_empty() {
        return Ok(None);
    }
    Secret::parse(&text).map(Some).map_err(|e| format!("{}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub const FAKE: &str = "c0ffee00-fake-tok&en=xx";

    #[test]
    fn redacted_everywhere() {
        let s = Secret::parse(&format!(" {FAKE}\n")).unwrap();
        assert_eq!(s.expose(), FAKE);
        for t in [format!("{s:?}"), format!("{s}"), format!("{:?}", Some(&s))] {
            assert!(!t.contains("fake"), "{t}");
        }
        let enc = crate::url::encode(FAKE);
        let r = s.redact(&format!("raw {FAKE} enc {enc}"));
        assert_eq!(r, "raw *** enc ***");
        assert!(Secret::parse("").is_err());
        assert!(Secret::parse("a\u{7}b").is_err());
        assert!(!Secret::parse(&"x".repeat(300)).unwrap_err().contains("xxx"));
    }

    #[cfg(unix)]
    #[test]
    fn file_rules() {
        use std::os::unix::fs::PermissionsExt;
        let d = std::env::temp_dir().join(format!("ddnsd-secret-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("ddns.secret");
        std::fs::write(&f, format!("{FAKE}\n")).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        let e = load(Some(&f)).unwrap_err();
        assert!(e.contains("chmod 600") && !e.contains(FAKE), "{e}");
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        let (s, src) = load(Some(&f)).unwrap().unwrap();
        assert_eq!(s.expose(), FAKE);
        assert_eq!(src, Source::File(f.clone()));
        std::fs::write(&f, "\n").unwrap();
        assert_eq!(load(Some(&f)).unwrap(), None);
        assert!(load(Some(&d.join("missing"))).is_err(), "an explicit path must exist");
        std::fs::remove_dir_all(&d).unwrap();
    }
}
