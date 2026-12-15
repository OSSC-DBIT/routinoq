//! The command layer both frontends share: the list of commands (names, descriptions, who may run
//! them, what they do) and their execution, which returns a neutral [`Report`].
//!
//! ## Adding admin commands with side effects later
//!
//! botd runs as a transient unprivileged user and only reads. A command that changes something
//! (restart a daemon, guest Wi-Fi on/off) must not act itself. The plan, matching rweb's apply
//! path:
//!
//! 1. Add an [`Effect`] variant, e.g. `Effect::Queue(ActionKind)`, and give the command
//!    `access: Access::Admin`. Authorization already refuses Admin commands to anyone who is not
//!    in the frontend's `admin_user_ids`, before execution.
//! 2. Its handler writes one small request file (`{"kind":"restart-apd","by":"discord:<id>",
//!    "at":…}`) into botd's `StateDirectory=` queue and replies "queued".
//! 3. A root `botd-apply.path` unit (DirectoryNotEmpty= on the queue) starts `botd apply`, which
//!    accepts only the fixed request kinds it knows, re-checks them and does the work, then
//!    writes a result file that botd reports back.
//!
//! [`execute`] matches on the effect exhaustively, so a new variant cannot be added without its
//! handling. Today every command is [`Effect::ReadOnly`] (a test checks this).

use crate::report::{Report, Tone};
use crate::sources::{Sources, cpu_percent};
use crate::status::Shared as StatusShared;
use crate::views::{self, Probe};
use std::net::SocketAddr;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Frontend {
    Discord,
    Telegram,
}

