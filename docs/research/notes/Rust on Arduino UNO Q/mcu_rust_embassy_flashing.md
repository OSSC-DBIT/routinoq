# Rust firmware for the STM32U585 on the Arduino UNO Q: target, Embassy, probe-rs, flashing, Zephyr-Rust, MessagePack (as of 2026-12-06)

Tag legend: **VERIFIED** = read directly in a primary source (repo file, crates.io API, official docs) during this research. **CONTRADICTED** = primary sources disagree. **UNVERIFIED** = secondary source / search snippet only, or not confirmed on hardware.

Important versioning caveat used throughout: much of what I read in `embassy-rs/embassy` was on the `main` branch. The `embassy-stm32` CHANGELOG has a large "Unreleased" section (lines 9-434) above `## 0.6.0 - 2026-03-10`. Anything tagged "main only" below is **not** in the crates.io release 0.6.0.

## 1. Target triple, FPU and TrustZone

### Takeaway
`thumbv8m.main-none-eabihf` is the triple used by Embassy's U5 examples and by the working unoq-rust project (VERIFIED); probe-rs models the core as `armv8m`. Sources name the part `STM32U585AI` / `stm32u585aiixq` (Zephyr, J-Link, unoq-rust), but Arduino's own `boards.txt` names `stm32u585zitxq`, so the exact part is CONTRADICTED. Memory sizes are identical either way. That TrustZone is disabled by default rests only on an ST app-note search snippet (UNVERIFIED). In practice, the UNO Q evidently runs non-secure firmware at 0x0800_0000 without `trustzone-secure` (an inference from unoq-rust and Zephyr).

