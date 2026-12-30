//! Two-lane pipeline scheduling policy.
//!
//! Pipeline work goes into two lanes: a fast hydration lane that only reads
//! ready blobs from disk, and a cold compile lane that runs the driver
//! compiler at `BELOW_NORMAL` priority. Cold work is ranked P0 (asked for or
//! previously drawn), P1 (shadows and other known graphics work) and P2
//! (predicted or related pipelines). [`Plan::for_topology`] splits worker
//! slots across the lanes and ranks from the CPU topology.

/// The lane a pipeline job belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// Reads an already-written blob from disk.
    Hydrate,
    /// Translates or asks the driver compiler to build a pipeline.
    Compile,
}

/// Priority rank of cold compilation work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    P0,
    P1,
    P2,
}

/// Worker split for the two lanes, scaled by CPU topology.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Workers reserved for the fast blob hydration lane.
    pub hydrate_threads: usize,
    /// Cold compile workers per priority rank: P0, P1, P2.
    pub compile_threads: [usize; 3],
}

impl Plan {
    /// Splits `logical` processors (with `physical` cores) between the two
    /// lanes. P0 takes about half the cold lanes, P1 about a third and P2
    /// gets the remainder on larger machines; tiny machines skip P2.
    pub fn for_topology(logical: usize, physical: usize) -> Self {
        let logical = logical.max(2);
        let physical = physical.clamp(1, logical);
        let hydrate_threads = if logical >= 12 && physical >= 6 { 2 } else { 1 };
        let compile = logical.saturating_sub(hydrate_threads).max(1);
        let p0 = (compile + 1) / 2;
        let p1 = if compile > 2 { (compile - p0 + 1) / 2 } else { compile - p0 };
        let mut p2 = compile.saturating_sub(p0 + p1);
        if physical < 4 || logical <= 6 {
            p2 = 0;
        }
        Self { hydrate_threads, compile_threads: [p0, p1, p2] }
    }

    /// Total worker slots the plan expects.
    pub fn total(&self) -> usize {
        self.hydrate_threads + self.compile_threads.iter().sum::<usize>()
    }
}

/// Lanes that hydrate blobs: worker index 1 up to `hydrate_threads`.
pub fn is_hydrate_worker(worker: usize, plan: &Plan) -> bool {
    worker >= 1 && worker < 1 + plan.hydrate_threads
}

/// The lane for a pipeline job, from whether its blob is already on disk.
pub fn lane_for_blob(on_disk: bool) -> Lane {
    if on_disk { Lane::Hydrate } else { Lane::Compile }
}

/// Ranks a cold pipeline. `tier` follows the preload order: 1 drawn (P0),
/// 2 shadow, 3 other (P1), 4 predicted and 5 related (P2); unranked
/// (tier 0) is P2. A pipeline a draw asked for is always P0.
pub fn rank(requested: bool, tier: u8) -> Priority {
    if requested || tier == 1 {
        Priority::P0
    } else if tier == 2 || tier == 3 {
        Priority::P1
    } else {
        Priority::P2
    }
}

/// The priority band of a cold compile worker: the first
/// `compile_threads[0]` compile workers are P0, the next
/// `compile_threads[1]` are P1 and the rest P2. Hydrate-lane workers have
/// no cold band (`None`).
pub fn compile_worker_rank(worker: usize, plan: &Plan) -> Option<Priority> {
    if is_hydrate_worker(worker, plan) {
        return None;
    }
    let index = if worker == 0 { 0 } else { worker.saturating_sub(plan.hydrate_threads) };
    let [p0, p1, _] = plan.compile_threads;
    Some(if index < p0 {
        Priority::P0
    } else if index < p0 + p1 {
        Priority::P1
    } else {
        Priority::P2
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_scales_with_cpu_topology() {
        let small = Plan::for_topology(4, 2);
        assert_eq!(small.hydrate_threads, 1);
        assert_eq!(small.compile_threads, [2, 1, 0]);
        assert_eq!(small.total(), 4);

        let eight = Plan::for_topology(8, 4);
        assert_eq!(eight.hydrate_threads, 1);
        assert_eq!(eight.compile_threads, [4, 2, 1]);
        assert_eq!(eight.total(), 8);

        let hybrid = Plan::for_topology(16, 8);
        assert_eq!(hybrid.hydrate_threads, 2);
        assert_eq!(hybrid.compile_threads, [7, 4, 3]);
        assert_eq!(hybrid.total(), 16);

        let six_threads = Plan::for_topology(6, 3);
        assert_eq!(six_threads.compile_threads[2], 0, "small machines skip P2");
    }

    #[test]
    fn hydrate_lane_is_worker_one_and_up_on_larger_machines() {
        let small = Plan::for_topology(6, 3);
        assert!(!is_hydrate_worker(0, &small));
        assert!(is_hydrate_worker(1, &small));
        assert!(!is_hydrate_worker(2, &small));
        let large = Plan::for_topology(16, 8);
        assert!(is_hydrate_worker(1, &large));
        assert!(is_hydrate_worker(2, &large));
        assert!(!is_hydrate_worker(3, &large));
    }

    #[test]
    fn ranks_follow_demand_and_preload_tier() {
        assert_eq!(rank(true, 5), Priority::P0);
        assert_eq!(rank(false, 1), Priority::P0);
        assert_eq!(rank(false, 2), Priority::P1);
        assert_eq!(rank(false, 3), Priority::P1);
        assert_eq!(rank(false, 4), Priority::P2);
        assert_eq!(rank(false, 5), Priority::P2);
        assert_eq!(rank(false, 0), Priority::P2);
        assert_eq!(lane_for_blob(true), Lane::Hydrate);
        assert_eq!(lane_for_blob(false), Lane::Compile);
    }

    #[test]
    fn compile_workers_split_into_priority_bands_by_topology() {
        let hybrid = Plan::for_topology(16, 8);
        let ranks: Vec<_> = (0..hybrid.total()).map(|w| compile_worker_rank(w, &hybrid)).collect();
        assert_eq!(ranks[0], Some(Priority::P0));
        assert_eq!(ranks[1], None, "worker one hydrates");
        assert_eq!(ranks[2], None, "worker two hydrates on 16 threads");
        let count = |want: Option<Priority>| ranks.iter().filter(|&&r| r == want).count();
        assert_eq!(count(None), hybrid.hydrate_threads);
        assert_eq!(count(Some(Priority::P0)), hybrid.compile_threads[0]);
        assert_eq!(count(Some(Priority::P1)), hybrid.compile_threads[1]);
        assert_eq!(count(Some(Priority::P2)), hybrid.compile_threads[2]);

        let small = Plan::for_topology(4, 2);
        assert_eq!(compile_worker_rank(0, &small), Some(Priority::P0));
        assert_eq!(compile_worker_rank(1, &small), None);
        assert_eq!(compile_worker_rank(2, &small), Some(Priority::P0));
        assert_eq!(compile_worker_rank(3, &small), Some(Priority::P1));
        // Warm-start workers past the plan still compile cold.
        assert_eq!(compile_worker_rank(12, &small), Some(Priority::P2));
    }
}
