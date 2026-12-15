#!/usr/bin/env bash
# sqmd-netns-test: sqmd (smart queue management) end to end on the board's real kernel, WITHOUT root and
# without touching the board's network. Everything runs in throwaway user + network + mount + pid
# namespaces with a private sysfs: the WAN is a veth pair, the "internet" is another namespace.
#
#   bash sqmd-netns-test.sh [SQMD] [NETBENCH]          (defaults ~/bin/sbx/sqmd ~/bin/sbx/netbench)
#
#   ROUTER (this namespace) usb0 10.55.0.23/24 --veth-- up0 10.55.0.1  wan  ("the server", bulk sink/source)
#   ROUTER                  enx0a1b2c3d4e5f 10.56.0.23 --veth-- up1 10.56.0.1  wan  (the failover WAN)
# Checked: cake (or the htb + fq_codel fallback) on usb0 egress with the configured rate and options as
# `tc -d` decodes them, the ingress qdisc + mirred redirect to the ifb with cake (or the fallback) there,
# bulk TCP uploads and downloads shaped to roughly the configured rates while a parallel ping stays fast,
# status.json / `sqmd status`, following the default route to another WAN interface, SIGHUP reload,
# disable, cleanup on SIGTERM and after a SIGKILL.
#
# Kernel modules: without root nothing can be loaded explicitly (no modprobe). The kernel may still load
# sch_cake / ifb / act_mirred / cls_matchall by itself on the first request; if it cannot, sqmd falls back
# (htb + fq_codel, or upload-only without an ifb) and says so in status.json. Those parts then print SKIP
# (not FAIL) and the fallback is checked instead. `sqmd probe` (run first) shows what the kernel has.
# Each check prints PASS/FAIL/SKIP; exit status = number of FAILs. The test runs in its own PID namespace
# too, so nothing it started can outlive it.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
SQMD=${1:-$HOME/bin/sbx/sqmd}
NB=${2:-$HOME/bin/sbx/netbench}
if [ -z "${SQMD_NETNS_INNER:-}" ]; then
  echo "== kernel support (before entering the namespaces):"
  "$SQMD" probe 2>&1 | sed 's/^/      /'
  # this namespace is the router; it gets its own sysfs (sqmd reads /sys/class/net/IFACE/{ifindex,ifalias})
  exec env SQMD_NETNS_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc --mount \
    sh -c 'mount -t sysfs sysfs /sys && exec bash "$0" "$@"' "$0" "$SQMD" "$NB"
fi

TMP=$(mktemp -d)
PIDS=()
cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; sleep 0.3; rm -rf "$TMP"; }
trap cleanup EXIT
FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
skip() { echo "SKIP  $1"; }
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
has() { # has "description" PATTERN command...: the command's output contains PATTERN (extended regex)
  local d=$1 pat=$2 out; shift 2; out=$("$@" 2>&1)
  if echo "$out" | grep -Eq -- "$pat"; then pass "$d"; else fail "$d: got: $(echo "$out" | tr '\n' ' ' | cut -c1-240)"; fi
}
lacks() { # lacks "description" PATTERN command...
  local d=$1 pat=$2 out; shift 2; out=$("$@" 2>&1)
  if echo "$out" | grep -Eq -- "$pat"; then fail "$d: got: $(echo "$out" | tr '\n' ' ' | cut -c1-240)"; else pass "$d"; fi
}
st() { cat "$TMP/run/status.json" 2>/dev/null; }
field() { st | grep -m1 "\"$1\":" | sed -E 's/.*": *"?([^",]*)"?,?$/\1/'; } # first occurrence of a top-level-ish key
# transfer DIR KBYTES: bulk TCP through the shaper; prints Mbit/s. up = router -> wan (usb0 egress),
# down = wan -> router (usb0 ingress -> ifb). linger: close() waits until the peer has acknowledged
# everything, so the time is the delivery time, not the time to fill the socket buffer.
transfer() {
  local dir=$1 kb=$2 t0 t1 rc
  t0=$(now_ms)
  if [ "$dir" = up ]; then
    dd if=/dev/zero bs=1k count="$kb" 2>/dev/null | timeout 60 socat -u - TCP:"$WAN_IP":5001,connect-timeout=3,linger=30; rc=$?
  else
    in_ns "$NS_wan" sh -c "dd if=/dev/zero bs=1k count=$kb 2>/dev/null | timeout 60 socat -u - TCP:$ROUTER_IP:5002,connect-timeout=3,linger=30"; rc=$?
  fi
  t1=$(now_ms)
  [ $rc = 0 ] || { echo 0; return 1; }
  echo $(( kb * 8 * 1024 / (t1 - t0) / 1000 ))   # kbit*1024/ms/1000 = Mbit/s
}
avg_ping() { # avg_ping TARGET COUNT: average RTT in whole ms
  ping -n -q -i 0.2 -c "$2" -W 2 "$1" 2>/dev/null | awk -F/ '/^rtt|^round-trip/ { printf "%d", $5 + 0.5 }'
}

