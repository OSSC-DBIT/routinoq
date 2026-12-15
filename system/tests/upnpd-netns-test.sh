#!/usr/bin/env bash
# upnpd-netns-test: upnpd (UPnP IGD + NAT-PMP + PCP) end to end on the board's real kernel, WITHOUT root and
# without touching the board's network. Everything runs in throwaway user + network + mount + pid namespaces
# with a private sysfs; nft and conntrack work inside them.
#
#   bash upnpd-netns-test.sh [UPNPD] [NETBENCH]        (defaults ~/bin/sbx/upnpd ~/bin/sbx/netbench)
#
#   lanc (LAN client 10.42.0.105 + .106) lanc0 --veth-- wlan0  10.42.0.1/24 ┐
#   guest (10.43.0.50)                   gst0  --veth-- wlan0g 10.43.0.1/24 ├ ROUTER (upnpd, test firewall)
#   wan ("the server" 10.55.0.1)          up0  --veth-- usb0   10.55.0.23   ┘ + enx0a1b2c3d4e5f (failover)
# The router's firewall here is a minimal stand-in for rfw (forward policy drop; LAN out; from the WAN only
# `ct status dnat` towards the LAN): the snippet rfw needs is in crates/upnpd/README.md.
# Checked: the generated table loads (nft -c), SSDP discovery on the LAN only (not guest, not WAN), the
# description, NAT-PMP and PCP mappings with real connections from the WAN to the client's listeners, every
# SOAP action, the secure-mode refusals (another client's address, PCP address mismatch and THIRD_PARTY,
# low ports, the router's own ports, per-client limit), lease expiry, deletes, following the WAN, rate
# limiting, SIGTERM cleanup, and silence when disabled.
# netbench provides the clients (natpmp, pcp, upnp-call, ssdp-search, pmp-flood): there is no natpmpc/upnpc
# on the board. Each check prints PASS/FAIL; exit status = number of FAILs. The test runs in its own PID
# namespace too, so nothing it started can outlive it.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
UPNPD=${1:-$HOME/bin/sbx/upnpd}
NB=${2:-$HOME/bin/sbx/netbench}
if [ -z "${UPNPD_NETNS_INNER:-}" ]; then
  # this namespace is the router; it gets its own sysfs (upnpd reads /sys/class/net/IFACE/{ifindex,flags,operstate})
  exec env UPNPD_NETNS_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc --mount \
    sh -c 'mount -t sysfs sysfs /sys && exec bash "$0" "$@"' "$0" "$UPNPD" "$NB"
fi

