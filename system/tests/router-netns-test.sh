#!/usr/bin/env bash
# router-netns-test: the whole Rust router except the Wi-Fi radio, end to end, against the real kernel,
# WITHOUT root: wand (WAN DHCP client) + routerd (LAN + guest DHCP/DNS, blocking) + rfw (firewall/NAT)
# in a router namespace, a fake internet (dnsmasq DHCP + DNS) and a LAN and a guest client (each using
# wand as its DHCP client). Throwaway user + network namespaces; the board's real network is untouched.
#
#   bash router-netns-test.sh [BINDIR]      BINDIR holds wand, routerd, rfw, netbench (default ~/bin/sbx)
#
#   lanc --veth-- wlan0  10.42.0.1 ┐                         ┌ dnsmasq: DHCP 10.55.0.x, DNS:
#   gstc --veth-- wlan0g 10.43.0.1 ├ router ── usb0 ──veth── ┤   example.test -> 203.0.113.80
#                                  ┘ (wand, routerd, rfw)    └   ads.blocked.test -> 203.0.113.66, web :80
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
B=${1:-$HOME/bin/sbx}
if [ -z "${ROUTER_NETNS_INNER:-}" ]; then
  exec env ROUTER_NETNS_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc --mount bash "$0" "$B"
fi
# Our own sysfs, so /sys/class/net lists this namespace's interfaces (routerd looks them up there).
mount -t sysfs sysfs /sys
TMP=$(mktemp -d); PIDS=()
cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; sleep 0.5; rm -rf "$TMP"; }
trap cleanup EXIT
FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
waitfor() { local t=$1 d=$2; shift 2; local i
  for i in $(seq $((t * 4))); do "$@" >/dev/null 2>&1 && { pass "$d (after $((i * 250)) ms)"; return 0; }; sleep 0.25; done
  fail "$d (not within ${t}s)"; return 1; }
expect() { # expect "description" "regex" command...: run once, match its output
  local d=$1 re=$2; shift 2; local out; out=$("$@" 2>&1)
  if echo "$out" | grep -q -E "$re"; then pass "$d  [$out]"; else fail "$d  [$out]"; fi; }
peer() { unshare --net sleep 100000 & local p=$!; PIDS+=("$p"); sleep 0.2; eval "NS_$1=$p"; }
in_ns() { local p=$1; shift; nsenter --target "$p" --net "$@"; }
tcp() { timeout 3 socat -u OPEN:/dev/null "TCP:$1:$2,connect-timeout=2"; }
q() { in_ns "$1" "$B/netbench" dns-query "$2" "$3"; }   # q NS SERVER NAME

# --- topology ---------------------------------------------------------------------------------------
ip link set lo up
sysctl -q -w net.ipv4.ping_group_range="0 2147483647"
peer wan; peer lanc; peer gstc
ip link add usb0 type veth peer name up1;     ip link set up1 netns "$NS_wan"
ip link add wlan0 type veth peer name lanc0;  ip link set lanc0 netns "$NS_lanc"
ip link add wlan0g type veth peer name gstc0; ip link set gstc0 netns "$NS_gstc"
ip link set wlan0 up; ip link set wlan0g up; ip addr add 10.42.0.1/24 dev wlan0; ip addr add 10.43.0.1/24 dev wlan0g
for n in "$NS_lanc" "$NS_gstc"; do in_ns "$n" sh -c 'ip link set lo up; sysctl -q -w net.ipv4.ping_group_range="0 2147483647"'; done
in_ns "$NS_lanc" ip link set lanc0 up; in_ns "$NS_gstc" ip link set gstc0 up
in_ns "$NS_wan" sh -c 'ip link set lo up; ip addr add 10.55.0.1/24 dev up1; ip link set up1 up; ip addr add 1.1.1.1/32 dev lo; ip addr add 203.0.113.80/32 dev lo'
in_ns "$NS_wan" dnsmasq --no-daemon --user=root --interface=up1 --bind-interfaces --no-resolv --no-hosts \
  --address=/example.test/203.0.113.80 --address=/ads.blocked.test/203.0.113.66 \
  --dhcp-range=10.55.0.10,10.55.0.50,2m --dhcp-option=6,10.55.0.1 --dhcp-leasefile="$TMP/wan.leases" \
  --pid-file="$TMP/wan.pid" --log-facility="$TMP/wan-dnsmasq.log" &
PIDS+=("$!")
in_ns "$NS_wan" socat -u TCP-LISTEN:80,bind=203.0.113.80,reuseaddr,fork SYSTEM:"echo \$SOCAT_PEERADDR >> $TMP/web-peers" & PIDS+=("$!")
in_ns "$NS_lanc" socat -u TCP-LISTEN:9000,bind=0.0.0.0,reuseaddr,fork OPEN:/dev/null & PIDS+=("$!")

# --- router: firewall, WAN, DHCP/DNS ---------------------------------------------------------------
sysctl -q -w net.ipv4.ip_forward=1
"$B/rfw" show > "$TMP/rules.nft" && nft -f "$TMP/rules.nft" && pass "rfw rules loaded" || fail "rfw rules did not load"

