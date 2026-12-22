//! Separate graphics memory pools for textures, detailed geometry and
//! shadows, sized from the quality tier and capped to a share of the card.
//!
//! A pool never borrows from another and never gives way to one. When the
//! three do not fit the memory the card offers, all three shrink by the same
//! factor, so what one of them holds has no effect on the others. The frame's
//! own buffers follow the output resolution. They are counted, not limited.
use crate::tier::{RenderBudgets, Tier};
use serde_json::{Value, json};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

/// Share of the memory a program may use that the pools take together at
/// most. The rest is for the frame's buffers, probes, particles and the driver.
const SHARE: f64 = 0.7;
/// The same where the processor and other programs use the same memory.
const SHARED_MEMORY_SHARE: f64 = 0.35;
/// Polls without pressure before a pool that was cut grows again.
const CALM: u32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Discrete,
    /// Shares the processor's memory.
    Integrated,
    /// Apple silicon: shared too, but one processor with a fast GPU.
    Unified,
    Software,
    Unknown,
}

/// What the graphics card offers, as far as the driver says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Card {
    pub kind: Kind,
    /// Bytes the card has, or the recommended working set on Metal.
    pub total: Option<u64>,
    /// Bytes the operating system lets this program hold now.
    pub budget: Option<u64>,
    /// Bytes the driver counts for this program now.
    pub used: Option<u64>,
    /// Where the numbers come from.
    pub source: &'static str,
}

impl Card {
    pub fn unknown(kind: Kind) -> Self {
        Self { kind, total: None, budget: None, used: None, source: "none" }
    }
    /// The memory pool limits are measured against.
    fn available(&self) -> Option<u64> {
        match (self.total, self.budget) {
            (Some(t), Some(b)) => Some(t.min(b)),
            (t, b) => t.or(b),
        }
        .filter(|v| *v > 0)
    }
    fn shared(&self) -> bool {
        matches!(self.kind, Kind::Integrated | Kind::Unified)
    }
    /// The tier for this card, and why. Speed is not known here: automatic
    /// resolution answers for a card that has memory and little speed. Tiers
    /// go by the card's size, not by what is free, so another program does
    /// not change the picture's quality from one start to the next.
    pub fn choose(&self) -> (Tier, &'static str) {
        let at_least = |gib: f64| self.total.is_some_and(|t| t as f64 >= gib * GIB as f64);
        // The driver reports a little less than the size on the box.
        match self.kind {
            Kind::Software => (Tier::Compact, "software renderer"),
            _ if self.total.is_none() => (Tier::Standard, "unknown graphics memory"),
            Kind::Discrete if at_least(11.) => (Tier::Ultra, "graphics card with 12 GB or more"),
            Kind::Discrete if at_least(5.5) => (Tier::High, "graphics card with 6 GB or more"),
            Kind::Discrete if at_least(2.7) => (Tier::Standard, "graphics card with 3 GB or more"),
            Kind::Unified if at_least(40.) => (Tier::Ultra, "unified memory for 40 GB or more of graphics"),
            Kind::Unified if at_least(20.) => (Tier::High, "unified memory for 20 GB or more of graphics"),
            Kind::Integrated | Kind::Unified | Kind::Unknown if at_least(2.7) => (Tier::Standard, "graphics share the computer's memory"),
            _ => (Tier::Compact, "little graphics memory"),
        }
    }
    pub fn report(&self) -> Value {
        json!({
            "kind": match self.kind {
                Kind::Discrete => "discrete", Kind::Integrated => "integrated", Kind::Unified => "unified",
                Kind::Software => "software", Kind::Unknown => "unknown",
            },
            "totalBytes": self.total, "budgetBytes": self.budget, "usedBytes": self.used, "source": self.source,
        })
    }
}

/// The tier for this project on this card, who chose it, and why.
pub fn choose(project: &world::Project, card: &Card, max_tex_2d: u32) -> (Tier, &'static str, &'static str) {
    if let Some(named) = project.game.budgets.as_ref().and_then(|b| b.named_tier()) {
        return (Tier::from_render_tier(named), "project", "named by the project");
    }
    let (mut tier, mut reason) = card.choose();
    // A total written for a smaller tier keeps that tier. The pools of a
    // larger one would be cut to a fraction of what they are meant to hold.
    while matches!(tier, Tier::Ultra | Tier::High) {
        let asked = tier.resolve(project, max_tex_2d);
        if fit(&asked, None) == asked {
            break;
        }
        tier = if tier == Tier::Ultra { Tier::High } else { Tier::Standard };
        reason = "largest tier within the project's gpuBudgetMiB";
    }
    (tier, "card", reason)
}

