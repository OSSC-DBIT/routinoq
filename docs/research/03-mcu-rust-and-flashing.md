# 03: Phase 2 guide: Rust on the STM32U585 and flashing it from the board

> **Board measurements, 2026-12-06:** the real board contradicts parts of this file. Kernel is `7.2.11-arduino1+` (Debian 13.8, image 20261109-806). MCU flash holds one Zephyr image from **0x08000000** (no separate loader at 0x08010000), with sketches at 0x080F0000 and 0x08100000. RDP 0, TZEN 0. See `backup/README.md` (from this folder: `../backup/README.md` for the report).

**Summary.** Build for `thumbv8m.main-none-eabihf` with Embassy (`embassy-stm32` 0.6.0, feature `stm32u585ai`), the
set used by the only public working example (unoq-rust). Flash through the QRB2210: probe-rs 0.32.0 has a `linuxgpiod`
SWD driver, so `probe-rs serve` can run on the board and the Mac drives it remotely; the board's own OpenOCD also
works. Either way the Arduino loader is overwritten, and restoring it with `arduino-cli burn-bootloader` is documented
but not guaranteed. Several U5 fixes are only on embassy `main`, and unoq-rust pins an unreleased probe-rs commit.

Research date 2026-12-06. Nothing was built, flashed or measured. Versions come from crates.io and the repos on that
date.

Tags: **(verified)** primary source; **(verified, main only)** read on a `main`/`master` branch, not in the latest
release; **(contradicted)**; **(unverified)**; **(inference)**; **(untested)** for constructed commands.

## Safety rules for Phase 2

- Flashing the MCU **erases Arduino's loader** (section 6). Do it only on a board where App Lab sketch uploads can be
  lost, and test the restore path once first.
- Every `adb` command must pass `-s <serial>`. This Mac's Conduit rules list an Arduino ADB device (serial
  `<board-serial>`) as do-not-touch, and it is not confirmed to be the UNO Q. **No adb use without the user's explicit
  approval.** Until then, use ssh (`ssh -L` port forwards replace `adb forward`; see sections 3 and 4).
- Upstream docs and every community script use bare `adb`; rewrite to `adb -s <serial>` before use.
- Never interpolate untrusted strings into shell commands (on the Mac or in `ssh` command strings).

## 1. Target, part number, FPU, TrustZone

