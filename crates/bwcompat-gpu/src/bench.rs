//! Benchmark recorder and report core (compat issue #7).
//!
//! Runtime side: when `BWCOMPAT_BENCH_OUT=<file>` is set, the recorder watches
//! presented frames. After `BWCOMPAT_BENCH_WARMUP` seconds (default 5) it
//! starts a measurement window of `BWCOMPAT_BENCH_MEASURE` seconds (default
//! 30), writes an optional start marker file (`BWCOMPAT_BENCH_START`) at the
//! window start, and at the end writes a `key=value` runtime record with the
//! frame intervals and counters. `BWCOMPAT_BENCH_UNCAPPED=1` ignores the
//! title's frame cap during the run.
//!
//! This module holds the pure report code too: interval statistics, weighted
//! scoring, ranking, provenance and JSON/CSV export. The CLI `benchmark`
//! command in `apps/bwcompat` starts `bwcompat run --execute` in child
//! processes and builds the report from these functions.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering as AtomicOrd};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// The score weights. Visual quality is 25% when a measurement is given
/// (VMAF/SSIM from a capture); without one the other three weights are
/// renormalized and the score is marked `visual_quality_measured=false`.
pub const WEIGHT_EFFECTIVE_FPS: f64 = 0.35;
pub const WEIGHT_EFFECTIVE_LOW_1PCT: f64 = 0.25;
pub const WEIGHT_PACING_SMOOTHNESS: f64 = 0.15;
pub const WEIGHT_VISUAL_QUALITY: f64 = 0.25;

static ON: OnceLock<bool> = OnceLock::new();
static UNCAPPED: OnceLock<bool> = OnceLock::new();

/// Whether the benchmark recorder is active in this process.
pub fn enabled() -> bool {
    *ON.get_or_init(|| std::env::var_os("BWCOMPAT_BENCH_OUT").is_some_and(|v| !v.is_empty()))
}

/// Whether the title's own frame cap is ignored for this benchmark run.
pub(crate) fn uncapped() -> bool {
    *UNCAPPED.get_or_init(|| {
        std::env::var("BWCOMPAT_BENCH_UNCAPPED")
            .ok()
            .is_some_and(|v| matches!(v.trim(), "1" | "true" | "on"))
    })
}

fn env_f64(key: &str, default: f64) -> f64 {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(default)
}

struct State {
    out: std::path::PathBuf,
    start_marker: Option<std::path::PathBuf>,
    warmup: f64,
    measure: f64,
    phase: Phase,
    intervals_us: Vec<u32>,
    generated: u64,
    invalid_focus: bool,
    invalid_shader_compile: bool,
    cpu_ms_sum: f64,
    cpu_ms_n: u64,
    gpu_ms_sum: f64,
    gpu_ms_n: u64,
    peak_vram_bytes: u64,
    last_cpu_ms: f64,
    last_gpu_ms: f64,
    wrote: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Warmup(Instant),
    Measuring(Instant, Instant),
    Done,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
static ACTIVE: AtomicBool = AtomicBool::new(false);

fn with_state(f: impl FnOnce(&mut State)) {
    if !enabled() {
        return;
    }
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        let Some(out) = std::env::var_os("BWCOMPAT_BENCH_OUT").map(std::path::PathBuf::from) else {
            return;
        };
        let start_marker = std::env::var_os("BWCOMPAT_BENCH_START")
            .filter(|v| !v.is_empty())
            .map(std::path::PathBuf::from);
        let warmup = env_f64("BWCOMPAT_BENCH_WARMUP", 5.0);
        let measure = env_f64("BWCOMPAT_BENCH_MEASURE", 30.0).max(1.0);
        *guard = Some(State {
            out,
            start_marker,
            warmup,
            measure,
            phase: Phase::Warmup(Instant::now()),
            intervals_us: Vec::new(),
            generated: 0,
            invalid_focus: false,
            invalid_shader_compile: false,
            cpu_ms_sum: 0.0,
            cpu_ms_n: 0,
            gpu_ms_sum: 0.0,
            gpu_ms_n: 0,
            peak_vram_bytes: 0,
            last_cpu_ms: 0.0,
            last_gpu_ms: 0.0,
            wrote: false,
        });
    }
    if let Some(state) = guard.as_mut() {
        f(state);
        ACTIVE.store(state.phase != Phase::Done, AtomicOrd::Relaxed);
    }
}

/// One presented title frame: `dt_us` is the time since the previous present
/// and `generated` the frames generated for this title frame (FG extra).
pub(crate) fn frame(dt_us: u32, generated: u32) {
    if !enabled() {
        return;
    }
    let focused = crate::frame::focused();
    let compiling = crate::pipeline::making() > 0;
    let mut finished = false;
    with_state(|s| {
        let now = Instant::now();
        match s.phase {
            Phase::Done => return,
            Phase::Warmup(start) => {
                if now.duration_since(start).as_secs_f64() >= s.warmup {
                    if let Some(marker) = &s.start_marker {
                        let _ = std::fs::write(marker, b"start\n");
                    }
                    tracing::info!(
                        warmup_s = s.warmup,
                        measure_s = s.measure,
                        "benchmark: measurement window started"
                    );
                    s.phase = Phase::Measuring(start, now);
                }
            }
            Phase::Measuring(_, window_start) => {
                if !focused {
                    s.invalid_focus = true;
                }
                if compiling {
                    s.invalid_shader_compile = true;
                }
                if dt_us > 0 {
                    s.intervals_us.push(dt_us);
                    s.generated = s.generated.saturating_add(u64::from(generated.min(5)));
                }
                if now.duration_since(window_start).as_secs_f64() >= s.measure {
                    s.phase = Phase::Done;
                    s.wrote = true;
                    finished = true;
                }
            }
        }
    });
    if finished {
        finish();
    }
}

