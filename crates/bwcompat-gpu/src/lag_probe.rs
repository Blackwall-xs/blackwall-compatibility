//! Input-to-display latency probe (compat issue #6).
//!
//! Per frame: the simulation-origin / frame-start time is recorded when the
//! title asks for its frame (`frame.rs` origin), linked to the present's
//! submission number when the frame is presented (`host.rs`), and sampled
//! when the card reports that submission done (`host.rs` landing). The value
//! covers CPU record + queue + GPU draw to the presented image, never the
//! present call alone.
//!
//! `BWCOMPAT_LAG=<file>`: write CSV `ended_qpc,lag_us` per completed frame.
//! When unset every call is one branch and there is no work on the present
//! path. `BWCOMPAT_LAG_TIMEOUT_MS` (default 250): a completion seen later
//! than this after the present is skipped, not sampled.
//!
//! Rolling p50/p95/p99 and worst latency are logged every 240 samples and
//! are available through [`summary_line`] for the benchmark export.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

const RING: usize = 16;
const WINDOW: usize = 600;
const LOG_EVERY: u64 = 240;

#[derive(Clone, Copy, Default)]
struct Entry {
    token: u64,
    number: u64,
    start_qpc: u64,
    shown_qpc: u64,
}

/// Pure token-ring and statistics core, separated for tests.
struct Probe {
    ring: [Entry; RING],
    slots: usize,
    next_token: u64,
    samples: VecDeque<u32>,
    count: u64,
    skipped: u64,
    worst_us: u32,
}

impl Probe {
    fn new() -> Self {
        Self {
            ring: [Entry::default(); RING],
            slots: 0,
            next_token: 1,
            samples: VecDeque::new(),
            count: 0,
            skipped: 0,
            worst_us: 0,
        }
    }

    /// Starts a frame: returns its token and takes the next ring slot.
    fn begin(&mut self, qpc: u64) -> u64 {
        let token = self.next_token;
        self.next_token = self.next_token.wrapping_add(1).max(1);
        let slot = self.slots % RING;
        if self.ring[slot].number != 0 {
            // The slot was still waiting for a completion: it timed out.
            self.skipped += 1;
        }
        self.ring[slot] = Entry { token, number: 0, start_qpc: qpc, shown_qpc: 0 };
        self.slots += 1;
        token
    }

    /// Links the newest unlinked frame to submission `number` at present.
    fn presented(&mut self, number: u64, qpc: u64) {
        if number == 0 {
            return;
        }
        let len = self.slots.min(RING);
        for i in 0..len {
            let slot = (self.slots + RING - 1 - i) % RING;
            let e = &mut self.ring[slot];
            if e.number == 0 && e.token != 0 {
                e.number = number;
                e.shown_qpc = qpc;
                return;
            }
        }
    }

    /// The card is done with submission `number`. Returns `(token, lag_us)`
    /// when the sample is valid; `None` when unknown or past the timeout.
    fn landed(&mut self, number: u64, qpc: u64, freq: u64, timeout_ms: u64) -> Option<(u64, u32)> {
        if number == 0 {
            return None;
        }
        let timeout_qpc = freq / 1000 * timeout_ms.max(1);
        for slot in 0..RING {
            let e = self.ring[slot];
            if e.number != number {
                continue;
            }
            self.ring[slot] = Entry::default();
            if qpc < e.start_qpc || qpc.saturating_sub(e.shown_qpc) > timeout_qpc {
                self.skipped += 1;
                return None;
            }
            let lag_us = ((qpc - e.start_qpc) as u128 * 1_000_000 / freq as u128) as u64;
            let lag_us = u32::try_from(lag_us).unwrap_or(u32::MAX);
            if self.samples.len() >= WINDOW {
                self.samples.pop_front();
            }
            self.samples.push_back(lag_us);
            self.count += 1;
            self.worst_us = self.worst_us.max(lag_us);
            return Some((e.token, lag_us));
        }
        None
    }

    fn percentiles(&self) -> Option<(f64, f64, f64)> {
        if self.samples.is_empty() {
            return None;
        }
        let mut v: Vec<u32> = self.samples.iter().copied().collect();
        v.sort_unstable();
        let at = |p: f64| -> f64 {
            f64::from(v[((v.len() - 1) as f64 * p).round() as usize]) / 1000.0
        };
        Some((at(0.5), at(0.95), at(0.99)))
    }
}

struct Shared {
    probe: Probe,
    writer: Option<std::io::BufWriter<std::fs::File>>,
}

static ON: OnceLock<bool> = OnceLock::new();
static FREQ: OnceLock<u64> = OnceLock::new();
static STATE: Mutex<Option<Shared>> = Mutex::new(None);
static WORST_FIELD: AtomicU64 = AtomicU64::new(0);

fn on() -> bool {
    *ON.get_or_init(|| std::env::var_os("BWCOMPAT_LAG").is_some_and(|v| !v.is_empty()))
}

fn timeout_ms() -> u64 {
    static MS: OnceLock<u64> = OnceLock::new();
    *MS.get_or_init(|| {
        std::env::var("BWCOMPAT_LAG_TIMEOUT_MS")
            .ok()
            .and_then(|v| v.trim().parse::<u64>().ok())
            .filter(|&v| (10..=10_000).contains(&v))
            .unwrap_or(250)
    })
}

fn qpc() -> u64 {
    let mut t = 0i64;
    // SAFETY: a valid pointer to a local counter.
    unsafe { windows_sys::Win32::System::Performance::QueryPerformanceCounter(&mut t) };
    t.max(0) as u64
}

fn freq() -> u64 {
    *FREQ.get_or_init(|| {
        let mut f = 0i64;
        // SAFETY: a valid pointer to a local counter.
        unsafe { windows_sys::Win32::System::Performance::QueryPerformanceFrequency(&mut f) };
        f.max(1) as u64
    })
}

