//! The start-up sequence and supervision (Linux only).
//!
//! Layout under the runtime directory (/run/apd, 0755 so status.json is readable):
//!   status.json                   world-readable status (docs/status-files.md)
//!   private/          (0700)      wpa_supplicant configs (with the passphrases), control sockets
//!     wpa_supplicant.conf, wpa_supplicant-guest.conf, ctrl/<iface>, apd-<pid>-<iface>

use crate::config::{Backend, Config, Guest, Psk, ScanMode, derive_guest_mac};
use crate::schedule::{ScheduleStatus, Scheduler};
use crate::select::{self, Choice};
use crate::status::{self, ApStatus, ClientStatus, Status};
use crate::watchdog::Watchdog;
use crate::wpa::{self, Ctrl, Event};
use crate::{debug, error, info, warn};
use nl80211::consts::{IFTYPE_AP, IFTYPE_STATION};
use nl80211::rtnl::{self, Route};
use nl80211::{Bss, Nl80211, iftype_name, mac_string, width_mhz};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// How often status.json is refreshed without a client change.
pub(crate) const STATUS_EVERY: Duration = Duration::from_secs(5);
/// First and longest wait before (re)trying the guest AP.
pub(crate) const GUEST_RETRY_FIRST: Duration = Duration::from_secs(5);
pub(crate) const GUEST_RETRY_MAX: Duration = Duration::from_secs(120);

/// Milliseconds since boot (CLOCK_BOOTTIME, via /proc/uptime).
pub(crate) fn since_boot_ms() -> Option<u64> {
    let t = std::fs::read_to_string("/proc/uptime").ok()?;
    let secs: f64 = t.split_whitespace().next()?.parse().ok()?;
    Some((secs * 1000.0) as u64)
}

pub(crate) fn ms(t: Instant) -> u128 {
    t.elapsed().as_millis()
}

pub struct Prepared {
    pub ifindex: u32,
    pub wiphy: u32,
    pub mac: Option<[u8; 6]>,
    /// The global regulatory domain after the country step.
    pub country: Option<String>,
    pub scan: Vec<Bss>,
    /// What was scanned (empty when the scan was skipped or not possible).
    pub scan_freqs: Vec<u32>,
    pub candidates: Vec<Choice>,
}

