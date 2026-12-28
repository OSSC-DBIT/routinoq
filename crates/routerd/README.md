# routerd

LAN-side router daemon for the Arduino UNO Q router: a **DHCPv4 server** and a **caching DNS
forwarder with blocklists** in one small Rust process, on one or more LANs (the main Wi-Fi and an
isolated guest Wi-Fi). It takes over the jobs dnsmasq does on the LAN (NetworkManager's "shared"
mode runs dnsmasq for exactly these), plus ad/tracker blocking.

What stays elsewhere:
- Wi-Fi AP and WPA2/WPA3: wpa_supplicant/hostapd (C).
- WAN DHCP client: NetworkManager on the USB Ethernet.
- Forwarding, NAT and firewall: the kernel (nftables).

## What it does

**LANs:** the top-level `lan_interface`/`lan_address`/`[dhcp]` keys define LAN `lan`; each
`[[lan]]` table adds one (e.g. `name = "guest"`: interface `wlan0g`, 10.43.0.1/24 by default).
Every LAN has its own DHCP socket, pool, lease file and DNS listeners. A LAN whose interface does
not exist yet does not hold up the others: routerd polls every 3 s and starts serving it when it
appears, and rebinds when an interface is removed or recreated.

**DHCP** (UDP 0.0.0.0:67 per LAN, bound to its interface with SO_BINDTODEVICE):
- Handles DISCOVER/OFFER and REQUEST in the selecting, init-reboot, renewing and rebinding states, answering ACK or NAK.
- Handles RELEASE, DECLINE (the address is skipped for 10 min) and INFORM.
- Authoritative for the LAN: it NAKs addresses it cannot give, so clients moving between networks recover at once.
- Addresses are stable per MAC. Static leases are supported.
- When the pool is full it reclaims the longest-expired lease.
- Leases persist in `<state_dir>/leases` (LAN `lan`) and `<state_dir>/leases.<name>` (other LANs), one line each: `expires mac ip hostname`. Writes are atomic (temp file, fsync, rename) and run on a background thread, never on the thread that answers queries.
- Client hostnames (option 12) are sanitized into DNS labels.
- Not supported: relays (giaddr), the client-id option (leases are keyed by MAC), option overload.

**DNS** (UDP and TCP on each LAN address, port 53; IP_FREEBIND, so a LAN address may appear later):
- **Local answers:** `router.lan`, `<client>.lan`, PTR records inside the LAN, and `localhost`.
- **Service watchdog:** with `WatchdogSec=` in the unit (routerd.service: 30 s), a task on routerd's
  single-threaded runtime sends `WATCHDOG=1` to systemd (crate `sdnotify`); anything that blocks the
  runtime stops it, and systemd restarts routerd.
- **Fixed names:** `[[dns.host]]` (`name = "server"`, `ip = "10.55.0.1"`) answers `server.lan` (and
  `server`) with an address outside the LANs, on every LAN, with its PTR record: the upstream server.
- **One view per LAN:** a query is answered from the LAN it arrived on. `router.lan` is that LAN's router address, and only that LAN's clients resolve: guest clients never see main-LAN names and vice versa.
- **Never sent upstream:** single-label A/AAAA names and reverse lookups for private ranges. These get NXDOMAIN, like dnsmasq's `domain-needed` and `bogus-priv`.
- **Negative answers** carry an SOA for negative caching.
- **Forwarding** queries the configured upstreams or the ones in `/etc/resolv.conf`; the file is re-read when it changes.
- **Upstream queries:**
  - Each attempt uses a new socket on a random ephemeral port and a new random query ID from the OS CSPRNG.
  - A reply must come from that upstream, carry that ID and repeat the question; anything else is ignored.
  - TC answers are retried over TCP.
  - SERVFAIL, REFUSED and timeouts fail over to the next upstream.
  - Client EDNS options (cookies, client subnet) are not passed upstream.
