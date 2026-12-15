# 08: Sources

**Summary.** Every source URL cited in the four research notes (`notes/Rust on Arduino UNO Q/`), deduplicated
and grouped by type. All were fetched or attempted on **2026-12-06** unless a note says otherwise. GitHub links
without a commit hash were read on the default branch on that date and may have changed since. Sources that failed
to load, or that were seen only as search snippets, are marked, and claims resting on them carry an "(unverified)"
tag in documents 01-05.

Markers used below: **[failed: reason]** the page could not be read; **[snippet only]** only a search-engine summary
was seen; **[exists only]** the page was confirmed to exist but not read; **[secondary]** third-party, not an official
or project source. No marker means the page or file was read.

## 1. Arduino official documentation

Rendered docs and their GitHub sources (`arduino/docs-content`):

- https://docs.arduino.cc/hardware/uno-q/
- https://docs.arduino.cc/tutorials/uno-q/user-manual/ (rendered user manual; the GitHub source below was read)
- https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md
- https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md
- https://docs.arduino.cc/resources/datasheets/ABX00162-datasheet.pdf (the PDF text was not extractable by one
  researcher, image-only via fetch; the markdown source above was read instead)
- https://docs.arduino.cc/resources/schematics/ABX00162-schematics.pdf (49 pages; text extracted with PDFKit;
  two-column text interleaves, so some net-to-GPIO mappings could not be read)
- https://docs.arduino.cc/resources/pinouts/ABX00162-full-pinout.pdf [snippet only]
- https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/guides/single-board-computer/content.md
- https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/adb/adb.md
- https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/debian-guide/content.md
- https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/remote-access/remote-access.md
- https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/routerbridge-multilanguage/content.md
- https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/security-hardening-guide/content.md
- https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/ssh/ssh.md
- https://github.com/arduino/docs-content/blob/main/content/software/app-lab/2.configure/4.flash/flash.md
- https://github.com/arduino/docs-content/blob/main/content/software/app-lab/4.apps/1.about-apps/about-apps.md
- https://github.com/arduino/docs-content/blob/main/content/software/app-lab/5.bricks/1.about-bricks/about-bricks.md
- https://github.com/arduino/docs-content/blob/main/content/software/app-lab/6.bridge/2.bridge-api/bridge-api.md
- https://support.arduino.cc/hc/en-us/articles/24358702846748-Code-repositories-for-Arduino-App-Lab-components [exists only]

Arduino blog:

- https://blog.arduino.cc/2026/01/20/arduino-uno-q-is-now-available-with-4gb-ram-and-32gb-storage/ [snippet only]
- https://blog.arduino.cc/2026/04/29/arduino-app-lab-0-7-custom-bricks-are-here/ [snippet only; not fetched]

## 2. Arduino GitHub repositories

Latest tagged releases at research time (GitHub releases API): ArduinoCore-zephyr 1.1.0 (2026-10-29), arduino-router
v0.11.0 (2026-10-22), arduino-app-cli v0.14.1 (2026-11-05; v0.15.0-rc.3 tagged), remoteocd 0.1.0 (2026-03-23; 0.1.1
tagged), arduino-flasher-cli v0.5.4 (2026-09-23), app-bricks-py bricks/0.13.2 (2026-10-29), arduino-router-bridge-py
v0.5.3 (2026-12-02), Arduino_RouterBridge 0.4.4 (2026-10-19), Arduino_RPClite 0.4.0 (2026-11-26). Note: one research
note says arduino-router "has no published releases (121 commits, tags only)"; another lists v0.11.0 from the
releases API. The two readings were not reconciled.

arduino-router:

- https://github.com/arduino/arduino-router
- https://github.com/arduino/arduino-router/blob/main/README.md
- https://github.com/arduino/arduino-router/blob/main/main.go
- https://github.com/arduino/arduino-router/blob/main/internal/monitorapi/monitor-api.go
- https://github.com/arduino/arduino-router/blob/main/debian/Dockerfile
- https://github.com/arduino/arduino-router/tree/main/debian/arduino-router
- https://github.com/arduino/arduino-router/tree/main/debian/arduino-router/usr/lib/systemd
- https://github.com/arduino/arduino-router/tree/main/debian/arduino-router/usr/lib/systemd/system
- https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/usr/lib/systemd/system-generators/systemd-arduino-router.sh
  (read by one researcher; another note says it was not read)
