# OSSC Router: end-to-end documentation

The OpenSource Students Club DBIT (OSSC) router: an Arduino UNO Q turned into a fast-booting, headless Wi-Fi
router whose userspace is being rewritten in Rust ("rustino"). Managed by Pavan Gowda S K, Mithun Gowda B.

State as of **2026-12-16 ~23:00 IST** (reliability pass deployed: §5 "harden", §12 item 0a; server access built, rfw + routerd parts deployed, admin page not yet: §3, §12 item 0b). Where something is "staged" it is built, tested and waiting in
`~/bin/stage` on the board; "deployed" means running there. The day-by-day log is `docs/MORNING-CHECKLIST.md`;
status-file formats are in `docs/status-files.md`; raw measurements are in `results/`.

---

## 1. Topology

```
 internet
    │
 college network 128.0.0.0/16
    │ enp0s31f6 128.0.88.26
 ┌──┴──────────────────────────────┐
 │ server "tower" (Precision 7820, │   NetworkManager profile unoq-usb: ipv4 "shared",
 │ Ubuntu 24.04, 68 containers)    │   10.55.0.1/24 on enx02554e4f5102, NAT + DHCP/DNS (dnsmasq)
 └──┬──────────────────────────────┘
    │ USB-C cable (USB gadget, ECM; board MAC 02:55:4e:4f:51:01, host side 02:55:4e:4f:51:02)
    │ usb0 = WAN, fixed lease 10.55.0.2   (on the server since 2026-12-14 08:02 UTC; before: the Mac, 192.168.2.24)
 ┌──┴──────────────────────────────────────────────────────────────┐
 │ Arduino UNO Q "OSSC" (QRB2210 4x A53 2 GHz, 4 GB, Debian 13,    │
 │ kernel 7.2.11-arduino1+)                                         │
 │  rfw (firewall/NAT) · routerd (DHCP/DNS/blocking) · apd (Wi-Fi) │
 │  rweb (admin page) · wgd (VPN) · alertd (alerts) · botd (bots)  │
 │  STM32U585 MCU: LED matrix (OSSC logo sketch)                    │
 └──┬───────────────────────┬──────────────────────┬────────────────┘
    │ wlan0  10.42.0.1/24   │ wlan0g 10.43.0.1/24  │ wg0 10.44.0.1/24
    │ "ossc router" (LAN)   │ "ossc router guest"   │ WireGuard road warriors
    │ 5 GHz ch 36, 80 MHz   │ (isolated, same chan) │ (staged)
    ▼                       ▼                      ▼
 phones / laptops        guests                 VPN clients
```

Rule: **the upstream machine must not join the router's Wi-Fi** (its internet would loop through the board and
back; seen 2026-12-14 04:46 when the Mac was the upstream). Now that the server is the upstream, the Mac may use
"ossc router". (The networks were called `ardn5` / `ardn_gst` until 2026-12-14 08:52.)

## 2. Components

