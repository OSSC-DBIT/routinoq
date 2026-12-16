# apd: the router's Wi-Fi access point manager

`apd` takes `wlan0` over from NetworkManager, which keeps only the WAN side (Ethernet now,
USB later). DHCP and DNS stay with `routerd`. At start-up it runs these steps, each timed and
logged on one line:

1. **interface**: wait for `wlan0` (up to `interface_timeout_ms`), switch it to station mode and set it up.
2. **country**: request the regulatory domain (`country`, e.g. IN) and wait until the kernel applies it.
3. **scan**: scan the candidate channels and stop waiting as soon as the kernel reports the
   results (`NEW_SCAN_RESULTS`). This chip's EEPROM regdomain is world-roaming (0x406c), so
   5 GHz channels stay "no-IR" (no AP) until a beacon has been heard on them; after
   `country = IN` only ch 36 and 149 were open on the board.
   - Only these frequencies are scanned: every 20 MHz piece of the 40/80 MHz blocks the
     configured 5 GHz channels could use (default: 36-48, 149-161 and 165, 9 frequencies), plus
     2.4 GHz only when it is the preferred band (it never needs beacon hints). The kernel probes
     actively where allowed and listens passively on no-IR channels.
   - `scan_timeout_ms` (default 2500, was 4000; the first board run spent its whole 4 s on a scan
     of every channel). On a timeout the scan is aborted and the kernel's cached results are used.
   - `scan = "auto"` (default) skips the scan when the preferred channel is already usable at the
     full configured width before any scan (a scan could then only reorder equally wide channels
     by crowding); `scan = "always"` always scans.
4. **channel**: list every configured channel that may beacon.
   - Disabled, no-IR, radar/DFS and `avoid_channels` are skipped.
   - The order is widest first (80 > 40 > 20 MHz), then least crowded, then config order.
     Every 20 MHz piece of a wide channel must be allowed.
   - Then 2.4 GHz: the least crowded of 1/6/11, counting overlapping channels.
   - If nothing may beacon, it scans again with backoff.
5. **ap**: write `/run/apd/private/wpa_supplicant.conf` (0600, in a 0700 directory) and start
   `wpa_supplicant -i wlan0 -D nl80211 -c …`, attached to its control socket. It waits for
   `AP-ENABLED` (or for the kernel to show the interface as an AP on a channel). On a timeout it
   tries the next candidate: the same channel narrower first, then the next channel, then 2.4 GHz.
6. **address**: add `lan_address` (10.42.0.1/24) with rtnetlink and set the link up.
7. Log `AP up on ch N (band, W MHz; asked for W MHz) in X ms since apd start, Y ms since boot`.
   The width reported is what the kernel actually runs, not what was asked for.
8. **guest** (optional, `[guest]`): create a second AP interface on the same radio and channel and
   start it (see "Guest Wi-Fi" below). If it fails, the main AP keeps running and the guest is
   retried with backoff (5 s doubling to 2 min).

After that it supervises:
- It logs client connects and disconnects.
- If wpa_supplicant exits, it is restarted with backoff.
- On `AP-DISABLED` it re-plans from the scan (the guest is stopped first: both APs must share
  one channel) and starts the guest again on the new channel.
- It writes `/run/apd/status.json` every 5 s and on every client connect/disconnect.
- SIGTERM stops the guest (wpa_supplicant, address, interface), then the main wpa_supplicant
  (TERMINATE, then kill), removes the address and deletes `status.json`.

The passphrase is never logged. `--dry-run` prints the config with it redacted.

## wpa_supplicant AP options used

