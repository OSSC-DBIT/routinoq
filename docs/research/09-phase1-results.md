# 09: Phase 1 results: board specs and Rust router benchmark (2026-12-06)

The Rust Linux-side agent (`crates/unoq-agent`) runs on the board and talks to the stock `arduino-router` 0.11.0
through `/var/run/arduino-router.sock`. The router, App Lab and the MCU sketch were not modified. Through the
router, a Rust call costs **about 60 µs (p50)** when the router answers itself, and **about 120 µs (p50)** when the
router forwards a small call to another client. One connection sustains **about 32 000 calls/s**.

The Linux-side overhead is therefore tiny next to the UART to the MCU. At 115200 baud, that link moves at most about
11.5 KB/s, so even a 32-byte request plus reply needs several milliseconds on the wire (a calculation, not yet
measured). **The MCU round trip has not been measured yet.** That needs an MCU method to call (see "Not measured").

Raw output: `results/2026-12-06-phase1-router-bench.txt` and `results/2026-12-06-board-measurements.txt`.

## Board, as measured

| Item | Value |
|---|---|
| SKU | 4 GB / 32 GB (ABX00173): `MemTotal` 3.6 GiB, root 20 GB (12 GB free), `/home/arduino` 7.9 GB |
| CPU | 4x aarch64 (CPU part 0x801), `fp asimd aes pmull sha1 sha2 crc32` |
| OS | Debian 13.8 (trixie), kernel `7.2.11-arduino1+`, image `BUILD_ID=20261109-806`, glibc **2.41** |
| Swap | 1.8 GiB zram |
| Router | `arduino-router` 0.11.0, `/dev/ttyHS1` at 115200 baud, socket `root:arduino-router 660` |
| MCU | STM32U585 rev U, RDP 0, TZEN 0, 2 MB dual-bank; stock Zephyr image from 0x08000000 (see `backup/README.md`) |
| Devices | gpiochip0-2 (`root:gpiod`), i2c-0..2 (`root:i2c`), **`/dev/spidev0.0` (`root:root 600`)** |

## Toolchain (Mac)

- **Installed:** `zig` 0.17.1 (Homebrew), `cargo-zigbuild` 0.24.1, and the `aarch64-unknown-linux-gnu` rustup
  target.
- **Build:** `cargo zigbuild --release -p unoq-agent --target aarch64-unknown-linux-gnu.2.28` takes about 10 s and
  produces a 559 KB stripped binary.
- **glibc:** the highest symbol versions it needs are `GLIBC_2.17 / 2.18 / 2.25 / 2.28`, all ≤ 2.41 on the board.
  Verified by running it.
- **Release profile:** `lto = "fat"`, `codegen-units = 1`, `strip = "symbols"`, `panic = "unwind"`.
- **Deploy:** `scp` to `/home/arduino/bin/unoq-agent`. The SHA-256 matched on both sides (`2440049a…671a`).

## Board change made for this phase

The user ran `sudo usermod -aG arduino-router arduino` (decision A10, option b). User `arduino` can now open the
router socket, and a future systemd unit can use `SupplementaryGroups=arduino-router`. To undo it:
`sudo gpasswd -d arduino arduino-router`.

## Benchmark method

- **Program:** `unoq-agent bench` with defaults: 200 warm-up calls; 5000 sequential calls for latency; 4x that for
  throughput with 32 calls in flight; echo sizes 16 B to 64 KiB, 1000 sequential plus 2000 windowed calls each;
  2 s timeout per call.
- **Runtime:** tokio `current_thread`. The echo provider runs in the same process on a second socket connection.
- **`$/version`:** client, router, client. The router answers this itself.
- **Echo:** client, router, provider, router, client. The provider registers `rustino.bench.echo`, returns its
  first parameter (a `bin` payload), and unregisters at the end. This is the routing path an MCU call takes, minus
  the UART hop. Every echoed payload was compared byte for byte with what was sent: 0 mismatches.
- **Runs:** three back-to-back runs on an idle board (load average 0.18 before, 0.84 after). The table shows the
  median of the three runs for each cell.

## Results (median of 3 runs)

