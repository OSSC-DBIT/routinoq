#!/usr/bin/env bash
# wgd-client-netns-test: end-to-end test of wgd's VPN CLIENT ([client], wgc0) on the board's real kernel,
# WITHOUT root and without touching the board's network: throwaway user + net + mount + pid namespaces.
#
#   bash wgd-client-netns-test.sh [WGD] [RFW] [FIREWALL_TOML] [FIREWALL_VPN_SNIPPET] [FIREWALL_VPNC_SNIPPET]
#
#   lanc (LAN host 10.42.0.105) --veth-- wlan0 10.42.0.1 ROUTER usb0 10.55.0.23 --veth-- 10.55.0.1 wan ns
#   ROUTER: wgd = server wg0 10.44.0.1 (a road warrior "rw" connects in) + client wgc0 10.77.0.2 -> "vpn.test"
#           (/etc/hosts in the router's own mount namespace), rfw with the lan/wan/vpn/vpnc zones
#   wan ns ("the internet"): 203.0.113.1:80 logs who connects; routes 198.51.100.0/24 to the remote end
#   remote ns (198.51.100.10 and .11): wgd SERVER wg0 10.77.0.1 + masquerade, remote network 172.30.0.1:9000
#   rw ns (10.66.0.2 behind the wan ns): a road warrior of the router's wg0 server
#
# The kernel has no policy routing; full mode routes `0.0.0.0/0 tos 0x1c` into the tunnel and rfw marks the
# LAN's connections DSCP 7. An unprivileged namespace may not load nft payload writes (`ip dscp set` gives
# EPERM there, root may), so the test checks rfw's mark lines in its output, loads the ruleset without them,
# and the LAN host marks its own connections (socat tos=0x1c); everything after the mark is the real path.
# Each check prints PASS/FAIL; exit status = number of FAILs.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
WGD=${1:-$HOME/bin/wgc/wgd}
RFW=${2:-$HOME/bin/wgc/rfw}
FW=${3:-$HOME/bin/wgc/firewall.toml.example}
FWVPN=${4:-$HOME/bin/wgc/firewall-vpn.toml}
FWVPNC=${5:-$HOME/bin/wgc/firewall-vpnc.toml}
if [ -z "${WGC_NETNS_INNER:-}" ]; then
  exec env WGC_NETNS_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc --mount \
    sh -c 'mount -t sysfs sysfs /sys && exec bash "$0" "$@"' "$0" "$WGD" "$RFW" "$FW" "$FWVPN" "$FWVPNC"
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
waitfor() { # waitfor SECONDS "description" command...
  local t=$1 d=$2 s; shift 2; s=$(now_ms)
  while :; do
    "$@" >/dev/null 2>&1 && { pass "$d (after $(( $(now_ms) - s )) ms)"; return 0; }
    [ $(( $(now_ms) - s )) -ge $((t * 1000)) ] && break; sleep 0.25
  done
  fail "$d (not within ${t}s)"; return 1
}
peer() { unshare --net --mount sh -c 'mount -t sysfs sysfs /sys && exec sleep 100000' & local p=$!; PIDS+=("$p"); sleep 0.3; eval "NS_$1=$p"; }
in_ns() { local p=$1; shift; nsenter --target "$p" --net --mount "$@"; }
listen() { # listen NS_PID ADDR PORT: a TCP service that logs each peer address to $TMP/peers-PORT
  in_ns "$1" socat -u "TCP-LISTEN:$3,bind=$2,reuseaddr,fork" SYSTEM:"echo \$SOCAT_PEERADDR >> $TMP/peers-$3" &
  PIDS+=("$!")
}
# a TCP connection from the LAN host; MARK=1: with TOS 0x1c (what rfw's full_tunnel mark gives)
lan_tcp() { local opt=""; [ "${MARK:-0}" = 1 ] && opt=",tos=0x1c"; in_ns "$NS_lanc" timeout 4 socat -u OPEN:/dev/null "TCP:$1:$2,connect-timeout=3$opt"; }
mlan_tcp() { MARK=1 lan_tcp "$@"; }
seen() { sleep 0.3; tail -n1 "$TMP/peers-$1" 2>/dev/null; }   # who the service saw last
client_state() { grep -o '"state": *"[a-z ]*"' "$TMP/run-r/status.json" 2>/dev/null | tail -1 | sed 's/.*"\([a-z ]*\)"$/\1/'; }
client_is() { [ "$(client_state)" = "$1" ]; }
hup_router() { kill -HUP "$RPID"; sleep 0.5; }

