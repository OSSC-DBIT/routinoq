#!/usr/bin/env bash
# system/server/router-screen: does the window open when the router is plugged in and close when it is unplugged?
# Both ways, the terminal window and the web page. WITHOUT root, in throwaway network namespaces with a real
# link that comes and goes, a made-up home and a stand-in terminal or browser; the router is a real sshd with the real
# rtui. For a desktop Linux (not the board): bash router-screen-test.sh [ROUTER-SCREEN] [RTUI] ["web1 web2 web3 terminal"] .
# The parts do not depend on each other and run at the same time: about 55 s.
set -u
RS=$(readlink -f "${1:-$(dirname "$0")/../server/router-screen}"); RTUI=$(readlink -f "${2:-$HOME/bin/stage/rtui}")
if [ -z "${RST_INNER:-}" ]; then
  L=$(mktemp -d); F=0
  P=${3:-web1 web2 web3 terminal}
  for p in $P; do
    RST_INNER=1 RST_PART=$p RST_UID=$(id -u) RST_GID=$(id -g) unshare --user --map-root-user --net --pid --fork --kill-child --mount-proc --mount bash "$0" "$RS" "$RTUI" > "$L/$p" 2>&1 & eval "pid_$p=$!"
  done
  for p in $P; do eval "wait \$pid_$p" || F=1; echo "=== $p"; cat "$L/$p"; done
  rm -rf "$L"; exit $F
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
[ $RST_PART = terminal ] || printf '#!/usr/bin/env bash\necho "$*" >> %q\nwhile :; do sleep 0.5; done\n' "$T/opened" > "$T/bin/firefox"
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
# how many watchers: the fewest seen in a second (one that starts a command is there twice for a moment)
watchers() { local i n least=99; for i in {1..10}; do n=$(pgrep -fc "/router-screen/watch\$"); [ "$n" -lt $least ] && least=$n; sleep 0.1; done; echo $least; }
web_is_open() { plug; serve; rs install --web > /dev/null 2>&1; within 8 "(the window is open)" open_now; }
finished() { echo "== $FAILS failure(s)"; exit $((FAILS > 0)); }

if [ $RST_PART = web1 ]; then
# --- by itself -----------------------------------------------------------------------------------------------
rs install --web > "$T/out" 2>&1; is "install, the router unplugged" "$?" 0
is "  the watcher is in the autostart" "$(grep -c "^Exec=\"$T/home/.local/share/router-screen/watch\"" "$T/home/.config/autostart/router-screen.desktop")" 1
stays 5 "  unplugged: no window" closed_now
"$T/home/.local/share/router-screen/start"; is "  opened from the menu: says it is not connected" "$(grep -c 'not connected.*opens by itself' "$T/notes")" 1
plug; stays 5 "plugged in, still starting: no window yet" closed_now
serve; within 8 "the router answers: the window opens" open_now
is "  with the dashboard's address" "$(grep -c 'http://10.55.0.2:8088/$' "$T/opened")" 1
kill $WEB; stays 18 "plugged in but silent: the window stays (the page says so)" open_now
serve; stays 4 "  it answers again: no second window" opened 1
finished
fi
if [ $RST_PART = web2 ]; then
# --- the cable ---
web_is_open
unplug; stays 8 "unplugged for a moment: the window stays" open_now
plug; stays 14 "  plugged in again: the same window" opened 1
unplug; within 25 "unplugged: the window closes" closed_now
plug; within 8 "plugged in again: the window opens" open_now; is "  one new window" "$(wc -l < "$T/opened")" 2
finished
fi
if [ $RST_PART = web3 ]; then
# --- by hand, the next login, and away again ---
web_is_open
pkill -f -- "--profile $T/home"; stays 7 "closed by hand: it stays closed" closed_now
"$T/home/.local/share/router-screen/watch" & sleep 4
is "a second watcher (next login): only one is left" "$(watchers)" 1
rs install --web --manual > /dev/null 2>&1; is "install --manual: no watcher, no autostart" "$(watchers) $(ls "$T/home/.config/autostart" | wc -l)" "0 0"
rs install --web > /dev/null 2>&1; within 8 "install again: opens" open_now
rs remove > /dev/null; is "remove: window and watcher are gone" "$(pgrep -fc "$T/home")" 0
is "  no file is left" "$(find "$T/home" -type f | grep -v mimeinfo.cache | wc -l)" 0
finished
fi

# --- the terminal window ------------------------------------------------------------------------------------------
D=$T/home/.local/share/router-screen; RH=$T/routerhome
cat > "$T/bin/kitty" <<PY
#!/usr/bin/env python3
# a stand-in for kitty: a real terminal of 120x34 for the command after its options; what is drawn goes to a file
import os, pty, sys, fcntl, termios, struct
open("$T/opened", "a").write(" ".join(sys.argv[1:]) + "\\n")
cmd = sys.argv[next(i for i, a in enumerate(sys.argv) if i and a.endswith("/rtui")):]
pid, m = pty.fork()
if pid == 0:
    fcntl.ioctl(0, termios.TIOCSWINSZ, struct.pack("HHHH", 34, 120, 0, 0)); os.environ["TERM"] = "xterm-256color"; os.execv(cmd[0], cmd)
