//! Apply-with-rollback, like LuCI: `rfw apply --confirm N` saves the running firewall, applies the
//! new one and starts a watcher in its own process group (so an SSH drop or Ctrl-C in the old
//! session cannot stop it). Unless `rfw confirm` is run within N seconds (from a new session, which
//! proves the new rules still let you in), the watcher restores the saved firewall.
//!
//! State lives in /run/rfw: previous.nft (the snapshot), pending (token + deadline), confirmed
//! (the token being confirmed) and result (what happened last). A newer apply supersedes an
//! older watcher by replacing or removing `pending`.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

pub const RUN_DIR: &str = "/run/rfw";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub token: String,
    pub deadline: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Wait,
    Confirmed,
    RollBack,
    Superseded,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    Confirmed,
    RolledBack,
    RollbackFailed(String),
    Superseded,
}

pub struct State {
    dir: PathBuf,
}

impl State {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        State { dir: dir.into() }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub fn ensure_dir(&self) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().recursive(true).mode(0o700).create(&self.dir)
        }
        #[cfg(not(unix))]
        {
            fs::create_dir_all(&self.dir)
        }
    }

    pub fn pending(&self) -> Option<Pending> {
        let text = fs::read_to_string(self.path("pending")).ok()?;
        let mut token = None;
        let mut deadline = None;
        for line in text.lines() {
            match line.split_once('=') {
                Some(("token", v)) => token = Some(v.to_string()),
                Some(("deadline", v)) => deadline = v.parse().ok(),
                _ => {}
            }
        }
        Some(Pending { token: token?, deadline: deadline? })
    }

    pub fn previous(&self) -> io::Result<String> {
        fs::read_to_string(self.path("previous.nft"))
    }

    pub fn last_result(&self) -> Option<String> {
        fs::read_to_string(self.path("result")).ok().map(|s| s.trim().to_string())
    }

    fn write_private(&self, name: &str, text: &str) -> io::Result<()> {
        let tmp = self.path(&format!(".{name}.tmp"));
        fs::write(&tmp, text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&tmp, self.path(name))
    }

    fn remove(&self, name: &str) {
        let _ = fs::remove_file(self.path(name));
    }

    /// Record the snapshot and the pending confirmation before the new rules go in.
    pub fn begin(&self, previous: &str, p: &Pending) -> io::Result<()> {
        self.ensure_dir()?;
        self.remove("confirmed");
        self.write_private("previous.nft", previous)?;
        self.write_private("pending", &format!("token={}\ndeadline={}\n", p.token, p.deadline))
    }

    /// A plain apply (or stop) supersedes any waiting rollback.
    pub fn cancel(&self) {
        self.remove("pending");
        self.remove("confirmed");
    }

    pub fn confirm(&self) -> Result<Pending, String> {
        let p = self.pending().ok_or("nothing to confirm (no apply --confirm is pending)")?;
        self.write_private("confirmed", &p.token).map_err(|e| format!("{}: {e}", self.path("confirmed").display()))?;
        Ok(p)
    }

    pub fn set_result(&self, now: u64, text: &str) {
        let _ = self.write_private("result", &format!("{now} {text}\n"));
    }

    fn confirmed_token(&self) -> Option<String> {
        fs::read_to_string(self.path("confirmed")).ok().map(|s| s.trim().to_string())
    }

    /// The watcher loop. `restore` loads the snapshot (nft -f); `now`/`sleep` are injected for tests.
    pub fn watch(
        &self,
        mine: &Pending,
        mut now: impl FnMut() -> u64,
        mut sleep: impl FnMut(Duration),
        mut restore: impl FnMut(&str) -> Result<(), String>,
    ) -> Outcome {
        loop {
            let t = now();
            match decide(t, mine, self.pending().as_ref(), self.confirmed_token().as_deref()) {
                Decision::Wait => sleep(Duration::from_millis(500)),
                Decision::Superseded => return Outcome::Superseded,
                Decision::Confirmed => {
                    self.cancel();
                    self.set_result(t, "confirmed: the new firewall stays");
                    return Outcome::Confirmed;
                }
                Decision::RollBack => {
                    let result = self.previous().map_err(|e| format!("snapshot unreadable: {e}")).and_then(|p| restore(&p));
                    self.cancel();
                    return match result {
                        Ok(()) => {
                            self.set_result(t, "rolled back: not confirmed in time, the previous firewall is restored");
                            Outcome::RolledBack
                        }
                        Err(e) => {
                            self.set_result(t, &format!("ROLLBACK FAILED: {e}"));
                            Outcome::RollbackFailed(e)
                        }
                    };
                }
            }
        }
    }
}

