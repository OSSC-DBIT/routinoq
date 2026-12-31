# rdash: the router on the server's monitor

A read-only dashboard for the monitor of the computer that feeds the router: is the internet working, download and
upload now (10 min) and over 24 hours, the devices on the Wi-Fi, lookups and blocked ads, temperature, processor,
memory, VPN and speed control. It opens as an app window on that computer's desktop (`system/server/router-screen`);
it does not take over the screen. The admin page (`rweb`) is separate and stays closed to the server.

## What it must not show or do

The server has many users and containers, and all of them reach the router from the same address. So the page has no
login, and:

- **No names and no addresses.** Devices are "Device 1, 2, ...". The structs that read the status files have no fields
  for host names, peer names, IP addresses or keys; a device's MAC is only an in-memory key. Tests look for any name,
  MAC or IP address in every response. The Wi-Fi network's name is shown (every phone nearby sees it anyway).
- **Nothing to change.** GET only, no forms, no files written, no capabilities, no root helper.
- **Only the server.** Three locks say the same address (10.55.0.1): the firewall rule `Allow-Dashboard-Server`
  (`system/router/firewall-dashboard.toml`), `IPAddressAllow` in `rdash.service`, and `allow` in `rdash.toml` (others
  are disconnected without an answer). Unknown host names are refused (DNS rebinding).
- **It cannot slow the router down.** At most 24 connections, silent ones are closed after 30 s, `CPUQuota=25%`,
  `MemoryMax=32M`, `Nice=10`. A program on the server can keep others from seeing the page, but no more than that.

## How it works

One sample a second from the status files in `/run` (`docs/status-files.md`) and the counters in `/sys` and `/proc`;
everything stays in memory (600 samples of 1 s, 1440 of 1 min), so the graphs start empty after a restart. Times are
monotonic, because the board has no RTC; the page puts them on the viewer's clock. A counter that goes down counts as 0.
A daemon that stops writing for 30 s is shown as not reporting, never with its old numbers.

The page's own traffic (about 250 MB a day while it is open) goes over the same cable it measures, so rdash takes what
it sent and received off the uplink's numbers.

| Path | What |
|---|---|
| `/` , `/app.js`, `/style.css`, ... | the page (all built in; nothing from elsewhere) |
| `/api/live?run=RUN&since=T` | the numbers now, and the samples after second T of this run |
| `/api/day` | one mean per minute, up to 24 h |

The page asks once a second (every 5 s while hidden), says "Router not answering since ..." after 6 s without an
answer, and loads itself again when a new version is installed.

## The look

After btop: near-black, thin round boxes with the title in the border, dotted graphs that get brighter with height, block
meters. On top a strip of pixel art, because this is a club: Tux lives between the server and the router. What happens
there is partly real:

| In the picture | What it means |
|---|---|
| blue squares to the router, pink squares to the server | download and upload; the faster, the closer together |
| small screens 1, 2, ... | the connected devices; a lit one is busy, a yellow one is a guest, "+16" are those that do not fit |
| bugs coming down the line, "+18" when they fall | blocked ads and trackers, and how many (see below) |
| a spaceship from the left | the page was just opened or loaded again: Tux lands in the middle, and the ship flies home without him (7 s; a click skips it) |
| "TUX LV11" and its bar | all ads blocked since the router started: level n starts at 20 (n - 1)² |
| broken line with a red sign | no internet; Tux works on it |
| "internet is slow" in yellow, the line stays whole | pings are answered, but too late: a jammed line |
| Tux with a fan | the router is hot |
| everything grey, Tux turned away | the router does not answer |

Every bug stands for ads the router really blocked in that moment; they pile up in front of Tux until the next fight. The
size of a wave, compared with the last 60 on this network (kept in the browser), has a say in the attack, but all seven
normal ones get the same share: each has its turn before one comes again, with at least four different ones in between. The boss comes about every 10 minutes. The white damage numbers are only for show. After 75
seconds without a fight Tux trains on wooden dummies, by the same rules; "TRAINING" stands above them and nothing is
counted.

