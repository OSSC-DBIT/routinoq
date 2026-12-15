# Rust on the Linux side of the Arduino UNO Q (QRB2210, Debian arm64), cross-compiled from an Apple Silicon Mac

Research date: 2026-12-06. Web research only; nothing installed or run.

Tags used on each finding:
- **VERIFIED**: I fetched and read the page and it states the claim. A "(primary)" or "(secondary)" qualifier says whether the page is official (Arduino, Qualcomm, Debian, rust-lang, crates.io, the project's own repo) or a third-party blog or forum.
- **UNVERIFIED**: comes from a search-result snippet, a page that would not fetch, or an unfetched URL, or is not confirmed on the board.
- **CONTRADICTED**: sources disagree.

Nothing in these notes was measured on a real UNO Q.

Mac baseline (from the brief, not re-measured): Apple M4, rustc 1.100.1 via rustup. Installed targets are aarch64-apple-darwin, x86_64-apple-darwin and x86_64-pc-windows-msvc. Docker, cross, colima, podman, zig, cargo-zigbuild and probe-rs are not installed.

---

## Q1. Cross-compiling from macOS arm64 to the UNO Q, and which glibc to target

### Takeaway
The board runs Debian 13 "trixie", whose libc6 is 2.41. Any binary linked against glibc 2.41 or older will load. The lowest-friction route from this Mac is **cargo-zigbuild** with a conservative glibc pin, e.g. `cargo zigbuild --target aarch64-unknown-linux-gnu.2.28`. 2.28 is zig 0.12-0.14's default; any pin at or below 2.41 runs on trixie. It needs only zig plus `rustup target add aarch64-unknown-linux-gnu`, with no container runtime. For a fully static binary with no glibc dependence, `aarch64-unknown-linux-musl` (musl 1.2.5) also works with zigbuild. `cross` needs Docker, Podman or Colima. Issue #751, aarch64-host support, is still open; whether arm64 images ship today is unverified. If they don't, its amd64 images would run under emulation on an M4.

### Cited Findings
**Board OS and glibc**
- The UNO Q's Linux side is "a genuine Debian 13 (Trixie)" on arm64, and `uname -a` shows kernel 6.16. **VERIFIED (secondary blog, screenshot-based)**. [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)
- Qualcomm's QRB2210 product page cites "Debian Trixie 13" and "Linux kernel v6.16" for the developer platform. **VERIFIED**. [Qualcomm QRB2210](https://www.qualcomm.com/internet-of-things/products/q2-series/qrb2210)
- A Hackster write-up reportedly gives `/etc/debian_version` = 13.1 and kernel 6.16.7. **UNVERIFIED**: from a search summary only. The page was not fetched, and the URL is taken from the search result list. [Hackster](https://www.hackster.io/vsupacha/trying-python-arduino-with-arduino-uno-q-2fa4df)
- Debian trixie's `libc6` is **2.41-12+deb13u5**, and an arm64 build exists. **VERIFIED (primary) for trixie, not measured on the board**. [packages.debian.org libc6 (trixie)](https://packages.debian.org/trixie/libc6) Check on the board with `ldd --version` or `getconf GNU_LIBC_VERSION`.

**Rust targets**
- `aarch64-unknown-linux-gnu`: "Tier 1 with Host Tools", "ARM64 Linux (kernel 4.1+, glibc 2.17+)". **VERIFIED**. [rustc platform support](https://doc.rust-lang.org/rustc/platform-support.html)
- `aarch64-unknown-linux-musl`: "Tier 2 with Host Tools", "ARM64 Linux with musl 1.2.5". **VERIFIED**. [rustc platform support](https://doc.rust-lang.org/rustc/platform-support.html)
- `rustup target add aarch64-unknown-linux-gnu` alone is not enough from macOS. The std lib ships, but you also need a Linux-aarch64 linker and C toolchain. Zig, a cross GCC in a container, or a VM provides it. Inferred from the cargo-zigbuild and cross docs; I found no single statement of this.

**cargo-zigbuild**
- Install with `cargo install --locked cargo-zigbuild`, or `pip install cargo-zigbuild` (which also installs `ziglang`). Zig itself can also come from `pip3 install ziglang`. Docker images exist (`ghcr.io/rust-cross/cargo-zigbuild`) but are optional. **VERIFIED**. [cargo-zigbuild README](https://github.com/rust-cross/cargo-zigbuild)
- Pin glibc by appending the version to the triple: `cargo zigbuild --target aarch64-unknown-linux-gnu.2.17`. Without `--target` it falls back to a plain `cargo build`. **VERIFIED**. [cargo-zigbuild README](https://github.com/rust-cross/cargo-zigbuild)
- Zig's default glibc varies by release ("Zig v12 to v14 defaults to glibc 2.28"). **VERIFIED**. [cargo-zigbuild README](https://github.com/rust-cross/cargo-zigbuild)
- Caveats:
  - `+crt-static` together with a pinned glibc is unsupported; use `*-musl` for a static binary.
  - Invalid glibc versions produce no warning from cargo-zigbuild.
  - `zig cc` uses `-nostdinc`, so system headers and libraries need explicit `CFLAGS`/`RUSTFLAGS`.
  - With Zig 0.15+, bindgen crates may need clang 18+.
  - Some `compiler_rt` symbols may be missing.
  - CPU features are not passed to clang.
  **VERIFIED**. [cargo-zigbuild README](https://github.com/rust-cross/cargo-zigbuild)
- The current crates.io release is cargo-zigbuild **0.24.1** (updated 2026-11-04), so the tool is actively maintained. **VERIFIED**. [crates.io API](https://crates.io/api/v1/crates?ids[]=cargo-zigbuild)
- Both community Rust projects for the UNO Q cross-compile their Linux apps with cargo-zigbuild for `aarch64-unknown-linux-gnu`. **VERIFIED**. [arduino-libraries-rust (archived)](https://github.com/FeurJak/arduino-libraries-rust); [DragonWing-rs](https://github.com/FeurJak/DragonWing-rs)

**cross (cross-rs)**
- Needs rustup plus Docker >= 20.10 or Podman >= 3.4.0. `CROSS_CONTAINER_ENGINE` selects the engine. **VERIFIED**. [cross README](https://github.com/cross-rs/cross)
- The repo's target table lists `aarch64-unknown-linux-gnu` at **glibc 2.39** and `aarch64-unknown-linux-musl` at musl 1.2.5. **VERIFIED (repo README / main branch)**. [cross README](https://github.com/cross-rs/cross) 2.39 <= 2.41, so it is compatible with trixie. This table describes the main-branch images; I did not confirm that `cargo install cross` 0.2.5 pulls them.
- The latest crates.io release of `cross` is **0.2.5, dated 2023-02-04**. Main-branch users typically install from git. **VERIFIED**. [crates.io API](https://crates.io/api/v1/crates?ids[]=cross)
- Apple Silicon: issue #751, "aarch64 host support", is **open**. PR #1597 ("Support linux/arm64/v8 for most Ubuntu-based images", Dec 2024) is linked, but the fetched page did not show whether it merged. Duplicates were still being filed in Jan 2026. The issue's workarounds are custom aarch64 images via `Cross.toml` `[target.<t>.image] toolchain = [...]` and building images locally. **VERIFIED (primary)**. [cross #751](https://github.com/cross-rs/cross/issues/751)
- A maintainer comment says "all our current images run with platform = linux/amd64, not linux/arm64". **UNVERIFIED**: the quote comes from a search snippet about #1341 (2023), which was not fetched. [cross #1341](https://github.com/cross-rs/cross/issues/1341)
- Current arm64 image availability: **UNVERIFIED**.

**Linux VM**
- I found no UNO Q-specific source for building in a Linux VM (UTM, Lima, OrbStack). Building natively inside an arm64 Debian 13 VM would give an exact glibc match with no cross toolchain. That is an inference; see Gaps.

**Command summary (all inferred from the sources above; none tested)**
- zigbuild, glibc (recommended):
  ```sh
  rustup target add aarch64-unknown-linux-gnu
  brew install zig      # or: pip3 install ziglang
  cargo install --locked cargo-zigbuild
  cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.28
  ```
  Output goes to `target/aarch64-unknown-linux-gnu/release/<bin>`. The suffix is not part of the output directory name; verify that on first use.
- zigbuild, static musl:
  ```sh
  rustup target add aarch64-unknown-linux-musl
  cargo zigbuild --release --target aarch64-unknown-linux-musl
  ```
- cross:
  ```sh
  # install colima, or Docker Desktop
  cargo install cross --git https://github.com/cross-rs/cross
  cross build --release --target aarch64-unknown-linux-gnu
  ```
  Whether this uses native arm64 or emulated amd64 images is unverified.

### Inferences
- **Pick zigbuild for Phase 1.** It needs no daemon or VM, is fast on an M4, and gives an explicit glibc pin.
  - Use one conservative pin, `.2.28`, throughout. Any pin at or below the board's glibc (2.41 on trixie) works, and a low pin costs nothing for typical Rust code.
  - The brief's `.2.36` example also runs on trixie. 2.36 is, to my knowledge, bookworm's glibc; no source was fetched for that.
  - Only raise the pin if a dependency needs newer glibc symbols.
- Choose **musl** if you want binaries that never depend on the board's libc version, or easier `scp`-and-run. Trade-offs:
  - musl's malloc is slower for allocation-heavy code; mitigate with a crate allocator such as mimalloc or jemalloc.
  - musl binaries cannot dlopen glibc-only vendor libraries (ONNX Runtime prebuilts, any Qualcomm SDK). For the inference milestone, glibc is the safer default.
- C dependencies (`ort`'s ONNX Runtime, `v4l` via libv4l bindgen, OpenSSL) are where zigbuild gets painful. Prefer pure-Rust crates (rustls, `tract`, `v4l` without bindgen) to stay on zigbuild.
- `cross` is the fallback when a dependency needs a full Debian sysroot with `-dev` packages. On this Mac it also means installing a container runtime that is not set up today.

### Gaps
- The exact glibc version on a shipping UNO Q image was not measured. It is trixie 2.41 by inference; confirm with `ldd --version` on the board.
- Whether cross-rs now publishes linux/arm64 images, i.e. whether PR #1597 merged and shipped, could not be confirmed.
- Whether the installed zig version accepts a `.2.41` suffix (i.e. bundles glibc 2.41 stubs) is unconfirmed, and invalid suffixes fail silently. That is why the notes use `.2.28`.
- I found no source benchmarking zigbuild vs cross vs VM build times on Apple Silicon for this target.
- `ort`'s platform page (ort.pyke.io/setup/platforms) returned 403, so whether its prebuilt binaries work with zigbuild or musl is unknown.

---

## Q2. Building on the board itself

### Takeaway
On-device `cargo build` is possible: it is Debian arm64, so rustup works. But the board has 4x Cortex-A53 cores, only 2 GB or 4 GB of LPDDR4, and a small root partition, with App Lab's Docker containers already resident. Treat on-board builds as a last resort, for example for a crate that refuses to cross-compile. No published compile-time measurements exist.

### Cited Findings
- QRB2210 CPU:
  - Arduino's docs: quad-core Arm Cortex-A53 at 2.0 GHz. [Arduino UNO Q docs](https://docs.arduino.cc/hardware/uno-q/)
  - Qualcomm's overview also says Cortex-A53, but its spec table says "Qualcomm Kryo", up to 2.0 GHz, 512 kB L2. [Qualcomm QRB2210](https://www.qualcomm.com/internet-of-things/products/q2-series/qrb2210)
  - Tag: **VERIFIED, minor naming CONTRADICTED between Qualcomm's overview and spec table.**
- RAM and storage: "2GB or 4GB LPDDR4" and "16GB or 32GB* eMMC". **VERIFIED**. [Qualcomm UNO Q page](https://www.qualcomm.com/developer/hardware/arduino-uno-q.md)
- Arduino recommends the 4 GB variant for single-board-computer use. **VERIFIED**. [Arduino UNO Q docs](https://docs.arduino.cc/hardware/uno-q/)
- Arduino's 4 GB launch post says the extra RAM is "crucial to prevent slowdowns and crashes" with multiple simultaneous high-level processes. It says the 2 GB board is fine for "a single, dedicated, lightweight process". **UNVERIFIED** (search snippet). [Arduino blog, 2026-01-20](https://blog.arduino.cc/2026/01/20/arduino-uno-q-is-now-available-with-4gb-ram-and-32gb-storage/)
- On a 2 GB board, about 1.7 GB is visible to Linux and about 0.4-0.5 GB is used at idle. **UNVERIFIED** (search snippet; the page returned 403 to the fetcher). [Hackster 2GB vs 4GB](https://www.hackster.io/vsupacha/arduino-uno-q-2gb-vs-4gb-any-difference-249c6b)
- The root partition is reportedly about 9.5-10 GB, and forum users suggest moving Docker storage to the larger partition. **UNVERIFIED** (search snippet). [Arduino forum: root partition](https://forum.arduino.cc/t/increase-the-size-of-the-root-partition/1427105)
- Tom's Hardware review: "SBC mode" is slow, and 2 GB is "just enough to get things working". **UNVERIFIED** (snippet). [Tom's Hardware](https://www.tomshardware.com/raspberry-pi/arduino-uno-q-review)
- The desktop is sluggish on 2 GB ("mit 2 GB wird der Desktop zäh"). **VERIFIED (secondary blog)**. [raspberry.tips (DE)](https://raspberry.tips/arduino/arduino-uno-q-linux-ssh)
- Docker is present and App Lab containers run on the board. The author warns not to delete them even though they use storage. **VERIFIED (secondary blog)**. [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)

### Inferences
- These are generic Rust and arm64 knowledge, not UNO Q measurements:
  - rustc release and LTO builds of a tokio/axum/serde project are memory-hungry.
  - On a 2 GB board, use `cargo build -j1` or `-j2`, add a swap file or zram, and avoid fat LTO on-device.
  - A rustup toolchain plus the `~/.cargo` registry plus `target/` takes a significant share of a ~10 GB root partition.
  - No numbers were found; measure in Phase 4 if on-board builds are ever needed.
- The fast loop is: cross-compile on the M4, copy over USB or the network, and run.

### Gaps
- No source measured `cargo build` time or peak memory on a UNO Q, or on any QRB2210.
- No source documents default swap or zram on the UNO Q image; check with `swapon --show` and `zramctl`.
- The exact partition layout was not confirmed from a primary source.

---

## Q3. Deploy loop: ssh/scp/rsync, adb, cargo runner

### Takeaway
The board supports both SSH (user `arduino`, enabled by App Lab's first-run setup, mDNS `<boardname>.local`) and ADB over USB-C. A `.cargo/config.toml` `runner` pointing at a small script that copies with `scp` and runs with `ssh` makes `cargo run --target ...` deploy and execute in one step. ADB is the cable-only alternative, but on this Mac it must always be addressed with `-s <board-serial>`.

### Cited Findings
- SSH:
  - User is always `arduino`. The default password `arduino` applies only until App Lab's initial setup, which also enables SSH and Network Mode.
  - Connect with `ssh arduino@<boardname>.local`, or by IP if mDNS fails.
  - `ssh-copy-id arduino@<boardname>.local` sets up key login. After a re-flash, run `ssh-keygen -R <boardname>.local`.
  - **VERIFIED (secondary blog)**. [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)
- ADB:
  - Works over USB-C with no network: `adb devices` then `adb shell`. The board can take up to a minute to appear.
  - Linux hosts need App Lab's udev rules (`sudo ./post_install.sh`).
  - `hostname -I` inside `adb shell` shows the board's IPs.
  - **VERIFIED (secondary blog)**. [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)
- The DragonWing-rs repo deploys MPU apps over SSH/SCP (`make deploy APP=...`). Its predecessor requires `sshpass` for SSH deploy. MCU firmware is flashed over ADB (older repo) or OpenOCD (newer). **VERIFIED**. [DragonWing-rs](https://github.com/FeurJak/DragonWing-rs); [arduino-libraries-rust](https://github.com/FeurJak/arduino-libraries-rust)
- Cargo runner semantics (**VERIFIED**, [Cargo config reference](https://doc.rust-lang.org/cargo/reference/config.html)):
  - `target.<triple>.runner` makes Cargo invoke the runner "with the actual executable passed as an argument". This applies to `cargo run`, `cargo test` and `cargo bench`.
  - Extra arguments are passed after the configured args.
  - The env-var form is `CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_RUNNER`.
  - `target.<triple>.linker` maps to `-C linker`.
- Shutdown quirk: use `sudo halt` and wait 10-15 s; `sudo shutdown -h now` reboots the board. **VERIFIED (secondary blog)**. [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)

### Inferences
- Example runner. It is untested; it follows the documented runner contract.
  ```toml
  # .cargo/config.toml
  [target.aarch64-unknown-linux-gnu]
  runner = "scripts/unoq-run.sh"
  ```
  ```sh
  #!/bin/sh
  # scripts/unoq-run.sh <exe> [args...]
  set -eu
  host="${UNOQ_HOST:-arduino@unoq.local}"
  exe="$1"; shift
  scp -q "$exe" "$host:/tmp/"
  ssh -t "$host" "/tmp/$(basename "$exe")" "$@"
  ```
  The runner works when Cargo itself can link the target, e.g. with `target.aarch64-unknown-linux-gnu.linker` set to a zig-cc wrapper, or under `cross`.
- Safe loop with zigbuild, which needs no runner:
  ```sh
  cargo zigbuild --release --target aarch64-unknown-linux-gnu.2.28
  scp target/aarch64-unknown-linux-gnu/release/<bin> arduino@unoq.local:/tmp/
  ssh -t arduino@unoq.local /tmp/<bin>
  ```
  This can be wrapped in a `just`/`make` target or a cargo alias script.
- Use `rsync -az` instead of `scp` for larger deploys: it resends only changed bytes.
- ADB variant: `adb -s <board-serial> push <exe> /tmp/ && adb -s <board-serial> shell /tmp/<exe>`. Never use bare `adb`; this Mac has several ADB devices.

### Gaps
- **Project rule conflict.** The repo's `CLAUDE.md` and `CLAUDE.local.md` currently say the Arduino's ADB serial must never be addressed. That rule was written for the Conduit phone work. Until the user explicitly lifts or changes it for the UNO Q project, **ssh/scp is the default deploy path**, and any adb usage needs the user's approval.
- It is untested whether a plain `cargo run --target aarch64-unknown-linux-gnu` after `cargo zigbuild` reuses the zig-built artifact or rebuilds with the Mac's default linker and fails. It is also unconfirmed whether cargo-zigbuild provides `run`/`test` subcommands that honor `target.<t>.runner`. No fetched source covers either.
- I did not confirm whether `/tmp` on the board is tmpfs, or whether `noexec` applies.
- I did not confirm whether `adb shell` on the UNO Q runs as `arduino` or root.

---

## Q4. Talking to the stock Arduino bridge from Rust (Option A: arduino-router)

### Takeaway
`arduino-router` is a Go MessagePack-RPC broker (GPL-3.0-or-later). It owns the MCU UART (`/dev/ttyHS1`, 115200) and serves Linux clients on the Unix socket `/var/run/arduino-router.sock`, which official docs do not state. Any process that speaks MessagePack-RPC can connect, register methods with `$/register`, and call MCU-provided methods. In Rust, a brand-new unofficial crate, **`arduino-router` 0.1.4 (Nov 2026)**, already implements a tokio client with this default path. The fallback is a small hand-rolled client on `tokio::net::UnixStream` plus `rmpv`/`rmp-serde`. `rmp-rpc` has been dead since 2018.

### Cited Findings
**Router (official repo)**
- It "implements a MessagePack RPC Router", with a star topology and the router as the central node. Written in Go, with a `msgpackrpc` client package. License GPL-3.0 (`GPL-3.0-or-later`). The repo has no published releases (121 commits, tags only). **VERIFIED**. [arduino/arduino-router](https://github.com/arduino/arduino-router)
- Framing in the README: requests are `[REQUEST, msgid, method, params]`, e.g. `[REQUEST, 50, "$/register", ["ping"]]`. Responses are `[RESPONSE, msgid, error, result]`. The router remaps msgids so they don't collide across clients. **VERIFIED**. [arduino/arduino-router](https://github.com/arduino/arduino-router)
- Special methods: **VERIFIED**. [arduino/arduino-router](https://github.com/arduino/arduino-router)
  - `$/register <name>`: re-registering your own method is OK; another client's method errors.
  - `$/unregister <name>`
  - `$/reset`: drops all of your registrations.
  - `$/serial/open`, `$/serial/close`
  - `$/setMaxMsgSize <bytes>`
- The official README does not state the Unix socket path or a TCP port; the serial port is set with `-p PORT`. **VERIFIED (absence on README)**. [arduino/arduino-router](https://github.com/arduino/arduino-router)
- MessagePack-RPC spec: **VERIFIED**. [msgpack-rpc spec](https://github.com/msgpack-rpc/msgpack-rpc/blob/master/spec.md)
  - Request `[0, msgid(u32), method, params]`.
  - Response `[1, msgid, error, result]`.
  - Notification `[2, method, params]`.
  - The spec says nothing about stream framing; messages are not length-prefixed per the spec.
  - Inference: on the socket, messages are back-to-back MessagePack objects, so the reader needs a streaming decoder.

**Socket path, transport, limits (secondary)**
- Router started with `--unix-port /var/run/arduino-router.sock`; it listens there. MCU link is `/dev/ttyHS1` to STM32 LPUART1 at **115200 baud**. **VERIFIED (secondary blog, not an official doc; consistent with the crate below)**. [mischianti.org Bridge article](https://mischianti.org/arduino-uno-q-bridge-how-python-and-the-stm32-sketch-talk-call-notify-provide/)
- "Any Linux program that speaks MessagePack-RPC can use it, without App Lab." **VERIFIED (secondary blog, not an official doc)**. [mischianti.org](https://mischianti.org/arduino-uno-q-bridge-how-python-and-the-stm32-sketch-talk-call-notify-provide/)
- Message size is at most **256 bytes** per message. Python raises `ValueError` on oversize; the sketch's `notify` drops oversize messages silently. **VERIFIED (secondary blog, not an official doc)**. [mischianti.org](https://mischianti.org/arduino-uno-q-bridge-how-python-and-the-stm32-sketch-talk-call-notify-provide/) The official README's `$/setMaxMsgSize` suggests the limit is configurable. Whether it can be raised past the MCU library's buffer is unknown.
- Python `Bridge.call()` defaults to a 10 s timeout. Restarting the router "cuts every Bridge connection", and clients must reconnect and re-register. **VERIFIED (secondary blog, not an official doc)**. [mischianti.org](https://mischianti.org/arduino-uno-q-bridge-how-python-and-the-stm32-sketch-talk-call-notify-provide/)
- The router log shows a separate "monitor connection" accepted, which hints that several clients can be connected at once. Not stated as a rule. **UNVERIFIED**. [mischianti.org](https://mischianti.org/arduino-uno-q-bridge-how-python-and-the-stm32-sketch-talk-call-notify-provide/)
- Do not stop the `arduino-router` service: it bridges Linux and the MCU. **VERIFIED (secondary blog)**. [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)
- Direct serial access to the MCU requires stopping the router first. **UNVERIFIED (forum snippet)**. [Arduino forum](https://forum.arduino.cc/t/rpc-bridge-from-linux-side-to-arduino-on-c/1409379)
- Other-language clients also use the router's Unix socket:
  - Dart `arduino_bridge`: call/notify/provide, message types 0/1/2, 5 s default call timeout. [pub.dev arduino_bridge](https://pub.dev/documentation/arduino_bridge/1.0.2/)
  - Elixir `arduino_router_bridge_ex`. [hex.pm](https://readme.hex.pm/arduino_router_bridge_ex/0.1.3)
  - Tag: **VERIFIED (Dart page)**.
- MCU side: `Arduino_RouterBridge` acts as RPC client and/or server. **VERIFIED (exists)**. [Arduino_RouterBridge](https://github.com/arduino-libraries/Arduino_RouterBridge)

**Rust options**
- **`arduino-router` crate 0.1.4**. Repo: [github.com/manchoz/arduino-router-rs](https://github.com/manchoz/arduino-router-rs). Facts below are **VERIFIED** from [crates.io API](https://crates.io/api/v1/crates/arduino-router) and [docs.rs](https://docs.rs/crate/arduino-router/latest).
  - What it is: "Async MessagePack-RPC client, streaming codec, and virtual serial monitor for Arduino Router (Arduino_RouterBridge / Arduino_RPClite)". MIT OR Apache-2.0, MSRV 1.75.
  - Releases: first published 2026-11-27; latest 0.1.4 on 2026-11-29; **36 total downloads**. Published by an individual account. The README disclaims affiliation with Arduino and Qualcomm.
  - API:
    - `Client::connect_unix_default()` connects to `/var/run/arduino-router.sock`; `ARDUINO_ROUTER_SOCKET` overrides the path.
    - `client.call("add", (20, 22))` and `client.notify("led/blink", (true,))`.
    - `client.provide("math/div", |a: f64, b: f64| async move {...})` registers through `$/register`.
    - `ManagedClient` reconnects with exponential backoff.
    - `encode_frame` / `decode_frame` with `CodecLimits`.
    - `MonitorStream` connects to the router's `mon/*` API; the monitor defaults to TCP `127.0.0.1:7500`.
  - Features: `tokio` (default), `serde`, `tracing`.
- Core MessagePack crates, both **VERIFIED** from crates.io:
  - `rmpv` 1.3.1, updated 2025-12-23, ~10.9M recent downloads. [crates.io rmpv](https://crates.io/api/v1/crates/rmpv)
  - `rmp-serde` 1.3.1, updated 2025-12-23, ~35.9M recent downloads. [crates.io API](https://crates.io/api/v1/crates?ids[]=rmp-serde)
  - Both come from the `3Hren/msgpack-rust` repo and are actively maintained.
- `rmp-rpc` ("msgpack-rpc client and server based on tokio"): last release 0.3.0 on **2018-10-09**, 145 recent downloads. It predates tokio 1.x, so it is effectively dead. **VERIFIED**. [crates.io rmp-rpc](https://crates.io/api/v1/crates/rmp-rpc)
- Other msgpack-rpc crates:
  - `mrpc` 0.1.0 (2026-07, 55 downloads) is tiny and unproven.
  - `nvim-rs` 0.10.0 is a msgpack-rpc client, but specific to Neovim.
  - **VERIFIED**. [crates.io search](https://crates.io/api/v1/crates?q=msgpack-rpc&per_page=10&sort=recent-updates)
- The community repos are **not** Option A clients:
  - Both `arduino-libraries-rust` (now archived) and its successor `DragonWing-rs` replace the stock stack. They use their own SPI router daemon (`/tmp/arduino-spi-router.sock`, `dragonwing-spi-router`) and Rust/Zephyr MCU firmware.
  - Neither talks to `/var/run/arduino-router.sock`.
  - **VERIFIED**. [arduino-libraries-rust](https://github.com/FeurJak/arduino-libraries-rust); [DragonWing-rs](https://github.com/FeurJak/DragonWing-rs); [forum announcement](https://forum.arduino.cc/t/rust-libraries-for-arduino-uno-q-mcu-linux-rpc-communication/1435029)

### Inferences
- Option A in Rust needs about 150-300 lines, or zero if you adopt the `arduino-router` crate:
  1. `tokio::net::UnixStream::connect("/var/run/arduino-router.sock")`.
  2. Write `rmpv::Value::Array` frames.
  3. Read with a streaming decoder: buffer bytes, attempt `rmpv::decode::read_value` on a cursor, and keep the remainder on `UnexpectedEof`.
  4. Keep a `HashMap<u32, oneshot::Sender>` for pending calls.
  5. Send `$/register` for methods the MCU may call.
- The crate is 9 days old with 36 downloads. Treat it as a reference implementation to read or vendor, or pin exact versions; do not rely on it as a stable dependency. Its MIT/Apache license allows vendoring.
- The router is GPL-3.0, but talking to it over a socket does not make the Rust binary a derivative work. It is a separate process. This is a general licensing inference, not legal advice.
- The 256-byte message limit and the 115200-baud UART bound any Linux-to-MCU throughput to roughly 11 KB/s raw. Bulk data (camera frames, model outputs) must stay on the Linux side. Inference from the baud rate.
- The socket's owner, group and mode determine whether a systemd service running as `arduino` (not root) can connect. Check with `ls -l /var/run/arduino-router.sock`.

### Gaps
- No official Arduino document stating the socket path, permissions or the multi-client guarantee was found. The evidence is secondary sources plus the community crate's default.
- I did not confirm how App Lab containers reach the socket (bind-mount path).
- I did not confirm whether `$/setMaxMsgSize` can raise the 256-byte limit end to end.
- I did not read the `arduino-router` crate's source; its dependency list (which msgpack crate it uses) is unconfirmed.

---

## Q5. Linux-side crates for the "real task" milestones

### Takeaway
The candidates:
- **Camera:** `v4l` (pure-ish V4L2, old but widely used) or `nokhwa` (higher level).
- **Inference on QRB2210:** start CPU-only with **`tract`** (pure Rust, ONNX and TFLite, active), or `candle`. Qualcomm's own page says models run on "GPU and CPU" and names no NPU, so QNN/HTP acceleration is **unverified** for this SoC.
- **Web API:** `axum` (tokio-native) or `actix-web`, both active.
- **GPIO/I2C/SPI:** `gpiocdev` (newer, v2 uAPI), `linux-embedded-hal`, `spidev`, `i2cdev`.

### Cited Findings
Unless noted, versions, dates and download counts are **VERIFIED** from the crates.io API ([batch 1](https://crates.io/api/v1/crates?ids[]=gpiocdev&ids[]=gpio-cdev&ids[]=axum&ids[]=actix-web&ids[]=candle-core&ids[]=linux-embedded-hal&ids[]=i2cdev&ids[]=flamegraph), [batch 2](https://crates.io/api/v1/crates?ids[]=nokhwa&ids[]=ort&ids[]=spidev&ids[]=tflitec&ids[]=tokio&ids[]=samply&ids[]=tokio-serial&ids[]=rppal), [batch 3](https://crates.io/api/v1/crates?ids[]=tract-onnx&ids[]=v4l&ids[]=tract-tflite&ids[]=linux-video)).

**Camera**
- `v4l` 0.14.0: last release **2023-05-12**, ~1.25M recent downloads. Old but still heavily used.
- `nokhwa` 0.10.11: 2026-05-15, ~361k downloads.
- `linux-video` 0.1.1: 2023, small.

**Inference**
- `tract-onnx` 0.23.11 (2026-11-27, ~1.96M downloads) and `tract-tflite` 0.23.11. Pure Rust, active.
- `candle-core` 0.11.1 (2026-10-31, ~5.4M downloads).
- `ort` has **no stable release**; the latest is **2.0.0-rc.15** (2026-10-19), ~11.7M downloads.
- `tflitec` 0.7.0 (2025-07, 237 recent downloads) is marginal.
- `ort`'s default `download-binaries` fetches Microsoft's prebuilt ONNX Runtime and offers "no other execution providers as prebuilt binaries". Enabling other EPs fails in download mode. **UNVERIFIED for current 2.0 RC** (the snippet came from older docs; the ort platform page returned 403). [docs.rs ort 1.16.3 build.rs](https://docs.rs/crate/ort/1.16.3/source/build.rs)
- QRB2210 silicon:
  - Adreno 702 GPU at 845 MHz (OpenGL ES 3.1, OpenCL 2.0, Vulkan 1.1), Hexagon V66K DSP.
  - The page says "AI models can run on the GPU and CPU" and lists **no NPU/HTP** and no AI SDK.
  - **VERIFIED**. [Qualcomm QRB2210](https://www.qualcomm.com/internet-of-things/products/q2-series/qrb2210)
- Qualcomm's Dragonwing docs describe SNPE/QNN on CPU/GPU/HTP for Dragonwing IoT platforms in general, without naming QRB2210. **UNVERIFIED for QRB2210**. [Dragonwing docs: run models](https://dragonwingdocs.qualcomm.com/Key-Documents/AI-Developer-Workflow/topic/run-models)
- A Radxa forum thread shows QNN HTP failing on a different Qualcomm chip under Ubuntu, a sign of general fragility. **VERIFIED (exists)**. [Radxa forum](https://forum.radxa.com/t/radxa-dragon-q6a-dragon-q6a-ubuntu-24-04-qnn-htp-backend-fails-with-qnn-open-0x80000600/30850)
- The Qualcomm UNO Q page positions the MPU for "AI inference" and "edge AI prototyping" and says the board ships with sample apps and models. **VERIFIED**. [Qualcomm UNO Q page](https://www.qualcomm.com/developer/hardware/arduino-uno-q.md)

**Web API**
- `axum` 0.8.9 (2026-04-14, ~192M downloads); `actix-web` 4.21.0 (2026-12-04, ~14.5M); `tokio` 1.54.1 (2026-10-21).

**GPIO / I2C / SPI / serial**
- `gpiocdev` 0.8.0 (2025-11-19) and `gpiocdev-uapi` 0.7.0.
- `gpio-cdev` 0.6.0: last release **2023-09-12**.
- `linux-embedded-hal` 0.5.0 (2026-08-24).
- `spidev` 0.7.1 (2025-10-31); `i2cdev` 0.6.2 (2025-11-11); `tokio-serial` 5.5.0 (2026-06-15).
- `rppal` 0.22.1 is Raspberry Pi-specific and not applicable.

**Pin domains**
- UNO-header GPIO/I2C/SPI pins (D0-D21, Qwiic) belong to the **STM32 MCU**, not Linux.
- MPU GPIO banks run at **1.8 V**; MCU pins run at 3.3 V.
- Arduino pin names, STM32 port names and Linux GPIO numbers are separate schemes.
- **UNVERIFIED** (search snippets from pinout guides and a Waveshare page). [Arduino UNO Q pinout PDF](https://docs.arduino.cc/resources/pinouts/ABX00162-full-pinout.pdf); [Waveshare hardware interfaces](https://docs.waveshare.com/Arduino-UNO-Q-02016/Hardware-Interfaces)

**Device access from containers**
- App Lab containers do not see host devices by default; a `devices:` entry (e.g. `/dev/snd`) is required. **VERIFIED (forum thread)**. [Arduino forum: custom bricks](https://forum.arduino.cc/t/uno-q-exploring-custom-bricks-and-app-lab-service-containers/1442898)
- A native Rust binary on the host has no such restriction, subject to Unix permissions. Inference.

### Inferences
- Most shield-style I/O on the UNO Q is reached through the MCU over the Bridge (Q4), not through Linux GPIO. `gpiocdev`, `spidev` and `i2cdev` only matter for MPU-side pins, such as the 1.8 V JCTL / high-speed connector, or for USB peripherals.
- For a zigbuild-friendly inference stack, `tract` avoids C++ linking entirely.
- `ort` can use Microsoft's aarch64 CPU prebuilt, but needs glibc (not musl) and a dlopen or dynamic-link story. Cross-compiling it may require `ORT_LIB_LOCATION`.
- Expect CPU-only performance on 4x A53. Model choice (small int8 classifiers or detectors) matters more than the runtime.
- The `v4l` crate's last release is 3.5 years old. `nokhwa` is more recently released, but whether its Linux backend itself depends on `v4l` was not checked (see Gaps). Either way, test one camera crate early under zigbuild.
- `axum` matches the tokio stack already needed for the router client. `actix-web` would bring its own runtime model; prefer axum unless there is a specific reason.

### Gaps
- No source confirms QNN, SNPE or LiteRT delegate support on QRB2210 specifically.
- No source covers OpenCL or Vulkan inference via Adreno 702 from Rust (e.g. wgpu- or Vulkan-based backends). Candle's and tract's GPU backend support for this GPU was not checked.
- Camera crates, not checked:
  - Whether `v4l` has a non-bindgen build feature.
  - Which `nokhwa` feature selects the V4L2 backend, and whether that backend depends on `v4l` or bindgen.
- No benchmark of tract, candle or ort on QRB2210 or A53 was found.
- Linux-visible `gpiochip`, `/dev/spidev*` and `/dev/i2c-*` nodes on the stock image are unconfirmed. Check with `gpiodetect` and `ls /dev/spidev* /dev/i2c-*`.
- I did not confirm which camera path the board exposes: USB UVC via the USB-C hub, or MIPI-CSI via a carrier and `/dev/video*` names.

---

## Q6. Release-profile hardening and profiling on aarch64 Linux

### Takeaway
The release defaults are `opt-level=3`, `lto=false` (thin-local), `codegen-units=16`, `panic='unwind'` and `strip="none"`. For a small deployable binary on an A53, set `lto="fat"` (or `"thin"`), `codegen-units=1` and `strip="symbols"`, and consider `panic="abort"` (see the caveat below). Profile with `perf` (Debian `linux-perf` 6.12 vs kernel 6.16, a version mismatch to watch), `cargo flamegraph` (needs perf), or `samply` (Linux perf_events based). For profiling builds, keep `debug="line-tables-only"` in a separate profile.

### Cited Findings
- Release defaults: `opt-level = 3`, `debug = false`, `strip = "none"`, `lto = false`, `panic = 'unwind'`, `incremental = false`, `codegen-units = 16`. **VERIFIED**. [Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)
- Allowed values:
  - `lto`: `true`/`"fat"`, `"thin"`, `false` (thin-local; no LTO when codegen-units = 1 or opt-level = 0), `"off"`.
  - `strip`: `"none"`, `"debuginfo"`, `"symbols"`.
  - `panic`: `"unwind"`, `"abort"`. Tests, benches, build scripts and proc-macros ignore `panic`.
  - `opt-level`: `"s"`, `"z"`.
  - `debug = "line-tables-only"` gives backtraces with file and line.
  - **VERIFIED**. [Cargo profiles](https://doc.rust-lang.org/cargo/reference/profiles.html)
- Debian trixie `linux-perf` is **6.12.118-1** and available on arm64, while the board kernel is 6.16. **VERIFIED (package)**. [packages.debian.org linux-perf](https://packages.debian.org/trixie/linux-perf)
- Tool versions, **VERIFIED** from the [crates.io API](https://crates.io/api/v1/crates?ids[]=flamegraph):
  - `flamegraph` (cargo-flamegraph) 0.6.15, 2026-11-02.
  - `samply` 0.13.1, 2025-02-01. [crates.io API](https://crates.io/api/v1/crates?ids[]=samply)

### Inferences
- Suggested profiles (not benchmarked):
  ```toml
  [profile.release]
  lto = "fat"          # or "thin" if link time on the M4 matters
  codegen-units = 1
  strip = "symbols"
  opt-level = 3        # "s" if flash/eMMC size or I-cache matters on the A53
  # panic = "abort"    # see note

  [profile.profiling]
  inherits = "release"
  debug = "line-tables-only"
  strip = "none"
  ```
- On `panic = "abort"`: it shrinks the binary and removes unwinding tables. However, a tokio service that relies on `JoinError` from panicking tasks, or `catch_unwind`, loses that isolation. The Conduit repo forbids `abort` for exactly this reason (its CLAUDE.md, rule 5). For the UNO Q daemon, keep `unwind` unless measurement shows a meaningful size or speed gain, and let systemd `Restart=` handle crashes.
- Cross-compiling with `-C target-cpu=cortex-a53` may give small gains. Default `aarch64-unknown-linux-gnu` codegen is generic ARMv8-A, which the A53 runs natively. Note the cargo-zigbuild caveat: CPU features are not passed to clang for C code.
- perf 6.12 userspace generally works against a 6.16 kernel; perf is forward and backward compatible with minor feature gaps. Whether the stock kernel enables `CONFIG_PERF_EVENTS` with hardware PMU counters on the A53, and what `kernel.perf_event_paranoid` is set to, must be checked on the board.
- Simplest profiling route: install `linux-perf` on the board via apt, run `perf record -g --call-graph dwarf`, and copy `perf.data` back to the Mac. Open it in samply (`samply import perf.data`) or Firefox Profiler. Alternatively, cross-install `samply` for aarch64 Linux and run it on the board.

### Gaps
- `samply`'s aarch64 Linux support and the exact `samply import` usage were not confirmed from its docs in this session.
- Whether the UNO Q kernel exposes A53 hardware PMU events, or perf only gets software events, is unconfirmed.
- No binary-size or speed numbers for these profile settings on the A53 exist yet; they belong in Phase 4 measurements.

---

## Q7. Running as a systemd service; App Lab packaging and coexistence

### Takeaway
App Lab apps run as Docker containers. Custom "Bricks" (App Lab 0.7+, April 2026) add services via a `brick_compose` Docker Compose file. The router itself is a host systemd service (`arduino-router`). A native Rust binary can run alongside as an ordinary systemd unit on the host, connect to the same router socket, and stay out of App Lab entirely. Alternatively, it can ship as a container in a custom Brick, but then devices and the socket must be passed through explicitly.

### Cited Findings
- `docker ps` shows App Lab containers "where the Bricks run"; do not delete them. App files live in `~/ArduinoApps/`. **VERIFIED (secondary blog)**. [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)
- `arduino-app-cli`:
  - Commands include `arduino-app-cli app start examples:blink` and `arduino-app-cli system network-mode enable`.
  - `sudo arduino-linux-config` is the board's raspi-config equivalent.
  - **VERIFIED (secondary blog)**. [raspberry.tips](https://raspberry.tips/en/arduino/arduino-uno-q-debian-ssh)
- Router service control: `sudo systemctl restart arduino-router`. **VERIFIED (secondary blog, not an official doc)**. [mischianti.org](https://mischianti.org/arduino-uno-q-bridge-how-python-and-the-stm32-sketch-talk-call-notify-provide/)
- Custom Bricks: **UNVERIFIED (search snippet; blog not fetched)**. [Arduino blog: App Lab 0.7](https://blog.arduino.cc/2026/04/29/arduino-app-lab-0-7-custom-bricks-are-here/)
  - Introduced in App Lab 0.7 (2026-04-29).
  - A brick has a `brick_config` and a `brick_compose` Docker Compose file that can add containers.
- Forum findings on bricks: **VERIFIED (forum thread, anecdotal)**. [Arduino forum: custom bricks](https://forum.arduino.cc/t/uno-q-exploring-custom-bricks-and-app-lab-service-containers/1442898)
  - `brick_compose.yaml` services use `image`/`command`.
  - Host devices must be passed with `devices:`.
  - Native binaries (e.g. `mpg123` in a `debian:bookworm-slim` container) run fine inside brick containers.
  - An earlier design used a host-side **systemd service reached over HTTP**, and it worked alongside App Lab.
- Prebuilt brick images are published under `ghcr.io/arduino/app-bricks/` (e.g. `python-apps-base`). **UNVERIFIED (forum snippet)**. [Arduino forum](https://forum.arduino.cc/t/run-python-main-py-with-docker-after-uploading-sketch/1444534)
- Known bugs:
  - App Lab and the CLI don't rebuild brick containers when the image source changes (arduino-app-cli issue #389). **UNVERIFIED (forum snippet)**. [Arduino forum](https://forum.arduino.cc/t/ultralytics-yolo-fails-to-import-with-uno-q/1428488/15)
  - Custom bricks broke after App Lab 0.11.0 with "No such image". **UNVERIFIED (third-party aggregator; low reliability)**. [dredyson.com](https://dredyson.com/?p=208432)
- Source repos for App Lab components are listed by Arduino support. **VERIFIED (exists, not read)**. [Arduino support: code repositories](https://support.arduino.cc/hc/en-us/articles/24358702846748-Code-repositories-for-Arduino-App-Lab-components); [arduino-app-cli](https://github.com/arduino/arduino-app-cli); [app-bricks-py container images (DeepWiki, secondary)](https://deepwiki.com/arduino/app-bricks-py/6-container-images)
- The DragonWing-rs and arduino-libraries-rust projects run their own Rust SPI router "as a systemd service". This shows a native Rust daemon under systemd is workable on the board, though that stack replaces the stock router. **VERIFIED**. [arduino-libraries-rust](https://github.com/FeurJak/arduino-libraries-rust)

### Inferences
- Suggested host unit (untested):
  ```ini
  # /etc/systemd/system/unoq-agent.service
  [Unit]
  Description=UNO Q Rust agent
  After=arduino-router.service network-online.target
  Wants=arduino-router.service

  [Service]
  User=arduino
  ExecStart=/usr/local/bin/unoq-agent
  Restart=on-failure
  RestartSec=2
  Environment=ARDUINO_ROUTER_SOCKET=/var/run/arduino-router.sock
  # Hardening (verify each against device access needs):
  NoNewPrivileges=yes
  ProtectSystem=strict
  ProtectHome=read-only
  PrivateTmp=yes
  SupplementaryGroups=video   # if using /dev/video*

  [Install]
  WantedBy=multi-user.target
  ```
  Router restarts drop all client connections, so the agent must reconnect and re-register; `ManagedClient` in the `arduino-router` crate does this. The `After=`/`Wants=` ordering helps only at boot. The service name `arduino-router.service` comes from the `systemctl restart arduino-router` evidence above; confirm it with `systemctl status arduino-router`.
- Coexistence risk: if an App Lab app and the Rust agent both `$/register` the same method name, the second registration errors (per the router README). Namespace method names, e.g. `rust/...`.
- Coexistence risk: the MCU sketch is shared. App Lab uploads replace the sketch, so the Rust agent's expectations of MCU-provided methods break if someone runs a different App Lab example.
- Coexistence risk: whichever process holds `/dev/video0` blocks the other.
- Packaging the Rust binary as a brick container is possible. It needs `devices:` for the camera and probably a bind mount of `/var/run/arduino-router.sock`. That adds Docker image builds (Debian trixie or distroless arm64) to the deploy loop. Prefer the host systemd unit for Phase 1 and revisit bricks only if App Lab UI integration is a requirement.

### Gaps
- I did not see an official spec for how the App Lab main container receives the router socket (mount path, user/group).
- I did not confirm the `brick_config` schema or whether a brick can declare a non-Python main process.
- The current App Lab version, and whether issue #389 or the 0.11 breakage is fixed, were not checked.
- Socket permissions for a non-root systemd service are unknown.