impl Frontend {
    pub fn name(self) -> &'static str {
        match self {
            Frontend::Discord => "discord",
            Frontend::Telegram => "telegram",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Access {
    /// Core members: Discord core roles (or admins), Telegram allowed chats.
    Core,
    /// Only the frontend's `admin_user_ids`.
    Admin,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// Reads status files, /proc and /sys; changes nothing.
    ReadOnly,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    Status,
    Temp,
    Clients,
    Network,
    Dns,
    Vpn,
    Alerts,
    Help,
    Bot,
}

#[derive(Debug, PartialEq)]
pub struct Spec {
    pub cmd: Cmd,
    pub name: &'static str,
    pub description: &'static str,
    pub access: Access,
    pub effect: Effect,
    /// May take more than ~2 s (network probe, 1 s counter sample): Discord defers the reply,
    /// Telegram shows "typing…".
    pub slow: bool,
}

impl Spec {
    pub fn admin(&self) -> bool {
        self.access == Access::Admin
    }
}

const fn spec(cmd: Cmd, name: &'static str, description: &'static str, access: Access, slow: bool) -> Spec {
    Spec { cmd, name, description, access, effect: Effect::ReadOnly, slow }
}

pub const COMMANDS: [Spec; 9] = [
    spec(Cmd::Status, "status", "Router overview: uptime, temperature, WAN, internet, Wi-Fi, DNS, VPN", Access::Core, true),
    spec(Cmd::Temp, "temp", "All temperature sensors and the alert threshold", Access::Core, false),
    spec(Cmd::Clients, "clients", "Wi-Fi devices: name, IP, network, signal, time, traffic", Access::Core, false),
    spec(Cmd::Network, "network", "WAN link, address, gateway and throughput now", Access::Core, true),
    spec(Cmd::Dns, "dns", "DNS queries, cache hit rate, blocked domains", Access::Core, false),
    spec(Cmd::Vpn, "vpn", "WireGuard peers: last handshake and traffic", Access::Core, false),
    spec(Cmd::Alerts, "alerts", "Temperature alert state and the alert channels", Access::Core, false),
    spec(Cmd::Help, "help", "What the bot can do", Access::Core, false),
    spec(Cmd::Bot, "bot", "The bot's own health (connections, errors, memory)", Access::Admin, false),
];

pub fn find(name: &str) -> Option<&'static Spec> {
    COMMANDS.iter().find(|c| c.name == name)
}

/// What a command needs to run.
pub struct Ctx {
    pub sources: Sources,
    pub probe_addr: SocketAddr,
    pub probe_timeout: Duration,
    pub mac_bytes: u8,
    pub status: StatusShared,
}

/// A TCP connect to `addr` (no data is sent).
pub async fn probe(addr: SocketAddr, timeout: Duration) -> Probe {
    let t0 = Instant::now();
    match tokio::time::timeout(timeout, tokio::net::TcpStream::connect(addr)).await {
        Ok(Ok(_)) => Probe::Reachable { ms: t0.elapsed().as_millis() as u64 },
        Ok(Err(e)) => Probe::Unreachable(crate::http::io_kind_text(&e)),
        Err(_) => Probe::Unreachable(format!("no answer within {} ms", timeout.as_millis())),
    }
}

/// Run a command. Authorization has already happened (see discord::interaction and
/// telegram::update); `admin` only changes what /help lists.
pub async fn execute(spec: &Spec, ctx: &Ctx, frontend: Frontend, admin: bool) -> Report {
    match spec.effect {
        Effect::ReadOnly => read_only(spec.cmd, ctx, frontend, admin).await,
    }
}

async fn read_only(cmd: Cmd, ctx: &Ctx, frontend: Frontend, admin: bool) -> Report {
    let now = crate::timefmt::unix_now();
    let src = &ctx.sources;
    match cmd {
        Cmd::Status => {
            let c0 = src.cpu_times();
            let t0 = tokio::time::Instant::now();
            let p = probe(ctx.probe_addr, ctx.probe_timeout).await;
            // CPU use over at least 300 ms
            tokio::time::sleep_until(t0 + Duration::from_millis(300)).await;
            let cpu = match (c0, src.cpu_times()) {
                (Some(a), Some(b)) => cpu_percent(a, b),
                _ => None,
            };
            views::status(&src.snapshot(crate::timefmt::unix_now()), &p, cpu)
        }
        Cmd::Network => {
            let snap = src.snapshot(now);
            let mut names: Vec<String> = snap.wan.iface.iter().cloned().collect();
            names.extend(["wlan0", "wlan0g", "wg0"].iter().map(|s| s.to_string()));
            let sample = |names: &[String]| -> Vec<(String, (u64, u64))> {
                names
                    .iter()
                    .filter_map(|n| src.iface(n).and_then(|i| Some((n.clone(), (i.rx_bytes?, i.tx_bytes?)))))
                    .collect()
            };
            let before = sample(&names);
            let t0 = tokio::time::Instant::now();
            tokio::time::sleep(Duration::from_secs(1)).await;
            let after = sample(&names);
            let secs = t0.elapsed().as_secs_f64();
            let rates: Vec<views::Rate> = before
                .iter()
                .filter_map(|(n, b)| after.iter().find(|(m, _)| m == n).map(|(_, a)| views::rate_between(n, *b, *a, secs)))
                .collect();
            views::network(&src.snapshot(crate::timefmt::unix_now()), &rates)
        }
        Cmd::Temp => views::temp(&src.snapshot(now)),
        Cmd::Clients => views::clients(&src.snapshot(now), ctx.mac_bytes),
        Cmd::Dns => views::dns(&src.snapshot(now)),
        Cmd::Vpn => views::vpn(&src.snapshot(now)),
        Cmd::Alerts => views::alerts(&src.snapshot(now)),
        Cmd::Help => views::help(frontend, admin, now),
        Cmd::Bot => {
            let st = ctx.status.lock().map(|s| s.clone()).unwrap_or_default();
            views::bot(&st, src.self_rss_kb(), now)
        }
    }
}

/// A reply for a command that is not (or no longer) known.
pub fn unknown(name: &str, now: u64) -> Report {
    Report::new("Unknown command", Tone::Command, now)
        .line(format!("/{} is not a botd command; try /help.", crate::report::clean(name, 32)))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::sources::tests::{fixture_root, fixture_sources};

    pub fn ctx(probe_addr: SocketAddr) -> Ctx {
        Ctx {
            sources: fixture_sources(&fixture_root()),
            probe_addr,
            probe_timeout: Duration::from_millis(500),
            mac_bytes: 3,
            status: crate::status::shared(crate::status::Status::default()),
        }
    }

    #[test]
    fn registry() {
        assert!(COMMANDS.iter().all(|c| c.effect == Effect::ReadOnly), "this version has no side effects");
        let names: Vec<&str> = COMMANDS.iter().map(|c| c.name).collect();
        assert_eq!(names, ["status", "temp", "clients", "network", "dns", "vpn", "alerts", "help", "bot"]);
        for c in &COMMANDS {
            // Discord: 1-32 lowercase chars, description 1-100; Telegram: 1-32 [a-z0-9_], 1-256
            assert!(c.name.len() <= 32 && c.name.bytes().all(|b| b.is_ascii_lowercase()));
            assert!(!c.description.is_empty() && c.description.len() <= 100, "{}", c.name);
        }
        assert!(find("bot").unwrap().admin());
        assert!(!find("status").unwrap().admin());
        assert!(find("status").unwrap().slow && find("network").unwrap().slow && !find("temp").unwrap().slow);
        assert!(find("shutdown").is_none());
        assert_eq!(unknown("x`y", 0).lines[0].plain_text(0), "/x`y is not a botd command; try /help.");
    }

    #[tokio::test]
    async fn status_probes_a_local_listener() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let c = ctx(l.local_addr().unwrap());
        let r = execute(find("status").unwrap(), &c, Frontend::Discord, false).await;
        let internet = r.fields.iter().find(|f| f.name == "Internet").unwrap().value.plain_text(0);
        assert!(internet.starts_with("reachable ("), "{internet}");
        drop(l);
        // nothing listens on a closed port: refused quickly
        let closed = {
            let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap()
        };
        let p = probe(closed, Duration::from_millis(500)).await;
        assert!(matches!(p, Probe::Unreachable(_)), "{p:?}");
    }

