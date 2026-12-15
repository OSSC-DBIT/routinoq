#!/usr/bin/env bash
# routerd-profiles-netns-test: routerd's per-client DNS profiles (parental content filter) and static
# routes against the real kernel, WITHOUT root, in throwaway user + network + pid namespaces (the
# board's real network is never touched).
#
#   bash routerd-profiles-netns-test.sh [ROUTERD] [NETBENCH]
#        (defaults ~/bin/tplink/routerd/routerd and netbench, a build with dns-query A/AAAA; needs python3)
#
#   client A 10.42.0.100 fd12:3456:789a::a  mac 02:aa:00:00:00:0a ┐
#                                                                  ├ bridge wlan0 10.42.0.1 (routerd)
#   client B 10.42.0.101 fd12:3456:789a::b  mac 02:aa:00:00:00:0b ┘   upstream: fake DNS 127.0.0.1:5353
#   B also holds 192.168.50.1 (the network behind it: routerd's static route 192.168.50.0/24 via B)
#
# Profile "kids" = client A: block blocked.test, category "adult" (a list file made here), allow
# allowed.test (which the global list blocks), SafeSearch. Each check prints PASS/FAIL; exit = FAILs.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
RD=${1:-$HOME/bin/tplink/routerd/routerd}
NB=${2:-$HOME/bin/tplink/routerd/netbench}
HERE=$(cd "$(dirname "$0")" && pwd)
if [ -z "${RD_PROF_INNER:-}" ]; then
  exec env RD_PROF_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc --mount bash "$0" "$RD" "$NB"
fi
mount -t sysfs sysfs /sys
TMP=$(mktemp -d); PIDS=()
cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; sleep 0.3; rm -rf "$TMP"; }
trap cleanup EXIT
FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
expect() { # expect "description" "regex" command...: run once, match its output
  local d=$1 re=$2; shift 2; local out; out=$("$@" 2>&1)
  if echo "$out" | grep -q -E "$re"; then pass "$d  [$out]"; else fail "$d  [$out]"; fi; }
within() { # within SECONDS "description" "regex" command...: retry until the output matches
  local t=$1 d=$2 re=$3; shift 3; local i out
  for i in $(seq $((t * 4))); do out=$("$@" 2>&1); echo "$out" | grep -q -E "$re" && { pass "$d  [$out] (try $i)"; return 0; }; sleep 0.25; done
  fail "$d  [$out]"; return 1; }
waitfor() { local t=$1 d=$2; shift 2; local i
  for i in $(seq $((t * 4))); do "$@" >/dev/null 2>&1 && { pass "$d (after $((i * 250)) ms)"; return 0; }; sleep 0.25; done
  fail "$d (not within ${t}s)"; return 1; }
peer() { unshare --net sleep 100000 & local p=$!; PIDS+=("$p"); sleep 0.2; eval "NS_$1=$p"; }
in_ns() { local p=$1; shift; nsenter --target "$p" --net "$@"; }
q() { in_ns "$1" "$NB" dns-query "$2" "$3" "${4:-A}"; }   # q NS SERVER NAME [TYPE]

# --- topology ---------------------------------------------------------------------------------------
ip link set lo up
sysctl -q -w net.ipv4.ip_forward=1
peer a; peer b
ip link add wlan0 type bridge; ip link set wlan0 up
ip addr add 10.42.0.1/24 dev wlan0
for c in a b; do
  ip link add "r$c" type veth peer name "${c}0"; ip link set "${c}0" netns "$(eval echo \$NS_$c)"
  ip link set "r$c" master wlan0; ip link set "r$c" up
done
setup() { # setup NS IFACE MAC V4 V6
  in_ns "$1" sh -c "ip link set lo up; ip link set $2 address $3; ip link set $2 up; ip addr add $4/24 dev $2; \
    ip -6 addr add $5/64 dev $2 nodad; ip route add default via 10.42.0.1"; }
setup "$NS_a" a0 02:aa:00:00:00:0a 10.42.0.100 fd12:3456:789a::a
setup "$NS_b" b0 02:aa:00:00:00:0b 10.42.0.101 fd12:3456:789a::b
in_ns "$NS_b" sh -c 'sysctl -q -w net.ipv4.ip_forward=1; ip addr add 192.168.50.1/32 dev lo'

