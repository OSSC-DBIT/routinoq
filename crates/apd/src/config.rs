//! /etc/rustino/ap.toml and the Wi-Fi passphrase file.

use serde::Deserialize;
use std::fmt;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

pub const DEFAULT_PATH: &str = "/etc/rustino/ap.toml";
pub const DEFAULT_PSK_FILE: &str = "/etc/rustino/ap.psk";
pub const CREDENTIAL_NAME: &str = "wifi-psk";
pub const DEFAULT_GUEST_PSK_FILE: &str = "/etc/rustino/ap-guest.psk";
pub const GUEST_CREDENTIAL_NAME: &str = "wifi-guest-psk";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Security {
    /// WPA2-Personal (PSK, CCMP).
    Wpa2,
    /// WPA2/WPA3 transition: PSK and SAE, management frame protection optional.
    Wpa2Wpa3,
}

/// When to scan before choosing a channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanMode {
    /// Skip the scan when the preferred channel is already usable at the full configured width
    /// without beacon hints (a scan could then only reorder equally wide channels by crowding).
    Auto,
    /// Always scan (crowding decides between equally wide channels).
    Always,
}

/// Which AP implementation runs the BSSes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    /// One wpa_supplicant per AP in AP mode (the default, deployed one).
    WpaSupplicant,
    /// apd's own WPA2-PSK AP (crate::native): both BSSes in this process, no wpa_supplicant.
    Native,
}

/// How the native backend moves EAPOL frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EapolTransport {
    /// nl80211's control port when the driver supports it, else a packet socket.
    Auto,
    /// NL80211_CMD_CONTROL_PORT_FRAME only.
    Nl80211,
    /// An AF_PACKET socket bound to ETH_P_PAE on the interface.
    Packet,
}

/// Settings of the native backend (`backend = "native"`); ignored by wpa_supplicant.
#[derive(Debug, Clone, PartialEq)]
pub struct Native {
    /// Fall back to wpa_supplicant when the native AP does not come up (or fails later).
    pub fallback: bool,
    pub eapol_transport: EapolTransport,
    /// Associated + authenticating stations over both BSSes (also capped by the driver's limit).
    pub max_stations: u32,
    /// Idle time before a station is polled and, without an answer, disassociated.
    pub max_inactivity_s: u64,
    /// GTK rekey period; 0 = never.
    pub gtk_rekey_s: u64,
}

/// The optional second, isolated access point for guests (same radio, same channel).
#[derive(Debug, Clone, PartialEq)]
pub struct Guest {
    pub ssid: Vec<u8>,
    pub psk_file: Option<PathBuf>,
    pub interface: String,
    pub ip: Ipv4Addr,
    pub prefix: u8,
    pub security: Security,
    /// MAC of the guest interface; None = derived from the main interface's MAC.
    pub mac: Option<[u8; 6]>,
    /// Ask the kernel to stop station-to-station forwarding inside the guest BSS.
    pub isolate: bool,
    /// The guest network turns off at this time (unix seconds) and stays off: rweb's "guest
    /// Wi-Fi on for N hours". None: no time limit.
    pub until: Option<u64>,
}

/// One `[[schedule]]` entry: the networks it switches off, and when (local time).
#[derive(Debug, Clone, PartialEq)]
pub struct WifiSchedule {
    /// "main": the whole Wi-Fi (both networks stop).
    pub main: bool,
    pub guest: bool,
    /// The off window: from `off` to `on` on the listed days (past midnight when on <= off).
    pub window: rtime::Window,
}

