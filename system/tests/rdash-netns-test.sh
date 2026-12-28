#!/usr/bin/env bash
# rdash-netns-test: the dashboard over a real network path, WITHOUT root, in throwaway namespaces: the shipped
# firewall + firewall-dashboard.toml (rfw, nftables) on the router, the server (10.55.0.1) and another address
# behind usb0, a Wi-Fi device behind wlan0. Checks who can open it (and that the admin page's port stays closed),
# that nothing private is in it, the measured rates against real traffic, that its own traffic is not counted, a
# connection flood, idle connections, SIGTERM and memory.
#                                     bash rdash-netns-test.sh RDASH RFW FIREWALL_EXAMPLE FIREWALL_DASHBOARD
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
D=$HOME/bin/stage
RDASH=${1:-$D/rdash}; RFW=${2:-$D/rfw}; FW=${3:-$D/firewall.toml.example}; FWD=${4:-$D/firewall-dashboard.toml}
for t in curl python3 nft; do command -v $t >/dev/null || { echo "FAIL  this test needs $t"; exit 99; }; done
for f in "$RDASH" "$RFW" "$FW" "$FWD"; do [ -e "$f" ] || { echo "FAIL  missing $f"; exit 99; }; done
if [ -z "${RDASH_INNER:-}" ]; then
  exec env RDASH_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc --mount \
    sh -c 'mount -t sysfs sysfs /sys && exec bash "$0" "$@"' "$0" "$RDASH" "$RFW" "$FW" "$FWD"
fi
T=$(mktemp -d); PIDS=()
cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; sleep 0.2; rm -rf --one-file-system "$T"; }
trap cleanup EXIT
FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
is() { [ "$2" = "$3" ] && pass "$1" || fail "$1 (got '$2', want '$3')"; }
between() { [ -n "$2" ] && [ "$2" != null ] && [ "$2" -ge "$3" ] && [ "$2" -le "$4" ] && pass "$1 ($2)" || fail "$1 (got '$2', want $3 to $4)"; }
peer() { unshare --net sleep 100000 & local p=$!; PIDS+=("$p"); sleep 0.3; eval "NS_$1=$p"; }
in_ns() { local p=$1; shift; nsenter --target "$p" --net "$@"; }

# --- topology: the server (.1) and a stranger (.9) on the cable, a device on the Wi-Fi ----------------
ip link set lo up; peer srv; peer dev
ip link add usb0 type veth peer name up0; ip link set up0 netns "$NS_srv"
ip link add wlan0 type veth peer name d0; ip link set d0 netns "$NS_dev"
ip addr add 10.55.0.2/24 dev usb0; ip link set usb0 up; ip addr add 10.42.0.1/24 dev wlan0; ip link set wlan0 up
in_ns "$NS_srv" sh -c 'ip link set lo up; ip addr add 10.55.0.1/24 dev up0; ip addr add 10.55.0.9/24 dev up0; ip link set up0 up'
in_ns "$NS_dev" sh -c 'ip link set lo up; ip addr add 10.42.0.105/24 dev d0; ip link set d0 up'
for i in usb0 wlan0; do ethtool -K $i tso off gso off gro off >/dev/null 2>&1; done

# --- the router: status files with private things in them, rdash, something on the admin port -----------
mkdir -p "$T/run"
fixtures() {
  cat > "$T/run/apd.json" <<EOF
{"version":1,"aps":[{"role":"lan","interface":"wlan0","ssid":"ossc router","channel":36,"width":80,"band":"5",
 "clients":[{"mac":"02:aa:bb:cc:dd:01","signal_dbm":-57,"connected_s":100,"tx_bitrate_mbps":433.3,"rx_bytes":1,"tx_bytes":2}]}]}
EOF
  cat > "$T/run/routerd.json" <<EOF
{"version":1,"leases":[{"lan":"lan","ip":"10.42.0.105","mac":"02:aa:bb:cc:dd:01","hostname":"private-phone"}],
 "dns":{"hits":5,"misses":2,"blocked":1,"blocklist_domains":3,"adblock":true}}
EOF
  echo '{"active":"server","wans":[{"name":"server","interface":"usb0","state":"bound","address":"10.55.0.2/24","healthy":true,"probe_rtt_ms":33.9,"active":true}]}' > "$T/run/wand.json"
}
fixtures
{ echo '[status]'; for n in apd routerd wand wgd alertd sqmd; do echo "$n = \"$T/run/$n.json\""; done; } > "$T/rdash.toml"
"$RDASH" check-config "$T/rdash.toml" >/dev/null && pass "check-config" || fail "check-config"
"$RDASH" --config "$T/rdash.toml" > "$T/log" 2>&1 & RD=$!; PIDS+=("$RD")
python3 -m http.server 8080 --bind 0.0.0.0 --directory "$T/run" >/dev/null 2>&1 & PIDS+=("$!")
for i in $(seq 50); do grep -q 'listening on' "$T/log" && break; sleep 0.1; done
for i in $(seq 50); do curl -s -o /dev/null -m 1 http://127.0.0.1:8080/ && break; sleep 0.1; done   # python starts slowly on the board
U=http://10.55.0.2:8088
js() { python3 -c 'import json,sys; j=json.load(sys.stdin); print(eval(sys.argv[1],{"j":j,"round":round,"sum":sum,"len":len}))' "$1"; } # js EXPRESSION: over the JSON on stdin
code() { local from=$1; shift; in_ns "$NS_srv" curl -s -o /dev/null -m 3 --interface "$from" -w '%{http_code}' "$@"; }
api() { in_ns "$NS_srv" curl -s -m 3 --interface 10.55.0.1 "$U/api/live"; }

