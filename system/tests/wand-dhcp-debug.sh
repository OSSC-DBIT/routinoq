#!/usr/bin/env bash
# wand-dhcp-debug: one upstream (dnsmasq) + wand with WAND_DEBUG=1 in throwaway namespaces; keeps the
# logs in /tmp/wand-dbg for inspection. No root needed.   bash wand-dhcp-debug.sh [WAND] [SECONDS]
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
WAND=${1:-$HOME/bin/wand/wand}; SECS=${2:-12}
if [ -z "${INNER:-}" ]; then exec env INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc bash "$0" "$WAND" "$SECS"; fi
D=/tmp/wand-dbg; rm -rf "$D"; mkdir -p "$D/run" "$D/state"
ip link set lo up
sysctl -q -w net.ipv4.ping_group_range="0 2147483647"
unshare --net sleep 100000 & UP=$!; sleep 0.2
ip link add usb0 type veth peer name up1; ip link set up1 netns "$UP"
nsenter -t "$UP" -n sh -c 'ip link set lo up; ip addr add 10.55.0.1/24 dev up1; ip link set up1 up; ip addr add 1.1.1.1/32 dev lo'
nsenter -t "$UP" -n dnsmasq --no-daemon --user=root --port=0 --interface=up1 --bind-interfaces \
  --dhcp-range=10.55.0.10,10.55.0.50,2m --dhcp-option=6,10.55.0.1 --dhcp-leasefile="$D/leases" \
  --pid-file="$D/dnsmasq.pid" --log-facility="$D/dnsmasq.log" --log-dhcp > "$D/dnsmasq.out" 2>&1 &
DM=$!
nsenter -t "$UP" -n tcpdump --version >/dev/null 2>&1 && { nsenter -t "$UP" -n tcpdump -n -i up1 -c 20 -w "$D/up1.pcap" >/dev/null 2>&1 & TD=$!; }
cat > "$D/wan.toml" <<EOF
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
resolv_conf = "$D/resolv.conf"
EOF
RUNTIME_DIRECTORY=$D/run STATE_DIRECTORY=$D/state WAND_DEBUG=1 "$WAND" --config "$D/wan.toml" > "$D/wand.log" 2>&1 &
W=$!
sleep "$SECS"
ip -4 addr show usb0 > "$D/addr.txt"; ip -4 route > "$D/route.txt"
nsenter -t "$UP" -n ip -s link show up1 > "$D/up1-stats.txt"; ip -s link show usb0 > "$D/usb0-stats.txt"
kill "$W"; sleep 1; kill "$DM" "$UP" 2>/dev/null; [ -n "${TD:-}" ] && kill "$TD" 2>/dev/null
echo done
