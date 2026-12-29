# wand: the router's WAN manager

`wand` brings up the UNO Q router's uplinks, and replaces **NetworkManager** (for the WAN links)
and **systemd-timesyncd**. In OpenWrt terms it does the WAN half of `netifd`, plus `mwan3` and
an NTP client:

- **Links:** it watches the links over rtnetlink and sets up the configured WAN interfaces.
  `usb0` is the USB-C gadget to the server, `enx*` is a USB Ethernet adapter.
- **Addresses:** it runs a DHCPv4 client on each one, or applies a static address.
- **Routes:** it keeps one default route per usable WAN. The active WAN gets the lowest metric,
  and the others stay ready as backups.
- **Failover:** it pings probe targets through each WAN, and fails over or back with hysteresis.
- **DNS:** it writes `resolv.conf` from the active WAN. `routerd` and the system resolver follow it.
- **Time:** it syncs the clock with SNTP. The board has no RTC, so wand saves the time every 5
  minutes, not just at each hourly sync: power cuts are the usual shutdown here. It also sets the mtime
  of systemd's epoch file (`epoch_file`, default `/var/lib/systemd/timesync/clock`). PID 1 (systemd
  257) moves the clock forward to that time first thing at boot, before any unit or timer runs.
  Before this change the file was frozen, because timesyncd is off, so on 2026-12-16 the board booted
  with a 2-day-old clock until wand started. Unsynced, wand only moves either file forward.
  The epoch file must exist and belong to root (`deploy harden`); otherwise wand logs one warning and
  keeps working.
- **Service watchdog:** with `WatchdogSec=` in the unit (wand.service: 30 s), wand sends
  `WATCHDOG=1` to systemd from its main event loop (crate `sdnotify`), so a hung loop gets wand
  restarted. Without `$WATCHDOG_USEC` it sends nothing.

It never touches an interface that is not configured as a WAN. The config validation refuses
`wlan*` and `lo`; `wlan0` is apd's.

## IPv6

With `[ipv6]` in wan.toml (absent: IPv4 only), for every WAN that does not set `ipv6 = false`:

- **RAs and SLAAC:** wand sets `accept_ra = 2` (RAs are taken although the router forwards),
  `autoconf` (`slaac`), `ra_defrtr_metric` = the WAN's backup metric, then `disable_ipv6 = 0`
  (NetworkManager's "ipv6.method disabled" leaves it at 1). It sends three Router Solicitations,
  because the kernel only solicits when a link comes up. The kernel installs the RA default
  route and the SLAAC address.
- **DHCPv6 client** (RFC 8415): Solicit/Advertise/Request/Reply (Rapid Commit when the server
  agrees), Renew at T1, Rebind at T2, Release with `release_on_stop`. IA_PD with a `/prefix_hint`
  hint; anything from /1 to /64 is used. Optional IA_NA (`ia_na`; the address goes on the WAN as a
  /128). DNS servers (option 23) and domains (24). No Reconfigure. The DUID (DUID-LLT) is made
  once and kept in `/var/lib/wand/dhcp6-duid`; the IAID is a hash of the WAN's name, so the
  delegation survives reboots, MAC changes and reordering. The binding is kept in
  `/var/lib/wand/<wan>.dhcp6`: after a restart or a carrier loss wand Rebinds the same prefix.
- **Failover:** the *IPv6 uplink* is the active WAN if it has IPv6 (a delegated prefix or an RA
  default route), else the first other WAN with carrier that has it. While no WAN qualifies (a
  USB re-plug) the previous one is kept as long as its prefix is valid. wand adds a default
  route through the uplink's RA router at `failover.active_metric` (proto ra, with the RA route's
  expiry), so IPv6 follows the same metric logic as IPv4; the other WANs' RA routes stay at their
  backup metrics. When the uplink changes, its delegated prefix replaces the old one and routerd
  deprecates the old prefix on the LANs.
- **Loop protection:** an `unreachable` route for every delegated prefix held (RFC 7084 WPD-5);
  the LANs' /64s are more specific.
- **state.json:** per WAN `ipv6` (addresses, delegated prefixes with lifetimes left, DNS,
  domains, RA router), and a top-level `ipv6` (uplink, its `delegated` prefixes: what routerd
  reads, `default_route`, DNS). Both are absent without `[ipv6]`.
