#!/usr/bin/env bash
# mdnsd-netns-test: mdnsd (the mDNS / DNS-SD responder) end to end on the board's real kernel, WITHOUT
# root and without touching the board's network. Everything runs in throwaway user + network namespaces:
# hostname A answers on wlan0, DNS-SD browse (PTR -> SRV/TXT), reverse PTR, QM/QU queries, silence on an
# unconfigured interface and towards off-link sources, an address added and removed, a second mdnsd with
# the same name (it must rename itself), garbage packets, and goodbye packets on SIGTERM.
#
#   bash mdnsd-netns-test.sh [MDNSD] [NETBENCH]        (defaults ~/bin/sbx/mdnsd ~/bin/sbx/netbench)
#
#   ROUTER (this namespace) wlan0  10.42.0.1/24 --veth-- lanc0 10.42.0.105/24  lanc  (LAN client; later
#                                                                             also the second mdnsd)
#   ROUTER                  wlan0g 10.43.0.1/24 --veth-- gst0  10.43.0.50/24   guest (not in mdnsd's config)
# Multicast across veth: a namespace with no default route cannot send to 224.0.0.251 unless it has a
# route for 224.0.0.0/4 or picks the interface itself. netbench --src ADDR binds the source address,
# which makes Linux send the multicast out of the interface owning ADDR; every namespace also gets a
# 224.0.0.0/4 route (netbench --qm/--qu and mdns-listen bind 0.0.0.0:5353 and rely on it). mdnsd binds
# each socket to its interface (SO_BINDTODEVICE) and needs neither.
# netbench --qm/--qu/mdns-listen need port 5353 free in their namespace, so they run in lanc only while
# no mdnsd runs there. Each check prints PASS/FAIL; exit status = number of FAILs. The test runs in its
# own PID namespace too, so nothing it started can outlive it.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
MDNSD=${1:-$HOME/bin/sbx/mdnsd}
NB=${2:-$HOME/bin/sbx/netbench}
if [ -z "${MDNSD_NETNS_INNER:-}" ]; then
  # this namespace is the router; it gets its own sysfs (mdnsd reads /sys/class/net/IFACE/{ifindex,flags,operstate})
  exec env MDNSD_NETNS_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc --mount \
    sh -c 'mount -t sysfs sysfs /sys && exec bash "$0" "$@"' "$0" "$MDNSD" "$NB"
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
# Background jobs call nsenter directly, not through in_ns: "func &" forks a subshell, so $! could
# be that subshell and killing it would leave the program running. nsenter (no PID namespace to
# enter) execs the program, so $! is the program itself.
# queries: legacy unicast from the LAN client / the guest / the router itself
qlan() { in_ns "$NS_lanc" "$NB" mdns-query "$@" --src 10.42.0.105; }
qguest() { in_ns "$NS_guest" "$NB" mdns-query "$@" --src 10.43.0.50; }
qrouter() { "$NB" mdns-query "$@" --src 10.42.0.1; }
has() { local pat=$1 o; shift; o=$("$@" 2>&1) || return 1; grep -qF -- "$pat" <<<"$o"; }        # answered and contains
lacks() { local pat=$1 o; shift; o=$("$@" 2>&1) || return 1; ! grep -qF -- "$pat" <<<"$o"; }    # answered, without
expect() { # expect "description" "output" pattern...: every fixed-string pattern is in the output
  local d=$1 out=$2 p; shift 2
  for p in "$@"; do grep -qF -- "$p" <<<"$out" || { fail "$d: no \"$p\" in: $(tr '\n' '|' <<<"$out")"; return 1; }; done
  pass "$d"
}

for f in "$MDNSD" "$NB"; do [ -x "$f" ] || { echo "missing $f"; exit 99; }; done
echo "mdnsd: $("$MDNSD" --version)   kernel: $(uname -r)"

# --- topology -------------------------------------------------------------------------------------
ip link set lo up
peer lanc; peer guest
# no IPv6 duplicate address detection in these namespaces: link-local addresses are usable at once,
# so mdnsd does not re-probe a second or two after it started (best effort: IPv6 may be off)
for ns in self "$NS_lanc" "$NS_guest"; do
  if [ "$ns" = self ]; then sysctl -q -w net.ipv6.conf.default.accept_dad=0 2>/dev/null
  else in_ns "$ns" sysctl -q -w net.ipv6.conf.default.accept_dad=0 2>/dev/null; fi
