"""Stock-Python twin of `unoq-agent`'s harness commands (crates/unoq-agent/src/harness.rs).

Runs inside Arduino's App Lab image (ghcr.io/arduino/app-bricks/python-apps-base) with the stock
`arduino.app_utils.Bridge` (arduino-router-bridge) and `msgpack`, exactly as an App Lab app would.
Writes the same CSV rows (impl,env,cond,test,size,trial,iter,ns,status) and JSON summary lines.

Usage: python3 stock_bench.py <lat|tput|compute|hold> --key value ...
"""
from __future__ import annotations

import json
import math
import resource
import sys
import time
from concurrent.futures import ThreadPoolExecutor


def parse(argv):
    cmd, flags, i = None, {}, 0
    while i < len(argv):
        a = argv[i]
        if a.startswith("--"):
            flags[a[2:]] = argv[i + 1]
            i += 2
        else:
            cmd = a
            i += 1
    return cmd, flags


def tags(f, test_default, size):
    return {
        "impl": f.get("impl", "python"),
        "env": f.get("env", "docker"),
        "cond": f.get("cond", "idle"),
        "test": f.get("test", test_default),
        "size": int(size),
        "trial": int(f.get("trial", 1)),
    }


def row(t, i, ns, status):
    return f'{t["impl"]},{t["env"]},{t["cond"]},{t["test"]},{t["size"]},{t["trial"]},{i},{ns},{status}\n'


def maxrss_kb():
    """VmHWM of this process. Not ru_maxrss: on Linux it survives execve and can report the
    parent's (runc / docker exec) high-water mark."""
    try:
        with open("/proc/self/status", encoding="ascii") as fh:
            for line in fh:
                if line.startswith("VmHWM:"):
                    return int(line.split()[1])
    except OSError:
        pass
    return resource.getrusage(resource.RUSAGE_SELF).ru_maxrss


def append(path, text):
    with open(path, "a", encoding="utf-8") as fh:
        fh.write(text)


def result_text(r):
    if isinstance(r, (bytes, bytearray)):
        return f"<bin {len(r)}>"
    return str(r)


def bridge():
    from arduino.app_utils import Bridge  # the App Lab API

    return Bridge


def cmd_lat(f):
    B = bridge()
    method = f.get("method", "$/version")
    size = int(f.get("size", 0))
    iters = int(f.get("iters", 1000))
    warmup = int(f.get("warmup", 100))
    timeout = int(f.get("timeout-ms", 2000)) / 1000.0
    t = tags(f, method, size)
    params = (b"\x5a" * size,) if size else ()

    first, warm_err = "", 0
    for i in range(warmup):
        try:
            r = B.call(method, *params, timeout=timeout)
            if i == 0:
                first = result_text(r)
        except Exception:  # noqa: BLE001 - counted, not fatal
            warm_err += 1

    rows, ok, err, consec, last = [], 0, 0, 0, ""
    pc = time.perf_counter_ns
    cpu0, t0 = time.process_time(), time.perf_counter()
    n = 0
    for i in range(iters):
        s = pc()
        try:
            r = B.call(method, *params, timeout=timeout)
            status = "ok"
        except TimeoutError:
            r, status = None, "timeout"
        except Exception:  # noqa: BLE001
            r, status = None, "error"
        ns = pc() - s
        n += 1
        rows.append(row(t, i, ns, status))
        if status == "ok":
            ok += 1
            consec = 0
            if i + 1 == iters:
                last = result_text(r)
        else:
            err += 1
            consec += 1
            if consec >= 5:
                break
    wall, cpu = time.perf_counter() - t0, time.process_time() - cpu0
    append(f.get("out", "lat.csv"), "".join(rows))
    meta = dict(kind="lat", **t, method=method, n=n, ok=ok, errors=err, warmup_errors=warm_err,
                aborted=consec >= 5, wall_s=wall, cpu_s=cpu, first_result=first, last_result=last,
                maxrss_kb=maxrss_kb())
    append(f.get("meta", "meta.jsonl"), json.dumps(meta) + "\n")
    if consec >= 5:
        sys.exit(f"aborted after 5 consecutive failures ({method})")