wancfg() { # wancfg NAME IFACE PROBE RESOLV
  printf '[[wan]]\nname = "%s"\ninterface = "%s"\nmethod = "dhcp"\nmetric = 100\n[failover]\nprobes = ["%s"]\ninterval_s = 2\n[time]\nenabled = false\n[dns]\nresolv_conf = "%s"\n' "$@"; }
wancfg server usb0 1.1.1.1 "$TMP/router-resolv.conf" > "$TMP/wan.toml"
mkdir -p "$TMP/w/run" "$TMP/w/state"
# systemd's service watchdog, faked: a datagram socket per daemon as $NOTIFY_SOCKET, 2 s timeout
for d in wand routerd; do socat -u UNIX-RECV:"$TMP/notify-$d" OPEN:"$TMP/notify-$d.log",creat,append & PIDS+=("$!"); done
sleep 0.3
RUNTIME_DIRECTORY=$TMP/w/run STATE_DIRECTORY=$TMP/w/state NOTIFY_SOCKET=$TMP/notify-wand WATCHDOG_USEC=2000000 "$B/wand" --config "$TMP/wan.toml" > "$TMP/wand.log" 2>&1 & PIDS+=("$!")

mkdir -p "$TMP/block" "$TMP/r/run" "$TMP/r/state"
printf '# test list\n0.0.0.0 blocked.test\n||tracker.test^\n' > "$TMP/block/test.txt"
cat > "$TMP/routerd.toml" <<EOF
lan_interface = "wlan0"
lan_address = "10.42.0.1/24"
domain = "lan"
router_name = "router"
[dhcp]
pool_start = "10.42.0.100"
pool_end = "10.42.0.199"
lease_seconds = 3600
[[lan]]
name = "guest"
[dns]
upstreams = ["10.55.0.1"]
[dns.blocking]
enabled = true
lists = ["$TMP/block/*.txt"]
deny = ["deny.test"]
[[dns.host]]
name = "server"
ip = "10.55.0.1"
EOF
"$B/routerd" --check-config "$TMP/routerd.toml" > "$TMP/check.txt" 2>&1 && pass "routerd --check-config" || fail "routerd --check-config: $(cat "$TMP/check.txt")"
RUNTIME_DIRECTORY=$TMP/r/run STATE_DIRECTORY=$TMP/r/state NOTIFY_SOCKET=$TMP/notify-routerd WATCHDOG_USEC=2000000 "$B/routerd" --config "$TMP/routerd.toml" > "$TMP/routerd.log" 2>&1 & RD_PID=$!; PIDS+=("$RD_PID")

waitfor 15 "router WAN lease via wand (10.55.0.x)" sh -c 'ip -4 addr show usb0 | grep -q "inet 10.55.0."'
waitfor 10 "router default route via usb0" sh -c 'ip -4 route show default | grep -q "dev usb0"'

# --- clients: wand as a plain DHCP client ------------------------------------------------------------
for c in lanc:lanc0:10.42.0.1 gstc:gstc0:10.43.0.1; do
  IFS=: read -r name ifc gw <<<"$c"
  wancfg "$name" "$ifc" "$gw" "$TMP/$name-resolv.conf" > "$TMP/$name.toml"
  mkdir -p "$TMP/$name/run" "$TMP/$name/state"
  eval "nsp=\$NS_$name"
  in_ns "$nsp" env RUNTIME_DIRECTORY="$TMP/$name/run" STATE_DIRECTORY="$TMP/$name/state" "$B/wand" --config "$TMP/$name.toml" > "$TMP/$name-wand.log" 2>&1 &
  PIDS+=("$!")
done
waitfor 15 "LAN client lease from routerd (10.42.0.1xx)"   in_ns "$NS_lanc" sh -c 'ip -4 addr show lanc0 | grep -q "inet 10.42.0.1[0-9][0-9]/24"'
waitfor 15 "guest client lease from routerd (10.43.0.1xx)" in_ns "$NS_gstc" sh -c 'ip -4 addr show gstc0 | grep -q "inet 10.43.0.1[0-9][0-9]/24"'
waitfor 10 "LAN client DNS server is the router"            grep -q "nameserver 10.42.0.1" "$TMP/lanc-resolv.conf"
waitfor 10 "guest client DNS server is the router"          grep -q "nameserver 10.43.0.1" "$TMP/gstc-resolv.conf"
LANIP=$(in_ns "$NS_lanc" ip -4 -o addr show lanc0 | awk '{print $4}' | cut -d/ -f1)
GSTIP=$(in_ns "$NS_gstc" ip -4 -o addr show gstc0 | awk '{print $4}' | cut -d/ -f1)
HOST=$(tr 'A-Z' 'a-z' < /etc/hostname)

