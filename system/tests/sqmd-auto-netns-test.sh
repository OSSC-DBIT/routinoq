#!/usr/bin/env bash
# sqmd-auto-netns-test: sqmd's automatic rates (auto = true) on a real kernel, WITHOUT root and without
# touching the board's network: real TCP traffic through a line whose speed changes while it runs.
#
#   bash sqmd-auto-netns-test.sh [SQMD] [PARTS]          (default ~/bin/sbx/sqmd, all parts)
#   KEEP=DIR keeps sqmd's log of each part there; with SQMD_DEBUG=1 every look at the line is in it
#
#   ROUTER (this namespace) usb0 10.55.0.23 --veth-- up0 10.55.0.1 LINE l1 10.57.0.1 --veth-- w1 10.57.0.2 WAN
#   WAN also has 10.99.0.1-.3: they answer the pings. LINE slows each direction down with htb and a
#   deep first-in first-out queue, like a modem: without shaping it adds up to about 0.8 s of delay.
# Eight parts, each in namespaces of its own, at the same time (about 75 s):
#   down      quiet = no change; up to the highest rate; the line gets slow, dies, comes back
#   up        the same for uploads, with one address that never answers; qdisc deleted; reload; stop
#   home      the club's rates (79/216) on a home line of 3 Mbit/s up: the cause is found and only that is cut
#   deepdown, deepup   the line gets slow with a queue of 2.7 s behind it: the rate that was found stays
#   others    somebody else on the line fills it: slowing the router down does not help, so it is undone
#   fallback  a kernel that does not allow pings; and htb + fq_codel instead of cake
#   control   the same slow line with a fixed rate: the ping must be bad here, or this suite proves nothing
# Each check prints PASS/FAIL/SKIP; exit status = number of FAILs.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
SQMD=${1:-$HOME/bin/sbx/sqmd}
PARTS=${2:-down up home deepdown deepup others fallback control}
if [ -z "${SQMD_AUTO_PART:-}" ]; then
  [ -e "$SQMD" ] || { echo "missing $SQMD"; exit 99; }
  command -v tc >/dev/null || { echo "tc (iproute2) is missing"; exit 99; }
  command -v socat >/dev/null || { echo "socat is missing"; exit 99; }
  echo "sqmd: $("$SQMD" --version)   kernel: $(uname -r)"
  OUT=$(mktemp -d); trap 'rm -rf "$OUT"' EXIT
  for part in $PARTS; do
    SQMD_AUTO_PART=$part unshare --user --map-root-user --net --pid --fork --kill-child --mount-proc --mount \
      sh -c 'mount -t sysfs sysfs /sys && exec bash "$0" "$@"' "$0" "$SQMD" > "$OUT/$part" 2>&1 &
  done
  wait
  for part in $PARTS; do
    echo "--- $part"; cat "$OUT/$part"
    grep -q '^== done' "$OUT/$part" || echo "FAIL  part $part did not finish"
  done > "$OUT/all"
  grep -v '^== done' "$OUT/all"
  n=$(grep -c '^FAIL' "$OUT/all")
  echo "== $n failure(s)"
  exit "$n"
fi