/// One per-second sample of per-frame CPU preparation and GPU wait time, and
/// current VRAM use in bytes (when readable).
pub(crate) fn second(cpu_ms: f64, gpu_ms: f64, vram_bytes: Option<u64>) {
    if !enabled() || !ACTIVE.load(AtomicOrd::Relaxed) {
        return;
    }
    with_state(|s| {
        if !matches!(s.phase, Phase::Measuring(..)) {
            return;
        }
        if cpu_ms.is_finite() && cpu_ms >= 0.0 {
            s.cpu_ms_sum += cpu_ms;
            s.cpu_ms_n += 1;
            s.last_cpu_ms = cpu_ms;
        }
        if gpu_ms.is_finite() && gpu_ms >= 0.0 {
            s.gpu_ms_sum += gpu_ms;
            s.gpu_ms_n += 1;
            s.last_gpu_ms = gpu_ms;
        }
        if let Some(bytes) = vram_bytes {
            s.peak_vram_bytes = s.peak_vram_bytes.max(bytes);
        }
    });
}

/// Writes the runtime record for the finished measurement window.
fn finish() {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(s) = guard.as_mut() else { return };
    if !s.wrote {
        return;
    }
    let frames = s.intervals_us.len() as u64;
    let duration_ms = s.intervals_us.iter().map(|&v| u64::from(v)).sum::<u64>() as f64 / 1000.0;
    let mut text = String::new();
    text.push_str(&format!("version={}\n", crate::RELEASE_VERSION));
    text.push_str(&format!("warmup_s={}\n", s.warmup));
    text.push_str(&format!("measure_s={}\n", s.measure));
    text.push_str(&format!("frames={frames}\n"));
    text.push_str(&format!("generated_frames={}\n", s.generated));
    text.push_str(&format!("duration_ms={duration_ms:.3}\n"));
    text.push_str(&format!("invalid_focus={}\n", u8::from(s.invalid_focus)));
    text.push_str(&format!("invalid_shader_compile={}\n", u8::from(s.invalid_shader_compile)));
    let cpu_avg = if s.cpu_ms_n > 0 { s.cpu_ms_sum / s.cpu_ms_n as f64 } else { s.last_cpu_ms };
    let gpu_avg = if s.gpu_ms_n > 0 { s.gpu_ms_sum / s.gpu_ms_n as f64 } else { s.last_gpu_ms };
    text.push_str(&format!("cpu_ms_avg={cpu_avg:.3}\n"));
    text.push_str(&format!("gpu_ms_avg={gpu_avg:.3}\n"));
    text.push_str(&format!("peak_vram_mb={:.1}\n", s.peak_vram_bytes as f64 / 1_048_576.0));
    text.push_str("intervals_us=");
    for (i, v) in s.intervals_us.iter().enumerate() {
        if i != 0 {
            text.push(',');
        }
        text.push_str(&v.to_string());
    }
    text.push('\n');
    let tmp = s.out.with_extension("bench.tmp");
    let result = std::fs::write(&tmp, text.as_bytes()).and_then(|()| std::fs::rename(&tmp, &s.out));
    match result {
        Ok(()) => tracing::info!(
            frames,
            duration_ms = format_args!("{duration_ms:.0}"),
            invalid_focus = s.invalid_focus,
            invalid_shader_compile = s.invalid_shader_compile,
            path = %s.out.display(),
            "benchmark: measurement window ended; record written"
        ),
        Err(error) => tracing::warn!(%error, path = %s.out.display(), "benchmark: the record could not be written"),
    }
}

/// The runtime record written by a benchmark child.
#[derive(Clone, Debug, Default)]
pub struct RuntimeOutput {
    pub warmup_s: f64,
    pub measure_s: f64,
    pub frames: u64,
    pub generated_frames: u64,
    pub duration_ms: f64,
    pub invalid_focus: bool,
    pub invalid_shader_compile: bool,
    pub cpu_ms_avg: f64,
    pub gpu_ms_avg: f64,
    pub peak_vram_mb: f64,
    pub intervals_us: Vec<u32>,
}

impl RuntimeOutput {
    pub fn parse(text: &str) -> Option<Self> {
        let mut out = RuntimeOutput::default();
        let mut saw_intervals = false;
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else { continue };
            let value = value.trim();
            match key.trim() {
                "warmup_s" => out.warmup_s = value.parse().ok()?,
                "measure_s" => out.measure_s = value.parse().ok()?,
                "frames" => out.frames = value.parse().ok()?,
                "generated_frames" => out.generated_frames = value.parse().ok()?,
                "duration_ms" => out.duration_ms = value.parse().ok()?,
                "invalid_focus" => out.invalid_focus = value != "0",
                "invalid_shader_compile" => out.invalid_shader_compile = value != "0",
                "cpu_ms_avg" => out.cpu_ms_avg = value.parse().ok()?,
                "gpu_ms_avg" => out.gpu_ms_avg = value.parse().ok()?,
                "peak_vram_mb" => out.peak_vram_mb = value.parse().ok()?,
                "intervals_us" => {
                    saw_intervals = true;
                    if !value.is_empty() {
                        for part in value.split(',') {
                            out.intervals_us.push(part.trim().parse().ok()?);
                        }
                    }
                }
                _ => {}
            }
        }
        saw_intervals.then_some(out)
    }
}

