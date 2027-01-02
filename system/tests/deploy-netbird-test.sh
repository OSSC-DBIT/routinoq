#!/usr/bin/env bash
# deploy-netbird-test: the real `deploy netbird`, `netbird-commit` and `netbird-off` with the real systemd, rfw, nftables and
# rweb. NetBird's network is played by a stand-in program and two network namespaces: the owner's device and a stranger.
# ONLY for a throwaway machine (it replaces the firewall and writes to /etc/rustino and /usr/local):
#   sudo bash deploy-netbird-test.sh STAGE UPLINK      STAGE: deploy rfw rweb + the files of system/; UPLINK: its network card
# Exit status = number of FAILs. Takes about a minute.
set -uo pipefail
export PATH=/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin
SRC=$(readlink -f "$1"); UP=$2; E=/etc/rustino; ME=100.64.0.2; OWN=100.64.0.7; BAD=100.64.0.8; FAILS=0
[ -e $E ] && { echo "$E exists: not a throwaway machine"; exit 99; }
pass() { echo "PASS  $1"; }; fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
check() { local d=$1 want=$2 got; shift 2; if "$@" >/dev/null 2>&1; then got=0; else got=1; fi; [ $got = "$want" ] && pass "$d" || fail "$d"; }
T=$(mktemp -d); export STAGE=$T/stage; cp -r "$SRC" "$STAGE"
cleanup() {
  systemctl stop rustino-netbird-revert.timer netbird rweb 2>/dev/null; rfw stop >/dev/null 2>&1; nft delete table ip rustino_netbird 2>/dev/null
  ip netns del own 2>/dev/null; ip netns del bad 2>/dev/null; for i in wt0 wlan0; do ip link del $i 2>/dev/null; done
  rm -rf $E "$T" /var/lib/netbird /run/rfw /usr/local/sbin/deploy /usr/local/bin/{rfw,rweb,netbird}{,.prev} /etc/systemd/system/{rweb,netbird}.service{,.prev}
  rm -rf /etc/systemd/system/rweb.service.d /var/lib/rweb /var/lib/private/rweb; [ -z "${NEWGROUP:-}" ] || groupdel rweb-logs
  systemctl daemon-reload; systemctl reset-failed 2>/dev/null; }
trap cleanup EXIT

