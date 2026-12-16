# ledd: LED matrix night mode and Tux's animations

The UNO Q's 8x13 LED matrix runs the OSSC sketch (`system/mcu-matrix/ossc_matrix`: Tux; v4 animates
him, see `system/mcu-matrix/README.md`). Since v3 the sketch offers two RPCs through Arduino_RouterBridge, and ledd calls them
from Linux through the arduino-router's unix socket with MessagePack-RPC (`unoq-proto` framing):

| Method | Params | Result | Notes |
|---|---|---|---|
| `led_level` | one integer 0..7 | the level now in force | 0 = matrix off, 7 = full; every grey level is scaled (rounded up, so a dim level still shows every lit pixel); out of range: RPC error 0xFD |
| `led_get` | none | the level now in force | |
| `led_mode` (v4) | 0, 1 or 2 | the mode now in force | 0 = boot run (Tux runs across), 1 = idle with random animations, 2 = calm (stands and blinks) |
| `led_event` (v4) | 1 or 2 | 1 if it plays, 0 if not | 1 = the new-device heart, 2 = hello (Tux waves); 0 while booting or at level 0 |

**Effects (v4, `[effects]` in led.toml, all on by default).** The sketch runs Tux across the matrix from
its start until ledd sends `led_mode`: ledd does so once apd's `/run/apd/status.json` is fresh (the
Wi-Fi is up), and again every 5 s (each arduino-router restart resets the MCU, which starts over in its
boot run; without ledd the sketch stops after 2 min anyway). Each MAC in apd's client lists that is not in
`$STATE_DIRECTORY/known-devices` (0600, oldest first, at most 4096) is added there, and gets a heart
unless the level is 0, hearts are off, or it is a guest with `guests = false`. On the first run (no file)
the devices already connected, and all that join in the next 10 min, are learnt silently. A known device
that was not in the lists for 5 min or more (or not since ledd started) gets a hello wave (`hello_wave`), but
not in the first 2 min after the first list (at boot everything reconnects) and at most one every 20 s. A sketch without `led_mode` (v3) is asked again every
5 min and the brightness works as before.

Requests are `[0, 1, "led_level", [N]]`, answers `[1, 1, nil, N]` or `[1, 1, [code, "text"], nil]`.
The router answers `[2, "method led_level not available"]` while the MCU runs a sketch without
the method; ledd reports that as "the MCU sketch does not provide led_level (flash the
night-mode sketch)". The MCU starts at level 7 after every reset (the router resets it when it
restarts).

**LCD (sketch v5, `[lcd]` in led.toml: `enabled`, `page_s`).** A 16x2 HD44780 with a PCF8574 backpack on the
MCU's SDA/SCL (next to AREF), powered from 3.3V (`lcd_text(str, str)`). Two windows in turn (the home screen 2 x `page_s`,
the Wi-Fi window 4 x `page_s`: 10 and 20 s by default): Tux (animated by sketch v5.2: blinks, looks around, waves, waddles, hops), a mood ("All good", "Offline!",
"Too hot!" from 70 C, "Quiet" with no devices), the clock (once NTP has set it), the devices or on every other visit
a fun line ("On guard!"), and the board's temperature ("41`C" = 41 degrees C, alertd); then the Wi-Fi's band and channel, the download speed ("850 kb/s", "12.3 Mb/s") and how much was
downloaded today ("1.4GB"; from midnight local time, kept in memory so a restart starts it at 0; both from apd's
per-device byte counters, so Wi-Fi only). No uptime, ping or DNS figures. "New device!" / "Welcome back!" for 6 s with a heart / hello. Sketch v5.1 has the 8 own characters (codes 1..8: arrows, heart, mini Tux, bar
cells; 0x7F a full block; v5 shows spaces for them). Never names, MACs
or secrets. The text is resent every 30 s (an MCU reset blanks it); without an LCD the sketch is asked every
30 s. The backlight follows the matrix (off at level 0).

**Demos (sketch v6, the admin page's LED page).** The page's Demo card has a "Show on" choice (LED matrix, the
default, or LCD screen) and a button for each thing ledd offers in its status (`demos`: the matrix's
animations from `anims.rs`, generated from tux.anim; the LCD's windows, banners and Tux moves). A button makes
rweb write one line, `<id> matrix|lcd <name>`, to `/run/rweb/led-demo` (rweb's runtime directory, 0644); ledd
reads it every second and plays a new id once (`led_play`, `lcd_tux`, or its own LCD windows and banners), and
puts the outcome in `last_demo`. The request there when ledd starts is not played. rweb never talks to the MCU.

## Commands

```
ledd set N [--socket PATH]     one call (0 = off .. 7 = full); prints "level N"
ledd get [--socket PATH]       the level the matrix shows now
ledd mode N [--socket PATH]    v4: 0 boot run, 1 idle with animations, 2 calm; prints "mode N"
ledd heart [--socket PATH]     v4: play the heart; prints "heart 1" (or 0: booting or level 0)
ledd hello [--socket PATH]     v4: Tux waves hello; prints "hello 1" (or 0)
ledd lcd L1 L2 [--socket PATH] v5: two lines on the LCD; prints "lcd 39" (the I2C address; 0 = no LCD)
ledd play NAME [--socket PATH] v6: play one animation (dance, rock, pong, ...); prints "play 1" (or 0)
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