TMP=$(mktemp -d)
PIDS=()
cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; sleep 0.3; rm -rf "$TMP"; }
trap cleanup EXIT
FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
check() { # check "description" expected(0=works,1=fails) command...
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
has() { # has "description" PATTERN command...: the command's output matches PATTERN (extended regex)
  local d=$1 pat=$2 out; shift 2; out=$("$@" 2>&1)
  if echo "$out" | grep -Eq -- "$pat"; then pass "$d"; else fail "$d: got: $(echo "$out" | tr '\n' ' ' | cut -c1-260)"; fi
}
lacks() {
  local d=$1 pat=$2 out; shift 2; out=$("$@" 2>&1)
  if echo "$out" | grep -Eq -- "$pat"; then fail "$d: got: $(echo "$out" | tr '\n' ' ' | cut -c1-260)"; else pass "$d"; fi
}
lan() { in_ns "$NS_lanc" "$NB" "$@"; }            # netbench in the LAN client
nb105() { local c=$1; shift; lan "$c" 10.42.0.1 "$@" --src 10.42.0.105; }
soap() { lan upnp-call 10.42.0.1:5000 "$@"; }
table() { nft list table ip rustino_upnp 2>&1; }
listen_tcp() { # listen_tcp PORT: a TCP service in the LAN client that logs each peer
  in_ns "$NS_lanc" socat -u "TCP-LISTEN:$1,bind=10.42.0.105,reuseaddr,fork" SYSTEM:"echo \$SOCAT_PEERADDR >> $TMP/peers-$1" &
  PIDS+=("$!")
}
from_wan() { in_ns "$NS_wan" timeout 4 socat -u OPEN:/dev/null "TCP:$1:$2,connect-timeout=3"; }

for f in "$UPNPD" "$NB"; do [ -e "$f" ] || { echo "missing $f"; exit 99; }; done
command -v nft >/dev/null || { echo "nft is missing"; exit 99; }
echo "upnpd: $("$UPNPD" --version)   kernel: $(uname -r)   $(nft --version 2>&1)"

# --- topology -------------------------------------------------------------------------------------
ip link set lo up
peer wan; peer lanc; peer guest
ip link add usb0 type veth peer name up0;      ip link set up0 netns "$NS_wan"
ip link add enx0a1b2c3d4e5f type veth peer name up1; ip link set up1 netns "$NS_wan"
ip link add wlan0 type veth peer name lanc0;   ip link set lanc0 netns "$NS_lanc"
ip link add wlan0g type veth peer name gst0;   ip link set gst0 netns "$NS_guest"
ip addr add 10.55.0.23/24 dev usb0; ip link set usb0 up
ip addr add 10.56.0.23/24 dev enx0a1b2c3d4e5f; ip link set enx0a1b2c3d4e5f up
ip route add default via 10.55.0.1 dev usb0
ip addr add 10.42.0.1/24 dev wlan0; ip link set wlan0 up
ip addr add 10.43.0.1/24 dev wlan0g; ip link set wlan0g up
sysctl -q -w net.ipv4.ip_forward=1
in_ns "$NS_wan" sh -c 'ip link set lo up; ip addr add 10.55.0.1/24 dev up0; ip link set up0 up
  ip addr add 10.56.0.1/24 dev up1; ip link set up1 up
  ip route add 10.42.0.0/24 via 10.55.0.23'      # so the WAN can even try to reach the LAN side directly
in_ns "$NS_lanc" sh -c 'ip link set lo up; ip addr add 10.42.0.105/24 dev lanc0; ip addr add 10.42.0.106/24 dev lanc0
  ip link set lanc0 up; ip route add default via 10.42.0.1'
in_ns "$NS_guest" sh -c 'ip link set lo up; ip addr add 10.43.0.50/24 dev gst0; ip link set gst0 up; ip route add default via 10.43.0.1'
# the rfw stand-in: forward policy drop, LAN out, from the WAN only what upnpd DNATed
nft -f - <<'EOF'
table inet testfw {
	chain forward {
		type filter hook forward priority filter; policy drop;
		ct state established,related accept
		iifname "wlan0" accept
		iifname "usb0" ct status dnat oifname "wlan0" accept
		iifname "enx*" ct status dnat oifname "wlan0" accept
	}
}
EOF
[ $? = 0 ] && pass "test firewall (rfw stand-in with ct status dnat) loaded" || fail "test firewall load"
listen_tcp 8080; listen_tcp 6000; listen_tcp 8081
in_ns "$NS_lanc" socat -u UDP-RECV:9000,bind=10.42.0.105 OPEN:"$TMP/udp-9000",creat,append & PIDS+=("$!")
sleep 0.3

# --- config and the generated table ---------------------------------------------------------------------
mkdir -p "$TMP/run"
cat > "$TMP/upnp.toml" <<EOF
enabled = true
interfaces = ["wlan0"]
wan_interfaces = ["usb0", "enx*"]
max_per_client = 4
min_lease_s = 1
max_lease_s = 600
rate_limit_per_s = 50
rate_limit_burst = 100
EOF
check "upnpd --check-config upnp.toml" 0 "$UPNPD" --check-config "$TMP/upnp.toml"
printf 'enabled = true\ninterfaces = ["usb0"]\n' > "$TMP/bad.toml"
check "  serving the WAN interface is refused" 1 "$UPNPD" --check-config "$TMP/bad.toml"
out=$("$UPNPD" ruleset usb0 | nft -c -f - 2>&1) && pass "the generated table passes nft -c" || fail "nft -c on upnpd's ruleset: $out"

# --- start --------------------------------------------------------------------------------------------
start() { RUNTIME_DIRECTORY=$TMP/run "$UPNPD" --config "$1" >> "$TMP/upnpd.log" 2>&1 & UPID=$!; PIDS+=("$UPID"); }
start "$TMP/upnp.toml"
waitfor 6 "upnpd ready, serving wlan0" grep -q "upnpd ready: serving \[wlan0\], wan usb0" "$TMP/upnpd.log"
has "table ip rustino_upnp: DNAT maps on usb0" 'iifname "usb0" dnat ip to tcp dport map @tcp_fwd' table
check "  rfw's own table name is untouched (no table inet rustino created)" 1 nft list table inet rustino

# --- discovery and description: LAN only ----------------------------------------------------------------
has "SSDP: the LAN client finds the IGD" "LOCATION http://10.42.0.1:5000/rootDesc.xml" lan ssdp-search urn:schemas-upnp-org:device:InternetGatewayDevice:1 --src 10.42.0.105
has "  ssdp:all lists the WANIPConnection service" "ST urn:schemas-upnp-org:service:WANIPConnection:1" lan ssdp-search ssdp:all --src 10.42.0.105
has "  a unicast M-SEARCH to 10.42.0.1 is answered too" "rootdevice" lan ssdp-search upnp:rootdevice --to 10.42.0.1 --src 10.42.0.105
has "  the guest network gets no answer" "0 answer" in_ns "$NS_guest" "$NB" ssdp-search ssdp:all --src 10.43.0.50 --timeout 1500
has "  the WAN gets no answer (unicast to 10.55.0.23)" "0 answer" in_ns "$NS_wan" "$NB" ssdp-search ssdp:all --to 10.55.0.23 --timeout 1500
desc=$(in_ns "$NS_lanc" sh -c 'printf "GET /rootDesc.xml HTTP/1.1\r\nHost: 10.42.0.1:5000\r\n\r\n" | timeout 4 socat -t3 - TCP:10.42.0.1:5000')
case "$desc" in *"200 OK"*"urn:schemas-upnp-org:service:WANIPConnection:1"*"/ctl/IPConn"*) pass "rootDesc.xml from the LAN";;
  *) fail "rootDesc.xml: $(echo "$desc" | head -3 | tr '\n' '|')";; esac