TMP=$(mktemp -d)
trap 'rm -rf "$TMP"' EXIT
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; }
now_ms() { echo $(( $(date +%s%N) / 1000000 )); }
waitfor() { # waitfor SECONDS "description" command...: retry until it succeeds or the time is up
  local t=$1 d=$2 s; shift 2; s=$(now_ms)
  while :; do
    "$@" >/dev/null 2>&1 && { pass "$d (after $(( $(now_ms) - s )) ms)"; return 0; }
    [ $(( $(now_ms) - s )) -ge $((t * 1000)) ] && break; sleep 0.2
  done
  fail "$d (not within ${t}s; down $(rate down), up $(rate up))"; return 1
}
between() { # between "description" VALUE LOW HIGH
  if [ "${2:-0}" -ge "$3" ] && [ "${2:-0}" -le "$4" ]; then pass "$1: $2"; else fail "$1: ${2:-nothing} (wanted $3 to $4)"; fi
}
in_ns() { local p=$1; shift; nsenter --target "$p" --net --mount "$@"; }
peer() { unshare --net --mount sh -c 'mount -t sysfs sysfs /sys && exec sleep 100000' & eval "NS_$1=$!"; sleep 0.3; }
dev_of() { [ "$1" = down ] && echo ifb4wan || echo usb0; }
rate() { # rate down|up: what the kernel shapes to right now, kbit/s
  local d; d=$(dev_of "$1")
  { tc -d qdisc show dev "$d"; tc -d class show dev "$d"; } 2>/dev/null | grep -oE '(bandwidth|rate) [0-9.]+[KMG]?bit' | head -1 |
    awk '{ v = $2 + 0; if ($2 ~ /Gbit/) v *= 1e6; else if ($2 ~ /Mbit/) v *= 1000; else if ($2 !~ /Kbit/) v /= 1000; printf "%d", v }'
}
sent() { tc -s qdisc show dev "$(dev_of "$1")" | awk '/Sent/ { print $2; exit }'; } # the root qdisc's byte counter
at_least() { [ "$(rate "$1")" -ge "$2" ]; }
at_most() { [ "$(rate "$1")" -le "$2" ]; }
auto() { # auto KEY: state, delay_ms, error of the status file's "auto"
  awk '/"auto": \{/ { a = 1 } a' "$TMP/run/status.json" | grep -m1 "\"$1\":" | sed -E 's/.*": *"?([^"]*[^",])"?,?$/\1/'
}
cuts() { awk '/"auto": \{/ { a = 1 } a && /"cuts"/ { gsub(/[^0-9]/, ""); n += $0 } END { print n + 0 }' "$TMP/run/status.json"; }
state_is() { [ "$(auto state)" = "$1" ]; }
line() { # line down|up MBIT: the speed of that direction; the queue holds about 0.8 s at 15 Mbit/s
  local d=up0; [ "$1" = up ] && d=l1
  in_ns "$NS_line" sh -c "tc class replace dev $d parent 1: classid 1:1 htb rate ${2}mbit ceil ${2}mbit burst 16k cburst 16k quantum 3000" 2>/dev/null
}
traffic() { # traffic down|up: two endless TCP streams
  local i
  for i in 1 2; do
    if [ "$1" = down ]; then socat -u TCP:10.57.0.2:5003 OPEN:/dev/null 2>/dev/null & else socat -u OPEN:/dev/zero TCP:10.57.0.2:5001 2>/dev/null & fi
    STREAMS+=("$!")
  done
}
quiet() { kill "${STREAMS[@]}" 2>/dev/null; wait "${STREAMS[@]}" 2>/dev/null; STREAMS=(); }
extra_ping() { # extra_ping COUNT: average round trip to the WAN in whole ms (without load it is under 1)
  ping -n -q -i 0.2 -c "$1" -W 2 10.57.0.2 2>/dev/null | awk -F/ '/^rtt|^round-trip/ { printf "%d", $5 + 0.5 }'
}
STREAMS=()

# --- topology -------------------------------------------------------------------------------------
# a new network namespace starts with pings not allowed; it cannot be put back to that later
[ "$SQMD_AUTO_PART" = fallback ] || sysctl -q -w net.ipv4.ping_group_range="0 0"
ip link set lo up
peer line; peer wan
ip link add usb0 type veth peer name up0; ip link set up0 netns "$NS_line"
ip link add l1 type veth peer name w1; ip link set l1 netns "$NS_line"; ip link set w1 netns "$NS_wan"
ip addr add 10.55.0.23/24 dev usb0; ip link set usb0 gso_max_segs 1 up
ip route add default via 10.55.0.1 dev usb0
in_ns "$NS_line" sh -c 'sysctl -q -w net.ipv4.ip_forward=1; ip link set lo up
  ip addr add 10.55.0.1/24 dev up0; ip link set up0 up; ip addr add 10.57.0.1/24 dev l1; ip link set l1 up
  ip route add 10.99.0.0/24 via 10.57.0.2
  for d in up0 l1; do tc qdisc add dev $d root handle 1: htb default 1
    tc class add dev $d parent 1: classid 1:1 htb rate 100mbit quantum 3000; tc qdisc add dev $d parent 1:1 bfifo limit 1500000; done'
in_ns "$NS_wan" sh -c 'ip link set lo up; ip addr add 10.57.0.2/24 dev w1; ip link set w1 gso_max_segs 1 up
  ip route add default via 10.57.0.1; for i in 1 2 3; do ip addr add 10.99.0.$i/32 dev lo; done'
in_ns "$NS_wan" socat -u TCP-LISTEN:5001,reuseaddr,fork OPEN:/dev/null &
in_ns "$NS_wan" socat -U TCP-LISTEN:5003,reuseaddr,fork OPEN:/dev/zero 2>/dev/null &
line down 100; line up 100
sleep 0.3

