#!/usr/bin/env bash
# berserk-netns-test: Berserk mode from the click on the admin page to the packets and the DNS answers, WITHOUT
# root, in throwaway network namespaces on this kernel. Real rweb, rfw and routerd on "the router" (systemctl and
# systemd-run are stand-ins). Checked: refused without its lists; the firewall part alone until Confirm; the rollback
# without Confirm; everything on after Confirm, for the main network and guests; a restart in the middle; the end by
# itself with nobody acting; Stop. Its hour is 25 s here.
#
#   phone 10.42.0.105 -- wlan0  ┐ router: rweb, rfw, routerd   usb0 10.55.0.23 -- 10.55.0.1 "internet":
#   guest 10.43.0.50  -- wlan0g ┘                              1.1.1.1 and 172.64.41.3 (DNS services), 203.0.113.1 (a site)
#
#     bash berserk-netns-test.sh [RWEB] [RFW] [ROUTERD] [NETBENCH] [REAL_LISTS_DIR]     (needs python3, socat, curl)
# REAL_LISTS_DIR: the downloaded strict lists (*.txt); then routerd's memory with them is measured too (cap: 64 MB).
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
S=$HOME/bin/stage; RWEB=${1:-$S/rweb}; RFW=${2:-$S/rfw}; RD=${3:-$S/routerd}; NB=${4:-$S/netbench}; REAL=${5:-}
HERE=$(cd "$(dirname "$0")" && pwd)
if [ -z "${BM_INNER:-}" ]; then exec env BM_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc bash "$0" "$RWEB" "$RFW" "$RD" "$NB" "$REAL"; fi
T=$(mktemp -d) || exit 1; PIDS=()
cleanup() { for p in "${PIDS[@]}" $(cat "$T/rd.pid" 2>/dev/null); do kill "$p" 2>/dev/null; done; sleep 0.2; rm -rf --one-file-system "$T"; }
trap cleanup EXIT
FAILS=0; PASSES=0
ok() { local d=$1; shift; if "$@" >/dev/null 2>&1; then echo "PASS  $d"; PASSES=$((PASSES + 1)); else echo "FAIL  $d"; FAILS=$((FAILS + 1)); fi; }
no() { local d=$1; shift; if "$@" >/dev/null 2>&1; then echo "FAIL  $d"; FAILS=$((FAILS + 1)); else echo "PASS  $d"; PASSES=$((PASSES + 1)); fi; }
peer() { unshare --net sleep 100000 & local p=$!; PIDS+=("$p"); sleep 0.2; eval "NS_$1=$p"; }
in_ns() { local p=$1; shift; nsenter --target "$p" --net "$@"; }
tcp() { in_ns "$1" timeout 3 socat -u OPEN:/dev/null "TCP:$2:$3,connect-timeout=2"; }
ans() { local o; o=$(in_ns "$1" timeout 4 "$NB" dns-query "$2" "$3" 2>&1); [[ $o == *"$4"* ]]; } # ans NS SERVER NAME RCODE (netbench's exit code is not 0 for NXDOMAIN)
until_ok() { local t=$1 i; shift; for i in $(seq $((t * 5))); do "$@" >/dev/null 2>&1 && return 0; sleep 0.2; done; return 1; }