/// Metrics for one measured round.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RoundMetrics {
    pub frames: u64,
    pub displayed_frames: u64,
    pub duration_s: f64,
    pub avg_fps: f64,
    pub low_1pct_fps: f64,
    pub effective_fps: f64,
    pub effective_low_1pct_fps: f64,
    /// Mean absolute delta between consecutive frame intervals, ms.
    pub jitter_ms: f64,
    /// 95th percentile of the absolute interval deltas, ms.
    pub p95_delta_ms: f64,
    /// Intervals longer than twice the median interval.
    pub hitch_count: u64,
    pub max_frame_ms: f64,
    pub generated_frames: u64,
    pub cpu_ms_avg: f64,
    pub gpu_ms_avg: f64,
    pub peak_vram_mb: f64,
    pub invalid_focus: bool,
    pub invalid_shader_compile: bool,
    /// The child produced no runtime record (timeout or exit before the window ended).
    pub invalid_timeout: bool,
}

impl RoundMetrics {
    pub fn invalid_reasons(&self) -> Vec<&'static str> {
        let mut why = Vec::new();
        if self.invalid_focus {
            why.push("focus_lost_or_alt_tab");
        }
        if self.invalid_shader_compile {
            why.push("shader_compile_in_window");
        }
        if self.invalid_timeout {
            why.push("no_result_timeout");
        }
        why
    }
    pub fn valid(&self) -> bool {
        !self.invalid_focus && !self.invalid_shader_compile && !self.invalid_timeout
    }
}

fn percentile_sorted(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

/// Computes the metrics from the runtime intervals and counters.
pub fn analyze(rt: &RuntimeOutput) -> RoundMetrics {
    let n = rt.intervals_us.len();
    if n == 0 {
        return RoundMetrics {
            invalid_focus: rt.invalid_focus,
            invalid_shader_compile: rt.invalid_shader_compile,
            cpu_ms_avg: rt.cpu_ms_avg,
            gpu_ms_avg: rt.gpu_ms_avg,
            peak_vram_mb: rt.peak_vram_mb,
            generated_frames: rt.generated_frames,
            ..Default::default()
        };
    }
    let intervals_ms: Vec<f64> = rt.intervals_us.iter().map(|&v| f64::from(v) / 1000.0).collect();
    let duration_s = intervals_ms.iter().sum::<f64>() / 1000.0;
    let frames = n as u64;
    let displayed = frames.saturating_add(rt.generated_frames);
    let mult = displayed as f64 / frames as f64;
    let avg_fps = if duration_s > 0.0 { frames as f64 / duration_s } else { 0.0 };

    let mut slow = intervals_ms.clone();
    slow.sort_by(|a, b| b.total_cmp(a));
    let slow_n = ((n as f64 * 0.01).ceil() as usize).clamp(1, n);
    let low_1pct_ms = slow[..slow_n].iter().sum::<f64>() / slow_n as f64;
    let low_1pct_fps = if low_1pct_ms > 0.0 { 1000.0 / low_1pct_ms } else { 0.0 };

    let deltas: Vec<f64> = intervals_ms.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
    let jitter_ms = if deltas.is_empty() {
        0.0
    } else {
        deltas.iter().sum::<f64>() / deltas.len() as f64
    };
    let mut sorted_deltas = deltas;
    sorted_deltas.sort_by(f64::total_cmp);
    let p95_delta_ms = percentile_sorted(&sorted_deltas, 0.95);

    let mut sorted_intervals = intervals_ms.clone();
    sorted_intervals.sort_by(f64::total_cmp);
    let median_ms = percentile_sorted(&sorted_intervals, 0.5);
    let hitch_count = if median_ms > 0.0 {
        intervals_ms.iter().filter(|&&v| v > median_ms * 2.0).count() as u64
    } else {
        0
    };
    let max_frame_ms = sorted_intervals.last().copied().unwrap_or(0.0);

    RoundMetrics {
        frames,
        displayed_frames: displayed,
        duration_s,
        avg_fps,
        low_1pct_fps,
        effective_fps: avg_fps * mult,
        effective_low_1pct_fps: low_1pct_fps * mult,
        jitter_ms,
        p95_delta_ms,
        hitch_count,
        max_frame_ms,
        generated_frames: rt.generated_frames,
        cpu_ms_avg: rt.cpu_ms_avg,
        gpu_ms_avg: rt.gpu_ms_avg,
        peak_vram_mb: rt.peak_vram_mb,
        invalid_focus: rt.invalid_focus,
        invalid_shader_compile: rt.invalid_shader_compile,
        invalid_timeout: false,
    }
}

/// Weighted score (0..=100) for one run, normalized against the best values
/// of the compared set: effective FPS (35%), effective 1% low (25%), pacing
/// smoothness (15%, best jitter / this jitter), visual quality (25%, only
/// when measured; otherwise the other weights are renormalized).
pub fn score_run(
    run: &RoundMetrics,
    best_effective_fps: f64,
    best_effective_low_1pct: f64,
    best_jitter_ms: f64,
    visual_quality: Option<f64>,
) -> f64 {
    let ratio = |v: f64, best: f64| {
        if best > 0.0 && v.is_finite() && v > 0.0 {
            (v / best).clamp(0.0, 1.0)
        } else {
            0.0
        }
    };
    let eff = ratio(run.effective_fps, best_effective_fps);
    let low = ratio(run.effective_low_1pct_fps, best_effective_low_1pct);
    let smooth = if run.jitter_ms > 0.0 && best_jitter_ms > 0.0 {
        (best_jitter_ms / run.jitter_ms).clamp(0.0, 1.0)
    } else if run.jitter_ms == 0.0 {
        1.0
    } else {
        0.0
    };
    let mut total = WEIGHT_EFFECTIVE_FPS * eff + WEIGHT_EFFECTIVE_LOW_1PCT * low + WEIGHT_PACING_SMOOTHNESS * smooth;
    let mut used = WEIGHT_EFFECTIVE_FPS + WEIGHT_EFFECTIVE_LOW_1PCT + WEIGHT_PACING_SMOOTHNESS;
    if let Some(vq) = visual_quality {
        total += WEIGHT_VISUAL_QUALITY * (vq / 100.0).clamp(0.0, 1.0);
        used += WEIGHT_VISUAL_QUALITY;
    }
    if used > 0.0 { total / used * 100.0 } else { 0.0 }
}

#[derive(Clone, Debug)]
pub struct RunRecord {
    pub label: String,
    pub round: u32,
    pub metrics: RoundMetrics,
    /// VMAF or SSIM score 0..=100 when measured for this run's output.
    pub visual_quality: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct RankedRun {
    pub rank: usize,
    pub label: String,
    pub round: u32,
    pub score: f64,
    pub valid: bool,
    pub invalid_reasons: Vec<&'static str>,
}

#[derive(Clone, Debug, Default)]
pub struct RankingSummary {
    pub ranked: Vec<RankedRun>,
    pub best_effective_fps: Option<(String, f64)>,
    pub best_effective_low_1pct: Option<(String, f64)>,
    pub best_pacing_jitter_ms: Option<(String, f64)>,
    pub best_pacing_label: Option<String>,
    pub visual_quality_measured: bool,
}

/// Scores and ranks the runs. Invalid runs stay in the export (marked), and
/// are ranked below valid runs; per-metric bests and the best pacing run are
/// reported beside the ranking.
pub fn rank_runs(runs: &[RunRecord]) -> RankingSummary {
    let best_eff = runs.iter().map(|r| r.metrics.effective_fps).fold(0.0_f64, f64::max);
    let best_low = runs.iter().map(|r| r.metrics.effective_low_1pct_fps).fold(0.0_f64, f64::max);
    let best_jitter = runs
        .iter()
        .filter(|r| r.metrics.valid() && r.metrics.jitter_ms > 0.0)
        .map(|r| r.metrics.jitter_ms)
        .fold(f64::INFINITY, f64::min);
    let best_jitter = if best_jitter.is_finite() { best_jitter } else { 0.0 };
    let visual_measured = runs.iter().any(|r| r.visual_quality.is_some());
    let mut order: Vec<(usize, f64)> = runs
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let s = score_run(&r.metrics, best_eff, best_low, best_jitter, r.visual_quality);
            (i, s)
        })
        .collect();
    order.sort_by(|a, b| {
        let va = !runs[a.0].metrics.valid();
        let vb = !runs[b.0].metrics.valid();
        va.cmp(&vb).then_with(|| b.1.total_cmp(&a.1))
    });
    let ranked = order
        .into_iter()
        .enumerate()
        .map(|(rank, (i, score))| {
            let r = &runs[i];
            RankedRun {
                rank: rank + 1,
                label: r.label.clone(),
                round: r.round,
                score,
                valid: r.metrics.valid(),
                invalid_reasons: r.metrics.invalid_reasons(),
            }
        })
        .collect();
    let best = |pick: fn(&RoundMetrics) -> f64, highest: bool| -> Option<(String, f64)> {
        let mut best: Option<(&RunRecord, f64)> = None;
        for r in runs {
            let v = pick(&r.metrics);
            if !v.is_finite() || v <= 0.0 {
                continue;
            }
            let take = match best {
                None => true,
                Some((_, b)) => if highest { v > b } else { v < b },
            };
            if take {
                best = Some((r, v));
            }
        }
        best.map(|(r, v)| (format!("{} #{}", r.label, r.round), v))
    };
    let best_pacing_label = runs
        .iter()
        .filter(|r| r.metrics.valid() && r.metrics.jitter_ms > 0.0)
        .min_by(|a, b| a.metrics.jitter_ms.total_cmp(&b.metrics.jitter_ms))
        .map(|r| format!("{} #{}", r.label, r.round));
    RankingSummary {
        ranked,
        best_effective_fps: best(|m| m.effective_fps, true),
        best_effective_low_1pct: best(|m| m.effective_low_1pct_fps, true),
        best_pacing_jitter_ms: best(|m| m.jitter_ms, false),
        best_pacing_label,
        visual_quality_measured: visual_measured,
    }
}

