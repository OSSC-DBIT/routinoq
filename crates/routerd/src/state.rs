//! State shared by the DHCP and DNS tasks. Locks are std mutexes held only for short,
//! non-awaiting sections; file I/O never happens under them or on the hot path.

use crate::config::{Config, Lan};
use crate::dhcp::leases::LeaseDb;
use crate::dns::block::Blocklist;
use crate::dns::cache::Cache;
use crate::dns::forward::UpstreamSet;
use crate::dns::profile::{Categories, Profiles};
use crate::neigh::{Neighbours, Who};
use crate::routes::State as RouteState;
use std::net::IpAddr;
use crate::ipv6::V6Snapshot;
use std::net::Ipv6Addr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{Notify, Semaphore, watch};

/// Upstream queries in flight at once; more are dropped (clients retry).
pub const MAX_INFLIGHT: usize = 256;
/// Concurrent DNS-over-TCP connections.
pub const MAX_TCP: usize = 32;

/// One served LAN: its configuration at start (sockets/pools need a restart to change) and its
/// lease table, persisted to its own file.
pub struct LanState {
    pub lan: Lan,
    leases: Mutex<LeaseDb>,
    pub lease_path: PathBuf,
}

impl LanState {
    pub fn leases(&self) -> MutexGuard<'_, LeaseDb> {
        lock(&self.leases)
    }
}

pub struct Shared {
    cfg: RwLock<Arc<Config>>,
    pub lans: Vec<LanState>,
    cache: Mutex<Cache>,
    upstreams: Mutex<UpstreamSet>,
    blocklist: RwLock<Arc<Blocklist>>,
    /// Berserk mode's lists; None while it is off.
    strict: RwLock<Option<Arc<Blocklist>>>,
    pub dns_slots: Arc<Semaphore>,
    pub tcp_slots: Arc<Semaphore>,
    pub started: Instant,
    pub blocked: AtomicU64,
    /// Signalled when a lease table changed and must be written out (by the persist task).
    pub leases_changed: Notify,
    /// IPv6 on the LANs (written by the IPv6 manager; empty when IPv6 is off).
    pub v6: watch::Sender<Arc<V6Snapshot>>,
    /// Per-client filtering profiles (`[[dns.profile]]`) and the category lists they use.
    profiles: RwLock<Arc<Profiles>>,
    categories: RwLock<Arc<Categories>>,
    /// Client address -> MAC from the kernel's neighbour table (for the profiles).
    pub neighbours: Mutex<Neighbours>,
    /// Signalled when a client could not be identified: read the neighbour table soon.
    pub neigh_wanted: Notify,
    /// State of each `[[route]]` (same order as the config), written by the route task.
    pub route_states: Mutex<Vec<RouteState>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn unix_now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Lease file of LAN `name`: the primary keeps the original `leases` file.
pub fn lease_file(primary: &Path, index: usize, name: &str) -> PathBuf {
    if index == 0 { primary.to_path_buf() } else { primary.with_file_name(format!("leases.{name}")) }
}

impl Shared {
    pub fn new(cfg: Config, lease_path: PathBuf) -> Arc<Shared> {
        let lans = cfg
            .lans
            .iter()
            .enumerate()
            .map(|(i, l)| LanState {
                lan: l.clone(),
                leases: Mutex::new(LeaseDb::new(&l.dhcp, l.net(), l.ip)),
                lease_path: lease_file(&lease_path, i, &l.name),
            })
            .collect();
        let cfg_profiles = cfg.dns.profiles.clone();
        let cache = Cache::new(cfg.dns.cache_size);
        let upstreams = UpstreamSet::new(&cfg.dns.upstreams, cfg.lan_ip);
        Arc::new(Shared {
            cfg: RwLock::new(Arc::new(cfg)),
            lans,
            cache: Mutex::new(cache),
            upstreams: Mutex::new(upstreams),
            blocklist: RwLock::new(Arc::new(Blocklist::empty())),
            strict: RwLock::new(None),
            dns_slots: Arc::new(Semaphore::new(MAX_INFLIGHT)),
            tcp_slots: Arc::new(Semaphore::new(MAX_TCP)),
            started: Instant::now(),
            blocked: AtomicU64::new(0),
            leases_changed: Notify::new(),
            v6: watch::channel(Arc::new(V6Snapshot::default())).0,
            profiles: RwLock::new(Arc::new(Profiles::build(&cfg_profiles, None))),
            categories: RwLock::new(Arc::new(Categories::default())),
            neighbours: Mutex::new(Neighbours::default()),
            neigh_wanted: Notify::new(),
            route_states: Mutex::new(Vec::new()),
        })
    }

    pub fn v6(&self) -> Arc<V6Snapshot> {
        self.v6.borrow().clone()
    }

    /// The router's current IPv6 addresses on LAN `idx` (empty without IPv6).
    pub fn router_ip6(&self, idx: usize) -> Vec<Ipv6Addr> {
        self.v6.borrow().router_addrs(idx)
    }

    pub fn config(&self) -> Arc<Config> {
        self.cfg.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn cache(&self) -> MutexGuard<'_, Cache> {
        lock(&self.cache)
    }

    pub fn upstreams(&self) -> MutexGuard<'_, UpstreamSet> {
        lock(&self.upstreams)
    }

    pub fn blocklist(&self) -> Arc<Blocklist> {
        self.blocklist.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_blocklist(&self, b: Blocklist) {
        *self.blocklist.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(b);
    }

    pub fn strict(&self) -> Option<Arc<Blocklist>> {
        self.strict.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_strict(&self, b: Option<Blocklist>) {
        *self.strict.write().unwrap_or_else(|e| e.into_inner()) = b.map(Arc::new);
    }

    pub fn profiles(&self) -> Arc<Profiles> {
        self.profiles.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn categories(&self) -> Arc<Categories> {
        self.categories.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_categories(&self, c: Categories) {
        *self.categories.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(c);
    }

    /// The device that sent a query from `ip` on LAN `idx`: the lease table (IPv4), else the
    /// neighbour table. A miss asks for a fresh neighbour dump.
    pub fn client(&self, idx: usize, ip: IpAddr, now: u64) -> Who {
        let ip = crate::neigh::canonical(ip);
        if let IpAddr::V4(v4) = ip {
            if let Some(m) = self.lans.get(idx).and_then(|l| l.leases().mac_of(v4, now)) {
                return Who::Mac(m);
            }
        }
        if let Some(m) = lock(&self.neighbours).get(ip) {
            return Who::Mac(m);
        }
        self.neigh_wanted.notify_one();
        Who::Unknown
    }

    /// Whether the last neighbour dump worked (an unidentified IPv6 client is refused only then).
    pub fn neigh_ok(&self) -> bool {
        lock(&self.neighbours).ok
    }

    pub fn count_blocked(&self) {
        self.blocked.fetch_add(1, Ordering::Relaxed);
    }

    /// SIGHUP: apply a new config whose network settings are unchanged.
    pub fn apply(&self, new: Config) {
        for (st, l) in self.lans.iter().zip(&new.lans) {
            st.leases().set_statics(&l.dhcp.statics);
        }
        {
            let mut c = self.cache();
            if new.dns.cache_size != self.config().dns.cache_size {
                c.resize(new.dns.cache_size);
            }
            c.clear();
        }
        *self.upstreams() = UpstreamSet::new(&new.dns.upstreams, new.lan_ip);
        let p = Profiles::build(&new.dns.profiles, Some(&self.profiles()));
        *self.profiles.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(p);
        *self.cfg.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(new);
    }
}
