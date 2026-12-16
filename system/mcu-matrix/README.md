# OSSC on the UNO Q LED matrix

`ossc_matrix/ossc_matrix.ino` animates Tux on the 8x13 matrix (8 grey levels).

**v6 (demos, flashed 2026-12-16 06:46 IST; v5.2's slot in `/var/lib/rustino/mcu-sketch-slot-before-20261216-064611.bin`):**
v5 drives a 16x2 LCD (`lcd_text`, v5.1 own characters, v5.2 an animated LCD Tux); v6 adds the admin page's demos.
`gen.py` also writes `crates/ledd/src/anims.rs` (what `led_play` can play, with the button labels), so the LED
page, ledd and the sketch share one list. Compiled on the board: 115,440 bytes (sha256 e35dd5ac...).

| Method (v5, v6) | Params | Result |
|---|---|---|
| `lcd_text` | two strings, 16 characters each (codes 1..8: own characters, 0x7F full block, '`' degree) | the LCD's I2C address, 0 = none, -1 = busy |
| `led_play` | an animation of `anims.h`, not "rest" | 1 if it will play (as an event, after the heart and the hello, cut short by any later event; "boot" is a lap then "arrive"), 0 if not (booting, level 0) |
| `lcd_tux` | 1 blink, 2 look around, 3 wave, 4 waddle, 5 hop | the LCD's address; the LCD's Tux does that move next |

**v4 (Tux animations, flashed 2026-12-15 21:46 IST; v3's source is kept in `v3/`, its slot in
`/var/lib/rustino/mcu-sketch-slot-before-20261215-214622.bin`):** the frames come from `anim/tux.anim`
(sprites as ASCII art, animations as timed steps; the format is at the top of the file). `anim/gen.py`
(Python 3, no dependencies) validates it and writes `ossc_matrix/anims.h` (commit it: the board builds
from it) and `anim/preview.html`, a browser player with a router simulation:
`python3 system/mcu-matrix/anim/gen.py`. The sketch plays "boot" (Tux runs across) until ledd calls
`led_mode(1|2)` (2 min at most), then "arrive", then "rest" (stands, blinks) with a random `idle` animation
after every 1-3 rests (mode 1; mode 2: rest only); `led_event(1)` / `led_event(2)` cut the current animation short for
"heart" / "hello": from an idle animation the picture fades out and the event fades in from Tux at home; from
"rest" it starts at once. A heart cuts a hello short, a hello waits for a heart; repeated events collapse. The infinity animation before the sketch starts is the MCU loader's (`bootanimation` flash
partition, played until Linux signals "booted"); this sketch does not change it. Compiled on the board:
103,756 bytes (13 %) (hello wave and fades, flashed 22:31 IST; the Tux-only set before it was flashed 22:16 IST; the first v4 build is in slot backup `mcu-sketch-slot-before-20261215-221653.bin`). Note: the Arduino builder puts function prototypes above any
`enum` in the .ino, so the sketch uses `#define`s for its constants.

| Method (v4) | Params | Result |
|---|---|---|
| `led_mode` | 0 boot run, 1 idle with animations, 2 calm | the mode now in force; RPC error 0xFD otherwise |
| `led_event` | 1 = heart, 2 = hello (a known device is back) | 1 if it will play, 0 if not (still booting, or level 0) |