for f in "$WGD" "$RFW" "$FW" "$FWVPN" "$FWVPNC"; do [ -e "$f" ] || { echo "missing $f"; exit 99; }; done
echo "wgd: $("$WGD" --version)   kernel: $(uname -r)"

# --- topology -------------------------------------------------------------------------------------
ip link set lo up
peer wan; peer lanc; peer remote; peer rw
ip link add usb0 type veth peer name up0;    ip link set up0 netns "$NS_wan"
ip link add wlan0 type veth peer name lanc0; ip link set lanc0 netns "$NS_lanc"
in_ns "$NS_wan" ip link add rem0 type veth peer name r0
in_ns "$NS_wan" ip link set r0 netns "$NS_remote"
in_ns "$NS_wan" ip link add srv0 type veth peer name vc0
in_ns "$NS_wan" ip link set vc0 netns "$NS_rw"
ip addr add 10.55.0.23/24 dev usb0; ip link set usb0 up; ip route add default via 10.55.0.1
ip addr add 10.42.0.1/24 dev wlan0; ip link set wlan0 up
echo 1 > /proc/sys/net/ipv4/ip_forward
in_ns "$NS_wan" sh -c 'ip link set lo up; ip addr add 10.55.0.1/24 dev up0; ip link set up0 up
  ip addr add 198.51.100.1/24 dev rem0; ip link set rem0 up; ip addr add 10.66.0.1/24 dev srv0; ip link set srv0 up
  ip addr add 203.0.113.1/32 dev lo; echo 1 > /proc/sys/net/ipv4/ip_forward'
in_ns "$NS_remote" sh -c 'ip link set lo up; ip addr add 198.51.100.10/24 dev r0; ip addr add 198.51.100.11/24 dev r0
  ip link set r0 up; ip route add default via 198.51.100.1; ip addr add 172.30.0.1/24 dev lo
  echo 1 > /proc/sys/net/ipv4/ip_forward'
in_ns "$NS_lanc" sh -c 'ip link set lo up; ip addr add 10.42.0.105/24 dev lanc0; ip link set lanc0 up; ip route add default via 10.42.0.1'
in_ns "$NS_rw" sh -c 'ip link set lo up; ip addr add 10.66.0.2/24 dev vc0; ip link set vc0 up; ip route add default via 10.66.0.1'
# the remote end masquerades what leaves its tunnel for the internet (a VPN provider does the same)
in_ns "$NS_remote" nft -f - <<'EOF'
table ip remote_nat {
  chain post {
    type nat hook postrouting priority srcnat; policy accept;
    oifname "r0" ip saddr 10.77.0.0/24 masquerade
  }
}
EOF
listen "$NS_wan" 203.0.113.1 80          # "the internet": who is it?
listen "$NS_remote" 172.30.0.1 9000      # the remote network
listen "$NS_remote" 198.51.100.10 9001   # the endpoint's own address
listen "$NS_lanc" 10.42.0.105 9002       # a LAN host (for the road warrior)
# names: the router's /etc/hosts (its own mount namespace)
echo "198.51.100.10 vpn.test" > "$TMP/hosts"; mount --bind "$TMP/hosts" /etc/hosts
sleep 0.3

