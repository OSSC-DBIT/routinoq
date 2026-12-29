#!/usr/bin/env bash
# wand-netns-test: functional test of wand (DHCP client, routes, resolv.conf, failover, failback) against
# the real kernel, WITHOUT root and without touching the board's real network: everything runs in
# throwaway user + network namespaces, with dnsmasq playing the two upstream DHCP servers.
#
#   bash wand-netns-test.sh [WAND_BINARY]
#
#   wan1: 10.55.0.1 (dnsmasq, DNS option 10.55.0.1, "internet" 1.1.1.1)  --veth-- usb0      ┐ router (wand)
#   wan2: 192.168.7.1 (dnsmasq, DNS option 192.168.7.1, "internet" 1.1.1.1) --veth-- enxtest0 ┘
# Each check prints PASS/FAIL; exit status = number of FAILs.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
WAND=${1:-$HOME/bin/wand/wand}
if [ -z "${WAND_NETNS_INNER:-}" ]; then
  exec env WAND_NETNS_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc bash "$0" "$WAND"
fi

TMP=$(mktemp -d)
PIDS=()
PONG=()
cleanup() { for p in "${PIDS[@]}" "${PONG[@]}"; do kill "$p" 2>/dev/null; done; sleep 0.3; rm -rf "$TMP"; }
trap cleanup EXIT
FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
waitfor() { # waitfor SECONDS "description" command...: poll until the command succeeds
  local t=$1 d=$2; shift 2; local i
  for i in $(seq $((t * 4))); do "$@" >/dev/null 2>&1 && { pass "$d (after $((i * 250)) ms)"; return 0; }; sleep 0.25; done
  fail "$d (not within ${t}s)"; return 1
}
peer() { unshare --net sleep 100000 & local p=$!; PIDS+=("$p"); sleep 0.2; eval "NS_$1=$p"; }
in_ns() { local p=$1; shift; nsenter --target "$p" --net "$@"; }
upstream() { # upstream NS_PID IFACE NET(prefix without last octet)
  in_ns "$1" sh -c "ip link set lo up; ip addr add $3.1/24 dev $2; ip link set $2 up; ip addr add 1.1.1.1/32 dev lo"
  in_ns "$1" dnsmasq --no-daemon --user=root --port=0 --interface="$2" --bind-interfaces \
    --dhcp-range="$3.10,$3.50,2m" --dhcp-option=6,"$3.1" --dhcp-leasefile="$TMP/leases-$2" \
    --pid-file="$TMP/dnsmasq-$2.pid" --log-facility="$TMP/dnsmasq-$2.log" --log-dhcp &
  PIDS+=("$!")
}
active_dev() { ip -4 route show default | sort -t' ' -k1 | awk '{for (i=1;i<=NF;i++) {if ($i=="dev") d=$(i+1); if ($i=="metric") m=$(i+1)}; print m, d}' | sort -n | head -1 | awk '{print $2}'; }

# --- topology ---------------------------------------------------------------------------------------
ip link set lo up
# ping sockets, as on the board (only group 0 exists in this user namespace); without this wand falls back to TCP
sysctl -q -w net.ipv4.ping_group_range="0 0"
peer wan1; peer wan2
ip link add usb0 type veth peer name up1;      ip link set up1 netns "$NS_wan1"
ip link add enxtest0 type veth peer name up2;  ip link set up2 netns "$NS_wan2"
upstream "$NS_wan1" up1 10.55.0
upstream "$NS_wan2" up2 192.168.7
sleep 0.5

cat > "$TMP/wan.toml" <<EOF
[[wan]]
name = "server"
interface = "usb0"
method = "dhcp"
metric = 100
[[wan]]
name = "ethernet"
interface = "enx*"
method = "dhcp"
metric = 200
release_on_stop = true
[failover]
probes = ["1.1.1.1"]
interval_s = 2
timeout_ms = 500
failures_down = 3
successes_up = 2
active_metric = 10
[time]
enabled = false
[dns]
write = true
resolv_conf = "$TMP/resolv.conf"
EOF
check_cfg=$("$WAND" --check-config "$TMP/wan.toml" 2>&1) && pass "wand --check-config: $check_cfg" || fail "wand --check-config: $check_cfg"

export RUNTIME_DIRECTORY=$TMP/run STATE_DIRECTORY=$TMP/state
mkdir -p "$RUNTIME_DIRECTORY" "$STATE_DIRECTORY"
start=$(date +%s%N)
"$WAND" --config "$TMP/wan.toml" > "$TMP/wand.log" 2>&1 &
PIDS+=("$!")

