//! Diagnostic clocks live entirely outside the serialized simulation. The
//! seven browser ABI boundaries remain stable. A native recorder can split
//! the intervals for attribution without enabling a second browser recorder.
use super::*;
use std::collections::VecDeque;

const HISTORY: usize = 4096;
type Stage = (&'static str, f64, f64);

#[derive(Clone, Copy)]
pub(crate) enum Cut {
    Inputs,
    Perception,
    Changes,
    Queries,
    Poses,
    Navigation,
    Physics,
}

#[derive(Default)]
pub(super) struct History {
    cuts: [f64; 7],
    ticks: VecDeque<(u32, Vec<Stage>)>,
}

impl crate::Scratch {
    #[inline]
    pub(crate) fn mark(&mut self, cut: Cut) {
        if self.profile.capture
            && let Some(now) = self.clock
        {
            self.profile.history.cuts[cut as usize] = now();
        }
    }
}

impl Profiler {
    /// Timings of committed steps in execution order. Each list starts with
    /// the whole tick, followed by non-overlapping [start, end] intervals
    /// in the monotonic clock's milliseconds. Missing stages are absent.
    pub fn ticks(&self) -> impl ExactSizeIterator<Item = (u32, &[Stage])> {
        self.history
            .ticks
            .iter()
            .map(|(tick, rows)| (*tick, rows.as_slice()))
    }

    /// Marker history is independently bounded. Its oldest tick may differ
    /// from the CPU ring's, even when no rejected callbacks are reported.
    pub fn markers(&self) -> impl ExactSizeIterator<Item = &Value> {
        self.metrics.retained()
    }

    pub(crate) fn finish_tick(
        &mut self,
        state: &crate::State,
        start: f64,
        loading: bool,
        [a, b, c, d, e, f, g]: [f64; 7],
    ) {
        let mut phases = Vec::with_capacity(16);
        phases.push(("cpu.tick", start, g));
        phases.push((
            if loading {
                "cpu.levelLoad"
            } else {
                "cpu.dispatch"
            },
            start,
            a,
        ));
        if state.play.is_some() {
            let [input, npc, changes, queries, poses, nav, physics] = self.history.cuts;
            phases.extend([
                ("cpu.prepareInputs", a, input),
                ("cpu.perception", input, npc),
                ("cpu.frame", npc, b),
                ("cpu.script", b, c),
                ("cpu.applyChanges", c, changes),
                ("cpu.queries", changes, queries),
                ("cpu.poses", queries, poses),
                ("cpu.navigation", poses, nav),
                ("cpu.actorChanges", nav, d),
                ("cpu.physics", d, physics),
                ("cpu.locomotion", physics, e),
                ("cpu.commit", e, f),
                ("cpu.trail", f, g),
            ]);
        } else if state.walker.is_some() {
            phases.extend([
                ("cpu.prepareInputs", a, b),
                ("cpu.actions", b, c),
                ("cpu.prepareMovement", c, d),
                ("cpu.movement", d, e),
                ("cpu.interactions", e, f),
                ("cpu.trail", f, g),
            ]);
        } else {
            if b >= a && c >= b && d >= c && (b != 0. || c != 0.) {
                phases.extend([
                    ("cpu.plan", a, b),
                    ("cpu.script", b, c),
                    ("cpu.applyOrders", c, d),
                ]);
            } else {
                phases.push(("cpu.plan", a, d));
            }
            phases.extend([
                ("cpu.navigation", d, e),
                ("cpu.crowd", e, f),
                ("cpu.resolveAndTrail", f, g),
            ]);
        }
        let ticks = &mut self.history.ticks;
        if ticks.len() == HISTORY {
            ticks.pop_front();
        }
        ticks.push_back((state.tick, phases));
    }

    /// Same units, nearest-rank percentiles and noise statistics as the live
    /// frame window. Input order is retained for successive absolute steps.
    pub fn statistics(samples: &[f64], unit: &str) -> Value {
        fn q(sorted: &[f64], p: f64) -> Option<f64> {
            sorted
                .get(((p * sorted.len() as f64).ceil() as usize).saturating_sub(1))
                .copied()
        }
        let mut ordered = samples
            .iter()
            .copied()
            .filter(|x| x.is_finite())
            .collect::<Vec<_>>();
        let n = ordered.len();
        if n == 0 {
            return json!({"unit":unit,"count":0,"unavailable":"No measured samples in this window"});
        }
        let mean = ordered.iter().sum::<f64>() / n as f64;
        let variance = ordered.iter().map(|x| (x - mean) * (x - mean)).sum::<f64>() / n as f64;
        let mut changes = ordered
            .windows(2)
            .map(|v| (v[1] - v[0]).abs())
            .collect::<Vec<_>>();
        ordered.sort_by(f64::total_cmp);
        changes.sort_by(f64::total_cmp);
        let median = q(&ordered, 0.5).unwrap();
        let mut deviations = ordered
            .iter()
            .map(|x| (x - median).abs())
            .collect::<Vec<_>>();
        deviations.sort_by(f64::total_cmp);
        json!({"unit":unit,"count":n,"min":ordered[0],"mean":mean,"p50":median,
            "p95":q(&ordered,0.95),"p99":q(&ordered,0.99),"max":ordered[n-1],
            "variance":variance,"stddev":variance.sqrt(),"mad":q(&deviations,0.5),
            "p95AbsoluteStep":q(&changes,0.95)})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn order_matters_only_for_steps() {
        let s = Profiler::statistics(&[1., 4., 2., 3.], "ms");
        assert_eq!(s["p50"], 2.);
        assert_eq!(s["p99"], 4.);
        assert_eq!(s["variance"], 1.25);
        assert_eq!(s["mad"], 1.);
        assert_eq!(s["p95AbsoluteStep"], 3.);
        assert_eq!(
            Profiler::statistics(&[-4.], "ms")["p95AbsoluteStep"],
            Value::Null
        );
        assert_eq!(Profiler::statistics(&[f64::NAN], "ms")["count"], 0);
    }
}