# --- the network
ip link set lo up; peer phone; peer guest; peer net
link() { # link NAME BRIDGE ROUTER_ADDR ADDR MAC
  local ns=NS_$1; ip link add "$2" type bridge; ip link set "$2" up; ip addr add "$3/24" dev "$2"
  ip link add "br-$1" type veth peer name "${1}0"; ip link set "br-$1" master "$2" up; ip link set "${1}0" netns "${!ns}"
  in_ns "${!ns}" sh -c "ip link set lo up; ip link set ${1}0 address $5; ip addr add $4/24 dev ${1}0; ip link set ${1}0 up; ip route add default via $3"
}
link phone wlan0 10.42.0.1 10.42.0.105 02:00:00:00:00:a5
link guest wlan0g 10.43.0.1 10.43.0.50 02:00:00:00:00:b5
ip link add usb0 type veth peer name net0; ip link set net0 netns "$NS_net"; ip addr add 10.55.0.23/24 dev usb0; ip link set usb0 up; ip route add default via 10.55.0.1
in_ns "$NS_net" sh -c 'ip link set lo up; ip addr add 10.55.0.1/24 dev net0; ip link set net0 up; for a in 1.1.1.1 172.64.41.3 203.0.113.1; do ip addr add $a/32 dev lo; done; ip route add 10.42.0.0/15 via 10.55.0.23'
sysctl -q -w net.ipv4.ip_forward=1
for p in 443 853; do in_ns "$NS_net" socat -u "TCP-LISTEN:$p,reuseaddr,fork" OPEN:/dev/null & PIDS+=("$!"); done
for a in 1.1.1.1 10.55.0.1 203.0.113.1; do in_ns "$NS_net" python3 -I "$HERE/routerd-fakedns.py" "$a" 53 > "$T/dns-$a.log" 2>&1 & PIDS+=("$!"); done

# --- the router
mkdir -p "$T/run" "$T/etc" "$T/state" "$T/rd-run" "$T/rd-state" "$T/strict-off"
CONFIRM=10; HOUR=25
printf '# strict\ntracker.example\ndoh.example\n' > "$T/strict-off/pro.plus.txt"
cat > "$T/etc/routerd.toml" <<EOF
lan_interface = "wlan0"
lan_address = "10.42.0.1/24"
[dhcp]
pool_start = "10.42.0.150"
pool_end = "10.42.0.199"
[[lan]]
name = "guest"
[dns]
upstreams = ["10.55.0.1"]
[dns.blocking]
enabled = true
lists = []
deny = ["ads.example"]
allow = ["ok.tracker.example"]
strict_lists = ["$T/strict/*.txt"]
EOF
cat > "$T/systemd-run" <<'EOF'
#!/bin/sh
while :; do case $1 in --unit) shift 2 ;; --*) shift ;; *) break ;; esac; done
exec "$@"
EOF
cat > "$T/systemctl" <<EOF
#!/bin/sh
echo "\$*" >> "$T/systemctl.log"
[ "\$1" = restart ] || exit 0
[ -e "$T/rd.pid" ] && { kill \$(cat "$T/rd.pid"); while kill -0 \$(cat "$T/rd.pid") 2>/dev/null; do sleep 0.05; done; }
RUNTIME_DIRECTORY="$T/rd-run" STATE_DIRECTORY="$T/rd-state" setsid "$RD" --config "$T/etc/routerd.toml" >> "$T/routerd.log" 2>&1 < /dev/null &
echo \$! > "$T/rd.pid"
EOF
chmod +x "$T/systemd-run" "$T/systemctl"
"$RFW" example > "$T/etc/firewall.toml"
cat > "$T/rweb.toml" <<EOF
listen = "10.42.0.1:80"
state_dir = "$T/state"
passwd_file = "$T/etc/rweb.passwd"
firewall_confirm_s = $CONFIRM
berserk_s = $HOUR
[stats]
enabled = false
[status]
routerd = "$T/rd-run/status.json"
[files]
firewall = "$T/etc/firewall.toml"
routerd = "$T/etc/routerd.toml"
strict_lists = "$T/strict"
rweb = "$T/rweb.toml"
[commands]
rfw = "$RFW"
routerd = "$RD"
systemd_run = "$T/systemd-run"
systemctl = "$T/systemctl"
EOF
PW='correct-horse-battery-staple'
printf '%s\n%s\n' "$PW" "$PW" | script -qec "$RWEB passwd --file $T/etc/rweb.passwd" /dev/null > /dev/null 2>&1
export RUNTIME_DIRECTORY=$T/run
"$RFW" --config "$T/etc/firewall.toml" apply > "$T/rfw.log" 2>&1 || cat "$T/rfw.log"
"$T/systemctl" restart routerd.service
"$RWEB" --config "$T/rweb.toml" > "$T/rweb.log" 2>&1 & PIDS+=("$!")
U=http://10.42.0.1; P=$NS_phone; G=$NS_guest; R=10.42.0.1; RG=10.43.0.1
web() { in_ns "$P" curl -s --max-time 5 -b "$T/jar" -c "$T/jar" "$@"; }
until_ok 8 web -o /dev/null "$U/login"
web -o /dev/null --data-urlencode "password=$PW" "$U/login"
page() { web "$U${1:-/berserk}" > "$T/page"; }
says() { grep -q "$1" "$T/page"; }
says_all() { local s; for s in "$@"; do says "$s" || return 1; done; }
TOK=""
apply() { "$RWEB" apply --config "$T/rweb.toml" > "$T/apply.log" 2>&1; }
click() { local c; c=$(web -o /dev/null -w '%{http_code}' -d "csrf=$TOK" "$U$1"); [ "$c" = 303 ] && apply; }
confirmed() { click "$1" && click /firewall/confirm; }
strict_dns() { ans "$P" $R tracker.example NXDOMAIN && ans "$G" $RG tracker.example NXDOMAIN; }
loose_dns() { ans "$P" $R tracker.example NOERROR && ans "$G" $RG tracker.example NOERROR; }
open_all() { local n; for n in "$P" "$G"; do tcp "$n" 203.0.113.1 853 && tcp "$n" 172.64.41.3 443 && ans "$n" 1.1.1.1 x.example NOERROR && ans "$n" 203.0.113.1 x.example NOERROR || return 1; done; }
shut_all() { local n; for n in "$P" "$G"; do ! tcp "$n" 203.0.113.1 853 && ! tcp "$n" 1.1.1.1 443 && ! tcp "$n" 172.64.41.3 443 && ! ans "$n" 1.1.1.1 x.example NOERROR && ! ans "$n" 203.0.113.1 x.example NOERROR || return 1; done; }
untouched() { cmp "$T/fw.before" "$T/etc/firewall.toml" && cmp "$T/rd.before" "$T/etc/routerd.toml"; }
site() { tcp "$P" 203.0.113.1 443 && tcp "$G" 203.0.113.1 443; }

