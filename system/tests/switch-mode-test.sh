#!/usr/bin/env bash
# switch-mode-test: `switch-mode desktop`, `router` and `toggle` with the board's REAL units and the real systemctl, WITHOUT
# root and without changing the board: a copy of /etc in a throwaway mount namespace, systemctl working on the files only
# (SYSTEMD_OFFLINE=1).                                              bash switch-mode-test.sh [SWITCH-MODE]
# Needs a board (or a copy of one) whose router units are installed. Not shown here: the restart itself.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
SW=${1:-$HOME/bin/switch-mode}
if [ -z "${SMT_PART:-}" ]; then
  # the cuts take the longest: three parts next to the rest, each in namespaces and a copy of its own
  L=$(mktemp -d); F=0
  for p in rest 0 1 2; do
    SMT_PART=$p nice unshare --user --map-root-user --net --pid --fork --kill-child --mount-proc --mount bash "$0" "$SW" > "$L/$p" 2>&1 & eval "pid_$p=$!"
  done
  for p in rest 0 1 2; do eval "wait \$pid_$p"; F=$((F + $?)); cat "$L/$p"; done
  rm -rf "$L"; echo "== $F failure(s)"; exit "$F"
fi
T=$(mktemp -d); trap 'rm -rf --one-file-system "$T"' EXIT; FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
ok() { local d=$1; shift; if "$@" > /dev/null 2>&1; then pass "$d"; else fail "$d"; fi; }
mkdir -p "$T"/{etc,lib,stubs,lightdm,timesync,flag,vendor}; cp "$SW" "$T/switch-mode"
cp -a /etc/. "$T/etc/" 2>/dev/null; mount --bind "$T/etc" /etc && mount --bind "$T/lib" /var/lib/rustino 2>/dev/null || { echo "FAIL  bind mounts"; exit 99; }
# the desktop's own units, if the desktop is not installed here
mkdir -p "$T/vendor"; mount --bind "$T/vendor" /usr/local/lib 2>/dev/null; mkdir -p /usr/local/lib/systemd/system
for u in lightdm bluetooth udisks2 accounts-daemon ModemManager; do
  [ -e "/usr/lib/systemd/system/$u.service" ] && continue
  { echo "[Service]"; echo "ExecStart=/bin/true"; echo "[Install]"; if [ $u = lightdm ]; then echo "Alias=display-manager.service"; else echo "WantedBy=graphical.target"; fi; } > "/usr/local/lib/systemd/system/$u.service"
done
export SYSTEMD_OFFLINE=1
# NetworkManager's files are only readable by root: two like them
rm -rf /etc/NetworkManager/system-connections; mkdir -p /etc/NetworkManager/{system-connections,conf.d}
printf '[connection]\nid=home\n' > /etc/NetworkManager/system-connections/home.nmconnection
printf '[connection]\nid=rustino-ap\n[wifi]\nmode=ap\n' > /etc/NetworkManager/system-connections/rustino-ap.nmconnection
chmod 600 /etc/NetworkManager/system-connections/*
# stand-ins: every command that changes something is counted (and may be the one the power is cut at)
cat > "$T/stubs/systemctl" <<EOS
#!/bin/sh
me=\${0##*/}; echo "\$me \$*" >> $T/calls
[ -e $T/cut ] && [ "\$(wc -l < $T/calls)" = "\$(cat $T/cut)" ] && { kill -9 -\$(cat $T/pg); sleep 5; }
case "\$me \$1" in "systemctl reboot"|sync*) exit 0 ;; chown*) echo "\$*" >> $T/chown; exit 0 ;; esac
exec /usr/bin/\$me "\$@"
EOS
for c in mv rm ln chown chmod mkdir sync; do cp "$T/stubs/systemctl" "$T/stubs/$c"; done
chmod 755 "$T"/stubs/*
# /usr/sbin/lightdm is asked for by path
sed "s|/usr/sbin/lightdm|$T/lightdm/lightdm|" -i "$T/switch-mode"; printf '#!/bin/sh\n' > "$T/lightdm/lightdm"; chmod 755 "$T/lightdm/lightdm"
sw() { : > "$T/calls"; { PATH="$T/stubs:$PATH" setsid -w sh -c 'echo $$ > '"$T/pg"'; exec bash "$@"' _ "$T/switch-mode" "$@" > "$T/out" 2>&1 < /dev/null; } 2>/dev/null; }
en() { [ "$(/usr/bin/systemctl is-enabled "$1" 2>/dev/null)" = enabled ]; }
snap() { # everything the switch may touch: links, targets, files
  { find /etc/systemd/system -type l -printf '%p -> %l\n' | sed -E 's|/usr/local/lib/|/lib/|; s|-> /usr/lib/|-> /lib/|'; readlink /etc/resolv.conf; find /etc/NetworkManager -type f -printf '%p %m\n'; } | sort; }

# as `debloat undo` leaves it: the desktop's own services are off in router mode, and one that only its list names
printf '[Service]\nExecStart=/bin/true\n[Install]\nWantedBy=multi-user.target\n' > /usr/local/lib/systemd/system/smt-extra.service
echo smt-extra.service > /var/lib/rustino/desktop-units
/usr/bin/systemctl disable lightdm bluetooth udisks2 accounts-daemon ModemManager > /dev/null 2>&1
en wand.service && en apd.service && en rfw.service || { echo "SKIP  no router set up here"; exit 0; }
snap > "$T/before"

if [ "$SMT_PART" = rest ]; then
rm "$T/lightdm/lightdm"; sw desktop; rc=$?; snap > "$T/now"
[ $rc != 0 ] && cmp -s "$T/before" "$T/now" && grep -q "debloat undo" "$T/out" && pass "without a desktop installed: refused, nothing changed" || { fail "no desktop: exit $rc"; diff "$T/before" "$T/now" | head -5; }
printf '#!/bin/sh\n' > "$T/lightdm/lightdm"; chmod 755 "$T/lightdm/lightdm"

sw desktop; rc=$?
[ $rc = 0 ] && pass "switch-mode desktop" || { fail "desktop: exit $rc"; sed 's/^/      | /' "$T/out"; }
left=$(for u in rfw apd routerd wand rweb wgd mdnsd alertd botd sqmd upnpd ledd rdash; do en $u.service && echo $u; done; for u in rweb-apply.path rweb-diag.socket rweb-log.socket routerd-blocklists.timer; do en $u && echo $u; done)
[ -z "$left" ] && pass "  no router service starts at boot" || fail "  still on: $(echo $left)"
miss=$(for u in NetworkManager.service systemd-timesyncd.service avahi-daemon.service docker.service arduino-app-cli.service lightdm.service bluetooth.service udisks2.service smt-extra.service; do en $u || echo $u; done)
[ -z "$miss" ] && pass "  networking, desktop, Bluetooth and App Lab do" || fail "  not on: $(echo $miss)"
[ "$(/usr/bin/systemctl get-default)" = graphical.target ] && pass "  the board boots to the desktop" || fail "  target $(/usr/bin/systemctl get-default)"
for u in ssh.service adbd.service arduino-router.service wpa_supplicant.service; do en $u || echo $u; done > "$T/gone"
[ ! -s "$T/gone" ] && pass "  ssh, adb and the MCU link stay on" || fail "  switched off: $(xargs < "$T/gone")"
[ ! -e /etc/NetworkManager/conf.d/90-rustino-wlan0.conf ] && [ ! -e /etc/NetworkManager/system-connections/rustino-ap.nmconnection ] && [ -e /etc/NetworkManager/system-connections/home.nmconnection ] \
  && pass "  NetworkManager gets the Wi-Fi chip, not the old access point; saved networks stay" || fail "  NetworkManager's files: $(ls /etc/NetworkManager/*/)"
