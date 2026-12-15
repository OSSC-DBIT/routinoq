#!/usr/bin/env bash
# ipv6-netns-test: IPv6 through the Rust router, end to end, against the real kernel, WITHOUT root:
# wand (RA + DHCPv6-PD on the WAN) + routerd (RAs, ULA, DNS, stateless DHCPv6 on the LANs) + rfw
# in a router namespace; an IPv6 upstream (netbench ipv6-upstream: RAs and a DHCPv6 server that
# delegates a /60) plus dnsmasq for IPv4 and DNS; a LAN and a guest client that configure
# themselves from routerd's RAs (kernel SLAAC). Throwaway user + network namespaces; the board's
# real network is untouched.
#
#   bash ipv6-netns-test.sh [BINDIR]      BINDIR holds wand, routerd, rfw, netbench (default ~/bin/sbx)
#
#   lanc --veth-- wlan0  2001:db8:100::1/64   ┐                    ┌ up1 2001:db8:ffff:1::1/64 (RA), 10.55.0.1
#   gstc --veth-- wlan0g 2001:db8:100:1::1/64 ├ router ── usb0 ─── ┤ DHCPv6-PD from 2001:db8:100::/48 (/60)
#                                              ┘ (wand,routerd,rfw)  └ "internet": 2001:db8:ffff::80 (web :80)
# Phases: PD (global /64s), then the upstream withdraws IPv6 (router lifetime 0, PD lifetimes 0):
# router lifetime 0 on the LANs and the ULA fallback; then RA-only upstream: no default router under
# default_router "auto" (ULA-only LAN), then "always" + rfw masq6 (NAT66).
# Each check prints PASS/FAIL; exit status = number of FAILs. On a FAIL, state is dumped at the end.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
B=${1:-$HOME/bin/sbx}
if [ -z "${IPV6_NETNS_INNER:-}" ]; then
  exec env IPV6_NETNS_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc --mount bash "$0" "$B"
fi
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
tcp6() { timeout 3 socat -u OPEN:/dev/null "TCP6:[$1]:$2,connect-timeout=2"; }
ra() { in_ns "$1" "$B/netbench" ra-listen "$2" --solicit --timeout "${3:-4000}" ${4:+--want-prefix "$4"}; }   # ra NS IFACE [MS] [TEXT]
q6() { in_ns "$1" "$B/netbench" dns-query "$2" "$3" "${4:-AAAA}"; }   # q6 NS SERVER NAME [TYPE]
gaddr() { in_ns "$1" ip -6 -o addr show dev "$2" scope global | awk '{print $4}' | cut -d/ -f1 | grep "^$3" | head -1; }
dump() {
  echo "--- state (some check failed)"
  for n in router up lanc gstc; do
    if [ "$n" = router ]; then pfx=(); else eval "p=\$NS_$n"; pfx=(nsenter --target "$p" --net); fi
    echo "## $n: ip -6 addr";  "${pfx[@]}" ip -6 addr | grep -E "inet6|^[0-9]"
    echo "## $n: ip -6 route"; "${pfx[@]}" ip -6 route show table all | grep -v -E "^(local|multicast|ff00)"
  done
  echo "## nft counters (non-zero)"; nft list table inet rustino 2>/dev/null | grep -E "counter packets [1-9]" | head -40
  echo "## PD-phase snapshot (non-zero counters, neighbours)"; grep -E "counter packets [1-9]|^## |^[0-9a-f:]+ dev|^default|FAILED|INCOMPLETE" "$TMP/diag-pd.txt" 2>/dev/null | head -80
  echo "## wand state (before stop)";      cat "$TMP/wand-state.final" 2>/dev/null | head -80
  echo "## routerd status (before stop)";  cat "$TMP/routerd-status.final" 2>/dev/null
  for f in wand routerd up; do echo "## $f log"; tail -40 "$TMP/$f.log"; done
}