### Cited Findings
- **VERIFIED.** The unoq-rust `.cargo/config.toml` sets `[build] target = "thumbv8m.main-none-eabihf"`. — [unoq-rust .cargo/config.toml](https://github.com/localcc/unoq-rust/blob/main/.cargo/config.toml)
- **VERIFIED.** The official Embassy U5 examples use `target = "thumbv8m.main-none-eabihf"`. Their runner is `probe-rs run --chip STM32U5G9ZJTxQ`, with the comment "replace ... with your chip as listed in `probe-rs chip list`". — [embassy examples/stm32u5/.cargo/config.toml](https://github.com/embassy-rs/embassy/blob/main/examples/stm32u5/.cargo/config.toml)
- **VERIFIED.** The unoq-rust Nix toolchain is `rust-bin.nightly.latest` with `targets = [ "thumbv8m.main-none-eabihf" ]`. It uses nightly, but nothing in the Cargo.toml obviously needs nightly; edition is 2024. — [unoq-rust flake.nix](https://github.com/localcc/unoq-rust/blob/main/flake.nix)
- **VERIFIED.** probe-rs defines the STM32U585AI core as `type: armv8m`, with package variants `STM32U585AIIx` and `STM32U585AIIxQ`. — [probe-rs STM32U5_Series.yaml](https://github.com/probe-rs/probe-rs/blob/master/probe-rs/targets/STM32U5_Series.yaml)
- **VERIFIED.** The Zephyr board DTS includes `<st/u5/stm32u585Xi.dtsi>` and `<st/u5/stm32u585aiixq-pinctrl.dtsi>`. `board.cmake` passes `jlink "--device=STM32U585AI"`. — [Zephyr arduino_uno_q-common.dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi); [Zephyr board.cmake](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/board.cmake)
- **CONTRADICTED.** Arduino's `ArduinoCore-zephyr/boards.txt` has `unoq.upload.target=stm32u585zitxq` and `unoq.bootloader.target=stm32u585zitxq` (ZI = LQFP144). This disagrees with Zephyr's `aiixq` pinctrl, the J-Link `STM32U585AI` device and unoq-rust's `--chip STM32U585AI` / `stm32u585ai`. — [ArduinoCore-zephyr boards.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/boards.txt)
- **VERIFIED.** The UNO Q MCU is an "STM32U585 microcontroller (ARM Cortex-M33 at 160 MHz)" with 2 MiB flash. Zephyr's page says "786 Kbytes" RAM in one place and "768 KiB" in another. — [Zephyr UNO Q board docs](https://docs.zephyrproject.org/latest/boards/arduino/uno_q/doc/index.html)
- **VERIFIED.** The probe-rs memory map gives SRAM 0x20000000-0x20030000, SRAM2 to 0x20040000 and SRAM3 to 0x200C0000, which is 768 KiB contiguous. Flash is BANK_1 0x08000000-0x08100000 and BANK_2 0x08100000-0x08200000, plus OTP at 0x0BFA0000. So 768 KiB is the correct figure. — [probe-rs STM32U5_Series.yaml](https://github.com/probe-rs/probe-rs/blob/master/probe-rs/targets/STM32U5_Series.yaml)
- **UNVERIFIED (search snippet of ST app note).** "TrustZone is disabled by default and enabled by setting the TZEN option bit". Clearing TZEN later requires an RDP regression. — [ST AN5347](https://st.com/resource/en/application_note/an5347-introduction-to-arm-trustzone-features-on-stm32l5-stm32u5-and-stm32u3-mcus-stmicroelectronics.pdf); [ST community: disable TrustZone on U5](https://community.st.com/t5/stm32-mcus/how-to-disable-trustzone-on-stm32u5-series/ta-p/49793)
- **VERIFIED.** `embassy-stm32` 0.6.0 has a `trustzone-secure` feature, and the U5 examples expose it as "Use secure registers when TrustZone is enabled". — [embassy-stm32 0.6.0 Cargo.toml](https://github.com/embassy-rs/embassy/blob/embassy-stm32-v0.6.0/embassy-stm32/Cargo.toml); [examples/stm32u5/Cargo.toml](https://github.com/embassy-rs/embassy/blob/main/examples/stm32u5/Cargo.toml)
- **VERIFIED.** On `main`, `trustzone-secure = ["cortex-m/secure-mode"]` is documented as covering `asm::bootload_ns`, Non-Secure FPU access and NVIC ITNS routing. This is main only. — [embassy-stm32 Cargo.toml (main)](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/Cargo.toml)
- **VERIFIED.** probe-rs has flash algorithms for both the 0x0800_0000 (non-secure alias) and 0x0C00_0000 (secure alias) ranges: `stm32u59x_4m_0800` and `stm32u59x_4m_0c00`. — [probe-rs STM32U5_Series.yaml](https://github.com/probe-rs/probe-rs/blob/master/probe-rs/targets/STM32U5_Series.yaml)

### Inferences
- unoq-rust works without `trustzone-secure` and links at 0x08000000. Zephyr offers only the `arduino_uno_q/stm32u585xx` target, with no `/ns` variant. Together these strongly imply TZEN=0 on shipped UNO Q boards. Phase 2 should use the default (no `trustzone-secure`) and the non-secure 0x0800_0000 alias.
- The part-number conflict is harmless for Embassy and probe-rs memory and flash, because all STM32U585xI variants share 2 MB flash and 768 KB SRAM. It matters for pin availability. unoq-rust drives the RGB LED on PH10/PH11/PH12, which is consistent with the 169-ball AI package. Use `stm32u585ai` / `STM32U585AI` (or `STM32U585AIIxQ`), as the community project and Zephyr do.
- Reading `aiixq` as the 169-ball UFBGA "AII6Q" SMPS ("Q") variant, and `zitxq` as LQFP144, follows ST naming conventions but is not sourced here.
- `eabihf` should be correct, since the U585's Cortex-M33 includes an FPU, and it is what Embassy's U5 examples use. No FPU-specific source was read (see Gaps).

### Gaps
- I could not read the UNO Q datasheet PDF text (image-only via fetch), so the ordering code from Arduino's own datasheet was not confirmed.
- RM0456 was not read directly, so the reset value of TZEN in FLASH_OPTR comes from the AN5347 snippet only.
- No source reports reading the option bytes on a real UNO Q.
- No ST datasheet was fetched to confirm the FPU's presence and type (single precision) on the STM32U585.

## 2. Embassy setup for the STM32U585 (versions, features, linker, clocks, peripherals, gotchas)

### Takeaway
Use embassy-stm32 0.6.0 with features `stm32u585ai`, `rt`, `memory-x`, `time-driver-any`, `exti`, `unstable-pac` and `defmt`. Pair it with embassy-executor 0.10.0 (`platform-cortex-m`, `executor-thread`) and embassy-time 0.5.1 (`tick-hz-32_768`). This is exactly what the working unoq-rust blinky uses, and it matches Embassy's own U5 examples. Linking is `link.x` + `defmt.x`, with `memory.x` generated by the `memory-x` feature. The default clock is MSIS 4 MHz at VOS Range1. Zephyr's UNO Q config is 160 MHz from PLL1 fed by MSIS (4 MHz, PLL-locked to LSE). HSE is 16 MHz and LSE is 32.768 kHz. Several U5 fixes (ADC clock and address, ICACHE driver, OTG_HS PHY thresholds) are only on `main`, not in 0.6.0.

### Cited Findings
- **VERIFIED.** crates.io latest versions as of 2026-12-06:

  | Crate | Version | Published / last updated |
  |---|---|---|
  | embassy-stm32 | 0.6.0 | published 2026-03-20; CHANGELOG dates it 2026-03-10 |
  | embassy-executor | 0.10.0 | |
  | embassy-time | 0.5.1 | |
  | defmt | 1.2.0 | 2026-10-15 |
  | heapless | 0.9.4 | 2026-11-18 |

  — crates.io API, e.g. [embassy-stm32](https://crates.io/crates/embassy-stm32), [embassy-executor](https://crates.io/crates/embassy-executor), [embassy-time](https://crates.io/crates/embassy-time), [defmt](https://crates.io/crates/defmt), [heapless](https://crates.io/crates/heapless)
- **VERIFIED.** The chip feature exists in 0.6.0: `stm32u585ai = [ "stm32-metapac/stm32u585ai" ]`. Siblings are ci, oi, qi, ri, vi and zi. — [embassy-stm32 v0.6.0 Cargo.toml](https://github.com/embassy-rs/embassy/blob/embassy-stm32-v0.6.0/embassy-stm32/Cargo.toml)
- **VERIFIED.** unoq-rust's working dependency set:

  | Crate | Version | Features |
  |---|---|---|
  | embassy-stm32 | 0.6.0 | `defmt`, `rt`, `unstable-pac`, `stm32u585ai`, `time-driver-any`, `memory-x`, `exti` |
  | embassy-executor | 0.10.0 | `defmt`, `platform-cortex-m`, `executor-thread` |
  | embassy-time | 0.5.1 | `defmt`, `defmt-timestamp-uptime`, `tick-hz-32_768` |
  | embassy-sync | 0.8.0 | |
  | defmt | 1.0.1 | |
  | defmt-rtt | 1.0.0 | |
  | cortex-m | 0.7.6 | `inline-asm`, `critical-section-single-core` |
  | cortex-m-rt | 0.7.0 | `set-vtor` |
  | panic-probe | 1.0.0 | `print-defmt` |
  | heapless | 0.9 | |
  | static_cell | 2 | |

  The release profile sets `debug = 2`. — [unoq-rust Cargo.toml](https://github.com/localcc/unoq-rust/blob/main/Cargo.toml)
- **VERIFIED.** unoq-rust's `build.rs` emits `--nmagic`, `-Tlink.x` and `-Tdefmt.x`, and the repo has no hand-written `memory.x` (its files are .cargo/config.toml, Cargo.toml, build.rs, flake.nix, nix/deploy.nix and src/main.rs). — [unoq-rust build.rs](https://github.com/localcc/unoq-rust/blob/main/build.rs); [repo tree](https://github.com/localcc/unoq-rust)
- **VERIFIED.** The unoq-rust `main.rs` is a minimal Embassy program that blinks the RGB LED:
  - `#[embassy_executor::main] async fn main(_spawner: Spawner)`
  - `embassy_stm32::init(Default::default())`
  - `Output::new(dp.PH10/PH11/PH12, ...)` for the RGB LED, with `Timer::after_millis(200)`

  — [unoq-rust src/main.rs](https://github.com/localcc/unoq-rust/blob/main/src/main.rs)
- **VERIFIED.** The Embassy U5 example set uses the same versions (embassy-stm32 0.6.0, executor 0.10.0, time 0.5.1 with `tick-hz-32_768`, embassy-usb 0.6.0). Its example bins include adc, can/fd_can, dac/dac_dma, flash, hspi_memory_mapped, i2c, ltdc, pdm, rng, spi, spi_dma, tsc, usb_serial, usb_hs_serial and boot. There is **no usart/lpuart example**. — [examples/stm32u5](https://github.com/embassy-rs/embassy/tree/main/examples/stm32u5)
- **VERIFIED.** The 0.6.0 tag contains `src/usart/mod.rs`, `src/usart/buffered.rs`, `src/dma/gpdma/mod.rs`, `src/spi/mod.rs`, `src/adc/adc4.rs` and `src/usb/otg.rs`. These modules exist in the release, but U5-specific use of USART/LPUART is not shown by an example. — [embassy-stm32 v0.6.0 src](https://github.com/embassy-rs/embassy/tree/embassy-stm32-v0.6.0/embassy-stm32/src)
- **VERIFIED.** The U5 RCC default in 0.6.0 is `msis: Some(Msirange::RANGE_4MHZ)`, `sys: Sysclk::MSIS`, `voltage_range: VoltageScale::RANGE1`. — [embassy-stm32 v0.6.0 rcc/u5.rs](https://github.com/embassy-rs/embassy/blob/embassy-stm32-v0.6.0/embassy-stm32/src/rcc/u5.rs)
- **VERIFIED (main).** `rcc::Config` for U5 has the fields `msis`, `msik`, `hsi`, `hse`, `hsi48`, `pll1..3`, `sys`, `ahb_pre`, `apb1..3_pre`, `voltage_range`, `ls`, `mux` and `auto_calibration`. Maximum HCLK per range is Range1 160 MHz, Range2 110 MHz, Range3 55 MHz and Range4 25 MHz. HSE must be at most 50 MHz (at most 25 MHz in Range4). The code handles the EPOD booster (`boosten`). Enum casing differs between 0.6.0 (`RANGE_4MHZ`, `MSIS`, `RANGE1`) and main (`Range4mhz`, `Msis`, `Range1`). — [embassy-stm32 rcc/u5.rs (main)](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/src/rcc/u5.rs)
- **VERIFIED.** The Embassy U5 USB example clocks a 160 MHz system as follows:
  - `config.rcc.hsi = true`
  - `pll1 = Pll { source: PllSource::Hsi /*16 MHz*/, prediv: Div1, mul: Mul10, divr: Some(Div1) }`
  - `sys = Sysclk::Pll1R`
  - `voltage_range = VoltageScale::Range1`
  - `hsi48 = Some(Hsi48Config { sync_from_usb: true })`
  - `mux.iclksel = Iclksel::Hsi48`
  - `Driver::new_hs(p.USB_OTG_HS, p.PA12, p.PA11, ...)` with the `OTG_HS` interrupt

  — [examples/stm32u5/src/bin/usb_serial.rs](https://github.com/embassy-rs/embassy/blob/main/examples/stm32u5/src/bin/usb_serial.rs)
- **VERIFIED.** The UNO Q hardware clocks (Zephyr board DTS) are:
  - `clk_hse` 16 MHz, `clk_lse` 32768 Hz, `clk_hsi48` on
  - `clk_msis` with `msi-range = <4>; msi-pll-mode;`
  - `pll1` with `div-m=1 mul-n=80 div-q=2 div-r=2` from `clk_msis`
  - `rcc` at 160 MHz with all prescalers 1
  - `zephyr,system-timer = &lptim1`

  — [Zephyr arduino_uno_q-common.dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi)
- **VERIFIED.** The UNO Q serial wiring (Zephyr DTS and Arduino overlay):

  | Peripheral | Pins | Role |
  |---|---|---|
  | `lpuart1` | TX PG7, RX PG8, RTS PG6, CTS PG5 | Arduino's "router link" to the Linux side at 1 Mbit/s (`arduino,router-serial = <&lpuart1>`) |
  | `usart1` | PB6/PB7 | Zephyr console |
  | `usart3` | PB10/PB11 | other serial |
  | `spi2`, `spi3` | | SPIs; `spi3` is a `zephyr,spi-slave`; "Internal SPI RDY" is on PG13 |

  — [Zephyr arduino_uno_q-common.dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi); [ArduinoCore-zephyr UNO Q overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay)
- **VERIFIED.** Pending U5 changes in embassy-stm32 that are on `main` only (Unreleased section), not in 0.6.0:
  - "H5/L5/U5 ran the ADC above its maximum clock; U5 `ADC12_COMMON` was at the wrong address"
  - `VrefInt::calibrated_value()` panicked in debug builds on U5
  - "OTG_HS on STM32U5 sets the PHY's disconnect and squelch thresholds to the values RM0456 recommends"
  - caches, including the U5 ICACHE, are flushed after flash program/erase
  - LPTIM time-driver fixes on U5 (CMPOK/DIEROK waits), and `init` no longer changes `config.rcc`, so the LSE must be set with `peripherals_clocked: true` (breaking)
  - "chips whose flash bank mode is selectable by option byte (... U5 ...) require the `single-bank` or `dual-bank` feature" (breaking on the next release)
  - AES and PKA drivers enabled on U5
  - `Config::enable_io_compensation`
  - low-power after Stop restores only what Stop turned off (U5)

  — [embassy-stm32 CHANGELOG](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/CHANGELOG.md)
- **VERIFIED.** Older U5 items that are already released:
  - 0.3.0: MSI auto-calibration for U5 (#4313)
  - 0.5.0: "Source system clock from MSIS before (de)configuring PLLs on STM32U5"
  - 0.6.0: COMP driver for U5

  — [embassy-stm32 CHANGELOG](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/CHANGELOG.md)
- **VERIFIED.** The ICACHE driver (`icache.rs`, "Supported on STM32U5, U3, WBA, H5, L5 and N6", `enable_global()`) exists on `main` only. The file returns 404 at tag `embassy-stm32-v0.6.0`. — [embassy-stm32 icache.rs (main)](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/src/icache.rs)
- **VERIFIED.** In `embassy_stm32::Config`, `enable_smps` ("Supply Vcore from the SMPS instead of the LDO") is `#[cfg(stm32wba)]` only. There is no U5 SMPS switch even on main. — [embassy-stm32 lib.rs (main)](https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/src/lib.rs)
- **VERIFIED.** 0.6.0 has the features `dual-bank`, `single-bank`, `low-power = ["time","chrono"]`, `exti`, `memory-x`, `time-driver-any` and `trustzone-secure`. — [embassy-stm32 v0.6.0 Cargo.toml](https://github.com/embassy-rs/embassy/blob/embassy-stm32-v0.6.0/embassy-stm32/Cargo.toml)

### Inferences
- **Clock recipe for 160 MHz on the UNO Q (not hardware-tested).** Pick one of two sources:
  - Mirror the Embassy USB example: HSI 16 MHz, PLL1 M=1, N=10, R=1.
  - Use the board's 16 MHz HSE: `config.rcc.hse = Some(Hse { freq: 16 MHz, mode: Oscillator })`, `pll1 = Pll { source: Hse, prediv: Div1, mul: Mul10, divr: Some(Div1) }`.

  Either way set `sys = Pll1R` and `voltage_range = Range1`. Zephyr itself uses MSIS 4 MHz locked to LSE (x80 /2). For LPUART1 at 1 Mbit/s, any of these gives an exact kernel clock.
- **Releases vs main.** On crates.io 0.6.0, do not use the ADC on U5 without testing (known clock and address bugs fixed only on main), and enable the ICACHE yourself through the PAC (`unstable-pac`) if you want fast flash execution. The alternative is a git dependency on embassy `main`. That brings the ICACHE driver and the fixes, but also breaking changes: you must add `dual-bank` (UNO Q flash is used as two 1 MB banks), and LPTIM/LSE setup and enum names change.
- **memory.x.** `memory-x` should generate FLASH 2M @ 0x08000000 and RAM @ 0x20000000 for the whole Rust image. That overwrites the Arduino loader layout; see section 4. If Phase 2 must coexist with Arduino's loader, disable `memory-x` and hand-write `memory.x`. I did not verify the exact generated RAM length.
- **SMPS.** The UNO Q's "Q" (SMPS) part stays on the LDO regulator unless firmware switches it. Embassy 0.6.0 and main will not switch it, so expect slightly higher run current than Arduino/Zephyr if Zephyr enables the SMPS (not checked).
- **Serial link.** The serial link to the Linux side in a Rust rewrite would be LPUART1 on PG7/PG8 (with hardware flow control on PG6/PG5). That is the port Arduino's `arduino-router` speaks MessagePack-RPC over.

### Gaps
- No primary example of Embassy `Uart`/`BufferedUart` on LPUART1 with GPDMA on U5. The modules exist, but behaviour on U5 is not demonstrated.
- I did not determine whether Zephyr enables the SMPS on this board, or what the U5 reset regulator default is (RM0456 not read).
- I did not read the exact `memory.x` that `memory-x` produces for `stm32u585ai`.
- No data on Embassy binary size or RAM use on U5.
- Timer support on U5 was not checked: general-purpose TIM PWM and input capture, and LPTIM as the time driver in 0.6.0. I only saw the time-driver features and the main-only LPTIM fixes.

## 3. probe-rs: STM32U5 support, Linux-GPIO SWD on the UNO Q, remote server, defmt/RTT

### Takeaway
probe-rs **0.32.0** (released 2026-07-22) ships a `linuxgpiod` SWD bit-bang driver through the new `probe-rs-linux` plugin. The `probe-rs-tools` binary depends on it on Linux. So probe-rs itself can run **on the UNO Q's QRB2210** and drive the STM32U585 over `/dev/gpiochip1`, with no OpenOCD. unoq-rust does exactly that:
- runs `probe-rs serve` on the board (WebSocket, port 3000, token auth);
- forwards the port with `adb forward tcp:3000 tcp:3000`;
- uses `probe-rs run --host ws://127.0.0.1:3000 ... --probe 0:0:gpiochip1,swclk=26,swdio=25,srst=38` as the cargo runner, with defmt over RTT.

unoq-rust pins an unreleased post-0.32.0 probe-rs master snapshot (2026-09-10) for "fixes" it does not name. In that window master gained "Enable remote by default" (#4284) and SWD refactors and regression fixes. Stock 0.32.0 is therefore not confirmed to work on the UNO Q.

### Cited Findings
- **VERIFIED.** probe-rs-tools latest on crates.io is 0.32.0. GitHub releases: v0.32.0 on 2026-07-22, v0.31.0 on 2026-01-17, v0.30.0 on 2025-10-31. — [crates.io probe-rs-tools](https://crates.io/crates/probe-rs-tools); [probe-rs releases](https://github.com/probe-rs/probe-rs/releases)
- **VERIFIED.** The 0.32.0 changelog says: "Added `probe-rs-linux` plugin crate with two SWD probe drivers: `linuxgpiod` (GPIO bit-bang) and `linuxspidevswd` (spidev with PICO/POCI tied through a resistor). (#3986)". The same release "Added support for 'remote'/'serve' function over Unix sockets", RTT down-channel input in `run`/`attach`, and replaced `--rtt-scan-memory` with `--scan-region`. — [probe-rs CHANGELOG](https://github.com/probe-rs/probe-rs/blob/master/CHANGELOG.md); [v0.32.0 release notes](https://github.com/probe-rs/probe-rs/releases/tag/v0.32.0)
- **VERIFIED.** At tag v0.32.0, `probe-rs-tools/Cargo.toml` has `[target.'cfg(target_os = "linux")'.dependencies] probe-rs-linux.workspace = true`. The CLI therefore includes the Linux probe drivers when built for Linux. — [probe-rs-tools Cargo.toml @ v0.32.0](https://github.com/probe-rs/probe-rs/blob/v0.32.0/probe-rs-tools/Cargo.toml)
- **VERIFIED.** The probe-rs-linux README documents the selector `0:0:<gpiochip>,swclk=<offset>,swdio=<offset>[,srst=<offset>]`. Its example is `probe-rs run --probe 0:0:gpiochip1,swclk=26,swdio=25,srst=38 --chip STM32F439ZITx hello_world.elf`, which is the UNO Q pin map. "The VID:PID portion of the selector is ignored". It also describes running `probe-rs serve` on the SBC and driving it from a PC with `probe-rs --host ws://<host>:3000 --token "<token>" run ...`. — [probe-rs-linux README](https://github.com/probe-rs/probe-rs/blob/master/probe-rs-linux/README.md); [probe-rs README](https://github.com/probe-rs/probe-rs/blob/master/README.md)
- **VERIFIED.** probe-rs targets include `STM32U585AI` (variants `STM32U585AIIx`, `STM32U585AIIxQ`) and CI/OI/QI/RI/VI/ZI. Flash algorithms are `stm32u59x_4m_0800` and `stm32u59x_4m_0c00` (plus OSPI external-flash algorithms for eval boards). STM32U5 series support goes back to probe-rs 0.12.0. — [probe-rs STM32U5_Series.yaml](https://github.com/probe-rs/probe-rs/blob/master/probe-rs/targets/STM32U5_Series.yaml); [probe-rs CHANGELOG](https://github.com/probe-rs/probe-rs/blob/master/CHANGELOG.md)
- **VERIFIED.** The unoq-rust cargo runner is `probe-rs run --chip-erase --chip STM32U585AI --host ws://127.0.0.1:3000 --token arduino --probe 0:0:gpiochip1,swclk=26,swdio=25,srst=38`, with `DEFMT_LOG = "trace"`. — [unoq-rust .cargo/config.toml](https://github.com/localcc/unoq-rust/blob/main/.cargo/config.toml)
- **VERIFIED.** unoq-rust deploy (`nix run .#deploy`) does the following:
  1. Cross-compiles a static `aarch64-unknown-linux-musl` probe-rs.
  2. `adb push`es it to `/usr/bin/probe-rs`.
  3. Installs a root systemd unit with `ExecStart=bash -c "/usr/bin/probe-rs serve & gpioset -c 1 37=0"`.
  4. Writes `/var/opt/probe-rs/.probe-rs.toml` with `[server] port = 3000, address = "127.0.0.1"` and user `arduino`, token `arduino`, `access = "all"`.
  5. **Disables** `arduino-router-serial.path`, `arduino-router.service` and `arduino-router-serial.service`.

  `nix run .#remove` re-enables them and deletes probe-rs. — [unoq-rust nix/deploy.nix](https://github.com/localcc/unoq-rust/blob/main/nix/deploy.nix)
- **VERIFIED.** The unoq-rust dev shell runs `adb forward tcp:3000 tcp:3000`. The flake is built only for `x86_64-linux`. It overrides probe-rs to commit `cba6fbe7...` ("TODO: remove this once a new release of probe-rs containing the fixes comes out"). That commit is "fix: OTP region erase skipping (#4342)", dated 2026-09-10, which is after 0.32.0. — [unoq-rust flake.nix](https://github.com/localcc/unoq-rust/blob/main/flake.nix); [probe-rs commit cba6fbe7](https://github.com/probe-rs/probe-rs/commit/cba6fbe71625e47ac72330f0fa942aac8f6f754c)
- **VERIFIED.** The README says deploy "disables stock arduino services", so App Lab may not work while enabled. Prerequisites are Nix plus udev rules for adb and probe-rs on Linux. — [unoq-rust README](https://github.com/localcc/unoq-rust)
- **VERIFIED.** Commits touching `probe-rs-linux/` after the 0.32.0 release:

  | Date | Commit |
  |---|---|
  | 2026-08-28 | "Enable remote by default, add missing feature (#4284)" |
  | 2026-09-09 | "Replace u64 SWJ sequences with a bit sequence type (#4314)" |
  | 2026-09-09 | "Rest of the SWD/JTAG PRs (#4334)" |
  | 2026-09-12 | "Fix SWD regressions (#4348)" |
  | 2026-10-02 | "Fix a number of regressions (#4404)" |
  | November 2026 | "Make DebugProbeSelector an enum with a Usb variant (1/5) (#4518)" |
  | November 2026 | "Add a Tcp variant to probe selectors (#4683)" |

  The unoq-rust pin (2026-09-10) falls inside this churn. The selector syntax may change in the next release. — [probe-rs commits on probe-rs-linux](https://github.com/probe-rs/probe-rs/commits/master/probe-rs-linux)
- **VERIFIED.** The 0.12.0-era changelog notes the STM32U5 target. Later releases added U59/U5A (0.21.0) and U5F/U5G (0.25.0). — [probe-rs CHANGELOG](https://github.com/probe-rs/probe-rs/blob/master/CHANGELOG.md)

### Inferences
- **Recommended Phase 2 flashing path.** Run probe-rs on the QRB2210 as `probe-rs serve` and drive it from the dev machine through `adb forward`. The project rules require `adb -s <serial>`. unoq-rust's scripts use bare `adb` and must be adapted. defmt/RTT works across this link, because `probe-rs run --host` streams RTT and unoq-rust uses `defmt-rtt`. Throughput will be limited by the GPIO bit-bang.
- **Why unoq-rust pins master.** It does not say. Possible reasons:
  - the 2026-08-28 "Enable remote by default" change: 0.32.0 builds may lack the `serve`/`--host` remote feature by default;
  - the SWD bit-sequence refactor and regression fixes;
  - the "OTP region erase skipping" fix, which matters because the STM32U585AI map includes OTP and unoq-rust uses `--chip-erase`.

  Until a release after 0.32.0, building probe-rs-tools from master (as unoq-rust does) is the evidenced path.
- **Pin mapping.** SWCLK and SWDIO are offsets 26 and 25 and NRST is offset 38 on `gpiochip1`. Line 37 is driven low at service start; its purpose is unknown. OpenOCD's "LinuxGPIOD chip 1" errors from App Lab show that stock OpenOCD also uses gpiochip 1, but they do not show the offsets.
- **Conflict with stock tools.** stock `arduino-debug`/`remoteocd` (OpenOCD) and `probe-rs serve` likely contend for the same lines, so only one should hold them at a time.
- **This repo's machine.**
  - The unoq-rust Nix flake (`x86_64-linux` only) will not run on the macOS dev host as-is. The same steps can be done by hand: download the `aarch64-unknown-linux-gnu` probe-rs-tools 0.32.0 release (or build master), push it with `adb -s`, and install the config and service.
  - Per this repo's `CLAUDE.local.md`, the attached Arduino ADB device is currently on a do-not-touch list. Phase 2 needs explicit user approval before any adb command addresses it.

### Gaps
- I did not find a public report of stock probe-rs 0.32.0, as opposed to master, flashing the UNO Q. I also did not check whether the 0.32.0 release binaries include the `remote` feature by default.
- What `gpioset -c 1 37=0` controls is unknown.
- No SWD speed or throughput numbers for linuxgpiod on the QRB2210.
- Whether `probe-rs serve` needs root (unoq-rust runs it as root) or only `gpio` group access is not established.

## 4. Stock flashing path (Arduino's OpenOCD from Linux), the bootloader, and restoring stock firmware

### Takeaway
Arduino flashes the MCU with `remoteocd`, a Go wrapper. It copies files to `/tmp/remoteocd/` on the board, over adb, ssh or locally, and runs the board's `/opt/openocd/bin/openocd -f openocd_gpiod.cfg` (linuxgpiod adapter) with a per-board `flash_sketch.cfg`. The stock layout is a Zephyr "loader" image in bank 1 (with `image-0` at 0x08010000), a boot animation at 0x080D0000, the **user sketch at 0x08100000** (bank 2) and storage at 0x081C0000. A full-chip Rust image from `memory-x` + `--chip-erase` wipes all of that. The documented restore is `arduino-cli burn-bootloader -b arduino:zephyr:unoq -P jlink`, run on the board or via `adb shell`.

### Cited Findings
- **VERIFIED.** `remoteocd` ("a versatile wrapper for OpenOCD") supports local flashing from the UNO Q's Linux side, ADB over USB, and SSH. It is the `arduino:zephyr:unoq` upload tool. — [arduino/remoteocd](https://github.com/arduino/remoteocd)
- **VERIFIED.** `remoteocd flash.go`:
  - pushes binaries and configs to `/tmp/remoteocd/`
  - runs `/opt/openocd/bin/openocd -d2 -s /opt/openocd -s /opt/openocd/share/openocd/scripts -f openocd_gpiod.cfg -c "set filename <bin0>" -c "set filename0 <bin0>" -c "set filename1 <bin1>" ... -f <config>`

  — [remoteocd flash.go](https://github.com/arduino/remoteocd/blob/main/flash.go)
- **VERIFIED.** The UNO Q `flash_sketch.cfg` does the following:
  1. `reset_config srst_only srst_nogate srst_push_pull connect_assert_srst`, then `init`, `reset halt`, `clock_config`, `flash info 0`.
  2. `flash write_image erase ${filename0}` if verify fails; this is image 0 with its own embedded address.
  3. `flash write_image erase ${filename1} 0x8100000 bin` if verify fails; this is the sketch at bank 2.
  4. `reset halt`, `resume`, then `mww 0x40036400 0xCAFFEEEE` (a magic word; the file does not say what it means) and `mww 0xE000EDF0 0xA05F0000` (per the file's comment, clears `DHCSR.C_DEBUGEN`), then `shutdown`.

  — [ArduinoCore-zephyr variants/arduino_uno_q_stm32u585xx/flash_sketch.cfg](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/flash_sketch.cfg)
- **VERIFIED.** The UNO Q flash partitions in the Arduino overlay are `slot0_partition` "image-0" @ 0x10000 (768 KB), `bootanimation` @ 0xD0000 (192 KB), `user_sketch` @ 0x100000 (768 KB) and `storage_partition` @ 0x1C0000 (256 KB). — [ArduinoCore-zephyr UNO Q overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay)
- **VERIFIED.** `boards.txt` has `unoq.upload.tool=remoteocd`, `unoq.upload.tool.network=remoteocd_network`, `unoq.menu.link_mode.static.upload.extension=bin-zsk.bin`, `unoq.upload.target=stm32u585zitxq` and USB VID:PID 0x2341:0x0078. — [ArduinoCore-zephyr boards.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/boards.txt)
- **VERIFIED.** Zephyr docs say:
  - "The QRB2210 microprocessor can act as an SWD debug adapter for the STM32U585." Debug with `adb forward tcp:3333 tcp:3333 && adb shell arduino-debug`, then `west debug -r openocd`.
  - "This interface is not yet integrated with the `west flash` command".
  - The default `flash` runner is `stm32cubeprogrammer` (with an external probe); `jlink` and `openocd` are alternatives.
  - The board "ships with a pre-installed loader for user sketches". Restore it with `adb shell arduino-cli burn-bootloader -b arduino:zephyr:unoq -P jlink`, or on the board `arduino-cli burn-bootloader -b arduino:zephyr:unoq -P jlink`.

  — [Zephyr UNO Q board docs](https://docs.zephyrproject.org/latest/boards/arduino/uno_q/doc/index.html)
- **VERIFIED.** Zephyr `board.cmake` notes "FIXME: openocd runner requires use of STMicro openocd fork". — [Zephyr board.cmake](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/board.cmake)
- **UNVERIFIED (forum reports).** On some 4 GB boards, App Lab uploads fail with "Cannot open LinuxGPIOD chip 1 for swdio". Forum logs show OpenOCD's linuxgpiod (libgpiod v2) identifying the STM32U585, and note that linuxgpiod "does not support configurable speed". — [Arduino forum: LinuxGPIOD chip 1](https://forum.arduino.cc/t/uno-q-4gb-applab-upload-fails-with-cannot-open-linuxgpiod-chip-1-for-swdio/1451347); [Arduino forum: unable to upload](https://forum.arduino.cc/t/unable-to-upload-sketch-on-arduino-uno-q/1432066)
- **UNVERIFIED (forum).** `west flash -r openocd` reportedly did not work for a Zephyr user, although a debug session did. — [Arduino forum: Zephyr flashing failure](https://forum.arduino.cc/t/uno-q-stm32u585-flashing-failure-with-zephyr/1431583)

### Inferences
- **Option A, overwrite everything** (unoq-rust style). Link at 0x08000000 for the full 2 MB and flash with probe-rs. The Arduino loader, boot animation and storage are erased, and App Lab sketches stop working until `burn-bootloader` is run. Simplest path, and fully reversible per the Zephyr docs.
- **Option B, keep the loader.** Build Rust as a raw `.bin` linked at 0x08100000 and push it as the "sketch" with remoteocd or OpenOCD. This is unlikely to work. The Arduino loader is a Zephyr image, and sketches use an Arduino-specific format (the `bin-zsk.bin` extension and an `imgtool` post-build step). I did not research the loader-to-sketch handoff ABI, and no source shows a bare-metal image working in the sketch slot.
- **Option C, stock OpenOCD with an ELF (constructed, untested).** This command omits the `reset_config srst_only ... connect_assert_srst` and `clock_config` steps that Arduino's cfg uses, and those may be needed. On the board, run `/opt/openocd/bin/openocd -s /opt/openocd -s /opt/openocd/share/openocd/scripts -f openocd_gpiod.cfg -c "init; reset halt; program /tmp/fw.elf verify reset; shutdown"`. This avoids installing probe-rs but loses defmt/RTT convenience (OpenOCD has `rtt` commands, but defmt decoding needs a host tool).
- Before restoring with `burn-bootloader` or using App Lab again, stop and remove `probe-rs serve` to avoid GPIO line contention. Also re-enable the Arduino services that unoq-rust disabled. unoq-rust's `remove` step does both.

### Gaps
- I did not read the board's `openocd_gpiod.cfg` (it lives in the board image under `/opt/openocd`, not in a repo I found), so the stock adapter config, pin offsets and SWD speed are not confirmed.
- I did not find what occupies 0x08000000-0x0800FFFF in stock firmware (a likely MCUboot or loader stub), nor what `filename0` is on a normal sketch upload.
- I did not find what `burn-bootloader -P jlink` actually invokes on the UNO Q: the "jlink" programmer name is reused, but on-board it presumably maps to OpenOCD/linuxgpiod. The `bootloader.hex` path in platform.txt is generic.
- `remoteocd_network` / ssh mode specifics were not read.

## 5. Rust on Zephyr (zephyr-lang-rust) as an alternative MCU path

### Takeaway
zephyr-lang-rust is the official Zephyr module for Rust apps. It is actively maintained (last push 2026-10-30, about 259 stars), and the `zephyr` crate is at 0.1.0 (2025-11-30). It describes itself as "under development" and "rather minimalistic". Nothing shows STM32U5 or UNO Q testing, and no source shows it coexisting with Arduino's prebuilt Zephyr loader/sketch model. The evidenced route replaces the Arduino core with a custom upstream-Zephyr build for `arduino_uno_q`, keeping Zephyr's drivers and devicetree. It is less mature than Embassy on this chip.

### Cited Findings
- **VERIFIED.** The README says: "The bindings to Zephyr for Rust are under development, and are currently rather minimalistic." Apps enable `CONFIG_RUST` and call `rust_cargo_application()` in `CMakeLists.txt`. The app is a `staticlib` with `zephyr = "0.1.0"`, an optional `zephyr-build = "0.1.0"` build-dependency (Kconfig export), and `#[no_mangle] extern "C" fn rust_main()` in a `#![no_std]` lib. The toolchain comes from rustup, and the target depends on the board. — [zephyr-lang-rust](https://github.com/zephyrproject-rtos/zephyr-lang-rust)
- **VERIFIED.** Repo metadata: default branch `main`, `pushed_at` 2026-10-30, 259 stars. — [GitHub API: zephyr-lang-rust](https://github.com/zephyrproject-rtos/zephyr-lang-rust)
- **VERIFIED.** The crates.io `zephyr` crate is at 0.1.0, updated 2025-11-30. — [crates.io zephyr](https://crates.io/crates/zephyr)
- **VERIFIED.** Upstream Zephyr has a board target `arduino_uno_q/stm32u585xx` with full DTS (clocks, LPUART1, SPI, ADC, LPTIM1 system timer). — [Zephyr UNO Q board docs](https://docs.zephyrproject.org/latest/boards/arduino/uno_q/doc/index.html); [Zephyr boards/arduino/uno_q](https://github.com/zephyrproject-rtos/zephyr/tree/main/boards/arduino/uno_q)
- **VERIFIED.** Arduino's core builds sketches against a prebuilt Zephyr loader (`arm-zephyr-eabi` toolchain, `imgtool` post-build, `bin-zsk.bin` sketches flashed at 0x08100000). — [ArduinoCore-zephyr boards.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/boards.txt); [flash_sketch.cfg](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/flash_sketch.cfg)

### Inferences
- **Two ways to use Rust on Zephyr.** Neither is "Rust inside Arduino's Zephyr core":
  1. Build a full Zephyr app (`west build -b arduino_uno_q` with `CONFIG_RUST=y`), flash it over the QRB2210 like any other image, and restore with `burn-bootloader`. This yields Zephyr's tested board drivers but immature Rust bindings, plus a west/CMake/Zephyr SDK toolchain on the build host.
  2. Write Arduino sketches in C++ that call Rust `staticlib` code. This is speculative and unsupported.
- **Comparison with Embassy.** The Embassy path has a working public UNO Q example (unoq-rust) and much less build tooling. It is the lower-risk Phase 2 choice. Zephyr-Rust is a fallback if Zephyr board drivers (camera, matrix, router UART config) are needed.

### Gaps
- No evidence of zephyr-lang-rust being built or tested for STM32U5, Cortex-M33 or the UNO Q.
- No source on whether Rust code can be linked into sketches built with Arduino's Zephyr core. How it would coexist with Arduino's core is undocumented.
- I did not determine the minimum Zephyr version, whether alloc is required, or the async/executor story.
- I did not establish whether `arduino-router` on Linux would talk to a Zephyr-Rust or Embassy firmware unchanged. Its wire protocol is covered by another researcher.

## 6. no_std MessagePack serialization options for the MCU

### Takeaway
`rmp` 0.8.15 is the safest no_std choice: low-level encode/decode, `std` is a default feature you can disable, and zero-copy decoding works without heap. `rmp-serde` 1.3.1 is **std-only**: it has no features and imports `std::` in `lib.rs`. `msgpacker` 0.7.2 is advertised as "a no-std msgpack implementation" with derive support, but its default features include `std` and `serde`, and the README's `alloc` feature is not in the published 0.7.2 feature map. `heapless` 0.9.4 provides fixed-capacity `Vec`/`String` buffers.

### Cited Findings
- **VERIFIED.** The rmp manifest has `[features] default = ["std"]`, `std = ["num-traits/std"]`. — [rmp Cargo.toml (docs.rs)](https://docs.rs/crate/rmp/latest/source/Cargo.toml.orig)
- **VERIFIED.** The rmp README claims "full control over the encoding/decoding process. `no-std` environments are supported" and "Zero-copy value decoding ... decode bytes from a buffer in a zero-copy manner, without any heap allocations." — [rmp README](https://github.com/3Hren/msgpack-rust/blob/master/rmp/README.md)
- **VERIFIED.** crates.io maximum stable versions (dates are crates.io `updated_at`): rmp 0.8.15 (2025-12-23), rmp-serde 1.3.1 (2025-12-23), msgpacker 0.7.2 (2026-10-03), heapless 0.9.4 (2026-11-18), serde 1.0.229 (2026-07-18). — crates.io API: [rmp](https://crates.io/crates/rmp), [rmp-serde](https://crates.io/crates/rmp-serde), [msgpacker](https://crates.io/crates/msgpacker), [heapless](https://crates.io/crates/heapless), [serde](https://crates.io/crates/serde)
- **VERIFIED.** The published rmp-serde 1.3.1 has an empty feature map, and its `lib.rs` starts with `use std::fmt::{self, Display, Formatter}; use std::str::{self, Utf8Error};`. It is not no_std. — [crates.io rmp-serde](https://crates.io/crates/rmp-serde); [rmp-serde src/lib.rs](https://github.com/3Hren/msgpack-rust/blob/master/rmp-serde/src/lib.rs)
- **CONTRADICTED (README vs published crate).**
  - msgpacker's README is titled "MessagePacker - a no-std msgpack implementation" and lists the features `alloc` ("Implements the functionality for `Vec`, `String`, and unlocks custom extensions"), `derive` and `std`.
  - The published 0.7.2 feature map is `default = ["derive","std","serde"]`, `derive`, `serde = ["dep:serde"]`, `std = ["serde?/std"]`, `strict`, with no `alloc` feature.
  - Its `serde` bridge "will incur performance overhead ... heap allocations for every element".

  — [msgpacker README](https://github.com/codx-dev/msgpacker/blob/main/README.md); [crates.io msgpacker 0.7.2](https://crates.io/crates/msgpacker)
- **VERIFIED.** unoq-rust already depends on `heapless = { version = "0.9", default-features = false }` and `static_cell = "2"`. Embassy's U5 examples use heapless 0.9 too. — [unoq-rust Cargo.toml](https://github.com/localcc/unoq-rust/blob/main/Cargo.toml); [examples/stm32u5/Cargo.toml](https://github.com/embassy-rs/embassy/blob/main/examples/stm32u5/Cargo.toml)

### Inferences
- **Recommended for an `arduino-router`-compatible MessagePack-RPC on the MCU.** Use `rmp = { version = "0.8.15", default-features = false }`:
  - Encode into a `heapless::Vec<u8, N>` or a `&mut [u8]` cursor with `rmp::encode::write_*`.
  - Decode with `rmp::decode::read_*` from `&[u8]`, borrowing strings and bins zero-copy.
  - No allocator needed.
- **serde-style derive without alloc.** No crate I could confirm offers serde-derive MessagePack without alloc. Options:
  - msgpacker with `default-features = false, features = ["derive"]` (alloc-free status unverified for 0.7.2);
  - writing small encode/decode functions by hand on top of rmp (small, predictable).
- Avoid rmp-serde on the MCU.

### Gaps
- No binary-size measurements found for rmp, msgpacker or serde-based options on thumbv8m.
- I did not confirm that msgpacker 0.7.2 builds with `--no-default-features` without alloc (its README and feature map disagree).
- I did not survey other no_std MessagePack crates beyond rmp, rmp-serde and msgpacker.
