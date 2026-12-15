#!/usr/bin/env python3
"""Summarise a stock-baseline results directory (stdlib only).

Usage: python3 analyze.py results/2026-12-06
Writes summary.json, summary.md and mcu_histogram.csv into that directory.
"""
from __future__ import annotations

import csv
import gzip
import json
import math
import statistics
import sys
from collections import defaultdict
from pathlib import Path

UART_BAUD = 115200
BITS_PER_BYTE = 10  # 8N1


def open_any(p: Path):
    if p.exists():
        return open(p, newline="")
    gz = p.with_suffix(p.suffix + ".gz")
    if gz.exists():
        return gzip.open(gz, "rt", newline="")
    return None


def load_rows(path: Path):
    fh = open_any(path)
    if fh is None:
        return []
    cols = ["impl", "env", "cond", "test", "size", "trial", "iter", "ns", "status"]
    with fh:
        return [dict(zip(cols, r)) for r in csv.reader(fh) if r]


def load_jsonl(path: Path):
    if not path.exists():
        return []
    return [json.loads(l) for l in path.read_text().splitlines() if l.strip()]


def pct(sorted_v, q):
    """Nearest-rank percentile."""
    if not sorted_v:
        return math.nan
    k = max(1, math.ceil(q / 100 * len(sorted_v)))
    return sorted_v[min(k, len(sorted_v)) - 1]


def stats(ns_list, errors=0):
    v = sorted(ns_list)
    if not v:
        return {"n": 0, "errors": errors}
    mean = statistics.fmean(v)
    us = lambda x: round(x / 1000, 2)
    return {
        "n": len(v), "errors": errors, "min_us": us(v[0]), "mean_us": us(mean),
        "p50_us": us(pct(v, 50)), "p90_us": us(pct(v, 90)), "p95_us": us(pct(v, 95)),
        "p99_us": us(pct(v, 99)), "p999_us": us(pct(v, 99.9)), "max_us": us(v[-1]),
        "stdev_us": us(statistics.stdev(v)) if len(v) > 1 else 0.0,
        "hz": round(1e9 / mean, 1),
    }


def group_rows(rows):
    g = defaultdict(lambda: {"ok": [], "err": 0, "trial_p50": defaultdict(list)})
    for r in rows:
        key = (r["impl"], r["env"], r["cond"], r["test"], int(r["size"]))
        if r["status"] == "ok":
            ns = int(r["ns"])
            g[key]["ok"].append(ns)
            g[key]["trial_p50"][r["trial"]].append(ns)
        else:
            g[key]["err"] += 1
    out = {}
    for key, d in g.items():
        s = stats(d["ok"], d["err"])
        s["trial_p50_us"] = {t: round(pct(sorted(v), 50) / 1000, 2) for t, v in sorted(d["trial_p50"].items())}
        out[key] = s
    return out


def per_call_cpu(meta, runs):
    """Client CPU µs/call from meta; router CPU µs/call from orchestrator runs (10 ms ticks)."""
    client = defaultdict(list)
    for m in meta:
        if m.get("kind") == "lat" and m.get("n"):
            client[(m["impl"], m["env"], m["cond"], m["test"], m["size"])].append(1e6 * m["cpu_s"] / m["n"])
    router = defaultdict(list)
    for r in runs:
        if r.get("cmd") == "lat" and r.get("router_cpu_s") is not None:
            f = r["flags"]
            n = int(f["iters"]) + int(f["warmup"])
            imp = {"python-docker": ("python", "docker"), "rust-host": ("rust", "host"), "rust-docker": ("rust", "docker")}[r["caller"]]
            router[imp + (f["cond"], f["test"], int(f["size"]))].append(1e6 * r["router_cpu_s"] / n)
    return ({k: round(statistics.fmean(v), 2) for k, v in client.items()},
            {k: round(statistics.fmean(v), 2) for k, v in router.items()})


def fmt_key(k):
    imp, env, cond, test, size = k
    return f"{imp}/{env}", cond, test, size


def md_lat_table(title, groups, pred, cpu_c=None, cpu_r=None):
    lines = [f"### {title}", "",
             "| caller | cond | test | size B | n | err | min | mean | p50 | p90 | p95 | p99 | p99.9 | max | stdev | Hz | client CPU µs/call | router CPU µs/call |",
             "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|"]
    for k in sorted(k for k in groups if pred(k)):
        s = groups[k]
        c = (cpu_c or {}).get(k, "")
        r = (cpu_r or {}).get(k, "")
        who, cond, test, size = fmt_key(k)
        lines.append(f"| {who} | {cond} | {test} | {size} | {s['n']} | {s['errors']} | {s.get('min_us')} | {s.get('mean_us')} | "
                     f"{s.get('p50_us')} | {s.get('p90_us')} | {s.get('p95_us')} | {s.get('p99_us')} | {s.get('p999_us')} | "
                     f"{s.get('max_us')} | {s.get('stdev_us')} | {s.get('hz')} | {c} | {r} |")
    return "\n".join(lines) + "\n\n(all latencies in µs; trials pooled)\n"