# --- bring-up ---------------------------------------------------------------------------------------
waitfor 15 "usb0 gets a DHCP lease (10.55.0.x)"            sh -c 'ip -4 addr show usb0 | grep -q "inet 10.55.0."'
waitfor 15 "enx* gets a DHCP lease (192.168.7.x)"          sh -c 'ip -4 addr show enxtest0 | grep -q "inet 192.168.7."'
waitfor 15 "default route via usb0 is the active one"      sh -c "[ \"\$($(declare -f active_dev); active_dev)\" = usb0 ]"
waitfor 10 "backup default route via enx* exists"          sh -c 'ip -4 route show default | grep -q "dev enxtest0"'
waitfor 10 "resolv.conf points at the active WAN's DNS"    grep -q "nameserver 10.55.0.1" "$TMP/resolv.conf"
waitfor 10 "state.json written"                            test -s "$RUNTIME_DIRECTORY/state.json"
echo "      first lease after $(( ($(date +%s%N) - start) / 1000000 )) ms (see wand log below)"
"$WAND" status > "$TMP/status.txt" 2>&1 && pass "wand status works" || fail "wand status: $(head -2 "$TMP/status.txt")"

# --- failover: the server's internet disappears (probe target gone), link stays up ------------------
in_ns "$NS_wan1" ip addr del 1.1.1.1/32 dev lo
waitfor 20 "failover: enx* becomes active when usb0's internet is gone" sh -c "[ \"\$($(declare -f active_dev); active_dev)\" = enxtest0 ]"
waitfor 10 "resolv.conf follows the failover (192.168.7.1)" grep -q "nameserver 192.168.7.1" "$TMP/resolv.conf"
# --- failback ---------------------------------------------------------------------------------------
in_ns "$NS_wan1" ip addr add 1.1.1.1/32 dev lo
waitfor 20 "failback: usb0 active again when its internet returns" sh -c "[ \"\$($(declare -f active_dev); active_dev)\" = usb0 ]"
# --- a jammed line: both WANs' pings are answered, but after the limit (0.5 s): "slow", not "dead" ------
late() { grep -o '"late_rtt_ms": *[0-9.]*' "$RUNTIME_DIRECTORY/state.json"; }
unhealthy() { grep -q '"healthy": *false' "$RUNTIME_DIRECTORY/state.json"; }
late > /dev/null && fail "late_rtt_ms on a healthy line" || pass "healthy line: no late_rtt_ms in state.json"
cat > "$TMP/latepong.py" <<'PY'
import heapq, select, socket, struct, sys, time
delay, q = float(sys.argv[1]), []
s = socket.socket(socket.AF_INET, socket.SOCK_RAW, socket.IPPROTO_ICMP)
def csum(b):
    n = sum(struct.unpack("!%dH" % (len(b) // 2), b)); n = (n >> 16) + (n & 0xffff); return ~(n + (n >> 16)) & 0xffff
while True:
    if select.select([s], [], [], max(0, q[0][0] - time.time()) if q else None)[0]:
        p, a = s.recvfrom(2048); p = p[(p[0] & 15) * 4:]
        if p[0] == 8: heapq.heappush(q, (time.time() + delay, a[0], p[4:]))
    while q and q[0][0] <= time.time():
        _, a, rest = heapq.heappop(q); rest += b"\0" * (len(rest) % 2)
        s.sendto(struct.pack("!BBH", 0, 0, csum(b"\0\0\0\0" + rest)) + rest, (a, 0))
PY
for n in "$NS_wan1" "$NS_wan2"; do
  in_ns "$n" sysctl -q -w net.ipv4.icmp_echo_ignore_all=1
  { exec nsenter --target "$n" --net python3 "$TMP/latepong.py" 1.5; } & PONG+=("$!")
done
waitfor 20 "jammed: usb0 counts as down, as before"        unhealthy
waitfor 10 "jammed: state.json says how late the answers are" late
sleep 1; ms=$(late | head -1 | grep -o '[0-9.]*$'); ms=${ms%.*}
[ "${ms:-0}" -ge 1400 ] && [ "${ms:-0}" -le 1900 ] && pass "the late answers' time is right ($ms ms, sent after 1500)" || fail "late_rtt_ms '$ms', want about 1500"
"$WAND" status | grep -q "probes SLOW (answers take 1\.[4-9] s)" && pass "wand status says SLOW" || fail "wand status: $("$WAND" status)"
lost=0; for i in $(seq 24); do late > /dev/null || lost=$((lost + 1)); sleep 0.25; done
[ "$lost" = 0 ] && pass "it stays slow for 6 s of jam (no flicker)" || fail "slow went away in $lost of 24 looks"
grep -q "slow, not dead" "$TMP/wand.log" && pass "the log says: slow, not dead" || fail "nothing about slow in the log"
# then nothing answers at all: that is "no internet" again
kill "${PONG[@]}"
waitfor 15 "no answers at all: no longer slow"             sh -c "! grep -q late_rtt_ms '$RUNTIME_DIRECTORY/state.json'"
unhealthy && pass "and still down" || fail "healthy without any answer"
for n in "$NS_wan1" "$NS_wan2"; do in_ns "$n" sysctl -q -w net.ipv4.icmp_echo_ignore_all=0; done
back=0; slow=0; for i in $(seq 80); do late > /dev/null && slow=1; unhealthy || { back=1; break; }; sleep 0.25; done
[ "$back" = 1 ] && [ "$slow" = 0 ] && pass "back from a real outage without a moment of slow" || fail "back=$back slow=$slow"
waitfor 20 "usb0 is the active one again"                  sh -c "[ \"\$($(declare -f active_dev); active_dev)\" = usb0 ]"
# --- link loss: unplug the USB cable (peer side down) -------------------------------------------------
in_ns "$NS_wan1" ip link set up1 down
waitfor 20 "usb0 link down: enx* takes over"               sh -c "[ \"\$($(declare -f active_dev); active_dev)\" = enxtest0 ]"
in_ns "$NS_wan1" ip link set up1 up
waitfor 30 "usb0 back: lease again and active again"       sh -c "[ \"\$($(declare -f active_dev); active_dev)\" = usb0 ]"
# --- stop: usb0 keeps its address (release_on_stop off, seamless restart); enx* releases ----------------
kill "${PIDS[-1]}"; sleep 3
if ip -4 addr show usb0 | grep -q "inet 10.55.0."; then pass "SIGTERM: usb0 keeps its address (release_on_stop off)"; else fail "SIGTERM: usb0 lost its address"; fi
if ip -4 addr show enxtest0 | grep -q "inet 192.168.7."; then fail "SIGTERM: enx* address still configured after release"; else pass "SIGTERM: enx* address removed (release_on_stop on)"; fi
grep -q -i "DHCPRELEASE" "$TMP/dnsmasq-up2.log" && pass "DHCPRELEASE sent to the enx* server on stop" || fail "no DHCPRELEASE seen by the enx* server"

# --- the clock files at stop (no RTC): with time on and no server answering, a stop still records the time
#     and moves the boot epoch file forward (never back). Its own config, so the test above is unchanged.
sed -e 's/^enabled = false$/enabled = true\nservers = []\nuse_dhcp_servers = false\nfallback = ["192.0.2.123"]/' \
    -e "/^\[dns\]/i clock_file = \"$TMP/tclock\"\nepoch_file = \"$TMP/tepoch\"" "$TMP/wan.toml" > "$TMP/wan-time.toml"
touch -d @1796083200 "$TMP/tepoch"
RUNTIME_DIRECTORY=$TMP/run2 STATE_DIRECTORY=$TMP/state2 "$WAND" --config "$TMP/wan-time.toml" > "$TMP/wand-time.log" 2>&1 & PIDS+=("$!")
sleep 3; kill "${PIDS[-1]}"; sleep 2
now=$(date +%s); saved=$(cat "$TMP/tclock" 2>/dev/null || echo 0); em=$(stat -c %Y "$TMP/tepoch")
[ $((now - saved)) -ge 0 ] && [ $((now - saved)) -le 10 ] && pass "stop without a time server: clock file holds the time ($saved)" || fail "clock file after stop: '$saved' (now $now); $(tail -3 "$TMP/wand-time.log")"
[ $((now - em)) -le 10 ] && pass "stop: boot epoch file moved forward to now" || fail "boot epoch file mtime $em (now $now)"
touch -d @1893456000 "$TMP/tepoch"; echo 1893456000 > "$TMP/tclock"
RUNTIME_DIRECTORY=$TMP/run2 STATE_DIRECTORY=$TMP/state2 "$WAND" --config "$TMP/wan-time.toml" > "$TMP/wand-time2.log" 2>&1 & PIDS+=("$!")
sleep 3; kill "${PIDS[-1]}"; sleep 2
[ "$(stat -c %Y "$TMP/tepoch")" = 1893456000 ] && [ "$(cat "$TMP/tclock")" = 1893456000 ] && pass "unsynced stop never moves either file back" || fail "a later saved time was moved back: $(cat "$TMP/tclock") / $(stat -c %Y "$TMP/tepoch")"

echo "--- wand log (first 25 lines)"; head -25 "$TMP/wand.log"
echo "== $FAILS failure(s)"
exit "$FAILS"