[ -f /etc/resolv.conf ] && [ ! -L /etc/resolv.conf ] && grep -q ^nameserver /etc/resolv.conf && pass "  resolv.conf is a plain file again" || fail "  resolv.conf"
grep -q "^systemd-timesync:" "$T/chown" && pass "  timesyncd may keep the clock" || fail "  clock file"
sw status; grep -q "set:     desktop" "$T/out" && pass "  status says desktop" || fail "  status: $(xargs < "$T/out")"
! grep -E '^systemctl (start|stop|restart|reboot)' "$T/calls" > /dev/null && pass "  nothing is stopped or restarted by itself" || fail "  touched running services"
snap > "$T/desk"; sw desktop; rc=$?; snap > "$T/now"; [ $rc = 0 ] && cmp -s "$T/desk" "$T/now" && pass "  a second time changes nothing" || fail "  second time: exit $rc"

sw router; rc=$?; snap > "$T/now"
[ $rc = 0 ] && cmp -s "$T/before" "$T/now" && pass "switch-mode router: every link, file and mode is as before" || { fail "router: exit $rc"; diff "$T/before" "$T/now" | head -12; tail -3 "$T/out"; }
sw router; [ $? != 0 ] && snap | cmp -s "$T/before" - && pass "  a second time: says so, changes nothing" || fail "  second router"
sw toggle; a=$(/usr/bin/systemctl get-default); sw toggle; b=$(/usr/bin/systemctl get-default); snap > "$T/now"
[ "$a $b" = "graphical.target multi-user.target" ] && cmp -s "$T/before" "$T/now" && pass "toggle goes there and back" || fail "toggle: $a, $b"

# a router program that is gone
sw desktop; mv /etc/systemd/system/wand.service "$T/w"; snap > "$T/x"; sw router; rc=$?; snap > "$T/now"
[ $rc != 0 ] && cmp -s "$T/x" "$T/now" && grep -q "wand.service" "$T/out" && pass "a router program is missing: refused, nothing changed" || fail "missing unit: exit $rc"
mv "$T/w" /etc/systemd/system/wand.service; sw router; snap | cmp -s "$T/before" - && pass "  and works when it is back" || fail "  after putting it back"
else
# killed at every command that changes something (this part: every third), then run again
sw desktop; D=$(wc -l < "$T/calls"); snap > "$T/desk"; sw router; R=$(wc -l < "$T/calls"); bad=""; none=""; c=0
net() { { en NetworkManager.service || en wand.service; } && en ssh.service; }
for n in $(seq $((1 + SMT_PART)) 3 "$D"); do c=$((c + 1)); echo "$n" > "$T/cut"; sw desktop; rm "$T/cut"; net || none+=" d$n"
  sw desktop && snap | cmp -s "$T/desk" - || bad+=" d$n"; sw router; snap | cmp -s "$T/before" - || bad+=" back$n"; done
for n in $(seq $((1 + SMT_PART)) 3 "$R"); do c=$((c + 1)); sw desktop; echo "$n" > "$T/cut"; sw router; rm "$T/cut"; net || none+=" r$n"
  if [ -e /var/lib/rustino/switch-mode ]; then sw router; fi; snap | cmp -s "$T/before" - || bad+=" r$n"; done
[ -z "$bad" ] && pass "cut off at $c places of its $((D + R)) steps (part $((SMT_PART + 1)) of 3): running it again finishes, the way back is complete" || fail "wrong after a cut at:$bad"
[ -z "$none" ] && pass "  and in between the board always has a network service and ssh" || fail "  no network after a cut at:$none"
fi
exit "$FAILS"