/// Provenance recorded beside every export.
#[derive(Clone, Debug, Default)]
pub struct Provenance {
    pub runtime_version: String,
    pub runtime_commit: String,
    pub gpu: String,
    pub driver: String,
    pub resolution: Option<(u32, u32)>,
    pub upscaler: String,
    pub frame_generation: String,
    pub stress: String,
    pub keep_frame_limit: bool,
    pub settings: BTreeMap<String, String>,
    pub exporter_version: String,
}

/// Classification of a settings key for cross-build comparison reports.
/// `enum` known choice list; `interval` numeric range; `bool` on/off;
/// `string` free text/path.
pub fn classify_setting(key: &str, value: &str) -> &'static str {
    let lower = value.trim().to_ascii_lowercase();
    if matches!(lower.as_str(), "0" | "1" | "true" | "false" | "on" | "off" | "yes" | "no") {
        return "bool";
    }
    if let Ok(v) = lower.parse::<f64>() {
        if v.is_finite() {
            return "interval";
        }
    }
    let enum_keys = [
        "compat_upscaler",
        "compat_upscaler_mode",
        "compat_frame_generation",
        "compat_frame_generator",
        "compat_console",
        "compat_resolution",
        "compat_display_mode",
        "compat_vsync",
        "compat_reflex",
        "compat_preset",
        "compat_dlss_preset",
        "compat_rr_preset",
        "compat_ray_reconstruction",
        "compat_neural_rendering",
        "compat_texture_detail",
        "compat_shading_quality",
        "compat_shadow_quality",
        "compat_global_illumination_quality",
        "compat_reflection_quality",
        "compat_volumetrics_quality",
        "compat_water_quality",
        "compat_scaling_mode",
        "compat_taa",
        "compat_motion_blur",
    ];
    if enum_keys.contains(&key) {
        return "enum";
    }
    "string"
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_opt(v: Option<f64>) -> String {
    match v {
        Some(x) if x.is_finite() => format!("{x:.4}"),
        _ => "null".to_owned(),
    }
}

