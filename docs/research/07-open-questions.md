# 07: Open questions: decisions to make and facts to measure

There are two kinds of entry here:

- **Decisions** are for the user to make.
- **Measurements** must be read on the actual board.

Each entry says why it matters and which plan step it blocks. Facts are taken from
`notes/Rust on Arduino UNO Q/`. See `06-claims-vs-findings.md` for the claim-by-claim corrections.

Reads are not all equal:

- **Passive:** `ldd --version`, `uname -r`, `cat`, `ls`, `systemctl status`. These change nothing on the board.
- **Not passive:** anything that attaches SWD to the MCU, such as reading flash or option bytes. It halts or resets
  the STM32, and it competes with `arduino-router` for the gpiochip1 lines. Running that kind of read needs a
  deliberate decision first.

## Measured on the board, 2026-12-06 (see `backup/README.md`)

These measurements answer or correct several entries below:
- **A4:** adb `<board-serial>` is the UNO Q. adb use is approved for the backup only.
- **B1/B2:** Debian 13.8, kernel `7.2.11-arduino1+` (not 6.16), image `BUILD_ID=20261109-806`, glibc 2.41
  (see the passive table below).
- **B3:** below 0x08010000 there is no separate bootloader. A single 264 KB Zephyr image starts at 0x08000000 with
  its vector table. Sketches (ELF) sit at 0x080F0000 and 0x08100000, and storage at 0x081C0000 is empty.
- **B4:** RDP level 0, TZEN = 0 (TrustZone off), dual-bank, 2048 KiB.
- **B6:** `/opt/openocd/openocd_gpiod.cfg` matches the Yocto copy: gpiochip1 swdio 25, swclk 26, srst/trst 38.
  OpenOCD is ST's fork, 0.12.0+dev.
- **B7/B8:** the router drop-in uses `/dev/ttyHS1` at **115200**. Lines 37, 70 and 38 are only pulsed
  (`gpioset -t0`), so OpenOCD was observed using SWD with the router still running (probe-rs not tested).
- **Still open:** B5 (SMPS part). B9-B13 are closed in the passive table below.

## Passive measurements, 2026-12-06 (read-only, over SSH as `arduino`)

| # | Result | Consequence |
|---|---|---|
| B1 | `ldd (Debian GLIBC 2.41-12+deb13u5) 2.41` | Any glibc pin ≤ 2.41 runs; `aarch64-unknown-linux-gnu.2.28` is safe. |
| A6/B11 | **4 GB SKU (ABX00173)**: `MemTotal` 3,755,708 kB (3.6 GiB); 4x aarch64 cores (CPU part 0x801), `fp asimd aes pmull sha1 sha2 crc32`; DT model "Arduino UnoQ". Root `/dev/mmcblk0p73` 20 GB (7.5 GB used, 12 GB free); `/home/arduino` `/dev/mmcblk0p74` 7.9 GB (1.8 GB used). Swap: 1.8 GiB **zram** (`/dev/zram0`, prio 100, 0 used). `swapon`/`zramctl` not installed (read `/proc/swaps`). | On-board `cargo build` is possible but cross-compiling stays faster. Answers A6. |
| B9 | `srw-rw---- root arduino-router /var/run/arduino-router.sock` (same at `/run/...`). Group `arduino-router` (gid 109) has **no members**; user `arduino` is **not** in it, so it **cannot open the socket**. App Lab apps reach it from Docker containers running as root. | A Rust agent as `arduino` needs one of: group membership (`sudo usermod -aG arduino-router arduino`), a systemd unit with `SupplementaryGroups=arduino-router`, or a container like App Lab. See decision A10. |
| B10 | `/dev/gpiochip0` (PMIC, 10 lines), `gpiochip1` (`500000.pinctrl`, 127 lines), `gpiochip2` (`a7c0000.pinctrl`, 19 lines), all `root:gpiod 660`. `/dev/i2c-0..2` `root:i2c 660` (`arduino` is not in `i2c`). **`/dev/spidev0.0` exists, `root:root 600`.** | Option B over SPI3 is possible but needs root or a udev rule for `spidev0.0`. |
| B12 | `/tmp` is tmpfs `rw,nosuid,nodev` (no `noexec`), 1.8 GB | Running binaries from `/tmp` works; we deploy to `/home/arduino/bin` anyway. |
| B13 | Router 0.11.0 log: registers `tcp/*`, `udp/*`, `hci/*`, `$/version`, `mon/*`, `$/serial/*`; "Opened serial connection serial=/dev/ttyHS1"; after-ready `gpioset ... 70=1` succeeded; monitor connection from 127.0.0.1. | The router opened the serial port and its after-ready command succeeded. That does not prove the MCU answers, and no MCU-side method registrations appear in this log. |
| extra | Board was rebooted after the MCU dump (current boot started 2026-12-06, before 11:10 board time). Docker images present: `python-apps-base:0.13.2`, `models-downloader`, `llamacpp-runner`, `ei-models-runner`, `tps`, `influxdb:2.7-alpine`; no containers running at measurement time. An App Lab app **`suryagrid-edge`** (Python) is installed in `~/ArduinoApps/`. | `suryagrid-edge` is a candidate baseline for A2 (Python vs Rust). |

