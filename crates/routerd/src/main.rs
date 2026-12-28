//! routerd: LAN-side DHCPv4 server and caching DNS forwarder (with blocklists) for the UNO Q
//! router, on one or more LANs (e.g. the main Wi-Fi and an isolated guest Wi-Fi). Replaces
//! dnsmasq on the LAN; the WAN side, Wi-Fi and NAT stay with other daemons.

mod config;
mod dhcp;
mod dns;
// The IPv6 tasks are Linux only; elsewhere the pure parts are used by the tests alone.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod ipv6;
mod log;
// the kernel parts are Linux only; elsewhere the pure parts are used by the tests alone
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod neigh;
mod net;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod routes;
mod state;
mod status;

use config::{Config, Upstreams};
use state::{Shared, unix_now};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;
use tokio::net::{TcpListener, UdpSocket};
use tokio::signal::unix::{SignalKind, signal};

const USAGE: &str = "usage: routerd [--config PATH]      run (default /etc/routerd.toml)
       routerd --check-config PATH  validate a config file and print what it sets up
       routerd --leases [PATH]      print a lease file (default <state_dir>/leases)
       routerd --update-blocklists [PATH]  where blocklists go and how to refresh them
       routerd --version";

fn main() -> ExitCode {
    let started = Instant::now();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut config_path = PathBuf::from("/etc/routerd.toml");
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => {}
        ["--config", p] => config_path = PathBuf::from(p),
        ["--check-config", p] => return check_config(Path::new(p)),
        ["--leases"] => return print_leases(&default_state_dir(None).join("leases")),
        ["--leases", p] => return print_leases(Path::new(p)),
        ["--update-blocklists"] => return update_blocklists_help(Path::new("/etc/routerd.toml")),
        ["--update-blocklists", p] => return update_blocklists_help(Path::new(p)),
        ["--version"] => {
            println!("routerd {}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    }
    let cfg = match Config::load(&config_path) {
        Ok(c) => c,
        Err(e) => {
            error!("config: {e}");
            return ExitCode::from(2);
        }
    };
    let rt = match tokio::runtime::Builder::new_current_thread().enable_io().enable_time().build() {
        Ok(rt) => rt,
        Err(e) => {
            error!("runtime: {e}");
            return ExitCode::FAILURE;
        }
    };
    rt.block_on(run(cfg, config_path, started))
}

/// systemd's StateDirectory= (via $STATE_DIRECTORY) wins over the config's state_dir.
fn default_state_dir(cfg: Option<&Config>) -> PathBuf {
    if let Some(d) = std::env::var_os("STATE_DIRECTORY") {
        if let Some(first) = d.to_string_lossy().split(':').next().filter(|s| !s.is_empty()) {
            return PathBuf::from(first);
        }
    }
    cfg.map_or_else(|| PathBuf::from("/var/lib/routerd"), |c| c.state_dir.clone())
}

fn check_config(path: &Path) -> ExitCode {
    match Config::load(path) {
        Ok(c) => {
            println!("ok: {}", c.summary());
            if let Upstreams::ResolvConf(p) = &c.dns.upstreams {
                let list = std::fs::read_to_string(p).map(|t| config::parse_resolv_conf(&t, c.lan_ip)).unwrap_or_default();
                println!("upstreams now in {}: {:?}", p.display(), list);
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn print_leases(path: &Path) -> ExitCode {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("{}: {e}", path.display());
            return ExitCode::FAILURE;
        }
    };
    let now = unix_now();
    println!("{:<15}  {:<17}  {:<20}  expires", "address", "mac", "hostname");
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let [exp, mac, ip, host] = f.as_slice() else { continue };
        let left = exp.parse::<u64>().map_or("?".to_string(), |e| {
            if e > now { format!("in {}s", e - now) } else { "expired".to_string() }
        });
        println!("{ip:<15}  {mac:<17}  {host:<20}  {left}");
    }
    ExitCode::SUCCESS
}

fn update_blocklists_help(path: &Path) -> ExitCode {
    let lists = match Config::load(path) {
        Ok(c) => c.dns.blocking.lists.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
        Err(_) => vec![config::DEFAULT_BLOCKLISTS.to_string()],
    };
    println!("routerd reads blocklists from: {}", lists.join(", "));
    println!("Formats: hosts files (0.0.0.0 name), one domain per line, or ||domain^ rules.");
    println!("routerd does not download anything itself. Put the files there (as root), e.g.:");
    println!("  curl -fsSL -o /var/lib/routerd/blocklists/hosts.txt.new <list URL> && \\");
    println!("    mv /var/lib/routerd/blocklists/hosts.txt.new /var/lib/routerd/blocklists/hosts.txt");
    println!("routerd notices changed files within 30 s (or at once on: systemctl reload routerd).");
    println!("Enable blocking with [dns.blocking] enabled = true in {}.", path.display());
    ExitCode::SUCCESS
}

/// Loads the category lists the profiles use (on the blocking pool) and installs them.
async fn load_categories(shared: &Arc<Shared>, why: &str) {
    let names = shared.profiles().categories();
    let dir = shared.config().dns.category_dir.clone();
    if names.is_empty() && shared.categories().map.is_empty() {
        return;
    }
    let t0 = Instant::now();
    match tokio::task::spawn_blocking(move || dns::profile::Categories::load(&dir, &names)).await {
        Ok(c) => {
            let mut parts: Vec<String> = c.map.values().map(|x| format!("{} {}", x.name, if x.loaded { format!("{} domains", x.list.len()) } else { "missing".into() })).collect();
            parts.sort();
            if !parts.is_empty() {
                info!("categories ({why}): {} in {:.0} ms", parts.join(", "), t0.elapsed().as_secs_f64() * 1000.0);
            }
            for x in c.map.values().filter(|x| x.error.is_some()) {
                warn!("category {}: {}", x.name, x.error.as_deref().unwrap_or(""));
            }
            shared.set_categories(c);
        }
        Err(e) => warn!("categories: loading failed: {e}"),
    }
}

/// Berserk mode's lists: loaded when it is on, dropped when it is over. Every query checks the end
/// itself (`strict_at`); this only gives the memory back.
async fn load_strict(shared: &Arc<Shared>, why: &str) {
    let b = shared.config().dns.blocking.clone();
    if !b.strict_at(unix_now()) {
        if shared.strict().is_some() {
            shared.set_strict(None);
            info!("Berserk mode is over");
        }
        return;
    }
    let mut deny = b.deny.clone();
    deny.extend(config::STRICT_NAMES.map(String::from));
    match tokio::task::spawn_blocking(move || dns::block::Blocklist::build(&b.strict_lists, &deny, &b.allow)).await {
        Ok((list, r)) => {
            info!("Berserk mode ({why}): {} strict domains from {} files", list.len(), r.files);
            if r.files == 0 {
                warn!("Berserk mode: no strict lists on the router yet (sudo deploy blocklists)");
            }
            shared.set_strict(Some(list));
        }
        Err(e) => warn!("Berserk mode: loading the strict lists failed: {e}"),
    }
}

/// Builds the blocklist on the blocking pool and installs it (lists can be large).
async fn load_blocklist(shared: &Arc<Shared>, why: &str) {
    load_categories(shared, why).await;
    load_strict(shared, why).await;
    let cfg = shared.config();
    let b = cfg.dns.blocking.clone();
    if !b.enabled {
        shared.set_blocklist(dns::block::Blocklist::empty());
        return;
    }
    let t0 = Instant::now();
    match tokio::task::spawn_blocking(move || dns::block::Blocklist::build(&b.lists, &b.deny, &b.allow)).await {
        Ok((list, r)) => {
            info!(
                "blocklist ({why}): {} domains from {} files ({} lines, {} skipped) in {:.0} ms, {:.1} MB",
                list.len(),
                r.files,
                r.lines,
                r.skipped,
                t0.elapsed().as_secs_f64() * 1000.0,
                list.heap_bytes() as f64 / 1e6
            );
            for u in &r.unreadable {
                warn!("blocklist: {u}");
            }
            shared.set_blocklist(list);
        }
        Err(e) => warn!("blocklist: loading failed: {e}"),
    }
}

/// Every 2 s: re-read resolv.conf if it changed; every 30 s: reload blocklists whose files changed.
async fn tick_loop(shared: Arc<Shared>) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut n: u64 = 0;
    loop {
        tick.tick().await;
        n += 1;
        let changed = shared.upstreams().refresh(Instant::now(), false);
        if changed {
            info!("dns upstreams now {:?}", shared.upstreams().list());
        }
        if n % 15 == 0 {
            let names = shared.profiles().categories();
            let (dir, cats) = (shared.config().dns.category_dir.clone(), shared.categories());
            let stale = tokio::task::spawn_blocking(move || cats.stale(&dir, &names)).await.unwrap_or(false);
            if stale {
                load_categories(&shared, "files changed").await;
            }
            let cfg = shared.config();
            // on or over since the last look (also when the clock jumped)
            if cfg.dns.blocking.strict_at(unix_now()) != shared.strict().is_some() {
                load_strict(&shared, "clock").await;
            }
            if cfg.dns.blocking.enabled {
                let lists = cfg.dns.blocking.lists.clone();
                let current = shared.blocklist();
                let stale = tokio::task::spawn_blocking(move || current.sources_changed(&lists)).await.unwrap_or(false);
                if stale {
                    load_blocklist(&shared, "files changed").await;
                }
            }
        }
    }
}

/// DNS listeners (UDP + TCP) on a LAN address; IP_FREEBIND so the address may appear later.
fn dns_sockets(ip: Ipv4Addr) -> Result<(UdpSocket, TcpListener), String> {
    let addr = SocketAddrV4::new(ip, 53);
    let udp = net::udp(addr, None, false, true, false).map_err(|e| format!("DNS UDP {addr}: {e}"))?;
    let tcp = net::tcp_listener(addr, true).map_err(|e| format!("DNS TCP {addr}: {e}"))?;
    Ok((UdpSocket::from_std(udp).map_err(|e| e.to_string())?, TcpListener::from_std(tcp).map_err(|e| e.to_string())?))
}

/// DNS for a non-primary LAN: keeps retrying (every 5 s) until its sockets bind, and rebinds if
/// a listener fails. The primary LAN's DNS is bound in `run` and fails loudly instead.
async fn supervise_dns(shared: Arc<Shared>, idx: usize) {
    let lan = shared.lans[idx].lan.clone();
    let mut warned = false;
    loop {
        match dns_sockets(lan.ip) {
            Ok((udp, tcp)) => {
                warned = false;
                let u = tokio::spawn(dns::server::run_udp_on(shared.clone(), idx, Arc::new(udp)));
                let t = tokio::spawn(dns::server::run_tcp_on(shared.clone(), idx, tcp));
                let r = tokio::select! { r = u => r, r = t => r };
                warn!("dns lan {}: listener ended: {r:?}; rebinding", lan.name);
            }
            Err(e) if !warned => {
                warned = true;
                warn!("dns lan {}: {e}; retrying every 5 s", lan.name);
            }
            Err(_) => {}
        }
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    }
}

/// systemd's service watchdog (`WatchdogSec=` in the unit): pinged by a task on this
/// single-threaded runtime, so anything that blocks the runtime (and with it DNS and DHCP) stops
/// the pings, and systemd restarts routerd.
fn spawn_service_watchdog() {
    let Some(mut w) = sdnotify::Watchdog::from_env() else { return };
    info!("service watchdog: pinging systemd every {:.0} s", w.every().as_secs_f64());
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(w.every());
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tick.tick().await;
            if let Some(e) = w.ping_now() {
                warn!("service watchdog: cannot reach systemd: {e}");
            }
        }
    });
}

