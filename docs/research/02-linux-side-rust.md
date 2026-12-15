# 02: Phase 1 guide: Rust on the UNO Q's Linux side (QRB2210, Debian 13 arm64)

> **Board measurements, 2026-12-06:** the real board contradicts parts of this file. Kernel is `7.2.11-arduino1+` (Debian 13.8, image 20261109-806). MCU flash holds one Zephyr image from **0x08000000** (no separate loader at 0x08010000), with sketches at 0x080F0000 and 0x08100000. RDP 0, TZEN 0. See `backup/README.md` (from this folder: `../backup/README.md` for the report).

**Summary.** The board runs Debian 13 "trixie" arm64 (glibc 2.41), so any `aarch64-unknown-linux-gnu` binary linked
against glibc 2.41 or older loads. From this Mac the lowest-friction route is **cargo-zigbuild** with a glibc pin
(`--target aarch64-unknown-linux-gnu.2.28`): zig plus the Rust target, no container runtime. `cross` (the plan's
choice) needs Docker/Podman/Colima, is unreleased since 2023 and has an unclear arm64-host story. Deploy with `scp` +
`ssh`, run services as host systemd units beside App Lab, and reach the MCU through the stock router socket (`04`).

Research date 2026-12-06. Web research only; nothing was installed, built or run, and nothing was measured on a
real UNO Q.

