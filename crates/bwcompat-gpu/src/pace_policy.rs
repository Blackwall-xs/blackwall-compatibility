//! Present pacing policy (issue #5): fixed-grid present authorisation, refresh
//! lock, frame latency 1|2, menu frame cap, and logged proof.
//!
//! # The policy
//!
//! - **Fixed grid.** Each hand-over to the screen is authorised on a fixed
//!   cadence grid: a present that arrives early is authorised at its deadline,
//!   and one that arrives late is authorised on arrival with the next deadline
//!   counted from there. Every present is at least one cadence after the
//!   previous authorised one, so a stall never makes a catch-up burst.
//! - **Refresh lock.** When a fixed refresh and an exact rate are known, the
//!   cadence is locked to a whole number of refreshes if the nearest whole
//!   number is within 1/16 of a refresh.
//! - **Origin pace wait.** The layer learns the work from the frame origin to
//!   the present (`work_ns`) and the tick hold in [`crate::tickhold`] sleeps
//!   no longer than the latest start that still meets the next deadline.
//! - **Flip-wait settle.** A flip wait returns only when the card is done with
//!   the presents that the latency mode asks for: all presents handed over
//!   (frame latency 1), or all but the one still in flight (frame latency 2,
//!   so the CPU records frame n+1 while the GPU draws frame n).
//! - **Menu cap and frame generation.** The menu frame cap is separate from
//!   the gameplay cap and only makes the cadence longer. Generated frames and
//!   tearing presents are not held by the grid, so frame generation keeps its
//!   own cadence.
//! - **Proof.** Every 240 presents the layer logs how many frame steps were
//!   within 0.5 ms of the cadence and the frame-start to present latency
//!   (median and 95th percentile).
//!
//! Environment: `BWCOMPAT_PRESENT_POLICY=0` disables the grid, the origin hold
//! and the settle wait; `BWCOMPAT_FRAME_LATENCY=1|2` selects the latency mode
//! (default 1); `BWCOMPAT_MENU_FPS=<n>` sets the menu frame cap (off when
//! unset). The pacing design follows the reference engines studied for this
//! work (GPL-3.0-or-later); the implementation is original.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::pacing::Refresh;

/// A frame step counts as on cadence when it is within this of it (0.5 ms).
const STEP_TOLERANCE_NS: u64 = 500_000;
/// Samples kept for each proof window.
const WINDOW: usize = 600;
/// Authorised presents between two proof lines.
const LOG_EVERY: u64 = 240;
/// Safety margin added to the learned work at the origin pace wait.
const ORIGIN_MARGIN_NS: u64 = 200_000;
/// One new work sample in this many decides the learned work.
const WORK_SMOOTH: u64 = 8;
/// A work sample longer than this is a load or a pause, not the frame's work.
const WORK_SAMPLE_MAX_NS: u64 = 1_000_000_000;
/// The flip wait gives up on the card after this long (a lost completion must
/// not hang the title).
const SETTLE_LIMIT: Duration = Duration::from_millis(40);
/// Present submissions kept for the settle wait.
const MAX_IN_FLIGHT: usize = 32;
/// Spin tail of the grid wait.
const GRID_TAIL: Duration = Duration::from_micros(400);

/// Frame latency mode (`display.frame_latency` 1|2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Latency {
    /// The flip wait waits until the card is done with the last present.
    One,
    /// The flip wait waits until the card is done with the present before the
    /// one in flight: the CPU records frame n+1 while the GPU draws frame n.
    Two,
}

/// Parses `BWCOMPAT_FRAME_LATENCY`: only "2" selects mode 2.
pub(crate) fn parse_latency(raw: Option<&str>) -> Latency {
    if raw.map(str::trim) == Some("2") { Latency::Two } else { Latency::One }
}

fn latency_mode() -> Latency {
    static MODE: OnceLock<Latency> = OnceLock::new();
    *MODE.get_or_init(|| {
        let mode = parse_latency(std::env::var("BWCOMPAT_FRAME_LATENCY").ok().as_deref());
        if mode == Latency::Two {
            tracing::info!("present pacing: frame_latency=2 (the flip wait leaves the newest present in flight)");
        }
        mode
    })
}

/// A fixed cadence grid for present authorisation.
///
/// `next_ns` is the earliest time the next present may be handed over. An
/// early present is authorised at its deadline and the grid moves one cadence
/// on, so the rate stays exact even when a sleep wakes late. A late present is
/// authorised on arrival and the next deadline counts from there, so there is
/// no catch-up burst after a stall.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Grid {
    cadence_ns: u64,
    next_ns: u64,
    started: bool,
}

