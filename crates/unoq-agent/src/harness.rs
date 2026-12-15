//! Baseline-benchmark harness commands. The Python twin is
//! `benchmarks/stock-baseline/board/py/stock_bench.py`; both write the same CSV/JSON shapes.
//!
//! Per-iteration CSV columns: `impl,env,cond,test,size,trial,iter,ns,status`.
//! Summary lines (JSON, one per run) go to the `--meta` file.

use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use unoq_proto::methods;

use crate::rpc::{CallError, Conn, Handler};

pub type Args = HashMap<String, String>;

fn get<'a>(a: &'a Args, k: &str, default: &'a str) -> &'a str {
    a.get(k).map(String::as_str).unwrap_or(default)
}

fn num(a: &Args, k: &str, default: u64) -> Result<u64, String> {
    match a.get(k) {
        Some(v) => v.parse().map_err(|_| format!("--{k}: not a number: {v}")),
        None => Ok(default),
    }
}

/// CPU time of this process (all threads), from `CLOCK_PROCESS_CPUTIME_ID`.
pub fn cpu_time() -> Duration {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime only writes the timespec we pass.
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) };
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

/// Peak resident set size of THIS process in KiB (`VmHWM` from /proc/self/status).
///
/// Not `getrusage(RUSAGE_SELF).ru_maxrss`: on Linux that value survives `execve`, so a child
/// reports its parent's high-water mark (the orchestrator or `runc`) when that was larger.
pub fn max_rss_kb() -> i64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM:"))
                .and_then(|l| l.split_whitespace().nth(1))
                .and_then(|v| v.parse().ok())
        })
        .unwrap_or(-1)
}

struct Tags {
    imp: String,
    env: String,
    cond: String,
    test: String,
    size: u64,
    trial: u64,
}

impl Tags {
    fn from(a: &Args, test_default: &str, size: u64) -> Result<Tags, String> {
        Ok(Tags {
            imp: get(a, "impl", "rust").into(),
            env: get(a, "env", "host").into(),
            cond: get(a, "cond", "idle").into(),
            test: get(a, "test", test_default).into(),
            size,
            trial: num(a, "trial", 1)?,
        })
    }
    fn json(&self) -> String {
        format!(
            r#""impl":"{}","env":"{}","cond":"{}","test":"{}","size":{},"trial":{}"#,
            self.imp, self.env, self.cond, self.test, self.size, self.trial
        )
    }
}

fn append(path: &str, text: &str) -> Result<(), String> {
    let mut f = OpenOptions::new().create(true).append(true).open(path).map_err(|e| format!("{path}: {e}"))?;
    f.write_all(text.as_bytes()).map_err(|e| format!("{path}: {e}"))
}

fn json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn encode_params(size: u64) -> (u32, Vec<u8>) {
    if size == 0 {
        return (0, Vec::new());
    }
    let mut p = Vec::with_capacity(size as usize + 5);
    // write_bin into a Vec cannot fail.
    let _ = rmp::encode::write_bin(&mut p, &vec![0x5A; size as usize]);
    (1, p)
}

fn result_text(raw: &[u8]) -> String {
    match crate::rpc::decode_value(raw) {
        rmpv::Value::String(s) => s.into_str().unwrap_or_default(),
        rmpv::Value::Binary(b) => format!("<bin {}>", b.len()),
        other => other.to_string(),
    }
}