- https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/usr/lib/systemd/system/arduino-router-serial.path
- https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/usr/lib/systemd/system/arduino-router-serial.service
- https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/var/lib/arduino-router/config/10-imola.conf

arduino-app-cli and App Lab components:

- https://github.com/arduino/arduino-app-cli
- https://github.com/arduino/arduino-app-cli/tree/main/debian/arduino-app-cli
- https://github.com/arduino/arduino-app-cli/blob/main/debian/arduino-app-cli/etc/needrestart/conf.d/arduino-adbd.conf
- https://github.com/arduino/arduino-app-cli/blob/main/debian/arduino-app-cli/etc/sudoers.d/20-arduino-ssh
- https://github.com/arduino/arduino-app-cli/blob/main/debian/arduino-app-cli/etc/systemd/system/arduino-avahi-serial.service
- https://github.com/arduino/arduino-app-cli/blob/main/debian/arduino-app-cli/usr/local/bin/arduino-passwd
- https://github.com/arduino/arduino-app-cli/blob/main/internal/orchestrator/sketch_flash.go
- https://github.com/arduino/arduino-app-cli/blob/main/internal/platform/platform.go
- https://github.com/arduino/app-bricks-py/blob/main/src/arduino/app_utils/bridge.py
- https://github.com/arduino/arduino-router-bridge-py/blob/main/README.md
- https://github.com/arduino/arduino-router-bridge-py/blob/main/src/arduino/router_bridge/connection.py
- https://github.com/arduino/arduino-router-bridge-py/blob/main/src/arduino/router_bridge/transport.py

ArduinoCore-zephyr:

- https://github.com/arduino/ArduinoCore-zephyr
- https://github.com/arduino/ArduinoCore-zephyr/blob/main/README.md
- https://github.com/arduino/ArduinoCore-zephyr/blob/main/boards.txt
- https://github.com/arduino/ArduinoCore-zephyr/blob/main/platform.txt
- https://github.com/arduino/ArduinoCore-zephyr/blob/main/programmers.txt
- https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay
- https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.conf
- https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/flash_sketch.cfg
- https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/scripts/set-to-ram-mode.sh

MCU libraries:

- https://github.com/arduino-libraries/Arduino_RouterBridge
- https://github.com/arduino-libraries/Arduino_RouterBridge/blob/main/library.properties
- https://github.com/arduino-libraries/Arduino_RouterBridge/blob/main/src/bridge.h
- https://github.com/arduino-libraries/Arduino_RouterBridge/blob/main/src/monitor.h
- https://github.com/arduino-libraries/Arduino_RPClite

Flashing tools and Yocto layer:

