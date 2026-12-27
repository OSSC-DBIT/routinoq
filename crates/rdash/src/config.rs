//! /etc/rustino/rdash.toml: where rdash listens, who may connect, and which files it reads. A
//! missing file means the defaults (the example).

use serde::Deserialize;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

pub const DEFAULT_PATH: &str = "/etc/rustino/rdash.toml";
pub const EXAMPLE: &str = include_str!("../rdash.toml.example");

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub listen: SocketAddr,
    pub allow: Vec<Net>,
    /// Host names accepted besides IP addresses (DNS rebinding always uses a name).
    pub hosts: Vec<String>,
    pub max_connections: usize,
    pub status: Paths,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Paths {
    pub apd: PathBuf,
    pub routerd: PathBuf,
    pub wand: PathBuf,
    pub wgd: PathBuf,
    pub alertd: PathBuf,
    pub sqmd: PathBuf,
    pub proc_root: PathBuf,
    pub sys_root: PathBuf,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            listen: SocketAddr::from(([0, 0, 0, 0], 8088)),
            allow: vec![Net { addr: Ipv4Addr::new(10, 55, 0, 1), bits: 32 }],
            hosts: Vec::new(),
            max_connections: 24,
            status: Paths::default(),
        }
    }
}

impl Default for Paths {
    fn default() -> Self {
        let run = |p: &str| PathBuf::from("/run").join(p);
        Paths {
            apd: run("apd/status.json"),
            routerd: run("routerd/status.json"),
            wand: run("wand/state.json"),
            wgd: run("wgd/status.json"),
            alertd: run("alertd/status.json"),
            sqmd: run("sqmd/status.json"),
            proc_root: "/proc".into(),
            sys_root: "/sys".into(),
        }
    }
}

/// An IPv4 address or network ("10.55.0.1", "10.55.0.0/24").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(try_from = "String")]
pub struct Net {
    addr: Ipv4Addr,
    bits: u8,
}

impl TryFrom<String> for Net {
    type Error = String;
    fn try_from(s: String) -> Result<Net, String> {
        let bad = || format!("'{s}' is not an IPv4 address or network");
        let (a, b) = s.split_once('/').unwrap_or((&s, "32"));
        let addr: Ipv4Addr = a.trim().parse().map_err(|_| bad())?;
        let bits: u8 = b.trim().parse().ok().filter(|b| *b <= 32).ok_or_else(bad)?;
        Ok(Net { addr, bits })
    }
}

impl Net {
    pub fn contains(&self, ip: IpAddr) -> bool {
        let ip = match ip {
            IpAddr::V4(a) => a,
            IpAddr::V6(a) => match a.to_ipv4_mapped() {
                Some(a) => a,
                None => return false,
            },
        };
        let mask = u32::MAX.checked_shl(32 - u32::from(self.bits)).unwrap_or(0);
        (u32::from(ip) & mask) == (u32::from(self.addr) & mask)
    }
}

impl std::fmt::Display for Net {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.addr, self.bits)
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        match std::fs::read_to_string(path) {
            Ok(t) => Config::parse(&t).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && path == Path::new(DEFAULT_PATH) => Ok(Config::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        let c: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        if c.allow.is_empty() {
            return Err("allow is empty: nobody could open the dashboard".into());
        }
        if !(2..=256).contains(&c.max_connections) {
            return Err("max_connections must be 2 to 256".into());
        }
        Ok(c)
    }

    pub fn allowed(&self, ip: IpAddr) -> bool {
        self.allow.iter().any(|n| n.contains(ip))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_is_the_default() {
        assert_eq!(format!("{:?}", Config::parse(EXAMPLE).unwrap()), format!("{:?}", Config::default()));
        assert_eq!(format!("{:?}", Config::parse("").unwrap()), format!("{:?}", Config::default()));
    }

    #[test]
    fn networks() {
        let n = |s: &str| Net::try_from(s.to_string());
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(n("10.55.0.1").unwrap().contains(ip("10.55.0.1")));
        assert!(!n("10.55.0.1").unwrap().contains(ip("10.55.0.2")));
        assert!(n("10.55.0.1").unwrap().contains(ip("::ffff:10.55.0.1")));
        assert!(!n("0.0.0.0/0").unwrap().contains(ip("fe80::1")));
        assert!(n("10.55.0.9/24").unwrap().contains(ip("10.55.0.200")));
        assert!(!n("10.55.0.0/24").unwrap().contains(ip("10.55.1.1")));
        assert!(n("0.0.0.0/0").unwrap().contains(ip("8.8.8.8")));
        for bad in ["", "10.55.0", "10.55.0.1/33", "10.55.0.1/x", "fe80::1", "server"] {
            assert!(n(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn refuses_mistakes() {
        assert!(Config::parse("allow = []").is_err());
        assert!(Config::parse("max_connections = 0").is_err());
        assert!(Config::parse("alow = [\"10.55.0.1\"]").is_err());
        assert!(Config::load(Path::new("/nonexistent/rdash.toml")).is_err());
    }
}
