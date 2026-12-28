#!/usr/bin/env bash
# rfw-devices-netns-test: access control, parental-control schedules, DMZ, IP-MAC binding and server access of
# rfw against the real kernel, WITHOUT root and without touching the board's network: everything
# runs in throwaway user + network + pid namespaces (like rfw-netns-test.sh).
#
#   bash rfw-devices-netns-test.sh [RFW_BINARY]
#
# Topology:
#   kid   10.42.0.105 02:00:00:00:00:a5 ┐
#   adult 10.42.0.106 02:00:00:00:00:a6 ┴ bridge "wlan0" 10.42.0.1 ┐
#   guest 10.43.0.150 02:00:00:00:00:b0 -- wlan0g 10.43.0.1        ├ router (rfw)
#   wan   10.55.0.1 (+ "internet" 203.0.113.1, + the server's 172.17.0.1) -- usb0 10.55.0.23  ┘
# The clock cannot be set in a user namespace, so the schedules are built around the real time:
# a window that contains "now" (local time of the zone in the config) and windows that do not,
# in a zone whose local weekday differs from the UTC weekday right now.
set -uo pipefail

export PATH="/usr/sbin:/sbin:$PATH"
RFW=${1:-$HOME/bin/tplink/rfw}
if [ -z "${RFW_NETNS_INNER:-}" ]; then
  exec env RFW_NETNS_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc bash "$0" "$RFW"
fi

TMP=$(mktemp -d)
PIDS=()
cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; rm -rf "$TMP"; }
trap cleanup EXIT
FAILS=0; PASSES=0
check() { # check "description" expected(0=reach,1=blocked) command...
  local d=$1 want=$2; shift 2
  if "$@" >/dev/null 2>&1; then got=0; else got=1; fi
  if [ "$got" = "$want" ]; then echo "PASS  $d"; PASSES=$((PASSES + 1)); else echo "FAIL  $d"; FAILS=$((FAILS + 1)); fi
}
ok_if() { if eval "$2"; then echo "PASS  $1"; PASSES=$((PASSES + 1)); else echo "FAIL  $1"; FAILS=$((FAILS + 1)); fi; }
peer() { unshare --net sleep 100000 & local p=$!; PIDS+=("$p"); sleep 0.2; eval "NS_$1=$p"; }
in_ns() { local p=$1; shift; nsenter --target "$p" --net "$@"; }
tcp() { timeout 3 socat -u OPEN:/dev/null "TCP:$1:$2,connect-timeout=2"; }
TCPF="$(declare -f tcp)"
ping1() { in_ns "$1" ping -c1 -W2 "$2"; }

