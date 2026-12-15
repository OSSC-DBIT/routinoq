# mdnsd: the router's mDNS / DNS-SD responder (replaces avahi-daemon)

`mdnsd` makes the board reachable as **OSSC.local** and advertises its services, as avahi-daemon
does today, in one small process with no D-Bus. avahi runs as two processes with about 5.7 MB RSS
between them. mdnsd is one 0.7 MB binary, one poll loop and one helper thread. Its RSS has not been
measured on the board yet: the netns test prints it.

It is a **responder only**. It answers for names it owns and does not browse, cache or resolve
`*.local` names for programs on the board (see "What is not covered").

## What it publishes

The records for each configured interface use that interface's own addresses, so a LAN client
never sees the WAN or guest address:

| Record | TTL | Unique (cache-flush) |
|---|---|---|
| `OSSC.local A` (each IPv4 address of the interface) and `AAAA` (each IPv6, link-local included) | 120 s | yes |
| reverse PTRs: `1.0.42.10.in-addr.arpa PTR OSSC.local`, the `ip6.arpa` ones likewise | 120 s | yes |
| `_services._dns-sd._udp.local PTR _ssh._tcp.local`, `_http._tcp.local` | 75 min | no (shared) |
| `_ssh._tcp.local PTR OSSC SSH._ssh._tcp.local` (and `OSSC Web._http._tcp.local`) | 75 min | no (shared) |
| `OSSC SSH._ssh._tcp.local SRV 0 0 22 OSSC.local` | 120 s | yes |
| `OSSC SSH._ssh._tcp.local TXT` (empty, or the `txt` entries) | 75 min | yes |
| `NSEC` for OSSC.local and each instance | 120 s | yes, sent only in answers: "this name has no AAAA" etc. (RFC 6762 §6.1) |

The host name comes from the config, or else from the first label of `/etc/hostname`. Services
come from `[[service]]` tables, and `"{hostname} SSH"` follows the current host name.

## Protocol behaviour (RFC 6762 / 6763)

- **Probing:** after a random 0-250 ms wait, 3 probes 250 ms apart: ANY questions for our unique
  names (the first one with QU), our proposed records in the authority section.
  - Probing runs at start, on each new interface or address, and after a conflict.
  - Nothing is answered for a name until its probing has finished.
- **Announcing:** 3 unsolicited responses, 1 s and then 2 s apart (the interval doubles, RFC 6762 §8.3).
  The cache-flush bit is set on unique records only.
- **Conflicts:**
  - A response with different data for one of our names, during probing, renames us: `OSSC` →
    `OSSC-2` → `OSSC-3`, with instance names regenerated from the new host name. A service-only
    clash gives `"OSSC SSH (2)"`. mdnsd logs `warn: OSSC.local is taken by another host; now using
    OSSC-2.local`.
  - The same after probing first re-probes (§9).
  - A simultaneous probe is settled by the §8.2 tiebreak: the loser waits 1 s and probes again, with
    no rename.
  - After 15 conflicts in 10 s, it waits 5 s between probes.
- **Not conflicts:** identical rdata (§9), packets from our own addresses (our multicast looped
  back, or a second responder on this host), and goodbyes.
- **Queries:**
  - QM questions are answered by multicast. Unique-only answers go at once, shared ones after a
    random 20-120 ms, and a TC query waits 400-500 ms for its known-answer follow-ups.
  - QU questions get a unicast reply if the record was multicast within a quarter of its TTL,
    otherwise multicast (§5.4).
  - ANY questions get every record of the name.
  - Additional records: PTR → SRV + TXT + addresses; SRV → addresses; A ↔ AAAA, or NSEC when
    there are none.
- **Legacy unicast** (source port ≠ 5353, e.g. `dig -p 5353 @224.0.0.251`, `netbench mdns-query`):
  a unicast reply with the query's ID and question, TTLs capped at 10 s, no cache-flush bits, NSEC
  in the additional section, 512 bytes (TC beyond that).
- **Known-answer suppression** (§7.1): a record the asker lists with at least half our TTL is left
  out. A response from another host for a record we were about to send cancels ours (§7.4).
- **Rate limit:** each record is multicast at most once per second per interface. The one exception
  is the answer to a probe (defending our name), at most every 250 ms.
- **Goodbye:** on SIGTERM (and for addresses that disappear) everything announced is sent again
  with TTL 0, so caches drop it at once.
- **On-link only** (§11): queries and responses from a source outside the interface's subnets that
  is not link-local either (169.254/16, fe80::/10) are ignored. Responses from ports other than
  5353 are ignored.
- **Untrusted input:** every read is bounds-checked. Compression pointers must point strictly
  backwards (no loops) and are capped at 32 jumps. Names are at most 255 bytes, labels at most 63;
  the reserved label types are rejected. A packet holds at most 64 questions and 256 records, and
  9000 bytes are read at most. What mdnsd sends is limited to 1440 bytes per packet (512 for legacy
  replies) and split over several packets if needed. A randomized test feeds random bytes and
  mutated real packets into the parser and into engines that are probing and running.