# --- topology ---------------------------------------------------------------------------------------
ip link set lo up
sysctl -q -w net.ipv4.ping_group_range="0 0"
peer up; peer lanc; peer gstc
ip link add usb0 type veth peer name up1;     ip link set up1 netns "$NS_up"
ip link add wlan0 type veth peer name lanc0;  ip link set lanc0 netns "$NS_lanc"
ip link add wlan0g type veth peer name gstc0; ip link set gstc0 netns "$NS_gstc"
ip addr add 10.42.0.1/24 dev wlan0; ip addr add 10.43.0.1/24 dev wlan0g
for n in "$NS_lanc" "$NS_gstc"; do
  in_ns "$n" sh -c 'ip link set lo up; sysctl -q -w net.ipv4.ping_group_range="0 0"
    sysctl -q -w net.ipv6.conf.default.accept_ra=1 net.ipv6.conf.default.autoconf=1 net.ipv6.conf.default.forwarding=0'
done
in_ns "$NS_lanc" ip link set lanc0 up; in_ns "$NS_gstc" ip link set gstc0 up
in_ns "$NS_up" sh -c 'ip link set lo up; ip link set up1 up
  ip addr add 10.55.0.1/24 dev up1; ip addr add 1.1.1.1/32 dev lo; ip addr add 203.0.113.80/32 dev lo
  ip -6 addr add 2001:db8:ffff:1::1/64 dev up1 nodad; ip -6 addr add 2001:db8:ffff::80/128 dev lo
  sysctl -q -w net.ipv6.conf.all.forwarding=1'
in_ns "$NS_up" dnsmasq --no-daemon --user=root --interface=up1 --bind-interfaces --no-resolv --no-hosts \
  --address=/example.test/203.0.113.80 --address=/example.test/2001:db8:ffff::80 \
  --dhcp-range=10.55.0.10,10.55.0.50,2m --dhcp-option=6,10.55.0.1 --dhcp-leasefile="$TMP/up.leases" \
  --pid-file="$TMP/up-dnsmasq.pid" --log-facility="$TMP/up-dnsmasq.log" & PIDS+=("$!")
echo up > "$TMP/up.ctl"
in_ns "$NS_up" "$B/netbench" ipv6-upstream up1 --prefix 2001:db8:ffff:1::/64 --pd 2001:db8:100::/48 --pd-len 60 \
  --dns 2001:db8:ffff:1::1 --t1 5 --t2 8 --preferred 40 --valid 60 --router-lifetime 600 --ra-interval 300 \
  --route --control "$TMP/up.ctl" > "$TMP/up.log" 2>&1 & PIDS+=("$!")
in_ns "$NS_up" socat -u "TCP6-LISTEN:80,bind=[2001:db8:ffff::80],reuseaddr,fork" SYSTEM:"echo \$SOCAT_PEERADDR >> $TMP/web6-peers" & PIDS+=("$!")
in_ns "$NS_lanc" socat -u TCP6-LISTEN:9000,reuseaddr,fork OPEN:/dev/null & PIDS+=("$!")

# --- router: firewall + sysctls, then wand and routerd ------------------------------------------------
sysctl -q -w net.ipv4.ip_forward=1 net.ipv6.conf.all.forwarding=1
# The shipped firewall config (rfw example), not the board's /etc/rustino/firewall.toml: the IPv6
# guest rules and anti-spoofing subnets are part of the example (the deployed file needs them added).
"$B/rfw" example > "$TMP/fw.toml"
"$B/rfw" --config "$TMP/fw.toml" sysctl > "$TMP/rfw-sysctl.txt" 2>&1 || echo "note: rfw sysctl reported errors (some sysctls are not per-namespace)"
[ "$(cat /proc/sys/net/ipv6/conf/all/forwarding)" = 1 ] && pass "IPv6 forwarding on" || fail "IPv6 forwarding is off"
"$B/rfw" --config "$TMP/fw.toml" show > "$TMP/rules.nft" && nft -f "$TMP/rules.nft" && pass "rfw rules loaded (shipped config, ipv6 = true)" || fail "rfw rules did not load"
ip link set usb0 up; ip link set wlan0 up; ip link set wlan0g up

