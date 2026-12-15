# rrouter

A drop-in Rust replacement for Arduino's Go `arduino-router` **0.11.0** (github.com/arduino/arduino-router,
tag `v0.11.0`, commit `cb7b2cecee1c`): the Linux side of the UNO Q's MPU <-> MCU MessagePack-RPC link. The MCU
firmware stays stock and untouched. rrouter speaks the same protocol on the same serial port, serves the same Unix
socket, and accepts the same flags. So it replaces the binary through a systemd drop-in, with nothing else
changed: the Imola drop-in's GPIO lines (BOOT0 37=0 before start, 70=1 after ready, 70=0/38 pulse after stop)
still run as they do today.

## Behaviour parity (Go -> Rust)

| Go (v0.11.0) | rrouter | Notes |
|---|---|---|
| main.go `main` (cobra/pflag flags, `ARDUINO_ROUTER_SOCKET`, `version`, help text) | `cli::parse`, `main` | Same names, shorthands, defaults, help text; `-u X`, `-u=X`, `-uX`, `--x=y`, `-v`, `--`; exit 1 + "Error: ..." on bad flags |
| `startRouter`: TCP, Unix socket (remove stale file, chmod 0660, group `arduino-router`) | `server::Server::start` | Fatal errors and their messages as in Go |
| `startRouter`: `--after-ready` via `sh -c`, output discarded, run once the listeners are up | `server::Server::start` | Logs "Executed after-ready command successfully"; does not wait for the MCU, same as Go |
| `startRouter`: SIGINT/SIGTERM close listeners, exit 0 | `server::run`, `Server::shutdown` | The socket file is removed (Go's Unix listener unlinks it) |
| serial goroutine + `waitForPort` + `$/serial/open`, `$/serial/close` | `serial::SerialCtl::run`, `call` | Reopens after failures; close answers only once the port is closed |
| go.bug.st/serial `nativeOpen`/`SetMode`/`setRawMode` | `serial::SerialPort::open`/`configure` | Raw 8N1, CRTSCTS off, VMIN=1 VTIME=0, any baud (termios2), modem bits untouched, TIOCEXCL |
| msgpackrouter `connectionLoop` request handler: `$/register`, `$/unregister`, `$/reset`, `$/setMaxMsgSize`, internal, forward | `router::Router::on_request` | Same error codes 1-6 and messages, including `%T` type names (e.g. "got int8") |
| notification handler: `$/setMaxMsgSize`, internal (result discarded), forward, else lost | `router::Router::on_notification` | |
| `registerMethod` / `removeSingleMethodFromConnection` / `removeMethodsFromConnection` | `Router::register` / `unregister` / connection cleanup | Routes dropped on disconnect |
| msgpackrpc `decodeRpcPacket` + `Run` | `rpc::decode` + `Router::connection_loop` | Invalid RPC shapes skipped and logged; non-MessagePack bytes end the connection |
| `sendRequest` (per-peer ids 1, 2, ... wrapping u32), `handleIncomingResponse`, `fwdRes` | `Conn::next_id`, `Router::on_response`, `reply_raw` | Params and responses forwarded byte for byte (float widths kept) |
| `SetMaxOutgoingMessageSize` + `LimitedBuffer` | `Conn::send` (`SendError::Limit`) | Oversized response -> error 6; oversized request -> error 6 to the caller; oversized notification dropped |
| `send` with `UseCompactInts(true)` | `rpc::{request, response, notification, val}` | Smallest int/str/bin/array encodings |
| monitorapi (`mon/connected/read/write/reset`, 1024-byte pipe, 500 ms per-client deadline when several) | `monitor::Monitor` | |
| network-api (`tcp/*`, `udp/*`, shared id counter) | `net::NetApi` | Same parameters, codes, messages; `tcp/connectSSL` via rustls (feature `tls`, default on) |
| hciapi Linux (`hci/open/send/recv/avail/close`) | `hci::Hci` | Linux only, like Go |
| `$/version` | `api::Api::call` | Answers `0.11.0` |

## Deliberate differences

- **Internal methods run as their own task.** They don't block the caller's link. In Go, `tcp/accept`,
  `udp/awaitPacket` or `$/serial/close` stall the calling connection's read loop, which is the MCU link itself
  when the sketch calls them. Responses may therefore come back in a different order, which MessagePack-RPC
  allows.
- **`$/serial/close` sent over the serial link itself is answered.** Go deadlocks in that case.
- **`tcp/connectSSL` with one parameter returns the parameter-count error.** Go indexes `params[1]` and panics,
  crashing the whole router.
- **An existing but unopenable serial device is retried every 1 s.** Go retries in a tight loop. A missing
  device node is polled every 250 ms instead of watched with fsnotify.
- **Incoming messages are capped at 1 MiB per message** (Go has no cap). Allocations for `tcp/read` (1 MiB) and
  `hci/recv` (64 KiB) are capped too, where Go allocates whatever the caller asks for.
- **OS error texts are Rust's** (e.g. "Connection refused (os error 111)"). Go's would be e.g.
  "dial tcp ...: connect: connection refused". The codes and the message prefixes are the same.
- **Logs drop the timestamp under journald** (journald adds its own). Event texts are the same.
- **TLS uses rustls with *ring*:** TLS 1.2/1.3, no post-quantum key exchange; Go 1.25 also offers X25519MLKEM768.
- **`version` prints `Arduino Router 0.11.0 (rrouter 0.1.0)`.**
- **Same as Go, kept as is:** a request forwarded to a peer that disconnects before answering is never answered.
  The caller times out.

## Swap the binary (on the board, as root)

```sh
install -m 0755 rrouter /usr/local/bin/rrouter
mkdir -p /etc/systemd/system/arduino-router.service.d
cat > /etc/systemd/system/arduino-router.service.d/90-rrouter.conf <<'EOF'
# rrouter (Rust) instead of the Go arduino-router: same arguments as 10-imola.conf.
# The ExecStartPre/ExecStopPost GPIO lines of 10-imola.conf stay in force.
[Service]
ExecStart=
ExecStart=/usr/local/bin/rrouter --unix-port /var/run/arduino-router.sock --serial-port /dev/ttyHS1 --serial-baudrate 115200 --after-ready '/usr/bin/gpioset -c /dev/gpiochip1 -t0 70=1'
EOF
systemctl daemon-reload
systemctl restart arduino-router.service   # restarting pulses the MCU reset, as with the Go router
journalctl -u arduino-router -b -o cat | tail   # "Opened serial connection", "Executed after-ready command successfully"
```

Check: the LED matrix's ∞ animation ends (GPIO 70 raised), `systemctl status arduino-router` is active, and a
client works (`unoq-agent version` prints `0.11.0`).

### Go back

```sh
rm /etc/systemd/system/arduino-router.service.d/90-rrouter.conf
systemctl daemon-reload && systemctl restart arduino-router.service
```

## Benchmark plan (stock Go vs rrouter, same board, same day)

Use `crates/unoq-agent`'s harness, which already measured the stock router (`benchmarks/`). For each router,
cold-start the board, wait 2 min, then:

1. `unoq-agent version`: round trip to the router itself (`$/version`).
2. `unoq-agent bench --iters 2000 --window 8 --sizes 16,256,4096,65536`: Linux client -> router -> Linux
   provider (`echo-serve`): per-call latency p50/p99 and calls/s per size. This isolates the router's own cost
   from the 115200-baud UART.
3. `lat` / `tput` against a method the stock sketch provides: the same through the MCU. Expect UART-bound and
   equal numbers; this checks that nothing got slower.
4. Resources: router RSS (`/proc/<pid>/status` VmRSS), CPU seconds over the bench (`/proc/<pid>/stat`), start-up
   time (journal "Listening on Unix socket" to "Executed after-ready command successfully"), and power-on to the
   end of the ∞ animation (bootprof).

Record runs under `benchmarks/results/` with `--impl go|rust` tags, as the stock runs were.

## Risks for the first run on the real MCU

- **Serial settings.** RTS/CTS is off, as in Go. If the MCU sketch relied on modem lines, the setup is the same
  as before. The termios2 baud path is new; check `stty -F /dev/ttyHS1` shows 115200 raw.
- **The sketch's start-up calls.** `$/setMaxMsgSize` and `$/register` arrive right after the MCU reset. A sketch
  that registers before rrouter has opened the port would lose those messages, but the Go router has the same
  race. Watch `-v` logs on the first run.
- **App Lab (`arduino-app-cli`) and Docker containers talk to the socket.** Its owner, group and mode match Go;
  check that a containerised app still connects.
- **`hci/*` was not tested on hardware** (no Bluetooth stack on the trimmed board).

## Tests

`cargo test -p rrouter`:
- **Unit tests:** packet decoding, encoding, the CLI and the logger.
- **Protocol tests (in-memory peers):** id remapping with concurrent calls, the MCU calling Linux providers,
  byte-exact notifications (Go's "complicatedObject"), register/unregister/reset rules, disconnect cleanup,
  `$/setMaxMsgSize` on requests, responses and notifications, invalid packets, garbage, oversized messages, and
  a slow provider.
- **Server tests:**
  - after-ready timing and socket mode
  - the monitor proxy end to end
  - the network API (TCP and UDP)
  - unoq-agent's client and benchmark
  - the serial link over a pty, including close and reopen
  - waiting for a device node, and an MCU hangup
  - the binary's CLI and SIGTERM handling
