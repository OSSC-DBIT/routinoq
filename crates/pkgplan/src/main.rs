//! pkgplan: READ-ONLY simulation of a headless-router package cleanup on the UNO Q (replaces
//! system/debloat-plan.py, which needed python3-apt).
//!
//! Treats every installed package as "automatically installed" except a KEEP set (plus all
//! Essential/required/important packages), runs apt's mark-and-sweep the way the Python tool
//! configured apt (Recommends count, Suggests do not), and prints what nothing kept needs, with
//! sizes. It only reads /var/lib/dpkg/status, /var/lib/apt/lists and /etc/apt/apt.conf.d;
//! nothing is changed.
//!
//!   pkgplan [NAME | -NAME ...] [--status FILE] [--apt-conf-dir DIR] [--lists DIR]
//!
//! NAME keeps NAME too, -NAME drops NAME from the keep set (a dropped name wins).
//! Options start with "--" (a package name cannot start with "-").

mod aptconf;
mod lists;
mod mark;
mod status;
mod version;

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::ExitCode;

/// The keep set of system/debloat-plan.py, unchanged.
const KEEP: &[&str] = &[
    // App Lab, kept installed but off at boot (system/applab); arduino-unoq is the metapackage
    // that pulls App Lab and its updates, so keeping it keeps everything App Lab needs.
    "arduino-unoq", "arduino-unoq-config", "arduino-app-cli", "arduino-app-lab", "arduino-cli",
    "arduino-cloud-connector", "arduino-linux-config", "arduino-router", "arduino-unoq-radio-firmware",
    "docker.io", "docker-cli", "docker-compose", "docker-buildx", "containerd", "socat", "gpiod",
    // boot, kernels (7.0.0 is the fallback entry), board support, Wi-Fi firmware chain
    "linux-image-7.2.11-arduino1+", "linux-image-7.0.0-g122c2c22d838", "systemd", "systemd-sysv",
    "systemd-boot", "udev", "dbus", "qbootctl", "adbd", "rmtfs", "tqftpserv", "firmware-qcom-dsp",
    "firmware-qcom-soc", "firmware-atheros", "wireless-regdb", "thermald", "zram-tools",
    "systemd-timesyncd", "e2fsprogs", "dosfstools", "util-linux", "kmod", "initramfs-tools",
    // networking: current stack stays until the Rust replacement is benchmarked
    "network-manager", "wpasupplicant", "dnsmasq", "dnsmasq-base", "nftables", "iptables",
    "iproute2", "iputils-ping", "avahi-daemon", "openssh-server", "openssh-client", "ca-certificates",
    "curl", "ifupdown",
    // admin and our tooling
    "sudo", "bash", "bash-completion", "less", "nano", "vim-tiny", "procps", "psmisc", "python3",
    "python3-apt", "apt", "dpkg", "locales", "tzdata", "kbd", "console-setup", "keyboard-configuration",
    "logrotate", "cron", "rsync", "tmux", "htop", "apparmor", "polkitd", "wtmpdb", "zstd",
];

const USAGE: &str = "usage: pkgplan [NAME | -NAME ...] [--status FILE] [--apt-conf-dir DIR] [--lists DIR]";

fn main() -> ExitCode {
    let mut status_path = PathBuf::from("/var/lib/dpkg/status");
    let mut conf_dir = PathBuf::from("/etc/apt/apt.conf.d");
    let mut lists_dir = PathBuf::from("/var/lib/apt/lists");
    let (mut add, mut drop) = (BTreeSet::new(), BTreeSet::new());
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--status" | "--apt-conf-dir" | "--lists" => {
                let Some(v) = args.next() else {
                    eprintln!("{USAGE}");
                    return ExitCode::from(2);
                };
                match a.as_str() {
                    "--status" => status_path = v.into(),
                    "--apt-conf-dir" => conf_dir = v.into(),
                    _ => lists_dir = v.into(),
                }
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            s if s.starts_with("--") => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
            s => match s.strip_prefix('-') {
                Some(n) => { drop.insert(n.to_string()); }
                None => { add.insert(s.to_string()); }
            },
        }
    }
    let keep: BTreeSet<String> =
        KEEP.iter().map(|s| s.to_string()).chain(add).filter(|n| !drop.contains(n)).collect();

    let text = match std::fs::read_to_string(&status_path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("pkgplan: {}: {e}", status_path.display());
            return ExitCode::FAILURE;
        }
    };
    out_ok(plan(&text, &keep, &aptconf::load(&conf_dir), &lists_dir).as_bytes());
    ExitCode::SUCCESS
}

