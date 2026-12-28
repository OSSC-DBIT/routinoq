//! /etc/rustino/rweb.toml: where rweb listens, which files it reads and edits, and which keys in
//! the daemons' configs its pages change. Root owns this file; rweb only reads it.
//!
//! The key names are configurable on purpose: apd's guest network and routerd's DNS blocking are
//! being added in parallel, and `rweb apply` refuses any edit outside these keys, so a mismatch
//! shows up as a clear "not allowed"/checker error instead of a broken daemon config.

use serde::Deserialize;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

pub const DEFAULT_PATH: &str = "/etc/rustino/rweb.toml";
pub const EXAMPLE: &str = include_str!("../rweb.toml.example");

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    /// LAN address only; the firewall also rejects WAN input except SSH.
    pub listen: SocketAddr,
    /// Host headers accepted (defends against DNS rebinding). The listen IP is always accepted.
    pub allowed_hosts: Vec<String>,
    /// rweb's state (pending requests, results). systemd's StateDirectory= ($STATE_DIRECTORY) wins.
    pub state_dir: PathBuf,
    /// Password hash. Default: the systemd credential `rweb-passwd`, else this path.
    pub passwd_file: PathBuf,
    /// Log out after this many seconds without a request.
    pub session_idle_s: u64,
    /// Log out after this many seconds in any case.
    pub session_max_s: u64,
    /// Seconds a firewall change waits for "Confirm" before rfw rolls it back.
    pub firewall_confirm_s: u64,
    /// How long Berserk mode lasts (seconds); it ends by itself.
    pub berserk_s: u64,
    pub status: StatusPaths,
    pub files: Files,
    pub keys: Keys,
    pub commands: Commands,
    pub stats: StatsConfig,
    pub diag: DiagConfig,
    pub logs: LogsConfig,
}

/// The System log page's helper (rweb-log.socket: journalctl with fixed options, read-only).
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LogsConfig {
    pub socket: PathBuf,
}

impl Default for LogsConfig {
    fn default() -> Self {
        LogsConfig { socket: PathBuf::from("/run/rweb-log.sock") }
    }
}

/// The Diagnostics page's helper (rweb-diag.socket, README "Diagnostics").
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct DiagConfig {
    /// The helper's socket (rweb-diag.socket, Accept=yes: one rweb-diag process per request).
    pub socket: PathBuf,
}

impl Default for DiagConfig {
    fn default() -> Self {
        DiagConfig { socket: PathBuf::from("/run/rweb-diag.sock") }
    }
}

/// The Statistics page: traffic, CPU, memory, temperature and DNS history.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct StatsConfig {
    pub enabled: bool,
    /// Seconds between samples (1..=60). History: 10 min at this step, 24 h per minute, 30 d per hour.
    pub interval_s: u64,
    /// Where the history is saved (every 15 min and at stop). Default: stats.json in the state
    /// directory ($STATE_DIRECTORY under systemd, else state_dir).
    pub state_file: Option<PathBuf>,
}

