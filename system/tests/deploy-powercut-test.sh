#!/usr/bin/env bash
# deploy-powercut-test: a power cut at every step of the real `deploy web` and `deploy rollback`, WITHOUT root and
# without cutting any power: throwaway namespaces, temporary directories over /usr/local/bin, /etc/systemd/system and
# /etc/rustino, and small stand-ins for the programs.                 bash deploy-powercut-test.sh [DEPLOY] [WORKDIR]
#
# How a cut is made: every command of deploy that changes something goes through a stub that counts. At the Nth one
# deploy is killed (-9), and every file whose content was never handed to `sync` becomes empty: what ext4 did to the
# files of a `deploy web` on 2026-12-29. Then: each installed file is the whole old or the whole new one, its .prev is
# never empty, and running the step again ends with the new version installed and the old one as .prev.
# The last part asks ext4 itself (filefrag: "delalloc" = still only in memory), so WORKDIR must be on ext4 (default ~).
# What this cannot show: a cut in the middle of a disk write (that is the file system's journal's job).
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
DEPLOY=${1:-$HOME/bin/stage/deploy}; WORK=${2:-$HOME}
if [ -z "${DPT_PART:-}" ]; then
  # the cuts take the longest: three parts next to the rest, each in namespaces and directories of its own
  L=$(mktemp -d); F=0
  for p in rest 0 1 2; do
    DPT_PART=$p nice unshare --user --map-root-user --net --pid --fork --kill-child --mount-proc --mount bash "$0" "$DEPLOY" "$WORK" > "$L/$p" 2>&1 & eval "pid_$p=$!"
  done
  for p in rest 0 1 2; do eval "wait \$pid_$p"; F=$((F + $?)); cat "$L/$p"; done
  rm -rf "$L"; echo "== $F failure(s)"; exit "$F"
fi
[ "$DPT_PART" = rest ] || WORK=/tmp   # the simulated cuts need no real disk
DT=$(mktemp -d "$WORK/.deploy-powercut.XXXXXX"); export DT
trap 'umount -l "$DT/up" 2>/dev/null; rm -rf --one-file-system "$DT"' EXIT
FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
ok() { local d=$1; shift; if "$@" >/dev/null 2>&1; then pass "$d"; else fail "$d"; fi; }
B=/usr/local/bin; U=/etc/systemd/system; E=/etc/rustino; export H=
mkdir -p "$DT"/{bin,units,etc,stubs,stage,old,before,home}
cp "$DEPLOY" "$DT/deploy"
if [ ! -d $E ]; then
  # not a router (a test VM): an /etc of its own, with the directory in it, for this mount namespace
  mkdir "$DT/up"; mount -t tmpfs tmpfs "$DT/up" && mkdir -p "$DT/up/rustino" "$DT/up/systemd/system" && cp /etc/{passwd,group,ld.so.cache} "$DT/up/" && mount --bind "$DT/up" /etc
fi
mount --bind "$DT/bin" $B && mount --bind "$DT/units" $U && mount --bind "$DT/etc" $E || { echo "FAIL  bind mounts"; exit 99; }