- https://github.com/arduino/remoteocd
- https://github.com/arduino/remoteocd/blob/main/README.md
- https://github.com/arduino/remoteocd/blob/main/flash.go
- https://github.com/arduino/remoteocd/blob/main/board/adb.go
- https://github.com/arduino/arduino-flasher-cli/blob/main/README.md
- https://github.com/arduino/meta-arduino/blob/master/meta-arduino-qcom/recipes-devtools/openocd/files/imola/openocd_gpiod.cfg
  (Yocto layer; the Debian image's copy was not read)
- https://github.com/arduino/meta-arduino/blob/master/meta-arduino-qcom/recipes-devtools/openocd/openocd_%25.bbappend
- https://github.com/arduino/meta-arduino/tree/master/meta-arduino-qcom/recipes-devtools/openocd/files/imola/bin
- https://github.com/arduino/meta-arduino/blob/master/meta-arduino-qcom/recipes-devtools/openocd/files/imola/bin/arduino-flash.sh

arduino-cli:

- https://github.com/arduino/arduino-cli/issues/3043 [snippet only]

## 3. Zephyr

- https://docs.zephyrproject.org/latest/boards/arduino/uno_q/doc/index.html
- https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/doc/index.rst
- https://github.com/zephyrproject-rtos/zephyr/tree/main/boards/arduino/uno_q
- https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi
- https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q.dts
- https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/board.cmake
- https://docs.zephyrproject.org/latest/services/llext/index.html
- https://github.com/zephyrproject-rtos/zephyr-lang-rust (also read through the GitHub API for metadata)

## 4. Embassy and probe-rs

Embassy (`main` branch unless the path names the `embassy-stm32-v0.6.0` tag):

- https://github.com/embassy-rs/embassy/blob/embassy-stm32-v0.6.0/embassy-stm32/Cargo.toml
- https://github.com/embassy-rs/embassy/blob/embassy-stm32-v0.6.0/embassy-stm32/src/rcc/u5.rs
- https://github.com/embassy-rs/embassy/tree/embassy-stm32-v0.6.0/embassy-stm32/src
- https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/Cargo.toml
- https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/CHANGELOG.md
- https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/src/icache.rs (404 at the v0.6.0 tag; exists on main)
- https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/src/lib.rs
- https://github.com/embassy-rs/embassy/blob/main/embassy-stm32/src/rcc/u5.rs
- https://github.com/embassy-rs/embassy/tree/main/examples/stm32u5
- https://github.com/embassy-rs/embassy/blob/main/examples/stm32u5/.cargo/config.toml
- https://github.com/embassy-rs/embassy/blob/main/examples/stm32u5/Cargo.toml
- https://github.com/embassy-rs/embassy/blob/main/examples/stm32u5/src/bin/usb_serial.rs

probe-rs (`master` unless a tag or commit is named):

- https://github.com/probe-rs/probe-rs/blob/master/README.md
- https://github.com/probe-rs/probe-rs/blob/master/CHANGELOG.md
- https://github.com/probe-rs/probe-rs/blob/master/probe-rs-linux/README.md
- https://github.com/probe-rs/probe-rs/blob/master/probe-rs/targets/STM32U5_Series.yaml
- https://github.com/probe-rs/probe-rs/blob/v0.32.0/probe-rs-tools/Cargo.toml
- https://github.com/probe-rs/probe-rs/releases
- https://github.com/probe-rs/probe-rs/releases/tag/v0.32.0
- https://github.com/probe-rs/probe-rs/pull/3986
- https://github.com/probe-rs/probe-rs/commit/cba6fbe71625e47ac72330f0fa942aac8f6f754c
- https://github.com/probe-rs/probe-rs/commits/master/probe-rs-linux
- https://github.com/probe-rs/probe-rs/commits/master/probe-rs-linux/src/linuxgpiod

## 5. Rust toolchain, Debian packages and protocol specs

- https://doc.rust-lang.org/rustc/platform-support.html
- https://doc.rust-lang.org/cargo/reference/config.html
- https://doc.rust-lang.org/cargo/reference/profiles.html
- https://github.com/rust-cross/cargo-zigbuild
- https://github.com/cross-rs/cross
- https://github.com/cross-rs/cross/issues/751
- https://github.com/cross-rs/cross/issues/1341 [snippet only; not fetched]
- https://packages.debian.org/trixie/libc6
- https://packages.debian.org/trixie/linux-perf
- https://github.com/msgpack-rpc/msgpack-rpc/blob/master/spec.md
- https://github.com/3Hren/msgpack-rust/blob/master/rmp/README.md
- https://github.com/3Hren/msgpack-rust/blob/master/rmp-serde/src/lib.rs
- https://github.com/codx-dev/msgpacker/blob/main/README.md

## 6. Crates and package registries

crates.io pages and API:

- https://crates.io/crates/arduino-router
- https://crates.io/api/v1/crates/arduino-router
- https://crates.io/crates/defmt
- https://crates.io/crates/embassy-executor
- https://crates.io/crates/embassy-stm32
- https://crates.io/crates/embassy-time
- https://crates.io/crates/heapless
- https://crates.io/crates/msgpacker
- https://crates.io/crates/probe-rs-tools
- https://crates.io/crates/rmp
- https://crates.io/crates/rmp-serde
- https://crates.io/crates/serde
- https://crates.io/crates/unoq-starter-mpu
- https://crates.io/api/v1/crates/unoq-starter-mpu
- https://crates.io/crates/zephyr
- https://crates.io/api/v1/crates/rmpv
- https://crates.io/api/v1/crates/rmp-rpc
- https://crates.io/api/v1/crates/dragonwing-rpc (returned "does not exist")
- https://crates.io/api/v1/crates?ids[]=cargo-zigbuild
- https://crates.io/api/v1/crates?ids[]=cross
- https://crates.io/api/v1/crates?ids[]=rmp-serde
- https://crates.io/api/v1/crates?ids[]=flamegraph
- https://crates.io/api/v1/crates?ids[]=samply
- https://crates.io/api/v1/crates?ids[]=gpiocdev&ids[]=gpio-cdev&ids[]=axum&ids[]=actix-web&ids[]=candle-core&ids[]=linux-embedded-hal&ids[]=i2cdev&ids[]=flamegraph
- https://crates.io/api/v1/crates?ids[]=nokhwa&ids[]=ort&ids[]=spidev&ids[]=tflitec&ids[]=tokio&ids[]=samply&ids[]=tokio-serial&ids[]=rppal
- https://crates.io/api/v1/crates?ids[]=tract-onnx&ids[]=v4l&ids[]=tract-tflite&ids[]=linux-video
- https://crates.io/api/v1/crates?q=msgpack-rpc&per_page=10&sort=recent-updates
- https://crates.io/search?q=unoq

docs.rs:

- https://docs.rs/crate/arduino-router/latest
- https://docs.rs/crate/rmp/latest/source/Cargo.toml.orig
- https://docs.rs/crate/ort/1.16.3/source/build.rs (old 1.16.3 docs, used because the current `ort` platform page
  failed; see section 10)

