#!/usr/bin/env bash
# wgd-netns-test: end-to-end test of wgd (user-space WireGuard) on the board's real kernel, WITHOUT root
# and without touching the board's network. Everything runs in throwaway user + network namespaces:
# TUN devices, rtnetlink setup, a real handshake through the real firewall (rfw + nftables),
# cryptokey routing, forwarding VPN -> LAN and VPN -> WAN (masquerade), DNS from the real routerd through
# the tunnel, reload, restart, throughput.
#
#   bash wgd-netns-test.sh [WGD] [RFW] [FIREWALL_TOML] [FIREWALL_VPN_SNIPPET] [ROUTERD] [NETBENCH]
#
#   vpnc (VPN client, wgd wgc0 10.44.0.2) 10.66.0.2 --veth-- 10.66.0.1 wan ns ("the server": NAT host,
#        "internet" 203.0.113.1) 10.55.0.1 --veth-- usb0 10.55.0.23 ROUTER (wgd wg0 10.44.0.1, rfw)
#   ROUTER wlan0 10.42.0.1 --veth-- lanc (LAN host 10.42.0.105)
# Each check prints PASS/FAIL; exit status = number of FAILs. The test runs in its own PID namespace
# too, so nothing it started can outlive it.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
WGD=${1:-$HOME/bin/sbx/wgd}
RFW=${2:-$HOME/bin/sbx/rfw}
FW=${3:-$HOME/bin/stage/firewall.toml.example}
FWVPN=${4:-$HOME/bin/stage/firewall-vpn.toml}
ROUTERD=${5:-$HOME/bin/stage/routerd}
NB=${6:-$HOME/bin/stage/netbench}
if [ -z "${WGD_NETNS_INNER:-}" ]; then
  # this namespace is the router; it gets its own sysfs (wgd looks interfaces up in /sys/class/net)
  exec env WGD_NETNS_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc --mount \
    sh -c 'mount -t sysfs sysfs /sys && exec bash "$0" "$@"' "$0" "$WGD" "$RFW" "$FW" "$FWVPN" "$ROUTERD" "$NB"
fi

TMP=$(mktemp -d)
PIDS=()
cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; sleep 0.3; rm -rf "$TMP"; }
trap cleanup EXIT
FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
check() { # check "description" expected(0=works,1=blocked) command...
  local d=$1 want=$2 got; shift 2
  if "$@" >/dev/null 2>&1; then got=0; else got=1; fi
  if [ "$got" = "$want" ]; then pass "$d"; else fail "$d"; fi
}
now_ms() { echo $(( $(date +%s%N) / 1000000 )); }
waitfor() { # waitfor SECONDS "description" command...: retry until it succeeds or the time is up
  local t=$1 d=$2 s; shift 2; s=$(now_ms)
  while :; do
    "$@" >/dev/null 2>&1 && { pass "$d (after $(( $(now_ms) - s )) ms)"; return 0; }
    [ $(( $(now_ms) - s )) -ge $((t * 1000)) ] && break; sleep 0.25
  done
  fail "$d (not within ${t}s)"; return 1
}
peer() { # peer NAME: a child net + mount namespace with its own sysfs, kept alive by a sleeping process
  unshare --net --mount sh -c 'mount -t sysfs sysfs /sys && exec sleep 100000' & local p=$!
  PIDS+=("$p"); sleep 0.3; eval "NS_$1=$p"
}
in_ns() { local p=$1; shift; nsenter --target "$p" --net --mount "$@"; }
listen() { # listen NS_PID ADDR PORT: a TCP service that logs each peer address
  in_ns "$1" socat -u "TCP-LISTEN:$3,bind=$2,reuseaddr,fork" SYSTEM:"echo \$SOCAT_PEERADDR >> $TMP/peers-$3" &
  PIDS+=("$!")
}
vping() { in_ns "$NS_vpnc" ping -n -c1 -W1 "$@"; }
vtcp() { in_ns "$NS_vpnc" timeout 4 socat -u OPEN:/dev/null "TCP:$1:$2,connect-timeout=3"; }

for f in "$WGD" "$RFW" "$FW" "$FWVPN" "$ROUTERD" "$NB"; do [ -e "$f" ] || { echo "missing $f"; exit 99; }; done
echo "wgd: $("$WGD" --version)   kernel: $(uname -r)"