# --- the firewall ------------------------------------------------------------------------------------------
"$RFW" --config "$FW" show | nft -f - || fail "shipped firewall"
is "the shipped firewall alone: closed to the server" "$(code 10.55.0.1 $U/)" 000
cat "$FW" "$FWD" > "$T/fw.toml"
"$RFW" check "$T/fw.toml" >/dev/null && pass "rfw check: shipped firewall + firewall-dashboard.toml" || fail "rfw check"
"$RFW" --config "$T/fw.toml" show | nft -f - || fail "firewall with the dashboard rule"
is "with the rule: open to the server" "$(code 10.55.0.1 $U/)" 200
is "  the page's script" "$(code 10.55.0.1 "$U/app.js")" 200
is "  another address on the cable: closed" "$(code 10.55.0.9 $U/)" 000
is "  the admin port answers on the router itself" "$(curl -s -o /dev/null -m 3 -w '%{http_code}' http://10.42.0.1:8080/)" 200
is "  the admin port from the server: closed" "$(code 10.55.0.1 http://10.55.0.2:8080/)" 000
is "  a Wi-Fi device: dropped by rdash itself" "$(in_ns "$NS_dev" curl -s -o /dev/null -m 3 -w '%{http_code}' http://10.42.0.1:8088/)" 000
is "  a POST" "$(code 10.55.0.1 -X POST $U/api/live)" 405
is "  another host name (DNS rebinding)" "$(code 10.55.0.1 -H 'Host: evil.example' $U/api/live)" 421

# --- what it says ---------------------------------------------------------------------------------------------
sleep 2; J=$(api)
is "online, one device" "$(echo "$J" | js '"%s %d %d" % (j["net"]["state"], len(j["devices"]), j["devices"][0]["n"])')" "online 1 1"
echo "$J" "$(in_ns "$NS_srv" curl -s --interface 10.55.0.1 $U/ $U/app.js $U/scene.js $U/knight.js $U/api/day)" > "$T/all"
grep -qiE 'private-phone|([0-9a-f]{2}:){5}[0-9a-f]{2}|[0-9]{1,3}(\.[0-9]{1,3}){3}' "$T/all" && fail "a name, MAC or IP address in a response" || pass "no name, MAC or IP address in any response"

# --- real traffic: 8 s at a steady 1 MB/s towards the router; then only the page's own ------------------------------
in_ns "$NS_srv" python3 -c '
import socket,time
s=socket.socket(socket.AF_INET,socket.SOCK_DGRAM); t=time.time(); n=0
while time.time()-t<8:
    while n<(time.time()-t)*1000: s.sendto(b"x"*958,("10.55.0.2",9)); n+=1   # 1000 bytes with its headers
    time.sleep(.002)' & G=$!
sleep 6; J=$(api)
between "download while 8 Mbit/s arrive, in bit/s" "$(echo "$J" | js 'round(sum(p[1] for p in j["samples"][-4:-1]) / 3)')" 7600000 8400000
wait $G; sleep 2
S0=$(cat /sys/class/net/usb0/statistics/tx_bytes); t0=$(api | js 'j["t"]')
for i in $(seq 24); do in_ns "$NS_srv" curl -s --interface 10.55.0.1 $U/ $U/app.js $U/style.css $U/logo.png $U/api/live > /dev/null; sleep 0.15; done
S1=$(cat /sys/class/net/usb0/statistics/tx_bytes); sleep 1.2; J=$(api)
RAW=$(( (S1 - S0) * 8 ))
SEEN=$(echo "$J" | js "sum(p[2] for p in j['samples'] if p[0] > $t0)")
[ "$RAW" -gt 4000000 ] && [ "$SEEN" -lt $((RAW / 20)) ] && pass "its own traffic is not shown as the router's ($RAW bits sent, $SEEN shown)" || fail "own traffic: $RAW bits sent, $SEEN shown"

# --- a program on the server that misbehaves ---------------------------------------------------------------------
in_ns "$NS_srv" python3 -c '
import socket,time
c=[]
for i in range(200):
    s=socket.socket(); s.bind(("10.55.0.1",0)); s.settimeout(2)
    try: s.connect(("10.55.0.2",8088)); c.append(s)
    except OSError: pass
print(len(c),flush=True); time.sleep(60)' > "$T/flood" & PIDS+=("$!")
sleep 3
is "200 silent connections: the page waits its turn" "$(code 10.55.0.1 $U/api/live)" 000
between "  rdash holds only its 24" "$(ls /proc/$RD/fd | wc -l)" 24 45
for i in $(seq 40); do [ "$(code 10.55.0.1 $U/api/live)" = 200 ] && break; sleep 1; done
between "  silent connections are closed, the page is back after s" "$i" 15 35
between "memory in kB" "$(awk '/VmRSS/ {print $2}' /proc/$RD/status)" 500 16000
is "threads" "$(ls /proc/$RD/task | wc -l)" 1

# --- stop ----------------------------------------------------------------------------------------------------------
s=$(date +%s%N); kill -TERM $RD; wait $RD; rc=$?
is "SIGTERM: clean exit" "$rc" 0
between "  in ms" $(( ($(date +%s%N) - s) / 1000000 )) 0 1500
echo "== $FAILS failure(s)"; exit "$FAILS"
