//! rrouter: drop-in replacement for `arduino-router` (same flags; see `rrouter --help`).

use std::process::ExitCode;

use rrouter::cli::{self, Cmd};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let env_socket = std::env::var("ARDUINO_ROUTER_SOCKET").ok();
    let cmd = match cli::parse(&args, env_socket.as_deref()) {
        Ok(c) => c,
        Err(e) => {
            // cobra: "Error: ..." then the usage, exit status 1
            eprintln!("Error: {e}");
            eprint!("{}", cli::HELP.split_once("\n\n").map_or(cli::HELP, |(_, rest)| rest));
            return ExitCode::FAILURE;
        }
    };
    let (cfg, verbose) = match cmd {
        Cmd::Help => {
            print!("{}", cli::HELP);
            return ExitCode::SUCCESS;
        }
        Cmd::Version => {
            println!("{}", rrouter::VERSION_LINE);
            return ExitCode::SUCCESS;
        }
        Cmd::Run { cfg, verbose } => (cfg, verbose),
    };
    rrouter::log::set_verbose(verbose);
    let rt = match tokio::runtime::Builder::new_current_thread().enable_all().build() {
        Ok(rt) => rt,
        Err(e) => {
            rrouter::error!("Failed to start router", "err" => e);
            return ExitCode::FAILURE;
        }
    };
    let local = tokio::task::LocalSet::new();
    match local.block_on(&rt, rrouter::server::run(cfg)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            rrouter::error!("Failed to start router", "err" => e);
            ExitCode::FAILURE
        }
    }
}