mkdir -p "$TMP/run"
conf() { # conf EXTRA-LINES: start at 10 Mbit/s each way, between 4 and 60
  cat > "$TMP/sqm.toml" <<EOF
enabled = true
download_kbit = 10000
upload_kbit = 10000
auto = true
download_min_kbit = 4000
download_max_kbit = 60000
upload_min_kbit = 4000
upload_max_kbit = 60000
auto_ping = ["10.99.0.1", "10.99.0.2", "10.99.0.3"]
$1
EOF
  "$SQMD" --check-config "$TMP/sqm.toml" >/dev/null || fail "the config of this test is refused"
}
start() {
  RUNTIME_DIRECTORY=$TMP/run "$SQMD" --config "$TMP/sqm.toml" >> "$TMP/sqmd.log" 2>&1 & SPID=$!
  waitfor 8 "sqmd shapes usb0" grep -q "shaping usb0" "$TMP/sqmd.log"
}

case "$SQMD_AUTO_PART" in
down)
  conf ""; start
  sleep 2.5
  between "quiet: the configured rate, kbit/s" "$(rate down)" 10000 10000
  before=$(sent down)
  traffic down
  waitfor 30 "a 100 Mbit/s line: the download rate goes up to the highest, 60 Mbit/s" at_least down 60000
  between "  uploads are left alone, kbit/s" "$(rate up)" 10000 10000
  after=$(sent down)
  between "  the qdisc was changed in place: its counter went on (MB since the start)" $(( (after - before) / 1000000 )) 20 2000
  line down 15
  waitfor 12 "the line drops to 15 Mbit/s: the rate follows" at_most down 15500
  sleep 3
  ms=$(extra_ping 40)
  between "  a ping while the download runs on, ms" "$ms" 0 60
  between "  and the line is used: kbit/s now" "$(rate down)" 8000 17000
  sleep 5; c=$(cuts); r=$(rate down)
  in_ns "$NS_line" sysctl -q -w net.ipv4.ip_forward=0
  waitfor 12 "the line is dead: the status says that nothing answers" state_is "no answers"
  between "  which is no reason to cut (cuts since)" $(( $(cuts) - c )) 0 1
  between "  the rate stays, kbit/s" "$(rate down)" $(( r * 85 / 100 )) $(( r * 115 / 100 ))
  in_ns "$NS_line" sysctl -q -w net.ipv4.ip_forward=1
  line down 100
  waitfor 50 "alive and fast again: the rate goes up" at_least down 30000
  ;;
up)
  conf ""; sed -i 's/"10.99.0.3"/"10.99.0.9"/' "$TMP/sqm.toml"   # nobody has .9
  start
  traffic up
  waitfor 30 "one address never answers: the upload rate still goes up to 60 Mbit/s" at_least up 60000
  between "  downloads are left alone, kbit/s" "$(rate down)" 10000 10000
  line up 15
  waitfor 15 "the line drops to 15 Mbit/s: the rate follows" at_most up 15500
  sleep 3
  between "  a ping while the upload runs on, ms" "$(extra_ping 40)" 0 60
  between "  and the line is used: kbit/s now" "$(rate up)" 8000 17000
  sleep 5   # the status file is written every 5 s
  if RUNTIME_DIRECTORY=$TMP/run "$SQMD" status | grep -Eq 'upload .* kbit/s now, 4000 to 60000, cut [1-9]'; then pass "  sqmd status shows the rate, the range and the cuts"
  else fail "  sqmd status: $(RUNTIME_DIRECTORY=$TMP/run "$SQMD" status | tr '\n' '|')"; fi
  tc qdisc del dev usb0 root
  waitfor 12 "someone deletes the qdisc: it comes back" sh -c 'tc qdisc show dev usb0 | grep -q "5351: root"'
  between "  with the rate found, not the configured one, kbit/s" "$(rate up)" 10500 20000
  quiet
  sed -i 's/^upload_kbit = .*/upload_kbit = 12000/' "$TMP/sqm.toml"; kill -HUP "$SPID"
  waitfor 6 "SIGHUP with a new rate: it starts there" sh -c 'tc -d qdisc show dev usb0 | grep -q "bandwidth 12Mbit"'
  sed -i 's/^auto = .*/auto = false/' "$TMP/sqm.toml"; kill -HUP "$SPID"
  waitfor 8 "auto = false: the status file has no automatic rates any more" sh -c "! grep -q '\"auto\"' '$TMP/run/status.json'"
  traffic up; sleep 4
  between "  and the rate is fixed under load, kbit/s" "$(rate up)" 12000 12000
  kill -TERM "$SPID"
  waitfor 5 "SIGTERM: nothing is left" sh -c '! tc qdisc show dev usb0 | grep -q 5351: && ! ip link show ifb4wan'
  echo "      sqmd's log: $(grep -c . "$TMP/sqmd.log") lines"
  ;;