    /// Every command, rendered for both frontends from the fixture tree, within both limits.
    #[tokio::test]
    async fn every_command_renders_on_both_frontends() {
        let c = ctx("127.0.0.1:9".parse().unwrap());
        let snap = c.sources.snapshot(crate::sources::tests::FIXTURE_NOW);
        for spec in &COMMANDS {
            let r = match spec.cmd {
                // the two that measure: from the fixture with injected measurements
                Cmd::Status => views::status(&snap, &Probe::Reachable { ms: 23 }, Some(9.0)),
                Cmd::Network => views::network(&snap, &[views::rate_between("usb0", (0, 0), (1000, 500), 1.0)]),
                _ => execute(spec, &c, Frontend::Discord, true).await,
            };
            assert!(!r.title.is_empty() && (!r.lines.is_empty() || !r.fields.is_empty()), "/{}: {r:?}", spec.name);
            let e = crate::discord::render::embed(&r);
            assert_eq!(e["footer"]["text"], crate::report::FOOTER, "/{}", spec.name);
            assert!(
                [crate::discord::render::ORANGE, crate::discord::render::RED].contains(&(e["color"].as_u64().unwrap() as u32)),
                "/{}: command colours",
                spec.name
            );
            assert!(crate::discord::render::embed_size(&e) <= 6000, "/{}", spec.name);
            assert!(e["fields"].as_array().map_or(0, Vec::len) <= 25);
            let m = crate::discord::render::message(&r);
            assert_eq!(m["allowed_mentions"]["parse"], serde_json::json!([]));
            let t = crate::telegram::render::chunks(&r, 19_800);
            assert!(!t.is_empty() && t.iter().all(|x| x.chars().count() <= crate::telegram::render::LIMIT), "/{}", spec.name);
            assert!(t[0].starts_with("<b>"), "/{}", spec.name);
            assert!(t.last().unwrap().ends_with("Mithun Gowda B.</i>"), "/{}", spec.name);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn network_samples_one_second() {
        let c = ctx("127.0.0.1:9".parse().unwrap());
        let t0 = tokio::time::Instant::now();
        let r = execute(find("network").unwrap(), &c, Frontend::Telegram, false).await;
        assert!(t0.elapsed() >= Duration::from_secs(1));
        // static fixture counters: zero throughput, totals since boot
        let now = r.fields.iter().find(|f| f.name == "Now").unwrap().value.plain_text(0);
        assert_eq!(now, "↓ 0 bit/s · ↑ 0 bit/s");
        let bot = execute(find("bot").unwrap(), &c, Frontend::Telegram, true).await;
        assert!(bot.plain_text().contains("Memory: 5.0 MiB"), "{}", bot.plain_text());
        let help = execute(find("help").unwrap(), &c, Frontend::Telegram, false).await;
        assert!(help.plain_text().contains("/id"));
    }
}