# --- keys and configs --------------------------------------------------------------------------------
( umask 077; "$WGD" genkey > "$TMP/router.key"; "$WGD" genkey > "$TMP/remote.key"; "$WGD" genkey > "$TMP/rw.key"; "$WGD" genpsk > "$TMP/wgc.psk" )
CPUB=$("$WGD" genkey --file "$TMP/wgc.key")
[ "$(stat -c %a "$TMP/wgc.key")" = 600 ] && [ ${#CPUB} = 44 ] && pass "genkey --file: 0600 key, prints its public key" || fail "genkey --file ($CPUB)"
check "genkey --file refuses to replace a key without --force" 1 "$WGD" genkey --file "$TMP/wgc.key"
[ "$("$WGD" pubkey < "$TMP/wgc.key")" = "$CPUB" ] && pass "  the printed key is the file's public key" || fail "genkey --file public key"
RPUB=$("$WGD" pubkey < "$TMP/router.key"); MPUB=$("$WGD" pubkey < "$TMP/remote.key"); WPUB=$("$WGD" pubkey < "$TMP/rw.key")
cat > "$TMP/server-only.toml" <<EOF
interface = "wg0"
address = "10.44.0.1/24"
listen_port = 51820
private_key_file = "$TMP/router.key"
client_dns = ["10.42.0.1"]

[[peer]]
name = "rw"
public_key = "$WPUB"
allowed_ips = ["10.44.0.2/32"]
EOF
client_cfg() { # client_cfg MODE KILLSWITCH ALLOWED [ENABLED]
  cat "$TMP/server-only.toml"
  cat <<EOF

[client]
enabled = ${4:-true}
address = ["10.77.0.2/24"]
private_key_file = "$TMP/wgc.key"
preshared_key_file = "$TMP/wgc.psk"
peer_public_key = "$MPUB"
endpoint = "vpn.test:51820"
allowed_ips = [$3]
persistent_keepalive = 5
mode = "$1"
kill_switch = $2
dns = ["10.77.0.1"]
wan_state = "$TMP/wand.json"
EOF
}
client_cfg split false '"172.30.0.0/24"' > "$TMP/router.toml"
cat > "$TMP/remote.toml" <<EOF
interface = "wg0"
address = "10.77.0.1/24"
listen_port = 51820
private_key_file = "$TMP/remote.key"

[[peer]]
name = "ossc-router"
public_key = "$CPUB"
preshared_key_file = "$TMP/wgc.psk"
allowed_ips = ["10.77.0.2/32"]
EOF
cat > "$TMP/rw.toml" <<EOF
interface = "wgc0"
address = "10.44.0.2/24"
listen_port = 51821
private_key_file = "$TMP/rw.key"

[[peer]]
name = "router"
public_key = "$RPUB"
allowed_ips = ["10.44.0.1/32", "10.42.0.0/24"]
endpoint = "10.55.0.23:51820"
persistent_keepalive = 25
EOF
wand_state() { printf '{"pid":1,"uptime_s":9,"active":"%s","pending":false,"time":{},"wans":[{"name":"%s","address":"%s","active":true}]}\n' "$1" "$1" "$2" > "$TMP/wand.json"; }
wand_state server 10.55.0.23/24
out=$("$WGD" --check-config "$TMP/server-only.toml" 2>&1)
case "$out" in "ok: wg0 10.44.0.1/24 port 51820 mtu 1420, 1 peer"*) pass "the server-only config checks as before: ${out%%$'\n'*}";; *) fail "server-only check: $out";; esac
out=$("$WGD" --check-config "$TMP/router.toml" 2>&1)
case "$out" in *"client wgc0 10.77.0.2/24 to vpn.test:51820 (split mode)"*"client private key"*"$CPUB"*) pass "check-config with [client]: shows the client and its public key";; *) fail "client check: $out";; esac
bad_cfg() { sed "$1" "$TMP/router.toml" > "$TMP/bad.toml"; check "check-config refuses [client] with $2" 1 "$WGD" --check-config "$TMP/bad.toml"; }
bad_cfg 's/^mode = .*/mode = "full"/' 'full mode without 0.0.0.0/0'
bad_cfg 's/^kill_switch = .*/kill_switch = "yes"/' 'kill_switch = "yes"'
bad_cfg 's/^peer_public_key = .*/peer_public_key = "short"/' 'a bad server key'
bad_cfg 's/^endpoint = .*/endpoint = "vpn.test"/' 'an endpoint without a port'
bad_cfg 's/^\[client\]/[client]\ninterface = "wg0"/' "the server's interface"
bad_cfg 's/^\[client\]/[client]\nprivate_key = "inline"/' 'an inline key (unknown key)'
rm -f "$TMP/wgc.key.bak"; cp "$TMP/wgc.key" "$TMP/wgc.key.bak"; chmod 644 "$TMP/wgc.key"
check "check-config refuses a group/world-readable client key" 1 "$WGD" --check-config "$TMP/router.toml"
chmod 600 "$TMP/wgc.key"