home)
  # the club's rates on a home line of 3 Mbit/s up with a queue of about 0.8 s, one address 20 ms away
  in_ns "$NS_line" tc qdisc replace dev l1 parent 1:1 bfifo limit 300000
  conf ""; sed -i 's/^upload_kbit = .*/upload_kbit = 216000/; s/^download_kbit = .*/download_kbit = 79000/; /_m[ia][nx]_kbit/d' "$TMP/sqm.toml"
  line up 3; start; sleep 3
  traffic up
  waitfor 20 "3 Mbit/s up behind a limit of 216: the upload rate is found" at_most up 3200
  sleep 3
  between "  a ping while the upload runs on, ms" "$(extra_ping 50)" 0 80
  between "  and the line is used: kbit/s now" "$(rate up)" 1800 3300
  traffic down; sleep 8
  between "  downloads at the same time keep their rate, kbit/s" "$(rate down)" 65000 250000
  ;;
deepdown | deepup)
  way=${SQMD_AUTO_PART#deep}; d=up0; [ $way = up ] && d=l1
  in_ns "$NS_line" tc qdisc replace dev $d parent 1:1 bfifo limit 5000000
  conf ""; start; traffic $way
  waitfor 30 "up to 60 Mbit/s" at_least $way 60000
  sleep 2; line $way 15
  waitfor 15 "the line drops to 15 Mbit/s with 5 MB of queue: the rate follows" at_most $way 15500
  most=0; for _ in $(seq 60); do r=$(rate $way); [ "$r" -gt "$most" ] && most=$r; sleep 0.4; done
  between "  and never goes back up in the next 25 s, highest kbit/s" "$most" 5000 17000
  between "  a ping after that, ms" "$(extra_ping 20)" 0 60
  ;;
others)
  export SQMD_DEBUG=1; conf ""; start; traffic up
  waitfor 30 "up to 60 Mbit/s" at_least up 60000
  # (UDP: a TCP sender right at the queue keeps it short by itself)
  line up 40; in_ns "$NS_line" sh -c 'for i in 1 2 3 4 5 6 7 8; do socat -b 1400 -u OPEN:/dev/zero UDP-SENDTO:10.57.0.2:5009 2>/dev/null & done; wait' &
  sleep 1
  waitfor 30 "somebody else fills the line: cuts that did not help are undone" grep -qE 'cuts undone [1-9]' "$TMP/sqmd.log"
  # (half of that queue was the router's own: the cuts that did shorten it stay)
  low=99999999; for _ in $(seq 25); do r=$(rate up); [ "$r" -lt "$low" ] && low=$r; sleep 0.4; done
  between "  and the rate stays over the lowest (4000) in the next 10 s, kbit/s" "$low" 4400 60000
  pkill -f UDP-SENDTO
  waitfor 60 "  they stop: the rate goes up again" at_least up 30000
  ;;
fallback)
  conf ""; start
  waitfor 8 "no permission to ping: the status says so" state_is error
  echo "      $(auto error)"
  traffic up; sleep 5
  between "  and the configured rate stays under load, kbit/s" "$(rate up)" 10000 10000
  quiet; kill -TERM "$SPID"; wait "$SPID" 2>/dev/null
  sysctl -q -w net.ipv4.ping_group_range="0 0"
  : > "$TMP/sqmd.log"; conf 'qdisc = "fq_codel"'; start
  traffic up
  waitfor 30 "htb + fq_codel: the upload rate goes up" at_least up 25000
  # (into variables first: `tc | grep -q` fails under pipefail when grep stops reading before tc is done)
  classes=$(tc class show dev usb0); qdiscs=$(tc qdisc show dev usb0)
  if grep -q 'htb 5351:1' <<< "$classes" && grep -q 'fq_codel 5352:' <<< "$qdiscs"; then pass "  the class and its fq_codel are still there"
  else fail "  $(tr '\n' '|' <<< "$classes $qdiscs" | cut -c1-600)"; fi
  echo "      sqmd: $(grep -E 'VmRSS|VmHWM' "/proc/$SPID/status" | tr -s ' \t\n' ' ')cpu ticks $(awk '{ print $14 + $15 }' "/proc/$SPID/stat")"
  ;;
control)
  conf ""; sed -i 's/^auto = .*/auto = false/; s/^download_kbit = .*/download_kbit = 60000/' "$TMP/sqm.toml"; start
  line down 15; traffic down; sleep 6
  between "a fixed 60 Mbit/s on a line of 15: a ping while the download runs, ms" "$(extra_ping 30)" 61 3000
  between "  and the rate does not move, kbit/s" "$(rate down)" 60000 60000
  ;;
esac
[ -z "${KEEP:-}" ] || cp "$TMP/sqmd.log" "$KEEP/$SQMD_AUTO_PART.log"
echo "== done"
exit 0
