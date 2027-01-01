#!/usr/bin/env python3
"""drive.py SECONDS CMD -- PATTERN ANSWER [PATTERN ANSWER ...]: run CMD on a terminal, answer its questions in order."""
import os, pty, re, select, sys, time, signal
i = sys.argv.index('--'); limit = float(sys.argv[1]); cmd = sys.argv[2:i]; rest = sys.argv[i+1:]
steps = list(zip(rest[::2], rest[1::2]))
pid, fd = pty.fork()
if pid == 0:
    os.environ['TERM'] = 'dumb'; os.execvp(cmd[0], cmd)
buf = ''; t0 = time.time(); code = None
while time.time() - t0 < limit:
    r, _, _ = select.select([fd], [], [], 0.2)
    if r:
        try: d = os.read(fd, 4096).decode(errors='replace')
        except OSError: d = ''
        if not d: break
        sys.stdout.write(d.replace('\r', '')); sys.stdout.flush(); buf += d
        if steps and re.search(steps[0][0], buf):
            a = steps.pop(0)[1]; time.sleep(0.15); buf = ''
            os.write(fd, (b'\x03' if a == '^C' else a.encode() + b'\n'))
else:
    print(f'\n[drive: {limit:.0f} s are over]'); os.kill(pid, signal.SIGHUP); time.sleep(1); os.kill(pid, signal.SIGKILL)
try: _, st = os.waitpid(pid, 0); code = os.waitstatus_to_exitcode(st)
except ChildProcessError: pass
print(f'\n[drive: exit {code}, {time.time()-t0:.0f} s, {len(steps)} question(s) never came{": " + steps[0][0] if steps else ""}]')