/// `lat`: sequential calls, one in flight. Aborts after 5 consecutive failures.
pub async fn lat(socket: &Path, a: &Args) -> Result<(), String> {
    let method = get(a, "method", methods::VERSION).to_owned();
    let size = num(a, "size", 0)?;
    let iters = num(a, "iters", 1000)?;
    let warmup = num(a, "warmup", 100)?;
    let timeout = Duration::from_millis(num(a, "timeout-ms", 2000)?);
    let tags = Tags::from(a, &method, size)?;
    let out = get(a, "out", "lat.csv").to_owned();
    let meta = get(a, "meta", "meta.jsonl").to_owned();

    let conn = Conn::connect(socket, None).await.map_err(|e| e.to_string())?;
    let (n_params, params) = encode_params(size);
    let mut req = Vec::new();
    unoq_proto::encode::request_header(&mut req, 1, &method, n_params).map_err(|_| "encode")?;
    req.extend_from_slice(&params);

    let mut first_result = String::new();
    let mut result_bytes = 0usize;
    let mut warm_errors = 0u64;
    for i in 0..warmup {
        match conn.call_raw(&method, n_params, &params, timeout).await {
            Ok(r) => {
                if i == 0 {
                    first_result = result_text(&r.result);
                    result_bytes = r.result.len();
                }
            }
            Err(_) => warm_errors += 1,
        }
    }

    let mut rows = String::with_capacity(iters as usize * 48);
    let (mut ok, mut errors, mut consecutive) = (0u64, 0u64, 0u64);
    let mut last_result = String::new();
    let cpu0 = cpu_time();
    let t0 = Instant::now();
    for i in 0..iters {
        let t = Instant::now();
        let res = conn.call_raw(&method, n_params, &params, timeout).await;
        let ns = t.elapsed().as_nanos();
        let status = match &res {
            Ok(_) => "ok",
            Err(CallError::Timeout) => "timeout",
            Err(_) => "error",
        };
        match res {
            Ok(r) => {
                ok += 1;
                consecutive = 0;
                if i + 1 == iters {
                    last_result = result_text(&r.result);
                }
                if result_bytes == 0 {
                    result_bytes = r.result.len();
                }
            }
            Err(_) => {
                errors += 1;
                consecutive += 1;
            }
        }
        rows.push_str(&format!(
            "{},{},{},{},{},{},{},{},{}\n",
            tags.imp, tags.env, tags.cond, tags.test, tags.size, tags.trial, i, ns, status
        ));
        if consecutive >= 5 {
            break;
        }
    }
    let wall = t0.elapsed();
    let cpu = cpu_time() - cpu0;
    append(&out, &rows)?;
    append(
        &meta,
        &format!(
            "{{\"kind\":\"lat\",{},\"method\":{},\"n\":{},\"ok\":{},\"errors\":{},\"warmup_errors\":{},\"aborted\":{},\"wall_s\":{:.6},\"cpu_s\":{:.6},\"req_frame_bytes\":{},\"result_bytes\":{},\"first_result\":{},\"last_result\":{},\"maxrss_kb\":{}}}\n",
            tags.json(), json_str(&method), ok + errors, ok, errors, warm_errors, consecutive >= 5,
            wall.as_secs_f64(), cpu.as_secs_f64(), req.len(), result_bytes,
            json_str(&first_result), json_str(&last_result), max_rss_kb()
        ),
    )?;
    if consecutive >= 5 {
        return Err(format!("aborted after 5 consecutive failures ({method})"));
    }
    Ok(())
}

/// `tput`: `--calls` calls with `--window` in flight on one connection.
pub async fn tput(socket: &Path, a: &Args) -> Result<(), String> {
    let method = get(a, "method", methods::VERSION).to_owned();
    let size = num(a, "size", 0)?;
    let window = num(a, "window", 32)?.max(1);
    let calls = num(a, "calls", 4000)?;
    let timeout = Duration::from_millis(num(a, "timeout-ms", 5000)?);
    let tags = Tags::from(a, &method, size)?;
    let meta = get(a, "meta", "meta.jsonl").to_owned();

    let conn = Conn::connect(socket, None).await.map_err(|e| e.to_string())?;
    let (n_params, params) = encode_params(size);
    let params = Arc::new(params);
    let errors = Arc::new(AtomicU64::new(0));
    let per = calls.div_ceil(window);
    let cpu0 = cpu_time();
    let t0 = Instant::now();
    let mut tasks = Vec::new();
    for _ in 0..window {
        let (conn, params, method, errors) = (Arc::clone(&conn), Arc::clone(&params), method.clone(), Arc::clone(&errors));
        tasks.push(tokio::spawn(async move {
            for _ in 0..per {
                if conn.call_raw(&method, n_params, &params, timeout).await.is_err() {
                    errors.fetch_add(1, Ordering::Relaxed);
                }
            }
        }));
    }
    for t in tasks {
        t.await.map_err(|e| e.to_string())?;
    }
    let wall = t0.elapsed();
    let cpu = cpu_time() - cpu0;
    let done = per * window;
    append(
        &meta,
        &format!(
            "{{\"kind\":\"tput\",{},\"method\":{},\"window\":{},\"calls\":{},\"errors\":{},\"wall_s\":{:.6},\"cpu_s\":{:.6},\"calls_per_s\":{:.1},\"maxrss_kb\":{}}}\n",
            tags.json(), json_str(&method), window, done, errors.load(Ordering::Relaxed),
            wall.as_secs_f64(), cpu.as_secs_f64(), done as f64 / wall.as_secs_f64(), max_rss_kb()
        ),
    )
}