- **resolv.conf:** the active WAN's IPv4 servers first (that path is the one the probes check),
  then the uplink's DHCPv6 servers (`fe80::...%usb0` for link-local ones), then `dns.extra`.

## Files

| File | Installed as |
|---|---|
| `wand` (aarch64 binary) | `/usr/local/bin/wand` |
| `wan.toml.example` | `/etc/rustino/wan.toml` |
| `wand.service` | `/etc/systemd/system/wand.service` |
| `wand-wait-online.service` | `/etc/systemd/system/wand-wait-online.service` |

**Run-time files:**

| Path | Contents |
|---|---|
| `/run/wand/resolv.conf` | what `/etc/resolv.conf` should link to |
| `/run/wand/state.json` | what `wand status` reads |
| `/var/lib/wand/clock` | the last known time (every 5 min, and at stop) |
| `/var/lib/systemd/timesync/clock` | empty; its mtime is where PID 1 starts the clock at boot |
| `/var/lib/wand/<wan>.lease` | the last address, asked for again at the next start |

**Build:** `cargo zigbuild -p wand --release --target aarch64-unknown-linux-gnu.2.36`

## Commands

```
wand --check-config /etc/rustino/wan.toml
wand --dry-run           # what it would do on this machine now: interfaces, addresses, routes; changes nothing
wand status              # active WAN, leases, probes, time
wand wait-online         # used by wand-wait-online.service
```

**Logs:** `journalctl -u wand`. Every change is one line, for example:
`wan server (usb0): lease 10.55.0.23/24 gw 10.55.0.1 dns 10.55.0.1 in 412 ms; active`.
Set `WAND_DEBUG=1` for packet-level logging.

## Design notes

- **DHCP sockets.**
  - **No address yet** (DISCOVER/REQUEST/INIT-REBOOT): wand uses an AF_PACKET datagram socket and
    builds the IPv4/UDP headers itself. A classic BPF filter admits only UDP to port 68.
  - **Why not plain UDP:** a UDP socket on an unconfigured interface cannot reliably send from
    0.0.0.0. It also does not receive unicast replies addressed to the offered IP, and rp_filter
    can drop the replies.
  - **The packet socket is open only while needed.** It is opened with protocol 0, filtered, then
    bound, so nothing slips past the filter.
  - **Once bound:** RENEW (unicast), REBIND (broadcast) and RELEASE use a UDP socket on
    `0.0.0.0:68`, bound to the interface.
  - **Hardening:** replies must match the xid and our MAC. The domain option is validated before
    it can reach `resolv.conf`.
- **Timers** are monotonic (`Instant`), so lease times survive the clock being stepped by SNTP.
- **Failover is a metric swap.** Every usable WAN keeps its own default route: the active one at
  `failover.active_metric`, the others at their own `metric`. The probes leave through the WAN's
  own interface (`SO_BINDTODEVICE`), so a backup's health is measured on the backup.
  - **Probe type:** probes use an ICMP ping socket, or a TCP connect to port 53 if ping sockets
    are not allowed.
  - **Fresh leases count as healthy**, so boot is not delayed. A WAN goes down after
    `failures_down` failed rounds and comes back after `successes_up` good ones.
  - **Slow or dead:** a ping without an answer after `timeout_ms` is lost for the health of the WAN, but wand
    listens for its answer for 10 s from sending it, between the rounds. While late answers come, state.json has
    `late_rtt_ms` (how long the newest took), `wand status` says SLOW and the log "slow, not dead". It is only
    said: which WAN is active does not depend on it. After `failures_down` rounds without any answer it
    is gone. Not with the TCP fallback. The time is read when wand looks, so with two probe targets it can be up to
    one `timeout_ms` too long.
- **Taking over from NetworkManager.**
  - **Same address:** wand asks for the address already on the interface first (INIT-REBOOT), so
    the address and open SSH sessions survive the switch.
  - **Clean-up:** it then removes other addresses and default routes on its WAN interfaces,
    for example NM's leftovers.
- **Carrier loss** (a USB re-plug): wand keeps the address but drops the route. When carrier
  returns it asks for the same address again.