check "  the HTTP server is not reachable from the WAN (bound to wlan0)" 1 from_wan 10.42.0.1 5000
check "  nor from the guest network" 1 in_ns "$NS_guest" timeout 4 socat -u OPEN:/dev/null TCP:10.43.0.1:5000,connect-timeout=3
has "  NAT-PMP is silent towards the WAN" "no answer" in_ns "$NS_wan" "$NB" natpmp 10.55.0.23 addr

# --- NAT-PMP ---------------------------------------------------------------------------------------------
has "NAT-PMP: external address 10.55.0.23" "result 0 .*external 10.55.0.23" nb105 natpmp addr
check "before any mapping the WAN cannot reach 10.55.0.23:8080" 1 from_wan 10.55.0.23 8080
has "NAT-PMP: map TCP 8080 -> 10.42.0.105:8080 for 120 s" "result 0 .*internal 8080 external 8080 lifetime 120" nb105 natpmp map tcp 8080 8080 120
has "  the DNAT element is in upnpd's map" "8080 : 10.42.0.105 . 8080" table
check "  a connection from the WAN to 10.55.0.23:8080 reaches the client's listener" 0 from_wan 10.55.0.23 8080
sleep 0.3
check "  the client sees the WAN host's real address (no SNAT)" 0 grep -qx 10.55.0.1 "$TMP/peers-8080"
has "  the same request again refreshes it (same external port)" "external 8080 lifetime 120" nb105 natpmp map tcp 8080 8080 120
has "NAT-PMP: internal port 80 (below 1024) is refused (result 2)" "result 2" nb105 natpmp map tcp 80 8090 120
has "NAT-PMP: asking for external 22 (the router's SSH) gets another port" "result 0 .*internal 8081 external 8081" nb105 natpmp map tcp 8081 22 120
check "  ... and the router's port 22 is not DNATed" 1 sh -c "nft list table ip rustino_upnp | grep -q '22 : '"

