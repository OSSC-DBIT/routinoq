#!/usr/bin/env python3
"""Board-side orchestrator for the stock-baseline benchmark (stdlib only, runs as `arduino`).

Read-only towards the stock stack: it never writes to the MCU, never uploads sketches, never
touches systemd units and never opens /dev/ttyHS1. It only:
  - reads /proc, /sys and `systemctl show`;
  - starts ONE temporary container (`rustino-bench-py`, App Lab's image, user and socket mount,
    no App Lab labels) and removes it at the end;
  - calls `$/version`, a temporary echo method served by our own process, and the sketch's
    read-only `get_state` (one call in flight, abort after 5 consecutive failures);
  - in the `mcu` phase, optionally runs a self-terminating CPU load (`unoq-agent burn`).

Usage: python3 run_board.py [--pilot] [--phases snapshot,footprint,coldstart,ipc,compute,mcu]
"""
from __future__ import annotations

import argparse
import datetime
import json
import os
import re
import hashlib
import subprocess
import sys
import threading
import time
from pathlib import Path

HOME = Path.home()
BENCH = HOME / "rustino-bench"
AGENT = str(BENCH / "bin" / "unoq-agent")
IMG = "ghcr.io/arduino/app-bricks/python-apps-base:0.13.2"
CTR = "rustino-bench-py"
SOCK = "/var/run/arduino-router.sock"
ROUTER_GID = "109"
ECHO = "rustino.bench.echo"
MCU_METHOD = "get_state"
STATE_RE = re.compile(r"^R\d D\d L\d C\d+ A\d X\d H\d T:")
TEMP_ABORT_MC = 80_000
SCHEMA_VERSION = 1  # CSV/JSON schema of lat/compute/coldstart/meta/runs files; bump only with analysis changes


def config(pilot: bool) -> dict:
    """Every iteration count the phases use. Recorded verbatim in manifest.json."""
    if pilot:
        return {"trials": 3, "footprint_window_s": 5, "coldstart_reps_exec": 3, "coldstart_reps_run": 3,
                "ipc_sizes": [16, 64, 256, 4096, 65536], "ipc_warmup": 10, "ipc_iters": 50, "ipc_iters_64k": 50,
                "ipc_tput_calls": 200, "ipc_window": 32, "compute_samples": 10000, "compute_batches": 20,
                "mcu_iters": 50, "mcu_warmup": 10, "load_threads": 4, "temp_abort_mc": TEMP_ABORT_MC}
    return {"trials": 3, "footprint_window_s": 30, "coldstart_reps_exec": 30, "coldstart_reps_run": 15,
            "ipc_sizes": [16, 64, 256, 4096, 65536], "ipc_warmup": 100, "ipc_iters": 5000, "ipc_iters_64k": 2000,
            "ipc_tput_calls": 4000, "ipc_window": 32, "compute_samples": 10000, "compute_batches": 300,
            "mcu_iters": 2000, "mcu_warmup": 100, "load_threads": 4, "temp_abort_mc": TEMP_ABORT_MC}
CLK_TCK = os.sysconf("SC_CLK_TCK")


def log(*a):
    print(time.strftime("%H:%M:%S"), *a, flush=True)


def run(argv, check=True, timeout=None):
    return subprocess.run(argv, check=check, capture_output=True, text=True, timeout=timeout)


def read(path, default=""):
    try:
        return Path(path).read_text().strip()
    except OSError:
        return default


# ---------------------------------------------------------------------------------- probes
def temps():
    out = {}
    for z in sorted(Path("/sys/class/thermal").glob("thermal_zone*")):
        t = read(z / "temp")
        if t.lstrip("-").isdigit():
            out[read(z / "type")] = int(t)
    return out


def freqs():
    return {f"cpu{c}": int(read(f"/sys/devices/system/cpu/cpu{c}/cpufreq/scaling_cur_freq", "0") or 0)
            for c in range(os.cpu_count() or 4)}


def proc_cpu_s(pid):
    try:
        f = read(f"/proc/{pid}/stat").rsplit(")", 1)[1].split()
        return (int(f[11]) + int(f[12])) / CLK_TCK  # utime + stime
    except (IndexError, ValueError):
        return None