done
ip link add wlan0 type veth peer name lanc0;  ip link set lanc0 netns "$NS_lanc"
ip link add wlan0g type veth peer name gst0;  ip link set gst0 netns "$NS_guest"
ip addr add 10.42.0.1/24 dev wlan0;  ip link set wlan0 up
ip addr add 10.43.0.1/24 dev wlan0g; ip link set wlan0g up
ip route add 224.0.0.0/4 dev wlan0
in_ns "$NS_lanc" sh -c 'ip link set lo up; ip addr add 10.42.0.105/24 dev lanc0; ip link set lanc0 up
  ip route add 224.0.0.0/4 dev lanc0'
in_ns "$NS_guest" sh -c 'ip link set lo up; ip addr add 10.43.0.50/24 dev gst0; ip link set gst0 up
  ip route add 224.0.0.0/4 dev gst0'
sleep 0.5
V6=$(ip -6 -o addr show dev wlan0 scope link 2>/dev/null | awk '{print $4}' | cut -d/ -f1 | head -1)
echo "      wlan0: 10.42.0.1/24 ${V6:-(no IPv6)}   wlan0g: 10.43.0.1/24"

# --- config ---------------------------------------------------------------------------------------
services='
[[service]]
name = "{hostname} SSH"
type = "_ssh._tcp"
port = 22

[[service]]
name = "{hostname} Web"
type = "_http._tcp"
port = 80
txt = ["path=/"]'
printf 'hostname = "OSSC"\ninterfaces = ["wlan0"]\n%s\n' "$services" > "$TMP/router.toml"
printf 'hostname = "OSSC"\ninterfaces = ["lanc0"]\n%s\n' "$services" > "$TMP/second.toml"
printf 'interfaces = []\n' > "$TMP/bad.toml"
check "mdnsd --check-config router.toml" 0 "$MDNSD" --check-config "$TMP/router.toml"
check "mdnsd --check-config rejects a bad config" 1 "$MDNSD" --check-config "$TMP/bad.toml"

# --- start: probe, announce, answer ---------------------------------------------------------------
"$MDNSD" --config "$TMP/router.toml" > "$TMP/router.log" 2>&1 & RPID=$!; PIDS+=("$RPID")
waitfor 5 "mdnsd probed and announced OSSC.local on wlan0/ipv4" grep -q "wlan0/ipv4: OSSC.local is ours" "$TMP/router.log"
if [ -n "$V6" ]; then
  waitfor 5 "  and on wlan0/ipv6" grep -q "wlan0/ipv6: OSSC.local is ours" "$TMP/router.log"
fi
echo "      $(grep -m1 'wlan0/ipv4: OSSC.local is ours' "$TMP/router.log" | cut -c1-110)"
check "mdnsd does not use wlan0g (not configured)" 1 grep -q "wlan0g" "$TMP/router.log"

out=$(qlan OSSC.local A 2>&1)
expect "legacy query from the LAN: OSSC.local A 10.42.0.1, TTL capped at 10" "$out" "an OSSC.local A 10.42.0.1 ttl=10"
check "  no cache-flush bit in the legacy reply" 1 grep -q "flush" <<<"$out"
expect "  names match without case: ossc.LOCAL" "$(qlan ossc.LOCAL A 2>&1)" "A 10.42.0.1 ttl="
expect "a program on the router itself gets answers (multicast loopback)" "$(qrouter OSSC.local A 2>&1)" "an OSSC.local A 10.42.0.1"
if [ -n "$V6" ]; then
  expect "AAAA: the interface's link-local address $V6" "$(qlan OSSC.local AAAA 2>&1)" "an OSSC.local AAAA $V6"
else
  expect "AAAA without IPv6: NSEC says there is only A" "$(qlan OSSC.local AAAA 2>&1)" "OSSC.local NSEC OSSC.local A"
fi
expect "reverse PTR: 1.0.42.10.in-addr.arpa -> OSSC.local" "$(qlan 1.0.42.10.in-addr.arpa PTR 2>&1)" \
  "an 1.0.42.10.in-addr.arpa PTR OSSC.local"
