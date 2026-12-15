# Changelog

All notable changes to routinoq. Dates are the build/deploy dates on the club's router.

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