def proc_mem(pid):
    st = {}
    for line in read(f"/proc/{pid}/status").splitlines():
        k, _, v = line.partition(":")
        if k in ("VmRSS", "VmHWM", "Threads", "RssAnon", "RssFile", "RssShmem"):
            st[k] = v.strip()
    pss = None
    for line in read(f"/proc/{pid}/smaps_rollup").splitlines():
        if line.startswith("Pss:"):
            pss = line.split()[1] + " kB"
    st["Pss"] = pss if pss else "unreadable (root-owned, no sudo)"
    st["cmd"] = read(f"/proc/{pid}/cmdline").replace("\0", " ")[:160]
    return st


def unit_show(unit):
    props = "MainPID,MemoryCurrent,MemoryPeak,CPUUsageNSec,TasksCurrent,ActiveState,ExecMainStartTimestamp"
    r = run(["systemctl", "show", unit, "-p", props], check=False)
    return dict(line.split("=", 1) for line in r.stdout.splitlines() if "=" in line)


def router_pid():
    return int(unit_show("arduino-router").get("MainPID", "0"))


def find_pid(token):
    for p in Path("/proc").iterdir():
        if p.name.isdigit():
            c = read(p / "cmdline").replace("\0", " ")
            if token in c and "docker" not in c.split(" ")[0]:
                return int(p.name)
    return None


# ------------------------------------------------------------------------------- container
def ctr_start():
    run(["docker", "rm", "-f", CTR], check=False)
    run(["docker", "run", "-d", "--rm", "--name", CTR, "--network", "none",
         "--user", "1000:1000", "--group-add", ROUTER_GID,
         "-v", f"{SOCK}:{SOCK}", "-v", f"{BENCH}:/bench",
         "--entrypoint", "sleep", IMG, "infinity"])


def ctr_stop():
    run(["docker", "rm", "-f", CTR], check=False)


class Ctx:
    def __init__(self, out: Path, pilot: bool):
        self.out = out
        self.cout = Path("/bench") / out.relative_to(BENCH)
        self.pilot = pilot
        self.cfg = config(pilot)
        self.runs = out / "runs.jsonl"
        self.cooldowns = []
        self.phase_times = []

    def p(self, name, container):
        return str((self.cout if container else self.out) / name)

    def record(self, **kw):
        with open(self.runs, "a") as fh:
            fh.write(json.dumps(kw) + "\n")


CALLERS = {
    # name: (impl, env, argv prefix, in container)
    "python-docker": ("python", "docker", ["docker", "exec", CTR, "python3", "/bench/py/stock_bench.py"], True),
    "rust-host": ("rust", "host", [AGENT], False),
    "rust-docker": ("rust", "docker", ["docker", "exec", CTR, "/bench/bin/unoq-agent"], True),
}


def call_harness(ctx, caller, cmd, flags, timeout=3600):
    imp, env, prefix, inside = CALLERS[caller]
    argv = list(prefix) + [cmd, "--impl", imp, "--env", env]
    for k, v in flags.items():
        argv += [f"--{k}", str(v)]
    argv += ["--meta", ctx.p("meta.jsonl", inside)]
    if cmd in ("lat", "compute"):
        argv += ["--out", ctx.p(f"{cmd if cmd == 'compute' else 'lat'}.csv", inside)]
    rpid = router_pid()
    r0, t0, tb, fb = proc_cpu_s(rpid), time.time(), temps(), freqs()
    r = run(argv, check=False, timeout=timeout)
    r1, t1, ta, fa = proc_cpu_s(rpid), time.time(), temps(), freqs()
    ctx.record(caller=caller, cmd=cmd, flags=flags, rc=r.returncode, wall_s=round(t1 - t0, 3),
               router_cpu_s=None if r0 is None or r1 is None else round(r1 - r0, 3),
               temps_before=tb, temps_after=ta, freqs_before=fb, freqs_after=fa,
               stderr=r.stderr[-400:])
    if r.returncode != 0:
        log(f"  ! {caller} {cmd} rc={r.returncode}: {r.stderr.strip()[-200:]}")
    return r


