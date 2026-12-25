//! Admission for optional static depth backups. Live depth is never evicted.
//! The live maps and the backups share the shadow pool. What textures, models
//! or the frame's own buffers hold does not matter here. Only phones, and a
//! draw that names an overall budget, also count everything else.
use crate::cascades::{Action, CASCADES};
use serde_json::{Value, json};

const MIB: usize = 1024 * 1024;
const NAMES: [&str; CASCADES] = ["near", "far", "distant0", "distant1", "detail"];
type Mask = [bool; CASCADES];

#[derive(Clone, Copy, Debug, Default)]
pub struct Budget {
    requested: Option<u32>,
    target: usize,
    base: usize,
    layer: usize,
    limit: usize,
    /// Free bytes a new layer needs beside itself. The overall count moves
    /// with streaming, the live maps almost never do.
    slack: usize,
}
impl Budget {
    /// What the pool leaves beside its live maps. `total` adds the overall
    /// budget in MiB and everything counted against it.
    pub fn pooled(
        requested: Option<u32>,
        pool: usize,
        live: usize,
        total: Option<(u32, usize)>,
        side: u32,
    ) -> Self {
        let own = Self {
            requested: None,
            target: pool,
            base: live,
            layer: (side as usize).pow(2) * 4,
            limit: pool.saturating_sub(live),
            slack: 0,
        };
        let tight = total.map(|(mib, base)| Self::new(None, Some(mib), false, base, side));
        let mut out = match tight {
            Some(t) if t.limit < own.limit => t,
            _ => own,
        };
        if let Some(v) = requested {
            out.requested = requested;
            out.limit = (v as usize).saturating_mul(MIB);
        }
        out
    }
    pub fn new(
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
            slack: MIB,
        }
    }
}

#[derive(Default)]
pub struct Policy {
    budget: Budget,
    // Decaying count of refreshes that actually could reuse static depth.
    // An off-cadence cascade ages just like one whose casters stopped moving.
    demand: [f32; CASCADES],
    owners: Mask,
    capacity: usize,
    builds: u64,
    hits: u64,
    patches: u64,
    bypasses: u64,
    evictions: u64,
    full: u64,
}

impl Policy {
    pub fn owners(&self) -> Mask {
        self.owners
    }
    /// Decide all ownership before recording any draws. A dormant backup may
    /// stay while there is space, but can never trigger an allocation.
    pub fn assign(&mut self, budget: Budget, enabled: Mask, want: Mask) -> Mask {
        let old = self.owners;
        self.budget = budget;
        let mut slots = (budget.limit / budget.layer).min(CASCADES);
        // Give a new layer a little room to grow. Release it immediately if
        // streaming, resolution, or another view puts us over budget.
        if budget.requested.is_none()
            && slots > self.capacity
            && budget.limit - slots * budget.layer < budget.slack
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
    pub fn record(&mut self, actions: [Action; CASCADES]) {
        for action in actions {
            match action {
                Action::BuildStaticAndCompose => self.builds += 1,
                Action::ComposeOverStatic => self.hits += 1,
                Action::PatchStaticAndCompose => self.patches += 1,
                Action::Full => self.full += 1,
                Action::Skip => {}
            }
        }
    }
    pub fn report(&self, bytes: usize) -> Value {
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
            "usedBytes":bytes, "layers":layers, "hits":self.hits, "builds":self.builds, "patches":self.patches,
            "bypasses":self.bypasses, "fullDraws":self.full, "evictions":self.evictions,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tier::Tier;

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
    fn the_pool_holds_every_copy_whatever_else_is_on_the_card() {
        for tier in [Tier::Standard, Tier::High, Tier::Ultra, Tier::Compact, Tier::Mobile] {
            let side = tier.sun_shadow();
            let layer = (side as usize).pow(2) * 4;
            let atlas = (tier.local_shadow_atlas() as usize).pow(2) * 4;
            // The atlas at its largest, with its own static copy.
            let full = 5 * layer + 2 * atlas;
            let mut p = Policy::default();
            let budget = Budget::pooled(None, tier.shadow_pool(), full, None, side);
            assert_eq!(p.assign(budget, ALL, ALL), ALL, "{tier:?}");
            assert_eq!(p.report(5 * layer)["memoryBudgetBytes"], tier.shadow_pool());
        }
        // A pool cut to the live maps keeps none and draws them whole.
        let mut p = Policy::default();
        assert_eq!(p.assign(Budget::pooled(None, 80 * MIB, 90 * MIB, None, 2048), ALL, ALL), [false; CASCADES]);
        assert_eq!(p.assign(Budget::pooled(None, 122 * MIB, 90 * MIB, None, 2048), ALL, ALL), [true, true, false, false, false]);
        // A phone gives way when everything together nears its total.
        let phone = |base| Budget::pooled(None, 72 * MIB, 24 * MIB, Some((192, base)), 1024);
        assert_eq!(p.assign(phone(100 * MIB), ALL, ALL), ALL);
        assert_eq!(p.assign(phone(185 * MIB), ALL, ALL), [true, false, false, false, false]);
        assert_eq!(p.assign(phone(300 * MIB), ALL, ALL), [false; CASCADES]);
        // A fixed cap wins over both.
        assert_eq!(p.assign(Budget::pooled(Some(80), 0, 0, Some((1, 0)), 2048), ALL, ALL), ALL);
        assert_eq!(p.report(80 * MIB)["mode"], "fixed");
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
