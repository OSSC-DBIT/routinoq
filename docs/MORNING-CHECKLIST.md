# Morning checklist: put the Rust router into service (2026-12-14)

> The end-to-end overview (topology, components, security, results) is `docs/OSSC-ROUTER.md`; this file is the
> step-by-step log.

Everything below is staged on the board in `~/bin/stage` (checksums verified) and was tested overnight
without root in throwaway network namespaces on the board's real kernel:

| Test | Result |
|---|---|
| Firewall `rfw` (system/tests/rfw-netns-test.sh) | 20/20 |
| WAN manager `wand`: DHCP, routes, DNS, failover, failback, stop (wand-netns-test.sh) | 16/16 |
| Whole router minus the radio: wand + routerd v2 (LAN, guest, blocking) + rfw (router-netns-test.sh) | 26/26 |
| Web admin `rweb`: login, rate limit, CSRF, escaping, headers, queued changes, statistics page (rweb-netns-test.sh) | 29/29 |
| `rrouter` (Rust arduino-router) test suites run on the board's kernel (pty as the MCU) | 28/28 |
| VPN `wgd`: unit + loopback-handshake tests on the board | 27/27 |
| VPN `wgd` end to end: TUN + real handshake through rfw, DNS from the real routerd, VPN->LAN, VPN->internet (NAT), anti-spoofing, reload, restart (wgd-netns-test.sh) | 39/39 |
| mDNS responder `mdnsd` (replaces avahi): OSSC.local, DNS-SD, conflicts, goodbye, address changes (mdnsd-netns-test.sh) | 39/39 |
| `deploy vpn` itself, as fake root over temporary /etc/rustino, /usr/local/bin, /etc/systemd/system: install, missed confirm window, re-run, commit, vpn-off (deploy-vpn-test.sh) | 29/29 |

Bugs found and fixed by those tests: wand dropped DHCP replies whose UDP checksum the kernel had not filled
in yet (now uses PACKET_AUXDATA like dhclient/udhcpc); wand kept a released address on stop; rweb wrote
ad-blocking settings in a format routerd did not read; `deploy vpn` wrote the VPN key where wgd.service does
not look. Found by reading the code: several `deploy` steps piped into `head`/`grep -q`, which under
`pipefail` can turn a success into a reported failure (fixed everywhere). The test scripts themselves leaked
background processes inside their throwaway namespaces; they now run in their own PID namespace (nothing can
outlive them), and every suite was re-run after that change. Results: `results/2026-12-13-*-netns-test.txt`,
`results/2026-12-14-wgd-netns-test.txt`, `results/2026-12-14-deploy-vpn-test.txt`.

Not testable without you: anything that needs `sudo`, and the Wi-Fi radio (apd v2, guest Wi-Fi).

## Before you start
- Board plugged into the Mac (USB-C), Internet Sharing on, Mac on `dragons_lair5G`. You reach the board at
  `ssh arduino@192.168.2.24` (USB) and, from the Wi-Fi, at `ssh arduino@10.42.0.1`.
- Install the deploy tool once:  `sudo install -m 0755 ~/bin/stage/deploy /usr/local/sbin/deploy && sync`
- `/usr/local/sbin/deploy status` (no sudo needed; plain `deploy` is not on your user's PATH) shows what runs.
  Each step below prints how to undo it. Run each step as ONE line from the Mac, e.g.
  `ssh -t arduino@192.168.2.24 'sudo deploy apd'`: lines pasted after a bare `ssh` get swallowed at login.

## Order (one at a time; tell Claude after each)
Done 2026-12-14 ~00:45-00:50 UTC: steps 1 and 2 (rfw committed, rfw.service active and enabled at boot, it sets
ip_forward itself; rustino-nat disabled; routerd v2 running). Checked 2026-12-14 04:38 UTC: a phone on `ardn5`
gets internet through rfw's NAT (speed test ~50 Mbit/s on 2.4 GHz ch 1; rfw counters: 516 masqueraded
connections, 0 forward rejects). Side effect: the firewall rejects mDNS (UDP 5353) on the WAN side, so `ossc.local` no
longer resolves from the Mac over USB; use the IP, or reach it over `ardn5`.
1. **Firewall**: `sudo deploy firewall`, then from a NEW ssh session within 120 s: `sudo deploy firewall-commit`.
   If the new session cannot get in, do nothing: the old rules come back by themselves after 2 minutes.