### A10. How may the Rust agent reach the router socket? (new, from B9)

**Resolved 2026-12-06: option (b).** The user ran `sudo usermod -aG arduino-router arduino`. In a fresh session `arduino` can read and write the socket, and `unoq-agent version` returns `"0.11.0"`. Undo with `sudo gpasswd -d arduino arduino-router`. Results are in `09-phase1-results.md`.

- **(a) Throwaway container:** `docker run --rm` an existing App Lab image as root with the socket and binary mounted
  read-only. This needs no board config change and is how App Lab itself connects.
- **(b) Group membership:** `sudo usermod -aG arduino-router arduino`. This changes board config permanently and
  needs the sudo password. It is the natural choice for a long-running systemd service.
- **(c) One-off `sudo`.**

## A. Decisions for the user

### A1. Option A (stock `arduino-router` from Rust) or Option B (full Rust link)?

**Option A** keeps `arduino-router`, the stock Zephyr loader and an Arduino sketch on the MCU, and App Lab. Rust
connects to `/var/run/arduino-router.sock` using the `arduino-router` crate or a small `rmpv` client. Under this
option the MCU stays C++, unless you write a Rust implementation of RouterBridge/RPClite over LPUART1. No project
has done that.

**Option B** replaces both ends with Rust, and then a second choice follows:
- **UART** (LPUART1 to `/dev/ttyHS1`): no kernel or spidev setup is needed. Rust takes the port that
  `arduino-router` owns, so the router must be stopped.
- **SPI3** (with the PG13 RDY line): this is the path FeurJak/DragonWing-rs took. Its frames are 512 bytes.
  It needs `/dev/spidev0.0`, possibly a `spidev.bufsiz` kernel cmdline change, and it can run alongside the stock
  router.

- **Why it matters:** A full-chip Embassy flash erases the loader and sketch that Option A depends on. This choice
  therefore decides what the MCU phase looks like and whether App Lab survives.
- **Blocks:** the MCU firmware phase (whether to flash at all, and the linker layout) and the design of the
  link phase.

### A2. Is there an existing C++/Python app to benchmark against?

- **Why it matters:** Phase 4 in the original plan ("benchmark against the original") and every "faster" or
  "biggest gain" claim need a baseline. No baseline app was identified in the research.
- **Blocks:** Phase 4 benchmarking, and the choice of what the Phase 1 "real task" milestone should be. Porting the
  existing app gives a built-in comparison.

### A3. Must App Lab keep working, during the migration and after it?

- **Why it matters:** The answer picks a path:
  - App Lab is required: Option A, a Rust daemon on the Linux side only, and no MCU flash.
  - App Lab is optional: Embassy can take the whole MCU.
  - App Lab is needed sometimes: you need a tested restore procedure (see A9).
- **Blocks:** A1, and whether `arduino-router`, `arduino-router-serial.*` and `arduino-app-cli` may be disabled.

### A4. May this project address the Arduino ADB device with serial <board-serial>, and is that device the UNO Q?

**Project constraint, verbatim:** this Mac's Conduit project rules (CLAUDE.local.md) list an Arduino ADB device
with serial <board-serial> as "never run any adb command against it". It is not yet confirmed that this is the UNO Q.
Any adb use for this project needs the user's explicit approval of that serial, and every adb command must pass
`-s <serial>` (the community scripts call bare `adb`, which must be fixed or wrapped). Until then, ssh/scp is the
default path.

- **Why it matters:** adb is the transport Arduino's own tooling uses (`remoteocd`, Zephyr's
  `adb shell arduino-debug`), and it works over USB-C with no network. Without approval, no adb command may run
  at all. Even with approval, the serial has to be confirmed as the UNO Q first, for example from the user's own
  knowledge of the attached hardware. Every script must then be wrapped so that no bare `adb` can reach another
  device.