## Sockets, interfaces and address changes

- **One UDP socket per (interface, family)**, bound to 0.0.0.0:5353 or [::]:5353, set up as follows:
  - `SO_REUSEADDR` + `SO_REUSEPORT`.
  - `SO_BINDTODEVICE` to the interface.
  - `IP_MULTICAST_ALL`/`IPV6_MULTICAST_ALL` off.
  - Joined to 224.0.0.251 or ff02::fb by interface index.
  - Multicast TTL / hop limit 255, and unicast 255 too.

  The socket a packet arrives on *is* the interface, so no `IP_PKTINFO` (cmsg parsing, which would
  need unsafe) is required, and replies leave through it with that interface's address.
  `SO_BINDTODEVICE` on a socket not yet bound to a device needs no capability since Linux 5.7.
- **IPv6** (`ipv6 = true`, default): an `[ff02::fb]:5353` socket on each interface that has an IPv6
  address, and AAAA records for all of them. `ipv6 = false` drops both. Each family probes and
  announces by itself, with the same records (A + AAAA of the interface).
- **Interfaces:** an interface is used when it exists, is up (operstate `up` or `unknown`) and has
  an address. Until then mdnsd logs `wlan0: no address yet; waiting for it` and waits. apd may start
  later.
- **Address changes come from rtnetlink events, not polling.** A helper thread blocks on an
  rtnetlink socket subscribed to `RTNLGRP_LINK`, `RTNLGRP_IPV4_IFADDR` and `RTNLGRP_IPV6_IFADDR`,
  and writes one byte to a wake socket. The main loop then re-reads all addresses with one
  `RTM_GETADDR` dump.
  - Why a thread: the nl80211 crate's socket, reused so mdnsd needs no netlink unsafe of its own,
    has no fd to poll.
  - New addresses are probed within milliseconds, and an idle board gets no timer wake-ups at all.
  - A full rescan still runs every 60 s as a safety net, or every 5 s if the event socket cannot
    be opened.
  - Tentative, DAD-failed and deprecated IPv6 addresses are skipped.
  - A new address means probing again (about 1 s without answers on that interface). A removed one
    only sends its goodbye.
- **Multicast loop is on (`IP_MULTICAST_LOOP`).** Programs on the router itself (an mDNS browser,
  `netbench mdns-query --src 10.42.0.1`) then see mdnsd's answers. Our own looped-back packets are
  harmless: their data is identical to ours, and packets from our own addresses are never treated
  as conflicts.
- **Running next to avahi (for testing):** both bind 5353 thanks to `SO_REUSEADDR` and both answer.
  Identical records (same name, same address) do not conflict. Unicast datagrams to port 5353 (QU
  replies from other hosts) reach only one of the two sockets, and avahi may log conflicts if its
  record set for OSSC.local differs, e.g. it also publishes the WAN address. Turn avahi off for
  real use.

## Files

| Path | What |
|---|---|
| `/usr/local/bin/mdnsd` | the binary (aarch64, glibc ≥ 2.34) |
| `/etc/rustino/mdnsd.toml` | config (0644); `mdnsd.toml.example` |
| `mdnsd.service` | systemd unit: DynamicUser, no capabilities, `RestrictAddressFamilies=AF_INET AF_INET6 AF_NETLINK AF_UNIX` |

```sh
mdnsd --check-config /etc/rustino/mdnsd.toml   # validate; shows the names it would publish
mdnsd --config /etc/rustino/mdnsd.toml         # run (what the unit does)
MDNSD_DEBUG=1 mdnsd ...                        # also log dropped packets and their reasons
```

SIGTERM/SIGINT stop with goodbyes. SIGHUP re-reads the interfaces; the config itself is read at
start only, so restart to apply changes. Logs go to stderr with syslog priority prefixes under
journald (`<6>`, `<4>`), as in apd and wgd.

## Deploy (on the board, as root), replacing avahi

```sh
install -m 0755 mdnsd /usr/local/bin/
install -d -m 0755 /etc/rustino
install -m 0644 mdnsd.toml.example /etc/rustino/mdnsd.toml
mdnsd --check-config /etc/rustino/mdnsd.toml
ls /etc/avahi/services/        # anything there (Arduino's own entries?) must become a [[service]] first
install -m 0644 mdnsd.service /etc/systemd/system/
systemctl disable --now avahi-daemon.socket avahi-daemon.service
systemctl daemon-reload && systemctl enable --now mdnsd
journalctl -u mdnsd -b         # "wlan0/ipv4: OSSC.local is ours (10.42.0.1 ...); announcing"
```