def main(d: Path):
    lat = group_rows(load_rows(d / "lat.csv"))
    comp = group_rows(load_rows(d / "compute.csv"))
    cold = group_rows(load_rows(d / "coldstart.csv"))
    meta = load_jsonl(d / "meta.jsonl")
    runs = load_jsonl(d / "runs.jsonl")
    cpu_c, cpu_r = per_call_cpu(meta, runs)

    tput = defaultdict(list)
    for m in meta:
        if m.get("kind") == "tput":
            tput[(m["impl"], m["env"], m["cond"], m["test"], m["size"])].append(m)
    tput_s = {k: {"calls_per_s_median": round(statistics.median(x["calls_per_s"] for x in v), 1),
                  "calls_per_s_trials": [round(x["calls_per_s"], 1) for x in v],
                  "errors": sum(x["errors"] for x in v),
                  "cpu_us_per_call": round(statistics.fmean(1e6 * x["cpu_s"] / x["calls"] for x in v), 2),
                  "MBps_each_way": round(statistics.median(x["calls_per_s"] for x in v) * k[4] / 1e6, 2)} for k, v in tput.items()}

    compm = defaultdict(list)
    for m in meta:
        if m.get("kind") == "compute":
            compm[(m["impl"], m["env"], m["test"])].append(m)
    comp_meta = {k: {"cpu_pct": round(100 * statistics.fmean(x["cpu_s"] / x["wall_s"] for x in v), 1),
                     "maxrss_kb": max(x["maxrss_kb"] for x in v),
                     "anomalies": sorted({x["anomalies"] for x in v}),
                     "checksums": sorted({round(float(x["checksum"]), 6) for x in v}),
                     "msgpack_bytes": sorted({x["msgpack_bytes"] for x in v})} for k, v in compm.items()}

    # MCU: UART bytes and states.
    mcu_meta = [m for m in meta if m.get("kind") == "lat" and m.get("test") == "mcu-get_state"]
    states = sorted({(m["first_result"], m["last_result"]) for m in mcu_meta})
    result_bytes = sorted({m.get("result_bytes") for m in mcu_meta if m.get("result_bytes")})
    uart = {}
    for rb in result_bytes:
        # router -> MCU request: [0, id, "get_state", []] = fixarray(1) + 0(1) + id + fixstr(1+9) + fixarray(1)
        # MCU -> router response: [1, id, nil, <str>] = fixarray(1) + 1(1) + id + nil(1) + result
        for id_bytes in (1, 3, 5):
            req = 1 + 1 + id_bytes + 10 + 1
            resp = 1 + 1 + id_bytes + 1 + rb
            uart[f"result{rb}_id{id_bytes}"] = {"req_bytes": req, "resp_bytes": resp,
                                                 "wire_us": round((req + resp) * BITS_PER_BYTE / UART_BAUD * 1e6, 1)}

    # Histogram of MCU round trips (0.1 ms bins) to look for polling quantisation.
    hist = defaultdict(int)
    for r in load_rows(d / "lat.csv"):
        if r["test"] == "mcu-get_state" and r["status"] == "ok":
            hist[(r["impl"], r["env"], r["cond"], int(r["ns"]) // 100_000)] += 1
    with open(d / "mcu_histogram.csv", "w", newline="") as fh:
        w = csv.writer(fh)
        w.writerow(["impl", "env", "cond", "bin_ms_lo", "count"])
        for (imp, env, cond, b), c in sorted(hist.items()):
            w.writerow([imp, env, cond, b / 10, c])

    summary = {
        "lat": {"|".join(map(str, k)): v for k, v in lat.items()},
        "client_cpu_us_per_call": {"|".join(map(str, k)): v for k, v in cpu_c.items()},
        "router_cpu_us_per_call": {"|".join(map(str, k)): v for k, v in cpu_r.items()},
        "tput": {"|".join(map(str, k)): v for k, v in tput_s.items()},
        "compute": {"|".join(map(str, k)): v for k, v in comp.items()},
        "compute_meta": {"|".join(map(str, k)): v for k, v in comp_meta.items()},
        "coldstart": {"|".join(map(str, k)): v for k, v in cold.items()},
        "mcu_states_first_last": states,
        "mcu_result_bytes": result_bytes,
        "uart_calc": uart,
        "runs_nonzero_rc": [r for r in runs if r.get("rc") not in (0, None)],
        "events": [r for r in runs if "event" in r],
    }
    (d / "summary.json").write_text(json.dumps(summary, indent=2, default=str))

    md = ["# Stock baseline summary", ""]
    md.append(md_lat_table("Router IPC (Linux only)", lat, lambda k: k[3] in ("version", "echo"), cpu_c, cpu_r))
    md.append(md_lat_table("MPU -> STM32 get_state round trip", lat, lambda k: k[3] == "mcu-get_state", cpu_c, cpu_r))
    md.append("### Throughput (window 32, one connection)\n\n| caller | test | size B | calls/s (median) | per trial | MB/s each way | client CPU µs/call | errors |\n|---|---|---|---|---|---|---|---|")
    for k in sorted(tput_s):
        t = tput_s[k]
        md.append(f"| {k[0]}/{k[1]} | {k[3]} | {k[4]} | {t['calls_per_s_median']} | {t['calls_per_s_trials']} | {t['MBps_each_way']} | {t['cpu_us_per_call']} | {t['errors']} |")
    md.append("")
    md.append(md_lat_table("Edge workload, per 10k-sample batch", comp, lambda k: True))
    md.append("| caller | test | CPU % | peak RSS KiB | anomalies | checksum | msgpack bytes |\n|---|---|---|---|---|---|---|")
    for k in sorted(comp_meta):
        c = comp_meta[k]
        md.append(f"| {k[0]}/{k[1]} | {k[2]} | {c['cpu_pct']} | {c['maxrss_kb']} | {c['anomalies']} | {c['checksums']} | {c['msgpack_bytes']} |")
    md.append("")
    md.append(md_lat_table("Cold start (launch to exit after first $/version)", cold, lambda k: True))
    md.append(f"MCU state strings (first, last) per run: {states}\n")
    md.append(f"UART byte calculation: {json.dumps(uart)}\n")
    (d / "summary.md").write_text("\n".join(md))
    print((d / "summary.md").read_text())


if __name__ == "__main__":
    main(Path(sys.argv[1]))