# --- the router: Wi-Fi address, firewall, admin page
mkdir -p $E; install -m 0755 "$STAGE/rfw" "$STAGE/rweb" /usr/local/bin/; install -m 0755 "$STAGE/deploy" /usr/local/sbin/deploy
ip link add wlan0 type dummy; ip addr add 10.42.0.1/24 dev wlan0; ip link set wlan0 up
sed "s/\"usb0\", \"enx\*\"/\"$UP\"/" "$STAGE/firewall.toml.example" > $E/firewall.toml; cp "$STAGE/rweb.toml.example" $E/rweb.toml
printf '\n[server]\nenabled = true\nhosts = ["10.55.0.0/24", "100.64.0.0/10"]\nallow = ["02:00:00:00:00:e1"]\n' >> $E/firewall.toml
# the admin page's real unit: its own address limit (IPAddressAllow=) once kept the owner's device out, silently
getent group rweb-logs >/dev/null || { groupadd --system rweb-logs; NEWGROUP=1; }
cp "$STAGE/rweb.service" /etc/systemd/system/
install -m 0600 /dev/null $E/rweb.passwd   # (its credential must exist before the unit starts)
systemctl daemon-reload; systemctl start rweb; rfw apply >/dev/null 2>&1 || fail "the firewall before NetBird"
cat > "$STAGE/netbird" <<'NB'
#!/bin/bash
# the stand-in: `up` makes wt0 (a bridge) with two devices behind it
case " $* " in
  *" service run "*) exec sleep infinity ;;
  *" status "*) [ -e /var/lib/netbird/in ] && echo Connected || echo "Daemon status: NeedsLogin" ;;
  *" up "*) printf '%s\n' "$*" > /var/lib/netbird/flags
    while [ $# -gt 0 ]; do [ "$1" = --setup-key-file ] && { stat -c %a "$2" > /var/lib/netbird/mode; grep -qx GOOD "$2" || exit 1; }; shift; done
    touch /var/lib/netbird/in; ip link show wt0 >/dev/null 2>&1 && exit 0
    ip link add wt0 type bridge; ip addr add 100.64.0.2/16 dev wt0; ip link set wt0 up
    n=7; for d in own bad; do ip netns add $d; ip link add v$d master wt0 type veth peer name e0 netns $d; ip link set v$d up
      ip -n $d addr add 100.64.0.$n/16 dev e0; ip -n $d link set e0 up; ip -n $d route add default via 100.64.0.2; n=8; done ;;
esac
NB
chmod 755 "$STAGE/netbird"
web() { ip netns exec "$1" curl -s -o /dev/null -m 3 -w '%{http_code}' "http://${2:-$ME}/login" | grep -x 200; }
tcp() { ip netns exec "$1" timeout 3 bash -c "exec 3<>/dev/tcp/$2/$3"; }

# --- mistakes change nothing
cp $E/firewall.toml "$T/before"
for d in "" 10.42.0.5 100.63.0.1 100.128.0.1 100.64.0.999 '100.64.0.7"'; do check "refused: device '$d'" 1 deploy netbird "$d"; done
check "nothing was changed by them" 0 cmp "$T/before" $E/firewall.toml
check "the admin page runs, with its real unit" 0 curl -fs -m 3 --retry 5 --retry-connrefused -o /dev/null http://10.42.0.1/login
deploy netbird $OWN <<< WRONG >/dev/null 2>&1; check "a wrong key: NetBird is off again" 1 systemctl is-active netbird
check "a wrong key: the firewall file is as before" 0 cmp "$T/before" $E/firewall.toml
check "the key is gone" 1 test -e /run/netbird/setup-key

# --- on trial
deploy netbird $OWN <<< GOOD > "$T/out" 2>&1 || { fail "deploy netbird"; cat "$T/out"; }
check "the key file was for root only" 0 grep -x 600 /var/lib/netbird/mode
check "the key is not in the output or the journal" 1 sh -c "grep GOOD $T/out || journalctl -u netbird --no-pager | grep GOOD"
for x in disable-dns disable-client-routes disable-server-routes disable-firewall block-lan-access allow-server-ssh=false "wireguard-port 51830"; do check "flag: $x" 0 grep -F -- "--$x" /var/lib/netbird/flags; done
sleep 1
check "my device: the admin page" 0 web own
check "my device: SSH" 0 tcp own $ME 22
python3 -m http.server 8088 --bind 0.0.0.0 -d "$T" >/dev/null 2>&1 & other=$!; sleep 1
check "another program on the router listens" 0 timeout 3 bash -c "exec 3<>/dev/tcp/10.42.0.1/8088"
check "my device: does not reach it" 1 tcp own $ME 8088
check "my device: nor by the Wi-Fi address" 1 tcp own 10.42.0.1 8088
kill $other
check "a stranger: no admin page" 1 web bad
check "a stranger: no SSH" 1 tcp bad $ME 22
check "a stranger: not by the Wi-Fi address either" 1 web bad 10.42.0.1
fw=$(nft list chain inet rustino forward_netbird); check "no way from there into the Wi-Fi or the internet" 1 grep -q accept <<< "$fw"
check "the Wi-Fi gets no way in there" 1 sh -c "nft list chain inet rustino forward_lan | grep netbird"
check "it stops by itself unless kept" 0 systemctl is-active rustino-netbird-revert.timer
check "not started at boot yet" 1 systemctl is-enabled netbird
check "the name is in the admin page's list once" 0 sh -c "[ \$(grep -o '\"$ME\"' $E/rweb.toml | wc -l) = 1 ]"

check "netbird-check only looks and finds the rules" 0 sh -c "deploy netbird-check | grep Allow-NetBird-Admin"

# --- not kept: what the timer does when it runs out
systemctl start rustino-netbird-revert.service
for i in $(seq 20); do systemctl is-active -q rustino-netbird-revert.service || break; sleep 0.5; done
check "the 5 minutes are over: NetBird is off" 1 systemctl is-active netbird
check "and nobody can keep it then" 1 deploy netbird-commit
deploy netbird $OWN > "$T/out" 2>&1 || { fail "deploy netbird again"; cat "$T/out"; }; sleep 1
check "again, without a key: my device is in" 0 web own

# --- kept too late: the firewall went back after its 4 minutes
echo x > /run/rfw/confirmed; rm -f /run/rfw/pending; nft delete table inet rustino; sed '/NetBird (added by/,$d' $E/firewall.toml > "$T/old.toml"; rfw --config "$T/old.toml" apply >/dev/null 2>&1
check "the old firewall: my device is out" 1 web own
check "kept too late: refused" 1 deploy netbird-commit
check "and NetBird is off" 1 systemctl is-active netbird
deploy netbird $OWN > "$T/out" 2>&1 || { fail "deploy netbird after that"; cat "$T/out"; }; sleep 1

# --- kept
check "netbird-commit" 0 deploy netbird-commit
check "no timer any more" 1 systemctl is-active rustino-netbird-revert.timer
check "started at boot" 0 systemctl is-enabled netbird
check "nothing waits for a rollback" 1 test -e /run/rfw/pending

# --- another device: the old one is out
deploy netbird $BAD > "$T/out" 2>&1 || { fail "deploy netbird for another device"; cat "$T/out"; }; sleep 1
check "the new device gets in" 0 web bad
check "the old one does not" 1 web own
check "the admin page's own limit names only the new one" 0 sh -c "systemctl show -P IPAddressAllow rweb | grep -F $BAD && ! systemctl show -P IPAddressAllow rweb | grep -F $OWN"
check "one zone, two rules" 0 sh -c "[ \$(grep -c '^name = \"netbird\"' $E/firewall.toml) = 1 ] && [ \$(grep -c 'Allow-NetBird-' $E/firewall.toml) = 2 ]"
deploy netbird-commit >/dev/null 2>&1

# --- both devices, without a restart of NetBird
pid=$(systemctl show -P MainPID netbird)
check "netbird-devices: a wrong address is refused" 1 deploy netbird-devices $OWN 10.0.0.1
check "refused: no device at all" 1 deploy netbird-devices
check "netbird-devices: both" 0 deploy netbird-devices $OWN $BAD; sleep 1
check "both get the admin page" 0 sh -c "ip netns exec own curl -fs -m 3 -o /dev/null http://$ME/login && ip netns exec bad curl -fs -m 3 -o /dev/null http://$ME/login"
check "both get SSH" 0 sh -c "ip netns exec own timeout 3 bash -c 'exec 3<>/dev/tcp/$ME/22' && ip netns exec bad timeout 3 bash -c 'exec 3<>/dev/tcp/$ME/22'"
ip -n bad addr add 100.64.0.9/16 dev e0; check "a third one does not" 1 ip netns exec bad curl -fs -m 3 --interface 100.64.0.9 -o /dev/null http://$ME/login
check "NetBird ran on" 0 [ "$pid" = "$(systemctl show -P MainPID netbird)" ]
check "kept" 0 deploy netbird-commit
check "only one again" 0 deploy netbird-devices $OWN; sleep 1
check "the second is out" 1 web bad
check "the first is in" 0 web own
deploy netbird-commit >/dev/null 2>&1

# --- off
check "netbird-off" 0 deploy netbird-off
check "off at boot" 1 systemctl is-enabled netbird
check "the admin page's own limit is as before" 1 sh -c "systemctl show -P IPAddressAllow rweb | grep -F 100.64."
check "the redirect is gone" 1 nft list table ip rustino_netbird
check "the Wi-Fi side of the admin page is as before" 0 curl -fs -m 3 -o /dev/null http://10.42.0.1/login
check "commit without NetBird is refused" 1 deploy netbird-commit
echo "$FAILS failed"; exit $FAILS