- **Blocking** (`[dns.blocking]`, off by default; per LAN with `lans = [...]`):
  - Lists come from files only (`/var/lib/routerd/blocklists/*.txt` by default): hosts files (`0.0.0.0 name`), one domain per line, or `||domain^` rules (`@@||domain^` allows). Comments, wildcards, paths and other adblock options are skipped. List entries need at least two labels.
  - Blocking a name blocks everything under it. `allow` names (and everything under them) are never blocked; `deny` adds names.
  - Answer: NXDOMAIN (default) or `null` (0.0.0.0 for A, :: for AAAA, no data for other types). Local names are answered before the blocklist, so they are never blocked.
  - Storage: one 64-bit SipHash (random keys per load) per domain in a sorted array: 8 bytes per domain. 200k domains = 1.6 MB, built in ~40 ms and ~72 ns per lookup on an Apple M-series core (expect several times that on the board's A53). An unlisted name could match by accident with probability ~(suffixes × domains)/2^64 per query, i.e. never in practice.
  - Lists are reloaded on SIGHUP and when the files change (checked every 30 s), on a background thread; the old list keeps answering until the new one is ready. Blocked queries are counted.
  - `routerd --update-blocklists` prints where the lists go and how to refresh them (routerd downloads nothing).
- **Berserk mode** (`[dns.blocking] strict_until`, a unix time): until then the lists in `strict_lists`
  (`/var/lib/routerd/strict/*.txt` by default, much stricter) block for every device on every LAN, on top of the usual
  list; `allow` still wins. Four names are always part of it: Firefox's canary `use-application-dns.net`, Apple's
  relay `mask.icloud.com` and `mask-h2.icloud.com`, and `resolver.arpa` (how devices find encrypted resolvers). Every query
  checks the end, so it needs nobody to stop it; the lists are in memory only while it is on (283,560 names: routerd's peak
  is 10 MB). The other half is rfw's `[berserk]`; the admin page sets both.
- **Per-client profiles** (`[[dns.profile]]`, the parental-control content filter): a profile
  lists devices by MAC and blocks, for them only, the names in fixed **categories** (`adult`,
  `gambling`, `social`, `fakenews`: `<category_dir>/<name>.txt`, default
  `/var/lib/routerd/categories`, downloaded by the blocklists timer; never a path from the config),
  its own `block` names, and it can `allow` names, which then win over everything (the global list,
  the categories, `block`). `safesearch = true` answers Google (`google.<tld>`, `www.google.<tld>`),
  Bing, YouTube (www, m, youtubei/youtube.googleapis.com, youtube-nocookie) and DuckDuckGo with a
  CNAME to their SafeSearch front end (`forcesafesearch.google.com`, `strict.bing.com`,
  `restrict.youtube.com`, `safe.duckduckgo.com`) plus that host's A/AAAA records, resolved and
  cached under the front end's own name; other types for those names (HTTPS/SVCB) get no data, so
  clients do not take address hints for the normal site.
  - **Order:** local names (never blocked), the profile (allow, then block + categories), the
    global list (unless the profile allows the name), SafeSearch, then the shared cache. The
    filters run before the cache, so one client's answer never reaches another.
  - **Who asks:** the query's source address, mapped to a MAC through the LAN's lease table (IPv4,
    dynamic and static leases) or the kernel's neighbour table (IPv6, which phones use through
    RDNSS, and IPv4 hosts with a fixed address): an RTM_GETNEIGH dump at start, every 10 s and
    100 ms / 1 s after a miss. An IPv6 source the table does not know yet (a new privacy address)
    gets SERVFAIL once while the table is readable: answering makes the kernel learn its MAC, so
    the retry is identified and filtered; it is never answered unfiltered. An unknown IPv4 source
    is treated as a device without a profile.
  - Missing category files block nothing and are reported (status file, log); lists are reloaded
    on SIGHUP and when their files change (checked every 30 s). Counters per profile.