| Level | Attack |
|---|---|
| 1 | the snowball submachine gun |
| 2 | the lightning flash with the sword, asleep; the rocket launcher |
| 3 | hollow purple (shots stop in the air before Tux, then blue and red become one purple ball; the domain expansion, another space over the whole strip, comes before it only every 14 to 18 minutes at most); the dimension slash that cuts the whole picture in two |
| 4 | "Arise." and an army of shadow penguins, which the beaten ads have to join; the drums, after which Tux gets up all in white |
| 5 | one boss: golden hair and lightning, silver hair and nothing hits any more, the ice beam and an iceberg |
| 6 | only in a real flood (at least 300 blocked ads in a minute and three times what is usual here), at most every 20 minutes: Tux is knocked down, the black armour closes around him, and he goes through a hundred of them |

### Berserk mode

While Berserk mode is on (the admin page), "ads blocked" says until when, and the strip is another world: a black sun over a
burning town, and the Black Swordsman. When it is switched on, the mark on Tux's neck bleeds, the sun goes out and the armour
closes around him, plate by plate. In it he is twice his size: a horned wolf's helm with his beak behind the teeth, a torn
cape, an iron arm and a sword that is longer than he is tall. When the hour is over the armour breaks and he is Tux again.

Up to seven ads at a time come for him then, and he has his own answers to them. The size of the wave has a say in which; none
comes again before three others had their turn:

| Level | Attack |
|---|---|
| 2 | the bow on his iron arm; one step and one cut |
| 3 | the cannon behind his iron hand; round and round, right through them |
| 4 | a leap out of the picture and down again, so that the ground breaks open; the lights go out, and only his red eye moves |
| 5 | the boss, about every 10 minutes: a horned demon, cut in two from top to bottom |
| 6 | the flood, as above, without the knock-down |

The heaviest blows are shown for a moment black on white, like a page of a manga. Between the fights he keeps watch with his hands
on the sword, walks, drags the sword through sparks, trains, roars, grills a fish at a fire with the sword within reach, and holds
the beast in the armour on its chain. New devices are told to stay behind him. The numbers, the devices and the yellow "+18" are
as real as always.

After the drums, the boss and the flood Tux is hungry: he looks for meat and gets a mountain of fish. The deck and the
clocks are kept in the browser, so loading the page again does not start them over.

The rest (electric guitar, fishing, juggling, naps, ...) is for fun; a click starts another act. Every state is also said in words
in the top line or the alert strip, never by Tux alone. "pause" stops the animation; it starts paused when the desktop
asks for less motion. `assets/scene.js` draws all of it on one canvas at 12 frames a second (`Scene`; the art is text in
that file), `assets/knight.js` the one in the armour (built from joints for every frame, so he can swing the sword), `assets/app.js` does the numbers, and an error in the scene cannot stop them.

The device list is live: every device on the Wi-Fi, up to 64 at a time, once a second (`apd` reports every few seconds
who is connected).

The font is the admin page's Geist Mono (`crates/rweb/assets/fonts`). The Linux penguin Tux is by Larry Ewing; this one is
drawn for this page.

## Install

(Switched off on the router since 2026-12-31: `rtui`, the same dashboard in a terminal, took its place. `sudo deploy
dashboard-off` stopped it and closed its port; nothing was deleted. The steps below bring it back.)

On the router (stage `rdash`, `rdash.service`, `rdash.toml.example`, `firewall-dashboard.toml` and `deploy` first):

    sudo install -m 0755 ~/bin/stage/deploy /usr/local/sbin/deploy && sync
    sudo deploy dashboard          # then, from a new ssh session:
    sudo deploy firewall-commit

On the server, as the desktop user (no root, no packages; `remove` takes it all away again):

    ./router-screen install --web

From then on nothing has to be opened by hand: a small watcher in the desktop session (`~/.config/autostart`) opens the
window when the router is plugged in and closes it 15 s after it is unplugged. A window closed by hand stays closed until
the next time the router is plugged in; the applications menu opens it at any time. `install --web --manual`: only the menu entry.

Off: `sudo deploy dashboard-off`, then `sudo deploy firewall-commit` from a new session. Previous version: `sudo deploy rollback rdash`.

## Tests

`cargo test -p rdash`; `system/tests/rdash-netns-test.sh` (the real firewall and traffic, a connection flood) and
`system/tests/deploy-dashboard-test.sh`, both in `regress.sh`.
