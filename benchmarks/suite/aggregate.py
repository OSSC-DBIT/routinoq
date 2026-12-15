#!/usr/bin/env python3
"""Aggregate the independent runs of one stack (stdlib only).

    python3 aggregate.py <stack-date-dir> [--runs run-01,run-02,run-03] [--accept-mismatch FIELD,...]

Refuses to merge runs whose manifests differ in a STRICT field (see suitelib.STRICT) unless that field is
explicitly accepted; every difference (strict or soft) is listed in the output either way.
Writes aggregate.json and aggregate.md into the stack-date dir.
"""
from __future__ import annotations

import argparse
import json
import statistics
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import suitelib as S  # noqa: E402

CV_P50 = 5.0     # % : p50 / throughput / compute stability threshold
CV_P99 = 10.0    # % : p99 stability threshold


def flag(stat, limit):
    return "HIGH_VARIANCE" if stat.get("cv_pct") is not None and stat["cv_pct"] > limit else ""


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("stackdir")
    ap.add_argument("--runs", default="")
    ap.add_argument("--accept-mismatch", default="")
    a = ap.parse_args()
    root = Path(a.stackdir)
    runs = S.run_dirs(root, [r for r in a.runs.split(",") if r] or None)
    if len(runs) < 2:
        sys.exit(f"need at least 2 run dirs with manifest.json under {root}")
    accept = [f for f in a.accept_mismatch.split(",") if f]
    errors, warnings = S.check_manifests(runs, accept)
    if errors:
        print("REFUSING to aggregate: manifests differ in strict fields:", file=sys.stderr)
        for e in errors:
            print(f"  {e['field']}: {json.dumps(e['values'])[:400]}", file=sys.stderr)
        print("Re-run with --accept-mismatch " + ",".join(e["field"] for e in errors) + " if this is intended.", file=sys.stderr)
        sys.exit(1)
    names = [r.name for r in runs]
    out = {"stack_dir": str(root), "runs": names, "accepted_mismatches": accept, "manifest_differences": warnings,
           "thresholds": {"cv_p50_pct": CV_P50, "cv_p99_pct": CV_P99}, "lat": {}, "compute": {}, "coldstart": {},
           "tput": {}, "footprint": {}, "thermal": {}, "freq_after_mhz": {}, "flags": []}

    for r in runs:
        m = S.manifest(r)
        out["thermal"][r.name] = {k: m["thermal"].get(k) for k in ("start_mc", "peak_mc", "end_mc")} | {
            "cooldowns": [(c["gate"], c["waited_s"], c["reached"]) for c in m["thermal"].get("cooldowns", [])]}
        out["freq_after_mhz"][r.name] = {f"{k[0]}|{k[1]}": v for k, v in S.freq_after(r).items()}

    for kind in ("lat", "compute", "coldstart"):
        per_run = {r.name: S.load_samples(r, kind) for r in runs}
        keys = sorted(set().union(*[set(v) for v in per_run.values()]))
        for key in keys:
            present = [n for n in names if key in per_run[n] and per_run[n][key]["ok"]]
            if len(present) < len(names):
                out["flags"].append({"metric": f"{kind}|{key}", "flag": "MISSING_IN_RUNS",
                                     "detail": sorted(set(names) - set(present))})
            dists = {n: S.dist(per_run[n][key]["ok"], per_run[n][key]["err"]) for n in present}
            pooled = []
            for n in present:
                pooled.extend(per_run[n][key]["ok"])
            entry = {
                "per_run": dists,
                "p50": S.across([dists[n]["p50_us"] for n in present]),
                "p99": S.across([dists[n]["p99_us"] for n in present]),
                "mean": S.across([dists[n]["mean_us"] for n in present]),
                "pooled": S.dist(pooled, sum(per_run[n][key]["err"] for n in present)),
            }
            entry["flags"] = [f for f in (flag(entry["p50"], CV_P50) and "p50:HIGH_VARIANCE",
                                          flag(entry["p99"], CV_P99) and "p99:HIGH_VARIANCE") if f]
            label = "|".join(map(str, key))
            out[kind][label] = entry
            for f in entry["flags"]:
                out["flags"].append({"metric": f"{kind}|{label}", "flag": f,
                                     "cv_pct": entry["p50" if f.startswith("p50") else "p99"]["cv_pct"]})

    tp = {r.name: S.tput_values(r) for r in runs}
    for key in sorted(set().union(*[set(v) for v in tp.values()])):
        vals = [statistics.median(tp[n][key]) for n in names if key in tp[n]]
        st = S.across(vals)
        label = "|".join(map(str, key))
        out["tput"][label] = st
        if flag(st, CV_P50):
            out["flags"].append({"metric": f"tput|{label}", "flag": "HIGH_VARIANCE", "cv_pct": st["cv_pct"]})

    fp = {r.name: S.footprint_values(r) for r in runs}
    for key in sorted(set().union(*[set(v) for v in fp.values()])):
        out["footprint"][key] = S.across([fp[n].get(key) for n in names])

    (root / "aggregate.json").write_text(json.dumps(out, indent=2, default=str))
    (root / "aggregate.md").write_text(render(out))
    print(render(out))


