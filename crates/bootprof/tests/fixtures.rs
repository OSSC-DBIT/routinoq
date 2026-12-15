//! Equivalence with the shell/Python tools on a real boot journal from the board.
//! The fixtures are private (testdata-private/, gitignored): set BOOTPROF_TESTDATA to their
//! directory, or keep them at <repo>/testdata-private. Without them these tests do nothing.

use std::path::PathBuf;
use std::process::Command;

fn testdata() -> Option<PathBuf> {
    let dir = std::env::var_os("BOOTPROF_TESTDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata-private"));
    if dir.join("journal-boot0.json").is_file() {
        Some(dir)
    } else {
        eprintln!("skipped: no fixtures in {}", dir.display());
        None
    }
}

fn bootprof(args: &[&str]) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_bootprof")).args(args).output().expect("run bootprof");
    assert!(out.status.success(), "bootprof {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).expect("utf-8 output")
}

#[test]
fn report_matches_boot_report() {
    let Some(d) = testdata() else { return };
    let json = d.join("journal-boot0.json");
    let got = bootprof(&["report", "0", "--json", json.to_str().unwrap()]);
    let want = std::fs::read_to_string(d.join("boot-report-boot0.txt")).unwrap();
    // Documented difference: bootprof adds the WAN milestones (NetworkManager carrier and
    // activation of the non-Wi-Fi device), which system/boot-report did not have.
    let got_old: Vec<&str> = got.lines().filter(|l| !l.starts_with("  WAN ")).collect();
    assert_eq!(got_old, want.lines().collect::<Vec<_>>());
    assert!(got.lines().any(|l| l.starts_with("  WAN carrier ")), "WAN carrier milestone missing:\n{got}");
    assert!(got.lines().any(|l| l.starts_with("  WAN up (address) ")), "WAN up milestone missing:\n{got}");
}

#[test]
fn drivers_matches_boot_drivers_py() {
    let Some(d) = testdata() else { return };
    let json = d.join("journal-boot0.json");
    let got = bootprof(&["drivers", "0", "--json", json.to_str().unwrap(), "--root", "/nonexistent"]);
    let want = std::fs::read_to_string(d.join("boot-drivers-boot0.txt")).unwrap();
    // The journal sections must be identical. The last two sections (remote processors, loaded
    // modules) are live /sys and /proc readings taken on the board when the fixture was made, not
    // journal data; they are covered by the unit test with a synthetic root.
    let cut = |s: &str| s.split("## remote processors (sysfs)").next().unwrap().to_string();
    assert_eq!(cut(&got), cut(&want));
}