fn settings_json(p: &Provenance) -> (String, String) {
    let mut items = Vec::new();
    for (key, value) in &p.settings {
        let class = classify_setting(key, value);
        items.push(format!(
            "{{\"key\": {}, \"value\": {}, \"class\": {}}}",
            json_escape(key),
            json_escape(value),
            json_escape(class)
        ));
    }
    (format!("[{}]", items.join(", ")), String::new())
}

/// Export JSON schema `bwcompat.benchmark.v1` with runs, scores, ranking,
/// invalid flags and provenance. Documented in `docs/benchmark.md`.
pub fn export_json(runs: &[RunRecord], provenance: &Provenance) -> String {
    let summary = rank_runs(runs);
    let (settings, _) = settings_json(provenance);
    let (rw, rh) = provenance.resolution.map_or((None, None), |(w, h)| (Some(w), Some(h)));
    let mut out = String::new();
    out.push_str("{\n  \"schema\": \"bwcompat.benchmark.v1\",\n  \"provenance\": {\n");
    out.push_str(&format!("    \"runtime_version\": {},\n", json_escape(&provenance.runtime_version)));
    out.push_str(&format!("    \"runtime_commit\": {},\n", json_escape(&provenance.runtime_commit)));
    out.push_str(&format!("    \"exporter_version\": {},\n", json_escape(&provenance.exporter_version)));
    out.push_str(&format!("    \"gpu\": {},\n", json_escape(&provenance.gpu)));
    out.push_str(&format!("    \"driver\": {},\n", json_escape(&provenance.driver)));
    out.push_str(&format!(
        "    \"resolution\": {},\n",
        match (rw, rh) {
            (Some(w), Some(h)) => format!("{{\"width\": {w}, \"height\": {h}}}"),
            _ => "null".to_owned(),
        }
    ));
    out.push_str(&format!("    \"upscaler\": {},\n", json_escape(&provenance.upscaler)));
    out.push_str(&format!("    \"frame_generation\": {},\n", json_escape(&provenance.frame_generation)));
    out.push_str(&format!("    \"stress\": {},\n", json_escape(&provenance.stress)));
    out.push_str(&format!("    \"keep_frame_limit\": {},\n", provenance.keep_frame_limit));
    out.push_str(&format!("    \"settings\": {settings}\n  }},\n"));
    out.push_str("  \"summary\": {\n");
    out.push_str(&format!("    \"visual_quality_measured\": {},\n", summary.visual_quality_measured));
    out.push_str(&format!(
        "    \"best_effective_fps\": {},\n",
        summary.best_effective_fps.as_ref().map_or("null".to_owned(), |(l, v)| format!("{{\"run\": {}, \"value\": {v:.4}}}", json_escape(l)))
    ));
    out.push_str(&format!(
        "    \"best_effective_low_1pct\": {},\n",
        summary.best_effective_low_1pct.as_ref().map_or("null".to_owned(), |(l, v)| format!("{{\"run\": {}, \"value\": {v:.4}}}", json_escape(l)))
    ));
    out.push_str(&format!(
        "    \"best_pacing_jitter_ms\": {},\n",
        summary.best_pacing_jitter_ms.as_ref().map_or("null".to_owned(), |(l, v)| format!("{{\"run\": {}, \"value\": {v:.4}}}", json_escape(l)))
    ));
    out.push_str(&format!(
        "    \"best_pacing_run\": {}\n  }},\n",
        summary.best_pacing_label.as_ref().map_or("null".to_owned(), |l| json_escape(l))
    ));
    out.push_str("  \"runs\": [\n");
    for (i, run) in runs.iter().enumerate() {
        let m = &run.metrics;
        let ranked = summary.ranked.iter().find(|r| r.label == run.label && r.round == run.round);
        let invalid = !m.valid();
        let reasons: Vec<String> = m.invalid_reasons().iter().map(|s| json_escape(s)).collect();
        out.push_str("    {\n");
        out.push_str(&format!("      \"label\": {},\n", json_escape(&run.label)));
        out.push_str(&format!("      \"round\": {},\n", run.round));
        out.push_str(&format!("      \"rank\": {},\n", ranked.map_or(0, |r| r.rank)));
        out.push_str(&format!("      \"score\": {:.2},\n", ranked.map_or(0.0, |r| r.score)));
        out.push_str(&format!("      \"valid\": {},\n", !invalid));
        out.push_str(&format!("      \"invalid_reasons\": [{}],\n", reasons.join(", ")));
        out.push_str(&format!("      \"visual_quality\": {},\n", json_opt(run.visual_quality)));
        out.push_str("      \"metrics\": {\n");
        out.push_str(&format!("        \"frames\": {},\n", m.frames));
        out.push_str(&format!("        \"displayed_frames\": {},\n", m.displayed_frames));
        out.push_str(&format!("        \"duration_s\": {:.4},\n", m.duration_s));
        out.push_str(&format!("        \"avg_fps\": {:.4},\n", m.avg_fps));
        out.push_str(&format!("        \"low_1pct_fps\": {:.4},\n", m.low_1pct_fps));
        out.push_str(&format!("        \"effective_fps\": {:.4},\n", m.effective_fps));
        out.push_str(&format!("        \"effective_low_1pct_fps\": {:.4},\n", m.effective_low_1pct_fps));
        out.push_str(&format!("        \"jitter_ms\": {:.4},\n", m.jitter_ms));
        out.push_str(&format!("        \"p95_delta_ms\": {:.4},\n", m.p95_delta_ms));
        out.push_str(&format!("        \"hitch_count\": {},\n", m.hitch_count));
        out.push_str(&format!("        \"max_frame_ms\": {:.4},\n", m.max_frame_ms));
        out.push_str(&format!("        \"generated_frames\": {},\n", m.generated_frames));
        out.push_str(&format!("        \"cpu_ms_avg\": {:.4},\n", m.cpu_ms_avg));
        out.push_str(&format!("        \"gpu_ms_avg\": {:.4},\n", m.gpu_ms_avg));
        out.push_str(&format!("        \"peak_vram_mb\": {:.1}\n", m.peak_vram_mb));
        out.push_str("      }\n    }");
        if i + 1 != runs.len() {
            out.push(',');
        }
        out.push('\n');
    }
    out.push_str("  ]\n}\n");
    out
}