mkdir -p "$TMP/w/run" "$TMP/w/state" "$TMP/r/run" "$TMP/r/state"
cat > "$TMP/wan.toml" <<EOF
[[wan]]
name = "server"
interface = "usb0"
method = "dhcp"
metric = 100
[failover]
probes = ["1.1.1.1"]
interval_s = 2
[time]
enabled = false
[dns]
resolv_conf = "$TMP/router-resolv.conf"
[ipv6]
enabled = true
prefix_hint = 60
EOF
"$B/wand" --check-config "$TMP/wan.toml" > "$TMP/wcheck.txt" 2>&1 && pass "wand --check-config: $(cat "$TMP/wcheck.txt")" || fail "wand --check-config: $(cat "$TMP/wcheck.txt")"
RUNTIME_DIRECTORY=$TMP/w/run STATE_DIRECTORY=$TMP/w/state "$B/wand" --config "$TMP/wan.toml" > "$TMP/wand.log" 2>&1 & PIDS+=("$!")
WAND_PID=$!
cat > "$TMP/routerd.toml" <<EOF
lan_interface = "wlan0"
lan_address = "10.42.0.1/24"
[dhcp]
pool_start = "10.42.0.100"
pool_end = "10.42.0.199"
[[lan]]
name = "guest"
[dns]
upstreams = ["10.55.0.1"]
[ipv6]
wand_state = "$TMP/w/run/state.json"
ra_interval_s = 10
EOF
"$B/routerd" --check-config "$TMP/routerd.toml" > "$TMP/rcheck.txt" 2>&1 && pass "routerd --check-config" || fail "routerd --check-config: $(cat "$TMP/rcheck.txt")"
RUNTIME_DIRECTORY=$TMP/r/run STATE_DIRECTORY=$TMP/r/state "$B/routerd" --config "$TMP/routerd.toml" > "$TMP/routerd.log" 2>&1 & PIDS+=("$!")
ROUTERD_PID=$!

# --- WAN: RA, SLAAC, the default route, DHCPv6-PD -----------------------------------------------------
waitfor 15 "wand: accept_ra = 2 on usb0" sh -c '[ "$(cat /proc/sys/net/ipv6/conf/usb0/accept_ra)" = 2 ]'
waitfor 15 "WAN SLAAC address in 2001:db8:ffff:1::/64" sh -c 'ip -6 addr show usb0 scope global | grep -q "inet6 2001:db8:ffff:1:"'
waitfor 15 "kernel RA default route on usb0 (backup metric 100)" sh -c 'ip -6 route show default | grep "dev usb0" | grep -q "metric 100"'
waitfor 15 "wand's default route at the active metric (proto ra metric 10)" sh -c 'ip -6 route show default | grep "dev usb0" | grep -q "metric 10 "'
waitfor 20 "DHCPv6-PD: wand holds 2001:db8:100::/60" grep -q '"prefix": "2001:db8:100::/60"' "$TMP/w/run/state.json"
grep -q "Request from" "$TMP/up.log" && pass "4-message exchange (Solicit, Advertise, Request, Reply)" || fail "no DHCPv6 Request seen upstream"
waitfor 5 "unreachable route for the delegated prefix (RFC 7084 WPD-5)" sh -c 'ip -6 route show type unreachable | grep -q "2001:db8:100::/60"'
waitfor 10 "resolv.conf: IPv4 DNS first, then the DHCPv6 DNS server" sh -c "grep -A1 'nameserver 10.55.0.1' $TMP/router-resolv.conf | grep -q 'nameserver 2001:db8:ffff:1::1'"
waitfor 15 "wand renews at T1 (5 s)" grep -q "Renew from" "$TMP/up.log"

