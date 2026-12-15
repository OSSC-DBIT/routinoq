//! wgd: a WireGuard VPN server for the UNO Q router, in user space (the board's kernel has no
//! wireguard module). boringtun provides the protocol; wgd provides the device: a TUN interface,
//! one UDP socket, peer routing by allowed IPs, the config file, client configs and status.
//!
//!   wgd [--config PATH]               run (default /etc/rustino/wireguard.toml; Linux)
//!   wgd --check-config PATH           validate the config (and the key files, if readable)
//!   wgd genkey | pubkey | genpsk      like wg(8)
//!   wgd genkey --file PATH [--force]  a new private key into PATH (0600), prints its public key
//!   wgd client-cleanup                remove the VPN client's routes (kill switch included; Linux)
//!   wgd peer add NAME [--ip A] [--endpoint HOST:PORT] [--lan-only] [--psk] [--qr] [--config P]
//!   wgd peer list [--config P]        wgd peer remove NAME [--config P]
//!   wgd status [--json]

// On non-Linux hosts only the tools and the tests use the device core; the daemon that drives it
// is Linux only, so unused-code lints would be noise there.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod allowed;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod client;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod config;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod core;
mod keys;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod log;
mod peerctl;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod rtmsg;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod status;

#[cfg(target_os = "linux")]
mod linux;

use config::Config;
use keys::Key;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: wgd [--config PATH]                     run the VPN (Linux, needs CAP_NET_ADMIN)
       wgd --check-config PATH                 validate a config
       wgd genkey | wgd pubkey | wgd genpsk    keys, like wg(8) (pubkey reads a private key on stdin)
       wgd genkey --file PATH [--force]        write a new private key (0600) and print its public key
       wgd client-cleanup                      remove the VPN client's routes, kill switch included
       wgd peer add NAME [--ip 10.44.0.N] [--endpoint HOST:PORT] [--lan-only] [--psk] [--qr] [--config PATH]
       wgd peer list [--config PATH]
       wgd peer remove NAME [--config PATH]
       wgd status [--json]
       wgd --version";

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(2)
}

fn fail(msg: impl std::fmt::Display) -> ExitCode {
    eprintln!("wgd: {msg}");
    ExitCode::FAILURE
}