check "no answer for a name that is not ours" 1 qlan other.local A --timeout 1000

# --- DNS-SD --------------------------------------------------------------------------------------
expect "DNS-SD: _services._dns-sd._udp lists _ssh._tcp and _http._tcp" "$(qlan _services._dns-sd._udp.local PTR 2>&1)" \
  "PTR _ssh._tcp.local" "PTR _http._tcp.local"
out=$(qlan _ssh._tcp.local PTR 2>&1)
expect "DNS-SD browse _ssh._tcp: instance \"OSSC SSH\" with SRV, TXT and address" "$out" \
  "an _ssh._tcp.local PTR OSSC SSH._ssh._tcp.local" "ar OSSC SSH._ssh._tcp.local SRV 0 0 22 OSSC.local" \
  "ar OSSC SSH._ssh._tcp.local TXT" "ar OSSC.local A 10.42.0.1"
expect "  resolve \"OSSC Web\": SRV port 80" "$(qlan 'OSSC Web._http._tcp.local' SRV 2>&1)" "SRV 0 0 80 OSSC.local"
expect "  and its TXT path=/" "$(qlan 'OSSC Web._http._tcp.local' TXT 2>&1)" 'TXT "path=/"'

# --- real mDNS queries from port 5353 (nothing else holds 5353 in lanc yet) -------------------------
expect "QM query: multicast answer, TTL 120, cache-flush" "$(in_ns "$NS_lanc" "$NB" mdns-query OSSC.local A --qm --src 10.42.0.105 2>&1)" \
  "an OSSC.local A 10.42.0.1 ttl=120 flush"
expect "QU query: answered (unicast or multicast), TTL 120" "$(in_ns "$NS_lanc" "$NB" mdns-query _http._tcp.local PTR --qu --src 10.42.0.105 2>&1)" \
  "an _http._tcp.local PTR OSSC Web._http._tcp.local ttl=4500"

# --- who gets no answer -----------------------------------------------------------------------------
check "no answer on wlan0g (not in mdnsd's interfaces): legacy query" 1 qguest OSSC.local A --timeout 1500
check "no answer on wlan0g: QM query" 1 in_ns "$NS_guest" "$NB" mdns-query OSSC.local A --qm --src 10.43.0.50 --timeout 1500
in_ns "$NS_lanc" ip addr add 192.0.2.7/24 dev lanc0
ip route add 192.0.2.0/24 dev wlan0      # a reply could be routed: the silence must be mdnsd's own check
check "a query from an off-link source (192.0.2.7 on wlan0) is ignored (RFC 6762 §11)" 1 \
  in_ns "$NS_lanc" "$NB" mdns-query OSSC.local A --src 192.0.2.7 --timeout 1500
in_ns "$NS_lanc" ip addr del 192.0.2.7/24 dev lanc0; ip route del 192.0.2.0/24 dev wlan0

# --- garbage --------------------------------------------------------------------------------------
if command -v socat >/dev/null; then
  for i in $(seq 60); do
    head -c $(( (RANDOM % 700) + 1 )) /dev/urandom | in_ns "$NS_lanc" socat -u - UDP4-DATAGRAM:224.0.0.251:5353,bind=10.42.0.105 2>/dev/null
  done
  printf '\0\0\0\0\0\1\0\0\0\0\0\0\300\014\0\1\0\1' | in_ns "$NS_lanc" socat -u - UDP4-DATAGRAM:224.0.0.251:5353,bind=10.42.0.105:40000 2>/dev/null
  check "60 random datagrams and a self-pointing name: mdnsd still running" 0 kill -0 "$RPID"
  expect "  and still answering" "$(qlan OSSC.local A 2>&1)" "an OSSC.local A 10.42.0.1"
else
  echo "      note: socat not installed; garbage-packet check skipped"
fi

# --- an address appears and goes away --------------------------------------------------------------
ip addr add 10.42.0.2/24 dev wlan0
waitfor 6 "new address 10.42.0.2 on wlan0 is probed and answered" has "A 10.42.0.2 " qlan OSSC.local A --timeout 700
nsenter --target "$NS_lanc" --net --mount "$NB" mdns-listen OSSC.local --goodbye --src 10.42.0.105 --timeout 4000 \
  > "$TMP/bye1.out" 2>&1 & L=$!
