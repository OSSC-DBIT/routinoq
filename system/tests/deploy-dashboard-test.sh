#!/usr/bin/env bash
# deploy-dashboard-test: the real `deploy dashboard`, `firewall-commit`, `rollback rdash` and `dashboard-off` steps
# WITHOUT root, in throwaway namespaces with temporary directories mounted over /usr/local/bin, /etc/systemd/system
# and /etc/rustino (the same method as deploy-vpn-test.sh, which also covers the rollback after 120 s).
#                                                               bash deploy-dashboard-test.sh DEPLOY STAGE
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
DEPLOY=${1:-$HOME/bin/stage/deploy}; STAGE=${2:-$HOME/bin/stage}
if [ -z "${DDT_INNER:-}" ]; then
  exec env DDT_INNER=1 unshare --user --map-root-user --net --pid --fork --mount-proc --mount \
    sh -c 'mount -t sysfs sysfs /sys && exec bash "$0" "$@"' "$0" "$DEPLOY" "$STAGE"
fi
DT=$(mktemp -d); export DT
trap '[ -s "$DT/rdash.pid" ] && kill "$(cat "$DT/rdash.pid")" 2>/dev/null; umount -l "$DT/up" 2>/dev/null; rm -rf --one-file-system "$DT"' EXIT
FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
check() { local d=$1 want=$2 got; shift 2; if "$@" >/dev/null 2>&1; then got=0; else got=1; fi; [ "$got" = "$want" ] && pass "$d" || fail "$d"; }
mkdir -p "$DT"/{bin,units,etc,stubs,run}
mkdir -p /etc/rustino 2>/dev/null
mount --bind "$DT/bin" /usr/local/bin && mount --bind "$DT/units" /etc/systemd/system || { echo "FAIL  bind mounts"; exit 99; }
if [ -d /etc/rustino ]; then mount --bind "$DT/etc" /etc/rustino; else
  # not a router (a test VM): give this mount namespace an /etc of its own with the directory in it
  mkdir -p "$DT/up" "$DT/work"; mount -t tmpfs tmpfs "$DT/up" && cp -a /etc/nftables "$DT/up/" 2>/dev/null
  mkdir -p "$DT/up/rustino" "$DT/up/systemd/system"; cp /etc/passwd /etc/group /etc/nsswitch.conf /etc/protocols /etc/services "$DT/up/" 2>/dev/null
  cp /etc/ld.so.cache "$DT/up/" 2>/dev/null; mount --bind "$DT/up" /etc && mount --bind "$DT/etc" /etc/rustino && mount --bind "$DT/units" /etc/systemd/system || { echo "FAIL  no /etc/rustino"; exit 99; }
fi
# what switch-mode wrote down when the board was lent out as a desktop
mkdir -p "$DT/lib/rustino/switch-mode"; mount --bind "$DT/lib" /var/lib || { echo "FAIL  no /var/lib"; exit 99; }
REC=/var/lib/rustino/switch-mode/enabled
ip link set lo up
cat > "$DT/stubs/systemctl" <<'EOF'
#!/bin/sh
echo "systemctl $*" >> "$DT/calls"
stop() { [ -s "$DT/rdash.pid" ] && kill "$(cat "$DT/rdash.pid")" 2>/dev/null; rm -f "$DT/rdash.pid"; }
case "$1 $2" in
  "restart rdash.service"|"try-restart rdash.service") stop; sleep 0.3; : > "$DT/rdash.log"
    /usr/local/bin/rdash --config /etc/rustino/rdash.toml >> "$DT/rdash.log" 2>&1 & echo $! > "$DT/rdash.pid" ;;
  "disable --now") [ "$3" = rdash.service ] && stop ;;
  is-*) exit 3 ;;