def rotated(items, k):
    k %= len(items)
    return items[k:] + items[:k]


def hot(limit=TEMP_ABORT_MC):
    t = temps()
    return max(t.values()) >= limit if t else False


# ---------------------------------------------------------------------------------- phases
def phase_snapshot(ctx):
    cmds = {
        "uname": ["uname", "-a"], "os_release": ["cat", "/etc/os-release"], "debian_version": ["cat", "/etc/debian_version"],
        "ldd": ["ldd", "--version"], "lscpu": ["lscpu"], "meminfo": ["cat", "/proc/meminfo"], "swaps": ["cat", "/proc/swaps"],
        "uptime": ["uptime"], "loadavg": ["cat", "/proc/loadavg"], "docker_version": ["docker", "version", "--format", "{{.Server.Version}}"],
        "docker_images": ["docker", "images", "--format", "{{.Repository}}:{{.Tag}} {{.ID}} {{.Size}}"],
        "docker_ps": ["docker", "ps", "--format", "{{.Names}} {{.Image}} {{.Status}}"],
        "router_unit": ["systemctl", "cat", "arduino-router"], "router_version": [AGENT, "version"],
        "image_python": ["docker", "run", "--rm", "--network", "none", "--entrypoint", "sh", IMG, "-c",
                         "python3 --version; pip list 2>/dev/null | grep -i -E 'arduino|msgpack|numpy'; cat /etc/debian_version; ldd --version | head -1"],
    }
    snap = {k: run(v, check=False).stdout.strip() for k, v in cmds.items()}
    snap["governors"] = {f"cpu{c}": read(f"/sys/devices/system/cpu/cpu{c}/cpufreq/scaling_governor") for c in range(4)}
    snap["freq_limits"] = {f"cpu{c}": [read(f"/sys/devices/system/cpu/cpu{c}/cpufreq/scaling_min_freq"),
                                         read(f"/sys/devices/system/cpu/cpu{c}/cpufreq/scaling_max_freq")] for c in range(4)}
    snap["freqs"], snap["temps"] = freqs(), temps()
    snap["thermal_trips_zone0"] = {t.name: read(t) for t in Path("/sys/class/thermal/thermal_zone0").glob("trip_point_*_temp")}
    rp = router_pid()
    snap["router_cmdline"] = read(f"/proc/{rp}/cmdline").replace("\0", " ")
    snap["ttyHS1_note"] = "not opened: baud taken from the router command line (--serial-baudrate)"
    snap["ttyHS1_sysfs"] = {p.name: read(p) for p in Path("/sys/class/tty/ttyHS1").glob("*") if p.is_file() and p.name in ("dev", "uevent")}
    snap["timestamp"] = datetime.datetime.now().isoformat()
    (ctx.out / "snapshot.json").write_text(json.dumps(snap, indent=2))
    log("snapshot written")