# --- LANs: routerd's addresses, RAs, SLAAC -------------------------------------------------------------
waitfor 15 "routerd: 2001:db8:100::1/64 on wlan0 (subnet 0)" sh -c 'ip -6 addr show wlan0 | grep -q "inet6 2001:db8:100::1/64"'
waitfor 10 "routerd: 2001:db8:100:1::1/64 on wlan0g (subnet 1)" sh -c 'ip -6 addr show wlan0g | grep -q "inet6 2001:db8:100:1::1/64"'
expect "LAN RA: delegated /64, default router, RDNSS, DNSSL, MTU" "router_lifetime=30 M=0 O=0 mtu=1500 prefix=2001:db8:100::/64,pref=[1-9][0-9]*,valid=[1-9][0-9]* .*rdnss=2001:db8:100::1,life=20 dnssl=lan" ra "$NS_lanc" lanc0
waitfor 15 "LAN client SLAAC address in 2001:db8:100::/64" bash -c "$(declare -f in_ns gaddr); [ -n \"\$(gaddr $NS_lanc lanc0 2001:db8:100:0:)\" ]"
waitfor 15 "guest client SLAAC address in 2001:db8:100:1::/64" bash -c "$(declare -f in_ns gaddr); [ -n \"\$(gaddr $NS_gstc gstc0 2001:db8:100:1:)\" ]"
waitfor 10 "LAN client default route via the router" sh -c "nsenter --target $NS_lanc --net ip -6 route show default | grep -q 'via fe80'"
LAN6=$(gaddr "$NS_lanc" lanc0 2001:db8:100:0:)

# --- traffic and DNS ---------------------------------------------------------------------------------
in_ns "$NS_lanc" ping -6 -c1 -W2 2001:db8:ffff::80 >/dev/null 2>&1 && pass "LAN client -> internet ping6" || fail "LAN client -> internet ping6"
in_ns "$NS_lanc" bash -c "$(declare -f tcp6); tcp6 2001:db8:ffff::80 80" && pass "LAN client -> internet TCP over IPv6" || fail "LAN client -> internet TCP over IPv6"
in_ns "$NS_gstc" bash -c "$(declare -f tcp6); tcp6 2001:db8:ffff::80 80" && pass "guest client -> internet TCP over IPv6" || fail "guest client -> internet TCP over IPv6"
sleep 0.3; grep -q -E "2001:0?db8:0?100:0{1,4}:" "$TMP/web6-peers" && pass "the internet sees the LAN client's own address (no NAT66)" || fail "web peers: $(cat "$TMP/web6-peers" 2>/dev/null)"
in_ns "$NS_gstc" ping -6 -c1 -W2 2001:db8:100:1::1 >/dev/null 2>&1 && pass "guest -> router ping6 (its global address)" || fail "guest -> router ping6 (its global address)"
GW_G=$(ip -6 -o addr show dev wlan0g scope link | awk '{print $4}' | cut -d/ -f1)
in_ns "$NS_gstc" ping -6 -c1 -W2 "$GW_G%gstc0" >/dev/null 2>&1 && pass "guest -> router ping6 (link-local)" || fail "guest -> router ping6 (link-local $GW_G)"
{ echo "## nft (PD phase)"; nft list table inet rustino; echo "## router neigh"; ip -6 neigh; echo "## gstc neigh"; in_ns "$NS_gstc" ip -6 neigh; echo "## gstc route"; in_ns "$NS_gstc" ip -6 route; } > "$TMP/diag-pd.txt" 2>&1
in_ns "$NS_gstc" bash -c "$(declare -f tcp6); tcp6 $LAN6 9000" && fail "guest reached the LAN client over IPv6" || pass "guest -> LAN client over IPv6 blocked"
in_ns "$NS_up" bash -c "$(declare -f tcp6); tcp6 $LAN6 9000" && fail "internet reached the LAN client over IPv6" || pass "internet -> LAN client over IPv6 blocked"
expect "LAN: router.lan AAAA via the RDNSS address"   "NOERROR 2001:db8:100::1 "   q6 "$NS_lanc" 2001:db8:100::1 router.lan
expect "guest: router.lan AAAA is the guest address"  "NOERROR 2001:db8:100:1::1 " q6 "$NS_gstc" 2001:db8:100:1::1 router.lan
expect "DNS over IPv6 forwards upstream (A)"          "NOERROR 203.0.113.80"       q6 "$NS_lanc" 2001:db8:100::1 example.test A
expect "stateless DHCPv6 (lan): DNS and domain"       "dns=2001:db8:100::1 domains=lan" in_ns "$NS_lanc" "$B/netbench" dhcp6-info lanc0
expect "stateless DHCPv6 (guest, through rfw)"        "dns=2001:db8:100:1::1"      in_ns "$NS_gstc" "$B/netbench" dhcp6-info gstc0
waitfor 8 "routerd status.json: per-LAN prefixes and the delegated prefix" sh -c "grep -q '\"delegated\":\"2001:db8:100::/60\"' $TMP/r/run/status.json && grep -q '\"source\":\"delegated\"' $TMP/r/run/status.json"
grep -q '"uplink": "server"' "$TMP/w/run/state.json" && pass "wand state.json: IPv6 uplink server" || fail "wand state.json has no IPv6 uplink"

