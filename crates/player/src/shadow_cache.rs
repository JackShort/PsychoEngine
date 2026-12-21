//! Admission for optional static depth backups. Live depth is never evicted.
//! The web host has a tier budget, not a device-wide free-memory counter.
//! Subtract the renderer's current allocations, excluding the pool itself.
use crate::cascades::{Action, CASCADES};
use serde_json::{Value, json};

const MIB: usize = 1024 * 1024;
const NAMES: [&str; CASCADES] = ["near", "far", "distant0", "distant1", "detail"];
type Mask = [bool; CASCADES];

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Budget {
    requested: Option<u32>,
    target: usize,
    base: usize,
    layer: usize,
    limit: usize,
}
impl Budget {
    pub(crate) fn new(
        requested: Option<u32>,
        target_mib: Option<u32>,
        compact: bool,
        base: usize,
        side: u32,
    ) -> Self {
        let mib = |v: u32| (v as usize).saturating_mul(MIB);
        let target = mib(target_mib.unwrap_or(if compact { 192 } else { 384 }));
        let layer = (side as usize).pow(2) * 4;
        // Explicit caps allow controlled comparisons even on a very full device.
        let limit = requested
            .map(mib)
            .unwrap_or_else(|| target.saturating_sub(base));
        Self {
            requested,
            target,
            base,
            layer,
            limit,
        }
    }
}

#[derive(Default)]
pub(crate) struct Policy {
    budget: Budget,
    // Decaying count of refreshes that actually could reuse static depth.
    // An off-cadence cascade ages just like one whose casters stopped moving.
    demand: [f32; CASCADES],
    owners: Mask,
    capacity: usize,
    builds: u64,
    hits: u64,
    bypasses: u64,
    evictions: u64,
    full: u64,
}