# --- firewall: shipped config + vpn zone + vpnc zone -----------------------------------------------------
export RUNTIME_DIRECTORY=$TMP/rfw-run; mkdir -p "$RUNTIME_DIRECTORY"
"$RFW" --config "$FW" sysctl >/dev/null 2>&1 || true
echo 1 > /proc/sys/net/ipv4/ip_forward
unset RUNTIME_DIRECTORY
cat "$FW" "$FWVPN" "$FWVPNC" > "$TMP/fw-split.toml"
sed 's/^mss_clamp = true            # TCP MSS to the tunnel/full_tunnel = ["lan"]\nmss_clamp = true            # TCP MSS to the tunnel/' "$TMP/fw-split.toml" > "$TMP/fw-full.toml"
check "rfw check: shipped firewall + vpn + vpnc (split)" 0 "$RFW" check "$TMP/fw-split.toml"
check "rfw check: ... + full_tunnel = [\"lan\"]" 0 "$RFW" check "$TMP/fw-full.toml"
"$RFW" --config "$TMP/fw-full.toml" show > "$TMP/fw-full.nft"
check "rfw marks the LAN's own connections DSCP 7 before routing" 0 grep -q 'iifname "wlan0" ct direction original meta nfproto ipv4 ip dscp set 7' "$TMP/fw-full.nft"
check "rfw clears the mark after routing" 0 grep -q 'iifname "wlan0" ip dscp 7 ip dscp set 0' "$TMP/fw-full.nft"
check "rfw clamps the TCP MSS on wgc0" 0 grep -q 'oifname "wgc0" tcp flags syn tcp option maxseg size set rt mtu' "$TMP/fw-full.nft"
check "rfw masquerades out of wgc0, drops input from it" 0 sh -c "grep -q 'chain srcnat_vpnc' '$TMP/fw-full.nft' && grep -q 'jump drop_from_vpnc' '$TMP/fw-full.nft'"
# an unprivileged namespace may not load payload writes: load it without the two mark lines
grep -v 'ip dscp set' "$TMP/fw-full.nft" > "$TMP/fw-load.nft"
if nft -f "$TMP/fw-load.nft" 2>"$TMP/nft.err"; then pass "firewall (lan, guest, wan, vpn, vpnc) loaded"; else fail "firewall load: $(head -3 "$TMP/nft.err")"; fi
printf 'table inet probe {\n chain c {\n  type filter hook prerouting priority mangle; policy accept;\n  ip dscp set 7\n }\n}\n' > "$TMP/probe.nft"
echo "      (payload writes in this namespace: $(nft -f "$TMP/probe.nft" 2>&1 | grep -o 'Operation not permitted' | head -1 || true); root may)"
nft delete table inet probe 2>/dev/null

