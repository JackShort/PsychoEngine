//! M-RENDER: stateful renderer control-plane model exercising:
//! - Sun-cascade dirty-state & static/dynamic split caching (`CascadeCache` + `shadow_cache::Policy`)
//! - Clustered geometry pool residency, HOLD eviction protection & compaction (`residency::Residency`)
//! - Local-shadow quadtree buddy atlas allocator (`shadows::Tiles`)

use art::{Mat4, Vec3, vec3};
use player::verify_hooks::{
    Action, CASCADES, CascadeCache, Demand, DynamicKey, HOLD, LocalShadowTile, LocalShadowTiles,
    Residency, ShadowCacheBudget, ShadowCachePolicy, StaticKey, cascade_matrix,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use tear_host::{
    Choice, CoverRequirement, Failure, Host, HostCtx, Hosts, Sent, Test, TestInfo, World,
    expect_eq,
};

const BUG: &str = "render-skip-dirty-cascade";
const MIB: usize = 1024 * 1024;
const PAGE_SHAPES: [(u32, u32); 6] = [(20, 60), (35, 90), (15, 45), (30, 80), (25, 70), (18, 54)];
const PAGE_STRIDE: usize = 40;
const ATLAS_EDGE: u32 = 1024;
const ATLAS_LARGEST: u32 = 256;
const ATLAS_LEVELS: usize = 4; // 256, 128, 64, 32

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum RenderAction {
    StepShadows {
        static_change_mask: u8,
        dyn_change_mask: u8,
        sun_shift: bool,
        base_mib: u16,
        explicit_cap_mib: Option<u8>,
        offline: bool,
    },
    InvalidateShadows,
    AdmitPage {
        page: u8,
    },
    TouchPages {
        mask: u8,
        advance_frames: u8,
    },
    SetResidencyLimit {
        tight: bool,
    },
    AllocShadowTile {
        level: u8,
    },
    FreeShadowTile,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RenderReply {
    pub op: String,
    pub stale_skipped: bool,
    pub promoted_or_reused: bool,
    pub evicted_protected: bool,
    pub admitted: bool,
    pub compacted: bool,
    pub tile_allocated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RenderSnap {
    pub shadow_layers_allocated: usize,
    pub shadow_budget_slots: usize,
    pub shadow_texture_flag_mismatch: bool,
    pub residency_overlap: bool,
    pub residency_bytes_exact: bool,
    pub residency_resident_count: usize,
    pub quadtree_overlap: bool,
    pub quadtree_texels_conserved: bool,
    pub live_tiles: usize,
}

pub struct RenderApp {
    // Sun cascade cache + policy
    caches: [CascadeCache; CASCADES],
    static_allocated: [bool; CASCADES],
    policy: ShadowCachePolicy,
    scene_gen: u64,
    sun_idx: u32,
    static_hashes: [u64; CASCADES],
    dyn_hashes: [u64; CASCADES],
    last_live_keys: [Option<(StaticKey, DynamicKey)>; CASCADES],
    last_budget_slots: usize,

    // Geometry residency
    residency: Residency,
    demand: Demand,
    frame: u64,
    page_installed: BTreeMap<u32, u64>,

    // Local-shadow quadtree tiles
    tiles: LocalShadowTiles,
    live_tiles: Vec<LocalShadowTile>,

    plant_bug: bool,
}

impl RenderApp {
    fn open_new(ctx: &HostCtx) -> Result<Self, Failure> {
        let total_bytes: usize = PAGE_SHAPES
            .iter()
            .map(|&(v, i)| v as usize * PAGE_STRIDE + i as usize * 4)
            .sum();
        // Budget holds ~half of the pages so eviction & compaction happen frequently.
        let residency = Residency::new(total_bytes / 2, PAGE_STRIDE, &PAGE_SHAPES);
        Ok(Self {
            caches: [CascadeCache::default(); CASCADES],
            static_allocated: [false; CASCADES],
            policy: ShadowCachePolicy::default(),
            scene_gen: 0,
            sun_idx: 0,
            static_hashes: [1, 2, 3, 4, 5],
            dyn_hashes: [10, 20, 30, 40, 50],
            last_live_keys: [None; CASCADES],
            last_budget_slots: CASCADES,
            residency,
            demand: Demand {
                seen: 0,
                needed: vec![0; PAGE_SHAPES.len()],
            },
            frame: 1,
            page_installed: BTreeMap::new(),
            tiles: LocalShadowTiles::new(ATLAS_EDGE, ATLAS_LARGEST, ATLAS_LEVELS),
            live_tiles: Vec::new(),
            plant_bug: ctx.bug.as_deref() == Some(BUG),
        })
    }

    fn execute(&mut self, action: RenderAction) -> Result<RenderReply, Failure> {
        match action {
            RenderAction::StepShadows {
                static_change_mask,
                dyn_change_mask,
                sun_shift,
                base_mib,
                explicit_cap_mib,
                offline,
            } => {
                if sun_shift {
                    self.sun_idx = self.sun_idx.wrapping_add(1);
                }
                let angle = (self.sun_idx as f32) * 0.25;
                let sun = vec3(angle.cos(), 0.75, angle.sin()).normalize();
                for k in 0..CASCADES {
                    if (static_change_mask & (1 << k)) != 0 {
                        self.static_hashes[k] = self.static_hashes[k].wrapping_add(1);
                    }
                    if (dyn_change_mask & (1 << k)) != 0 {
                        self.dyn_hashes[k] = self.dyn_hashes[k].wrapping_add(1);
                    }
                }
                let side = 2048u32;
                let layer_bytes = (side as usize).pow(2) * 4;
                let budget = ShadowCacheBudget::new(
                    explicit_cap_mib.map(u32::from),
                    None,
                    false,
                    usize::from(base_mib) * MIB,
                    side,
                );
                let budget_limit = explicit_cap_mib
                    .map(|m| usize::from(m) * MIB)
                    .unwrap_or_else(|| (384 * MIB).saturating_sub(usize::from(base_mib) * MIB));
                self.last_budget_slots = (budget_limit / layer_bytes).min(CASCADES);

                let mut trial = self.caches;
                let mut want = [false; CASCADES];
                let mut actions = [Action::Skip; CASCADES];
                let mut stale_skipped = false;

                for k in 0..CASCADES {
                    let clip: Mat4 = cascade_matrix(Vec3::ZERO, sun, 32.0 * (k as f32 + 1.0), side, 120.0);
                    let sk = StaticKey::new(clip, sun, self.scene_gen, self.static_hashes[k], 4);
                    let dk = DynamicKey {
                        hash: self.dyn_hashes[k],
                        count: 2,
                    };
                    let mut act = trial[k].decide(sk, dk, false, !offline);
                    if self.plant_bug && k == 0 && (dyn_change_mask & 1) != 0 {
                        act = Action::Skip;
                    }
                    let expected_dirty = self.last_live_keys[k] != Some((sk, dk));
                    if expected_dirty && act == Action::Skip {
                        stale_skipped = true;
                    }
                    if act != Action::Skip {
                        self.last_live_keys[k] = Some((sk, dk));
                    }
                    want[k] = matches!(act, Action::BuildStaticAndCompose | Action::ComposeOverStatic);
                    actions[k] = act;
                }

                let keep = self.policy.assign(budget, [!offline; CASCADES], want);
                for k in 0..CASCADES {
                    if !keep[k] {
                        self.static_allocated[k] = false;
                        trial[k].release_static();
                        if want[k] {
                            actions[k] = Action::Full;
                        }
                    }
                }
                for k in 0..CASCADES {
                    if actions[k] == Action::BuildStaticAndCompose {
                        self.static_allocated[k] = true;
                    }
                }
                self.caches = trial;
                self.policy.record(actions);
                let promoted_or_reused = actions
                    .iter()
                    .any(|&a| matches!(a, Action::BuildStaticAndCompose | Action::ComposeOverStatic));
                Ok(RenderReply {
                    op: "shadows.step".into(),
                    stale_skipped,
                    promoted_or_reused,
                    evicted_protected: false,
                    admitted: false,
                    compacted: false,
                    tile_allocated: false,
                })
            }
            RenderAction::InvalidateShadows => {
                self.scene_gen = self.scene_gen.wrapping_add(1);
                for c in &mut self.caches {
                    c.invalidate();
                }
                self.last_live_keys = [None; CASCADES];
                Ok(RenderReply {
                    op: "shadows.invalidate".into(),
                    stale_skipped: false,
                    promoted_or_reused: false,
                    evicted_protected: false,
                    admitted: false,
                    compacted: false,
                    tile_allocated: false,
                })
            }
            RenderAction::AdmitPage { page } => {
                let p = u32::from(page) % (PAGE_SHAPES.len() as u32);
                let (v, i) = PAGE_SHAPES[p as usize];
                let mut evicted_protected = false;
                let mut admitted = false;
                let mut compacted = false;
                if let Some(adm) = self.residency.admit(p, v, i, self.frame, &self.demand) {
                    admitted = true;
                    compacted = !adm.moves.is_empty();
                    for &ev in &adm.evicted {
                        let inst = self.page_installed.remove(&ev).unwrap_or(0);
                        let last_need = self.demand.needed[ev as usize];
                        if self.demand.seen < inst + HOLD || last_need + HOLD > self.demand.seen {
                            evicted_protected = true;
                        }
                    }
                    self.page_installed.insert(p, self.frame);
                }
                Ok(RenderReply {
                    op: "residency.admit".into(),
                    stale_skipped: false,
                    promoted_or_reused: false,
                    evicted_protected,
                    admitted,
                    compacted,
                    tile_allocated: false,
                })
            }
            RenderAction::TouchPages {
                mask,
                advance_frames,
            } => {
                self.frame += u64::from(advance_frames.max(1));
                self.demand.seen = self.frame;
                for p in 0..PAGE_SHAPES.len() {
                    if (mask & (1 << p)) != 0 {
                        self.demand.needed[p] = self.demand.seen;
                    }
                }
                Ok(RenderReply {
                    op: "residency.touch".into(),
                    stale_skipped: false,
                    promoted_or_reused: false,
                    evicted_protected: false,
                    admitted: false,
                    compacted: false,
                    tile_allocated: false,
                })
            }
            RenderAction::SetResidencyLimit { tight } => {
                let lim = if tight {
                    Some(self.residency.budget / 2)
                } else {
                    None
                };
                self.residency.set_limit(lim);
                let evicted = self.residency.trim(&self.demand);
                let mut evicted_protected = false;
                for ev in evicted {
                    let inst = self.page_installed.remove(&ev).unwrap_or(0);
                    let last_need = self.demand.needed[ev as usize];
                    if self.demand.seen < inst + HOLD || last_need + HOLD > self.demand.seen {
                        evicted_protected = true;
                    }
                }
                Ok(RenderReply {
                    op: "residency.limit".into(),
                    stale_skipped: false,
                    promoted_or_reused: false,
                    evicted_protected,
                    admitted: false,
                    compacted: false,
                    tile_allocated: false,
                })
            }
            RenderAction::AllocShadowTile { level } => {
                let lvl = usize::from(level) % ATLAS_LEVELS;
                let got = self.tiles.take(lvl);
                let ok = got.is_some();
                if let Some(t) = got {
                    self.live_tiles.push(t);
                }
                Ok(RenderReply {
                    op: "tile.alloc".into(),
                    stale_skipped: false,
                    promoted_or_reused: false,
                    evicted_protected: false,
                    admitted: false,
                    compacted: false,
                    tile_allocated: ok,
                })
            }
            RenderAction::FreeShadowTile => {
                if let Some(t) = self.live_tiles.pop() {
                    self.tiles.give(t);
                }
                Ok(RenderReply {
                    op: "tile.free".into(),
                    stale_skipped: false,
                    promoted_or_reused: false,
                    evicted_protected: false,
                    admitted: false,
                    compacted: false,
                    tile_allocated: false,
                })
            }
        }
    }

    fn snapshot(&self) -> RenderSnap {
        let shadow_layers_allocated = self.static_allocated.iter().filter(|&&b| b).count();
        let shadow_texture_flag_mismatch = (0..CASCADES)
            .any(|k| self.static_allocated[k] != self.caches[k].has_static_texture);

        // Verify residency ranges do not overlap and used bytes match exact sum.
        let (cap_v, cap_i) = self.residency.pool();
        let mut v_ranges: Vec<(u32, u32)> = Vec::new();
        let mut i_ranges: Vec<(u32, u32)> = Vec::new();
        let mut sum_bytes = 0usize;
        let mut residency_overlap = false;
        let mut resident_count = 0usize;
        for (_, e) in self.residency.resident() {
            resident_count += 1;
            sum_bytes += e.bytes;
            let ve = e.vertex[0] + e.vertex[1];
            let ie = e.index[0] + e.index[1];
            if ve > cap_v || ie > cap_i {
                residency_overlap = true;
            }
            v_ranges.push((e.vertex[0], ve));
            i_ranges.push((e.index[0], ie));
        }
        v_ranges.sort_unstable();
        i_ranges.sort_unstable();
        if v_ranges.windows(2).any(|w| w[0].1 > w[1].0)
            || i_ranges.windows(2).any(|w| w[0].1 > w[1].0)
        {
            residency_overlap = true;
        }
        let residency_bytes_exact = sum_bytes == self.residency.used();

        // Verify quadtree tiles never overlap and exact texel conservation holds.
        let mut quadtree_overlap = false;
        let mut live_texels = 0u64;
        for (idx, a) in self.live_tiles.iter().enumerate() {
            live_texels += u64::from(a.size).pow(2);
            if a.x + a.size > ATLAS_EDGE || a.y + a.size > ATLAS_EDGE {
                quadtree_overlap = true;
            }
            for b in &self.live_tiles[idx + 1..] {
                let ox = a.x < b.x + b.size && b.x < a.x + a.size;
                let oy = a.y < b.y + b.size && b.y < a.y + a.size;
                if ox && oy {
                    quadtree_overlap = true;
                }
            }
        }
        let quadtree_texels_conserved =
            live_texels + self.tiles.free_texels() == u64::from(ATLAS_EDGE).pow(2);

        RenderSnap {
            shadow_layers_allocated,
            shadow_budget_slots: self.last_budget_slots,
            shadow_texture_flag_mismatch,
            residency_overlap,
            residency_bytes_exact,
            residency_resident_count: resident_count,
            quadtree_overlap,
            quadtree_texels_conserved,
            live_tiles: self.live_tiles.len(),
        }
    }
}

pub struct RenderHost;

impl Host for RenderHost {
    type App = RenderApp;
    type Action = RenderAction;
    type Reply = RenderReply;
    type Snap = RenderSnap;

    fn open(&self, ctx: &HostCtx) -> Result<RenderApp, Failure> {
        RenderApp::open_new(ctx)
    }

    fn act(
        &self,
        app: &mut RenderApp,
        action: RenderAction,
        _ctx: &HostCtx,
    ) -> Result<RenderReply, Failure> {
        app.execute(action)
    }

    fn observe(&self, app: &RenderApp, _ctx: &HostCtx) -> Option<RenderSnap> {
        Some(app.snapshot())
    }
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct RenderState {
    pub saw_shadow_reuse: bool,
    pub saw_page_admit: bool,
    pub saw_tile_alloc: bool,
}

pub struct RendererStateTest;

impl Test for RendererStateTest {
    type State = RenderState;
    type Action = RenderAction;

    fn info(&self) -> TestInfo {
        TestInfo {
            id: "renderer-state".to_owned(),
            description: Some(
                "Sun-cascade dirty-state & static-cache budget policy, geometry pool residency/compaction, and local-shadow quadtree allocator"
                    .to_owned(),
            ),
            max_steps: Some(36),
            bug: Some(BUG.to_owned()),
            services: None,
            hosts: vec!["render".to_owned()],
            concurrency: None,
            allow_pending: None,
            processes: None,
            cover: Some(vec![
                CoverRequirement {
                    label: "shadow-reuse".into(),
                    min_percent: 50.0,
                },
                CoverRequirement {
                    label: "page-admit".into(),
                    min_percent: 60.0,
                },
                CoverRequirement {
                    label: "tile-alloc".into(),
                    min_percent: 60.0,
                },
            ]),
        }
    }

    fn hosts(&self) -> Hosts {
        Hosts::new().host("render", RenderHost)
    }

    fn state(&self) -> RenderState {
        RenderState::default()
    }

    fn choices(&self, w: &World<'_, RenderState>) -> Vec<Choice<RenderAction>> {
        let s = w.step as u8;
        vec![
            // Stable static casters + moving dynamic casters -> promotes & reuses static shadow cache!
            Choice::exact(RenderAction::StepShadows {
                static_change_mask: 0,
                dyn_change_mask: (s % 5) + 1,
                sun_shift: false,
                base_mib: 320 + u16::from(s % 5) * 16,
                explicit_cap_mib: None,
                offline: false,
            })
            .weight(4),
            // Changing static casters / sun / budget caps / offline.
            Choice::exact(RenderAction::StepShadows {
                static_change_mask: (s % 3) + 1,
                dyn_change_mask: 1,
                sun_shift: s % 3 == 0,
                base_mib: 350,
                explicit_cap_mib: if s % 2 == 0 { Some((s % 4) * 16) } else { None },
                offline: s % 7 == 0,
            })
            .weight(2),
            Choice::exact(RenderAction::InvalidateShadows).weight(1),
            Choice::exact(RenderAction::AdmitPage { page: s % 6 }).weight(3),
            Choice::exact(RenderAction::TouchPages {
                mask: s & 0x3f,
                advance_frames: if s % 2 == 0 { 10 } else { 2 },
            })
            .weight(2),
            Choice::exact(RenderAction::SetResidencyLimit { tight: s % 2 == 0 }).weight(1),
            Choice::exact(RenderAction::AllocShadowTile { level: s % 4 }).weight(3),
            Choice::exact(RenderAction::FreeShadowTile).weight(2),
        ]
    }

    fn act(&self, w: &mut World<'_, RenderState>, action: RenderAction) -> Result<(), Failure> {
        w.send("render", action);
        Ok(())
    }

    fn reply(
        &self,
        w: &mut World<'_, RenderState>,
        _sent: &Sent,
        reply: Value,
    ) -> Result<(), Failure> {
        let rep: RenderReply = serde_json::from_value(reply)
            .map_err(|e| Failure::assert("M-RENDER-0@decode", format!("{e}")))?;
        expect_eq!("M-RENDER-1@shadow-stale-never-skipped", rep.stale_skipped, false);
        expect_eq!("M-RENDER-3@residency-hold-protected", rep.evicted_protected, false);
        if rep.promoted_or_reused {
            w.state.saw_shadow_reuse = true;
        }
        if rep.admitted {
            w.state.saw_page_admit = true;
        }
        if rep.tile_allocated {
            w.state.saw_tile_alloc = true;
        }
        Ok(())
    }

    fn check(&self, w: &World<'_, RenderState>) -> Result<(), Failure> {
        let Some(snap_val) = w.snapshot("render") else {
            return Err(Failure::assert("M-RENDER-0@snap", "missing snapshot"));
        };
        let snap: RenderSnap = serde_json::from_value(snap_val.clone())
            .map_err(|e| Failure::assert("M-RENDER-0@snap", format!("{e}")))?;

        if snap.shadow_layers_allocated > snap.shadow_budget_slots {
            return Err(Failure::assert(
                "M-RENDER-2@shadow-budget-bounded",
                format!(
                    "allocated {} layers > budget {} slots",
                    snap.shadow_layers_allocated, snap.shadow_budget_slots
                ),
            ));
        }
        expect_eq!(
            "M-RENDER-2@shadow-texture-flag-consistent",
            snap.shadow_texture_flag_mismatch,
            false
        );
        expect_eq!("M-RENDER-3@residency-no-overlap", snap.residency_overlap, false);
        expect_eq!(
            "M-RENDER-3@residency-bytes-exact",
            snap.residency_bytes_exact,
            true
        );
        expect_eq!("M-RENDER-4@quadtree-no-overlap", snap.quadtree_overlap, false);
        expect_eq!(
            "M-RENDER-4@quadtree-texels-conserved",
            snap.quadtree_texels_conserved,
            true
        );

        if w.state.saw_shadow_reuse {
            w.collect("shadow-reuse");
        }
        if w.state.saw_page_admit {
            w.collect("page-admit");
        }
        if w.state.saw_tile_alloc {
            w.collect("tile-alloc");
        }
        Ok(())
    }
}

pub fn tests() -> Vec<Box<dyn tear_host::ErasedTest>> {
    vec![Box::new(RendererStateTest)]
}
