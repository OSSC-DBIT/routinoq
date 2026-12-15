# 04: Phase 3 guide: the Linux <-> MCU RPC link

**Summary.** Stock traffic is MessagePack-RPC over a **UART** (`/dev/ttyHS1` <-> MCU LPUART1), brokered by the Go
`arduino-router` on the Unix socket `/var/run/arduino-router.sock`; SPI3 is wired but no stock use is shown. **Option
A** keeps the router and adds a Rust client (the new `arduino-router` crate 0.1.4, or tokio + `rmpv`). **Option B**
builds your own link over LPUART1 or SPI3, as DragonWing-rs did over SPI. On the MCU use `rmp` without default
features plus `heapless` (`rmp-serde` needs `std`); a shared `no_std` crate is proposed in section 7.

Research date 2026-12-06; nothing was run. Tags: **(verified)**; **(verified, secondary)** third-party article read
in full; **(unverified)**; **(contradicted)**; **(inference)**; **(proposal)** for design in this document that no
source describes; **(untested)** for code and commands.

## 1. The stock link, end to end

```
Linux apps (Python Bridge, Rust, ...)                      MCU sketch
        |  Unix socket /var/run/arduino-router.sock          (Arduino_RouterBridge
        v                                                      over Arduino_RPClite)
  arduino-router (Go, systemd)  <-- /dev/ttyHS1 : LPUART1 -->  Bridge.call/notify/provide
        |                          115200 shipped (contradicted, see below)
        +-- monitor proxy 127.0.0.1:7500 <- socat <- /dev/ttyGS0 (USB gadget to host PC)
```

