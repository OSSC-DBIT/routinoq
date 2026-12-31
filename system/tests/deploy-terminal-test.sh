#!/usr/bin/env bash
# deploy-terminal-test: the real `deploy terminal` and `terminal-off` steps, and then logins through a REAL sshd: the
# dashboard opens at an ssh login and never stands in anybody's way. WITHOUT root, in throwaway namespaces with temporary
# directories mounted over /usr/local/bin, /etc/profile.d and the home directory; the sshd listens inside them only.
#                                                               bash deploy-terminal-test.sh DEPLOY STAGE
# STAGE holds rtui and rtui-login.sh. Needs sshd and python3 (which plays the terminal).
set -uo pipefail
export PATH="/usr/sbin:/sbin:$PATH"
DEPLOY=$(readlink -f "${1:-$HOME/bin/stage/deploy}"); STAGE=$(readlink -f "${2:-$HOME/bin/stage}")
ME=$(id -un); UID0=$(id -u); GID0=$(id -g)
if [ -z "${DTT_INNER:-}" ]; then
  exec env DTT_INNER=1 DTT_ME="$ME" DTT_UID="$UID0" DTT_GID="$GID0" unshare --user --map-root-user --net --pid --fork --kill-child --mount-proc --mount bash "$0" "$DEPLOY" "$STAGE"
fi
T=$(mktemp -d); export T; FAILS=0
trap 'rm -rf --one-file-system "$T"' EXIT
pass() { echo "PASS  $1"; }
fail() { echo "FAIL  $1"; FAILS=$((FAILS + 1)); }
is() { if [ "$2" = "$3" ]; then pass "$1"; else fail "$1 (got '$2', want '$3')"; fi; }
mkdir -p "$T"/{bin,profile.d,home/.ssh,units,etc,stubs}; chmod 0700 "$T/home" "$T/home/.ssh"; chmod 0755 "$T"
echo "PS1='ready> '" | tee "$T/home/.bash_profile" > "$T/home/.bashrc"
# (sshd gives a terminal to the group tty if there is one; in here there is only the user's own)
grep -v '^tty:' /etc/group > "$T/group"
{ grep -v "^$DTT_ME:" /etc/passwd; echo "$DTT_ME:x:$DTT_UID:$DTT_GID::$T/home:/bin/bash"; } > "$T/passwd"
echo router > "$T/mode"
# systemctl: the board is a router or a desktop, as $T/mode says; and what deploy tells it is written down
printf '#!/bin/sh\necho "$*" >> %s/calls\ncase "$*" in "is-active -q graphical.target") [ "$(cat %s/mode)" = desktop ] ;; is-*) exit 3 ;; esac\n' "$T" "$T" > "$T/stubs/systemctl"; chmod 0755 "$T/stubs/systemctl"
mount --bind "$T/bin" /usr/local/bin && mount --bind "$T/profile.d" /etc/profile.d && mount --bind "$T/passwd" /etc/passwd && mount --bind "$T/group" /etc/group &&
  mount --bind "$T/units" /etc/systemd/system && mount --bind "$T/stubs/systemctl" "$(readlink -f "$(command -v systemctl)")" || { echo "FAIL  bind mounts"; exit 99; }
ip link set lo up
# terminals of our own: sshd gives a new one to the user, which is not possible with those of the machine
mount -t devpts -o newinstance,ptmxmode=0666,mode=0620 devpts /dev/pts && mount --bind /dev/pts/ptmx /dev/ptmx || { echo "FAIL  no terminals"; exit 99; }
d() { STAGE=${ST:-$STAGE} bash "$DEPLOY" "$@"; }

# --- the step ------------------------------------------------------------------------------------------------
mkdir "$T/bad"; cp "$STAGE/rtui-login.sh" "$T/bad/"; printf '#!/bin/sh\nexit 1\n' > "$T/bad/rtui"; chmod +x "$T/bad/rtui"
ST=$T/bad d terminal > "$T/out" 2>&1; is "a program that does not work: refused" "$? $(ls "$T/bin" "$T/profile.d" | grep -c rtui)" "1 0"
d terminal > "$T/out" 2>&1; rc=$?; sed 's/^/      | /' "$T/out"
is "deploy terminal" "$rc" 0
cmp -s "$STAGE/rtui" /usr/local/bin/rtui && cmp -s "$STAGE/rtui-login.sh" /etc/profile.d/rtui.sh && pass "  the program and the login file are in place" || fail "  files"
is "  the login file: everybody reads it, nobody runs it" "$(stat -c %a /etc/profile.d/rtui.sh)" 644
is "  no unit, nothing that listens" "$(ls "$T/units" | wc -l) $(ss -Hltn | wc -l)" "0 0"
is "  status says so" "$(d status 2>/dev/null | grep -c 'rtui): installed, at ssh logins on')" 1