/// Pool limits for the memory at hand: what the tier and project ask for,
/// shrunk by one common factor when together they exceed their share.
pub fn fit(asked: &RenderBudgets, card: Option<&Card>) -> RenderBudgets {
    let mut out = *asked;
    let share = if card.is_some_and(Card::shared) { SHARED_MEMORY_SHARE } else { SHARE };
    // An overall number set by the project counts like a card of that size.
    let project = asked.total_set.then(|| u64::from(asked.gpu_budget_mib) * MIB).map(|b| b as f64 * SHARE);
    let room = card.and_then(Card::available).map(|b| b as f64 * share);
    let room = match (room, project) {
        (Some(a), Some(b)) => a.min(b),
        (a, b) => match a.or(b) {
            Some(v) => v,
            None => return out,
        },
    };
    let asked_bytes = (asked.texture_pool + asked.geometry_budget + asked.shadow_pool) as f64;
    if asked_bytes > room {
        let factor = room / asked_bytes;
        let cut = |v: usize| (v as f64 * factor) as usize;
        out.texture_pool = cut(asked.texture_pool);
        out.geometry_budget = cut(asked.geometry_budget);
        out.shadow_pool = cut(asked.shadow_pool);
    }
    out.virtual_cache_bytes = out.virtual_cache_bytes.min(out.texture_pool);
    out
}

/// The most everything outside the pools may hold before automatic resolution
/// makes the frame's buffers smaller, and what is counted against it.
pub fn rest(limits: &RenderBudgets, card: Option<&Card>, pools_used: usize) -> usize {
    let total = limits.gpu_budget_mib as usize * MIB as usize;
    if limits.tier.compact() || limits.total_set {
        // Phones are the likeliest to run out, and a project that names a
        // total means a total: here the pools count too.
        return total.saturating_sub(pools_used);
    }
    let pools = limits.texture_pool + limits.geometry_budget + limits.shadow_pool;
    match card.and_then(Card::available) {
        // The card has what it has. Keep the pools' room free.
        Some(b) => (b as f64 * 0.95) as usize - pools.min((b as f64 * 0.95) as usize),
        None => total,
    }
}

/// Follows the operating system's budget. Limits fall at once, because a
/// program over its budget has its memory moved out and stutters. They rise
/// again only after a calm stretch, so two programs cannot trade back and
/// forth.
#[derive(Default)]
pub struct Watch {
    calm: u32,
    pub cuts: u64,
    pub raises: u64,
}
impl Watch {
    /// New limits when the pools should change, else `None`.
    pub fn poll(&mut self, asked: &RenderBudgets, live: &RenderBudgets, card: &Card) -> Option<RenderBudgets> {
        let next = fit(asked, Some(card));
        let sum = |b: &RenderBudgets| b.texture_pool + b.geometry_budget + b.shadow_pool;
        let (now, then) = (sum(&next) as f64, sum(live) as f64);
        if now < then * 0.97 {
            self.calm = 0;
            self.cuts += 1;
            return Some(next);
        }
        // All the way back always counts. In between, only a real gain.
        if next != *live && (now > then * 1.1 || now > then && sum(&next) == sum(asked)) {
            self.calm += 1;
            if self.calm >= CALM {
                self.calm = 0;
                self.raises += 1;
                return Some(next);
            }
        } else {
            self.calm = 0;
        }
        None
    }
}

/// The renderer's pool limits over its lifetime.
pub struct Pools {
    /// What the tier and project ask for, before the card has its say.
    pub asked: RenderBudgets,
    pub card: Option<Card>,
    /// `player`, `project`, `card` or `default`.
    pub source: &'static str,
    pub reason: &'static str,
    pub watch: Watch,
    #[cfg(not(target_arch = "wasm32"))]
    pub probe: crate::card::Probe,
    #[cfg(not(target_arch = "wasm32"))]
    pub polled: f64,
    /// The frame that last drew from a geometry pool of a new size.
    pub resized: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(kind: Kind, gib: f64) -> Card {
        let bytes = Some((gib * GIB as f64) as u64);
        Card { kind, total: bytes, budget: bytes, used: Some(0), source: "test" }
    }
    fn budgets(tier: Tier, rendering: Value) -> RenderBudgets {
        let mut p = world::fixtures::example();
        p.game.budgets = Some(serde_json::from_value(json!({"rendering": rendering})).unwrap());
        tier.resolve(&p, 16384)
    }
    fn mib(b: &RenderBudgets) -> [usize; 3] {
        [b.texture_pool, b.geometry_budget, b.shadow_pool].map(|v| v >> 20)
    }

