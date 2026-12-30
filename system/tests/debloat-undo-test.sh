#!/usr/bin/env bash
# debloat-undo-test: `debloat undo` (the desktop comes back) with stand-ins for apt, dpkg and systemd-run, WITHOUT root and
# without changing the board.                                              bash debloat-undo-test.sh [DEBLOAT]
# What apt itself would do is a question for `apt-get -s` on the board; this checks the guards around it.
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
DB=${1:-$HOME/bin/debloat}
if [ -z "${DUT_INNER:-}" ]; then
  exec env DUT_INNER=1 unshare --user --map-root-user --net --pid --fork --kill-child --mount-proc --mount bash "$0" "$DB"
fi
T=$(mktemp -d); export T; trap 'rm -rf --one-file-system "$T"' EXIT; FAILS=0
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); sed 's/^/      | /' "$T/out" | tail -6; }
mkdir -p "$T"/{stubs,flag}
sed -e "s|^STATE=.*|STATE=$T/state|; s|^FLAG=.*|FLAG=$T/flag/burned|; s|/boot/efi|$T/efi|g; s|/boot/initrd|$T/boot/initrd|g; s|^UNITS=.*|UNITS=$T/units|" "$DB" > "$T/debloat"
cat > "$T/stubs/apt-get" <<'EOS'
#!/bin/sh
echo " $* " >> $T/apt
case " $* " in
  *" update "*) [ ! -e $T/offline ] ;;
  *" -s "*) [ -e $T/nosuch ] && { echo "E: Unable to locate package xfce4"; exit 100; }
     for p in $(cat $T/list); do echo "Inst $p (1.0 Debian [arm64])"; done; cat $T/extra 2>/dev/null; exit 0 ;;
  *" --download-only "*) echo "Get:1 x"; [ ! -e $T/baddl ] ;;
  *" install "*) [ -e $T/halfway ] && { head -1 $T/list > $T/have; exit 100; }
     [ -e $T/efichange ] && . $T/efichange
     for p in $(cat $T/list); do echo "Setting up $p (1.0)"; done; cp $T/list $T/have ;;
esac
EOS
cat > "$T/stubs/dpkg-query" <<'EOS'
#!/bin/sh
[ "$1" = -L ] && { printf '%s\n' /usr/bin/xfce4 /usr/lib/systemd/system/lightdm.service /lib/systemd/system/man.timer /usr/lib/systemd/system/x@.service /usr/lib/systemd/system/idle.service; exit 0; }
for p; do :; done; grep -qx "$p" $T/have && echo "ii "
EOS
printf '#!/bin/sh\n[ "$1" = --audit ] && [ -e $T/broken ] && echo half\n[ "$1" = --configure ] && { echo configure >> $T/apt; rm -f $T/broken; }\nexit 0\n' > "$T/stubs/dpkg"
printf '#!/bin/sh\necho "$*" >> $T/marks; cat >> $T/marks 2>/dev/null; exit 0\n' > "$T/stubs/apt-mark"
cat > "$T/stubs/systemctl" <<'EOS'
#!/bin/sh
case "$1" in
  is-enabled) shift; for u; do [ "$u" = idle.service ] && echo static && continue; grep -qx "$u" $T/off && echo disabled || echo enabled; done; exit 1 ;;
  disable) [ -e $T/nodisable ] && exit 1; shift; printf '%s\n' "$@" >> $T/off; exit 0 ;;