out = open("$T/drawn", "ab", 0)
try:
    while b := os.read(m, 65536): out.write(b)
except OSError: pass
os.waitpid(pid, 0)
PY
chmod +x "$T/bin/kitty"; : > "$T/drawn"
sed -i 's/^  for t in ghostty kitty .*; do command/  for t in kitty; do command/' "$T/rs"; [ "$(grep -c 'for t in kitty; do' "$T/rs")" = 1 ] || fail "(the terminals of this computer are in the way)"
# two users in one: on this computer root with the made-up home, on the router the real number with another home
mkdir -p "$T/home/.ssh" "$RH/.ssh" "$RH/bin" "$T/rbin"; chmod 700 "$T" "$T/home/.ssh" "$RH" "$RH/.ssh"; chmod 755 "$T"
grep -v '^root:' /etc/passwd > "$T/p"; { cat "$T/p"; echo "root:x:0:0::$T/home:/bin/bash"; } > "$T/passwd"; mount --bind "$T/passwd" /etc/passwd
# (the machine's own ssh settings belong to nobody in here, and ssh refuses such files)
mkdir "$T/ssh"; mount --bind "$T/ssh" /etc/ssh
{ grep -v ":x:$RST_UID:" "$T/p"; echo "root:x:0:0::/root:/bin/bash"; echo "arduino:x:$RST_UID:$RST_GID::$RH:/bin/bash"; } > "$T/rpasswd"
grep -v '^tty:' /etc/group > "$T/rgroup"
ssh-keygen -q -t ed25519 -N '' -C me -f "$T/home/.ssh/id_ed25519"; ssh-keygen -q -t ed25519 -N '' -f "$T/hostkey"
echo "ssh-ed25519 AAAASomebodyElse other@place" > "$RH/.ssh/authorized_keys"; cat "$T/home/.ssh/id_ed25519.pub" >> "$RH/.ssh/authorized_keys"; chmod 600 "$RH/.ssh/authorized_keys"
echo "10.55.0.2 $(cut -d' ' -f1,2 "$T/hostkey.pub")" > "$T/home/.ssh/known_hosts"; cp "$RH/.ssh/authorized_keys" "$T/keys.before"
printf 'Port 22\nListenAddress 10.55.0.2\nHostKey %s\nPidFile none\nPrintMotd no\nStrictModes no\nSubsystem sftp internal-sftp\n' "$T/hostkey" > "$T/sshd_config"
arch=$(uname -m); cp "$RTUI" "$RH/bin/rtui-$arch"; head -c 5000 /dev/urandom > "$RH/bin/router-screen.png"
printf '#!/bin/sh\nexec %s --demo "$@"\n' "$RH/bin/rtui-$arch" > "$T/rbin/rtui"; chmod 755 "$T/rbin/rtui" "$RH/bin/rtui-$arch"
router sh -c 'echo 0 > /proc/sys/net/ipv4/ip_unprivileged_port_start'
SSHD=$(command -v sshd || echo /usr/sbin/sshd)
start_sshd() {
  router unshare --mount bash -c "mount --bind $T/rpasswd /etc/passwd && mount --bind $T/rgroup /etc/group && mount --bind $T/rbin /usr/local/bin && exec unshare --user --map-user=$RST_UID --map-group=$RST_GID $SSHD -D -e -f $T/sshd_config" 2>> "$T/sshd.log" &
  local i; for i in $(seq 50); do timeout 1 bash -c '</dev/tcp/10.55.0.2/22' 2>/dev/null && return; sleep .1; done; }
stop_sshd() { pkill -f "sshd.*$T/sshd_config"; pkill -f 'sshd-session: arduino' ; pkill -f 'sshd: arduino'; sleep .3; }
open_now() { pgrep -f -- "^$D/rtui " > /dev/null; }
mine() { ssh -F "$D/ssh_config" "$@"; }