# --- a real sshd, as the user -------------------------------------------------------------------------------
K=$T/home/.ssh; ssh-keygen -q -t ed25519 -N '' -f "$T/hostkey"; ssh-keygen -q -t ed25519 -N '' -f "$K/id"; cp "$K/id.pub" "$K/authorized_keys"; chmod 600 "$K/authorized_keys"
sftp=$(ls /usr/lib/openssh/sftp-server /usr/libexec/openssh/sftp-server 2>/dev/null | sed -n 1p)
printf 'Port 2222\nListenAddress 127.0.0.1\nHostKey %s\nPidFile none\nUsePAM no\nPrintMotd no\nStrictModes no\nAcceptEnv LANG LC_*\nSubsystem sftp %s\n' "$T/hostkey" "$sftp" > "$T/sshd_config"
printf 'Host h\n  HostName 127.0.0.1\n  Port 2222\n  User %s\n  IdentityFile %s\n  IdentitiesOnly yes\n  StrictHostKeyChecking no\n  UserKnownHostsFile %s/known\n  LogLevel ERROR\n' "$DTT_ME" "$K/id" "$T" > "$T/cfg"
as_user() { unshare --user --map-user="$DTT_UID" --map-group="$DTT_GID" "$@"; }
as_user "$(command -v sshd)" -D -e -f "$T/sshd_config" 2> "$T/sshd.log" & 
for _ in $(seq 50); do (exec 3<> /dev/tcp/127.0.0.1/2222) 2>/dev/null && break; sleep .1; done
# plain things: exactly what they say, nothing from the dashboard
S=(as_user ssh -F "$T/cfg")
is "ssh h true: silence" "$("${S[@]}" h true 2>&1 | wc -c)" 0
is "ssh h COMMAND: its words only" "$("${S[@]}" h 'echo a; echo b >&2' 2>&1 | tr '\n' ' ')" "a b "
is "ssh h with a login shell for a command" "$("${S[@]}" h "bash -lc 'echo hi'" 2>&1)" hi
is "ssh -T h, commands on stdin (a login shell without a terminal)" "$(echo 'echo in; exit' | "${S[@]}" -T h 2>&1 | tail -1)" in
head -c 300000 /dev/urandom > "$T/home/data"; is "ssh h cat FILE: byte by byte (backup-to-server)" "$("${S[@]}" h cat data | cksum)" "$(cksum < "$T/home/data")"
as_user scp -q -F "$T/cfg" h:data "$T/got" && cmp -s "$T/got" "$T/home/data" && pass "scp" || fail "scp"
as_user scp -O -q -F "$T/cfg" h:data "$T/got2" && cmp -s "$T/got2" "$T/home/data" && pass "scp, the old way" || fail "scp -O"
echo "get data $T/got3" | as_user sftp -q -b - -F "$T/cfg" h > /dev/null && cmp -s "$T/got3" "$T/home/data" && pass "sftp" || fail "sftp"
if command -v rsync > /dev/null; then as_user rsync -e "ssh -F $T/cfg" h:data "$T/got4" && cmp -s "$T/got4" "$T/home/data" && pass "rsync" || fail "rsync"; else echo "SKIP  rsync is not here"; fi
is "rtui --feed over ssh (rtui --ssh HOST): numbers at once" "$("${S[@]}" h rtui --feed < /dev/null | grep -c '^{')" 1

# --- somebody at a terminal -------------------------------------------------------------------------------------
cat > "$T/type.py" <<'PY'
# type.py "ssh args" [TERM]: logs in with a terminal; says: did the dashboard open, how soon after q the shell answers
import os, pty, select, sys, time, fcntl, termios, struct, subprocess
args, term = sys.argv[1].split(), (sys.argv[2:] or ["xterm-256color"])[0]
m, s = pty.openpty(); fcntl.ioctl(s, termios.TIOCSWINSZ, struct.pack("HHHH", 40, 120, 0, 0))
p = subprocess.Popen(["ssh", "-F", os.environ["T"] + "/cfg", *args], stdin=s, stdout=s, stderr=s, start_new_session=True, env={**os.environ, "TERM": term},
                     preexec_fn=lambda: fcntl.ioctl(0, termios.TIOCSCTTY, 0))
