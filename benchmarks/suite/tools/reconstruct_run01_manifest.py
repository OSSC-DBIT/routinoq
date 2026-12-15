#!/usr/bin/env python3
"""One-off, auditable reconstruction of manifest.json for stock-baseline/2026-12-06/run-01.

Run 1 was collected before the template existed (no manifest, no cooldown gate). This script derives its
manifest only from files already in the run dir (snapshot.json, runs.jsonl, meta.jsonl) plus values recorded in
the session log (binary hashes) and three static board facts read on 2026-12-06 (device-tree model, Docker image
id, /etc/buildinfo BUILD_ID). Everything that differs from a template run is stated in `notes`.
"""
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "board"))
from run_board import config, SCHEMA_VERSION, TEMP_ABORT_MC  # noqa: E402

run = Path(sys.argv[1])
snap = json.loads((run / "snapshot.json").read_text())
runs = [json.loads(l) for l in (run / "runs.jsonl").read_text().splitlines() if l.strip()]

temps = []
for r in runs:
    for k in ("temps", "temps_before", "temps_after"):
        if r.get(k):
            temps.append((r.get("event") or r.get("cmd"), max(r[k].values())))
events = [r for r in runs if "event" in r]
os_rel = dict(l.split("=", 1) for l in snap["os_release"].splitlines() if "=" in l)

manifest = {
    "schema_version": SCHEMA_VERSION,
    "stack": "stock-baseline", "run_id": "run-01", "date": "2026-12-06", "pilot": False,
    "status": "complete", "reconstructed": True,
    "started": snap["timestamp"], "finished": None,
    "phases": ["snapshot", "footprint", "coldstart", "ipc", "compute", "ipcload"],
    "config": config(False),
    "cli": {"board": ["run_board.py (pre-template, flat results dir)",
                      "--date 2026-12-06 --phases snapshot,footprint,coldstart,ipc,compute",
                      "--phases compute (re-run after VmHWM fix)", "--phases ipcload"]},
    "board": {
        "hostname": "OSSC",
        "model": "Arduino UnoQ",
        "kernel": snap["uname"].split()[2],
        "os": os_rel.get("PRETTY_NAME", "").strip('"'),
        "debian_version": snap["debian_version"],
        "build_id": "20261109-806",
        "glibc": snap["ldd"].splitlines()[0],
        "boot_time": "2026-12-06 10:41:59 (snapshot..compute) / 2026-12-06 17:25:03 (ipcload, after user cold power cycle)",
        "governors": sorted(set(snap["governors"].values())),
        "running_services": None,
        "router_cmdline": snap["router_cmdline"].strip(),
        "router_version": snap["router_version"],
        "app_lab_apps": "suryagrid-edge stopped (arduino-app-cli app list, 2026-12-06)",
        "docker_image": "ghcr.io/arduino/app-bricks/python-apps-base:0.13.2",
        "docker_image_id": "sha256:b1ba2f153b3bbe8fce526372bb90676159580baca760e810d31eae02b761122f",
    },
    "board_binaries": {
        "unoq-agent": "8b3205f6c21935a6556c070520709912d9ecfb9e4ab7742323ad4c998741806d (snapshot..ipc); "
                      "6701cccbe68554c21d0c4fc79074501c0d0606a38a3b9e72905ef6a927cdbe8a (compute re-run, ipcload)",
        "run_board.py": "56403c19… (snapshot..compute); acc300a8… (ipcload, with Load manager)",
        "stock_bench.py": "8eb78101… (snapshot..ipc); a86b75b2a1de… (compute re-run, ipcload)",
    },
    "thermal": {
        "start_mc": temps[0][1] if temps else None,
        "peak_mc": max(t for _, t in temps) if temps else None, "peak_zone": None,
        "end_mc": temps[-1][1] if temps else None, "abort_mc": TEMP_ABORT_MC,
        "cooldown_target_c": None, "cooldown_cap_s": None, "cooldowns": [],
        "peak_note": "max over per-run before/after samples (no 2 s sampler before the template)",
    },
    "freqs_start": next((e.get("freqs") for e in events if e.get("event") == "start"), None),
    "freqs_end": next((e.get("freqs") for e in reversed(events) if e.get("event") == "end"), None),
    "phase_times": [],
    "provenance_mac": {"git_head": "none (no commits)", "git_dirty": True, "harness_tree_sha256": None},
    "notes": [
        "Collected before the reusable template: no cooldown gate, no continuous thermal sampler, flat results dir.",
        "Spans two boots: snapshot/footprint/coldstart/ipc/compute on the 10:41 boot; ipcload on the 17:25 boot "
        "after the user's cold power cycle. Board software state was identical (same image, router, App Lab apps stopped).",
        "compute was re-run after the peak-RSS fix (VmHWM instead of inherited ru_maxrss); the first compute rows were removed.",
        "maxrss_kb in this run's lat/tput meta lines is the inherited ru_maxrss: ignore it.",
        "MCU phase not part of this dataset (sketch is WAIT_FOR_APP and suryagrid-edge was stopped).",
    ],
}
(run / "manifest.json").write_text(json.dumps(manifest, indent=2))
print("written", run / "manifest.json")