- **Static routes** (`[[route]]`): IPv4 or IPv6 networks behind a host on a LAN (`dest`,
  `gateway`, optional `metric`, `lan` for an IPv6 link-local gateway). routerd adds them with its
  own rtnetlink protocol (82, `proto 82` in `ip route`), checks the main table every 2 s, re-adds a
  route the kernel dropped (a LAN interface losing its address drops every route through it: apd
  re-creates wlan0's address on each Wi-Fi restart) and removes its own routes that are no longer
  configured (also leftovers at start). Routes of anyone else are never touched. A gateway that is
  not on a connected network yet is "waiting" and retried. SIGHUP applies changes; at stop the
  routes stay (forwarding continues).
- **Cache:** keyed by name, type, class and the DO/CD bits, with CLOCK (second-chance) eviction: a hit only sets a bit, no reordering or copying.
  - TTLs are clamped (`min_ttl`/`max_ttl`), and record TTLs count down while cached.
  - NXDOMAIN/NODATA are cached only with an SOA, capped at `negative_ttl_max`.
  - SERVFAIL and truncated answers are never cached.
- **UDP size limit:** responses larger than the client accepts (512 bytes, or its EDNS size up to 1232) are replaced by a TC answer.
- **Malformed packets** are dropped silently; logging of them is rate-limited.
- **Parser:** a hand-written, bounds-checked DNS parser. Compression pointers must point before the current name segment, so they cannot loop. Names are limited to 255 bytes.

**IPv6** (`[ipv6]`; without the section routerd is IPv4 only):
- **Prefixes:** every IPv6 LAN gets a /64: subnet `ipv6.subnet.<lan>` (default: the LAN's
  position, so lan 0, guest 1) of the prefix wand gets delegated (read from wand's
  `/run/wand/state.json`), else of a ULA /48 (RFC 4193, random, generated once into
  `<state_dir>/ula-prefix`). A /64 delegation serves subnet 0 only; other LANs keep the ULA.
  `ula = "always"` advertises the ULA next to the delegated prefix too.
- **Router advertisements** (RFC 4861/8106) on each LAN from its link-local address: the prefix
  (on-link, autonomous: SLAAC), MTU, source link-layer address, RDNSS (the router's address on
  that LAN) and DNSSL (the `domain`). M and O flags are off. Unsolicited every 200-600 s
  (`ra_interval_s`), the first three within 16 s; RS answered within 0.5 s, at most one multicast
  RA per 3 s; any change is advertised at once. A final RA with router lifetime 0 at stop.
- **Default router or not:** router lifetime 0 while the WAN has no IPv6 default route (the
  kernel's routing table is checked every 2 s; RFC 7084 L-4), else 3 x `ra_interval_s`.
- **Lifetimes:** at most 2700 s preferred / 5400 s valid (RFC 9096), never longer than the
  delegation's remaining lifetimes.
- **Renumbering:** a prefix that stops being current (a new delegated prefix, the delegation
  expired or withdrawn, failover to another WAN) is advertised with preferred lifetime 0 and a
  valid lifetime counting down from at most 2 h (RFC 7084 L-13), then its address is removed.
  When wand's file is missing (wand restarting), the last prefix is kept until it expires.
- **The router's addresses** `<prefix>::1/64` are added over rtnetlink (no DAD, IFA_PROTO 0x52
  so routerd only ever removes its own); DNS listens on them (UDP+TCP 53, like the IPv4 ones).
- **DNS:** `router.lan` has AAAA records (that LAN's current router addresses) and PTR records;
  reverse lookups under fc00::/7 and fe80::/10 stay local (NXDOMAIN).
- **Stateless DHCPv6** (`dhcpv6`, default on): Information-Request is answered with the DNS
  server and domain (refresh 1800 s); nothing is assigned. Guests: their own /64, kept away from
  the LAN by rfw.
- **Needs** CAP_NET_ADMIN (routerd.service grants it), IPv6 forwarding and IPv6 enabled on the
  LAN interfaces (`rfw sysctl` with `[defaults] ipv6 = true`).

**Process:**
- **Runtime and memory:** single-threaded tokio runtime. At most 256 upstream queries and 32 TCP connections at once.
- **Signals:** SIGTERM saves the leases and exits. SIGHUP reloads the config: static leases, DNS settings, upstreams and blocking (and re-reads the lists). A change to a LAN's interface, address or pool, the LAN list, or state_dir needs a restart and is refused with a log line.
- **Status file:** `$RUNTIME_DIRECTORY/status.json` (`/run/routerd/status.json`), mode 0644, the shape in `docs/status-files.md`: LANs, live leases per LAN, upstreams, cache and blocking counters; with profiles also `profiles` (devices, categories, SafeSearch, counters), `categories` (loaded, domains, error) and `neighbours`; with `[[route]]` also `routes` (state per route). Rewritten every 5 s and on every lease change, atomically, on a background thread.
- **Logs:** one line each on stderr, with syslog priority prefixes when running under journald. Set `ROUTERD_DEBUG=1` for debug lines, including OFFERs.
- **Startup timing:** routerd logs `ready in X ms` at startup and `first ACK X ms after start`.

```
routerd [--config PATH]               run (default /etc/routerd.toml)
routerd --check-config PATH           validate and print what it sets up (also ExecStartPre)
routerd --leases [PATH]               print a lease file (leases.guest for the guest LAN)
routerd --update-blocklists [PATH]    where blocklists go and how to refresh them
```

The daemon refuses to run on non-Linux builds. Without SO_BINDTODEVICE it would answer DHCP on every interface of the machine.

## Configuration

See [`routerd.toml.example`](routerd.toml.example). The minimum:

```toml
lan_interface = "wlan0"
lan_address = "10.42.0.1/24"
[dhcp]
pool_start = "10.42.0.100"
pool_end = "10.42.0.199"
```

A guest LAN and blocking:

```toml
[[lan]]
name = "guest"            # defaults: wlan0g, 10.43.0.1/24, pool .100-.199, 3600 s, isolated

[dns.blocking]
enabled = true
lists = ["/var/lib/routerd/blocklists/*.txt"]
allow = ["cdn.example.com"]
response = "nxdomain"
lans = ["lan", "guest"]
```

Every field is validated and errors name the field. The checks include:
- profiles: names `[a-z0-9_-]{1,32}`, unique, at most 16; at most 64 MACs each and a MAC in one
  profile only; categories from the fixed list; `block`/`allow` domain names, at most 1000 each;
- routes: at most 32; `dest` a network with zero host bits, never a default route, link-local,
  multicast or loopback, no overlap with a LAN subnet; an IPv4 gateway inside a LAN (not the router,
  network or broadcast address); `lan` required for an IPv6 link-local gateway; metric 0..=65535;
- the pool is inside the subnet and does not contain `lan_address`;
- MACs, IPs and names are unique;
- labels are valid;
- an upstream that points at routerd itself is refused as a loop;
- LAN names and interfaces are unique and LAN subnets do not overlap.

## Running it next to NetworkManager (AP mode, no NM dnsmasq)

The AP connection uses `ipv4.method manual`, not `shared`. That stops NetworkManager from starting its dnsmasq. routerd also fails loudly at start if something else already holds :53, because its DNS socket does not set SO_REUSEADDR.

```sh
nmcli con add type wifi ifname wlan0 con-name lan-ap autoconnect yes ssid '<ssid>' \
  802-11-wireless.mode ap 802-11-wireless.band bg 802-11-wireless.channel 6 \
  wifi-sec.key-mgmt wpa-psk wifi-sec.psk '<passphrase>' \
  ipv4.method manual ipv4.addresses 10.42.0.1/24 ipv6.method disabled
```

- **Forwarding and NAT** are not routerd's job: `net.ipv4.ip_forward=1` plus an nftables masquerade rule on the WAN interface. In "shared" mode NetworkManager sets these up; in manual mode they must be added.
- **Install:**
  - binary: `/usr/local/bin/routerd`
  - config: `/etc/routerd.toml` (mode 0644)
  - unit: `routerd.service` → `/etc/systemd/system/`. Adjust `wlan0` in `BindsTo=`/`After=` if needed.
  - then `systemctl enable --now routerd`
- **Hardening:** the unit runs as a DynamicUser with only CAP_NET_BIND_SERVICE and CAP_NET_RAW, a strict read-only filesystem, a syscall filter and MemoryDenyWriteExecute.

Cross-build on the Mac (no other toolchain needed):

```sh
cargo zigbuild -p routerd --release --target aarch64-unknown-linux-gnu.2.36
# -> target/aarch64-unknown-linux-gnu/release/routerd (stripped, links only libc.so.6)
```

## Benchmark plan (against the dnsmasq baseline)

The baseline is the same AP in NetworkManager "shared" mode (dnsmasq). The candidate is `ipv4.method manual` plus routerd, with the same client devices. Every boot is a cold boot. Results go to `results/` as text, like the boot reports.

| Metric | How | Notes |
|---|---|---|
| Startup to serving | journal timestamps: unit start → `ready in X ms` (routerd), unit start → dnsmasq "started" | also `systemd-analyze blame` |
| Startup to first lease | power-on → first DHCP ACK (routerd logs `first ACK X ms after start`; dnsmasq logs DHCPACK) | one client reconnecting during boot |
| DHCP lease latency | client side: time from Wi-Fi association to an address (Mac `ipconfig set en0 DHCP`, phone reconnect); server side: DISCOVER→ACK journal stamps (`ROUTERD_DEBUG=1`) | 20 reconnects, median and p95 |
| DNS latency, cached | from a LAN client: `dig @10.42.0.1 <name>` repeated for 200 names already cached | p50/p95/p99 |
| DNS latency, uncached | first lookups of 200 distinct names (fresh cache after restart) | same upstream for both |
| RSS | `/proc/<pid>/smaps_rollup` (Pss/Rss) at idle and after 10k queries | dnsmasq: its process, not NetworkManager |
| CPU | `/proc/<pid>/stat` utime+stime delta over a fixed load (e.g. 50 qps for 60 s) | same load for both |
| Binary/disk | stripped size; packages removable once dnsmasq is unused | |

## Latency stalls (investigated)

Under 4 concurrent clients the first build showed rare ~4 ms worst-case answers (dnsmasq: 1.2 ms),
with p99 already better. Causes found in the code, all fixed:
- **Lease-file writes on the runtime thread.** Every DHCP bind wrote the lease file with two
  fsyncs (file and directory) on the single thread that also answers DNS; on eMMC an fsync takes
  milliseconds, so every DNS query waited. Writes now happen on tokio's blocking pool, coalesced.
- **Per-hit LRU bookkeeping.** Each cache hit removed and re-inserted a BTreeMap entry, cloned the
  key and copied the stored message and its scan. CLOCK eviction makes a hit a bit-set, and the
  client answer is built straight from the stored bytes.
- **resolv.conf polling in the query path.** The stat/re-read moved to a 2 s background tick.
A remaining candidate is outside routerd: the benchmark itself ran 4 client threads plus routerd
on 4 cores, so the scheduler can preempt routerd for a slice. Re-measure with `system/router-ab`.

## Known limitations

- **Queries:** identical queries in flight are not merged, and an uncached query uses one socket per upstream attempt.
- **No DNS rebinding filter** (dnsmasq's `stop-dns-rebind`) and no DNSSEC validation; DO and CD are passed through.
- **IPv6 on the LANs is SLAAC only:** no stateful DHCPv6 (addresses), no prefix delegation to
  downstream routers, no AAAA for DHCP clients (their SLAAC addresses are not known to routerd).
  The RS hop-limit-255 check is not done (it needs ancillary data; a forged RS only brings the
  next RA forward, which is rate limited).
- **IPv6 config changes need a restart** (SIGHUP refuses them), and turning `[ipv6]` off leaves
  the router's IPv6 addresses until their lifetimes run out (at most 90 min).
- **Wall-clock lease times:** the board has no RTC, so a large clock jump at NTP sync can expire leases early. Clients just renew.
- **No sd_notify readiness:** `Type=exec` is used for now.
