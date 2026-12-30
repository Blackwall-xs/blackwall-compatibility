//! `bwcompat benchmark`: runs benchmark rounds in child processes and exports
//! JSON and CSV with provenance (compat issue #7).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use bwcompat_gpu::bench::{self, Provenance, RoundMetrics, RunRecord, RuntimeOutput};

pub struct Options {
    pub game: Option<PathBuf>,
    pub warmup: u32,
    pub measure: u32,
    pub rounds: u32,
    pub out: PathBuf,
    pub keep_frame_limit: bool,
    pub stress: String,
    pub variants: Vec<String>,
    pub envs: Vec<String>,
    pub title_args: Vec<String>,
    pub visual_quality: Option<f64>,
    pub upscaler: Option<String>,
    pub frame_generation: Option<String>,
    pub resolution: Option<String>,
}

fn resolve_game(game: Option<&Path>) -> Result<PathBuf> {
    match game {
        Some(p) if p.is_file() => Ok(p.to_path_buf()),
        Some(p) => Ok(p.join("game_scarlett_master.exe")),
        None => {
            let cfg = bwcompat_core::Config::load()?;
            let dir = cfg.game_dir.context("no --game given and BWCOMPAT_GAME_DIR is not set")?;
            Ok(dir.join("game_scarlett_master.exe"))
        }
    }
}

/// A named set of extra environment values, e.g. `fast:BWCOMPAT_FRAME_CAP=off`.
fn parse_variants(variants: &[String]) -> Vec<(String, BTreeMap<String, String>)> {
    let mut out = Vec::new();
    for (i, raw) in variants.iter().enumerate() {
        let (label, pairs) = match raw.split_once(':') {
            Some((l, p)) => (l.trim(), p),
            None => (raw.trim(), ""),
        };
        let label = if label.is_empty() { format!("variant{}", i + 1) } else { label.to_owned() };
        let mut env = BTreeMap::new();
        for pair in pairs.split(',') {
            let pair = pair.trim();
            if pair.is_empty() {
                continue;
            }
            if let Some((k, v)) = pair.split_once('=') {
                env.insert(k.trim().to_owned(), v.trim().to_owned());
            }
        }
        out.push((label, env));
    }
    if out.is_empty() {
        out.push(("default".to_owned(), BTreeMap::new()));
    }
    out
}

fn git_commit() -> String {
    let mut cmd = Command::new("git");
    cmd.args(["rev-parse", "--short", "HEAD"]).stderr(Stdio::null());
    for dir in [std::env::current_dir().ok(), std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf))] {
        if let Some(dir) = dir {
            if let Ok(out) = cmd.current_dir(dir).output() {
                if out.status.success() {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                    if !s.is_empty() && s.len() <= 40 && s.chars().all(|c| c.is_ascii_hexdigit()) {
                        return s;
                    }
                }
            }
        }
    }
    option_env!("BWCOMPAT_GIT_COMMIT").unwrap_or("unknown").to_owned()
}

fn gpu_info() -> (String, String) {
    let script = "Get-CimInstance Win32_VideoController | Select-Object -First 1 Name,DriverVersion | ForEach-Object { \"$($_.Name)|$($_.DriverVersion)\" }";
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .stderr(Stdio::null())
        .output();
    if let Ok(out) = out {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
            if let Some((name, driver)) = line.split_once('|') {
                if !name.trim().is_empty() {
                    return (name.trim().to_owned(), driver.trim().to_owned());
                }
            }
        }
    }
    ("unknown".to_owned(), "unknown".to_owned())
}

fn write_child_log(path: &Path, text: &str) {
    let _ = std::fs::write(path, text);
}