# --- PCP ---------------------------------------------------------------------------------------------------
has "PCP: MAP UDP 9000 -> 10.42.0.105:9000" "result 0 \(SUCCESS\) lifetime 120 .*external 10.55.0.23:9000" nb105 pcp map udp 9000 9000 120
in_ns "$NS_wan" sh -c 'echo hello-udp | socat -u - UDP-SENDTO:10.55.0.23:9000'
sleep 0.5
check "  a UDP datagram from the WAN reaches the client" 0 grep -q hello-udp "$TMP/udp-9000"
has "PCP: client field 10.42.0.106 from 10.42.0.105 -> ADDRESS_MISMATCH" "ADDRESS_MISMATCH" nb105 pcp map tcp 7000 7000 120 --client 10.42.0.106
has "PCP: THIRD_PARTY for 10.42.0.106 -> NOT_AUTHORIZED" "NOT_AUTHORIZED" nb105 pcp map tcp 7000 7000 120 --third-party 10.42.0.106
has "PCP: refresh with another nonce -> NOT_AUTHORIZED" "NOT_AUTHORIZED" nb105 pcp map udp 9000 9000 120 --nonce 7

# --- UPnP IGD (SOAP) ----------------------------------------------------------------------------------------
ADD="NewRemoteHost= NewExternalPort=6000 NewProtocol=TCP NewInternalPort=6000 NewEnabled=1 NewPortMappingDescription=netns-test NewLeaseDuration=0"
# shellcheck disable=SC2086
has "SOAP AddPortMapping for another client (10.42.0.106) -> 718" "500 errorCode=718" soap AddPortMapping $ADD NewInternalClient=10.42.0.106
check "  nothing was mapped for 10.42.0.106" 1 sh -c "nft list table ip rustino_upnp | grep -q 10.42.0.106"
# shellcheck disable=SC2086
has "SOAP AddPortMapping TCP 6000 -> 10.42.0.105 (lease 0 = permanent, capped)" "^200" soap AddPortMapping $ADD NewInternalClient=10.42.0.105
has "  GetSpecificPortMappingEntry: the client, the description, lease capped at 600 s" "NewInternalClient=10.42.0.105 .*NewPortMappingDescription=netns-test NewLeaseDuration=(600|599)" \
  soap GetSpecificPortMappingEntry NewRemoteHost= NewExternalPort=6000 NewProtocol=TCP
has "  GetGenericPortMappingEntry 0" "^200 .*NewExternalPort=" soap GetGenericPortMappingEntry NewPortMappingIndex=0
has "  GetGenericPortMappingEntry 99 -> 713" "errorCode=713" soap GetGenericPortMappingEntry NewPortMappingIndex=99
has "  GetExternalIPAddress" "NewExternalIPAddress=10.55.0.23" soap GetExternalIPAddress
has "  GetStatusInfo" "NewConnectionStatus=Connected" soap GetStatusInfo
has "  GetConnectionTypeInfo" "NewConnectionType=IP_Routed" soap GetConnectionTypeInfo
has "  GetNATRSIPStatus" "NewNATEnabled=1" soap GetNATRSIPStatus
has "  WANCommonInterfaceConfig GetCommonLinkProperties" "NewPhysicalLinkStatus=Up" soap GetCommonLinkProperties --path /ctl/CmnIfCfg --service urn:schemas-upnp-org:service:WANCommonInterfaceConfig:1
has "  AddAnyPortMapping is IGD v2 only -> 401 on this v1 device" "errorCode=401" soap AddAnyPortMapping NewRemoteHost= NewExternalPort=0 NewProtocol=TCP NewInternalPort=6100 NewInternalClient=10.42.0.105 NewEnabled=1 NewPortMappingDescription=x NewLeaseDuration=0
check "  the WAN reaches 10.42.0.105:6000 through the mapping" 0 from_wan 10.55.0.23 6000
has "  status.json lists the mapping with its (escaped) description" '"description": "netns-test"' cat "$TMP/run/status.json"
has "SOAP DeletePortMapping TCP 6000" "^200" soap DeletePortMapping NewRemoteHost= NewExternalPort=6000 NewProtocol=TCP
lacks "  the element is gone" "6000 : 10.42.0.105" table
has "  deleting it again -> 714 NoSuchEntryInArray" "errorCode=714" soap DeletePortMapping NewRemoteHost= NewExternalPort=6000 NewProtocol=TCP

