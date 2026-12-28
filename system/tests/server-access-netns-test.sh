#!/usr/bin/env bash
# server-access-netns-test: the server's allow list from the click on the admin page to the packets, WITHOUT root,
# in throwaway network namespaces on this kernel. A real rweb and rfw on "the router": the admin's device opens the
# Devices page, allows itself with the three dots, `rweb apply` hands the change to rfw, and an unlisted device is
# refused on every address the server has. Also: the rollback without Confirm (and that the page says so), allowing
# and removing a second device, and that removing cuts its open connections.
#
#   admin 10.42.0.106 (02:..:a6) ┐
#   other 10.42.0.105 (02:..:a5) ┴ wlan0 (router: rweb + rfw) usb0 10.55.0.23 -- 10.55.0.1 server (+ 172.17.0.1, 100.64.0.9)
#
#                                          bash server-access-netns-test.sh [RWEB_BINARY] [RFW_BINARY] [ACCESS_CHECK]
# ACCESS_CHECK: system/server/access-check, the check people run on their phones; it must agree with the packets.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
RWEB=${1:-$HOME/bin/stage/rweb}; RFW=${2:-$HOME/bin/stage/rfw}; AC=${3:-$HOME/bin/stage/access-check}
if [ -z "${SA_NETNS_INNER:-}" ]; then exec env SA_NETNS_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc bash "$0" "$RWEB" "$RFW" "$AC"; fi
T=$(mktemp -d); PIDS=()
cleanup() { for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done; rm -rf --one-file-system "$T"; }
trap cleanup EXIT
FAILS=0; PASSES=0
ok() { # ok "description" command... : passes when the command succeeds
  local d=$1; shift
  if "$@" >/dev/null 2>&1; then echo "PASS  $d"; PASSES=$((PASSES + 1)); else echo "FAIL  $d"; FAILS=$((FAILS + 1)); fi
}
no() { local d=$1; shift; if "$@" >/dev/null 2>&1; then echo "FAIL  $d"; FAILS=$((FAILS + 1)); else echo "PASS  $d"; PASSES=$((PASSES + 1)); fi; }
peer() { unshare --net sleep 100000 & local p=$!; PIDS+=("$p"); sleep 0.2; eval "NS_$1=$p"; }
in_ns() { local p=$1; shift; nsenter --target "$p" --net "$@"; }
tcp() { in_ns "$1" timeout 3 socat -u OPEN:/dev/null "TCP:$2:$3,connect-timeout=2"; }

ip link set lo up; peer admin; peer other; peer srv
ip link add wlan0 type bridge; ip link set wlan0 up; ip addr add 10.42.0.1/24 dev wlan0
for c in admin:a6:106 other:a5:105; do
  IFS=: read -r n mac host <<< "$c"; ns=NS_$n
  ip link add "br-$n" type veth peer name "${n}0"; ip link set "br-$n" master wlan0 up; ip link set "${n}0" netns "${!ns}"
  in_ns "${!ns}" sh -c "ip link set lo up; ip link set ${n}0 address 02:00:00:00:00:$mac; ip addr add 10.42.0.$host/24 dev ${n}0; ip link set ${n}0 up; ip route add default via 10.42.0.1"
done
ip link add usb0 type veth peer name srv0; ip link set srv0 netns "$NS_srv"; ip addr add 10.55.0.23/24 dev usb0; ip link set usb0 up; ip route add default via 10.55.0.1
in_ns "$NS_srv" sh -c 'ip link set lo up; ip addr add 10.55.0.1/24 dev srv0; ip link set srv0 up; for a in 172.17.0.1 100.64.0.9 203.0.113.1; do ip addr add $a/32 dev lo; done; ip route add 10.42.0.0/24 via 10.55.0.23'
sysctl -q -w net.ipv4.ip_forward=1
in_ns "$NS_srv" socat -u TCP-LISTEN:22,reuseaddr,fork OPEN:/dev/null & PIDS+=("$!")

mkdir -p "$T/run" "$T/etc" "$T/state"; export RUNTIME_DIRECTORY=$T/run
CONFIRM=10
now=$(date +%s)
cat > "$T/run/routerd.json" <<EOF
{"version":1,"updated":$now,"lans":[{"name":"lan","interface":"wlan0","address":"10.42.0.1/24"}],
 "leases":[{"lan":"lan","ip":"10.42.0.106","mac":"02:00:00:00:00:a6","hostname":"admin-laptop","expires_in":3000,"static":false},
           {"lan":"lan","ip":"10.42.0.105","mac":"02:00:00:00:00:a5","hostname":"other-phone","expires_in":3000,"static":false}]}