Other language registries:

- https://pub.dev/documentation/arduino_bridge/1.0.2/ (Dart)
- https://readme.hex.pm/arduino_router_bridge_ex/0.1.3 (Elixir)

## 7. Community repositories

Pinned commits are the ones the research read; later commits may exist.

localcc/unoq-rust (one commit, `51e6b7b`; `main` links point at the same tree):

- https://github.com/localcc/unoq-rust
- https://github.com/localcc/unoq-rust/commit/51e6b7b
- https://github.com/localcc/unoq-rust/blob/51e6b7b/README.md
- https://github.com/localcc/unoq-rust/blob/51e6b7b/.cargo/config.toml
- https://github.com/localcc/unoq-rust/blob/51e6b7b/Cargo.toml
- https://github.com/localcc/unoq-rust/blob/51e6b7b/flake.nix
- https://github.com/localcc/unoq-rust/blob/51e6b7b/nix/deploy.nix
- https://github.com/localcc/unoq-rust/blob/51e6b7b/src/main.rs
- https://github.com/localcc/unoq-rust/blob/main/.cargo/config.toml
- https://github.com/localcc/unoq-rust/blob/main/build.rs
- https://github.com/localcc/unoq-rust/blob/main/Cargo.toml
- https://github.com/localcc/unoq-rust/blob/main/flake.nix
- https://github.com/localcc/unoq-rust/blob/main/nix/deploy.nix
- https://github.com/localcc/unoq-rust/blob/main/src/main.rs

FeurJak (arduino-libraries-rust, arduino-uno-q-rust, DragonWing-rs):

- https://github.com/FeurJak/arduino-libraries-rust (redirects to the `-inactive-` repo below)
- https://github.com/FeurJak/arduino-libraries-rust-inactive-
- https://github.com/FeurJak/arduino-libraries-rust-inactive-/tree/4e58110
- https://github.com/FeurJak/arduino-libraries-rust-inactive-/blob/4e58110/README.md
- https://github.com/FeurJak/arduino-uno-q-rust
- https://github.com/FeurJak/arduino-uno-q-rust/blob/dc88306/scripts/flash.sh
- https://github.com/FeurJak/DragonWing-rs
- https://github.com/FeurJak/DragonWing-rs/commits/36dfd2f
- https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/README.md
- https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/Cargo.toml
- https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/Makefile
- https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/config/QRB2210_swd.cfg
- https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/config/dragonwing-spi-router.service
- https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/config/dragonwing-ble-bridge.service
- https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/config/west.yml
- https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/docker/Dockerfile
- https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/demos/mcu/rpc-server/Cargo.toml
- https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/demos/mcu/rpc-server/CMakeLists.txt
- https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/demos/mcu/rpc-server/prj.conf
- https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/scripts/setup-spi-buffer.sh
- https://github.com/FeurJak/DragonWing-rs/commit/bdfde1f
- https://github.com/FeurJak/DragonWing-rs/commit/01b10d6
- https://github.com/FeurJak/DragonWing-rs/blob/bdfde1f/crates/dragonwing-remote-iot/src/lib.rs