- **Blocks:** any adb-based deploy, flash or port forward; first access to a board that has not been through
  App Lab's first setup (enabling ssh needs adb or that setup); and adopting any community script unchanged.

### A5. How does the board connect to the Mac: USB-C adb, or Wi-Fi ssh?

- **Why it matters:** This depends on A4. These tools assume adb:
  - unoq-rust (`adb push`, `adb forward tcp:3000 tcp:3000`)
  - `remoteocd`'s default mode
  - Zephyr's `adb shell arduino-debug`
  - FeurJak's `make flash`
  - unoq-starter's `mcu-*` targets

  All of them call `adb` with no `-s`. ssh alternatives exist:
  - `scp` plus OpenOCD run on the board
  - `remoteocd`'s ssh mode
  - `ssh -L 3000:127.0.0.1:3000` in place of `adb forward`. This last one is an untested inference.
  - For uploading the stock C++ test sketch that the Option A milestone needs, either `arduino-cli` run on the
    board itself (the Zephyr docs show `arduino-cli` there for `burn-bootloader`) or `remoteocd`'s ssh/network
    mode. Neither has been tried.

  ssh is available only after first setup, or after `arduino-app-cli system network-mode enable` (which itself
  needs adb or the App Lab setup).
- **Blocks:** every deploy and flash command; how the community scripts are wrapped; and first access, if
  first-time setup has not been done.

### A6. Which RAM SKU is the board: ABX00162 (2 GB / 16 GB) or ABX00173 (4 GB / 32 GB)?

- **Why it matters:** Arduino recommends 4 GB for single-board-computer use. On 2 GB, on-board builds and running
  App Lab containers next to a Rust service are tight. The idle and visible RAM figures come from snippets only.
- **Blocks:** whether on-board `cargo build` is ever an option; how much memory the Linux-side milestone may use
  (model size, camera buffers).

### A7. Container-based `cross`, or `cargo-zigbuild`, on the Mac?