ok "the router's DNS answers on both networks"             until_ok 10 loose_dns
page; TOK=$(grep -o 'name="csrf" value="[^"]*"' "$T/page" | head -1 | sed 's/.*value="//; s/"//')
ok "the Berserk page offers it, and warns about Private DNS" says_all "Go Berserk for $HOUR s" 'Private DNS set to a provider'
ok "before: other DNS servers, Private DNS and DoH work"   open_all
ok "before: the usual blocking works"                      ans "$P" $R ads.example NXDOMAIN

cp "$T/etc/firewall.toml" "$T/fw.before"
ok "Start without the strict lists on the router"          click /berserk/start
page /changes; ok "...is refused, and Changes says how to get them" says 'sudo deploy blocklists'
ok "...and nothing changed"                                cmp "$T/fw.before" "$T/etc/firewall.toml"
mv "$T/strict-off" "$T/strict"; cp "$T/etc/routerd.toml" "$T/rd.before"

in_ns "$P" sh -c "while sleep 0.3; do echo x; done | timeout 40 socat -u - TCP:203.0.113.1:853" 2>/dev/null & HOLD=$!; PIDS+=("$HOLD"); sleep 1
ok "a phone holds a Private DNS connection open"           kill -0 "$HOLD"
ok "Start"                                                 click /berserk/start
ok "at once: other DNS, Private DNS and DoH are refused"   shut_all
ok "ordinary sites still open"                             site
page; ok "the page asks to confirm"                        says_all 'action="/firewall/confirm"' 'Waiting for your Confirm'
ok "the DNS part waits for the Confirm"                    loose_dns
sleep 2; no "the phone's open Private DNS connection was cut" kill -0 "$HOLD"
sleep $((CONFIRM - 1))
ok "not confirmed: everything is as before"                open_all
ok "...the router's DNS was never touched"                 cmp "$T/rd.before" "$T/etc/routerd.toml"
page; ok "...and the page says so"                         says 'not confirmed in time'

