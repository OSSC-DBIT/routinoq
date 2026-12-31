# Setup guide

From a stock Arduino UNO Q to a running OSSC Router, by hand and from your own build. **You only want the router? Use the
[one command](install.md) instead.** By hand: plan about two hours the first time.

```mermaid
flowchart TD
    A[1. Prepare the board<br/>stock Debian, SSH, sudo] --> B[2. Prepare the upstream host<br/>share internet over USB]
    B --> C[3. Build the binaries<br/>cargo zigbuild]
    C --> D[4. Stage files on the board<br/>~/bin/stage + SHA256SUMS]
    D --> E[5. Install the deploy tool]
    E --> F[6. Deploy in order<br/>firewall, Wi-Fi, DHCP/DNS, WAN, web, ...]
    F --> G[7. Optional<br/>5 GHz fix, SQM modules, LED sketch]
    G --> H[8. Verify<br/>status, reboot test, phone test]
```

## What you need

- An Arduino UNO Q (2 GB) with Arduino's Debian image (`arduino-flasher-cli` can reinstall it).
- A **data** USB-C cable (short; many A-to-C cables are charge-only or too weak, see
  [troubleshooting](troubleshooting.md#the-board-has-power-but-no-internet)).
- An upstream host with internet: a Linux PC/server (recommended) or a Mac with Internet Sharing.
- A workstation with Rust (stable, 1.85+), [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild) and zig.

## 1. Prepare the board

1. Boot the board, finish Arduino's first-time setup, and enable SSH (user `arduino`).
2. Copy your SSH key: `ssh-copy-id arduino@<board>`.
3. **Never run `apt autoremove` on the board**: after debloating, apt considers SSH and the MCU packages removable.
   Mark them manual: `sudo apt-mark manual openssh-server arduino-router arduino-unoq-config arduino-app-cli`.

## 2. Prepare the upstream host

**Linux server (recommended).** Plug the board in; it appears as `enx02554e4f5102`. Create a shared connection
and run the setup script (fixed lease `10.55.0.2`, match by MAC so any USB port works):

```sh
sudo nmcli connection add type ethernet con-name unoq-usb ifname enx02554e4f5102 \
     ipv4.method shared ipv4.addresses 10.55.0.1/24 ipv6.method disabled
sudo bash system/server/setup-server-for-router
```

**Mac.** System Settings, General, Sharing, Internet Sharing: share your Wi-Fi/Ethernet to "UNO Q". The board gets
`192.168.2.x`. Works, but the link stalled twice in testing; prefer a Linux host for a permanent router.

## 3. Build

```sh
cargo test --workspace
cargo zigbuild --workspace --release --target aarch64-unknown-linux-gnu.2.36
```

Binaries land in `target/aarch64-unknown-linux-gnu/release/`.

## 4. Stage on the board

Copy the binaries, the unit files and the example configs to `~/bin/stage/` on the board, then write checksums:

```sh
R=target/aarch64-unknown-linux-gnu/release
scp $R/{rfw,routerd,apd,wand,wgd,rweb,rweb-diag,rweb-log,sqmd,upnpd,mdnsd,ddnsd,alertd,botd,ledd,rdash,wifictl,netbench} \
    system/deploy crates/*/*.service crates/*/*.socket crates/*/*.path crates/*/*.example \
    system/router/firewall-{vpn,vpnc,dashboard}.toml arduino@<board>:bin/stage/
ssh arduino@<board> 'cd ~/bin/stage && sha256sum $(ls | grep -vx SHA256SUMS) > SHA256SUMS && sync'
```

## 5. Install the deploy tool

```sh
ssh -t arduino@<board> 'sudo install -m 0755 ~/bin/stage/deploy /usr/local/sbin/deploy && sync'
```

Reinstall it whenever `system/deploy` changes, **before** using its new steps. (`sync`: this one file is not written by `deploy` itself, which makes sure that what it
installs is on the disk; without it a power cut in the next half minute can leave it empty.)

## 6. Deploy, in this order

Run each step as one line from the workstation: `ssh -t arduino@<board> 'sudo deploy STEP'`.

```mermaid
flowchart TD
    FW["deploy firewall<br/>(120 s rollback)"] --> FWC["deploy firewall-commit<br/>from a NEW ssh session"]
    FWC --> AP["Wi-Fi settings, wlan0 to apd<br/>deploy apd"] --> RD["routerd.toml<br/>deploy routerd"]
    RD --> WAN["deploy wan<br/>(reverts after 5 min)"] --> WANC["deploy wan-commit<br/>from a NEW session"]
    WANC --> GU["deploy guest<br/>(asks name + password)"]
    GU --> WEB["deploy web<br/>(asks the admin password)"] --> BL[deploy blocklists]
    BL --> OPT{optional}
    OPT --> VPN["deploy vpn + firewall-commit<br/>deploy vpn-client"]
    OPT --> Q["deploy sqm / upnp / ddns<br/>(off until enabled)"]
    OPT --> M["deploy mdns, alerts, bot,<br/>led, tools, cleanup"]
```

- On a stock board some things have to be there before their step, and no step makes them (`system/routinoq` does, read it for the
  exact way): the USB network of the board (`system/usb-wan/`), `/etc/rustino/ap.toml` and `ap.psk`, `/etc/routerd.toml` (from
  `system/router/routerd.toml`), and NetworkManager has to let go of `wlan0`. `deploy wan` refuses to run before the Wi-Fi
  is up: that is the way back in. Docker has to be stopped, and its "forward nothing" rule taken away
  (`iptables -P FORWARD ACCEPT`), or no device behind the router gets out.
- Firewall and WAN steps **roll back by themselves** unless committed from a *new* SSH session: if you lose access,
  wait and you are back.
- Secrets are asked with hidden prompts or installed from `~/.<name>.new` handover files; see `.env.example` for the
  full list and where each lives.

## 7. Optional hardware extras

`sudo routinoq modules` does the first two by itself (it downloads Arduino's headers and source for the running kernel and builds
on the board); by hand:

- **5 GHz at boot, 80 MHz** (`system/ath-userhints`): rebuilds only `ath.ko` from Arduino's kernel source with
  user regulatory hints, so the country setting opens 5 GHz at boot.
- **SQM kernel modules** (`system/kmods`): `sch_cake`, `sch_fq_codel`, `sch_htb`, `ifb`, `cls_matchall`, which the
  stock kernel lacks.
- **LED matrix** (`system/mcu-matrix`): compile the sketch on the board with `arduino-cli`, flash only the sketch slot
  with `sudo ~/mcu-matrix/flash-sketch-only <bin>` (the loader is verified, never written), then `deploy led`.

## 8. Verify

```sh
ssh arduino@<board> 'deploy status'                 # every unit: boot / now
ssh arduino@<board> 'systemctl --failed'            # should list nothing
```

Then join "ossc router" with a phone, open `http://router.lan/`, run **Diagnostics > Check internet**, and reboot
once (`sudo systemctl reboot`) to see everything come back by itself.
