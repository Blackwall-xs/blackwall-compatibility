//! Periodic speed log line (compat issue #9).
//!
//! Every 30 seconds the host logs one line with FPS, 1% low FPS, pacing
//! jitter, p95 interval delta, hitch count, per-frame CPU/GPU busy time,
//! CPU load, RAM use and VRAM use, plus the adapter name.

use std::sync::Mutex;

/// Seconds between speed log lines.
pub const LOG_INTERVAL_SECS: f64 = 30.0;

/// Whether a speed log line is due after `elapsed_secs` since the last one.
pub fn due(elapsed_secs: f64) -> bool {
    elapsed_secs >= LOG_INTERVAL_SECS
}

/// Pacing statistics for one report window, from frame intervals in
/// microseconds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeedStats {
    pub avg_fps: f64,
    pub low_1pct_fps: f64,
    pub jitter_ms: f64,
    pub p95_delta_ms: f64,
    pub hitches: u64,
}

/// Compute speed statistics from `intervals_us` (time between presents) over
/// a window of `duration_secs`.
pub fn stats(intervals_us: &[u32], duration_secs: f64) -> SpeedStats {
    if intervals_us.is_empty() || duration_secs <= 0.0 {
        return SpeedStats::default();
    }
    let n = intervals_us.len();
    let avg_fps = n as f64 / duration_secs;

    let mut sorted: Vec<u32> = intervals_us.to_vec();
    sorted.sort_unstable();
    let slow_n = ((n as f64 * 0.01).ceil() as usize).max(1).min(n);
    let slow_mean_us = sorted[n - slow_n..].iter().map(|&v| f64::from(v)).sum::<f64>() / slow_n as f64;
    let low_1pct_fps = if slow_mean_us > 0.0 {
        1_000_000.0 / slow_mean_us
    } else {
        0.0
    };

    let median_us = sorted[n / 2];
    let hitches = sorted.iter().filter(|&&v| u64::from(v) > 2 * u64::from(median_us)).count() as u64;

    let mut jitter_ms = 0.0;
    let mut p95_delta_ms = 0.0;
    if n >= 2 {
        let mut deltas: Vec<u32> = intervals_us.windows(2).map(|w| w[0].abs_diff(w[1])).collect();
        jitter_ms = deltas.iter().map(|&v| f64::from(v)).sum::<f64>() / deltas.len() as f64 / 1000.0;
        deltas.sort_unstable();
        let idx = ((deltas.len() - 1) as f64 * 0.95).round() as usize;
        p95_delta_ms = f64::from(deltas[idx]) / 1000.0;
    }

    SpeedStats { avg_fps, low_1pct_fps, jitter_ms, p95_delta_ms, hitches }
}

/// System load values for one speed line.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SystemSample {
    pub cpu_load_pct: Option<f64>,
    pub ram_used_mb: Option<u64>,
    pub ram_total_mb: Option<u64>,
}

/// One speed line input.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpeedSample {
    pub adapter: Option<String>,
    pub stats: SpeedStats,
    pub cpu_ms: f64,
    pub gpu_ms: f64,
    pub vram_used_mb: Option<u64>,
    pub system: SystemSample,
}

/// Stable one-line log text. Fields are `key=value` pairs.
pub fn format_line(s: &SpeedSample) -> String {
    let adapter = s.adapter.as_deref().unwrap_or("unknown").replace('"', "'");
    let pct = |v: f64| format!("{v:.1}");
    let opt = |v: Option<f64>, unit: &str| match v {
        Some(x) => format!("{x:.0}{unit}"),
        None => "n/a".to_string(),
    };
    let mem = match (s.system.ram_used_mb, s.system.ram_total_mb) {
        (Some(u), Some(t)) => format!("{u}/{t}MB"),
        (Some(u), None) => format!("{u}MB"),
        _ => "n/a".to_string(),
    };
    let vram = s.vram_used_mb.map_or_else(|| "n/a".to_string(), |v| format!("{v}MB"));
    format!(
        "speed: fps={} low_1pct={} jitter={}ms p95={}ms hitches={} cpu={}ms gpu={}ms cpu_load={} ram={} vram={} adapter=\"{}\"",
        pct(s.stats.avg_fps),
        pct(s.stats.low_1pct_fps),
        format_args!("{:.2}", s.stats.jitter_ms),
        format_args!("{:.2}", s.stats.p95_delta_ms),
        s.stats.hitches,
        pct(s.cpu_ms),
        pct(s.gpu_ms),
        opt(s.system.cpu_load_pct, "%"),
        mem,
        vram,
        adapter,
    )
}

