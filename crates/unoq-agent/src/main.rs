use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use unoq_agent::bench::{self, BenchConfig};
use unoq_agent::harness;
use unoq_agent::rpc::Conn;
use unoq_agent::DEFAULT_SOCKET;
use unoq_proto::methods;

const USAGE: &str = "\
unoq-agent: Rust client for the UNO Q arduino-router

USAGE:
  unoq-agent [--socket PATH] version
  unoq-agent [--socket PATH] bench [--iters N] [--window N] [--sizes 16,256,...] [--timeout-ms N]

Baseline harness (see benchmarks/stock-baseline/README.md):
  lat        --method M [--size B] --iters N --warmup N --out CSV --meta JSONL [tags]
  tput       --method M [--size B] --window N --calls N --meta JSONL [tags]
  echo-serve --method NAME [--secs N]
  hold       [--secs N] [--token T]
  compute    [--samples N] [--batches N] --out CSV --meta JSONL [tags]
  burn       [--threads N] [--secs N] [--max-temp-mc N]
  launch     --reps N --out CSV [tags] -- CMD ARGS...
  tags: --impl --env --cond --test --trial

The socket defaults to $ARDUINO_ROUTER_SOCKET, then /var/run/arduino-router.sock.";

/// A command line: the command, its `--key value` flags, and what follows `--`.
type Parsed = (String, HashMap<String, String>, Vec<String>);

/// Parses `CMD --key value ... [-- rest...]`.
fn parse() -> Result<Parsed, String> {
    let mut args = std::env::args().skip(1);
    let mut flags = HashMap::new();
    let mut command = None;
    let mut rest = Vec::new();
    while let Some(a) = args.next() {
        if a == "--" {
            rest.extend(args.by_ref());
            break;
        }
        if a == "-h" || a == "--help" {
            return Err(String::new());
        }
        if let Some(key) = a.strip_prefix("--") {
            let v = args.next().ok_or(format!("--{key} needs a value"))?;
            flags.insert(key.to_owned(), v);
        } else if command.is_none() {
            command = Some(a);
        } else {
            return Err(format!("unexpected argument: {a}"));
        }
    }
    Ok((command.ok_or("no command given")?, flags, rest))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> ExitCode {
    let (command, flags, rest) = match parse() {
        Ok(p) => p,
        Err(msg) => {
            if !msg.is_empty() {
                eprintln!("error: {msg}\n");
            }
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    let socket: PathBuf = flags
        .get("socket")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("ARDUINO_ROUTER_SOCKET").map(PathBuf::from))
        .unwrap_or_else(|| DEFAULT_SOCKET.into());

    let result: Result<(), String> = async {
        match command.as_str() {
            "version" => {
                let conn = Conn::connect(&socket, None).await.map_err(|e| e.to_string())?;
                let v = conn.call(methods::VERSION, &[], Duration::from_secs(2)).await.map_err(|e| e.to_string())?;
                println!("{v}");
                Ok(())
            }
            "bench" => {
                let mut cfg = BenchConfig::default();
                let n = |k: &str| flags.get(k).map(|v| v.parse::<usize>().map_err(|_| format!("--{k}: not a number")));
                if let Some(v) = n("iters") { cfg.iters = v?.max(1); }
                if let Some(v) = n("window") { cfg.window = v?.max(1); }
                if let Some(v) = n("timeout-ms") { cfg.timeout = Duration::from_millis(v? as u64); }
                if let Some(s) = flags.get("sizes") {
                    cfg.sizes = s.split(',').map(|x| x.trim().parse().map_err(|_| format!("bad size {x}"))).collect::<Result<_, _>>()?;
                }
                let report = bench::run(&socket, &cfg).await.map_err(|e| e.to_string())?;
                bench::print(&report);
                Ok(())
            }
            "lat" => harness::lat(&socket, &flags).await,
            "tput" => harness::tput(&socket, &flags).await,
            "echo-serve" => harness::echo_serve(&socket, &flags).await,
            "hold" => harness::hold(&socket, &flags).await,
            "compute" => harness::compute(&flags),
            "burn" => harness::burn(&flags),
            "launch" => harness::launch(&flags, &rest),
            other => Err(format!("unknown command: {other}\n\n{USAGE}")),
        }
    }
    .await;

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("unoq-agent {command}: {e} (socket {})", socket.display());
            ExitCode::FAILURE
        }
    }
}
