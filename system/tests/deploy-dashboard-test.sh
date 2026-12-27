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
out=$(d dashboard-off 2>&1); rc=$?
[ $rc = 0 ] && pass "dashboard-off exits 0" || fail "dashboard-off exit $rc"
check "  stopped" 1 test -e "$DT/rdash.pid"
echo "== $FAILS failure(s)"; exit "$FAILS"