# --- start: the remote end, the road warrior, the router -------------------------------------------------
mkdir -p "$TMP/run-r" "$TMP/run-m" "$TMP/run-w"
start_remote() { # the remote end's wgd; MPID = its real pid (in_ns runs in a subshell)
  in_ns "$NS_remote" env RUNTIME_DIRECTORY="$TMP/run-m" sh -c "echo \$\$ > $TMP/remote.pid; exec $WGD --config $TMP/remote.toml" > "$TMP/$1" 2>&1 &
  PIDS+=("$!"); sleep 0.3; MPID=$(cat "$TMP/remote.pid"); PIDS+=("$MPID")
}
start_remote remote.log
RUNTIME_DIRECTORY=$TMP/run-r WGD_DEBUG=1 "$WGD" --config "$TMP/router.toml" > "$TMP/router.log" 2>&1 & RPID=$!; PIDS+=("$RPID")
in_ns "$NS_rw" env RUNTIME_DIRECTORY="$TMP/run-w" "$WGD" --config "$TMP/rw.toml" > "$TMP/rw.log" 2>&1 & PIDS+=("$!")
waitfor 5 "router wgd ready (server + client)" grep -q "wgd ready" "$TMP/router.log"
waitfor 5 "remote wgd ready" grep -q "wgd ready" "$TMP/remote.log"
waitfor 15 "split: the client's tunnel comes up (resolved vpn.test, handshake with the psk)" client_is up
grep -E "client: (endpoint|tunnel up)" "$TMP/router.log" | sed 's/^/      /' | head -3
check "wgc0 has 10.77.0.2/24, MTU 1420" 0 sh -c 'ip -4 addr show dev wgc0 | grep -q "inet 10.77.0.2/24" && ip link show wgc0 | grep -q "mtu 1420"'
check "split: route 172.30.0.0/24 dev wgc0 proto 83, no TOS route" 0 sh -c 'ip route show proto 83 | grep -q "^172.30.0.0/24 dev wgc0" && ! ip route show proto 83 | grep -q tos'
check "split: the main default route is untouched (via 10.55.0.1)" 0 sh -c 'ip route show default | grep -q "^default via 10.55.0.1 dev usb0"'
check "LAN -> remote network 172.30.0.1:9000 through the tunnel" 0 lan_tcp 172.30.0.1 9000
[ "$(seen 9000)" = 10.77.0.2 ] && pass "  the remote network sees the router's tunnel address (masquerade on vpnc)" || fail "  remote saw $(seen 9000)"
check "LAN -> internet 203.0.113.1:80" 0 lan_tcp 203.0.113.1 80
[ "$(seen 80)" = 10.55.0.23 ] && pass "  split: the internet sees the WAN address (not the tunnel)" || fail "  internet saw $(seen 80)"
MARK=1 lan_tcp 203.0.113.1 80 >/dev/null 2>&1
[ "$(seen 80)" = 10.55.0.23 ] && pass "  split: even marked traffic stays on the WAN" || fail "  marked split saw $(seen 80)"
check "router -> remote network 172.30.0.1:9000 (its own traffic to the remote subnet)" 0 timeout 4 socat -u OPEN:/dev/null TCP:172.30.0.1:9000,connect-timeout=3
waitfor 15 "the wg0 server still works: road warrior pings 10.44.0.1" in_ns "$NS_rw" ping -n -c1 -W1 10.44.0.1
check "  road warrior -> LAN host 10.42.0.105:9002" 0 in_ns "$NS_rw" timeout 4 socat -u OPEN:/dev/null TCP:10.42.0.105:9002,connect-timeout=3
st=$(cat "$TMP/run-r/status.json")
case "$st" in *'"client"'*'"state": "up"'*'"endpoint_address": "198.51.100.10:51820"'*'"mode": "split"'*) pass "status.json: client up, endpoint 198.51.100.10:51820, split";; *) fail "status: $(echo "$st" | tr -d '\n' | cut -c1-300)";; esac
grep -q "$(head -c 20 "$TMP/wgc.key")" "$TMP/run-r/status.json" && fail "the private key appears in status.json" || pass "no private key in status.json"
grep -q "$(head -c 20 "$TMP/wgc.psk")" "$TMP/router.log" "$TMP/run-r/status.json" && fail "the preshared key leaks" || pass "no preshared key in the log or status"
out=$(RUNTIME_DIRECTORY=$TMP/run-r "$WGD" status)
case "$out" in *"client wgc0 10.77.0.2/24: up"*"give this to the server"*) pass "wgd status shows the client";; *) fail "wgd status: $out";; esac

# --- full mode, no kill switch -------------------------------------------------------------------------
client_cfg full false '"0.0.0.0/0"' > "$TMP/router.toml"; hup_router
waitfor 5 "SIGHUP: the client restarts in full mode" grep -q "SIGHUP: client client wgc0 .*full mode" "$TMP/router.log"
waitfor 15 "full: tunnel up again: 0.0.0.0/0 tos 0x1c dev wgc0 proto 83" sh -c 'ip route show proto 83 | grep -q "^default tos 0x1c dev wgc0"'
check "  status: up" 0 client_is up
waitfor 5 "full: the endpoint pinned to the WAN (198.51.100.10 via 10.55.0.1 dev usb0)" sh -c 'ip route show proto 83 | grep -q "^198.51.100.10 via 10.55.0.1 dev usb0"'
check "full: the router's default route is untouched" 0 sh -c 'ip route show default | grep -q "^default via 10.55.0.1 dev usb0"'
check "LAN (marked) -> internet 203.0.113.1:80" 0 mlan_tcp 203.0.113.1 80
[ "$(seen 80)" = 198.51.100.10 ] && pass "  full: the internet sees the remote end's address (out through the tunnel)" || fail "  internet saw $(seen 80)"
check "router's own traffic -> 203.0.113.1:80" 0 timeout 4 socat -u OPEN:/dev/null TCP:203.0.113.1:80,connect-timeout=3
[ "$(seen 80)" = 10.55.0.23 ] && pass "  full: the router's own traffic still uses the WAN" || fail "  router traffic seen as $(seen 80)"
check "full: LAN (marked) still reaches the router (DNS/admin port 53 from 10.42.0.1 is local)" 0 in_ns "$NS_lanc" ping -n -c1 -W1 -Q 0x1c 10.42.0.1
check "full: LAN (marked) -> WAN subnet 10.55.0.1 stays on the WAN" 0 in_ns "$NS_lanc" ping -n -c1 -W1 -Q 0x1c 10.55.0.1
MARK=1 lan_tcp 198.51.100.10 9001 >/dev/null 2>&1
[ "$(seen 9001)" = 10.55.0.23 ] && pass "full: LAN -> the endpoint itself goes around the tunnel (pin route)" || fail "  endpoint saw $(seen 9001)"
check "full: road warrior on wg0 still reaches the LAN host" 0 in_ns "$NS_rw" timeout 4 socat -u OPEN:/dev/null TCP:10.42.0.105:9002,connect-timeout=3