# --- limits, expiry, deletes ----------------------------------------------------------------------------------
# 10.42.0.105 now holds TCP 8080, TCP 8081, UDP 9000 (max_per_client = 4)
has "per-client limit: the 4th mapping is granted" "result 0" nb105 natpmp map udp 9100 9100 600
has "  the 5th is refused (NAT-PMP result 4, out of resources)" "result 4" nb105 natpmp map udp 9101 9101 600
has "  another client (10.42.0.106) still gets one" "result 0" lan natpmp 10.42.0.1 map udp 9200 9200 600 --src 10.42.0.106
has "NAT-PMP delete (lifetime 0) of UDP 9100" "result 0 .*external 0 lifetime 0" nb105 natpmp map udp 9100 0 0
has "a 2 s lease (UDP 7100)" "lifetime 2" nb105 natpmp map udp 7100 7100 2
has "  is in the table" "7100 : 10.42.0.105 . 7100" table
waitfor 6 "  and expires by itself" sh -c "! nft list table ip rustino_upnp | grep -q '7100 :'"
waitfor 6 "  status.json counts it as expired" grep -Eq '"expired": [1-9]' "$TMP/run/status.json"
has "NAT-PMP delete TCP 8080" "result 0" nb105 natpmp map tcp 8080 0 0
check "  the WAN can no longer reach 10.55.0.23:8080" 1 from_wan 10.55.0.23 8080
has "the router itself gets no answer (its requests come over lo, not wlan0)" "no answer" "$NB" natpmp 10.42.0.1 addr

# --- the WAN moves -----------------------------------------------------------------------------------------
ip route del default via 10.55.0.1 dev usb0
ip route add default via 10.56.0.1 dev enx0a1b2c3d4e5f
waitfor 8 "default route moved: the DNAT chain follows to enx0a1b2c3d4e5f" sh -c "nft list table ip rustino_upnp | grep -q 'iifname \"enx0a1b2c3d4e5f\"'"
has "  mappings are kept (UDP 9000 still mapped)" "9000 : 10.42.0.105 . 9000" table
has "  NAT-PMP reports the new external address" "external 10.56.0.23" nb105 natpmp addr

# --- rate limiting -----------------------------------------------------------------------------------------
out=$(nb105 pmp-flood 400); n=$(echo "$out" | sed -E 's/.* ([0-9]+) answered/\1/')
if [ "${n:-400}" -lt 400 ] && [ "${n:-0}" -gt 0 ]; then pass "rate limit: $out (burst 100)"; else fail "rate limit: $out"; fi

# --- stop and disabled ------------------------------------------------------------------------------------
echo "      upnpd: $(grep -E 'VmRSS|VmHWM' /proc/$UPID/status | tr -s ' \n' ' ')"
kill -TERM "$UPID"
waitfor 5 "SIGTERM: upnpd exits" sh -c "! kill -0 $UPID"
check "  table ip rustino_upnp is removed" 1 nft list table ip rustino_upnp
check "  status.json: stopped" 0 grep -q '"state": "stopped"' "$TMP/run/status.json"
sed 's/^enabled = true/enabled = false/' "$TMP/upnp.toml" > "$TMP/off.toml"
start "$TMP/off.toml"
waitfor 5 "disabled: upnpd idles" grep -q "disabled in" "$TMP/upnpd.log"
has "  NAT-PMP gets no answer" "no answer" nb105 natpmp addr
has "  SSDP gets no answer" "0 answer" lan ssdp-search ssdp:all --src 10.42.0.105 --timeout 1500
check "  no table" 1 nft list table ip rustino_upnp
kill -TERM "$UPID" 2>/dev/null
grep -E "mapped|refused|expired" "$TMP/upnpd.log" | head -12 | sed 's/^/      log: /'

echo "== $FAILS failure(s)"
exit "$FAILS"