pub fn decide(now: u64, mine: &Pending, current: Option<&Pending>, confirmed: Option<&str>) -> Decision {
    if current.map(|c| c.token.as_str()) != Some(mine.token.as_str()) {
        return Decision::Superseded;
    }
    if confirmed == Some(mine.token.as_str()) {
        return Decision::Confirmed;
    }
    if now >= mine.deadline { Decision::RollBack } else { Decision::Wait }
}

/// systemd's RuntimeDirectory= ($RUNTIME_DIRECTORY, first entry) wins over RUN_DIR, so rfw can also
/// run unprivileged in a test network namespace.
pub fn run_dir() -> PathBuf {
    std::env::var_os("RUNTIME_DIRECTORY")
        .and_then(|d| d.to_string_lossy().split(':').next().filter(|s| !s.is_empty()).map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(RUN_DIR))
}

pub fn default_state() -> State {
    State::new(run_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn tmpdir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rfw-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    fn p(token: &str, deadline: u64) -> Pending {
        Pending { token: token.into(), deadline }
    }

    #[test]
    fn decisions() {
        let mine = p("a", 100);
        assert_eq!(decide(50, &mine, Some(&mine), None), Decision::Wait);
        assert_eq!(decide(100, &mine, Some(&mine), None), Decision::RollBack);
        assert_eq!(decide(150, &mine, Some(&mine), Some("a")), Decision::Confirmed, "a confirmation wins even if late");
        assert_eq!(decide(50, &mine, Some(&p("b", 100)), None), Decision::Superseded);
        assert_eq!(decide(50, &mine, None, None), Decision::Superseded, "plain apply removed pending");
        assert_eq!(decide(50, &mine, Some(&mine), Some("old")), Decision::Wait, "stale confirmation of another apply");
    }

    #[test]
    fn rolls_back_when_not_confirmed() {
        let s = State::new(tmpdir("rb"));
        let mine = p("t1", 10);
        s.begin("SNAPSHOT", &mine).unwrap();
        let clock = Cell::new(0u64);
        let mut restored = None;
        let out = s.watch(&mine, || clock.get(), |_| clock.set(clock.get() + 3), |snap| {
            restored = Some(snap.to_string());
            Ok(())
        });
        assert_eq!(out, Outcome::RolledBack);
        assert_eq!(restored.as_deref(), Some("SNAPSHOT"));
        assert!(s.pending().is_none());
        assert!(s.last_result().unwrap().contains("rolled back"));
        let _ = fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn confirmation_keeps_new_rules() {
        let s = State::new(tmpdir("ok"));
        let mine = p("t2", 1000);
        s.begin("SNAPSHOT", &mine).unwrap();
        assert_eq!(s.confirm().unwrap(), mine);
        let mut restored = false;
        let out = s.watch(&mine, || 5, |_| {}, |_| {
            restored = true;
            Ok(())
        });
        assert_eq!(out, Outcome::Confirmed);
        assert!(!restored);
        assert!(s.pending().is_none());
        assert!(s.confirm().is_err(), "nothing left to confirm");
        let _ = fs::remove_dir_all(&s.dir);
    }

    #[test]
    fn newer_apply_supersedes_and_failed_restore_is_reported() {
        let s = State::new(tmpdir("sup"));
        let old = p("old", 1000);
        s.begin("A", &old).unwrap();
        s.begin("B", &p("new", 1000)).unwrap();
        assert_eq!(s.watch(&old, || 0, |_| {}, |_| Ok(())), Outcome::Superseded);
        s.cancel();
        let mine = p("x", 0);
        s.begin("C", &mine).unwrap();
        let out = s.watch(&mine, || 1, |_| {}, |_| Err("kernel said no".into()));
        assert_eq!(out, Outcome::RollbackFailed("kernel said no".into()));
        assert!(s.last_result().unwrap().contains("ROLLBACK FAILED"));
        let _ = fs::remove_dir_all(&s.dir);
    }
}