rs install > "$T/out" 2>&1; is "terminal: install, the router unplugged: says so, and makes nothing" "$? $(grep -c 'not plugged in' "$T/out") $(find "$T/home" -type f | grep -vc '/\.ssh/')" "1 1 0"
# the web page was there before, with its window open
printf '#!/usr/bin/env bash\necho "$*" >> %q\nwhile :; do sleep 0.5; done\n' "$T/web" > "$T/bin/firefox"; chmod +x "$T/bin/firefox"
plug; serve; rs install --web > /dev/null 2>&1; web_window() { pgrep -f -- "--profile $T/home" > /dev/null; }; within 8 "  (the web page's window is open)" web_window
start_sshd; rs install > "$T/out" 2>&1; rc=$?; sed 's/^/      | /' "$T/out"
is "terminal: install over it" $rc 0; [ $rc = 0 ] || { sed 's/^/sshd: /' "$T/sshd.log"; exit 1; }
is "  the web page's window, its profile and its watcher are gone" "$(pgrep -fc -- "--profile $T/home") $(ls -d "$D/firefox" "$D/chrome" 2>/dev/null | wc -l) $(watchers)" "0 0 1"
within 8 "  its window opens" open_now
within 6 "  and draws the numbers that came over ssh" grep -qa 'OSSC Router' "$T/drawn"
is "  the icon came from the router" "$(cmp "$RH/bin/router-screen.png" "$T/home/.local/share/icons/hicolor/256x256/apps/router-screen.png" && echo same)" same
is "  the key is for this user's eyes only" "$(stat -c %a "$D/key") $(stat -c %a "$D")" "600 700"
is "  on the router: the keys that were there, and one line more" "$(head -2 "$RH/.ssh/authorized_keys" | cmp - "$T/keys.before" && wc -l < "$RH/.ssh/authorized_keys") $(stat -c %a "$RH/.ssh/authorized_keys")" "3 600"
is "  which allows one thing, from here" "$(sed -n 3p "$RH/.ssh/authorized_keys" | cut -d' ' -f1-3)" 'restrict,from="10.55.0.1",command="/usr/local/bin/rtui --feed" ssh-ed25519'
# what else could one do with this key?
is "the key: a command is not run, numbers come instead" "$(mine router 'cat /etc/passwd; id' < /dev/null 2>/dev/null | cut -c1 | sort -u)" "{"
is "  no shell" "$( (echo 'id; echo in'; sleep 1) | mine router 2>/dev/null | grep -c 'uid=\|^in')" 0
is "  no terminal" "$(mine -tt router < /dev/null 2>&1 | grep -c 'PTY allocation request failed')" 1
is "  no files" "$(sftp -q -F "$D/ssh_config" -b - router <<< 'ls' > /dev/null 2>&1; echo $((${?} != 0)))" 1
( mine -N -L 7777:127.0.0.1:22 router 2> "$T/fwd" & p=$!; sleep 1; timeout 2 bash -c 'exec 3<> /dev/tcp/127.0.0.1/7777; read -t 1 -r x <&3; echo "$x"' > "$T/tunnel" 2>/dev/null; kill $p 2>/dev/null )
is "  no tunnel" "$(grep -c SSH "$T/tunnel")" 0
ip addr add 10.55.0.3/24 dev up0; is "  and not from another address" "$(mine -b 10.55.0.3 router < /dev/null 2>&1 | grep -c 'Permission denied')" 1; ip addr del 10.55.0.3/24 dev up0
n=$( (echo 200; sleep 2) | mine router 2>/dev/null | wc -l); [ "$n" -ge 7 ] && [ "$n" -le 14 ] && pass "  how often the numbers come can be asked for ($n in 2 s)" || fail "  asked for one every 200 ms: $n in 2 s"
n=$(wc -l < "$T/opened")
stop_sshd; stays 6 "the router starts again: the window stays" open_now; : > "$T/drawn"; start_sshd; within 15 "  and the numbers are back" grep -qa 'online' "$T/drawn"
unplug; stays 6 "unplugged for a moment: the window stays" open_now
within 25 "  for longer: it closes" closed_now
plug; stop_sshd; start_sshd; within 12 "plugged in again: it opens" open_now; is "  one new window" "$(wc -l < "$T/opened")" $((n + 1))
pkill -f -- "^$D/rtui "; stays 7 "closed by hand: it stays closed" closed_now
echo 'units = bytes' >> "$D/settings"
rs install > /dev/null 2>&1; is "install again (an update)" $? 0; within 8 "  opens" open_now
is "  one line on the router still, and it is this key's" "$(grep -c router-screen "$RH/.ssh/authorized_keys") $(grep -cF "$(cat "$D/key.pub")" "$RH/.ssh/authorized_keys")" "1 1"
is "  your settings stay" "$(grep -c 'units = bytes' "$D/settings")" 1
cp "$D/key" "$T/key1"; chmod 000 "$RH/bin/rtui-$arch"; mv "$RH/bin/rtui-$arch" "$T/away"
rs install > "$T/out" 2>&1; is "an update that fails: said, and the old one goes on" "$? $(grep -c 'missing on the router' "$T/out") $(cmp "$D/key" "$T/key1" && open_now && echo on)" "1 1 on"
mv "$T/away" "$RH/bin/rtui-$arch"; chmod 755 "$RH/bin/rtui-$arch"
within 3 "  and its key still works" sh -c "ssh -F $D/ssh_config router < /dev/null 2>/dev/null | grep -q '^{'"
rs install --web --manual > /dev/null 2>&1; is "back to the web page: the program and the key are gone" "$(ls "$D" | grep -c 'rtui\|key\|ssh_config') $(pgrep -fc "^$D/rtui ")" "0 0"
rs install > /dev/null 2>&1; within 8 "and to the terminal again" open_now
rs remove > /dev/null; is "remove: window and watcher are gone" "$(pgrep -fc "$T/home")" 0
is "  no file is left" "$(find "$T/home" -type f | grep -v 'mimeinfo.cache\|/\.ssh/' | wc -l)" 0
[ $FAILS = 0 ] || tail -5 "$T/sshd.log" | sed 's/^/sshd: /'
echo "== $FAILS failure(s)"; exit $((FAILS > 0))