2. **routerd v2**: `sudo deploy routerd` (same config; adds the status file, guest + blocking support, the
   latency-stall fixes). Undo: `sudo deploy rollback routerd`.
3. DONE 2026-12-14 04:59 UTC (AP up 665 ms after apd start, scan skipped; ch 36 80 MHz; iPhone at 433 Mbit/s rx).
   **apd v2**: `sudo deploy apd` (faster scan, status file). Wi-Fi drops for a few seconds. Undo: `sudo deploy rollback apd`.
4. **Web admin**: `sudo deploy web` (asks for the admin password), then open http://router.lan/ on a device on `ardn5`.
   New: a Stats page (traffic per network for 10 min / 24 h / 30 days, CPU, memory, temperature, DNS, per-device
   traffic); history is saved every 15 min and on stop. Check that it shows CPU % and rates.
5. **Guest Wi-Fi**: `sudo deploy guest` (asks for the guest name and password).
6. **Ad/malware blocking**: `sudo deploy blocklists` (downloads the public StevenBlack list, refreshes weekly).
7. **wand replaces NetworkManager**: `sudo deploy wan`, then from a NEW ssh session `sudo deploy wan-commit`.
   It reverts to NetworkManager by itself after 5 minutes if you do not commit; `sudo deploy wan-revert` any time.
   Do this one over the Wi-Fi (`ssh arduino@10.42.0.1`), which does not depend on NetworkManager.
8. **VPN (WireGuard)**: `sudo deploy vpn`. It makes the router's key (`/etc/rustino/wg.key`, 0600), starts wgd
   (wg0 10.44.0.1/24, UDP 51820), and adds the `vpn` zone + `Allow-WireGuard` to the firewall with the same
   120 s rollback: then from a NEW ssh session `sudo deploy firewall-commit` (missed the window? run
   `sudo deploy vpn` again; it re-applies without adding anything twice). Undo: `sudo deploy vpn-off`.
   Not yet run anywhere: wgd.service's own sandbox (capability limits, device and syscall filters). If
   `deploy vpn` stops at "did not report ready", the journal lines it prints are what Claude needs.
   Real-client check (optional; needs the WireGuard app on the Mac, your call): Mac on `dragons_lair5G`, then
   `sudo wgd peer add mac --endpoint <board's usb0 address>:51820 --lan-only` (usb0 was 192.168.2.24),
   `sudo systemctl reload wgd`, import the printed config into the app, `ping 10.44.0.1`, open http://10.42.0.1/.
   Phones later: `sudo wgd peer add phone --qr`. Reaching it from outside the server's network needs a port
   forward on the server or a public hub (crates/wgd/README.md). Choices made for you, easy to change:
   VPN clients are trusted like the LAN (`input = "accept"` in the vpn zone), and they use routerd (10.42.0.1) for DNS.
9. **Rust tools + clean-up**: `sudo deploy tools` (bootprof, pkgplan, wifictl, netbench into /usr/local/bin), then
   `sudo deploy cleanup` (removes thermald, cron, python3-apt, python-apt-common, iso-codes, distro-info-data;
   dry-run checked overnight: exactly those 6 packages; it asks before removing).
10. **MCU link in Rust** (optional): `sudo deploy mcu-link` swaps the Go arduino-router for rrouter (same
    arguments, same GPIO handling, MCU firmware untouched). Watch the LED animation end, then Claude checks the
    link with unoq-agent's benchmark. Undo: `sudo deploy mcu-link-revert`.
