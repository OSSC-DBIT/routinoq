# Changelog

All notable changes to routinoq. Dates are the build/deploy dates on the club's router.

## Not released yet

- **NetBird** (`deploy netbird 100.x.y.z ...`, `netbird-devices`, `netbird-commit`, `netbird-off`, `netbird-check`): only the devices you name reach
  the admin page and SSH from anywhere, nothing else gets in. Off again by itself unless you keep it. `system/netbird/put-on-router` does it from
  your computer.

## v0.1.0, 2027-01-01: the first release
- `install.sh`: a stock UNO Q becomes the router with one command (`curl ... | bash`). It looks at the board and says what to do where it
  cannot go on, asks a few questions, needs internet from a cable, and switches on trial: without `sudo routinoq keep` from a new login,
  after a failed step or a power cut the board starts its stock system again. On a router it only brings newer programs. docs/install.md
- `routinoq` on the board: `check`, `install`, `keep`, `status`, `update`, `undo`, and `modules` (builds the 5 GHz and SQM kernel parts there).
- A tag `v*` makes a release (programs, checksums and the `install.sh` that belongs to them) on GitHub.
- `deploy blocklists`: Berserk mode's lists come from the author's GitLab mirror when GitHub does not have them (it answered 404 there
  on 2026-12-31 and was back the next morning; on the router since 2027-01-01); what answers 404 is asked for once. `deploy tools` does not fail any more while a boot is not finished.
- The admin page said that the router stays off after "Shut down". It starts again by itself unless the cable is pulled while the infinity
  symbol plays; the page says so now (on the router since 2027-01-01).
- New suite: routinoq (51 checks); deploy-blocklists has 11.
- rtui: blows have weight (`tux.effects = strong`, the usual now): whoever hits stands still for a moment, the picture shakes as hard as
  the blow was, a wave runs along the street and what stands there jumps, ground flies up and falls, dust, and cracks after the heaviest.
  `calm` is the way it was; `full` is the web page's. A choice made earlier stays. On the router since 2027-01-01.

## 2026-12-31, evening (on the router)
- `rtui`: the dashboard in the terminal, with the whole animated strip of the web page drawn by the program itself (real pixels in
  Ghostty and kitty, block characters elsewhere), five pages, 25 settings and ten themes. `rtui --ssh HOST` draws on your own computer
  and lets the router only send its numbers (0.1 % of one core). Like the web page it shows no names and no addresses.
- `deploy terminal`: it opens by itself when you log in to the router over ssh; `q` gives the shell. No service, no port. Commands, scp
  and sftp work as before, and a broken dashboard never keeps you out.
- The web dashboard is switched off: `deploy dashboard-off` also closes its port in the firewall now (with the usual rollback) and
  deletes nothing; `deploy dashboard` brings it back.
- `router-screen` keeps a terminal window with `rtui` on the server's monitor; its key can only fetch the numbers. The web page is
  still there as `install --web`. (Not run on the server yet.)
- New suite: deploy-terminal (34 checks); router-screen now has 56, deploy-dashboard 35.

## 2026-12-31 (deployed; the automatic speed is off)
- SQM: automatic speed. With the new switch on the SQM page the router finds the line's speed by itself: it raises the limits
  while the line carries more and lowers them within a second or two when everything starts to wait (it pings three addresses
  to notice). If lowering a limit does not help, it is undone and the other direction is tried; if that does not help either,
  somebody else fills the line and the limits stay. You set only the lowest and the highest speed; the two speeds from before are where it starts. Off by default,
  and a router without it works as before. On a home line with slow spells of its own the usual (median) ping during uploads was 35 to 78 ms
  instead of 1 to 2 s, at half to 60 % of the upload speed; downloads were faster twice and much slower once (14 instead of 71 Mbit/s: a slow
  spell of the line takes the limit down, and it climbs back slowly). Not tried on the college line yet.
- SQM: the fixed limits are 250/250 Mbit/s now (79/216 before), for the college line of about 900 measured at the server.
- SQM page: the speeds now, what the automatic speed is doing and the extra delay. The dashboard says "Auto" and shows the speeds now.
- `deploy rollback sqmd` refuses while the config uses the automatic speed and the previous version does not know it.
- New suite: sqmd-auto (54 checks, about a minute).

## 2026-12-29
- Admin page: a change keeps you where you are. The page does not reload or jump to Changes or Firewall any more: it says
  "Applying the change", then what happened, and renews its content in place; a refused value is explained next to its button and
  what you typed stays.
- Admin page: a firewall change that waits for its Confirm shows as a bar with the time left at the bottom of every page, and
  Confirm leaves you on that page.
- Admin page: every request comes over a new connection, so a Confirm really shows that the new firewall lets you in; after
  logging in again you are back on the page you were on.
- Admin page: the More list and the sidebar stay where they were scrolled to; "< More" leads back on a phone; tapping the tab
  you are on goes to its top.
- Admin page, look: devices take two lines each on a phone (everything else behind the three dots) and the table fits on a
  desktop, connected devices first; device names instead of MAC addresses in messages; plain words instead of the names of the
  router's programs; the technical details of a change folded away; no title shown twice on short pages.