| Component | Replaces | What it does | Binary | State | Tests |
|---|---|---|---|---|---|
| `rfw` | rustino-nat.nft, ufw-like | zones lan/guest/wan/vpn, NAT, anti-spoofing, port forwards, `apply --confirm N` auto-rollback, sysctls (incl. ip_forward), IPv6; TP-Link set: `[access]` block/allow list by MAC, `[[profile]]` parental schedules/pause/time limits (local time via `rtime`, nft run with TZ=UTC), `[[ipmac]]` IP-MAC binding, `[dmz]`; `[server]` server access (only listed LAN devices reach the upstream server's addresses; rejected with a reset, open connections cut) | 1.05 MB | **deployed** 2026-12-15; server-access version **deployed** 2026-12-16 22:35 IST (`deploy firewall` + commit; ruleset byte-identical to before, 231 lines, as `[server]` is not in the file yet) | 48 unit; 20 + 79 netns (19 new: server access) |
| `routerd` | dnsmasq (NM shared), odhcpd | DHCPv4 for lan+guest, caching DNS forwarder, local names (`router.lan`), DNS blocking (90,755 domains), IPv6 RA/RDNSS/DHCPv6/ULA, status file; TP-Link set: per-device DNS filtering `[[dns.profile]]` (categories adult/gambling/social/fakenews, block/allow lists, SafeSearch), static routes `[[route]]`; fixed names `[[dns.host]]` (`server.lan` = 10.55.0.1, PTR too) | 1.6 MB | **deployed** 2026-12-15; `[[dns.host]]` version **deployed** 2026-12-16 22:36 IST with `server.lan` in /etc/routerd.toml (previous file `/etc/routerd.toml.pre-server-20261216`) | 103 unit; 26 + 55 + 32 netns |
| `apd` | NetworkManager AP mode | country IN, channel choice, wpa_supplicant AP for main + guest (ap_isolate), status file; Wi-Fi schedule `[[schedule]]` (guest or all off at set times, no daemon restart), guest time limit `[guest] until`; radio watchdog (no client for 5 min: rebuild the AP, backing off to 4 h while empty; after the 2026-12-16 ath10k transmit stall) | 1.1 MB | **deployed** 2026-12-15, watchdog version 2026-12-16 16:13 IST (no schedule configured yet: the schedule code has not run on the radio) | 87 unit (7 watchdog) |
| `ath.ko` (rebuilt) | stock ath.ko | `CONFIG_ATH_REG_DYNAMIC_USER_REG_HINTS`: country IN opens 5 GHz 36-48/149-165 at boot, 80 MHz | — | **deployed** (`/lib/modules/.../updates/`) | stock rebuild byte-identical to the installed module |
| `rweb` | (none; OpenWrt LuCI-like) | admin page on http://10.42.0.1/ (Apple-style, Geist Mono): overview, devices (Block/Unblock), Wi-Fi (+ schedule, 2.4/5 GHz), network (+ address reservation, static routes), firewall, DNS blocking, VPN, Telegram access, SQM, UPnP, diagnostics, backup/restore, statistics; Security: access control, parental controls, DMZ, IP & MAC binding; Security: **Server access** (2026-12-16, built, not deployed: which LAN devices may reach the upstream server, its addresses; rfw `[server]`); System: time zone, scheduled reboot, reboot now, **shut down** (2026-12-16, built, not deployed: type "shut down" to confirm; reboot/shut-down requests carry the boot id and are refused after a restart, and are acted on only once the request is gone from disk), system log, admin password, session timeout, LED | 3.84 MB | **deployed** 2026-12-15 (11 new pages); LED page note (Tux, heart, wave, LCD) 2026-12-16 06:35 IST; Demo card (LED matrix / LCD screen buttons; `RuntimeDirectory=rweb` for `/run/rweb/led-demo`) 06:47 IST | 190 unit (+ diag 12, log 2); 69 netns; click-through 325 checks |
| `rweb-log` | (none) | the System log page's journal reader: socket-activated per request, group systemd-journal, no network, fixed unit/priority/line choices | 0.37 MB | **deployed** 2026-12-15 (checked under systemd: 100 lines, bad input refused) | in rweb's |
| `ledd` | (none) | LED matrix brightness 0-7 and night-mode schedule over the arduino-router (`led_level`/`led_get`), re-sends the level after an MCU reset; with sketch v4 (`[effects]`): tells the sketch when the router is up (`led_mode`, from apd's status; re-sent every 5 s), a heart (`led_event(1)`) for a device that joins the Wi-Fi for the first time and a hello wave (`led_event(2)`) for a known one back after 5 min or more (MACs seen kept in `/var/lib/private/ledd/known-devices`, 0600; none at level 0); with sketch v5 (`[lcd]`): a 16x2 I2C LCD via `lcd_text`: two windows in turn, an animated mini Tux with mood, clock, devices or a fun line and the board temperature (e.g. `41°C`), then Wi-Fi band/channel, the download speed and today's download total (from midnight, in memory; no uptime, ping or DNS figures; never names, MACs or passwords) and a banner on heart/hello; demos from the LED page (reads `/run/rweb/led-demo`, plays with `led_play`/`lcd_tux`, lists them in its status) | 0.64 MB | **deployed** 2026-12-15 21:47 IST with v4, LCD version 2026-12-16 05:12 IST, two-window version 06:01 IST (brightness 7; night mode **off** since then at the user's request, previous file `/etc/rustino/led.toml.pre-tux-20261215`) | 18 unit (+5 effects); `ledd mode N` / `ledd heart` checked on the real MCU |
| `rdash` | (none) | read-only dashboard for the **server's monitor**, http://10.55.0.2:8088/ (own service, never the admin page): internet state, live and 24 h traffic, devices as "Device 1, 2, ..." (up to 64; no names, MACs or IPs), Wi-Fi, lookups, temperature, CPU/memory, VPN, SQM; only 10.55.0.1 may open it (firewall rule + unit + own allow list); styled after btop, with an animated pixel-art Tux (`assets/scene.js`); app window on the server, opens and closes by itself as the router is plugged in and out: `system/server/router-screen` | 1.4 MB | **deployed** 2026-12-27; third build (Tux's landing) 2026-12-28 08:46 IST; the fourth (flood fight, feast, rarer domain expansion) 18:02 IST; the Black Swordsman of Berserk mode (`assets/knight.js`, a9c06dde329313f8) 22:35 IST | 15 unit + 22 netns + 35 deploy-dashboard (both netns suites also on the board's kernel, 2026-12-27); `results/2026-12-27-dashboard.txt`. **Switched off 2026-12-31 19:36 IST, not deleted**: `rtui` took its place, port 8088 is closed; back with `deploy dashboard` |
| `rtui` | (none) | the dashboard **in the terminal**, in place of the web page: the same numbers as `rdash`, read straight from the status files in `/run` (docs/status-files.md); read-only, no service, no login, no names, MACs or IPs; pages Overview, Devices, History, Services and Tux; `--once` for a plain snapshot, `--demo` without a router. **Two ways to use it: `rtui --ssh HOST` on another computer** (the light one: over there only `rtui --feed` runs, reads the files and sends what is new, about 0.6 KB/s; counting and drawing happen here; it connects again by itself; `router = HOST` in the settings makes it the usual way), **or `rtui` on the router** in an SSH session, where the router draws every picture itself. With `deploy terminal` it **opens by itself at every ssh login while the board is a router** (`/etc/profile.d/rtui.sh`; `q`: the shell; not for scp, remote commands or in tmux; around it: `ssh -t HOST bash`, never: `touch ~/.no-rtui`), and on the server `router-screen` keeps a terminal window with it. No service and no port, also after a restart. On top the animated strip of the web dashboard, every act of it, **written again in Rust** (`crates/rtui/src/scene/`, no browser and no script engine): real pixels with smooth outlines where the terminal can show pictures (Kitty graphics; seen in Ghostty 1.4.0), otherwise block characters; always the whole street, standing still, in at most 10 rows unless asked for larger, without shaking and flashing (`tux.effects = full` brings those back); what is in the strip can be clicked. 25 settings with `o` (ten themes, units, size and speed of Tux, which boxes, ...), kept in `~/.config/rtui/settings` on the computer that draws, with colours of one's own | 1.9 MB | **deployed** 2026-12-31 19:34 IST (drawing for a login about 13 % of one core, with pictures or without, `--feed` 0.1 %, nothing while nobody looks); the server's window is left | 131 unit; 34 deploy-terminal, 56 router-screen; strip compared with the original pixel by pixel; `results/2026-12-31-rtui.txt` |
| `sdnotify` | libsystemd's sd_notify | library: `WATCHDOG=1` to systemd's service watchdog (`WatchdogSec=30s`, `NotifyAccess=main` in wand.service and routerd.service): wand pings from its main event loop, routerd from a task on its single-threaded runtime, so a hung (not crashed) daemon is killed after 30 s and restarted | lib | **built** 2026-12-16 night, not deployed (comes with the next `deploy wand` / `deploy routerd`) | 2 unit; router suite: pings every 1 s, none while routerd is stopped (SIGSTOP), DNS again after |
| `rtime` | (none) | library: system time zone, local weekly windows to UTC ranges (DST-aware, 400 days ahead) for rfw/apd/rweb/ledd | lib | — | 18 |
| `alertd` | (new) | Telegram/Discord alert after 2 min ≥ 45 °C, repeat ≤ every 30 min, "back to normal" < 42 °C | 2.19 MB | **deployed**; Telegram alerts to chat <chat-id-1> (test message delivered 2026-12-14) | 47 unit; smoke run on the board |
| `botd` (was `discordd`) | (new) | Discord + Telegram bot: /status /temp /clients /network /dns /vpn /alerts /help /id (+ /bot for admins); notifications (online, WAN, temperature, optional daily summary / new devices) | 3.0 MB | **deployed** Telegram-only: @OSSCRTBot, allowed chats <chat-id-1> and <chat-id-2>; Discord waits for IDs | 95 unit (incl. real board captures) |
| `wand` | NetworkManager (WAN), timesyncd | WAN DHCP client, routes, resolv.conf, failover (usb0 → USB Ethernet), SNTP; saves the time every 5 min and keeps systemd's boot epoch file (`/var/lib/systemd/timesync/clock`) current, so each boot starts at the last known time | 1.1 MB | **deployed** 2026-12-14 (+ IPv6); boot-clock version **deployed** 2026-12-16 22:16 IST (`deploy wand`; reboot test 22:33: the boot started 3 s after the shutdown instead of at 2026-12-14 20:45) | 77 unit on the Mac, 82 on the board (incl. Linux-only clock tests); netns 30/30 on the board 2026-12-29 (11 new: a jammed line) |
| `wgd` | (kernel has no WireGuard) | user-space WireGuard (boringtun protocol), peer add/remove/QR, status file | 0.99 MB | **deployed** 2026-12-14 (wg0 10.44.0.1) | 27 unit; 39 netns; 29 deploy-test |
| `mdnsd` | avahi-daemon | `OSSC.local`, DNS-SD (_ssh, _http, Arduino's `_arduino._tcp`), conflicts, goodbye | 0.71 MB | **deployed** 2026-12-14 (avahi off) | 36 unit; 39 netns |
| `sqmd` | sqm-scripts | cake SQM on the active WAN (egress + ingress via ifb), htb/fq_codel fallback, follows failover; **automatic speed** (`auto = true`: pings the line, raises the rates while it carries more, cuts them when everything has to wait) | 0.77 MB | **deployed + on** (108/5.4 Mbit/s at home; upload ping 313 → 40 ms); automatic speed deployed 2026-12-31, **switched off** (good for uploads on the home line, one of three downloads much slower) | 53 + 43 + 54 netns |
| `upnpd` | miniupnpd | UPnP IGD v1/v2, NAT-PMP, PCP; LAN-only, secure mode, own nft table; off by default | 0.93 MB | **deployed, off** (switch on in the UPnP page) | 46 + 70 netns |
| kernel modules (`system/kmods`) | — | sch_cake, sch_fq_codel, sch_htb, cls_matchall, ifb (ingress-only patch), built from Arduino's source like ath.ko | ~140 KB | **installed + loaded** 2026-12-14 (`/lib/modules/…/updates/kmods`; undo `sudo kmods undo`) | sqmd suite |
| `rrouter` | arduino-router (Go) | MPU↔MCU MessagePack-RPC bridge on /dev/ttyHS1 | 2.08 MB | **staged** (step 10, optional) | 29 unit; 28 on the board |
| apd native AP | wpa_supplicant (C, 3 instances, ~35 MB RSS) | hostapd-equivalent WPA2-PSK in Rust (own 4-way/group handshake, beacons, station table), both BSSes in one process, `backend = "native"` opt-in, falls back to wpa_supplicant by itself | 0.98 MB (apd incl. native) | **staged** as `apd-native`; `--dry-run` on the real radio: "native backend: usable" (EAPOL over nl80211 control port, probe-response offload); radio trial pending | apd 71, nl80211 31 (crypto against 802.11 Annex J / RFC 6070 / RFC 3394 vectors and a real capture) |
| `wifictl` | iw / wifi-caps.py | caps, country, scan, iface, stations | 0.42 MB | staged (tools) | 4 |
| `netbench` | ad-hoc tests | DNS load/latency, dns-query, mdns-query/listen | 0.41 MB | staged (tools) | 7 |
| `bootprof`, `pkgplan` | Python scripts | boot timeline; debloat planner (11x faster than the Python) | 0.59 / 0.51 MB | staged (tools) | 10 / 10 |
| `nl80211` | — | shared netlink/genetlink + rtnetlink library | lib | — | 23 |
| `unoq-proto`, `unoq-agent` | — | MCU RPC framing + benchmark client (research phase) | — | — | 12 / 3 |
| LED matrix sketch | stock MCU sketch | v2: Tux with a blink + bold "OSSC" scrolling; v3 adds the night-mode RPCs `led_level`/`led_get`; v4: Tux animations from `system/mcu-matrix/anim/tux.anim` (runs across while booting, then stands in the middle, 19 random idle animations, Tux only, upright, a heart for a new device), RPCs `led_mode`/`led_event`; v5 adds a 16x2 HD44780 LCD on a PCF8574 backpack (I2C2 = SDA/SCL by AREF, **3.3 V only**, address found by itself, backlight off at level 0), RPC `lcd_text`; v5.1: 8 own LCD characters (mini Tux, bar cells); v5.2: the LCD's Tux animated; v6: `led_play`, `lcd_tux` (the LED page's demos) | 68 / 84 / 103 / 115 KB | v4 **flashed** 2026-12-15 21:46 IST, revised (Tux only) 22:16 IST, hello wave + fade transitions 22:31 IST, v5 (LCD) 2026-12-16 05:10 IST (v4 slot saved in `/var/lib/rustino/mcu-sketch-slot-before-20261216-051059.bin`), v5.1 05:50 IST (v5 slot saved in `...-20261216-055008.bin`), v5.2 06:00 IST (v5.1 slot saved in `...-20261216-060042.bin`), v6 06:46 IST (v5.2 slot saved in `...-20261216-064611.bin`), all with the user's approval (sketch slot only; loader verified, flag intact; v3 slot saved in `/var/lib/rustino/mcu-sketch-slot-before-20261215-214622.bin`, v3 source in `system/mcu-matrix/v3/`) | built on the board (v4 103,756 bytes, sha256 4ef3d6b2…; v5 113,564 bytes, sha256 bbada7cf…; v5.1 113,740 bytes, sha256 43dc6993…; v5.2 114,260 bytes, sha256 fd49416c…; v6 115,440 bytes, sha256 e35dd5ac…); reboot test passed 22:18 IST; v5: LCD found at 0x27, `ledd lcd` checked |

Unit tests: `cargo test --workspace` 1045 passed / 0 failed on 2026-12-27 (clippy clean, Mac + aarch64).
The netns suites run on the board's real kernel as an unprivileged user in throwaway user+net+mount+**pid**
namespaces (nothing can outlive a test; the board's network is never touched): `system/tests/*.sh`.

## 2b. OpenWrt feature coverage (audit 2026-12-14)

The user's OpenWrt list, in their order, then the other OpenWrt building blocks this router replaces. "Deployed"
= running on the board; "staged" = built, tested, waiting in `~/bin/stage`; tests: unit + board namespace suites.

| OpenWrt feature (package) | Rust component | State | Tests |
|---|---|---|---|
| 1. Firewall, zones, NAT, port forwards, apply-with-rollback (fw4, LuCI apply) | `rfw` (`[[zone]]`, `[[forwarding]]`, `[[rule]]`, `[[redirect]]`, `apply --confirm`) | **deployed** | 27 + 20 netns |
| 2. WAN client + multi-WAN failover (netifd, odhcpc, mwan3) | `wand` (DHCPv4 or static per WAN, metric failover usb0 ↔ USB Ethernet, probes) | **deployed** 2026-12-14 (NetworkManager off) | 52 + 16 netns |
| 3. Web interface (LuCI on uhttpd) | `rweb` (login, devices, Wi-Fi, network, firewall + port forwards, DNS, VPN, stats, system, Telegram access, queued changes applied as root) | **deployed** (Apple-style redesign, 2026-12-14) | 99 + 49 netns |
| 4. Guest Wi-Fi (second SSID + isolated zone) | `apd` guest BSS (ap_isolate) + `routerd` guest LAN + `rfw` guest zone | **deployed** | apd 71, routerd 65 |
| 5. Ad blocking (adblock) | `routerd` DNS blocking + weekly StevenBlack list, upstream AdGuard DNS (94.140.14.14/15.15) since 2026-12-15 | **deployed** (90,755 domains + AdGuard's filtering) | routerd 65, router netns 26 |
| 6. WireGuard VPN (wireguard-tools, luci-proto-wireguard) | `wgd` (user space, boringtun; peers, QR, firewall zone) | **deployed** 2026-12-14 (wg0 10.44.0.1, vpn zone committed) | 27 + 39 netns + 29 deploy |
| 7a. IPv6 (odhcp6c, odhcpd: RA, DHCPv6-PD, ULA) | `wand` (RA/SLAAC + DHCPv6-PD) + `routerd` (RA, RDNSS, ULA fallback, stateless DHCPv6) + `rfw` (v6 rules, optional NAT66) | **deployed** 2026-12-14 (behind the Mac: ULA only, no default router) | 55 netns |
| 7b. Statistics (luci-app-statistics, nlbwmon) | `rweb` sampler, 10 min / 24 h / 30 d, per device | **deployed** | in rweb |
| DHCP + DNS server (dnsmasq), static leases | `routerd` (`[[dhcp.static]]`) | **deployed** | 65 |
| Access point (hostapd) | `apd` (+ native Rust AP, replaces wpa_supplicant) | **deployed**; native AP **staged** for trial | 71 + nl80211 31 |
| Regulatory / channel (iw reg, wifi auto channel) | `apd` channel choice + rebuilt `ath.ko` | **deployed** | — |
| mDNS (umdns) | `mdnsd` | **deployed** (avahi off; 0.9 MB) | 36 + 39 netns |
| NTP client (sysntpd) | `wand` SNTP | **deployed** (timesyncd off) | in wand |
| WPA2 / WPA2-WPA3 | `apd` `security = "wpa2" / "wpa2-wpa3"` | **deployed** (WPA2) | in apd |
| Notifications (no OpenWrt default) | `alertd` (Telegram/Discord), `botd` (Telegram/Discord commands) | **deployed** (Telegram) | 47, 100 |
| LED control (ledtrig) | MCU sketch v4 on the 8x13 matrix + `ledd` (brightness, night mode, Tux animations, new-device heart) | **deployed** 2026-12-15 (night mode off since 21:47 IST) | ledd 18 + RPCs on the real MCU; LCD stats since 2026-12-16 |

Requested 2026-12-14, built and deployed the same day: SQM/QoS (`sqmd`, cake, replaces sqm-scripts; needed the
kernel modules in `system/kmods`), UPnP IGD + NAT-PMP/PCP (`upnpd`, off by default, LAN-only, replaces miniupnpd), a
Diagnostics page (ping/traceroute/DNS lookup/internet check via the sandboxed `rweb-diag` helper), Backup/Restore of
the settings (checked, all-or-nothing), and a 2.4 / 5 GHz switch on the Wi-Fi page. Not planned: dynamic DNS (the router sits behind the
server's NAT), Wi-Fi MAC filtering, PPPoE (no use here), 802.11r/k/v.

## 2c. TP-Link Archer C6 v5 parity (the user's home router, firmware 1.10.2; read from its admin app's routes)

| TP-Link section | OSSC router |
|---|---|
| Network map, network status, connections, usage stats | have: Overview, Devices, Statistics |
| Internet (basic/advanced), IPv6 | have: wand; IPv6 deployed 2026-12-14 |
| Wireless basic, guest network | have: apd + rweb Wi-Fi page |
| Firewall, port forwarding, UPnP, WireGuard server, time sync | have (upnpd deployed, off) |
| Diagnostics, backup/restore, reboot, QoS | have (deployed 2026-12-14; SQM on) |
| Parental controls (profiles, schedules, time limits, content filter) | **have** (2026-12-15): rfw `[[profile]]` (weekly windows, pause, daily limit) + routerd `[[dns.profile]]` (categories, lists, SafeSearch) |
| Access control (block/allow list) | **have**: rfw `[access]`, Block/Unblock on Devices (no deauth: a blocked device stays associated but gets no DHCP, router or internet) |
| Address reservation | **have**: Network page writes routerd `[[dhcp.static]]` |
| IP & MAC binding | **have**: rfw `[[ipmac]]`, import from current devices |
| DMZ host | **have**: rfw `[dmz]` (after port forwards and UPnP; the router's own ports stay) |
| Static routing | **have**: routerd `[[route]]` (protocol 82); add the routed subnet to the lan zone by hand |
| Wireless schedule | **have**: apd `[[schedule]]`, guest time limit |
| Time settings (time zone, NTP servers) | **have**: Time page (timedatectl via root apply); set to Asia/Kolkata 2026-12-15 |
| System log | **have**: `rweb-log` helper |
| Administration (admin password, session timeout) | **have**: current password required, checked again by root |
| LED control / night mode | **have**: ledd + sketch v3 (LED page: brightness 0-7, night schedule) |
| Scheduled reboot | **have**: `rweb-reboot.timer` written by root apply |
| DDNS | **have** (2026-12-15): `ddnsd` (DuckDNS, Cloudflare, dyndns2/No-IP, custom URL); Dynamic DNS page; installed, off (needs your account; behind the server's NAT the upstream needs a port forward too) |
| VPN client | **have** (2026-12-15): wgd `[client]` (wgc0), split or full tunnel (DSCP-marked LAN traffic, no policy routing in this kernel), kill switch; VPN page imports a wg-quick .conf; installed, off until configured |
| Port triggering, ALG | low priority (UPnP covers most cases) |
| OpenVPN, PPTP server | not planned (WireGuard; PPTP is insecure) |
| EasyMesh, Alexa, Google Assistant, TP-Link ID cloud, TR-069 (cwmp), IPTV/VLAN, WPS, operation mode | not applicable here |

## 3. Network design

- **Zones** (`/etc/rustino/firewall.toml`, rfw): `lan` wlan0 10.42.0.0/24 input accept; `guest` wlan0g
  10.43.0.0/24 input reject + DHCP/DNS/ICMP only, isolated (no lan access, no station-to-station: `ap_isolate`);
  `wan` usb0, enx* input reject (SSH allowed), masquerade; `vpn` wg0 10.44.0.0/24 (added by `deploy vpn`).
  Forwardings: lan→wan, guest→wan, vpn→lan, vpn→wan. Replies are accepted by conntrack before zone rules.
- **Addresses**: router 10.42.0.1 (`router.lan`); pools .100-.199 per LAN; leases 3600 s.
- **The server** (`server.lan` = 10.55.0.1, routerd `[[dns.host]]`) is **not on the same network** as the
  devices: they reach it through the board's NAT and it sees them all as 10.55.0.2; it cannot open connections to
  them. Without `[server]` every device and guest reaches its open ports (Docker publishes on all of its
  addresses). **Server access** (rfw `[server]`; the three dots next to a device on the Devices page, or Security >
  Server access): only listed LAN devices reach the server's addresses (10.55.0.0/24, 172.16.0.0/12 and
  192.168.0.0/16 for its Docker networks, 100.64.0.0/10 for its VPN address (NetBird; Tailscale uses the same range); its college address 128.0.88.26 is
  added by hand on the Server access page). Allowing the first device with the three dots also switches the limit on;
  until then the Devices page warns that every device reaches the server. All others,
  guests and VPN peers get a TCP reset / ICMP unreachable; taking a device off the list cuts its open connections;
  replies to connections the server opens (a port forward, the DMZ) are not limited. It is an allow list through NAT,
  not one network, and by MAC: a device on the main Wi-Fi that copies an allowed device's MAC gets in too.
  With the board on the Mac, 192.168.0.0/16 also covers the Mac's 192.168.2.x.
- **Berserk mode** (Security > Berserk mode; installed 2026-12-28 20:20 IST, first hour the same evening; the DNS half checked on the router, ways around it not tried from a phone yet): one hour for everyone, guests too. rfw
  `[berserk]` refuses other DNS servers, Private DNS (853) and the well-known DNS-over-HTTPS addresses; routerd adds the
  strict lists (`/var/lib/routerd/strict/`, HaGeZi pro plus + doh, 283,560 names). Both carry the end time, so it is over
  by itself, also after a restart. Phones with Private DNS set to a provider have no internet until then; VPN apps are not
  filtered. The server's lock is Server access, always, not a part of this. A start that nobody confirmed stays in
  firewall.toml (like every unconfirmed change): Stop on the page drops it; otherwise the next confirmed firewall change within
  that hour switches it on, and a reboot its firewall half.
- **Printer** (HP LaserJet Pro 3001/3008, seen by the server's CUPS on the college network on 2026-10-17, not
  visible on 2026-12-16): plan is to join it to "ossc router" (if it has 5 GHz Wi-Fi: the AP is 5 GHz only), so
  devices print to it directly (AirPrint/Mopria over mDNS on wlan0); the server cannot reach it then (NAT).
- **DNS**: routerd on 10.42.0.1/10.43.0.1:53, upstreams from `/etc/resolv.conf` (the WAN's DNS), cache 2048,
  blocking lists in `/var/lib/routerd/blocklists/` (StevenBlack unified hosts, weekly timer).
- **Wi-Fi**: country IN (user hint; with the rebuilt ath.ko it opens 36-48 and 149-165 immediately); "ossc router" and
  "ossc router guest" share one channel (radio limit: one channel, ≤ 2 APs); 80 MHz on 36 (centre 5210); WPA2-PSK.
- **One band at a time** (asked 2026-12-14; decision: keep 5 GHz): the WCN3990 is a single 1x1 radio and allows
  at most 2 APs on **one** channel, so 5 GHz and 2.4 GHz cannot run together. A USB Wi-Fi adapter is not an option
  while the board's only USB-C port is the server link (the kernel also lacks USB Wi-Fi drivers; ath9k_htc
  firmware is present, the module is not). apd keeps 2.4 GHz only as a fallback when 5 GHz cannot start.
- **IPv6**: off on the WAN (the server/Mac links provide none); deferred until an upstream offers it.
- **NetworkManager** still runs the WAN (usb0) until `deploy wan` (wand); wlan0 and wlan0g are NM-unmanaged
  (`/etc/NetworkManager/conf.d/90-rustino-wlan0.conf`).

## 4. Boot (measured)

- Stock 28.5 s → 18.6 s after debloat (9.4 → 5.8 GB) and kernel `quiet` (kernel 6.3 → 3.8 s).
- 2026-12-14 (rfw at boot, apd v1, rebuilt ath.ko): `systemd-analyze` 22.5 s from power-on (firmware 4.5 + loader
  1.4 + kernel 3.75 + userspace 12.8); AP up on 5 GHz 80 MHz at 21.0 s.
- 2026-12-14 08:02 cold start on the server link (apd v2): **AP up on 5 GHz 80 MHz 17.8 s after kernel start**
  (apd itself: 1.1 s, no scan), guest AP 0.75 s later; `systemd-analyze` 23.3 s total
  (`results/2026-12-14-cold-start-server.txt`).

## 5. Deployment

Everything is installed with `/usr/local/sbin/deploy` (source `system/deploy`) from `~/bin/stage` (SHA256SUMS).
Run each step as **one line from the Mac** (`ssh -t arduino@<board> 'sudo deploy STEP'`): lines pasted after a
bare `ssh` are swallowed at login. `/usr/local/sbin/deploy status` (no sudo) shows what runs.

| Step | Command | State |
|---|---|---|
| 1 firewall | `deploy firewall` then (new session) `deploy firewall-commit` | done 2026-12-14 |
| 2 routerd v2 | `deploy routerd` | done |
| 3 apd v2 | `deploy apd` | done (+ guest fix) |
| 4 web page | `deploy web` (password kept on redeploy; restarts rweb) | done; branding deployed 08:49 |
| 5 guest Wi-Fi | `deploy guest`, `guest-off`/`guest-on`/`guest-debug` | done (now "ossc router guest") |
| 6 blocklists | `deploy blocklists` | done |
| 7 wand | `deploy wan` → (new session) `deploy wan-commit`; `wan-revert` | done 2026-12-14 15:13 (online in 200 ms) |
| 8 VPN | `deploy vpn` → `deploy firewall-commit`; `vpn-off` | done 2026-12-14 15:12 |
| 9 tools + cleanup | `deploy tools`, `deploy cleanup` | done 2026-12-14 (6 packages, 26 MB removed) |
| 10 MCU link | `deploy mcu-link` / `mcu-link-revert` | optional |
| 11 mDNS | `deploy mdns-preview`, `deploy mdns` / `mdns-revert` | done 2026-12-14 15:11 |
| alerts | `deploy alerts` (installs a handed-over token from `~/.telegram.token.new`) | done 08:50 (chat_id pending) |
| bot | `deploy bot` (installs `~/botd.toml.new` + handed-over tokens) | done 08:51, Telegram-only |
| 12 cold start | power cycle; measure | done 2026-12-14 08:02 (server link) |
| 5 GHz fix | `~/ath-build/ath-userhints build/install/undo/status` | done |
| LED matrix | `sudo ~/mcu-matrix/flash-sketch-only /home/arduino/mcu-matrix/build/ossc_matrix.ino.elf-zsk.bin` | done 08:53 |
| Wi-Fi names | `ssid` in `/etc/rustino/ap.toml` + `systemctl restart apd` | "ossc router" / "ossc router guest" since 08:52 (backups ap.toml.prev, .prev2) |
| IPv6, SQM, UPnP, extras | `deploy firewall` + `firewall-commit`, `deploy routerd`, `deploy wan`, `deploy web`, `deploy sqm`, `deploy upnp` | done 2026-12-14 17:20-17:57 |
| TP-Link set | `deploy firewall` + `firewall-commit`, `deploy routerd`, `deploy apd`, `deploy web` (creates group `rweb-logs`), `deploy blocklists` (category lists) | done 2026-12-15 (reboot test passed) |
| LED night mode | flash sketch v3 (`flash-sketch-only ~/tplink-sketch/build/ossc_matrix.ino.elf-zsk.bin`), `bash ~/bin/tests/ledd-mcu-test.sh`, then `deploy led` | done 2026-12-15 04:20 IST (test 10/10; reboot test passed) |
| Tux animations | build `~/tux-sketch/ossc_matrix` (ino + generated `anims.h`), `flash-sketch-only ~/tux-sketch/build/ossc_matrix.ino.elf-zsk.bin`, stage the new ledd, `deploy led` | done 2026-12-15 21:47 IST, revised sketch 22:16 IST (reboot test passed 22:18: ledd found the sketch at 26.5 s, Wi-Fi up 19.5 s); LCD: sketch v5 + new ledd 2026-12-16 05:10 IST, v5.1 + home-screen ledd 05:50 IST, v5.2 + two-window ledd 06:01 IST, temperature on window 1 06:05 IST, today's total instead of the bar 06:15 IST, Wi-Fi window 20 s / home 10 s 06:25 IST, demos 06:47 IST |
| harden (2026-12-16, **done** 22:15 IST, all 6 items; watchdog committed 22:18; reboot test 22:33 passed: watchdog on, /home mounted, no failed unit, no restarts) | `sudo deploy harden` (asks for each item), `deploy harden-commit` (from a NEW session: keeps the watchdog), `deploy harden-status`, `deploy harden-undo` | hardware watchdog **on trial** in `/run/systemd/system.conf.d` (any reset drops it) until `harden-commit` copies it to /etc (qcom_wdt, max 32 s, `nowayout` 0: `RuntimeWatchdogSec=20s`, `RebootWatchdogSec=30s`), `kernel.panic=10` (was 0: a panic hung the board), no start limit + back-off to 1 min for wand apd routerd rweb mdnsd ledd sqmd wgd upnpd, `nofail` on /home/arduino (a bad /home would stop the boot in emergency mode), epoch file root-owned for wand, apt-daily timers off; item 7 (built 2026-12-16 night, **not run**): `fsck.repair=yes` on the running kernel's boot entry and /etc/kernel/cmdline (backups in /var/lib/rustino/harden, undone by `harden-undo`; tested in a user namespace on copies). A rerun skips the items already done |
| wand update | `sudo deploy wand` (2026-12-16): a new wand over a committed one: checks the config with the new binary, rolls back by itself if no WAN is online after 45 s. (`deploy wan` is the NetworkManager migration: its revert would bring NetworkManager back) | done 2026-12-16 22:16 IST (online in 200 ms, synced in 2 s) |
| server access | rfw: `deploy firewall` + `firewall-commit`; routerd: `[[dns.host]]` in /etc/routerd.toml + `deploy routerd`; rweb: `deploy web` (the Security > Server access page); server: one ufw rule (§8) | rfw + routerd done 2026-12-16 22:35/22:36 IST (rfw to be **redeployed** first: the reply fix, §12 0b); **2026-12-28 18:02 IST: rfw and the page with the three-dots menu deployed, the limit is on; your own devices and the ufw rule are left** (§12 0b) |
| Berserk mode | the new `deploy` first (rollback guards, strict lists), then `deploy blocklists`, `deploy firewall` + `firewall-commit`, `deploy routerd`, `deploy web`, `deploy dashboard` | **done 2026-12-28 20:20 IST**; the weekly refresh of the strict lists since 2026-12-30 15:09, with a `deploy blocklists` that tries again: one of GitHub's four file servers answers neither at home nor at the club (`system/tests/berserk-netns-test.sh` 50/50 on the board's kernel) |
| automatic speed (SQM) | the switch on the SQM page, after a comparison on the college line (docs/MORNING-CHECKLIST.md) | **deployed 2026-12-31, off** (both sqmd suites pass on the board's kernel; results/2026-12-31-sqm-auto.txt) |
| dashboard | `sudo deploy dashboard` → (new session) `sudo deploy firewall-commit`; `dashboard-off`; then on the server, as the desktop user: `router-screen install` | router part **deployed** 2026-12-27; `router-screen` installed on the server 2026-12-28 over SSH (Brave), its window not seen yet; **off since 2026-12-31**, replaced by the next line |
| terminal dashboard | the new `deploy` first; `sudo deploy terminal` (try it from a NEW session; `terminal-off`); on the server, as the desktop user: `router-screen install`; then `sudo deploy dashboard-off` → (new session) `sudo deploy firewall-commit` | router part **done** 2026-12-31 19:34-19:36 IST; the server's window is left (docs/MORNING-CHECKLIST.md) |
| native AP trial | `sudo ~/bin/stage/apd-native-trial [MINUTES]` (stops apd.service, runs the native AP, always restores apd.service on exit) | ready |

Rollback: `deploy rollback NAME` (previous binary + unit) for routerd apd rfw wand rweb rweb-diag rweb-log wgd rrouter mdnsd
alertd botd sqmd upnpd ledd rdash rtui (refused while the config uses a key the previous binary does not know: `[server]` for rfw,
`[[dns.host]]` for routerd, `[client]` for wgd, `full_tunnel` for rfw, the automatic speed for sqmd) (the previous staging directory is `~/bin/stage.prev`; the previous deploy script `/usr/local/sbin/deploy.prev`).
Install a new `deploy` from the stage before using its new steps: `sudo install -m 0755 ~/bin/stage/deploy /usr/local/sbin/deploy && sync`;
rfw and wand changes revert by themselves unless committed from a new session.

**Power cuts** (since the `deploy` of 2026-12-29): a program and its units are written beside the old ones as
`NAME.deploy-new`, forced to the disk and then renamed, and every step ends with a `sync`, so a cut leaves the old or the new
version, never an empty file. `NAME.prev` is not replaced by an empty file, by the same version (a step run twice) or by half a
step. After a cut: `deploy status` names empty files and a step that stopped halfway; run that step again. Not covered: a config line that a step
appends (`[guest]`, the VPN or dashboard zone, `[dns.blocking]`) is safe from the next restart of a service or the end of the
step, not from the moment it is written.

A **new board** does not need this table: `install.sh` (docs/install.md) does the first set-up with the same `deploy`, whose functions
`system/routinoq` reads. A release is the staging directory in one archive (`system/make-release`); on such a board `deploy` takes its files
from `/var/lib/rustino/release/current` when there is no `~/bin/stage`.

## 6. Operating it

- **Admin page**: http://10.42.0.1/ (or http://router.lan/) from "ossc router"; LAN only (rweb is sandboxed to
  10.42.0.0/24 and localhost). Stats history is saved every 15 min to `/var/lib/rweb/stats.json`.
- **Bots / alerts**: Telegram bot "OSSC Router" (@OSSCRTBot); Discord bot in the club server's private
  core-members channel (setup steps in the checklist). Alerts come from alertd; commands from botd.
- **SSH**: `ssh -J tower arduino@10.55.0.2` (through the server; the server password first, then the board's
  key or password) or `ssh arduino@10.42.0.1` from "ossc router". Host key alias `ossc.local`.
  The admin page does not answer on the cable side. From there: `ssh -D 1080 arduino@10.55.0.2`, then a browser with the
  SOCKS proxy `127.0.0.1:1080` and http://10.42.0.1/ (checked 2026-12-28).
- **NetBird** (**on the router since 2027-01-02**): `bash system/netbird/put-on-router` on the owner's Mac;
  it tries the page and SSH and keeps NetBird by itself (`deploy netbird-commit`), or shows why not (`deploy netbird-check`); `sudo deploy netbird-off` stops it; `sudo deploy netbird-devices 100.x.y.z ...` changes who may come in (the whole list, without a restart of NetBird).
  A phone that stays "Idle" and reaches nothing: turn off Lazy Connections in NetBird's dashboard (Settings > Clients). NetBird's own client (0.86.1, checksum
  pinned) in a locked-down service; without the commit it is off again after 5 minutes. rfw zone `netbird` (wt0): only the devices named (two since 2027-01-02: the owner's Mac and phone), ports 80 and 22,
  no forwarding either way; a redirect (`table ip rustino_netbird`) brings port 80 to 10.42.0.1. It may not touch DNS, routes of others or the
  firewall. Needs no kernel WireGuard and, by its settings, no policy routing. They are also let
  through rweb.service's own limit (`rweb.service.d/50-netbird.conf`). 85 MB of memory on the board. While it runs, Wi-Fi devices reach the server by 10.55.0.1, no longer by its NetBird address.
- **VPN** (after step 8): `sudo wgd peer add NAME [--endpoint HOST:51820] [--lan-only] [--qr]`, then
  `sudo systemctl reload wgd`.
- **LED matrix**: the Tux sketch (v6, with the LCD and the demos) loops forever; restore an earlier sketch (v5.2: `...-20261216-064611.bin`, v5.1: `...-20261216-060042.bin`, v5: `...-20261216-055008.bin`, v4: `...-20261216-051059.bin`, v3: `...-20261215-214622.bin`) with
  `flash-sketch-only --restore /var/lib/rustino/mcu-sketch-slot-before-*.bin`.

## 7. Security model

- **Services** run with systemd sandboxing: DynamicUser where possible (routerd, rweb, mdnsd, alertd, botd), only
  the capabilities needed (routerd: NET_BIND_SERVICE+NET_RAW; apd: NET_ADMIN+NET_RAW; wgd and rfw: NET_ADMIN),
  ProtectSystem=strict,
  SystemCallFilter=@system-service, MemoryDenyWriteExecute, RestrictAddressFamilies.
- **Secrets** (never printed, never in git, never in chat):

| Secret | Where |
|---|---|
| Wi-Fi passphrases | `/etc/rustino/ap.psk`, `ap-guest.psk` (root 0600), passed as systemd credentials |
| admin page password | `/etc/rustino/rweb.passwd` (argon2 hash, root 0640) |
| VPN keys | `/etc/rustino/wg.key` (+ `wg-psk-*`), root 0600 |
| Telegram token | `/etc/rustino/telegram.token` (root 0600); on the Mac in `sudo.txt` (`telegram_bot=`) |
| Discord webhook / bot token | `/etc/rustino/discord.webhook`, `/etc/rustino/discord-bot.token` (root 0600) |
| server password | `sudo.txt` on the Mac (`sudo_pass=`), 0600, git-ignored; used via `system/server/askpass-sudotxt` |

- **Firewall**: WAN input rejected except SSH (and UDP 51820 once the VPN is deployed); guests reach only the
  internet + DHCP/DNS; anti-spoofing per zone; mDNS is not answered on the WAN.
- **Never** (each has bitten or nearly bitten): run bare `adb`; delete
  `/var/lib/arduino-unoq-config/bootloader_burned.flag` (the board would reflash its MCU loader at boot); write
  MCU option bytes, burn the bootloader or use `arduino-cli upload` (it rewrites the loader when it differs);
  run `apt autoremove` (apt considers openssh-server and the Arduino packages removable since the debloat; they
  are now `apt-mark manual`); let the upstream machine join the router's Wi-Fi.

## 8. The server side

See `system/server/README.md`. Profile `unoq-usb` (shared, 10.55.0.1/24, IPv6 off), fixed lease 10.55.0.2
(`/etc/NetworkManager/dnsmasq-shared.d/90-ossc-router.conf`). ufw (deny in/routed) and Docker (FORWARD DROP)
are active; NetworkManager's shared mode inserts its own iptables rules when the link comes up (verified 2026-12-14:
nm-sh-in accepts DHCP/DNS, nm-sh-fw forwards 10.55.0.0/24, MASQUERADE), so no ufw change was needed.
For server access to services run on the server itself (not only Docker's published ports), one rule, approved
2026-12-16 but **not added yet** (on 2026-12-30 the server called the cable `usb0`, not `enx02554e4f5102`; look first:
`ip -br addr | grep 10.55.0.1`): `sudo ufw allow in on usb0 from 10.55.0.2 comment 'routinoq:
devices the router allows'` (undo: `sudo ufw delete allow in on usb0 from 10.55.0.2`). Add it only
after Server access is on and confirmed on the router, or every device and guest gets all of the server's ports.

## 9. The MCU (LED matrix)

See `system/mcu-matrix/README.md`. The sketch is built on the board with arduino-cli and Arduino's
`Arduino_RouterBridge` library; `flash-sketch-only` verifies the loader read-only (it was proven byte-identical to
the core's loader offline from the 2026-12-06 flash dump), saves the current slot, then writes only 0x08100000.

## 10. Results

| What | Result | File |
|---|---|---|
| routerd vs dnsmasq (DNS) | max qps 49,665 vs 37,628 (+32%); single client +52%; queries per CPU-second 66.7k vs 47.2k (+41%); RSS 2.3 vs 5.9 MB | `results/2026-12-13-router-routerd.txt` |
| Wi-Fi | 20 MHz: 76.1 Mbit/s (home); 2.4 GHz ch 1: ~50 Mbit/s; 80 MHz: iPhone link 433 Mbit/s, speed test 66 Mbit/s limited by the college/Mac upstream (board's own download 44-76 Mbit/s) | checklist |
| WireGuard (wgd) | 285 Mbit/s with both tunnel ends on the board; RSS 2.7 MB | `results/2026-12-14-wgd-netns-test.txt` |
| mDNS | mdnsd 2.4 MB vs avahi 5.7 MB | `results/2026-12-14-mdnsd-netns-test.txt` |
| 5 GHz fix | AP on ch 36 80 MHz at boot with no other AP nearby | `results/2026-12-14-ath-userhints.txt` |
| Boot | 28.5 → 18.6 s; 22.5 s total with firmware/loader today; 24.7 s total with every service on 2026-12-15 (Wi-Fi up 19.1 s after boot) | `results/2026-12-13-boot-*.txt`, `results/2026-12-15-tplink-deploy.txt` |
| SQM automatic, on the board's kernel in namespaces | a line that drops from 100 to 15 Mbit/s: followed in 0.8 s (down) and 2.0 s (up), ping 0-4 ms; with a fixed 60 on that line: 536 ms. The home line (3 Mbit/s up behind the limit of 216): found in 1.8 s, ping 3 ms; From 79 to 250 Mbit/s in 8 s; at 250 all of it together takes 43 % of the CPU (not measured over the real USB link and Wi-Fi) | `results/2026-12-31-sqm-auto.txt` |
| SQM automatic against fixed 79/216, the real home line, three pairs of 20 s | upload: ping median 35-78 ms instead of 1033-2289, at 2.6-3.2 Mbit/s instead of 1.9-5.5; download: 156 and 105 Mbit/s instead of 70 and 72, but once 14 instead of 71 (a slow spell of the line): left off | `results/2026-12-31-sqm-auto.txt` |
| SQM (home line via the Mac) | ping during an upload: 313 ms without, 40 ms with cake at 108/5.4 Mbit/s | `results/2026-12-14-deploy-ipv6-sqm-extras.txt` |
| Full board regression | 2026-12-15: 12 suites, 495 PASS / 0 FAIL (incl. new rfw-devices 60, routerd-profiles 32) | `results/2026-12-15-tplink-deploy.txt` |
| Live tests with a real phone (test phone) | 2026-12-15: address reservation, block/unblock, parental schedule + pause/resume + content filter + SafeSearch, IP-MAC binding (impostor dropped), guest isolation, guest time limit, Wi-Fi schedule (guest and all Wi-Fi) all PASS; static route and DMZ (TCP/UDP) PASS without the phone; router.lan needs the phone's Private DNS off | `results/2026-12-15-live-phone-tests.txt` |
| Native Rust AP on the radio | trial 1: the phone associated, WPA2 handshake, DHCP, 433 Mbit/s, internet flows; but it was kicked 5 times (reason 34, firmware low-ACK reports from power save); fixed (poll first, kick only without an answer); trial 2 (10 min): no kicks, the one low-ACK report was answered and the phone kept | `results/2026-12-15-live-phone-tests.txt` |

## 10b. Capacity (2026-12-14, on the server link)

| Limit | Value |
|---|---|
| Wi-Fi devices | **32** at once (driver limit; main + guest networks share the one radio) |
| DHCP addresses | 100 on the main network, 100 on the guest network |
| Internet through the server | **83-86 Mbit/s down, 252 Mbit/s up** (measured; the bottleneck) |
| USB link to the server | 480 Mbit/s is what the link negotiated (USB 2.0 speed), not the port's limit: the board announces a SuperSpeed-capable port (USB 3.1 in the datasheet), so a USB 3 cable may link faster (not tested); ~250-300 usable now (estimate) |
| Wi-Fi link per device | up to 433 Mbit/s (80 MHz, 1 stream); ~250 Mbit/s real for one close device (estimate) |
| DNS / VPN | ~49,700 lookups/s; WireGuard 285 Mbit/s: neither limits anything |

Rough guide for the ~85 Mbit/s internet share: chat/browsing 25-32 devices; video calls (~3 Mbit/s) ~25;
HD streaming (~5 Mbit/s) ~15; 4K (~25 Mbit/s) ~3. `results/2026-12-14-capacity.txt`.

## 11. Repository map

| Path | What |
|---|---|
| `crates/` | all Rust crates (table in §2); `Cargo.toml` workspace, release profile LTO + strip |
| `system/deploy` | the deploy tool; `system/router/` firewall/NAT/routerd configs; `system/usb-wan/` USB gadget WAN |
| `system/switch-mode` | router or normal Arduino desktop: `sudo switch-mode desktop`, `router`, `toggle`; changes only what starts at the next boot |
| `system/board-backup` | everything on the board (files, firmware areas, the MCU sketch) in one encrypted folder that checks itself: `make`, `status`, `check DIR`, `cat DIR PART` |
| `system/server/backup-to-server` | run on another Linux computer: fetches that backup over USB, goes on after an interruption, proves the copy |
| `system/debloat` | takes the desktop's packages off (`apply`) and puts exactly them back (`undo`, detached, with guards) |
| `system/tests/` | netns test suites (rfw, wand, router, rweb, wgd, mdnsd, rdash, deploy-vpn, deploy-dashboard, deploy-terminal) |
| `system/ath-userhints/` | the ath.ko rebuild tool |
| `system/mcu-matrix/` | LED matrix sketch + `flash-sketch-only` |
| `system/server/` | server access helpers and setup |
| `docs/` | this file, the checklist, the status-file contracts |
| `results/` | measurements and test logs |
| `backup/` | **private**: MCU flash dump, factory image (never redistribute, never commit) |
| `docs/research/` (`00-`…`10-*.md`, the synthesis report, `notes/`) | the original research phase (2026-12-06) |

Build: `cargo zigbuild -p CRATE --release --target aarch64-unknown-linux-gnu.2.36`; board lint with zig as the C
compiler for ring: `CC_aarch64_unknown_linux_gnu=<cargo-zigbuild wrapper> cargo clippy --target
aarch64-unknown-linux-gnu --target-dir target/clippy-a64`.

## 12. Open items

0a. Reliability pass (2026-12-16 evening; **deployed** 22:15-22:18 IST: `deploy harden` (all 6 items, watchdog
   committed), `deploy wand`; reboot test 22:33 passed, `results/2026-12-16-reliability-pass.txt`):
   - **Boot clock**. Found on the board: systemd 257 starts the clock at the mtime of
     `/var/lib/systemd/timesync/clock`. That file was frozen at 2026-12-14 20:45 because timesyncd is off,
     so every boot began 2 days in the past until wand (about 13 s in) moved the clock to its own saved time.
     The saved time was itself up to an hour old (it was written only at each hourly sync), so this boot was
     still 618 s behind until SNTP answered. A timer fired on that jump (`dpkg-db-backup`, LAST = 19:47:17,
     wand's restore). SNTP itself is fast: the "19:57:44 synced" line is stamped after the step. Fix: the new
     wand saves every 5 min, online or not, and at stop (unsynced, it only moves the time forward). It also
     keeps the epoch file current (`deploy harden` gives the file to root). The scheduled reboot keeps its
     15-min uptime guard. Calendar timers are not held until the first sync. That was a choice: a
     `time-sync.target` unit was not tried. With the epoch file current, a boot starts at most 5 min plus the
     time the router was off behind.
   - **Shut down from the admin page** (System). The UNO Q stays powered from USB after a poweroff, and
     **it starts again by itself unless the cable is pulled while the infinity symbol plays** on the matrix (the maintainers' experience;
     seen again 2026-12-31: poweroff over SSH at 22:03, running again within seconds). The page said the opposite until 2027-01-01. Earlier real poweroff over SSH on
     2026-12-28 at 11:53:22 IST: a clean shutdown, and the journal has no boot between it and the replug about 6 h
     later, so the watchdog did not bring it back (unless the cable was pulled within the first 30 s). After the
     replug the clock started 2.5 min behind the shutdown and was right within a minute; no failed unit.
   - `deploy harden`, see §5.
   - Service watchdog built (not deployed) for wand and routerd (`sdnotify`, §2); apd still has none (its
     loops are many; its radio watchdog covers the radio). `fsck.repair=yes` built as `deploy harden` item 7
     (not run: the root filesystem check runs at every boot, `systemd-fsck-root`, mode preen: anything beyond
     the safe fixes would stop the boot). Still open: a fall-back to `.rweb-bak` when a config fails its check at start.
   - The board's WAN is now the Mac's Internet Sharing (lease 192.168.2.24, gateway 192.168.2.1), not the
     server, as of 2026-12-16 19:47 IST.
   - Still to test (morning, someone at the board): a **power cut** (the boot should start at most 5 min behind),
     and the **shut down** (then replug).

0i. **One-command installer** (2026-12-31, results/2026-12-31-installer.txt, docs/install.md): `install.sh` fetches a release and starts
   `system/routinoq`: look, ask, switch on trial, `keep`. **Released as v0.1.0 on 2027-01-01** (a tag makes the release), not on the club's
   router. Rehearsed on Arduino's own system the same day (results/2027-01-01-installer-rehearsal.txt, system/tests/rehearsal).
   **Left:** somebody with a board fresh from the shop.
   The `deploy` of this version (Berserk mode's lists also from the author's mirror) is on the router since 2027-01-01 07:55 IST, and the
   lists are new; ads are blocked and other names answer.

0h. **Router or desktop** (2026-12-30, results/2026-12-30-desktop-mode.txt): the board is to be lent out for a few days as a normal
   Arduino desktop: router off, its settings and secrets stay on it (the owner's choice), App Lab on. `sudo switch-mode desktop`,
   `router` or `toggle`, then a restart; tried in both directions on the board, the way back typed in the desktop's own terminal.
   **In router mode since 07:31.** `sudo debloat undo` put back the 720 packages taken off on 2026-12-13.
   Not shown yet: the picture on a real monitor. A sketch uploaded from App Lab replaces ours on the LED matrix. `apt upgrade`
   may rebuild the start-up image with a driver that starts the audio processor too early (see the results file), or bring a newer
   kernel, for which our patched Wi-Fi and traffic-shaping modules would have to be rebuilt. With a monitor hub on the USB-C port
   there is no `usb0`.
0d. Dashboard: `rtui` (the terminal) took the place of the web page on 2026-12-31, at the user's wish. **Done on the router**: it opens
   at every ssh login in router mode; `rdash` is switched off (not deleted) and port 8088 closed, committed. The window on
   the server's monitor: `router-screen install` was run there by the owner on 2027-01-01 (over RustDesk, with kitty, because GNOME Terminal can only
   show blocks); whether the picture is sharp on the monitor itself has not been said. Since the same day blows have weight
   (`tux.effects = strong`, results/2027-01-01-rtui-weight.txt). A restart of the router brought all of it back (2026-12-31 20:08 IST). Results: results/2026-12-31-rtui.txt.
0b. Server access (2026-12-16 night): rfw `[server]` + routerd `[[dns.host]]` deployed (no `[server]` in the file
   yet, so nothing is restricted); the admin page (Security > Server access) and the server's ufw rule wait for the
   morning. Morning order: `deploy web` (after the shut-down test), turn Server access on with your own devices on the
   list and confirm, add the ufw rule (§8), move the board back to the server, then check from an allowed device,
   an unlisted one and a guest against both 10.55.0.1 and 128.0.88.26. Verified so far only in namespaces on the
   board's kernel (82/82) and with `server.lan` answering on the live router. Fixed after the deploy, not deployed:
   the first rule also rejected an unlisted device's replies to connections the server opened (DMZ, port forwards);
   the jump now has `ct direction original`, so **redeploy rfw before switching Server access on** (the deployed
   rule does nothing while firewall.toml has no `[server]`). 2026-12-28: the three-dots menu on the Devices page and
   the VPN range (NetBird, Tailscale) added; rfw and rweb **deployed 18:02 IST**, the limit is on. Seen with a real phone and the
   Fedora VM as the server: on the list it gets in, off the list it is refused at once and keeps its internet
   (results/2026-12-28-server-access.txt). Tested from the click to the packets on the board's kernel
   (`system/tests/server-access-netns-test.sh`, 28/28). The real server's addresses, read by its owner the same evening: 30 with its Docker networks, all covered except
   the college one, which is on the list too since that evening (`ssh tower 'bash -s' <
   system/server/access-check`, run by its owner, checks the list again later). Seen with the real server on 2026-12-30: a laptop
   off the list refused, on the list let in (results/2026-12-30-club.txt). **Left:** the ufw rule (§8), if wanted. `access-check` also runs on a phone (Termux).
0f. Admin page polish (**deployed** 2026-12-29 09:22 IST): a change keeps you on its page
   (no reload, no jump to Changes), the Confirm bar with the time left is on every page, More and the sidebar keep their
   place, a shorter device list on phones, plainer words. Only `rweb` changes; configs and status files stay as they are.
   Checks: results/2026-12-29-panel-polish.txt.
0g. Power cuts, 2026-12-29 08:43-08:50 and once at 09:21: the router restarted again and again because it lost its power
   on the USB cable (the Mac's port lost the connection, no overload counted; the journal just stops). It began when the
   cable was plugged in again; no cut from 09:21 to 21:36. One cut came 17 s after a `deploy web` and left every file that had
   just been written empty (3 programs, 7 units): they were not on the disk yet. Repair: delete the empty files, then
   `deploy web && sync`. Deleting comes first, because deploy copies the installed file to `.prev` and would replace the
   good old version with an empty one. The new `deploy` (§5) ends this: **installed** 2026-12-29 21:34
   IST and used once, for the panel; results/2026-12-29-deploy-powercut.txt.
0e. "No internet" on the panel and the dashboard, several times on the evening of 2026-12-28: not the router. The home
   internet line behind the Mac and the Fedora VM was full: one program on the Mac uploaded 3 to 7 MB at a time, the delay to the
   internet rose from 37 ms to 6.8 s meanwhile and fell back after it, while the cable to the VM answered in 0.7 ms.
   wand's probes are pings that count as lost after `timeout_ms = 1500`, so a full line looks like a dead one after three
   rounds. With one WAN nothing is switched: the route stays, the internet is slow, not cut. The router's SQM cannot help:
   it only shapes what goes through the router. So the pages now say "the internet is slow" while late answers still come, and
   "no internet" only when nothing answers: wand listens for late answers and writes `late_rtt_ms` (docs/status-files.md), rweb and
   rdash read it. What counts as down and the failover stay as they were. **Deployed** 2026-12-29 22:31 IST
   (`deploy web`, `deploy dashboard`, `deploy wand`; without the new wand the pages behave as before);
   results/2026-12-29-slow-internet.txt. The character display and the Telegram bot still say offline.
   On 2026-12-29 the router had no internet at all from 10:44 to 13:49 and from 18:08 to 21:23 (the bot could not
   connect either): real outages in front of the router, cause not known.
0c. Found while measuring (2026-12-16, read-only, nothing changed): the USB gadget exports `adb` (ffs.adb) and a
   serial port (acm.GS0, Arduino's monitor proxy, no login) next to the network function, so the machine at the
   other end of the cable (server or Mac) can open an adb shell on the router, past its firewall and SSH. Arduino's
   design; adbd.service also builds the gadget that carries usb0 (`usb-wan add` hooks into it), so it cannot just be
   switched off. Boot: the AP is up at 17.0 s, bounded by wlan0 (Wi-Fi firmware) at 11.8 s into userspace; every
   daemon starts in < 0.5 s; 290 MB RAM used.

0. Wi-Fi outage 2026-12-16 12:15-15:21 IST: the ath10k firmware stopped transmitting (`unhandled tx completion
   status 5`, then `failed to flush transmit queue`); `systemctl restart apd` fixed it. apd's radio watchdog now
   rebuilds the AP after 5 min with no client (crates/apd README "Radio watchdog"). Root cause in the firmware/driver
   unknown; if it recurs and a rebuild does not help, collect `journalctl -k` around it before rebooting.
0. TP-Link set (2026-12-15): LED night mode done (sketch v3 flashed, ledd deployed); time zone set to Asia/Kolkata
   (2026-12-15 04:18 IST, through the admin page's apply path; clock synced by wand); WireGuard client mode and
   DDNS not started; no deauth of blocked devices; static routes need the routed subnet added to the lan zone.
   Home line: GitHub's 185.199.109.133 does not answer from the Mac or the board, so each blocklist download that
   picks it first waits 25 s (curl then moves on).

1. Done 2026-12-14 08:02: board on the server (rear USB 3.0 port), NAT through ufw/Docker works, cold start
   measured. 4 phones were online through the server at 08:30 (leases + Wi-Fi stations).
2. Telegram done (2 allowed chats; alerts to <chat-id-1>). The board runs at ~46.5 °C on the server, above the 45 °C
   alert limit: alerts every 30 min unless `threshold_c` in /etc/rustino/alertd.toml is raised.
   Allow more users: they send /id to @OSSCRTBot; add the id to `allowed_chat_ids` in /etc/rustino/botd.toml;
   `systemctl restart botd`. A Telegram group (negative id) gives every member access.
3. Discord bot IDs (application, server, channel, core role); `deploy bot` (Telegram works without them).
4. Done 2026-12-14: steps 7, 8, 9, 11 deployed and a reboot test passed (all services up, no failed units,
   `results/2026-12-14-reboot-after-full-deploy.txt`). NetworkManager, avahi, timesyncd, thermald and cron are gone
   from the running system.
5. Native AP backend: radio trial (`apd-native-trial`), then make it the default and retire wpa_supplicant.
   Fixed 2026-12-15: apd's channel planner no longer counts the board's own BSSIDs (scan cache) as neighbours.
6. IPv6 deployed 2026-12-14; behind the Mac (RAs with a ULA, no IPv6 internet) routerd advertises no default router
   (`default_router = "auto"` needs a delegated prefix; "always" + rfw masq6 for NAT66). rweb's 24 MB RSS after
   login (argon2 working memory) could be trimmed.
7. SQM set for the college line on 2026-12-15: 79000/216000 kbit (measured 86-90/240 Mbit/s); home settings in /etc/rustino/sqm.toml.prev-home. Since 2026-12-31 250000/250000 fixed, for the line of about 900 measured at the server that day (the settings before: sqm.toml.prev-79).
8. Paused 2026-12-15 06:47 (board taken to college). First at college: remove the test reboot schedule
   (`rweb-reboot.timer`, every Tuesday 06:44, set by the live test), check whether the 06:44 scheduled reboot fired
   (the board vanished from the Mac's USB at 06:46), check LED night mode ended at 07:00, set SQM for the college
   line, then review/test/deploy the WireGuard client and DDNS (being built). Not testable without the user: the admin
   password change in a browser.
