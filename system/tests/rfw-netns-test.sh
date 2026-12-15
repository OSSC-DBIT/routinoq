#!/usr/bin/env bash
# rfw-netns-test: functional test of the rfw firewall against the real kernel, WITHOUT root and without
# touching the board's real network: everything runs in throwaway user + network namespaces.
#
#   bash rfw-netns-test.sh [RFW_BINARY] [FIREWALL_TOML]
#
# Topology (all inside namespaces):
#   lanc 10.42.0.105 --(veth)-- wlan0  10.42.0.1 ┐
#   gstc 10.43.0.150 --(veth)-- wlan0g 10.43.0.1 ├ router (rfw rules loaded here)
#   wan  10.55.0.1   --(veth)-- usb0   10.55.0.23┘   "internet" host 203.0.113.1 lives in wan
# Services are faked with socat listeners. Each check prints PASS/FAIL; exit status = number of FAILs.
set -uo pipefail

export PATH="/usr/sbin:/sbin:$PATH"   # nft, sysctl live in sbin; plain users do not have it in PATH
RFW=${1:-$HOME/bin/rfw/rfw}
CFG=${2:-}
if [ -z "${RFW_NETNS_INNER:-}" ]; then
  # Re-run ourselves as "root" inside a new user + network namespace: this namespace is the router.
  exec env RFW_NETNS_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc bash "$0" "$RFW" "$CFG"
fi

TMP=$(mktemp -d)
PIDS=()
cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; rm -rf "$TMP"; }
trap cleanup EXIT
FAILS=0
check() { # check "description" expected(0=reach,1=blocked) command...
  local d=$1 want=$2; shift 2
  if "$@" >/dev/null 2>&1; then got=0; else got=1; fi
  if [ "$got" = "$want" ]; then echo "PASS  $d"; else echo "FAIL  $d"; FAILS=$((FAILS + 1)); fi
}
peer() { # peer NAME: a child network namespace, kept alive by a sleeping process
  unshare --net sleep 100000 & local p=$!; PIDS+=("$p"); sleep 0.2; eval "NS_$1=$p"
}
in_ns() { local p=$1; shift; nsenter --target "$p" --net "$@"; }
tcp() { timeout 3 socat -u OPEN:/dev/null "TCP:$1:$2,connect-timeout=2"; }
listen() { # listen NS_PID ADDR PORT: a TCP service that accepts and logs the peer address
  in_ns "$1" socat -u "TCP-LISTEN:$3,bind=$2,reuseaddr,fork" SYSTEM:"echo \$SOCAT_PEERADDR >> $TMP/peers-$3" &
  PIDS+=("$!")
}
router_listen() { socat -u "TCP-LISTEN:$2,bind=$1,reuseaddr,fork" OPEN:/dev/null & PIDS+=("$!"); }

# --- topology -------------------------------------------------------------------------------------
ip link set lo up
peer lanc; peer gstc; peer wan
ip link add wlan0 type veth peer name lanc0;  ip link set lanc0 netns "$NS_lanc"
ip link add wlan0g type veth peer name gstc0; ip link set gstc0 netns "$NS_gstc"
ip link add usb0 type veth peer name wan0;    ip link set wan0 netns "$NS_wan"
ip addr add 10.42.0.1/24 dev wlan0;  ip link set wlan0 up
ip addr add 10.43.0.1/24 dev wlan0g; ip link set wlan0g up
ip addr add 10.55.0.23/24 dev usb0;  ip link set usb0 up
ip route add default via 10.55.0.1 dev usb0
in_ns "$NS_lanc" sh -c 'ip link set lo up; ip addr add 10.42.0.105/24 dev lanc0; ip link set lanc0 up; ip route add default via 10.42.0.1'
in_ns "$NS_gstc" sh -c 'ip link set lo up; ip addr add 10.43.0.150/24 dev gstc0; ip link set gstc0 up; ip route add default via 10.43.0.1'
in_ns "$NS_wan" sh -c 'ip link set lo up; ip addr add 10.55.0.1/24 dev wan0; ip link set wan0 up; ip addr add 203.0.113.1/32 dev lo; ip route add 10.42.0.0/15 via 10.55.0.23'

# fake services: on the router (ssh 22, dns 53 tcp, other 8080) and on the "internet" host (80)
router_listen 0.0.0.0 22; router_listen 0.0.0.0 53; router_listen 0.0.0.0 8080
listen "$NS_wan" 203.0.113.1 80
listen "$NS_lanc" 10.42.0.105 9000
sleep 0.5