def fmt(st, k="mean"):
    if not st:
        return "-"
    return f"{st[k]:,.1f} ± {st['sd']:,.1f}"


def render(o):
    L = [f"# Aggregate: {o['stack_dir']}", "",
         f"Runs: {', '.join(o['runs'])}. Stability thresholds: CV > {o['thresholds']['cv_p50_pct']} % on p50 / "
         f"throughput / compute, CV > {o['thresholds']['cv_p99_pct']} % on p99 → `HIGH_VARIANCE`.", ""]
    if o["manifest_differences"] or o["accepted_mismatches"]:
        L += ["## Manifest differences (reported, not hidden)", ""]
        for w in o["manifest_differences"]:
            L.append(f"- `{w['field']}`: " + "; ".join(f"{k}={json.dumps(v)[:120]}" for k, v in w["values"].items()))
        if o["accepted_mismatches"]:
            L.append(f"- explicitly accepted strict mismatches: {o['accepted_mismatches']}")
        L.append("")
    L += ["## Thermal and clocks", "", "| run | start °C | peak °C | end °C | cooldowns (gate, waited s, reached) |", "|---|---|---|---|---|"]
    for n, t in o["thermal"].items():
        c = lambda x: f"{x/1000:.1f}" if x else "-"
        L.append(f"| {n} | {c(t['start_mc'])} | {c(t['peak_mc'])} | {c(t['end_mc'])} | {t['cooldowns']} |")
    L.append("")

    def lat_table(title, pred, src="lat"):
        rows = [(k, v) for k, v in o[src].items() if pred(k)]
        if not rows:
            return
        L.extend([f"## {title}", "",
                  "| metric | per-run p50 (µs) | p50 mean ± SD | p50 CV % | p50 range | median of p50s | per-run p99 | p99 mean ± SD | p99 CV % | pooled n | pooled p50 | p90 | p95 | p99 | p99.9 | max | errors | flags |",
                  "|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|"])
        for k, v in rows:
            p50, p99, pl = v["p50"], v["p99"], v["pooled"]
            L.append(f"| {k} | {p50.get('per_run')} | {fmt(p50)} | {p50.get('cv_pct')} | {p50.get('min')}–{p50.get('max')} | {p50.get('median')} | "
                     f"{p99.get('per_run')} | {fmt(p99)} | {p99.get('cv_pct')} | {pl['n']} | {pl.get('p50_us')} | {pl.get('p90_us')} | {pl.get('p95_us')} | "
                     f"{pl.get('p99_us')} | {pl.get('p999_us')} | {pl.get('max_us')} | {pl['errors']} | {' '.join(v['flags'])} |")
        L.append("")

    lat_table("IPC latency, idle", lambda k: "|idle|" in k and "mcu" not in k)
    lat_table("IPC latency, loaded (4-thread CPU load)", lambda k: "|loaded|" in k and "mcu" not in k)
    lat_table("MCU get_state", lambda k: "mcu" in k)
    lat_table("Edge workload per batch", lambda k: True, "compute")
    lat_table("Cold start", lambda k: True, "coldstart")

    L += ["## Throughput (calls/s, per-run median of 3 trials)", "",
          "| metric | per run | mean ± SD | CV % | range | median | flag |", "|---|---|---|---|---|---|---|"]
    for k, st in o["tput"].items():
        L.append(f"| {k} | {st['per_run']} | {fmt(st)} | {st['cv_pct']} | {st['min']}–{st['max']} | {st['median']} | {flag(st, o['thresholds']['cv_p50_pct'])} |")
    L += ["", "## Footprint (kB)", "", "| metric | per run | mean ± SD | CV % |", "|---|---|---|---|"]
    for k, st in o["footprint"].items():
        L.append(f"| {k} | {st.get('per_run')} | {fmt(st)} | {st.get('cv_pct')} |")
    L += ["", "## Mean core clock right after each caller's latency runs (MHz)", ""]
    for n, f in o["freq_after_mhz"].items():
        L.append(f"- {n}: {f}")
    L += ["", "## Stability flags", ""]
    hv = [f for f in o["flags"] if f["flag"] != "MISSING_IN_RUNS"]
    L += [f"- `{f['metric']}`: {f['flag']} (CV {f.get('cv_pct')} %)" for f in hv] or ["- none"]
    miss = [f for f in o["flags"] if f["flag"] == "MISSING_IN_RUNS"]
    L += [f"- `{f['metric']}`: missing in {f['detail']}" for f in miss]
    return "\n".join(L) + "\n"


if __name__ == "__main__":
    main()