# --- topology -------------------------------------------------------------------------------------
ip link set lo up
peer wan; peer lanc; peer vpnc
ip link add usb0 type veth peer name up0;    ip link set up0 netns "$NS_wan"
ip link add wlan0 type veth peer name lanc0; ip link set lanc0 netns "$NS_lanc"
in_ns "$NS_wan" ip link add srv0 type veth peer name vc0
in_ns "$NS_wan" ip link set vc0 netns "$NS_vpnc"
ip addr add 10.55.0.23/24 dev usb0; ip link set usb0 up; ip route add default via 10.55.0.1
ip addr add 10.42.0.1/24 dev wlan0; ip link set wlan0 up
sysctl -q -w net.ipv4.ip_forward=1
in_ns "$NS_wan" sh -c 'ip link set lo up; ip addr add 10.55.0.1/24 dev up0; ip link set up0 up
  ip addr add 10.66.0.1/24 dev srv0; ip link set srv0 up; ip addr add 203.0.113.1/32 dev lo
  sysctl -q -w net.ipv4.ip_forward=1'
in_ns "$NS_lanc" sh -c 'ip link set lo up; ip addr add 10.42.0.105/24 dev lanc0; ip link set lanc0 up
  ip route add default via 10.42.0.1'
in_ns "$NS_vpnc" sh -c 'ip link set lo up; ip addr add 10.66.0.2/24 dev vc0; ip link set vc0 up
  ip route add default via 10.66.0.1'
# services: the real routerd (DHCP/DNS) on the LAN, a LAN host, an "internet" host on the server side
mkdir -p "$TMP/rd/run" "$TMP/rd/state"
cat > "$TMP/routerd.toml" <<EOF
lan_interface = "wlan0"
lan_address = "10.42.0.1/24"
domain = "lan"
router_name = "router"
[dhcp]
pool_start = "10.42.0.100"
pool_end = "10.42.0.199"
[dns]
upstreams = ["10.55.0.1"]
[dns.blocking]
enabled = true
deny = ["deny.test"]
EOF
RUNTIME_DIRECTORY=$TMP/rd/run STATE_DIRECTORY=$TMP/rd/state "$ROUTERD" --config "$TMP/routerd.toml" > "$TMP/routerd.log" 2>&1 &
PIDS+=("$!")
listen "$NS_lanc" 10.42.0.105 9000
listen "$NS_wan" 203.0.113.1 80
sleep 0.3

# --- keys and configs --------------------------------------------------------------------------------
( umask 077; "$WGD" genkey > "$TMP/router.key"; "$WGD" genkey > "$TMP/client.key" )
RPUB=$("$WGD" pubkey < "$TMP/router.key"); CPUB=$("$WGD" pubkey < "$TMP/client.key")
[ ${#RPUB} = 44 ] && [ ${#CPUB} = 44 ] && [ "$RPUB" != "$CPUB" ] && pass "genkey | pubkey: two distinct 44-char keys" \
  || fail "genkey | pubkey ($RPUB / $CPUB)"
[ "$(stat -c %a "$TMP/router.key")" = 600 ] && pass "private key file is 0600" || fail "private key mode $(stat -c %a "$TMP/router.key")"
cp "$TMP/router.key" "$TMP/loose.key"; chmod 644 "$TMP/loose.key"

cat > "$TMP/router.toml" <<EOF
interface = "wg0"
address = "10.44.0.1/24"
listen_port = 51820
private_key_file = "$TMP/router.key"
public_endpoint = "10.55.0.23:51820"
client_dns = ["10.42.0.1"]

[[peer]]
name = "laptop"
public_key = "$CPUB"
allowed_ips = ["10.44.0.2/32"]
EOF
cat > "$TMP/client.toml" <<EOF
interface = "wgc0"
address = "10.44.0.2/24"
listen_port = 51821
private_key_file = "$TMP/client.key"

[[peer]]
name = "router"
public_key = "$RPUB"
allowed_ips = ["10.44.0.1/32", "10.42.0.0/24", "203.0.113.0/24"]
endpoint = "10.55.0.23:51820"
persistent_keepalive = 25
EOF
check "wgd --check-config router.toml" 0 "$WGD" --check-config "$TMP/router.toml"
check "wgd --check-config client.toml" 0 "$WGD" --check-config "$TMP/client.toml"
sed "s#$TMP/router.key#$TMP/loose.key#" "$TMP/router.toml" > "$TMP/loose.toml"
out=$("$WGD" --config "$TMP/loose.toml" 2>&1 & p=$!; sleep 1; kill $p 2>/dev/null; wait $p)
case "$out" in *"chmod 600"*) pass "refuses a group/world-readable private key";; *) fail "loose key accepted: $out";; esac

