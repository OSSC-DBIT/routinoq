"""Read-only boot driver timeline for the UNO Q (run on the board: python3 - < drivers.py)."""
import collections
import json
import re
import subprocess
from pathlib import Path

raw = subprocess.run(["journalctl", "-b", "0", "-o", "json", "--no-pager"],
                     capture_output=True, text=True).stdout
ev = []
for line in raw.splitlines():
    try:
        e = json.loads(line)
    except ValueError:
        continue
    msg = e.get("MESSAGE")
    if isinstance(msg, list):
        msg = bytes(msg).decode(errors="replace")
    if not msg:
        continue
    kernel = e.get("_TRANSPORT") == "kernel"
    t = e.get("_SOURCE_MONOTONIC_TIMESTAMP") if kernel else None
    t = int(t or e.get("__MONOTONIC_TIMESTAMP", 0)) / 1e6
    ev.append((t, kernel, e.get("SYSLOG_IDENTIFIER") or e.get("_COMM") or "?", msg))
ev.sort()

sf = next((m for _, _, _, m in ev if m.startswith("Startup finished in")), "")
kr = float(re.search(r"([0-9.]+)s \(kernel\)", sf).group(1)) if "(kernel)" in sf else None
print(sf)
print(f"userspace starts at {kr} s (kernel clock)\n")


def first(pat):
    r = re.compile(pat)
    return next((t for t, _, _, m in ev if r.search(m)), None)


print("## kernel-stage milestones (s since kernel start)")
for name, pat in [("eMMC detected", r"mmcblk0: mmc0:"), ("initramfs /init starts", r"Run /init as init process"),
                  ("root fs mounted (ro)", r"EXT4-fs \(mmcblk0p73\): mounted filesystem"),
                  ("systemd starts", r"systemd .* running in system mode"),
                  ("udev coldplug done", r"Finished systemd-udev-trigger"),
                  ("modem remoteproc available", r"remoteproc0: modem is available"),
                  ("adsp (audio DSP) up", r"remote processor adsp is now up"),
                  ("partitions found (/home)", r"Found device .*66f6d9a8"),
                  ("filesystems ready", r"Reached target local-fs.target"),
                  ("modem DSP up", r"remote processor modem is now up"),
                  ("Wi-Fi chip ready", r"wcn3990 hw1.0 target")]:
    t = first(pat)
    print(f"  {name:30s} {t:7.2f}" if t is not None else f"  {name:30s}     -")

print("\n## biggest silent gaps in the kernel log before userspace (s)")
kmsgs = [(t, m) for t, k, _, m in ev if k and (kr is None or t <= kr + 0.5)]
gaps = sorted(((b[0] - a[0], a, b) for a, b in zip(kmsgs, kmsgs[1:])), reverse=True)[:6]
for g, a, b in sorted(gaps, key=lambda x: x[1][0]):
    print(f"  {g:5.2f}  after @{a[0]:.2f} {a[1][:70]!r}\n         before @{b[0]:.2f} {b[1][:70]!r}")

print("\n## driver activity, kernel log grouped by driver (first..last, n), 0-35 s")
groups = collections.OrderedDict()
for t, k, _, m in ev:
    if not k or t > 35:
        continue
    key = re.match(r"([A-Za-z0-9_,\-\.]+)", m)
    key = key.group(1) if key else "?"
    g = groups.setdefault(key, [t, t, 0])
    g[1] = t
    g[2] += 1
rows = sorted(groups.items(), key=lambda kv: kv[1][0])
busy = [r for r in rows if r[1][0] >= (kr or 0) - 0.01]
for key, (a, b, n) in busy[:60]:
    print(f"  {key:28s} {a:6.2f} .. {b:6.2f}  n={n}")

print("\n## firmware loads")
for t, k, _, m in ev:
    if k and t < 40 and re.search(r"(?i)firmware|fw image|\.mbn|\.fw\b|board-2|\.bin\b", m):
        print(f"  {t:6.2f}  {m[:120]}")

print("\n## remote processors (sysfs)")
for rp in sorted(Path("/sys/class/remoteproc").glob("remoteproc*")):
    rd = lambda f: (rp / f).read_text().strip() if (rp / f).exists() else "?"
    print(f"  {rp.name}: name={rd('name')} state={rd('state')} firmware={rd('firmware')}")

mods = [l.split()[:2] for l in Path("/proc/modules").read_text().splitlines()]
print(f"\n## loaded modules: {len(mods)}, total {sum(int(s) for _, s in mods) // 1024} KiB")
cats = collections.OrderedDict([
    ("GPU/display", r"^(msm|drm|gpu|adreno|panel|anx7625|display|lt9611|dp_|fb)"),
    ("audio", r"^(snd|q6|apr|qcom_q6v5_pas|lpass|soundwire|wcd|wsa|apm|audioreach|gpr)"),
    ("camera/video", r"^(qcom_camss|camss|venus|v4l2|videobuf|videodev|mc$|ov|imx)"),
    ("Bluetooth", r"^(bluetooth|btqca|hci_uart|btrtl|btbcm|btintel|rfcomm|bnep)"),
    ("Wi-Fi", r"^(ath10k|ath|cfg80211|mac80211|rfkill|libarc4)"),
    ("Qualcomm DSP/remoteproc/IPC", r"^(qcom|qrtr|rpmsg|remoteproc|fastrpc|smem|glink|pdr|qmi|mdt_loader|rproc|q6v5)"),
    ("USB/net", r"^(usb|xhci|dwc3|ulpi|phy|r8152|cdc|ax88|asix|typec|tcpm|ucsi)"),
    ("netfilter/bridge", r"^(nf_|nft_|x_tables|ip_tables|ip6|xt_|br_|bridge|stp|llc|veth|overlay|xfrm)"),
])
seen = set()
for cat, pat in cats.items():
    names = [n for n, _ in mods if re.search(pat, n) and n not in seen]
    seen.update(names)
    print(f"  {cat:28s} {len(names):3d}  {' '.join(sorted(names))[:150]}")
rest = sorted(n for n, _ in mods if n not in seen)
print(f"  {'other':28s} {len(rest):3d}  {' '.join(rest)[:300]}")