EOF
# systemd-run has no systemd here: run the command itself (rfw's rollback watcher detaches on its own)
cat > "$T/systemd-run" <<'EOF'
#!/bin/sh
while :; do case $1 in --unit) shift 2 ;; --*) shift ;; *) break ;; esac; done
exec "$@"
EOF
chmod +x "$T/systemd-run"
"$RFW" example > "$T/etc/firewall.toml"
cat > "$T/rweb.toml" <<EOF
listen = "10.42.0.1:80"
state_dir = "$T/state"
passwd_file = "$T/etc/rweb.passwd"
firewall_confirm_s = $CONFIRM
[stats]
enabled = false
[status]
routerd = "$T/run/routerd.json"
[files]
firewall = "$T/etc/firewall.toml"
rweb = "$T/rweb.toml"
[commands]
rfw = "$RFW"
systemd_run = "$T/systemd-run"
EOF
PW='correct-horse-battery-staple'
printf '%s\n%s\n' "$PW" "$PW" | script -qec "$RWEB passwd --file $T/etc/rweb.passwd" /dev/null > /dev/null 2>&1
"$RFW" --config "$T/etc/firewall.toml" apply > "$T/rfw.log" 2>&1 || cat "$T/rfw.log"
"$RWEB" --config "$T/rweb.toml" > "$T/rweb.log" 2>&1 & PIDS+=("$!")
U=http://10.42.0.1
web() { in_ns "$NS_admin" curl -s --max-time 5 -b "$T/jar" -c "$T/jar" "$@"; }
for _ in $(seq 40); do web -o /dev/null "$U/login" && break; sleep 0.1; done
web -o /dev/null --data-urlencode "password=$PW" "$U/login"
page() { web "$U/clients" > "$T/page"; }
TOK=""
post() { web -o /dev/null -w '%{http_code}' -d "csrf=$TOK&$2" "$U$1"; }
apply() { "$RWEB" apply --config "$T/rweb.toml" > "$T/apply.log" 2>&1; }
click() { local c; c=$(post "$1" "$2"); [ "$c" = 303 ] && apply; }
reach() { local a; for a in 10.55.0.1 172.17.0.1 100.64.0.9; do tcp "$1" $a 22 || return 1; done; }
refused() { local a; for a in 10.55.0.1 172.17.0.1 100.64.0.9; do tcp "$1" $a 22 && return 1; done; return 0; }

page; TOK=$(grep -o 'name="csrf" value="[^"]*"' "$T/page" | head -1 | sed 's/.*value="//; s/"//')
ok "logged in from the admin's device: the Devices page has the menus" grep -q 'href="#sheet-dev-0200000000a5"' "$T/page"
ok "the page warns that every device reaches the server"  grep -q 'Every device on the Wi-Fi can reach the server' "$T/page"
ok "before: the admin's device reaches the server"        reach "$NS_admin"
ok "before: the other device reaches it too"              reach "$NS_other"

ok "three dots > Allow, for the admin's own device"       click /clients/server-allow "mac=02:00:00:00:00:a6"
ok "the admin's device reaches the server"                reach "$NS_admin"
ok "the other device is refused on all three addresses"   refused "$NS_other"
ok "the other device keeps its internet"                  tcp "$NS_other" 203.0.113.1 22
page; ok "the page asks to confirm"                       grep -q 'action="/firewall/confirm"' "$T/page"

sleep $((CONFIRM + 2))
ok "not confirmed: the old firewall is back"              reach "$NS_other"
page; ok "...and the page says so"                        grep -qi 'rolled back\|not confirmed' "$T/page"

click /server-access/mode "enabled=0"; post /firewall/confirm "" > /dev/null; apply
ok "allowed again (listed, limit off): the limit goes on" click /clients/server-allow "mac=02:00:00:00:00:a6"
ok "Confirm on the page"                                  click /firewall/confirm ""
sleep $((CONFIRM + 2))
ok "confirmed: the limit stays, the admin's device passes" reach "$NS_admin"
ok "confirmed: the other device stays refused"            refused "$NS_other"
page; no "the warning is gone"                            grep -q 'Every device on the Wi-Fi can reach the server' "$T/page"

ok "three dots > Allow, for the other device"             click /clients/server-allow "mac=02:00:00:00:00:a5"
click /firewall/confirm ""
ok "it reaches the server now"                            reach "$NS_other"
in_ns "$NS_other" sh -c "while sleep 0.3; do echo x; done | timeout 30 socat -u - TCP:10.55.0.1:22" 2>/dev/null & HOLD=$!; PIDS+=("$HOLD"); sleep 1
ok "it holds a connection open"                           kill -0 "$HOLD"
ok "three dots > Take off the server list"                click /clients/server-remove "mac=02:00:00:00:00:a5"
click /firewall/confirm ""; sleep 3
no "its open connection was cut"                          kill -0 "$HOLD"
ok "it is refused again on all three addresses"           refused "$NS_other"
ok "the admin's device is unaffected"                     reach "$NS_admin"
if [ -e "$AC" ]; then
  three="10.55.0.1 172.17.0.1 100.64.0.9"
  chk() { in_ns "$1" env INTERNET=203.0.113.1:22 bash "$AC" "$2" $three; }
  ok "access-check on the admin's device: allowed"        chk "$NS_admin" allowed
  ok "access-check on the other device: closed"           chk "$NS_other" other
  no "access-check notices a closed server"               chk "$NS_other" allowed
  no "access-check notices an open server"                chk "$NS_admin" other
  ok "access-check on the server: all addresses but one are listed" [ "$(in_ns "$NS_srv" bash "$AC" | grep -c MISSING)" = 1 ]
else echo "SKIP  no access-check at $AC"; fi
[ "$FAILS" = 0 ] || { echo "--- last apply"; tail -5 "$T/apply.log"; tail -3 "$T/rweb.log"; }
echo "== $PASSES passed, $FAILS failure(s)"
exit $((FAILS > 0))
