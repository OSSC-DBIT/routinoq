"""Shared loaders and statistics for aggregate.py and compare.py (stdlib only).

A *run dir* holds one immutable run (manifest.json, lat.csv.gz, ...). A *stack dir* holds run dirs
named `run-*` (pilot-* dirs are ignored).
"""
from __future__ import annotations

import csv
import gzip
import json
import math
import random
import statistics
from collections import defaultdict
from pathlib import Path

COLS = ["impl", "env", "cond", "test", "size", "trial", "iter", "ns", "status"]

# Manifest fields that must be identical across runs being merged or compared like-for-like.
STRICT = ["schema_version", "stack", "pilot", "config",
          "board.model", "board.kernel", "board.debian_version", "board.build_id", "board.glibc",
          "board.governors", "board.router_version", "board.router_cmdline", "board.docker_image_id"]
# Fields reported but allowed to differ.
SOFT = ["phases", "board_binaries.unoq-agent", "board_binaries.run_board.py", "board_binaries.stock_bench.py",
        "provenance_mac.harness_tree_sha256", "provenance_mac.git_head", "provenance_mac.git_dirty",
        "board.boot_time", "board.running_services", "board.app_lab_apps"]


def get(d, dotted):
    for part in dotted.split("."):
        if not isinstance(d, dict) or part not in d:
            return None
        d = d[part]
    return d


def run_dirs(path: Path, only=None):
    path = Path(path)
    if (path / "manifest.json").exists():
        return [path]
    dirs = sorted(p for p in path.iterdir() if p.is_dir() and p.name.startswith("run-") and (p / "manifest.json").exists())
    if only:
        dirs = [p for p in dirs if p.name in only]
    return dirs


def manifest(run: Path):
    return json.loads((run / "manifest.json").read_text())


def check_manifests(runs, accept=()):
    """Returns (errors, warnings). An error is a STRICT field that differs and was not accepted."""
    ms = {r.name: manifest(r) for r in runs}
    errors, warnings = [], []
    for field in STRICT + SOFT:
        vals = {name: json.dumps(get(m, field), sort_keys=True) for name, m in ms.items()}
        if len(set(vals.values())) > 1:
            msg = {"field": field, "values": {k: json.loads(v) for k, v in vals.items()}}
            (errors if field in STRICT and field not in accept else warnings).append(msg)
    return errors, warnings


def _open(path: Path):
    if path.exists():
        return open(path, newline="")
    gz = path.with_name(path.name + ".gz")
    if gz.exists():
        return gzip.open(gz, "rt", newline="")
    return None


def load_samples(run: Path, kind: str):
    """kind: lat | compute | coldstart. Returns {key: {"ok": [ns...], "err": n}}.
    key = (impl/env, cond, test, size) for lat; (impl/env, test) otherwise."""
    fh = _open(run / f"{kind}.csv")
    out = defaultdict(lambda: {"ok": [], "err": 0})
    if fh is None:
        return out
    with fh:
        for r in csv.reader(fh):
            if not r:
                continue
            d = dict(zip(COLS, r))
            who = f"{d['impl']}/{d['env']}"
            key = (who, d["cond"], d["test"], int(d["size"])) if kind == "lat" else (who, d["test"])
            if d["status"] == "ok":
                out[key]["ok"].append(int(d["ns"]))
            else:
                out[key]["err"] += 1
    return out


def load_jsonl(path: Path):
    return [json.loads(l) for l in path.read_text().splitlines() if l.strip()] if path.exists() else []


def tput_values(run: Path):
    """{(impl/env, test, size): [calls_per_s per trial]} (idle throughput)."""
    out = defaultdict(list)
    for m in load_jsonl(run / "meta.jsonl"):
        if m.get("kind") == "tput":
            out[(f"{m['impl']}/{m['env']}", m["test"], m["size"])].append(m["calls_per_s"])
    return out