impl Policy {
    /// Decide all ownership before recording any draws. A dormant backup may
    /// stay while there is space, but can never trigger an allocation.
    pub(crate) fn assign(&mut self, budget: Budget, enabled: Mask, want: Mask) -> Mask {
        let old = self.owners;
        self.budget = budget;
        let mut slots = (budget.limit / budget.layer).min(CASCADES);
        // Give a new layer a little room to grow. Release it immediately if
        // streaming, resolution, or another view puts us over budget.
        if budget.requested.is_none()
            && slots > self.capacity
            && budget.limit - slots * budget.layer < MIB
        {
            slots -= 1;
        }
        self.capacity = slots;
        let mut ranked = [0usize; CASCADES];
        let mut count = 0;
        for k in 0..CASCADES {
            if !enabled[k] {
                self.demand[k] = 0.;
                continue;
            }
            self.demand[k] = self.demand[k] * 0.94 + if want[k] { 1. } else { 0. };
            if want[k] || old[k] {
                ranked[count] = k;
                count += 1;
            }
        }
        // Stable ties favour the near pair. Give current owners one extra
        // refresh of credit to avoid swapping slots on alternating frames.
        let score = |k: usize| self.demand[k] + if old[k] { 1. } else { 0. };
        ranked[..count].sort_by(|&a, &b| score(b).total_cmp(&score(a)));
        let mut keep = [false; CASCADES];
        for &k in ranked[..count].iter().take(slots) {
            keep[k] = true;
        }
        for k in 0..CASCADES {
            self.evictions += u64::from(old[k] && !keep[k]);
            self.bypasses += u64::from(enabled[k] && want[k] && !keep[k]);
        }
        self.owners = keep;
        keep
    }
    pub(crate) fn record(&mut self, actions: [Action; CASCADES]) {
        for action in actions {
            match action {
                Action::BuildStaticAndCompose => self.builds += 1,
                Action::ComposeOverStatic => self.hits += 1,
                Action::Full => self.full += 1,
                Action::Skip => {}
            }
        }
    }
    pub(crate) fn report(&self, bytes: usize) -> Value {
        let b = self.budget;
        let layers: Vec<_> = NAMES
            .iter()
            .enumerate()
            .filter_map(|(i, name)| self.owners[i].then_some(*name))
            .collect();
        debug_assert_eq!(layers.len() * b.layer, bytes);
        json!({
            "mode":match b.requested { None => "auto", Some(0) => "off", Some(_) => "fixed" },
            "requestedMiB":b.requested,
            "memoryBudgetBytes":b.target,
            "nonCacheBytes":b.base,
            "headroomBytes":b.target.saturating_sub(b.base),
            "budgetBytes":b.limit, "layerBytes":b.layer, "capacity":self.capacity,
            "usedBytes":bytes, "layers":layers, "hits":self.hits, "builds":self.builds,
            "bypasses":self.bypasses, "fullDraws":self.full, "evictions":self.evictions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Mask = [true; CASCADES];

    fn desktop(mib: Option<u32>, base: usize) -> Budget {
        Budget::new(mib, None, false, base * MIB, 2048)
    }

    #[test]
    fn auto_uses_headroom_without_feedback_or_partial_layers() {
        let mut p = Policy::default();
        for _ in 0..120 {
            assert_eq!(
                p.assign(desktop(None, 350), ALL, ALL),
                [true, true, false, false, false]
            );
        }
        assert_eq!(p.capacity, 2);
        assert_eq!(p.evictions, 0);
        assert_eq!(p.report(32 * MIB)["headroomBytes"], 34 * MIB);
        // Under pressure, shrink now; wait for at least one MiB free to regrow.
        assert_eq!(
            p.assign(desktop(None, 353), ALL, ALL),
            [true, false, false, false, false]
        );
        assert_eq!(
            p.assign(desktop(None, 352), ALL, ALL),
            [true, false, false, false, false]
        );
        assert_eq!(
            p.assign(desktop(None, 351), ALL, ALL),
            [true, true, false, false, false]
        );
        assert_eq!(p.assign(desktop(None, 400), ALL, ALL), [false; CASCADES]);
        assert_eq!(p.evictions, 3);
    }

    #[test]
    fn compact_cost_and_explicit_cap_do_not_change_live_resolution() {
        let mut p = Policy::default();
        let compact = Budget::new(None, None, true, 179 * MIB, 1024);
        assert_eq!(
            p.assign(compact, ALL, ALL),
            [true, true, true, false, false]
        );
        assert_eq!(p.report(12 * MIB)["memoryBudgetBytes"], 192 * MIB);
        let host = Budget::new(None, Some(256), false, 239 * MIB, 2048);
        assert_eq!(p.assign(host, ALL, ALL), [true, false, false, false, false]);
        assert_eq!(p.assign(desktop(Some(15), 0), ALL, ALL), [false; CASCADES]);
        assert_eq!(
            p.assign(desktop(Some(16), 0), ALL, ALL),
            [true, false, false, false, false]
        );
        assert_eq!(p.assign(desktop(Some(u32::MAX), 390), ALL, ALL), ALL);
        assert_eq!(p.assign(desktop(Some(0), 0), ALL, ALL), [false; CASCADES]);
        assert_eq!(p.report(0)["mode"], "off");
    }

    #[test]
    fn mobile_uses_exact_fractional_layer_bytes() {
        let mut p = Policy::default();
        // A 768-square depth layer needs 2.25 MiB. The browser accepts only
        // whole MiB caps, so the first useful fixed value is 3.
        for (cap, layers) in [(2, 0), (3, 1), (5, 2), (7, 3), (9, 4), (12, 5)] {
            let budget = Budget::new(Some(cap), None, true, 0, 768);
            p.assign(budget, ALL, ALL);
            assert_eq!(p.capacity, layers);
            assert_eq!(budget.layer, 9 * MIB / 4);
        }
    }

    #[test]
    fn recurring_refreshes_displace_cold_layers_without_ping_pong() {
        let mut p = Policy::default();
        let budget = desktop(Some(16), 0);
        let cold = [false; CASCADES];
        assert_eq!(p.assign(budget, ALL, cold), cold);
        assert!(p.assign(budget, ALL, ALL)[0]);
        for i in 0..100 {
            p.assign(budget, ALL, [i % 4 == 0, false, false, false, true]);
        }
        assert!(p.owners[4]);
        assert_eq!(p.evictions, 1);
        for i in 0..120 {
            p.assign(budget, ALL, [i % 2 == 0, false, false, false, i % 2 != 0]);
        }
        assert_eq!(p.evictions, 1);
        let pair = [true, true, false, false, false];
        assert_eq!(
            p.assign(budget, pair, [false, true, false, false, false]),
            [false, true, false, false, false]
        );
        assert_eq!(p.assign(budget, cold, cold), cold);
        assert_eq!(p.evictions, 3);
    }

    #[test]
    fn counters_distinguish_refresh_hits_skips_and_denials() {
        let mut p = Policy::default();
        p.assign(desktop(Some(32), 0), ALL, [true, true, true, false, false]);
        p.record([
            Action::BuildStaticAndCompose,
            Action::ComposeOverStatic,
            Action::Full,
            Action::Skip,
            Action::Skip,
        ]);
        let r = p.report(32 * MIB);
        assert_eq!(r["layers"], json!(["near", "far"]));
        assert_eq!(r["hits"], 1);
        assert_eq!(r["builds"], 1);
        assert_eq!(r["fullDraws"], 1);
        assert_eq!(r["bypasses"], 1);
    }
}