teenygrad/unoq-starter-rs:

- https://github.com/teenygrad/unoq-starter-rs
- https://github.com/teenygrad/unoq-starter-rs/commits/b548276
- https://github.com/teenygrad/unoq-starter-rs/blob/b548276/README.md
- https://github.com/teenygrad/unoq-starter-rs/blob/b548276/Makefile
- https://github.com/teenygrad/unoq-starter-rs/blob/b548276/.cargo/config.toml
- https://github.com/teenygrad/unoq-starter-rs/blob/b548276/mpu/Cargo.toml
- https://github.com/teenygrad/unoq-starter-rs/blob/b548276/mpu/src/main.rs
- https://github.com/teenygrad/unoq-starter-rs/blob/b548276/mcu/Cargo.toml
- https://github.com/teenygrad/unoq-starter-rs/blob/b548276/mcu/src/main.rs

manchoz (arduino-router crate, tactus):

- https://github.com/manchoz/arduino-router-rs
- https://github.com/manchoz/arduino-router-rs/commits/45b7b74
- https://github.com/manchoz/arduino-router-rs/blob/45b7b74/README.md
- https://github.com/manchoz/arduino-router-rs/blob/45b7b74/Cargo.toml
- https://github.com/manchoz/arduino-router-rs/blob/45b7b74/.github/upstream-versions.json
- https://github.com/manchoz/arduino-router-rs/blob/45b7b74/docs/arduino-q-interop.md
- https://github.com/manchoz/tactus

Other projects (README and file tree depth only):

- https://github.com/WeftOS/weftos-cogs
- https://github.com/WeftOS/weftos-cogs/blob/main/src/cogs/mcu-bridge/src/router.rs
- https://github.com/DAGS-data/ARQClaw
- https://github.com/DAGS-data/ARQClaw/blob/main/src/hardware/mod.rs
- https://github.com/SWCBTCKid/Uno-Q-Flight-Sim
- https://github.com/venkatmvr/unoq_food
- https://github.com/RecursiveIntell/tiered-edge-ai
- https://github.com/search?q=arduino-router.sock+language%3Arust&type=code (code search; hits listed by existence only)

## 8. Vendor pages (Qualcomm, ST, distributors)

- https://www.qualcomm.com/internet-of-things/products/q2-series/qrb2210
- https://www.qualcomm.com/developer/hardware/arduino-uno-q.md
- https://dragonwingdocs.qualcomm.com/Key-Documents/AI-Developer-Workflow/topic/run-models (general Dragonwing docs;
  does not name QRB2210)
- https://www.st.com/en/microcontrollers-microprocessors/stm32u585ai.html **[failed: timed out]**
- https://st.com/resource/en/application_note/an5347-introduction-to-arm-trustzone-features-on-stm32l5-stm32u5-and-stm32u3-mcus-stmicroelectronics.pdf [snippet only]
- https://community.st.com/t5/stm32-mcus/how-to-disable-trustzone-on-stm32u5-series/ta-p/49793 [snippet only]
- https://www.digikey.com/en/products/detail/stmicroelectronics/STM32U585AII6/18085520 [snippet only]
- https://docs.waveshare.com/Arduino-UNO-Q-02016/Hardware-Interfaces [snippet only] [secondary]

## 9. Forums, articles and other secondary sources

Arduino Forum (topic JSON read unless marked):

- https://forum.arduino.cc/t/rust-support-for-uno-q/1408881
- https://forum.arduino.cc/t/rust-libraries-for-arduino-uno-q-mcu-linux-rpc-communication/1435029
- https://forum.arduino.cc/t/uno-q-rust-client-for-arduino-iot-companion-app/1435870
- https://forum.arduino.cc/t/uno-q-4gb-applab-upload-fails-with-cannot-open-linuxgpiod-chip-1-for-swdio/1451347
- https://forum.arduino.cc/t/unable-to-upload-sketch-on-arduino-uno-q/1432066
- https://forum.arduino.cc/t/uno-q-stm32u585-flashing-failure-with-zephyr/1431583
- https://forum.arduino.cc/t/uno-q-exploring-custom-bricks-and-app-lab-service-containers/1442898
- https://forum.arduino.cc/t/increase-the-size-of-the-root-partition/1427105 [snippet only]
- https://forum.arduino.cc/t/rpc-bridge-from-linux-side-to-arduino-on-c/1409379 [snippet only]
- https://forum.arduino.cc/t/run-python-main-py-with-docker-after-uploading-sketch/1444534 [snippet only]
- https://forum.arduino.cc/t/ultralytics-yolo-fails-to-import-with-uno-q/1428488/15 [snippet only]

