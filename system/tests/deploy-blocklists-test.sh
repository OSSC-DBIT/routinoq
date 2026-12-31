#!/usr/bin/env bash
# deploy-blocklists-test: the real `deploy blocklists` and its weekly job with a download that fails, WITHOUT root and without the
# internet (namespaces, temporary directories, a stand-in for curl).       bash deploy-blocklists-test.sh [DEPLOY]
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
DEPLOY=${1:-$HOME/bin/stage/deploy}
if [ -z "${DBT_INNER:-}" ]; then exec env DBT_INNER=1 unshare --user --map-root-user --net --mount --pid --fork --kill-child --mount-proc bash "$0" "$DEPLOY"; fi
T=$(mktemp -d) || exit 99; export T; trap 'rm -r "${T:?}"' EXIT; FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); tail -5 "$T/out" | sed 's/^/      | /'; }
mkdir -p "$T"/{lib,units,stubs}; L=/var/lib/routerd; U=/etc/systemd/system; cp "$DEPLOY" "$T/deploy"
printf '[dns.blocking]\nenabled = true\n' > "$T/routerd.toml"
mount --bind "$T/lib" /var/lib && mkdir $L && mount --bind "$T/units" $U && mount --bind "$T/routerd.toml" /etc/routerd.toml || { echo "FAIL  bind mounts"; exit 99; }
# curl: the first $T/bad tries of each address break off (with half a file, as a reset does); addresses in $T/dead always do
cat > "$T/stubs/curl" <<'EOS'
#!/bin/bash
while [ $# -gt 1 ]; do [ "$1" = -o ] && out=$2; shift; done
k=$T/n.$(echo "$1" | tr -c 'a-z0-9\n' _); n=$(($(cat "$k" 2>/dev/null || echo 0) + 1)); echo $n > "$k"
if grep -qF -f "$T/gone" <<< "$1"; then echo 404; exit 22; fi
if [ "$n" -le "$(cat "$T/bad")" ] || grep -qF -f "$T/dead" <<< "$1"; then echo "0.0.0.0 half" > "$out"; exit 35; fi
[ ! -e "$T/empty" ] || { : > "$out"; exit 0; }
printf '0.0.0.0 new.%s\n0.0.0.0 b\n' "$(cat "$T/round")" > "$out"
EOS
printf '#!/bin/sh\ncase "$*" in *MainPID*) echo 7 ;; *NRestarts*) echo 0 ;; esac; exit 0\n' > "$T/stubs/systemctl"
printf '#!/bin/sh\necho "blocklist (start): 2 domains"\n' > "$T/stubs/journalctl"; printf '#!/bin/sh\nexit 0\n' > "$T/stubs/sleep"; chmod 755 "$T"/stubs/*
go() { rm -f "$T"/n.*; echo "$1" > "$T/round"; shift; PATH="$T/stubs:$PATH" bash "$T/deploy" "$@" > "$T/out" 2>&1; }
F="$L/blocklists/stevenblack.txt $L/categories/adult.txt $L/categories/gambling.txt $L/categories/social.txt $L/categories/fakenews.txt $L/strict/pro.plus.txt $L/strict/doh.txt"
all() { local f; for f in $F; do grep -qx "0.0.0.0 new.$1" "$f" || return 1; done; ! find $L -name '*.new' | grep -q .; }
echo '#none' > "$T/dead"; echo '#none' > "$T/gone"

echo 99 > "$T/bad"; go 0 blocklists; [ $? != 0 ] && grep -q "no list to block with" "$T/out" && ! ls $U/routerd-blocklists.* > /dev/null 2>&1 && pass "no internet and no list yet: stops, changes nothing" || fail "no internet, first time"
echo 0 > "$T/bad"; go 1 blocklists && all 1 && pass "every download works at once: seven lists" || fail "all well"
grep -qx "ExecStart=/usr/local/sbin/deploy blocklists-get" $U/routerd-blocklists.service && ! grep -q '\$' $U/routerd-blocklists.service && [ -s $U/routerd-blocklists.timer ] && pass "  the weekly job uses the same way" || fail "  unit"
echo 2 > "$T/bad"; go 2 blocklists && all 2 && ! grep -q failed "$T/out" && pass "each download breaks off twice: all seven arrive" || fail "breaks off twice"
echo 1 > "$T/bad"; go 3 blocklists-get && all 3 && pass "  in the weekly job too" || fail "  weekly"
echo 0 > "$T/bad"; printf 'gambling\ndoh\n' > "$T/dead"; go 4 blocklists-get; rc=$?; [ $rc = 0 ] && grep -qx "0.0.0.0 new.3" $L/strict/doh.txt && grep -qx "0.0.0.0 new.4" $L/strict/pro.plus.txt && [ "$(grep -c 'failed (kept' "$T/out")" = 2 ] && ! find $L -name '*.new' | grep -q . && pass "two lists never arrive: their old ones stay whole, the others are new" || fail "two dead: exit $rc"
echo master/hosts > "$T/dead"; go 5 blocklists-get; rc=$?; [ $rc != 0 ] && grep -qx "0.0.0.0 new.4" $L/blocklists/stevenblack.txt && pass "the main list never arrives: the old one stays, the weekly job counts as failed" || fail "main dead: exit $rc"
go 6 blocklists && grep -q "kept the old list" "$T/out" && pass "  by hand: says so and goes on with the old one" || fail "  main dead by hand"
echo '#none' > "$T/dead"; : > "$T/empty"; go 7 blocklists-get; [ $? != 0 ] && grep -q . $L/blocklists/stevenblack.txt && pass "an empty file arrives: the old one stays" || fail "empty"
rm -f "$T/empty"; echo githubusercontent.com/hagezi > "$T/gone"; go 8 blocklists-get && all 8 && ! grep -q failed "$T/out" && pass "the strict lists are gone from GitHub: they come from the author's mirror" || fail "mirror"
[ "$(cat "$T"/n.*hagezi_dns*pro_plus* | sort -u)" = 1 ] && pass "  and what is not there is asked for once, not five times" || fail "  asked again: $(cat "$T"/n.*pro_plus* | tr '\n' ' ')"
echo hagezi > "$T/gone"; go 9 blocklists-get; rc=$?; [ $rc = 0 ] && grep -qx "0.0.0.0 new.8" $L/strict/doh.txt && [ "$(grep -c 'kept the old list' "$T/out")" = 2 ] && pass "  gone from both: the old ones stay" || fail "  gone from both ($rc)"
echo "== $FAILS failure(s)"; exit "$FAILS"