| Item | Value | Status and source |
|---|---|---|
| Rust target | `thumbv8m.main-none-eabihf` | (verified) unoq-rust [.cargo/config.toml](https://github.com/localcc/unoq-rust/blob/main/.cargo/config.toml); Embassy U5 examples [.cargo/config.toml](https://github.com/embassy-rs/embassy/blob/main/examples/stm32u5/.cargo/config.toml) |
| Core model in probe-rs | `armv8m` | (verified) [probe-rs STM32U5_Series.yaml](https://github.com/probe-rs/probe-rs/blob/master/probe-rs/targets/STM32U5_Series.yaml) |
| Chip name for probe-rs | `STM32U585AI` (variants `STM32U585AIIx`, `STM32U585AIIxQ`) | (verified) same |
| Embassy chip feature | `stm32u585ai` (siblings ci, oi, qi, ri, vi, zi) | (verified) [embassy-stm32 v0.6.0 Cargo.toml](https://github.com/embassy-rs/embassy/blob/embassy-stm32-v0.6.0/embassy-stm32/Cargo.toml) |
| Flash | 2 MB: BANK_1 0x08000000-0x08100000, BANK_2 0x08100000-0x08200000; OTP 0x0BFA0000 | (verified) [probe-rs STM32U5_Series.yaml](https://github.com/probe-rs/probe-rs/blob/master/probe-rs/targets/STM32U5_Series.yaml) |
| SRAM | 768 KiB contiguous at 0x20000000-0x200C0000 per probe-rs; datasheet says 786 kB | (contradicted) see `01` section 1 |

- **Part number (contradicted).** Schematic: `STM32U585AII6TR` (UFBGA169, no `Q`). Zephyr: `stm32u585aiixq` pinctrl
  and J-Link `STM32U585AI`. ArduinoCore-zephyr `boards.txt`: `stm32u585zitxq` (LQFP144 naming). Details in `01`
  section 1. Use `stm32u585ai` / `STM32U585AI`, as unoq-rust and Zephyr do; memory sizes are identical across
  STM32U585xI variants, so flash/RAM config is unaffected (inference).
- **FPU.** `eabihf` is what Embassy's U5 examples use; the Cortex-M33 in the U585 has an FPU (inference; no ST
  datasheet was read to confirm the FPU type).
- **Toolchain.** unoq-rust uses Rust nightly (`rust-bin.nightly.latest`), edition 2024, but nothing in its
  Cargo.toml obviously needs nightly (verified) [flake.nix](https://github.com/localcc/unoq-rust/blob/main/flake.nix).
  Start on stable 1.100.1 (already on this Mac via rustup) and switch only if a build fails (inference).
  ```sh
  rustup target add thumbv8m.main-none-eabihf   # not yet installed on this Mac
  ```
- **TrustZone.** "TrustZone is disabled by default and enabled by setting the TZEN option bit"; clearing TZEN later
  needs an RDP regression. (unverified, ST app-note snippet) [ST AN5347](https://st.com/resource/en/application_note/an5347-introduction-to-arm-trustzone-features-on-stm32l5-stm32u5-and-stm32u3-mcus-stmicroelectronics.pdf), [ST community](https://community.st.com/t5/stm32-mcus/how-to-disable-trustzone-on-stm32u5-series/ta-p/49793).
  `embassy-stm32` 0.6.0 has a `trustzone-secure` feature ("Use secure registers when TrustZone is enabled") (verified)
  [v0.6.0 Cargo.toml](https://github.com/embassy-rs/embassy/blob/embassy-stm32-v0.6.0/embassy-stm32/Cargo.toml);
  on `main` it maps to `cortex-m/secure-mode` (verified, main only) [main Cargo.toml](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/Cargo.toml).
  probe-rs has flash algorithms for both aliases, `stm32u59x_4m_0800` (non-secure) and `stm32u59x_4m_0c00` (secure).
  (verified) [probe-rs STM32U5_Series.yaml](https://github.com/probe-rs/probe-rs/blob/master/probe-rs/targets/STM32U5_Series.yaml)
- **Recommendation (inference):** unoq-rust works without `trustzone-secure` and links at 0x08000000; Zephyr offers
  only the `arduino_uno_q/stm32u585xx` target (no `/ns`) and its layout comment assumes TZEN=0. Together these
  strongly suggest TZEN=0 on shipped boards. Do not enable `trustzone-secure`; read the option bytes once
  with the probe tool before changing anything (the exact command was not researched).

## 2. Embassy setup

### Versions (crates.io, 2026-12-06)

| Crate | Latest | unoq-rust uses | Features in unoq-rust |
|---|---|---|---|
| embassy-stm32 | 0.6.0 (published 2026-03-20; CHANGELOG dates it 2026-03-10) | 0.6.0 | `defmt`, `rt`, `unstable-pac`, `stm32u585ai`, `time-driver-any`, `memory-x`, `exti` |
| embassy-executor | 0.10.0 | 0.10.0 | `defmt`, `platform-cortex-m`, `executor-thread` |
| embassy-time | 0.5.1 | 0.5.1 | `defmt`, `defmt-timestamp-uptime`, `tick-hz-32_768` |
| embassy-sync | | 0.8.0 | |
| defmt | 1.2.0 (2026-10-15) | 1.0.1 | |
| defmt-rtt | | 1.0.0 | |
| cortex-m | | 0.7.6 | `inline-asm`, `critical-section-single-core` |
| cortex-m-rt | | 0.7.0 | `set-vtor` |
| panic-probe | | 1.0.0 | `print-defmt` |
| heapless | 0.9.4 (2026-11-18) | 0.9 (`default-features = false`) | |
| static_cell | | 2 | |

(verified) crates.io: [embassy-stm32](https://crates.io/crates/embassy-stm32), [embassy-executor](https://crates.io/crates/embassy-executor),
[embassy-time](https://crates.io/crates/embassy-time), [defmt](https://crates.io/crates/defmt), [heapless](https://crates.io/crates/heapless);
unoq-rust [Cargo.toml](https://github.com/localcc/unoq-rust/blob/main/Cargo.toml) (release profile `debug = 2`).
Embassy's own U5 examples use the same embassy versions plus embassy-usb 0.6.0 (verified)
[examples/stm32u5/Cargo.toml](https://github.com/embassy-rs/embassy/blob/main/examples/stm32u5/Cargo.toml).

Starting `Cargo.toml` fragment (copied from unoq-rust's set; untested on this repo):

```toml
[dependencies]
embassy-stm32 = { version = "0.6.0", features = ["defmt", "rt", "unstable-pac", "stm32u585ai", "time-driver-any", "memory-x", "exti"] }
embassy-executor = { version = "0.10.0", features = ["defmt", "platform-cortex-m", "executor-thread"] }
embassy-time = { version = "0.5.1", features = ["defmt", "defmt-timestamp-uptime", "tick-hz-32_768"] }
embassy-sync = "0.8.0"
defmt = "1.0.1"
defmt-rtt = "1.0.0"
cortex-m = { version = "0.7.6", features = ["inline-asm", "critical-section-single-core"] }
cortex-m-rt = { version = "0.7.0", features = ["set-vtor"] }
panic-probe = { version = "1.0.0", features = ["print-defmt"] }
heapless = { version = "0.9", default-features = false }
static_cell = "2"
```

### Linking and memory.x

- unoq-rust's `build.rs` emits `--nmagic`, `-Tlink.x`, `-Tdefmt.x`; it has **no hand-written `memory.x`** (the
  `memory-x` feature generates one). (verified) [build.rs](https://github.com/localcc/unoq-rust/blob/main/build.rs), [repo tree](https://github.com/localcc/unoq-rust)
- `memory-x` should generate FLASH 2M at 0x08000000 and RAM at 0x20000000 (inference; the exact generated RAM
  length was not read). That image overwrites the whole Arduino layout (section 6).
- If you need to keep part of flash (for example the `storage_partition` at 0x081C0000), drop `memory-x` and write
  `memory.x` by hand (inference; untested):
  ```
  MEMORY
  {
    FLASH : ORIGIN = 0x08000000, LENGTH = 1792K   /* stop before 0x081C0000 storage */
    RAM   : ORIGIN = 0x20000000, LENGTH = 768K
  }
  ```
- Linking Rust at 0x08100000 as an Arduino "sketch" is unlikely to work: sketches are LLEXT ELFs or prelinked
  `bin-zsk.bin` images produced by `zephyr-sketch-tool`/`imgtool` for the Zephyr loader, and no source shows a
  bare-metal image in that slot (inference). [ACZ boards.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/boards.txt), [flash_sketch.cfg](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/flash_sketch.cfg)

### Minimal program shape

unoq-rust's `main.rs` (verified, [src/main.rs](https://github.com/localcc/unoq-rust/blob/main/src/main.rs)):
`#[embassy_executor::main] async fn main(_spawner: Spawner)`, `embassy_stm32::init(Default::default())`,
`Output::new(p.PH10 / PH11 / PH12, ...)` for the RGB LED (active-low per Zephyr DTS), `Timer::after_millis(200)`.
That is the Phase 2 "blink" milestone.

### Clocks

- 0.6.0 U5 RCC default: `msis: Some(Msirange::RANGE_4MHZ)`, `sys: Sysclk::MSIS`, `voltage_range: VoltageScale::RANGE1`,
  i.e. the chip runs at **4 MHz** unless configured. (verified) [v0.6.0 rcc/u5.rs](https://github.com/embassy-rs/embassy/blob/embassy-stm32-v0.6.0/embassy-stm32/src/rcc/u5.rs)
- `rcc::Config` fields: `msis`, `msik`, `hsi`, `hse`, `hsi48`, `pll1..3`, `sys`, `ahb_pre`, `apb1..3_pre`,
  `voltage_range`, `ls`, `mux`, `auto_calibration`. Max HCLK: Range1 160 MHz, Range2 110, Range3 55, Range4 25. HSE
  at most 50 MHz. EPOD booster handled. **Enum casing differs**: 0.6.0 `RANGE_4MHZ`/`MSIS`/`RANGE1`, main
  `Range4mhz`/`Msis`/`Range1`. (verified, main only) [main rcc/u5.rs](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/src/rcc/u5.rs)
- UNO Q board clocks (Zephyr DTS): HSE 16 MHz, LSE 32.768 kHz, HSI48 on; MSIS range 4 with `msi-pll-mode`
  (locked to LSE); PLL1 from MSIS with M=1 N=80 Q=2 R=2; 160 MHz with all prescalers 1; system timer LPTIM1.
  (verified) [Zephyr arduino_uno_q-common.dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi)
- Embassy's U5 USB example reaches 160 MHz with `hsi = true`, `pll1 = Pll { source: Hsi /*16 MHz*/, prediv: Div1,
  mul: Mul10, divr: Some(Div1) }`, `sys = Pll1R`, `voltage_range = Range1`, `hsi48 = Some(Hsi48Config { sync_from_usb:
  true })`, `mux.iclksel = Hsi48`. (verified) [usb_serial.rs](https://github.com/embassy-rs/embassy/blob/main/examples/stm32u5/src/bin/usb_serial.rs)
- **160 MHz recipe for the UNO Q (inference, not hardware-tested):** either mirror the HSI example above, or use the
  board's 16 MHz HSE: `hse = Some(Hse { freq: 16 MHz, mode: Oscillator })`, `pll1 = Pll { source: Hse, prediv: Div1,
  mul: Mul10, divr: Some(Div1) }`, `sys = Pll1R`, `voltage_range = Range1`. Use 0.6.0 enum spellings on crates.io.
- **SMPS.** `Config::enable_smps` ("Supply Vcore from the SMPS instead of the LDO") is `#[cfg(stm32wba)]` only;
  there is no U5 SMPS switch even on main. (verified, main) [lib.rs](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/src/lib.rs).
  Embassy therefore stays on the LDO. Whether the fitted part even has the SMPS (`Q` suffix) is unresolved (`01`
  section 1), and whether Zephyr enables it was not checked. Expect possibly higher run current than stock; not a
  correctness issue (inference).

### Peripherals the UNO Q needs

| Peripheral | Pins | Role | Embassy status |
|---|---|---|---|
| LPUART1 | TX PG7, RX PG8, RTS PG6, CTS PG5 | Stock router link to Linux (`/dev/ttyHS1`). Baud **(contradicted)**: 115200 shipped per router drop-in, Bridge library and docs; a 2026-12-02 core comment says 1 Mbit/s. See `01` section 3 | `src/usart/mod.rs` and `buffered.rs` exist in 0.6.0, but there is **no U5 usart/lpuart example** (verified) [v0.6.0 src](https://github.com/embassy-rs/embassy/tree/embassy-stm32-v0.6.0/embassy-stm32/src), [examples/stm32u5](https://github.com/embassy-rs/embassy/tree/main/examples/stm32u5) |
| SPI3 | SCK PG9, MISO PG10, MOSI PB5, NSS PG12; RDY PG13 | Stock core configures it as SPI **slave**; Linux side is master | `src/spi/mod.rs` exists; SPI **slave** mode on U5 was not researched (gap) |
| USART1 | PB6/PB7 (D1/D0) | Zephyr console | as LPUART1 |
| USART3 | PB10/PB11 | other serial | as above |
| GPDMA | | DMA for UART/SPI | `src/dma/gpdma/mod.rs` exists in 0.6.0 |
| ADC4, USB OTG | | | `src/adc/adc4.rs`, `src/usb/otg.rs` exist in 0.6.0 |

Wiring: (verified) [Zephyr dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi), [ACZ overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay).
Embassy's U5 example bins: adc, can/fd_can, dac/dac_dma, flash, hspi_memory_mapped, i2c, ltdc, pdm, rng, spi,
spi_dma, tsc, usb_serial, usb_hs_serial, boot. (verified) Any of the 160 MHz clock
setups below should give LPUART1 an exact kernel clock for 1 Mbit/s if that rate is ever used (inference).

### U5 gotchas: released (0.6.0) vs embassy `main`

On `main` only (the CHANGELOG "Unreleased" section above `## 0.6.0 - 2026-03-10`), (verified, main only)
[embassy-stm32 CHANGELOG](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/CHANGELOG.md):

- "H5/L5/U5 ran the ADC above its maximum clock; U5 `ADC12_COMMON` was at the wrong address".
- `VrefInt::calibrated_value()` panicked in debug builds on U5.
- OTG_HS on U5 sets PHY disconnect and squelch thresholds to RM0456 values.
- Caches, including the U5 ICACHE, are flushed after flash program/erase.
- LPTIM time-driver fixes on U5 (CMPOK/DIEROK waits); `init` no longer changes `config.rcc`, so LSE must be set with
  `peripherals_clocked: true` (**breaking**).
- Chips with option-byte-selectable bank mode (U5 included) **require the `single-bank` or `dual-bank` feature**
  (**breaking** on the next release).
- AES and PKA drivers enabled on U5; `Config::enable_io_compensation`; low-power after Stop restores only what Stop
  turned off.
- The ICACHE driver (`icache.rs`, "Supported on STM32U5, U3, WBA, H5, L5 and N6", `enable_global()`) exists on main
  only; the file is 404 at tag `embassy-stm32-v0.6.0`. [icache.rs](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/src/icache.rs)

Already released (verified): MSI auto-calibration for U5 (0.3.0, #4313); "Source system clock from MSIS before
(de)configuring PLLs on STM32U5" (0.5.0); COMP driver for U5 (0.6.0). 0.6.0 features include `dual-bank`,
`single-bank`, `low-power = ["time","chrono"]`, `exti`, `memory-x`, `time-driver-any`, `trustzone-secure`.
[v0.6.0 Cargo.toml](https://github.com/embassy-rs/embassy/blob/embassy-stm32-v0.6.0/embassy-stm32/Cargo.toml)

**Recommendation (inference):** stay on crates.io 0.6.0 for the blink and UART milestones. Do not rely on the U5
ADC in 0.6.0 without testing. Enable the ICACHE yourself through the PAC (`unstable-pac`) if flash execution speed
matters. Move to a git dependency on `main` only when a needed fix lands there, and then add `dual-bank` (the UNO Q
uses both 1 MB banks) and adapt to the LPTIM/LSE and enum changes. Pin the git `rev`.

## 3. probe-rs on the board (`linuxgpiod`)

- **Version.** probe-rs-tools latest is **0.32.0** (GitHub release 2026-07-22; earlier v0.31.0 2026-01-17, v0.30.0
  2025-10-31). (verified) [crates.io probe-rs-tools](https://crates.io/crates/probe-rs-tools), [releases](https://github.com/probe-rs/probe-rs/releases)
- **Linux GPIO probe.** The 0.32.0 changelog: "Added `probe-rs-linux` plugin crate with two SWD probe drivers:
  `linuxgpiod` (GPIO bit-bang) and `linuxspidevswd` (spidev with PICO/POCI tied through a resistor). (#3986)". Same
  release: remote/serve over Unix sockets, RTT down-channel input in `run`/`attach`, `--rtt-scan-memory` replaced by
  `--scan-region`. (verified) [CHANGELOG](https://github.com/probe-rs/probe-rs/blob/master/CHANGELOG.md), [v0.32.0 notes](https://github.com/probe-rs/probe-rs/releases/tag/v0.32.0). PR #3986 merged 2026-05-23 (verified) [PR #3986](https://github.com/probe-rs/probe-rs/pull/3986)
- At tag v0.32.0, `probe-rs-tools` depends on `probe-rs-linux` for `cfg(target_os = "linux")`, so a Linux build of
  the CLI includes the drivers. (verified) [probe-rs-tools Cargo.toml @ v0.32.0](https://github.com/probe-rs/probe-rs/blob/v0.32.0/probe-rs-tools/Cargo.toml)
- **Selector.** `0:0:<gpiochip>,swclk=<offset>,swdio=<offset>[,srst=<offset>]`; "The VID:PID portion of the selector
  is ignored". The upstream example already uses the UNO Q map: `--probe 0:0:gpiochip1,swclk=26,swdio=25,srst=38`.
  (verified) [probe-rs-linux README](https://github.com/probe-rs/probe-rs/blob/master/probe-rs-linux/README.md)
- **Remote.** Run `probe-rs serve` on the SBC and drive it from a PC with `probe-rs --host ws://<host>:3000 --token
  "<token>" run ...`. (verified) [probe-rs-linux README](https://github.com/probe-rs/probe-rs/blob/master/probe-rs-linux/README.md), [probe-rs README](https://github.com/probe-rs/probe-rs/blob/master/README.md)
- STM32U5 support goes back to probe-rs 0.12.0 (U59/U5A in 0.21.0, U5F/U5G in 0.25.0). (verified) [CHANGELOG](https://github.com/probe-rs/probe-rs/blob/master/CHANGELOG.md)

### What unoq-rust does (verified, [nix/deploy.nix](https://github.com/localcc/unoq-rust/blob/main/nix/deploy.nix), [flake.nix](https://github.com/localcc/unoq-rust/blob/main/flake.nix), [.cargo/config.toml](https://github.com/localcc/unoq-rust/blob/main/.cargo/config.toml))

1. Cross-compiles a static `aarch64-unknown-linux-musl` probe-rs from master commit `cba6fbe7` (2026-09-10, after
   0.32.0; "TODO: remove this once a new release of probe-rs containing the fixes comes out").
2. Pushes it to `/usr/bin/probe-rs` (bare `adb push`).
3. Installs a root unit `ExecStart=bash -c "/usr/bin/probe-rs serve & gpioset -c 1 37=0"` (line 37 = BOOT0, so this
   holds BOOT0 low; the BOOT0 meaning comes from the schematic, the intent is inference).
4. Writes `/var/opt/probe-rs/.probe-rs.toml`: `[server] port = 3000, address = "127.0.0.1"`, user `arduino`, token
   `arduino`, `access = "all"`.
5. Disables `arduino-router-serial.path`, `arduino-router.service`, `arduino-router-serial.service`.
6. Mac/PC side: `adb forward tcp:3000 tcp:3000` (bare adb, upstream; do not run as-is), then the cargo runner
   `probe-rs run --chip-erase --chip STM32U585AI --host ws://127.0.0.1:3000 --token arduino --probe 0:0:gpiochip1,swclk=26,swdio=25,srst=38`
   with `DEFMT_LOG = "trace"`.

### Why the pin matters

Commits touching `probe-rs-linux/` after 0.32.0 (verified) [commits on probe-rs-linux](https://github.com/probe-rs/probe-rs/commits/master/probe-rs-linux);
the exact November dates come from [commits on linuxgpiod](https://github.com/probe-rs/probe-rs/commits/master/probe-rs-linux/src/linuxgpiod):

| Date | Commit |
|---|---|
| 2026-08-28 | "Enable remote by default, add missing feature (#4284)" |
| 2026-09-09 | "Replace u64 SWJ sequences with a bit sequence type (#4314)" |
| 2026-09-09 | "Rest of the SWD/JTAG PRs (#4334)" |
| 2026-09-12 | "Fix SWD regressions (#4348)" |
| 2026-10-02 | "Fix a number of regressions (#4404)" |
| 2026-11-11 | "Make DebugProbeSelector an enum with a Usb variant (1/5) (#4518)" |
| 2026-11-18 | "Add a Tcp variant to probe selectors (#4683)" |

The unoq-rust pin, `cba6fbe7` "fix: OTP region erase skipping (#4342)" (2026-09-10), falls between #4334 and
#4348 and contains the `probe-rs-linux/` directory. (verified) [probe-rs commit cba6fbe7](https://github.com/probe-rs/probe-rs/commit/cba6fbe71625e47ac72330f0fa942aac8f6f754c)

unoq-rust does not say which fix it needed. Plausible (inference): 0.32.0 builds may lack the remote feature by
default (#4284); SWD regressions; OTP erase with `--chip-erase` on a part whose map includes OTP. **Stock 0.32.0 is
not confirmed to work on the UNO Q**, and the `--probe` selector syntax may change in the next release.

### Recommended Phase 2 flashing path from this Mac (inference; untested)

This Mac has no probe-rs installed. The unoq-rust flake is `x86_64-linux` only, so do its steps by hand:

1. **Board side, over ssh.** Build probe-rs-tools for the board: pin the same master commit (or a later release once
   one ships) and cross-build `aarch64-unknown-linux-musl` with cargo-zigbuild (see `02`), or download an aarch64
   Linux release binary of 0.32.0 and accept the risk above. Copy it with `scp` to the home directory, then move it
   into place with sudo on the board (`sudo install -m 0755 ~/probe-rs /usr/local/bin/probe-rs`; untested).
2. Install a unit (as root, because unoq-rust does; whether `gpio` group access suffices is unknown) that runs
   `probe-rs serve` bound to `127.0.0.1:3000`, with a **random token** instead of `arduino`, and that runs
   `gpioset -c 1 37=0` (or drives BOOT0 low another way).
3. Stop the router units first (see `01` section 9); stock OpenOCD (`arduino-debug`, `remoteocd`) and `probe-rs
   serve` would contend for the same GPIO lines (inference), so only one should hold them.
4. **Mac side.** Install probe-rs (same version as the board), then forward the port over ssh rather than adb:
   ```sh
   ssh -N -L 3000:127.0.0.1:3000 arduino@<boardname>.local
   ```
   and set the runner in `.cargo/config.toml`:
   ```toml
   [target."thumbv8m.main-none-eabihf"]   # quoted: the triple contains a dot
   runner = "probe-rs run --chip STM32U585AI --host ws://127.0.0.1:3000 --token <token> --probe 0:0:gpiochip1,swclk=26,swdio=25,srst=38"
   ```
   Drop `--chip-erase` until you know whether you want to keep any flash region; probe-rs erases only the sectors it
   writes otherwise (inference). Keep the token out of the repo (environment variable or untracked config).
5. If adb is approved later, the equivalent forward is `adb -s <serial> forward tcp:3000 tcp:3000`.

Throughput is bounded by GPIO bit-banging; there are no SWD speed numbers for `linuxgpiod` on the QRB2210 (gap).

## 4. OpenOCD alternative (no probe-rs install)

The board already ships OpenOCD at `/opt/openocd` with a `linuxgpiod` adapter config (`openocd_gpiod.cfg`; Yocto
copy verified, Debian copy not read; see `01` section 7). Three ways to use it:

- **Stock-style program (constructed, untested).** Copy the ELF over (`scp fw.elf arduino@<board>.local:/tmp/fw.elf`),
  stop the router, then on the board:
  ```sh
  /opt/openocd/bin/openocd -s /opt/openocd -s /opt/openocd/share/openocd/scripts \
    -f openocd_gpiod.cfg -c "init; reset halt; program /tmp/fw.elf verify reset; shutdown"
  ```
  This omits the `reset_config srst_only srst_nogate srst_push_pull connect_assert_srst` and `clock_config` steps that
  Arduino's `flash_sketch.cfg` uses; they may be needed. [flash_sketch.cfg](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/flash_sketch.cfg)
- **DragonWing-style.** Own config `QRB2210_swd.cfg` (`adapter driver linuxgpiod`, chip 1 lines 26/25/38,
  `adapter speed 1000`, `reset_config srst_only srst_push_pull`) plus `/opt/openocd/stm32u5x.cfg`, then
  `program <elf> verify reset exit`. (verified) [QRB2210_swd.cfg](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/config/QRB2210_swd.cfg), [Makefile](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/Makefile).
  Forum logs say linuxgpiod "does not support configurable speed" (unverified) [forum 1451347](https://forum.arduino.cc/t/uno-q-4gb-applab-upload-fails-with-cannot-open-linuxgpiod-chip-1-for-swdio/1451347).
- **GDB server.** The on-board `arduino-debug` script starts OpenOCD as a GDB server (`reset_config srst_only
  srst_push_pull; init`). Zephyr (upstream text, bare adb; do not run as-is): `adb forward tcp:3333 tcp:3333 && adb shell arduino-debug`, then `west debug -r
  openocd`; "not yet integrated with the `west flash` command". (verified) [Zephyr board doc](https://docs.zephyrproject.org/latest/boards/arduino/uno_q/doc/index.html).
  In this project: run `arduino-debug` over ssh and forward with `ssh -N -L 3333:127.0.0.1:3333 -L 4444:127.0.0.1:4444
  arduino@<board>.local` (untested; assumes OpenOCD listens on loopback), or `adb -s <serial> forward ...` after
  approval. unoq-starter-rs uses this path and pipes `init; reset halt; flash write_image erase /tmp/mcu.elf; ...`
  into the telnet port 4444. (verified) [unoq-starter-rs Makefile](https://github.com/teenygrad/unoq-starter-rs/blob/b548276/Makefile)

Trade-off (inference): OpenOCD needs nothing installed but loses probe-rs's integrated defmt decoding. OpenOCD has
`rtt` commands, but defmt frames then need a separate host-side defmt decoder (not researched).

## 5. defmt and RTT

- unoq-rust uses `defmt` + `defmt-rtt` + `panic-probe` (`print-defmt`), `DEFMT_LOG = "trace"`, and `probe-rs run
  --host` streams RTT back to the Mac. (verified config) [unoq-rust Cargo.toml](https://github.com/localcc/unoq-rust/blob/main/Cargo.toml), [.cargo/config.toml](https://github.com/localcc/unoq-rust/blob/main/.cargo/config.toml).
  That defmt works end to end over the remote link is the project's claim (unverified on hardware).
- probe-rs 0.32.0 added RTT down-channel input in `run`/`attach` and replaced `--rtt-scan-memory` with
  `--scan-region`. (verified) [CHANGELOG](https://github.com/probe-rs/probe-rs/blob/master/CHANGELOG.md)
- unoq-starter-rs's author reports "defmt doesn't work" over the stock OpenOCD path and used semihosting instead.
  (verified commit message) [commits](https://github.com/teenygrad/unoq-starter-rs/commits/b548276)
- Link `-Tdefmt.x` (unoq-rust's `build.rs`). (verified)

## 6. What flashing overwrites, and restoring stock firmware

Stock flash layout (verified, [ACZ overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay)):

| Region | Address | Lost by a full-chip Rust image? |
|---|---|---|
| Unknown (MCUboot slot upstream; not defined by the Arduino overlay) | 0x08000000-0x0800FFFF | Yes |
| Zephyr loader `slot0` "image-0" | 0x08010000 (768 KB) | Yes |
| `bootanimation` | 0x080D0000 (192 KB) | Yes |
| `user_sketch` (LLEXT) | 0x08100000 (768 KB) | Yes |
| `storage_partition` | 0x081C0000 (256 KB) | Yes with `--chip-erase`; with sector-wise erase only if the image reaches it (inference) |

Consequences (inference): after a Rust image is flashed, App Lab sketch uploads and the LED-matrix boot animation stop
working, and the stock Bridge (`Arduino_RouterBridge` on the MCU) is gone, so the stock router has nothing to talk to
unless the Rust firmware speaks its protocol (see `04`).

**Restore** (see `01` section 6 for full detail):

1. Stop and remove `probe-rs serve` (or whatever holds the GPIO lines).
2. Re-enable the router units (`01` section 9).
3. Reflash the loader: `arduino-cli burn-bootloader -b arduino:zephyr:unoq -P jlink`, on the board (over ssh) or via
   `adb -s <serial> shell ...` after approval. (verified as documented) [Zephyr board doc](https://docs.zephyrproject.org/latest/boards/arduino/uno_q/doc/index.html).
   In the core, `jlink` maps to OpenOCD with `select_swd.cfg` and `firmwares/{variant}/bootloader.hex` (verified)
   [ACZ programmers.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/programmers.txt), [ACZ platform.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/platform.txt).
4. **(contradicted)** An Arduino staff forum reply gives `--programmer openocd` instead; it failed in that thread
   ("verify failed in bank at 0x08000000", "clearing lockup after double fault") with no further recovery
   [forum 1451347](https://forum.arduino.cc/t/uno-q-4gb-applab-upload-fails-with-cannot-open-linuxgpiod-chip-1-for-swdio/1451347);
   `-P jlink` failing with arduino-cli 1.3.0 is (unverified) [arduino-cli #3043](https://github.com/arduino/arduino-cli/issues/3043).
5. Upload any App Lab sketch to confirm.

Before overwriting, consider dumping the full 2 MB flash with probe-rs or OpenOCD as a private backup
(inference; the read-out command was not researched; the backup holds Arduino's firmware and must not be redistributed).

## 7. Alternative: Rust on Zephyr (zephyr-lang-rust)

- Official Zephyr module. README: "The bindings to Zephyr for Rust are under development, and are currently rather
  minimalistic." Apps set `CONFIG_RUST`, call `rust_cargo_application()` in CMake, build a `staticlib` with
  `zephyr = "0.1.0"` (optional `zephyr-build = "0.1.0"`), entry `#[no_mangle] extern "C" fn rust_main()` in a
  `#![no_std]` lib. (verified) [zephyr-lang-rust](https://github.com/zephyrproject-rtos/zephyr-lang-rust)
- Activity: last push 2026-10-30, about 259 stars; `zephyr` crate 0.1.0 (2025-11-30). (verified) [crates.io zephyr](https://crates.io/crates/zephyr)
- Upstream Zephyr has board `arduino_uno_q/stm32u585xx` with full DTS (clocks, LPUART1, SPI, ADC, LPTIM1).
  (verified) [Zephyr board doc](https://docs.zephyrproject.org/latest/boards/arduino/uno_q/doc/index.html), [boards/arduino/uno_q](https://github.com/zephyrproject-rtos/zephyr/tree/main/boards/arduino/uno_q).
  Default `west flash` runner is `stm32cubeprogrammer` (external probe); `jlink` and `openocd` are alternatives;
  "FIXME: openocd runner requires use of STMicro openocd fork". (verified) [board.cmake](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/board.cmake)
- FeurJak's projects used this route (Zephyr v4.0.0 per a leftover west.yml, `CONFIG_RUST_ALLOC=y`, C drivers for
  SPI and the matrix) and flashed with on-board OpenOCD. (verified) See `05`.
- **Comparison (inference).** It is a full Zephyr app replacing Arduino's loader, not "Rust inside the Arduino
  core". Pros: Zephyr's tested board drivers (matrix, router UART config). Cons: minimal bindings, a west/CMake/Zephyr
  SDK toolchain on the Mac, no evidence of zephyr-lang-rust tested on STM32U5. Embassy has a working public UNO Q
  example and less tooling, so it is the lower-risk Phase 2 choice; keep Zephyr-Rust as a fallback.
- Linking Rust `staticlib` code into Arduino sketches is speculative and unsupported (inference).

## Open gaps

- Option bytes (TZEN, RDP, bank mode) on a real board; what occupies 0x08000000-0x0800FFFF.
- Exact `memory.x` that `memory-x` generates for `stm32u585ai`; SRAM 768 KiB vs 786 kB.
- Whether stock probe-rs 0.32.0 (vs master) flashes the UNO Q; whether 0.32.0 release binaries include the remote
  feature; whether `probe-rs serve` needs root; the post-#4518 selector syntax.
- linuxgpiod SWD speed on the QRB2210; flash and RTT throughput.
- No public example of Embassy `Uart`/`BufferedUart` on LPUART1 with GPDMA on U5, or of Embassy SPI slave on U5.
- Embassy binary size and RAM use on U5; LPTIM time driver behaviour in 0.6.0; timer PWM/capture on U5.
- Whether Zephyr enables the SMPS on this board; whether the fitted part has one.
- What `burn-bootloader -P jlink` actually runs on the board, and whether it reliably restores the loader.
- zephyr-lang-rust on STM32U5: untested by anyone found.
- Whether the Arduino ADB device on this Mac (serial `<board-serial>`) is the UNO Q; adb stays off until the user
  approves.