/// `echo-serve`: registers `--method` and echoes the first parameter until `--secs` pass
/// (or the process is terminated). Prints `ready` once registered.
pub async fn echo_serve(socket: &Path, a: &Args) -> Result<(), String> {
    let method = get(a, "method", "rustino.bench.echo").to_owned();
    let secs = num(a, "secs", 3600)?;
    let served = Arc::new(AtomicU64::new(0));
    let s2 = Arc::clone(&served);
    let handler: Handler = Arc::new(move |_m, params| {
        s2.fetch_add(1, Ordering::Relaxed);
        Ok(params.iter().next().map(<[u8]>::to_vec).unwrap_or_else(|| vec![0xc0]))
    });
    let conn = Conn::connect(socket, Some(handler)).await.map_err(|e| e.to_string())?;
    conn.call(methods::REGISTER, &[method.as_str().into()], Duration::from_secs(2))
        .await
        .map_err(|e| format!("register {method}: {e}"))?;
    println!("ready");
    std::io::stdout().flush().ok();
    // Exit early if stdin closes (the orchestrator went away).
    let stdin_closed = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        let _ = std::io::stdin().lock().read_line(&mut line);
    });
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_secs(secs)) => {}
        _ = stdin_closed => {}
    }
    let _ = conn.call(methods::UNREGISTER, &[method.as_str().into()], Duration::from_secs(2)).await;
    eprintln!("echo-serve: served {} requests", served.load(Ordering::Relaxed));
    Ok(())
}