/// What [`Grid::authorise`] decided for one present.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Slot {
    /// When the present is authorised, in the caller's nanosecond clock.
    pub at_ns: u64,
    /// How long the caller must wait before handing the present over.
    pub wait_ns: u64,
    /// True when the present arrived after its deadline (on arrival).
    pub late: bool,
}

impl Grid {
    pub(crate) const fn new(cadence_ns: u64) -> Self {
        Self { cadence_ns, next_ns: 0, started: false }
    }

    pub(crate) fn reset(&mut self) {
        self.started = false;
        self.next_ns = 0;
    }

    pub(crate) fn set_cadence(&mut self, cadence_ns: u64) {
        if self.cadence_ns != cadence_ns {
            self.cadence_ns = cadence_ns;
            self.started = false;
        }
    }

    /// The next deadline, when the grid has started.
    pub(crate) fn next_ns(&self) -> Option<u64> {
        self.started.then_some(self.next_ns)
    }

    /// Authorise a present that arrived at `now_ns`.
    pub(crate) fn authorise(&mut self, now_ns: u64) -> Slot {
        let cadence = self.cadence_ns;
        if cadence == 0 {
            return Slot { at_ns: now_ns, wait_ns: 0, late: false };
        }
        if !self.started {
            self.started = true;
            self.next_ns = now_ns.saturating_add(cadence);
            return Slot { at_ns: now_ns, wait_ns: 0, late: false };
        }
        if now_ns < self.next_ns {
            let at = self.next_ns;
            self.next_ns = at.saturating_add(cadence);
            Slot { at_ns: at, wait_ns: at - now_ns, late: false }
        } else {
            self.next_ns = now_ns.saturating_add(cadence);
            Slot { at_ns: now_ns, wait_ns: 0, late: true }
        }
    }
}

/// Lock `interval` to a whole number of refreshes when a fixed refresh is
/// known (`exact`) and the nearest whole multiple is within 1/16 of a
/// refresh. Returns the cadence to use and its refresh count (0: unchanged).
pub(crate) fn refresh_lock(interval: Duration, refresh: Option<Refresh>, exact: bool) -> (Duration, u32) {
    let Some(refresh) = refresh.filter(|r| exact && r.num != 0 && r.den != 0) else {
        return (interval, 0);
    };
    let interval_ns = interval.as_nanos();
    let period_scaled = u128::from(refresh.den) * 1_000_000_000;
    let num = u128::from(refresh.num);
    let k = ((interval_ns * num + period_scaled / 2) / period_scaled).max(1);
    let locked_ns = (k * period_scaled) / num;
    let diff = locked_ns.abs_diff(interval_ns);
    // Within 1/16 of one refresh period (period_scaled / num).
    if diff * 16 * num > period_scaled {
        return (interval, 0);
    }
    let Ok(locked_ns) = u64::try_from(locked_ns) else {
        return (interval, 0);
    };
    let Ok(k) = u32::try_from(k) else {
        return (interval, 0);
    };
    (Duration::from_nanos(locked_ns), k)
}

/// The gameplay cadence with the independent menu cap applied: the menu cap
/// can only make the cadence longer, never shorter.
pub(crate) fn cadence_with_menu(gameplay_ns: u64, menu_open: bool, menu_ns: u64) -> u64 {
    if menu_open { gameplay_ns.max(menu_ns) } else { gameplay_ns }
}

/// How many presents the flip wait must see finished in this latency mode.
pub(crate) fn pending_before_submit(in_flight: usize, mode: Latency) -> usize {
    match mode {
        Latency::One => in_flight,
        Latency::Two => in_flight.saturating_sub(1),
    }
}

/// True when `step` is within 0.5 ms of `cadence`.
pub(crate) fn step_on_time(step_ns: u64, cadence_ns: u64) -> bool {
    step_ns.abs_diff(cadence_ns) <= STEP_TOLERANCE_NS
}

fn disabled() -> bool {
    static OFF: OnceLock<bool> = OnceLock::new();
    *OFF.get_or_init(|| {
        std::env::var("BWCOMPAT_PRESENT_POLICY").ok().is_some_and(|v| {
            matches!(v.trim().to_ascii_lowercase().as_str(), "0" | "off" | "false" | "no")
        })
    })
}