for f in "$SQMD" "$NB"; do [ -e "$f" ] || { echo "missing $f"; exit 99; }; done
command -v tc >/dev/null || { echo "tc (iproute2) is missing"; exit 99; }
echo "sqmd: $("$SQMD" --version)   kernel: $(uname -r)   $(tc -V 2>&1 | head -1)"

# --- topology -------------------------------------------------------------------------------------
ip link set lo up
peer wan
ip link add usb0 type veth peer name up0; ip link set up0 netns "$NS_wan"
ip link add enx0a1b2c3d4e5f type veth peer name up1; ip link set up1 netns "$NS_wan"
ROUTER_IP=10.55.0.23; WAN_IP=10.55.0.1
ip addr add $ROUTER_IP/24 dev usb0; ip link set usb0 up
ip addr add 10.56.0.23/24 dev enx0a1b2c3d4e5f; ip link set enx0a1b2c3d4e5f up
ip route add default via $WAN_IP dev usb0
in_ns "$NS_wan" sh -c 'ip link set lo up; ip addr add 10.55.0.1/24 dev up0; ip link set up0 up
  ip addr add 10.56.0.1/24 dev up1; ip link set up1 up'
socat -u TCP-LISTEN:5002,bind=$ROUTER_IP,reuseaddr,fork OPEN:/dev/null & PIDS+=("$!")
in_ns "$NS_wan" socat -u TCP-LISTEN:5001,reuseaddr,fork OPEN:/dev/null & PIDS+=("$!")
sleep 0.3
echo "      before sqmd: $(tc qdisc show dev usb0 | head -1)"

# --- config -----------------------------------------------------------------------------------------
UP=20000; DOWN=10000
mkdir -p "$TMP/run"
cat > "$TMP/sqm.toml" <<EOF
enabled = true
wan_interfaces = ["usb0", "enx*"]
download_kbit = $DOWN
upload_kbit = $UP
diffserv = "diffserv4"
ifb = "ifb4wan"
EOF
check "sqmd --check-config sqm.toml" 0 "$SQMD" --check-config "$TMP/sqm.toml"
printf 'enabled = true\ndownload_kbit = 5\n' > "$TMP/bad.toml"
check "  a 5 kbit/s rate is refused" 1 "$SQMD" --check-config "$TMP/bad.toml"
printf 'ifb = "enx0"\n' > "$TMP/bad2.toml"
check "  an ifb name matching the WAN patterns is refused" 1 "$SQMD" --check-config "$TMP/bad2.toml"

# --- start --------------------------------------------------------------------------------------------
start() { RUNTIME_DIRECTORY=$TMP/run "$SQMD" --config "$TMP/sqm.toml" >> "$TMP/sqmd.log" 2>&1 & SPID=$!; PIDS+=("$SPID"); }
start
waitfor 8 "sqmd shapes usb0" grep -q "shaping usb0" "$TMP/sqmd.log"
waitfor 6 "status.json says active on usb0" sh -c "grep -q '\"state\": \"active\"' '$TMP/run/status.json' && grep -q '\"interface\": \"usb0\"' '$TMP/run/status.json'"
grep -E "shaping|cake not|not shaped" "$TMP/sqmd.log" | sed 's/^/      log: /'
MODE=$(field mode)
INGRESS_NOTE=$(st | grep -m1 '"ingress_note"' | sed -E 's/.*: *//; s/,$//')
echo "      mode: $MODE   ingress note: $INGRESS_NOTE"
echo "      $(tc -d qdisc show dev usb0 | tr '\n' ' ' | cut -c1-230)"

# --- upload side (usb0 egress) -------------------------------------------------------------------------
if [ "$MODE" = cake ]; then
  has "cake is the root qdisc of usb0 (handle 5351:)" "qdisc cake 5351: root" tc qdisc show dev usb0
  has "  bandwidth 20Mbit, as configured" "bandwidth 20Mbit" tc -d qdisc show dev usb0
  has "  diffserv4 dual-srchost nat (per-host fairness behind NAT)" "diffserv4 dual-srchost nat" tc -d qdisc show dev usb0
  has "  nowash, no-ack-filter on upload" "nowash no-ack-filter" tc -d qdisc show dev usb0
  has "  rtt 100ms, ethernet framing: overhead 38 mpu 84" "rtt 100ms.*overhead 38 mpu 84" tc -d qdisc show dev usb0