sleep 0.5
ip addr del 10.42.0.2/24 dev wlan0
wait "$L"; rc=$?
if [ "$rc" = 0 ] && grep -q "OSSC.local A 10.42.0.2 ttl=0" "$TMP/bye1.out"; then pass "removed address: goodbye (TTL 0) for OSSC.local A 10.42.0.2"
else fail "removed address: no goodbye (rc $rc): $(tr '\n' '|' < "$TMP/bye1.out")"; fi
waitfor 3 "  and answers no longer include 10.42.0.2" lacks "10.42.0.2" qlan OSSC.local A --timeout 700
check "  10.42.0.1 is still answered" 0 has "A 10.42.0.1 " qlan OSSC.local A

# --- a second responder with the same name ---------------------------------------------------------
nsenter --target "$NS_lanc" --net --mount "$MDNSD" --config "$TMP/second.toml" > "$TMP/second.log" 2>&1 & M2=$!; PIDS+=("$M2")
waitfor 8 "a second mdnsd named OSSC (on 10.42.0.105) renames itself to OSSC-2" \
  grep -q "lanc0/ipv4: OSSC-2.local is ours" "$TMP/second.log"
if grep -q "OSSC.local is taken" "$TMP/second.log"; then pass "  and logs why: $(grep -m1 'is taken' "$TMP/second.log" | cut -c1-90)"
else fail "  no conflict line in its log: $(head -5 "$TMP/second.log" | tr '\n' '|')"; fi
expect "  OSSC-2.local resolves to the second host" "$(qrouter OSSC-2.local A 2>&1)" "an OSSC-2.local A 10.42.0.105"
expect "  its services follow the new name: \"OSSC-2 SSH\"" "$(qrouter 'OSSC-2 SSH._ssh._tcp.local' SRV 2>&1)" "SRV 0 0 22 OSSC-2.local"
out=$(qlan OSSC.local A 2>&1)
if grep -qF "A 10.42.0.1 " <<<"$out" && ! grep -qF "10.42.0.105" <<<"$out"; then pass "  OSSC.local still means the router (10.42.0.1)"
else fail "  OSSC.local after the conflict: $(tr '\n' '|' <<<"$out")"; fi
check "  the router kept its name (no conflict in its log)" 1 grep -qi "conflict\|is taken" "$TMP/router.log"
kill -TERM "$M2"
waitfor 3 "  second mdnsd stops on SIGTERM" sh -c "! kill -0 $M2"
waitfor 3 "  and says goodbye for OSSC-2.local" grep -q "goodbye sent on" "$TMP/second.log"

# --- goodbye on stop ---------------------------------------------------------------------------------
echo "      router mdnsd: $(grep -E 'VmRSS|VmHWM|Threads' /proc/$RPID/status | tr -s ' \t\n' ' ')"
nsenter --target "$NS_lanc" --net --mount "$NB" mdns-listen OSSC.local --goodbye --src 10.42.0.105 --timeout 5000 \
  > "$TMP/bye2.out" 2>&1 & L=$!
sleep 0.5
kill -TERM "$RPID"
waitfor 3 "SIGTERM: mdnsd exits" sh -c "! kill -0 $RPID"
wait "$L"; rc=$?
if [ "$rc" = 0 ] && grep -q "OSSC.local A 10.42.0.1 ttl=0" "$TMP/bye2.out"; then pass "goodbye on stop: OSSC.local A 10.42.0.1 with TTL 0"
else fail "goodbye on stop (rc $rc): $(tr '\n' '|' < "$TMP/bye2.out")"; fi
check "  the log says so" 0 grep -q "goodbye sent on" "$TMP/router.log"
check "  afterwards OSSC.local gets no answer" 1 qlan OSSC.local A --timeout 1000
if grep -qE "^(warn|error):" "$TMP/router.log"; then
  echo "      router log warnings:"; grep -E "^(warn|error):" "$TMP/router.log" | head -5 | sed 's/^/        /'
fi

echo "== $FAILS failure(s)"
exit "$FAILS"