# --- the upstream withdraws IPv6: router lifetime 0 on the LANs, ULA fallback ------------------------
ULA48=$(cat "$TMP/r/state/ula-prefix" 2>/dev/null); ULA=${ULA48%::/48}
[ -n "$ULA" ] && pass "routerd generated a ULA /48 ($ULA48)" || fail "no ULA prefix file"
echo withdraw > "$TMP/up.ctl"
waitfor 10 "upstream RA with router lifetime 0 removes the WAN default routes" sh -c '! ip -6 route show default | grep -q "dev usb0"'
waitfor 15 "LAN RA says 'not a default router' (router lifetime 0)" bash -c "$(declare -f in_ns ra); B=$B; ra $NS_lanc lanc0 3000 'router_lifetime=0 '"
waitfor 25 "PD withdrawn (Renew answered with lifetime 0): wand drops it" sh -c "! grep -q '2001:db8:100::/60' $TMP/w/run/state.json"
waitfor 15 "LAN falls back to the ULA ($ULA::/64)" bash -c "$(declare -f in_ns ra); B=$B; ra $NS_lanc lanc0 3000 'prefix=$ULA::/64,pref=2700'"
expect "old delegated prefix advertised as deprecated (preferred 0)" "prefix=2001:db8:100::/64,pref=0," ra "$NS_lanc" lanc0
waitfor 15 "LAN client gets a ULA address" bash -c "$(declare -f in_ns gaddr); [ -n \"\$(gaddr $NS_lanc lanc0 $ULA:)\" ]"
waitfor 15 "guest falls back to its ULA /64 ($ULA:1::/64)" bash -c "$(declare -f in_ns ra); B=$B; ra $NS_gstc gstc0 3000 'prefix=$ULA:1::/64,pref=2700'"
expect "router.lan AAAA over the ULA" "NOERROR $ULA::1 " q6 "$NS_lanc" "$ULA::1" router.lan
waitfor 10 "unreachable route removed with the prefix" sh -c '! ip -6 route show type unreachable | grep -q "2001:db8:100::/60"'