- `deploy` survives a power cut: programs and units are written beside the old ones, forced to the disk and then renamed, so a cut
  leaves the old or the new version and never an empty file (this morning a cut 17 s after `deploy web` emptied ten files).
  The previous version for `deploy rollback` is no longer lost to an empty file or to running a step twice; an empty file in
  the stage is refused; `deploy status` names empty files and a step that stopped halfway. A step run twice
  with the same version no longer goes back by itself (routerd, wand): it says how to. New suite: deploy-powercut (30 checks).
- `deploy blocklists` and the weekly job try each download up to five times and keep the old list when one fails: one of
  GitHub's four addresses answers neither at home nor at the club.
- `board-backup`: everything on the board in one encrypted folder, compared with the board and readable on any Linux or Mac.
  `backup-to-server` fetches it onto a server with one command, goes on after an interruption and proves the copy.
- `switch-mode`: the board as a router or as a normal Arduino desktop, and back, with one command and a restart.
- `debloat undo` puts back exactly the packages that were taken off, runs apart from the ssh session, downloads everything first
  and refuses if apt would remove or upgrade something the board needs or change how it boots. Start-up files that Debian rewrote
  meanwhile are put back, and the desktop's services stay off until `switch-mode desktop`.
- "The internet is slow" instead of "No internet" on the admin page and the dashboard when the line is only jammed.
  `wand` hears pings that are answered after its time limit and writes how long they take (`late_rtt_ms`); no answer at all is
  still "No internet", and the failover works as before.

## 2026-12-28
- Berserk mode (admin page, Security): for one hour every device and guest gets much stricter blocking (283,000 more
  names, HaGeZi's lists) and no way around the router's DNS: other DNS servers, Private DNS and the well-known
  DNS-over-HTTPS services are refused. It ends by itself, also after a restart.
- `rdash`: Berserk mode on the dashboard, drawn anew: the sun goes black, the armour closes around Tux, and for as long as it
  lasts he is the Black Swordsman: twice his size, wolf's helm, torn cape, cannon arm and a sword longer than he is tall, with
  six attacks, a demon boss, a flood fight and a life of his own between them.
- Admin page: three dots next to every device: let it reach the server, take it off that list, block or unblock it. The
  first device allowed there closes the server to all others; until then the page warns that it is open. The server's
  VPN address (NetBird, Tailscale) is covered by default. `system/server/access-check` checks it from the server and from a phone.
- `rdash`: whenever the page is opened or loaded again, Tux arrives by spaceship from the left and lands in the middle of
  the strip.
- `rdash`: the domain expansion has a clock of its own (it came every 2 minutes on a busy network); no attack comes again
  right after the page was loaded again; the boss fight goes on to ultra instinct; a feast of fish after the hardest
  fights; and a sixth level, only when ads really flood in.

## 2026-12-27
- `rdash`: a read-only dashboard for the monitor of the server that feeds the router (http://10.55.0.2:8088/): internet
  state, download/upload now and over 24 h, devices without names or addresses, Wi-Fi, DNS, temperature, VPN, SQM. Its own
  unprivileged service; the admin page stays closed to the server. `deploy dashboard` adds one firewall rule (rolls back
  unless committed). `system/server/router-screen` makes it an app on the server's
  desktop that opens when the router is plugged in and closes when it is unplugged. Styled after btop, with a
  strip of pixel art on top: Tux lives between the server and the router, repairs the line when the internet is down and
  fights the ads the router just blocked: seven attacks in equal shares, a boss about every 10 minutes, and training on
  dummies when there are none.

## 2026-12-15
- First public release in OSSC-DBIT/routinoq (GPL-3.0).
- LED matrix sketch v4: Tux animations generated from `system/mcu-matrix/anim/tux.anim` (gen.py, browser preview):
  Tux runs while the router boots, then stands in the middle with 19 random animations (pong, rock guitar, sleep,
  hop, ...); a heart for a device never seen before, a wave for a known one back after 5 min; events fade over the
  running animation. `ledd` drives it (`[effects]` in led.toml, `ledd mode|heart|hello`).
- TP-Link Archer C6 parity: access control, parental controls (schedules, pause, daily limit, content filter,
  SafeSearch), address reservation, IP & MAC binding, DMZ, static routes, Wi-Fi schedule and guest time limit,
  time zone, scheduled reboot, system log, admin password and session timeout, LED night mode.
- WireGuard client (split / full tunnel, kill switch) and Dynamic DNS (`ddnsd`).
- Native access point: poll a station before kicking it on a low-ACK report (power-saving phones).
- Scheduled reboot never runs in the first 15 minutes after boot (no RTC: the clock jumps at boot).
- Channel planner ignores the router's own BSSIDs; WAN DHCP noise dropped without logging.
- AdGuard DNS as the default upstream on the club's router.

## 2026-12-14
- IPv6 (RA/SLAAC, DHCPv6-PD, ULA, NAT66 option), SQM (cake) with rebuilt kernel modules, UPnP IGD / NAT-PMP / PCP,
  diagnostics, backup/restore, 2.4/5 GHz switch, redesigned admin page, Telegram/Discord alerts and bot,
  mDNS, WireGuard server, WAN failover, OSSC branding and the LED-matrix sketch.

## 2026-12-06
- Research phase: see `docs/research/`.