- **Why it matters:** Neither is installed today.
  - `cross` needs Docker, Podman or Colima. Its crates.io release dates from 2023, and its Apple Silicon host
    support issue (#751) is open.
  - `cargo-zigbuild` needs only zig (`brew install zig` or `pip3 install ziglang`) plus
    `cargo install --locked cargo-zigbuild`. Both community projects use it.
  - zigbuild gets painful with C/bindgen dependencies such as `ort`, `v4l`'s bindgen path and OpenSSL. `cross`, or
    an arm64 Debian 13 VM, is the fallback for those.
- **Blocks:** Phase 1 toolchain install. Installing software needs user approval.

### A8. probe-rs built from source (unoq-rust's pin), or the board's stock OpenOCD?

- **Why it matters:**
  - **probe-rs** gives `cargo run` flashing and defmt/RTT logs. But unoq-rust pins unreleased probe-rs commit
    `cba6fbe` (2026-09-10), and stock 0.32.0 is unconfirmed on the UNO Q. Master has since changed the probe
    selector (#4518, #4683), so "latest master" is not the evidenced build either. unoq-rust's Nix flake is
    `x86_64-linux` only, so on this Mac the aarch64 build has to be done by hand.
  - **Stock OpenOCD** (`/opt/openocd/bin/openocd -f openocd_gpiod.cfg`) is already on the board and is what
    `remoteocd` uses. It has no defmt decoding.
- **Blocks:** the MCU flashing workflow, and whether anything gets installed on the board (`/usr/bin/probe-rs`, a
  root systemd unit, a fixed token `arduino`).

### A9. Is a restore rehearsal required before the first destructive MCU flash?

- **Why it matters:** The restore command is documented two ways:
  - `arduino-cli burn-bootloader -b arduino:zephyr:unoq -P jlink`, from the Zephyr docs
  - `--programmer openocd`, from an Arduino staff forum reply

  One forum restore failed ("verify failed in bank at 0x08000000"). What sits below 0x08010000 is unknown (see B3).
- **Blocks:** the first full-chip flash, or any `--chip-erase`.

## B. Facts to measure on the board

All of these are passive unless marked otherwise.

| # | Fact | Command (on the board, via ssh) | Why it matters | Blocks |
|---|---|---|---|---|
| B1 | glibc version | `ldd --version` or `getconf GNU_LIBC_VERSION` | Trixie implies 2.41, but this was not measured. The zigbuild glibc pin must be at or below it. | Phase 1 build target suffix |
| B2 | Kernel and OS image | `uname -r`; `cat /etc/debian_version`; `cat /etc/os-release` | Qualcomm says kernel 6.16 for QRB2210 Debian, and a snippet says 6.16.7. This affects perf version matching and spidev/gpio behaviour. | Phase 4 profiling; Option B spidev |
| B3 | What is in MCU flash below 0x08010000 | **Not passive:** an OpenOCD `flash read_bank` / `dump_image` over SWD halts the MCU, and the router must be stopped first. | The Arduino overlay starts the loader at 0x10000 but never redefines `boot_partition@0`. It might hold MCUboot or a stub that a restore needs. | The first destructive flash; the restore plan |
| B4 | Option bytes, TrustZone (TZEN), RDP | **Not passive:** read the FLASH_OPTR register over SWD with OpenOCD or probe-rs. No source gave a tested command for this board; take the register address from RM0456. | "TZEN is 0 by default" comes from a snippet. Embassy's default assumes non-secure 0x0800_0000, and with TZEN=1 the firmware needs `trustzone-secure` and the 0x0C00_0000 alias. RDP>0 blocks reads. | Phase 2 link address and Embassy features |
| B5 | SMPS ("Q") part vs LDO part | Read the chip marking or the ST part number on the board. The schematic BOM says `STM32U585AII6TR` without a `Q`, Zephyr's pinctrl says `aiixq`, and Arduino's `boards.txt` says `zitxq`. | It decides the power-supply configuration in RCC/PWR init. Embassy has no U5 SMPS switch. | MCU clock and power init; `--chip` variant (`STM32U585AIIx` vs `...IIxQ`) |
| B6 | `openocd_gpiod.cfg` contents on Debian | `find /opt/openocd -name openocd_gpiod.cfg`, then `cat` the file it finds (the exact path is not known) | Only the Yocto copy was read (chip 1, lines 25/26/38). The Debian copy is UNVERIFIED. It confirms the SWD pin offsets for probe-rs too. | Phase 2 flashing config |
| B7 | gpiochip1 line 37 and line 70 | `gpioinfo -c 1` (or `gpioinfo gpiochip1`); `systemctl cat arduino-router` | The schematic says line 37 is BOOT0. The router drop-in drives 37=0 before start, and unoq-rust's service also sets 37=0. The two notes call it "unknown", but the schematic answers this. Line 70 is set high after the router is ready (meaning inferred, unsourced). | Rust takeover of reset/boot handling; the Option B link start-up |
| B8 | Router link baud and flags | `systemctl cat arduino-router`; `ls /etc/systemd/system/arduino-router.service.d/ /usr/lib/systemd/system/arduino-router.service.d/ 2>/dev/null` | The shipped value is 115200, but a 2026-12-02 core comment says 1 Mbit/s. It sets the Linux-MCU throughput ceiling (~11 KB/s at 115200). | Phase 3 throughput targets; the Option B UART baud |
| B9 | Router socket permissions | `ls -l /var/run/arduino-router.sock` | Decides whether a Rust service running as `arduino` (not root) can connect. | The Phase 1 systemd unit (`User=`) |
| B10 | spidev / i2c / gpio nodes visible to Linux | `ls /dev/spidev* /dev/i2c-* /dev/gpiochip*`; `gpiodetect` | FeurJak uses `/dev/spidev0.0`, but whether the stock image exposes it is unconfirmed. | Option B over SPI3 |
| B11 | Free RAM, swap and disk | `free -h`; `swapon --show`; `zramctl`; `df -h / /home` | The root partition (~10 GB) and idle RAM figures are from snippets only. | On-board builds; deploy location |
| B12 | `/tmp` mount options | `findmnt /tmp` | If `/tmp` is `noexec`, the `scp ... /tmp/` runner pattern fails. | The Phase 1 deploy runner |
| B13 | MCU-side status of the stock link | `journalctl -u arduino-router -n 50` | Confirms the serial device in use and that the MCU sketch answers. This is the baseline before any change. | Option A smoke test |

## C. Unresolved conflicts in the sources (not blocking, but recorded)

- **SRAM size:** the datasheet says 786 kB, and Zephyr says both "786 Kbytes" and "768 KiB". probe-rs maps 768 KiB
  contiguous. Embassy's `memory-x` decides this for you.
- **Pre-setup password:** the adb tutorial says `arduino`. The hardening guide says there is no password until it
  is set at first access.
- **PMIC name:** the datasheet says PM4125, the user manual says PM4145.
- **Router unit location:** the user manual edits `/etc/systemd/system/arduino-router.service`. The package ships
  `/usr/lib/systemd/system/` plus a generated drop-in. Use `systemctl edit`.
- **Sketch flash address:** the Yocto `arduino-flash.sh` uses 0x080F0000. The current core uses 0x08100000.