esac
exit 3   # is-active: no run going on
EOS
export I=initrd.img-7.2
cat > "$T/stubs/systemd-run" <<'EOS'
#!/bin/sh
echo "$*" > $T/run; log=$(echo "$*" | sed -n 's/.*StandardOutput=append:\([^ ]*\).*/\1/p')
while [ "$1" != /bin/sh ]; do shift; done; "$@" >> "$log" 2>&1; exit 0
EOS
printf '#!/bin/sh\nexit 0\n' > "$T/stubs/sync"; chmod 755 "$T"/stubs/*
printf 'xfce4\nlightdm\narduino-app-lab\nchromium\n' > "$T/list"
fresh() { rm -rf "$T"/state* "$T"/{apt,marks,run,extra,have,offline,nosuch,baddl,halfway,efichange,broken,off,units,nodisable,efi,efi.was,boot}; mkdir -p "$T"/{state,boot,efi/{id/7.2,loader/entries}}; : > "$T/have"; : > "$T/off"; : > "$T/apt"
  cp "$T/list" "$T/state/removed.txt"; printf 'xfce4\nssh\n' > "$T/state/manual-before.txt"; echo kernel > "$T/efi/id/7.2/linux"; echo "options quiet" > "$T/efi/loader/entries/a.conf"; echo image > "$T/boot/$I"; chmod 644 "$T/boot/$I"; cp "$T/boot/$I" "$T/efi/id/7.2/$I"; cp -a "$T/efi" "$T/efi.was"; chmod 600 "$T/efi/id/7.2/$I"; echo 1 > "$T/flag/burned"; }
undo() { PATH="$T/stubs:$PATH" POLL=0 bash "$T/debloat" undo > "$T/out" 2>&1 < /dev/null; }
installed() { grep -v -e ' -s ' -e ' --download-only ' "$T/apt" | grep -q ' install '; }
refused() { # refused NAME WORDS: nothing installed, the record is still there
  undo; [ $? != 0 ] && ! installed && [ -s "$T/state/removed.txt" ] && grep -q "$2" "$T/out" && pass "$1" || fail "$1"; }

fresh; undo; rc=$?
[ $rc = 0 ] && grep -q "RESULT: OK" "$T/out" && cmp -s "$T/list" "$T/have" && [ ! -e "$T/state" ] && ls -d "$T"/state.undone-* > /dev/null && pass "undo: every package is back, the record is put away" || fail "undo: exit $rc"
[ "$(grep -c ' install ' "$T/apt")" = 3 ] && [ "$(grep ' install ' "$T/apt" | grep -e '--no-install-recommends' | grep -c -e '--no-remove')" = 3 ] && pass "  apt is told: nothing recommended, nothing removed" || fail "  apt's options"
grep -q 'NEEDRESTART_SUSPEND=1' "$T/run" && pass "  it runs apart from the ssh session, and restarts no service" || fail "  systemd-run"
[ "$(grep -n -m1 ' --download-only ' "$T/apt" | cut -d: -f1)" -lt "$(grep -n ' install ' "$T/apt" | grep -v -e ' -s ' -e '--download-only' | tail -1 | cut -d: -f1)" ] && pass "  everything is downloaded before the first package is installed" || fail "  order"
fresh; echo "Remv openssh-server [1.0]" > "$T/extra"; refused "apt would remove something: refused" "would remove: openssh-server"
fresh; echo "Inst arduino-router [0.11.0] (0.12.0 Arduino [arm64])" > "$T/extra"; refused "apt would upgrade a protected package: refused" "arduino-router"
fresh; echo "Inst plymouth (24 Debian [arm64])" > "$T/extra"; refused "apt would add something that changes how it boots: refused" "plymouth"
fresh; echo "Inst linux-image-7.3.0-arduino1+ (7.3 Arduino [arm64])" > "$T/extra"; refused "  a new kernel too" "linux-image-7.3.0"
fresh; : > "$T/nosuch"; refused "a package that no longer exists: says which" "Unable to locate package xfce4"
fresh; rm "$T/flag/burned"; refused "the MCU flag is missing: refused" "flag"
fresh; : > "$T/offline"; undo; [ $? = 0 ] && grep -q "going on with what is there" "$T/out" && pass "old package lists are enough if they can be used" || fail "offline lists"
fresh; : > "$T/baddl"; undo; [ $? != 0 ] && ! installed && [ -s "$T/state/removed.txt" ] && grep -q "RESULT: PROBLEMS" "$T/out" && pass "the download breaks off: nothing is installed, it can be run again" || fail "broken download"
rm "$T/baddl"; undo; [ $? = 0 ] && grep -q "RESULT: OK" "$T/out" && pass "  and the next run finishes" || fail "  next run"
fresh; : > "$T/halfway"; undo; rc=$?; rm "$T/halfway"; : > "$T/broken"
[ $rc != 0 ] && grep -q "still missing: lightdm" "$T/out" && pass "installed halfway: says what is missing" || fail "halfway"
undo; [ $? = 0 ] && grep -qx configure "$T/apt" && pass "  the next run repairs dpkg and finishes" || fail "  repair"
same() { diff -r "$T/efi" "$T/efi.was" > /dev/null && [ "$(cat "$T/boot/$I")" = image ] && ! ls "$T/boot" | grep -q debloat-new; }
rebuilt='echo rebuilt > $T/boot/$I; cp $T/boot/$I $T/efi/id/7.2/$I; echo "options debug" > $T/efi/loader/entries/a.conf'
fresh; echo "$rebuilt" > "$T/efichange"; undo; rc=$?
[ $rc = 0 ] && same && grep -q "RESULT: OK" "$T/out" && pass "the start-up image and the boot menu were rewritten: the old ones are back, in /boot too" || fail "rewritten start-up files: exit $rc"
[ "$(stat -c %a "$T/boot/$I")" = 644 ] && pass "  with the mode they had" || fail "  mode $(stat -c %a "$T/boot/$I")"
fresh; echo 'rm $T/efi/id/7.2/linux' > "$T/efichange"; undo; [ $? = 0 ] && same && pass "  a boot file is gone: it is back" || fail "  a boot file is gone"
bootbad() { # bootbad NAME CHANGE WORDS: warns, keeps the record, leaves the desktop's services alone
  fresh; echo "$2" > "$T/efichange"; undo
  [ $? != 0 ] && grep -q "CHANGED (do not reboot" "$T/out" && grep -q -e "$3" "$T/out" && [ -s "$T/state/removed.txt" ] && [ ! -s "$T/off" ] && pass "$1" || fail "$1"; }
bootbad "  a boot file is new: warns, and leaves it" 'echo x > $T/efi/loader/entries/b.conf' "b.conf: is new"
[ -e "$T/efi/loader/entries/b.conf" ] || fail "  b.conf is gone"
bootbad "  the saved copy is damaged: warns, and does not use it" "$rebuilt"'; echo junk > $T/state/efi-copy-undo/id/7.2/$I' "saved copy is damaged"
[ "$(cat "$T/efi/id/7.2/$I")" = rebuilt ] || fail "  a damaged copy was used"
# a cut at every step of putting them back, then `debloat status`
bad=""; again=""; for n in 1 2 3 4 5 6 7 8 9 10 11 12; do
  fresh; echo "$rebuilt" > "$T/efichange"; : > "$T/steps"
  for c in cp mv sync; do printf '#!/bin/sh\nif [ -e $T/run ]; then echo x >> $T/steps; [ "$(wc -l < $T/steps)" = %s ] && { [ %s = cp ] && head -c 2 "$1" > "$2"; kill -9 $PPID; exit 1; }; fi\n[ %s = sync ] || exec /usr/bin/%s "$@"\n' "$n" $c $c $c > "$T/stubs/$c"; chmod 755 "$T/stubs/$c"; done
  { undo; } 2> /dev/null; rm "$T"/stubs/{cp,mv}; printf '#!/bin/sh\nexit 0\n' > "$T/stubs/sync"
  if [ -e "$T/state" ]; then PATH="$T/stubs:$PATH" POLL=0 bash "$T/debloat" status > "$T/out" 2>&1 || { grep -q "debloat undo, again" "$T/out" && undo && again+=" $n"; } || bad+=" $n(exit)"; fi
  same || bad+=" $n"; done
[ -z "$bad" ] && [ "$again" = " 1 2 3" ] && pass "  a cut at each of 12 steps: debloat status finishes it, or says to run undo again" || fail "  wrong after a cut at:$bad; undo again at:$again"
# the desktop's services
fresh; undo; [ $? = 0 ] && [ "$(xargs < "$T/units")" = "lightdm.service man.timer" ] && [ "$(sort "$T/off" | xargs)" = "lightdm.service man.timer" ] && pass "what the packages start at boot is off until switch-mode desktop, and written down" || fail "desktop's services: $(xargs < "$T/units") / $(xargs < "$T/off")"
fresh; : > "$T/nodisable"; undo; [ $? != 0 ] && [ -s "$T/state/removed.txt" ] && grep -q "could not switch these off" "$T/out" && pass "  if that fails it says so and can be run again" || fail "  cannot switch off"
rm "$T/nodisable"; echo lightdm.service > "$T/off"; PATH="$T/stubs:$PATH" POLL=0 bash "$T/debloat" status > "$T/out" 2>&1; [ $? = 0 ] && [ "$(xargs < "$T/units")" = "lightdm.service man.timer" ] && pass "  debloat status finishes it, and the list stays whole" || fail "  finishing with status"
! grep -q "signal 13" "$T/out" && pass "no stray messages" || fail "stray messages"
echo "== $FAILS failure(s)"; exit "$FAILS"
