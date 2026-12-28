# Changelog

All notable changes to routinoq. Dates are the build/deploy dates on the club's router.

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