#[cfg(windows)]
fn filetime_u64(ft: windows_sys::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

/// CPU load since the previous call and physical RAM use now. Returns `None`
/// values where the system call fails or no previous CPU sample exists.
pub fn system_sample() -> SystemSample {
    #[cfg(windows)]
    {
        use std::sync::OnceLock;
        use windows_sys::Win32::Foundation::FILETIME;
        use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        use windows_sys::Win32::System::Threading::GetSystemTimes;

        static PREV: OnceLock<Mutex<Option<(u64, u64, u64)>>> = OnceLock::new();
        let mut out = SystemSample::default();

        // SAFETY: plain structures the API fills in.
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        let ok = unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } != 0;
        if ok {
            let now = (filetime_u64(idle), filetime_u64(kernel), filetime_u64(user));
            let slot = PREV.get_or_init(|| Mutex::new(None));
            let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(prev) = *guard {
                let d_idle = now.0.saturating_sub(prev.0);
                let d_kernel = now.1.saturating_sub(prev.1);
                let d_user = now.2.saturating_sub(prev.2);
                let total = d_kernel.saturating_add(d_user);
                if total > 0 {
                    let busy = total.saturating_sub(d_idle);
                    out.cpu_load_pct = Some((busy as f64 * 100.0 / total as f64).clamp(0.0, 100.0));
                }
            }
            *guard = Some(now);
        }

        // SAFETY: a sized structure the API fills in.
        let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
        m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
        if unsafe { GlobalMemoryStatusEx(&mut m) } != 0 {
            out.ram_total_mb = Some(m.ullTotalPhys / (1024 * 1024));
            out.ram_used_mb = Some(m.ullTotalPhys.saturating_sub(m.ullAvailPhys) / (1024 * 1024));
        }
        out
    }
    #[cfg(not(windows))]
    {
        SystemSample::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cadence_is_thirty_seconds() {
        assert_eq!(LOG_INTERVAL_SECS, 30.0);
        assert!(!due(0.0));
        assert!(!due(29.9));
        assert!(due(30.0));
        assert!(due(61.0));
    }

    #[test]
    fn stats_compute_fps_low_jitter_and_hitches() {
        // 100 intervals of 10 ms, two of 40 ms: 102 frames over 1.08 s.
        let mut v = vec![10_000u32; 100];
        v.push(40_000);
        v.push(40_000);
        let s = stats(&v, 1.08);
        assert!((s.avg_fps - 94.444).abs() < 0.01, "{}", s.avg_fps);
        // Slowest 1% = 2 frames (ceil(1.02)): both 40 ms -> 25 fps.
        assert!((s.low_1pct_fps - 25.0).abs() < 0.01, "{}", s.low_1pct_fps);
        // Deltas: 100 zero, one 30 ms step -> jitter 30/101 ms.
        assert!((s.jitter_ms - 30.0 / 101.0).abs() < 0.001, "{}", s.jitter_ms);
        assert!((s.p95_delta_ms - 0.0).abs() < 0.01, "{}", s.p95_delta_ms);
        // Median 10 ms; only the two 40 ms frames exceed 20 ms.
        assert_eq!(s.hitches, 2);
        assert_eq!(stats(&[], 1.0), SpeedStats::default());
    }

    #[test]
    fn line_has_stable_keys_and_handles_missing_values() {
        let line = format_line(&SpeedSample {
            adapter: Some("Radeon RX 7800 XT".into()),
            stats: SpeedStats { avg_fps: 60.0, low_1pct_fps: 48.2, jitter_ms: 1.2, p95_delta_ms: 3.4, hitches: 2 },
            cpu_ms: 4.2,
            gpu_ms: 8.1,
            vram_used_mb: Some(6210),
            system: SystemSample { cpu_load_pct: Some(23.4), ram_used_mb: Some(9140), ram_total_mb: Some(32768) },
        });
        assert_eq!(
            line,
            "speed: fps=60.0 low_1pct=48.2 jitter=1.20ms p95=3.40ms hitches=2 cpu=4.2ms gpu=8.1ms cpu_load=23% ram=9140/32768MB vram=6210MB adapter=\"Radeon RX 7800 XT\""
        );
        let empty = format_line(&SpeedSample::default());
        assert!(empty.contains("cpu_load=n/a ram=n/a vram=n/a adapter=\"unknown\""), "{empty}");
    }
}
