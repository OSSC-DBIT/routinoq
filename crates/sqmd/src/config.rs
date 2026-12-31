//! /etc/rustino/sqm.toml: whether to shape, the two rates, and cake's options. Validated strictly
//! (unknown keys are errors), so a typo from the web page or a hand edit never shapes silently wrong.

use crate::auto::Bounds;
use nl80211::route::{name_matches, valid_pattern};
use serde::Deserialize;
use std::net::Ipv4Addr;
use std::path::Path;

pub const DEFAULT_PATH: &str = "/etc/rustino/sqm.toml";
/// 90 % of the measured internet speed through the server link (85 Mbit/s down, 250 Mbit/s up).
pub const DEFAULT_DOWNLOAD_KBIT: u64 = 76_500;
pub const DEFAULT_UPLOAD_KBIT: u64 = 225_000;
pub const MIN_KBIT: u64 = 64;
pub const MAX_KBIT: u64 = 10_000_000;
/// `auto` without a highest rate: about what the router's Wi-Fi carries (one 5 GHz stream).
pub const DEFAULT_AUTO_MAX_KBIT: u64 = 250_000;
/// The lowest automatic rate when none is set (or a quarter of a rate under 4 Mbit/s): the same router
/// also runs on a home line with 3 Mbit/s of uploads.
pub const DEFAULT_AUTO_MIN_KBIT: u64 = 1000;
pub const DEFAULT_AUTO_DELAY_MS: u32 = 30;
/// Who gets the pings: wand's two, and a third so that one that is down decides nothing.
pub const DEFAULT_AUTO_PING: [Ipv4Addr; 3] = [Ipv4Addr::new(1, 1, 1, 1), Ipv4Addr::new(9, 9, 9, 9), Ipv4Addr::new(8, 8, 8, 8)];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    enabled: Option<bool>,
    wan_interfaces: Option<Vec<String>>,
    download_kbit: Option<u64>,
    upload_kbit: Option<u64>,
    qdisc: Option<String>,
    diffserv: Option<String>,
    nat: Option<bool>,
    per_host_fairness: Option<bool>,
    wash: Option<bool>,
    ack_filter: Option<String>,
    linklayer: Option<String>,
    overhead: Option<i32>,
    mpu: Option<u32>,
    rtt_ms: Option<u32>,
    ifb: Option<String>,
    auto: Option<bool>,
    download_min_kbit: Option<u64>,
    download_max_kbit: Option<u64>,
    upload_min_kbit: Option<u64>,
    upload_max_kbit: Option<u64>,
    auto_delay_ms: Option<u32>,
    auto_ping: Option<Vec<Ipv4Addr>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Qdisc {
    /// cake, or htb + fq_codel when the kernel has no sch_cake
    Cake,
    /// always htb + fq_codel (the fallback)
    FqCodel,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Diffserv {
    Besteffort,
    Diffserv3,
    Diffserv4,
    Diffserv8,
    Precedence,
}

impl Diffserv {
    /// CAKE_DIFFSERV_* in include/uapi/linux/pkt_sched.h
    pub fn cake_mode(self) -> u32 {
        match self {
            Diffserv::Diffserv3 => 0,
            Diffserv::Diffserv4 => 1,
            Diffserv::Diffserv8 => 2,
            Diffserv::Besteffort => 3,
            Diffserv::Precedence => 4,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Diffserv::Besteffort => "besteffort",
            Diffserv::Diffserv3 => "diffserv3",
            Diffserv::Diffserv4 => "diffserv4",
            Diffserv::Diffserv8 => "diffserv8",
            Diffserv::Precedence => "precedence",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AckFilter {
    Off,
    On,
    Aggressive,
}

impl AckFilter {
    /// CAKE_ACK_* in pkt_sched.h
    pub fn cake_mode(self) -> u32 {
        match self {
            AckFilter::Off => 0,
            AckFilter::On => 1,
            AckFilter::Aggressive => 2,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            AckFilter::Off => "off",
            AckFilter::On => "on",
            AckFilter::Aggressive => "aggressive",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkLayer {
    /// no compensation (cake "raw") unless `overhead` is set
    None,
    /// cake's "ethernet" keyword: overhead 38 (preamble, gap, FCS), mpu 84
    Ethernet,
    Atm,
    Ptm,
}

impl LinkLayer {
    pub fn name(self) -> &'static str {
        match self {
            LinkLayer::None => "none",
            LinkLayer::Ethernet => "ethernet",
            LinkLayer::Atm => "atm",
            LinkLayer::Ptm => "ptm",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    pub enabled: bool,
    pub wan_interfaces: Vec<String>,
    /// 0 = do not shape downloads (no ifb)
    pub download_kbit: u64,
    /// 0 = do not shape uploads
    pub upload_kbit: u64,
    pub qdisc: Qdisc,
    pub diffserv: Diffserv,
    pub nat: bool,
    /// dual-srchost on upload, dual-dsthost on download (fair per LAN host); false = triple-isolate
    pub per_host_fairness: bool,
    /// clear DSCP marks on download after cake has used them
    pub wash: bool,
    /// upload only
    pub ack_filter: AckFilter,
    pub linklayer: LinkLayer,
    /// effective per-packet overhead in bytes; None = raw (no compensation)
    pub overhead: Option<i32>,
    pub mpu: u32,
    pub rtt_ms: u32,
    pub ifb: String,
    /// adjust the rates to the line while running (auto.rs)
    pub auto: bool,
    /// what `auto` may do with each direction; None = that direction is not shaped
    pub download_auto: Option<Bounds>,
    pub upload_auto: Option<Bounds>,
    pub auto_delay_ms: u32,
    pub auto_ping: Vec<Ipv4Addr>,
}

pub fn valid_ifname(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 15
        && s != "."
        && s != ".."
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

fn rate(name: &str, v: u64) -> Result<u64, String> {
    if v != 0 && !(MIN_KBIT..=MAX_KBIT).contains(&v) {
        return Err(format!("{name} {v}: use 0 (do not shape) or {MIN_KBIT} to {MAX_KBIT} kbit/s"));
    }
    Ok(v)
}

/// The range `auto` stays in. Without settings: a quarter of the configured rate, up to what the
/// Wi-Fi carries (or the configured rate, if that is more). A configured rate outside the range is
/// moved into it: it is only where `auto` starts.
fn bounds(dir: &str, kbit: u64, min: Option<u64>, max: Option<u64>) -> Result<Option<Bounds>, String> {
    for (what, v) in [("min", min), ("max", max)] {
        if let Some(v) = v {
            if !(MIN_KBIT..=MAX_KBIT).contains(&v) {
                return Err(format!("{dir}_{what}_kbit {v}: use {MIN_KBIT} to {MAX_KBIT} kbit/s"));
            }
        }
    }
    if let (Some(lo), Some(hi)) = (min, max) {
        if lo > hi {
            return Err(format!("{dir}_min_kbit {lo} is more than {dir}_max_kbit {hi}"));
        }
    }
    if kbit == 0 {
        return Ok(None);
    }
    let max_kbit = max.unwrap_or(kbit.max(DEFAULT_AUTO_MAX_KBIT).max(min.unwrap_or(0)));
    let min_kbit = min.unwrap_or((kbit / 4).clamp(MIN_KBIT, DEFAULT_AUTO_MIN_KBIT).min(max_kbit));
    Ok(Some(Bounds { start: kbit.clamp(min_kbit, max_kbit), min: min_kbit, max: max_kbit }))
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let raw: Raw = toml::from_str(text).map_err(|e| e.to_string())?;
        let wan_interfaces = raw.wan_interfaces.unwrap_or_else(|| vec!["usb0".into(), "enx*".into()]);
        if wan_interfaces.is_empty() {
            return Err("wan_interfaces must not be empty".into());
        }
        for p in &wan_interfaces {
            if !valid_pattern(p) {
                return Err(format!("wan_interfaces: {p:?} is not an interface name or NAME* pattern"));
            }
        }
        let download_kbit = rate("download_kbit", raw.download_kbit.unwrap_or(DEFAULT_DOWNLOAD_KBIT))?;
        let upload_kbit = rate("upload_kbit", raw.upload_kbit.unwrap_or(DEFAULT_UPLOAD_KBIT))?;
        let enabled = raw.enabled.unwrap_or(false);
        if enabled && download_kbit == 0 && upload_kbit == 0 {
            return Err("enabled, but download_kbit and upload_kbit are both 0: nothing to shape".into());
        }
        let qdisc = match raw.qdisc.as_deref().unwrap_or("cake") {
            "cake" => Qdisc::Cake,
            "fq_codel" => Qdisc::FqCodel,
            q => return Err(format!("qdisc {q:?}: use \"cake\" (falls back by itself) or \"fq_codel\"")),
        };
        let diffserv = match raw.diffserv.as_deref().unwrap_or("diffserv4") {
            "besteffort" => Diffserv::Besteffort,
            "diffserv3" => Diffserv::Diffserv3,
            "diffserv4" => Diffserv::Diffserv4,
            "diffserv8" => Diffserv::Diffserv8,
            "precedence" => Diffserv::Precedence,
            d => return Err(format!("diffserv {d:?}: use besteffort, diffserv3, diffserv4, diffserv8 or precedence")),
        };
        let ack_filter = match raw.ack_filter.as_deref().unwrap_or("off") {
            "off" => AckFilter::Off,
            "on" => AckFilter::On,
            "aggressive" => AckFilter::Aggressive,
            a => return Err(format!("ack_filter {a:?}: use off, on or aggressive")),
        };
        let linklayer = match raw.linklayer.as_deref().unwrap_or("ethernet") {
            "none" => LinkLayer::None,
            "ethernet" => LinkLayer::Ethernet,
            "atm" => LinkLayer::Atm,
            "ptm" => LinkLayer::Ptm,
            l => return Err(format!("linklayer {l:?}: use none, ethernet, atm or ptm")),
        };
        if let Some(o) = raw.overhead {
            if !(-64..=256).contains(&o) {
                return Err(format!("overhead {o}: use -64 to 256 bytes"));
            }
        }
        if let Some(m) = raw.mpu {
            if m > 256 {
                return Err(format!("mpu {m}: use 0 to 256 bytes"));
            }
        }
        let (overhead, mpu) = match linklayer {
            LinkLayer::None => (raw.overhead, raw.mpu.unwrap_or(0)),
            LinkLayer::Ethernet => (Some(raw.overhead.unwrap_or(38)), raw.mpu.unwrap_or(84)),
            LinkLayer::Atm | LinkLayer::Ptm => (Some(raw.overhead.unwrap_or(0)), raw.mpu.unwrap_or(0)),
        };
        let rtt_ms = raw.rtt_ms.unwrap_or(100);
        if !(1..=1000).contains(&rtt_ms) {
            return Err(format!("rtt_ms {rtt_ms}: use 1 to 1000 (100 is cake's default, \"internet\")"));
        }
        let ifb = raw.ifb.unwrap_or_else(|| "ifb4wan".into());
        if !valid_ifname(&ifb) {
            return Err(format!("ifb {ifb:?}: not a valid interface name (at most 15 characters)"));
        }
        if wan_interfaces.iter().any(|p| name_matches(p, &ifb)) {
            return Err(format!("ifb {ifb:?} matches wan_interfaces: it would be taken for the WAN"));
        }
        let download_auto = bounds("download", download_kbit, raw.download_min_kbit, raw.download_max_kbit)?;
        let upload_auto = bounds("upload", upload_kbit, raw.upload_min_kbit, raw.upload_max_kbit)?;
        let auto_delay_ms = raw.auto_delay_ms.unwrap_or(DEFAULT_AUTO_DELAY_MS);
        if !(5..=500).contains(&auto_delay_ms) {
            return Err(format!("auto_delay_ms {auto_delay_ms}: use 5 to 500"));
        }
        let auto_ping = raw.auto_ping.unwrap_or_else(|| DEFAULT_AUTO_PING.to_vec());
        if auto_ping.is_empty() || auto_ping.len() > 8 {
            return Err("auto_ping: 1 to 8 addresses".into());
        }
        for (i, a) in auto_ping.iter().enumerate() {
            if a.is_unspecified() || a.is_multicast() || a.is_broadcast() || a.is_loopback() {
                return Err(format!("auto_ping: {a} is not the address of a host on the internet"));
            }
            if auto_ping[..i].contains(a) {
                return Err(format!("auto_ping: {a} is there twice"));
            }
        }
        Ok(Config {
            enabled,
            wan_interfaces,
            download_kbit,
            upload_kbit,
            qdisc,
            diffserv,
            nat: raw.nat.unwrap_or(true),
            per_host_fairness: raw.per_host_fairness.unwrap_or(true),
            wash: raw.wash.unwrap_or(true),
            ack_filter,
            linklayer,
            overhead,
            mpu,
            rtt_ms,
            ifb,
            auto: raw.auto.unwrap_or(false),
            download_auto,
            upload_auto,
            auto_delay_ms,
            auto_ping,
        })
    }

    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// What the shaper makes of an interface's counters: without the Ethernet header, with the overhead
    /// and minimum size it adds to every packet. The ACKs of a download fill a rate that the interface's
    /// own bytes show as only 70 % used (2026-12-31).
    pub fn shaped_bytes(&self, bytes: u64, packets: u64) -> u64 {
        let Some(overhead) = self.overhead else { return bytes };
        let more = i128::from(packets) * i128::from(overhead - 14);
        ((i128::from(bytes) + more).max(0) as u64).max(packets.saturating_mul(u64::from(self.mpu)))
    }

    pub fn summary(&self) -> String {
        if !self.enabled {
            return format!("disabled (download {} kbit/s, upload {} kbit/s when enabled)", self.download_kbit, self.upload_kbit);
        }
        let dir = |k: u64, a: Option<Bounds>| match a {
            None => "not shaped".to_string(),
            Some(b) if self.auto => format!("automatic from {} kbit/s ({} to {})", b.start, b.min, b.max),
            Some(_) => format!("{k} kbit/s"),
        };
        format!(
            "download {}, upload {}, {} {}{}{}, linklayer {}{}, wan {}",
            dir(self.download_kbit, self.download_auto),
            dir(self.upload_kbit, self.upload_auto),
            if self.qdisc == Qdisc::Cake { "cake" } else { "htb+fq_codel" },
            self.diffserv.name(),
            if self.nat { " nat" } else { "" },
            if self.wash { " wash" } else { "" },
            self.linklayer.name(),
            match self.overhead {
                Some(o) => format!(" overhead {o} mpu {}", self.mpu),
                None => " raw".into(),
            },
            self.wan_interfaces.join(",")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults() {
        let c = Config::parse("").unwrap();
        assert!(!c.enabled, "off until the user turns it on");
        assert_eq!(c.wan_interfaces, vec!["usb0", "enx*"]);
        assert_eq!((c.download_kbit, c.upload_kbit), (76_500, 225_000));
        assert_eq!(c.qdisc, Qdisc::Cake);
        assert_eq!(c.diffserv, Diffserv::Diffserv4);
        assert!(c.nat && c.per_host_fairness && c.wash);
        assert_eq!(c.ack_filter, AckFilter::Off);
        assert_eq!((c.linklayer, c.overhead, c.mpu), (LinkLayer::Ethernet, Some(38), 84));
        assert_eq!((c.rtt_ms, c.ifb.as_str()), (100, "ifb4wan"));
        assert!(!c.auto, "fixed rates until the user turns it on");
    }

    #[test]
    fn auto() {
        // the club's file of 2026-12-15, with only the switch added
        let c = Config::parse("enabled = true\ndownload_kbit = 79000\nupload_kbit = 216000\nauto = true\n").unwrap();
        assert_eq!(c.download_auto, Some(Bounds { start: 79_000, min: 1000, max: 250_000 }));
        assert_eq!(c.upload_auto, Some(Bounds { start: 216_000, min: 1000, max: 250_000 }));
        assert_eq!((c.auto_delay_ms, c.auto_ping.len()), (30, 3));
        assert!(c.summary().starts_with("download automatic from 79000 kbit/s (1000 to 250000), upload automatic"), "{}", c.summary());
        // without the switch nothing changes, whatever else is there
        let off = Config::parse("enabled = true\ndownload_kbit = 79000\nupload_kbit = 0\ndownload_min_kbit = 50000\n").unwrap();
        assert!(!off.auto && off.summary().starts_with("download 79000 kbit/s, upload not shaped"), "{}", off.summary());
        // the configured rate is only the start, so it moves into the range; 0 stays "not shaped"
        let c = Config::parse("auto = true\ndownload_kbit = 79000\ndownload_min_kbit = 100000\ndownload_max_kbit = 200000\nupload_kbit = 0\nupload_max_kbit = 9000\n").unwrap();
        assert_eq!((c.download_auto, c.upload_auto), (Some(Bounds { start: 100_000, min: 100_000, max: 200_000 }), None));
        // one end only, on either side of the other one's default
        let c = Config::parse("download_kbit = 79000\ndownload_min_kbit = 400000\nupload_kbit = 79000\nupload_max_kbit = 500\n").unwrap();
        assert_eq!(c.download_auto, Some(Bounds { start: 400_000, min: 400_000, max: 400_000 }));
        assert_eq!(c.upload_auto, Some(Bounds { start: 500, min: 500, max: 500 }));
    }

    #[test]
    fn bytes_as_the_shaper_counts_them() {
        let c = Config::parse("").unwrap();
        assert_eq!(c.shaped_bytes(66_000, 1000), 90_000, "ACKs: 52 bytes of IP and 38 of overhead");
        assert_eq!(c.shaped_bytes(42_000, 1000), 84_000, "never less than the minimum size");
        assert_eq!(c.shaped_bytes(1_514_000, 1000), 1_538_000);
        assert_eq!(Config::parse("linklayer = \"none\"\n").unwrap().shaped_bytes(66_000, 1000), 66_000);
        assert_eq!(Config::parse("overhead = -20\nmpu = 0\n").unwrap().shaped_bytes(10, 10), 0);
    }

    #[test]
    fn the_shipped_example_is_valid() {
        let c = Config::parse(include_str!("../sqm.toml.example")).unwrap();
        assert!(!c.enabled);
        assert_eq!(c, Config::parse("").unwrap(), "the example spells out the defaults");
    }

    #[test]
    fn options() {
        let c = Config::parse(
            "enabled = true\ndownload_kbit = 0\nupload_kbit = 9000\nqdisc = \"fq_codel\"\ndiffserv = \"besteffort\"\n\
             nat = false\nper_host_fairness = false\nwash = false\nack_filter = \"aggressive\"\nlinklayer = \"none\"\n\
             rtt_ms = 20\nifb = \"sqmifb\"\nwan_interfaces = [\"eth1\"]\n",
        )
        .unwrap();
        assert!(c.enabled);
        assert_eq!((c.download_kbit, c.upload_kbit, c.qdisc), (0, 9000, Qdisc::FqCodel));
        assert_eq!((c.diffserv.cake_mode(), c.ack_filter.cake_mode()), (3, 2));
        assert_eq!((c.overhead, c.mpu), (None, 0), "linklayer none = raw");
        let o = Config::parse("linklayer = \"none\"\noverhead = -4\n").unwrap();
        assert_eq!(o.overhead, Some(-4));
        let atm = Config::parse("linklayer = \"atm\"\noverhead = 44\nmpu = 0\n").unwrap();
        assert_eq!((atm.linklayer, atm.overhead), (LinkLayer::Atm, Some(44)));
        let eth = Config::parse("overhead = 42\n").unwrap();
        assert_eq!((eth.overhead, eth.mpu), (Some(42), 84));
        assert!(c.summary().contains("download not shaped"));
        assert!(Config::parse("").unwrap().summary().starts_with("disabled"));
    }

    #[test]
    fn rejects_bad_configs() {
        for (bad, why) in [
            ("enabled = true\ndownload_kbit = 0\nupload_kbit = 0\n", "nothing to shape"),
            ("upload_kbit = 10\n", "too slow"),
            ("download_kbit = 20000000\n", "too fast"),
            ("qdisc = \"sfq\"\n", "unknown qdisc"),
            ("diffserv = \"diffserv5\"\n", "unknown diffserv"),
            ("ack_filter = \"yes\"\n", "unknown ack filter"),
            ("linklayer = \"docsis\"\n", "unknown linklayer"),
            ("overhead = 300\n", "overhead"),
            ("overhead = -65\n", "negative overhead"),
            ("mpu = 1000\n", "mpu"),
            ("rtt_ms = 0\n", "rtt"),
            ("ifb = \"this-name-is-too-long\"\n", "ifb name"),
            ("ifb = \"enx0\"\n", "ifb would match the WAN"),
            ("wan_interfaces = []\n", "no WAN"),
            ("wan_interfaces = [\"a/b\"]\n", "bad pattern"),
            ("download = 5\n", "unknown key"),
            ("auto = 1\n", "type"),
            ("download_min_kbit = 0\n", "0 is not a lowest rate"),
            ("upload_max_kbit = 20000000\n", "too fast"),
            ("download_min_kbit = 9000\ndownload_max_kbit = 8000\n", "min over max"),
            ("auto_delay_ms = 4\n", "delay"),
            ("auto_ping = []\n", "nobody to ping"),
            ("auto_ping = [\"one.one.one.one\"]\n", "a name"),
            ("auto_ping = [\"127.0.0.1\"]\n", "loopback"),
            ("auto_ping = [\"1.1.1.1\", \"1.1.1.1\"]\n", "twice"),
            ("enabled = \"yes\"\n", "type"),
        ] {
            assert!(Config::parse(bad).is_err(), "{why}: {bad:?}");
        }
    }
}
