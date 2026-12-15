//! Equivalence with system/debloat-plan.py (python-apt) on the board's real dpkg status file.
//! The fixtures are private (testdata-private/, gitignored): set PKGPLAN_TESTDATA to their
//! directory, or keep them at <repo>/testdata-private. Without them these tests do nothing.
//!
//! The Python plans were made on the board, where apt also reads /var/lib/apt/lists. Those
//! indexes are not in the fixtures, so the tests recreate the four archive overrides that matter
//! here (Debian's archive lists whiptail as Priority important, and files modemmanager, runc and
//! libteamdctl0 under other sections than their own control files) as a one-file lists dir.

use std::path::{Path, PathBuf};
use std::process::Command;

const BASE: &[&str] = &[
    "-arduino-unoq", "-arduino-app-lab", "ntfs-3g", "fuse3", "libfuse3-4", "u-boot-efi-dtb", "alsa-ucm-conf",
    "alsa-utils", "alsa-topology-conf", "evtest", "rfkill", "parted", "util-linux-extra", "libnss-myhostname",
];
const PLANS: &[(&str, &[&str])] = &[
    ("plan-a-default.txt", &[]),
    ("plan-b-no-nm.txt", &["-network-manager"]),
    ("plan-c-no-docker.txt", &["-docker.io", "-docker-cli", "-docker-compose", "-docker-buildx", "-containerd"]),
    ("plan-d-no-applab-no-python.txt", &["-arduino-app-cli", "-arduino-router", "-arduino-cli", "-arduino-cloud-connector", "-python3", "-python3-apt"]),
];
const ARCHIVE: &[(&str, &str, &str)] =
    &[("whiptail", "important", "utils"), ("modemmanager", "optional", "comm"), ("runc", "optional", "devel"), ("libteamdctl0", "optional", "libs")];

fn testdata() -> Option<PathBuf> {
    let dir = std::env::var_os("PKGPLAN_TESTDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata-private"));
    if dir.join("dpkg-status").is_file() {
        Some(dir)
    } else {
        eprintln!("skipped: no fixtures in {}", dir.display());
        None
    }
}

/// A lists dir with the archive's Priority/Section for the installed versions of ARCHIVE.
fn lists_dir(status: &Path) -> PathBuf {
    let text = std::fs::read_to_string(status).unwrap();
    let dir = std::env::temp_dir().join(format!("pkgplan-lists-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut out = String::new();
    for para in text.split("\n\n") {
        let field = |k: &str| para.lines().find_map(|l| l.strip_prefix(k).map(str::trim));
        let Some(name) = field("Package:") else { continue };
        if let Some((_, prio, sect)) = ARCHIVE.iter().find(|a| a.0 == name) {
            out += &format!(
                "Package: {name}\nVersion: {}\nArchitecture: {}\nPriority: {prio}\nSection: {sect}\n\n",
                field("Version:").unwrap(),
                field("Architecture:").unwrap()
            );
        }
    }
    std::fs::write(dir.join("deb.debian.org_debian_dists_trixie_main_binary-arm64_Packages"), out).unwrap();
    dir
}

fn pkgplan(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_pkgplan")).args(args).output().expect("run pkgplan");
    assert!(out.status.success(), "pkgplan {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn plans_match_python_apt() {
    let Some(d) = testdata() else { return };
    let status = d.join("dpkg-status");
    let lists = lists_dir(&status);
    for (file, extra) in PLANS {
        let mut args: Vec<&str> = BASE.iter().chain(extra.iter()).copied().collect();
        let (s, l) = (status.to_str().unwrap(), lists.to_str().unwrap());
        args.extend(["--status", s, "--apt-conf-dir", "/nonexistent", "--lists", l]);
        let want = std::fs::read_to_string(d.join(file)).unwrap();
        assert_eq!(pkgplan(&args), want, "{file}");
    }
    std::fs::remove_dir_all(&lists).unwrap();
}

#[test]
fn without_archive_lists_only_the_override_effects_differ() {
    let Some(d) = testdata() else { return };
    let status = d.join("dpkg-status");
    let mut args: Vec<&str> = BASE.to_vec();
    args.extend(["--status", status.to_str().unwrap(), "--apt-conf-dir", "/nonexistent", "--lists", "/nonexistent"]);
    let got = pkgplan(&args);
    // whiptail is optional in its own control data, so without the archive it is not a root
    assert!(got.lines().any(|l| l.ends_with("  whiptail  [utils]")), "{got}");
    assert_eq!(got.lines().filter(|l| l.contains(" MB  ")).count(), 1, "{got}");
}
