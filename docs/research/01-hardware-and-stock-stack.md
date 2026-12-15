# 01: Arduino UNO Q hardware and Arduino's stock software stack

> **Board measurements, 2026-12-06:** the real board contradicts parts of this file. Kernel is `7.2.11-arduino1+` (Debian 13.8, image 20261109-806). MCU flash holds one Zephyr image from **0x08000000** (no separate loader at 0x08010000), with sketches at 0x080F0000 and 0x08100000. RDP 0, TZEN 0. See `backup/README.md` (from this folder: `../backup/README.md` for the report).

**Summary.** The UNO Q pairs a Qualcomm Dragonwing QRB2210 (4x Cortex-A53, Debian 13 arm64) with an STM32U585
Cortex-M33 that owns the UNO headers, Qwiic and the LED matrix. The chips are joined by a UART (MCU LPUART1, Linux
`/dev/ttyHS1`) and an SPI bus (MCU SPI3), and Linux drives the MCU's SWD, BOOT0 and NRST lines on `gpiochip1`, so the
MCU is flashed from Linux with no external probe. Stock MCU firmware is a Zephyr loader plus an LLEXT sketch, flashed
by `remoteocd`/OpenOCD; Linux runs the Go `arduino-router` (which owns the UART), `arduino-app-cli` and Docker.

Research date: every source was read on 2026-12-06, from GitHub default branches unless a commit is named. Nothing
here was measured on a real board. Default branches are newer than the latest tags (ArduinoCore-zephyr 1.1.0,
arduino-router v0.11.0, arduino-app-cli v0.14.1, remoteocd 0.1.0/0.1.1, arduino-flasher-cli v0.5.4,
Arduino_RouterBridge 0.4.4, Arduino_RPClite 0.4.0), so a board on an older image may differ.

## Status tags and source keys

- **(verified)**: a primary source (official doc, vendor repo file, schematic) states it.
- **(verified, secondary)**: a third-party blog or forum states it; no primary source was read.
- **(unverified)**: search snippet only, a page that would not load, or not confirmed on hardware.
- **(contradicted)**: sources disagree; both sides are given.
- **(inference)**: reasoning from the sources, not stated by any of them.
- **(untested)**: a command or procedure constructed from the sources and never run.

Short keys used in this file:

