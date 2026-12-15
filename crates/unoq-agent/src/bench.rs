//! Round-trip latency and throughput against `arduino-router`.
//!
//! Two paths are measured, both entirely on the Linux side (the MCU is not involved):
//!
//! 1. `$/version`: answered by the router itself (client -> router -> client).
//! 2. Echo through the router: a second connection registers a temporary method and echoes its
//!    first parameter (client -> router -> provider -> router -> client). This is the same routing
//!    path a call to an MCU method takes, minus the UART hop. The route is unregistered at the end
//!    and the router also drops it when the connection closes.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use unoq_proto::methods;

use crate::rpc::{CallError, Conn, Handler};

#[derive(Clone, Debug)]
pub struct BenchConfig {
    pub warmup: usize,
    pub iters: usize,
    pub window: usize,
    pub sizes: Vec<usize>,
    pub timeout: Duration,
    pub echo_method: String,
}

impl Default for BenchConfig {
    fn default() -> Self {
        Self {
            warmup: 200,
            iters: 5000,
            window: 32,
            sizes: vec![16, 256, 1024, 4096, 16384, 65536],
            timeout: Duration::from_secs(2),
            echo_method: "rustino.bench.echo".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Stats {
    pub n: usize,
    pub min: Duration,
    pub p50: Duration,
    pub p90: Duration,
    pub p99: Duration,
    pub max: Duration,
    pub mean: Duration,
}

impl Stats {
    fn from(mut v: Vec<Duration>) -> Stats {
        v.sort_unstable();
        let n = v.len().max(1);
        let pick = |q: f64| v[((n as f64 * q).ceil() as usize).saturating_sub(1).min(v.len() - 1)];
        let sum: Duration = v.iter().sum();
        Stats {
            n: v.len(),
            min: v[0],
            p50: pick(0.50),
            p90: pick(0.90),
            p99: pick(0.99),
            max: v[v.len() - 1],
            mean: sum / n as u32,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Throughput {
    pub calls: usize,
    pub window: usize,
    pub elapsed: Duration,
}

impl Throughput {
    pub fn calls_per_sec(&self) -> f64 {
        self.calls as f64 / self.elapsed.as_secs_f64()
    }
}

#[derive(Clone, Debug)]
pub struct EchoResult {
    pub size: usize,
    pub latency: Option<Stats>,
    pub throughput: Option<Throughput>,
    pub mismatches: usize,
    pub error: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Report {
    pub router_version: String,
    pub connect: Duration,
    pub version_latency: Stats,
    pub version_throughput: Throughput,
    pub echo_registered: Result<(), String>,
    pub echo: Vec<EchoResult>,
}

async fn latency(conn: &Conn, method: &str, n_params: u32, params: &[u8], iters: usize, timeout: Duration, expect: Option<&[u8]>) -> Result<(Stats, usize), CallError> {
    let mut samples = Vec::with_capacity(iters);
    let mut mismatches = 0;
    for _ in 0..iters {
        let t = Instant::now();
        let reply = conn.call_raw(method, n_params, params, timeout).await?;
        samples.push(t.elapsed());
        if let Some(e) = expect
            && reply.result != e
        {
            mismatches += 1;
        }
    }
    Ok((Stats::from(samples), mismatches))
}

async fn throughput(conn: &Arc<Conn>, method: &str, n_params: u32, params: &Arc<Vec<u8>>, total: usize, window: usize, timeout: Duration) -> Result<Throughput, CallError> {
    let window = window.max(1);
    let per_task = total.div_ceil(window);
    let t = Instant::now();
    let mut tasks = Vec::with_capacity(window);
    for _ in 0..window {
        let (conn, params, method) = (Arc::clone(conn), Arc::clone(params), method.to_owned());
        tasks.push(tokio::spawn(async move {
            for _ in 0..per_task {
                conn.call_raw(&method, n_params, &params, timeout).await?;
            }
            Ok::<(), CallError>(())
        }));
    }
    for task in tasks {
        task.await.map_err(|e| CallError::Io(std::io::Error::other(e.to_string())))??;
    }
    Ok(Throughput { calls: per_task * window, window, elapsed: t.elapsed() })
}

pub async fn run(socket: &Path, cfg: &BenchConfig) -> Result<Report, CallError> {
    let t = Instant::now();
    let conn = Conn::connect(socket, None).await?;
    let connect = t.elapsed();

    let router_version = match conn.call(methods::VERSION, &[], cfg.timeout).await? {
        rmpv::Value::String(s) => s.into_str().unwrap_or_default(),
        other => other.to_string(),
    };

    for _ in 0..cfg.warmup {
        conn.call_raw(methods::VERSION, 0, &[], cfg.timeout).await?;
    }
    let (version_latency, _) = latency(&conn, methods::VERSION, 0, &[], cfg.iters, cfg.timeout, None).await?;
    let empty = Arc::new(Vec::new());
    let version_throughput = throughput(&conn, methods::VERSION, 0, &empty, cfg.iters * 4, cfg.window, cfg.timeout).await?;

    // Echo provider on a second connection.
    let handler: Handler = Arc::new(|_method, params| {
        Ok(params.iter().next().map(<[u8]>::to_vec).unwrap_or_else(|| vec![0xc0]))
    });
    let provider = Conn::connect(socket, Some(handler)).await?;
    let echo_registered = provider
        .call(methods::REGISTER, &[cfg.echo_method.as_str().into()], cfg.timeout)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string());

    let mut echo = Vec::new();
    if echo_registered.is_ok() {
        for &size in &cfg.sizes {
            let mut param = Vec::with_capacity(size + 5);
            rmp::encode::write_bin(&mut param, &vec![0x5A; size]).map_err(|_| CallError::Encode)?;
            let iters = (cfg.iters / 5).max(100);
            let mut r = EchoResult { size, latency: None, throughput: None, mismatches: 0, error: None };
            match latency(&conn, &cfg.echo_method, 1, &param, iters, cfg.timeout, Some(&param)).await {
                Ok((stats, mismatches)) => {
                    r.latency = Some(stats);
                    r.mismatches = mismatches;
                    let param = Arc::new(param);
                    match throughput(&conn, &cfg.echo_method, 1, &param, iters * 2, cfg.window, cfg.timeout).await {
                        Ok(tp) => r.throughput = Some(tp),
                        Err(e) => r.error = Some(e.to_string()),
                    }
                }
                Err(e) => r.error = Some(e.to_string()),
            }
            echo.push(r);
        }
        let _ = provider.call(methods::UNREGISTER, &[cfg.echo_method.as_str().into()], cfg.timeout).await;
    }

    Ok(Report { router_version, connect, version_latency, version_throughput, echo_registered, echo })
}

fn us(d: Duration) -> String {
    format!("{:.1}", d.as_secs_f64() * 1e6)
}

pub fn print(report: &Report) {
    println!("router version     : {}", report.router_version);
    println!("socket connect     : {} us", us(report.connect));
    println!();
    println!("{:<22} {:>7} {:>8} {:>8} {:>8} {:>8} {:>9} {:>8} {:>12} {:>10}",
        "path", "n", "min us", "p50 us", "p90 us", "p99 us", "max us", "mean us", "calls/s", "MB/s each");
    let row = |name: &str, s: &Stats, tp: Option<&Throughput>, size: usize| {
        let (cps, mbs) = match tp {
            Some(tp) => (format!("{:.0}", tp.calls_per_sec()), format!("{:.2}", tp.calls_per_sec() * size as f64 / 1e6)),
            None => ("-".into(), "-".into()),
        };
        println!("{:<22} {:>7} {:>8} {:>8} {:>8} {:>8} {:>9} {:>8} {:>12} {:>10}",
            name, s.n, us(s.min), us(s.p50), us(s.p90), us(s.p99), us(s.max), us(s.mean), cps, mbs);
    };
    row("$/version", &report.version_latency, Some(&report.version_throughput), 0);
    match &report.echo_registered {
        Err(e) => println!("echo provider      : registration failed: {e}"),
        Ok(()) => {
            for r in &report.echo {
                let name = format!("echo {} B", r.size);
                match &r.latency {
                    Some(s) => row(&name, s, r.throughput.as_ref(), r.size),
                    None => println!("{name:<22} error: {}", r.error.as_deref().unwrap_or("?")),
                }
                if r.mismatches > 0 {
                    println!("{:<22} WARNING: {} echoed payloads differed", "", r.mismatches);
                }
                if let (Some(_), Some(e)) = (&r.latency, &r.error) {
                    println!("{:<22} throughput error: {e}", "");
                }
            }
        }
    }
    println!();
    println!("throughput: {} calls in flight (window) on one connection", report.version_throughput.window);
}