else
  skip "cake on usb0: the kernel refused sch_cake ($(field fallback_reason)); checking the fallback instead"
  has "fallback: htb root 5351: on usb0" "qdisc htb 5351: root" tc qdisc show dev usb0
  has "  fq_codel 5352: under class 5351:1" "qdisc fq_codel 5352: parent 5351:1" tc qdisc show dev usb0
  has "  htb class rate 20Mbit ceil 20Mbit" "class htb 5351:1 .*rate 20Mbit ceil 20Mbit" tc -d class show dev usb0
  has "  status.json names the reason" '"fallback_reason": "cake' st
fi

# --- download side (usb0 ingress -> ifb4wan) ------------------------------------------------------------
INGRESS=0
if echo "$INGRESS_NOTE" | grep -q null; then
  INGRESS=1
  has "ingress qdisc ffff: on usb0" "qdisc ingress ffff: parent ffff:fff1" tc qdisc show dev usb0 ingress
  has "  filter: redirect everything to ifb4wan (mirred)" "Egress Redirect to device ifb4wan" tc filter show dev usb0 ingress
  has "  the filter is matchall (or u32 when the kernel has no cls_matchall)" "^filter .*(matchall|u32)" tc filter show dev usb0 ingress
  check "ifb4wan exists, is up, and carries sqmd's alias" 0 sh -c 'ip link show ifb4wan | grep -q ",UP" && [ "$(cat /sys/class/net/ifb4wan/ifalias)" = sqmd ]'
  if [ "$MODE" = cake ]; then
    has "  cake on ifb4wan: bandwidth 10Mbit" "qdisc cake 5351: root.*bandwidth 10Mbit" tc -d qdisc show dev ifb4wan
    has "  download options: dual-dsthost nat wash ingress" "dual-dsthost nat wash ingress" tc -d qdisc show dev ifb4wan
  else
    has "  htb + fq_codel on ifb4wan, rate 10Mbit" "class htb 5351:1 .*rate 10Mbit" tc -d class show dev ifb4wan
  fi
else
  skip "download shaping: sqmd reports $INGRESS_NOTE (no ifb / act_mirred without root?)"
  lacks "  and leaves no half setup (no ingress qdisc on usb0)" "ingress ffff:" tc qdisc show dev usb0 ingress
fi

# --- shaping in action ----------------------------------------------------------------------------------
base=$(avg_ping $WAN_IP 10)
echo "      idle ping to the wan host: ${base:-?} ms"
avg_ping $WAN_IP 25 > "$TMP/ping-up" & PP=$!
mbit=$(transfer up 12288)
wait "$PP"; lat=$(cat "$TMP/ping-up")
if [ "${mbit:-0}" -ge 10 ] && [ "${mbit:-0}" -le 23 ]; then pass "upload shaped: ${mbit} Mbit/s for 12 MiB (configured 20; 10-23 accepted)"
else fail "upload rate ${mbit} Mbit/s (configured 20)"; fi
if [ -n "$lat" ] && [ "$lat" -le 30 ]; then pass "  ping during the upload stays low: ${lat} ms average (<= 30)"
else fail "  ping during the upload: ${lat:-no answer} ms"; fi
if [ $INGRESS = 1 ]; then
  avg_ping $WAN_IP 25 > "$TMP/ping-down" & PP=$!
  mbit=$(transfer down 6144)
  wait "$PP"; lat=$(cat "$TMP/ping-down")
  if [ "${mbit:-0}" -ge 5 ] && [ "${mbit:-0}" -le 12 ]; then pass "download shaped through ifb4wan: ${mbit} Mbit/s for 6 MiB (configured 10; 5-12 accepted)"
  else fail "download rate ${mbit} Mbit/s (configured 10)"; fi
  if [ -n "$lat" ] && [ "$lat" -le 30 ]; then pass "  ping during the download stays low: ${lat} ms average (<= 30)"
  else fail "  ping during the download: ${lat:-no answer} ms"; fi
else
  skip "download rate (not shaped on this kernel)"
fi
sleep 5.5   # one status interval: counters
has "status.json counts sent bytes on the upload side" '"sent_bytes": [1-9][0-9]{6,}' st
has "sqmd status prints the state and both directions" "active on usb0" env RUNTIME_DIRECTORY="$TMP/run" "$SQMD" status
echo "      $(RUNTIME_DIRECTORY=$TMP/run "$SQMD" status | sed -n '2,4p' | tr '\n' '|' | cut -c1-200)"

