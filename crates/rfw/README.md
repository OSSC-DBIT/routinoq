# rfw: the router firewall

rfw is the UNO Q router's firewall, modelled on OpenWrt's firewall4. It reads zones, forwardings,
rules and port forwards from `/etc/rustino/firewall.toml` and compiles them into one nftables table,
`table inet rustino`. It loads that table atomically and can roll back automatically if a change
made over SSH locks you out. It replaces `system/router/rustino-nat.nft` and `rustino-nat.service`.

## How it applies rules

rfw writes nft syntax and runs `/usr/sbin/nft -f -` once per change. That one transaction:

1. creates and then deletes `table inet rustino`, and also the old `table ip rustino`;
2. loads the new table.

If the kernel rejects any part of it, nothing changes. rfw never touches any other table, so the
tables NetworkManager or Docker add (App Lab's containers) survive. See `rfw show` for the exact text.

rfw does not use the pure-Rust `rustables` crate (0.9.0), for two reasons:

- It has no expressions for `limit`, `exthdr` or `rt`, so it cannot do rate limits or TCP MSS clamping.
- It is GPL-3.0, while this workspace is MIT/Apache-2.0.

`nft` itself is small (67 KB) and already on the board.

## Zones (default config)

| zone  | interfaces      | subnet        | input  | forward (intra-zone)    | masq | notes |
|-------|-----------------|---------------|--------|-------------------------|------|-------|
| lan   | `wlan0`         | 10.42.0.0/24 (+ IPv6, below) | accept | accept   | no   | the Wi-Fi run by apd; anti-spoofing |
| guest | `wlan0g`        | 10.43.0.0/24 (+ IPv6, below) | reject | reject   | no   | `isolated`: internet, DHCP(v6), DNS, ping and neighbour discovery only |
| wan   | `usb0`, `enx*`  | (DHCP)        | reject | reject                  | yes  | MSS clamping; rejected input is logged |

Forwardings: lan → wan, guest → wan. There is no route from guest to lan. rfw refuses any config
that would add one (a forwarding, a rule or a redirect from an isolated zone to a zone without masq).

Rules (firewall4's defaults, then ours):

- Allow-DHCP-Renew, Allow-Ping (10/s), Allow-IGMP, Allow-DHCPv6, Allow-MLD.
- Allow-ICMPv6-Input and Allow-ICMPv6-Forward, so IPv6 can be enabled without a lockout.
- **Allow-SSH-WAN**.
- Allow-Guest-DHCP, Allow-Guest-DNS, Allow-Guest-ICMP.
- Allow-Guest-DHCPv6 (UDP 547) and Allow-Guest-ICMPv6 (router and neighbour solicitations,
  neighbour advertisements, ping; never router advertisements or redirects from guests).

Defaults:

- **Policies:** input reject, output accept, forward reject.
- **Built-in protections:** SYN-flood limit (25/s, burst 50), invalid conntrack states dropped, established and related traffic accepted first.
- **Counters:** on every rule.
- **Passthrough:** `docker0` and `br-*` pass through untouched, so App Lab's containers keep working under Docker's own rules.

## IPv6

The table is `inet`, so zones, forwardings and policies apply to IPv6 as they do to IPv4: lan and
guest may forward to wan, and wan reaches them only with established/related traffic (plus the
ICMPv6 errors of Allow-ICMPv6-Forward, RFC 4890). The LANs' prefixes come from routerd (a /64 of
the prefix wand gets delegated, or a ULA) and wand handles the WAN side.

- **`[defaults] ipv6 = true`** makes `rfw sysctl` turn on `net.ipv6.conf.all.forwarding` and
  `disable_ipv6 = 0` on the lan and guest interfaces. Without it nothing IPv6-specific changes
  (the deployed config from before IPv6 behaves as it did).
- **Anti-spoofing** (the choice made): the LAN prefixes change at runtime (a new delegated
  prefix, the ULA fallback), and a ruleset with today's prefix would drop the LAN's traffic after
  every renumbering until the next `rfw apply`. So the zones list `fc00::/7` and `2000::/3` in
  `subnets`: IPv6 sources must be link-local, ULA or global unicast (`::` too on input, for DAD),
  which drops bogons such as multicast, loopback and v4-mapped sources. A LAN host can still
  claim another global address; the upstream's own source filter (BCP 38) covers that. The
  stricter option would be `fib saddr . iif oif missing drop` (reverse-path check against the
  live routes), which needs the nft_fib modules on the board.
- **No NAT66 by default.** `masq6 = true` on the wan zone masquerades IPv6 too, for an upstream
  that only gives RAs (no prefix delegation): the LANs' ULA addresses then reach the internet
  through the router's SLAAC address. Hosts prefer IPv4 over ULA-to-global IPv6 (RFC 6724), so
  it only matters for IPv6-only destinations.
- **DHCPv6:** the client on wan (Allow-DHCPv6, UDP 546) and routerd's stateless server on lan
  (input accept) and guest (Allow-Guest-DHCPv6, UDP 547).

## Commands

```sh
rfw check [/etc/rustino/firewall.toml]   # validate; as root also `nft -c` against the kernel
rfw show                                 # the generated ruleset
sudo rfw apply                           # load it
sudo rfw apply --confirm 60              # load it; roll back in 60 s unless confirmed
sudo rfw confirm                         # run from a NEW ssh session
sudo rfw status [--all]                  # counters; pending or last rollback
sudo rfw sysctl                          # forwarding, rp_filter, redirects, syncookies ...
sudo rfw stop                            # remove table inet rustino (no firewall, no NAT)
rfw example                              # the default config
```

### Apply with rollback

Use `--confirm` for every change made over SSH:

1. `apply --confirm N` saves the running rfw tables to `/run/rfw/previous.nft`.
2. It applies the new ruleset.
3. It starts a watcher in its own process group, so a dropped SSH session cannot stop the watcher.
4. Open a **new** SSH session and run `sudo rfw confirm`. A new connection is the proof: the old
   session is "established" and would survive almost any rule change.
5. If nobody confirms in N seconds, the watcher restores the snapshot and logs the outcome to the
   kernel log (`journalctl -k | grep rfw`). `rfw status` shows it too.

## Moving from rustino-nat.service

```sh
sudo install -m 0755 rfw /usr/local/bin/
sudo install -m 0644 rfw.service /etc/systemd/system/
sudo install -d /etc/rustino
rfw example | sudo tee /etc/rustino/firewall.toml >/dev/null   # then edit if needed
sudo rfw check                                                 # includes nft -c as root
sudo rfw apply --confirm 60     # replaces table ip rustino; confirm from a new ssh session
sudo systemctl disable rustino-nat.service
sudo systemctl daemon-reload && sudo systemctl enable rfw.service
```

`rfw apply` removes the old `table ip rustino` itself. Do not run `systemctl stop rustino-nat`
afterwards: its ExecStop would just fail on the table that is already gone.

## Limiting SSH to the LAN

Management currently runs over the WAN link (the USB cable to the server, or Ethernet), so
`Allow-SSH-WAN` is on by default. Once you manage the board from the Wi-Fi side, delete that
rule, or narrow it to the server only:

```toml
[[rule]]
name = "Allow-SSH-WAN"
src = "wan"
proto = "tcp"
dest_port = 22
src_ip = "10.55.0.1"
```

Then run `sudo rfw apply --confirm 60` and confirm from a new session.

## UPnP / NAT-PMP mappings (upnpd)

upnpd DNATs the mappings LAN devices ask for in its own table (`table ip rustino_upnp`, see
`crates/upnpd/README.md`). rfw's forward chain must then accept those connections from the WAN:

```toml
[upnp]
enabled = true    # accept connections upnpd DNATs from wan to lan
```

adds one line to `chain forward_wan`, before the wan forwardings and the final reject:

```
ct status dnat jump accept_to_lan comment "rfw: upnpd mappings from wan to lan"
```

With a port forward to lan as well, it is still one line ("port forwards and upnpd mappings").
`enabled` needs zones named `wan` and `lan`; `[upnp]` takes no other key. The web page (rweb's
UPnP page) switches it together with upnpd. An rfw older than this key refuses a firewall.toml
that has `[upnp]`: deploy rfw before rweb, and do not `deploy rollback rfw` to such an older
binary while the key is in the file.

## Device policies: access control, parental controls, IP-MAC binding, DMZ

Optional tables (absent = exactly the ruleset of before; the web page's Access control, Parental
controls, IP & MAC binding and DMZ pages edit them through `rweb apply`):

```toml
[access]                     # TP-Link "access control"
enabled = true               # false: kept here, not enforced
mode = "block"               # which list is enforced: "block" or "allow"
block = ["aa:bb:cc:dd:ee:01"] # mode "block": these devices have no network at all
allow = []                   # mode "allow": only these devices have (never empty while enforced)
# zones = ["lan", "guest"]   # default: the lan and guest zones (Wi-Fi; WireGuard peers have no MAC)

[[profile]]                  # parental controls: internet time for a group of devices
name = "kids"
macs = ["aa:bb:cc:dd:ee:02"] # a device belongs to at most one profile
paused = false               # "pause now": no internet until switched back
# paused_until = 1797291000  # "pause until": no internet until this time (unix seconds)
[[profile.allow]]            # internet only inside these windows (local time); none = no time limit
days = ["mon", "tue", "wed", "thu", "fri"]   # or "all", "weekdays", "weekend"
from = "07:00"
to = "21:00"                 # a "to" not after "from" runs into the next day (22:00 to 06:00)

[[ipmac]]                    # IP & MAC binding: this address may only come from this device
ip = "10.42.0.50"
mac = "aa:bb:cc:dd:ee:03"
name = "nas"                 # optional label

[dmz]                        # DMZ host: unsolicited WAN TCP/UDP goes to this LAN device
enabled = true
host = "10.42.0.60"

[defaults]
# timezone = "Asia/Kolkata"  # the schedules' zone; default /etc/localtime (what the web page sets)
```

How it is enforced:

- **Before conntrack.** The base `input` and `forward` chains jump from the lan/guest interfaces to
  `devices_in` / `devices_fwd` before `ct state established accept`, so a block, a pause or the end
  of an allowed time also stops connections that are already open (a running stream or ping
  dies). These chains only `drop`, `reject` or `return`; they never accept anything.
- **Access control:** `set access_macs` (ether_addr). Block mode drops input and forward from
  those MACs (no DHCP, DNS, admin page or internet); allow mode returns for them and drops every
  other device on the chosen zones. rweb refuses to block the device the admin is using and an
  allow list without it. No deauthentication: a blocked station stays associated. Traffic between
  two stations of the same Wi-Fi network is passed on by the access point itself and never reaches
  the firewall, so a blocked device can still reach a device next to it on the same network (with
  `ap_isolate`, as on the guest network, it cannot).
- **Parental controls** (forward towards the masq zones only, so the router's DNS and LAN devices
  stay reachable; DNS content filtering per profile is routerd's `[[dns.profile]]`):
  `ether saddr @profile_N jump profile_N` per WAN interface; the chain rejects while paused, then
  `return`s inside the allowed windows, then rejects (`handle_reject`: TCP reset / ICMP).
- **Time zones:** nft converts `meta hour` and `meta time` literals from its own process's time
  zone (and refuses an hour range that wraps), but not `meta day`; the kernel matches all three in
  UTC (its sys_tz is UTC unless the RTC keeps local time; `rfw check` warns about that). So rfw
  runs every nft with `TZ=UTC` and converts the local windows itself (`rtime::utc_pieces`): a
  window is split at UTC midnight, and an early-morning window in UTC+05:30 lands on the previous
  UTC weekday (Monday 03:00-05:00 IST = Sunday 21:30-23:30 UTC). For a zone with daylight saving
  time the offset changes of the next 400 days are spelled out with `meta time` bounds (one rule
  set per period, the last one open-ended); every apply (each boot, each change) starts from its
  own "now", never before the config file's modification time (no RTC). A changed system time zone
  needs a re-apply (the web page's time zone change does it).
- **IP-MAC binding:** `set ipmac_pairs` (ipv4_addr . ether_addr) and `set ipmac_ips`: a packet
  from a bound address whose MAC is not its pair is dropped (DHCP from 0.0.0.0 passes). IPv4 only;
  ARP itself is not filtered (an inet table never sees ARP).
- **DMZ:** `chain dstnat_dmz` at priority `dstnat + 20`, after rfw's port forwards (dstnat) and
  upnpd's mappings (dstnat + 10): unicast TCP/UDP to the router's WAN address (`meta pkttype host`)
  is DNATed to the host, except the ports the router accepts from the WAN itself (every wan input
  rule with ports: SSH, WireGuard ...; and DHCP client port 68). ICMP stays with the router. The
  forward line `ct status dnat jump accept_to_lan` lets it in. IPv4 only.
- `flow_offloading` cannot be combined with these (offloaded flows skip the forward chain).

## Server access

The upstream server (the machine on the other end of the WAN link) is reachable through the NAT
like any internet host. `[server]` limits it to chosen LAN devices:

```toml
[server]
enabled = true                # false: kept, not enforced (the web page's "off")
hosts = ["10.55.0.0/24", "172.16.0.0/12", "192.168.0.0/16", "100.64.0.0/10", "128.0.88.26"]   # every address of the server
allow = ["aa:bb:cc:dd:ee:01"] # the LAN devices that may reach it
```

- `set server_hosts` (IPv4 prefixes, interval set) and `set server_macs`; the forward base chain jumps
  to `chain server_access` for `ip daddr @server_hosts ct direction original` **before conntrack**, so
  a device taken off the list also loses the connections it has open. Replies to connections the
  server opens (a port forward, the DMZ, UPnP) are not limited. Allowed: `iifname <lan interfaces> ether saddr
  @server_macs`; everything else (other LAN devices, guests, VPN peers) is rejected.
- List **every** address of the server: Docker publishes ports on all of a host's addresses (its
  Docker bridges included), so a device could reach them through any of them; Linux also answers on its
  NetBird or Tailscale address (100.64.0.0/10) whatever cable a packet came in on. Prefixes must be
  behind the WAN (no overlap with an internal zone), at least a /8, IPv4 only, not overlapping each
  other; at most 16.
- The server sees every allowed device as the router's WAN address (NAT). On the server, allow that
  address on the link (ufw: `ufw allow in on <link> from 10.55.0.2`), so that services run on the
  server itself are reachable too, not only Docker's published ports.
- Absent or `enabled = false`: the ruleset is exactly the one without it.

## Berserk mode

```toml
[berserk]
until = 1797291000            # unix time; over: the ruleset is exactly the one without it
```

- For everything that comes from an internal zone (LAN, guest, VPN peers) and is forwarded, before conntrack, so open
  connections end too: ports 53 and 853 to anywhere, and port 443 (TCP and QUIC) to the big public DNS services
  (`set doh4`, `set doh6`, fixed in `ruleset.rs`), are rejected. The router's own DNS queries are not forwarded: not touched.
- The kernel ends it (`meta time < until` in every rule), with nothing running. A clock that is behind after a boot
  keeps it on until the time is right again.
- The strict lists of names are routerd's part (`[dns.blocking] strict_until`); the admin page sets both.
- Not covered: DNS over HTTPS to an address that is not in the sets (its *name* is in routerd's strict list), and a
  device's own VPN. Not together with `flow_offloading`.

## Not done (yet)

- **NAT reflection** (reaching a port forward from the LAN by the WAN address).
- **Port-range forwards that shift ports** (8000-8010 to 9000-9010); a range forwards to the same ports only.
- **mDNS on the WAN:** `OSSC.local` from the home network stops resolving behind the default
  `wan input = reject`. Add a rule (`proto = "udp"`, `dest_port = 5353`) if you want it.
- **App Lab's own TCP ports from the WAN.**