fn menu_cap_ns() -> u64 {
    static NS: OnceLock<u64> = OnceLock::new();
    *NS.get_or_init(|| {
        std::env::var("BWCOMPAT_MENU_FPS")
            .ok()
            .and_then(|v| v.trim().parse::<u32>().ok())
            .filter(|&f| (1..=1000).contains(&f))
            .map_or(0, |f| 1_000_000_000 / u64::from(f))
    })
}

/// Whether a title menu is open. The menu frame cap applies while it is, and
/// generated frames pause while it is (the frame-generation paths check it).
static MENU_OPEN: AtomicBool = AtomicBool::new(false);

/// Sets whether a title menu is open for the menu frame cap and the frame
/// generation pause guard.
pub(crate) fn set_menu_open(open: bool) {
    MENU_OPEN.store(open, Ordering::Relaxed);
}

/// Whether a title menu is open for the menu frame cap and frame-generation
/// pause guard.
pub(crate) fn menu_open() -> bool {
    MENU_OPEN.load(Ordering::Relaxed) || crate::overlay::menu_shown()
}

struct State {
    grid: Grid,
    /// The actual time the last present was handed over (0: none).
    last_present_ns: u64,
    last_cadence_ns: u64,
    /// The time the last frame origin token was issued (0: none).
    last_origin_ns: u64,
    /// Learned work from the frame origin to the present, in nanoseconds.
    work_ns: u64,
    /// On-cadence flags of the frame steps in this window.
    steps: VecDeque<bool>,
    /// Frame-start to present latencies of this window, in microseconds.
    latencies: VecDeque<u32>,
    window_count: u64,
    late_steps: u64,
    held_ns: u64,
    /// Present submission numbers handed to the card and not yet done.
    in_flight: VecDeque<u64>,
}

impl State {
    const fn new() -> Self {
        Self {
            grid: Grid::new(0),
            last_present_ns: 0,
            last_cadence_ns: 0,
            last_origin_ns: 0,
            work_ns: 0,
            steps: VecDeque::new(),
            latencies: VecDeque::new(),
            window_count: 0,
            late_steps: 0,
            held_ns: 0,
            in_flight: VecDeque::new(),
        }
    }
}

static STATE: Mutex<State> = Mutex::new(State::new());
static SETTLE: Condvar = Condvar::new();

fn lock() -> std::sync::MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn base() -> Instant {
    static BASE: OnceLock<Instant> = OnceLock::new();
    *BASE.get_or_init(Instant::now)
}

fn now_ns() -> u64 {
    u64::try_from(base().elapsed().as_nanos()).unwrap_or(u64::MAX)
}

fn instant_of(ns: u64) -> Instant {
    base() + Duration::from_nanos(ns)
}

/// The frame-origin event gave the title its frame token: remember when the
/// frame started for the start-to-present latency proof and the origin hold.
pub(crate) fn frame_origin() {
    if disabled() {
        return;
    }
    let now = now_ns();
    lock().last_origin_ns = now;
}

/// Authorise a present just before the swap chain's `Present`. Holds the
/// calling (title) thread until the fixed-grid deadline when the present came
/// early. `generating`: frame generation is active for this present;
/// `tearing`: the present may tear (unsynced).
pub(crate) fn authorise_present(generating: bool, tearing: bool) {
    if disabled() {
        return;
    }
    let interval = crate::frame::paced_interval();
    let (locked, _) = refresh_lock(interval, crate::pacing::refresh(), crate::pacing::refresh_exact());
    let cadence_ns = cadence_with_menu(
        u64::try_from(locked.as_nanos()).unwrap_or(u64::MAX),
        MENU_OPEN.load(Ordering::Relaxed),
        menu_cap_ns(),
    );
    let engaged = !generating && !tearing && cadence_ns != 0;
    let arrived_ns = now_ns();
    let wait_ns = {
        let mut st = lock();
        if !engaged {
            st.grid.reset();
            st.last_present_ns = 0;
            return;
        }
        st.grid.set_cadence(cadence_ns);
        st.grid.authorise(arrived_ns).wait_ns
    };
    if wait_ns > 0 {
        crate::frame::sleep_precise_tail(Duration::from_nanos(wait_ns), GRID_TAIL);
    }
    let actual_ns = now_ns();
    let mut st = lock();
    record(&mut st, actual_ns, arrived_ns, cadence_ns);
}