    #[test]
    fn cards_pick_a_tier_by_kind_and_size() {
        for (card, tier) in [
            (card(Kind::Discrete, 15.99), Tier::Ultra),
            (card(Kind::Discrete, 11.7), Tier::Ultra),
            (card(Kind::Discrete, 7.8), Tier::High),
            (card(Kind::Discrete, 5.8), Tier::High),
            (card(Kind::Discrete, 3.9), Tier::Standard),
            (card(Kind::Discrete, 1.9), Tier::Compact),
            // An integrated GPU stays at the browser's tier, whatever it may borrow.
            (card(Kind::Integrated, 16.), Tier::Standard),
            (card(Kind::Integrated, 0.5), Tier::Compact),
            (card(Kind::Unified, 5.3), Tier::Standard),
            (card(Kind::Unified, 27.), Tier::High),
            (card(Kind::Unified, 96.), Tier::Ultra),
            (Card::unknown(Kind::Discrete), Tier::Standard),
            (Card::unknown(Kind::Unknown), Tier::Standard),
            (Card::unknown(Kind::Software), Tier::Compact),
        ] {
            assert_eq!(card.choose().0, tier, "{card:?}");
        }
        // A busy card keeps its tier. Only the pools shrink.
        let busy = Card { budget: Some(2 * GIB), ..card(Kind::Discrete, 16.) };
        assert_eq!(busy.choose().0, Tier::Ultra);
    }

    #[test]
    fn pools_fit_their_share_of_the_card_and_shrink_together() {
        let ultra = budgets(Tier::Ultra, json!({}));
        assert_eq!(mib(&fit(&ultra, Some(&card(Kind::Discrete, 16.)))), [3000, 1024, 1152]);
        assert_eq!(fit(&ultra, None), ultra);
        assert_eq!(fit(&ultra, Some(&Card::unknown(Kind::Discrete))), ultra);
        for gib in [1., 2., 4., 6.] {
            for kind in [Kind::Discrete, Kind::Integrated] {
                let cut = fit(&ultra, Some(&card(kind, gib)));
                let share = if kind == Kind::Discrete { SHARE } else { SHARED_MEMORY_SHARE };
                let sum = mib(&cut).iter().sum::<usize>() as f64;
                assert!(sum <= gib * 1024. * share && sum > gib * 1024. * share - 4., "{kind:?} {gib}: {sum}");
                // The same factor for each pool.
                let factors = [
                    cut.texture_pool as f64 / ultra.texture_pool as f64,
                    cut.geometry_budget as f64 / ultra.geometry_budget as f64,
                    cut.shadow_pool as f64 / ultra.shadow_pool as f64,
                ];
                assert!(factors.iter().all(|f| (f - factors[0]).abs() < 1e-6));
                assert!(cut.virtual_cache_bytes <= cut.texture_pool);
            }
        }
        // Every chosen tier fits the smallest card that gets it.
        for (kind, gib) in [(Kind::Discrete, 11.), (Kind::Discrete, 5.5), (Kind::Discrete, 2.7), (Kind::Unified, 40.), (Kind::Unified, 20.), (Kind::Integrated, 3.)] {
            let c = card(kind, gib);
            let asked = budgets(c.choose().0, json!({}));
            assert_eq!(fit(&asked, Some(&c)), asked, "{kind:?} {gib}");
        }
    }

    #[test]
    fn a_project_total_caps_the_pools_and_a_large_one_leaves_them() {
        let old = budgets(Tier::Standard, json!({"gpuBudgetMiB": 2048}));
        assert_eq!(mib(&fit(&old, None)), [600, 128, 288]);
        let tight = budgets(Tier::Standard, json!({"gpuBudgetMiB": 256}));
        let cut = fit(&tight, None);
        assert!(mib(&cut).iter().sum::<usize>() <= 180);
        // The smaller of the card and the project counts.
        assert_eq!(fit(&tight, Some(&card(Kind::Discrete, 16.))), cut);
        let named = budgets(Tier::Ultra, json!({"texturePoolMiB": 200, "shadowPoolMiB": 700}));
        assert_eq!(mib(&fit(&named, Some(&card(Kind::Discrete, 16.)))), [200, 1024, 700]);
    }