# --- upstream and routerd ---------------------------------------------------------------------------
python3 -I "$HERE/routerd-fakedns.py" 127.0.0.1 5353 > "$TMP/fakedns.log" 2>&1 & PIDS+=("$!")
waitfor 10 "fake upstream DNS on 127.0.0.1:5353" sh -c "'$NB' dns-query 127.0.0.1:5353 up.test | grep -q NOERROR"
mkdir -p "$TMP/cats" "$TMP/r/run" "$TMP/r/state"
printf '# test category\n0.0.0.0 adult.test\n' > "$TMP/cats/adult.txt"
cat > "$TMP/routerd.toml" <<EOF
lan_interface = "wlan0"
lan_address = "10.42.0.1/24"
[dhcp]
pool_start = "10.42.0.150"
pool_end = "10.42.0.199"
# client A has a fixed address, also reserved for its MAC: routerd knows it from here
[[dhcp.static]]
mac = "02:aa:00:00:00:0a"
ip = "10.42.0.100"
name = "kid"
[dns]
upstreams = ["127.0.0.1:5353"]
category_dir = "$TMP/cats"
[dns.blocking]
enabled = true
lists = []
deny = ["allowed.test", "global.test"]
[[dns.profile]]
name = "kids"
macs = ["02:aa:00:00:00:0a"]
categories = ["adult", "gambling"]
block = ["blocked.test"]
allow = ["allowed.test"]
safesearch = true
[[route]]
dest = "192.168.50.0/24"
gateway = "10.42.0.101"
[[route]]
dest = "fd99:1::/64"
gateway = "fd12:3456:789a::b"
metric = 50
[ipv6]
ula_prefix = "fd12:3456:789a::/48"
wand_state = "$TMP/no-wand.json"
EOF
"$RD" --check-config "$TMP/routerd.toml" > "$TMP/check.txt" 2>&1 && pass "routerd --check-config  [$(head -c 300 "$TMP/check.txt")]" || fail "routerd --check-config: $(cat "$TMP/check.txt")"
RUNTIME_DIRECTORY=$TMP/r/run STATE_DIRECTORY=$TMP/r/state "$RD" --config "$TMP/routerd.toml" > "$TMP/routerd.log" 2>&1 & PIDS+=("$!")
waitfor 10 "routerd answers on 10.42.0.1" sh -c "'$NB' dns-query 10.42.0.1 router.lan | grep -q NOERROR"
waitfor 10 "routerd's IPv6 address fd12:3456:789a::1 on wlan0" sh -c 'ip -6 addr show wlan0 | grep -q "fd12:3456:789a::1/64"'

# --- per-client filtering, IPv4 --------------------------------------------------------------------
expect "A: the profile's own block (blocked.test)"         "NXDOMAIN"            q "$NS_a" 10.42.0.1 blocked.test
expect "B: blocked.test resolves normally"                  "NOERROR 203.0.113.80" q "$NS_b" 10.42.0.1 blocked.test
expect "A: category adult (x.adult.test)"                   "NXDOMAIN"            q "$NS_a" 10.42.0.1 x.adult.test
expect "B: x.adult.test resolves normally"                  "NOERROR 203.0.113.80" q "$NS_b" 10.42.0.1 x.adult.test
expect "A: the profile's allow wins over the global list"  "NOERROR 203.0.113.80" q "$NS_a" 10.42.0.1 allowed.test
expect "B: allowed.test is blocked by the global list"     "NXDOMAIN"            q "$NS_b" 10.42.0.1 allowed.test
expect "A: the global list still applies (global.test)"    "NXDOMAIN"            q "$NS_a" 10.42.0.1 global.test
expect "A: SafeSearch (www.google.com -> forcesafesearch)" "NOERROR 216.239.38.120" q "$NS_a" 10.42.0.1 www.google.com
expect "A: SafeSearch YouTube (restrict.youtube.com)"      "NOERROR 216.239.38.120" q "$NS_a" 10.42.0.1 www.youtube.com
expect "B: www.google.com is not rewritten"                 "NOERROR 203.0.113.80" q "$NS_b" 10.42.0.1 www.google.com
expect "A again: the cached answer B got is not reused"    "NOERROR 216.239.38.120" q "$NS_a" 10.42.0.1 www.google.com
expect "B again: the SafeSearch answer A got is not reused" "NOERROR 203.0.113.80" q "$NS_b" 10.42.0.1 www.google.com
expect "A: an ordinary name"                                 "NOERROR 203.0.113.80" q "$NS_a" 10.42.0.1 example.test