/// The report text for a status file, keep set and NeverAutoRemove patterns.
pub fn plan(status_text: &str, keep: &BTreeSet<String>, never_auto_remove: &[String], lists_dir: &std::path::Path) -> String {
    let mut pkgs = status::parse_status(status_text);
    // archive overrides, as apt merges them (see lists.rs)
    let wanted = pkgs.iter().filter(|p| p.installed).map(|p| (p.name.clone(), p.version.clone(), p.arch.clone())).collect();
    let ov = lists::load(lists_dir, &wanted);
    for p in pkgs.iter_mut() {
        if let Some(o) = ov.get(&(p.name.clone(), p.version.clone(), p.arch.clone())) {
            if let Some(v) = &o.priority { p.priority = v.clone(); }
            if let Some(v) = &o.section { p.section = v.clone(); }
            if let Some(v) = o.installed_kib { p.installed_kib = v; }
        }
    }
    let installed: Vec<usize> = (0..pkgs.len()).filter(|&i| pkgs[i].installed).collect();
    let kernels: Vec<String> = installed
        .iter()
        .filter_map(|&i| pkgs[i].name.strip_prefix("linux-image-").map(str::to_string))
        .collect();
    let rootset = aptconf::RootSet::new(never_auto_remove, &kernels);
    let roots: Vec<usize> = installed
        .iter()
        .copied()
        .filter(|&i| {
            let p = &pkgs[i];
            // the Python tool: mark_auto(False) for KEEP, Essential, Priority required/important
            keep.contains(&p.name) || p.essential || matches!(p.priority.as_str(), "required" | "important")
                // apt's own root set: Protected/Important, held, NeverAutoRemove (and kernels)
                || p.protected || p.hold || rootset.contains(&p.name)
        })
        .collect();
    let marked = mark::Index::new(&pkgs).mark(&roots, true);

    let mut gone: Vec<&status::Package> = installed.iter().filter(|&&i| !marked[i]).map(|&i| &pkgs[i]).collect();
    // python-apt iterates by name; sorted() by size is stable, so ties stay in name order
    gone.sort_by(|a, b| (b.installed_kib).cmp(&a.installed_kib).then_with(|| a.name.cmp(&b.name)));
    let bytes = |p: &status::Package| p.installed_kib * 1024;
    let total: u64 = gone.iter().map(|p| bytes(p)).sum();
    let names: BTreeSet<&str> = installed.iter().map(|&i| pkgs[i].name.as_str()).collect();
    let missing: Vec<&str> = keep.iter().map(String::as_str).filter(|k| !names.contains(k)).collect();

    let mut out = format!("installed: {} packages\n", installed.len());
    out += &format!("would remove: {} packages, {:.0} MB (dpkg Installed-Size)\n", gone.len(), total as f64 / 1e6);
    out += &format!(
        "keep-list names not installed (ignored): {}\n",
        if missing.is_empty() { "-".to_string() } else { missing.join(" ") }
    );
    for p in gone {
        out += &format!("{:8.1} MB  {}  [{}]\n", bytes(p) as f64 / 1e6, p.name, p.section);
    }
    out
}

/// Write to stdout; a closed pipe (`| head`) is not an error worth a panic.
fn out_ok(b: &[u8]) {
    use std::io::Write;
    let mut o = std::io::stdout().lock();
    let _ = o.write_all(b).and_then(|()| o.flush());
}