esac
exit 0
EOF
printf '#!/bin/sh\ncat "$DT/rdash.log" 2>/dev/null\n' > "$DT/stubs/journalctl"
chmod 0755 "$DT/stubs/"*
export PATH="$DT/stubs:/usr/local/bin:$PATH" RUNTIME_DIRECTORY=$DT/run
install -m 0755 "$STAGE/rfw" /usr/local/bin/rfw
install -m 0644 "$STAGE/firewall.toml.example" /etc/rustino/firewall.toml
rfw --config /etc/rustino/firewall.toml show | nft -f - && pass "sandbox: the shipped firewall" || fail "sandbox firewall"
rule() { nft list table inet rustino | grep 'Allow-Dashboard-Server'; }
d() { STAGE=$STAGE bash "$DEPLOY" "$@"; }

out=$(d dashboard 2>&1); rc=$?; echo "$out" | sed 's/^/      | /'
[ $rc = 0 ] && pass "deploy dashboard exits 0" || fail "deploy dashboard exit $rc"
check "  binary, unit and config installed" 0 sh -c "cmp $STAGE/rdash /usr/local/bin/rdash && cmp $STAGE/rdash.service /etc/systemd/system/rdash.service && cmp $STAGE/rdash.toml.example /etc/rustino/rdash.toml"
check "  enabled at boot" 0 grep -qx "systemctl enable rdash.service" "$DT/calls"
check "  it runs" 0 sh -c 'kill -0 $(cat $DT/rdash.pid)'
check "  its rule is in the running firewall" 0 rule
check "  a rollback is pending until the commit" 0 sh -c 'rfw status | grep pending'
check "  the previous firewall.toml is kept" 0 cmp "$STAGE/firewall.toml.example" /etc/rustino/firewall.toml.prev
out=$(d firewall-commit 2>&1); rc=$?
[ $rc = 0 ] && pass "firewall-commit exits 0" || fail "firewall-commit exit $rc: $out"
check "  nothing pending, the rule stays" 0 sh -c '! rfw status | grep pending && nft list table inet rustino | grep Allow-Dashboard-Server'
out=$(d dashboard 2>&1); rc=$?
[ $rc = 0 ] && pass "deploy dashboard again exits 0" || fail "again: exit $rc: $out"
check "  the rule is in the file once" 0 sh -c '[ "$(grep -c "^name = \"Allow-Dashboard-Server\"" /etc/rustino/firewall.toml)" = 1 ]'
check "  the firewall was not loaded again" 1 sh -c 'rfw status | grep pending'
out=$(d rollback rdash 2>&1); rc=$?
[ $rc = 0 ] && pass "rollback rdash exits 0" || fail "rollback exit $rc: $out"
check "  status lists rdash" 0 sh -c "echo \"\$1\" | grep '^rdash '" _ "$(d status 2>&1)"
# a rule rfw refuses must leave the file as it was
cp /etc/rustino/firewall.toml "$DT/before"; sed -i '/dashboard (rdash/,$d' /etc/rustino/firewall.toml; cp /etc/rustino/firewall.toml "$DT/clean"
mkdir "$DT/bad"; cp "$STAGE"/{rdash,rdash.service,rdash.toml.example} "$DT/bad/"; printf '\n[[rule]]\nname = "x"\nsrc = "nowhere"\n' > "$DT/bad/firewall-dashboard.toml"
STAGE=$DT/bad bash "$DEPLOY" dashboard >/dev/null 2>&1 && fail "a bad rule was accepted" || pass "a rule rfw refuses: deploy stops"
check "  firewall.toml is unchanged" 0 cmp "$DT/clean" /etc/rustino/firewall.toml
# --- off: the program, its port, and what would bring it back ---
d dashboard >/dev/null 2>&1; d firewall-commit >/dev/null 2>&1; check "on again: the rule is back" 0 rule
# somebody added rules after it (the VPN does), with a comment of their own
printf '\n# mine\n[[rule]]\nname = "After-It"\nsrc = "wan"\nproto = "tcp"\ndest_port = 4444\nsrc_ip = "10.55.0.1"\n' | tee "$DT/mine" >> /etc/rustino/firewall.toml
# and wrote its line a little differently
sed -i 's/^name = "Allow-Dashboard-Server"$/  name="Allow-Dashboard-Server"   # the monitor/' /etc/rustino/firewall.toml
check "  (written differently)" 0 grep -q 'name="Allow-Dashboard-Server"   # the' /etc/rustino/firewall.toml
cp /etc/rustino/firewall.toml "$DT/with"
printf 'rfw.service\nrdash.service\nwand.service\n' > $REC; chmod 0600 $REC
out=$(d dashboard-off 2>&1); rc=$?; echo "$out" | sed 's/^/      | /'
[ $rc = 0 ] && pass "dashboard-off exits 0" || fail "dashboard-off exit $rc"
check "  stopped" 1 test -e "$DT/rdash.pid"
check "  and off at boot" 0 grep -qx "systemctl disable --now rdash.service" "$DT/calls"
check "  its rule is out of the file, all others are as they were" 0 sh -c "cat $DT/clean $DT/mine | cat -s > $DT/want; cat -s /etc/rustino/firewall.toml | cmp - $DT/want"
check "  the file before is kept" 0 cmp "$DT/with" /etc/rustino/firewall.toml.prev
check "  its port is closed in the running firewall, the other rule is in it" 0 sh -c '! nft list table inet rustino | grep Allow-Dashboard-Server && nft list table inet rustino | grep After-It'
check "  a rollback is pending until the commit" 0 sh -c 'rfw status | grep pending'
check "  switch-mode does not switch it on again" 0 sh -c "printf 'rfw.service\nwand.service\n' | cmp - $REC && [ \$(stat -c %a $REC) = 600 ]"
check "  nothing is deleted" 0 sh -c "cmp $STAGE/rdash /usr/local/bin/rdash && cmp $STAGE/rdash.service /etc/systemd/system/rdash.service && cmp $STAGE/rdash.toml.example /etc/rustino/rdash.toml"
d firewall-commit >/dev/null 2>&1; cp /etc/rustino/firewall.toml "$DT/off"; ls -la /etc/rustino > "$DT/ls1"
out=$(d dashboard-off 2>&1); rc=$?; ls -la /etc/rustino > "$DT/ls2"
[ $rc = 0 ] && echo "$out" | grep -q 'port 8088 is closed' && cmp -s "$DT/ls1" "$DT/ls2" && pass "dashboard-off again: nothing left to do" || fail "again: exit $rc: $out"
check "  no rollback pending" 1 sh -c 'rfw status | grep pending'
# a firewall that rfw refuses without the rule stays as it is (here: it was broken before)
d dashboard >/dev/null 2>&1; d firewall-commit >/dev/null 2>&1; printf '\n[[rule]]\nname = "x"\nsrc = "nowhere"\n' >> /etc/rustino/firewall.toml; cp /etc/rustino/firewall.toml "$DT/broken"
d dashboard-off >/dev/null 2>&1 && fail "a broken firewall.toml was accepted" || pass "a firewall.toml that rfw refuses: dashboard-off says so"
check "  the file is unchanged, and rdash is off all the same" 0 sh -c "cmp $DT/broken /etc/rustino/firewall.toml && [ ! -e $DT/rdash.pid ] && [ ! -e /etc/rustino/firewall.toml.deploy-new ]"
# a way of writing it that nobody expects: never "the port is closed" while it is open
{ cat "$DT/off"; printf '\n[[rule]]\n"name" = "Allow-Dashboard-Server"\nsrc = "wan"\nproto = "tcp"\ndest_port = 8088\nsrc_ip = "10.55.0.1"\n'; } > /etc/rustino/firewall.toml
out=$(d dashboard-off 2>&1); rc=$?
[ $rc != 0 ] && ! echo "$out" | grep -q 'port 8088 is closed' && pass "a rule it cannot find: says so" || fail "a rule it cannot find: exit $rc: $out"
cp "$DT/off" /etc/rustino/firewall.toml; d dashboard >/dev/null 2>&1; rc=$?
[ $rc = 0 ] && pass "deploy dashboard brings it back" || fail "back: exit $rc"
check "  running, with its rule" 0 sh -c 'kill -0 $(cat $DT/rdash.pid) && nft list table inet rustino | grep Allow-Dashboard-Server'
echo "== $FAILS failure(s)"; exit "$FAILS"