# --- the remote end stops, no kill switch: the LAN falls back to the WAN --------------------------------
kill "$MPID"; sleep 0.5
check "the remote end's wgd is stopped" 1 kill -0 "$MPID"
s=$(now_ms); st_ok=1
while ! client_is down; do
  MARK=1 lan_tcp 203.0.113.1 80 >/dev/null 2>&1 & sleep 2
  [ $(( $(now_ms) - s )) -ge 90000 ] && { st_ok=0; break; }
done
[ $st_ok = 1 ] && pass "remote stopped: the client sees the tunnel down after $(( ($(now_ms) - s) / 1000 )) s" || fail "client never went down: $(client_state)"
check "  no kill switch: the TOS route is withdrawn" 1 sh -c 'ip route show proto 83 | grep -q "^default tos 0x1c"'
MARK=1 lan_tcp 203.0.113.1 80 >/dev/null 2>&1
[ "$(seen 80)" = 10.55.0.23 ] && pass "  fail-open: LAN (marked) traffic uses the WAN while the tunnel is down" || fail "  fail-open saw $(seen 80)"

# --- kill switch on, the remote end still down: nothing leaks --------------------------------------------
client_cfg full true '"0.0.0.0/0"' > "$TMP/router.toml"; hup_router
waitfor 5 "SIGHUP: kill switch on" grep -q "SIGHUP: client client wgc0 .*kill switch" "$TMP/router.log"
check "kill switch: unreachable 0.0.0.0/0 tos 0x1c metric 4294967295" 0 sh -c 'ip route show proto 83 | grep -q "^unreachable default tos 0x1c .*metric 4294967295"'
check "  and the tunnel route is in place in front of it" 0 sh -c 'ip route show proto 83 | grep -q "^default tos 0x1c dev wgc0"'
: > "$TMP/peers-80"
check "kill switch, tunnel down: LAN (marked) -> internet is blocked" 1 mlan_tcp 203.0.113.1 80
sleep 0.5
[ ! -s "$TMP/peers-80" ] && pass "  no leak: the internet saw nothing" || fail "  leak: the internet saw $(cat "$TMP/peers-80")"
sleep 6
case "$(cat "$TMP/run-r/status.json")" in *'"kill_switch_active": true'*) pass "  status: kill_switch_active";; *) fail "  status kill_switch_active missing";; esac
kill -TERM "$RPID"; wait "$RPID" 2>/dev/null
check "router wgd stopped: wgc0 is gone" 1 ip link show wgc0
check "  the kill switch's unreachable route stays" 0 sh -c 'ip route show proto 83 | grep -q "^unreachable default tos 0x1c"'
check "  and only it" 0 sh -c '[ "$(ip route show proto 83 | wc -l)" = 1 ]'
check "wgd stopped: LAN (marked) -> internet still blocked" 1 mlan_tcp 203.0.113.1 80
sleep 0.5
[ ! -s "$TMP/peers-80" ] && pass "  no leak while wgd is stopped" || fail "  leak while stopped: $(cat "$TMP/peers-80")"
check "  the router's own traffic still has the WAN" 0 timeout 4 socat -u OPEN:/dev/null TCP:203.0.113.1:80,connect-timeout=3
RUNTIME_DIRECTORY=$TMP/run-r WGD_DEBUG=1 "$WGD" --config "$TMP/router.toml" > "$TMP/router2.log" 2>&1 & RPID=$!; PIDS+=("$RPID")
waitfor 5 "router wgd restarted (kill switch config)" grep -q "wgd ready" "$TMP/router2.log"
sleep 1.5
check "  converged: one unreachable route, one tunnel route, one pin (no duplicates)" 0 sh -c '[ "$(ip route show proto 83 | grep -c unreachable)" = 1 ] && [ "$(ip route show proto 83 | grep -c "^default tos 0x1c dev wgc0")" = 1 ]'
start_remote remote2.log
waitfor 40 "the remote end is back: tunnel up (the client kicks the handshake itself)" client_is up
check "LAN (marked) -> internet through the tunnel again" 0 mlan_tcp 203.0.113.1 80
[ "$(seen 80)" = 198.51.100.10 ] && pass "  seen as the remote end" || fail "  seen as $(seen 80)"