/// Split `--config PATH` out of an argument list.
fn take_config(args: &mut Vec<String>) -> Result<PathBuf, ExitCode> {
    match args.iter().position(|a| a == "--config") {
        Some(i) if i + 1 < args.len() => {
            let p = PathBuf::from(args.remove(i + 1));
            args.remove(i);
            Ok(p)
        }
        Some(_) => Err(usage()),
        None => Ok(PathBuf::from(config::DEFAULT_PATH)),
    }
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--version") => {
            println!("wgd {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        Some("genkey") if args.len() == 1 => match Key::generate_private() {
            Ok(k) => {
                println!("{}", k.to_base64());
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        Some("genkey") if args.len() >= 3 && args[1] == "--file" => {
            let force = match &args[3..] {
                [] => false,
                [f] if f == "--force" => true,
                _ => return usage(),
            };
            match write_new_key(Path::new(&args[2]), force) {
                Ok(public) => {
                    println!("{}", public.to_base64());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        Some("client-cleanup") if args.len() == 1 => client_cleanup(),
        Some("genpsk") if args.len() == 1 => match Key::generate_psk() {
            Ok(k) => {
                println!("{}", k.to_base64());
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        Some("pubkey") if args.len() == 1 => {
            let mut s = String::new();
            if let Err(e) = std::io::stdin().take(1024).read_to_string(&mut s) {
                return fail(e);
            }
            match Key::parse(&s) {
                Ok(k) => {
                    println!("{}", k.public().to_base64());
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        Some("--check-config") if args.len() == 2 => check_config(Path::new(&args[1])),
        Some("status") => {
            let json = match &args[1..] {
                [] => false,
                [f] if f == "--json" => true,
                _ => return usage(),
            };
            let path = status::path();
            if json {
                return match std::fs::read_to_string(&path) {
                    Ok(t) => {
                        print!("{t}");
                        ExitCode::SUCCESS
                    }
                    Err(e) => fail(format!("{}: {e} (is wgd running?)", path.display())),
                };
            }
            match status::read(&path) {
                Ok(s) => {
                    print!("{}", status::render(&s));
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        Some("peer") => {
            args.remove(0);
            let path = match take_config(&mut args) {
                Ok(p) => p,
                Err(c) => return c,
            };
            peer(&path, args)
        }
        _ => {
            let path = match take_config(&mut args) {
                Ok(p) => p,
                Err(c) => return c,
            };
            if !args.is_empty() {
                return usage();
            }
            run(&path)
        }
    }
}

/// A new private key in `path` (0600, written to a temporary file and renamed: never a partial
/// key); refuses to replace an existing key unless `force`. Returns the public key.
fn write_new_key(path: &Path, force: bool) -> Result<Key, String> {
    use std::io::Write;
    if path.exists() && !force {
        return Err(format!("{} exists; add --force to replace it (the server then needs the new public key)", path.display()));
    }
    let key = Key::generate_private().map_err(|e| e.to_string())?;
    let tmp = path.with_extension("key.new");
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    let mut f = o.open(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.write_all(format!("{}\n", key.to_base64()).as_bytes()).map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.sync_all().map_err(|e| format!("{}: {e}", tmp.display()))?;
    drop(f);
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(key.public())
}

#[cfg(target_os = "linux")]
fn client_cleanup() -> ExitCode {
    match linux::client::cleanup_all() {
        Ok(n) => {
            println!("removed {n} VPN client route(s)");
            ExitCode::SUCCESS
        }
        Err(e) => fail(e),
    }
}

#[cfg(not(target_os = "linux"))]
fn client_cleanup() -> ExitCode {
    fail("Linux only")
}

fn check_config(path: &Path) -> ExitCode {
    let cfg = match Config::load(path) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    println!("ok: {}", cfg.summary());
    let key_path = cfg.private_key_path();
    match config::read_secret_key(&key_path) {
        Ok(k) => println!("private key {}: ok, public key {}", key_path.display(), k.public().to_base64()),
        Err(e) if e.contains("Permission denied") => println!("private key {}: not readable as this user (checked at start)", key_path.display()),
        Err(e) => return fail(format!("private key: {e}")),
    }
    for p in &cfg.peers {
        if let Some(f) = &p.preshared_key_file {
            if let Err(e) = config::read_secret_key(f) {
                if !e.contains("Permission denied") {
                    return fail(format!("peer {}: {e}", p.name));
                }
            }
        }
    }
    if let Some(c) = cfg.client.as_ref().filter(|c| c.enabled) {
        match config::read_secret_key(&c.private_key_file) {
            Ok(k) => println!("client private key {}: ok, public key {}", c.private_key_file.display(), k.public().to_base64()),
            Err(e) if e.contains("Permission denied") => println!("client private key {}: not readable as this user (checked at start)", c.private_key_file.display()),
            Err(e) => return fail(format!("client private key: {e}")),
        }
        if let Some(f) = &c.preshared_key_file {
            if let Err(e) = config::read_secret_key(f) {
                if !e.contains("Permission denied") {
                    return fail(format!("client preshared key: {e}"));
                }
            }
        }
    }
    ExitCode::SUCCESS
}

fn peer(path: &Path, mut args: Vec<String>) -> ExitCode {
    match args.first().map(String::as_str) {
        Some("list") if args.len() == 1 => {
            let cfg = match Config::load(path) {
                Ok(c) => c,
                Err(e) => return fail(e),
            };
            let st = status::read(&status::path()).ok();
            print!("{}", peerctl::list(&cfg, st.as_ref()));
            ExitCode::SUCCESS
        }
        Some("remove") if args.len() == 2 => match peerctl::remove(path, &args[1]) {
            Ok(_) => {
                println!("removed peer {}; apply with: sudo systemctl reload wgd", args[1]);
                ExitCode::SUCCESS
            }
            Err(e) => fail(e),
        },
        Some("add") if args.len() >= 2 => {
            args.remove(0);
            let name = args.remove(0);
            let mut opt = peerctl::AddOptions { name, ip: None, endpoint: None, lan_only: false, psk: false };
            let mut qr = false;
            let mut it = args.into_iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--ip" => match it.next().and_then(|v| v.parse().ok()) {
                        Some(ip) => opt.ip = Some(ip),
                        None => return usage(),
                    },
                    "--endpoint" => match it.next() {
                        Some(v) => opt.endpoint = Some(v),
                        None => return usage(),
                    },
                    "--lan-only" => opt.lan_only = true,
                    "--psk" => opt.psk = true,
                    "--qr" => qr = true,
                    _ => return usage(),
                }
            }
            let cfg = match Config::load(path) {
                Ok(c) => c,
                Err(e) => return fail(e),
            };
            let server = match peerctl::server_public_key(&cfg) {
                Ok(k) => k,
                Err(e) => return fail(format!("server public key: {e}")),
            };
            match peerctl::add(path, &server, &opt) {
                Ok(added) => {
                    for w in &added.warnings {
                        eprintln!("wgd: warning: {w}");
                    }
                    if let Some(f) = &added.psk_file {
                        eprintln!("preshared key stored in {} (0600)", f.display());
                    }
                    eprintln!(
                        "added peer {} at {}; apply with: sudo systemctl reload wgd\n\
                         client config below (its private key is not stored on the router):\n",
                        opt.name, added.ip
                    );
                    print!("{}", added.client_config);
                    if qr {
                        match peerctl::qr(&added.client_config) {
                            Ok(q) => println!("\n{q}"),
                            Err(e) => return fail(e),
                        }
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => fail(e),
            }
        }
        _ => usage(),
    }
}

#[cfg(target_os = "linux")]
fn run(path: &Path) -> ExitCode {
    match Config::load(path) {
        Ok(cfg) => linux::daemon::run(cfg, path),
        Err(e) => {
            error!("config: {e}");
            ExitCode::from(2)
        }
    }
}

#[cfg(not(target_os = "linux"))]
fn run(_path: &Path) -> ExitCode {
    fail("the VPN itself runs on Linux only (TUN + rtnetlink); this build is for the tools and tests")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn genkey_file_is_0600_and_never_silently_replaced() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("wgd-genkey-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("wgc.key");
        let public = write_new_key(&f, false).unwrap();
        assert_eq!(std::fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
        let k = config::read_secret_key(&f).unwrap();
        assert_eq!(k.public(), public);
        assert!(write_new_key(&f, false).unwrap_err().contains("--force"));
        let again = write_new_key(&f, true).unwrap();
        assert_ne!(again, public, "a new key");
        assert_eq!(config::read_secret_key(&f).unwrap().public(), again);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