ok "Start again"                                           click /berserk/start; END=$(($(date +%s) + HOUR))
ok "Confirm"                                               click /firewall/confirm
ok "confirmed: the strict list applies, for guests too"    until_ok 6 strict_dns
ok "names browsers use to go around the router: blocked"   ans "$P" $R use-application-dns.net NXDOMAIN
ok "an allowed name stays allowed"                         ans "$P" $R ok.tracker.example NOERROR
ok "other names resolve: the router's own DNS works"       ans "$G" $RG news.example NOERROR
ok "other DNS, Private DNS and DoH are refused"            shut_all
ok "ordinary sites still open"                             site
page; ok "the page says On, with the end"                  says_all 'On until' 'Stop now'
"$RFW" --config "$T/etc/firewall.toml" apply >> "$T/rfw.log" 2>&1; "$T/systemctl" restart routerd.service
ok "a restart in the middle: the strict list is still on"  until_ok 6 strict_dns
ok "...and so is the firewall part"                        shut_all
N=$(wc -l < "$T/systemctl.log"); LEFT=$((END - $(date +%s)))
ok "(the hour was not over before these checks: $LEFT s left)" [ "$LEFT" -gt 0 ]
[ "$LEFT" -gt 0 ] && sleep $((LEFT + 2))
ok "the hour is over: everything is open again"            open_all
ok "...the strict list is off, on both networks"           loose_dns
ok "...with nobody acting: nothing was restarted"          [ "$(wc -l < "$T/systemctl.log")" = "$N" ]
no "...and the status file no longer claims it"            grep -q '"strict"' "$T/rd-run/status.json"
page; ok "the page offers it again"                        says 'Go Berserk for'
"$RFW" --config "$T/etc/firewall.toml" show > "$T/after" 2>&1
ok "a firewall made after the end is a full one..."        grep -q 'chain forward' "$T/after"
no "...with nothing of Berserk mode in it"                 grep -q 'berserk' "$T/after"

page; ok "the page offers to clear the old end"            says 'Clear the old end'
ok "Clear, and Confirm"                                    confirmed /berserk/stop
ok "...leaves both files exactly as they were"             untouched

ok "Start once more, and Confirm"                          confirmed /berserk/start
ok "...on"                                                 until_ok 6 strict_dns
ok "Stop, and Confirm"                                     confirmed /berserk/stop
ok "stopped: everything is open again"                     open_all
ok "...the strict list is off"                             until_ok 6 loose_dns
ok "...and both files are exactly as they were"            untouched
ok "...the usual blocking still works"                     ans "$P" $R ads.example NXDOMAIN

if [ -n "$REAL" ]; then
  rm "$T"/strict/*; cp "$REAL"/*.txt "$T/strict/"
  sed -i "s/^strict_lists/strict_until = $(($(date +%s) + 600))\nstrict_lists/" "$T/etc/routerd.toml"; "$T/systemctl" restart routerd.service
  ok "the real lists: loaded"                              until_ok 15 grep -q '"strict":{' "$T/rd-run/status.json"
  M=$(awk '/VmHWM/ {print int($2 / 1024)}' "/proc/$(cat "$T/rd.pid")/status"); NAMES=$(grep -o '"strict":{[^}]*' "$T/rd-run/status.json" | grep -o '"domains":[0-9]*')
  ok "...routerd stayed under half its 64 MB cap (peak $M MB, $NAMES)" [ "$M" -lt 32 ]
  ok "...a well-known tracker is blocked"                  ans "$P" $R app-measurement.com NXDOMAIN
  daily() { local n; for n in g.whatsapp.net www.youtube.com connectivitycheck.gstatic.com api.phonepe.com; do ans "$P" $R $n NOERROR || return 1; done; }
  ok "...WhatsApp, YouTube, payments and Google's connection test are not" daily
  grep 'Berserk mode' "$T/routerd.log" | tail -1
fi
[ "$FAILS" = 0 ] || { echo "--- last apply"; tail -5 "$T/apply.log"; tail -5 "$T/routerd.log"; tail -3 "$T/rweb.log"; tail -14 "$T/etc/routerd.toml"; }
echo "== $PASSES passed, $FAILS failure(s)"
exit $((FAILS > 0))