# --- the stubs: one script under the names of the commands that change something ------------------------------------
cat > "$DT/stubs/step" <<'EOS'
#!/bin/sh
me=${0##*/}
read -r n < "$DT/n"; n=$((n + 1)); echo $n > "$DT/n"; echo "$n $me $*" >> "$DT/steps"
read -r cut < "$DT/cut"; read -r pg < "$DT/pg"
[ "$n" = "$cut" ] && { kill -9 "-$pg"; sleep 5; }
case $me in
  sync) [ -e "$DT/real" ] && exec /usr/bin/sync "$@"
        [ $# -gt 0 ] || set -- $(find /usr/local/bin /etc/systemd/system /etc/rustino $H -type f)
        for f in "$@"; do shift; [ -f "$f" ] && set -- "$@" "$f"; done
        [ $# = 0 ] || { stat -c %i "$@" > "$DT/k1"; sha256sum "$@" | paste -d' ' "$DT/k1" - | cut -d' ' -f1,2 >> "$DT/ondisk"; }; exit 0 ;;
  systemctl)
    # the first call after the files were written: which of them exist only in memory?
    [ -e "$DT/ask" ] && { /usr/bin/rm "$DT/ask"; for f in /usr/local/bin/* /etc/systemd/system/*; do filefrag -v "$f" | grep -q delalloc && echo "$f"; done > "$DT/inmemory"; }
    case "$*" in *WatchdogUSec*) [ -e "$DT/nodog" ] && echo 0 || echo 30s ;; *MainPID*) echo "$n" ;; *NRestarts*) echo 0 ;; esac; exit 0 ;;
  *) exec "/usr/bin/$me" "$@" ;;
esac
EOS
for c in install cp mv rm chmod sync systemctl; do cp "$DT/stubs/step" "$DT/stubs/$c"; done
printf '#!/bin/sh\necho "listening on x"; echo "ready in 1 ms"; echo watching\n' > "$DT/stubs/journalctl"
printf '#!/bin/sh\necho 200\n' > "$DT/stubs/curl"
printf '#!/bin/sh\nexit 0\n' | tee "$DT/stubs/sleep" "$DT/stubs/getent" > /dev/null
chmod 0755 "$DT/stubs/"*

# --- three versions of everything `deploy web` installs: before (.prev), old (installed), stage (new) ---------------
FILES="rweb rweb.service rweb-apply.service rweb-apply.path rweb-diag rweb-diag.socket rweb-diag@.service rweb-log rweb-log.socket rweb-log@.service"
for f in $FILES routerd routerd.service alertd alertd.service; do for v in before old stage; do printf '#!/bin/sh\n# %s of %s\nexit 0\n' "$v" "$f" > "$DT/$v/$f"; done; done
chmod 0755 "$DT"/{before,old,stage}/*
cp "$DT/old/rweb-apply.path" "$DT/stage/rweb-apply.path"; cp "$DT/old/routerd.service" "$DT/stage/routerd.service"   # a unit that did not change
echo "# example" | tee "$DT/stage/rweb.toml.example" > "$DT/stage/alertd.toml.example"
at() { case "$1" in *.*) echo "$U/$1" ;; *) echo "$B/$1" ;; esac; }
reset() { # the old version is installed, the one before it is its .prev
  rm -rf "${B:?}"/* "${U:?}"/* "${E:?}"/*; echo x > $E/rweb.passwd
  cp -p "$DT"/installed/bin/* $B/; cp -p "$DT"/installed/units/* $U/; }
mkdir -p "$DT"/installed/{bin,units}
for f in $FILES; do d=$DT/installed/units; case "$f" in *.*) ;; *) d=$DT/installed/bin ;; esac; cp "$DT/old/$f" "$d/$f"; cp "$DT/before/$f" "$d/$f.prev"; done
keys() { find $B $U $E $H -type f | sort > "$DT/names"; xargs -d '\n' stat -c %i < "$DT/names" > "$DT/k2"; xargs -d '\n' sha256sum < "$DT/names" | paste -d' ' "$DT/k2" - | cut -d' ' -f1,2; }
run() { # run CUT STEP...: deploy STEP with a cut at the CUTth command (0 = none)
  echo "$1" > "$DT/cut"; echo 0 > "$DT/n"; : > "$DT/steps"; shift; keys > "$DT/ondisk"
  { STAGE="$DT/stage" PATH="$DT/stubs:$PATH" setsid -w sh -c 'echo $$ > "$DT/pg"; exec bash "$DT/deploy" "$@"' _ "$@" > "$DT/out" 2>&1; } 2>/dev/null; }
lose() { local f; keys > "$DT/now"; paste -d' ' "$DT/now" "$DT/names" | awk 'NR == FNR {d[$1 $2] = 1; next} !(($1 $2) in d) {print $3}' "$DT/ondisk" - > "$DT/lost"
  while read -r f; do : > "$f"; done < "$DT/lost"; }
same() { [ -s "$2" ] && [ "$(< "$1")" = "$(< "$2")" ]; }
all() { local f; for f in $FILES; do same "$DT/$1/$f" "$(at $f)$2" || { echo "      $f$2 is not the $1 one ($(stat -c %s "$(at $f)$2" 2>/dev/null) bytes)"; return 1; }; done; }
whole() { # after a cut: old or new, nothing empty, and where the new one is in place the old one is its .prev
  local f p; for f in $FILES; do p=$(at $f)
    if same "$DT/stage/$f" "$p" && ! same "$DT/old/$f" "$p"; then same "$DT/old/$f" "$p.prev" || { echo "      cut $1: $f is new but the old one is not its .prev"; return 1; }
    else same "$DT/old/$f" "$p" || { echo "      cut $1: $f has $(stat -c %s "$p" 2>/dev/null || echo no) bytes"; return 1; }
         same "$DT/before/$f" "$p.prev" || same "$DT/old/$f" "$p.prev" || { echo "      cut $1: $f.prev has $(stat -c %s "$p.prev" 2>/dev/null || echo no) bytes"; return 1; }; fi
  done; }

if [ "$DPT_PART" = rest ]; then
# --- 1: no cut ------------------------------------------------------------------------------------------------------
reset; run 0 web; rc=$?; STEPS=$(cat "$DT/n"); cp "$DT/steps" "$DT/full"
[ $rc = 0 ] && pass "deploy web exits 0 ($STEPS steps)" || { fail "deploy web exit $rc"; sed 's/^/      | /' "$DT/out"; }
all stage "" && pass "  the new version is installed" || fail "  installed files"
all old .prev && pass "  the old version is kept as .prev" || fail "  .prev files"
[ "$(stat -c %a $B/rweb $U/rweb.service | xargs)" = "755 644" ] && pass "  modes 755 and 644" || fail "  modes $(stat -c %a $B/rweb $U/rweb.service | xargs)"
ok "  nothing left over" sh -c "[ -z \"\$(find $B $U $E -name '*.deploy-new')\" ]"
lose; all stage "" && all old .prev && [ -s $E/rweb.toml ] && pass "  a cut right after the end loses nothing" || fail "  a cut right after the end"
run 0 web; all stage "" && all old .prev && pass "  the same step again keeps the old version as .prev" || fail "  the same step again"

else
# --- 2: a cut at every step (this part: every third one), then the same step again ---------------------------
reset; run 0 web; STEPS=$(cat "$DT/n"); count=0
for n in $(seq "$STEPS"); do
  [ $((n % 3)) = "$DPT_PART" ] || continue
  count=$((count + 1)); reset; run "$n" web; [ "$(cat "$DT/n")" = "$n" ] || echo "      cut $n: did not stop deploy"
  lose; whole "$n"
  run 0 web && all stage "" && all old .prev || echo "      again after cut $n: not right"
done > "$DT/log"; head -8 "$DT/log"
bad=$(grep -c "cut [0-9]*: [^n]" "$DT/log"); badagain=$(grep -c "again after" "$DT/log")
[ "$bad" = 0 ] && pass "a cut at $count of the $STEPS steps (part $((DPT_PART + 1)) of 3): every file is whole, no .prev is lost" || fail "$bad of $count cuts damaged a file"
[ "$badagain" = 0 ] && pass "  and deploy web again completes it, with the old version as .prev" || fail "  $badagain of $count: not right after running it again"
if [ "$DPT_PART" = 0 ]; then
  # a token handed over in the home directory: at every moment one whole copy of it is on the disk
  [ -d /home/arduino ] || { mount -t tmpfs tmpfs /home && mkdir /home/arduino; }   # not a router
  mount --bind "$DT/home" /home/arduino && H=/home/arduino
  token() { rm -rf "${B:?}"/* "${U:?}"/* "${E:?}"/*; echo secret-one > "$H/.telegram.token.new"; }
  token; run 0 alerts; rc=$?; STEPS=$(cat "$DT/n")
  [ $rc = 0 ] && [ "$(cat $E/telegram.token)" = secret-one ] && [ ! -e "$H/.telegram.token.new" ] && [ "$(stat -c %a $E/telegram.token)" = 600 ] \
    && pass "deploy alerts puts a handed-over token in place (0600)" || { fail "deploy alerts: exit $rc"; tail -3 "$DT/out"; }
  for n in $(seq "$STEPS"); do token; run "$n" alerts; lose
    grep -qx secret-one $E/telegram.token "$H/.telegram.token.new" 2>/dev/null || echo "cut $n"; done > "$DT/log"
  [ ! -s "$DT/log" ] && pass "  a cut at each of its $STEPS steps: the token is never lost" || fail "  the token is lost: $(xargs < "$DT/log")"
fi
exit "$FAILS"
fi
# --- 3: the state of 2026-12-29: installed files empty, .prev good ----------------------------------------------------
reset; for f in rweb rweb.service rweb-diag@.service rweb-log; do : > "$(at $f)"; done
run 0 status; ok "deploy status names the empty files" grep -q "EMPTY FILES.*rweb" "$DT/out"
reset; run "$(sed -n 's/ mv .*rweb.service.deploy-new .*//p' "$DT/full" | tail -1)" web; run 0 status
ok "  and a step that stopped between two files" grep -q "UNFINISHED STEP.*rweb.service.deploy-new" "$DT/out"
reset; for f in rweb rweb.service rweb-diag@.service rweb-log; do : > "$(at $f)"; done; run 0 web; rc=$?
[ $rc = 0 ] && all stage "" && pass "installed files empty: deploy web repairs them" || fail "repair: exit $rc"
ok "  and the good .prev stay" sh -c "cmp $DT/before/rweb $B/rweb.prev && cmp $DT/before/rweb.service $U/rweb.service.prev && cmp $DT/before/rweb-log $B/rweb-log.prev"
reset; : > "$DT/stage/rweb-log"; run 0 web; rc=$?; printf '#!/bin/sh\n# stage of rweb-log\nexit 0\n' > "$DT/stage/rweb-log"
[ $rc != 0 ] && all old "" && all before .prev && pass "an empty file in the stage: refused, nothing changed" || fail "empty staged file: exit $rc"

# --- 4: rollback ------------------------------------------------------------------------------------------------------
reset; run 0 rollback rweb; rc=$?; STEPS=$(cat "$DT/n")
[ $rc = 0 ] && cmp -s "$DT/before/rweb" $B/rweb && cmp -s "$DT/before/rweb.service" $U/rweb.service && pass "rollback rweb: the version before" || fail "rollback: exit $rc"
for n in $(seq "$STEPS"); do reset; run "$n" rollback rweb; lose
  for f in rweb rweb.service; do cmp -s "$DT/old/$f" "$(at $f)" || cmp -s "$DT/before/$f" "$(at $f)" || echo "cut $n: $f"; done; done > "$DT/log"
[ ! -s "$DT/log" ] && pass "  a cut at each of its $STEPS steps: every file is whole" || { fail "  damaged by a cut"; head -5 "$DT/log"; }
reset; : > $B/rweb.prev; run 0 rollback rweb; rc=$?
[ $rc != 0 ] && cmp -s "$DT/old/rweb" $B/rweb && pass "  an empty .prev: refused, the running version stays" || fail "  empty .prev: exit $rc"

# --- 5: a new daemon that does not settle goes back by itself; the version that ran before does not -------------------
reset; for f in routerd routerd.service; do install -m 0755 "$DT/old/$f" "$(at $f)"; cp "$DT/before/$f" "$(at $f).prev"; done
run 0 routerd; rc=$?
[ $rc != 0 ] && cmp -s "$DT/old/routerd" $B/routerd && pass "a new routerd that keeps restarting: back to the old one" || { fail "routerd: exit $rc"; tail -4 "$DT/out"; }
cp "$DT/stage/routerd" $B/routerd; run 0 routerd; rc=$?
[ $rc != 0 ] && cmp -s "$DT/stage/routerd" $B/routerd && grep -q "nothing is rolled back" "$DT/out" && pass "  the same version again: not replaced by an older one" || { fail "  same version: exit $rc"; tail -4 "$DT/out"; }

# --- 5b: wand carries the uplink (and the ssh session that installs it): the new one stays only if it gets online --------
for v in before old stage; do
  printf '#!/bin/sh\n# %s of wand\necho "$1" >> $DT/asked.%s\ncase $1 in --check-config) [ ! -e $DT/refuse ] ;; wait-online) [ ! -e $DT/offline.%s ] ;; esac\n' $v $v $v > "$DT/$v/wand"
  echo "# $v of wand.service" > "$DT/$v/wand.service"; done; chmod 0755 "$DT"/{before,old,stage}/wand
wands() { reset; rm -f "$DT"/asked.* "$DT"/offline.* "$DT/refuse"; for f in wand wand.service; do install -m 0755 "$DT/old/$f" "$(at $f)"; cp "$DT/before/$f" "$(at $f).prev"; done; }
is() { cmp -s "$DT/$1/wand" "$B/wand$2" && cmp -s "$DT/$1/wand.service" "$U/wand.service$2"; }
: > "$DT/nodog"   # the installed unit has no service watchdog
wands; run 0 wand; rc=$?
[ $rc = 0 ] && is stage "" && is old .prev && grep -q wait-online "$DT/asked.stage" && pass "deploy wand: the new one is online and stays, the old one is its .prev" || { fail "deploy wand: exit $rc"; tail -4 "$DT/out"; }
wands; : > "$DT/offline.stage"; run 0 wand; rc=$?
[ $rc != 0 ] && is old "" && grep -q "systemctl.*restart wand" "$DT/steps" && pass "  a new wand that does not get online: the old one is back" || { fail "  offline wand: exit $rc"; tail -4 "$DT/out"; }
[ "$(grep -n 'systemctl.*restart wand' "$DT/steps" | tail -1 | cut -d: -f1)" -gt "$(grep -n ' mv ' "$DT/steps" | tail -1 | cut -d: -f1)" ] && pass "  and wand is started again after the old one is back" || fail "  no restart after going back"
wands; : > "$DT/refuse"; run 0 wand; rc=$?
[ $rc != 0 ] && is old "" && is before .prev && ! grep -q "systemctl.*restart" "$DT/steps" && pass "  a new wand that refuses the config: nothing changed, nothing restarted" || { fail "  refused config: exit $rc"; tail -4 "$DT/out"; }
rm "$DT/nodog"

# --- 6: ext4 itself ---------------------------------------------------------------------------------------------------
if [ "$(stat -f -c %T "$DT")" = ext2/ext3 ] && command -v filefrag > /dev/null; then
  reset; /usr/bin/sync -f "$DT"; install -m 0755 "$DT/stage/rweb" $B/x; filefrag -v $B/x | grep -q delalloc && seen=yes || seen=no; rm $B/x
  : > "$DT/ask"; : > "$DT/real"; run 0 web; c=$(wc -l < "$DT/inmemory")
  if [ $seen = no ]; then echo "SKIP  ext4 does not show what is only in memory here"
  elif [ "$c" = 0 ]; then pass "ext4: a plain install is only in memory, every file of deploy web is on the disk before a service starts"
  else fail "ext4: $c files only in memory when the services start: $(xargs -n1 basename < "$DT/inmemory" | xargs)"; fi
else echo "SKIP  $WORK is not on ext4 (or no filefrag)"; fi
exit "$FAILS"
