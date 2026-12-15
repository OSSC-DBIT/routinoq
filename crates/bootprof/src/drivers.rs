//! `bootprof drivers`: kernel/driver timeline of a boot (port of system/boot-drivers.py).
//! The journal sections come from the given boot; the remote-processor and module sections are
//! read live from `ROOT/sys/class/remoteproc` and `ROOT/proc/modules` (ROOT = "/" normally).

use crate::journal::Entry;
use crate::pyfmt;
use crate::report::startup_part;
use regex_lite::Regex;
use std::fmt::Write;
use std::path::Path;

/// (time s, kernel?, identifier, message), sorted like the Python tuples.
type Ev = (f64, bool, String, String);
/// (time, message) of a kernel line, and (gap, line before, line after).
type Msg<'a> = (f64, &'a str);
type Gap<'a> = (f64, Msg<'a>, Msg<'a>);

fn events(entries: &[Entry]) -> Vec<Ev> {
    let mut ev: Vec<Ev> = entries
        .iter()
        .filter_map(|e| {
            let msg = e.message.clone().filter(|m| !m.is_empty())?;
            let kernel = e.is_kernel();
            // Python: int(_SOURCE_MONOTONIC_TIMESTAMP (kernel only) or __MONOTONIC_TIMESTAMP or 0) / 1e6
            // (a present "0" counts, as in Python; a missing or empty field falls back)
            let us = if kernel { e.source_mono.or(e.mono) } else { e.mono }.unwrap_or(0);
            let ident = e.identifier.clone().filter(|s| !s.is_empty())
                .or_else(|| e.comm.clone().filter(|s| !s.is_empty()))
                .unwrap_or_else(|| "?".into());
            Some((us as f64 / 1e6, kernel, ident, msg))
        })
        .collect();
    ev.sort_by(|a, b| {
        a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then_with(|| a.2.cmp(&b.2)).then_with(|| a.3.cmp(&b.3))
    });
    ev
}

fn chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn re(p: &str) -> Regex {
    // the patterns are constants of this file and are covered by the tests
    Regex::new(p).unwrap_or_else(|e| panic!("bad built-in pattern {p}: {e}"))
}

const KERNEL_MILESTONES: &[(&str, &str)] = &[
    ("eMMC detected", r"mmcblk0: mmc0:"),
    ("initramfs /init starts", r"Run /init as init process"),
    ("root fs mounted (ro)", r"EXT4-fs \(mmcblk0p73\): mounted filesystem"),
    ("systemd starts", r"systemd .* running in system mode"),
    ("udev coldplug done", r"Finished systemd-udev-trigger"),
    ("modem remoteproc available", r"remoteproc0: modem is available"),
    ("adsp (audio DSP) up", r"remote processor adsp is now up"),
    ("partitions found (/home)", r"Found device .*66f6d9a8"),
    ("filesystems ready", r"Reached target local-fs.target"),
    ("modem DSP up", r"remote processor modem is now up"),
    ("Wi-Fi chip ready", r"wcn3990 hw1.0 target"),
];

const MODULE_CATEGORIES: &[(&str, &str)] = &[
    ("GPU/display", r"^(msm|drm|gpu|adreno|panel|anx7625|display|lt9611|dp_|fb)"),
    ("audio", r"^(snd|q6|apr|qcom_q6v5_pas|lpass|soundwire|wcd|wsa|apm|audioreach|gpr)"),
    ("camera/video", r"^(qcom_camss|camss|venus|v4l2|videobuf|videodev|mc$|ov|imx)"),
    ("Bluetooth", r"^(bluetooth|btqca|hci_uart|btrtl|btbcm|btintel|rfcomm|bnep)"),
    ("Wi-Fi", r"^(ath10k|ath|cfg80211|mac80211|rfkill|libarc4)"),
    ("Qualcomm DSP/remoteproc/IPC", r"^(qcom|qrtr|rpmsg|remoteproc|fastrpc|smem|glink|pdr|qmi|mdt_loader|rproc|q6v5)"),
    ("USB/net", r"^(usb|xhci|dwc3|ulpi|phy|r8152|cdc|ax88|asix|typec|tcpm|ucsi)"),
    ("netfilter/bridge", r"^(nf_|nft_|x_tables|ip_tables|ip6|xt_|br_|bridge|stp|llc|veth|overlay|xfrm)"),
];