# --- firewall: the shipped config WITHOUT the vpn part first ------------------------------------------
export RUNTIME_DIRECTORY=$TMP/rfw-run; mkdir -p "$RUNTIME_DIRECTORY"
"$RFW" --config "$FW" sysctl >/dev/null 2>&1 || echo "      note: rfw sysctl: some sysctls are not per-namespace"
sysctl -q -w net.ipv4.ip_forward=1
echo "      rp_filter: all=$(sysctl -n net.ipv4.conf.all.rp_filter) default=$(sysctl -n net.ipv4.conf.default.rp_filter)"
unset RUNTIME_DIRECTORY
"$RFW" --config "$FW" show > "$TMP/fw-base.nft" && nft -f "$TMP/fw-base.nft" && pass "base firewall (no vpn zone) loaded" \
  || fail "base firewall load"
cat "$FW" "$FWVPN" > "$TMP/fw-vpn.toml"
check "rfw check: shipped firewall + firewall-vpn.toml" 0 "$RFW" check "$TMP/fw-vpn.toml"

# --- start both ends ----------------------------------------------------------------------------------
mkdir -p "$TMP/run-r" "$TMP/run-c"
RUNTIME_DIRECTORY=$TMP/run-r "$WGD" --config "$TMP/router.toml" > "$TMP/router.log" 2>&1 & RPID=$!; PIDS+=("$RPID")
in_ns "$NS_vpnc" env RUNTIME_DIRECTORY="$TMP/run-c" "$WGD" --config "$TMP/client.toml" > "$TMP/client.log" 2>&1 & PIDS+=("$!")
waitfor 5 "router wgd ready" grep -q "wgd ready" "$TMP/router.log"
waitfor 5 "client wgd ready" grep -q "wgd ready" "$TMP/client.log"
echo "      router: $(grep -m1 'wgd ready' "$TMP/router.log" | cut -c1-90)"
check "wg0 is up with 10.44.0.1/24" 0 sh -c 'ip -4 addr show dev wg0 | grep -q "inet 10.44.0.1/24" && ip link show wg0 | grep -q "state UNKNOWN\|,UP"'
check "wg0 MTU 1420" 0 sh -c 'ip link show wg0 | grep -q "mtu 1420"'
socat -u TCP-LISTEN:5001,bind=10.44.0.1,reuseaddr,fork OPEN:/dev/null & PIDS+=("$!")   # for the throughput run
check "client got routes for its peer's allowed IPs (10.42.0.0/24, 203.0.113.0/24)" 0 \
  in_ns "$NS_vpnc" sh -c 'ip route | grep -q "10.42.0.0/24 dev wgc0" && ip route | grep -q "203.0.113.0/24 dev wgc0"'

# --- the firewall decides -----------------------------------------------------------------------------
check "without Allow-WireGuard the WAN blocks the handshake" 1 vping -c3 -i0.5 10.44.0.1
nft delete table inet rustino
"$RFW" --config "$TMP/fw-vpn.toml" show > "$TMP/fw-vpn.nft" && nft -f "$TMP/fw-vpn.nft" && pass "firewall with vpn zone loaded" \
  || fail "vpn firewall load"
waitfor 15 "handshake through the firewall: client pings 10.44.0.1" vping 10.44.0.1
waitfor 7 "router status.json shows the handshake" \
  grep -Eq '"last_handshake_s": ?[0-9]' "$TMP/run-r/status.json"