async fn run(cfg: Config, config_path: PathBuf, started: Instant) -> ExitCode {
    spawn_service_watchdog();
    // Without SO_BINDTODEVICE the DHCP server would answer on every interface of the machine
    // (e.g. a developer laptop's home network), so the daemon only runs on Linux.
    if !cfg!(target_os = "linux") {
        error!("routerd serves DHCP only on Linux (SO_BINDTODEVICE); this build is for tests and --check-config");
        return ExitCode::FAILURE;
    }
    let state_dir = default_state_dir(Some(&cfg));
    if let Err(e) = std::fs::create_dir_all(&state_dir) {
        error!("state directory {}: {e}", state_dir.display());
        return ExitCode::FAILURE;
    }
    let run_dir = status::runtime_dir();
    if let Err(e) = std::fs::create_dir_all(&run_dir) {
        warn!("runtime directory {}: {e} (no status file)", run_dir.display());
    }
    let status_path = run_dir.join("status.json");
    let lease_path = state_dir.join("leases");
    let shared = Shared::new(cfg.clone(), lease_path.clone());
    for l in &shared.lans {
        match l.leases().load(&l.lease_path) {
            Ok(n) => info!("loaded {n} leases from {}", l.lease_path.display()),
            Err(e) => warn!("leases {}: {e} (starting empty)", l.lease_path.display()),
        }
    }

    // The primary LAN's DNS sockets must bind now: a conflict (another DNS server on the port)
    // is a configuration error and stops routerd loudly.
    let (dns_udp, dns_tcp) = match dns_sockets(cfg.lan_ip) {
        Ok(s) => s,
        Err(e) => {
            error!("{e}");
            return ExitCode::FAILURE;
        }
    };
    let (Ok(mut term), Ok(mut int), Ok(mut hup)) =
        (signal(SignalKind::terminate()), signal(SignalKind::interrupt()), signal(SignalKind::hangup()))
    else {
        error!("cannot install signal handlers");
        return ExitCode::FAILURE;
    };

    let upstreams = shared.upstreams().list().len();
    info!(
        "routerd {} ready in {:.1} ms: {} ({} upstream{} now)",
        env!("CARGO_PKG_VERSION"),
        started.elapsed().as_secs_f64() * 1000.0,
        cfg.summary(),
        upstreams,
        if upstreams == 1 { "" } else { "s" }
    );
    if upstreams == 0 {
        warn!("no upstream DNS servers yet; non-local names get SERVFAIL until resolv.conf lists one");
    }

    // DHCP on every LAN (each waits for its interface), DNS on the other LANs (retrying).
    for idx in 0..shared.lans.len() {
        tokio::spawn(dhcp::server::supervise(shared.clone(), idx));
        if idx > 0 {
            tokio::spawn(supervise_dns(shared.clone(), idx));
        }
    }
    let mut udp_task = tokio::spawn(dns::server::run_udp_on(shared.clone(), 0, Arc::new(dns_udp)));
    let mut tcp_task = tokio::spawn(dns::server::run_tcp_on(shared.clone(), 0, dns_tcp));
    tokio::spawn(status::persist_loop(shared.clone(), status_path.clone()));
    tokio::spawn(tick_loop(shared.clone()));
    tokio::spawn(neighbour_loop(shared.clone()));
    #[cfg(target_os = "linux")]
    tokio::spawn(route_loop(shared.clone()));
    #[cfg(target_os = "linux")]
    let v6 = ipv6::run::spawn(shared.clone(), state_dir.clone());
    load_blocklist(&shared, "start").await;

    let code = loop {
        tokio::select! {
            _ = term.recv() => { info!("SIGTERM: stopping"); break 0u8 }
            _ = int.recv() => { info!("SIGINT: stopping"); break 0 }
            _ = hup.recv() => {
                reload(&shared, &config_path);
                load_blocklist(&shared, "SIGHUP").await;
            }
            r = &mut udp_task => { error!("DNS UDP task ended: {r:?}"); break 1 }
            r = &mut tcp_task => { error!("DNS TCP task ended: {r:?}"); break 1 }
        }
    };
    #[cfg(target_os = "linux")]
    if let Some(h) = v6 {
        h.shutdown().await; // final RAs: "no longer a default router"
    }
    status::flush_blocking(&shared, &status_path);
    let c = shared.cache();
    info!(
        "dns cache: {} entries, {} hits, {} misses; {} blocked",
        c.len(),
        c.hits,
        c.misses,
        shared.blocked.load(std::sync::atomic::Ordering::Relaxed)
    );
    ExitCode::from(code)
}

