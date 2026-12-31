//! The 8 GB VRAM pressure guard. On a card whose budget is under 9 GiB
//! (8 GB cards and smaller), high-cost modes stay inside the card:
//!
//! - Neural Rendering steps its model resolution down one notch at a time
//!   while the card is near its target for a sustained time ([`nr_scale`]).
//!   It steps back up after a calm stretch. Rank reruns happen after 30
//!   tight frames and 15 seconds of calm at 60 fps.
//! - FSR picks FSR 3.1 instead of FSR 4 for a new context ([`fsr_version`]).
//!   FSR 3.1 takes less card memory on an 8 GB card. `BWCOMPAT_FSR_VERSION`
//!   overrides the pick (`3`, `4`, `auto` or a provider name).
//!
//! The guard never changes the saved setting. When the budget is unknown no
//! guard runs.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};

/// Card budgets under this are 8 GB cards and smaller (an 8 GB card reports
/// about 6.5 to 7.5 GiB; a 10 GB card reports about 9.3 GiB).
pub(crate) const SMALL_BUDGET: u64 = 9 << 30;
/// Frames in a row near the target before Neural Rendering steps down.
const TIGHT_FRAMES: u32 = 30;
/// Frames in a row with room to spare before it steps back up (about 15 s
/// at 60 fps).
const CALM_FRAMES: u32 = 900;

/// Whether this card budget gets the 8 GB guard. Zero is unknown.
pub(crate) fn small_card(budget: u64) -> bool {
    budget != 0 && budget < SMALL_BUDGET
}

/// One notch step state for Neural Rendering.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stepper {
    pub(crate) step: u8,
    tight: u32,
    calm: u32,
}

impl Stepper {
    /// Feeds one frame. Returns true when the step changed.
    pub(crate) fn observe(&mut self, small: bool, tight: bool, most: u8) -> bool {
        if !small {
            let changed = self.step != 0;
            *self = Stepper::default();
            return changed;
        }
        if self.step > most {
            self.step = most;
            return true;
        }
        if tight {
            self.calm = 0;
            self.tight = self.tight.saturating_add(1);
            if self.tight >= TIGHT_FRAMES && self.step < most {
                self.step += 1;
                self.tight = 0;
                return true;
            }
        } else {
            self.tight = 0;
            if self.step > 0 {
                self.calm = self.calm.saturating_add(1);
                if self.calm >= CALM_FRAMES {
                    self.step -= 1;
                    self.calm = 0;
                    return true;
                }
            }
        }
        false
    }
}

static NR: Mutex<Stepper> = Mutex::new(Stepper { step: 0, tight: 0, calm: 0 });
/// The frame last observed, so one frame steps at most once.
static NR_FRAME: AtomicU64 = AtomicU64::new(u64::MAX);

/// The lowest neural rendering scale the guard steps down to.
const NR_FLOOR: f32 = 0.25;
/// How far one guard notch lowers the requested scale.
const NR_NOTCH: f32 = 0.25;

/// How many notches the guard can lower `requested` before it reaches
/// [`NR_FLOOR`].
fn notches(requested: f32) -> u8 {
    if requested <= NR_FLOOR {
        0
    } else {
        (((requested - NR_FLOOR) / NR_NOTCH).ceil() as u8).max(1)
    }
}

/// The Neural Rendering scale after the guard.
pub(crate) fn nr_scale(requested: f32) -> f32 {
    let Some(fig) = crate::cardmem::figures() else {
        return requested;
    };
    let most = notches(requested);
    let small = small_card(fig.budget);
    let tight = fig.budget != 0 && fig.used > fig.target();
    let frame = crate::frame::current();
    let mut st = NR.lock().unwrap_or_else(PoisonError::into_inner);
    if NR_FRAME.load(Relaxed) != frame {
        NR_FRAME.store(frame, Relaxed);
        let before = st.step;
        if st.observe(small, tight, most) {
            let scale = stepped(requested, st.step);
            if st.step > before {
                tracing::info!(
                    requested = format_args!("{:.0}%", requested * 100.0),
                    scale = format_args!("{:.0}%", scale * 100.0),
                    step = st.step,
                    "VRAM guard: 8 GB card under pressure; neural rendering stepped down"
                );
                crate::dlss::log_state("nr_vram_guard_step_down");
            } else if st.step > 0 {
                tracing::info!(
                    scale = format_args!("{:.0}%", scale * 100.0),
                    step = st.step,
                    "VRAM guard: room again; neural rendering stepped back up"
                );
                crate::dlss::log_state("nr_vram_guard_step_up");
            } else {
                tracing::info!("VRAM guard: neural rendering back at its set resolution");
                crate::dlss::log_state("nr_vram_guard_clear");
            }
        }
    }
    let step = st.step.min(most);
    stepped(requested, step)
}

/// The scale `step` notches below `requested`, on the 5% grid Neural
/// Rendering offers, never below [`NR_FLOOR`].
fn stepped(requested: f32, step: u8) -> f32 {
    let target = (requested - NR_NOTCH * f32::from(step)).max(NR_FLOOR);
    ((target * 20.0).round() / 20.0).clamp(NR_FLOOR, requested)
}

