//! Running /usr/sbin/nft. Every change goes through `nft -f -` as one transaction, so a ruleset
//! that the kernel rejects leaves the running firewall exactly as it was.

use crate::ruleset::REMOVE_TABLES;
use std::io::Write;
use std::process::{Command, Stdio};

pub const NFT: &str = "/usr/sbin/nft";

#[derive(Debug)]
pub enum NftError {
    NotInstalled,
    NeedsRoot,
    Failed(String),
}

impl std::fmt::Display for NftError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NftError::NotInstalled => write!(f, "{NFT} not found"),
            NftError::NeedsRoot => write!(f, "nft needs root (CAP_NET_ADMIN): run with sudo"),
            NftError::Failed(e) => write!(f, "nft: {}", e.trim()),
        }
    }
}

fn run(args: &[&str], input: Option<&str>) -> Result<String, NftError> {
    // TZ=UTC: nft shifts `meta hour` and `meta time` literals by its own time zone when it
    // reads them (and when it lists them). rfw writes UTC (ruleset.rs), and snapshots taken
    // and restored here stay UTC, whatever /etc/localtime says.
    let mut child = match Command::new(NFT)
        .env("TZ", "UTC")
        .args(args)
        .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err(NftError::NotInstalled),
        Err(e) => return Err(NftError::Failed(format!("cannot run {NFT}: {e}"))),
    };
    if let (Some(text), Some(mut stdin)) = (input, child.stdin.take()) {
        // a write error shows up as nft's own failure below
        let _ = stdin.write_all(text.as_bytes());
    }
    let out = child.wait_with_output().map_err(|e| NftError::Failed(format!("{NFT}: {e}")))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&out.stderr).into_owned();
    if err.contains("Operation not permitted") {
        Err(NftError::NeedsRoot)
    } else {
        Err(NftError::Failed(err))
    }
}

/// `nft -c`: parse and check against the kernel without changing anything.
pub fn check(ruleset: &str) -> Result<(), NftError> {
    run(&["-c", "-f", "-"], Some(ruleset)).map(|_| ())
}

pub fn apply(ruleset: &str) -> Result<(), NftError> {
    run(&["-f", "-"], Some(ruleset)).map(|_| ())
}

fn list(family: &str) -> Result<Option<String>, NftError> {
    match run(&["list", "table", family, crate::ruleset::TABLE], None) {
        Ok(s) => Ok(Some(s)),
        Err(NftError::Failed(e)) if e.contains("No such file or directory") => Ok(None),
        Err(e) => Err(e),
    }
}

pub fn list_json() -> Result<Option<String>, NftError> {
    match run(&["-j", "list", "table", "inet", crate::ruleset::TABLE], None) {
        Ok(s) => Ok(Some(s)),
        Err(NftError::Failed(e)) if e.contains("No such file or directory") => Ok(None),
        Err(e) => Err(e),
    }
}

/// A transaction that puts rfw's tables back exactly as they are now (the rollback target):
/// the current `table inet rustino` and the old `table ip rustino`, or nothing if absent.
pub fn snapshot() -> Result<String, NftError> {
    let mut s = String::from("# rfw rollback snapshot\n");
    s.push_str(REMOVE_TABLES);
    for fam in ["inet", "ip"] {
        if let Some(t) = list(fam)? {
            s.push_str(&t);
            s.push('\n');
        }
    }
    Ok(s)
}

/// Remove rfw's tables (`rfw stop`).
pub fn remove() -> Result<(), NftError> {
    apply(REMOVE_TABLES)
}
