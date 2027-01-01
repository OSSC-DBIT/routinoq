#!/usr/bin/env bash
# routinoq-test: the set-up (install.sh, system/routinoq) without root, without internet and without changing anything: its real
# scripts with stand-ins for the programs of the board, in throwaway namespaces. The power is cut at every single step.
#                                    bash routinoq-test.sh [DIR]     DIR: install.sh, routinoq, deploy, switch-mode, *.example ...
# Needs wlan0 and usb0 to be there, as on a board; on another Linux: modprobe mac80211_hwsim radios=1; ip link add usb0 type dummy
# Not shown here: that the router's own programs work together (system/tests/rehearsal does that on Arduino's system).
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
D=$(cd "${1:-$HOME/bin/stage}" && pwd) || exit 99
if [ -z "${RQT_PART:-}" ]; then
  L=$(mktemp -d); F=0; parts="rest sw0 sw1 sw2 keep0 keep1 keep2"
  for p in $parts; do
    RQT_PART=$p nice unshare --user --map-root-user --net --pid --fork --kill-child --mount-proc --mount bash "$0" "$D" > "$L/$p" 2>&1 & eval "pid_$p=$!"
  done
  for p in $parts; do eval "wait \$pid_$p"; F=$((F + $?)); cat "$L/$p"; done
  rm -rf "$L"; echo "== $F failure(s)"; exit $((F > 0))
fi

T=$(mktemp -d /tmp/rqt.XXXXXX); FAILS=0; export T
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); tail -${2:-6} "$T/out" 2>/dev/null | sed 's/^/      | /'; }
said() { grep -qF -- "$1" "$T/out"; }

# ---- a board: /etc, /var/lib, /run, /usr/local, /home of its own
mkdir -p "$T"/{etc,lib,run,local,home,stubs,release,log}; cp -r "$D" "$T/src"; D=$T/src   # (/home is covered in a moment)
for f in passwd group nsswitch.conf ld.so.cache ld.so.conf alternatives ssl; do cp -a "/etc/$f" "$T/etc/" 2>/dev/null; done
for m in etc:/etc lib:/var/lib run:/run local:/usr/local home:/home log:/var/log; do mount --bind "$T/${m%%:*}" "${m#*:}" || { echo "FAIL  bind mounts"; exit 99; }; done
echo one > "$T/boot_id"; mount --bind "$T/boot_id" /proc/sys/kernel/random/boot_id || { echo "FAIL  bind mount in /proc"; exit 99; }

# ---- stand-ins. Every command that changes something is counted, and at number N ($T/cut) the power goes: everything dies
cat > "$T/count" <<'EOF'
echo "${0##*/} $*" >> "$T/calls"
if [ -e "$T/cut" ] && [ "$(wc -l < "$T/calls")" = "$(cat "$T/cut")" ]; then : > "$T/dark"; kill -9 -- "-$(cat "$T/pg")"; sleep 9; fi
EOF
for c in mv ln rm cp install; do p=$(command -v $c); printf '#!/bin/bash\n. "$T/count"\nexec %s "$@"\n' "$p" > "$T/stubs/$c"; done
cat > "$T/stubs/systemctl" <<'EOF'
#!/bin/bash
# units: a file in $T/units/{on,run} says enabled / running
O=$T/units/on R=$T/units/run; a=(); for x in "$@"; do case "$x" in -*) [ "$x" = --now ] && now=1 ;; *) a+=("$x") ;; esac; done
v=${a[0]}; u=("${a[@]:1}"); f() { case "$1" in *.*) echo "$1" ;; *) echo "$1.service" ;; esac; }
case "$v" in
  is-enabled) if [ -e "$O/$(f "${u[0]}")" ]; then echo enabled; else echo disabled; exit 1; fi; exit 0 ;;
  is-active) [ -e "$R/$(f "${u[0]}")" ]; exit ;;
  show) case "$*" in *MainPID*) echo 7 ;; *NRestarts*) echo 0 ;; *) echo 0 ;; esac; exit 0 ;;
  get-default) cat "$T/units/target"; exit 0 ;;