| Key | Source |
|---|---|
| DS | UNO Q datasheet source, https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md (rendered PDF: https://docs.arduino.cc/resources/datasheets/ABX00162-datasheet.pdf) |
| UM | UNO Q user manual source, https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md (rendered: https://docs.arduino.cc/tutorials/uno-q/user-manual/) |
| SCH | Schematic, https://docs.arduino.cc/resources/schematics/ABX00162-schematics.pdf (page numbers are PDF pages) |
| ZB | Upstream Zephyr board, https://github.com/zephyrproject-rtos/zephyr/tree/main/boards/arduino/uno_q (rendered doc: https://docs.zephyrproject.org/latest/boards/arduino/uno_q/doc/index.html) |
| ZB-dtsi | https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi |
| ACZ | ArduinoCore-zephyr, https://github.com/arduino/ArduinoCore-zephyr |
| ACZ-overlay | https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay |
| IMOLA | arduino-router UNO Q drop-in, https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/var/lib/arduino-router/config/10-imola.conf |

## Project safety rules (read before touching a board)

- Every `adb` command must pass `-s <serial>`. Never run bare `adb <cmd>` and never pick "the first device".
- This Mac's Conduit project rules list an Arduino ADB device, serial `<board-serial>`, as **do-not-touch**. It is not
  yet confirmed that this device is the UNO Q. Any `adb` use against an Arduino board needs the user's explicit
  approval first, and the serial must be confirmed.
- Upstream docs (Zephyr, Arduino) and every community script read for this research call bare `adb`. Commands
  quoted below are rewritten to the `adb -s <serial>` form; scripts must be wrapped or fixed before use.
- Until adb is approved, **ssh/scp is the default access path**.
- Never interpolate untrusted strings into shell commands; pass arguments as arrays and quote fixed paths only.

## 1. Board specifications

### Linux side (MPU)

| Item | Value | Status and source |
|---|---|---|
| SoC | Qualcomm Dragonwing QRB2210, 4x Arm Cortex-A53 @ 2.0 GHz, 64-bit | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md), [UM](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md) |
| CPU naming | Qualcomm's spec table says "4-core Qualcomm Kryo (64-bit) @ Up to 2.0 GHz; Cache: L2 512 kB"; its overview says Cortex-A53 | (verified; minor naming conflict inside the Qualcomm page) [Qualcomm QRB2210](https://www.qualcomm.com/internet-of-things/products/q2-series/qrb2210) |
| GPU | Adreno 702 @ 845 MHz; OpenGL ES 3.1, Vulkan 1.1 (hardware), OpenCL 2.0 | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md), [Qualcomm](https://www.qualcomm.com/internet-of-things/products/q2-series/qrb2210) |
| GPU drivers | Mesa freedreno (GL/GLES) and turnip (Vulkan); "current driver implementation provides Vulkan 1.0.318" | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |
| DSP | Hexagon V66K | (verified) [Qualcomm](https://www.qualcomm.com/internet-of-things/products/q2-series/qrb2210) |
| ISP | Dual ISPs, 13 MP + 13 MP or 25 MP @ 30 fps | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |
| Video codecs | V4L2 at `/dev/video0` and `/dev/video1` | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |
| I/O | USB 3.1 with role switching, SDIO 3.0, 4-lane MIPI-CSI-2, 4-lane MIPI-DSI | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |
| MPU GPIO voltage | 1.8 V | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |
| Memory | LPDDR4X, 2 GB or 4 GB, single-rank, 32-bit. UM says "LPDDR4" (looser wording) | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md), [UM](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md) |
| Wireless | WCBN3536A (Qualcomm WCN3980): Wi-Fi 5 dual-band + Bluetooth 5.1; SDIO for Wi-Fi, UART for BT, shared PCB antenna | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |
| PMIC | **(contradicted)** DS says "PM4125 PMIC (PMIC1)" and "PM4125 LDO L15A"; UM says "Qualcomm PM4145". The JCTL pin map also says "PM4125 reset" | [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md), [UM](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md) |

### SKUs

| SKU | RAM | eMMC | Source |
|---|---|---|---|
| ABX00162 | 2 GB | 16 GB | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |
| ABX00173 | 4 GB | 32 GB | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |

- Arduino recommends the 4 GB variant for single-board-computer use. (verified) [Arduino UNO Q docs](https://docs.arduino.cc/hardware/uno-q/)
- On a 2 GB board, about 1.7 GB is visible to Linux and about 0.4-0.5 GB is used at idle. (unverified: search snippet; page returned 403) [Hackster 2GB vs 4GB](https://www.hackster.io/vsupacha/arduino-uno-q-2gb-vs-4gb-any-difference-249c6b)

### Real-time side (MCU)

- "ST STM32U585 (MCU) (MCU1), Arm Cortex-M33 up to 160 MHz ... 2 MB Flash, 786 kB SRAM". (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md); [ZB doc](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/doc/index.rst)
- **SRAM size (contradicted).** The datasheet says 786 kB; Zephyr's rendered page says "786 Kbytes" in one place
  and "768 KiB" in another ([Zephyr docs](https://docs.zephyrproject.org/latest/boards/arduino/uno_q/doc/index.html)).
  The probe-rs memory map gives SRAM 0x20000000-0x200C0000 (SRAM1 to 0x20030000, SRAM2 to 0x20040000, SRAM3 to
  0x200C0000), which is **768 KiB contiguous** ([probe-rs STM32U5_Series.yaml](https://github.com/probe-rs/probe-rs/blob/master/probe-rs/targets/STM32U5_Series.yaml)).
  A distributor listing (unverified, search summary) says 786 KB with ECC off and 722 KB with ECC on
  ([Digi-Key](https://www.digikey.com/en/products/detail/stmicroelectronics/STM32U585AII6/18085520)). Use 768 KiB
  for linker scripts until the ST reference manual is read.
- Flash: BANK_1 0x08000000-0x08100000 and BANK_2 0x08100000-0x08200000 (2 x 1 MB), plus OTP at 0x0BFA0000. (verified) [probe-rs STM32U5_Series.yaml](https://github.com/probe-rs/probe-rs/blob/master/probe-rs/targets/STM32U5_Series.yaml)

### Exact MCU part: the package and SMPS conflict

| Source | Part name given | What it implies |
|---|---|---|
| Schematic BOM, MCU sheet PDF p.19 (repeated p.43) | `STM32U585AII6TR_BGA169P` | UFBGA169 package, tape-and-reel; **no `Q`** suffix. (verified) [SCH](https://docs.arduino.cc/resources/schematics/ABX00162-schematics.pdf) |
| Upstream Zephyr pinctrl include | `st/u5/stm32u585aiixq-pinctrl.dtsi` | `Q` = SMPS variant (inference from ST naming). (verified file) [ZB-dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi) |
| Zephyr J-Link runner | `--device=STM32U585AI` | 169-ball AI family. (verified) [ZB board.cmake](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/board.cmake) |
| ArduinoCore-zephyr `boards.txt` | `unoq.upload.target=stm32u585zitxq`, `unoq.bootloader.target=stm32u585zitxq` | `ZI` = LQFP144 (inference from ST naming). (verified file) [ACZ boards.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/boards.txt) |
| probe-rs target | `STM32U585AI` with variants `STM32U585AIIx` and `STM32U585AIIxQ` | Both package variants modelled. (verified) [probe-rs STM32U5_Series.yaml](https://github.com/probe-rs/probe-rs/blob/master/probe-rs/targets/STM32U5_Series.yaml) |

Status: **(contradicted)**. Trust the schematic for the package (UFBGA169, "AI"). Whether the fitted part is the
SMPS `Q` variant is **unresolved**: the schematic string has no `Q`, Zephyr's pinctrl file does. The ST product
page timed out, so no ST ordering table was read ([ST STM32U585AI page](https://www.st.com/en/microcontrollers-microprocessors/stm32u585ai.html)).
Memory size is the same for all STM32U585xI variants; the conflict matters for regulator (LDO vs SMPS) setup and
pin availability. The community Embassy project drives PH10-PH12, consistent with the 169-ball package (inference).

### USB-C, power, buttons

- USB-C (JUSB1): USB 3.1 with role switching; DisplayPort Alt-Mode through an ANX7625 DSI-to-DP bridge (U3001);
  PD requests 5 V / 3 A only; DSI is shared with JMEDIA so only one display output is active; DP Alt-Mode reduces
  USB data speed; Q2801 can source VBUS from `5V_SYS` in host/OTG mode. (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md)
- arduino-cli's upload-port match for the UNO Q is VID:PID `0x2341:0x0078`. This is the match rule only, not the
  full USB descriptor set (adb, ACM and so on). (verified) [ACZ boards.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/boards.txt)
- Power inputs: USB-C VBUS 5 V up to 3 A; VIN 7-24 V (JMEDIA, JANALOG); `5V_SYS` pin (JANALOG, JMISC, JSPI);
  diode-ORed onto `5V_SYS`. PMIC LDO L15A gives 1.8 V; a buck gives `PWR_3P3V` for the STM32U585 and 3.3 V headers.
  (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md)
- Power button JBTN1: long press (>= 5 s) reboots Linux; it does not cut board power. (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md)
- Shutdown quirk: use `sudo halt` and wait 10-15 s; `sudo shutdown -h now` reboots the board. (verified, secondary) [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)

## 2. Header and pin ownership

"The STM32U585 manages ADC, PWM, CAN, the LED matrix, and the 3.3 V headers (JDIGITAL, JANALOG, JSPI, and Qwiic)."
"The MPU drives the MIPI-CSI-2 camera and MIPI-DSI display interfaces on JMEDIA, and the 1.8 V MPU (SoC) GPIO and
audio endpoints exposed on JMISC." (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md)

| Header / feature | Owner | Voltage | Notable pins | Status and source |
|---|---|---|---|---|
| JDIGITAL (D0-D13) | MCU | 3.3 V | D0 = PB7 (USART1_RX), D1 = PB6 (USART1_TX), D10 = PB9 (SPI2_SS), D11 = PB15 (SPI2_MOSI), D12 = PB14 (SPI2_MISO), D13 = PB13 (SPI2_SCK) | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |
| JANALOG | MCU | 3.3 V | A0/A1 = PA4/PA5; A4/A5 = PC1/PC0 (I2C3); pin 1 `BOOT` = MCU_BOOT0; pin 3 `RESET` = MCU_NRST | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |
| JSPI | MCU | 3.3 V | MISO = PC2, MOSI = PC3, SCK = PD1 (SPI2 alternate pins), NRST, `5V_SYS` | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |
| Qwiic | MCU | 3.3 V | PD13 (I2C4_SDA), PD12 (I2C4_SCL); I2C4 can be muxed to PF14/PF15 for JMISC | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md), [ZB-dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi) |
| LED matrix 8 x 13 (104 px, blue) | MCU | | Charlieplexed on PF0..PF10, scanned by TIM17 (`charlieplex-led-matrix`, 100 Hz refresh, 3 grayscale bits). Shows the boot logo for about 20-30 s during Linux startup | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md), [ZB-dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi) |
| RGB LEDs | 2 on MPU (`/sys/class/leds/`), 2 on MCU | | MCU LED3 on PH10/PH11/PH12, active-low; the core also lists PH13-PH15 as `builtin-led-gpios` | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md), [ZB-dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi), [ACZ-overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay) |
| JMEDIA | MPU | | MIPI-CSI-2 camera, MIPI-DSI display (DSI shared with USB-C DP), VIN | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |
| JMISC | Mixed | 1.8 V MPU + 3.3 V MCU | MPU GPIO and audio; also MCU SDMMC1, TRACE (PE2/PE3/PE5/PE6 = TRACE_CLK/D0/D2/D3), PSSI, I2C4, MCO/CRS_SYNC, OPAMP1 | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |
| JCTL (10-pin) | MPU | 1.8 V | SE4 UART console (pin 4 `SOC_SE4_TX`, pin 6 `SOC_SE4_RX`), forced USB boot input (`USB_BOOT`), PMIC reset, VBUS power-switch disable | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md), [UM](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md) |
| USB-C | MPU | | Data, PD, DisplayPort Alt-Mode | (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md) |

- MCU console: Zephyr `zephyr,console = &usart1` on PB6/PB7 (the D1/D0 header pins) at 115200. (verified) [ZB arduino_uno_q.dts](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q.dts).
  A Rust firmware that reuses D0/D1 as a user UART loses that console (inference).
- Arduino pin names, STM32 port names and Linux GPIO numbers are three separate numbering schemes. (unverified: pinout snippets) [Arduino full pinout PDF](https://docs.arduino.cc/resources/pinouts/ABX00162-full-pinout.pdf), [Waveshare hardware interfaces](https://docs.waveshare.com/Arduino-UNO-Q-02016/Hardware-Interfaces)

## 3. MPU <-> MCU wiring

Zephyr's board doc says "Internal UART and SPI buses connected to the QRB2210" and "Built-in CMSIS-DAP debug
adapter (through QRB2210)". (verified) [ZB doc](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/doc/index.rst)

| Link | MCU side | Linux side | Used by stock software? | Status and source |
|---|---|---|---|---|
| UART "router link" | **LPUART1**: TX PG7, RX PG8, RTS PG6, CTS PG5 (hardware flow control wired) | `/dev/ttyHS1` (exclusively held by `arduino-router`) | Yes: `arduino,router-serial = <&lpuart1>` in the core; router opens `/dev/ttyHS1` | (verified) [ZB-dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi), [ACZ-overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay), [UM](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md), [IMOLA](https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/var/lib/arduino-router/config/10-imola.conf) |
| SPI | **SPI3**: SCK PG9, MISO PG10, MOSI PB5, NSS PG12; configured as `zephyr,spi-slave` (`CONFIG_SPI_SLAVE=y`) | spidev node not identified from Arduino sources | Configured in the core, but runtime use by stock components is **(unverified)**: `arduino-router` only opens a serial port | (verified wiring) [ZB-dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi), [ACZ-overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay), [ACZ variant .conf](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.conf) |
| SPI ready line | PG13 ("Internal SPI RDY", `control-gpios`) | | | (verified) [ACZ-overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay) |
| FORCED_USB_BOOT status | PG15 (`control-gpios`) | | | (verified) [ACZ-overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay) |
| SWDIO | MCU SWDIO via TXS0104E level shifter U1101 | `gpiochip1` line **25** (SoC GPIO_25) | Yes: OpenOCD `linuxgpiod` | (verified) [SCH](https://docs.arduino.cc/resources/schematics/ABX00162-schematics.pdf) p.7, p.9; [meta-arduino openocd_gpiod.cfg](https://github.com/arduino/meta-arduino/blob/master/meta-arduino-qcom/recipes-devtools/openocd/files/imola/openocd_gpiod.cfg) |
| SWCLK | MCU SWCLK via U1101 | `gpiochip1` line **26** (SoC GPIO_26) | Yes | (verified) same sources |
| BOOT0 | MCU BOOT0 via U1101; also JANALOG pin 1 | `gpiochip1` line **37** (SoC GPIO_37) | Router drives it low before start ("Put the micro in a ready state") | (verified) [SCH](https://docs.arduino.cc/resources/schematics/ABX00162-schematics.pdf), [IMOLA](https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/var/lib/arduino-router/config/10-imola.conf) |
| NRST | MCU NRST via U1101; also JANALOG pin 3 and JSPI | `gpiochip1` line **38** (SoC GPIO_38) | OpenOCD `srst`/`trst`; router pulses it on stop | (verified) same sources |
| "Linux ready" (purpose inferred) | MCU pin unknown | `gpiochip1` line **70** | Router sets 70=1 after ready, 70=0 on stop | (verified commands) [IMOLA](https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/var/lib/arduino-router/config/10-imola.conf); meaning is (inference) |

Notes:

- Schematic net names: `SOC_MCU_LPUART1_TX/RX/RTS/CTS`, `MCU_SPI3_CLK/MISO/CS_N/RDY`, `MCU_SPI3_MOSI_3P3V`; the
  SoC GPIO sheet labels them "UART To MCU" and "SPI To MCU", with `MCU_SPI3_MOSI_1P8V` through a TXS0101 (U1102).
  (verified) [SCH](https://docs.arduino.cc/resources/schematics/ABX00162-schematics.pdf) p.7, p.9, p.19
- The SoC GPIO numbers of the LPUART1 and SPI3 nets could not be read reliably (the PDF text interleaves
  columns). (unverified)
- SWDIO/SWCLK do not appear on any header: a datasheet search for "SWD" finds no SWDIO/SWCLK pin, and the
  schematic's off-sheet references route them only between the MCU and level-shifter sheets. (verified, moderate
  confidence) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md), [SCH](https://docs.arduino.cc/resources/schematics/ABX00162-schematics.pdf).
  The MCU sheet notes "SWD/JTAG 3.3V - if need SWD from MCU (need add level shift)" near test points
  TP2501-TP2506; whether those carry SWDIO/SWCLK for an external probe is unknown. The `TP_JTAG_*` points on p.8
  belong to the QRB2210's own JTAG.
- "Do not attempt to open `/dev/ttyHS1` (on Linux) or `Serial1` (on Arduino/Zephyr) in application code."
  (verified) [bridge-api.md](https://github.com/arduino/docs-content/blob/main/content/software/app-lab/6.bridge/2.bridge-api/bridge-api.md), [UM](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md)
- Line 37 is BOOT0 per the schematic and the router drop-in. Community notes that call `gpioset -c 1 37=0` "unknown"
  can be read as "hold BOOT0 low so the MCU boots from flash" (inference).

### Link baud rate (contradicted)

| Says 115200 | Says 1 Mbit/s |
|---|---|
| Router drop-in passes `--serial-baudrate 115200` ([IMOLA](https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/var/lib/arduino-router/config/10-imola.conf)) | A comment added to the core on 2026-12-02 ("uno_q: enable LPUART1 RX FIFO for the router link") reads "Router link at 1 Mbit/s: a byte lasts 10 us ... fifo-enable" ([ACZ-overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay)) |
| Arduino_RouterBridge `#define DEFAULT_SERIAL_BAUD 115200` ([bridge.h](https://github.com/arduino-libraries/Arduino_RouterBridge/blob/main/src/bridge.h)) | |
| Bridge API doc: "Leave `baud` at its default. The `arduino-router` service opens `/dev/ttyHS1` at 115200 bps" ([bridge-api.md](https://github.com/arduino/docs-content/blob/main/content/software/app-lab/6.bridge/2.bridge-api/bridge-api.md)) | |
| Zephyr DTS `&lpuart1 { current-speed = <115200>; }` ([ZB-dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi)) | |

A code search of ArduinoCore-zephyr and Arduino_RouterBridge found no `1000000` setting. Treat **115200 as the
shipped value** and 1 Mbit/s as possibly upcoming. Confirm on the board (for example `systemctl cat arduino-router` to read the effective flags; untested) before
relying on either.

## 4. Linux side: Debian, user, SSH, adb, console

- **OS.** Debian 13 "trixie", arm64. The Debian guide's `apt update` output shows `deb.debian.org/debian trixie`,
  `trixie-updates`, `trixie-backports`, `trixie-security`. (verified) [Debian guide](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/debian-guide/content.md); Qualcomm also says "Debian Trixie 13" (verified) [Qualcomm](https://www.qualcomm.com/internet-of-things/products/q2-series/qrb2210)
- **Kernel.** Qualcomm states kernel v6.16 for its QRB2210 Debian platform (verified as Qualcomm's statement, not
  Arduino's image) [Qualcomm](https://www.qualcomm.com/internet-of-things/products/q2-series/qrb2210); a blog shows
  `uname -a` with 6.16 (verified, secondary) [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh);
  a Hackster write-up reportedly shows Debian 13.1 and kernel 6.16.7 (unverified, not fetched) [Hackster](https://www.hackster.io/vsupacha/trying-python-arduino-with-arduino-uno-q-2fa4df).
- **User.** Pre-configured user `arduino` (UID 1000). (verified) [security hardening guide](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/security-hardening-guide/content.md)
- **Password before first setup (contradicted).**
  - Hardening guide: "The user does not have a password, and it is mandatory to set one on first access."
    [security hardening guide](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/security-hardening-guide/content.md)
  - adb tutorial: "If you have not set up your board prior to this via the Arduino App Lab, you may be required to
    provide a password, which is `arduino`." [adb tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/adb/adb.md)
  - SBC guide: default username `arduino`, user enters "a custom password" at first login. [SBC guide](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/guides/single-board-computer/content.md)
  - A blog also says the `arduino` password applies only until App Lab's first setup. (verified, secondary) [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)
- **Password change helper.** `/usr/local/bin/arduino-passwd` (reads stdin, `chpasswd` for UID 1000), with
  `sudoers.d/10-arduino-passwd`. (verified) [arduino-passwd](https://github.com/arduino/arduino-app-cli/blob/main/debian/arduino-app-cli/usr/local/bin/arduino-passwd)
- **SSH.** "During the first setup, Wi-Fi credentials are entered, and the board will automatically enable SSH."
  It can also be enabled from a shell with `arduino-app-cli system network-mode enable`. Connect with
  `ssh arduino@<boardname>.local` (mDNS) or by IP. (verified) [SSH tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/ssh/ssh.md); `network-mode <enable|disable>` and `status` (verified) [Debian guide](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/debian-guide/content.md)
- **Passwordless sudo for SSH and avahi.** `sudoers.d/20-arduino-ssh` reads `#1000 ALL=(ALL) NOPASSWD: ...` for
  `dpkg-reconfigure openssh-server` and `systemctl enable|start|disable|stop` of `ssh` and `avahi-daemon`. In sudoers,
  `#1000` is UID 1000, not a comment. (verified) [20-arduino-ssh](https://github.com/arduino/arduino-app-cli/blob/main/debian/arduino-app-cli/etc/sudoers.d/20-arduino-ssh)
- **Key login.** `ssh-copy-id arduino@<boardname>.local`; after a reflash, `ssh-keygen -R <boardname>.local`.
  (verified, secondary) [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)
- **Wi-Fi from a shell.** `sudo nmcli device wifi connect "SSID" password "password"`. (verified) [Debian guide](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/debian-guide/content.md)
- **adb.** The board exposes adbd over USB-C. The tutorial says to run `adb devices` (it can take up to a minute to
  appear) then `adb shell`; in this project that becomes `adb -s <serial> shell` after approval. (verified)
  [adb tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/adb/adb.md).
  The daemon is the systemd unit `adbd` (`sudo systemctl stop|start|disable|enable adbd`) (verified)
  [security hardening guide](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/security-hardening-guide/content.md);
  needrestart never restarts `adbd.service` (verified) [arduino-adbd.conf](https://github.com/arduino/arduino-app-cli/blob/main/debian/arduino-app-cli/etc/needrestart/conf.d/arduino-adbd.conf).
  Whether `adb shell` runs as `arduino` or root is (unverified).
- **Arduino's PC tooling uses adb with a serial.** Sketch upload is `remoteocd upload --adb-path ".../adb" -s
  "{serialNumber}" ...`, and remoteocd runs `adb -s <serial> shell ...` / `adb -s <serial> push ...`. (verified)
  [ACZ platform.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/platform.txt), [remoteocd board/adb.go](https://github.com/arduino/remoteocd/blob/main/board/adb.go)
- **First boot.** "In PC-hosted mode, a USB data connection is required for first-time setup. Afterwards you can
  use the Network target over LAN (SSH)." First boot takes about 20-30 s. (verified) [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md)
- **Linux host udev rules.** `60-arduino-zephyr.rules`, installed by `post_install.sh` from ArduinoCore-zephyr.
  (verified) [UM](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md). Not needed on macOS (inference).
- **Debug console.** 115200 bps, 1.8 V logic, JCTL pin 4 TX / pin 6 RX; shows SPL and U-Boot output and a login
  shell. A 3.3 V USB-UART adapter is the wrong level (inference from the 1.8 V spec). (verified) [UM](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md), [DS](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md)
- **OS updates.** `arduino-app-cli system update` updates both the OS and Arduino components. (verified)
  [security hardening guide](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/security-hardening-guide/content.md)
- **SBC mode.** Boots to a LightDM desktop for `arduino`; the desktop is sluggish on 2 GB. (verified) [remote-access tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/remote-access/remote-access.md); (verified, secondary) [raspberry.tips DE](https://raspberry.tips/arduino/arduino-uno-q-linux-ssh)
- **Storage.** The root partition is reportedly about 9.5-10 GB (unverified, forum snippet) [Arduino forum](https://forum.arduino.cc/t/increase-the-size-of-the-root-partition/1427105).
  A separate `userdata` partition is mounted at `/home/arduino` (verified) [App Lab flash guide](https://github.com/arduino/docs-content/blob/main/content/software/app-lab/2.configure/4.flash/flash.md).

## 5. Reflashing the OS image (EDL)

- Put the board into Qualcomm Emergency Download Mode (EDL): short the JCTL pins `GND` (upper row) and `USB_BOOT`
  (lower row) before connecting USB. Then run `./arduino-flasher-cli flash unoq`, or use App Lab's flasher. (verified)
  [App Lab flash guide](https://github.com/arduino/docs-content/blob/main/content/software/app-lab/2.configure/4.flash/flash.md)
- App Lab's flasher keeps the `userdata` partition (`/home/arduino`) by default; clear that option for a full reset.
  It needs at least 10 GB of free host disk. (verified) [App Lab flash guide](https://github.com/arduino/docs-content/blob/main/content/software/app-lab/2.configure/4.flash/flash.md)
- `arduino-flasher-cli`: `flash unoq`, `download unoq [--dest-dir]`, `cache list|clear`, or flash a local image
  path. (verified) [arduino-flasher-cli README](https://github.com/arduino/arduino-flasher-cli/blob/main/README.md)
- EDL reflashing restores the Linux side only. It is not shown to restore MCU flash (inference: the MCU is a
  separate chip flashed over SWD).

## 6. Stock MCU firmware: ArduinoCore-zephyr loader plus LLEXT sketch

- **Core.** "Arduino Core based on Zephyr+llext". The core produces a freestanding ELF "dynamically loaded by a
  precompiled Zephyr firmware, referred to as the `loader`"; [LLEXT](https://docs.zephyrproject.org/latest/services/llext/index.html)
  is the glue. FQBN `arduino:zephyr:unoq`, platform "Arduino UNO Q Boards". (verified) [ACZ README](https://github.com/arduino/ArduinoCore-zephyr/blob/main/README.md)
- **Board definition.** `unoq.build.zephyr_target=arduino_uno_q`, `unoq.build.variant=arduino_uno_q_stm32u585xx`,
  toolchain `arm-zephyr-eabi`; menus `link_mode` Dynamic/Static (static gives `bin-zsk.bin`) and `wait_linux_boot`
  = "Wait for Linux" / "Immediate" / "Wait for App"; upload tool `remoteocd` (network: `remoteocd_network`);
  `unoq.openocd_cfg=flash_sketch.cfg`; `unoq.upload.use_1200bps_touch=false`. There is no serial bootloader in the
  upload path. (verified) [ACZ boards.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/boards.txt)
- **Packaging.** `zephyr-sketch-tool` wraps the sketch into `*.elf-zsk.bin` (default) with `-prelinked` (static)
  and `-wait_for_app`/`-immediate`. (verified) [ACZ platform.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/platform.txt)
- **Arduino IDE.** Boards Manager URL `https://downloads.arduino.cc/packages/package_zephyr_index.json`, select
  "Arduino UNO Q Zephyr Core". (verified) [UM](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md)

### Stock flash layout (Arduino overlay)

| Partition | Offset (absolute address) | Size | Content |
|---|---|---|---|
| (not defined by the overlay) | 0x00000 (0x08000000) | 64 KB | **Unknown** on a stock board: upstream Zephyr reserves `boot_partition` (MCUboot) here; the Arduino overlay neither deletes nor redefines it |
| `slot0_partition` "image-0" | 0x10000 (**0x08010000**) | 768 KB | Zephyr loader |
| `bootanimation` | 0xD0000 (0x080D0000) | 192 KB | Boot animation for the LED matrix |
| `user_sketch` | 0x100000 (**0x08100000**, start of bank 2) | 768 KB | LLEXT sketch |
| `storage_partition` | 0x1C0000 (0x081C0000) | 256 KB | Storage |

(verified) [ACZ-overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay).
Upstream Zephyr's generic layout differs (`boot_partition@0` 64 KB "mcuboot", `slot0@0x10000` 416 KB,
`slot1@0x78000` 416 KB, `storage@0xe0000`, for TZEN=0); the Arduino overlay deletes and redefines `slot0`, `slot1`
and `storage` on purpose. (verified) [ZB arduino_uno_q.dts](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q.dts)

- **Sketch address (contradicted).** Arduino's Yocto helper `arduino-flash.sh` writes the sketch at `0x80F0000`
  ([meta-arduino arduino-flash.sh](https://github.com/arduino/meta-arduino/blob/master/meta-arduino-qcom/recipes-devtools/openocd/files/imola/bin/arduino-flash.sh));
  the current core's `flash_sketch.cfg` writes it at `0x8100000`, matching `user_sketch@0x100000`
  ([ACZ flash_sketch.cfg](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/flash_sketch.cfg)).
  `0x80F0000` falls inside the current `bootanimation` range, so the Yocto script probably targets an older layout.
- **MCU Zephyr config.** `CONFIG_LLEXT_HEAP_SIZE=256`, `CONFIG_HEAP_MEM_POOL_SIZE=32768`, `CONFIG_ARM_MPU=n`,
  `CONFIG_SPI_SLAVE=y`, `CONFIG_CAN_FD_MODE=y`, `CONFIG_STM32_BACKUP_SRAM=y`. (verified) [ACZ variant .conf](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.conf)
- **RAM-mode upload (unverified, current vs legacy).** `arduino-app-cli` has `legacyUploadSketchInRam` using
  `flash_mode=ram`, falling back to flashing an empty binary with `flash_mode=flash`
  ([sketch_flash.go](https://github.com/arduino/arduino-app-cli/blob/main/internal/orchestrator/sketch_flash.go));
  `SupportFlashToRam()` is true only for `arduino:zephyr:unoq` ([platform.go](https://github.com/arduino/arduino-app-cli/blob/main/internal/platform/platform.go));
  the core ships `scripts/set-to-ram-mode.sh` ([set-to-ram-mode.sh](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/scripts/set-to-ram-mode.sh)).
  The current `boards.txt` `unoq` block has no `flash_mode` menu, so which path a late-2026 board uses is unclear.
- **TrustZone.** Zephyr's layout comment assumes TZEN=0. Whether shipped boards set TZEN or RDP option bytes is
  unknown; see `03-mcu-rust-and-flashing.md`.

### Restoring the stock loader

- Zephyr's board doc: "The Arduino UNO Q comes with a pre-installed application that acts as a loader for user
  sketches ... If you overwrite this application, you can restore it later" with
  `arduino-cli burn-bootloader -b arduino:zephyr:unoq -P jlink`, either on the board or through adb (upstream text
  uses bare `adb shell ...`; in this project: `adb -s <serial> shell arduino-cli burn-bootloader -b arduino:zephyr:unoq -P jlink`,
  only after approval). (verified) [ZB doc](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/doc/index.rst)
- In the core, the `jlink` programmer maps to OpenOCD with `select_swd.cfg`, and the image is
  `{runtime.platform.path}/firmwares/{build.variant}/bootloader.hex`. (verified) [ACZ programmers.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/programmers.txt), [ACZ platform.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/platform.txt)
- **Programmer flag (contradicted).** An Arduino team member in a forum thread gave
  `arduino-cli burn-bootloader --fqbn arduino:zephyr:unoq --programmer openocd`. In that thread it failed ("verify
  failed in bank at 0x08000000", "clearing lockup after double fault") and staff offered no recovery beyond the
  seller; that board may have had an unrelated fault. (verified that the thread says this)
  [Arduino forum 1451347](https://forum.arduino.cc/t/uno-q-4gb-applab-upload-fails-with-cannot-open-linuxgpiod-chip-1-for-swdio/1451347).
  Reports of `-P jlink` failing with arduino-cli 1.3.0 are (unverified, search snippet) [arduino-cli #3043](https://github.com/arduino/arduino-cli/issues/3043).
- **Restore is documented, not guaranteed.** Test it once on a spare board before any team member overwrites MCU
  flash on a board they depend on (inference).

## 7. Stock flashing: remoteocd and on-board OpenOCD

- `remoteocd`: "Flexible firmware flashing for the Arduino UNO Q Microcontroller ... a versatile wrapper for
  OpenOCD"; modes are local (on the UNO Q), ADB over USB, and SSH. (verified) [remoteocd README](https://github.com/arduino/remoteocd/blob/main/README.md)
- It pushes files to `/tmp/remoteocd/`, then runs `/opt/openocd/bin/openocd -d2 -s /opt/openocd -s
  /opt/openocd/share/openocd/scripts -f openocd_gpiod.cfg -c "set filename0 <bin0>" -c "set filename1 <bin1>" ...
  -f <config>`. (verified) [remoteocd flash.go](https://github.com/arduino/remoteocd/blob/main/flash.go)
- Upload recipe: `"{path}/{cmd}" upload --adb-path "{runtime.tools.adb.path}/adb" -s "{upload.port.properties.serialNumber}"
  -f "{upload.artifacts.openocd_cfg}" "{upload.verbose}" "{upload.artifacts.loader}" "{upload.artifacts.sketch}"`;
  the network variant has a secret `password` field. (verified) [ACZ platform.txt](https://github.com/arduino/ArduinoCore-zephyr/blob/main/platform.txt)
- `flash_sketch.cfg` sequence: `reset_config srst_only srst_nogate srst_push_pull connect_assert_srst; init; reset halt;
  clock_config; flash info 0`; `flash write_image erase ${filename0}` (loader ELF, only if verify fails);
  `flash write_image erase ${filename1} 0x8100000 bin` (sketch, only if verify fails); `reset halt; resume`;
  `mww 0x40036400 0xCAFFEEEE` (a magic word the file does not explain); `mww 0xE000EDF0 0xA05F0000` (clears
  `DHCSR.C_DEBUGEN` per its comment); `shutdown`. (verified) [ACZ flash_sketch.cfg](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/flash_sketch.cfg)
- **OpenOCD adapter config** (Yocto layer, codename "imola"):
  ```
  adapter driver linuxgpiod
  adapter gpio srst 38 -chip 1
  adapter gpio swclk 26 -chip 1
  adapter gpio swdio 25 -chip 1
  adapter gpio trst 38 -chip 1
  transport select swd
  source [find stm32u5x.cfg]
  ```
  OpenOCD is built from a fork (`facchinm/OpenOCD`, branch `jomla`) with `--enable-linuxgpiod`. (verified for
  Yocto) [meta-arduino openocd_gpiod.cfg](https://github.com/arduino/meta-arduino/blob/master/meta-arduino-qcom/recipes-devtools/openocd/files/imola/openocd_gpiod.cfg), [openocd bbappend](https://github.com/arduino/meta-arduino/blob/master/meta-arduino-qcom/recipes-devtools/openocd/openocd_%25.bbappend).
  The Debian image evidently ships an equivalent `openocd_gpiod.cfg` under `/opt/openocd` (remoteocd calls it), but
  its contents on Debian were not read: **(unverified for Debian)**. Check with `cat` on the board.
- **On-board helpers (Yocto layer).** `arduino-debug` (OpenOCD GDB server, `reset_config srst_only srst_push_pull; init`),
  `arduino-reset` (`init; reset; shutdown`) and `arduino-flash`. (verified for Yocto) [meta-arduino imola bin/](https://github.com/arduino/meta-arduino/tree/master/meta-arduino-qcom/recipes-devtools/openocd/files/imola/bin).
  `arduino-debug` exists on the Debian image per the Zephyr doc and a community Makefile (verified,
  [ZB doc](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/doc/index.rst)).
- **Zephyr debug over adb.** Zephyr documents (upstream text, bare adb; do not run as-is) `adb forward tcp:3333 tcp:3333 && adb shell arduino-debug`, then
  `west debug -r openocd`; "This interface is not yet integrated with the `west flash` command". In this project:
  `adb -s <serial> forward tcp:3333 tcp:3333` and `adb -s <serial> shell arduino-debug`, only after approval.
  (verified) [ZB doc](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/doc/index.rst).
  Zephyr's `board.cmake` notes "FIXME: openocd runner requires use of STMicro openocd fork". (verified) [ZB board.cmake](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/board.cmake)
- **Known upload failures.** Some 4 GB boards fail App Lab uploads with "Cannot open LinuxGPIOD chip 1 for swdio";
  forum logs say linuxgpiod "does not support configurable speed". (unverified, forum reports)
  [forum 1451347](https://forum.arduino.cc/t/uno-q-4gb-applab-upload-fails-with-cannot-open-linuxgpiod-chip-1-for-swdio/1451347), [forum 1432066](https://forum.arduino.cc/t/unable-to-upload-sketch-on-arduino-uno-q/1432066).
  `west flash -r openocd` reportedly failed for one Zephyr user although debugging worked. (unverified) [forum 1431583](https://forum.arduino.cc/t/uno-q-stm32u585-flashing-failure-with-zephyr/1431583)

## 8. arduino-router and the Bridge libraries (overview)

Full protocol detail is in `04-rpc-link.md`. In brief:

- `arduino-router` is a Go MessagePack-RPC star router, GPL-3.0-or-later. Defaults from `main.go`: Unix socket
  `/var/run/arduino-router.sock` (env `ARDUINO_ROUTER_SOCKET` when the flag is unset), TCP listener off, monitor
  proxy `127.0.0.1:7500`, serial baud flag default 115200. (verified) [arduino-router README](https://github.com/arduino/arduino-router), [main.go](https://github.com/arduino/arduino-router/blob/main/main.go)
- The router owns `/dev/ttyHS1`; Linux apps connect to the socket. (verified) [UM](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md), [routerbridge-multilanguage tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/routerbridge-multilanguage/content.md)
- MCU side: `Arduino_RouterBridge` 0.4.4 (a Zephyr multithreading wrapper of `Arduino_RPClite` 0.4.0) offers
  `Bridge.call/notify/provide/provide_safe` and the `Monitor` proxy (`mon/*`). Included by default with Zephyr core
  0.55.0 or later. (verified) [Arduino_RouterBridge](https://github.com/arduino-libraries/Arduino_RouterBridge), [library.properties](https://github.com/arduino-libraries/Arduino_RouterBridge/blob/main/library.properties), [Arduino_RPClite](https://github.com/arduino-libraries/Arduino_RPClite), [bridge-api.md](https://github.com/arduino/docs-content/blob/main/content/software/app-lab/6.bridge/2.bridge-api/bridge-api.md)
- Linux side: Python `from arduino.app_utils import Bridge` over `arduino-router-bridge-py` (MPL-2.0). (verified)
  [app-bricks-py bridge.py](https://github.com/arduino/app-bricks-py/blob/main/src/arduino/app_utils/bridge.py), [arduino-router-bridge-py README](https://github.com/arduino/arduino-router-bridge-py/blob/main/README.md)
- Arduino's docs invite other languages and name Rust explicitly. (verified) [routerbridge-multilanguage tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/routerbridge-multilanguage/content.md)
- App Lab apps: `app.yaml` + `python/main.py` (+ optional `sketch/`); Bricks run as Docker containers managed by
  `arduino-app-cli`. (verified) [about-apps.md](https://github.com/arduino/docs-content/blob/main/content/software/app-lab/4.apps/1.about-apps/about-apps.md), [about-bricks.md](https://github.com/arduino/docs-content/blob/main/content/software/app-lab/5.bricks/1.about-bricks/about-bricks.md)

## 9. systemd services, and how to stop and restore them

### Stock units

| Unit | What it does | Restart | Status and source |
|---|---|---|---|
| `arduino-router.service` | `/usr/bin/arduino-router --unix-port /var/run/arduino-router.sock`, `WantedBy=multi-user.target`. On the UNO Q a generated drop-in adds the serial port and GPIO handling (below) | `Restart=always`, `RestartSec=3` | (verified) [arduino-router debian/](https://github.com/arduino/arduino-router/tree/main/debian/arduino-router) |
| UNO Q drop-in (`10-imola.conf`) | Copied into `arduino-router.service.d/` by the generator `/usr/lib/systemd/system-generators/systemd-arduino-router.sh` when the model (DMI product name or devicetree `compatible`) is "Imola". Adds `--serial-port /dev/ttyHS1 --serial-baudrate 115200`; `ExecStartPre=-/usr/bin/gpioset -c /dev/gpiochip1 -t0 37=0` (BOOT0 low); `--after-ready '/usr/bin/gpioset -c /dev/gpiochip1 -t0 70=1'`; `ExecStopPost` sets 70=0, then 38=0, then 38=1 (NRST pulse, "Restart the boot animation if the router is stopped") | | (verified) [systemd-arduino-router.sh](https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/usr/lib/systemd/system-generators/systemd-arduino-router.sh), [IMOLA](https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/var/lib/arduino-router/config/10-imola.conf) |
| `arduino-router-serial.path` | `PathExists=/dev/ttyGS0` (USB CDC gadget to the host PC, not the MCU link) | | (verified) [arduino-router-serial.path](https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/usr/lib/systemd/system/arduino-router-serial.path) |
| `arduino-router-serial.service` | `socat file:/dev/ttyGS0,raw,echo=0,b9600,crtscts=0 tcp:127.0.0.1:7500` (monitor proxy); `Requires=arduino-router.service` | `Restart=always` | (verified) [arduino-router-serial.service](https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/usr/lib/systemd/system/arduino-router-serial.service) |
| `arduino-app-cli.service` | `arduino-app-cli daemon --port 8800 --log-level error` as `User=1000`, `Group=arduino`; `After=`/`Wants=` `network-online.target docker.service arduino-router.service` | `Restart=always` | (verified) [arduino-app-cli debian/](https://github.com/arduino/arduino-app-cli/tree/main/debian/arduino-app-cli) |
| `arduino-avahi-serial.service` | One-shot before `avahi-daemon`, runs `/var/lib/arduino-app-cli/arduino-avahi-serial.sh` once (flag file) | | (verified) [arduino-avahi-serial.service](https://github.com/arduino/arduino-app-cli/blob/main/debian/arduino-app-cli/etc/systemd/system/arduino-avahi-serial.service) |
| `adbd.service` | adb daemon over USB-C | | (verified) [security hardening guide](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/security-hardening-guide/content.md) |
| `docker.service` | Runs App Lab Bricks; creates `172.x` interfaces | | (verified) [about-bricks.md](https://github.com/arduino/docs-content/blob/main/content/software/app-lab/5.bricks/1.about-bricks/about-bricks.md), [remote-access tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/remote-access/remote-access.md) |
| `ssh`, `avahi-daemon` | Remote access, mDNS | | (verified) [20-arduino-ssh](https://github.com/arduino/arduino-app-cli/blob/main/debian/arduino-app-cli/etc/sudoers.d/20-arduino-ssh) |

- Packaging: the `arduino-router` package `postinst` enables `arduino-router.service`,
  `arduino-router-serial.service` and `arduino-router-serial.path`; `prerm` disables them; it depends on `socat` and
  creates the group `arduino-router`. The `arduino-app-cli` package depends on `arduino-router` and `needrestart`,
  enables `arduino-app-cli` and `arduino-avahi-serial.service`, and loads AppArmor profile
  `/etc/apparmor.d/arduino-docker-profile`. (verified) [arduino-router debian/](https://github.com/arduino/arduino-router/tree/main/debian/arduino-router), [arduino-app-cli debian/](https://github.com/arduino/arduino-app-cli/tree/main/debian/arduino-app-cli)
- **Unit location (contradicted, docs vs package).** The user manual's debug recipe edits
  `/etc/systemd/system/arduino-router.service` to add `--serial-port /dev/ttyHS1 --serial-baudrate 115200 --verbose`
  ([UM](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md));
  the package ships the unit under `/usr/lib/systemd/system/` plus the generated drop-in
  ([arduino-router debian/](https://github.com/arduino/arduino-router/tree/main/debian/arduino-router)). The
  multilanguage tutorial's `sudo systemctl edit arduino-router.service` works with either layout
  ([tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/routerbridge-multilanguage/content.md)).
  The packaging commit "chore: use dropins to load service config (#41)" is dated 2026-02-19.
- **Router management** (verified) [UM](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md):
  `systemctl status arduino-router`, `sudo systemctl restart arduino-router`, `journalctl -u arduino-router -f`.
- **App control** (verified) [Debian guide](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/debian-guide/content.md), [UM](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md):
  `arduino-app-cli app list`, `arduino-app-cli app stop user:my-app`, `arduino-app-cli app start examples:blink`,
  `arduino-app-cli properties set default user:<NAME_OF_YOUR_APP>`.
- A blog advises not stopping `arduino-router` because it bridges Linux and the MCU, and not deleting App Lab's
  Docker containers. (verified, secondary) [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)

### Stop and restore sequence (untested)

Constructed from the unit files above; never run. Run on the board over ssh as `arduino`.

```sh
# 1. Stop any running App Lab app first (it holds Bridge registrations).
arduino-app-cli app list
arduino-app-cli app stop <app-id>

# 2. Stop and disable in this order: arduino-app-cli Wants= the router and both are Restart=always.
sudo systemctl disable --now arduino-app-cli
sudo systemctl disable --now arduino-router-serial.path arduino-router-serial.service
sudo systemctl disable --now arduino-router
# Optional: keep the router from being pulled back in by anything else.
sudo systemctl mask arduino-router

# 3. Optional: stop Docker if no Bricks are needed.
sudo systemctl disable --now docker docker.socket

# Keep adbd and ssh enabled for access.
```

Effects to expect:

- Stopping the router runs `ExecStopPost`, which drives line 70 low and **pulses MCU NRST** (line 38): the MCU
  reboots. A Rust daemon that takes over `/dev/ttyHS1` should expect a freshly reset MCU and may drive lines 37
  (BOOT0 low) and 38 (NRST) itself (inference).
- `arduino-app-cli` only `Wants=` the router by name; a differently named replacement unit would not be started
  by it (inference).

Restore (untested):

```sh
sudo systemctl unmask arduino-router          # only if it was masked
sudo systemctl enable --now arduino-router arduino-router-serial.path arduino-router-serial.service
sudo systemctl enable --now arduino-app-cli
sudo systemctl enable --now docker docker.socket   # only if it was disabled
```

Alternatively reinstall the `arduino-router` and `arduino-app-cli` `.deb` packages, whose `postinst` re-enables the
units (inference from the packaging). If MCU flash was overwritten, also restore the loader (section 6).

The community project unoq-rust disables exactly `arduino-router-serial.path`, `arduino-router.service` and
`arduino-router-serial.service` and re-enables them on removal; see `05-community-projects.md`. (verified)
[unoq-rust nix/deploy.nix](https://github.com/localcc/unoq-rust/blob/51e6b7b/nix/deploy.nix)

## Open gaps

- Whether the fitted MCU is the SMPS `Q` variant (`STM32U585AII6Q`) or the LDO part; no ST ordering table was read.
- SRAM: 786 kB (datasheet) vs 768 KiB (probe-rs memory map); confirm against RM0456.
- What sits at flash 0x08000000-0x0800FFFF on a stock board, and whether TZEN or RDP option bytes are set.
- Actual link baud on a current image (115200 shipped vs 1 Mbit/s comment).
- Whether any stock component uses SPI3; the Linux spidev node name for the SPI3 link; the SoC GPIO numbers of the
  UART and SPI nets; what MCU pin reads line 70.
- Contents of `openocd_gpiod.cfg` on the Debian image (only the Yocto copy was read).
- Kernel version, image version and release notes of Arduino's current Debian image; default swap/zram.
- adbd packaging and USB gadget configuration (`ttyGS0`), and whether `adb shell` runs as root.
- Whether `docker.service` is enabled by default; whether port 8800 is loopback or all interfaces.
- Whether TP2501-TP2506 expose STM32 SWD for an external probe.
- Whether `burn-bootloader` reliably restores the loader on current boards (one forum failure, one unverified
  arduino-cli issue).
- Whether the Arduino ADB device on this Mac (serial `<board-serial>`) is the UNO Q; adb stays off until the user
  approves and the serial is confirmed.
