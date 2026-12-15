//! The arduino-router command line (cobra + pflag in main.go): same flag names, shorthands, defaults
//! and help text, the `ARDUINO_ROUTER_SOCKET` fallback when `--unix-port` is not given, and the
//! `version` / `help` subcommands. pflag syntax: `--name value`, `--name=value`, `-n value`,
//! `-n=value`, `-nvalue`, bool `-v`/`--verbose[=true|false]`, `--` ends the flags.

use crate::server::Config;

pub const HELP: &str = "Arduino router for msgpack RPC service protocol

Usage:
  arduino-router [flags]
  arduino-router [command]

Available Commands:
  completion  Generate the autocompletion script for the specified shell
  help        Help about any command
  version

Flags:
      --after-ready string    Execute a command after the router is ready)
  -h, --help                  help for arduino-router
  -l, --listen-port string    Listening port for RPC services
  -m, --monitor-port string   Listening port for MCU monitor proxy (default \"127.0.0.1:7500\")
  -b, --serial-baudrate int   Serial port baud rate (default 115200)
  -p, --serial-port string    Serial port address
  -u, --unix-port string      Listening port for RPC services (default \"/var/run/arduino-router.sock\")
  -v, --verbose               Enable verbose logging

Use \"arduino-router [command] --help\" for more information about a command.
";

#[derive(Debug, PartialEq, Eq)]
pub enum Cmd {
    Run { cfg: Config, verbose: bool },
    Version,
    Help,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Str,
    Int,
    Bool,
}

const FLAGS: &[(&str, Option<char>, Kind)] = &[
    ("after-ready", None, Kind::Str),
    ("help", Some('h'), Kind::Bool),
    ("listen-port", Some('l'), Kind::Str),
    ("monitor-port", Some('m'), Kind::Str),
    ("serial-baudrate", Some('b'), Kind::Int),
    ("serial-port", Some('p'), Kind::Str),
    ("unix-port", Some('u'), Kind::Str),
    ("verbose", Some('v'), Kind::Bool),
];

/// strconv.ParseInt(s, 0, 64): optional sign, 0x/0o/0b prefixes, a leading 0 means octal,
/// underscores allowed after a prefix.
fn parse_int(s: &str) -> Option<i64> {
    let (neg, body) = match s.strip_prefix('-') {
        Some(b) => (true, b),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let (radix, digits) = if let Some(d) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
        (16, d)
    } else if let Some(d) = body.strip_prefix("0o").or_else(|| body.strip_prefix("0O")) {
        (8, d)
    } else if let Some(d) = body.strip_prefix("0b").or_else(|| body.strip_prefix("0B")) {
        (2, d)
    } else if body.len() > 1 && body.starts_with('0') {
        (8, &body[1..])
    } else {
        (10, body)
    };
    let digits: String = if radix == 10 { digits.to_string() } else { digits.replace('_', "") };
    if digits.is_empty() {
        return None;
    }
    let v = i64::from_str_radix(&digits, radix).ok()?;
    Some(if neg { -v } else { v })
}

fn parse_bool(s: &str) -> Option<bool> {
    match s {
        "1" | "t" | "T" | "true" | "TRUE" | "True" => Some(true),
        "0" | "f" | "F" | "false" | "FALSE" | "False" => Some(false),
        _ => None,
    }
}

fn flag_label(name: &str) -> String {
    match FLAGS.iter().find(|f| f.0 == name).and_then(|f| f.1) {
        Some(c) => format!("-{c}, --{name}"),
        None => format!("--{name}"),
    }
}

/// Parse `args` (without the program name). `env_socket` is `ARDUINO_ROUTER_SOCKET`.
pub fn parse(args: &[String], env_socket: Option<&str>) -> Result<Cmd, String> {
    let mut cfg = Config::default();
    let mut verbose = false;
    let mut help = false;
    let mut unix_set = false;
    let mut positional: Vec<String> = Vec::new();

    let mut set = |name: &str, value: Option<String>, next: &mut dyn FnMut() -> Option<String>| -> Result<(), String> {
        let kind = FLAGS.iter().find(|f| f.0 == name).map(|f| f.2).ok_or_else(|| format!("unknown flag: --{name}"))?;
        let value = match (kind, value) {
            (Kind::Bool, None) => "true".to_string(),
            (_, Some(v)) => v,
            (_, None) => next().ok_or_else(|| format!("flag needs an argument: {}", flag_label(name)))?,
        };
        let bad = |v: &str, why: &str| format!("invalid argument \"{v}\" for \"{}\" flag: {why}", flag_label(name));
        match name {
            "after-ready" => cfg.after_ready = value,
            "listen-port" => cfg.listen_tcp = value,
            "monitor-port" => cfg.monitor = value,
            "serial-port" => cfg.serial_port = value,
            "unix-port" => {
                cfg.listen_unix = value;
                unix_set = true;
            }
            "serial-baudrate" => {
                cfg.baud = parse_int(&value)
                    .ok_or_else(|| bad(&value, &format!("strconv.ParseInt: parsing \"{value}\": invalid syntax")))?
            }
            "verbose" => verbose = parse_bool(&value).ok_or_else(|| bad(&value, &format!("strconv.ParseBool: parsing \"{value}\": invalid syntax")))?,
            "help" => help = parse_bool(&value).ok_or_else(|| bad(&value, &format!("strconv.ParseBool: parsing \"{value}\": invalid syntax")))?,
            _ => unreachable!(),
        }
        Ok(())
    };

    let mut i = 0;
    let mut only_args = false;
    while i < args.len() {
        let a = args[i].clone();
        i += 1;
        let mut next = || {
            let v = args.get(i).cloned();
            if v.is_some() {
                i += 1;
            }
            v
        };
        if only_args || a == "-" || !a.starts_with('-') {
            positional.push(a);
            continue;
        }
        if a == "--" {
            only_args = true;
            continue;
        }
        if let Some(long) = a.strip_prefix("--") {
            let (name, value) = match long.split_once('=') {
                Some((n, v)) => (n.to_string(), Some(v.to_string())),
                None => (long.to_string(), None),
            };
            set(&name, value, &mut next)?;
            continue;
        }
        // shorthand cluster
        let cluster: Vec<char> = a[1..].chars().collect();
        let mut j = 0;
        while j < cluster.len() {
            let c = cluster[j];
            let Some(flag) = FLAGS.iter().find(|f| f.1 == Some(c)) else {
                return Err(format!("unknown shorthand flag: '{c}' in {a}"));
            };
            let rest: String = cluster[j + 1..].iter().collect();
            if flag.2 == Kind::Bool {
                if let Some(v) = rest.strip_prefix('=') {
                    set(flag.0, Some(v.to_string()), &mut next)?;
                    break;
                }
                set(flag.0, None, &mut next)?;
                j += 1;
                continue;
            }
            let value = if let Some(v) = rest.strip_prefix('=') {
                Some(v.to_string())
            } else if !rest.is_empty() {
                Some(rest)
            } else {
                None
            };
            set(flag.0, value, &mut next)?;
            break;
        }
    }

    if !unix_set {
        if let Some(env) = env_socket.filter(|s| !s.is_empty()) {
            cfg.listen_unix = env.to_string();
        }
    }
    match positional.first().map(String::as_str) {
        None if help => Ok(Cmd::Help),
        None => Ok(Cmd::Run { cfg, verbose }),
        Some("version") => Ok(if help { Cmd::Help } else { Cmd::Version }),
        Some("help") => Ok(Cmd::Help),
        Some("completion") => Err("completion scripts are not provided by rrouter".into()),
        Some(other) => Err(format!("unknown command \"{other}\" for \"arduino-router\"")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn the_systemd_command_line() {
        let a = args(&[
            "--unix-port",
            "/var/run/arduino-router.sock",
            "--serial-port",
            "/dev/ttyHS1",
            "--serial-baudrate",
            "115200",
            "--after-ready",
            "/usr/bin/gpioset -c /dev/gpiochip1 -t0 70=1",
        ]);
        let Cmd::Run { cfg, verbose } = parse(&a, None).unwrap() else { panic!() };
        assert!(!verbose);
        assert_eq!(cfg.listen_unix, "/var/run/arduino-router.sock");
        assert_eq!(cfg.serial_port, "/dev/ttyHS1");
        assert_eq!(cfg.baud, 115_200);
        assert_eq!(cfg.after_ready, "/usr/bin/gpioset -c /dev/gpiochip1 -t0 70=1");
        assert_eq!(cfg.monitor, "127.0.0.1:7500");
        assert_eq!(cfg.listen_tcp, "");
    }

    #[test]
    fn pflag_forms() {
        let Cmd::Run { cfg, verbose } = parse(&args(&["-vp/dev/x", "-b=0x1C200", "-u", "/tmp/s", "-l=:9000", "--monitor-port=0.0.0.0:1"]), None).unwrap()
        else {
            panic!()
        };
        assert!(verbose);
        assert_eq!((cfg.serial_port.as_str(), cfg.baud, cfg.listen_unix.as_str()), ("/dev/x", 115_200, "/tmp/s"));
        assert_eq!((cfg.listen_tcp.as_str(), cfg.monitor.as_str()), (":9000", "0.0.0.0:1"));
        assert_eq!(parse(&args(&["--verbose=false"]), None).unwrap(), Cmd::Run { cfg: Config::default(), verbose: false });
    }

    #[test]
    fn env_socket_only_without_the_flag() {
        let Cmd::Run { cfg, .. } = parse(&[], Some("/tmp/env.sock")).unwrap() else { panic!() };
        assert_eq!(cfg.listen_unix, "/tmp/env.sock");
        let Cmd::Run { cfg, .. } = parse(&args(&["-u", "/tmp/flag.sock"]), Some("/tmp/env.sock")).unwrap() else { panic!() };
        assert_eq!(cfg.listen_unix, "/tmp/flag.sock");
        let Cmd::Run { cfg, .. } = parse(&[], Some("")).unwrap() else { panic!() };
        assert_eq!(cfg.listen_unix, "/var/run/arduino-router.sock");
    }

    #[test]
    fn errors_and_subcommands() {
        assert_eq!(parse(&args(&["version"]), None).unwrap(), Cmd::Version);
        assert_eq!(parse(&args(&["--help"]), None).unwrap(), Cmd::Help);
        assert_eq!(parse(&args(&["help"]), None).unwrap(), Cmd::Help);
        assert!(parse(&args(&["--nope"]), None).unwrap_err().contains("unknown flag: --nope"));
        assert!(parse(&args(&["-x"]), None).unwrap_err().contains("unknown shorthand flag: 'x'"));
        assert!(parse(&args(&["-b", "fast"]), None).unwrap_err().contains("invalid argument \"fast\""));
        assert!(parse(&args(&["--serial-port"]), None).unwrap_err().contains("flag needs an argument"));
        assert!(parse(&args(&["serve"]), None).unwrap_err().contains("unknown command \"serve\""));
    }

    #[test]
    fn go_int_syntax() {
        assert_eq!(parse_int("115200"), Some(115_200));
        assert_eq!(parse_int("0x1c200"), Some(115_200));
        assert_eq!(parse_int("0o341000"), Some(115_200));
        assert_eq!(parse_int("0341000"), Some(115_200));
        assert_eq!(parse_int("-5"), Some(-5));
        assert_eq!(parse_int("0"), Some(0));
        assert_eq!(parse_int("1e5"), None);
    }
}