    #[test]
    fn a_named_tier_wins_and_an_old_total_keeps_the_tier_it_was_written_for() {
        let big = card(Kind::Discrete, 16.);
        let pick = |raw: Value| {
            let mut p = world::fixtures::example();
            p.game.budgets = (!raw.is_null()).then(|| serde_json::from_value(raw).unwrap());
            let (tier, source, _) = choose(&p, &big, 16384);
            (tier, source)
        };
        assert_eq!(pick(Value::Null), (Tier::Ultra, "card"));
        assert_eq!(pick(json!({"target": "native"})), (Tier::Ultra, "card"));
        assert_eq!(pick(json!({"rendering": {"tier": "standard"}})), (Tier::Standard, "project"));
        assert_eq!(pick(json!({"profile": "desktop"})), (Tier::High, "project"));
        assert_eq!(pick(json!({"rendering": {"gpuBudgetMiB": 2048}})), (Tier::Standard, "card"));
        assert_eq!(pick(json!({"rendering": {"gpuBudgetMiB": 4096}})), (Tier::High, "card"));
        assert_eq!(pick(json!({"rendering": {"gpuBudgetMiB": 8192}})), (Tier::Ultra, "card"));
        assert_eq!(pick(json!({"rendering": {"gpuBudgetMiB": 64}})), (Tier::Standard, "card"));
        assert_eq!(pick(json!({"rendering": {"virtualCacheMiB": 256}})), (Tier::Ultra, "card"));
    }

    #[test]
    fn the_frame_never_takes_a_pools_room() {
        let mb = |v: usize| v >> 20;
        let standard = budgets(Tier::Standard, json!({}));
        // The browser: pools have their own room, so filling them changes nothing.
        assert_eq!(mb(rest(&standard, None, 0)), 384);
        assert_eq!(mb(rest(&standard, None, 500 << 20)), 384);
        // Phones and projects that name a total still count everything.
        let compact = budgets(Tier::Compact, json!({}));
        assert_eq!(mb(rest(&compact, None, 50 << 20)), 142);
        let named = budgets(Tier::Standard, json!({"gpuBudgetMiB": 512}));
        assert_eq!(mb(rest(&named, None, 100 << 20)), 412);
        // A card: whatever the full pools leave.
        let c = card(Kind::Discrete, 16.);
        let ultra = budgets(Tier::Ultra, json!({}));
        let left = rest(&ultra, Some(&c), 0);
        assert_eq!(left, rest(&ultra, Some(&c), 3 << 30));
        assert_eq!(mb(left), (16. * 1024. * 0.95) as usize - 5176);
        let tiny = card(Kind::Discrete, 0.001);
        assert!(rest(&ultra, Some(&tiny), 0) < 1 << 20);
    }

    #[test]
    fn a_lower_system_budget_cuts_at_once_and_returns_after_a_calm_stretch() {
        let asked = budgets(Tier::Ultra, json!({}));
        let full = card(Kind::Discrete, 16.);
        let low = Card { budget: Some(4 * GIB), ..full };
        let mut watch = Watch::default();
        assert_eq!(watch.poll(&asked, &asked, &full), None);
        let cut = watch.poll(&asked, &asked, &low).unwrap();
        assert!(mib(&cut).iter().sum::<usize>() <= 2868);
        assert_eq!(watch.poll(&asked, &cut, &low), None);
        // A wobble of a few percent changes nothing, in either direction.
        for b in [4.05, 3.95, 4.1] {
            let wobble = Card { budget: Some((b * GIB as f64) as u64), ..full };
            for _ in 0..30 {
                assert_eq!(watch.poll(&asked, &cut, &wobble), None, "{b}");
            }
        }
        // A budget that comes and goes never reaches the calm stretch.
        for k in 0..60 {
            let c = if k % 5 == 4 { &low } else { &full };
            assert_eq!(watch.poll(&asked, &cut, c), None);
        }
        let back = (0..CALM + 1).find_map(|_| watch.poll(&asked, &cut, &full)).unwrap();
        assert_eq!((back, watch.cuts, watch.raises), (asked, 1, 1));
    }
}