/// `hold`: connect, one `$/version`, print `ready`, then idle for `--secs` (footprint sampling).
pub async fn hold(socket: &Path, a: &Args) -> Result<(), String> {
    let secs = num(a, "secs", 30)?;
    let conn = Conn::connect(socket, None).await.map_err(|e| e.to_string())?;
    conn.call(methods::VERSION, &[], Duration::from_secs(2)).await.map_err(|e| e.to_string())?;
    println!("ready");
    std::io::stdout().flush().ok();
    tokio::time::sleep(Duration::from_secs(secs)).await;
    drop(conn);
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Edge workload: identical definition to stock_bench.py `compute`.

/// Deterministic synthetic sensor signal (same LCG and formula as the Python twin).
pub fn make_signal(n: usize) -> Vec<f64> {
    let mut x: u64 = 0x2545_F491_4F6C_DD1D;
    (0..n)
        .map(|i| {
            x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            let u = (x >> 11) as f64 * (1.0 / (1u64 << 53) as f64);
            let mut v = 20.0 + 5.0 * (2.0 * std::f64::consts::PI * i as f64 / 500.0).sin() + (u - 0.5) * 2.0;
            if i > 0 && i % 997 == 0 {
                v += 25.0;
            }
            v
        })
        .collect()
}

/// Serialize the batch as MessagePack, deserialize it, then run the rolling filter.
/// Returns (anomalies, checksum, encoded bytes).
pub fn process_batch(seq: u64, values: &[f64]) -> (u64, f64, usize) {
    // Serialize: {"seq": u, "ts0": u, "dt_us": u, "values": [f64...]}
    let mut buf = Vec::with_capacity(values.len() * 9 + 64);
    let _ = rmp::encode::write_map_len(&mut buf, 4);
    let _ = rmp::encode::write_str(&mut buf, "seq");
    let _ = rmp::encode::write_uint(&mut buf, seq);
    let _ = rmp::encode::write_str(&mut buf, "ts0");
    let _ = rmp::encode::write_uint(&mut buf, 1_765_000_000_000_000 + seq * 10_000_000);
    let _ = rmp::encode::write_str(&mut buf, "dt_us");
    let _ = rmp::encode::write_uint(&mut buf, 1000);
    let _ = rmp::encode::write_str(&mut buf, "values");
    let _ = rmp::encode::write_array_len(&mut buf, values.len() as u32);
    for &v in values {
        let _ = rmp::encode::write_f64(&mut buf, v);
    }

    // Deserialize back into a Vec<f64>.
    let mut rd: &[u8] = &buf;
    let mut decoded: Vec<f64> = Vec::new();
    let n_fields = rmp::decode::read_map_len(&mut rd).unwrap_or(0);
    for _ in 0..n_fields {
        let mut key = [0u8; 16];
        let k = rmp::decode::read_str(&mut rd, &mut key).map(str::to_owned).unwrap_or_default();
        if k == "values" {
            let n = rmp::decode::read_array_len(&mut rd).unwrap_or(0) as usize;
            decoded.reserve_exact(n);
            for _ in 0..n {
                decoded.push(rmp::decode::read_f64(&mut rd).unwrap_or(f64::NAN));
            }
        } else {
            let _: u64 = rmp::decode::read_int(&mut rd).unwrap_or(0);
        }
    }

    // Rolling mean/std over 64 samples, 4-sigma anomaly count, EMA(0.1) checksum.
    const W: usize = 64;
    let (mut s, mut ss, mut ema, mut checksum) = (0.0f64, 0.0f64, decoded[0], 0.0f64);
    let mut anomalies = 0u64;
    for i in 0..decoded.len() {
        let x = decoded[i];
        ema += 0.1 * (x - ema);
        s += x;
        ss += x * x;
        if i >= W {
            let old = decoded[i - W];
            s -= old;
            ss -= old * old;
        }
        if i + 1 >= W {
            let mean = s / W as f64;
            let mut var = ss / W as f64 - mean * mean;
            if var < 0.0 {
                var = 0.0;
            }
            let sd = var.sqrt();
            if sd > 0.0 && (x - mean).abs() > 4.0 * sd {
                anomalies += 1;
            }
        }
        checksum += ema;
    }
    (anomalies, checksum, buf.len())
}

pub fn compute(a: &Args) -> Result<(), String> {
    let samples = num(a, "samples", 10_000)? as usize;
    let batches = num(a, "batches", 300)?;
    let tags = Tags::from(a, "compute", samples as u64)?;
    let out = get(a, "out", "compute.csv").to_owned();
    let meta = get(a, "meta", "meta.jsonl").to_owned();
    let signal = make_signal(samples);
    // Warm-up batches are not recorded.
    for seq in 0..10 {
        std::hint::black_box(process_batch(seq, std::hint::black_box(&signal)));
    }
    let mut rows = String::new();
    let (mut anomalies, mut checksum, mut bytes) = (0, 0.0, 0);
    let cpu0 = cpu_time();
    let t0 = Instant::now();
    for seq in 0..batches {
        let t = Instant::now();
        let r = std::hint::black_box(process_batch(seq, std::hint::black_box(&signal)));
        let ns = t.elapsed().as_nanos();
        (anomalies, checksum, bytes) = r;
        rows.push_str(&format!("{},{},{},{},{},{},{},{},ok\n", tags.imp, tags.env, tags.cond, tags.test, tags.size, tags.trial, seq, ns));
    }
    let wall = t0.elapsed();
    let cpu = cpu_time() - cpu0;
    append(&out, &rows)?;
    append(
        &meta,
        &format!(
            "{{\"kind\":\"compute\",{},\"batches\":{},\"anomalies\":{},\"checksum\":{:.9},\"msgpack_bytes\":{},\"wall_s\":{:.6},\"cpu_s\":{:.6},\"maxrss_kb\":{}}}\n",
            tags.json(), batches, anomalies, checksum, bytes, wall.as_secs_f64(), cpu.as_secs_f64(), max_rss_kb()
        ),
    )
}

// ---------------------------------------------------------------------------------------------
// Load generator and process launcher (host side).

fn max_temp_mc() -> i64 {
    let mut max = 0;
    if let Ok(dir) = std::fs::read_dir("/sys/class/thermal") {
        for e in dir.flatten() {
            if e.file_name().to_string_lossy().starts_with("thermal_zone")
                && let Ok(s) = std::fs::read_to_string(e.path().join("temp"))
                && let Ok(t) = s.trim().parse::<i64>()
            {
                max = max.max(t);
            }
        }
    }
    max
}

/// `burn`: CPU + memory-bandwidth load on `--threads` threads for at most `--secs`, stopping early
/// if any thermal zone exceeds `--max-temp-mc` (default 80 000 = 80 °C; passive trip is 90 °C).
pub fn burn(a: &Args) -> Result<(), String> {
    let threads = num(a, "threads", 4)? as usize;
    let secs = num(a, "secs", 120)?;
    let limit = num(a, "max-temp-mc", 80_000)? as i64;
    let stop = Arc::new(AtomicBool::new(false));
    let deadline = Instant::now() + Duration::from_secs(secs);
    let mut handles = Vec::new();
    for t in 0..threads {
        let stop = Arc::clone(&stop);
        handles.push(std::thread::spawn(move || {
            // 4 MiB per thread: larger than the shared L2, so it also loads the memory bus,
            // like an inference or vision kernel would.
            let mut buf = vec![1.0f64 + t as f64; 512 * 1024];
            let mut acc = 0.0f64;
            while !stop.load(Ordering::Relaxed) {
                for v in buf.iter_mut() {
                    *v = (*v * 1.000_001 + 0.5).sqrt() + 1.0;
                    acc += *v;
                }
            }
            std::hint::black_box(acc);
        }));
    }
    let mut peak = max_temp_mc();
    let mut reason = "deadline";
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(500));
        let t = max_temp_mc();
        peak = peak.max(t);
        if t >= limit {
            reason = "thermal-limit";
            break;
        }
    }
    stop.store(true, Ordering::Relaxed);
    for h in handles {
        let _ = h.join();
    }
    println!("{{\"kind\":\"burn\",\"threads\":{threads},\"stopped_by\":\"{reason}\",\"peak_temp_mc\":{peak}}}");
    Ok(())
}

/// `launch`: run `cmd...` `--reps` times; record wall time from spawn to exit (cold start).
pub fn launch(a: &Args, cmd: &[String]) -> Result<(), String> {
    let reps = num(a, "reps", 20)?;
    let tags = Tags::from(a, "coldstart", 0)?;
    let out = get(a, "out", "coldstart.csv").to_owned();
    let (prog, rest) = cmd.split_first().ok_or("launch needs a command after --")?;
    let mut rows = String::new();
    for i in 0..reps {
        let t = Instant::now();
        let output = std::process::Command::new(prog)
            .args(rest)
            .stdin(std::process::Stdio::null())
            .output()
            .map_err(|e| format!("{prog}: {e}"))?;
        let ns = t.elapsed().as_nanos();
        let status = if output.status.success() { "ok" } else { "error" };
        rows.push_str(&format!("{},{},{},{},{},{},{},{},{}\n", tags.imp, tags.env, tags.cond, tags.test, tags.size, tags.trial, i, ns, status));
        if !output.status.success() && i == 0 {
            eprintln!("launch: first run failed: {}", String::from_utf8_lossy(&output.stderr));
        }
    }
    append(&out, &rows)
}