def cmd_tput(f):
    B = bridge()
    method = f.get("method", "$/version")
    size = int(f.get("size", 0))
    window = max(1, int(f.get("window", 32)))
    calls = int(f.get("calls", 4000))
    timeout = int(f.get("timeout-ms", 5000)) / 1000.0
    t = tags(f, method, size)
    params = (b"\x5a" * size,) if size else ()
    per = -(-calls // window)
    errors = [0] * window

    def worker(k):
        for _ in range(per):
            try:
                B.call(method, *params, timeout=timeout)
            except Exception:  # noqa: BLE001
                errors[k] += 1

    B.call("$/version", timeout=timeout)  # connect outside the timed region
    cpu0, t0 = time.process_time(), time.perf_counter()
    with ThreadPoolExecutor(max_workers=window) as ex:
        list(ex.map(worker, range(window)))
    wall, cpu = time.perf_counter() - t0, time.process_time() - cpu0
    done = per * window
    meta = dict(kind="tput", **t, method=method, window=window, calls=done, errors=sum(errors),
                wall_s=wall, cpu_s=cpu, calls_per_s=done / wall, maxrss_kb=maxrss_kb())
    append(f.get("meta", "meta.jsonl"), json.dumps(meta) + "\n")


def cmd_hold(f):
    B = bridge()
    B.call("$/version", timeout=2)
    print("ready", flush=True)
    time.sleep(int(f.get("secs", 30)))


# ---- Edge workload: identical definition to harness.rs `make_signal` / `process_batch` ----

MASK = (1 << 64) - 1


def make_signal(n):
    x = 0x2545F4914F6CDD1D
    out = []
    for i in range(n):
        x = (x * 6364136223846793005 + 1442695040888963407) & MASK
        u = (x >> 11) * (1.0 / (1 << 53))
        v = 20.0 + 5.0 * math.sin(2.0 * math.pi * i / 500.0) + (u - 0.5) * 2.0
        if i > 0 and i % 997 == 0:
            v += 25.0
        out.append(v)
    return out


def process_batch_pure(msgpack, seq, values):
    buf = msgpack.packb({"seq": seq, "ts0": 1765000000000000 + seq * 10000000, "dt_us": 1000,
                         "values": values})
    v = msgpack.unpackb(buf)["values"]
    W = 64
    s = ss = 0.0
    ema = v[0]
    checksum = 0.0
    anomalies = 0
    sqrt = math.sqrt
    for i, x in enumerate(v):
        ema += 0.1 * (x - ema)
        s += x
        ss += x * x
        if i >= W:
            old = v[i - W]
            s -= old
            ss -= old * old
        if i + 1 >= W:
            mean = s / W
            var = ss / W - mean * mean
            if var < 0.0:
                var = 0.0
            sd = sqrt(var)
            if sd > 0.0 and abs(x - mean) > 4.0 * sd:
                anomalies += 1
        checksum += ema
    return anomalies, checksum, len(buf)


def process_batch_numpy(msgpack, np, ema_acc, seq, values):
    buf = msgpack.packb({"seq": seq, "ts0": 1765000000000000 + seq * 10000000, "dt_us": 1000,
                         "values": values})
    v = np.asarray(msgpack.unpackb(buf)["values"], dtype=np.float64)
    W = 64
    c1 = np.concatenate(([0.0], np.cumsum(v)))
    c2 = np.concatenate(([0.0], np.cumsum(v * v)))
    s = c1[W:] - c1[:-W]
    ss = c2[W:] - c2[:-W]
    mean = s / W
    var = np.maximum(ss / W - mean * mean, 0.0)
    sd = np.sqrt(var)
    x = v[W - 1:]
    anomalies = int(np.count_nonzero((sd > 0.0) & (np.abs(x - mean) > 4.0 * sd)))
    ema = ema_acc.accumulate(np.concatenate(([v[0]], v)).astype(object))[1:].astype(np.float64)
    return anomalies, float(ema.sum()), len(buf)


def cmd_compute(f):
    import msgpack

    variant = f.get("variant", "pure")
    samples = int(f.get("samples", 10000))
    batches = int(f.get("batches", 300))
    t = tags(f, "compute", samples)
    sig = make_signal(samples)
    if variant == "numpy":
        import numpy as np

        ema_acc = np.frompyfunc(lambda a, b: a + 0.1 * (b - a), 2, 1)

        def run(seq):
            return process_batch_numpy(msgpack, np, ema_acc, seq, sig)
    else:
        def run(seq):
            return process_batch_pure(msgpack, seq, sig)

    for seq in range(10):  # warm-up, not recorded
        run(seq)
    rows = []
    pc = time.perf_counter_ns
    cpu0, t0 = time.process_time(), time.perf_counter()
    res = (0, 0.0, 0)
    for seq in range(batches):
        s = pc()
        res = run(seq)
        rows.append(row(t, seq, pc() - s, "ok"))
    wall, cpu = time.perf_counter() - t0, time.process_time() - cpu0
    append(f.get("out", "compute.csv"), "".join(rows))
    meta = dict(kind="compute", **t, variant=variant, batches=batches, anomalies=res[0],
                checksum=round(res[1], 9), msgpack_bytes=res[2], wall_s=wall, cpu_s=cpu,
                maxrss_kb=maxrss_kb())
    append(f.get("meta", "meta.jsonl"), json.dumps(meta) + "\n")


def main():
    cmd, f = parse(sys.argv[1:])
    {"lat": cmd_lat, "tput": cmd_tput, "hold": cmd_hold, "compute": cmd_compute}[cmd](f)


if __name__ == "__main__":
    main()