/// Keeps the neighbour table (client address -> MAC) fresh while profiles exist: at once, then
/// every 10 s, and 100 ms and 1 s after a client could not be identified.
async fn neighbour_loop(shared: Arc<Shared>) {
    use std::time::Duration;
    let mut rounds: &[u64] = &[0];
    loop {
        if !shared.profiles().is_empty() {
            for &ms in rounds {
                tokio::time::sleep(Duration::from_millis(ms)).await;
                let r = tokio::task::spawn_blocking(neigh::dump).await;
                let now = Instant::now();
                let mut n = shared.neighbours.lock().unwrap_or_else(|e| e.into_inner());
                match r {
                    Ok(Ok(entries)) => n.set(entries, now),
                    Ok(Err(e)) => {
                        if n.ok || n.dumps == 0 {
                            warn!("neighbour table: {e} (IPv6 clients are not matched to their profiles)");
                        }
                        n.failed(now);
                    }
                    Err(_) => n.failed(now),
                }
            }
        }
        // at most one burst per 200 ms, however many clients miss
        tokio::time::sleep(Duration::from_millis(200)).await;
        rounds = tokio::select! {
            _ = shared.neigh_wanted.notified() => &[100, 900],
            _ = tokio::time::sleep(Duration::from_secs(10)) => &[0],
        };
    }
}