Build and flash v4 (as for v3; the build directory is the arduino user's `~/tux-sketch`):
```sh
arduino-cli compile -b arduino:zephyr:unoq --output-dir ~/tux-sketch/build ~/tux-sketch/ossc_matrix
sudo ~/mcu-matrix/flash-sketch-only /home/arduino/tux-sketch/build/ossc_matrix.ino.elf-zsk.bin
```

**v3 (night mode, flashed 2026-12-15 04:20 IST; v2's source is kept in `v2/`):** two RPCs through `Arduino_RouterBridge`, called from Linux by
`ledd` (crates/ledd) through the arduino-router:

| Method | Params | Result |
|---|---|---|
| `led_level` | integer 0..7 (0 = off, 7 = full; every grey level scaled, rounded up) | the level now in force; RPC error 0xFD for anything else |
| `led_get` | none | the level now in force |

`Bridge.provide()` handlers run in the library's own "bridge" thread (`Bridge.update()` in a loop), not in `loop()`
(`provide_safe()` would only run between `loop()` iterations, i.e. every few seconds here): they only store the
level in an atomic; `loop()` draws, and its waits (`wait()`, 20 ms steps) redraw as soon as the level changes, so
"off" takes effect at once. `Bridge.begin()` waits in `setup()` until the router answers (the router releases the
MCU only once it is up), after the first Tux frame is drawn. After every MCU reset the level is 7 again; ledd checks
it every 30 s and sends its level again. Compiled on the board: 83,596 bytes (10 %), globals 33,264 bytes.

## Build (on the board, as `arduino`, no root, MCU untouched)
```sh
arduino-cli compile -b arduino:zephyr:unoq --output-dir ~/mcu-matrix/build ~/mcu-matrix/ossc_matrix
```
The core (arduino:zephyr 1.1.0) refuses any sketch without Arduino's `Arduino_RouterBridge` library; it was installed
on 2026-12-14 with `arduino-cli lib install Arduino_RouterBridge` into `~/Arduino/libraries` (user files, with
Arduino_RPClite, MsgPack, ArxContainer, ArxTypeTraits, DebugLog). Result: 68,356 bytes (8% of the slot).

Night-mode build (v3), compiled 2026-12-15 by the TP-Link-parity work, in the arduino user's own directory:
```sh
arduino-cli compile -b arduino:zephyr:unoq --output-dir ~/tplink-sketch/build ~/tplink-sketch/ossc_matrix
# -> ~/tplink-sketch/build/ossc_matrix.ino.elf-zsk.bin (83,596 bytes)
```
Flash it (coordinator, root) with `sudo ~/mcu-matrix/flash-sketch-only /home/arduino/tplink-sketch/build/ossc_matrix.ino.elf-zsk.bin`,
then check with `bash ~/bin/tests/ledd-mcu-test.sh` (set/get, the daemon's night level, back to 7).

## Flash: `flash-sketch-only` (root), never the loader
```sh
sudo ~/mcu-matrix/flash-sketch-only /home/arduino/mcu-matrix/build/ossc_matrix.ino.elf-zsk.bin
sudo ~/mcu-matrix/flash-sketch-only --restore /var/lib/rustino/mcu-sketch-slot-before-<time>.bin   # undo
```
Why not `arduino-cli upload`: the core's `flash_sketch.cfg` **rewrites the loader at 0x08000000 whenever it differs
from the core's copy**, then writes the sketch; its upload tool (`remoteocd`) also goes through adb. This script uses
the board's own OpenOCD (`/opt/openocd`, GPIO SWD, the same invocation as the 2026-12-06 flash backup) and:
1. refuses without root, without `/var/lib/arduino-unoq-config/bootloader_burned.flag`, or if the file is not a
   dynamic sketch (`.elf-zsk.bin`, ELF header) of 1 KB .. 768 KB;
2. read-only: verifies the MCU's loader against the core's `zephyr-arduino_uno_q_stm32u585xx.elf`; a mismatch means
   **nothing is written** (the sketch is linked against that loader);
3. read-only: saves the first 256 KB of the sketch slot to `/var/lib/rustino/` (for `--restore`);
4. erases and writes only the sketch's own sectors at 0x08100000, verifies, then Arduino's closing sequence
   (`reset halt; resume; mww 0x40036400 0xCAFFEEEE; mww 0xE000EDF0 0xA05F0000`).
The write steps exist only inside the "loader matches" branch of the OpenOCD script; the four outcomes (mismatch,
save failure, write failure, success) were dry-run with tclsh on the Mac. Never used: burn-bootloader, mass erase,
option bytes, the old 0x080F0000 slot.

Offline check done first (2026-12-14): the loader's three flash segments (265,460 bytes) in the core's ELF are
byte-identical to 0x08000000.. in the private flash dump `backup/mcu/unoq-mcu-flash-20261206.bin`.