fn run_round(
    exe_path: &Path,
    game: &Path,
    opts: &Options,
    label: &str,
    round: u32,
    variant_env: &BTreeMap<String, String>,
    out_dir: &Path,
) -> Result<RunRecord> {
    let stem = format!("{label}-r{round}");
    let record = out_dir.join(format!("{stem}.bench"));
    let marker = out_dir.join(format!("{stem}.start"));
    let log = out_dir.join(format!("{stem}.log"));
    let _ = std::fs::remove_file(&record);
    let _ = std::fs::remove_file(&marker);

    let mut cmd = Command::new(exe_path);
    cmd.arg("run").arg("--execute").arg(game);
    if !opts.title_args.is_empty() {
        cmd.arg("--");
        cmd.args(&opts.title_args);
    }
    cmd.env("BWCOMPAT_BENCH_OUT", &record)
        .env("BWCOMPAT_BENCH_WARMUP", opts.warmup.to_string())
        .env("BWCOMPAT_BENCH_MEASURE", opts.measure.to_string())
        .env("BWCOMPAT_BENCH_START", &marker);
    if !opts.keep_frame_limit {
        cmd.env("BWCOMPAT_BENCH_UNCAPPED", "1");
    } else {
        cmd.env_remove("BWCOMPAT_BENCH_UNCAPPED");
    }
    if opts.stress.eq_ignore_ascii_case("none") || opts.stress.is_empty() {
        cmd.env_remove("BWCOMPAT_BENCH_STRESS");
    } else {
        cmd.env("BWCOMPAT_BENCH_STRESS", &opts.stress);
    }
    for (k, v) in variant_env {
        cmd.env(k, v);
    }
    let stdout = std::fs::File::create(&log).with_context(|| format!("creating {}", log.display()))?;
    let stderr = stdout.try_clone()?;
    cmd.stdout(Stdio::from(stdout)).stderr(Stdio::from(stderr));
    let mut child = cmd.spawn().with_context(|| format!("starting {}", exe_path.display()))?;

    let grace = Duration::from_secs(u64::from(opts.warmup) + u64::from(opts.measure) + 180);
    let started = Instant::now();
    let mut timed_out = false;
    loop {
        if record.exists() {
            // Let the runtime finish writing and flush its log before ending it.
            std::thread::sleep(Duration::from_millis(400));
            drop(child.kill());
            let _ = child.wait();
            break;
        }
        if let Ok(Some(status)) = child.try_wait() {
            if !record.exists() {
                write_child_log(&log, &format!("child exited before a result: {status}\n"));
            }
            break;
        }
        if started.elapsed() > grace {
            timed_out = true;
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(250));
    }

    let metrics = match std::fs::read_to_string(&record).ok().and_then(|t| RuntimeOutput::parse(&t)) {
        Some(rt) => bench::analyze(&rt),
        None => RoundMetrics {
            invalid_timeout: true,
            ..Default::default()
        },
    };
    let metrics = if timed_out { RoundMetrics { invalid_timeout: true, ..metrics } } else { metrics };
    Ok(RunRecord {
        label: label.to_owned(),
        round,
        metrics,
        visual_quality: opts.visual_quality.map(|v| v.clamp(0.0, 100.0)),
    })
}

