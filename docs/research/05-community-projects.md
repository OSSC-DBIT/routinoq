# 05: Rust community projects for the Arduino UNO Q

**Summary.** Three approaches exist as of 2026-12-06: (a) Embassy on the MCU flashed by probe-rs on the board
(unoq-rust), which disables the stock router; (b) Zephyr + `zephyr-lang-rust` with a custom SPI RPC link (FeurJak's
arduino-libraries-rust, then DragonWing-rs), dormant since 2026-03-25; (c) stock sketch and UART router kept, Linux
side in Rust (`arduino-router` crate, WeftOS `mcu-bridge`). Only (c) keeps App Lab fully working. All are small (0-15
stars), none was verified on hardware here, and every flashing script calls bare `adb`.

## Method and status tags

GitHub REST API (metadata, commits, trees, files at pinned commits), crates.io API, Arduino Forum topic JSON and
Zephyr docs, all read on 2026-12-06. Nothing was cloned, built or run. "Does X" means the project's README or source
says so. "Last activity" is the last commit or push date, not GitHub's `updatedAt` (which moves when someone stars a
repo; DragonWing-rs shows `updatedAt` 2026-09-18 but last pushed 2026-03-25).

Tags: **(verified)** read in the primary source; **(contradicted)** the primary source disagrees with a README,
blurb or announcement; **(unverified)** secondary source or snippet only; **(inference)** reasoning, not stated by
any source.

## Safety notes that apply to every project below

- Every flashing script read here calls bare `adb` / `adb shell` / `adb push` with no `-s <serial>`: unoq-rust
  `deploy`/`remove`, DragonWing `flash`, FeurJak `flash.sh`, unoq-starter `mcu-*`. DragonWing's `check-adb` only
  greps `adb devices` for any device. These would fail, or hit the wrong device, with more than one adb device
  attached. (verified) Before reuse, wrap or patch every call to `adb -s <serial>`.
- This Mac's Conduit rules list an Arduino ADB device, serial `<board-serial>`, as do-not-touch, and it is not confirmed
  to be the UNO Q. No project here may be run against it without the user's explicit approval. ssh/scp is the
  default path until then.