echo "      $(RUNTIME_DIRECTORY=$TMP/run-r "$WGD" status | tr '\n' ' ' | cut -c1-150)"
check "router -> client: ping 10.44.0.2" 0 ping -n -c1 -W1 10.44.0.2
grep -q "ready in" "$TMP/routerd.log" && pass "routerd running on wlan0" || fail "routerd: $(tail -3 "$TMP/routerd.log" | tr '\n' '|')"
vq() { in_ns "$NS_vpnc" "$NB" dns-query 10.42.0.1 "$1" 2>&1; }
out=$(vq router.lan); case "$out" in *"NOERROR 10.42.0.1 "*) pass "vpn -> routerd DNS over UDP through the tunnel: $out";; *) fail "vpn DNS router.lan: $out";; esac
out=$(vq deny.test); case "$out" in *NXDOMAIN*) pass "  DNS blocking applies to VPN clients: $out";; *) fail "vpn DNS deny.test: $out";; esac
check "vpn -> router: DNS over TCP 10.42.0.1:53" 0 vtcp 10.42.0.1 53
check "vpn -> LAN host 10.42.0.105:9000" 0 vtcp 10.42.0.105 9000
sleep 0.3
check "  the LAN host sees the VPN address (no NAT inside)" 0 grep -qx 10.44.0.2 "$TMP/peers-9000"
check "vpn -> internet 203.0.113.1:80 (full tunnel through the router)" 0 vtcp 203.0.113.1 80
sleep 0.3
check "  the internet sees the router's WAN address (masquerade)" 0 grep -qx 10.55.0.23 "$TMP/peers-80"
check "LAN host cannot open connections to the VPN client (no lan->vpn forwarding)" 1 \
  in_ns "$NS_lanc" ping -n -c1 -W1 10.44.0.2

# --- cryptokey routing: an inner source outside the peer's allowed IPs is dropped by wgd ---------------
in_ns "$NS_vpnc" ip addr add 10.44.0.9/32 dev wgc0
check "spoofed inner source 10.44.0.9 is dropped" 1 vping -c2 -i0.5 -I 10.44.0.9 10.44.0.1
in_ns "$NS_vpnc" ip addr del 10.44.0.9/32 dev wgc0
check "  and the real address still works" 0 vping 10.44.0.1

# --- peer management + reload keeps the live session --------------------------------------------------
out=$("$WGD" peer add phone --config "$TMP/router.toml" 2>&1)
case "$out" in *"[Interface]"*"10.44.0.3"*"$RPUB"*"10.55.0.23:51820"*) pass "peer add phone: client config with 10.44.0.3, router key, endpoint";;
  *) fail "peer add output: $(echo "$out" | head -5 | tr '\n' '|')";; esac
check "  config still valid after peer add" 0 "$WGD" --check-config "$TMP/router.toml"
check "  peer list shows laptop and phone" 0 sh -c "\"$WGD\" peer list --config \"$TMP/router.toml\" | grep -q laptop && \"$WGD\" peer list --config \"$TMP/router.toml\" | grep -q phone"
kill -HUP "$RPID"
waitfor 3 "SIGHUP reload: 2 peers" grep -q "reloaded.*2 peers" "$TMP/router.log"
check "  the laptop's session survives the reload (no new handshake needed)" 0 vping 10.44.0.1
check "peer remove phone" 0 "$WGD" peer remove phone --config "$TMP/router.toml"

# --- throughput (both ends on this board: two encryptions + two decryptions per byte, so a floor) ------
MB=64
t0=$(date +%s%N)
in_ns "$NS_vpnc" sh -c "dd if=/dev/zero bs=64k count=$((MB * 16)) 2>/dev/null | timeout 60 socat -u - TCP:10.44.0.1:5001"
rc=$?; t1=$(date +%s%N)
if [ $rc = 0 ]; then
  ms=$(( (t1 - t0) / 1000000 )); mbit=$(( MB * 8 * 1024 * 1024 / 1000 / ms ))
  pass "TCP over the tunnel: ${MB} MiB in ${ms} ms = ${mbit} Mbit/s (both ends on one board)"
else fail "TCP transfer over the tunnel (rc $rc)"; fi
echo "      router wgd: $(grep -E 'VmRSS|VmHWM' /proc/$RPID/status | tr -s ' \n' ' ')"

# --- router restart: the client re-handshakes by itself -----------------------------------------------
kill -TERM "$RPID"
waitfor 3 "SIGTERM: router wgd exits" sh -c "! kill -0 $RPID"
check "  wg0 is gone" 1 ip link show wg0
RUNTIME_DIRECTORY=$TMP/run-r "$WGD" --config "$TMP/router.toml" > "$TMP/router2.log" 2>&1 & RPID=$!; PIDS+=("$RPID")
waitfor 5 "router wgd ready again" grep -q "wgd ready" "$TMP/router2.log"
waitfor 40 "client recovers after the router restart (new handshake)" vping 10.44.0.1

echo "== $FAILS failure(s)"
exit "$FAILS"
