# Port the Linux side first, flash last

> **Board measurements, 2026-12-06:** the real board contradicts parts of this file. Kernel is `7.2.11-arduino1+` (Debian 13.8, image 20261109-806). MCU flash holds one Zephyr image from **0x08000000** (no separate loader at 0x08010000), with sketches at 0x080F0000 and 0x08100000. RDP 0, TZEN 0. See `backup/README.md` (from this folder: `../backup/README.md` for the report).

Migrate the Arduino UNO Q to Rust in this order: **the Linux side first, against Arduino's stock bridge, and the
STM32U585 last, after a rehearsed restore.** The original plan gets the board's central fact wrong. The two chips do
not talk over SPI. The stock Bridge is **MessagePack-RPC over a UART**: STM32 LPUART1 to Linux `/dev/ttyHS1`,
opened at **115200 baud** by a Go daemon, `arduino-router`. Rust programs reach it through the Unix socket
`/var/run/arduino-router.sock` ([arduino-router main.go](https://github.com/arduino/arduino-router/blob/main/main.go),
[10-imola.conf](https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/var/lib/arduino-router/config/10-imola.conf)).
A Rust daemon on Debian 13 can therefore replace Python today with App Lab untouched, using cargo-zigbuild on the
Mac, scp/ssh to the board and a published tokio client crate. The MCU side is a different kind of step. The Embassy
setup its author reports working (unoq-rust) erases Arduino's Zephyr sketch loader, which is exactly what Option A
talks to, and restoring that loader is documented inconsistently. So the plan's Phase 2 (MCU) and Phase 3 (link)
are coupled, and the choice between keeping the stock router (Option A) and a full Rust link (Option B) must come
before the first flash. The tooling also needs swaps. `cross` and Docker are not installed on this Mac, and the
community builds with cargo-zigbuild instead. Running probe-rs on the board works by its author's account, but
only with an unreleased probe-rs build. Of the four community projects the plan cites, one is a single-commit Nix
flake, two have been dormant since March 2026, and one advertised feature was deleted a day after it landed. No
step in this report was run on a board: every "works" below is a source's claim. Speed gains are unmeasured, and
the Linux-to-MCU link is capped by a ~11 KB/s UART whatever language either end uses.

## The stock bridge is a 115200-baud UART, and that reshapes Phase 3

The UNO Q pairs a **Qualcomm QRB2210** (4x Cortex-A53 at 2.0 GHz, Debian 13 "trixie" arm64) with an
**STM32U585** Cortex-M33 at 160 MHz with 2 MB flash. The MCU owns the classic UNO headers, Qwiic, CAN and the LED
matrix ([datasheet](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md),
[Debian guide](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/debian-guide/content.md)).
The two chips are wired with **both** a UART (LPUART1 with RTS/CTS) and an SPI bus (SPI3 plus an RDY line on PG13).
Arduino's MCU core selects only the UART for the router, with `arduino,router-serial = <&lpuart1>`
([ArduinoCore-zephyr overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay)).
The user manual warns that `/dev/ttyHS1` is "exclusively locked by the `arduino-router` service"
([user manual](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md)).

The only Rust code that uses SPI between the chips is FeurJak's own framework. It sends 512-byte frames with magic
`0xAA55` over `/dev/spidev0.0`, and its daemon runs alongside the stock router, not as a client of it
([arduino-libraries-rust-inactive- README](https://github.com/FeurJak/arduino-libraries-rust-inactive-/blob/4e58110/README.md)).
No stock component was found using SPI3 at runtime.

The baud rate is lightly contested. Three sources say **115200**: the router drop-in, the `Arduino_RouterBridge`
header ([bridge.h](https://github.com/arduino-libraries/Arduino_RouterBridge/blob/main/src/bridge.h)) and the
Bridge API doc. A comment added to the core's UNO Q overlay on 2026-12-02 describes a "router link at 1 Mbit/s",
but no code was found setting it ([ArduinoCore-zephyr overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay)).
Treat 115200 as shipped and check it on the board. At that rate the raw ceiling is about 11 KB/s. A secondary
source also reports a **256-byte message limit**
([mischianti.org](https://mischianti.org/arduino-uno-q-bridge-how-python-and-the-stm32-sketch-talk-call-notify-provide/)).
Camera frames and model outputs therefore have to stay on the Linux side, whatever language either end uses.

The wire protocol is plain msgpack-rpc: `[0,id,method,params]`, `[1,id,error,result]` and `[2,method,params]`.
Method names are claimed with `$/register`. Arduino's multilanguage tutorial explicitly invites "Rust, Node.js, or
Go" ([routerbridge-multilanguage tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/routerbridge-multilanguage/content.md)),
so the plan's Option A is sound, and better supported than the plan knew.

The `arduino-router` crate (v0.1.4, 2026-11-29) is the only published Rust crate for the stock router. It is a
tokio client with `ManagedClient` auto-reconnect that replays `$/register`, typed `provide()` handlers and a
`MonitorStream` for `mon/*` ([arduino-router-rs README](https://github.com/manchoz/arduino-router-rs/blob/45b7b74/README.md)).
Its CI checks it against arduino-router v0.11.0 and RPClite 0.4.0
([upstream-versions.json](https://github.com/manchoz/arduino-router-rs/blob/45b7b74/.github/upstream-versions.json)).
The crate also documents a cross-language trap that the plan's "one shared crate, so both chips agree" row misses:
**C++ RPClite rejects `f64` for `float` parameters**, so Rust must send `f32`. Because the crate is nine days old
with 36 downloads, pin `=0.1.4` or vendor it (MIT OR Apache-2.0).

The plan's community table needs the same scrutiny:

| Project | What the plan says | What the research found |
|---|---|---|
| unoq-rust | Embassy dev environment that deploys via probe-rs on the board | One commit, 0 stars, Nix flake for `x86_64-linux` only. It pins unreleased probe-rs `cba6fbe`, calls bare `adb`, flashes with `--chip-erase` and disables the router units ([flake.nix](https://github.com/localcc/unoq-rust/blob/51e6b7b/flake.nix)) |
| "Rust RPC framework" | Rust MCU-Linux SPI MessagePack-RPC | Zephyr + zephyr-lang-rust with C drivers. Deprecated after 6 days; its successor DragonWing-rs has been dormant since 2026-03-25 ([DragonWing-rs](https://github.com/FeurJak/DragonWing-rs)) |
| unoq-starter-mpu | Starter workspace with mpu and mcu crates | Only the MPU hello-world is published. The MCU half is bare `cortex-m-rt` + semihosting, and the README names rules and packages that do not exist ([Makefile](https://github.com/teenygrad/unoq-starter-rs/blob/b548276/Makefile)) |
| DragonWing-rs remote IoT | Rust IoT Companion App client | Added 2026-03-18, deleted 2026-03-19, absent from HEAD ([commit 01b10d6](https://github.com/FeurJak/DragonWing-rs/commit/01b10d6)) |
| *(missing)* `arduino-router` crate | not in the plan | The only published Rust crate for the stock router ([crates.io](https://crates.io/crates/arduino-router)) |

The full claim-by-claim audit is in `06-claims-vs-findings.md`. Of its 60 rows, 26 are correct, 21 partly
correct, 3 wrong and 10 cannot be verified.

## cargo-zigbuild puts Rust on Debian trixie without a container

The board runs Debian 13, whose `libc6` is **2.41**. That figure comes from the Debian archive and was not measured
on the board ([packages.debian.org](https://packages.debian.org/trixie/libc6)). Any binary linked against glibc
2.41 or older will load.

The plan's `cross` + Docker route has three problems on this Mac. First, `cross`'s crates.io release is
**0.2.5 from February 2023** ([crates.io](https://crates.io/api/v1/crates?ids[]=cross)). Second, its Apple Silicon
host-support issue #751 is still open, so its images may run as emulated amd64; current arm64 image availability is
unverified ([cross #751](https://github.com/cross-rs/cross/issues/751)). Third, no container runtime is installed
here.

**cargo-zigbuild** (0.24.1, November 2026) needs only zig, and it pins glibc with a suffix on the target triple
([cargo-zigbuild README](https://github.com/rust-cross/cargo-zigbuild)). It is what FeurJak's projects and an
independent UNO Q flight-sim port use
([DragonWing-rs Makefile](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/Makefile),
[Uno-Q-Flight-Sim](https://github.com/SWCBTCKid/Uno-Q-Flight-Sim)).

The `.2.28` pin below is conservative on purpose. Zig 0.12-0.14 defaults to it, and cargo-zigbuild gives no warning
for a suffix it does not support. These commands are untested, and the installs need approval.

```sh
rustup target add aarch64-unknown-linux-gnu          # rustc 1.100.1 is already installed
brew install zig                                      # or: pip3 install ziglang
cargo install --locked cargo-zigbuild
cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.28
scp target/aarch64-unknown-linux-gnu/release/hello arduino@<boardname>.local:/tmp/
ssh arduino@<boardname>.local /tmp/hello
```

`aarch64-unknown-linux-musl` (musl 1.2.5) gives a static binary that ignores the board's libc. It is the wrong
choice if you will `dlopen` glibc-only vendor libraries such as ONNX Runtime prebuilts
([rustc platform support](https://doc.rust-lang.org/rustc/platform-support.html)).

zigbuild has rough edges with C. Bindgen crates may need clang 18+ under Zig 0.15+, and `zig cc` uses `-nostdinc`,
so C-heavy dependencies (`ort`, `v4l`'s bindgen path, OpenSSL) need extra flags. Prefer pure-Rust crates instead:
`rustls`, and **`tract` 0.23.11** for CPU inference. Qualcomm's QRB2210 page says models run on "GPU and CPU" and
names no NPU, so QNN/HTP acceleration on this chip is unverified
([Qualcomm QRB2210](https://www.qualcomm.com/internet-of-things/products/q2-series/qrb2210)). For a web API, use
**axum 0.8.9**: it shares the tokio runtime the router client already needs.

SSH is available only after App Lab's first setup, or after `arduino-app-cli system network-mode enable`
([SSH tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/ssh/ssh.md)).
The board also runs adbd over USB-C, and Arduino's own upload tool uses adb as its transport
([remoteocd adb.go](https://github.com/arduino/remoteocd/blob/main/board/adb.go)). This Mac has a hard constraint
here. Its project rules list an Arduino ADB device as never to be addressed, and it is not yet confirmed that this
device is the UNO Q. Every community script also calls bare `adb` with no `-s`. **ssh/scp is therefore the default
transport.** Any adb command needs explicit approval of the serial and must carry `-s <serial>`. That includes
uploading the C++ test sketch Phase 2 needs. The non-adb routes are `arduino-cli` run on the board itself (the
Zephyr docs show it there for `burn-bootloader`) and remoteocd's ssh mode
([remoteocd README](https://github.com/arduino/remoteocd/blob/main/README.md)). Neither has been tried for this
project.

The Rust service should run as an ordinary host systemd unit, outside App Lab. App Lab apps require
`python/main.py`, and their containers see host devices only through explicit `devices:` entries
([about-apps](https://github.com/arduino/docs-content/blob/main/content/software/app-lab/4.apps/1.about-apps/about-apps.md),
[forum: custom bricks](https://forum.arduino.cc/t/uno-q-exploring-custom-bricks-and-app-lab-service-containers/1442898)).

A suitable unit runs as `User=arduino`, is ordered `After=` and `Wants=arduino-router.service`, uses
`Restart=on-failure`, and sets `ARDUINO_ROUTER_SOCKET` explicitly. Prefix its method names (`rust/...`), because
a second `$/register` of a name another client owns fails with "route already exists"
([arduino-router README](https://github.com/arduino/arduino-router)). Whether a non-root service may open the socket
is unknown until someone runs `ls -l` on it.

For release builds, set `lto = "fat"`, `codegen-units = 1` and `strip = "symbols"`
([Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)). Keep `panic = "unwind"` so tokio's
`JoinError` isolation survives.

## Flashing Embassy erases the Arduino loader, so the MCU goes last

The plan's MCU toolchain is right in outline: target `thumbv8m.main-none-eabihf`, framework Embassy. The dependency
set its author reports working is unoq-rust's
([unoq-rust Cargo.toml](https://github.com/localcc/unoq-rust/blob/51e6b7b/Cargo.toml)). It pairs
`embassy-stm32` **0.6.0** (features `stm32u585ai`, `rt`, `memory-x`, `time-driver-any`, `exti`, `unstable-pac` and
`defmt`) with `embassy-executor` 0.10.0 and `embassy-time` 0.5.1 (`tick-hz-32_768`), and it blinks the RGB LED on
PH10/PH11/PH12.

Three gaps matter for real firmware. First, several U5 fixes exist only on Embassy `main`, not in 0.6.0: the ADC
clock and `ADC12_COMMON` address, the ICACHE driver, and the LPTIM time-driver waits. Avoid the U5 ADC on 0.6.0
until it is tested ([embassy-stm32 CHANGELOG](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/CHANGELOG.md)).
Second, the U5 examples contain no USART/LPUART demo, and LPUART1 is exactly the peripheral the link needs
([examples/stm32u5](https://github.com/embassy-rs/embassy/tree/main/examples/stm32u5)). Third, Embassy has no U5
SMPS switch, and sources disagree on whether the fitted part is the SMPS "Q" variant: the schematic says
`STM32U585AII6TR`, Zephyr says `aiixq` and Arduino's `boards.txt` says `zitxq`
([schematic](https://docs.arduino.cc/resources/schematics/ABX00162-schematics.pdf),
[boards.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/boards.txt)).

For clocks, Zephyr's board file runs the chip at 160 MHz from PLL1. The board carries a 16 MHz HSE and a 32.768 kHz
LSE ([Zephyr dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi)).

The plan is right that the STM32's SWD pins reach no header. The schematic routes SWDIO and SWCLK through a
TXS0104E level shifter to QRB2210 **gpiochip1 lines 25 and 26**, with NRST on 38 and BOOT0 on 37
([schematic](https://docs.arduino.cc/resources/schematics/ABX00162-schematics.pdf)). Line 37 is the line the
router's drop-in pulls low before it starts ([10-imola.conf](https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/var/lib/arduino-router/config/10-imola.conf)).
Sources describe two ways to flash through those lines.

### Route 1: probe-rs on the board

probe-rs 0.32.0 shipped a `linuxgpiod` bit-bang driver, and its README example selector,
`0:0:gpiochip1,swclk=26,swdio=25,srst=38`, is the UNO Q pin map
([probe-rs-linux README](https://github.com/probe-rs/probe-rs/blob/master/probe-rs-linux/README.md)).

unoq-rust runs `probe-rs serve` as root on `127.0.0.1:3000` with the fixed token `arduino`, forwards that port to
the laptop, and flashes with `probe-rs run --chip-erase --chip STM32U585AI --host ws://127.0.0.1:3000`. It pins **unreleased commit `cba6fbe`** "until a new release ... containing the fixes comes out", without naming the
fixes ([unoq-rust flake.nix](https://github.com/localcc/unoq-rust/blob/51e6b7b/flake.nix)). Master has since
reworked the probe selector into an enum
([probe-rs commits](https://github.com/probe-rs/probe-rs/commits/master/probe-rs-linux/src/linuxgpiod)). So the
only build any source used is that exact pin. Neither stock 0.32.0 nor latest master is confirmed on the UNO Q.

For probe-rs over ssh instead of `adb forward`, `ssh -L 3000:127.0.0.1:3000` should work. That is an inference no
project has tested.

### Route 2: the board's stock OpenOCD

This needs no install. Arduino's `remoteocd` already runs `/opt/openocd/bin/openocd -f openocd_gpiod.cfg` on the
board ([remoteocd flash.go](https://github.com/arduino/remoteocd/blob/main/flash.go)), and FeurJak's Makefile
flashes Zephyr-Rust ELFs the same way. The ssh equivalent below is constructed from those sources and untested:

```sh
scp target/thumbv8m.main-none-eabihf/release/fw arduino@<boardname>.local:/tmp/fw.elf
ssh -t arduino@<boardname>.local 'sudo systemctl stop arduino-router && \
  /opt/openocd/bin/openocd -s /opt/openocd -s /opt/openocd/share/openocd/scripts \
  -f openocd_gpiod.cfg -c "init; reset halt; program /tmp/fw.elf verify reset; shutdown"'
```

Arduino's own config adds `reset_config srst_only srst_nogate srst_push_pull connect_assert_srst` before `init`,
and that may be required ([flash_sketch.cfg](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/flash_sketch.cfg)).

### Both routes wipe the stock layout

Arduino's flash map puts the Zephyr **loader** at 0x08010000, a boot animation at 0x080D0000, the LLEXT **sketch at
0x08100000** and storage at 0x081C0000. What lives below 0x08010000 is unknown, because the overlay never redefines
`boot_partition@0` ([overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay)).
An Embassy image linked at 0x08000000 with `memory-x` and flashed with `--chip-erase` wipes all of it.

The documented restore is `arduino-cli burn-bootloader -b arduino:zephyr:unoq -P jlink`, run on the board
([Zephyr board docs](https://docs.zephyrproject.org/latest/boards/arduino/uno_q/doc/index.html)). An Arduino staff
member gave `--programmer openocd` instead. In that same forum thread the restore failed with "verify failed in bank
at 0x08000000", on a board that may have had an unrelated fault
([forum 1451347](https://forum.arduino.cc/t/uno-q-4gb-applab-upload-fails-with-cannot-open-linuxgpiod-chip-1-for-swdio/1451347)).

One more untested inference: Arduino's upload script rewrites the loader ELF whenever it fails to verify. An App
Lab sketch upload after a Rust flash would then likely restore the loader and overwrite the Rust firmware in the
same step. That is either a convenient restore path or an accident waiting to happen.

It also limits the plan's "gradual migration, keep App Lab running". Gradual works on the Linux side only: the MCU
holds one image, so App Lab sketches and Rust firmware cannot run side by side.

### The link and the gap nobody has filled

A shared `no_std` crate is feasible with **`rmp` 0.8.15 and `default-features = false`**, which gives zero-copy
decoding with no allocator ([rmp Cargo.toml](https://docs.rs/crate/rmp/latest/source/Cargo.toml.orig)).
`rmp-serde` 1.3.1 imports `std` and cannot run on the MCU
([rmp-serde lib.rs](https://github.com/3Hren/msgpack-rust/blob/master/rmp-serde/src/lib.rs)).

Zephyr with zephyr-lang-rust, FeurJak's route, is the alternative MCU base. It is maintained, but it calls itself
"rather minimalistic", and no source shows it tested on the STM32U5
([zephyr-lang-rust](https://github.com/zephyrproject-rtos/zephyr-lang-rust)).

The most useful gap in the ecosystem sits between the plan's Options A and B. No project has written **Embassy
firmware that speaks RouterBridge/RPClite over LPUART1**. Such firmware would let a Rust MCU sit behind the
unmodified Go router and keep App Lab's Python apps working.

## Seven gated phases replace the original four

The revised order puts every irreversible step behind a decision and a rehearsal. Phases 0, 1 and 3 change nothing
outside user files. Phase 2 adds a service and replaces the current App Lab sketch, which App Lab can upload again.
Phase 4 is the first step that touches the loader.

| Phase | Goal and milestone | Toolchain and key commands | Main risks | Gated by |
|---|---|---|---|---|
| **0. Decide and survey** | Answer `07-open-questions.md`. Read board facts over ssh: `ldd --version`, `uname -r`, `systemctl cat arduino-router`, `ls -l /var/run/arduino-router.sock`, `find /opt/openocd -name openocd_gpiod.cfg`, `gpioinfo -c 1`, `free -h`, `findmnt /tmp`. | ssh only, no installs | Board not yet reachable over ssh (needs App Lab first setup or approved adb) | User decisions in 07 |
| **1. Linux hello world** | A zigbuild binary runs on the board | `rustup target add aarch64-unknown-linux-gnu`; `brew install zig`; `cargo install --locked cargo-zigbuild`; `cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.28`; scp/ssh | zig/bindgen friction; `/tmp` mounted `noexec` | Install approval; measured glibc ≥ pin |
| **2. Rust client on the stock bridge (Option A)** | A Rust systemd service calls a method `provide`d by a stock C++ sketch and serves an axum API. If a Python app exists, port it and record its timings as the baseline. | `arduino-router = "=0.1.4"` (or `tokio` + `rmpv`); host unit `User=arduino`, `Restart=on-failure`; namespaced methods; upload the sketch with on-board `arduino-cli` or remoteocd over ssh (untested), or adb only if approved | Crate immaturity; socket permissions; 256-byte limit; `f32` vs `f64` | Phase 1 |
| **3. Shared protocol crate** | `no_std` message types plus encode/decode, with host unit tests and round-trip tests against traces captured in Phase 2 | `rmp` (`default-features = false`), `heapless` 0.9; `cargo test` on the Mac | Matching RPClite's exact encodings | Phase 2 traces |
| **4. Restore rehearsal, then Embassy blinky** | First prove the restore: dump the stock flash (if approved), flash something, run `burn-bootloader`, re-enable the units. Then blink PH10-12 from Embassy. | `rustup target add thumbv8m.main-none-eabihf`; embassy-stm32 0.6.0 `stm32u585ai`; stock OpenOCD over ssh, or probe-rs built at `cba6fbe` and cross-built for aarch64 | Loader erase; restore failure; unknown TZEN/RDP; GPIO contention with the router; SMPS vs LDO setup | A/B decision, App Lab decision, restore rehearsal; flash, option-byte and OpenOCD-config facts |
| **5. The link** | Linux sends a command; the STM32 acts and replies with sensor data. Three variants: A-prime (Embassy speaks RouterBridge over LPUART1 behind the stock router); B-UART (a Rust daemon owns `/dev/ttyHS1`); B-SPI (SPI3 + RDY via spidev, using FeurJak's framing as reference). | Embassy `BufferedUart` on LPUART1 (PG7/PG8, RTS/CTS); Linux `tokio-serial` or `spidev`; `gpiocdev` for lines 37/38 if Rust owns reset | No U5 UART example; router start/stop pulses NRST; baud uncertainty | A/B decision; measured baud, GPIO lines, spidev nodes |
| **6. Harden and measure** | Timeouts, reconnect with re-register, release profile, perf numbers against the Phase 2 baseline | `lto="fat"`, `codegen-units=1`, `strip="symbols"`; Debian `linux-perf` 6.12 on a kernel reported as 6.16 (not measured); `samply` or flamegraph | perf/kernel mismatch; PMU availability | Phases 2 and 5 |

A full takeover would follow the unit sequence below. It is inferred from the shipped packaging and was never run,
so treat it as **unverified**:

```sh
arduino-app-cli app stop <running-app>
sudo systemctl disable --now arduino-app-cli arduino-router-serial.path arduino-router-serial.service arduino-router
# restore:
sudo systemctl enable --now arduino-router arduino-router-serial.service arduino-router-serial.path arduino-app-cli
```

`arduino-app-cli` must stop first, because it `Wants=` the router and both units are `Restart=always`
([arduino-app-cli debian](https://github.com/arduino/arduino-app-cli/tree/main/debian/arduino-app-cli),
[arduino-router debian](https://github.com/arduino/arduino-router/tree/main/debian/arduino-router)). Stopping the
router also pulses MCU NRST through its `ExecStopPost` lines, so any Rust daemon that takes over `/dev/ttyHS1`
starts against a freshly reset MCU.

The questions that still block phases are of two kinds. The **decisions** are Option A or B (and UART or SPI3
within B), whether App Lab must survive, whether a baseline app exists, whether this Mac may address the Arduino
ADB device, which RAM SKU the board is, zigbuild or a container runtime, and probe-rs built from source or the
stock OpenOCD. The **board facts to measure** are the real glibc and kernel versions, the flash contents below
0x08010000, the TZEN and RDP option bytes, whether the MCU is the SMPS part, the Debian `openocd_gpiod.cfg` and the
live router baud. `07-open-questions.md` lists each one with what it blocks.

## Conclusion

The research turns a language migration into a boundary decision: the language matters less than which side of the
Go router Rust lives on. Everything above the router socket can move to Rust now, reversibly, with published
crates. Everything below it means replacing Arduino's loader on a chip whose restore path has one recorded failure
and no agreed command. The plan's safety and speed arguments are plausible but unmeasured. The most likely
measurable win is narrower: replacing Python on four A53 cores, not a Rust MCU, which gains little raw speed over
Zephyr C++ across a ~11 KB/s link.

The highest-leverage piece of new work is not in the plan at all. It is an Embassy implementation of
RouterBridge/RPClite over LPUART1, which would let the stock router, App Lab's Python apps and a Rust MCU run
together. Until it exists, "full Rust" and "App Lab still works" exclude each other, and that trade-off belongs in
front of the user before any `--chip-erase` runs.