- The router "implements a MessagePack RPC Router" in a star topology; written in Go; GPL-3.0-or-later. (verified)
  [arduino-router README](https://github.com/arduino/arduino-router), [debian/Dockerfile](https://github.com/arduino/arduino-router/blob/main/debian/Dockerfile)
- It claims `/dev/ttyHS1` exclusively: "Do not attempt to open `/dev/ttyHS1` (on Linux) in your own code."
  (verified) [user manual](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md), [bridge-api.md](https://github.com/arduino/docs-content/blob/main/content/software/app-lab/6.bridge/2.bridge-api/bridge-api.md)
- The UNO Q drop-in runs it with `--serial-port /dev/ttyHS1 --serial-baudrate 115200`. (verified) [10-imola.conf](https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/var/lib/arduino-router/config/10-imola.conf)
- **Socket path.** Default `--unix-port` is `/var/run/arduino-router.sock`, overridable by env
  `ARDUINO_ROUTER_SOCKET` when the flag is unset. (verified) [main.go](https://github.com/arduino/arduino-router/blob/main/main.go).
  The official multilanguage tutorial says "Your application connects to the Unix domain socket at
  `/var/run/arduino-router.sock`". (verified) [routerbridge-multilanguage tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/routerbridge-multilanguage/content.md).
  (An earlier research note said no official doc states the path; that is superseded by these two primary sources.
  The router README itself does not state it.)
- Other flags: `--listen-port/-l` TCP (default off), `--monitor-port/-m` `127.0.0.1:7500`, `--after-ready`,
  `--verbose`. (verified) [main.go](https://github.com/arduino/arduino-router/blob/main/main.go)
- **The stock MCU link is a UART, not SPI.** The core sets `arduino,router-serial = <&lpuart1>`; `arduino-router`'s
  `main.go` only opens a serial port. SPI3 is configured as a Zephyr SPI slave with an RDY line (PG13), but no stock
  component is shown to use it (unverified). (verified for the UART) [ACZ overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay), [main.go](https://github.com/arduino/arduino-router/blob/main/main.go)
- **Baud (contradicted).** 115200 per the router drop-in, `DEFAULT_SERIAL_BAUD 115200` in
  [bridge.h](https://github.com/arduino-libraries/Arduino_RouterBridge/blob/main/src/bridge.h), and the Bridge API doc;
  a core comment added 2026-12-02 says "Router link at 1 Mbit/s". Treat 115200 as shipped. Full table in `01`
  section 3.
- Throughput bound (inference): 115200 baud is roughly 11 KB/s raw. Bulk data (camera frames, model outputs) must
  stay on Linux; the link carries commands and small readings.

## 2. Message format

MessagePack-RPC spec (verified) [msgpack-rpc spec](https://github.com/msgpack-rpc/msgpack-rpc/blob/master/spec.md):

| Type | Layout |
|---|---|
| Request | `[0, msgid (u32), method (str), params (array)]` |
| Response | `[1, msgid, error, result]` (one of `error`/`result` is nil) |
| Notification | `[2, method (str), params (array)]` |

- The spec says nothing about stream framing and messages are not length-prefixed. On the socket and the UART,
  messages are back-to-back MessagePack values, so readers need a streaming decoder (inference; the tutorial's C++ and
  Python clients use streaming unpackers).
- The tutorial gives the same three forms and `[0, msgid, "$/register", ["method_name"]]` / `[0, msgid, "$/reset", []]`.
  (verified) [routerbridge-multilanguage tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/routerbridge-multilanguage/content.md)
- **Error field shape (contradicted, minor).** The router README shows `[RESPONSE, 50, [5, "route already exists: ping"], null]`,
  i.e. `error = [code, message]` ([README](https://github.com/arduino/arduino-router)); the tutorial only says "`error`
  contains the error message"; the Python client exposes `RpcError` with `code` and `message`
  ([arduino-router-bridge-py README](https://github.com/arduino/arduino-router-bridge-py/blob/main/README.md)). Decode
  `error` as either `[int, str]` or a bare string (inference).
- **f32 vs f64.** The Rust `arduino-router` crate encodes `f32` (0xca) separately from `f64` (0xcb) because C++
  RPClite rejects `f64` for `float` parameters (`MalformedCall` 253). (verified, crate README)
  [arduino-router-rs README](https://github.com/manchoz/arduino-router-rs/blob/45b7b74/README.md). Any encoder talking to
  a stock sketch must preserve float width.
- The exact NOTIFY bytes RPClite emits and the `$/setMaxMsgSize` default were not read (gap).

## 3. Router methods and semantics

| Method | Purpose | Status and source |
|---|---|---|
| `$/register <name>` | Caller becomes the owner of `name`; re-registering your own is fine; another client's attempt returns "route already exists" | (verified) [README](https://github.com/arduino/arduino-router) |
| `$/unregister <name>` | Owner only | (verified) same |
| `$/reset` | Drops all of the caller's registrations | (verified) same |
| `$/setMaxMsgSize <bytes>` | Oversized CALL: immediate error; oversized NOTIFICATION: dropped; oversized RESPONSE: error to caller | (verified) same |
| `$/version` | Router version | (verified) [main.go](https://github.com/arduino/arduino-router/blob/main/main.go) |
| `$/serial/open`, `$/serial/close` | Registered when a serial port is configured | (verified) same |
| `mon/connected`, `mon/reset`, `mon/read`, `mon/write` | Sketch `Monitor`/`Serial` proxied through the router | (verified) [monitor.h](https://github.com/arduino-libraries/Arduino_RouterBridge/blob/main/src/monitor.h), [monitor-api.go](https://github.com/arduino/arduino-router/blob/main/internal/monitorapi/monitor-api.go) |
| `networkapi`, `hciapi` methods | Registered by `main.go` (likely sketch TCP/UDP bridge and Bluetooth HCI) | method lists not read (gap) |
| `$/cancelRequest <msgid>` | Notification the Python client sends on timeout | how the router treats it is unread; `router.go` special-cases only `$/register`, `$/unregister`, `$/reset`, `$/setMaxMsgSize` (verified grep) |

- Unregistered calls return "method xxxx not available"; routes are dropped on disconnect; "The Router remaps
  request IDs" between clients; a serial port that fails to open is retried every 5 s. (verified) [README](https://github.com/arduino/arduino-router)
- Linux-to-Linux RPC also works through the router, without the MCU. (verified) [user manual](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md)
- MCU library constants: `RESET_METHOD "$/reset"`, `BIND_METHOD "$/register"`, `GET_VERSION_METHOD "$/version"`,
  `SET_BUF_METHOD "$/setMaxMsgSize"`, update thread stack 4096, priority 5. (verified) [bridge.h](https://github.com/arduino-libraries/Arduino_RouterBridge/blob/main/src/bridge.h)
- MCU API: `Bridge.call` returns an `RpcCall` whose `.result(x)` blocks and can be read once; `provide` runs on a
  separate update thread, `provide_safe` in the main loop. "Do not use `Bridge.call()`, `Monitor.print()` or
  `Serial.print()` inside `provide()` functions ... causes system deadlocks". (verified) [Arduino_RouterBridge](https://github.com/arduino-libraries/Arduino_RouterBridge), [user manual](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/first-steps/user-manual/content.md)
- Arduino_RPClite 0.4.0 "follows the MessagePack-RPC protocol specification", depends on `MsgPack (>=0.4.2)`.
  (verified) [Arduino_RPClite](https://github.com/arduino-libraries/Arduino_RPClite)

### Limits and timeouts in the stock clients

| Item | Value | Status and source |
|---|---|---|
| Max message size | **256 bytes** per message; Python raises `ValueError`, sketch `notify` drops oversize silently | (verified, secondary) [mischianti.org](https://mischianti.org/arduino-uno-q-bridge-how-python-and-the-stm32-sketch-talk-call-notify-provide/). `$/setMaxMsgSize` suggests it is configurable; whether it can exceed the MCU buffer is unknown |
| Python `Bridge.call` timeout | 10 s default | (verified) [bridge-api.md](https://github.com/arduino/docs-content/blob/main/content/software/app-lab/6.bridge/2.bridge-api/bridge-api.md) |
| Python connect | `AppError` if the router is unreachable within 5 s | (verified) same |
| Python `notify` | Best-effort; dropped if disconnected | (verified) same |
| Python `provide` handlers | Run one at a time on a dedicated thread; must not call `call/provide/unprovide` | (verified) same |
| Python reconnect | Handlers re-registered automatically; `$/cancelRequest` sent on timeout | (verified) [connection.py](https://github.com/arduino/arduino-router-bridge-py/blob/main/src/arduino/router_bridge/connection.py), [transport.py](https://github.com/arduino/arduino-router-bridge-py/blob/main/src/arduino/router_bridge/transport.py) |
| Python address | `unix:///var/run/arduino-router.sock` default; `tcp://host:port` "only for development"; App Lab passes `APP_SOCKET` | (verified) [transport.py](https://github.com/arduino/arduino-router-bridge-py/blob/main/src/arduino/router_bridge/transport.py), [app-bricks-py bridge.py](https://github.com/arduino/app-bricks-py/blob/main/src/arduino/app_utils/bridge.py) |
| Dart `arduino_bridge` call timeout | 5 s default | (verified) [pub.dev](https://pub.dev/documentation/arduino_bridge/1.0.2/) |
| Router restart | "cuts every Bridge connection"; clients must reconnect and re-register | (verified, secondary) [mischianti.org](https://mischianti.org/arduino-uno-q-bridge-how-python-and-the-stm32-sketch-talk-call-notify-provide/) |
| Router stop | `ExecStopPost` pulses MCU NRST (line 38): the MCU reboots | (verified) [10-imola.conf](https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/var/lib/arduino-router/config/10-imola.conf) |
| Multiple clients | A second client on the same socket works "(the MCU serialises)"; call latency 1.5-5 ms | (unverified, code comment in a 0-star project) [WeftOS router.rs](https://github.com/WeftOS/weftos-cogs/blob/main/src/cogs/mcu-bridge/src/router.rs) |

Arduino's docs invite "any language that supports Unix sockets and MessagePack encoding" and suggest trying "Rust,
Node.js, or Go". (verified) [routerbridge-multilanguage tutorial](https://github.com/arduino/docs-content/blob/main/content/hardware/uno/boards/uno-q/tutorials/linux/routerbridge-multilanguage/content.md).
Existing non-Python clients: Dart `arduino_bridge` ([pub.dev](https://pub.dev/documentation/arduino_bridge/1.0.2/)),
Elixir `arduino_router_bridge_ex` ([hex.pm](https://readme.hex.pm/arduino_router_bridge_ex/0.1.3)). (verified, Dart page)

## 4. Option A: Rust client of the stock router

Needs on the MCU: the stock Arduino loader plus a sketch built with `Arduino_RouterBridge` that `provide`s the methods
you call, **or** a Rust MCU firmware that speaks RouterBridge's protocol over LPUART1 (see 5c).

### 4a. The `arduino-router` crate (0.1.4)

Facts (verified) [crates.io API](https://crates.io/api/v1/crates/arduino-router), [docs.rs](https://docs.rs/crate/arduino-router/latest), [README](https://github.com/manchoz/arduino-router-rs/blob/45b7b74/README.md):

- "Async MessagePack-RPC client, streaming codec, and virtual serial monitor for Arduino Router (Arduino_RouterBridge
  / Arduino_RPClite)". MIT OR Apache-2.0, MSRV 1.75; unofficial (disclaims Arduino/Qualcomm affiliation).
- Published 2026-11-27, latest 0.1.4 on 2026-11-29, **36 downloads**, one individual maintainer.
- API: `Client::connect_unix_default()` (`/var/run/arduino-router.sock` or `$ARDUINO_ROUTER_SOCKET`; TCP also
  supported); `client.call("add", (20, 22))`; `client.notify("led/blink", (true,))`;
  `client.provide("math/div", |a: f64, b: f64| async move { ... })` registers through `$/register`; `ManagedClient`
  reconnects with exponential backoff and replays `$/register`; `encode_frame`/`decode_frame` with `CodecLimits`;
  `MonitorStream` on `mon/*` via `127.0.0.1:7500`. Features `tokio` (default), `serde`, `tracing`; the codec works
  with `default-features = false`.
- CI checks against arduino-router v0.11.0, Arduino_RouterBridge 0.4.4, Arduino_RPClite 0.4.0, arduino:zephyr 1.1.0.
  [upstream-versions.json](https://github.com/manchoz/arduino-router-rs/blob/45b7b74/.github/upstream-versions.json)

Use (inference): pin it exactly (`arduino-router = "=0.1.4"`) or vendor it (the license allows), and read its source
first; it is too new to treat as a stable dependency. Its msgpack dependency was not confirmed.

### 4b. Hand-rolled client (tokio `UnixStream` + `rmpv`)

Crates (verified) [crates.io rmpv](https://crates.io/api/v1/crates/rmpv), [crates.io rmp-serde](https://crates.io/api/v1/crates?ids[]=rmp-serde):
`rmpv` 1.3.1 (2025-12-23), `rmp-serde` 1.3.1 (2025-12-23), both from `3Hren/msgpack-rust`, actively maintained.
Avoid `rmp-rpc` (last release 0.3.0 on 2018-10-09, pre-tokio-1) (verified) [crates.io rmp-rpc](https://crates.io/api/v1/crates/rmp-rpc);
`mrpc` 0.1.0 is tiny and unproven; `nvim-rs` is Neovim-specific (verified) [crates.io search](https://crates.io/api/v1/crates?q=msgpack-rpc&per_page=10&sort=recent-updates).

Shape (inference; about 150-300 lines in full):

1. `tokio::net::UnixStream::connect("/var/run/arduino-router.sock")`.
2. Write `rmpv::Value::Array` frames.
3. Read with a streaming decoder: append socket bytes to a buffer, try to decode one value from the front, keep the
   remainder when the data is incomplete.
4. Keep `HashMap<u32, oneshot::Sender<...>>` for pending calls; a reader task dispatches responses and incoming
   requests.
5. Send `$/register` for every method the MCU may call on Linux; re-send after every reconnect.

Framing core (untested sketch):

```rust
use std::io::{Cursor, ErrorKind};
use rmpv::{decode, encode, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

const MAX_BUF: usize = 64 * 1024; // refuse to buffer more than this; tune to the router's max size

async fn send_request(s: &mut UnixStream, id: u32, method: &str, params: Vec<Value>) -> std::io::Result<()> {
    let msg = Value::Array(vec![Value::from(0), Value::from(id), Value::from(method), Value::Array(params)]);
    let mut out = Vec::new();
    encode::write_value(&mut out, &msg).map_err(|e| std::io::Error::new(ErrorKind::Other, e))?;
    s.write_all(&out).await
}

/// Returns the next complete message, reading more bytes as needed.
async fn next_message(s: &mut UnixStream, buf: &mut Vec<u8>) -> std::io::Result<Value> {
    loop {
        let mut cur = Cursor::new(&buf[..]);
        match decode::read_value(&mut cur) {
            Ok(v) => {
                let used = cur.position() as usize;
                buf.drain(..used);
                return Ok(v);
            }
            // Incomplete value: the decoder hit end of input. Any other error means a corrupt stream.
            Err(e) if is_eof(&e) => {
                if buf.len() > MAX_BUF {
                    return Err(std::io::Error::new(ErrorKind::InvalidData, "message too large"));
                }
                if s.read_buf(buf).await? == 0 {
                    return Err(ErrorKind::UnexpectedEof.into());
                }
            }
            Err(e) => return Err(std::io::Error::new(ErrorKind::InvalidData, e)),
        }
    }
}
```

`is_eof` must inspect the `rmpv::decode::Error` variants for an underlying `UnexpectedEof` I/O error; check the
`rmpv` 1.3.1 docs for the exact variant names before relying on this. On a corrupt stream, drop the connection and
reconnect rather than trying to resynchronise (inference).

### 4c. Option A caveats

- Phase 2 tension: unoq-rust's Phase 2 setup **disables** the router units ([nix/deploy.nix](https://github.com/localcc/unoq-rust/blob/51e6b7b/nix/deploy.nix))
  and erases the stock sketch. Option A and that Phase 2 setup cannot be active on the same board at the same time
  unless the Rust MCU firmware speaks the router's protocol (5c) and `probe-rs serve` is stopped before the router
  is re-enabled (inference).
- Method names are global across all router clients; namespace yours (e.g. `rust/...`) so App Lab apps and the
  Rust agent do not collide (inference from the "route already exists" rule).
- The router is GPL-3.0-or-later; a separate client process is generally not a derivative work (inference, not
  legal advice).
- Socket owner/group/mode are unknown; the package creates group `arduino-router` (verified,
  [debian/](https://github.com/arduino/arduino-router/tree/main/debian/arduino-router)). Check before running the client
  as a non-root service.

## 5. Option B: your own link

### 5a. Over LPUART1 (replace the router)

- Stop and disable the router units first (`01` section 9). Stopping the router pulses NRST, so the MCU restarts;
  the Rust daemon should then own lines 37 (BOOT0, hold low) and 38 (NRST) on `gpiochip1` itself (inference from
  [10-imola.conf](https://github.com/arduino/arduino-router/blob/main/debian/arduino-router/var/lib/arduino-router/config/10-imola.conf)).
- Linux: `tokio-serial` 5.5.0 on `/dev/ttyHS1` (see `02`). MCU: Embassy `BufferedUart` on LPUART1 PG7/PG8 with
  RTS/CTS PG6/PG5 (wired per Zephyr DTS); no public U5 LPUART example exists in Embassy (verified gap, `03` section 2).
- Pick the baud yourself; flow control is wired, so rates above 115200 are plausible (inference; untested).
- Cost: App Lab and every stock Bridge client stop working while the replacement runs. To stay compatible, a Rust
  router replacement would have to serve `/var/run/arduino-router.sock` with `$/register` semantics, `mon/*`,
  `$/version` and the unread `networkapi`/`hciapi` methods (inference).

### 5b. Over SPI3 (what DragonWing-rs did)

- Hardware: MCU SPI3 SCK PG9, MISO PG10, MOSI PB5, NSS PG12, plus "Internal SPI RDY" on PG13; the stock core
  configures SPI3 as a **slave**, so Linux is master. (verified) [Zephyr dtsi](https://github.com/zephyrproject-rtos/zephyr/blob/main/boards/arduino/uno_q/arduino_uno_q-common.dtsi), [ACZ overlay](https://github.com/arduino/ArduinoCore-zephyr/blob/main/variants/arduino_uno_q_stm32u585xx/arduino_uno_q_stm32u585xx.overlay)
- The Linux spidev node for this bus is not identified in Arduino sources (gap). DragonWing-rs uses `/dev/spidev0.0`
  at 1 MHz (verified in its unit file, mapping to SPI3 unverified) [dragonwing-spi-router.service](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/config/dragonwing-spi-router.service).
- FeurJak's framing: fixed **512-byte** frames = magic `0xAA55` (2 bytes) + length (2 bytes) + up to 508 bytes of
  MessagePack-RPC payload; README says "SPI (primary) or UART (legacy)". (verified, README) [arduino-libraries-rust README](https://github.com/FeurJak/arduino-libraries-rust-inactive-/blob/4e58110/README.md)
- The Linux daemon (`dragonwing-spi-router`) re-exposes the link as a Unix socket (`/tmp/arduino-spi-router.sock`),
  runs as root and `chmod 666`s the socket; a helper raises `spidev.bufsiz` to 16384 on the kernel command line for
  5-15 KB JPEG frames. (verified) [setup-spi-buffer.sh](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/scripts/setup-spi-buffer.sh). Do not copy the root/666 pattern (inference).
- The MCU side there is Zephyr with a **C** SPI peripheral driver (`spi_peripheral.c`), not Rust. (verified)
  [CMakeLists.txt](https://github.com/FeurJak/DragonWing-rs/blob/36dfd2f/demos/mcu/rpc-server/CMakeLists.txt).
  **Embassy SPI slave mode on the U5 was not researched**; confirm it exists before choosing SPI with Embassy (gap).
- SPI runs alongside the stock UART router, so App Lab can keep working on the UART while SPI carries your traffic,
  as long as the MCU firmware serves both (inference; FeurJak's Zephyr firmware replaced the loader anyway).
- Master-driven SPI needs the RDY line (PG13) so the MCU can signal "response ready"; a framing with a fixed frame
  size keeps both sides simple (inference).

### 5c. Hybrid: Rust MCU firmware speaking the stock protocol (inference)

Keep `arduino-router` on Linux (Option A clients, App Lab Python apps) and write the MCU side in Rust/Embassy as a
RouterBridge-compatible peer on LPUART1: send `$/register` for provided methods, answer requests, honour float
widths, respond to `mon/*` if the Monitor is wanted. **No public Rust implementation of this was found** (inference
from the searches in `05`). It is the only path that keeps the stock Linux tooling while replacing the MCU side, but it
still erases the Arduino loader, so App Lab sketch uploads stop working.

## 6. no_std MessagePack on the MCU

| Crate | Version (crates.io date) | no_std? | Notes |
|---|---|---|---|
| `rmp` | 0.8.15 (2025-12-23) | **Yes**, with `default-features = false` (`default = ["std"]`, `std = ["num-traits/std"]`) | README: "`no-std` environments are supported"; "Zero-copy value decoding ... without any heap allocations" (verified) [Cargo.toml](https://docs.rs/crate/rmp/latest/source/Cargo.toml.orig), [README](https://github.com/3Hren/msgpack-rust/blob/master/rmp/README.md) |
| `rmp-serde` | 1.3.1 (2025-12-23) | **No** | Empty feature map; `lib.rs` starts with `use std::fmt...; use std::str...` (verified) [crates.io](https://crates.io/crates/rmp-serde), [lib.rs](https://github.com/3Hren/msgpack-rust/blob/master/rmp-serde/src/lib.rs) |
| `msgpacker` | 0.7.2 (2026-10-03) | **(contradicted)** | README: "a no-std msgpack implementation" with features `alloc`, `derive`, `std`; published 0.7.2 features are `default = ["derive","std","serde"]`, `derive`, `serde`, `std`, `strict`, **no `alloc`**; its serde bridge allocates per element (verified) [README](https://github.com/codx-dev/msgpacker/blob/main/README.md), [crates.io](https://crates.io/crates/msgpacker) |
| `heapless` | 0.9.4 (2026-11-18) | Yes | Fixed-capacity `Vec`/`String`; already used by unoq-rust (`default-features = false`) and Embassy U5 examples (verified) [crates.io](https://crates.io/crates/heapless), [unoq-rust Cargo.toml](https://github.com/localcc/unoq-rust/blob/main/Cargo.toml) |
| `serde` | 1.0.229 (2026-07-18) | (with `default-features = false`) | (verified version) [crates.io](https://crates.io/crates/serde) |

Recommendation (inference): on the MCU use `rmp = { version = "0.8.15", default-features = false }`; encode into a
`heapless::Vec<u8, N>` or `&mut [u8]` with `rmp::encode::write_*`, decode with `rmp::decode::read_*` from `&[u8]`
borrowing strings zero-copy; no allocator. Hand-write small encode/decode functions per message instead of relying on
serde derive; no crate was confirmed to offer serde-style MessagePack derive without alloc. Do not use `rmp-serde` on
the MCU. No binary-size numbers exist for any of these on `thumbv8m`.

## 7. Proposed shared `no_std` protocol crate (proposal)

Nothing below comes from a source; it is a design proposal built on the facts above.

```
unoq/                         (cargo workspace)
  proto/      unoq-proto      #![no_std]; deps: rmp (no default features), heapless; feature "std" for host extras
    src/lib.rs                re-exports; MAX_MSG = 256 (match the stock limit until measured)
    src/msg.rs                Message<'a> { Request{id,method,params}, Response{id,error,result}, Notify{method,params} }
    src/methods.rs            method-name constants ("rust/led.set", ...) and per-method param/result types
    src/codec.rs              encode(&Message, &mut [u8]) -> Result<usize>; decode(&[u8]) -> Result<(Message, used)>
    src/stream.rs             incremental decoder for byte streams (UART, Unix socket): Incomplete vs Invalid
    src/frame.rs              optional fixed-frame wrapper for SPI (magic, len, payload, maybe CRC)
    src/error.rs              error codes, including the router's [code, message] shape
  linux/      unoq-agent      std + tokio; uses unoq-proto with "std"; Option A via arduino-router crate or own client
  fw/         unoq-fw         Embassy firmware; uses unoq-proto without std; builds for thumbv8m.main-none-eabihf
```

Design rules (proposal):

- Borrow, do not allocate: `method: &'a str`, params decoded lazily from a slice.
- Keep float width explicit (`f32` vs `f64`) to match RPClite.
- Treat `error` as `[int, str]` or `str` on decode; emit `[int, str]`.
- Version the protocol: one `rust/version` method returning a crate-level constant, checked at connect.
- Keep the MCU-facing message under the stock 256-byte limit until `$/setMaxMsgSize` behaviour is measured.

Testing strategy (proposal), all runnable on this Mac:

1. `cargo test -p unoq-proto` on the host target: round-trip every message type; golden byte vectors for each method.
2. Cross-check the no_std codec against `rmpv` (host-only dev-dependency): encode with one, decode with the other.
3. Stream decoder tests: feed messages split at every byte boundary, back-to-back messages, truncated and corrupt
   input; it must report Incomplete vs Invalid correctly and never panic.
4. Compile check for the MCU: `cargo build -p unoq-proto --target thumbv8m.main-none-eabihf` in CI to catch
   accidental `std` use.
5. Optional fuzzing of `decode` and the stream decoder on the host.
6. Interop vectors: capture stock RPClite/Python frames (from the router's `--verbose` log or a test client) once on
   a board, store only method names, shapes and lengths, and replay them in tests.

## 8. Timeouts, reconnect and hardening (proposal, grounded in the stock behaviour)

- **Linux client:** connect timeout about 5 s and call timeout about 10 s to match the Python client; on timeout send
  `$/cancelRequest` like the Python client (router handling unread) and drop the pending entry; on disconnect,
  reconnect with exponential backoff and **re-register every method** (stock Python and `ManagedClient` both do this).
- **After a router restart, assume the MCU rebooted** (NRST pulse on stop): re-run any MCU initialisation calls.
- Bound buffers (`MAX_BUF` above, `CodecLimits` in the crate); reject oversize messages instead of growing.
- **MCU:** never block inside a request handler (stock RouterBridge deadlocks if a handler calls back); answer
  unknown methods with an error rather than ignoring them; consider a hardware watchdog for the link task
  (inference).
- Log method names, ids, sizes and timings only, not payloads (good practice carried over from the Conduit repo's
  privacy rule).
- Measure: round-trip latency and throughput at the shipped baud, and again after any baud or transport change
  (Phase 4).

## Open gaps

- Actual link baud on current images (115200 vs 1 Mbit/s); whether any stock component uses SPI3; the spidev node
  for SPI3.
- `networkapi`/`hciapi` method lists; how the router treats `$/cancelRequest`; the `$/setMaxMsgSize` default and
  whether the 256-byte limit (secondary source) can be raised end to end.
- Exact RPClite NOTIFY encoding on the wire.
- Router socket owner, group and mode; how App Lab containers receive the socket (`APP_SOCKET`).
- Multi-client behaviour under load (only a 0-star project's comment).
- The `arduino-router` crate's source and dependencies were not read.
- Embassy LPUART (BufferedUart + GPDMA) and SPI-slave support on U5 are not demonstrated.
- No binary-size numbers for `rmp`/`msgpacker` on `thumbv8m`; whether `msgpacker` builds without alloc.
- No public Rust MCU implementation of the RouterBridge protocol was found.