# --- the WAN changes (wand failover) and the name has a new answer: re-resolved at once ----------------
echo "198.51.100.11 vpn.test" > "$TMP/hosts"
in_ns "$NS_remote" ip addr del 198.51.100.10/24 dev r0   # the server moved to .11
wand_state usb-eth 192.168.1.50/24
waitfor 10 "WAN change: vpn.test looked up again and the handshake moves to 198.51.100.11" sh -c "grep -q '\"endpoint_address\": \"198.51.100.11:51820\"' '$TMP/run-r/status.json'"
check "  the endpoint pin follows (198.51.100.11 via 10.55.0.1)" 0 sh -c 'ip route show proto 83 | grep -q "^198.51.100.11 via 10.55.0.1" && ! ip route show proto 83 | grep -q "^198.51.100.10 "'
waitfor 15 "  tunnel up at the new address" sh -c "grep -q '\"state\": \"up\"' '$TMP/run-r/status.json' && grep -q 'the WAN changed' '$TMP/router2.log'"
check "  LAN (marked) still out through the tunnel" 0 mlan_tcp 203.0.113.1 80

# --- throughput through the client tunnel (both ends on this board) --------------------------------------
in_ns "$NS_remote" socat -u TCP-LISTEN:5002,bind=172.30.0.1,reuseaddr,fork OPEN:/dev/null & PIDS+=("$!")
sleep 0.3; MB=32; t0=$(date +%s%N)
in_ns "$NS_lanc" sh -c "dd if=/dev/zero bs=64k count=$((MB * 16)) 2>/dev/null | timeout 60 socat -u - TCP:172.30.0.1:5002,tos=0x1c"
rc=$?; t1=$(date +%s%N)
if [ $rc = 0 ]; then ms=$(( (t1 - t0) / 1000000 )); pass "LAN (marked) -> remote network, full mode: ${MB} MiB in ${ms} ms = $(( MB * 8 * 1024 * 1024 / 1000 / ms )) Mbit/s (both ends on one board)"
else fail "transfer through the client tunnel (rc $rc)"; fi
echo "      router wgd: $(grep -E 'VmRSS' /proc/$RPID/status | tr -s ' \n' ' ')"

# --- off, cleanup --------------------------------------------------------------------------------------
client_cfg full true '"0.0.0.0/0"' false > "$TMP/router.toml"; hup_router
waitfor 5 "enabled = false: the client stops" sh -c "grep -q '\"state\": \"disabled\"' '$TMP/run-r/status.json' || grep -q 'SIGHUP: client client wgc0 .*disabled' '$TMP/router2.log'"
sleep 1
check "  its routes are gone, the kill switch too" 0 sh -c '[ -z "$(ip route show proto 83)" ]'
check "  wgc0 is gone; wg0 stays" 0 sh -c '! ip link show wgc0 && ip link show wg0'
cp "$TMP/server-only.toml" "$TMP/router.toml"; hup_router; sleep 1
check "[client] removed: status.json has no client part (as before)" 1 grep -q '"client"' "$TMP/run-r/status.json"
ip route add unreachable 0.0.0.0/0 tos 0x1c metric 4294967295 proto 83
out=$("$WGD" client-cleanup 2>&1)
case "$out" in "removed 1 VPN client route(s)") pass "wgd client-cleanup removes a leftover kill switch";; *) fail "client-cleanup: $out";; esac

echo "== $FAILS failure(s)"
exit "$FAILS"