# --- firewall ---------------------------------------------------------------------------------------
cfgarg=(); [ -n "$CFG" ] && cfgarg=(--config "$CFG")
export RUNTIME_DIRECTORY=$TMP/run; mkdir -p "$RUNTIME_DIRECTORY"
"$RFW" "${cfgarg[@]}" sysctl >/dev/null || echo "note: rfw sysctl failed (some sysctls are not per-namespace)"
sysctl -q -w net.ipv4.ip_forward=1
"$RFW" "${cfgarg[@]}" show > "$TMP/rules.nft" || { echo "FAIL  rfw show"; exit 1; }
check "ruleset loads into the kernel (nft -f)" 0 nft -f "$TMP/rules.nft"
echo "      $(nft list table inet rustino | grep -c .) lines loaded in table inet rustino"

# --- checks -----------------------------------------------------------------------------------------
check "lan -> internet ping (forward + NAT)"        0 in_ns "$NS_lanc" ping -c1 -W2 203.0.113.1
check "lan -> internet tcp/80"                       0 in_ns "$NS_lanc" bash -c "$(declare -f tcp); tcp 203.0.113.1 80"
check "lan -> router ssh"                            0 in_ns "$NS_lanc" bash -c "$(declare -f tcp); tcp 10.42.0.1 22"
check "lan -> router other port (lan input accept)"  0 in_ns "$NS_lanc" bash -c "$(declare -f tcp); tcp 10.42.0.1 8080"
check "wan -> router ssh (allowed for management)"   0 in_ns "$NS_wan"  bash -c "$(declare -f tcp); tcp 10.55.0.23 22"
check "wan -> router other port is blocked"          1 in_ns "$NS_wan"  bash -c "$(declare -f tcp); tcp 10.55.0.23 8080"
check "wan -> lan client is blocked"                 1 in_ns "$NS_wan"  bash -c "$(declare -f tcp); tcp 10.42.0.105 9000"
check "wan -> router ping (limited, allowed)"        0 in_ns "$NS_wan"  ping -c1 -W2 10.55.0.23
check "guest -> internet ping"                       0 in_ns "$NS_gstc" ping -c1 -W2 203.0.113.1
check "guest -> internet tcp/80"                     0 in_ns "$NS_gstc" bash -c "$(declare -f tcp); tcp 203.0.113.1 80"
check "guest -> lan client is blocked"               1 in_ns "$NS_gstc" bash -c "$(declare -f tcp); tcp 10.42.0.105 9000"
check "guest -> lan client ping is blocked"          1 in_ns "$NS_gstc" ping -c1 -W2 10.42.0.105
check "guest -> router ssh is blocked"               1 in_ns "$NS_gstc" bash -c "$(declare -f tcp); tcp 10.43.0.1 22"
check "guest -> router dns tcp/53 allowed"           0 in_ns "$NS_gstc" bash -c "$(declare -f tcp); tcp 10.43.0.1 53"
check "guest -> router lan address is blocked"       1 in_ns "$NS_gstc" bash -c "$(declare -f tcp); tcp 10.42.0.1 8080"
sleep 0.3
if grep -q '10.55.0.23' "$TMP/peers-80" 2>/dev/null && ! grep -q -E '10\.4[23]\.' "$TMP/peers-80"; then
  echo "PASS  internet host sees only the router's WAN address (masquerade)"
else
  echo "FAIL  masquerade: internet host saw: $(sort -u "$TMP/peers-80" 2>/dev/null | tr '\n' ' ')"; FAILS=$((FAILS + 1))
fi

# --- apply with automatic rollback (real kernel, real rfw code path) ---------------------------------
nft delete table inet rustino 2>/dev/null
nft add table inet marker   # the "previous" state that a rollback must restore
"$RFW" "${cfgarg[@]}" apply --confirm 10 >"$TMP/apply.log" 2>&1
check "rfw apply --confirm 10 loads the rules"        0 nft list table inet rustino
sleep 13
check "no confirm: rules rolled back after 10 s"      1 nft list table inet rustino
"$RFW" "${cfgarg[@]}" apply --confirm 30 >"$TMP/apply2.log" 2>&1
"$RFW" confirm >/dev/null 2>&1
sleep 1
check "rfw confirm keeps the rules"                  0 nft list table inet rustino

echo "== $FAILS failure(s)"
exit "$FAILS"