fn record(st: &mut State, actual_ns: u64, arrived_ns: u64, cadence_ns: u64) {
    if st.last_present_ns != 0 && st.last_cadence_ns == cadence_ns {
        let step = actual_ns.saturating_sub(st.last_present_ns);
        if st.steps.len() >= WINDOW {
            st.steps.pop_front();
        }
        st.steps.push_back(step_on_time(step, cadence_ns));
    }
    st.last_present_ns = actual_ns;
    st.last_cadence_ns = cadence_ns;
    st.window_count += 1;
    st.held_ns = st.held_ns.saturating_add(actual_ns.saturating_sub(arrived_ns));
    if st.last_origin_ns != 0 && actual_ns >= st.last_origin_ns {
        let work = actual_ns - st.last_origin_ns;
        if work <= WORK_SAMPLE_MAX_NS {
            st.work_ns = if st.work_ns == 0 {
                work
            } else {
                (st.work_ns * (WORK_SMOOTH - 1) + work) / WORK_SMOOTH
            };
            if st.latencies.len() >= WINDOW {
                st.latencies.pop_front();
            }
            let us = u32::try_from(work / 1000).unwrap_or(u32::MAX);
            st.latencies.push_back(us);
        }
    }
    if st.window_count >= LOG_EVERY {
        report(st);
    }
}

fn report(st: &mut State) {
    let total = st.steps.len();
    let on = st.steps.iter().filter(|&&b| b).count();
    let share = if total == 0 { 0.0 } else { 100.0 * on as f64 / total as f64 };
    let mut us: Vec<u32> = st.latencies.iter().copied().collect();
    us.sort_unstable();
    let pct = |p: f64| -> f64 {
        if us.is_empty() {
            0.0
        } else {
            let idx = ((us.len() - 1) as f64 * p).round() as usize;
            f64::from(us[idx]) / 1000.0
        }
    };
    let frames = st.window_count;
    let late = st.late_steps;
    let held_ms = st.held_ns as f64 / 1e6 / frames.max(1) as f64;
    let mode = if latency_mode() == Latency::Two { 2 } else { 1 };
    tracing::info!(
        "present pacing: {:.1}% of {} frame steps within 0.5 ms of the cadence; frame start to present median {:.1} ms, 95th {:.1} ms; {} late steps, {:.2} ms held per frame; frame_latency {}",
        share,
        total,
        pct(0.5),
        pct(0.95),
        late,
        held_ms,
        mode
    );
    if let Some(lag) = crate::lag_probe::summary_line() {
        tracing::info!("present pacing: {lag}");
    }
    st.steps.clear();
    st.latencies.clear();
    st.window_count = 0;
    st.late_steps = 0;
    st.held_ns = 0;
}

/// The latest time to begin the next frame's tick so its present still meets
/// the next grid deadline, from the learned origin-to-present work. `None`
/// when the grid or the work is not known yet, or the time is already past.
pub(crate) fn latest_origin_start() -> Option<Instant> {
    if disabled() {
        return None;
    }
    let st = lock();
    let next = st.grid.next_ns()?;
    if st.work_ns == 0 {
        return None;
    }
    let latest = next.saturating_sub(st.work_ns.saturating_add(ORIGIN_MARGIN_NS));
    (latest > now_ns()).then(|| instant_of(latest))
}

/// A present's command list went to the card as submission `number` and its
/// `Present` was called (0: not tracked). Tracked for the flip-wait settle.
pub(crate) fn presented(number: u64) {
    if number == 0 || disabled() {
        return;
    }
    let mut st = lock();
    if st.in_flight.len() >= MAX_IN_FLIGHT {
        st.in_flight.pop_front();
    }
    st.in_flight.push_back(number);
}

/// The card is done with submission `number` (the presents before it on the
/// same queue are done too).
pub(crate) fn landed(number: u64) {
    if number == 0 {
        return;
    }
    let mut st = lock();
    let before = st.in_flight.len();
    st.in_flight.retain(|&n| n > number);
    let changed = st.in_flight.len() != before;
    drop(st);
    if changed {
        SETTLE.notify_all();
    }
}