Other forums:

- https://forum.radxa.com/t/radxa-dragon-q6a-dragon-q6a-ubuntu-24-04-qnn-htp-backend-fails-with-qnn-open-0x80000600/30850 (existence and
  topic confirmed; about a different Qualcomm chip)

Articles and blogs [secondary]:

- https://mischianti.org/arduino-uno-q-bridge-how-python-and-the-stm32-sketch-talk-call-notify-provide/
- https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh
- https://raspberry.tips/arduino/arduino-uno-q-linux-ssh (German edition)
- https://www.tomshardware.com/raspberry-pi/arduino-uno-q-review [snippet only]
- https://www.hackster.io/news/taras-woronjanski-turns-to-the-zephyr-rtos-to-make-the-arduino-uno-q-a-little-rusty-10125eac7167
  **[failed: HTTP 403]** (cited in the original plan; article text and date unconfirmed)
- https://www.hackster.io/vsupacha/arduino-uno-q-2gb-vs-4gb-any-difference-249c6b **[failed: HTTP 403]** [snippet only]
- https://www.hackster.io/vsupacha/trying-python-arduino-with-arduino-uno-q-2fa4df [snippet only; not fetched; URL taken
  from a search result list]
- https://deepwiki.com/arduino/app-bricks-py/6-container-images [exists only] (AI-generated wiki, secondary)
- https://dredyson.com/?p=208432 [snippet only] (third-party aggregator, low reliability)

## 10. Failed fetches and non-source URLs

Failed or unusable:

| URL | Problem | Effect |
|---|---|---|
| https://www.hackster.io/news/taras-woronjanski-turns-to-the-zephyr-rtos-to-make-the-arduino-uno-q-a-little-rusty-10125eac7167 | HTTP 403 | FeurJak/Zephyr-Rust coverage unverified; repo read instead |
| https://www.hackster.io/vsupacha/arduino-uno-q-2gb-vs-4gb-any-difference-249c6b | HTTP 403 | 2 GB memory figures unverified |
| https://www.st.com/en/microcontrollers-microprocessors/stm32u585ai.html | Timed out | MCU ordering code (SMPS `Q` or not) unresolved |
| https://ort.pyke.io/setup/platforms | HTTP 403 | `ort` 2.0 prebuilt/zigbuild/musl compatibility unknown; old 1.16.3 docs used |
| https://github.com/AnomalyCo/DragonWing-rs.git | HTTP 404 (missing or private) | Clone URL in DragonWing-rs README and unit files is wrong; the real repo is FeurJak/DragonWing-rs |
| https://docs.arduino.cc/resources/datasheets/ABX00162-datasheet.pdf | Text not extractable for one researcher | Markdown source of the datasheet used instead |

URLs that appear in the notes as values, not as sources (not fetched):

- `https://downloads.arduino.cc/packages/package_zephyr_index.json`: the Boards Manager URL quoted from the user manual.
- `https://cloud.arduino.cc/installmobileapp?otp=XXXXXX&protocol=ws&ip=X.X.X.X&port=YYYY`: a QR URL template found in
  DragonWing-rs source at `bdfde1f`.

Also not in this list: the original plan's PDF (transcribed in `00-original-plan.md`) and the plan's own source list,
which is covered above (user manual, Hackster, unoq-rust, unoq-starter-mpu).

## Open gaps

- No ST primary document (datasheet, RM0456 reference manual, ordering table) was read; ST facts rest on snippets.
- No Qualcomm document specific to Arduino's Debian image (kernel, image version, release notes) was read.
- The Hackster articles remain unread; a browser fetch might succeed where the fetcher got 403.
- GitLab, Codeberg, Reddit, Discord and personal blogs were not searched for community projects.
- Default-branch GitHub sources can change; re-check pinned facts (link baud, flash layout, router flags) against
  tagged releases before relying on them.