/// At most this many `[[schedule]]` entries.
pub const MAX_SCHEDULES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BandPref {
    G5,
    G2_4,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub interface: String,
    pub country: String,
    pub ssid: Vec<u8>,
    pub psk_file: Option<PathBuf>,
    pub lan_ip: Ipv4Addr,
    pub lan_prefix: u8,
    pub bands: Vec<BandPref>,
    pub channels_5: Vec<u32>,
    pub channels_24: Vec<u32>,
    pub avoid_channels: Vec<u32>,
    pub width_5: u32,
    pub security: Security,
    pub scan: ScanMode,
    pub scan_timeout_ms: u64,
    pub ap_timeout_ms: u64,
    pub interface_timeout_ms: u64,
    pub wpa_supplicant: PathBuf,
    pub runtime_dir: PathBuf,
    pub guest: Option<Guest>,
    pub backend: Backend,
    pub native: Native,
    /// Wi-Fi off windows (`[[schedule]]`); empty: always on, as before.
    pub schedule: Vec<WifiSchedule>,
    /// Rebuild the AP after this long with no station at all (crate::watchdog); 0 = off.
    pub watchdog_empty_s: u64,
    /// Longest wait between rebuilds while the AP stays empty.
    pub watchdog_max_s: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawGuest {
    #[serde(default = "d_true")]
    enabled: bool,
    ssid: String,
    psk_file: Option<PathBuf>,
    #[serde(default = "d_guest_if")]
    interface: String,
    #[serde(default = "d_guest_addr")]
    address: String,
    #[serde(default = "d_security")]
    security: String,
    mac: Option<String>,
    #[serde(default = "d_true")]
    isolate: bool,
    until: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSchedule {
    networks: Vec<String>,
    days: Vec<String>,
    off: String,
    on: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Raw {
    #[serde(default = "d_interface")]
    interface: String,
    country: String,
    ssid: String,
    psk_file: Option<PathBuf>,
    #[serde(default = "d_lan")]
    lan_address: String,
    #[serde(default = "d_bands")]
    bands: Vec<String>,
    #[serde(default = "d_ch5")]
    channels_5: Vec<u32>,
    #[serde(default = "d_ch24")]
    channels_24: Vec<u32>,
    #[serde(default)]
    avoid_channels: Vec<u32>,
    #[serde(default = "d_width")]
    width_5: u32,
    #[serde(default = "d_security")]
    security: String,
    #[serde(default = "d_scan")]
    scan: String,
    #[serde(default = "d_scan_timeout")]
    scan_timeout_ms: u64,
    #[serde(default = "d_ap_timeout")]
    ap_timeout_ms: u64,
    #[serde(default = "d_if_timeout")]
    interface_timeout_ms: u64,
    #[serde(default = "d_wpas")]
    wpa_supplicant: PathBuf,
    #[serde(default = "d_runtime")]
    runtime_dir: PathBuf,
    guest: Option<RawGuest>,
    #[serde(default = "d_backend")]
    backend: String,
    #[serde(default = "d_true")]
    native_fallback: bool,
    #[serde(default = "d_eapol")]
    eapol_transport: String,
    #[serde(default = "d_max_stations")]
    max_stations: u32,
    #[serde(default = "d_max_inactivity")]
    max_inactivity_s: u64,
    #[serde(default = "d_gtk_rekey")]
    gtk_rekey_s: u64,
    #[serde(default)]
    schedule: Vec<RawSchedule>,
    #[serde(default = "d_watchdog_empty")]
    watchdog_empty_s: u64,
    #[serde(default = "d_watchdog_max")]
    watchdog_max_s: u64,
}

fn d_true() -> bool {
    true
}
fn d_guest_if() -> String {
    "wlan0g".into()
}
fn d_guest_addr() -> String {
    "10.43.0.1/24".into()
}
fn d_scan() -> String {
    "auto".into()
}
fn d_interface() -> String {
    "wlan0".into()
}
fn d_lan() -> String {
    "10.42.0.1/24".into()
}
fn d_bands() -> Vec<String> {
    vec!["5".into(), "2.4".into()]
}
fn d_ch5() -> Vec<u32> {
    vec![36, 40, 44, 48, 149, 153, 157, 161, 165]
}
fn d_ch24() -> Vec<u32> {
    vec![1, 6, 11]
}
fn d_width() -> u32 {
    80
}
fn d_security() -> String {
    "wpa2".into()
}
fn d_scan_timeout() -> u64 {
    // the first real run timed out at 4 s scanning every channel; scanning only the candidate
    // channels finishes well inside this, and a timeout falls back to the kernel's cached results
    2500
}
fn d_ap_timeout() -> u64 {
    10000
}
fn d_if_timeout() -> u64 {
    30000
}
fn d_wpas() -> PathBuf {
    "/usr/sbin/wpa_supplicant".into()
}
fn d_backend() -> String {
    "wpa_supplicant".into()
}
fn d_eapol() -> String {
    "auto".into()
}
fn d_max_stations() -> u32 {
    32
}
fn d_max_inactivity() -> u64 {
    300 // hostapd's ap_max_inactivity
}
fn d_watchdog_empty() -> u64 {
    300
}
fn d_watchdog_max() -> u64 {
    14_400
}
fn d_gtk_rekey() -> u64 {
    86_400 // hostapd's wpa_group_rekey
}
fn d_runtime() -> PathBuf {
    std::env::var_os("RUNTIME_DIRECTORY").map_or_else(|| PathBuf::from("/run/apd"), PathBuf::from)
}

/// Non-DFS 5 GHz channels and DFS ones (accepted in the config; DFS ones are never usable for
/// an AP here because they need radar detection, and channel selection skips radar channels).
pub const CHANNELS_5: [u32; 25] = [
    36, 40, 44, 48, 52, 56, 60, 64, 100, 104, 108, 112, 116, 120, 124, 128, 132, 136, 140, 144,
    149, 153, 157, 161, 165,
];

/// guest.until: unix seconds up to 2100-01-01.
pub const MAX_UNTIL: i64 = 4_102_444_800;

pub fn valid_ifname(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 15
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
}

/// "10.42.0.1/24" -> (address, prefix), unicast, /8 to /30.
fn parse_cidr(what: &str, text: &str) -> Result<(Ipv4Addr, u8), String> {
    let (ip, prefix) = text
        .split_once('/')
        .ok_or_else(|| format!("{what} must be like 10.42.0.1/24"))?;
    let addr: Ipv4Addr = ip
        .parse()
        .map_err(|_| format!("{what}: bad address {ip:?}"))?;
    let prefix: u8 = prefix
        .parse()
        .map_err(|_| format!("{what}: bad prefix {prefix:?}"))?;
    if !(8..=30).contains(&prefix) {
        return Err(format!("{what} prefix must be /8 to /30"));
    }
    if addr.is_loopback() || addr.is_multicast() || addr.is_broadcast() || addr.is_unspecified() {
        return Err(format!("{what} {addr} is not a unicast address"));
    }
    Ok((addr, prefix))
}

/// Do two IPv4 subnets overlap?
pub fn overlaps(a: Ipv4Addr, ap: u8, b: Ipv4Addr, bp: u8) -> bool {
    let p = ap.min(bp);
    let mask = if p == 0 { 0 } else { u32::MAX << (32 - p) };
    u32::from(a) & mask == u32::from(b) & mask
}

/// "aa:bb:cc:dd:ee:ff" -> bytes; must be a unicast address.
pub fn parse_mac(text: &str) -> Result<[u8; 6], String> {
    let parts: Vec<&str> = text.split(':').collect();
    let bad = || format!("mac {text:?} must be six hex bytes like 16:b5:cd:e4:19:0b");
    if parts.len() != 6 {
        return Err(bad());
    }
    let mut m = [0u8; 6];
    for (i, p) in parts.iter().enumerate() {
        if p.len() != 2 {
            return Err(bad());
        }
        m[i] = u8::from_str_radix(p, 16).map_err(|_| bad())?;
    }
    if m[0] & 1 != 0 || m == [0; 6] {
        return Err(format!("mac {text:?} must be a unicast, non-zero address"));
    }
    Ok(m)
}

/// The guest interface's MAC from the main one: set the locally-administered bit; if the main
/// address already has it, flip the lowest bit of the last byte instead (always unicast, always
/// different from the main address).
pub fn derive_guest_mac(main: [u8; 6]) -> [u8; 6] {
    let mut m = main;
    if m[0] & 0x02 == 0 {
        m[0] |= 0x02;
    } else {
        m[5] ^= 0x01;
    }
    m[0] &= !0x01;
    m
}

fn parse_security(what: &str, s: &str) -> Result<Security, String> {
    match s {
        "wpa2" => Ok(Security::Wpa2),
        "wpa2-wpa3" => Ok(Security::Wpa2Wpa3),
        other => Err(format!(
            "{what} {other:?} must be \"wpa2\" or \"wpa2-wpa3\""
        )),
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Config, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Config::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        let r: Raw = toml::from_str(text).map_err(|e| e.to_string())?;
        if !valid_ifname(&r.interface) {
            return Err(format!(
                "interface {:?} is not a valid interface name",
                r.interface
            ));
        }
        let country = r.country.to_ascii_uppercase();
        if country.len() != 2 || !country.bytes().all(|c| c.is_ascii_uppercase()) {
            return Err(format!(
                "country {:?} must be a two-letter code such as \"IN\"",
                r.country
            ));
        }
        let ssid = r.ssid.into_bytes();
        if ssid.is_empty() || ssid.len() > 32 {
            return Err(format!("ssid must be 1-32 bytes (is {})", ssid.len()));
        }
        let (lan_ip, lan_prefix) = parse_cidr("lan_address", &r.lan_address)?;
        let mut bands = Vec::new();
        for b in &r.bands {
            let p = match b.as_str() {
                "5" => BandPref::G5,
                "2.4" => BandPref::G2_4,
                other => return Err(format!("bands: {other:?} is not \"5\" or \"2.4\"")),
            };
            if !bands.contains(&p) {
                bands.push(p);
            }
        }
        if bands.is_empty() {
            return Err("bands must list at least one of \"5\", \"2.4\"".into());
        }
        if let Some(c) = r.channels_5.iter().find(|c| !CHANNELS_5.contains(c)) {
            return Err(format!("channels_5: {c} is not a 5 GHz channel"));
        }
        if let Some(c) = r.channels_24.iter().find(|c| !(1..=13).contains(*c)) {
            return Err(format!("channels_24: {c} is not a 2.4 GHz channel (1-13)"));
        }
        if bands.contains(&BandPref::G5) && r.channels_5.is_empty()
            || bands.contains(&BandPref::G2_4) && r.channels_24.is_empty()
        {
            return Err(
                "every band in `bands` needs at least one channel in channels_5/channels_24".into(),
            );
        }
        if ![20, 40, 80].contains(&r.width_5) {
            return Err("width_5 must be 20, 40 or 80".into());
        }
        let security = parse_security("security", &r.security)?;
        let scan = match r.scan.as_str() {
            "auto" => ScanMode::Auto,
            "always" => ScanMode::Always,
            other => return Err(format!("scan {other:?} must be \"auto\" or \"always\"")),
        };
        for (name, v, lo, hi) in [
            ("scan_timeout_ms", r.scan_timeout_ms, 500, 30_000),
            ("ap_timeout_ms", r.ap_timeout_ms, 1000, 60_000),
            ("interface_timeout_ms", r.interface_timeout_ms, 0, 300_000),
        ] {
            if !(lo..=hi).contains(&v) {
                return Err(format!("{name} must be {lo}-{hi}"));
            }
        }
        let backend = match r.backend.as_str() {
            "wpa_supplicant" => Backend::WpaSupplicant,
            "native" => Backend::Native,
            other => {
                return Err(format!(
                    "backend {other:?} must be \"wpa_supplicant\" or \"native\""
                ));
            }
        };
        let eapol_transport = match r.eapol_transport.as_str() {
            "auto" => EapolTransport::Auto,
            "nl80211" => EapolTransport::Nl80211,
            "packet" => EapolTransport::Packet,
            other => {
                return Err(format!(
                    "eapol_transport {other:?} must be \"auto\", \"nl80211\" or \"packet\""
                ));
            }
        };
        if !(1..=2007).contains(&r.max_stations) {
            return Err("max_stations must be 1-2007".into());
        }
        if !(30..=86_400).contains(&r.max_inactivity_s) {
            return Err("max_inactivity_s must be 30-86400".into());
        }
        if r.gtk_rekey_s != 0 && !(60..=31_536_000).contains(&r.gtk_rekey_s) {
            return Err("gtk_rekey_s must be 0 (never) or 60-31536000".into());
        }
        let guest = match r.guest {
            Some(g) if g.enabled => {
                let gssid = g.ssid.into_bytes();
                if gssid.is_empty() || gssid.len() > 32 {
                    return Err(format!(
                        "guest.ssid must be 1-32 bytes (is {})",
                        gssid.len()
                    ));
                }
                if gssid == ssid {
                    return Err("guest.ssid must differ from the main ssid".into());
                }
                if !valid_ifname(&g.interface) || g.interface == r.interface {
                    return Err(format!(
                        "guest.interface {:?} must be a valid interface name other than {:?}",
                        g.interface, r.interface
                    ));
                }
                let (gip, gprefix) = parse_cidr("guest.address", &g.address)?;
                if overlaps(gip, gprefix, lan_ip, lan_prefix) {
                    return Err(format!(
                        "guest.address {gip}/{gprefix} overlaps lan_address {lan_ip}/{lan_prefix}"
                    ));
                }
                Some(Guest {
                    ssid: gssid,
                    psk_file: g.psk_file,
                    interface: g.interface,
                    ip: gip,
                    prefix: gprefix,
                    security: parse_security("guest.security", &g.security)?,
                    mac: g.mac.as_deref().map(parse_mac).transpose()?,
                    isolate: g.isolate,
                    until: match g.until {
                        None => None,
                        Some(u) if (1..=MAX_UNTIL).contains(&u) => Some(u as u64),
                        Some(u) => {
                            return Err(format!(
                                "guest.until {u}: must be a time in unix seconds (1-{MAX_UNTIL})"
                            ));
                        }
                    },
                })
            }
            _ => None,
        };
        if r.schedule.len() > MAX_SCHEDULES {
            return Err(format!(
                "at most {MAX_SCHEDULES} [[schedule]] entries (there are {})",
                r.schedule.len()
            ));
        }
        let mut schedule = Vec::with_capacity(r.schedule.len());
        for (i, e) in r.schedule.iter().enumerate() {
            let what = format!("schedule[{i}]");
            let (mut main, mut guest_net) = (false, false);
            if e.networks.is_empty() {
                return Err(format!("{what}.networks must list \"main\" and/or \"guest\""));
            }
            for n in &e.networks {
                let seen = match n.as_str() {
                    "main" => std::mem::replace(&mut main, true),
                    "guest" => std::mem::replace(&mut guest_net, true),
                    other => {
                        return Err(format!(
                            "{what}.networks: {other:?} is not \"main\" or \"guest\""
                        ));
                    }
                };
                if seen {
                    return Err(format!("{what}.networks lists {n:?} twice"));
                }
            }
            let window = rtime::Window::parse(&e.days, &e.off, &e.on)
                .map_err(|err| format!("{what}: {err}"))?;
            schedule.push(WifiSchedule {
                main,
                guest: guest_net,
                window,
            });
        }
        Ok(Config {
            interface: r.interface,
            country,
            ssid,
            psk_file: r.psk_file,
            lan_ip,
            lan_prefix,
            bands,
            channels_5: r.channels_5,
            channels_24: r.channels_24,
            avoid_channels: r.avoid_channels,
            width_5: r.width_5,
            security,
            scan,
            scan_timeout_ms: r.scan_timeout_ms,
            ap_timeout_ms: r.ap_timeout_ms,
            interface_timeout_ms: r.interface_timeout_ms,
            wpa_supplicant: r.wpa_supplicant,
            runtime_dir: r.runtime_dir,
            guest,
            backend,
            native: Native {
                fallback: r.native_fallback,
                eapol_transport,
                max_stations: r.max_stations,
                max_inactivity_s: r.max_inactivity_s,
                gtk_rekey_s: r.gtk_rekey_s,
            },
            schedule,
            watchdog_empty_s: r.watchdog_empty_s,
            watchdog_max_s: r.watchdog_max_s,
        })
    }

    /// A Wi-Fi schedule or a guest time limit is configured (apd then evaluates it and adds
    /// `schedule` to status.json).
    pub fn has_schedule(&self) -> bool {
        !self.schedule.is_empty() || self.guest.as_ref().is_some_and(|g| g.until.is_some())
    }

    pub fn summary(&self) -> String {
        let guest = self.guest.as_ref().map_or(String::new(), |g| {
            format!(
                "; guest {} ssid {} lan {}/{} security {:?}{}",
                g.interface,
                String::from_utf8_lossy(&g.ssid),
                g.ip,
                g.prefix,
                g.security,
                if g.isolate { " isolated" } else { "" }
            ) + &g.until.map_or(String::new(), |u| format!(" until {u}"))
        });
        // only when configured, so the line is unchanged without a schedule
        let sched = if self.schedule.is_empty() {
            String::new()
        } else {
            let parts: Vec<String> = self
                .schedule
                .iter()
                .map(|s| {
                    let nets = match (s.main, s.guest) {
                        (true, true) => "main+guest",
                        (true, false) => "main",
                        _ => "guest",
                    };
                    format!("{nets} off {}", s.window.label())
                })
                .collect();
            format!("; schedule: {}", parts.join("; "))
        };
        // only with backend = "native", so the line is unchanged for the default backend
        let backend = match self.backend {
            Backend::WpaSupplicant => String::new(),
            Backend::Native => format!(
                "; backend native{}",
                if self.native.fallback {
                    " (falls back to wpa_supplicant)"
                } else {
                    ""
                }
            ),
        };
        format!(
            "{} country {} ssid {} lan {}/{} bands {:?} width_5 {} security {:?} scan {:?}{guest}{backend}{sched}",
            self.interface,
            self.country,
            String::from_utf8_lossy(&self.ssid),
            self.lan_ip,
            self.lan_prefix,
            self.bands,
            self.width_5,
            self.security,
            self.scan
        )
    }

    /// Will the native backend run? Not for WPA3 (SAE), which it does not implement: then
    /// wpa_supplicant runs whatever `backend` says.
    pub fn native_usable(&self) -> Result<(), String> {
        if self.has_schedule() {
            return Err(
                "a Wi-Fi schedule ([[schedule]] or guest.until) runs with the wpa_supplicant backend only"
                    .into(),
            );
        }
        if self.security != Security::Wpa2 {
            return Err(
                "security = \"wpa2-wpa3\" needs SAE, which the native backend does not do".into(),
            );
        }
        if let Some(g) = &self.guest {
            if g.security != Security::Wpa2 {
                return Err(
                    "guest.security = \"wpa2-wpa3\" needs SAE, which the native backend does not do"
                        .into(),
                );
            }
        }
        Ok(())
    }

    /// Files apd keeps to itself (wpa_supplicant configs with the passphrases, control sockets):
    /// a 0700 subdirectory, so the runtime directory itself can be world-readable for status.json.
    pub fn private_dir(&self) -> PathBuf {
        self.runtime_dir.join("private")
    }

    pub fn status_path(&self) -> PathBuf {
        self.runtime_dir.join("status.json")
    }

    /// Where the passphrase is read from: psk_file, else the systemd credential, else the default file.
    pub fn psk_path(&self) -> PathBuf {
        if let Some(p) = &self.psk_file {
            return p.clone();
        }
        if let Some(dir) = std::env::var_os("CREDENTIALS_DIRECTORY") {
            let p = Path::new(&dir).join(CREDENTIAL_NAME);
            if p.exists() {
                return p;
            }
        }
        PathBuf::from(DEFAULT_PSK_FILE)
    }
}

impl Guest {
    /// psk_file, else the imported systemd credential, else /etc/rustino/ap-guest.psk.
    pub fn psk_path(&self) -> PathBuf {
        if let Some(p) = &self.psk_file {
            return p.clone();
        }
        if let Some(dir) = std::env::var_os("CREDENTIALS_DIRECTORY") {
            let p = Path::new(&dir).join(GUEST_CREDENTIAL_NAME);
            if p.exists() {
                return p;
            }
        }
        PathBuf::from(DEFAULT_GUEST_PSK_FILE)
    }
}

/// The Wi-Fi secret. `Debug`/`Display` never show it.
#[derive(Clone, PartialEq, Eq)]
pub enum Psk {
    /// 8-63 printable ASCII characters.
    Passphrase(String),
    /// The raw 256-bit PSK as 64 hex digits (cannot be used for SAE/WPA3).
    Hex(String),
}

impl fmt::Debug for Psk {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Psk::Passphrase(_) => "Psk::Passphrase(<redacted>)",
            Psk::Hex(_) => "Psk::Hex(<redacted>)",
        })
    }
}