# --- topology -------------------------------------------------------------------------------------
ip link set lo up
peer kid; peer adult; peer gst; peer wan
ip link add wlan0 type bridge; ip link set wlan0 up; ip addr add 10.42.0.1/24 dev wlan0
for c in kid:a5:105 adult:a6:106; do
  n=${c%%:*}; rest=${c#*:}; mac=${rest%%:*}; host=${rest#*:}
  ip link add "br-$n" type veth peer name "${n}0"
  ip link set "br-$n" master wlan0 up
  eval "ip link set ${n}0 netns \$NS_$n"
  in_ns "$(eval echo \$NS_$n)" sh -c "ip link set lo up; ip link set ${n}0 address 02:00:00:00:00:$mac; ip addr add 10.42.0.$host/24 dev ${n}0; ip link set ${n}0 up; ip route add default via 10.42.0.1"
done
ip link add wlan0g type veth peer name gst0; ip link set gst0 netns "$NS_gst"
ip link add usb0 type veth peer name wan0;   ip link set wan0 netns "$NS_wan"
ip addr add 10.43.0.1/24 dev wlan0g;  ip link set wlan0g up
ip addr add 10.55.0.23/24 dev usb0;   ip link set usb0 up
ip route add default via 10.55.0.1 dev usb0
in_ns "$NS_gst" sh -c 'ip link set lo up; ip link set gst0 address 02:00:00:00:00:b0; ip addr add 10.43.0.150/24 dev gst0; ip link set gst0 up; ip route add default via 10.43.0.1'
in_ns "$NS_wan" sh -c 'ip link set lo up; ip addr add 10.55.0.1/24 dev wan0; ip link set wan0 up; ip addr add 203.0.113.1/32 dev lo; ip addr add 172.17.0.1/32 dev lo; ip addr add 100.64.0.9/32 dev lo; ip route add 10.42.0.0/15 via 10.55.0.23'
sysctl -q -w net.ipv4.ip_forward=1

# services: the "internet" web server, router services (dns 53/tcp, ssh 22), a DMZ service on adult,
# a UDP sink on the router that logs who sent what (IP-MAC binding)
in_ns "$NS_wan" socat -u TCP-LISTEN:80,bind=203.0.113.1,reuseaddr,fork OPEN:/dev/null & PIDS+=("$!")
socat -u TCP-LISTEN:53,bind=0.0.0.0,reuseaddr,fork OPEN:/dev/null & PIDS+=("$!")
socat -u TCP-LISTEN:22,bind=0.0.0.0,reuseaddr,fork OPEN:/dev/null & PIDS+=("$!")
in_ns "$NS_adult" socat -u TCP-LISTEN:8888,bind=10.42.0.106,reuseaddr,fork SYSTEM:"echo dmz \$SOCAT_PEERADDR >> $TMP/dmz.log" & PIDS+=("$!")
socat -u UDP-RECVFROM:9999,bind=10.42.0.1,reuseaddr,fork SYSTEM:"echo \$SOCAT_PEERADDR >> $TMP/udp.log" & PIDS+=("$!")
# the upstream "server": a service on its link address and on a Docker-bridge-like address
in_ns "$NS_wan" socat -u TCP-LISTEN:8080,reuseaddr,fork OPEN:/dev/null & PIDS+=("$!")
in_ns "$NS_wan" socat -u UDP-RECVFROM:9998,bind=203.0.113.1,reuseaddr,fork SYSTEM:"echo got >> $TMP/inet-udp.log" & PIDS+=("$!")
sleep 0.5

export RUNTIME_DIRECTORY=$TMP/run; mkdir -p "$RUNTIME_DIRECTORY"
BASE=$TMP/base.toml
"$RFW" example > "$BASE"
apply() { # apply EXTRA-TOML (on top of the shipped example; defaults.timezone in $TZONE)
  { sed "s|^ipv6 = true .*|ipv6 = true\ntimezone = \"$TZONE\"|" "$BASE"; printf '%s\n' "$1"; } > "$TMP/fw.toml"
  if ! "$RFW" --config "$TMP/fw.toml" apply > "$TMP/apply.log" 2>&1; then echo "      apply failed: $(cat "$TMP/apply.log")"; return 1; fi
}
TZONE=UTC
check "base ruleset loads" 0 apply ""
check "kid -> internet (no policy)"   0 ping1 "$NS_kid" 203.0.113.1
check "adult -> internet (no policy)" 0 ping1 "$NS_adult" 203.0.113.1

# --- access control ---------------------------------------------------------------------------------
# a ping that runs while the block is applied must stop getting answers (conntrack does not save it)
in_ns "$NS_kid" ping -i 0.2 -w 20 203.0.113.1 > "$TMP/ping.log" 2>&1 & PIDS+=("$!")
sleep 1.5
before=$(grep -c "bytes from" "$TMP/ping.log")
check "access block list loads" 0 apply $'[access]\nmode = "block"\nblock = ["02:00:00:00:00:a5"]'
sleep 0.4; mid=$(grep -c "bytes from" "$TMP/ping.log"); sleep 2; after=$(grep -c "bytes from" "$TMP/ping.log")
ok_if "an established ping of the blocked device dies ($before replies before, $mid at the block, $after 2 s later)" "[ $before -gt 0 ] && [ $after -eq $mid ]"
check "blocked kid -> internet"            1 ping1 "$NS_kid" 203.0.113.1
check "blocked kid -> internet tcp/80"     1 in_ns "$NS_kid" bash -c "$TCPF; tcp 203.0.113.1 80"
check "blocked kid -> router dns tcp/53"   1 in_ns "$NS_kid" bash -c "$TCPF; tcp 10.42.0.1 53"
check "adult -> internet unaffected"       0 ping1 "$NS_adult" 203.0.113.1
check "adult -> router unaffected"         0 in_ns "$NS_adult" bash -c "$TCPF; tcp 10.42.0.1 53"
check "guest -> internet unaffected"       0 ping1 "$NS_gst" 203.0.113.1
check "access allow list (lan only) loads" 0 apply $'[access]\nmode = "allow"\nallow = ["02:00:00:00:00:a6"]\nzones = ["lan"]'
check "allow list: adult -> internet"      0 ping1 "$NS_adult" 203.0.113.1
check "allow list: kid -> internet"        1 ping1 "$NS_kid" 203.0.113.1
check "allow list: kid -> router"          1 in_ns "$NS_kid" bash -c "$TCPF; tcp 10.42.0.1 22"
check "allow list on lan: guest still online" 0 ping1 "$NS_gst" 203.0.113.1

# --- parental controls ------------------------------------------------------------------------------
# a zone whose local weekday differs from the UTC weekday now (Kiritimati UTC+14 in the UTC
# afternoon, Pago Pago UTC-11 in the UTC morning), and Kolkata (UTC+05:30)
uh=$(date -u +%H); uh=${uh#0}
if [ "$uh" -ge 11 ]; then ODD=Pacific/Kiritimati; else ODD=Pacific/Pago_Pago; fi
win() { # win ZONE FROM_OFFSET_MIN TO_OFFSET_MIN DAY_SHIFT: days/from/to TOML of a window around now
  local z=$1 a=$2 b=$3 s=${4:-0}
  local day from to
  day=$(TZ=$z date -d "$a min $s day" +%a | tr 'A-Z' 'a-z'); from=$(TZ=$z date -d "$a min" +%H:%M); to=$(TZ=$z date -d "$b min" +%H:%M)
  printf 'days = ["%s"]\nfrom = "%s"\nto = "%s"\n' "$day" "$from" "$to"
}
prof() { printf '[[profile]]\nname = "kids"\nmacs = ["02:00:00:00:00:a5"]\n%s\n' "$1"; }
for TZONE in Asia/Kolkata "$ODD"; do
  echo "      zone $TZONE: local $(TZ=$TZONE date '+%a %H:%M'), UTC $(date -u '+%a %H:%M')"
  check "[$TZONE] window around now loads"        0 apply "$(prof "[[profile.allow]]
$(win "$TZONE" -60 60)")"
  check "[$TZONE] kid online inside the window"   0 ping1 "$NS_kid" 203.0.113.1
  check "[$TZONE] adult online"                    0 ping1 "$NS_adult" 203.0.113.1
  check "[$TZONE] later window loads"              0 apply "$(prof "[[profile.allow]]
$(win "$TZONE" 120 180)")"
  check "[$TZONE] kid offline outside the window" 1 ping1 "$NS_kid" 203.0.113.1
  check "[$TZONE] kid still reaches the router"   0 in_ns "$NS_kid" bash -c "$TCPF; tcp 10.42.0.1 53"
  check "[$TZONE] adult unaffected"                0 ping1 "$NS_adult" 203.0.113.1
  check "[$TZONE] same hours on another weekday"  0 apply "$(prof "[[profile.allow]]
$(win "$TZONE" -60 60 1)")"
  check "[$TZONE] kid offline: the local weekday decides, not UTC's" 1 ping1 "$NS_kid" 203.0.113.1
done
TZONE=Asia/Kolkata
check "pause now loads"                     0 apply "$(prof 'paused = true')"
check "paused: kid offline"                 1 ping1 "$NS_kid" 203.0.113.1
check "paused: adult online"                0 ping1 "$NS_adult" 203.0.113.1
check "pause until in an hour loads"        0 apply "$(prof "paused_until = $(( $(date +%s) + 3600 ))")"
check "paused until later: kid offline"     1 ping1 "$NS_kid" 203.0.113.1
check "pause that ended an hour ago loads"  0 apply "$(prof "paused_until = $(( $(date +%s) - 3600 ))")"
check "pause over: kid online"              0 ping1 "$NS_kid" 203.0.113.1

# --- DMZ --------------------------------------------------------------------------------------------
check "no DMZ: wan -> router:8888 refused"  1 in_ns "$NS_wan" bash -c "$TCPF; tcp 10.55.0.23 8888"
check "DMZ to adult loads"                  0 apply $'[dmz]\nenabled = true\nhost = "10.42.0.106"'
check "DMZ: wan -> router:8888 reaches adult" 0 in_ns "$NS_wan" bash -c "$TCPF; tcp 10.55.0.23 8888"
sleep 0.3
ok_if "DMZ: adult saw the WAN peer" "grep -q 'dmz 10.55.0.1' $TMP/dmz.log"
check "DMZ: router ssh still the router's"  0 in_ns "$NS_wan" bash -c "$TCPF; tcp 10.55.0.23 22"
check "DMZ: kid is not exposed (8888 on kid)" 1 in_ns "$NS_wan" bash -c "$TCPF; tcp 10.42.0.105 8888"
check "DMZ off (remembered host) loads"     0 apply $'[dmz]\nenabled = false\nhost = "10.42.0.106"'
check "DMZ off: wan -> router:8888 refused" 1 in_ns "$NS_wan" bash -c "$TCPF; tcp 10.55.0.23 8888"

# --- IP-MAC binding ---------------------------------------------------------------------------------
in_ns "$NS_adult" ip addr add 10.42.0.105/32 dev adult0
udp_from() { in_ns "$1" sh -c "echo x | timeout 2 socat -u - UDP-SENDTO:10.42.0.1:9999,bind=$2"; sleep 0.3; }
: > "$TMP/udp.log"; check "no binding loads" 0 apply ""
udp_from "$NS_adult" 10.42.0.105
ok_if "no binding: adult can send as 10.42.0.105 (the spoof works)" "grep -q '10.42.0.105' $TMP/udp.log"
check "binding 10.42.0.105 = kid's MAC loads" 0 apply $'[[ipmac]]\nip = "10.42.0.105"\nmac = "02:00:00:00:00:a5"\nname = "kid"'
: > "$TMP/udp.log"; udp_from "$NS_adult" 10.42.0.105
ok_if "binding: adult's spoofed 10.42.0.105 dropped" "! grep -q '10.42.0.105' $TMP/udp.log"
: > "$TMP/udp.log"; udp_from "$NS_kid" 10.42.0.105
ok_if "binding: kid's own 10.42.0.105 accepted" "grep -q '10.42.0.105' $TMP/udp.log"
: > "$TMP/udp.log"; udp_from "$NS_adult" 10.42.0.106
ok_if "binding: adult's own address accepted" "grep -q '10.42.0.106' $TMP/udp.log"
: > "$TMP/inet-udp.log"; in_ns "$NS_adult" sh -c "echo x | timeout 2 socat -u - UDP-SENDTO:203.0.113.1:9998,bind=10.42.0.105"; sleep 0.3
ok_if "binding: spoofed 10.42.0.105 to the internet dropped too" "! grep -q got $TMP/inet-udp.log"
: > "$TMP/inet-udp.log"; in_ns "$NS_adult" sh -c "echo x | timeout 2 socat -u - UDP-SENDTO:203.0.113.1:9998,bind=10.42.0.106"; sleep 0.3
ok_if "binding: adult's own address to the internet passes" "grep -q got $TMP/inet-udp.log"
check "binding: kid -> internet"            0 ping1 "$NS_kid" 203.0.113.1

# --- server access ------------------------------------------------------------------------------------
check "no server access: kid -> server:8080"     0 in_ns "$NS_kid" bash -c "$TCPF; tcp 10.55.0.1 8080"
check "no server access: guest -> server:8080"   0 in_ns "$NS_gst" bash -c "$TCPF; tcp 10.55.0.1 8080"
check "no server access: kid -> server 100.64.0.9:8080" 0 in_ns "$NS_kid" bash -c "$TCPF; tcp 100.64.0.9 8080"
SRV=$'[server]\nhosts = ["10.55.0.0/24", "172.16.0.0/12", "192.168.0.0/16", "100.64.0.0/10"]\nallow = ["02:00:00:00:00:a6"]'
check "server access (adult only) loads"        0 apply "$SRV"
check "server: adult -> server:8080"             0 in_ns "$NS_adult" bash -c "$TCPF; tcp 10.55.0.1 8080"
check "server: adult -> server 172.17.0.1:8080"  0 in_ns "$NS_adult" bash -c "$TCPF; tcp 172.17.0.1 8080"
check "server: kid -> server:8080"               1 in_ns "$NS_kid" bash -c "$TCPF; tcp 10.55.0.1 8080"
check "server: kid -> server 172.17.0.1:8080"    1 in_ns "$NS_kid" bash -c "$TCPF; tcp 172.17.0.1 8080"
check "server: adult -> server 100.64.0.9:8080 (VPN range)" 0 in_ns "$NS_adult" bash -c "$TCPF; tcp 100.64.0.9 8080"
check "server: kid -> server 100.64.0.9:8080 (VPN range)"   1 in_ns "$NS_kid" bash -c "$TCPF; tcp 100.64.0.9 8080"
check "server: kid -> server ping"               1 ping1 "$NS_kid" 10.55.0.1
check "server: guest -> server:8080"             1 in_ns "$NS_gst" bash -c "$TCPF; tcp 10.55.0.1 8080"
check "server: kid -> internet unaffected"       0 in_ns "$NS_kid" bash -c "$TCPF; tcp 203.0.113.1 80"
check "server: guest -> internet unaffected"     0 ping1 "$NS_gst" 203.0.113.1
check "server: kid -> router unaffected"         0 in_ns "$NS_kid" bash -c "$TCPF; tcp 10.42.0.1 53"
# refused at once (TCP reset), not left to time out
t0=$(date +%s%N); in_ns "$NS_kid" bash -c "$TCPF; tcp 10.55.0.1 8080" >/dev/null 2>&1; ms=$(( ($(date +%s%N) - t0) / 1000000 ))
ok_if "server: kid is refused at once (${ms} ms)" "[ $ms -lt 1000 ]"
# an open connection ends when the device is taken off the list
in_ns "$NS_adult" sh -c "while sleep 0.3; do echo x; done | timeout 30 socat -u - TCP:10.55.0.1:8080" & HOLD=$!; PIDS+=("$HOLD"); sleep 1
ok_if "server: adult holds a connection" "kill -0 $HOLD 2>/dev/null"
check "server access with nobody allowed loads" 0 apply $'[server]\nhosts = ["10.55.0.0/24", "172.16.0.0/12"]'
sleep 3
ok_if "server: adult's open connection was cut" "! kill -0 $HOLD 2>/dev/null"
check "server: adult -> server:8080 now refused" 1 in_ns "$NS_adult" bash -c "$TCPF; tcp 10.55.0.1 8080"
# the server may still open connections to an unlisted device through a port forward or the DMZ: its
# replies must pass (only connections a device opens are limited)
check "server access (kid only) + DMZ to adult loads" 0 apply $'[server]\nhosts = ["10.55.0.0/24", "172.16.0.0/12"]\nallow = ["02:00:00:00:00:a5"]\n[dmz]\nenabled = true\nhost = "10.42.0.106"'
check "server -> DMZ adult:8888 (adult unlisted) answers" 0 in_ns "$NS_wan" bash -c "$TCPF; tcp 10.55.0.23 8888"
check "...but adult -> server:8080 still refused"   1 in_ns "$NS_adult" bash -c "$TCPF; tcp 10.55.0.1 8080"
check "server access off (list kept) loads"    0 apply $'[server]\nenabled = false\nhosts = ["10.55.0.0/24"]\nallow = ["02:00:00:00:00:a6"]'
check "server off: kid -> server:8080"          0 in_ns "$NS_kid" bash -c "$TCPF; tcp 10.55.0.1 8080"

# --- everything at once, loaded by nft as one transaction ---------------------------------------------
check "all tables together load" 0 apply "$(printf '[access]\nblock = ["02:00:00:00:00:99"]\n%s\n[[ipmac]]\nip = "10.42.0.106"\nmac = "02:00:00:00:00:a6"\n[dmz]\nenabled = true\nhost = "10.42.0.106"\n[server]\nhosts = ["10.55.0.0/24"]\nallow = ["02:00:00:00:00:a6"]\n' "$(prof "[[profile.allow]]
$(win Asia/Kolkata -60 60)")")"
check "together: kid online in its window" 0 ping1 "$NS_kid" 203.0.113.1
echo "      $(nft list table inet rustino | grep -c .) lines in table inet rustino"
echo "== $PASSES passed, $FAILS failure(s)"
exit "$FAILS"
