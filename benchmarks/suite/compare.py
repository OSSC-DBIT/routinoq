#!/usr/bin/env python3
"""Before/after comparison of two stacks (or two runs), stdlib only.

    python3 compare.py --before <stack-date-dir|run-dir> --after <stack-date-dir|run-dir>
                       [--map python/docker=rust/host ...] [--out DIR] [--boot 500] [--cap 2000]

- Same metric keys are compared by default (e.g. stock-baseline python/docker vs rust-option-a python/docker).
  `--map A=B` additionally compares caller A in BEFORE with caller B in AFTER (e.g. stock Python app vs the
  Rust agent).
- Speed-up = before / after (> 1 means AFTER is faster). 95 % CIs come from a hierarchical bootstrap
  (resample runs, then samples within each run; each run subsampled to --cap samples).
- Writes comparison.md and comparison.json into --out (default: the AFTER dir).
"""
from __future__ import annotations

import argparse
import json
import statistics
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import suitelib as S  # noqa: E402


def collect(dirpath):
    runs = S.run_dirs(Path(dirpath))
    if not runs:
        sys.exit(f"no runs under {dirpath}")
    data = {"runs": runs, "manifests": [S.manifest(r) for r in runs]}
    for kind in ("lat", "compute", "coldstart"):
        per = [S.load_samples(r, kind) for r in runs]
        keys = set().union(*[set(p) for p in per])
        data[kind] = {k: [p[k]["ok"] for p in per if k in p and p[k]["ok"]] for k in keys}
        data[kind + "_err"] = {k: sum(p[k]["err"] for p in per if k in p) for k in keys}
    tp = [S.tput_values(r) for r in runs]
    data["tput"] = {k: [statistics.median(t[k]) for t in tp if k in t] for k in set().union(*[set(t) for t in tp])}
    fps = [S.footprint_values(r) for r in runs]
    data["footprint"] = {k: [f[k] for f in fps if k in f] for k in set().union(*[set(f) for f in fps])}
    data["freq"] = [{f"{k[0]}|{k[1]}": v for k, v in S.freq_after(r).items()} for r in runs]
    return data


def pooled_pct(runs, q):
    pool = sorted(x for r in runs for x in r)
    return S.pct(pool, q) / 1000


def remap(key, mapping, kind):
    who = key[0]
    if who in mapping:
        return (mapping[who],) + tuple(key[1:])
    return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--before", required=True)
    ap.add_argument("--after", required=True)
    ap.add_argument("--map", action="append", default=[])
    ap.add_argument("--out", default="")
    ap.add_argument("--boot", type=int, default=500)
    ap.add_argument("--cap", type=int, default=2000)
    a = ap.parse_args()
    mapping = dict(m.split("=", 1) for m in a.map)
    B, A = collect(a.before), collect(a.after)
    out_dir = Path(a.out or a.after)
    if (out_dir / "manifest.json").exists():  # a run dir is read-only: write next to it
        out_dir = out_dir.parent / f"compare-{Path(a.before).name}-vs-{out_dir.name}"
    out_dir.mkdir(parents=True, exist_ok=True)

    mb, ma = B["manifests"][0], A["manifests"][0]
    env_diff = [f for f in S.STRICT if json.dumps(S.get(mb, f), sort_keys=True) != json.dumps(S.get(ma, f), sort_keys=True)]
    res = {"before": a.before, "after": a.after, "before_runs": [r.name for r in B["runs"]],
           "after_runs": [r.name for r in A["runs"]], "map": mapping, "strict_field_differences": env_diff,
           "bootstrap": {"B": a.boot, "cap_per_run": a.cap, "method": "hierarchical (runs, then samples)"},
           "latency": [], "tput": [], "footprint": [], "freq_before": B["freq"], "freq_after": A["freq"]}

    pairs = []
    for kind in ("lat", "compute", "coldstart"):
        for k in sorted(B[kind]):
            if k in A[kind]:
                pairs.append((kind, k, k))
            mk = remap(k, mapping, kind)
            if mk and mk in A[kind]:
                pairs.append((kind, k, mk))
    for kind, kb, ka in pairs:
        rb, ra = B[kind][kb], A[kind][ka]
        row = {"kind": kind, "before_key": "|".join(map(str, kb)), "after_key": "|".join(map(str, ka)),
               "errors_before": B[kind + "_err"].get(kb, 0), "errors_after": A[kind + "_err"].get(ka, 0)}
        for q, name in ((50, "p50"), (99, "p99")):
            vb, va = pooled_pct(rb, q), pooled_pct(ra, q)
            rci, dci = S.hier_bootstrap(rb, ra, q, B=a.boot, cap=a.cap)
            row[name] = {"before_us": round(vb, 2), "after_us": round(va, 2), "speedup": round(vb / va, 3) if va else None,
                         "speedup_ci95": rci, "delta_us": round(va - vb, 2), "delta_ci95_us": dci,
                         "pct_change": round(100 * (va - vb) / vb, 1) if vb else None}
        res["latency"].append(row)

    for k in sorted(B["tput"]):
        for ka in [k] + ([(mapping[k[0]],) + k[1:]] if k[0] in mapping else []):
            if ka in A["tput"]:
                vb, va = statistics.fmean(B["tput"][k]), statistics.fmean(A["tput"][ka])
                res["tput"].append({"before_key": "|".join(map(str, k)), "after_key": "|".join(map(str, ka)),
                                    "before_calls_s": round(vb, 1), "after_calls_s": round(va, 1),
                                    "before_range": [round(min(B["tput"][k]), 1), round(max(B["tput"][k]), 1)],
                                    "after_range": [round(min(A["tput"][ka]), 1), round(max(A["tput"][ka]), 1)],
                                    "ratio": round(va / vb, 3) if vb else None})
    for k in sorted(B["footprint"]):
        kas = [k]
        for src, dst in mapping.items():
            src_c, dst_c = src.replace("/", "-"), dst.replace("/", "-")
            if f"client {src_c} " in k:
                kas.append(k.replace(f"client {src_c} ", f"client {dst_c} "))
        for ka in kas:
            if ka in A["footprint"]:
                vb, va = statistics.fmean(B["footprint"][k]), statistics.fmean(A["footprint"][ka])
                res["footprint"].append({"before_key": k, "after_key": ka, "before_kB": round(vb, 1),
                                         "after_kB": round(va, 1), "reduction_pct": round(100 * (vb - va) / vb, 1) if vb else None})

    (out_dir / "comparison.json").write_text(json.dumps(res, indent=2, default=str))
    md = render(res)
    (out_dir / "comparison.md").write_text(md)
    print(md)
    print(f"written: {out_dir}/comparison.md", file=sys.stderr)