def phase_footprint(ctx):
    window = ctx.cfg["footprint_window_s"]
    fp = {"window_s": window, "services": {}, "clients": {}}
    units = ["arduino-router", "arduino-app-cli", "docker", "containerd"]
    before = {u: unit_show(u) for u in units}
    pids = {u: int(before[u].get("MainPID", "0")) for u in units}
    c0 = {u: proc_cpu_s(p) for u, p in pids.items()}
    time.sleep(window)
    after = {u: unit_show(u) for u in units}
    for u in units:
        b, a, p = before[u], after[u], pids[u]
        ns = None
        if b.get("CPUUsageNSec", "").isdigit() and a.get("CPUUsageNSec", "").isdigit():
            ns = int(a["CPUUsageNSec"]) - int(b["CPUUsageNSec"])
        c1 = proc_cpu_s(p)
        fp["services"][u] = {
            "unit": a, "proc": proc_mem(p) if p else None,
            "idle_cpu_pct_unit": None if ns is None else round(100 * ns / 1e9 / window, 3),
            "idle_cpu_pct_proc": None if c0[u] is None or c1 is None else round(100 * (c1 - c0[u]) / window, 3),
        }
    fp["docker_ps"] = run(["docker", "ps", "--format", "{{.Names}} {{.Image}}"], check=False).stdout.strip()

    # Idle client processes: connect, one $/version, then idle.
    hold_secs = window + 15
    for caller in ("rust-host", "rust-docker", "python-docker"):
        imp, env, prefix, inside = CALLERS[caller]
        token = f"rustino-hold-{caller}-{int(time.time())}"
        proc = subprocess.Popen(list(prefix) + ["hold", "--secs", str(hold_secs), "--token", token],
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        line = proc.stdout.readline().strip()
        time.sleep(2)
        pid = find_pid(token)
        entry = {"ready": line == "ready", "pid": pid}
        if pid:
            c0p = proc_cpu_s(pid)
            time.sleep(window)
            c1p = proc_cpu_s(pid)
            entry.update(proc_mem(pid))
            entry["idle_cpu_pct"] = None if c0p is None or c1p is None else round(100 * (c1p - c0p) / window, 3)
        if inside:
            entry["container_mem"] = run(["docker", "stats", "--no-stream", "--format", "{{.MemUsage}}", CTR], check=False).stdout.strip()
        proc.wait(timeout=hold_secs + 30)
        fp["clients"][caller] = entry
        log(f"  footprint {caller}: {entry.get('VmRSS')} rss, pss {entry.get('Pss')}")
    (ctx.out / "footprint.json").write_text(json.dumps(fp, indent=2))
    log("footprint written")


def phase_coldstart(ctx):
    reps = ctx.cfg["coldstart_reps_exec"]
    run_reps = ctx.cfg["coldstart_reps_run"]
    code = "from arduino.app_utils import Bridge; Bridge.call('$/version', timeout=5)"
    run_base = ["docker", "run", "--rm", "--network", "none", "--user", "1000:1000", "--group-add", ROUTER_GID,
                "-v", f"{SOCK}:{SOCK}", "-v", f"{BENCH}:/bench:ro"]
    variants = [
        ("rust", "host", "coldstart", reps, [AGENT, "version"]),
        ("rust", "docker-exec", "coldstart", reps, ["docker", "exec", CTR, "/bench/bin/unoq-agent", "version"]),
        ("python", "docker-exec", "coldstart", reps, ["docker", "exec", CTR, "python3", "-c", code]),
        ("control", "docker-exec", "exec-true", reps, ["docker", "exec", CTR, "true"]),
        ("python", "docker-exec", "python-noop", reps, ["docker", "exec", CTR, "python3", "-c", "pass"]),
        ("python", "docker-exec", "python-import-bridge", reps, ["docker", "exec", CTR, "python3", "-c", "from arduino.app_utils import Bridge"]),
        ("rust", "docker-run", "coldstart", run_reps, run_base + ["--entrypoint", "/bench/bin/unoq-agent", IMG, "version"]),
        ("python", "docker-run", "coldstart", run_reps, run_base + ["--entrypoint", "python3", IMG, "-c", code]),
        ("control", "docker-run", "run-true", run_reps, run_base + ["--entrypoint", "true", IMG]),
    ]
    for trial in (1, 2, 3):
        for imp, env, test, n, cmd in rotated(variants, trial):
            r = run([AGENT, "launch", "--reps", str(n), "--impl", imp, "--env", env, "--test", test,
                     "--trial", str(trial), "--out", ctx.p("coldstart.csv", False), "--"] + cmd, check=False, timeout=900)
            if r.returncode:
                log(f"  ! coldstart {imp}/{env}/{test}: {r.stderr.strip()[-200:]}")
        log(f"  coldstart trial {trial} done")


def echo_server():
    p = subprocess.Popen([AGENT, "echo-serve", "--method", ECHO, "--secs", "7200"],
                         stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    if p.stdout.readline().strip() != "ready":
        p.kill()
        raise RuntimeError("echo server did not register: " + p.stderr.read()[-300:])
    return p


def stop_echo(p):
    try:
        p.stdin.close()
        p.wait(timeout=10)
    except Exception:  # noqa: BLE001
        p.kill()


def phase_ipc(ctx, cond="idle", trials=(1, 2, 3), tests=None, check=None):
    sizes = ctx.cfg["ipc_sizes"]
    tests = tests or [("$/version", 0)] + [(ECHO, s) for s in sizes]
    warm = ctx.cfg["ipc_warmup"]
    echo = echo_server()
    try:
        for trial in trials:
            for method, size in tests:
                iters = ctx.cfg["ipc_iters_64k"] if size >= 65536 else ctx.cfg["ipc_iters"]
                calls = ctx.cfg["ipc_tput_calls"]
                test = "version" if method == "$/version" else "echo"
                for caller in rotated(list(CALLERS), trial):
                    if check:
                        check()
                    call_harness(ctx, caller, "lat", {"method": method, "size": size, "iters": iters, "warmup": warm,
                                                      "cond": cond, "test": test, "trial": trial, "timeout-ms": 2000})
                    if cond == "idle":
                        call_harness(ctx, caller, "tput", {"method": method, "size": size, "window": ctx.cfg["ipc_window"], "calls": calls,
                                                           "cond": cond, "test": test, "trial": trial})
            log(f"  ipc {cond} trial {trial} done")
    finally:
        stop_echo(echo)


def phase_compute(ctx):
    batches = ctx.cfg["compute_batches"]
    variants = [("python-docker", {"variant": "pure", "test": "compute-pure"}),
                ("python-docker", {"variant": "numpy", "test": "compute-numpy"}),
                ("rust-host", {"test": "compute"}),
                ("rust-docker", {"test": "compute"})]
    for trial in (1, 2, 3):
        for caller, extra in rotated(variants, trial):
            call_harness(ctx, caller, "compute", dict(extra, samples=ctx.cfg["compute_samples"], batches=batches, trial=trial))
        log(f"  compute trial {trial} done")


class Load:
    """Self-terminating CPU load (`unoq-agent burn`, 4 threads, stops itself at TEMP_ABORT_MC)."""

    def __init__(self, ctx):
        self.ctx, self.proc = ctx, None

    def __enter__(self):
        if hot():
            raise RuntimeError("board too hot to start the load")
        self.proc = subprocess.Popen([AGENT, "burn", "--threads", str(self.ctx.cfg["load_threads"]), "--secs", "1800", "--max-temp-mc", str(TEMP_ABORT_MC)],
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
        time.sleep(5)
        t = temps()
        self.ctx.record(event="load-started", temps=t, freqs=freqs(), loadavg=read("/proc/loadavg"))
        log(f"  load started: 4 threads, max temp {max(t.values())/1000:.1f} C")
        return self

    def check(self):
        if self.proc.poll() is not None or hot():
            raise RuntimeError("load stopped or thermal limit reached")

    def __exit__(self, *exc):
        self.proc.terminate()
        try:
            self.proc.wait(timeout=15)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            self.proc.wait()
        left = run(["pgrep", "-f", f"{AGENT} burn"], check=False).stdout.strip()
        self.ctx.record(event="load-stopped", rc=self.proc.returncode, leftover=left, temps=temps(),
                        burn_stdout=(self.proc.stdout.read() if self.proc.stdout else "")[-300:])
        log(f"  load stopped (rc={self.proc.returncode}); leftover burn processes: {left or 'none'}")
        return False


def phase_ipcload(ctx):
    """Linux-only IPC sweep (sequential latency) under the 4-thread CPU load."""
    with Load(ctx) as load:
        phase_ipc(ctx, cond="loaded", trials=(1, 2, 3), check=load.check)


def mcu_precheck(ctx):
    probe = ctx.out / "mcu_precheck.jsonl"
    r = run([AGENT, "lat", "--method", MCU_METHOD, "--iters", "1", "--warmup", "0", "--timeout-ms", "1000",
             "--test", "precheck", "--out", str(ctx.out / "mcu_precheck.csv"), "--meta", str(probe)], check=False)
    meta = json.loads(probe.read_text().splitlines()[-1]) if probe.exists() else {}
    state = meta.get("last_result", "")
    ok = r.returncode == 0 and meta.get("ok") == 1 and bool(STATE_RE.match(state))
    log(f"  mcu precheck: ok={ok} state={state!r}")
    return ok


def phase_mcu(ctx, conds=("idle", "loaded")):
    if not mcu_precheck(ctx):
        log("MCU precheck failed: get_state did not answer with the expected state string. MCU phase skipped.")
        return
    iters, warm = ctx.cfg["mcu_iters"], ctx.cfg["mcu_warmup"]
    for cond in conds:
        def trials(check=None):
            for trial in (1, 2, 3):
                for caller in rotated(list(CALLERS), trial):
                    if check:
                        check()
                    call_harness(ctx, caller, "lat", {"method": MCU_METHOD, "iters": iters, "warmup": warm, "cond": cond,
                                                      "test": "mcu-get_state", "trial": trial, "timeout-ms": 2000})
                log(f"  mcu {cond} trial {trial} done")
        if cond == "loaded":
            with Load(ctx) as load:
                trials(load.check)
        else:
            trials()


class ThermalSampler(threading.Thread):
    """Samples the hottest thermal zone every 2 s for the whole run (start / peak / end temperatures)."""

    def __init__(self):
        super().__init__(daemon=True)
        self.stop = threading.Event()
        self.start_mc = max(temps().values())
        self.peak_mc = self.start_mc
        self.peak_zone = None

    def run(self):
        while not self.stop.wait(2.0):
            t = temps()
            if t:
                zone, mc = max(t.items(), key=lambda kv: kv[1])
                if mc > self.peak_mc:
                    self.peak_mc, self.peak_zone = mc, zone


def cooldown(ctx, gate, max_c, max_secs):
    """Waits until every thermal zone is <= max_c, or max_secs passes. Records the outcome."""
    t0 = time.time()
    start = max(temps().values())
    while max(temps().values()) > max_c * 1000 and time.time() - t0 < max_secs:
        time.sleep(5)
    end = max(temps().values())
    rec = {"gate": gate, "start_mc": start, "end_mc": end, "waited_s": round(time.time() - t0, 1),
           "target_c": max_c, "cap_s": max_secs, "reached": end <= max_c * 1000}
    ctx.cooldowns.append(rec)
    ctx.record(event="cooldown", **rec)
    log(f"  cooldown[{gate}]: {start/1000:.1f} C -> {end/1000:.1f} C in {rec['waited_s']} s (reached={rec['reached']})")


def board_facts():
    os_rel = dict(l.split("=", 1) for l in read("/etc/os-release").splitlines() if "=" in l)
    services = run(["systemctl", "list-units", "--type=service", "--state=running", "--no-legend", "--plain"],
                   check=False).stdout.split("\n")
    return {
        "hostname": read("/etc/hostname"),
        "model": read("/sys/firmware/devicetree/base/model").strip("\0"),
        "kernel": run(["uname", "-r"], check=False).stdout.strip(),
        "os": os_rel.get("PRETTY_NAME", "").strip('"'),
        "debian_version": read("/etc/debian_version"),
        "build_id": dict(l.split("=", 1) for l in read("/etc/buildinfo").splitlines() if "=" in l).get("BUILD_ID", "").strip('"'),
        "glibc": run(["ldd", "--version"], check=False).stdout.splitlines()[0],
        "boot_time": run(["uptime", "-s"], check=False).stdout.strip(),
        "governors": sorted({read(f"/sys/devices/system/cpu/cpu{c}/cpufreq/scaling_governor") for c in range(4)}),
        "running_services": sorted(l.split()[0] for l in services if l.strip()),
        "router_cmdline": read(f"/proc/{router_pid()}/cmdline").replace("\0", " ").strip(),
        "router_version": run([AGENT, "version"], check=False).stdout.strip(),
        "app_lab_apps": run(["arduino-app-cli", "app", "list", "--format", "json"], check=False).stdout.strip()[:2000],
        "docker_image": IMG,
        "docker_image_id": run(["docker", "image", "inspect", IMG, "--format", "{{.Id}}"], check=False).stdout.strip(),
    }


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def write_manifest(ctx, a, phases, sampler, facts, started, status, provenance):
    m = {
        "schema_version": SCHEMA_VERSION,
        "stack": a.stack, "run_id": a.run_id, "date": a.date, "pilot": a.pilot,
        "status": status, "started": started, "finished": datetime.datetime.now().isoformat(),
        "phases": phases, "config": ctx.cfg,
        "cli": {"board": sys.argv},
        "board": facts,
        "board_binaries": {"unoq-agent": sha256(AGENT), "run_board.py": sha256(__file__),
                           "stock_bench.py": sha256(BENCH / "py" / "stock_bench.py")},
        "thermal": {"start_mc": sampler.start_mc, "peak_mc": sampler.peak_mc, "peak_zone": sampler.peak_zone,
                    "end_mc": max(temps().values()), "abort_mc": TEMP_ABORT_MC,
                    "cooldown_target_c": a.cooldown_max_c, "cooldown_cap_s": a.cooldown_max_secs,
                    "cooldowns": ctx.cooldowns},
        "freqs_start": ctx.freqs_start, "freqs_end": freqs(),
        "phase_times": ctx.phase_times,
        "provenance_mac": provenance,
    }
    (ctx.out / "manifest.json").write_text(json.dumps(m, indent=2))


HEAVY = {"compute", "ipcload", "mcu"}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--pilot", action="store_true")
    ap.add_argument("--stack", required=True)
    ap.add_argument("--run-id", required=True)
    ap.add_argument("--phases", default="snapshot,footprint,coldstart,ipc,compute,ipcload")
    ap.add_argument("--date", default=datetime.date.today().isoformat())
    ap.add_argument("--cooldown-max-c", type=float, default=46.0)
    ap.add_argument("--cooldown-max-secs", type=int, default=180)
    ap.add_argument("--provenance", default="")
    a = ap.parse_args()
    for v in (a.stack, a.run_id, a.date):
        if not re.fullmatch(r"[A-Za-z0-9._-]+", v):
            sys.exit(f"bad label: {v!r}")
    out = BENCH / "results" / a.stack / a.date / a.run_id
    if out.exists() and any(out.iterdir()):
        sys.exit(f"refusing to overwrite existing run: {out}")
    out.mkdir(parents=True, exist_ok=True)
    provenance = json.loads(Path(a.provenance).read_text()) if a.provenance else {}
    ctx = Ctx(out, a.pilot)
    ctx.freqs_start = freqs()
    phases = a.phases.split(",")
    started = datetime.datetime.now().isoformat()
    log(f"stack={a.stack} run={a.run_id} -> {out} phases={phases} pilot={a.pilot}")
    sampler = ThermalSampler()
    sampler.start()
    facts = board_facts()
    write_manifest(ctx, a, phases, sampler, facts, started, "running", provenance)
    cooldown(ctx, "run-start", a.cooldown_max_c, a.cooldown_max_secs)
    ctx.record(event="start", phases=phases, pilot=a.pilot, temps=temps(), freqs=freqs(),
               loadavg=read("/proc/loadavg"))
    ctr_start()
    status = "failed"
    try:
        for ph in phases:
            if ph in HEAVY and ph != phases[0]:
                cooldown(ctx, f"before-{ph}", a.cooldown_max_c, a.cooldown_max_secs)
            log(f"phase {ph}")
            t0 = time.time()
            {"snapshot": phase_snapshot, "footprint": phase_footprint, "coldstart": phase_coldstart,
             "ipc": phase_ipc, "ipcload": phase_ipcload, "compute": phase_compute, "mcu": phase_mcu}[ph](ctx)
            ctx.phase_times.append({"phase": ph, "seconds": round(time.time() - t0, 1)})
        status = "complete"
    finally:
        ctr_stop()
        ctx.record(event="end", temps=temps(), freqs=freqs(), loadavg=read("/proc/loadavg"),
                   leftover_containers=run(["docker", "ps", "-a", "--filter", f"name={CTR}", "--format", "{{.Names}}"], check=False).stdout.strip())
        sampler.stop.set()
        write_manifest(ctx, a, phases, sampler, facts, started, status, provenance)
        log(f"done ({status}); container removed")


if __name__ == "__main__":
    sys.exit(main())