| Path | p50 µs | p99 µs | min µs | calls/s (32 in flight) | payload MB/s each way |
|---|---|---|---|---|---|
| `$/version` (router-local) | 61.9 | 271.0 | 44.9 | 32 402 | - |
| echo 16 B | 119.4 | 336.8 | 101.9 | 24 037 | 0.38 |
| echo 256 B | 128.3 | 471.1 | 110.2 | 22 005 | 5.6 |
| echo 1 KiB | 149.0 | 520.4 | 114.3 | 19 575 | 20.0 |
| echo 4 KiB | 220.7 | 444.3 | 162.5 | 13 065 | 53.5 |
| echo 16 KiB | 370.6 | 1 082.6 | 261.9 | 4 747 | 77.8 |
| echo 64 KiB | 1 950.8 | 3 557.5 | 822.1 | 1 272 | 83.4 |

Socket connect took 123-149 µs.

> **Note (2026-12-06, later):** in this benchmark the echo provider ran in the same process as the caller. The `10` baseline uses a separate provider process, and its echo latencies are about 3–4× higher (cross-process wake-ups and DVFS; see `10` §4.3–4.4). The two sets of echo numbers are not comparable.

How to read these numbers:

- **Per hop.** A forwarded call adds about 55-60 µs at p50 over a router-local call, roughly two extra socket hops
  plus the Go router's decode and re-encode.
- **Large payloads.** Throughput levels off at about 80 MB/s each way from 16 KiB upward. Above 4 KiB, latency
  grows with size (copying and MessagePack handling in the router). No size limit was hit up to 64 KiB.
- **Tail latency.** The p99/max tails of 0.3-4 ms come from Linux scheduling on a non-RT kernel with App Lab's
  services running. Use p99 for any control-loop budget.
- **The min column.** min µs is the lowest value across all three runs, not a median.

## What this means for Option A, Hybrid and Option B

- **Linux-side overhead is negligible.** On the Linux side, the stock router adds about 0.06-0.12 ms per call.
  For an MCU call, the 115200-baud UART will dominate: about 0.087 ms per byte, so a 20-byte request plus a 20-byte
  reply is about 3.5 ms on the wire alone. Replacing the Go router with Rust (part of Option B) cannot recover more
  than about 0.1 ms per call. Any real speed-up has to come from the MCU link itself: baud rate, or SPI3 with
  `/dev/spidev0.0`.
- **Measure the MCU round trip next.** It is the number that decides between A, Hybrid and B. It needs an MCU-side
  method to call: either the existing sketch's methods (unknown, and calling them may have side effects) or a small
  test sketch uploaded through App Lab. Uploading one replaces the current sketch. The flash dump in `backup/`
  holds it, but restoring it is untested. The sketch source should also be in the `/home/arduino` archive under
  `ArduinoApps/suryagrid-edge`, which App Lab could upload again.

## Not measured yet

- The MCU round trip over `/dev/ttyHS1`, as above.
- **A Python baseline.** The same `$/version` and echo calls from the Python Bridge (`arduino.app_utils`) inside
  `python-apps-base:0.13.2`, or from the installed `suryagrid-edge` app's code path. This is needed for the plan's
  "Rust beats Python" claim.
- **MCU health after the reboot.** The board rebooted after the flash dump, and nobody has yet confirmed on the
  board that the sketch is running. The user's physical check is pending.
- **The `no_std` build for the MCU target.** `unoq-proto` builds without `rmp`'s `std` feature on the host, but it has
  not been built for `thumbv8m.main-none-eabihf` (that target is not installed).
- **CPU and RSS of the agent** while it runs, and multi-connection scaling.

## How to reproduce

```sh
cd ~/rustino
cargo test --workspace                                   # 15 tests: proto + mock-router end-to-end
cargo zigbuild --release -p unoq-agent --target aarch64-unknown-linux-gnu.2.28
scp target/aarch64-unknown-linux-gnu/release/unoq-agent arduino@172.19.47.158:/home/arduino/bin/
ssh arduino@172.19.47.158 '/home/arduino/bin/unoq-agent version && /home/arduino/bin/unoq-agent bench'
```