# --- DNS ---------------------------------------------------------------------------------------------
expect "LAN: internet name forwarded upstream"   "NOERROR 203.0.113.80"  q "$NS_lanc" 10.42.0.1 example.test
expect "LAN: router.lan is the LAN address"      "NOERROR 10.42.0.1 "    q "$NS_lanc" 10.42.0.1 router.lan
expect "LAN: own DHCP name resolves (lan view)"  "NOERROR $LANIP"        q "$NS_lanc" 10.42.0.1 "$HOST.lan"
expect "guest: router.lan is the guest address"  "NOERROR 10.43.0.1 "    q "$NS_gstc" 10.43.0.1 router.lan
expect "LAN: server.lan is the upstream server"  "NOERROR 10.55.0.1 "    q "$NS_lanc" 10.42.0.1 server.lan
expect "guest: same name resolves to guest view" "NOERROR $GSTIP"        q "$NS_gstc" 10.43.0.1 "$HOST.lan"
out=$(q "$NS_gstc" 10.43.0.1 "$HOST.lan"); echo "$out" | grep -q "$LANIP" && fail "guest sees the LAN client's address [$out]" || pass "guest never sees LAN client addresses"
expect "blocking: listed domain's subdomain"     "NXDOMAIN"              q "$NS_lanc" 10.42.0.1 ads.blocked.test
expect "blocking: ||rule^ entry"                 "NXDOMAIN"              q "$NS_lanc" 10.42.0.1 x.tracker.test
expect "blocking: inline deny"                   "NXDOMAIN"              q "$NS_lanc" 10.42.0.1 deny.test
expect "blocking applies on guest too"           "NXDOMAIN"              q "$NS_gstc" 10.43.0.1 ads.blocked.test
expect "LAN: cached repeat is fast"              "NOERROR 203.0.113.80"  q "$NS_lanc" 10.42.0.1 example.test

# --- traffic -----------------------------------------------------------------------------------------
in_ns "$NS_lanc" bash -c "$(declare -f tcp); tcp 203.0.113.80 80" && pass "LAN client -> internet web (NAT)" || fail "LAN client -> internet web"
in_ns "$NS_gstc" bash -c "$(declare -f tcp); tcp 203.0.113.80 80" && pass "guest client -> internet web (NAT)" || fail "guest client -> internet web"
in_ns "$NS_gstc" bash -c "$(declare -f tcp); tcp $LANIP 9000" && fail "guest reached the LAN client" || pass "guest -> LAN client blocked"
in_ns "$NS_wan" ip route add 10.42.0.0/16 via "$(ip -4 -o addr show usb0 | awk '{print $4}' | cut -d/ -f1)" 2>/dev/null
in_ns "$NS_wan" bash -c "$(declare -f tcp); tcp $LANIP 9000" && fail "internet reached the LAN client" || pass "internet -> LAN client blocked"
sleep 0.3; grep -q -E '^10\.4[23]\.' "$TMP/web-peers" && fail "internet saw a private LAN address" || pass "internet sees only the router's WAN address"

# --- status file + performance ------------------------------------------------------------------------
waitfor 8 "routerd status.json lists both LANs' leases" sh -c "grep -q '\"lan\":\"lan\"' $TMP/r/run/status.json && grep -q '\"lan\":\"guest\"' $TMP/r/run/status.json"
waitfor 8 "status.json counts blocked queries" sh -c "grep -o '\"blocked\":[0-9]*' $TMP/r/run/status.json | grep -q -v '\"blocked\":0'"
echo "      $(in_ns "$NS_lanc" "$B/netbench" dns-cached 10.42.0.1 example.test 500 | head -1)"
echo "      routerd RSS: $(grep VmRSS /proc/$(pgrep -n -x routerd)/status | awk '{print $2, $3}')"
# --- service watchdog ---------------------------------------------------------------------------------
pings() { grep -o 'WATCHDOG=1' "$TMP/notify-$1.log" 2>/dev/null | wc -l; }
w0=$(pings wand); r0=$(pings routerd); sleep 4; w1=$(pings wand); r1=$(pings routerd)
[ $((w1 - w0)) -ge 3 ] && pass "wand pings the service watchdog (every 1 s: $((w1 - w0)) in 4 s)" || fail "wand watchdog pings: $((w1 - w0)) in 4 s"
[ $((r1 - r0)) -ge 3 ] && pass "routerd pings the service watchdog (every 1 s: $((r1 - r0)) in 4 s)" || fail "routerd watchdog pings: $((r1 - r0)) in 4 s"
grep -q "service watchdog: pinging systemd every 1 s" "$TMP/routerd.log" && pass "routerd logs its watchdog" || fail "routerd does not log its watchdog"
# a stopped (hung) routerd stops pinging; it answers again once resumed
kill -STOP "$RD_PID"; r2=$(pings routerd); sleep 3; r3=$(pings routerd); kill -CONT "$RD_PID"
[ "$r3" = "$r2" ] && pass "a hung routerd sends no pings (systemd would restart it)" || fail "a stopped routerd still pinged: $r2 -> $r3"
sleep 2; r4=$(pings routerd); [ "$r4" -gt "$r3" ] && pass "routerd pings again after it resumes" || fail "no pings after resume"
expect "routerd answers after the pause"        "NOERROR 10.42.0.1 "    q "$NS_lanc" 10.42.0.1 router.lan
echo "--- routerd log"; head -12 "$TMP/routerd.log"
echo "== $FAILS failure(s)"
exit "$FAILS"