pub fn run(opts: &Options) -> Result<()> {
    let game = resolve_game(opts.game.as_deref())?;
    let exe_path = std::env::current_exe().context("the path of bwcompat.exe")?;
    let out_dir = &opts.out;
    std::fs::create_dir_all(out_dir).with_context(|| format!("creating {}", out_dir.display()))?;
    let variants = parse_variants(&opts.variants);
    let rounds = opts.rounds.max(1);

    let mut base_env: BTreeMap<String, String> = BTreeMap::new();
    for pair in &opts.envs {
        if let Some((k, v)) = pair.split_once('=') {
            base_env.insert(k.trim().to_owned(), v.trim().to_owned());
        }
    }

    let total = variants.len() * rounds as usize;
    let mut done = 0usize;
    let mut runs: Vec<RunRecord> = Vec::new();
    for (label, variant_env) in &variants {
        for round in 1..=rounds {
            done += 1;
            println!(
                "[{done}/{total}] {label} round {round}: warmup {}s, measure {}s{}",
                opts.warmup,
                opts.measure,
                if opts.keep_frame_limit { ", keeping the frame limit" } else { ", frame limit off" }
            );
            let mut merged = base_env.clone();
            merged.extend(variant_env.iter().map(|(k, v)| (k.clone(), v.clone())));
            let record = run_round(&exe_path, &game, opts, label, round, &merged, out_dir)?;
            let m = &record.metrics;
            println!(
                "    avg {:.1} fps, 1% low {:.1} fps, effective {:.1} fps, jitter {:.2} ms, p95 delta {:.2} ms, hitches {}{}",
                m.avg_fps,
                m.low_1pct_fps,
                m.effective_fps,
                m.jitter_ms,
                m.p95_delta_ms,
                m.hitch_count,
                if m.valid() { String::new() } else { format!(" [INVALID: {}]", m.invalid_reasons().join(", ")) }
            );
            runs.push(record);
        }
    }

    let (gpu, driver) = gpu_info();
    let mut settings = base_env.clone();
    for (label, variant_env) in &variants {
        for (k, v) in variant_env {
            settings.insert(format!("{label}.{k}"), v.clone());
        }
    }
    settings.insert("stress".to_owned(), opts.stress.clone());
    settings.insert("keep_frame_limit".to_owned(), opts.keep_frame_limit.to_string());
    let resolution = opts.resolution.as_ref().and_then(|r| {
        let lower = r.to_ascii_lowercase();
        let (w, h) = lower.split_once('x')?;
        Some((w.trim().parse().ok()?, h.trim().parse().ok()?))
    });
    let provenance = Provenance {
        runtime_version: bwcompat_gpu::RELEASE_VERSION.to_owned(),
        runtime_commit: git_commit(),
        exporter_version: bwcompat_gpu::RELEASE_VERSION.to_owned(),
        gpu,
        driver,
        resolution,
        upscaler: opts.upscaler.clone().or_else(|| std::env::var("BWCOMPAT_BENCH_UPSCALER").ok()).unwrap_or_else(|| "unknown".to_owned()),
        frame_generation: opts.frame_generation.clone().or_else(|| std::env::var("BWCOMPAT_BENCH_FG").ok()).unwrap_or_else(|| "unknown".to_owned()),
        stress: opts.stress.clone(),
        keep_frame_limit: opts.keep_frame_limit,
        settings,
        ..Default::default()
    };
    let json = bench::export_json(&runs, &provenance);
    let csv = bench::export_csv(&runs, &provenance);
    let json_path = out_dir.join("benchmark.json");
    let csv_path = out_dir.join("benchmark.csv");
    std::fs::write(&json_path, json).with_context(|| format!("writing {}", json_path.display()))?;
    std::fs::write(&csv_path, csv).with_context(|| format!("writing {}", csv_path.display()))?;

    let summary = bench::rank_runs(&runs);
    println!("\nRanking:");
    for r in &summary.ranked {
        println!(
            "  #{} {:<12} round {}  score {:.1}{}",
            r.rank,
            r.label,
            r.round,
            r.score,
            if r.valid { String::new() } else { format!("  INVALID ({})", r.invalid_reasons.join(", ")) }
        );
    }
    if let Some(label) = &summary.best_pacing_label {
        println!("Best pacing: {label}");
    }
    if let Some((label, v)) = &summary.best_effective_fps {
        println!("Best effective FPS: {label} ({v:.1})");
    }
    if let Some((label, v)) = &summary.best_effective_low_1pct {
        println!("Best effective 1% low: {label} ({v:.1})");
    }
    println!("Exported {} and {}", json_path.display(), csv_path.display());
    Ok(())
}

/// Adds the benchmark stress knobs to the title run when `BWCOMPAT_BENCH_STRESS` is set.
pub(crate) fn apply_stress_env() {
    let Ok(raw) = std::env::var("BWCOMPAT_BENCH_STRESS") else { return };
    let v = raw.trim().to_ascii_lowercase();
    if v.is_empty() || v == "none" || v == "0" {
        return;
    }
    let scale = Some(1.5_f32);
    if v == "crowd" || v == "both" {
        bwcompat_hle::population::set_crowd(scale);
        tracing::info!("benchmark stress: crowd density 1.5");
    }
    if v == "traffic" || v == "both" {
        bwcompat_hle::population::set_traffic(scale);
        tracing::info!("benchmark stress: traffic density 1.5");
    }
}