impl Default for StatsConfig {
    fn default() -> Self {
        StatsConfig { enabled: true, interval_s: 5, state_file: None }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct StatusPaths {
    pub routerd: PathBuf,
    pub apd: PathBuf,
    pub wand: PathBuf,
    pub wgd: PathBuf,
    /// alertd's temperature alert state: the banner and the overview's temperature card. Missing or
    /// older than 60 s = alertd not running (said on the System page only).
    pub alertd: PathBuf,
    /// botd's status: the Telegram bot's state and the chats asking for access.
    pub botd: PathBuf,
    /// sqmd's status (SQM page).
    pub sqmd: PathBuf,
    /// upnpd's status and mappings (UPnP page).
    pub upnpd: PathBuf,
    /// ledd's status (LED page).
    pub ledd: PathBuf,
    /// ddnsd's status (Dynamic DNS page).
    pub ddnsd: PathBuf,
    /// Root of /proc and /sys (tests point these at a fake tree).
    pub proc_root: PathBuf,
    pub sys_root: PathBuf,
    /// The system time zone (parental-control times, the Time page) and the zone database.
    pub localtime: PathBuf,
    pub zoneinfo: PathBuf,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Files {
    pub ap: PathBuf,
    pub routerd: PathBuf,
    /// Berserk mode's lists (`deploy blocklists`): without them it does not start.
    pub strict_lists: PathBuf,
    pub wand: PathBuf,
    pub firewall: PathBuf,
    /// botd's config: `[telegram] allowed_chat_ids` (Telegram access page; 0644, read by rweb).
    pub botd: PathBuf,
    /// alertd's config: `chat_id`, the chat that gets the temperature alerts (0644).
    pub alertd: PathBuf,
    /// sqmd's config: `enabled`, `download_kbit`, `upload_kbit` (SQM page).
    pub sqm: PathBuf,
    /// upnpd's config: `enabled` (UPnP page).
    pub upnp: PathBuf,
    /// In the backup only (restored by `rweb apply` after `wgd --check-config` / `mdnsd --check-config`).
    pub wireguard: PathBuf,
    pub mdnsd: PathBuf,
    /// rweb's own config: in the backup, never restored from the page (it says what the page may change).
    /// The Administration page changes only its `session_idle_s` (root, `rweb check-config`).
    pub rweb: PathBuf,
    /// ledd's config: `brightness`, `[night]` (LED page).
    pub led: PathBuf,
    /// The LED page's demo request, written by rweb (0644, in its own runtime directory), read by ledd:
    /// "<id> matrix|lcd <name>".
    pub led_demo: PathBuf,
    /// The scheduled reboot (System page): written by `rweb apply` (root), read by rweb.
    pub reboot_timer: PathBuf,
    pub reboot_service: PathBuf,
    /// Written only by `rweb apply` (root, 0600); rweb never reads them. With "include secrets",
    /// `rweb apply` (root) puts them and the ones below into the backup after checking the admin password.
    pub lan_psk: PathBuf,
    pub guest_psk: PathBuf,
    /// wgd's private key; the peers' `wg-psk-NAME` files are next to it.
    pub wg_key: PathBuf,
    /// The VPN client's private key and preshared key (wgd `[client]`; written by `rweb apply`,
    /// 0600 root, never read back by the page).
    pub wgc_key: PathBuf,
    pub wgc_psk: PathBuf,
    /// ddnsd's config (Dynamic DNS page) and its secret (written by `rweb apply`, 0600 root).
    pub ddns: PathBuf,
    pub ddns_secret: PathBuf,
    pub telegram_token: PathBuf,
    pub discord_token: PathBuf,
    pub discord_webhook: PathBuf,
}

/// Dotted key paths inside the daemons' TOML files that the pages may change.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Keys {
    /// ap.toml
    pub ap_ssid: String,
    pub guest_enabled: String,
    pub guest_ssid: String,
    /// routerd.toml
    pub dns_upstreams: String,
    pub adblock_enabled: String,
    pub adblock_lans: String,
    pub adblock_allow: String,
    pub adblock_deny: String,
    /// ap.toml: apd's band preference order (Wi-Fi page: ["5", "2.4"] or ["2.4", "5"]).
    pub ap_bands: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Commands {
    pub apd: PathBuf,
    pub routerd: PathBuf,
    pub wand: PathBuf,
    pub rfw: PathBuf,
    pub systemctl: PathBuf,
    /// Runs `rfw apply --confirm` in its own scope, so rfw's rollback watcher outlives the
    /// rweb-apply oneshot (whose leftover processes systemd would otherwise kill).
    pub systemd_run: PathBuf,
    pub apd_unit: String,
    pub routerd_unit: String,
    pub wand_unit: String,
    /// `botd --check-config` checks an edited botd.toml before it is installed.
    pub botd: PathBuf,
    /// `alertd --check-config` checks an edited alertd.toml.
    pub alertd: PathBuf,
    pub botd_unit: String,
    pub alertd_unit: String,
    /// `sqmd --check-config` / `upnpd --check-config` on an edited sqm.toml / upnp.toml.
    pub sqmd: PathBuf,
    pub upnpd: PathBuf,
    pub sqmd_unit: String,
    pub upnpd_unit: String,
    /// Restore only: `wgd --check-config`, `mdnsd --check-config`.
    pub wgd: PathBuf,
    pub mdnsd: PathBuf,
    pub wgd_unit: String,
    pub mdnsd_unit: String,
    /// LED page: `ledd check-config`, the unit restarted after a change.
    pub ledd: PathBuf,
    pub ledd_unit: String,
    /// Time page: `timedatectl set-timezone ZONE`.
    pub timedatectl: PathBuf,
    /// Administration page: `rweb check-config` on an edited rweb.toml, then rweb restarts.
    pub rweb: PathBuf,
    pub rweb_unit: String,
    /// Dynamic DNS page: `ddnsd --check-config`, the unit.
    pub ddnsd: PathBuf,
    pub ddnsd_unit: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            listen: "10.42.0.1:80".parse().expect("constant"),
            allowed_hosts: vec!["router.lan".into(), "router".into(), "ossc.local".into()],
            state_dir: PathBuf::from("/var/lib/rweb"),
            passwd_file: PathBuf::from("/etc/rustino/rweb.passwd"),
            session_idle_s: 1800,
            session_max_s: 12 * 3600,
            firewall_confirm_s: 120,
            berserk_s: 3600,
            status: StatusPaths::default(),
            files: Files::default(),
            keys: Keys::default(),
            commands: Commands::default(),
            stats: StatsConfig::default(),
            diag: DiagConfig::default(),
            logs: LogsConfig::default(),
        }
    }
}

impl Default for StatusPaths {
    fn default() -> Self {
        StatusPaths {
            routerd: PathBuf::from("/run/routerd/status.json"),
            apd: PathBuf::from("/run/apd/status.json"),
            wand: PathBuf::from("/run/wand/state.json"),
            wgd: PathBuf::from("/run/wgd/status.json"),
            alertd: PathBuf::from("/run/alertd/status.json"),
            botd: PathBuf::from("/run/botd/status.json"),
            sqmd: PathBuf::from("/run/sqmd/status.json"),
            upnpd: PathBuf::from("/run/upnpd/status.json"),
            ledd: PathBuf::from("/run/ledd/status.json"),
            ddnsd: PathBuf::from("/run/ddnsd/status.json"),
            proc_root: PathBuf::from("/proc"),
            sys_root: PathBuf::from("/sys"),
            localtime: PathBuf::from("/etc/localtime"),
            zoneinfo: PathBuf::from("/usr/share/zoneinfo"),
        }
    }
}

impl Default for Files {
    fn default() -> Self {
        Files {
            ap: PathBuf::from("/etc/rustino/ap.toml"),
            routerd: PathBuf::from("/etc/routerd.toml"),
            strict_lists: PathBuf::from("/var/lib/routerd/strict"),
            wand: PathBuf::from("/etc/rustino/wan.toml"),
            firewall: PathBuf::from("/etc/rustino/firewall.toml"),
            botd: PathBuf::from("/etc/rustino/botd.toml"),
            alertd: PathBuf::from("/etc/rustino/alertd.toml"),
            sqm: PathBuf::from("/etc/rustino/sqm.toml"),
            upnp: PathBuf::from("/etc/rustino/upnp.toml"),
            wireguard: PathBuf::from("/etc/rustino/wireguard.toml"),
            mdnsd: PathBuf::from("/etc/rustino/mdnsd.toml"),
            rweb: PathBuf::from(DEFAULT_PATH),
            led: PathBuf::from("/etc/rustino/led.toml"),
            led_demo: PathBuf::from("/run/rweb/led-demo"),
            reboot_timer: PathBuf::from("/etc/systemd/system/rweb-reboot.timer"),
            reboot_service: PathBuf::from("/etc/systemd/system/rweb-reboot.service"),
            lan_psk: PathBuf::from("/etc/rustino/ap.psk"),
            guest_psk: PathBuf::from("/etc/rustino/ap-guest.psk"),
            wg_key: PathBuf::from("/etc/rustino/wg.key"),
            wgc_key: PathBuf::from("/etc/rustino/wgc.key"),
            wgc_psk: PathBuf::from("/etc/rustino/wgc.psk"),
            ddns: PathBuf::from("/etc/rustino/ddns.toml"),
            ddns_secret: PathBuf::from("/etc/rustino/ddns.secret"),
            telegram_token: PathBuf::from("/etc/rustino/telegram.token"),
            discord_token: PathBuf::from("/etc/rustino/discord-bot.token"),
            discord_webhook: PathBuf::from("/etc/rustino/discord.webhook"),
        }
    }
}

impl Default for Keys {
    fn default() -> Self {
        Keys {
            ap_ssid: "ssid".into(),
            guest_enabled: "guest.enabled".into(),
            guest_ssid: "guest.ssid".into(),
            dns_upstreams: "dns.upstreams".into(),
            adblock_enabled: "dns.blocking.enabled".into(),
            adblock_lans: "dns.blocking.lans".into(),
            adblock_allow: "dns.blocking.allow".into(),
            adblock_deny: "dns.blocking.deny".into(),
            ap_bands: "bands".into(),
        }
    }
}

impl Default for Commands {
    fn default() -> Self {
        Commands {
            apd: PathBuf::from("/usr/local/bin/apd"),
            routerd: PathBuf::from("/usr/local/bin/routerd"),
            wand: PathBuf::from("/usr/local/bin/wand"),
            rfw: PathBuf::from("/usr/local/bin/rfw"),
            systemctl: PathBuf::from("/usr/bin/systemctl"),
            systemd_run: PathBuf::from("/usr/bin/systemd-run"),
            apd_unit: "apd.service".into(),
            routerd_unit: "routerd.service".into(),
            wand_unit: "wand.service".into(),
            botd: PathBuf::from("/usr/local/bin/botd"),
            alertd: PathBuf::from("/usr/local/bin/alertd"),
            botd_unit: "botd.service".into(),
            alertd_unit: "alertd.service".into(),
            sqmd: PathBuf::from("/usr/local/bin/sqmd"),
            upnpd: PathBuf::from("/usr/local/bin/upnpd"),
            sqmd_unit: "sqmd.service".into(),
            upnpd_unit: "upnpd.service".into(),
            wgd: PathBuf::from("/usr/local/bin/wgd"),
            mdnsd: PathBuf::from("/usr/local/bin/mdnsd"),
            wgd_unit: "wgd.service".into(),
            mdnsd_unit: "mdnsd.service".into(),
            ledd: PathBuf::from("/usr/local/bin/ledd"),
            ledd_unit: "ledd.service".into(),
            timedatectl: PathBuf::from("/usr/bin/timedatectl"),
            rweb: PathBuf::from("/usr/local/bin/rweb"),
            rweb_unit: "rweb.service".into(),
            ddnsd: PathBuf::from("/usr/local/bin/ddnsd"),
            ddnsd_unit: "ddnsd.service".into(),
        }
    }
}

impl Config {
    /// A missing file means the defaults (the example file documents them).
    pub fn load(path: &Path) -> Result<Config, String> {
        match std::fs::read_to_string(path) {
            Ok(t) => Config::parse(&t).map_err(|e| format!("{}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("{}: {e}", path.display())),
        }
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        let c: Config = toml::from_str(text).map_err(|e| e.message().to_string())?;
        c.validate()?;
        Ok(c)
    }

    fn validate(&self) -> Result<(), String> {
        if self.session_idle_s < 60 || self.session_idle_s > self.session_max_s {
            return Err("session_idle_s must be >= 60 and <= session_max_s".into());
        }
        if !(10..=3600).contains(&self.firewall_confirm_s) {
            return Err("firewall_confirm_s must be 10..3600 (what rfw accepts)".into());
        }
        if !(10..=86_400).contains(&self.berserk_s) {
            return Err("berserk_s must be 10..86400 (at most a day)".into());
        }
        let keys = [
            &self.keys.ap_ssid,
            &self.keys.guest_enabled,
            &self.keys.guest_ssid,
            &self.keys.dns_upstreams,
            &self.keys.adblock_enabled,
            &self.keys.adblock_lans,
            &self.keys.adblock_allow,
            &self.keys.adblock_deny,
            &self.keys.ap_bands,
        ];
        for k in keys {
            crate::edit::check_key_path(k)?;
        }
        if !(1..=60).contains(&self.stats.interval_s) {
            return Err("stats.interval_s must be 1..60".into());
        }
        if let Some(p) = &self.stats.state_file {
            if !p.is_absolute() || p.file_name().is_none() {
                return Err("stats.state_file must be an absolute file path".into());
            }
        }
        if !self.diag.socket.is_absolute() {
            return Err("diag.socket must be an absolute path".into());
        }
        if !self.logs.socket.is_absolute() {
            return Err("logs.socket must be an absolute path".into());
        }
        for h in &self.allowed_hosts {
            if h.is_empty() || h.len() > 253 || !h.bytes().all(|b| b.is_ascii_alphanumeric() || b"-.:[]".contains(&b)) {
                return Err(format!("allowed_hosts: bad host {h:?}"));
            }
        }
        Ok(())
    }

    /// systemd's StateDirectory= sets $STATE_DIRECTORY; it wins over the config.
    pub fn effective_state_dir(&self) -> PathBuf {
        if let Some(d) = std::env::var_os("STATE_DIRECTORY") {
            if let Some(first) = d.to_string_lossy().split(':').next().filter(|s| !s.is_empty()) {
                return PathBuf::from(first);
            }
        }
        self.state_dir.clone()
    }

    /// The statistics file: [stats] state_file, else stats.json in `state_dir` (the effective one).
    pub fn stats_file(&self, state_dir: &Path) -> PathBuf {
        self.stats.state_file.clone().unwrap_or_else(|| state_dir.join("stats.json"))
    }

    /// systemd's LoadCredential=rweb-passwd:... wins over passwd_file.
    pub fn effective_passwd_file(&self) -> PathBuf {
        if let Some(dir) = std::env::var_os("CREDENTIALS_DIRECTORY") {
            let p = PathBuf::from(dir).join("rweb-passwd");
            if p.exists() {
                return p;
            }
        }
        self.passwd_file.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_parses_and_equals_defaults() {
        let c = Config::parse(EXAMPLE).unwrap();
        assert_eq!(c.listen, Config::default().listen);
        assert_eq!(c.keys.guest_ssid, "guest.ssid");
        assert_eq!(c.files.routerd, PathBuf::from("/etc/routerd.toml"));
        assert_eq!(c.status.alertd, Config::default().status.alertd);
        assert_eq!(c.status.alertd, PathBuf::from("/run/alertd/status.json"));
        assert_eq!(c.files.botd, Config::default().files.botd);
        assert_eq!(c.files.alertd, Config::default().files.alertd);
        assert_eq!(c.status.botd, Config::default().status.botd);
        assert_eq!(c.commands.alertd, Config::default().commands.alertd);
        let d = Config::default();
        assert_eq!((&c.status.sqmd, &c.status.upnpd, &c.files.sqm, &c.files.upnp), (&d.status.sqmd, &d.status.upnpd, &d.files.sqm, &d.files.upnp));
        assert_eq!((&c.files.wireguard, &c.files.mdnsd, &c.files.rweb, &c.files.wg_key), (&d.files.wireguard, &d.files.mdnsd, &d.files.rweb, &d.files.wg_key));
        assert_eq!((&c.files.telegram_token, &c.files.discord_token, &c.files.discord_webhook), (&d.files.telegram_token, &d.files.discord_token, &d.files.discord_webhook));
        assert_eq!((&c.commands.sqmd, &c.commands.upnpd, &c.commands.wgd, &c.commands.mdnsd), (&d.commands.sqmd, &d.commands.upnpd, &d.commands.wgd, &d.commands.mdnsd));
        assert_eq!((&c.commands.sqmd_unit, &c.commands.upnpd_unit, &c.commands.wgd_unit, &c.commands.mdnsd_unit), (&d.commands.sqmd_unit, &d.commands.upnpd_unit, &d.commands.wgd_unit, &d.commands.mdnsd_unit));
        assert_eq!((&c.keys.ap_bands, &c.diag.socket), (&d.keys.ap_bands, &d.diag.socket));
        assert_eq!(c.diag.socket, PathBuf::from("/run/rweb-diag.sock"));
        assert_eq!((&c.status.ledd, &c.status.localtime, &c.status.zoneinfo, &c.logs.socket), (&d.status.ledd, &d.status.localtime, &d.status.zoneinfo, &d.logs.socket));
        assert_eq!((&c.files.led, &c.files.reboot_timer, &c.files.reboot_service), (&d.files.led, &d.files.reboot_timer, &d.files.reboot_service));
        assert_eq!((&c.commands.ledd, &c.commands.ledd_unit, &c.commands.timedatectl, &c.commands.rweb, &c.commands.rweb_unit), (&d.commands.ledd, &d.commands.ledd_unit, &d.commands.timedatectl, &d.commands.rweb, &d.commands.rweb_unit));
        let d = StatsConfig::default();
        assert_eq!((c.stats.enabled, c.stats.interval_s, c.stats.state_file.clone()), (d.enabled, d.interval_s, d.state_file));
        assert_eq!(c.stats_file(Path::new("/var/lib/rweb")), PathBuf::from("/var/lib/rweb/stats.json"));
        let o = Config::parse("[stats]\nenabled = false\ninterval_s = 1\nstate_file = \"/tmp/s.json\"\n").unwrap();
        assert_eq!((o.stats.enabled, o.stats.interval_s), (false, 1));
        assert_eq!(o.stats_file(Path::new("/x")), PathBuf::from("/tmp/s.json"));
    }

    #[test]
    fn rejects_bad_values() {
        assert!(Config::parse("session_idle_s = 5").is_err());
        assert!(Config::parse("firewall_confirm_s = 5").is_err());
        assert!(Config::parse("berserk_s = 5").is_err() && Config::parse("berserk_s = 90000").is_err());
        assert!(Config::parse("[keys]\nap_ssid = \"a..b\"").is_err());
        assert!(Config::parse("[keys]\nap_ssid = \"\"").is_err());
        assert!(Config::parse("allowed_hosts = [\"evil.com/<x>\"]").is_err());
        assert!(Config::parse("unknown = 1").is_err());
        assert!(Config::parse("[stats]\ninterval_s = 0").is_err());
        assert!(Config::parse("[stats]\ninterval_s = 61").is_err());
        assert!(Config::parse("[stats]\nstate_file = \"relative.json\"").is_err());
        assert!(Config::parse("[stats]\nbogus = 1").is_err());
        assert!(Config::parse("[files]\nbotd_x = \"/x\"").is_err());
        assert!(Config::parse("[diag]\nsocket = \"relative.sock\"").is_err());
        assert!(Config::parse("[diag]\nport = 1").is_err());
    }

    /// The rweb.toml deployed on the board (the example before the SQM, UPnP, Diagnostics and
    /// Backup pages) loads unchanged, with every new key at its default.
    #[test]
    fn deployed_config_loads_unchanged() {
        let c = Config::parse(include_str!("testdata/rweb.toml.deployed")).unwrap();
        let d = Config::default();
        assert_eq!((c.status.sqmd, c.files.sqm, c.files.upnp, c.commands.sqmd_unit), (d.status.sqmd, d.files.sqm, d.files.upnp, d.commands.sqmd_unit));
        assert_eq!((c.keys.ap_bands, c.diag.socket, c.files.wg_key), (d.keys.ap_bands, d.diag.socket, d.files.wg_key));
        assert_eq!(c.files.botd, d.files.botd);
    }

    /// The rweb.toml deployed before the Telegram page (no botd/alertd keys) still loads, with
    /// the new paths at their defaults.
    #[test]
    fn old_config_without_the_new_keys_loads() {
        let old = "listen = \"10.42.0.1:80\"\n[status]\nalertd = \"/run/alertd/status.json\"\n[files]\nap = \"/etc/rustino/ap.toml\"\n[commands]\nwand_unit = \"wand.service\"\n";
        let c = Config::parse(old).unwrap();
        assert_eq!(c.files.botd, PathBuf::from("/etc/rustino/botd.toml"));
        assert_eq!(c.files.alertd, PathBuf::from("/etc/rustino/alertd.toml"));
        assert_eq!(c.status.botd, PathBuf::from("/run/botd/status.json"));
        assert_eq!((c.commands.botd_unit.as_str(), c.commands.alertd_unit.as_str()), ("botd.service", "alertd.service"));
        assert_eq!(c.commands.botd, PathBuf::from("/usr/local/bin/botd"));
    }
}