/// Export CSV: one row per run with metrics, score, rank, invalid flag and
/// provenance columns.
pub const CSV_HEADER: &str = "label,round,rank,score,valid,invalid_reasons,frames,displayed_frames,duration_s,avg_fps,low_1pct_fps,effective_fps,effective_low_1pct_fps,jitter_ms,p95_delta_ms,hitch_count,max_frame_ms,generated_frames,cpu_ms_avg,gpu_ms_avg,peak_vram_mb,visual_quality,runtime_version,runtime_commit,gpu,driver,resolution,upscaler,frame_generation,stress,keep_frame_limit";

pub fn export_csv(runs: &[RunRecord], provenance: &Provenance) -> String {
    let summary = rank_runs(runs);
    let mut out = String::from(CSV_HEADER);
    out.push('\n');
    let res = provenance
        .resolution
        .map_or(String::new(), |(w, h)| format!("{w}x{h}"));
    for run in runs {
        let m = &run.metrics;
        let ranked = summary.ranked.iter().find(|r| r.label == run.label && r.round == run.round);
        let fields: Vec<String> = vec![
            run.label.clone(),
            run.round.to_string(),
            ranked.map_or(0, |r| r.rank).to_string(),
            format!("{:.2}", ranked.map_or(0.0, |r| r.score)),
            (!(!m.valid())).to_string(),
            m.invalid_reasons().join("|"),
            m.frames.to_string(),
            m.displayed_frames.to_string(),
            format!("{:.4}", m.duration_s),
            format!("{:.4}", m.avg_fps),
            format!("{:.4}", m.low_1pct_fps),
            format!("{:.4}", m.effective_fps),
            format!("{:.4}", m.effective_low_1pct_fps),
            format!("{:.4}", m.jitter_ms),
            format!("{:.4}", m.p95_delta_ms),
            m.hitch_count.to_string(),
            format!("{:.4}", m.max_frame_ms),
            m.generated_frames.to_string(),
            format!("{:.4}", m.cpu_ms_avg),
            format!("{:.4}", m.gpu_ms_avg),
            format!("{:.1}", m.peak_vram_mb),
            run.visual_quality.map_or(String::new(), |v| format!("{v:.2}")),
            provenance.runtime_version.clone(),
            provenance.runtime_commit.clone(),
            provenance.gpu.clone(),
            provenance.driver.clone(),
            res.clone(),
            provenance.upscaler.clone(),
            provenance.frame_generation.clone(),
            provenance.stress.clone(),
            provenance.keep_frame_limit.to_string(),
        ];
        out.push_str(&fields.iter().map(|f| csv_escape(f)).collect::<Vec<_>>().join(","));
        out.push('\n');
    }
    out
}