pub fn run(entries: &[Entry], root: &Path) -> String {
    let ev = events(entries);
    let mut o = String::new();

    let sf = ev.iter().find(|e| e.3.starts_with("Startup finished in")).map_or("", |e| e.3.as_str());
    // Python only parsed the kernel time when "(kernel)" occurs in the line
    let kr = if sf.contains("(kernel)") { startup_part(sf, "kernel") } else { None };
    let _ = writeln!(o, "{sf}");
    let _ = writeln!(o, "userspace starts at {} s (kernel clock)\n", kr.map_or("None".into(), pyfmt::float));

    let _ = writeln!(o, "## kernel-stage milestones (s since kernel start)");
    for (name, pat) in KERNEL_MILESTONES {
        let r = re(pat);
        match ev.iter().find(|e| r.is_match(&e.3)) {
            Some(e) => { let _ = writeln!(o, "  {name:<30} {:7.2}", e.0); }
            None => { let _ = writeln!(o, "  {name:<30}     -"); }
        }
    }

    let _ = writeln!(o, "\n## biggest silent gaps in the kernel log before userspace (s)");
    let kmsgs: Vec<Msg> = ev
        .iter()
        .filter(|e| e.1 && kr.is_none_or(|k| e.0 <= k + 0.5))
        .map(|e| (e.0, e.3.as_str()))
        .collect();
    let mut gaps: Vec<Gap> = kmsgs.windows(2).map(|w| (w[1].0 - w[0].0, w[0], w[1])).collect();
    // sorted(..., reverse=True)[:6] over (gap, a, b) tuples, then a stable sort by a's time
    let msg_cmp = |x: &Msg, y: &Msg| x.0.total_cmp(&y.0).then_with(|| x.1.cmp(y.1));
    gaps.sort_by(|x, y| y.0.total_cmp(&x.0).then_with(|| msg_cmp(&y.1, &x.1)).then_with(|| msg_cmp(&y.2, &x.2)));
    gaps.truncate(6);
    gaps.sort_by(|x, y| x.1.0.total_cmp(&y.1.0));
    for (g, a, b) in &gaps {
        let _ = writeln!(
            o,
            "  {g:5.2}  after @{:.2} {}\n         before @{:.2} {}",
            a.0, pyfmt::repr(&chars(a.1, 70)), b.0, pyfmt::repr(&chars(b.1, 70))
        );
    }

    let _ = writeln!(o, "\n## driver activity, kernel log grouped by driver (first..last, n), 0-35 s");
    let key_re = re(r"^[A-Za-z0-9_,\-\.]+");
    let mut groups: Vec<(String, f64, f64, usize)> = Vec::new();
    for e in ev.iter().filter(|e| e.1 && e.0 <= 35.0) {
        let key = key_re.find(&e.3).map_or("?", |m| m.as_str());
        match groups.iter_mut().find(|g| g.0 == key) {
            Some(g) => { g.2 = e.0; g.3 += 1; }
            None => groups.push((key.to_string(), e.0, e.0, 1)),
        }
    }
    groups.sort_by(|a, b| a.1.total_cmp(&b.1)); // stable, like Python's sorted
    let start = kr.unwrap_or(0.0) - 0.01;
    for (key, a, b, n) in groups.iter().filter(|g| g.1 >= start).take(60) {
        let _ = writeln!(o, "  {key:<28} {a:6.2} .. {b:6.2}  n={n}");
    }

    let _ = writeln!(o, "\n## firmware loads");
    let fw_re = re(r"(?i)firmware|fw image|\.mbn|\.fw\b|board-2|\.bin\b");
    for e in ev.iter().filter(|e| e.1 && e.0 < 40.0 && fw_re.is_match(&e.3)) {
        let _ = writeln!(o, "  {:6.2}  {}", e.0, chars(&e.3, 120));
    }

    let _ = writeln!(o, "\n## remote processors (sysfs)");
    let rp_dir = root.join("sys/class/remoteproc");
    let mut rps: Vec<_> = std::fs::read_dir(&rp_dir)
        .map(|d| d.filter_map(Result::ok).map(|e| e.path())
            .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("remoteproc")))
            .collect())
        .unwrap_or_default();
    rps.sort();
    for rp in &rps {
        let rd = |f: &str| std::fs::read_to_string(rp.join(f)).map_or("?".to_string(), |s| s.trim().to_string());
        let name = rp.file_name().and_then(|n| n.to_str()).unwrap_or("?");
        let _ = writeln!(o, "  {name}: name={} state={} firmware={}", rd("name"), rd("state"), rd("firmware"));
    }

    let modules = std::fs::read_to_string(root.join("proc/modules")).unwrap_or_default();
    let mods: Vec<(&str, u64)> = modules
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            Some((f.next()?, f.next()?.parse().ok()?))
        })
        .collect();
    let total: u64 = mods.iter().map(|m| m.1).sum();
    let _ = writeln!(o, "\n## loaded modules: {}, total {} KiB", mods.len(), total / 1024);
    let mut seen: Vec<&str> = Vec::new();
    for (cat, pat) in MODULE_CATEGORIES {
        let r = re(pat);
        let mut names: Vec<&str> = mods.iter().map(|m| m.0).filter(|n| r.is_match(n) && !seen.contains(n)).collect();
        seen.extend(&names);
        names.sort();
        let _ = writeln!(o, "  {cat:<28} {:3}  {}", names.len(), chars(&names.join(" "), 150));
    }
    let mut rest: Vec<&str> = mods.iter().map(|m| m.0).filter(|n| !seen.contains(n)).collect();
    rest.sort();
    let _ = writeln!(o, "  {:<28} {:3}  {}", "other", rest.len(), chars(&rest.join(" "), 300));
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(us: u64, msg: &str) -> Entry {
        Entry {
            message: Some(msg.into()),
            transport: Some("kernel".into()),
            identifier: Some("kernel".into()),
            comm: None,
            hostname: None,
            pid: None,
            source_mono: Some(us),
            mono: Some(us + 2_000_000),
        }
    }

    #[test]
    fn patterns_compile() {
        for (_, p) in KERNEL_MILESTONES.iter().chain(MODULE_CATEGORIES) {
            re(p);
        }
    }

    #[test]
    fn synthetic_boot_and_sysfs() {
        let dir = std::env::temp_dir().join(format!("bootprof-test-{}", std::process::id()));
        let rp = dir.join("sys/class/remoteproc/remoteproc0");
        std::fs::create_dir_all(&rp).unwrap();
        std::fs::write(rp.join("name"), "modem\n").unwrap();
        std::fs::write(rp.join("state"), "running\n").unwrap();
        std::fs::create_dir_all(dir.join("proc")).unwrap();
        std::fs::write(dir.join("proc/modules"), "ath10k_snoc 2048 0 - Live 0x0\nsnd 4096 1 - Live 0x0\nfoo 1024 0 - Live 0x0\nbad\n").unwrap();
        let mut es = vec![
            k(500_000, "mmcblk0: mmc0:0001 BUTC42 14.7 GiB"),
            k(1_000_000, "remoteproc remoteproc0: Booting fw image qcom/qcm2290/modem.mbn, size 1"),
            k(3_000_000, "it's quiet"),
        ];
        let mut sf = k(0, "Startup finished in 4.0s (firmware) + 1.0s (loader) + 2.000s (kernel) + 9.0s (userspace) = 16.0s.");
        sf.transport = Some("journal".into());
        sf.mono = Some(9_000_000);
        es.push(sf);
        let out = run(&es, &dir);
        assert!(out.starts_with("Startup finished in 4.0s"));
        assert!(out.contains("userspace starts at 2.0 s (kernel clock)\n\n"));
        assert!(out.contains("  eMMC detected                     0.50\n"));
        assert!(out.contains("   0.50  after @0.50 'mmcblk0: mmc0:0001 BUTC42 14.7 GiB'\n         before @1.00 'remoteproc remoteproc0: Booting fw image qcom/qcm2290/modem.mbn, size '"));
        assert!(out.contains("## driver activity, kernel log grouped by driver (first..last, n), 0-35 s\n  it                             3.00 ..   3.00  n=1\n"));
        assert!(!out.contains("it's quiet\"")); // 3.0 > kernel 2.0 + 0.5: not in the gap list
        assert!(out.contains("    1.00  remoteproc remoteproc0: Booting fw image"));
        assert!(out.contains("  remoteproc0: name=modem state=running firmware=?\n"));
        assert!(out.contains("## loaded modules: 3, total 7 KiB\n"));
        assert!(out.contains("  audio                          1  snd\n"));
        assert!(out.contains("  Wi-Fi                          1  ath10k_snoc\n"));
        assert!(out.contains("  other                          1  foo\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