11. **avahi -> mdnsd** (optional): `sudo deploy mdns` (`deploy mdns-preview` first shows the config; it carries
    avahi's `_arduino._tcp` service over so the Arduino IDE still finds the board). 2.4 MB instead of 5.7 MB.
    Undo: `sudo deploy mdns-revert`.
12. One **cold start** (`sudo halt`, wait for the ∞ animation, unplug, replug) and Claude measures boot to Wi-Fi up.

## 5 GHz at boot + 80 MHz Wi-Fi (approved 2026-12-14): rebuild only ath.ko
DONE 2026-12-14 04:42 UTC: stock rebuild identical to the installed ath.ko (15 sections byte for byte, 2,879
instructions); user-hints module installed; after the reboot "regdomain 0x8164 dynamically updated by user" and
the AP came up on ch 36, 80 MHz, 21.0 s after boot, with no other AP nearby. results/2026-12-14-ath-userhints.txt.
Why: after the reboot at college the AP came up on 2.4 GHz ch 1: 5 GHz stays "no-IR" until another 5 GHz
access point is heard. With `CONFIG_ATH_REG_DYNAMIC_USER_REG_HINTS` the country apd sets (IN) clears no-IR on
36-48 and 149-165 (not the radar channels), and apd's existing `width_5 = 80` then gives 80 MHz on 36.
Prepared on the board in `~/ath-build` (nothing installed): Arduino's linux-headers package of the exact kernel
build (unpacked, not installed; its config is identical to /boot/config-7.2.11-arduino1+, all 5,134 options), the
ath source of the same commit (arduino/linux-qcom f56a3e0c99c6), and `system/ath-userhints/ath-userhints`.
1. You: `ssh -t arduino@192.168.2.24 'sudo apt-get install --no-install-recommends gcc-14 make'`
   (24 packages, 175 MB; the same gcc 14.2.0-19 the kernel was built with; removable afterwards).
2. Claude: `~/ath-build/ath-userhints build` (no root). It builds the stock module first and refuses to go on
   unless its machine code is identical to the installed ath.ko (module versioning is off in this kernel, so this
   comparison is the safety check), then builds the user-hints module.
3. You: `ssh -t arduino@192.168.2.24 'sudo ~/ath-build/ath-userhints install && sudo reboot'`
   (goes to /lib/modules/7.2.11-arduino1+/updates/ath.ko; the stock file is not touched; marks the kernel
   "out-of-tree module" tainted, which is harmless).
4. Claude checks: AP on 5 GHz ch 36 at 80 MHz right after boot; speed test from a phone.
5. Optional: `sudo apt-get purge gcc-14 gcc-14-aarch64-linux-gnu cpp-14 cpp-14-aarch64-linux-gnu binutils
   binutils-aarch64-linux-gnu make` (the module stays). NEVER run `apt autoremove` on this board: since the
   debloat, apt lists openssh-server, arduino-router and arduino-unoq-config as "no longer required"; first run
   `sudo apt-mark manual openssh-server openssh-sftp-server arduino-router arduino-unoq-config
   arduino-unoq-radio-firmware arduino-linux-config arduino-app-cli arduino-cli arduino-cloud-connector socat`.
Undo: `sudo ~/ath-build/ath-userhints undo && sudo reboot`.

## 2026-12-14 additions (in progress)
- Steps 4-6 done: web page (Stats confirmed on the iPhone), guest Wi-Fi `ardn_gst` (fixed: NetworkManager had
  taken over wlan0g; now unmanaged; apd creates it as a station; up in ~0.75 s), blocklists (90,755 domains).
- Server: `system/server/` (password login via sudo.txt helper; board gets 10.55.0.2 on the USB link).
- LED matrix: `system/mcu-matrix/` (OSSC logo + "OSSC"); flash with `sudo ~/mcu-matrix/flash-sketch-only
  /home/arduino/mcu-matrix/build/ossc_matrix.ino.elf-zsk.bin` (sketch slot only; loader verified, never written).
- In progress: `discordd`, the club Discord bot (private core-members channel; slash commands /status /temp /clients
  /network /dns /vpn /alerts; notifications). Needs from you: application, server, channel and core-role IDs; the
  bot token goes only into /etc/rustino/discord-bot.token on the board (hidden prompt).
- In progress: native Rust access point in apd (replaces the three wpa_supplicant processes, ~35 MB RSS; opt-in
  `backend = "native"` with automatic fallback to wpa_supplicant; first radio trial needs you, with a rollback).
- Ready (staged, tested): OSSC branding + UI polish of the web page (logo, "OSSC Router", footer "Managed by Pavan
  Gowda S K, Mithun Gowda B.", temperature banner; 37/37 on the board, results/2026-12-14-rweb-branding-netns-test.txt).
  Install: `sudo deploy web` (keeps the admin password).
- Ready (staged): `alertd` (Telegram and/or Discord alert after 2 min above 45 °C, at most every 30 min; "back to
  normal" below 42 °C). Install: `sudo deploy alerts`; then save the Telegram token / Discord webhook (hidden
  prompts), `sudo alertd chat-ids` for Telegram, `sudo alertd test`.

## 2026-12-14 evening and 2026-12-15 (done unless marked)
- Done: IPv6 (ULA on both Wi-Fi networks; no default router behind the Mac, which has no IPv6 internet), SQM on
  (108/5.4 Mbit/s at home: upload ping 313 → 40 ms), UPnP installed but off, admin pages Diagnostics / Backup /
  2.4-5 GHz switch / SQM / UPnP.
- Done: the TP-Link Archer C6 feature set on the router: access control, parental controls (schedules, pause, daily
  limit, content categories, SafeSearch), address reservation, IP & MAC binding, DMZ, static routes, Wi-Fi schedule
  and guest time limit, time zone, scheduled reboot, system log, admin password, session timeout. Regression 495/0
  on the board, 910 unit tests, reboot test passed (`results/2026-12-15-tplink-deploy.txt`).
- Done 2026-12-15 04:18 IST: time zone Asia/Kolkata (parental schedules and the Wi-Fi schedule use local time).
- Done 2026-12-15 04:20 IST (approved): LED sketch v3 flashed (same Tux + "OSSC" picture, plus brightness/night
  mode), `ledd` deployed. Night mode on since 04:30 IST: every day 20:00-07:00, matrix off (change it in System → LED matrix). Back to v2 if ever needed:
  `sudo ~/mcu-matrix/flash-sketch-only --restore /var/lib/rustino/mcu-sketch-slot-before-20261215-042001.bin`.
- Done 2026-12-15 21:47 IST (approved): LED sketch v4 flashed (Tux animations: runs while booting, stands in the
  middle, random idle animations, a heart for a device never seen before) and the new `ledd` deployed. Night mode
  **off** and brightness 7 since then (old file `/etc/rustino/led.toml.pre-tux-20261215`). Back to v3:
  `sudo ~/mcu-matrix/flash-sketch-only --restore /var/lib/rustino/mcu-sketch-slot-before-20261215-214622.bin`.
  Revised Tux-only animations (19 idle: pong, rock guitar, hop, ...) flashed 22:16 IST; reboot test passed 22:18 IST.
  To do: rweb (LED page note) rebuilt but not deployed; decide whether night mode comes back.
- **You, with phones:** native AP trial `sudo ~/bin/stage/apd-native-trial 10`; try Block on the Devices page and a
  parental schedule on a real phone.
- When the board goes back to the college server: SQM page, set ~76000 down / 225000 up kbit.
- Not started: WireGuard client mode, DDNS.

## 2026-12-16 evening: reliability pass (deployed 22:15-22:35 IST, see the night section below)
- Found: each boot started at 2026-12-14 20:45, the frozen mtime of `/var/lib/systemd/timesync/clock` that systemd
  uses as its boot epoch. wand then jumped the clock to its own saved time, which was up to an hour old. A timer
  (dpkg-db-backup) fired on the jump.
- Built: wand saves the time every 5 min, online or not, and keeps that epoch file current. On the board's kernel:
  82/82 wand unit tests, wand suite 19/19 (3 new), rweb suite 66/66 (binaries in `~/bin/rel-20261216`). rweb has a
  "Shut down" card (type "shut down"), and reboot/shut-down requests are refused after a restart (boot id).
  `deploy harden` asks for each item: the watchdog (on trial in /run until `harden-commit`), panic reboot, no
  start limit, `nofail` on /home, the epoch file owner, and the apt timers off. Only checked with `bash -n`.
  `deploy wand` updates wand alone. 1022 unit tests pass; clippy is clean on the Mac and aarch64.
- **Needs your OK, in order:** stage wand + rweb + deploy, `sudo install -m 0755 ~/bin/stage/deploy
  /usr/local/sbin/deploy`, `sudo deploy harden`, then from a new session `sudo deploy harden-commit`,
  `sudo deploy wand`, and a power-cut test (first boot time within ~5 min, no "keeping the saved time" warning
  from wand). Then one shut-down test with someone at the board to replug it, and only then `sudo deploy web`.

## 2026-12-16 night: deployed, then server access (built; the rest waits for the morning)
- Deployed with the user's OK ("go ahead"): `deploy` installed, `deploy harden` (all 6 items) 22:15, watchdog
  committed 22:18, `deploy wand` 22:16 (online 200 ms, synced 2 s; both clock files root-owned and current).
  Reboot test 22:33: boot started at 22:33:34, 3 s after the shutdown (was 2026-12-14 20:45); clock stepped +15 s
  at the first sync; watchdog active, /home mounted (nofail), no failed unit, 0 restarts, no timer fired.
- Server access, user's choices: allowed devices reach **everything** on the server; the printer joins the router's
  Wi-Fi (the user checks whether it has 5 GHz). Built: rfw `[server]` (only listed LAN devices reach the server's
  addresses; reset at once, open connections cut), routerd `[[dns.host]]` (`server.lan`), rweb Security > Server
  access (on/off, devices, the server's addresses). 1028 unit tests, clippy clean on the Mac and aarch64; on the
  board's kernel: rfw devices suite 79/79 (19 new), rfw suite 20/20, router suite 27/27 (`server.lan`), rweb suite 0
  failures (it has no Server access check yet). After an advisor review: the first rule also rejected an unlisted
  device's replies to connections the server opened (DMZ, port forwards); fixed (`ct direction original`), suite
  82/82. Final binaries for the morning, all suites rerun: `~/bin/rel-20261216c` (SHA256SUMS).
- Deployed before the user said "develop now, deploy nothing more tonight": rfw (ruleset byte-identical, committed
  22:35) and routerd with `server.lan` (22:36; previous config `/etc/routerd.toml.pre-server-20261216`). `deploy`
  now refuses `rollback rfw`/`rollback routerd` while the config uses `[server]`/`[[dns.host]]`.
- **Morning, in order (with someone at the board):**
  (2026-12-28: newer rfw and rweb are staged, so skip `rel-20261216c` for those two in step 3. Step 4 has changed: first
  every address of the server (`ip -br addr` there) on the Server access page and Confirm, then the three dots of your own
  device on the Devices page, Allow, Confirm; docs/OSSC-ROUTER.md §12 0b.)
  1. Power-cut test: pull the USB-C cable, plug it back; `journalctl -b -o short-iso | head -1` should be at most
     ~5 min plus the time it was off behind; `systemctl --failed` empty.
  2. Shut-down test: `sudo systemctl poweroff` over SSH; the board should stay off (if it comes back by itself
     ~30 s later, the watchdog rebooted it: tell me); replug.
  3. From `~/bin/rel-20261216c` (check `sha256sum -c SHA256SUMS`): stage `deploy`, rfw, routerd + routerd.service,
     wand + wand.service, rweb, rweb-diag, rweb-log; `sudo install -m 0755 ~/bin/stage/deploy /usr/local/sbin/deploy`;
     `sudo deploy firewall` then (new session) `sudo deploy firewall-commit` (the reply fix); `sudo deploy routerd`
     then `sudo deploy wand` (each now waits one watchdog timeout and rolls back if systemd restarted it);
     `sudo deploy web`.
  4. Security > Server access: add your own devices, switch it on, confirm within 2 min. Add the server's
     college address on that page if it is not listed (`128.0.88.26`).
  5. On the server: (the cable's name first: `ip -br addr | grep 10.55.0.1`; `usb0` on 2026-12-30) `sudo ufw allow in on usb0 from 10.55.0.2 comment 'routinoq: devices the router
     allows'` (approved; not added yet).
  6. Move the board back to the server; from an allowed device, an unlisted one and a guest: `server.lan` and
     128.0.88.26 (allowed: connects; others: refused at once).
  7. Printer: if it has 5 GHz Wi-Fi, join it to "ossc router", then reserve its address (Address reservation).
- Also built tonight (not deployed), for the morning after the steps above:
  - **Service watchdog** for wand and routerd (crate `sdnotify`; `WatchdogSec=30s` + `NotifyAccess=main` in their
    units): a hung (not crashed) daemon is restarted after 30 s. Router suite on the board 33/33 (pings every
    1 s; none while routerd is stopped; DNS answers after), wand suite 0 failures (binaries in
    `~/bin/rel-20261216c`). Deployed in step 3 (routerd first, then wand); afterwards check
    `systemctl show -p WatchdogUSec -p NRestarts wand routerd` (30 s, 0) again after 10 min. Not yet tried under
    systemd itself.
  - **`deploy harden` item 7: `fsck.repair=yes`** on the boot entry and /etc/kernel/cmdline (a rerun skips items
    1-6, which are done). Stage and install the new `deploy`, `sudo deploy harden` (answers only item 7), reboot,
    then `grep -o fsck.repair=yes /proc/cmdline`. Undo: `sudo deploy harden-undo` (restores the entry).
- (Replaced by the next entry, 2026-12-31.) **Dashboard on the server's monitor** (`rdash`, router part deployed 2026-12-27, `router-screen` installed on the server 2026-12-28, window not seen yet; crates/rdash/README.md):
  1. Stage `rdash`, `rdash.service`, `rdash.toml.example`, `firewall-dashboard.toml`, and `deploy`. (Both suites passed on the board,
     2026-12-27.)
  2. `sudo install -m 0755 ~/bin/stage/deploy /usr/local/sbin/deploy`, `sudo deploy dashboard`, then from a NEW session
     `sudo deploy firewall-commit`. It leaves the pending rfw update (server access, above) alone.
  3. From the computer on the other end of the cable: http://10.55.0.2:8088/ shows every part.
     A new build later: stage it and `sudo deploy dashboard` again; the firewall is not touched.
  4. On the server's own desktop, as the desktop user: `bash ~/router-screen install --web` (again: the first time was over SSH,
     without the icon). Undo: `bash ~/router-screen remove`,
     `sudo deploy dashboard-off`.
- **Dashboard in the terminal instead of the web page** (`rtui`; results/2026-12-31-rtui.txt). **Done on the router 2026-12-31 19:34-19:36 IST**:
  `deploy terminal`, `deploy dashboard-off`, `deploy firewall-commit` (files in `~/bin/rel-20261231-rtui`). `ssh` to the router opens it,
  `q` gives the shell; without it: `ssh -t HOST bash`; off: `sudo deploy terminal-off`; the web page back: `sudo deploy dashboard`.
  The light way, where the Mac draws: `target/release/rtui --ssh arduino@10.42.0.1` (`router = arduino@10.42.0.1` in
  `~/.config/rtui/settings` makes it the usual one). Left:
  1. (Run by the owner over RustDesk on 2027-01-01, with kitty; a look at the monitor itself is left.) On the server's own desktop, as the desktop user, with the router plugged in there (everything it needs is in `~/bin` on
     the router since 2026-12-31 20:07):
     `ssh arduino@10.55.0.2 cat bin/router-screen > ~/router-screen && bash ~/router-screen install`
     It takes the place of the Brave window, which stays closed now. Tux is a real picture only in kitty or Ghostty
     (`sudo apt install kitty` first, if wanted). Undo: `bash ~/router-screen remove`. The program for the server has not run on
     any computer yet: if it does not start, `install` says so and changes nothing.
  2. A later version of it: `cargo zigbuild -p rtui --release --target x86_64-unknown-linux-gnu.2.36`, copy
     `target/x86_64-unknown-linux-gnu/release/rtui` to `bin/rtui-x86_64` on the router, `sync` there, and step 1 again.
  (A restart of the router was tried 2026-12-31 20:08: `ssh` opens the dashboard, rdash stays off, 8088 is closed.)
- **Berserk mode** (steps 1-2 done 2026-12-28 20:20 IST, `deploy blocklists` 2026-12-30 at the club; of step 3 the phone check is left; results/2026-12-28-berserk.txt):
  1. Stage rfw, routerd, rweb (+ rweb-diag, rweb-log), rdash and the new `deploy`; no unit changes.
  2. `sudo install -m 0755 ~/bin/stage/deploy /usr/local/sbin/deploy`, then `sudo deploy blocklists` (new: the strict lists,
     also in the weekly job), `sudo deploy routerd`, `sudo deploy firewall`, from a NEW session `sudo deploy firewall-commit`,
     `sudo deploy web`, `sudo deploy dashboard`.
  3. Security > Berserk mode: start, Confirm; a phone keeps its internet with Private DNS off, loses it with a provider set;
     Tux wears the armour; Stop, Confirm.
  4. New lists: **done 2027-01-01 07:55 IST**. The `deploy` that also knows the author's GitLab mirror is installed (the one before:
     `/usr/local/sbin/deploy.prev`) and `sudo deploy blocklists` brought all seven lists. HaGeZi's repository, which answered 404 on GitHub
     on 2026-12-31, was there again that morning, with the same list as the mirror.
- **One-command installer** (`install.sh`, docs/install.md; results/2026-12-31-installer.txt): **released as v0.1.0 on 2027-01-01**, not on the router. Left:
  1. The rest of the rehearsal in a virtual machine: **done 2027-01-01** (results/2027-01-01-installer-rehearsal.txt).
  2. The release: **done**. The next one: a new part in CHANGELOG.md, then `git tag vX.Y.Z && git push origin vX.Y.Z`; GitHub tests, builds and
     publishes it ("Run workflow" on its page builds the same without publishing).
  3. Somebody with a board fresh from the shop runs the command.
- **Automatic speed for SQM** (deployed 2026-12-31, switched **off**; results/2026-12-31-sqm-auto.txt). The limits are fixed, 250/250 since 2026-12-31 (before: 79/216, in /etc/rustino/sqm.toml.prev-79).
  On the home line the usual ping stayed low during uploads (at half to 60 % of their speed), but one of three downloads was much slower (a slow spell of the line takes the
  limit down, and it needs at least 20 s to climb back). The college line has not been tried, and the switch not used on the router yet:
  1. At the club, with nobody depending on it: a speed test over the Wi-Fi with the fixed limits, twice. Then on the SQM page switch
     "Automatic speed" on and Save (lowest 1 and highest 250 are filled in and right there), wait 10 s, the same test twice
     (the first one climbs: about 8 s from 79 to 250 Mbit/s). The page shows the speed now.
  2. Leave it on only if the downloads are faster and a ping to 1.1.1.1 during a big upload stays low. Else the switch off: fixed limits again.
  3. If the college line is back at 86-90 Mbit/s (as on 2026-12-15), 250 is too high for it and everything waits during big downloads:
     set 79/216 on the SQM page again.
  4. The old program: switch off, delete the lines in /etc/rustino/sqm.toml that start with
     auto, download_min, download_max, upload_min, upload_max (`deploy rollback sqmd` refuses until then), `sudo deploy rollback sqmd`.
