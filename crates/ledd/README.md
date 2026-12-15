# ledd: LED matrix night mode

The UNO Q's 8x13 LED matrix runs the OSSC sketch (`system/mcu-matrix/ossc_matrix`: Tux and
"OSSC"). Since v3 the sketch offers two RPCs through Arduino_RouterBridge, and ledd calls them
from Linux through the arduino-router's unix socket with MessagePack-RPC (`unoq-proto` framing):

| Method | Params | Result | Notes |
|---|---|---|---|
| `led_level` | one integer 0..7 | the level now in force | 0 = matrix off, 7 = full; every grey level is scaled (rounded up, so a dim level still shows every lit pixel); out of range: RPC error 0xFD |
| `led_get` | none | the level now in force | |

Requests are `[0, 1, "led_level", [N]]`, answers `[1, 1, nil, N]` or `[1, 1, [code, "text"], nil]`.
The router answers `[2, "method led_level not available"]` while the MCU runs a sketch without
the method; ledd reports that as "the MCU sketch does not provide led_level (flash the
night-mode sketch)". The MCU starts at level 7 after every reset (the router resets it when it
restarts).

## Commands

```
ledd set N [--socket PATH]     one call (0 = off .. 7 = full); prints "level N"
ledd get [--socket PATH]       the level the matrix shows now
ledd run [--config PATH]       the daemon (ledd.service)
ledd check-config PATH         validate led.toml and say what it would do now
ledd example                   the default led.toml
```

The socket is `--socket`, else `$ARDUINO_ROUTER_SOCKET`, else `/var/run/arduino-router.sock`
(0660 root:arduino-router: the user needs that group). Timeout 3 s per call. Exit status 1 on an
RPC failure, 2 on bad arguments.

## /etc/rustino/led.toml

```toml
brightness = 7                          # 0..7: the normal level (0 = always off)
socket = "/var/run/arduino-router.sock"
[night]
enabled = false
days = ["all"]                          # the nights it starts on: mon..sun, "all", "weekdays", "weekend"
from = "22:00"                          # local time (/etc/localtime)
to = "07:00"                            # before `from`: ends the next morning
brightness = 0                          # 0 = off at night, 1..6 dimmed (7 = no change)
```

A missing file is these defaults. Unknown keys are refused; `[night]` is checked even while
`enabled = false` (so a saved file never fails later). Levels are integers 0..7, times `HH:MM`
(`to` may be `24:00`), `from` != `to`, `socket` absolute.

## The daemon

- Every second: the wanted level (night level inside the window, local time; the zone is
  re-read within 10 s when /etc/localtime changes). It is sent when it changes, checked with
  `led_get` every 30 s (a reset MCU is at full brightness again: sent at once), and sent anyway
  every 5 min. Failures (no router, no method, timeout) are retried after 5 s, doubling to 60 s;
  each new error text is logged once.
- **SIGHUP** re-reads led.toml and sends its level at once (`systemctl reload ledd`); a broken
  file is logged and the running settings stay. rweb's apply path may restart it as well.
- **Status** `/run/ledd/status.json` (0644, rewritten every 5 s and on changes, removed at stop):

```json
{"version":1,"updated":1797262177,"level":0,"wanted":0,"night":true,"next_change":1797297000,"mcu":"ok"}
```

  `level` is what the MCU confirmed last (null until it answers, and after a failure), `wanted`
  what the config asks for now, `next_change` when that changes next (unix s, within 8 days),
  `mcu` "ok" or "error: <text>".
- **Unit** `ledd.service`: DynamicUser with `SupplementaryGroups=arduino-router`, no capabilities,
  `PrivateNetwork=yes`, `RestrictAddressFamilies=AF_UNIX`, 16 MB memory cap.

## Deploy

```sh
sudo install -m 0755 ledd /usr/local/bin/
sudo install -m 0644 ledd.service /etc/systemd/system/
[ -e /etc/rustino/led.toml ] || sudo install -m 0644 led.toml.example /etc/rustino/led.toml
sudo ledd check-config /etc/rustino/led.toml
sudo systemctl daemon-reload && sudo systemctl enable --now ledd
```

Before the night-mode sketch is flashed, `ledd get` says the sketch does not provide the method
and the daemon keeps retrying every minute (harmless).