/// Clears the Neural Rendering guard when NR is turned off.
pub(crate) fn reset_nr() {
    let mut st = NR.lock().unwrap_or_else(PoisonError::into_inner);
    *st = Stepper::default();
    NR_FRAME.store(u64::MAX, Relaxed);
}

/// How many notches down Neural Rendering is now (0 when not guarded).
pub(crate) fn nr_step() -> u8 {
    NR.lock().unwrap_or_else(PoisonError::into_inner).step
}

/// The FSR provider version a new context asks for, or `None` for the
/// runtime's own pick. `env` is `BWCOMPAT_FSR_VERSION`.
pub(crate) fn fsr_version(offered: &[(u64, String)], budget: u64, env: Option<&str>) -> Option<u64> {
    let asked = env.map(str::trim).filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("auto"));
    if let Some(want) = asked {
        let lower = want.to_ascii_lowercase();
        let prefix = match lower.as_str() {
            "3" | "fsr3" | "3.1" | "fsr3.1" => Some("3."),
            "4" | "fsr4" | "4.1" | "fsr4.1" => Some("4."),
            _ => None,
        };
        return offered
            .iter()
            .find(|(_, name)| {
                name.eq_ignore_ascii_case(&lower)
                    || prefix.is_some_and(|p| name.starts_with(p))
                    || name.to_ascii_lowercase().starts_with(&format!("{lower}."))
            })
            .map(|(id, _)| *id);
    }
    if !small_card(budget) {
        return None;
    }
    // Only step down when a newer (FSR 4) provider is also offered.
    if !offered.iter().any(|(_, name)| name.starts_with("4.")) {
        return None;
    }
    offered.iter().find(|(_, name)| name.starts_with("3.")).map(|(id, _)| *id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_cards_under_nine_gib_get_the_guard() {
        assert!(!small_card(0), "unknown budget never guards");
        assert!(small_card(7 << 30), "an 8 GB card");
        assert!(small_card(6 << 30), "a 6 GB card");
        assert!(!small_card(10 << 30), "a 10 GB card");
        assert!(!small_card(16 << 30));
    }

    #[test]
    fn stepper_defaults_off_and_steps_down_only_on_small_sustained_cards() {
        let mut st = Stepper::default();
        // Large card: never steps.
        for _ in 0..200 {
            assert!(!st.observe(false, true, 3));
        }
        assert_eq!(st.step, 0);
        // Small card under pressure: steps on the 30th tight frame.
        for _ in 1..TIGHT_FRAMES {
            assert!(!st.observe(true, true, 3));
        }
        assert!(st.observe(true, true, 3));
        assert_eq!(st.step, 1);
        // An occasional calm frame resets the tight run.
        st.observe(true, false, 3);
        for _ in 1..TIGHT_FRAMES {
            assert!(!st.observe(true, true, 3));
        }
        assert!(st.observe(true, true, 3));
        assert_eq!(st.step, 2);
        // Steps back up after the calm stretch.
        for _ in 1..CALM_FRAMES {
            assert!(!st.observe(true, false, 3));
        }
        assert!(st.observe(true, false, 3));
        assert_eq!(st.step, 1);
        // A larger card clears the step.
        assert!(st.observe(false, false, 3));
        assert_eq!(st.step, 0);
    }

    #[test]
    fn step_never_goes_past_the_smallest_scale() {
        let mut st = Stepper::default();
        for _ in 0..TIGHT_FRAMES * 5 {
            st.observe(true, true, 3);
        }
        assert_eq!(st.step, 3);
        assert!(!st.observe(true, true, 3));
        // Requested 50%: only one notch is possible.
        let mut st = Stepper::default();
        for _ in 0..TIGHT_FRAMES {
            st.observe(true, true, 1);
        }
        assert_eq!(st.step, 1);
        assert_eq!(stepped(0.5, 1), 0.25);
        assert_eq!(stepped(1.0, 1), 0.75);
        assert_eq!(stepped(1.0, 2), 0.5);
        assert_eq!(stepped(0.25, 3), 0.25);
    }

    #[test]
    fn fsr_steps_down_to_fsr3_on_8gb_and_env_overrides() {
        let offered = vec![(10, "4.1.1".to_owned()), (20, "3.1.4".to_owned())];
        assert_eq!(fsr_version(&offered, 7 << 30, None), Some(20), "8 GB picks 3.1");
        assert_eq!(fsr_version(&offered, 12 << 30, None), None, "12 GB keeps the runtime pick");
        assert_eq!(fsr_version(&offered, 7 << 30, Some("auto")), Some(20));
        assert_eq!(fsr_version(&offered, 7 << 30, Some("4")), Some(10), "env forces FSR 4");
        assert_eq!(fsr_version(&offered, 7 << 30, Some("fsr4")), Some(10));
        assert_eq!(fsr_version(&offered, 12 << 30, Some("3")), Some(20), "env forces FSR 3.1");
        assert_eq!(fsr_version(&offered, 12 << 30, Some("3.1.4")), Some(20));
        let only4 = vec![(10, "4.1.1".to_owned())];
        assert_eq!(fsr_version(&only4, 7 << 30, None), None, "no 3.x offered: runtime pick");
        assert_eq!(fsr_version(&only4, 7 << 30, Some("3")), None);
    }
}