# --- per-client filtering, IPv6 (phones ask over IPv6: it must not bypass the profile) ------------
within 5 "A over IPv6: blocked.test blocked"     "NXDOMAIN"             q "$NS_a" fd12:3456:789a::1 blocked.test
within 5 "B over IPv6: blocked.test resolves"    "NOERROR 203.0.113.80" q "$NS_b" fd12:3456:789a::1 blocked.test
expect   "A over IPv6: AAAA SafeSearch"          "NOERROR 2001:4860:4802:32::78" q "$NS_a" fd12:3456:789a::1 www.google.com AAAA
# a new privacy address the kernel has no neighbour entry for: never answered unfiltered
in_ns "$NS_a" sh -c 'ip -6 addr del fd12:3456:789a::a/64 dev a0; ip -6 addr add fd12:3456:789a::aa/64 dev a0 nodad'
expect   "A from a new IPv6 address, first query: refused, not unfiltered" "SERVFAIL|NXDOMAIN" q "$NS_a" fd12:3456:789a::1 blocked.test
within 5 "A from the new IPv6 address: identified and blocked" "NXDOMAIN" q "$NS_a" fd12:3456:789a::1 blocked.test

# --- status file -------------------------------------------------------------------------------------
waitfor 8 "status.json: profile kids with blocked queries" sh -c "grep -q -E '\"profiles\":\[\{\"name\":\"kids\"[^}]*\"blocked\":[1-9]' $TMP/r/run/status.json"
expect "status.json: category adult loaded, gambling missing" '"name":"adult","domains":1,"loaded":true.*"name":"gambling","domains":0,"loaded":false' cat "$TMP/r/run/status.json"
echo "      $(grep -o '"profiles":\[[^]]*\]' "$TMP/r/run/status.json" | head -c 400)"

# --- static routes ------------------------------------------------------------------------------------
waitfor 6 "IPv4 static route 192.168.50.0/24 via B, routerd's protocol (82)" sh -c 'ip -4 route show 192.168.50.0/24 | grep -q "via 10.42.0.101 dev wlan0 proto 82 metric 100"'
waitfor 6 "IPv6 static route fd99:1::/64 via B" sh -c 'ip -6 route show fd99:1::/64 | grep -q "via fd12:3456:789a::b dev wlan0 proto 82 metric 50"'
expect "A reaches the network behind B through the route" "1 received" in_ns "$NS_a" ping -c1 -W2 192.168.50.1
echo "      $(ip -4 route show proto 82 | tr '\n' ';')"
ip addr flush dev wlan0 scope global; sleep 0.2
ip -4 route show 192.168.50.0/24 | grep -q via && fail "kernel kept the route without the address" || pass "address flushed: the kernel dropped the route"
ip addr add 10.42.0.1/24 dev wlan0
waitfor 8 "routerd re-added the IPv4 route after the address came back" sh -c 'ip -4 route show 192.168.50.0/24 | grep -q "via 10.42.0.101 dev wlan0 proto 82"'
waitfor 8 "status.json: routes installed" sh -c "grep -q '\"dest\":\"192.168.50.0/24\",\"gateway\":\"10.42.0.101\",\"interface\":\"wlan0\",\"metric\":100,\"state\":\"installed\"' $TMP/r/run/status.json"
# someone else's route is never touched; a removed [[route]] goes away on SIGHUP
ip route add 192.168.70.0/24 via 10.42.0.101 dev wlan0 proto static
sed -i '/^\[\[route\]\]$/,/^metric = 50$/d' "$TMP/routerd.toml"
kill -HUP "$(pgrep -n -x routerd)"
waitfor 8 "SIGHUP: routerd removed its routes that are no longer configured" sh -c '! ip route show proto 82 | grep -q 192.168.50.0'
ip -4 route show 192.168.70.0/24 | grep -q "proto static" && pass "a route of another owner stays" || fail "routerd removed a route it does not own"

echo "--- routerd log"; grep -v -E "^<7>|debug" "$TMP/routerd.log" | head -20
echo "== $FAILS failure(s)"
exit "$FAILS"