def render(r):
    L = [f"# Comparison: before `{r['before']}` → after `{r['after']}`", "",
         f"Runs: before {r['before_runs']}, after {r['after_runs']}. Caller map: {r['map'] or 'same keys only'}.",
         f"Speed-up = before ÷ after (> 1 = after faster). 95 % CI: {r['bootstrap']['method']}, "
         f"B = {r['bootstrap']['B']}, ≤ {r['bootstrap']['cap_per_run']} samples per run.", ""]
    if r["strict_field_differences"]:
        L += [f"**Environment differs between the two sides in:** {r['strict_field_differences']}. "
              "Differences in stack-defining fields are expected across stacks; anything else is a confound.", ""]
    L += ["## Latency (µs)", "",
          "| kind | before → after | p50 before | p50 after | p50 speed-up [95 % CI] | Δp50 µs [95 % CI] | p99 before | p99 after | p99 speed-up [95 % CI] | Δp99 µs [95 % CI] | errors b/a |",
          "|---|---|---|---|---|---|---|---|---|---|---|"]
    for x in r["latency"]:
        p50, p99 = x["p50"], x["p99"]
        same = x["before_key"] == x["after_key"]
        name = x["before_key"] if same else f"{x['before_key']} → {x['after_key']}"
        L.append(f"| {x['kind']} | {name} | {p50['before_us']} | {p50['after_us']} | {p50['speedup']} {p50['speedup_ci95']} | "
                 f"{p50['delta_us']} {p50['delta_ci95_us']} | {p99['before_us']} | {p99['after_us']} | {p99['speedup']} {p99['speedup_ci95']} | "
                 f"{p99['delta_us']} {p99['delta_ci95_us']} | {x['errors_before']}/{x['errors_after']} |")
    L += ["", "## Throughput (calls/s, mean of per-run medians)", "",
          "| before → after | before | after | ratio | before range | after range |", "|---|---|---|---|---|---|"]
    for x in r["tput"]:
        L.append(f"| {x['before_key']} → {x['after_key']} | {x['before_calls_s']} | {x['after_calls_s']} | {x['ratio']} | {x['before_range']} | {x['after_range']} |")
    L += ["", "## Memory (kB, mean across runs)", "", "| before → after | before | after | reduction % |", "|---|---|---|---|"]
    for x in r["footprint"]:
        L.append(f"| {x['before_key']} → {x['after_key']} | {x['before_kB']} | {x['after_kB']} | {x['reduction_pct']} |")
    L += ["", "## Clock notes (stock `schedutil` governor vs equal clock)", "",
          "Mean core clock right after each caller's latency runs. Callers that leave clocks low (sparse, multi-threaded "
          "call patterns) are penalised by DVFS; differences here mean part of a latency ratio is a frequency effect, "
          "not code speed. An equal-clock comparison needs a fixed governor (root).", ""]
    for side in ("before", "after"):
        for i, f in enumerate(r[f"freq_{side}"]):
            L.append(f"- {side} run {i + 1}: " + ", ".join(f"{k}: {v} MHz" for k, v in sorted(f.items())))
    return "\n".join(L) + "\n"


if __name__ == "__main__":
    main()