/// Steps (a)-(d): interface, country, scan, channel candidates. In `dry_run` the interface is
/// never reconfigured (no link or type change), so it is safe next to a running AP.
pub fn prepare(cfg: &Config, dry_run: bool, term: &AtomicBool) -> Result<Prepared, String> {
    // (a) the interface
    let t = Instant::now();
    let ifindex = loop {
        match rtnl::ifindex(&cfg.interface) {
            Ok(i) => break i,
            Err(e) if t.elapsed() >= Duration::from_millis(cfg.interface_timeout_ms) => {
                return Err(format!(
                    "interface {}: {e} (waited {} ms)",
                    cfg.interface,
                    ms(t)
                ));
            }
            Err(_) if term.load(Ordering::Relaxed) => return Err("stopped".into()),
            Err(_) => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    let mut nl = Nl80211::open().map_err(|e| format!("nl80211: {e}"))?;
    let iface = nl
        .interface(ifindex)
        .map_err(|e| format!("{}: {e}", cfg.interface))?;
    info!(
        "step interface: {} ifindex {ifindex} phy {} type {} after {} ms",
        cfg.interface,
        iface.wiphy,
        iftype_name(iface.iftype),
        ms(t)
    );
    if !dry_run {
        let t = Instant::now();
        let mut rt = Route::open().map_err(|e| format!("rtnetlink: {e}"))?;
        if iface.iftype != IFTYPE_STATION {
            let _ = rt.set_link(ifindex, false);
            if let Err(e) = nl.set_iftype(ifindex, IFTYPE_STATION) {
                warn!(
                    "could not set {} to station mode before scanning: {e}",
                    cfg.interface
                );
            }
        }
        rt.set_link(ifindex, true)
            .map_err(|e| format!("{} up: {e}", cfg.interface))?;
        info!(
            "step link: {} up in station mode in {} ms",
            cfg.interface,
            ms(t)
        );
    }

    // (b) regulatory domain
    let t = Instant::now();
    match nl.set_country(&cfg.country) {
        Ok(()) => match nl.wait_country(&cfg.country, Duration::from_secs(3)) {
            Ok(true) => info!("step country: {} in effect after {} ms", cfg.country, ms(t)),
            Ok(false) => warn!(
                "step country: asked for {}, kernel still reports {:?} after {} ms",
                cfg.country,
                nl.global_country().ok().flatten(),
                ms(t)
            ),
            Err(e) => warn!("step country: {e}"),
        },
        Err(e) => warn!("step country: could not request {}: {e}", cfg.country),
    }
    let country = nl.global_country().ok().flatten();

    // (c) scan: beacon hints are what lift "no-IR" on this chip's 5 GHz channels. Only the
    // candidate channels are scanned, and the scan is skipped when the preferred channel is
    // already complete without hints (scan = "auto").
    let mut backoff = Duration::from_secs(1);
    let mut first_round = true;
    loop {
        let wiphy = nl
            .wiphy(iface.wiphy)
            .map_err(|e| format!("phy {}: {e}", iface.wiphy))?;
        let before = select::candidates(cfg, &wiphy, &BTreeMap::new());
        let freqs = select::scan_freqs(cfg, &wiphy);
        let skip =
            first_round && cfg.scan == ScanMode::Auto && select::scan_skippable(cfg, &before);
        first_round = false;
        let (scan, scanned_freqs) = if skip {
            info!(
                "step scan: skipped: {} may beacon at full width without beacon hints",
                before[0].describe()
            );
            (nl.scan_results(ifindex).unwrap_or_default(), Vec::new())
        } else if freqs.is_empty() {
            info!("step scan: no candidate channel to scan");
            (nl.scan_results(ifindex).unwrap_or_default(), Vec::new())
        } else {
            let t = Instant::now();
            match nl.scan(ifindex, &freqs, Duration::from_millis(cfg.scan_timeout_ms)) {
                Ok((end, bss)) => {
                    info!(
                        "step scan: {end:?}, {} BSS on {} frequencies in {} ms",
                        bss.len(),
                        freqs.len(),
                        ms(t)
                    );
                    (bss, freqs)
                }
                Err(e) => {
                    let cached = nl.scan_results(ifindex).unwrap_or_default();
                    warn!("step scan: {e}; using {} cached result(s)", cached.len());
                    (cached, Vec::new())
                }
            }
        };
        // (d) channel candidates, with the flags as they are after the scan
        let wiphy = if scanned_freqs.is_empty() {
            wiphy
        } else {
            nl.wiphy(iface.wiphy)
                .map_err(|e| format!("phy {}: {e}", iface.wiphy))?
        };
        // our own BSSes (the main AP's MAC and the derived guest MAC) can still be in the kernel's
        // scan cache right after a restart: they are not neighbours, so they never count as crowding
        let own: Vec<[u8; 6]> = iface
            .mac
            .into_iter()
            .flat_map(|m| [m, derive_guest_mac(m)])
            .chain(cfg.guest.as_ref().and_then(|g| g.mac))
            .collect();
        let crowd = select::crowding(scan.iter().filter(|b| !own.contains(&b.bssid)).map(|b| b.freq));
        let candidates = select::candidates(cfg, &wiphy, &crowd);
        if let Some(first) = candidates.first() {
            info!(
                "step channel: {} ({} fallback(s))",
                first.describe(),
                candidates.len() - 1
            );
        }
        if !candidates.is_empty() || dry_run {
            return Ok(Prepared {
                ifindex,
                wiphy: iface.wiphy,
                mac: iface.mac,
                country,
                scan,
                scan_freqs: scanned_freqs,
                candidates,
            });
        }
        warn!(
            "step channel: no configured channel may beacon yet; scanning again in {} s",
            backoff.as_secs()
        );
        sleep_unless(term, backoff);
        if term.load(Ordering::Relaxed) {
            return Err("stopped".into());
        }
        backoff = (backoff * 2).min(Duration::from_secs(30));
    }
}

pub(crate) fn sleep_unless(term: &AtomicBool, d: Duration) {
    let end = Instant::now() + d;
    while Instant::now() < end && !term.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn write_private(path: &Path, text: &str) -> io::Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()
}

/// The runtime directories: the runtime directory itself readable (status.json), the private
/// subdirectory 0700 (configs with passphrases, control sockets).
struct Dirs {
    private: PathBuf,
    ctrl: PathBuf,
}

impl Dirs {
    fn create(cfg: &Config) -> Result<Dirs, String> {
        let err = |p: &Path, e: io::Error| format!("{}: {e}", p.display());
        if !cfg.runtime_dir.exists() {
            std::fs::DirBuilder::new()
                .recursive(true)
                .mode(0o755)
                .create(&cfg.runtime_dir)
                .map_err(|e| err(&cfg.runtime_dir, e))?;
        }
        let private = cfg.private_dir();
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(&private)
            .map_err(|e| err(&private, e))?;
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| err(&private, e))?;
        let ctrl = private.join("ctrl");
        Ok(Dirs { private, ctrl })
    }
}

struct Running {
    child: Child,
    ctrl: Ctrl,
}

impl Running {
    fn stop(mut self) {
        let _ = self.ctrl.request("TERMINATE", Duration::from_secs(1));
        let end = Instant::now() + Duration::from_secs(3);
        while Instant::now() < end {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// One wpa_supplicant AP to start.
struct ApSpec<'a> {
    /// "ap" or "guest ap", for the log lines.
    label: &'a str,
    iface: &'a str,
    ifindex: u32,
    conf: String,
    conf_name: &'a str,
}

/// Steps (e)-(f) for one AP: config, wpa_supplicant, wait for AP-ENABLED.
fn start_ap(
    cfg: &Config,
    dirs: &Dirs,
    spec: &ApSpec,
    ch: &Choice,
    nl: &mut Nl80211,
    term: &AtomicBool,
) -> Result<Running, String> {
    let conf_path = dirs.private.join(spec.conf_name);
    write_private(&conf_path, &spec.conf).map_err(|e| format!("{}: {e}", conf_path.display()))?;
    let _ = std::fs::remove_file(dirs.ctrl.join(spec.iface)); // stale socket from a killed run

    let t = Instant::now();
    let mut child = Command::new(&cfg.wpa_supplicant)
        .args(["-i", spec.iface, "-D", "nl80211", "-c"])
        .arg(&conf_path)
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| format!("{}: {e}", cfg.wpa_supplicant.display()))?;
    let mut ctrl = match Ctrl::connect(
        &dirs.ctrl,
        spec.iface,
        &dirs.private,
        Duration::from_secs(3),
    )
    .and_then(|mut c| c.attach().map(|()| c))
    {
        Ok(c) => c,
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            return Err(format!("wpa_supplicant control socket: {e}"));
        }
    };
    let deadline = t + Duration::from_millis(cfg.ap_timeout_ms);
    let mut last_poll = Instant::now();
    loop {
        if term.load(Ordering::Relaxed) {
            Running { child, ctrl }.stop();
            return Err("stopped".into());
        }
        if let Ok(Some(status)) = child.try_wait() {
            return Err(format!(
                "wpa_supplicant exited ({status}) before the AP came up"
            ));
        }
        if Instant::now() >= deadline {
            Running { child, ctrl }.stop();
            return Err(format!("no AP-ENABLED within {} ms", cfg.ap_timeout_ms));
        }
        match ctrl.next_event(Duration::from_millis(200)) {
            Ok(Some(Event::ApEnabled)) => break,
            Ok(Some(Event::ApDisabled)) => {
                Running { child, ctrl }.stop();
                return Err("AP-DISABLED while starting".into());
            }
            Ok(Some(ev)) => debug!("wpa_supplicant {}: {ev:?}", spec.iface),
            Ok(None) => {}
            Err(e) => debug!("control socket {}: {e}", spec.iface),
        }
        // AP-ENABLED can come before ATTACH: the kernel's view settles it
        if last_poll.elapsed() >= Duration::from_millis(500) {
            last_poll = Instant::now();
            if nl
                .interface(spec.ifindex)
                .is_ok_and(|i| i.iftype == IFTYPE_AP && i.freq.is_some())
            {
                break;
            }
        }
    }
    info!(
        "step {}: wpa_supplicant beaconing on {} after {} ms",
        spec.label,
        ch.describe(),
        ms(t)
    );
    Ok(Running { child, ctrl })
}

fn start_main(
    cfg: &Config,
    psk: &Psk,
    ch: &Choice,
    ifindex: u32,
    nl: &mut Nl80211,
    term: &AtomicBool,
) -> Result<Running, String> {
    let dirs = Dirs::create(cfg)?;
    let conf = wpa::supplicant_conf(cfg, ch, psk, &dirs.ctrl)?;
    let spec = ApSpec {
        label: "ap",
        iface: &cfg.interface,
        ifindex,
        conf,
        conf_name: "wpa_supplicant.conf",
    };
    start_ap(cfg, &dirs, &spec, ch, nl, term)
}

// ---------------------------------------------------------------------------------------------
// Guest AP: a second AP interface on the same phy and channel, its own wpa_supplicant.

struct GuestRun {
    running: Running,
    ifindex: u32,
    up_since: u64,
}

enum GuestState {
    /// Not configured, or its passphrase is unusable.
    Off,
    /// Switched off by the Wi-Fi schedule or its time limit; starts again when wanted.
    Paused,
    Up(GuestRun),
    Retry {
        at: Instant,
        backoff: Duration,
    },
}

/// Remove a guest interface left behind by a killed apd (its wpa_supplicant died with it).
/// Only wireless interfaces nl80211 knows are touched.
pub(crate) fn remove_stale_guest(g: &Guest, nl: &mut Nl80211) {
    let Ok(idx) = rtnl::ifindex(&g.interface) else {
        return;
    };
    match nl.interface(idx) {
        Ok(i) => match nl.del_interface(idx) {
            Ok(()) => info!(
                "guest: removed leftover interface {} ({}, phy {})",
                g.interface,
                iftype_name(i.iftype),
                i.wiphy
            ),
            Err(e) => warn!("guest: could not remove leftover {}: {e}", g.interface),
        },
        Err(e) => warn!(
            "guest: {} exists but is not a Wi-Fi interface ({e}); leaving it alone",
            g.interface
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn start_guest(
    cfg: &Config,
    g: &Guest,
    psk: &Psk,
    ch: &Choice,
    wiphy: u32,
    main_mac: Option<[u8; 6]>,
    nl: &mut Nl80211,
    rt: &mut Route,
    term: &AtomicBool,
) -> Result<GuestRun, String> {
    let t = Instant::now();
    remove_stale_guest(g, nl);
    let mac = g.mac.or_else(|| main_mac.map(derive_guest_mac));
    // Created as a station, like the main interface before its wpa_supplicant starts: wpa_supplicant
    // then switches it to AP itself (interface down, mode change, up). Created as an AP, it trusted
    // its cached mode and skipped that step when the kernel had meanwhile reset the interface to
    // station (seen on the board 2026-12-14: "Interface already in requested mode - ignore error").
    let iface = nl
        .new_interface(wiphy, &g.interface, IFTYPE_STATION, mac)
        .map_err(|e| format!("creating {} on phy {wiphy}: {e}", g.interface))?;
    let idx = iface.ifindex;
    info!(
        "step guest interface: {} ifindex {idx} mac {} on phy {wiphy} in {} ms",
        g.interface,
        iface
            .mac
            .or(mac)
            .map_or("?".to_string(), |m| mac_string(&m)),
        ms(t)
    );
    let undo = |nl: &mut Nl80211| {
        if let Err(e) = nl.del_interface(idx) {
            warn!("guest: removing {}: {e}", g.interface);
        }
    };
    let dirs = match Dirs::create(cfg) {
        Ok(d) => d,
        Err(e) => {
            undo(nl);
            return Err(e);
        }
    };
    let conf = match wpa::guest_conf(cfg, g, ch, psk, &dirs.ctrl) {
        Ok(c) => c,
        Err(e) => {
            undo(nl);
            return Err(e);
        }
    };
    let spec = ApSpec {
        label: "guest ap",
        iface: &g.interface,
        ifindex: idx,
        conf,
        conf_name: "wpa_supplicant-guest.conf",
    };
    let running = match start_ap(cfg, &dirs, &spec, ch, nl, term) {
        Ok(r) => r,
        Err(e) => {
            undo(nl);
            return Err(e);
        }
    };
    if g.isolate {
        // the call hostapd makes for ap_isolate=1; wpa_supplicant's AP mode has no such option
        match nl.set_ap_isolate(idx, true) {
            Ok(()) => info!("guest: station-to-station forwarding off (ap_isolate)"),
            Err(e) => warn!(
                "guest: could not isolate clients ({e}); guests can reach each other at layer 2"
            ),
        }
    }
    if let Err(e) = rt
        .add_addr(idx, g.ip, g.prefix)
        .and_then(|()| rt.set_link(idx, true))
    {
        running.stop();
        undo(nl);
        return Err(format!(
            "address {}/{} on {}: {e}",
            g.ip, g.prefix, g.interface
        ));
    }
    info!(
        "guest AP up on ch {} as {} ({} {}/{}) in {} ms",
        ch.channel,
        String::from_utf8_lossy(&g.ssid),
        g.interface,
        g.ip,
        g.prefix,
        ms(t)
    );
    Ok(GuestRun {
        running,
        ifindex: idx,
        up_since: status::unix_now(),
    })
}

fn stop_guest(g: &Guest, run: GuestRun, nl: &mut Nl80211, rt: &mut Route) {
    run.running.stop();
    if let Err(e) = rt.del_addr(run.ifindex, g.ip, g.prefix) {
        debug!("guest: removing {}/{}: {e}", g.ip, g.prefix);
    }
    match nl.del_interface(run.ifindex) {
        Ok(()) => info!("guest: {} removed", g.interface),
        Err(e) => warn!("guest: removing {}: {e}", g.interface),
    }
}

// ---------------------------------------------------------------------------------------------
// Supervision of one main-AP session (and the guest AP that rides on it).

enum Ended {
    Stopped,
    Exited(String),
    Disabled,
    /// The Wi-Fi schedule switched the main network off.
    Scheduled,
    /// No station for this long: the radio may have stopped transmitting (crate::watchdog).
    Stalled(Duration),
}

struct Session<'a> {
    cfg: &'a Config,
    ch: Choice,
    main_ifindex: u32,
    main_up_since: u64,
    wiphy: u32,
    main_mac: Option<[u8; 6]>,
    country: String,
    guest: Option<(&'a Guest, &'a Psk)>,
    guest_state: GuestState,
    /// The schedule wants the guest network up (always true without a schedule).
    want_guest: bool,
    /// status.json's `schedule` (None without a schedule).
    sched_status: Option<ScheduleStatus>,
}

impl Session<'_> {
    fn ap_status(
        &self,
        nl: &mut Nl80211,
        role: &'static str,
        iface: &str,
        ifindex: u32,
        ssid: &[u8],
        up_since: u64,
    ) -> ApStatus {
        let width = nl
            .interface(ifindex)
            .ok()
            .and_then(|i| i.width.and_then(width_mhz))
            .unwrap_or(self.ch.width);
        let clients = nl
            .stations(ifindex)
            .map(|st| st.iter().map(ClientStatus::from_station).collect())
            .unwrap_or_default();
        ApStatus {
            role,
            interface: iface.to_string(),
            ssid: String::from_utf8_lossy(ssid).into_owned(),
            channel: self.ch.channel,
            freq: self.ch.freq,
            width,
            band: status::band_label(self.ch.freq),
            up_since,
            clients,
        }
    }

    /// Write status.json; the number of stations on both APs.
    fn write_status(&self, nl: &mut Nl80211) -> usize {
        let mut aps = vec![self.ap_status(
            nl,
            "lan",
            &self.cfg.interface,
            self.main_ifindex,
            &self.cfg.ssid,
            self.main_up_since,
        )];
        if let (Some((g, _)), GuestState::Up(run)) = (self.guest, &self.guest_state) {
            aps.push(self.ap_status(
                nl,
                "guest",
                &g.interface,
                run.ifindex,
                &g.ssid,
                run.up_since,
            ));
        }
        let stations = aps.iter().map(|a| a.clients.len()).sum();
        write_status_file_with(self.cfg, &self.country, aps, self.sched_status.clone());
        stations
    }

    /// Start, watch and retry the guest; returns true if status.json should be refreshed.
    fn tend_guest(&mut self, nl: &mut Nl80211, rt: &mut Route, term: &AtomicBool) -> bool {
        let Some((g, psk)) = self.guest else {
            return false;
        };
        let mut changed = false;
        let state = std::mem::replace(&mut self.guest_state, GuestState::Off);
        // the schedule: stop a running guest in place, start a paused one when it is wanted again
        let state = match state {
            GuestState::Up(run) if !self.want_guest => {
                info!("guest AP: switched off by the schedule");
                stop_guest(g, run, nl, rt);
                changed = true;
                GuestState::Paused
            }
            GuestState::Retry { .. } if !self.want_guest => GuestState::Paused,
            GuestState::Paused if self.want_guest => {
                info!("guest AP: back on by the schedule");
                GuestState::Retry {
                    at: Instant::now(),
                    backoff: GUEST_RETRY_FIRST,
                }
            }
            s => s,
        };
        self.guest_state = match state {
            GuestState::Off => GuestState::Off,
            GuestState::Paused => GuestState::Paused,
            GuestState::Retry { at, backoff } if Instant::now() >= at => {
                match start_guest(
                    self.cfg,
                    g,
                    psk,
                    &self.ch,
                    self.wiphy,
                    self.main_mac,
                    nl,
                    rt,
                    term,
                ) {
                    Ok(run) => {
                        changed = true;
                        GuestState::Up(run)
                    }
                    Err(e) if term.load(Ordering::Relaxed) => {
                        debug!("guest: {e}");
                        GuestState::Off
                    }
                    Err(e) => {
                        warn!(
                            "guest AP: {e}; the main AP keeps running; retrying in {} s",
                            backoff.as_secs()
                        );
                        GuestState::Retry {
                            at: Instant::now() + backoff,
                            backoff: (backoff * 2).min(GUEST_RETRY_MAX),
                        }
                    }
                }
            }
            s @ GuestState::Retry { .. } => s,
            GuestState::Up(mut run) => {
                let mut failed: Option<String> = None;
                if let Ok(Some(st)) = run.running.child.try_wait() {
                    failed = Some(format!("wpa_supplicant exited ({st})"));
                }
                // drain what the guest's control socket has, without waiting
                for _ in 0..16 {
                    if failed.is_some() {
                        break;
                    }
                    match run.running.ctrl.next_event(Duration::from_millis(1)) {
                        Ok(Some(Event::StaConnected(mac))) => {
                            info!("guest client connected: {mac}");
                            changed = true;
                        }
                        Ok(Some(Event::StaDisconnected(mac))) => {
                            info!("guest client disconnected: {mac}");
                            changed = true;
                        }
                        Ok(Some(Event::ApDisabled)) => failed = Some("AP-DISABLED".into()),
                        Ok(Some(ev)) => debug!("guest wpa_supplicant: {ev:?}"),
                        Ok(None) | Err(_) => break,
                    }
                }
                match failed {
                    None => GuestState::Up(run),
                    Some(why) => {
                        warn!(
                            "guest AP stopped ({why}); restarting in {} s",
                            GUEST_RETRY_FIRST.as_secs()
                        );
                        stop_guest(g, run, nl, rt);
                        changed = true;
                        GuestState::Retry {
                            at: Instant::now() + GUEST_RETRY_FIRST,
                            backoff: GUEST_RETRY_FIRST * 2,
                        }
                    }
                }
            }
        };
        changed
    }

    fn stop_guest(&mut self, nl: &mut Nl80211, rt: &mut Route) {
        if let GuestState::Up(run) = std::mem::replace(&mut self.guest_state, GuestState::Off) {
            if let Some((g, _)) = self.guest {
                stop_guest(g, run, nl, rt);
            }
        }
    }

    fn supervise(
        &mut self,
        run: &mut Running,
        nl: &mut Nl80211,
        rt: &mut Route,
        sched: &mut Scheduler,
        dog: &mut Watchdog,
        term: &AtomicBool,
    ) -> Ended {
        dog.session_started(Instant::now());
        let mut ctrl_errors = 0u32;
        let mut dirty = true;
        let mut last_status = Instant::now();
        loop {
            if term.load(Ordering::Relaxed) {
                return Ended::Stopped;
            }
            if sched.active() {
                let now = status::unix_now() as i64;
                let w = sched.at(now);
                if !w.main_on {
                    info!("schedule: Wi-Fi off until {}", sched.when(w.next_change, now));
                    return Ended::Scheduled;
                }
                if w.guest_on != self.want_guest {
                    self.want_guest = w.guest_on;
                    if !w.guest_on && self.guest.is_some() {
                        info!("schedule: guest Wi-Fi off until {}", sched.when(w.next_change, now));
                    }
                }
                let st = sched.status(now);
                if st != self.sched_status {
                    self.sched_status = st;
                    dirty = true;
                }
            }
            if let Ok(Some(status)) = run.child.try_wait() {
                return Ended::Exited(status.to_string());
            }
            match run.ctrl.next_event(Duration::from_millis(250)) {
                Ok(Some(Event::StaConnected(mac))) => {
                    info!("client connected: {mac}");
                    dirty = true;
                }
                Ok(Some(Event::StaDisconnected(mac))) => {
                    info!("client disconnected: {mac}");
                    dirty = true;
                }
                Ok(Some(Event::ApDisabled)) => return Ended::Disabled,
                Ok(Some(ev)) => debug!("wpa_supplicant: {ev:?}"),
                Ok(None) => {}
                Err(e) => {
                    ctrl_errors += 1;
                    if ctrl_errors <= 3 {
                        warn!("control socket: {e}");
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
            if self.tend_guest(nl, rt, term) {
                dirty = true;
            }
            if dirty || last_status.elapsed() >= STATUS_EVERY {
                let stations = self.write_status(nl);
                dirty = false;
                last_status = Instant::now();
                if let Some(empty) = dog.observe(stations, last_status) {
                    return Ended::Stalled(empty);
                }
            }
        }
    }
}

/// Replace status.json (errors are logged once per kind, never fatal).
pub(crate) fn write_status_file(cfg: &Config, country: &str, aps: Vec<ApStatus>) {
    write_status_file_with(cfg, country, aps, None);
}

/// As write_status_file, with the schedule's state.
pub(crate) fn write_status_file_with(
    cfg: &Config,
    country: &str,
    aps: Vec<ApStatus>,
    schedule: Option<ScheduleStatus>,
) {
    let s = Status {
        version: 1,
        updated: status::unix_now(),
        country: country.to_string(),
        aps,
        schedule,
    };
    let path = cfg.status_path();
    if let Err(e) = status::write_atomic(&path, &status::render(&s)) {
        debug!("{}: {e}", path.display());
    }
}

/// The daemon: prepare, start the first candidate that works, add the LAN address, start the
/// guest AP, supervise; re-plan after failures. Returns when SIGTERM/SIGINT sets `term`.
pub fn daemon(
    cfg: Config,
    psk: Psk,
    guest_psk: Option<Psk>,
    term: Arc<AtomicBool>,
) -> Result<(), String> {
    let started = Instant::now();
    // backend = "native": apd's own AP first; wpa_supplicant (below, unchanged) only if it is not
    // usable for this config or fails and native_fallback is on
    if cfg.backend == Backend::Native {
        match cfg.native_usable() {
            Err(why) => warn!("backend native: {why}; using wpa_supplicant"),
            Ok(()) => {
                match crate::native::daemon::run(&cfg, &psk, guest_psk.as_ref(), &term, started) {
                    Ok(()) => return Ok(()),
                    Err(e) if term.load(Ordering::Relaxed) => {
                        debug!("native backend: {e}");
                        return Ok(());
                    }
                    Err(e) if cfg.native.fallback => warn!(
                        "native AP backend: {e}; falling back to wpa_supplicant until apd restarts"
                    ),
                    Err(e) => return Err(format!("native AP backend: {e}")),
                }
            }
        }
    }
    let mut backoff = Duration::from_secs(1);
    let mut rt = Route::open().map_err(|e| format!("rtnetlink: {e}"))?;
    let mut address_added: Option<u32> = None;
    let guest: Option<(&Guest, &Psk)> = cfg.guest.as_ref().zip(guest_psk.as_ref());
    if let Some((g, _)) = guest {
        if let Ok(mut nl) = Nl80211::open() {
            remove_stale_guest(g, &mut nl);
        }
    }
    let mut sched = Scheduler::new(
        cfg.schedule.clone(),
        guest.and_then(|(g, _)| g.until),
        guest.is_some(),
        Path::new(rtime::tzif::LOCALTIME),
    );
    if sched.active() {
        let now = status::unix_now() as i64;
        let w = sched.at(now);
        info!(
            "schedule: Wi-Fi {}, guest {}; next change {} (zone {})",
            if w.main_on { "on" } else { "off" },
            if guest.is_none() { "none" } else if w.guest_on { "on" } else { "off" },
            sched.when(w.next_change, now),
            sched.tzw.tz.name
        );
    }
    let mut dog = Watchdog::new(cfg.watchdog_empty_s, cfg.watchdog_max_s, Instant::now());
    let result = 'outer: loop {
        if term.load(Ordering::Relaxed) {
            break Ok(());
        }
        // the schedule may want the whole Wi-Fi off: wait (status.json says so) until it ends
        if !wait_main_on(&cfg, &mut sched, &term) {
            break Ok(());
        }
        write_status_file_with(&cfg, &cfg.country, Vec::new(), sched.status(status::unix_now() as i64));
        let p = match prepare(&cfg, false, &term) {
            Ok(p) => p,
            Err(e) if term.load(Ordering::Relaxed) => {
                debug!("{e}");
                break Ok(());
            }
            Err(e) => break Err(e),
        };
        let mut nl = match Nl80211::open() {
            Ok(n) => n,
            Err(e) => break Err(format!("nl80211: {e}")),
        };
        let mut running = None;
        for ch in &p.candidates {
            match start_main(&cfg, &psk, ch, p.ifindex, &mut nl, &term) {
                Ok(r) => {
                    running = Some((r, ch.clone()));
                    break;
                }
                Err(e) if term.load(Ordering::Relaxed) => {
                    debug!("{e}");
                    break 'outer Ok(());
                }
                Err(e) => warn!("could not start the AP on {}: {e}", ch.describe()),
            }
        }
        let Some((mut run, ch)) = running else {
            warn!(
                "no candidate channel started; planning again in {} s",
                backoff.as_secs()
            );
            sleep_unless(&term, backoff);
            backoff = (backoff * 2).min(Duration::from_secs(30));
            continue;
        };
        // (g) LAN address and link
        let t = Instant::now();
        match rt
            .add_addr(p.ifindex, cfg.lan_ip, cfg.lan_prefix)
            .and_then(|()| rt.set_link(p.ifindex, true))
        {
            Ok(()) => {
                address_added = Some(p.ifindex);
                info!(
                    "step address: {}/{} on {} in {} ms",
                    cfg.lan_ip,
                    cfg.lan_prefix,
                    cfg.interface,
                    ms(t)
                );
            }
            Err(e) => error!(
                "step address: {}/{} on {}: {e}",
                cfg.lan_ip, cfg.lan_prefix, cfg.interface
            ),
        }
        // (h) report what the kernel actually runs
        let actual = nl.interface(p.ifindex).ok();
        let width = actual
            .as_ref()
            .and_then(|i| i.width.and_then(width_mhz))
            .map_or("?".to_string(), |w| w.to_string());
        info!(
            "AP up on ch {} ({}, {} MHz; asked for {} MHz) in {} ms since apd start, {} ms since boot",
            ch.channel,
            if ch.freq < 3000 { "2.4 GHz" } else { "5 GHz" },
            width,
            ch.width,
            ms(started),
            since_boot_ms().map_or("?".into(), |m| m.to_string())
        );
        backoff = Duration::from_secs(1);
        let mut session = Session {
            cfg: &cfg,
            ch: ch.clone(),
            main_ifindex: p.ifindex,
            main_up_since: status::unix_now(),
            wiphy: p.wiphy,
            main_mac: p.mac,
            country: p.country.clone().unwrap_or_else(|| cfg.country.clone()),
            guest,
            guest_state: if guest.is_some() {
                GuestState::Retry {
                    at: Instant::now(),
                    backoff: GUEST_RETRY_FIRST,
                }
            } else {
                GuestState::Off
            },
            want_guest: true,
            sched_status: None,
        };
        let ended = session.supervise(&mut run, &mut nl, &mut rt, &mut sched, &mut dog, &term);
        // the guest must go before the main AP changes channel (both share one channel)
        session.stop_guest(&mut nl, &mut rt);
        match ended {
            Ended::Stopped => {
                run.stop();
                break Ok(());
            }
            Ended::Exited(status) => {
                warn!(
                    "wpa_supplicant exited ({status}); restarting in {} s",
                    backoff.as_secs()
                );
                let _ = run.child.wait();
                sleep_unless(&term, backoff);
            }
            Ended::Disabled => {
                warn!("AP-DISABLED; choosing a channel again");
                run.stop();
            }
            Ended::Stalled(empty) => {
                // the 2026-12-16 ath10k transmit stall: wpa_supplicant ran on, nobody could join;
                // a fresh wpa_supplicant (what `systemctl restart apd` did) brought it back
                warn!(
                    "watchdog: no client for {} s{}; rebuilding the AP (next check after {} s empty)",
                    empty.as_secs(),
                    if dog.had_station() { "" } else { " since apd started" },
                    dog.next_wait().as_secs()
                );
                run.stop();
            }
            Ended::Scheduled => {
                // the radio stops beaconing; the LAN address stays (link down), so routerd and
                // rweb keep their sockets and the next start only brings the link up again
                run.stop();
                if let Err(e) = rt.set_link(p.ifindex, false) {
                    warn!("schedule: {} down: {e}", cfg.interface);
                }
                info!("schedule: Wi-Fi stopped ({} down)", cfg.interface);
            }
        }
    };
    if let Some(idx) = address_added {
        if let Err(e) = rt.del_addr(idx, cfg.lan_ip, cfg.lan_prefix) {
            warn!("removing {}/{}: {e}", cfg.lan_ip, cfg.lan_prefix);
        }
    }
    let _ = std::fs::remove_file(cfg.status_path());
    info!("stopped after {} s", started.elapsed().as_secs());
    result
}

/// While the schedule wants the main network off: keep status.json current (no APs) and wait.
/// False if apd is stopping.
fn wait_main_on(cfg: &Config, sched: &mut Scheduler, term: &AtomicBool) -> bool {
    if !sched.active() {
        return true;
    }
    let mut last: Option<(Instant, Option<ScheduleStatus>)> = None;
    loop {
        if term.load(Ordering::Relaxed) {
            return false;
        }
        let now = status::unix_now() as i64;
        if sched.at(now).main_on {
            if last.is_some() {
                info!("schedule: Wi-Fi back on");
            }
            return true;
        }
        let st = sched.status(now);
        if last.as_ref().is_none_or(|(t, s)| t.elapsed() >= STATUS_EVERY || *s != st) {
            write_status_file_with(cfg, &cfg.country, Vec::new(), st.clone());
            last = Some((Instant::now(), st));
        }
        sleep_unless(term, Duration::from_secs(1));
    }
}

/// --dry-run: (a)-(d) without touching the interface, then print the plan and the config.
pub fn dry_run(cfg: &Config, psk: Result<Psk, String>) -> Result<(), String> {
    let term = AtomicBool::new(false);
    let p = prepare(cfg, true, &term)?;
    if p.scan_freqs.is_empty() {
        println!(
            "scan: not run (skipped, or not possible next to a running AP); {} cached BSS",
            p.scan.len()
        );
    } else {
        println!(
            "scan: {} BSS heard on {} frequencies: {:?}",
            p.scan.len(),
            p.scan_freqs.len(),
            p.scan_freqs
        );
    }
    println!("candidates, best first:");
    for c in &p.candidates {
        println!("  {}", c.describe());
    }
    let Some(first) = p.candidates.first() else {
        println!(
            "no configured channel may beacon now (5 GHz needs a scan that hears a beacon there)"
        );
        return Ok(());
    };
    if cfg.backend == Backend::Native {
        match cfg.native_usable() {
            Err(why) => println!("backend native: {why}; wpa_supplicant would run"),
            Ok(()) => {
                if let Err(e) = crate::native::daemon::dry_run(cfg, &p, first) {
                    println!("native backend: {e}");
                }
                if cfg.native.fallback {
                    println!("(fallback: wpa_supplicant with the config below)");
                }
            }
        }
    }
    let psk = psk.unwrap_or_else(|e| {
        println!("(passphrase not readable here: {e}; the config below uses a placeholder)");
        Psk::Passphrase("placeholder".into())
    });
    let ctrl = cfg.private_dir().join("ctrl");
    let conf = wpa::supplicant_conf(cfg, first, &psk, &ctrl)?;
    println!(
        "wpa_supplicant config for the first candidate:\n{}",
        wpa::redact(&conf)
    );
    if let Some(g) = &cfg.guest {
        let mac = g
            .mac
            .or_else(|| p.mac.map(derive_guest_mac))
            .map_or("?".into(), |m| mac_string(&m));
        println!(
            "guest: {} (mac {mac}) on the same channel, {}/{}, isolate {}",
            g.interface, g.ip, g.prefix, g.isolate
        );
        let gpsk = Psk::load(&g.psk_path()).unwrap_or_else(|e| {
            println!("(guest passphrase not readable here: {e}; placeholder used)");
            Psk::Passphrase("placeholder".into())
        });
        let gconf = wpa::guest_conf(cfg, g, first, &gpsk, &ctrl)?;
        println!("guest wpa_supplicant config:\n{}", wpa::redact(&gconf));
    }
    Ok(())
}