/// Called after the blocking flip wait, before the frame's submission begins.
/// Waits until the card is done with the presents the latency mode asks for.
pub(crate) fn settle_before_submit() {
    if disabled() {
        return;
    }
    let mode = latency_mode();
    let deadline = Instant::now() + SETTLE_LIMIT;
    let mut st = lock();
    loop {
        let pending = pending_before_submit(st.in_flight.len(), mode);
        if pending == 0 {
            return;
        }
        let now = Instant::now();
        if now >= deadline {
            tracing::warn!(pending, "present pacing: flip wait settle timed out with presents still in flight");
            return;
        }
        let (guard, _) = SETTLE.wait_timeout(st, deadline - now).unwrap_or_else(PoisonError::into_inner);
        st = guard;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: u64 = 1_000_000;
    const FRAME_30: u64 = 1_000_000_000 / 30;

    #[test]
    fn first_present_is_authorised_on_arrival() {
        let mut grid = Grid::new(FRAME_30);
        let slot = grid.authorise(5 * MS);
        assert_eq!(slot, Slot { at_ns: 5 * MS, wait_ns: 0, late: false });
        assert_eq!(grid.next_ns(), Some(5 * MS + FRAME_30));
    }

    #[test]
    fn early_present_waits_for_its_deadline_and_keeps_the_grid_fixed() {
        let mut grid = Grid::new(FRAME_30);
        grid.authorise(0);
        let early = grid.authorise(10 * MS);
        assert_eq!(early.at_ns, FRAME_30);
        assert_eq!(early.wait_ns, FRAME_30 - 10 * MS);
        assert!(!early.late);
        assert_eq!(grid.next_ns(), Some(2 * FRAME_30));
        // A sleep that wakes 1 ms late still authorises at the grid deadline,
        // and the following deadline does not move.
        let next = grid.authorise(FRAME_30 + MS);
        assert_eq!(next.at_ns, 2 * FRAME_30);
        assert_eq!(next.wait_ns, FRAME_30 - MS);
        assert_eq!(grid.next_ns(), Some(3 * FRAME_30));
    }

    #[test]
    fn late_present_is_authorised_on_arrival_and_next_counts_from_there() {
        let mut grid = Grid::new(FRAME_30);
        grid.authorise(0);
        let late = grid.authorise(FRAME_30 + 20 * MS);
        assert_eq!(late, Slot { at_ns: FRAME_30 + 20 * MS, wait_ns: 0, late: true });
        assert_eq!(grid.next_ns(), Some(2 * FRAME_30 + 20 * MS));
        let early = grid.authorise(FRAME_30 + 25 * MS);
        assert_eq!(early.at_ns, 2 * FRAME_30 + 20 * MS);
        assert_eq!(early.wait_ns, FRAME_30 - 5 * MS);
    }

    #[test]
    fn a_stall_never_makes_a_catch_up_burst() {
        let mut grid = Grid::new(FRAME_30);
        grid.authorise(0);
        // The title stood still for a second: one present now, the next one
        // a full cadence later, never in a burst.
        let after_stall = grid.authorise(1_000 * MS);
        assert!(after_stall.late);
        assert_eq!(after_stall.wait_ns, 0);
        let next = grid.authorise(1_000 * MS);
        assert_eq!(next.wait_ns, FRAME_30);
        assert!(!next.late);
        assert_eq!(grid.next_ns(), Some(1_000 * MS + 2 * FRAME_30));
        for _ in 0..20 {
            let now = grid.next_ns().unwrap();
            assert_eq!(grid.authorise(now).wait_ns, 0);
        }
    }

    #[test]
    fn a_cadence_change_restarts_the_grid() {
        let mut grid = Grid::new(FRAME_30);
        grid.authorise(0);
        grid.set_cadence(FRAME_30 / 2);
        let slot = grid.authorise(MS);
        assert_eq!(slot, Slot { at_ns: MS, wait_ns: 0, late: false });
        assert_eq!(grid.next_ns(), Some(MS + FRAME_30 / 2));
    }

    #[test]
    fn zero_cadence_authorises_at_once() {
        let mut grid = Grid::new(0);
        let slot = grid.authorise(42);
        assert_eq!(slot, Slot { at_ns: 42, wait_ns: 0, late: false });
        assert_eq!(grid.next_ns(), None);
    }

    #[test]
    fn refresh_lock_rounds_to_whole_refreshes_within_one_sixteenth() {
        let fps = |f: u64| Duration::from_micros((1_000_000 + f / 2) / f);
        assert_eq!(refresh_lock(fps(30), Some(Refresh::hz(60)), true), (Duration::from_nanos(33_333_333), 2));
        assert_eq!(
            refresh_lock(fps(30), Some(Refresh { num: 60_000, den: 1001 }), true),
            (Duration::from_nanos(33_366_666), 2)
        );
        assert_eq!(refresh_lock(fps(40), Some(Refresh::hz(120)), true), (Duration::from_nanos(25_000_000), 3));
        assert_eq!(
            refresh_lock(fps(24), Some(Refresh { num: 240_000, den: 1001 }), true),
            (Duration::from_nanos(41_708_333), 10)
        );
    }

    #[test]
    fn refresh_lock_keeps_a_cadence_far_from_whole_refreshes() {
        let fps = |f: u64| Duration::from_micros((1_000_000 + f / 2) / f);
        // 35 fps on 60 Hz is 2.86 refreshes: neither 2 nor 3 is within 1/16.
        assert_eq!(refresh_lock(fps(35), Some(Refresh::hz(60)), true), (fps(35), 0));
        // 30 fps on 144 Hz is 4.8 refreshes: 5 is 0.2 refreshes off.
        assert_eq!(refresh_lock(fps(30), Some(Refresh::hz(144)), true), (fps(30), 0));
    }

    #[test]
    fn refresh_lock_needs_an_exact_fixed_refresh() {
        let interval = Duration::from_nanos(FRAME_30);
        assert_eq!(refresh_lock(interval, None, true), (interval, 0));
        assert_eq!(refresh_lock(interval, Some(Refresh::hz(60)), false), (interval, 0));
        assert_eq!(refresh_lock(interval, Some(Refresh { num: 60, den: 0 }), true), (interval, 0));
        assert_eq!(refresh_lock(interval, Some(Refresh { num: 0, den: 1 }), true), (interval, 0));
    }

    #[test]
    fn menu_cap_applies_only_while_a_menu_is_open() {
        let gameplay = 1_000_000_000 / 30;
        let menu = 1_000_000_000 / 60;
        assert_eq!(cadence_with_menu(gameplay, false, menu), gameplay);
        assert_eq!(cadence_with_menu(gameplay, true, menu), gameplay);
        assert_eq!(cadence_with_menu(menu, true, gameplay), gameplay);
        let faster = 1_000_000_000 / 144;
        assert_eq!(cadence_with_menu(faster, true, menu), menu);
        assert_eq!(cadence_with_menu(faster, false, menu), faster);
        // Zero menu cap (off) leaves the gameplay cadence as it is.
        assert_eq!(cadence_with_menu(faster, true, 0), faster);
    }

    #[test]
    fn latency_parses_only_two_as_mode_two() {
        assert_eq!(parse_latency(Some("2")), Latency::Two);
        assert_eq!(parse_latency(Some(" 2 ")), Latency::Two);
        assert_eq!(parse_latency(Some("1")), Latency::One);
        assert_eq!(parse_latency(Some("3")), Latency::One);
        assert_eq!(parse_latency(None), Latency::One);
    }

    #[test]
    fn latency_modes_decide_how_many_presents_stay_in_flight() {
        assert_eq!(pending_before_submit(0, Latency::One), 0);
        assert_eq!(pending_before_submit(1, Latency::One), 1);
        assert_eq!(pending_before_submit(3, Latency::One), 3);
        assert_eq!(pending_before_submit(0, Latency::Two), 0);
        assert_eq!(pending_before_submit(1, Latency::Two), 0);
        assert_eq!(pending_before_submit(2, Latency::Two), 1);
        assert_eq!(pending_before_submit(3, Latency::Two), 2);
    }

    #[test]
    fn menu_cap_is_independent_of_the_gameplay_cap() {
        let menu = 1_000_000_000 / 30;
        let game = FRAME_30;
        assert_eq!(cadence_with_menu(game, false, menu), game);
        assert_eq!(cadence_with_menu(game, true, 0), game);
        assert_eq!(cadence_with_menu(game, true, menu), menu);
        // A menu cap faster than the gameplay cap never shortens the cadence.
        assert_eq!(cadence_with_menu(FRAME_30 * 2, true, FRAME_30), FRAME_30 * 2);
    }

    #[test]
    fn step_tolerance_is_half_a_millisecond() {
        assert!(step_on_time(FRAME_30, FRAME_30));
        assert!(step_on_time(FRAME_30 + 500_000, FRAME_30));
        assert!(step_on_time(FRAME_30 - 500_000, FRAME_30));
        assert!(!step_on_time(FRAME_30 + 500_001, FRAME_30));
        assert!(!step_on_time(FRAME_30 - 500_001, FRAME_30));
    }
}
