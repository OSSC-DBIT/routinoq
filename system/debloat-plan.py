#!/usr/bin/env python3
"""debloat-plan: READ-ONLY simulation of a headless-router package cleanup on the UNO Q.

Marks every installed package "automatically installed" in memory except a KEEP set (plus all
Essential/required/important packages), lets apt compute what nothing kept depends on, and prints
that list with sizes. Nothing is committed: no root, no lock, apt state is never written.
Run on the board: python3 - [NAME | -NAME ...] < debloat-plan.py   (keep / don't keep NAME)
"""
import sys
import apt
import apt_pkg

KEEP = {
    # App Lab, kept installed but off at boot (system/applab); arduino-unoq is the metapackage
    # that pulls App Lab and its updates, so keeping it keeps everything App Lab needs.
    "arduino-unoq", "arduino-unoq-config", "arduino-app-cli", "arduino-app-lab", "arduino-cli",
    "arduino-cloud-connector", "arduino-linux-config", "arduino-router", "arduino-unoq-radio-firmware",
    "docker.io", "docker-cli", "docker-compose", "docker-buildx", "containerd", "socat", "gpiod",
    # boot, kernels (7.0.0 is the fallback entry), board support, Wi-Fi firmware chain
    "linux-image-7.2.11-arduino1+", "linux-image-7.0.0-g122c2c22d838", "systemd", "systemd-sysv",
    "systemd-boot", "udev", "dbus", "qbootctl", "adbd", "rmtfs", "tqftpserv", "firmware-qcom-dsp",
    "firmware-qcom-soc", "firmware-atheros", "wireless-regdb", "thermald", "zram-tools",
    "systemd-timesyncd", "e2fsprogs", "dosfstools", "util-linux", "kmod", "initramfs-tools",
    # networking: current stack stays until the Rust replacement is benchmarked
    "network-manager", "wpasupplicant", "dnsmasq", "dnsmasq-base", "nftables", "iptables",
    "iproute2", "iputils-ping", "avahi-daemon", "openssh-server", "openssh-client", "ca-certificates",
    "curl", "ifupdown",
    # admin and our tooling
    "sudo", "bash", "bash-completion", "less", "nano", "vim-tiny", "procps", "psmisc", "python3",
    "python3-apt", "apt", "dpkg", "locales", "tzdata", "kbd", "console-setup", "keyboard-configuration",
    "logrotate", "cron", "rsync", "tmux", "htop", "apparmor", "polkitd", "wtmpdb", "zstd",
}
# args: NAME keeps NAME too, -NAME drops NAME from the keep set (to compare variants)
KEEP = (KEEP | {a for a in sys.argv[1:] if not a.startswith("-")}) - {a[1:] for a in sys.argv[1:] if a.startswith("-")}


def main():
    # apt keeps anything a kept package merely *suggests* (SuggestsImportant, default true), which
    # holds leaves like chromium and the mesa drivers. Turn that off for this in-memory plan only;
    # Recommends still count, so the plan stays conservative.
    apt_pkg.init_config()
    apt_pkg.config.set("APT::AutoRemove::SuggestsImportant", "false")
    cache = apt.Cache()
    missing = sorted(k for k in KEEP if k not in cache or not cache[k].is_installed)
    with cache.actiongroup():  # release triggers apt's mark-and-sweep (garbage computation)
        for p in cache:
            if not p.is_installed:
                continue
            ver = p.installed
            important = p.essential or ver.priority in ("required", "important")
            p.mark_auto(not (p.name in KEEP or important))
    gone = sorted((p for p in cache if p.is_installed and p.is_auto_removable),
                  key=lambda p: -p.installed.installed_size)
    total = sum(p.installed.installed_size for p in gone)
    print(f"installed: {sum(1 for p in cache if p.is_installed)} packages")
    print(f"would remove: {len(gone)} packages, {total / 1e6:.0f} MB (dpkg Installed-Size)")
    print("keep-list names not installed (ignored):", " ".join(missing) or "-")
    for p in gone:
        print(f"{p.installed.installed_size / 1e6:8.1f} MB  {p.name}  [{p.installed.section}]")


if __name__ == "__main__":
    main()