- Every MCU-flashing project overwrites STM32U585 flash, including Arduino's pre-installed sketch loader. Restoring
  App Lab needs (1) re-enabling any disabled Linux units and (2) `arduino-cli burn-bootloader -b arduino:zephyr:unoq`
  (`-P jlink` per the [Zephyr board doc](https://docs.zephyrproject.org/latest/boards/arduino/uno_q/doc/index.html),
  `--programmer openocd` per an Arduino staff forum reply, which failed in that thread:
  [forum 1451347](https://forum.arduino.cc/t/uno-q-4gb-applab-upload-fails-with-cannot-open-linuxgpiod-chip-1-for-swdio/1451347)).
  Restore is documented but not guaranteed. See `01-hardware-and-stock-stack.md` section 6.
- Shared background: SWD is bit-banged from the QRB2210 on `gpiochip1` lines 26 (SWCLK), 25 (SWDIO), 38
  (SRST/NRST), per the OpenOCD config the community projects copy. (verified) [DragonWing-rs config/QRB2210_swd.cfg](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/config/QRB2210_swd.cfg).
  Line 37 is MCU BOOT0 (verified from the schematic and router drop-in; see `01` section 3).

## Overview

| Project | Side | Approach | License | Last activity | Stock services | Reuse verdict |
|---|---|---|---|---|---|---|
| [localcc/unoq-rust](https://github.com/localcc/unoq-rust) | MCU | Embassy + probe-rs `serve` on the board | MIT | 2026-09-10 (1 commit) | **Disables** router units | Reference for Phase 2 flashing; port off Nix |
| [FeurJak/arduino-libraries-rust-inactive-](https://github.com/FeurJak/arduino-libraries-rust-inactive-) | MCU + Linux | Zephyr-Rust, own SPI RPC | MIT per API; README says Apache-2.0 OR MIT | 2026-03-18 ("sunset") | Leaves them running | Read only; deprecated |
| [FeurJak/DragonWing-rs](https://github.com/FeurJak/DragonWing-rs) | MCU + Linux | Zephyr-Rust, own SPI RPC, extra daemons | Apache-2.0 per API; repo says Apache-2.0 OR MIT | 2026-03-25 | Leaves them running; adds root units | Reference for Option B (SPI) design only |
| [teenygrad/unoq-starter-rs](https://github.com/teenygrad/unoq-starter-rs) / [unoq-starter-mpu](https://crates.io/crates/unoq-starter-mpu) | MCU + Linux | Bare-metal hello world; stock `arduino-debug` OpenOCD | Apache-2.0 | 2026-03-16 | Not touched | Least invasive flashing example; little code |
| [manchoz/arduino-router-rs](https://github.com/manchoz/arduino-router-rs) ([crate](https://crates.io/crates/arduino-router)) | Linux | Client of the stock router | MIT OR Apache-2.0 (Cargo) | 2026-11-30 | Depends on them | Best Option A starting point; pin or vendor |
| [WeftOS/weftos-cogs](https://github.com/WeftOS/weftos-cogs) `mcu-bridge` | Linux | Client of the stock router | MIT | 2026-12-02 | Depends on them | Small second reference for Option A |

## 1. localcc/unoq-rust

- **URL:** https://github.com/localcc/unoq-rust
- **License:** MIT. **Activity:** 0 stars, 0 forks, created and last pushed 2026-09-10; exactly one commit
  `51e6b7b` "initial commit"; no releases or tags. (verified) [repo](https://github.com/localcc/unoq-rust), [commit 51e6b7b](https://github.com/localcc/unoq-rust/commit/51e6b7b)

**What it really does** (all verified from the files at `51e6b7b`):

- README: a "development environment and a minimal example of building embassy applications for the Uno Q STM32
  processor ... build the project on your main pc and seamlessly deploy it to the Uno without having to manually
  move files around." Workflow `nix run .#deploy`, `nix develop`, `cargo run`; uninstall `nix run .#remove`.
  Prerequisites: Nix, plus udev rules for adb and probe-rs on Linux. [README](https://github.com/localcc/unoq-rust/blob/51e6b7b/README.md)
- Host support: the flake defines outputs **only for `x86_64-linux`** (`flake-utils.lib.eachSystem [ "x86_64-linux" ]`),
  in both `flake.nix` and `nix/deploy.nix`. No macOS host output, and the README does not say so.
  [flake.nix](https://github.com/localcc/unoq-rust/blob/51e6b7b/flake.nix), [nix/deploy.nix](https://github.com/localcc/unoq-rust/blob/51e6b7b/nix/deploy.nix)
- Deploy: cross-builds a static `aarch64-unknown-linux-musl` probe-rs (`pkgsCross` / `pkgsStatic`), `adb push`es (bare adb)
  four files to `/tmp` (binary, systemd unit, `.probe-rs.toml`, script), then runs the script as root via
  `adb shell "sudo -S bash -c ..."`. The unit runs `ExecStart=bash -c "/usr/bin/probe-rs serve & gpioset -c 1 37=0"`.
  Config: `[server] port = 3000, address = "127.0.0.1"`, one user `name = "arduino", token = "arduino", access = "all"`.
  The devshell's `shellHook` runs `adb forward tcp:3000 tcp:3000`. [nix/deploy.nix](https://github.com/localcc/unoq-rust/blob/51e6b7b/nix/deploy.nix), [flake.nix](https://github.com/localcc/unoq-rust/blob/51e6b7b/flake.nix)
- Cargo runner: `probe-rs run --chip-erase --chip STM32U585AI --host ws://127.0.0.1:3000 --token arduino --probe
  0:0:gpiochip1,swclk=26,swdio=25,srst=38`, target `thumbv8m.main-none-eabihf`, `DEFMT_LOG = "trace"`.
  [.cargo/config.toml](https://github.com/localcc/unoq-rust/blob/51e6b7b/.cargo/config.toml)
- SWD is upstream probe-rs's `linuxgpiod` driver, not custom code; it landed in probe-rs PR #3986, merged
  2026-05-23, and the upstream README example uses the same lines. [probe-rs-linux README](https://github.com/probe-rs/probe-rs/blob/master/probe-rs-linux/README.md), [PR #3986](https://github.com/probe-rs/probe-rs/pull/3986)
- probe-rs pin: overrides nixpkgs `probe-rs-tools` with commit `cba6fbe7` ("fix: OTP region erase skipping
  (#4342)", 2026-09-10, after the v0.32.0 release of 2026-07-22), comment "TODO: remove this once a new release of
  probe-rs containing the fixes comes out"; vendor name `probe-rs-tools-0.32.0-cba6fbe71`, `doCheck = false`.
  [flake.nix](https://github.com/localcc/unoq-rust/blob/51e6b7b/flake.nix), [probe-rs commit cba6fbe7](https://github.com/probe-rs/probe-rs/commit/cba6fbe71625e47ac72330f0fa942aac8f6f754c), [probe-rs releases](https://github.com/probe-rs/probe-rs/releases)
- probe-rs `linuxgpiod` changed after the pin: "Fix SWD regressions (#4348)" (2026-09-12), "Make
  DebugProbeSelector an enum with a Usb variant (1/5) (#4518)" (2026-11-11), "Add a Tcp variant to probe selectors
  (#4683)" (2026-11-18). [probe-rs commits on linuxgpiod](https://github.com/probe-rs/probe-rs/commits/master/probe-rs-linux/src/linuxgpiod)
- Firmware: `embassy-stm32` 0.6.0 (`defmt`, `rt`, `unstable-pac`, `stm32u585ai`, `time-driver-any`, `memory-x`,
  `exti`), `embassy-executor` 0.10.0, `embassy-time` 0.5.1 (`tick-hz-32_768`), `embassy-sync` 0.8.0, `defmt` 1.0.1,
  `defmt-rtt` 1.0.0, `panic-probe` 1.0.0, `cortex-m-rt` 0.7 (`set-vtor`); edition 2024; toolchain Rust **nightly**
  (`rust-bin.nightly.latest`), though nothing in Cargo.toml obviously needs nightly. [Cargo.toml](https://github.com/localcc/unoq-rust/blob/51e6b7b/Cargo.toml), [flake.nix](https://github.com/localcc/unoq-rust/blob/51e6b7b/flake.nix)
- `src/main.rs` is an RGB blinky on PH10/PH11/PH12 every 200 ms with a defmt "Hello World!". No other
  peripherals and **no MCU<->Linux communication**. [src/main.rs](https://github.com/localcc/unoq-rust/blob/51e6b7b/src/main.rs)

**What it changes on the board** (verified, [nix/deploy.nix](https://github.com/localcc/unoq-rust/blob/51e6b7b/nix/deploy.nix)):

- Writes `/usr/bin/probe-rs`, `/etc/systemd/system/probe-rs.service` (runs as `User=root`) and
  `/var/opt/probe-rs/.probe-rs.toml`.
- Runs `systemctl disable --now` on `arduino-router-serial.path`, `arduino-router.service`,
  `arduino-router-serial.service`. README: "This disables stock arduino services so App Lab might not function
  correctly while this is enabled." [README](https://github.com/localcc/unoq-rust/blob/51e6b7b/README.md)
- `--chip-erase` on every `cargo run` erases all MCU flash, almost certainly including the Arduino loader
  (inference).
- `nix run .#remove` re-enables the three units, disables and deletes `probe-rs.service`, `/usr/bin/probe-rs` and
  `/var/opt/probe-rs`. It does **not** reflash the loader (inference from the script contents).

**Security notes:** the probe-rs server token is the fixed string `arduino` and the service runs as root; it binds
`127.0.0.1` only, so it is reachable through `adb forward` but not over the LAN (verified config; risk assessment is
inference). Replace the token before use on a shared machine.

**Inferences and gaps:** why it disables the router is not stated (freeing the UART, or avoiding contention with
App Lab's OpenOCD uploads on the same GPIO lines, are both plausible). Which probe-rs "fixes" required the pin is not
stated. The `0:0:gpiochip...` selector may change after #4518/#4683 (untested). No issues, forum post or blog by the
author were found, so there are no reports of how well it works.

**Reuse verdict:** the best public reference for Phase 2. Reuse the dependency set, runner flags and the
`probe-rs serve` service idea. Do not run the Nix flake on this Mac (x86_64-linux only, bare `adb`, fixed token).
Re-create its steps by hand with `adb -s <serial>` (after approval) or over ssh. See `03-mcu-rust-and-flashing.md`.

## 2. FeurJak's arduino-libraries-rust (now `arduino-libraries-rust-inactive-`)

- **URL:** https://github.com/FeurJak/arduino-libraries-rust redirects to https://github.com/FeurJak/arduino-libraries-rust-inactive-
- **License:** GitHub API says MIT; README says "Apache-2.0 OR MIT" and both `LICENSE-APACHE` and `LICENSE-MIT`
  exist. (verified; the two disagree) [repo tree](https://github.com/FeurJak/arduino-libraries-rust-inactive-/tree/4e58110)
- **Activity:** 14 stars, 1 fork, created 2026-03-12, last pushed 2026-03-18; 15 commits from "init" to "sunset".
  README opens "**DEPRECATED** ... replaced by **DragonWing-rs**". (verified) [repo](https://github.com/FeurJak/arduino-libraries-rust-inactive-), [README](https://github.com/FeurJak/arduino-libraries-rust-inactive-/blob/4e58110/README.md)
- **Archived? (contradicted).** The README says it is archived; the GitHub API reports `archived: false` (checked
  2026-12-06). Another research note calls it "archived" based on the README.
- **Forum announcement:** user "Feurjak", 2026-03-13, "Rust ports of Arduino libraries for the Arduino Uno Q
  (STM32U585) using Zephyr RTOS", MCU-MPU over **SPI** with MessagePack-RPC; crates `arduino-led-matrix`,
  `arduino-rpc-bridge` (MCU, `no_std`), `arduino-spi-router` (Linux daemon), `arduino-rpc-client`; weather-display
  demo; no replies; auto-closed 2026-09-09. (verified) [forum 1435029](https://forum.arduino.cc/t/rust-libraries-for-arduino-uno-q-mcu-linux-rpc-communication/1435029)

**What it really does** (verified from README and tree at `4e58110`; source not read line by line):

- MCU firmware in Rust on Zephyr through `zephyr-lang-rust` (`CONFIG_RUST=y`, `zephyr` crate 0.1.0,
  `rust_cargo_application()`). SPI peripheral, LED matrix and PSA/ed25519/x25519 code are C bound through FFI.
- Link: 512-byte SPI frames = 2-byte magic `0xAA55` + 2-byte length + up to 508 bytes of MessagePack-RPC payload
  (`[0,msgid,method,params]`, `[1,msgid,error,result]`, `[2,method,params]`). README says "SPI (primary) or UART
  (legacy)". MCU methods: `ping`, `version`, `led_matrix.begin/.clear/.set_pixel/.load_frame/.set_brightness`.
- Linux: Rust daemon `arduino-spi-router` on `/dev/spidev0.0`, exposed on Unix socket `/tmp/arduino-spi-router.sock`;
  client `RpcClientSync::connect("/tmp/arduino-spi-router.sock")` with `rmpv::Value`. It is **not** a client of the
  stock `arduino-router`.
- Crates: `arduino-led-matrix`, `arduino-rpc-bridge` (`spi_transport.rs`, `msgpack.rs`, `server.rs`, `client.rs`),
  `arduino-rpc-client`, `arduino-spi-router` (+ `.service`), `arduino-cryptography` (ML-KEM, ML-DSA, X-Wing, SAGA,
  PSA ITS, XChaCha20-Poly1305, X25519, Ed25519, partly C via mbedTLS/PSA), `arduino-zcbor`; examples
  `rpc-demo/src/c/rpc_uart.c` and `spi-test`. [tree](https://github.com/FeurJak/arduino-libraries-rust-inactive-/tree/4e58110)
- Build/flash/deploy: MCU firmware built in Docker (`make build APP=...`), flashed with `make flash` over adb (bare);
  Linux apps cross-compiled with `cargo-zigbuild` and deployed over ssh with `sshpass`; `make setup-swd` pushes
  `QRB2210_swd.cfg`; a udev rule makes spidev mode 0666. [README](https://github.com/FeurJak/arduino-libraries-rust-inactive-/blob/4e58110/README.md)

**What it changes on the board:** installs the SPI router as a systemd service, makes spidev world-writable, and
overwrites MCU flash (the loader) with Zephyr firmware (verified for the files; loader overwrite is inference).
Arduino's UART router keeps running.

**Earlier template by the same author:** [FeurJak/arduino-uno-q-rust](https://github.com/FeurJak/arduino-uno-q-rust),
"Running Rust Application on Zephyr for STM32U585", 2 stars, **no license**, 2 commits on 2026-02-22; Docker builds,
GitHub Actions build and HIL workflows, and [scripts/flash.sh](https://github.com/FeurJak/arduino-uno-q-rust/blob/dc88306/scripts/flash.sh)
driving the on-board `/opt/openocd/bin/openocd` with `QRB2210_swd.cfg` and `/opt/openocd/stm32u5x.cfg` over bare
adb. (verified). No license means it cannot be copied (inference).

**Hackster coverage:** "Taras Woronjanski Turns to the Zephyr RTOS to Make the Arduino UNO Q a Little Rusty"
reportedly describes this work-in-progress port (LED matrix library, MCU and MPU sides of the RPC libraries done).
The page returned HTTP 403, so its text and date are unconfirmed. (unverified) [Hackster](https://www.hackster.io/news/taras-woronjanski-turns-to-the-zephyr-rtos-to-make-the-arduino-uno-q-a-little-rusty-10125eac7167).
The Zephyr + Rust approach is confirmed independently from the repo. (verified)

**Reuse verdict:** inactive (sunset after 6 days). Read it for the SPI frame idea only; build on DragonWing-rs's
later version if at all. Treat as unmaintained proof-of-concept code.

## 3. FeurJak/DragonWing-rs

- **URL:** https://github.com/FeurJak/DragonWing-rs
- **License:** GitHub API says Apache-2.0; workspace `Cargo.toml` and README say `Apache-2.0 OR MIT`; both license
  files exist. (verified; the two disagree) [Cargo.toml](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/Cargo.toml)
- **Activity:** 15 stars, 1 fork, created 2026-03-17, **last push 2026-03-25**, not archived, 0 open issues, no
  releases or tags, 7 commits: `ac315e4` init, `c7dac56`, `44d9df1` docs, `bdfde1f` "Remote-IOT" (03-18), `01b10d6`
  "X-WING Ratchet" (03-19), `8b94838` "Wire Impl" (I2C + SSD1306 demo, 03-20), `36dfd2f` "Demo" (03-25).
  (verified) [commits](https://github.com/FeurJak/DragonWing-rs/commits/36dfd2f)
- **Clone URL mismatch (contradicted):** README and the units' `Documentation=` point at
  `https://github.com/AnomalyCo/DragonWing-rs.git`, which returns 404. [README](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/README.md), [dragonwing-spi-router.service](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/config/dragonwing-spi-router.service)

**What it really does** (verified at `36dfd2f`):

- Crates at HEAD: `dragonwing-crypto`, `-i2c`, `-led-matrix`, `-rpc`, `-spi`, `-spi-router`, `-zcbor`,
  `-secure-relayer`. Commented out as "TODO: Create this crate": `dragonwing-remote-iot`, `dragonwing-ble-bridge`,
  `dragonwing-secure-access`. Several MPU demos "Temporarily disabled". None published on crates.io.
  [Cargo.toml](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/Cargo.toml), [crates.io dragonwing-rpc](https://crates.io/api/v1/crates/dragonwing-rpc)
- MCU: demo `rpc-server` is a `staticlib` named `rustapp` with `zephyr = "0.1.0"`, `zephyr-build = "0.1.0"`,
  `CONFIG_RUST=y`, `CONFIG_RUST_ALLOC=y`; `CMakeLists.txt` calls `rust_cargo_application()` and adds C sources
  `spi_peripheral.c` and `matrix.c`. [rpc-server Cargo.toml](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/demos/mcu/rpc-server/Cargo.toml), [prj.conf](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/demos/mcu/rpc-server/prj.conf), [CMakeLists.txt](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/demos/mcu/rpc-server/CMakeLists.txt)
- Zephyr version: `config/west.yml` pins `zephyr` `v4.0.0` and `zephyr-lang-rust` `main`, but its header still says
  "West Manifest for Arduino Libraries Rust" with old paths (a leftover). The Docker image installs Zephyr SDK
  `1.0.0` and clones `zephyr-lang-rust` from its default branch. So the effective Zephyr revision is unclear.
  [west.yml](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/config/west.yml), [Dockerfile](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/docker/Dockerfile)
- Flash: `make flash` = `adb push zephyr.elf /home/arduino/zephyr.elf`, then `adb shell /opt/openocd/bin/openocd
  -s ... -f <SWD_CFG> -f /opt/openocd/stm32u5x.cfg -c 'program /home/arduino/zephyr.elf verify reset exit'` (bare
  adb). `make setup-swd` pushes `QRB2210_swd.cfg` (`adapter driver linuxgpiod`, chip 1 lines 26/25/38,
  `adapter speed 1000`, `reset_config srst_only srst_push_pull`). [Makefile](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/Makefile), [QRB2210_swd.cfg](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/config/QRB2210_swd.cfg)
- MPU deploy: `cargo zigbuild` for aarch64 Linux, then `sshpass -p '$(BOARD_PASS)' scp/ssh` with credentials from
  `.env`; also a `remote-build-mpu` path that rsyncs and builds on the board. [Makefile](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/Makefile)
- Link: own SPI MessagePack-RPC through `dragonwing-spi-router` on `/dev/spidev0.0` at 1 MHz. Whether
  `/dev/spidev0.0` is the SPI3 link to the MCU is not confirmed by Arduino sources (the stock spidev node name was
  not found; see `01` section 3). (unverified mapping)
- README feature claims: PQ crypto (ML-KEM 768, ML-DSA 65, X-Wing), Ed25519/X25519/XChaCha20-Poly1305, SAGA
  credentials, PSA secure storage, "Cross-Platform RPC: MessagePack-RPC over SPI", a "PQ-Ratchet" stream through a
  macOS "Secure-Relayer" to the MCU in "TrustZone"; timings ML-KEM ~60 ms, ML-DSA ~30-60 s. **(unverified, README
  claims only)** [README](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/README.md)

**The IoT Companion client (the forum's "Rust client for Arduino IoT Companion App"):**

- Forum post by "feurjak", 2026-03-18: a Rust implementation of the Arduino IoT Companion App protocol ("BPP,
  Binary Peripheral Protocol") in `dragonwing-remote-iot`, streaming phone camera video to the board via QR pairing,
  WebSocket on port 8080, ChaCha20-Poly1305 or HMAC-SHA256, 6-digit secret, JPEG frames with a 14-byte header; no
  replies; auto-closed 2026-09-14. (verified that the post says this) [forum 1435870](https://forum.arduino.cc/t/uno-q-rust-client-for-arduino-iot-companion-app/1435870)
- **Gone from HEAD (contradicted).** Commit `bdfde1f` (2026-03-18) added `crates/dragonwing-remote-iot` (`bpp.rs`,
  `camera_server.rs`, `websocket.rs`, `http.rs`, `otp.rs`, `qr.rs`, `server.rs`, `bridge.rs`; deps axum 0.8 `ws`,
  tokio-tungstenite 0.27, chacha20poly1305 0.10, hmac, qrcode) and `demos/mpu/remote-iot`; commit `01b10d6`
  (2026-03-19) removed both. HEAD's README still advertises "Phone Integration". [commit bdfde1f](https://github.com/FeurJak/DragonWing-rs/commit/bdfde1f), [commit 01b10d6](https://github.com/FeurJak/DragonWing-rs/commit/01b10d6)
- Internal port inconsistency in the deleted crate: `lib.rs` says an HTTP data channel on port 4912
  (`DEFAULT_DATA_PORT`), its README says WebSocket on 8080. The QR URL format in `lib.rs` is a
  `cloud.arduino.cc/installmobileapp?otp=...&protocol=ws&ip=...&port=...` link, while code comments say "no cloud
  involved". (verified) [lib.rs at bdfde1f](https://github.com/FeurJak/DragonWing-rs/blob/bdfde1f/crates/dragonwing-remote-iot/src/lib.rs)
- "BPP is Arduino's official protocol": no Arduino-published spec found. (unverified)

**What it changes on the board** (verified):

- `dragonwing-spi-router.service` runs **as root** `/home/arduino/spi-router --unix-socket /tmp/arduino-spi-router.sock
  --spi-device /dev/spidev0.0 --spi-speed 1000000`, then `chmod 666` on the socket. `dragonwing-ble-bridge.service`
  runs as root with `--spi /dev/spidev0.0 --ws-port 8080`. Installed by `make setup-spi-router` / `setup-ble-bridge`.
  [spi-router.service](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/config/dragonwing-spi-router.service), [ble-bridge.service](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/config/dragonwing-ble-bridge.service)
- `scripts/setup-spi-buffer.sh` appends `spidev.bufsiz=16384` to `/etc/kernel/cmdline`, runs `kernel-install add`,
  offers a reboot (reason: 5-15 KB JPEG frames exceed the 4096-byte spidev default). Undo: remove the parameter and
  rerun `kernel-install`. [setup-spi-buffer.sh](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/scripts/setup-spi-buffer.sh)
- Never disables Arduino's units; only suggests `sudo systemctl stop arduino-router` if `/dev/ttyHS1` is busy for its
  `make serial` (minicom) target; `make monitor` = `arduino-cli monitor -p /dev/ttyHS1`; `make logs` =
  `journalctl -u arduino-router`. [Makefile](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/Makefile)
- `program ... verify reset exit` overwrites the Arduino loader; the docs do not cover restore (inference).

**Security notes:** root daemons, a world-writable (mode 666) socket, and `sshpass` with a password in `.env` are
local-privilege and credential-handling concerns for anyone reusing them (inference).

**Reuse verdict:** dormant since 2026-03-25, no hardware evidence (no CI runs, issues or replies). Useful as a
design reference for an Option B SPI link (framing, spidev buffer size, router-daemon shape). Do not reuse its units
or scripts as-is.

## 4. unoq-starter-mpu / teenygrad/unoq-starter-rs

- **URLs:** https://crates.io/crates/unoq-starter-mpu, https://github.com/teenygrad/unoq-starter-rs
- **License:** Apache-2.0. **Activity:** crate 0.1.0 only, published 2026-03-16, 27 downloads, description
  "Hello world for QRB2210 MPU (Arm Cortex-A53, Debian Linux)"; repo 1 star, created 2026-03-14, last push
  2026-03-16, 6 commits (last: "disable crates.io publish of the mcu as it is not supported"; earlier: "added logging
  via semihosting - defmt doesn't work"). `unoq-starter-mcu` is not on crates.io. (verified) [crates.io API](https://crates.io/api/v1/crates/unoq-starter-mpu), [commits](https://github.com/teenygrad/unoq-starter-rs/commits/b548276)

**What it really does** (verified at `b548276`):

- Workspace `mpu` (package `unoq-starter-mpu`: `env_logger` 0.11, `log`, `ash` 0.32) and `mcu` (package
  `unoq-starter-mcu`: `cortex-m` 0.7, `cortex-m-rt` 0.7, `cortex-m-semihosting` 0.5, `panic-halt` 1.0,
  `publish = false`). Release profile `lto`, `opt-level = "s"`. `mcu/memory.x`: FLASH 2048 KB at 0x08000000, RAM
  **192 KB** at 0x20000000 (well below the 768 KiB available; inference). [mpu/Cargo.toml](https://github.com/teenygrad/unoq-starter-rs/blob/b548276/mpu/Cargo.toml), [mcu/Cargo.toml](https://github.com/teenygrad/unoq-starter-rs/blob/b548276/mcu/Cargo.toml), [README](https://github.com/teenygrad/unoq-starter-rs/blob/b548276/README.md)
- MPU program: logs "Hello from QRB2210 MPU..." and creates a Vulkan instance (API 1.3) through `ash`. [mpu/src/main.rs](https://github.com/teenygrad/unoq-starter-rs/blob/b548276/mpu/src/main.rs)
- MCU program: `hprintln!` "Hello from STM32U585..." and a tick counter with `cortex_m::asm::delay(4_000_000)`
  (about 1 s at the 4 MHz MSI default). No HAL, PAC or Embassy. [mcu/src/main.rs](https://github.com/teenygrad/unoq-starter-rs/blob/b548276/mcu/src/main.rs)
- Cross setup: `linker = "aarch64-linux-gnu-gcc"`; README suggests `gcc-aarch64-linux-gnu`, the
  `messense/macos-cross-toolchains` brew tap (macOS) or `cross`. [.cargo/config.toml](https://github.com/teenygrad/unoq-starter-rs/blob/b548276/.cargo/config.toml)
- Deploy/flash: MPU via `scp`/`ssh` to `arduino@unoq1.local:/home/arduino/bin`. MCU: `make mcu-server` runs
  `adb shell arduino-debug --forward-rtt` (the board's stock OpenOCD); `make mcu-forward` forwards tcp 3333 (GDB),
  4444 (telnet), 9090 (undocumented, presumably RTT); `make mcu-flash` pushes the ELF to `/tmp/mcu.elf` and pipes
  `init; reset halt; flash write_image erase /tmp/mcu.elf; verify_image ...; arm semihosting enable; reset run` into
  `nc localhost 4444`. All adb calls are bare. [Makefile](https://github.com/teenygrad/unoq-starter-rs/blob/b548276/Makefile)
- README vs code (contradicted): `make mcu-run` is listed but has no rule; the MCU uses semihosting not defmt;
  `cargo build -p mcu`/`-p mpu` aliases do not match the package names; `docs.rs/unoq-starter-mcu` is linked but was
  never published. [README](https://github.com/teenygrad/unoq-starter-rs/blob/b548276/README.md)

**What it changes on the board:** no service changes (the Makefile never stops or disables Arduino units).
`flash write_image erase` overwrites the loader region (inference). The least invasive Linux-side footprint.

**Reuse verdict:** small and stale. Its value is showing that the board's own `arduino-debug` OpenOCD server can be
used without installing anything. Note that defmt did not work for its author over that path.

## 5. `arduino-router` crate (manchoz/arduino-router-rs)

- **URLs:** https://crates.io/crates/arduino-router, https://github.com/manchoz/arduino-router-rs, [docs.rs](https://docs.rs/crate/arduino-router/latest)
- **License:** Cargo says `MIT OR Apache-2.0`; GitHub API reports NOASSERTION; `LICENSE-MIT` reads "Copyright (c)
  2026 Tactus Contributors". README disclaims affiliation with Arduino and Qualcomm. (verified) [Cargo.toml](https://github.com/manchoz/arduino-router-rs/blob/45b7b74/Cargo.toml)
- **Activity:** v0.1.4, first published 2026-11-27, latest 2026-11-29, **36 downloads**; repo 0 stars, created
  2026-11-28, last push 2026-11-30, 15 commits. MSRV 1.75. (verified) [crates.io API](https://crates.io/api/v1/crates/arduino-router), [repo](https://github.com/manchoz/arduino-router-rs)
- **Origin:** extracted from [manchoz/tactus](https://github.com/manchoz/tactus) ("Standalone hardware sync box
  bridging USB/BLE MIDI and Ableton Link over WiFi AP on Arduino UNO Q and Linux SBCs", MPL-2.0, 2 stars, 57
  commits, last push 2026-11-29), whose `crates/tactusd/src/mcu.rs` uses the router socket. (verified) [arduino-router-rs commits](https://github.com/manchoz/arduino-router-rs/commits/45b7b74)

**What it really does** (verified from the README at `45b7b74`; source not read):

- "Async MessagePack-RPC client, streaming codec, and virtual serial monitor for Arduino Router (Arduino_RouterBridge
  / Arduino_RPClite)".
- `Client` over Unix socket `/var/run/arduino-router.sock` (or `$ARDUINO_ROUTER_SOCKET`) or TCP; `call`, `notify`,
  typed `provide()` handlers registered through `$/register`; `ManagedClient` reconnects with backoff and replays
  `$/register`; `MonitorStream` to `127.0.0.1:7500` (`mon/read`, `mon/write`); runtime-agnostic codec
  (`encode_frame`/`decode_frame` with `CodecLimits`) with `default-features = false`; features `tokio` (default),
  `serde`, `tracing`.
- Router methods covered: `$/register`, `$/unregister`, `$/reset`, `$/version`, `$/setMaxMsgSize`, `$/serial/open`,
  `$/serial/close`.
- Encodes `f32` (0xca) separately from `f64` (0xcb) because C++ RPClite rejects `f64` for `float` params
  (`MalformedCall` 253).
- CI checks compatibility against `arduino/arduino-router` v0.11.0, `Arduino_RouterBridge` 0.4.4, `Arduino_RPClite`
  0.4.0 and `arduino:zephyr` 1.1.0. [upstream-versions.json](https://github.com/manchoz/arduino-router-rs/blob/45b7b74/.github/upstream-versions.json)
- Paired `.ino` sketches are uploaded with `arduino-cli compile --upload` (profiles `unoq`, `ventunoq`).
- Its interop doc says the MCU link is a UART (Serial1 / `/dev/ttyHS1`); that is now confirmed by Arduino primary
  sources (see `01` section 3). [docs/arduino-q-interop.md](https://github.com/manchoz/arduino-router-rs/blob/45b7b74/docs/arduino-q-interop.md)

**What it changes on the board:** nothing; it is a client library and depends on the stock services running.

**Reuse verdict:** the best starting point for Phase 3 Option A, and also a reference for a `no_std`-friendly codec.
It is 9 days old with 36 downloads and one maintainer: pin an exact version (`=0.1.4`) or vendor it (license
permits); read its source before trusting it. Its dependency list (which msgpack crate) was not confirmed.

## 6. Other projects found

| Project | What it is | License, activity | Status |
|---|---|---|---|
| [WeftOS/weftos-cogs](https://github.com/WeftOS/weftos-cogs) `mcu-bridge` | Rust client calling a sketch through the stock router; own msgpack code; `UnixStream` to `DEFAULT_SOCKET = "/run/arduino-router.sock"`; one connection per call. Comments claim "a call takes 1.5 to 5 ms" and a second router client is fine "(the MCU serialises)" | MIT, 0 stars, last push 2026-12-02 | (verified code; latency claim unverified) [router.rs](https://github.com/WeftOS/weftos-cogs/blob/main/src/cogs/mcu-bridge/src/router.rs). `/run/...` vs `/var/run/...`: on Debian `/var/run` is normally a symlink to `/run` (inference, not checked on the board) |
| WeftOS/weftos, peterblazejewicz/ventop-ai (VENTUNO Q, 2026-11-02), danireyss/Hypnos (`router-test`, 2026-09-27), darenhua/buddhua-prototype (2026-11-29) | Rust code referencing `arduino-router.sock` | 0 stars each | (verified existence only) [GitHub code search](https://github.com/search?q=arduino-router.sock+language%3Arust&type=code) |
| [DAGS-data/ARQClaw](https://github.com/DAGS-data/ARQClaw) | "Rust-based AI agent optimized for the Arduino UNO Q"; shells out to `arduino-cli` to compile and flash sketches, reads `tokio_serial`. Not MCU-side Rust | No license, 1 star, 11 commits 2026-04-21 to 04-23 | (verified) [src/hardware/mod.rs](https://github.com/DAGS-data/ARQClaw/blob/main/src/hardware/mod.rs) |
| [SWCBTCKid/Uno-Q-Flight-Sim](https://github.com/SWCBTCKid/Uno-Q-Flight-Sim) | JSBSim flight sim on the Linux side, built with Rust 1.90 + Zig + `cargo-zigbuild` from Windows, deployed over OpenSSH | GPL-2.0, 1 star, 1 commit 2026-10-27, v0.1.0-alpha.1 | (verified) README |
| [venkatmvr/unoq_food](https://github.com/venkatmvr/unoq_food) | Rust web server ported to the Linux side, hostapd/dnsmasq AP setup, `flash.sh` deploy over ssh | No license, 0 stars, 9 commits 2026-04-03/04 | (verified) |
| [RecursiveIntell/tiered-edge-ai](https://github.com/RecursiveIntell/tiered-edge-ai) | `no_std` Rust firmware for an **ESP32-S3**; the UNO Q side is Python. Not Rust on the UNO Q | | (verified) |
| crates.io searches ("unoq", "uno q", "arduino uno q", "qrb2210", "stm32u585", "dragonwing") | Only `unoq-starter-mpu` and `arduino-router` name the UNO Q; `stm32u5` is the generic PAC. AI-agent crates matching "uno q" (`zeroclawlabs`, `kumiho-construct`, `revka`) were not inspected | | (verified search results) [crates.io search](https://crates.io/search?q=unoq) |
| Forum "Rust support for Uno Q" (opened 2025-10-09) | Replies mostly recommend C++ or Python; the only Rust lead is the RPC framework post; a 2026-06-20 reply asks "whether anyone has had success" | | (verified) [forum 1408881](https://forum.arduino.cc/t/rust-support-for-uno-q/1408881) |

Other-language router clients exist (Dart `arduino_bridge`, Elixir `arduino_router_bridge_ex`); see `04-rpc-link.md`.

## Cross-project conclusions (inference)

- No project offers an MCU-side Rust implementation of Arduino's own RouterBridge/RPClite wire protocol over the
  stock UART. A Rust MCU firmware that interoperates with the stock `arduino-router` appears not to exist yet. This
  rests on the searches above and could have missed something.
- No project combines Embassy on the MCU with any MCU<->Linux link. unoq-rust has Embassy but no link; FeurJak's
  projects have a link but use Zephyr.
- The original plan's table credits the "Rust RPC framework" link to a forum topic and calls DragonWing-rs a
  "remote IoT" client. Both are FeurJak's work; the IoT client was deleted from DragonWing-rs a day after it was
  added.

## Open gaps

- No project's behaviour was verified on hardware; all "works" statements are author claims.
- Discovery covered GitHub repo and code search, crates.io and the Arduino forum only. GitLab, Codeberg, Reddit,
  Discord and blogs were not searched.
- The Hackster article on FeurJak's work could not be fetched (HTTP 403); its date and wording are unconfirmed.
- Why unoq-rust disables the router and which probe-rs fixes it needed; whether its `--probe` selector still works
  on probe-rs master.
- Whether `/dev/spidev0.0` (DragonWing) is the SPI3 link to the MCU, and whether Arduino's stack uses it.
- Which msgpack crate `arduino-router` (Rust) depends on; its source was not read.
- DragonWing's effective Zephyr revision; its SPI C driver (clock, mode, chip select) was not read.
- Whether the Arduino ADB device on this Mac (serial `<board-serial>`) is the UNO Q; no script here may run until the
  user approves adb use and the serial is confirmed.