`ctrl_interface=/run/apd/private/ctrl`, `country=XX`, `ap_scan=2`, and one network block (the
guest's config is the same with its own SSID, passphrase and security):

| option | why |
|---|---|
| `mode=2`, `frequency=MHz` | AP on the chosen primary channel. `ap_scan=2` starts it without a scan first; apd has already scanned |
| `proto=RSN`, `pairwise=CCMP`, `group=CCMP` | WPA2 with AES only, no TKIP |
| `key_mgmt=WPA-PSK` | `security = "wpa2"` (default) |
| `key_mgmt=WPA-PSK SAE`, `ieee80211w=1` | `security = "wpa2-wpa3"`: transition mode. PMF is optional, so WPA2-only clients still join. Needs a passphrase, not a 64-hex PSK |
| `psk="…"` or `psk=<64 hex>` | The passphrase must be 8-63 printable ASCII characters. wpa_supplicant reads up to the last quote |
| `ssid="…"` or `ssid=<hex>` | Hex whenever the SSID has a quote or anything non-printable, so it cannot break the file |
| `ht40=1` / `ht40=-1` | 40/80 MHz: HT40 with the secondary channel above/below the primary |
| `vht=1`, `max_oper_chwidth=1`, `vht_center_freq1=MHz` | 80 MHz VHT (only for 80 MHz) |

These are the documented wpa_supplicant 2.10+ network-block options. Whether this build of
wpa_supplicant honours the width options in AP mode has to be checked on the board. The
`AP up` line shows the width the kernel really uses, and so does `wifictl iface wlan0`.
If it comes out narrower, the AP still works at 20 MHz.

## Files

- `/etc/rustino/ap.toml`: the config. Check it with `sudo apd --check-config /etc/rustino/ap.toml`.
- `/etc/rustino/ap.psk`: the passphrase, one line, owner root, mode 0600. apd refuses a file that
  other users can read, or that group or others can write. It reaches apd as the systemd credential
  `wifi-psk`; `psk_file` in the config overrides that.
- `/etc/rustino/ap-guest.psk` (or `/etc/credstore/wifi-guest-psk`): the guest passphrase, same
  rules. Optional: without it the guest AP stays off and the main AP runs normally.
- `/run/apd/status.json`: runtime status for rweb and others (format in `docs/status-files.md`):
  per AP its role (`lan`/`guest`), interface, SSID, channel, frequency, width, band, `up_since` and
  clients (MAC, signal, connected/inactive time, RX/TX rate, bytes). TX rate is `null` when the
  driver does not report one (ath10k on this board does not for AP clients).
- `/run/apd/private/` (0700): the generated wpa_supplicant configs and control sockets.

An example with every option is in `ap.toml.example`.

```toml
interface = "wlan0"
country = "IN"
ssid = "ardn5"
lan_address = "10.42.0.1/24"
bands = ["5", "2.4"]                              # preference order
channels_5 = [36, 40, 44, 48, 149, 153, 157, 161, 165]
channels_24 = [1, 6, 11]
avoid_channels = [149]                            # the home router's channel
width_5 = 80                                      # 80, 40 or 20 (narrowed automatically if not allowed)
security = "wpa2"                                 # or "wpa2-wpa3"
scan = "auto"                                     # or "always"
scan_timeout_ms = 2500
ap_timeout_ms = 10000

[guest]                                           # optional second AP for guests
ssid = "ardn5-guest"
```

## Deploy (on the board, as root)

Keep the Ethernet WAN connected while doing this: it is the way back in if Wi-Fi does not come up.

1. Binaries: build them on the Mac with
   `cargo zigbuild -p apd -p wifictl --release --target aarch64-unknown-linux-gnu.2.36`, then
   `install -m 0755 apd wifictl /usr/local/bin/`.
2. The secret, copied from NetworkManager's profile without printing it:
   ```sh
   sudo sh -c 'umask 077; mkdir -p /etc/rustino; sed -n "s/^psk=//p" /etc/NetworkManager/system-connections/rustino-ap.nmconnection | head -n1 | tr -d "\n" > /etc/rustino/ap.psk; chmod 600 /etc/rustino/ap.psk'
   ```
   NetworkManager's keyfile escapes `\` as `\\` and leading or trailing spaces as `\s`. If the
   passphrase has any of those, write the file by hand instead.
3. The config, with the SSID from the same profile:
   ```sh
   ssid=$(sudo sed -n 's/^ssid=//p' /etc/NetworkManager/system-connections/rustino-ap.nmconnection | head -n1)
   printf 'country = "IN"\nssid = "%s"\navoid_channels = [149]\n' "$ssid" | sudo tee /etc/rustino/ap.toml
   sudo apd --check-config /etc/rustino/ap.toml
   sudo apd --dry-run          # safe next to the running NM AP: no link/type changes
   ```
4. Hand `wlan0` from NetworkManager to apd. The NM profile is kept as the fallback:
   ```sh
   printf '[keyfile]\nunmanaged-devices=interface-name:wlan0\n' | sudo tee /etc/NetworkManager/conf.d/90-rustino-wlan0.conf
   sudo nmcli connection modify rustino-ap connection.autoconnect no
   sudo nmcli general reload conf          # NM releases wlan0 (its AP stops)
   sudo install -m 0644 apd.service /etc/systemd/system/apd.service   # RuntimeDirectoryMode 0755 + ImportCredential for the guest
   sudo systemctl daemon-reload && sudo systemctl enable --now apd
   journalctl -u apd -b -o cat              # the step lines and "AP up on ch …"
   wifictl iface wlan0; wifictl stations wlan0
   ```
   `routerd` and `rustino-nat` need no change: routerd binds to wlan0 and uses IP_FREEBIND, and
   the NAT rules match by interface name.

## Guest Wi-Fi

An isolated second network on the same radio: `wlan0g`, 10.43.0.1/24 (the `guest` zone of rfw,
which lets guests reach only the internet plus DHCP/DNS on the router, never the LAN).

```toml
[guest]
ssid = "ardn5-guest"          # must differ from the main SSID
# enabled = true
# interface = "wlan0g"
# address = "10.43.0.1/24"    # must not overlap lan_address
# security = "wpa2"           # or "wpa2-wpa3"
# isolate = true              # no client-to-client traffic inside the guest network
# mac = "16:b5:cd:e4:19:0b"   # default: wlan0's MAC with the locally-administered bit set
# psk_file = "/etc/rustino/ap-guest.psk"
```

Set it up (as root), then restart apd:
```sh
sudo sh -c 'umask 077; read -rsp "guest Wi-Fi password: " p; echo; printf %s "$p" > /etc/rustino/ap-guest.psk'
printf '\n[guest]\nssid = "ardn5-guest"\n' | sudo tee -a /etc/rustino/ap.toml
sudo apd --check-config /etc/rustino/ap.toml && sudo systemctl restart apd
journalctl -u apd -b -o cat | grep -i guest
```
routerd must also serve DHCP/DNS on `wlan0g` (its guest LAN), and rfw's guest zone must be active.

How it works, and what to watch on the first real run:
- **Interface:** `NL80211_CMD_NEW_INTERFACE` on wlan0's phy (`NL80211_ATTR_WIPHY`,
  `NL80211_ATTR_IFNAME` = wlan0g, `NL80211_ATTR_IFTYPE` = AP, `NL80211_ATTR_MAC` = derived MAC),
  removed with `NL80211_CMD_DEL_INTERFACE` on stop. A leftover wlan0g from a killed apd is removed
  at start-up. This radio allows two APs only on one channel ("2 x {AP, …}; different channels
  <= 1"), so the guest always uses the main AP's channel and width.
- **MAC:** mac80211 may refuse a MAC outside the phy's address mask (`-EADDRNOTAVAIL`); then set
  `mac` explicitly (e.g. wlan0's MAC with the last byte + 1).
- **wpa_supplicant:** a second process, `-i wlan0g -c /run/apd/private/wpa_supplicant-guest.conf`
  (with `backend = "native"`, a second BSS in the apd process instead).
- **Isolation:** wpa_supplicant's AP mode has no `ap_isolate` option, so apd makes the same
  kernel call hostapd does: `NL80211_CMD_SET_BSS` with `NL80211_ATTR_AP_ISOLATE = 1` after
  `AP-ENABLED`. If the driver refuses it (logged), guests can still reach each other at layer 2
  (mac80211 forwards inside the BSS before netfilter sees it); rfw still keeps them off the LAN.
- **Address:** `address` on wlan0g with rtnetlink, then link up.

## Wi-Fi schedule and guest time limit

TP-Link's "wireless schedule": windows in **local time** (`/etc/localtime`, re-read within 10 s
when the web page changes the time zone) when a network is **off**, and an end time for the guest
network. Without `[[schedule]]` and `guest.until` nothing changes (no `schedule` in status.json,
the same log and summary lines).

```toml
[[schedule]]                 # at most 16 entries
networks = ["guest"]         # "main" (the whole Wi-Fi: both networks stop) and/or "guest"
days = ["mon", "tue", "wed", "thu", "fri"]   # mon..sun, or "all", "weekdays", "weekend"
off = "23:00"                # HH:MM, 24-hour
on = "06:00"                 # on <= off: the window runs into the next day ("24:00" = midnight)

[guest]
ssid = "ardn5-guest"
until = 1797300000           # optional: unix seconds; the guest network turns off then and stays
                             # off (the web page's "guest Wi-Fi on for N hours")
```

- A window belongs to the day it starts on: `days = ["fri"]`, `off = "23:00"`, `on = "06:00"` is
  Friday night until Saturday 06:00.
- **Guest off** (a `guest` window, or `until` reached): the guest BSS stops in place (its
  wpa_supplicant, address and `wlan0g` go, as on stop) and starts again when the window ends;
  the main network and its clients are not touched, apd does not restart.
- **Main off** (a `main` window): both networks stop; `wlan0` is set down (no beacons) but keeps
  its LAN address, so routerd and rweb keep their sockets; apd waits, then plans the channel
  again and starts both. While it is off the Wi-Fi admin page is unreachable over Wi-Fi (use
  SSH over the WAN, or wait for the window to end).
- **Native backend:** a schedule or `guest.until` makes apd run the wpa_supplicant backend
  (logged as `backend native: a Wi-Fi schedule ... runs with the wpa_supplicant backend only`).
- **status.json** (only with a schedule or a time limit configured): a network that is off is
  absent from `aps`, and

  ```json
  "schedule":{"main":"on","guest":"off","reason":"schedule","next_change":1797300000,"guest_until":null}
  ```

  `main` is `on`/`off`; `guest` is `on`/`off`/`none` (no usable guest network); `reason` says
  why something is off (`"schedule"`, `"time limit"`, or null); `next_change` is when the state
  changes next (unix seconds, within 8 days, else null); `guest_until` echoes the time limit.
- Log lines: `schedule: Wi-Fi off until Tue 06:00 (in 7 h 0 min)`, `schedule: guest Wi-Fi off
  until ...`, `guest AP: switched off by the schedule`, `schedule: Wi-Fi back on`.
- Validation (`apd --check-config`): `networks` non-empty, only `main`/`guest`, no repeats; days as
  above; times `HH:MM` (`on` may be `24:00`), `off` != `on`; `guest.until` 1 to 4102444800.

## Radio watchdog

On 2026-12-16 the ath10k firmware stopped transmitting (kernel: `failed to flush transmit queue`)
while wpa_supplicant kept running and apd still reported the AP as up: every client timed out
within six minutes and none could join for three hours, until `systemctl restart apd`. apd only
restarted wpa_supplicant when it exited, and it cannot read the kernel log (`ProtectKernelLogs`).

So apd watches what the stall does: when neither network has had a client for `watchdog_empty_s`
(default 300 s), it rebuilds the AP like an `AP-DISABLED` (stop wpa_supplicant, re-plan, start,
about 0.7 s) and logs `watchdog: no client for N s; rebuilding the AP`. It never fires while a
client is associated, so an empty house costs only an unseen beacon gap. While the AP stays empty
the wait doubles (5, 10, 20 ... min) up to `watchdog_max_s` (4 h); a client resets it. Before the
first client of an apd run the first wait is 4 x `watchdog_empty_s`. Timing uses the monotonic
clock (no RTC). `watchdog_empty_s = 0` turns it off. wpa_supplicant backend only; the native
backend (not deployed) has its own station handling. Not covered: a stall that leaves some
clients associated, and a firmware state that a fresh wpa_supplicant cannot clear (that needs a
reboot; apd never reboots the board).

## Native AP backend (`backend = "native"`)

apd can run the APs itself instead of starting wpa_supplicant: a hostapd-equivalent for
WPA2-Personal (PSK, CCMP) in `src/native/`, both BSSes (main and guest) in the apd process and
one event loop, no wpa_supplicant (3.3 MB binary; three instances used ~35 MB RSS on the board).
The default stays `backend = "wpa_supplicant"`; nothing changes unless the config says
`backend = "native"`.

What it does, as hostapd does on a mac80211 driver without AP SME (this board: ath10k,
`device_ap_sme=0`):

- **Bring-up:** interface down, type AP, up; frame registrations (Authentication,
  (Re)Association Request, Disassociation, Deauthentication, Probe Request, Action) and the
  unexpected-frame registration on a per-BSS netlink socket; `START_AP` with beacon head/tail,
  probe response template (when the driver offloads probe responses, as ath10k does), chandef
  (`WIPHY_FREQ`, `CHANNEL_WIDTH`, `CENTER_FREQ1` from the channel choice), WPA2/CCMP/PSK suites and
  `SOCKET_OWNER`. `SET_BSS`: basic rates, slot time (2.4 GHz), HT operation mode, `ap_isolate` for
  the guest. Then the GTK (`NEW_KEY` key id 1 + `SET_KEY` default multicast).
- **Elements:** SSID, rates (basic 6/12/24 on 5 GHz, 1/2/5.5/11 on 2.4 GHz), DS Parameter Set,
  Country (from the kernel's channel list for the country), ERP + Extended Rates (2.4 GHz), RSNE
  `30 14 01 00 00 0f ac 04 01 00 00 0f ac 04 01 00 00 0f ac 02 0c 00`, HT Capabilities/Operation
  and VHT Capabilities/Operation (80 MHz with the centre apd chose) from the phy's capabilities,
  Extended Capabilities (operating mode notification), WMM Parameter element. `apd --dry-run`
  prints the beacon head and tail in hex.
- **Stations:** open-system authentication; (re)association checks (SSID, basic rates, RSNE:
  CCMP group and pairwise, AKM PSK, no PMF required; status 1/18/40-44/31 otherwise), AID,
  `NEW_STATION` (associated, not authorized, WME/HT/VHT caps) before the response; the 4-way
  handshake starts once the response is acknowledged. After a valid message 4: `NEW_KEY` (PTK),
  `SET_STATION` authorized, "client connected". Deauthentication/Disassociation from clients,
  class-3 frames from unknown stations (deauth reason 7), low-ACK reports (reason 34), idle clients
  polled after `max_inactivity_s` and disassociated (reason 4) without an answer, a broadcast
  deauthentication on stop. Unhandled Action frames are returned to the sender (category | 0x80).
- **Keys:** PSK = PBKDF2-HMAC-SHA1(passphrase, SSID, 4096); PTK via PRF-SHA1; EAPOL-Key
  descriptor version 2 (HMAC-SHA1-128 MIC, AES key wrap for the GTK KDE); the ANonce stays the same
  across retransmissions, every message gets a new replay counter, each message is sent at most
  4 times 1 s apart; no PMKID in message 1. GTK rekey every `gtk_rekey_s` with the group key
  handshake (the kernel switches to the new key once every client has it). Keys are zeroed when
  dropped and never logged.
- **Brute force:** two wrong MICs end a handshake (deauth reason 15); after three failed
  handshakes a client is refused authentication for 10 s, doubling up to 5 min, forgotten after
  10 min without failures.
- **EAPOL transport:** `eapol_transport = "auto"` uses nl80211's control port
  (`CONTROL_PORT_OVER_NL80211`, `CMD_CONTROL_PORT_FRAME`) when the phy has it, else a packet socket
  bound to ETH_P_PAE (CAP_NET_RAW, already in apd.service).
- **Fallback:** with `native_fallback = true` (default), if no candidate channel starts natively,
  the phy cannot do it, the native AP fails later (even a panic), or the EAPOL path looks broken
  (three clients associated without sending a single EAPOL frame before any handshake ever
  completed), apd stops everything native
  (APs stopped, sockets closed, guest interface deleted, wlan0 back to station mode) and runs the
  wpa_supplicant backend for the rest of the run. The kernel also stops a native AP by itself
  when apd exits (`SOCKET_OWNER`).
- **Not supported:** WPA3/SAE and PMF (a `wpa2-wpa3` config runs wpa_supplicant whatever `backend`
  says, with a warning), 802.11b-only clients on 2.4 GHz (no ERP protection; refused with status
  18), PTK rekeying, WPS, 802.11r/k/v, U-APSD advertisement.

Logs keep the wpa_supplicant backend's lines (`step ap: native AP beaconing on …`, `AP up on ch
…`, `client connected: …`, `guest AP up on ch …`); `APD_DEBUG=1` adds one line per management
frame and handshake step (never keys). status.json has the same format; clients are the stations
that completed the handshake.

### First trial on the board

Keep Ethernet connected. The deployed apd (wpa_supplicant) is the rollback.

1. Copy the new binary next to the deployed one: `sudo install -m 0755 apd /usr/local/bin/apd.new`.
2. A native copy of the config, `backend` as the first line (a key after the `[guest]` header
   would belong to the guest table): `sudo sed '1i backend = "native"' /etc/rustino/ap.toml |
   sudo tee /etc/rustino/ap-native.toml`, then
   `sudo apd.new --check-config /etc/rustino/ap-native.toml`. Run by hand, apd reads the
   passphrases from /etc/rustino/ap.psk and /etc/rustino/ap-guest.psk; if the guest one only
   exists as /etc/credstore/wifi-guest-psk, add `psk_file = "/etc/credstore/wifi-guest-psk"` to
   the copy's `[guest]` table.
3. `sudo apd.new --dry-run --config /etc/rustino/ap-native.toml`: read-only; check "native backend:
   usable", the EAPOL transport, probe response offload, and the START_AP chandef.
4. `sudo systemctl stop apd`, then in the foreground:
   `sudo env APD_DEBUG=1 /usr/local/bin/apd.new --config /etc/rustino/ap-native.toml`
   (reads /etc/rustino/ap.psk and ap-guest.psk directly). Expect `step ap: native AP beaconing`
   and `AP up on ch 36 (5 GHz, 80 MHz …)`, then the guest lines.
5. Connect a phone to the main and the guest SSID; watch `client connected`, check
   `wifictl stations wlan0` / `wlan0g`, DHCP from routerd, browsing, guest isolation; try a wrong
   password (expect `handshake failed … wrong passphrase?`).
6. If the handshake does not complete with `eapol_transport = "auto"`, retry with
   `eapol_transport = "packet"` (and the other way round).
7. Rollback at any point: Ctrl-C (clean stop: broadcast deauth, STOP_AP, guest removed), then
   `sudo systemctl start apd`. If apd.new is killed instead, the kernel stops its APs itself;
   `systemctl start apd` removes the leftover guest interface.

## Go back to NetworkManager's AP

```sh
sudo systemctl disable --now apd
sudo rm /etc/NetworkManager/conf.d/90-rustino-wlan0.conf
sudo nmcli general reload conf
sudo nmcli connection modify rustino-ap connection.autoconnect yes
sudo nmcli connection up rustino-ap
```

## Limitations

- At most one guest AP, on the main AP's channel; IPv4 only on the LAN side.
- The Wi-Fi schedule needs the wpa_supplicant backend, and switches whole networks (not single
  clients); it follows the system clock, which wand sets by SNTP after a boot.
- No DFS channels: they would need radar detection.
- 2.4 GHz is always 20 MHz.
- Channels are chosen at start-up and after `AP-DISABLED`, not while clients are connected.
- Country: the kernel takes a user hint. With country IN, a home AP advertising "US" no longer
  applies, because wlan0 is not a client.