# --- the WAN moves (wand failover / NetworkManager) -------------------------------------------------------
ip route del default via $WAN_IP dev usb0
ip route add default via 10.56.0.1 dev enx0a1b2c3d4e5f
waitfor 10 "the default route moved: sqmd follows to enx0a1b2c3d4e5f" grep -q "WAN is now enx0a1b2c3d4e5f" "$TMP/sqmd.log"
waitfor 5 "  root qdisc 5351: on enx0a1b2c3d4e5f" sh -c 'tc qdisc show dev enx0a1b2c3d4e5f | grep -q "5351: root"'
lacks "  and gone from usb0" "5351:" tc qdisc show dev usb0
lacks "  usb0 has no ingress qdisc any more" "ingress ffff:" tc qdisc show dev usb0 ingress
if [ $INGRESS = 1 ]; then
  has "  the redirect to ifb4wan now comes from enx0a1b2c3d4e5f" "Redirect to device ifb4wan" tc filter show dev enx0a1b2c3d4e5f ingress
fi
waitfor 6 "  status.json names the new interface" grep -q '"interface": "enx0a1b2c3d4e5f"' "$TMP/run/status.json"

# --- reload, outside interference, disable -------------------------------------------------------------
sed -i "s/^upload_kbit = .*/upload_kbit = 15000/" "$TMP/sqm.toml"
kill -HUP "$SPID"
if [ "$MODE" = cake ]; then
  waitfor 6 "SIGHUP: the new upload rate (15Mbit) is applied" sh -c 'tc -d qdisc show dev enx0a1b2c3d4e5f | grep -q "bandwidth 15Mbit"'
else
  waitfor 6 "SIGHUP: the new upload rate (15Mbit) is applied" sh -c 'tc -d class show dev enx0a1b2c3d4e5f | grep -q "rate 15Mbit"'
fi
tc qdisc del dev enx0a1b2c3d4e5f root 2>/dev/null
waitfor 40 "someone deletes the root qdisc: sqmd puts it back" sh -c 'tc qdisc show dev enx0a1b2c3d4e5f | grep -q "5351: root"'
printf 'enabled = true\ndownload_kbit = 0\nupload_kbit = 0\n' > "$TMP/bad3.toml"; cp "$TMP/sqm.toml" "$TMP/good.toml"
cp "$TMP/bad3.toml" "$TMP/sqm.toml"; kill -HUP "$SPID"
waitfor 5 "a broken config on reload is refused, the running one kept" grep -q "reload refused" "$TMP/sqmd.log"
check "  still shaping" 0 sh -c 'tc qdisc show dev enx0a1b2c3d4e5f | grep -q "5351: root"'
sed 's/^enabled = true/enabled = false/' "$TMP/good.toml" > "$TMP/sqm.toml"; kill -HUP "$SPID"
waitfor 6 "disabled by reload: shaping removed" sh -c '! tc qdisc show dev enx0a1b2c3d4e5f | grep -q 5351:'
check "  ifb4wan deleted" 1 ip link show ifb4wan
waitfor 6 "  status.json: disabled" grep -q '"state": "disabled"' "$TMP/run/status.json"
cp "$TMP/good.toml" "$TMP/sqm.toml"; kill -HUP "$SPID"
waitfor 6 "enabled again by reload" sh -c 'tc qdisc show dev enx0a1b2c3d4e5f | grep -q "5351: root"'

# --- stop: SIGTERM cleans up; SIGKILL leftovers are cleaned at the next start -----------------------------
kill -TERM "$SPID"
waitfor 5 "SIGTERM: sqmd exits" sh -c "! kill -0 $SPID"
lacks "  no sqmd qdisc left on enx0a1b2c3d4e5f" "5351:|ingress ffff:" sh -c 'tc qdisc show dev enx0a1b2c3d4e5f; tc qdisc show dev enx0a1b2c3d4e5f ingress'
check "  ifb4wan removed" 1 ip link show ifb4wan
check "  status.json: stopped" 0 grep -q '"state": "stopped"' "$TMP/run/status.json"
start
waitfor 8 "restarted" sh -c 'tc qdisc show dev enx0a1b2c3d4e5f | grep -q "5351: root"'
kill -KILL "$SPID"; sleep 0.3
check "  SIGKILL leaves the qdisc behind" 0 sh -c 'tc qdisc show dev enx0a1b2c3d4e5f | grep -q "5351: root"'
sed 's/^enabled = true/enabled = false/' "$TMP/good.toml" > "$TMP/sqm.toml"
start
waitfor 6 "the next start (disabled) removes the leftovers" sh -c '! tc qdisc show dev enx0a1b2c3d4e5f | grep -q 5351: && ! ip link show ifb4wan'
echo "      sqmd: $(grep -E 'VmRSS|VmHWM' /proc/$SPID/status 2>/dev/null | tr -s ' \n' ' ')"
kill -TERM "$SPID" 2>/dev/null

echo "== $FAILS failure(s)"
exit "$FAILS"