esac
. "$T/count"
case "$v" in
  enable) for x in "${u[@]}"; do : > "$O/$(f "$x")"; [ -z "${now:-}" ] || : > "$R/$(f "$x")"; done ;;
  disable) for x in "${u[@]}"; do command rm -f "$O/$(f "$x")"; [ -z "${now:-}" ] || command rm -f "$R/$(f "$x")"; done ;;
  start|restart) for x in "${u[@]}"; do [ ! -e "$T/broken/$(f "$x")" ] || exit 1; : > "$R/$(f "$x")"; done ;;
  stop) for x in "${u[@]}"; do command rm -f "$R/$(f "$x")"; done ;;
  set-default) echo "${u[0]}" > "$T/units/target" ;;
esac
exit 0
EOF
cat > "$T/stubs/systemd-run" <<'EOF'
#!/bin/bash
. "$T/count"
case "$*" in *routinoq-switch*) while [ "${1#-}" != "$1" ]; do shift; done; : > "$T/units/run/routinoq-switch.service"; ( setsid "$@"; command rm -f "$T/units/run/routinoq-switch.service" ) < /dev/null > /dev/null 2>&1 & ;;
  *routinoq-back*) echo "$*" > "$T/timer" ;; esac
exit 0
EOF
cat > "$T/stubs/curl" <<'EOF'
#!/bin/bash
while [ $# -gt 1 ]; do [ "$1" = -o ] && o=$2; [ "$1" = -w ] && w=1; shift; done
[ -z "${w:-}" ] || [ -e "$T/offline" ] || printf 200
[ ! -e "$T/offline" ] || exit 7
case "$1" in */install.sh) [ ! -e "$T/newest" ] || exec /usr/bin/cp "$T/newest" "$o" ;; esac
case "$1" in file:*) exec /usr/bin/cp "${1#file:}" "$o" ;; esac
[ -z "${o:-}" ] || [ "$o" = /dev/null ] || printf '0.0.0.0 a.example\n' > "$o"
exit 0
EOF
cat > "$T/stubs/journalctl" <<'EOF'
#!/bin/bash
u=; while [ $# -gt 0 ]; do [ "$1" = -u ] && u=$2; shift; done
[ ! -e "$T/broken/${u%.service}.service" ] || { echo "$u: it does not work"; exit 0; }
echo "AP up on ch 6"; echo "ready in 1 ms"; echo "wgd ready"; echo "listening on"; echo "blocklist: 2 domains"; echo "is ours"
EOF
cat > "$T/stubs/ip" <<'EOF'
#!/bin/bash
case "$*" in *"addr show dev usb0"*) a=$(cat "$T/usb0" 2>/dev/null); [ -z "$a" ] || echo "3: usb0    inet $a/24 brd x scope global usb0" ;; esac
EOF
printf '#!/bin/bash\nif [ "$1" = -S ]; then echo "$2 $(cat $T/pw) 2026-01-01"; fi\n' > "$T/stubs/passwd"
printf '#!/bin/bash\ncat "$T/ports" 2>/dev/null\nexit 0\n' > "$T/stubs/ss"
printf '#!/bin/bash\n[ "$1" = show ] && echo Asia/Kolkata\nexit 0\n' > "$T/stubs/timedatectl"
# (sync: a cut is a kill here, so nothing is lost in memory; the real one would keep the flash of the board busy)
# iptables: Docker's rule for what is forwarded ($T/forward.NAME); asking is no change
for c in iptables ip6tables; do printf '#!/bin/bash\nf=$T/forward.${0##*/}\n[ "$1" != -S ] || { echo "-P FORWARD $(/usr/bin/cat "$f")"; exit 0; }\n. "$T/count"\n[ "$1" != -P ] || echo "$3" > "$f"\nexit 0\n' > "$T/stubs/$c"; done
for c in sync nmcli udevadm sshd ssh-keygen groupadd; do printf '#!/bin/bash\n. "$T/count"\nexit 0\n' > "$T/stubs/$c"; done
for c in nft wpa_supplicant; do printf '#!/bin/bash\nexit 0\n' > "$T/stubs/$c"; done
printf '#!/bin/bash\nexec /usr/bin/sleep 0.02\n' > "$T/stubs/sleep"
printf '#!/bin/bash\n[ "$1" = -a ] && { echo "net.ipv4.ip_forward = 1"; exit 0; }\nexit 0\n' > "$T/stubs/sysctl"
# cat: the model of the board comes from here
printf '#!/bin/bash\nif [ "$1" = /proc/device-tree/model ]; then exec /usr/bin/cat "$T/model"; fi\nexec /usr/bin/cat "$@"\n' > "$T/stubs/cat"
chmod 755 "$T"/stubs/*

# ---- a release with stand-ins for the router's programs
R=$T/release
for f in deploy routinoq switch-mode usb-wan ath-userhints kmods routerd.toml rtui-login.sh 50-usb-wan.conf 86-usb-wan-nm-managed.rules 90-usb-wan-hotplug.rules firewall-vpn.toml firewall-vpnc.toml firewall-dashboard.toml; do
  [ -e "$D/$f" ] || { echo "FAIL  $D/$f is missing"; exit 99; }; /usr/bin/cp "$D/$f" "$R/"; done
/usr/bin/cp "$D"/*.example "$D"/*.service "$D"/*.socket "$D"/*.path "$R/"
for p in rfw routerd apd wand wgd rweb rweb-diag rweb-log sqmd upnpd mdnsd ddnsd alertd botd ledd rdash rtui wifictl netbench bootprof pkgplan rrouter; do
  printf '#!/bin/bash\n# %s v1\n[ ! -e "$T/broken/%s" ] || exit 1\ncase "%s $1 $2" in\n"rfw apply --confirm") setsid /usr/bin/sleep 50 < /dev/null > /dev/null 2>&1 & ;;\n"rfw confirm "*) [ ! -e "$T/fwgone" ] ;;\n"rfw show "*) echo rules ;;\n"wgd genkey "*) echo key ;;\n"rweb passwd "*) read -r a; read -r b; [ "$a" = "$b" ] && [ ${#a} -ge 10 ] && echo "hash" > "$3" ;;\n*--check-config*) echo "ok: disabled" ;;\nesac\n' $p $p $p > "$R/$p"
done
chmod 755 "$R"/*; echo v1 > "$R/VERSION"
sums() { ( cd "$1" && command rm -f SHA256SUMS && sha256sum -- * > "$T/sums" && /usr/bin/mv "$T/sums" SHA256SUMS ); }
sums "$R"
eval "$(sed -n '/^STOCK=(/,/)$/p' "$R/switch-mode")"

stock() { # the board as it came: Arduino's services on, online over Wi-Fi, a computer that shares its internet on the cable
  find /etc -mindepth 1 -maxdepth 1 \( -name rustino -o -name routerd.toml\* -o -name systemd -o -name NetworkManager -o -name udev -o -name profile.d -o -name resolv.conf\* \) -exec /usr/bin/rm -rf {} +
  /usr/bin/rm -rf "$T"/lib/* "$T"/run/* "$T"/local/* "$T"/units "$T"/broken "$T"/{cut,dark,calls,offline,timer,ports,fwgone,usb0,log/*}
  mkdir -p /etc/{systemd/system,NetworkManager/conf.d,udev/rules.d,profile.d} "$T"/units/{on,run} "$T/broken" /usr/local/{bin,sbin} /var/lib/arduino-unoq-config
  /usr/bin/ln -s "$T/stubs/x" /usr/local/x 2>/dev/null
  echo "nameserver 192.168.1.1" > /etc/resolv.conf; echo uno-q > /etc/hostname; : > /var/lib/arduino-unoq-config/bootloader_burned.flag
  for u in "${STOCK[@]}" ssh.service; do : > "$T/units/on/$u"; : > "$T/units/run/$u"; done; echo graphical.target > "$T/units/target"
  echo 10.55.0.2 > "$T/usb0"; echo P > "$T/pw"; printf 'Arduino UnoQ\0' > "$T/model"; echo one > "$T/boot_id"; : > "$T/calls"
  echo DROP > "$T/forward.iptables"; echo ACCEPT > "$T/forward.ip6tables"
}
state() { # what the next start of the board would find
  ( cd "$T/units/on" && ls | grep -v '^routinoq-trial' ); /usr/bin/cat "$T/units/target"; ls -l /etc/resolv.conf | sed 's/.* \(\/etc\)/\1/'; /usr/bin/cat /etc/resolv.conf 2>/dev/null
  ls /etc/NetworkManager/conf.d /etc/profile.d | grep -v rtui
}
go() { # go ANSWERS PROGRAM ARGS...: run it as its own process group, so that a power cut kills all of it
  local a=$1; shift
  printf '%b' "$a" > "$T/in"
  setsid bash -c 'echo $$ > "$T/pg"; PATH="$T/stubs:/usr/local/bin:$PATH" SUDO_USER=arduino exec bash "$@"' x "$@" < "$T/in" > "$T/out" 2>&1 &
  { wait $!; } 2> /dev/null   # (without bash's own "Killed" for every cut)
}
ANSWERS='\nHome "Router\nHome Router\nshort\n router pass \n router-pass\n router pass \n router pass \nXX\nin\nn\nn\nadmin-pass-1\nadmin-pass-1\n'
quiet() { local i; for i in $(seq 200); do [ -e "$T/units/run/routinoq-switch.service" ] || return 0; /usr/bin/sleep 0.05; done; return 1; }
settings() { # the answers, as the questions would leave them (without running them for every cut)
  mkdir -p /etc/rustino /var/lib/rustino/{setup,release}; printf 'country = "IN"\nssid = "Home Router"\n' > /etc/rustino/ap.toml; echo router-pass > /etc/rustino/ap.psk; echo hash > /etc/rustino/rweb.passwd
  /usr/bin/cp "$R/routerd.toml" /etc/routerd.toml; /usr/bin/cp "$R/firewall.toml.example" /etc/rustino/firewall.toml; /usr/bin/cp "$R/wan.toml.example" /etc/rustino/wan.toml
  /usr/bin/cp -r "$R" /var/lib/rustino/release/v1; /usr/bin/ln -s v1 /var/lib/rustino/release/current; /usr/bin/cp "$R"/{deploy,routinoq,switch-mode} /usr/local/sbin/; : > "$T/calls"
}
Q=/usr/local/sbin/routinoq; TR=/var/lib/rustino/setup/trial
reboot_board() { # the power comes back: /run is empty, nothing runs but what is enabled, the guard goes first
  /usr/bin/rm -rf "$T"/run/* "$T/cut" "$T/dark" "$T/timer"; echo "two-$RANDOM" > "$T/boot_id"; /usr/bin/rm -f "$T"/units/run/*; /usr/bin/cp "$T"/units/on/* "$T/units/run/" 2>/dev/null
  if [ -e "$T/units/on/routinoq-trial.service" ] && [ -d $TR ]; then go '' $Q _boot; fi
}

if [ "$RQT_PART" = rest ]; then
  # ---- install.sh
  sed -e "s/@VERSION@/v1/;s/@BUILT@/1700000000/" "$D/install.sh" > "$T/i0"; tar -czf "$T/routinoq-aarch64.tar.gz" -C "$R" .
  sed -e "s/^SHA256='@SHA256@'/SHA256='$(sha256sum "$T/routinoq-aarch64.tar.gz" | cut -d' ' -f1)'/" "$T/i0" > "$T/i"
  stock; before=$(state); n=0; for k in 200 900 2000 3500 4500 $(($(wc -c < "$T/i") - 12)); do head -c $k "$T/i" > "$T/half"; go '' "$T/half"; [ "$(state)" = "$before" ] && [ ! -s "$T/calls" ] || n=1; done
  [ $n = 0 ] && pass "install.sh broken off at six places does nothing" || fail "half an install.sh did something"
  go '' "$D/install.sh"; [ $? != 0 ] && said "the source of install.sh" && pass "the unfinished file from the repository says so" || fail "source file"
  uname() { :; }; printf '#!/bin/bash\n[ "$1" = -m ] && echo x86_64 || echo Linux\n' > "$T/stubs/uname"; chmod 755 "$T/stubs/uname"
  go '' "$T/i"; [ $? != 0 ] && said "on the Arduino UNO Q itself" && said "ssh arduino@" && pass "on another computer: says where to type it" || fail "other computer"
  printf '#!/bin/bash\n[ "$1" = -m ] && echo aarch64 || { [ "$1" = -r ] && /usr/bin/uname -r || echo Linux; }\n' > "$T/stubs/uname"
  echo "Raspberry Pi 5" > "$T/model"; go '' "$T/i"; [ $? != 0 ] && said "not an Arduino UNO Q (it says: Raspberry Pi 5)" && pass "on another board: stops" || fail "other board"
  printf 'Arduino UnoQ\0' > "$T/model"; go '' "$T/i"; [ $? != 0 ] && said "no terminal" && said "ssh -t" && pass "without a terminal: says how" || fail "no terminal"
  pty() { printf '%b' "$1" > "$T/in"; shift; SHELL=/bin/bash PATH="$T/stubs:$PATH" SUDO_USER=arduino script -qec "$*" /dev/null < "$T/in" > "$T/out" 2>&1; }
  if command -v script > /dev/null; then
    export ROUTINOQ_URL="file:$T"
    sed "s/^BUILT=.*/BUILT='4000000000'/" "$T/i" > "$T/late"; pty '' "bash $T/late"; said "clock is wrong" && pass "a clock from the past: says so" || fail "clock"
    pty '' "bash $T/i check"; said "Nothing stands in the way" && [ "$(state)" = "$before" ] && [ ! -d /var/lib/rustino ] && pass "downloads, checks the sum, looks at the board; nothing is changed" || fail "check through install.sh" 20
    echo x >> "$T/routinoq-aarch64.tar.gz"; pty '' "bash $T/i"; said "not what was released" && [ ! -d /var/lib/rustino ] && pass "a changed download: refused" || fail "checksum"
    : > "$T/offline"; pty '' "bash $T/i"; said "five times" && said "Nothing was changed" && pass "no internet: says so" || fail "offline"
  else echo "SKIP  install.sh on a terminal (no 'script' here)"; fi

  # ---- looking at the board
  stop() { go '' "$R/routinoq" check; [ $? != 0 ] && said "STOP" && said "$2" && pass "stops: $1" || fail "stops: $1" 20; }
  mkdir -p "$T/net"; stock; go '' "$R/routinoq" check; if said "there is no wlan0"; then echo "SKIP  (no Wi-Fi radio here: every look says so)"; fi
  rm -f /var/lib/arduino-unoq-config/bootloader_burned.flag; stop "Arduino's first start is not finished" "do not make"
  stock; echo NP > "$T/pw"; stop "the user has no password" "nobody could log in"
  stock; echo 'udp UNCONN 0 0 0.0.0.0:53 0.0.0.0:* users:(("pihole-FTL",pid=1,fd=4))' > "$T/ports"; stop "another DNS server runs" "pihole-FTL"
  stock; mkdir -p /var/lib/rustino/switch-mode; : > /var/lib/rustino/switch-mode/enabled; stop "it is a router set to its desktop" "switch-mode router"
  stock; echo "Some Board" > "$T/model"; stop "another board" "not an Arduino UNO Q"

  # ---- the questions, with everything answered wrong once
  stock; before=$(state); go "$ANSWERS" "$R/routinoq" install; rc=$?
  [ $rc = 0 ] && said "Nothing was switched" && [ "$(state)" = "$before" ] && [ ! -d $TR ] && pass "the questions; no at the end switches nothing" || fail "questions ($rc)" 20
  [ "$(/usr/bin/cat /etc/rustino/ap.psk)" = " router pass " ] && [ "$(stat -c %a /etc/rustino/ap.psk)" = 600 ] && ! grep -rq "router pass" "$T/out" /etc/rustino/ap.toml && pass "  the Wi-Fi password is kept as typed, spaces too, readable for root only and shown nowhere" || fail "  password"
  grep -qx 'ssid = "Home Router"' /etc/rustino/ap.toml && grep -qx 'country = "IN"' /etc/rustino/ap.toml && pass "  name and country" || fail "  name and country"

  # ---- the switch, and back
  stock; settings; before=$(state); go '' $Q _switch; [ -e $TR/up ] && [ -e "$T/units/run/apd.service" ] && [ ! -e "$T/units/run/NetworkManager.service" ] && [ "$(/usr/bin/cat "$T/forward.iptables")" = ACCEPT ] && pass "the switch: the router runs" || { fail "switch"; tail -20 /var/log/routinoq.log; }
  [ "$(cd "$T/units/on" && ls | grep -cE '^(apd|rfw|wand|routerd)')" = 0 ] && pass "  and nothing of it starts at boot yet" || fail "  enabled during the trial"
  grep -q "on-active=15min" "$T/timer" && pass "  a timer is set to take it back" || fail "  timer"
  go '' $Q install; said "on trial right now" && pass "  a second set-up in between is refused" || fail "  second set-up"
  go '' $Q _back "the time is up"; [ "$(state)" = "$before" ] && [ ! -d $TR ] && [ ! -e "$T/units/run/apd.service" ] && [ -e "$T/units/run/docker.service" ] && pass "not kept: everything is as it was" || fail "back"
  [ "$(/usr/bin/cat "$T"/forward.ip{,6}tables | tr '\n' ' ')" = "DROP ACCEPT " ] && pass "  with Docker's rule for forwarding" || fail "  forwarding: $(/usr/bin/cat "$T"/forward.*)"
  go '' $Q status; said "the time is up" && pass "  and status says why" || fail "  status"
  for b in rfw:"the firewall" apd.service:"the Wi-Fi" routerd.service:"addresses and names" wand:"the internet through"; do
    stock; settings; before=$(state); : > "$T/broken/${b%%:*}"; go '' $Q _switch
    [ "$(state)" = "$before" ] && [ ! -d $TR ] && grep -q "${b#*:}" /var/lib/rustino/setup/last && [ -e "$T/units/run/NetworkManager.service" ] && pass "${b%%:*} does not work: back at once, and it says so" || fail "${b%%:*} broken: $(/usr/bin/cat /var/lib/rustino/setup/last)"
  done

  stock; settings; /usr/bin/rm -f "$T"/units/{on,run}/ssh.service; before=$(state); go '' $Q _switch
  [ -e "$T/units/run/ssh.service" ] && [ ! -e "$T/units/on/ssh.service" ] && pass "ssh was off: it runs for the trial, and is not on at boot" || fail "ssh for the trial"
  go '' $Q _back "the time is up"; [ ! -e "$T/units/run/ssh.service" ] && [ "$(state)" = "$before" ] && pass "  not kept: ssh is off again" || fail "  ssh after the trial"

  # ---- keep and the timer in the same second
  stock; settings; go '' $Q _switch; ( exec 8> /run/routinoq-trial.lock; flock 8; /usr/bin/sleep 1 ) & /usr/bin/sleep 0.3
  go '' $Q keep; [ $? != 0 ] && said "try again in a minute" && [ ! -e $TR/keeping ] && pass "keep while it goes back: says so, changes nothing" || fail "keep against the way back"; wait
  ( exec 8> /run/routinoq-trial.lock; flock 8; /usr/bin/sleep 1; : > $TR/keeping ) & /usr/bin/sleep 0.3
  go '' $Q _back "the time is up"; wait; [ -d $TR ] && [ -e "$T/units/run/apd.service" ] && pass "the timer while somebody keeps it: takes nothing back" || fail "the way back against keep"

  # ---- keep
  stock; settings; /usr/bin/rm -f "$T"/units/{on,run}/ssh.service; mkdir -p /var/lib/rustino/setup; : > /var/lib/rustino/setup/vpn; /usr/bin/cat "$R/firewall-vpn.toml" >> /etc/rustino/firewall.toml; go '' $Q _switch; echo 99999999 > $TR/began; echo '{"leases":[]}' > "$T/none"
  go '' $Q keep; [ $? != 0 ] && said "no device has joined" && pass "keep at the board's own screen wants a device on the Wi-Fi first" || fail "keep without a device"
  mkdir -p /run/routerd; echo '{"leases":[{"lan":"lan","ip": "10.42.0.100"}]}' > /run/routerd/status.json
  : > "$T/fwgone"; go '' $Q keep; [ $? != 0 ] && [ ! -e $TR/keeping ] && said "firewall has gone back" && pass "keep after the firewall went back: refused" || fail "keep, firewall gone"
  /usr/bin/rm -f "$T/fwgone"; go '' $Q keep; ok=$?; [ $ok = 0 ] && [ ! -d $TR ] && [ -e "$T/units/on/apd.service" ] && [ ! -e "$T/units/on/NetworkManager.service" ] && [ "$(/usr/bin/cat "$T/units/target")" = multi-user.target ] && said "is a router now" && pass "keep: a router from now on" || fail "keep ($ok)" 30
  for u in rweb.service mdnsd.service ssh.service wgd.service; do [ -e "$T/units/on/$u" ] || fail "  $u is not on"; done; [ ! -e /var/lib/rustino/setup/todo ] && [ -x /usr/local/bin/rtui ] && ! said "did not work" && ! grep -q "NEW ssh session run:  sudo deploy firewall-commit" /var/log/routinoq.log && said "wgd peer add" && pass "  with the page, the names, ssh, the VPN (nothing more to confirm) and the dashboard" || { fail "  parts: $(grep -B1 "did not work" "$T/out" | tr "\n" " ")"; tail -4 /var/log/routinoq.log | sed "s/^/      | /"; }
  go '' $Q keep; said "kept already" && pass "  keep once more changes nothing" || fail "  keep twice"

  # ---- a newer release on a router
  echo 'echo "the newest set-up ran"' > "$T/newest"; mkdir "$T/tmp"; TMPDIR=$T/tmp go '' $Q update; rc=$?
  [ $rc = 0 ] && said "the newest set-up ran" && ! said unbound && [ -z "$(ls "$T/tmp")" ] && pass "update fetches the newest set-up and runs it, and leaves nothing behind" || fail "routinoq update ($rc)"
  echo 'exit 3' > "$T/newest"; go '' $Q update; [ $? = 3 ] && pass "  one that fails counts as failed" || fail "  update, failing"
  : > "$T/offline"; go '' $Q update; [ $? != 0 ] && said "could not download" && pass "  without internet: says so" || fail "  update, offline"; /usr/bin/rm -f "$T/offline" "$T/newest"
  conf() { sha256sum /etc/rustino/* /etc/routerd.toml | sort; }
  go '' "$R/routinoq" install; said "Everything is up to date" && pass "the same release again: nothing to do" || fail "same release" 20
  /usr/bin/cp -r "$R" "$T/r2"; echo v2 > "$T/r2/VERSION"; sed -i 's/ v1$/ v2/' "$T/r2/rweb" "$T/r2/rfw" "$T/r2/sqmd"; sums "$T/r2"; c=$(conf); s=$(state)
  : > "$T/calls"; go '' "$T/r2/routinoq" install; [ $? = 0 ] && said "(3 updated)" && ! said "Name of the router" && grep -q v2 /usr/local/bin/rweb && grep -q v2 /usr/local/bin/rfw && pass "a newer one: only the three programs that changed, no question" || fail "update" 30
  [ "$(conf)" = "$c" ] && [ "$(state)" = "$s" ] && pass "  the settings and what starts at boot are the same" || fail "  settings changed"
  /usr/bin/rm -f /etc/profile.d/rtui.sh "$T/units/on/mdnsd.service"; sed -i 's/ v1$/ v2/' "$T/r2/rtui" "$T/r2/mdnsd"; sums "$T/r2"; s=$(state)
  go '' "$T/r2/routinoq" install; [ $? = 0 ] && said "(2 updated)" && [ ! -e /etc/profile.d/rtui.sh ] && [ "$(state)" = "$s" ] && grep -q v2 /usr/local/bin/rtui && grep -q v2 /usr/local/bin/mdnsd && pass "  what was switched off gets the new program and stays off" || fail "  switched off" 20
  sed -i 's/ v1$/ v3/' "$T/r2/apd"; go '' "$T/r2/routinoq" install; [ $? != 0 ] && said "damaged" && ! grep -q v3 /usr/local/bin/apd && pass "a release with a damaged file: refused" || fail "damaged release"

elif [[ $RQT_PART = sw* ]]; then
  # ---- the power goes at every step of the switch; the board starts again
  stock; settings; go '' $Q _switch; N=$(wc -l < "$T/calls"); [ -e $TR/up ] || { fail "switch"; exit 1; }
  bad=0 k=0; for n in $(seq $((1 + ${RQT_PART#sw})) 3 "$N"); do
    stock; settings; before=$(state); echo "$n" > "$T/cut"; go '' $Q _switch
    [ -e "$T/dark" ] || { bad=$((bad + 1)); echo "      | no cut at $n"; continue; }
    what=$(tail -1 "$T/calls"); reboot_board; k=$((k + 1))
    if [ "$(state)" != "$before" ] || [ -d $TR ]; then bad=$((bad + 1)); echo "      | cut at $n ($what): not as before"; diff <(echo "$before") <(state) | head -4 | sed 's/^/      |   /'; fi
  done
  [ $bad = 0 ] && pass "the power goes in the switch ($k of its $N steps, part ${RQT_PART#sw}): the stock system starts, as it was" || fail "$bad of $k cuts in the switch" 0

else
  # ---- the power goes at every step of keep: the board stays reachable, and keep finishes it. The steps of deploy are
  # stand-ins here: it has suites of its own (deploy-powercut-test.sh)
  stock; settings
  printf '#!/bin/bash\n. "$T/count"\necho "$1" >> "$T/steps"\n' > /usr/local/sbin/deploy
  go '' $Q _switch; mkdir -p /run/routerd; echo '{"leases":[{"ip": "10.42.0.100"}]}' > /run/routerd/status.json; [ -e $TR/up ] || { fail "switch"; exit 1; }
  mkdir "$T/snap"; for x in etc lib run local units; do /usr/bin/cp -a "$T/$x" "$T/snap/"; done
  kept() { local x; for x in etc lib run local units; do find "$T/$x" -mindepth 1 -maxdepth 1 -exec /usr/bin/rm -rf {} +; /usr/bin/cp -a "$T/snap/$x/." "$T/$x/"; done
    echo one > "$T/boot_id"; /usr/bin/rm -f "$T"/{cut,dark,steps}; : > "$T/calls"; }
  kept; go '' $Q keep; N=$(wc -l < "$T/calls"); want=$(state); all=$(sort -u "$T/steps"); [ ! -d $TR ] && [ "$(echo "$all" | wc -l)" = 8 ] || { fail "keep"; exit 1; }
  bad=0 k=0; for n in $(seq $((1 + ${RQT_PART#keep})) 3 "$N"); do
    kept; echo "$n" > "$T/cut"; go '' $Q keep; [ -e "$T/dark" ] || { bad=$((bad + 1)); echo "      | no cut at $n"; continue; }
    what=$(tail -1 "$T/calls" | cut -c1-90); reboot_board; k=$((k + 1)); on() { [ -e "$T/units/on/$1.service" ]; }
    on NetworkManager || { on apd && on wand && on routerd && on rfw && on ssh; } || { bad=$((bad + 1)); echo "      | cut at $n ($what): no way in"; }
    if [ ! -d $TR ] && ! on apd; then continue; fi        # it went back to stock: that is an answer too
    mkdir -p /run/routerd; echo '{"leases":[{"ip": "10.42.0.100"}]}' > /run/routerd/status.json
    go '' $Q keep || { bad=$((bad + 1)); echo "      | cut at $n ($what): keep does not finish"; tail -2 "$T/out" | sed 's/^/      |   /'; continue; }
    if [ "$(state)" != "$want" ] || [ -d $TR ] || [ -s /var/lib/rustino/setup/todo ] || [ "$(sort -u "$T/steps")" != "$all" ]; then
      bad=$((bad + 1)); echo "      | cut at $n ($what): another result"; diff <(echo "$want"; echo "$all") <(state; sort -u "$T/steps") | head -4 | sed 's/^/      |   /'; fi
  done
  [ $bad = 0 ] && pass "the power goes in keep ($k of its $N steps, part ${RQT_PART#keep}): reachable, and keep finishes it" || fail "$bad of $k cuts in keep" 0
fi
/usr/bin/rm -rf --one-file-system "$T" 2>/dev/null
exit "$FAILS"