fn csv_escape(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') || s.contains('\r') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt(intervals_us: Vec<u32>, generated: u64) -> RuntimeOutput {
        RuntimeOutput {
            warmup_s: 2.0,
            measure_s: 10.0,
            frames: intervals_us.len() as u64,
            generated_frames: generated,
            duration_ms: intervals_us.iter().map(|&v| f64::from(v)).sum::<f64>() / 1000.0,
            invalid_focus: false,
            invalid_shader_compile: false,
            cpu_ms_avg: 2.0,
            gpu_ms_avg: 4.0,
            peak_vram_mb: 6144.0,
            intervals_us,
        }
    }

    #[test]
    fn stats_compute_jitter_p95_and_one_percent_low() {
        // 100 frames at 10 ms plus two 40 ms slow frames.
        let mut intervals = vec![10_000u32; 98];
        intervals.push(40_000);
        intervals.push(40_000);
        let m = analyze(&rt(intervals, 0));
        assert_eq!(m.frames, 100);
        assert_eq!(m.hitch_count, 2);
        assert_eq!(m.max_frame_ms, 40.0);
        // Slowest 1% = 1 frame of 40 ms -> 25 fps.
        assert!((m.low_1pct_fps - 25.0).abs() < 0.01, "{}", m.low_1pct_fps);
        // Mean |delta|: 97 zero deltas and one 30 ms step -> 30 / 99 ms.
        assert!((m.jitter_ms - 30.0 / 99.0).abs() < 0.01, "{}", m.jitter_ms);
        // p95 of these deltas is 0 ms: the single 30 ms jump is in the top 1%.
        assert!((m.p95_delta_ms - 0.0).abs() < 0.01, "{}", m.p95_delta_ms);
        // Alternating 10/40 ms frames give deltas of 30 ms each: p95 = jitter = 30 ms.
        let alt = analyze(&rt(vec![10_000, 40_000, 10_000, 40_000, 10_000, 40_000, 10_000], 0));
        assert!((alt.jitter_ms - 30.0).abs() < 0.01, "{}", alt.jitter_ms);
        assert!((alt.p95_delta_ms - 30.0).abs() < 0.01, "{}", alt.p95_delta_ms);
        let avg_ms = m.duration_s * 1000.0 / 100.0;
        assert!((m.avg_fps - 1000.0 / avg_ms).abs() < 0.01);
    }

    #[test]
    fn generated_frames_scale_effective_rates() {
        let m = analyze(&rt(vec![10_000; 200], 200));
        assert_eq!(m.frames, 200);
        assert_eq!(m.displayed_frames, 400);
        assert!((m.avg_fps - 100.0).abs() < 0.5);
        assert!((m.effective_fps - 200.0).abs() < 1.0);
        assert!((m.effective_low_1pct_fps - 200.0).abs() < 1.0);
    }

    #[test]
    fn scoring_uses_weights_and_renormalizes_without_visual_quality() {
        let good = RoundMetrics {
            effective_fps: 120.0,
            effective_low_1pct_fps: 90.0,
            jitter_ms: 1.0,
            ..Default::default()
        };
        let worse = RoundMetrics {
            effective_fps: 60.0,
            effective_low_1pct_fps: 45.0,
            jitter_ms: 2.0,
            ..Default::default()
        };
        let s_good = score_run(&good, 120.0, 90.0, 1.0, None);
        let s_worse = score_run(&worse, 120.0, 90.0, 1.0, None);
        assert!((s_good - 100.0).abs() < 0.001, "{s_good}");
        // 0.35*0.5 + 0.25*0.5 + 0.15*0.5 = 0.375 over used weight 0.75 -> 50.
        assert!((s_worse - 50.0).abs() < 0.001, "{s_worse}");
        // Visual quality 50 adds 0.25 * 0.5 = 0.125: total 0.875 -> 87.5.
        let with_vq = score_run(&good, 120.0, 90.0, 1.0, Some(50.0));
        assert!((with_vq - 87.5).abs() < 0.001, "{with_vq}");
    }

    #[test]
    fn ranking_keeps_invalid_runs_marked_and_below_valid_ones() {
        let fast_invalid = RunRecord {
            label: "a".into(),
            round: 1,
            metrics: RoundMetrics {
                effective_fps: 200.0,
                effective_low_1pct_fps: 150.0,
                jitter_ms: 0.5,
                invalid_focus: true,
                ..Default::default()
            },
            visual_quality: None,
        };
        let valid = RunRecord {
            label: "b".into(),
            round: 1,
            metrics: RoundMetrics {
                effective_fps: 60.0,
                effective_low_1pct_fps: 50.0,
                jitter_ms: 1.0,
                ..Default::default()
            },
            visual_quality: None,
        };
        let summary = rank_runs(&[fast_invalid.clone(), valid.clone()]);
        assert_eq!(summary.ranked[0].label, "b");
        assert_eq!(summary.ranked[1].label, "a");
        assert!(!summary.ranked[1].valid);
        assert_eq!(summary.ranked[1].invalid_reasons, vec!["focus_lost_or_alt_tab"]);
        assert_eq!(summary.best_pacing_label.as_deref(), Some("b #1"));
        assert_eq!(summary.best_effective_fps.unwrap().1, 200.0);
    }

    #[test]
    fn export_json_and_csv_round_trip_metrics_and_provenance() {
        let mut settings = BTreeMap::new();
        settings.insert("compat_upscaler".into(), "fsr".into());
        settings.insert("frame_cap".into(), "60".into());
        settings.insert("compat_ultrawide".into(), "on".into());
        let prov = Provenance {
            runtime_version: crate::RELEASE_VERSION.into(),
            runtime_commit: "abc123".into(),
            exporter_version: crate::RELEASE_VERSION.into(),
            gpu: "Test GPU".into(),
            driver: "1.2.3".into(),
            resolution: Some((1920, 1080)),
            upscaler: "fsr".into(),
            frame_generation: "fsr 2x".into(),
            stress: "crowd".into(),
            keep_frame_limit: false,
            settings,
            ..Default::default()
        };
        let runs = vec![RunRecord {
            label: "baseline".into(),
            round: 1,
            metrics: analyze(&rt(vec![16_667; 180], 0)),
            visual_quality: Some(92.5),
        }];
        let json = export_json(&runs, &prov);
        assert!(json.contains("\"schema\": \"bwcompat.benchmark.v1\""));
        let parsed: serde_like::Json = serde_like::parse(&json).expect("valid json");
        let root = parsed.as_object().unwrap();
        assert_eq!(root["schema"].as_str(), Some("bwcompat.benchmark.v1"));
        let p = root["provenance"].as_object().unwrap();
        assert_eq!(p["gpu"].as_str(), Some("Test GPU"));
        assert_eq!(p["resolution"].as_object().unwrap()["width"].as_f64(), Some(1920.0));
        let class_of = |key: &str| {
            p["settings"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s.as_object().unwrap()["key"].as_str() == Some(key))
                .unwrap()
                .as_object()
                .unwrap()["class"]
                .as_str()
                .unwrap()
                .to_owned()
        };
        assert_eq!(class_of("compat_upscaler"), "enum");
        assert_eq!(class_of("frame_cap"), "interval");
        assert_eq!(class_of("compat_ultrawide"), "bool");
        let run = &root["runs"].as_array().unwrap()[0];
        assert_eq!(run.as_object().unwrap()["score"].as_f64().unwrap() > 0.0, true);
        assert!((run.as_object().unwrap()["metrics"].as_object().unwrap()["avg_fps"].as_f64().unwrap() - 60.0).abs() < 0.5);
        let csv = export_csv(&runs, &prov);
        assert!(csv.starts_with(CSV_HEADER));
        assert!(csv.contains("baseline,1,1,"));
        assert!(csv.contains("1920x1080"));
        assert!(csv.contains("abc123"));
    }

    #[test]
    fn runtime_output_round_trip() {
        let text = "version=0.0.2\nwarmup_s=5\nmeasure_s=30\nframes=3\ngenerated_frames=2\nduration_ms=30.000\ninvalid_focus=0\ninvalid_shader_compile=1\ncpu_ms_avg=1.500\ngpu_ms_avg=2.500\npeak_vram_mb=2048.0\nintervals_us=10000,10000,10000\n";
        let out = RuntimeOutput::parse(text).expect("parse");
        assert_eq!(out.frames, 3);
        assert_eq!(out.generated_frames, 2);
        assert!(out.invalid_shader_compile);
        assert!(!out.invalid_focus);
        assert_eq!(out.intervals_us, vec![10_000, 10_000, 10_000]);
        let m = analyze(&out);
        assert_eq!(m.invalid_reasons(), vec!["shader_compile_in_window"]);
    }

    /// Minimal JSON reader for the export round-trip test only.
    mod serde_like {
        use std::collections::BTreeMap;
        #[derive(Clone, Debug, PartialEq)]
        pub enum Json {
            Null,
            Bool(bool),
            Number(f64),
            Str(String),
            Array(Vec<Json>),
            Object(BTreeMap<String, Json>),
        }
        impl Json {
            pub fn as_object(&self) -> Option<&BTreeMap<String, Json>> {
                if let Json::Object(m) = self { Some(m) } else { None }
            }
            pub fn as_array(&self) -> Option<&Vec<Json>> {
                if let Json::Array(v) = self { Some(v) } else { None }
            }
            pub fn as_str(&self) -> Option<&str> {
                if let Json::Str(s) = self { Some(s) } else { None }
            }
            pub fn as_f64(&self) -> Option<f64> {
                if let Json::Number(n) = self { Some(*n) } else { None }
            }
        }
        struct P<'a> { b: &'a [u8], i: usize }
        impl<'a> P<'a> {
            fn ws(&mut self) { while self.i < self.b.len() && self.b[self.i].is_ascii_whitespace() { self.i += 1; } }
            fn value(&mut self) -> Result<Json, String> {
                self.ws();
                let c = *self.b.get(self.i).ok_or("eof")?;
                match c {
                    b'{' => self.object(),
                    b'[' => self.array(),
                    b'"' => Ok(Json::Str(self.string()?)),
                    b't' => { self.lit("true")?; Ok(Json::Bool(true)) }
                    b'f' => { self.lit("false")?; Ok(Json::Bool(false)) }
                    b'n' => { self.lit("null")?; Ok(Json::Null) }
                    _ => self.number(),
                }
            }
            fn lit(&mut self, s: &str) -> Result<(), String> {
                if self.b[self.i..].starts_with(s.as_bytes()) { self.i += s.len(); Ok(()) } else { Err("bad literal".into()) }
            }
            fn string(&mut self) -> Result<String, String> {
                self.i += 1;
                let mut out = String::new();
                while self.i < self.b.len() {
                    let c = self.b[self.i];
                    self.i += 1;
                    match c {
                        b'"' => return Ok(out),
                        b'\\' => {
                            let e = *self.b.get(self.i).ok_or("escape eof")?;
                            self.i += 1;
                            match e {
                                b'"' => out.push('"'),
                                b'\\' => out.push('\\'),
                                b'n' => out.push('\n'),
                                b'r' => out.push('\r'),
                                b't' => out.push('\t'),
                                b'u' => {
                                    let hex = std::str::from_utf8(&self.b[self.i..self.i + 4]).map_err(|_| "utf")?;
                                    let v = u32::from_str_radix(hex, 16).map_err(|_| "hex")?;
                                    out.push(char::from_u32(v).unwrap_or('?'));
                                    self.i += 4;
                                }
                                _ => return Err("bad escape".into()),
                            }
                        }
                        _ => out.push(c as char),
                    }
                }
                Err("unterminated string".into())
            }
            fn number(&mut self) -> Result<Json, String> {
                let start = self.i;
                while self.i < self.b.len() && matches!(self.b[self.i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9') { self.i += 1; }
                let s = std::str::from_utf8(&self.b[start..self.i]).map_err(|_| "num")?;
                s.parse::<f64>().map(Json::Number).map_err(|_| format!("bad number '{s}'"))
            }
            fn array(&mut self) -> Result<Json, String> {
                self.i += 1;
                let mut v = Vec::new();
                self.ws();
                if self.b.get(self.i) == Some(&b']') { self.i += 1; return Ok(Json::Array(v)); }
                loop {
                    v.push(self.value()?);
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => { self.i += 1; }
                        Some(b']') => { self.i += 1; return Ok(Json::Array(v)); }
                        _ => return Err("bad array".into()),
                    }
                }
            }
            fn object(&mut self) -> Result<Json, String> {
                self.i += 1;
                let mut m = BTreeMap::new();
                self.ws();
                if self.b.get(self.i) == Some(&b'}') { self.i += 1; return Ok(Json::Object(m)); }
                loop {
                    self.ws();
                    let key = self.string()?;
                    self.ws();
                    if self.b.get(self.i) != Some(&b':') { return Err("expected colon".into()); }
                    self.i += 1;
                    let val = self.value()?;
                    m.insert(key, val);
                    self.ws();
                    match self.b.get(self.i) {
                        Some(b',') => { self.i += 1; }
                        Some(b'}') => { self.i += 1; return Ok(Json::Object(m)); }
                        _ => return Err("bad object".into()),
                    }
                }
            }
        }
        pub fn parse(text: &str) -> Result<Json, String> {
            let mut p = P { b: text.as_bytes(), i: 0 };
            let v = p.value()?;
            p.ws();
            if p.i != p.b.len() { return Err("trailing data".into()); }
            Ok(v)
        }
    }
}