fn with_shared(f: impl FnOnce(&mut Shared)) {
    let mut guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        let mut writer = None;
        if let Some(path) = std::env::var_os("BWCOMPAT_LAG").filter(|v| !v.is_empty()) {
            match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
                Ok(file) => {
                    use std::io::Write;
                    let mut w = std::io::BufWriter::new(file);
                    let len = w.get_ref().metadata().map(|m| m.len()).unwrap_or(0);
                    if len == 0 {
                        let _ = w.write_all(b"ended_qpc,lag_us\n");
                    }
                    writer = Some(w);
                }
                Err(e) => {
                    tracing::warn!(error = %e, "BWCOMPAT_LAG: the file could not be opened; latency samples are not written")
                }
            }
        }
        *guard = Some(Shared { probe: Probe::new(), writer });
    }
    if let Some(shared) = guard.as_mut() {
        f(shared);
    }
}

/// A title frame began at the simulation origin. Call on the origin path.
pub(crate) fn begin_frame() {
    if !on() {
        return;
    }
    let now = qpc();
    with_shared(|s| {
        s.probe.begin(now);
    });
}

/// The frame's present was submitted as `number`.
pub(crate) fn presented(number: u64) {
    if !on() || number == 0 {
        return;
    }
    let now = qpc();
    with_shared(|s| s.probe.presented(number, now));
}

/// The card finished submission `number`: write one latency sample.
pub(crate) fn landed(number: u64) {
    if !on() || number == 0 {
        return;
    }
    let now = qpc();
    let f = freq();
    let timeout = timeout_ms();
    let mut line = None;
    with_shared(|s| {
        if let Some((_token, lag_us)) = s.probe.landed(number, now, f, timeout) {
            if let Some(w) = s.writer.as_mut() {
                use std::io::Write;
                let _ = writeln!(w, "{now},{lag_us}");
                let _ = w.flush();
            }
            WORST_FIELD.store(u64::from(s.probe.worst_us), Ordering::Relaxed);
            if s.probe.count % LOG_EVERY == 0 {
                if let Some((p50, p95, p99)) = s.probe.percentiles() {
                    let worst = s.probe.worst_us;
                    let count = s.probe.count;
                    let skipped = s.probe.skipped;
                    line = Some(format!(
                        "latency probe: {} samples, p50 {:.1} ms, p95 {:.1} ms, p99 {:.1} ms, worst {:.1} ms, {} skipped",
                        count, p50, p95, p99, f64::from(worst) / 1000.0, skipped
                    ));
                }
            }
        }
    });
    if let Some(line) = line {
        tracing::info!("{line}");
    }
}

/// One-line rolling summary for the perf log, or `None` without samples.
pub(crate) fn summary_line() -> Option<String> {
    if !on() {
        return None;
    }
    let guard = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let shared = guard.as_ref()?;
    let (p50, p95, p99) = shared.probe.percentiles()?;
    Some(format!(
        "latency p50 {:.1} ms, p95 {:.1} ms, p99 {:.1} ms, worst {:.1} ms ({} samples, {} skipped)",
        p50,
        p95,
        p99,
        f64::from(shared.probe.worst_us) / 1000.0,
        shared.probe.count,
        shared.probe.skipped
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FREQ: u64 = 1_000_000; // 1 tick = 1 us

    #[test]
    fn sample_covers_begin_to_completion() {
        let mut p = Probe::new();
        p.begin(1_000);
        p.presented(7, 5_000);
        let got = p.landed(7, 12_500, FREQ, 250);
        assert_eq!(got, Some((1, 11_500)));
        assert_eq!(p.count, 1);
        assert_eq!(p.percentiles(), Some((11.5, 11.5, 11.5)));
    }

    #[test]
    fn token_ring_wraps_without_mixing_frames() {
        let mut p = Probe::new();
        for i in 0..40u64 {
            let start = i * 10_000;
            p.begin(start);
            p.presented(100 + i, start + 1_000);
            // Complete every other one a bit later; the rest time out.
            if i % 2 == 0 {
                let got = p.landed(100 + i, start + 5_000 + i, FREQ, 250);
                assert!(got.is_some(), "frame {i}");
            }
        }
        // Frames still without a completion are skipped when their slot is reused.
        assert!(p.skipped > 0);
        assert!(p.count > 0);
        // No entry for an unknown submission.
        assert_eq!(p.landed(123_456, 999_999, FREQ, 250), None);
    }

    #[test]
    fn missing_completion_times_out_and_is_skipped() {
        let mut p = Probe::new();
        p.begin(1_000_000);
        p.presented(3, 1_100_000);
        // 300 ms after the present, past the 250 ms timeout.
        assert_eq!(p.landed(3, 1_400_000, FREQ, 250), None);
        assert_eq!(p.count, 0);
        assert_eq!(p.skipped, 1);
        assert!(p.samples.is_empty());
    }

    #[test]
    fn percentiles_are_sorted_on_the_window() {
        let mut p = Probe::new();
        for i in 0..100u64 {
            let us = i + 1;
            p.begin(0);
            p.presented(1 + i, 1);
            assert!(p.landed(1 + i, us, FREQ, 1_000_000).is_some());
        }
        let (p50, p95, p99) = p.percentiles().unwrap();
        // 100 values 1..=100 us: index round((n-1)*p): p50=50 -> 51 us,
        // p95=94 -> 95 us, p99=98 -> 99 us.
        assert!((p50 - 0.051).abs() < 0.0001);
        assert!((p95 - 0.095).abs() < 0.0001);
        assert!((p99 - 0.099).abs() < 0.0001);
        assert_eq!(p.worst_us, 100);
    }
}