Tags: **(verified)** primary source (official docs, crates.io, the project's own repo); **(verified, secondary)**
third-party blog or forum read in full; **(unverified)** snippet only or page not loaded; **(contradicted)**;
**(inference)**; **(untested)** for constructed commands and configs.

## Safety rules for Phase 1

- **ssh/scp is the default deploy path.** This Mac's Conduit rules list an Arduino ADB device (serial `<board-serial>`)
  as do-not-touch, and it is not confirmed to be the UNO Q. Any `adb` use needs the user's explicit approval and a
  confirmed serial, and must always pass `-s <serial>`.
- Community scripts call bare `adb` and `sshpass`; do not run them unmodified (see `05`).
- Never interpolate untrusted strings into shell commands. Note that `ssh host cmd args...` joins its arguments into
  one string that the **remote** shell parses again, so arguments must be quoted for that shell (the runner below
  does this).

## 0. This Mac today

| Item | State |
|---|---|
| Machine | Apple M4 |
| Rust | rustc 1.100.1 via rustup |
| Installed targets | `aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-pc-windows-msvc` |
| **Not** installed | docker, cross, colima, podman, zig, cargo-zigbuild, probe-rs |

So every option below needs at least one install; zigbuild needs the fewest.

## 1. Which glibc, which target

- **Board OS.** Debian 13 "trixie" arm64. (verified) [Debian guide](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/debian-guide/content.md), [Qualcomm QRB2210](https://www.qualcomm.com/internet-of-things/products/q2-series/qrb2210); "a genuine Debian 13 (Trixie)" with kernel 6.16 (verified, secondary) [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh).
- **glibc.** Debian trixie `libc6` is **2.41-12+deb13u5**, with an arm64 build. (verified for trixie, not measured
  on a board) [packages.debian.org libc6](https://packages.debian.org/trixie/libc6). Check on the board with
  `ldd --version` or `getconf GNU_LIBC_VERSION`.
- **Targets.** (verified) [rustc platform support](https://doc.rust-lang.org/rustc/platform-support.html)
  - `aarch64-unknown-linux-gnu`: "Tier 1 with Host Tools", kernel 4.1+, glibc 2.17+.
  - `aarch64-unknown-linux-musl`: "Tier 2 with Host Tools", musl 1.2.5.
- `rustup target add aarch64-unknown-linux-gnu` alone is not enough from macOS: you also need a Linux-aarch64 linker
  and C toolchain (zig, a container, or a VM). (inference from the cargo-zigbuild and cross docs)

**Recommendation (inference):** default to glibc (`-gnu`) pinned at 2.28. Any pin at or below 2.41 runs on trixie;
a low pin costs nothing for typical Rust code. Raise it only if a dependency needs newer symbols. Choose musl when you
want a binary that never depends on the board's libc; avoid it if you need glibc-only prebuilt libraries (ONNX
Runtime prebuilts, any Qualcomm SDK), and note that musl's allocator is slower for allocation-heavy code (a crate
allocator such as mimalloc or jemalloc mitigates it).

## 2. Toolchain options from an Apple Silicon Mac

| Option | Needs | glibc control | Status |
|---|---|---|---|
| **cargo-zigbuild (recommended)** | zig + `cargo-zigbuild` + rustup target | Explicit pin via triple suffix | Active: 0.24.1 (2026-11-04) (verified) [crates.io](https://crates.io/api/v1/crates?ids[]=cargo-zigbuild). Used by both FeurJak projects and Uno-Q-Flight-Sim (verified) |
| zigbuild + musl | as above + musl target | None needed (static) | (verified) [cargo-zigbuild README](https://github.com/rust-cross/cargo-zigbuild) |
| `cross` + container runtime | Docker >= 20.10 or Podman >= 3.4.0 (or Colima) | Image glibc 2.39 (main branch) | Last crates.io release 0.2.5 (2023-02-04); arm64 host support issue open (verified) |
| Linux VM (UTM, Lima, OrbStack) | VM + arm64 Debian 13 | Exact match (native build) | No UNO Q-specific source (inference) |
| Build on the board | rustup on the board | Exact match | Possible but slow; last resort (inference) |

### 2a. cargo-zigbuild (recommended)

Facts (verified) [cargo-zigbuild README](https://github.com/rust-cross/cargo-zigbuild):

- Install with `cargo install --locked cargo-zigbuild`, or `pip install cargo-zigbuild` (also installs `ziglang`).
  Zig can come from `pip3 install ziglang`. Docker images (`ghcr.io/rust-cross/cargo-zigbuild`) exist but are optional.
- Pin glibc by suffixing the triple: `--target aarch64-unknown-linux-gnu.2.17`. Without `--target` it falls back to
  a plain `cargo build`.
- "Zig v12 to v14 defaults to glibc 2.28."
- Caveats: `+crt-static` with a pinned glibc is unsupported (use musl for static); **invalid glibc versions produce
  no warning**; `zig cc` uses `-nostdinc` (system headers need explicit `CFLAGS`/`RUSTFLAGS`); with Zig 0.15+ bindgen
  crates may need clang 18+; some `compiler_rt` symbols may be missing; CPU features are not passed to clang.

Commands (untested):

```sh
rustup target add aarch64-unknown-linux-gnu
brew install zig                      # or: pip3 install ziglang
cargo install --locked cargo-zigbuild
cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.28
# output: target/aarch64-unknown-linux-gnu/release/<bin>   (suffix not in the dir name; confirm on first use)
```

Static musl variant (untested):

```sh
rustup target add aarch64-unknown-linux-musl
cargo zigbuild --release --target aarch64-unknown-linux-musl
```

Why `.2.28` and not `.2.41`: whether the installed zig accepts a `.2.41` suffix is unconfirmed, and invalid suffixes
fail silently. `.2.28` is zig's own default for 0.12-0.14 and runs on trixie. A `.2.36` pin (another common choice)
also runs on trixie. (inference)

Where zigbuild hurts (inference): C dependencies such as `ort` (ONNX Runtime), `v4l` built with bindgen, or OpenSSL.
Prefer pure-Rust crates (rustls, `tract`) to stay on zigbuild; fall back to `cross` or a VM when a dependency needs a
full Debian sysroot with `-dev` packages.

### 2b. cross + a container runtime

- Needs rustup plus Docker >= 20.10 or Podman >= 3.4.0; `CROSS_CONTAINER_ENGINE` selects the engine. (verified)
  [cross README](https://github.com/cross-rs/cross)
- The repo's target table lists `aarch64-unknown-linux-gnu` at **glibc 2.39** and `-musl` at musl 1.2.5 (main
  branch images; compatible with trixie's 2.41). Not confirmed that `cargo install cross` 0.2.5 pulls those images.
  (verified README) [cross README](https://github.com/cross-rs/cross)
- Latest crates.io release is **0.2.5 (2023-02-04)**; main-branch users install from git. (verified) [crates.io](https://crates.io/api/v1/crates?ids[]=cross)
- **Apple Silicon:** issue #751 "aarch64 host support" is **open**; PR #1597 ("Support linux/arm64/v8 for most
  Ubuntu-based images", Dec 2024) is linked but its merge state was not visible; duplicates were still filed in Jan
  2026. Workarounds: custom aarch64 images via `Cross.toml` `[target.<t>.image] toolchain = [...]`, or build images
  locally. (verified) [cross #751](https://github.com/cross-rs/cross/issues/751). A maintainer reportedly said "all
  our current images run with platform = linux/amd64" (unverified, snippet about 2023) [cross #1341](https://github.com/cross-rs/cross/issues/1341).
  If images are still amd64-only, they run under emulation on the M4 (inference).

Commands (untested):

```sh
# install a container runtime first (colima, or Docker Desktop); none is installed on this Mac
cargo install cross --git https://github.com/cross-rs/cross
cross build --release --target aarch64-unknown-linux-gnu
```

### 2c. Linux VM

Building natively inside an arm64 Debian 13 VM gives an exact glibc match with no cross toolchain. No UNO Q-specific
source covers it, and no build-time comparison of zigbuild vs cross vs VM on Apple Silicon was found. (inference)

### 2d. Building on the board

- CPU: 4x Cortex-A53 @ 2.0 GHz (verified) [Arduino UNO Q docs](https://docs.arduino.cc/hardware/uno-q/); RAM 2 or 4 GB
  LPDDR4, eMMC 16 or 32 GB (verified) [Qualcomm UNO Q page](https://www.qualcomm.com/developer/hardware/arduino-uno-q.md).
- Arduino recommends 4 GB for SBC use (verified) [Arduino UNO Q docs](https://docs.arduino.cc/hardware/uno-q/); its
  launch post says 2 GB suits "a single, dedicated, lightweight process" (unverified, snippet) [Arduino blog 2026-01-20](https://blog.arduino.cc/2026/01/20/arduino-uno-q-is-now-available-with-4gb-ram-and-32gb-storage/).
- About 1.7 GB visible and 0.4-0.5 GB used at idle on 2 GB (unverified, 403) [Hackster](https://www.hackster.io/vsupacha/arduino-uno-q-2gb-vs-4gb-any-difference-249c6b);
  root partition about 9.5-10 GB (unverified, snippet) [Arduino forum](https://forum.arduino.cc/t/increase-the-size-of-the-root-partition/1427105);
  SBC mode slow, 2 GB "just enough" (unverified, snippet) [Tom's Hardware](https://www.tomshardware.com/raspberry-pi/arduino-uno-q-review);
  desktop sluggish on 2 GB (verified, secondary) [raspberry.tips DE](https://raspberry.tips/arduino/arduino-uno-q-linux-ssh).
- App Lab's Docker containers are resident; a blog warns not to delete them. (verified, secondary) [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)
- If you must (inference, generic Rust knowledge): `cargo build -j1` or `-j2`, add swap or zram, avoid fat LTO on
  the board, and budget several GB of the root partition for rustup + registry + `target/`. No compile-time numbers
  exist for the UNO Q.

## 3. Deploy loop

### Access facts

- SSH: user `arduino`; enabled by App Lab's first setup or `arduino-app-cli system network-mode enable`; connect with
  `ssh arduino@<boardname>.local` or by IP. (verified) [SSH tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/ssh/ssh.md).
  Key login with `ssh-copy-id`; after a reflash, `ssh-keygen -R <boardname>.local`. (verified, secondary) [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh).
  Details and the pre-setup password conflict are in `01` section 4.
- adb over USB-C exists and is what Arduino's own tools use (`remoteocd ... -s <serial>`). (verified) [adb tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/adb/adb.md), [remoteocd board/adb.go](https://github.com/arduino/remoteocd/blob/main/board/adb.go). Blocked here pending approval.
- `hostname -I` inside a board shell shows its IPs. (verified, secondary) [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)
- Community practice: DragonWing-rs deploys MPU apps with zigbuild + `sshpass` scp/ssh (`make deploy APP=...`);
  unoq-starter-rs scp's to `/home/arduino/bin`. (verified) [DragonWing-rs](https://github.com/FeurJak/DragonWing-rs), [arduino-libraries-rust](https://github.com/FeurJak/arduino-libraries-rust)

### Simplest loop (untested)

```sh
cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.28
ssh arduino@<boardname>.local mkdir -p /home/arduino/bin      # once
scp target/aarch64-unknown-linux-gnu/release/<bin> arduino@<boardname>.local:/home/arduino/bin/
ssh -t arduino@<boardname>.local /home/arduino/bin/<bin>
```

Use `rsync -az` instead of `scp` for large or repeated deploys. Deploying to `/home/arduino/...` rather than `/tmp`
avoids the open question of whether `/tmp` is tmpfs or `noexec` on the board, and the userdata partition survives an
OS reflash that keeps user data (inference).

### Cargo runner (untested)

Cargo semantics (verified) [Cargo config reference](https://doc.rust-lang.org/cargo/reference/config.html):
`target.<triple>.runner` is invoked "with the actual executable passed as an argument" for `cargo run`, `cargo test`
and `cargo bench`; extra args follow; env form `CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUNNER`;
`target.<triple>.linker` maps to `-C linker`.

```toml
# .cargo/config.toml
[target.aarch64-unknown-linux-gnu]
runner = "scripts/unoq-run.sh"
```

```sh
#!/bin/sh
# scripts/unoq-run.sh <exe> [args...]   -- untested sketch
set -eu
host="${UNOQ_HOST:?set UNOQ_HOST, for example arduino@unoq.local}"
exe="$1"; shift
name=$(basename -- "$exe")
case "$name" in
  ''|*[!A-Za-z0-9._-]*) echo "refusing unusual binary name: $name" >&2; exit 2 ;;
esac
dest="/home/arduino/bin/$name"   # create /home/arduino/bin on the board once beforehand
scp -q -- "$exe" "$host:$dest"
# ssh concatenates its arguments into one string for the remote shell,
# so single-quote every argument before it crosses.
q() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"; }
cmd=$(q "$dest")
for a in "$@"; do cmd="$cmd $(q "$a")"; done
exec ssh -t -- "$host" "$cmd"
```

Open question: whether a plain `cargo run --target aarch64-unknown-linux-gnu` reuses the zig-built artifact or
rebuilds with the Mac's default linker (and fails), and whether cargo-zigbuild has `run`/`test` subcommands that
honour the runner. Setting `target.aarch64-unknown-linux-gnu.linker` to a zig-cc wrapper, or using `cross`, should
let Cargo link by itself (inference). Until tested, use the explicit three-line loop above.

If adb is approved later, the cable-only variant is `adb -s <serial> push <exe> /home/arduino/bin/` then
`adb -s <serial> shell /home/arduino/bin/<exe>`; never bare `adb`.

### Board quirk

Use `sudo halt` and wait 10-15 s to power down; `sudo shutdown -h now` reboots the board. (verified, secondary)
[raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)

## 4. Crates for the "real task" milestones

Versions and dates are crates.io values on 2026-12-06 (verified) from [batch 1](https://crates.io/api/v1/crates?ids[]=gpiocdev&ids[]=gpio-cdev&ids[]=axum&ids[]=actix-web&ids[]=candle-core&ids[]=linux-embedded-hal&ids[]=i2cdev&ids[]=flamegraph),
[batch 2](https://crates.io/api/v1/crates?ids[]=nokhwa&ids[]=ort&ids[]=spidev&ids[]=tflitec&ids[]=tokio&ids[]=samply&ids[]=tokio-serial&ids[]=rppal),
[batch 3](https://crates.io/api/v1/crates?ids[]=tract-onnx&ids[]=v4l&ids[]=tract-tflite&ids[]=linux-video).

| Area | Crate | Version (date) | Notes |
|---|---|---|---|
| Camera | `v4l` | 0.14.0 (**2023-05-12**) | ~1.25M recent downloads; old but widely used. Whether it builds without bindgen: not checked |
| Camera | `nokhwa` | 0.10.11 (2026-05-15) | Higher level; whether its V4L2 backend depends on `v4l`/bindgen: not checked |
| Camera | `linux-video` | 0.1.1 (2023) | Small |
| Inference | `tract-onnx`, `tract-tflite` | 0.23.11 (2026-11-27) | Pure Rust, active; best fit for zigbuild (inference) |
| Inference | `candle-core` | 0.11.1 (2026-10-31) | |
| Inference | `ort` | **2.0.0-rc.15** (2026-10-19), no stable release | Default `download-binaries` fetches Microsoft's CPU prebuilt and offers "no other execution providers as prebuilt binaries" (unverified for 2.0 RC; from 1.16.3 docs) [ort 1.16.3 build.rs](https://docs.rs/crate/ort/1.16.3/source/build.rs). Needs glibc; cross builds may need `ORT_LIB_LOCATION` (inference) |
| Inference | `tflitec` | 0.7.0 (2025-07) | Marginal (237 recent downloads) |
| Web API | `axum` | 0.8.9 (2026-04-14) | tokio-native; matches the router client stack (inference) |
| Web API | `actix-web` | 4.21.0 (2026-12-04) | |
| Runtime | `tokio` | 1.54.1 (2026-10-21) | |
| GPIO | `gpiocdev` (+ `gpiocdev-uapi` 0.7.0) | 0.8.0 (2025-11-19) | GPIO v2 uAPI |
| GPIO | `gpio-cdev` | 0.6.0 (**2023-09-12**) | Older |
| HAL | `linux-embedded-hal` | 0.5.0 (2026-08-24) | |
| SPI / I2C | `spidev` 0.7.1 (2025-10-31), `i2cdev` 0.6.2 (2025-11-11) | | |
| Serial | `tokio-serial` | 5.5.0 (2026-06-15) | |
| n/a | `rppal` | 0.22.1 | Raspberry Pi only; not applicable |

Inference hardware facts:

- QRB2210: Adreno 702 @ 845 MHz (OpenGL ES 3.1, OpenCL 2.0, Vulkan 1.1), Hexagon V66K DSP. Qualcomm's page says "AI
  models can run on the GPU and CPU" and lists **no NPU/HTP** and no AI SDK. (verified) [Qualcomm QRB2210](https://www.qualcomm.com/internet-of-things/products/q2-series/qrb2210)
- Qualcomm's Dragonwing docs describe SNPE/QNN on CPU/GPU/HTP for Dragonwing platforms generally, without naming
  QRB2210. (unverified for QRB2210) [Dragonwing docs](https://dragonwingdocs.qualcomm.com/Key-Documents/AI-Developer-Workflow/topic/run-models).
  A Radxa thread shows QNN HTP failing on a different Qualcomm chip. (verified, exists) [Radxa forum](https://forum.radxa.com/t/radxa-dragon-q6a-dragon-q6a-ubuntu-24-04-qnn-htp-backend-fails-with-qnn-open-0x80000600/30850)
- Qualcomm positions the MPU for "AI inference" and "edge AI prototyping" with sample apps and models. (verified) [Qualcomm UNO Q page](https://www.qualcomm.com/developer/hardware/arduino-uno-q.md)
- Mesa turnip provides Vulkan 1.0.318 on this GPU. (verified) [datasheet](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md)
- **Plan for CPU-only inference on 4x A53** with small int8 models; model choice matters more than runtime
  (inference). GPU backends for tract/candle on Adreno 702 were not checked.

Pin domains: UNO-header pins (D0-D21, Qwiic) belong to the **MCU**, so most shield-style I/O goes through the MCU and
the Bridge, not Linux GPIO. MPU GPIO is 1.8 V. (verified) [datasheet](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/datasheet/en-datasheet.md); see `01` section 2.
`gpiocdev`/`spidev`/`i2cdev` matter only for MPU-side pins (JMISC/JCTL) or USB peripherals (inference).

Containers vs host: App Lab containers do not see host devices unless listed under `devices:` (verified, forum)
[Arduino forum: custom bricks](https://forum.arduino.cc/t/uno-q-exploring-custom-bricks-and-app-lab-service-containers/1442898).
A native host binary has no such restriction beyond Unix permissions (inference).

## 5. Release profile and profiling

Cargo release defaults: `opt-level = 3`, `debug = false`, `strip = "none"`, `lto = false` (thin-local),
`panic = 'unwind'`, `incremental = false`, `codegen-units = 16`. Allowed: `lto` = `true`/`"fat"`, `"thin"`, `false`,
`"off"`; `strip` = `"none"`, `"debuginfo"`, `"symbols"`; `debug = "line-tables-only"` gives file/line backtraces;
tests, benches, build scripts and proc-macros ignore `panic`. (verified) [Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)

Suggested profiles (untested, not benchmarked):

```toml
[profile.release]
lto = "fat"            # or "thin" if link time on the M4 matters
codegen-units = 1
strip = "symbols"
opt-level = 3          # try "s" if binary size matters
panic = "unwind"       # keep; see below

[profile.profiling]
inherits = "release"
debug = "line-tables-only"
strip = "none"
```

- **Keep `panic = "unwind"`** (inference): `abort` shrinks the binary but a tokio service loses `JoinError`
  isolation for panicking tasks and `catch_unwind`. The Conduit repo forbids `abort` for this reason (its CLAUDE.md
  rule 5). Let systemd `Restart=` handle crashes, and measure before changing.
- `-C target-cpu=cortex-a53` may give small gains; default codegen is generic ARMv8-A, which the A53 runs. zigbuild
  does not pass CPU features to clang for C code. (inference + verified caveat)
- Profiling tools: Debian trixie `linux-perf` **6.12.118-1** (arm64) vs a 6.16 kernel, a version mismatch that
  generally still works (verified package) [packages.debian.org linux-perf](https://packages.debian.org/trixie/linux-perf);
  `flamegraph` 0.6.15 (2026-11-02) needs perf; `samply` 0.13.1 (2025-02-01). (verified) [crates.io flamegraph](https://crates.io/api/v1/crates?ids[]=flamegraph), [crates.io samply](https://crates.io/api/v1/crates?ids[]=samply)
- Simplest route (inference; untested): `sudo apt install linux-perf` on the board,
  `perf record -g --call-graph dwarf <bin>`, copy `perf.data` to the Mac, open with `samply import perf.data` or the
  Firefox Profiler. Check `kernel.perf_event_paranoid` and whether A53 hardware PMU events are exposed first.
- Performance claims need numbers measured on release builds on the board (Phase 4).

## 6. Running as a systemd service; App Lab coexistence

Facts:

- App Lab apps run as Docker containers; app files live in `~/ArduinoApps/`. (verified, secondary) [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)
- The router is a host unit, `arduino-router.service` (verified from the package; see `01` section 9), and
  `arduino-app-cli.service` runs as UID 1000 with `Wants=` on docker and the router. (verified) [arduino-app-cli debian/](https://github.com/arduino/arduino-app-cli/tree/main/debian/arduino-app-cli)
- `sudo arduino-linux-config` is the board's raspi-config equivalent. (verified, secondary) [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)
- Custom Bricks (App Lab 0.7, 2026-04-29) add services via `brick_config` + `brick_compose` (Docker Compose).
  (unverified, snippet) [Arduino blog](https://blog.arduino.cc/2026/04/29/arduino-app-lab-0-7-custom-bricks-are-here/).
  Forum: `brick_compose.yaml` services use `image`/`command`; host devices need `devices:`; native binaries run fine
  in brick containers; an earlier design used a host systemd service reached over HTTP alongside App Lab. (verified,
  forum, anecdotal) [Arduino forum](https://forum.arduino.cc/t/uno-q-exploring-custom-bricks-and-app-lab-service-containers/1442898)
- Prebuilt brick images under `ghcr.io/arduino/app-bricks/` (unverified, snippet) [forum](https://forum.arduino.cc/t/run-python-main-py-with-docker-after-uploading-sketch/1444534);
  bricks not rebuilt when the image source changes, arduino-app-cli #389 (unverified) [forum](https://forum.arduino.cc/t/ultralytics-yolo-fails-to-import-with-uno-q/1428488/15);
  custom bricks broke after App Lab 0.11.0 with "No such image" (unverified, low-reliability aggregator) [dredyson.com](https://dredyson.com/?p=208432).
- App Lab component repos are listed by Arduino support. (verified, exists) [Arduino support](https://support.arduino.cc/hc/en-us/articles/24358702846748-Code-repositories-for-Arduino-App-Lab-components), [arduino-app-cli](https://github.com/arduino/arduino-app-cli); container images overview (secondary) [DeepWiki](https://deepwiki.com/arduino/app-bricks-py/6-container-images).
- Containers reach the router through the `APP_SOCKET` environment variable in the Python bridge (verified)
  [app-bricks-py bridge.py](https://github.com/arduino/app-bricks-py/blob/main/src/arduino/app_utils/bridge.py); how
  it is mounted into containers is not documented in what was read.
- FeurJak's projects run a Rust daemon as a systemd service on the board, showing that pattern works (verified)
  [arduino-libraries-rust](https://github.com/FeurJak/arduino-libraries-rust).

Suggested host unit (untested):

```ini
# /etc/systemd/system/unoq-agent.service
[Unit]
Description=UNO Q Rust agent
After=arduino-router.service network-online.target
Wants=arduino-router.service

[Service]
User=arduino
ExecStart=/home/arduino/bin/unoq-agent
Restart=on-failure
RestartSec=2
Environment=ARDUINO_ROUTER_SOCKET=/var/run/arduino-router.sock
# Hardening: verify each one against device and socket access before keeping it.
NoNewPrivileges=yes
ProtectSystem=strict
PrivateTmp=yes
# Only if the agent reads /dev/video*:
SupplementaryGroups=video

[Install]
WantedBy=multi-user.target
```

Notes (inference unless tagged):

- systemd does not allow trailing comments on a value line, so keep comments on their own lines.
- `ProtectHome=read-only` would block a binary that writes under `/home/arduino`; add it only if the agent never does.
- Socket permissions for a non-root client are unknown. The router package creates a system group `arduino-router`
  (verified, [arduino-router debian/](https://github.com/arduino/arduino-router/tree/main/debian/arduino-router)); check
  `ls -l /var/run/arduino-router.sock` and add `SupplementaryGroups=` accordingly.
- Router restarts drop every client; the agent must reconnect and re-register (see `04`). `After=`/`Wants=` only help
  at boot.
- Coexistence risks: (1) two clients registering the same method name: the second gets "route already exists", so
  namespace methods (e.g. `rust/...`); (2) the MCU sketch is shared, and an App Lab upload replaces it, breaking
  methods the agent expects; (3) only one process can hold `/dev/video0`.
- Packaging the binary as a Brick is possible but adds Docker image builds, `devices:` entries and a socket mount to
  the loop. Prefer a host unit for Phase 1; revisit Bricks only if App Lab UI integration is required.
- The router is GPL-3.0-or-later; a separate process talking to it over a socket is generally not a derivative work
  (licensing inference, not legal advice).

## Open gaps

- Exact glibc on a shipping image (`ldd --version`); kernel version; default swap/zram (`swapon --show`, `zramctl`).
- Whether the installed zig accepts `.2.41`; whether `cargo run` works with zigbuild plus a runner.
- Whether cross-rs ships linux/arm64 images today (PR #1597 status).
- No build-time comparison of zigbuild, cross and VM on Apple Silicon; no on-board build measurements.
- Whether `/tmp` on the board is tmpfs or `noexec`; whether `adb shell` runs as root.
- `ort` prebuilt compatibility with zigbuild or musl (its platform page returned 403); QNN/SNPE/LiteRT delegate
  support on QRB2210; GPU inference from Rust on Adreno 702; any tract/candle/ort benchmark on A53.
- Camera path the board exposes (USB UVC vs MIPI-CSI) and `/dev/video*` names; `v4l`/`nokhwa` build features.
- Linux-visible `gpiochip`, `/dev/spidev*`, `/dev/i2c-*` nodes (`gpiodetect`, `ls /dev/spidev* /dev/i2c-*`).
- Whether perf gets A53 hardware PMU events; samply's aarch64 Linux support and `samply import` usage.
- How App Lab containers receive the router socket; the `brick_config` schema; current App Lab version and bug status.
- Router socket owner, group and mode.
- Whether the Arduino ADB device on this Mac (serial `<board-serial>`) is the UNO Q; adb stays off until approved.
