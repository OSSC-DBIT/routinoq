# routinoq: the OSSC Router

A Wi-Fi router built on the **Arduino UNO Q** (Qualcomm QRB2210 + STM32U585), whose whole userspace is written in
**Rust**. It replaces the usual router stack (dnsmasq, hostapd/wpa_supplicant, NetworkManager, iptables scripts,
avahi, sqm-scripts, miniupnpd, LuCI) with small, sandboxed Rust daemons, and adds a modern admin page, Telegram/Discord
alerts and bots, and an LED-matrix status display.

Built and maintained by the **OpenSource Students Club, DBIT (OSSC)**.

## Install

On the board (an Arduino UNO Q with Arduino's own system), in a terminal:

```sh
curl -fsSL https://github.com/OSSC-DBIT/routinoq/releases/latest/download/install.sh | bash
```

It looks at the board, says what is missing and what to do about it, asks a few questions and switches the board to a router **on
trial**: if you do not confirm the router from a new login, or the power goes, the board starts its stock system again. You need internet
from a cable (a computer that shares it over USB, or an Ethernet adapter), because the Wi-Fi becomes the router's own. What you
need, step by step, and what to do when it stops: **[docs/install.md](docs/install.md)**.

> **Not released yet.** Until the first [release](https://github.com/OSSC-DBIT/routinoq/releases) is out the command answers 404; the
> way there is [by hand](docs/setup.md). The installer was partly rehearsed on Arduino's system image in a virtual machine; nobody has
> run it on a board fresh from the shop.

## How it fits together

```mermaid
flowchart LR
    NET((Internet)) --- HOST["Upstream host<br/>(club server)"]
    HOST -- USB-C --- R["OSSC Router<br/>Arduino UNO Q<br/>Rust daemons"]
    R -- "Wi-Fi: ossc router" --- LAN[phones, laptops]
    R -- "Wi-Fi: guest (isolated)" --- G[guests]
    R -- WireGuard --- V[VPN clients]
    ADM["Admin page<br/>http://router.lan"] -.- R
```

Quick links: [Install](docs/install.md) · [Setup by hand](docs/setup.md) · [Architecture](docs/architecture.md) ·
[Network design](docs/network.md) · [Admin page guide](docs/admin-guide.md) ·
[Troubleshooting](docs/troubleshooting.md) · [Testing](docs/testing.md)

## Features

- **Firewall** (`rfw`): nftables zones (lan / guest / wan / vpn), NAT, port forwards, anti-spoofing, IPv6, and
  apply-with-automatic-rollback (a change is undone unless confirmed).
- **DHCP and DNS** (`routerd`): DHCPv4, a caching DNS forwarder, local names (`router.lan`), DNS ad blocking,
  IPv6 router advertisements / DHCPv6, per-device content filtering and SafeSearch.
- **Wi-Fi** (`apd`): main and isolated guest networks, automatic channel choice, schedules, a guest time limit, and
  an experimental native Rust access point (WPA2 without wpa_supplicant).
- **WAN** (`wand`): DHCP/static uplinks, failover, IPv6 (SLAAC + DHCPv6-PD), time sync.
- **VPN** (`wgd`): user-space WireGuard server (peers with QR codes) and client (split or full tunnel, kill switch).
- **TP-Link-style controls**: access control, parental controls (schedules, pause, daily limits, content filter),
  address reservation, IP & MAC binding, DMZ, static routes, scheduled reboot.
- **QoS** (`sqmd`, cake), **UPnP IGD / NAT-PMP / PCP** (`upnpd`), **mDNS / DNS-SD** (`mdnsd`), **Dynamic DNS**
  (`ddnsd`).
- **Admin page** (`rweb`): responsive, light/dark, no JavaScript required, strict CSP; every change is queued and
  applied by root through a separate, checked path. Diagnostics, system log, backup/restore, statistics.
- **Alerts and bots** (`alertd`, `botd`): temperature alerts and status commands over Telegram and Discord.
- **LED matrix** (`ledd` + an MCU sketch): the OSSC logo on the board's 8x13 matrix, brightness and night mode.
- **Dashboard in the terminal** (`rtui`): opens when you log in over ssh, or draws on your own computer with `rtui --ssh HOST`; graphs,
  devices, services and an animated Tux; no service, no port, no names or addresses.
- **Dashboard** (`rdash`): a read-only live view for the monitor of the computer that feeds the router, as an app window;
  no login, so it shows no device names and no addresses. Styled after btop, with Tux on top.

## Hardware

- Arduino UNO Q (2 GB), Debian 13 with Arduino's kernel; the board reaches the internet over its USB-C link
  (USB networking to a host) or a USB Ethernet adapter, and serves Wi-Fi on 5 GHz (80 MHz) or 2.4 GHz.
- A few kernel modules are rebuilt from Arduino's kernel source (`system/ath-userhints`, `system/kmods`) for
  5 GHz at boot and for traffic shaping.

## Repository layout

| Path | What |
|---|---|
| `crates/` | the Rust workspace: one crate per daemon or tool, plus shared libraries (`nl80211`, `rtime`, `unoq-proto`) |
| `install.sh`, `system/routinoq` | the one-command installer: looks, asks, switches on trial, updates |
| `system/make-release`, `.github/workflows/release.yml` | what a release is made with (a tag `v*` publishes one) |
| `system/deploy` | the deploy tool used on the board (`sudo deploy STEP`) |
| `system/tests/` | network-namespace test suites run on the board's real kernel, and the `regress.sh` runner |
| `system/router/`, `system/server/`, `system/mcu-matrix/`, `system/kmods/`, `system/ath-userhints/` | configs, host-side helpers, the LED sketch and flashing tool, kernel-module builds |
| `docs/` | **start here**: [docs/README.md](docs/README.md) (setup guide, architecture, network, admin guide, troubleshooting, testing, all with diagrams) and the full engineering record `docs/OSSC-ROUTER.md` |
| `docs/status-files.md` | the JSON status-file contracts between the daemons and the admin page |
| `docs/research/` | the original research pack (2026-12-06) that led to the project |
| `results/`, `benchmarks/` | measurements, test logs and benchmark data |

## Building

Cross-compile on macOS or Linux with [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild):

```sh
cargo zigbuild --workspace --release --target aarch64-unknown-linux-gnu.2.36
```

Unit tests and lint run on the host:

```sh
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

## Deploying by hand

(For development; `install.sh` does all of this for a new board.) Copy the release binaries and the unit/config files to `~/bin/stage` on the board (with a `SHA256SUMS` file), install
`system/deploy` as `/usr/local/sbin/deploy`, then run steps such as `sudo deploy firewall`, `sudo deploy routerd`,
`sudo deploy apd`, `sudo deploy web`. Firewall and WAN changes roll back by themselves unless committed from a new
session. See `docs/OSSC-ROUTER.md` §5 for the full order.

## Secrets

No secret is in this repository. [`.env.example`](.env.example) lists every one the router and the helper scripts
use (Wi-Fi passphrases, the admin password, Telegram/Discord tokens, WireGuard keys, the DDNS token, the workstation's
`sudo.txt` keys), each with where it lives on the board (`/etc/rustino/*`, root-only, loaded through systemd
credentials) and how to install it. Keep your filled-in copy as `.env` (git-ignored).

## Testing on the board

`system/tests/regress.sh DIR` runs every namespace suite (firewall, devices, server access, Berserk mode, dashboard, WAN, DHCP/DNS, profiles, web, VPN
server and client, mDNS, IPv6, SQM, UPnP, deploy, DDNS) with the binaries in `DIR`, unprivileged, in throwaway
user + network + mount + PID namespaces: the board's real network is never touched.

## Contributing

Contributions are welcome: see [CONTRIBUTING.md](CONTRIBUTING.md) and the [Code of Conduct](CODE_OF_CONDUCT.md).
Report security problems privately as described in [SECURITY.md](SECURITY.md). AI coding agents: read
[AGENTS.md](AGENTS.md). Changes are listed in [CHANGELOG.md](CHANGELOG.md).

## License

GPL-3.0-only, see [`LICENSE`](LICENSE). Bundled third-party assets keep their own licenses: the Geist Mono font
(`crates/rweb/assets/fonts/OFL.txt`) and Lucide icons (`crates/rweb/assets/icons/LICENSE`).

## Maintainers

Pavan Gowda S K and Mithun Gowda B, for the OpenSource Students Club, DBIT.