/// Every 2 s: the static routes (`[[route]]`) in the kernel's main table, re-added when missing
/// (the kernel drops them when the LAN interface loses its address), removed when unconfigured.
#[cfg(target_os = "linux")]
async fn route_loop(shared: Arc<Shared>) {
    let mut k = Some(routes::Rtnl::new());
    let mut had_routes = true; // the first tick also removes leftovers of a previous run
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
    loop {
        tick.tick().await;
        let cfg = shared.config();
        if cfg.routes.is_empty() && !had_routes {
            continue;
        }
        had_routes = !cfg.routes.is_empty();
        let lans: Vec<String> = shared.lans.iter().map(|l| l.lan.interface.clone()).collect();
        let want = routes::wants(&cfg.routes, |i| lans.get(i).map(|n| (n.clone(), routes::ifindex(n))));
        let mut kern = k.take().unwrap_or_else(routes::Rtnl::new);
        let res = tokio::task::spawn_blocking(move || {
            let st = routes::reconcile(&mut kern, &want);
            (kern, st)
        })
        .await;
        match res {
            Ok((kern, st)) => {
                k = Some(kern);
                let mut cur = shared.route_states.lock().unwrap_or_else(|e| e.into_inner());
                for (i, s) in st.iter().enumerate() {
                    if cur.get(i) != Some(s) {
                        let r = &cfg.routes[i];
                        info!("static route {} via {}: {}", r.dest_text(), r.gateway, s.text());
                    }
                }
                *cur = st;
            }
            Err(e) => warn!("static routes: {e}"),
        }
    }
}

fn reload(shared: &Shared, path: &Path) {
    match Config::load(path) {
        Ok(new) => {
            if let Some(field) = shared.config().restart_fields_differ(&new) {
                warn!("SIGHUP: {field} changed; restart routerd to apply it (running configuration kept)");
                return;
            }
            shared.apply(new);
            info!("SIGHUP: reloaded: {}", shared.config().summary());
        }
        Err(e) => warn!("SIGHUP: not reloaded: {e}"),
    }
}
