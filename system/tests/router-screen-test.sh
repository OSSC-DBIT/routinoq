#!/usr/bin/env bash
# system/server/router-screen: does the window open when the router is plugged in and close when it is unplugged?
# WITHOUT root, in a throwaway network namespace with a real link that comes and goes, a made-up home and a stand-in
# browser. For a desktop Linux (not the board): bash router-screen-test.sh [ROUTER-SCREEN] . Takes about 90 s.
set -u
RS=$(readlink -f "${1:-$(dirname "$0")/../server/router-screen}")
if [ -z "${RST_INNER:-}" ]; then
  exec env RST_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc --mount bash "$0" "$RS"
fi
T=$(mktemp -d); FAILS=0
trap 'kill $(jobs -p) 2>/dev/null; pkill -f "$T/home" ; sleep 0.3; rm -rf "$T"' EXIT
pass() { echo "PASS  $*"; }; fail() { echo "FAIL  $*"; FAILS=$((FAILS + 1)); }
is() { [ "$2" = "$3" ] && pass "$1" || fail "$1 (got '$2', want '$3')"; }
# within SECONDS TEXT CONDITION...
within() { local n=$1 t=$2 i; shift 2; for ((i = 0; i < n * 5; i++)); do "$@" && { pass "$t (after $((i / 5)) s)"; return; }; sleep 0.2; done; fail "$t (not in $n s)"; }
stays() { local n=$1 t=$2 i; shift 2; for ((i = 0; i < n * 5; i++)); do "$@" || { fail "$t (changed after $((i / 5)) s)"; return; }; sleep 0.2; done; pass "$t"; }
mkdir -p "$T/home" "$T/bin" "$T/run"
export HOME=$T/home XDG_RUNTIME_DIR=$T/run DISPLAY=:77 PATH=$T/bin:$PATH; unset XDG_DATA_HOME XDG_CONFIG_HOME WAYLAND_DISPLAY
# the stand-ins: a browser that stays until it is told to go, `id` with a normal user, notifications to a file
printf '#!/usr/bin/env bash\necho "$*" >> %q\nwhile :; do sleep 0.5; done\n' "$T/opened" > "$T/bin/firefox"
printf '#!/bin/sh\n[ -n "$RST_ASK" ] && { echo 1000; exit; }\nexec /usr/bin/id "$@"\n' > "$T/bin/id"
printf '#!/bin/sh\necho "$*" >> %s\n' "$T/notes" > "$T/bin/notify-send"
chmod +x "$T/bin/"*; : > "$T/opened"; : > "$T/notes"
rs() { bash "$T/rs" "$@"; }
# inside the namespace we are user 0, for pgrep too: only the "not as root" check gets the made-up answer
sed 's/^\[ "$(id -u)" -ne 0 \]/[ "$(RST_ASK=1 id -u)" -ne 0 ]/' "$RS" > "$T/rs"
for b in google-chrome google-chrome-stable chromium chromium-browser brave-browser; do command -v $b >/dev/null && sed -i "s/ $b / /" "$T/rs"; done

# --- a computer with a way to the internet, and the router's cable -------------------------------------------
ip link set lo up; ip link add lan0 type dummy; ip addr add 192.0.2.10/24 dev lan0; ip link set lan0 up; ip route add default via 192.0.2.1
unshare --net sleep 100000 & R=$!; sleep 0.3
router() { nsenter --target "$R" --net "$@"; }
plug() {
  ip link add up0 type veth peer name usb0 && ip link set usb0 netns "$R" && ip addr add 10.55.0.1/24 dev up0 && ip link set up0 up
  router sh -c 'ip link set lo up; ip addr add 10.55.0.2/24 dev usb0; ip link set usb0 up'
}
unplug() { ip link del up0; }
serve() { router python3 -m http.server 8088 --bind 0.0.0.0 --directory "$T/run" >/dev/null 2>&1 & WEB=$!; }
opened() { [ "$(wc -l < "$T/opened")" = "$1" ]; }
open_now() { pgrep -f -- "--profile $T/home" >/dev/null; }
closed_now() { ! open_now; }

# --- by itself -----------------------------------------------------------------------------------------------
rs install > "$T/out" 2>&1; is "install, the router unplugged" "$?" 0
is "  the watcher is in the autostart" "$(grep -c "^Exec=\"$T/home/.local/share/router-screen/watch\"" "$T/home/.config/autostart/router-screen.desktop")" 1
stays 5 "  unplugged: no window" closed_now
"$T/home/.local/share/router-screen/start"; is "  opened from the menu: says it is not connected" "$(grep -c 'not connected.*opens by itself' "$T/notes")" 1
plug; stays 5 "plugged in, still starting: no window yet" closed_now
serve; within 8 "the router answers: the window opens" open_now
is "  with the dashboard's address" "$(grep -c 'http://10.55.0.2:8088/$' "$T/opened")" 1
kill $WEB; stays 18 "plugged in but silent: the window stays (the page says so)" open_now
serve; stays 4 "  it answers again: no second window" opened 1
unplug; stays 8 "unplugged for a moment: the window stays" open_now
plug; stays 14 "  plugged in again: the same window" opened 1
unplug; within 25 "unplugged: the window closes" closed_now
plug; within 8 "plugged in again: the window opens" open_now; is "  one new window" "$(wc -l < "$T/opened")" 2
pkill -f -- "--profile $T/home"; stays 7 "closed by hand: it stays closed" closed_now
"$T/home/.local/share/router-screen/watch" & sleep 4
is "a second watcher (next login): only one is left" "$(pgrep -fc "$T/home/.local/share/router-screen/watch\$")" 1
rs install --manual > /dev/null 2>&1; is "install --manual: no watcher, no autostart" "$(pgrep -fc "router-screen/watch\$") $(ls "$T/home/.config/autostart" | wc -l)" "0 0"
rs install > /dev/null 2>&1; within 8 "install again: opens" open_now
rs remove > /dev/null; is "remove: window and watcher are gone" "$(pgrep -fc "$T/home")" 0
is "  no file is left" "$(find "$T/home" -type f | grep -v mimeinfo.cache | wc -l)" 0
echo "== $FAILS failure(s)"; exit $((FAILS > 0))