From a LAN client: `ping OSSC.local`; `dns-sd -B _ssh._tcp` / `dns-sd -L "OSSC SSH" _ssh._tcp`
(macOS); `avahi-browse -rt _ssh._tcp` (Linux); `netbench mdns-query OSSC.local A`. Undo:
`systemctl disable --now mdnsd && systemctl enable --now avahi-daemon.socket avahi-daemon.service`.

Check before disabling avahi:
- `arduino-avahi-serial.service` runs once before avahi-daemon. Whatever it sets up (likely a
  service file for App Lab's board discovery) is only published while avahi runs. Port it to a
  `[[service]]` (name, type, port, TXT), or App Lab may stop finding the board on the network.

## Firewall (rfw)

The shipped `firewall.toml.example` accepts all input from the lan zone (wlan0), so mDNS works
there unchanged.
- **WAN:** the wan zone (usb0, enx*) rejects UDP 5353, which is why `ossc.local` stopped resolving
  from the Mac over USB. To answer there as well, add `"usb0"` (or the enx name) to `interfaces` and
  this rule, then `sudo rfw apply --confirm 60`:

```toml
[[rule]]
name = "Allow-mDNS-WAN"
src = "wan"
proto = "udp"
dest_port = 5353
dest_ip = "224.0.0.251"      # multicast queries only (legacy and QM); unicast 5353 stays closed

# with ipv6 = true, the IPv6 group as well
[[rule]]
name = "Allow-mDNS-WAN-v6"
src = "wan"
proto = "udp"
dest_port = 5353
dest_ip = "ff02::fb"
```

  Checked with `rfw check` / `rfw show`. They become
  `ip daddr 224.0.0.251 udp dport 5353 counter accept` and `ip6 daddr ff02::fb udp dport 5353
  counter accept` in the wan input chain. Without `dest_ip`, unicast queries to port 5353 and
  unicast (QU) answers to our first probe are let in too.
- **Guest:** the guest zone (wlan0g) is `isolated`, and rfw refuses any rule that opens a port
  there other than DHCP, DNS and ICMP. Guests cannot use mDNS unless the zone is made non-isolated.
  That was a deliberate choice, so `wlan0g` is not in the default `interfaces`.

## What is not covered

- **No client side (nss-mdns).** mdnsd does not resolve `*.local` names for programs on the board.
  With avahi-daemon gone, this is what `libnss-mdns`, if installed, does:
  - **What it does:** `mdns4_minimal` connects to `/run/avahi-daemon/socket`. With no avahi that
    fails at once, and the module returns `NSS_STATUS_UNAVAIL` (nss-mdns `src/avahi.c` →
    `AVAHI_RESOLVE_RESULT_UNAVAIL` → `src/nss.c`), with no timeout and no hang.
  - **Why lookups fall through:** glibc moves on to the next source after UNAVAIL. The
    `[NOTFOUND=return]` of the usual `hosts: files mdns4_minimal [NOTFOUND=return] dns` applies only
    to NOTFOUND, so `*.local` goes to `dns`.
  - **Where they end up:** the `dns` source asks the resolver in `/etc/resolv.conf`. If that is
    routerd, it has no special case for `.local`
    (`crates/routerd/src/dns/local.rs` answers only `.lan`, localhost and private reverse zones)
    and forwards it upstream, which normally answers NXDOMAIN after one round trip.
  - **Effect on the board:** `ping printer.local` and the like stop working on the board itself;
    LAN clients are unaffected. `OSSC.local` itself resolves on the board only via `/etc/hosts`.
    `myhostname` answers the bare `OSSC`, not `OSSC.local`. Reverse lookups of 169.254/16 and
    fe80::/10 fall through the same way.
  - **To check:** `dpkg -s libnss-mdns` and `grep ^hosts /etc/nsswitch.conf` (the repo does not
    record either). Then `getent hosts OSSC.local`.
  - **Fixes:** add `127.0.1.1 OSSC OSSC.local` to `/etc/hosts` if the board must resolve its own
    `.local` name. If nothing on the board needs other hosts' `.local` names, purge `libnss-mdns`
    (or drop `mdns4_minimal` from nsswitch.conf) so lookups skip the dead socket.
- **No browsing, caching or reflecting** between interfaces (avahi's `enable-reflector`), no
  wide-area DNS-SD, no service subtypes, no HINFO/workstation records, no D-Bus API for other
  programs to register services: services come from the config only.
- **TC known-answer lists:** follow-up known-answer packets cancel only the answers that a
  truncated query alone asked for. The usual single-packet case is fully handled.
- **Not validated on the board yet:** the netns test (`system/tests/mdnsd-netns-test.sh`) runs as
  user-namespace root, so it does not prove that the DynamicUser unit can use `SO_BINDTODEVICE`.
  That has been allowed for unprivileged users since Linux 5.7; the first real start under
  systemd shows it. RSS, and interop with real macOS/iOS/Android clients, are still to be measured.