# --- RA-only upstream (no PD): ULA prefix only. default_router = "auto" must NOT advertise a default
# router (a ULA-only LAN has no route out without NAT66; seen behind macOS Internet Sharing); with
# default_router = "always" + rfw masq6 (NAT66) it does, and the ULA source reaches the internet.
echo ra-only > "$TMP/up.ctl"
waitfor 15 "RA-only: the WAN default route is back" sh -c 'ip -6 route show default | grep "dev usb0" | grep -q "metric 10 "'
waitfor 15 "RA-only, default_router auto: LAN RA is NOT a default router (ULA-only LAN)" bash -c "$(declare -f in_ns ra); B=$B; ra $NS_lanc lanc0 3000 'router_lifetime=0 '"
expect "RA-only: no delegated prefix is current" "prefix=$ULA::/64,pref=2700" ra "$NS_lanc" lanc0
waitfor 70 "the deprecated delegated address leaves the LAN client" bash -c "$(declare -f in_ns gaddr); [ -z \"\$(gaddr $NS_lanc lanc0 2001:db8:100:0:)\" ]"
in_ns "$NS_lanc" ping -6 -c1 -W2 2001:db8:ffff::80 >/dev/null 2>&1 && fail "ULA source reached the internet without NAT66" || pass "without masq6 a ULA source does not reach the internet"
# switch routerd to default_router = "always" (restart with the changed config)
kill -TERM "$ROUTERD_PID"; wait "$ROUTERD_PID" 2>/dev/null
sed 's/^\[ipv6\]$/[ipv6]\ndefault_router = "always"/' "$TMP/routerd.toml" > "$TMP/routerd-always.toml"
"$B/routerd" --check-config "$TMP/routerd-always.toml" >/dev/null 2>&1 && pass "routerd config with default_router = \"always\"" || fail "routerd always config"
RUNTIME_DIRECTORY=$TMP/r/run STATE_DIRECTORY=$TMP/r/state "$B/routerd" --config "$TMP/routerd-always.toml" > "$TMP/routerd2.log" 2>&1 & PIDS+=("$!")
ROUTERD_PID=$!
waitfor 15 "RA-only, default_router always: LAN RA is a default router with the ULA prefix" bash -c "$(declare -f in_ns ra); B=$B; ra $NS_lanc lanc0 3000 'router_lifetime=30 '"
sed 's/^# masq6 = true/masq6 = true/' "$TMP/fw.toml" > "$TMP/fw6.toml"
"$B/rfw" --config "$TMP/fw6.toml" show > "$TMP/rules6.nft" && nft -f "$TMP/rules6.nft" && pass "rfw with masq6 = true loaded" || fail "rfw masq6 ruleset did not load"
waitfor 6 "NAT66 (masq6): the LAN client's ULA source reaches the internet" in_ns "$NS_lanc" ping -6 -c1 -W1 2001:db8:ffff::80
in_ns "$NS_lanc" bash -c "$(declare -f tcp6); tcp6 2001:db8:ffff::80 80" >/dev/null 2>&1; sleep 0.3
tail -1 "$TMP/web6-peers" | grep -q -E "2001:0?db8:ffff:0{0,3}1:" && pass "NAT66: the internet sees the router's WAN address" || fail "NAT66 peer: $(tail -1 "$TMP/web6-peers" 2>/dev/null)"

# --- stop: routerd's final RA says "not a default router" ---------------------------------------------
cp "$TMP/w/run/state.json" "$TMP/wand-state.final" 2>/dev/null; cp "$TMP/r/run/status.json" "$TMP/routerd-status.final" 2>/dev/null
echo "      routerd RSS: $(grep VmRSS /proc/$ROUTERD_PID/status 2>/dev/null | awk '{print $2, $3}')"
in_ns "$NS_lanc" "$B/netbench" ra-listen lanc0 --timeout 5000 --want-prefix "router_lifetime=0 " > "$TMP/final-ra.txt" 2>&1 &
sleep 0.5; kill -TERM "$ROUTERD_PID"; wait $! 2>/dev/null
grep -q "router_lifetime=0" "$TMP/final-ra.txt" && pass "routerd's final RA at stop: router lifetime 0" || fail "no final RA: $(cat "$TMP/final-ra.txt")"
echo "      wand RSS: $(grep VmRSS /proc/$WAND_PID/status 2>/dev/null | awk '{print $2, $3}')"
kill -TERM "$WAND_PID" 2>/dev/null; sleep 1
echo "--- wand log";    head -20 "$TMP/wand.log"
echo "--- routerd log"; head -20 "$TMP/routerd.log"
[ "$FAILS" -gt 0 ] && dump
echo "== $FAILS failure(s)"
exit "$FAILS"