- **wait-online:**
  - **Returns** when a WAN is active.
  - **Also returns** when nothing with carrier is still acquiring. A link that just appeared gets
    5 s to show carrier, like NetworkManager's carrier wait.
  - **Does not wait for `usb0` before it exists.** The gadget is created by `adbd.service`, which
    is ordered `After=network-online.target`; waiting for it would only add the timeout to every
    boot. When `usb0` appears later, wand picks it up anyway.

## Moving from NetworkManager to wand

Do this **over the Wi-Fi LAN** that apd runs (`ssh arduino@10.42.0.1`), not over a WAN link. The
WAN links are what changes. Have a timed automatic revert armed, so a mistake costs five minutes,
not a trip to the serial console.

1. **Install and check** (nothing changes yet):
   ```sh
   sudo install -m 0755 wand /usr/local/bin/
   sudo install -m 0644 wand.service wand-wait-online.service /etc/systemd/system/
   sudo install -d /etc/rustino && sudo install -m 0644 wan.toml.example /etc/rustino/wan.toml
   sudo wand --check-config /etc/rustino/wan.toml
   sudo wand --dry-run
   sudo systemctl daemon-reload
   ```
2. **Back up resolv.conf and arm the revert** (5 minutes):
   ```sh
   sudo cp -a /etc/resolv.conf /etc/resolv.conf.nm
   sudo systemd-run --unit=wand-revert --on-active=300 /bin/sh -c '
     systemctl stop wand; rm -f /etc/resolv.conf; cp -a /etc/resolv.conf.nm /etc/resolv.conf;
     systemctl unmask NetworkManager; systemctl start NetworkManager systemd-timesyncd'
   ```
3. **Hand over.**
   - **Stop NetworkManager:** it leaves the WAN addresses and routes in place, and wand adopts them.
   - **Stop timesyncd.**
   - **Start wand and point resolv.conf at it:**
   ```sh
   sudo systemctl stop NetworkManager systemd-timesyncd
   sudo systemctl start wand
   sleep 3; wand status
   sudo ln -sfn /run/wand/resolv.conf /etc/resolv.conf
   getent hosts deb.debian.org && ping -c1 -W2 1.1.1.1
   ```
4. **If everything works, keep it:**
   ```sh
   sudo systemctl stop wand-revert.timer
   sudo systemctl disable NetworkManager NetworkManager-wait-online NetworkManager-dispatcher systemd-timesyncd
   sudo systemctl mask NetworkManager      # stops D-Bus activation (e.g. an nmcli call) from starting it again
   sudo systemctl enable wand wand-wait-online
   ```
   If anything looks wrong, do nothing. The revert restores NetworkManager within five minutes.
5. **Measure** after a cold start: `bootprof report` shows when the WAN came up. Compare
   `ps -o rss= -C wand` with NetworkManager (19.8 MB) plus timesyncd (6.7 MB).

**Note:** `system/router-swap` and `system/ap-swap` drive NetworkManager's `rustino-ap` profile
with `nmcli`. Their `nm`/`dnsmasq` modes need NetworkManager back first, using the steps below.

## Going back to NetworkManager

```sh
sudo systemctl disable --now wand wand-wait-online
sudo rm -f /etc/resolv.conf && sudo cp -a /etc/resolv.conf.nm /etc/resolv.conf
sudo systemctl unmask NetworkManager
sudo systemctl enable --now NetworkManager NetworkManager-wait-online systemd-timesyncd
```

**Why resolv.conf is restored first:** in symlink mode NetworkManager does not overwrite a
symlink it did not create.

## Limitations

- **IPv6 health is not probed.** The probes are IPv4; IPv6 follows the IPv4 failover (and
  carrier). RDNSS from the upstream's RAs is not read (only DHCPv6 DNS goes to resolv.conf).
- **One Advertise:** the first acceptable DHCPv6 Advertise wins (no collection window), and a
  Release is sent once at stop.
- **No DHCP extras:** no ARP probe of the offered address (DHCPDECLINE), no option 121 classless
  routes, and no relay or client-id beyond the MAC.
- **One interface per `[[wan]]` entry.** With a glob, the first match is used.
- **The clock is stepped, never slewed.** Fine for a router; daemons that dislike time jumps
  should start after `time-sync.target`, which wand does not provide yet.
- **`SIGHUP` does not reload.** Restart wand to apply config changes.