def footprint_values(run: Path):
    """{metric: value_kB}: idle client VmRSS/Pss and stock service MemoryCurrent."""
    p = run / "footprint.json"
    if not p.exists():
        return {}
    f = json.loads(p.read_text())
    out = {}
    kb = lambda s: float(s.split()[0]) if isinstance(s, str) and s.split()[0].replace(".", "").isdigit() else None
    for caller, c in f.get("clients", {}).items():
        out[f"client {caller} VmRSS kB"] = kb(c.get("VmRSS"))
        out[f"client {caller} PSS kB"] = kb(c.get("Pss"))
    for unit, s in f.get("services", {}).items():
        mc = (s.get("unit") or {}).get("MemoryCurrent", "")
        out[f"service {unit} MemoryCurrent kB"] = int(mc) / 1024 if str(mc).isdigit() else None
    return {k: v for k, v in out.items() if v is not None}


def freq_after(run: Path):
    """Mean core clock (MHz) observed right after each caller's lat runs, by (caller, cond)."""
    acc = defaultdict(list)
    for r in load_jsonl(run / "runs.jsonl"):
        if r.get("cmd") == "lat" and r.get("freqs_after"):
            acc[(r["caller"], r["flags"].get("cond", "idle"))].append(statistics.fmean(r["freqs_after"].values()) / 1000)
    return {k: round(statistics.fmean(v)) for k, v in acc.items()}


def pct(sorted_v, q):
    """Nearest-rank percentile (q in 0..100) of an already sorted list."""
    if not sorted_v:
        return math.nan
    k = max(1, math.ceil(q / 100 * len(sorted_v)))
    return sorted_v[min(k, len(sorted_v)) - 1]


def dist(samples, errors=0):
    v = sorted(samples)
    if not v:
        return {"n": 0, "errors": errors}
    us = lambda x: round(x / 1000, 2)
    return {"n": len(v), "errors": errors, "mean_us": us(statistics.fmean(v)), "p50_us": us(pct(v, 50)),
            "p90_us": us(pct(v, 90)), "p95_us": us(pct(v, 95)), "p99_us": us(pct(v, 99)),
            "p999_us": us(pct(v, 99.9)), "max_us": us(v[-1]), "min_us": us(v[0])}


def across(values):
    """Across-run summary of one per-run value."""
    v = [x for x in values if x is not None and not (isinstance(x, float) and math.isnan(x))]
    if not v:
        return {}
    mean = statistics.fmean(v)
    sd = statistics.stdev(v) if len(v) > 1 else 0.0
    return {"runs": len(v), "per_run": [round(x, 3) for x in v], "mean": round(mean, 3), "sd": round(sd, 3),
            "min": round(min(v), 3), "max": round(max(v), 3), "median": round(statistics.median(v), 3),
            "cv_pct": round(100 * sd / mean, 2) if mean else None}


def hier_bootstrap(before_runs, after_runs, q, B=500, cap=2000, seed=12345):
    """Hierarchical bootstrap of the q-th percentile: resample runs, then samples within each chosen run.
    Each run is first subsampled (without replacement) to at most `cap` samples to bound cost.
    Returns (ratio_ci, delta_ci) where ratio = before/after (speed-up), delta = after - before (µs)."""
    rng = random.Random(seed)
    sub = lambda runs: [rng.sample(r, min(cap, len(r))) for r in runs if r]
    b, a = sub(before_runs), sub(after_runs)
    if not b or not a:
        return None, None
    ratios, deltas = [], []
    for _ in range(B):
        def draw(runs):
            pool = []
            for r in (rng.choice(runs) for _ in runs):
                pool.extend(rng.choices(r, k=len(r)))
            pool.sort()
            return pct(pool, q)
        vb, va = draw(b), draw(a)
        ratios.append(vb / va if va else math.nan)
        deltas.append((va - vb) / 1000)
    ratios.sort()
    deltas.sort()
    lo, hi = int(0.025 * B), int(0.975 * B) - 1
    return (round(ratios[lo], 3), round(ratios[hi], 3)), (round(deltas[lo], 2), round(deltas[hi], 2))