seen = b""
def until(what, t):
    global seen
    end = time.time() + t
    while time.time() < end:
        if any(w in seen for w in what): return True
        if select.select([m], [], [], .05)[0]:
            try: seen += os.read(m, 65536)
            except OSError: return any(w in seen for w in what)
    return False
OPEN = b"\x1b[?1049h"
# a shell without the dashboard says its prompt ($PS1 of the test's home: "ready> ")
opened = until([OPEN, b"ready> "], 6) and OPEN in seen
if opened:
    until([b"\x1b[?2026l", b"Internet"], 3); time.sleep(1)
    seen = b""; t = time.time(); os.write(m, b"q"); until([b"\x1b[?1049l"], 5)
else: t = time.time()
seen = b""; os.write(m, b"echo A$((40+2))Z\n"); shell = until([b"A42Z"], 5); took = time.time() - t
again = ""
if shell and opened:
    seen = b""; os.write(m, b"bash -l\n"); again = "again " if until([OPEN], 1.5) else ""
    os.write(m, b"exit\n")
print(f"{'opens' if opened else 'no dashboard'}, {again}{'shell' if shell else 'NO SHELL'}" + (" at once" if shell and took < 2 else ""))
os.write(m, b"exit\n")
try: p.wait(3)
except subprocess.TimeoutExpired: p.kill()
PY
login() { as_user python3 "$T/type.py" "$@" 2>&1 | tail -1; }
is "a login: the dashboard, q, and the shell; not again in a shell inside it" "$(login h)" "opens, shell at once"
is "ssh -t h bash: straight to the shell" "$(login '-t h bash')" "no dashboard, shell at once"
is "a terminal that can do nothing" "$(login h dumb)" "no dashboard, shell at once"
touch "$T/home/.no-rtui"; is "~/.no-rtui: straight to the shell" "$(login h)" "no dashboard, shell at once"; rm "$T/home/.no-rtui"
echo desktop > "$T/mode"; is "the board is a desktop: straight to the shell" "$(login h)" "no dashboard, shell at once"; echo router > "$T/mode"
# whatever happens to the program, there is a shell
cp /usr/local/bin/rtui "$T/rtui"
for how in 'exit 3' 'kill -9 $$' 'kill -SEGV $$' 'kill -INT $$' 'echo rubbish; exit 0'; do
  rm -f /usr/local/bin/rtui; printf '#!/bin/sh\n%s\n' "$how" > /usr/local/bin/rtui; chmod 0755 /usr/local/bin/rtui; is "the program does '$how'" "$(login h)" "no dashboard, shell at once"
done
rm -f /usr/local/bin/rtui; : > /usr/local/bin/rtui; chmod 0755 /usr/local/bin/rtui; is "the program is empty (a power cut)" "$(login h)" "no dashboard, shell at once"
rm -f /usr/local/bin/rtui; is "the program is gone" "$(login h)" "no dashboard, shell at once"
cp "$T/rtui" /usr/local/bin/rtui
: > /etc/profile.d/rtui.sh; is "the login file is empty (a power cut)" "$(login h)" "no dashboard, shell at once"

# --- again, back, off -------------------------------------------------------------------------------------------
d terminal > /dev/null 2>&1; is "deploy terminal again: it opens again" "$? $(login h)" "0 opens, shell at once"
mkdir "$T/next"; cp "$STAGE/rtui-login.sh" "$T/next/"; { cat "$STAGE/rtui"; echo; } > "$T/next/rtui"; chmod 0755 "$T/next/rtui"
ST=$T/next d terminal > /dev/null 2>&1; cmp -s /usr/local/bin/rtui.prev "$STAGE/rtui" && pass "a newer one: the older is kept" || fail "no rtui.prev"
d rollback rtui > /dev/null 2>&1; rc=$?; cmp -s /usr/local/bin/rtui "$STAGE/rtui" && is "rollback rtui" $rc 0 || fail "rollback rtui"
d terminal-off > /dev/null 2>&1; is "deploy terminal-off: straight to the shell" "$? $(login h)" "0 no dashboard, shell at once"
[ -x /usr/local/bin/rtui ] && pass "  the program stays" || fail "  the program is gone"
[ $FAILS = 0 ] || sed "s/^/sshd: /" "$T/sshd.log" | tail -5
echo "== $FAILS failure(s)"; exit $((FAILS > 0))
