//! wifictl: Wi-Fi capabilities and state straight from the kernel (nl80211), for boards without
//! `iw`. Replaces system/wifi-caps.py.
//!
//!   wifictl caps                  modes, combinations, antennas, channels with flags, regulatory domain
//!   wifictl set-country XX        user regulatory hint (like `iw reg set XX`); runtime only (root)
//!   wifictl scan IFACE [--dump]   trigger a scan and list BSSes by signal + channel use (root);
//!                                 --dump only prints what the kernel already holds
//!   wifictl iface IFACE           type, channel, width, tx power
//!   wifictl stations IFACE        connected stations (AP mode)

mod format;

use std::process::ExitCode;

const USAGE: &str = "usage: wifictl caps
       wifictl set-country XX
       wifictl scan IFACE [--dump]
       wifictl iface IFACE
       wifictl stations IFACE";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    match run(&args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("wifictl: {}", describe(&e, &args));
            ExitCode::FAILURE
        }
    }
}

fn describe(e: &std::io::Error, args: &[&str]) -> String {
    match e.raw_os_error() {
        Some(1) | Some(13) => format!(
            "needs root (CAP_NET_ADMIN): sudo wifictl {}",
            args.join(" ")
        ),
        Some(19) => "no such device (is the interface name right?)".into(),
        Some(16) => "device busy (a scan or connection is in progress); try again".into(),
        Some(100) => "network is down: bring the interface up first".into(),
        _ => e.to_string(),
    }
}

#[cfg(not(target_os = "linux"))]
fn run(args: &[&str]) -> std::io::Result<ExitCode> {
    if args.is_empty() {
        eprintln!("{USAGE}");
        return Ok(ExitCode::from(2));
    }
    eprintln!("wifictl talks to the Linux kernel (nl80211); this build is for tests only");
    Ok(ExitCode::FAILURE)
}

#[cfg(target_os = "linux")]
fn run(args: &[&str]) -> std::io::Result<ExitCode> {
    use nl80211::{Nl80211, rtnl};
    use std::time::{Duration, Instant};

    match args {
        ["caps"] => {
            let mut nl = Nl80211::open()?;
            let wiphys = nl.wiphys()?;
            let regs = nl.regdomains()?;
            print!("{}", format::caps(&wiphys, &regs));
        }
        ["set-country", cc] => {
            let cc = cc.to_ascii_uppercase();
            let mut nl = Nl80211::open()?;
            nl.set_country(&cc)?;
            let t0 = Instant::now();
            if nl.wait_country(&cc, Duration::from_secs(3))? {
                println!(
                    "country {cc} in effect after {} ms (runtime only; back to the default at the next boot)",
                    t0.elapsed().as_millis()
                );
            } else {
                let now = nl.global_country()?.unwrap_or_else(|| "?".into());
                println!("requested {cc}; the kernel still reports {now} after 3 s");
                return Ok(ExitCode::FAILURE);
            }
        }
        ["scan", iface] | ["scan", iface, "--dump"] => {
            let idx = rtnl::ifindex(iface)?;
            let mut nl = Nl80211::open()?;
            let (bss, head) = if args.len() == 3 {
                (nl.scan_results(idx)?, "cached scan results".to_string())
            } else {
                let t0 = Instant::now();
                let (end, bss) = nl.scan(idx, &[], Duration::from_secs(10))?;
                (
                    bss,
                    format!("scan {end:?} in {} ms", t0.elapsed().as_millis()),
                )
            };
            print!("{}", format::scan(&head, &bss));
        }
        ["iface", iface] => {
            let idx = rtnl::ifindex(iface)?;
            let mut nl = Nl80211::open()?;
            println!("{}", format::iface(&nl.interface(idx)?));
        }
        ["stations", iface] => {
            let idx = rtnl::ifindex(iface)?;
            let mut nl = Nl80211::open()?;
            print!("{}", format::stations(&nl.stations(idx)?));
        }
        _ => {
            eprintln!("{USAGE}");
            return Ok(ExitCode::from(2));
        }
    }
    Ok(ExitCode::SUCCESS)
}