impl Psk {
    pub fn parse(text: &str) -> Result<Psk, String> {
        let s = text.strip_suffix('\n').unwrap_or(text);
        let s = s.strip_suffix('\r').unwrap_or(s);
        if s.len() == 64 && s.bytes().all(|c| c.is_ascii_hexdigit()) {
            return Ok(Psk::Hex(s.to_ascii_lowercase()));
        }
        if !(8..=63).contains(&s.len()) {
            return Err(format!(
                "the passphrase must be 8-63 characters (is {})",
                s.len()
            ));
        }
        if !s.bytes().all(|c| (0x20..=0x7e).contains(&c)) {
            return Err(
                "the passphrase must be printable ASCII (no tabs, newlines or non-ASCII)".into(),
            );
        }
        Ok(Psk::Passphrase(s.to_string()))
    }

    /// Read the secret, refusing files that other users can read or anyone can write.
    pub fn load(path: &Path) -> Result<Psk, String> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
            let mode = meta.permissions().mode();
            if mode & 0o004 != 0 || mode & 0o002 != 0 || mode & 0o020 != 0 {
                return Err(format!(
                    "{}: mode {:o} lets other users read or change the Wi-Fi password; chmod 600 it",
                    path.display(),
                    mode & 0o777
                ));
            }
        }
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Psk::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: &str = "country = \"in\"\nssid = \"ardn5\"\n";

    #[test]
    fn defaults() {
        let c = Config::parse(MIN).unwrap();
        assert_eq!(c.interface, "wlan0");
        assert_eq!(c.country, "IN");
        assert_eq!(c.ssid, b"ardn5");
        assert_eq!((c.lan_ip, c.lan_prefix), (Ipv4Addr::new(10, 42, 0, 1), 24));
        assert_eq!(c.bands, vec![BandPref::G5, BandPref::G2_4]);
        assert_eq!(c.channels_24, vec![1, 6, 11]);
        assert_eq!((c.width_5, c.security), (80, Security::Wpa2));
        assert_eq!(c.scan_timeout_ms, 2500);
        assert_eq!(c.scan, ScanMode::Auto);
        assert!(c.guest.is_none());
    }

    #[test]
    fn deployed_config_still_parses() {
        // what ap-swap wrote on the board
        let c =
            Config::parse("# written by ap-swap\ncountry = \"IN\"\nssid = \"ardn5\"\n").unwrap();
        assert_eq!(
            (c.country.as_str(), c.ssid.as_slice()),
            ("IN", &b"ardn5"[..])
        );
        assert!(c.guest.is_none());
    }

    /// /etc/rustino/ap.toml as deployed on the board (2026-12-14): no schedule, no time limit,
    /// the same summary line as before the schedule existed.
    #[test]
    fn board_config_loads_unchanged_without_a_schedule() {
        let text = "# /etc/rustino/ap.toml (written by ap-swap from NM profile rustino-ap)\ncountry = \"IN\"\nssid = \"ossc router\"\n\n[guest]\nenabled = true\nssid = \"ossc router guest\"\n";
        let c = Config::parse(text).unwrap();
        assert!(c.schedule.is_empty() && !c.has_schedule());
        assert_eq!(c.guest.as_ref().unwrap().until, None);
        assert!(c.native_usable().is_ok());
        assert_eq!(
            c.summary(),
            "wlan0 country IN ssid ossc router lan 10.42.0.1/24 bands [G5, G2_4] width_5 80 security Wpa2 scan Auto; guest wlan0g ssid ossc router guest lan 10.43.0.1/24 security Wpa2 isolated"
        );
    }

    #[test]
    fn schedule_and_guest_until() {
        let c = Config::parse(&format!(
            "{MIN}[guest]\nssid = \"g\"\nuntil = 1797300000\n\n[[schedule]]\nnetworks = [\"guest\"]\ndays = [\"weekdays\"]\noff = \"23:00\"\non = \"06:00\"\n\n[[schedule]]\nnetworks = [\"main\", \"guest\"]\ndays = [\"sat\", \"sun\"]\noff = \"01:00\"\non = \"24:00\"\n"
        ))
        .unwrap();
        assert_eq!(c.schedule.len(), 2);
        assert!(!c.schedule[0].main && c.schedule[0].guest && c.schedule[0].window.overnight());
        assert!(c.schedule[1].main && c.schedule[1].guest && c.schedule[1].window.to == 1440);
        assert!(c.has_schedule());
        assert!(c.summary().ends_with(" until 1797300000; schedule: guest off Mon-Fri 23:00-06:00 (next day); main+guest off Sat, Sun 01:00-24:00"), "{}", c.summary());
        // the native backend does not do schedules: apd runs wpa_supplicant for them
        let n = Config::parse(&format!("{MIN}backend = \"native\"\n[guest]\nssid = \"g\"\nuntil = 5\n")).unwrap();
        assert!(n.native_usable().unwrap_err().contains("wpa_supplicant backend only"));
        // a time limit without a guest network means nothing
        assert!(!Config::parse(&format!("{MIN}[guest]\nenabled = false\nssid = \"g\"\nuntil = 5\n")).unwrap().has_schedule());
        let entry = |body: &str| format!("{MIN}[[schedule]]\n{body}\n");
        for (bad, msg) in [
            (entry("networks = []\ndays = [\"mon\"]\noff = \"1:00\"\non = \"2:00\""), "networks must list"),
            (entry("networks = [\"lan\"]\ndays = [\"mon\"]\noff = \"1:00\"\non = \"2:00\""), "is not \"main\" or \"guest\""),
            (entry("networks = [\"main\", \"main\"]\ndays = [\"mon\"]\noff = \"1:00\"\non = \"2:00\""), "twice"),
            (entry("networks = [\"main\"]\ndays = [\"funday\"]\noff = \"1:00\"\non = \"2:00\""), "not a weekday"),
            (entry("networks = [\"main\"]\ndays = []\noff = \"1:00\"\non = \"2:00\""), "no weekday"),
            (entry("networks = [\"main\"]\ndays = [\"mon\"]\noff = \"25:00\"\non = \"2:00\""), "not a time"),
            (entry("networks = [\"main\"]\ndays = [\"mon\"]\noff = \"02:00\"\non = \"02:00\""), "empty"),
            (entry("networks = [\"main\"]\ndays = [\"mon\"]\noff = \"02:00\""), "on"),
            (entry("networks = [\"main\"]\ndays = [\"mon\"]\noff = \"02:00\"\non = \"03:00\"\nextra = 1"), "extra"),
            (format!("{MIN}[guest]\nssid = \"g\"\nuntil = 0\n"), "guest.until"),
            (format!("{MIN}[guest]\nssid = \"g\"\nuntil = -5\n"), "guest.until"),
            (format!("{MIN}[guest]\nssid = \"g\"\nuntil = 99999999999\n"), "guest.until"),
        ] {
            let e = Config::parse(&bad).unwrap_err();
            assert!(e.contains(msg), "{bad}: {e}");
        }
        let many: String = (0..17).map(|_| "[[schedule]]\nnetworks = [\"guest\"]\ndays = [\"mon\"]\noff = \"01:00\"\non = \"02:00\"\n").collect();
        assert!(Config::parse(&format!("{MIN}{many}")).unwrap_err().contains("at most 16"));
    }

    #[test]
    fn guest_table() {
        let c = Config::parse(&format!("{MIN}[guest]\nssid = \"ardn5-guest\"\n")).unwrap();
        let g = c.guest.unwrap();
        assert_eq!(g.interface, "wlan0g");
        assert_eq!((g.ip, g.prefix), (Ipv4Addr::new(10, 43, 0, 1), 24));
        assert_eq!((g.security, g.isolate, g.mac), (Security::Wpa2, true, None));
        let c = Config::parse(&format!(
            "{MIN}[guest]\nssid = \"g\"\nmac = \"16:B5:cd:e4:19:0b\"\nisolate = false\nsecurity = \"wpa2-wpa3\"\n"
        ))
        .unwrap();
        let g = c.guest.unwrap();
        assert_eq!(g.mac, Some([0x16, 0xb5, 0xcd, 0xe4, 0x19, 0x0b]));
        assert!(!g.isolate);
        // disabled guest = no guest
        assert!(
            Config::parse(&format!("{MIN}[guest]\nenabled = false\nssid = \"g\"\n"))
                .unwrap()
                .guest
                .is_none()
        );
        let bad = [
            "[guest]\nssid = \"ardn5\"",                           // same ssid
            "[guest]\nssid = \"\"",                                // empty
            "[guest]\nssid = \"g\"\ninterface = \"wlan0\"",        // same interface
            "[guest]\nssid = \"g\"\naddress = \"10.42.0.129/25\"", // overlaps lan
            "[guest]\nssid = \"g\"\naddress = \"10.40.0.1/14\"",   // overlaps lan
            "[guest]\nssid = \"g\"\nmac = \"17:00:00:00:00:01\"",  // multicast
            "[guest]\nssid = \"g\"\nmac = \"zz:00:00:00:00:01\"",
            "[guest]\nssid = \"g\"\nsecurity = \"open\"",
            "[guest]\nssid = \"g\"\ntypo = 1",
            "[guest]\npsk_file = \"/x\"", // no ssid
        ];
        for b in bad {
            assert!(
                Config::parse(&format!("{MIN}{b}\n")).is_err(),
                "accepted: {b}"
            );
        }
    }

    #[test]
    fn backend_and_native_settings() {
        let c = Config::parse(MIN).unwrap();
        assert_eq!(c.backend, Backend::WpaSupplicant);
        assert_eq!(
            c.native,
            Native {
                fallback: true,
                eapol_transport: EapolTransport::Auto,
                max_stations: 32,
                max_inactivity_s: 300,
                gtk_rekey_s: 86_400
            }
        );
        // the summary (logged at start, printed by --check-config) is unchanged by default
        assert!(!c.summary().contains("backend"));
        let c = Config::parse(&format!(
            "{MIN}backend = \"native\"\nnative_fallback = false\neapol_transport = \"packet\"\nmax_stations = 8\nmax_inactivity_s = 600\ngtk_rekey_s = 0\n"
        ))
        .unwrap();
        assert_eq!(c.backend, Backend::Native);
        assert!(!c.native.fallback);
        assert_eq!(c.native.eapol_transport, EapolTransport::Packet);
        assert_eq!(
            (
                c.native.max_stations,
                c.native.max_inactivity_s,
                c.native.gtk_rekey_s
            ),
            (8, 600, 0)
        );
        assert!(c.summary().ends_with("; backend native"));
        let c = Config::parse(&format!("{MIN}backend = \"native\"\n")).unwrap();
        assert!(
            c.summary()
                .ends_with("; backend native (falls back to wpa_supplicant)")
        );
        assert_eq!(c.native_usable(), Ok(()));
        // WPA3 is accepted (never a --check-config failure) but not native
        let c = Config::parse(&format!(
            "{MIN}backend = \"native\"\nsecurity = \"wpa2-wpa3\"\n"
        ))
        .unwrap();
        assert!(c.native_usable().is_err());
        let c = Config::parse(&format!(
            "{MIN}backend = \"native\"\n[guest]\nssid = \"g\"\nsecurity = \"wpa2-wpa3\"\n"
        ))
        .unwrap();
        assert!(c.native_usable().unwrap_err().contains("guest"));
        for bad in [
            "backend = \"hostapd\"",
            "eapol_transport = \"raw\"",
            "max_stations = 0",
            "max_inactivity_s = 5",
            "gtk_rekey_s = 10",
        ] {
            assert!(
                Config::parse(&format!("{MIN}{bad}\n")).is_err(),
                "accepted: {bad}"
            );
        }
    }

    #[test]
    fn scan_mode() {
        assert_eq!(
            Config::parse(&format!("{MIN}scan = \"always\"\n"))
                .unwrap()
                .scan,
            ScanMode::Always
        );
        assert!(Config::parse(&format!("{MIN}scan = \"never\"\n")).is_err());
    }

    #[test]
    fn guest_mac_derivation() {
        // the board's wlan0: 14:b5:cd:e4:19:0b -> locally administered 16:...
        assert_eq!(
            derive_guest_mac([0x14, 0xb5, 0xcd, 0xe4, 0x19, 0x0b]),
            [0x16, 0xb5, 0xcd, 0xe4, 0x19, 0x0b]
        );
        // already locally administered: flip the last bit instead
        assert_eq!(
            derive_guest_mac([0x02, 0, 0, 0, 0, 0x10]),
            [0x02, 0, 0, 0, 0, 0x11]
        );
        assert!(overlaps(
            Ipv4Addr::new(10, 42, 0, 1),
            24,
            Ipv4Addr::new(10, 42, 0, 200),
            25
        ));
        assert!(!overlaps(
            Ipv4Addr::new(10, 42, 0, 1),
            24,
            Ipv4Addr::new(10, 43, 0, 1),
            24
        ));
    }

    #[test]
    fn rejects_bad_values() {
        let bad = [
            "country = \"IND\"\nssid = \"x\"",
            "country = \"IN\"\nssid = \"\"",
            "country = \"IN\"\nssid = \"012345678901234567890123456789012\"",
            "country = \"IN\"\nssid = \"x\"\nlan_address = \"10.42.0.1\"",
            "country = \"IN\"\nssid = \"x\"\nlan_address = \"10.42.0.1/31\"",
            "country = \"IN\"\nssid = \"x\"\nbands = [\"6\"]",
            "country = \"IN\"\nssid = \"x\"\nbands = []",
            "country = \"IN\"\nssid = \"x\"\nchannels_5 = [37]",
            "country = \"IN\"\nssid = \"x\"\nchannels_24 = [14]",
            "country = \"IN\"\nssid = \"x\"\nwidth_5 = 160",
            "country = \"IN\"\nssid = \"x\"\nsecurity = \"wep\"",
            "country = \"IN\"\nssid = \"x\"\ninterface = \"../etc\"",
            "country = \"IN\"\nssid = \"x\"\nscan_timeout_ms = 10",
            "country = \"IN\"\nssid = \"x\"\ntypo = 1",
            "country = \"IN\"\nssid = \"x\"\nbands = [\"2.4\"]\nchannels_24 = []",
        ];
        for b in bad {
            assert!(Config::parse(b).is_err(), "accepted: {b}");
        }
    }

    #[test]
    fn psk_rules_and_redaction() {
        assert_eq!(
            Psk::parse("correct horse\n").unwrap(),
            Psk::Passphrase("correct horse".into())
        );
        assert!(matches!(Psk::parse(&"Ab".repeat(32)), Ok(Psk::Hex(_))));
        assert!(Psk::parse("short").is_err());
        assert!(Psk::parse(&"x".repeat(64)).is_err()); // 64 chars but not hex
        assert!(Psk::parse("tab\there12").is_err());
        assert!(Psk::parse("two\nlines\n").is_err());
        let p = Psk::parse("a \"quoted\" pass").unwrap();
        assert_eq!(format!("{p:?}"), "Psk::Passphrase(<redacted>)");
    }

    #[cfg(unix)]
    #[test]
    fn psk_file_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("apd-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("psk");
        std::fs::write(&f, "passphrase1\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(Psk::load(&f).unwrap_err().contains("chmod 600"));
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            Psk::load(&f).unwrap(),
            Psk::Passphrase("passphrase1".into())
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
