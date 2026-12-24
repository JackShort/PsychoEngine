//! Server-Projected Replication:
//! - Declarative visibility redaction (`all | owner | team | serverOnly`)
//! - Spatial hash grid relevancy + optional physics raycast LOS occlusion
//! - Dormancy filtering for unchanged/sleeping entities
//! - Deterministic prioritizer with view-cone, distance, owner boost & starvation accumulation
//! - Per-seat byte-budget packing (QUIC datagram friendly)
//! - Parent-before-child topological dependency ordering (Scene Graph ready)
use super::*;
use codec::{
    BinaryDeltaFrame, BinaryEntityDelta, BinaryEvent, FLAG_ACK_SEQ, FLAG_BASELINE, FLAG_PROJECTED,
    FLAG_REWOUND, encode_delta,
};
use slab::{
    BIT_ANIM, BIT_COMPONENTS, BIT_POS, BIT_ROT, BIT_SCALE, BIT_STYLE, BIT_VIS,
    QuantizedEntity, TickSlab, dequantize_emission, dequantize_opacity, dequantize_pos,
    dequantize_scale, dequantize_tint, unpack_quat_smallest_three,
};
use world::network_view::{
    RelevancyConfig, can_see, effective_component_visibility,
    effective_entity_visibility, entity_team, filter_play_state, hierarchy_depths,
};

/// Deterministic spatial hash grid rebuilt once per tick in `O(entities)`.
pub(super) struct SpatialGrid {
    cell_size: f32,
    cells: BTreeMap<(i32, i32, i32), Vec<u32>>,
}

impl SpatialGrid {
    pub fn build(slab: &TickSlab, cell_size: f32) -> Self {
        let cell_size = cell_size.max(1.0);
        let mut cells: BTreeMap<(i32, i32, i32), Vec<u32>> = BTreeMap::new();
        for (&net_id, ent) in &slab.current {
            let p = ent.world_pos();
            let key = Self::cell_of(p, cell_size);
            cells.entry(key).or_default().push(net_id);
        }
        Self { cell_size, cells }
    }

    #[inline]
    fn cell_of(p: [f32; 3], cell_size: f32) -> (i32, i32, i32) {
        (
            (p[0] / cell_size).floor() as i32,
            (p[1] / cell_size).floor() as i32,
            (p[2] / cell_size).floor() as i32,
        )
    }

    /// Return all entity `net_id`s within `radius` metres of `center`.
    pub fn query_radius(&self, slab: &TickSlab, center: [f32; 3], radius: f32) -> BTreeSet<u32> {
        let r = radius.max(0.0);
        let min_c = Self::cell_of([center[0] - r, center[1] - r, center[2] - r], self.cell_size);
        let max_c = Self::cell_of([center[0] + r, center[1] + r, center[2] + r], self.cell_size);
        let r_sq = r * r;
        let mut out = BTreeSet::new();
        // Guard against enormous cell ranges when radius >> cell_size.
        let span = (i64::from(max_c.0) - i64::from(min_c.0) + 1)
            .saturating_mul(i64::from(max_c.1) - i64::from(min_c.1) + 1)
            .saturating_mul(i64::from(max_c.2) - i64::from(min_c.2) + 1);
        if span > 4096 {
            for (&net_id, ent) in &slab.current {
                let p = ent.world_pos();
                let dx = p[0] - center[0];
                let dy = p[1] - center[1];
                let dz = p[2] - center[2];
                if dx * dx + dy * dy + dz * dz <= r_sq {
                    out.insert(net_id);
                }
            }
            return out;
        }
        for cx in min_c.0..=max_c.0 {
            for cy in min_c.1..=max_c.1 {
                for cz in min_c.2..=max_c.2 {
                    if let Some(list) = self.cells.get(&(cx, cy, cz)) {
                        for &net_id in list {
                            if let Some(ent) = slab.current.get(&net_id) {
                                let p = ent.world_pos();
                                let dx = p[0] - center[0];
                                let dy = p[1] - center[1];
                                let dz = p[2] - center[2];
                                if dx * dx + dy * dy + dz * dz <= r_sq {
                                    out.insert(net_id);
                                }
                            }
                        }
                    }
                }
            }
        }
        out
    }
}

/// Per-seat persistent projection baseline, string table, and starvation accumulator.
#[derive(Clone, Default)]
pub(super) struct SeatProjectionState {
    pub known_names: BTreeSet<u32>,
    pub sent_baselines: BTreeMap<u32, QuantizedEntity>,
    pub sent_components: BTreeMap<u32, BTreeMap<String, Value>>,
    /// Starvation priority accumulator across ticks (ensures no relevant entity is starved under budget saturation).
    pub starvation: BTreeMap<u32, f32>,
    pub last_state_hash: Option<u64>,
    pub last_tick: u32,
    pub total_delivered: u64,
    pub total_deferred: u64,
}

impl SeatProjectionState {
    pub fn reset(&mut self) {
        self.known_names.clear();
        self.sent_baselines.clear();
        self.sent_components.clear();
        self.starvation.clear();
        self.last_state_hash = None;
        self.last_tick = 0;
    }
}

/// Output of projecting a single tick for one seat (or spectator).
#[allow(dead_code)]
pub(super) struct ProjectedPacket {
    pub binary: BinaryDeltaFrame,
    pub json: Value,
    pub projected_digest: String,
    pub selected_ids: Vec<String>,
    pub deferred_ids: Vec<String>,
    pub removed_ids: Vec<String>,
    pub wire_binary_bytes: usize,
}

pub(super) struct ViewerContext<'a> {
    pub client_id: &'a str,
    pub seat: Option<usize>,
    pub generation: u32,
    pub team: Option<&'a str>,
    pub interest: &'a Interest,
    pub ack: u32,
    pub ack_seq: Option<u32>,
    pub ack_tick: Option<u32>,
    pub next_seq: u32,
    pub last_requested: u32,
    pub status: &'a str,
}

/// Minimum seat batch size before [`project_seats_parallel`] spawns worker threads.
pub(super) const PARALLEL_PROJECTION_MIN_SEATS: usize = 8;

/// One seat's disjoint projection parameters and mutable baseline state.
#[allow(dead_code)]
pub(super) struct SeatProjectionJob<'a> {
    pub viewer: ViewerContext<'a>,
    pub state: &'a mut SeatProjectionState,
    pub from_tick: u32,
    pub is_baseline: bool,
    pub rewound: bool,
    pub visible_events: Vec<BinaryEvent>,
    pub clock_json: Option<Value>,
}

fn build_owner_index(cfg: &Config) -> BTreeMap<&str, usize> {
    let mut map = BTreeMap::new();
    for (seat_idx, seat) in cfg.seats.iter().enumerate() {
        for ent_id in &seat.entities {
            map.entry(ent_id.as_str()).or_insert(seat_idx);
        }
    }
    map
}

fn viewer_anchor(
    cfg: &Config,
    state: &State,
    viewer: &ViewerContext<'_>,
) -> ([f32; 3], [f32; 3], Option<String>) {
    // Anchor entity: explicit interest.entity, else first owned entity for this seat.
    let anchor_id = viewer
        .interest
        .entity
        .clone()
        .or_else(|| viewer.seat.and_then(|s| cfg.seats.get(s)?.entities.first().cloned()));
    if let Some(id) = &anchor_id
        && let Some(actor) = pose(state, id)
    {
        let q = glam::Quat::from_array(actor.rotation);
        let fwd = if q.is_finite() && q.length_squared() > 1e-6 {
            (q.normalize() * glam::Vec3::NEG_Z).normalize_or_zero().to_array()
        } else {
            [0.0, 0.0, -1.0]
        };
        return (actor.at, fwd, Some(id.clone()));
    }
    if let Some(c) = viewer.interest.center {
        return (c, [0.0, 0.0, -1.0], None);
    }
    if let Some(play) = &state.play {
        let eye = play.camera.eye;
        let dir = (glam::Vec3::from_array(play.camera.target) - glam::Vec3::from_array(eye))
            .normalize_or_zero()
            .to_array();
        return (eye, dir, None);
    }
    ([0.0, 0.0, 0.0], [0.0, 0.0, -1.0], None)
}

fn filter_entity_components(
    project: &Project,
    ent: &QuantizedEntity,
    owner: Option<usize>,
    target_team: Option<&str>,
    viewer: &ViewerContext<'_>,
) -> BTreeMap<String, Value> {
    let mut out = BTreeMap::new();
    for (comp_name, val) in &ent.components {
        let vis = effective_component_visibility(project, &ent.id, comp_name);
        if can_see(vis, owner, target_team, viewer.seat, viewer.team) {
            out.insert(comp_name.clone(), val.clone());
        }
    }
    out
}

fn is_occluded(
    state: &State,
    terrain: Option<&world::Terrain>,
    observer: [f32; 3],
    target: [f32; 3],
    eye_height: f32,
    observer_id: Option<&str>,
    target_id: &str,
) -> bool {
    let (Some(play), Some(terrain)) = (&state.play, terrain) else {
        return false;
    };
    if play.physics.is_empty() {
        return false;
    }
    let o = glam::Vec3::from_array(observer) + glam::Vec3::Y * eye_height;
    let t = glam::Vec3::from_array(target) + glam::Vec3::Y * eye_height;
    let diff = t - o;
    let dist = diff.length();
    if dist < 0.3 {
        return false;
    }
    let dir = diff / dist;
    let q = world::physics::PhysicsQuery::Ray {
        origin: o.to_array(),
        direction: dir.to_array(),
        distance: dist,
        filter: world::physics::QueryFilter {
            ignore: observer_id.map(str::to_owned),
            sensors: false,
            terrain: true,
            limit: 4,
            ..Default::default()
        },
    };
    let Ok(hits) = play.physics.query(terrain, &q) else {
        return false;
    };
    hits.iter()
        .any(|h| h.id != target_id && Some(h.id.as_str()) != observer_id && h.distance + 0.25 < dist)
}

fn effective_relevancy(cfg: &Config, project: &Project) -> RelevancyConfig {
    cfg.relevancy
        .clone()
        .or_else(|| {
            project
                .game
                .play
                .as_ref()
                .and_then(|p| p.network.as_ref())
                .and_then(|n| n.relevancy.clone())
        })
        .unwrap_or_default()
}

/// Build a projected baseline or incremental delta for one seat (or spectator),
/// updating `seat_state` with what was emitted under the byte budget.
#[allow(clippy::too_many_arguments)]
pub(super) fn project_for_seat(
    cfg: &Config,
    project: &Project,
    run: &Run,
    slab: &TickSlab,
    grid: &SpatialGrid,
    viewer: &ViewerContext<'_>,
    seat_state: &mut SeatProjectionState,
    from_tick: u32,
    is_baseline: bool,
    rewound: bool,
    visible_events: Vec<BinaryEvent>,
    clock_json: Option<Value>,
) -> Result<ProjectedPacket> {
    let terrain = run.nav.stage.as_deref().map(|s| &s.terrain);
    project_for_seat_state(
        cfg,
        project,
        &run.state,
        terrain,
        slab,
        grid,
        viewer,
        seat_state,
        from_tick,
        is_baseline,
        rewound,
        visible_events,
        clock_json,
    )
}

/// Build a projected baseline or incremental delta for one seat directly from
/// immutable `&State` + optional `&world::Terrain` (allowing thread-safe parallel fan-out).
#[allow(clippy::too_many_arguments)]
pub(super) fn project_for_seat_state(
    cfg: &Config,
    project: &Project,
    state: &State,
    terrain: Option<&world::Terrain>,
    slab: &TickSlab,
    grid: &SpatialGrid,
    viewer: &ViewerContext<'_>,
    seat_state: &mut SeatProjectionState,
    from_tick: u32,
    is_baseline: bool,
    rewound: bool,
    visible_events: Vec<BinaryEvent>,
    clock_json: Option<Value>,
) -> Result<ProjectedPacket> {
    let owner_index = build_owner_index(cfg);
    project_for_seat_inner(
        cfg,
        project,
        state,
        terrain,
        slab,
        grid,
        &owner_index,
        viewer,
        seat_state,
        from_tick,
        is_baseline,
        rewound,
        visible_events,
        clock_json,
    )
}

/// Project many seats in parallel against the immutable shared `&TickSlab`, `&SpatialGrid`,
/// `&State`, `&Project`, and `&Config` while updating each seat's own disjoint
/// `&mut SeatProjectionState`.
///
/// Uses `std::thread::scope` capped at `<= 8` threads, falls back to sequential execution
/// when `jobs.len() < 8`, and guarantees bit-for-bit identical binary and JSON output to
/// sequential projection across every seat.
#[allow(dead_code)]
pub(super) fn project_seats_parallel(
    cfg: &Config,
    project: &Project,
    state: &State,
    terrain: Option<&world::Terrain>,
    slab: &TickSlab,
    grid: &SpatialGrid,
    jobs: &mut [SeatProjectionJob<'_>],
) -> Vec<Result<ProjectedPacket>> {
    let n = jobs.len();
    if n == 0 {
        return Vec::new();
    }
    let owner_index = build_owner_index(cfg);
    let run_job = |job: &mut SeatProjectionJob<'_>| {
        let events = std::mem::take(&mut job.visible_events);
        let clock = job.clock_json.take();
        project_for_seat_inner(
            cfg,
            project,
            state,
            terrain,
            slab,
            grid,
            &owner_index,
            &job.viewer,
            job.state,
            job.from_tick,
            job.is_baseline,
            job.rewound,
            events,
            clock,
        )
    };

    if n < PARALLEL_PROJECTION_MIN_SEATS {
        return jobs.iter_mut().map(run_job).collect();
    }

    let workers = std::thread::available_parallelism()
        .map(usize::from)
        .unwrap_or(1)
        .max(1)
        .min(n);

    if workers <= 1 {
        return jobs.iter_mut().map(run_job).collect();
    }

    let chunk_size = n.div_ceil(workers);
    let mut chunk_results: Vec<Vec<Result<ProjectedPacket>>> = Vec::with_capacity(workers);
    std::thread::scope(|scope| {
        let mut handles = Vec::with_capacity(workers);
        for chunk in jobs.chunks_mut(chunk_size) {
            let owners = &owner_index;
            handles.push(scope.spawn(move || {
                let mut local = Vec::with_capacity(chunk.len());
                for job in chunk.iter_mut() {
                    let events = std::mem::take(&mut job.visible_events);
                    let clock = job.clock_json.take();
                    local.push(project_for_seat_inner(
                        cfg,
                        project,
                        state,
                        terrain,
                        slab,
                        grid,
                        owners,
                        &job.viewer,
                        job.state,
                        job.from_tick,
                        job.is_baseline,
                        job.rewound,
                        events,
                        clock,
                    ));
                }
                local
            }));
        }
        for handle in handles {
            chunk_results.push(
                handle
                    .join()
                    .expect("parallel seat projection worker panicked"),
            );
        }
    });

    let mut out = Vec::with_capacity(n);
    for chunk in chunk_results {
        out.extend(chunk);
    }
    out
}

/// How many parents each of `ids` has above it.
fn depths_of<'a>(slab: &'a TickSlab, ids: &[u32]) -> impl Fn(u32) -> usize + use<'a> {
    let names = ids.iter().filter_map(|id| slab.table.get_name(*id));
    let depths = hierarchy_depths(names, |name| slab.parents.get(name).map(String::as_str));
    move |id| slab.table.get_name(id).map_or(0, |name| depths[name])
}
#[allow(clippy::too_many_arguments)]
fn project_for_seat_inner(
    cfg: &Config,
    project: &Project,
    state: &State,
    terrain: Option<&world::Terrain>,
    slab: &TickSlab,
    grid: &SpatialGrid,
    owner_index: &BTreeMap<&str, usize>,
    viewer: &ViewerContext<'_>,
    seat_state: &mut SeatProjectionState,
    from_tick: u32,
    is_baseline: bool,
    rewound: bool,
    visible_events: Vec<BinaryEvent>,
    clock_json: Option<Value>,
) -> Result<ProjectedPacket> {
    if is_baseline {
        seat_state.reset();
    }
    let rel = effective_relevancy(cfg, project);
    let radius = viewer.interest.radius.unwrap_or(rel.radius);
    let (anchor_pos, anchor_fwd, anchor_id) = viewer_anchor(cfg, state, viewer);

    // 1. Determine all visibility-authorized entities.
    let mut allowed: BTreeMap<u32, (Option<usize>, Option<&str>)> = BTreeMap::new();
    for (&net_id, ent) in &slab.current {
        let owner = owner_index.get(ent.id.as_str()).copied();
        let owner_team = owner.and_then(|s| cfg.seats.get(s)?.team.as_deref());
        let team = entity_team(project, &ent.id, owner_team);
        let vis = effective_entity_visibility(project, &ent.id);
        if can_see(vis, owner, team, viewer.seat, viewer.team) {
            allowed.insert(net_id, (owner, team));
        }
    }

    // 2. Spatial hash grid relevancy + explicit IDs + owned entities + optional LOS occlusion.
    let spatial_hits = grid.query_radius(slab, anchor_pos, radius);
    let mut relevant: BTreeSet<u32> = BTreeSet::new();
    for (&net_id, &(owner, _)) in &allowed {
        let ent = &slab.current[&net_id];
        let is_owned = viewer.seat.is_some() && owner == viewer.seat;
        if !is_owned {
            if !viewer.interest.ids.is_empty() && !viewer.interest.ids.iter().any(|x| x == &ent.id) {
                continue;
            }
            if !spatial_hits.contains(&net_id) {
                continue;
            }
            if rel.occlusion
                && is_occluded(
                    state,
                    terrain,
                    anchor_pos,
                    ent.world_pos(),
                    rel.occlusion_eye_height,
                    anchor_id.as_deref(),
                    &ent.id,
                )
            {
                continue;
            }
        }
        relevant.insert(net_id);
    }

    // 3. Enforce parent-before-child integrity:
    //    - If an entity has a visibility-allowed ancestor, promote that ancestor into `relevant`
    //      so children NEVER arrive without their parent.
    //    - If an entity's ancestor is FORBIDDEN by visibility rules (e.g. `serverOnly` or another
    //      seat's `owner`), omit the child rather than leaking or orphaning it under a hidden parent.
    let mut promoted_ancestors = BTreeSet::new();
    let mut forbidden_children = BTreeSet::new();
    for &net_id in &relevant {
        let mut cur = slab.current[&net_id].parent_net_id;
        let mut chain = Vec::new();
        let mut blocked = false;
        // What lies above a promoted entity is promoted with it. A chain with
        // more links than there are entities is a loop.
        while cur != 0 && !promoted_ancestors.contains(&cur) && chain.len() <= slab.current.len() {
            if !allowed.contains_key(&cur) {
                blocked = true;
                break;
            }
            chain.push(cur);
            cur = slab
                .current
                .get(&cur)
                .map(|e| e.parent_net_id)
                .unwrap_or(0);
        }
        if blocked {
            forbidden_children.insert(net_id);
        } else {
            promoted_ancestors.extend(chain);
        }
    }
    for id in forbidden_children {
        relevant.remove(&id);
    }
    relevant.extend(promoted_ancestors);

    // 4. Compute removals (entities previously replicated to this seat that are no longer relevant).
    //    Order child-before-parent (depth descending) for clean teardown.
    let mut removed_net_ids: Vec<u32> = seat_state
        .sent_baselines
        .keys()
        .copied()
        .filter(|id| !relevant.contains(id))
        .collect();
    let depth = depths_of(slab, &removed_net_ids);
    removed_net_ids.sort_by(|a, b| depth(*b).cmp(&depth(*a)).then_with(|| a.cmp(b)));
    let removed_ids: Vec<String> = removed_net_ids
        .iter()
        .filter_map(|&nid| slab.table.get_name(nid).map(str::to_owned))
        .collect();
    for &nid in &removed_net_ids {
        seat_state.sent_baselines.remove(&nid);
        seat_state.sent_components.remove(&nid);
        seat_state.starvation.remove(&nid);
    }

    // 5. Build candidate deltas + priority scores (distance, view cone, owner boost, starvation).
    let cos_cone = rel.view_cone_degrees.to_radians().cos();
    let fwd_vec = glam::Vec3::from_array(anchor_fwd).normalize_or_zero();
    let mut candidates: BTreeMap<u32, (BinaryEntityDelta, BTreeMap<String, Value>, f32)> =
        BTreeMap::new();

    for &net_id in &relevant {
        let ent = &slab.current[&net_id];
        let prev = seat_state.sent_baselines.get(&net_id);
        let already_in_sync = prev.is_some_and(|p| p.state_hash == ent.state_hash);

        // Dormancy: unchanged/sleeping entities already delivered to this seat cost 0 bytes.
        if !is_baseline && already_in_sync && slab.is_dormant(net_id, rel.dormancy_ticks) {
            seat_state.starvation.remove(&net_id);
            continue;
        }

        let (owner, target_team) = allowed[&net_id];
        let filtered_comps = filter_entity_components(project, ent, owner, target_team, viewer);
        let prev_comps = seat_state.sent_components.get(&net_id);

        let Some(delta) = BinaryEntityDelta::from_quantized(
            ent,
            if is_baseline { None } else { prev },
            Some(&filtered_comps),
            if is_baseline { None } else { prev_comps },
        ) else {
            seat_state.starvation.remove(&net_id);
            continue;
        };

        let p = ent.world_pos();
        let diff = glam::Vec3::from_array(p) - glam::Vec3::from_array(anchor_pos);
        let dist = diff.length();
        let dist_score = 1.0 / (1.0 + dist / rel.cell_size);
        let in_cone = if dist > 0.01 && fwd_vec.length_squared() > 0.5 {
            (diff / dist).dot(fwd_vec) >= cos_cone
        } else {
            true
        };
        let cone_mult = if in_cone { rel.view_cone_boost } else { 1.0 };
        let owner_mult = if viewer.seat.is_some() && owner == viewer.seat {
            rel.owner_boost
        } else {
            1.0
        };
        let creation_bonus = if prev.is_none() { 2.0 } else { 0.0 };
        let base_priority = dist_score * cone_mult * owner_mult + creation_bonus;
        let accumulated = seat_state.starvation.get(&net_id).copied().unwrap_or(0.0) + base_priority;
        seat_state.starvation.insert(net_id, accumulated);
        candidates.insert(net_id, (delta, filtered_comps, accumulated));
    }

    // 6. Sort candidates descending by deterministic quantized accumulated priority.
    let mut ranked: Vec<(u32, u64)> = candidates
        .iter()
        .map(|(&net_id, (_, _, score))| (net_id, (*score * 1000.0).round() as u64))
        .collect();
    ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    // 7. Pack under per-seat byte budget, ensuring whenever a child is selected its
    //    missing/pending ancestor chain is packed atomically with it!
    let projected_state = state
        .play
        .as_ref()
        .map(|p| filter_play_state(project, &p.state, viewer.seat, viewer.team));
    let state_bytes = projected_state
        .as_ref()
        .map(|s| serde_json::to_vec(s).unwrap_or_default());
    let state_hash = state_bytes.as_deref().map(|b| {
        let h = blake3::hash(b);
        u64::from_le_bytes(h.as_bytes()[..8].try_into().unwrap())
    });
    let include_state = match (is_baseline, state_hash) {
        (true, Some(_)) => true,
        (false, Some(h)) => seat_state.last_state_hash != Some(h),
        _ => false,
    };
    let state_json_payload = if include_state {
        state_bytes.clone()
    } else {
        None
    };

    let clock_bytes = clock_json
        .as_ref()
        .and_then(|c| serde_json::to_vec(c).ok());

    // Account for binary header + digest + removals + state + events + clock + optional FLAG_ACK_SEQ overhead.
    let ack_seq_overhead = if viewer.ack_seq.is_some() { 10 } else { 0 };
    let mut used_bytes = 56
        + ack_seq_overhead
        + removed_net_ids.len() * 2
        + state_json_payload.as_ref().map_or(0, |b| b.len() + 3)
        + clock_bytes.as_ref().map_or(0, |b| b.len() + 3)
        + visible_events
            .iter()
            .map(|e| 8 + e.id.len() + e.kind.len() + e.detail.len())
            .sum::<usize>();

    let budget = if is_baseline {
        usize::MAX
    } else {
        rel.byte_budget
    };

    let mut selected_set: BTreeSet<u32> = BTreeSet::new();
    let mut deferred_ids: Vec<String> = Vec::new();
    let mut priority_rank: BTreeMap<u32, usize> = BTreeMap::new();
    for (idx, &(net_id, _)) in ranked.iter().enumerate() {
        priority_rank.insert(net_id, idx);
    }

    for &(net_id, _) in &ranked {
        if selected_set.contains(&net_id) {
            continue;
        }
        // Gather this entity plus any unsent/pending ancestors not yet selected.
        let mut bundle = Vec::new();
        let mut cur = net_id;
        let mut steps = 0usize;
        while cur != 0 && steps <= slab.current.len() {
            if !selected_set.contains(&cur) && candidates.contains_key(&cur) {
                bundle.push(cur);
            }
            cur = slab
                .current
                .get(&cur)
                .map(|e| e.parent_net_id)
                .unwrap_or(0);
            steps += 1;
        }
        // Compute incremental byte cost of adding `bundle` (entity bytes + any new name bindings).
        let mut cost = 0usize;
        for &id in &bundle {
            cost += candidates[&id].0.estimated_bytes();
            if !seat_state.known_names.contains(&id)
                && let Some(name) = slab.table.get_name(id)
            {
                cost += 3 + name.len();
            }
        }
        if used_bytes.saturating_add(cost) <= budget {
            used_bytes = used_bytes.saturating_add(cost);
            for id in bundle {
                selected_set.insert(id);
            }
        } else if let Some(name) = slab.table.get_name(net_id) {
            deferred_ids.push(name.to_owned());
        }
    }

    // 8. Topological parent-before-child ordering of selected entities!
    let mut selected_net_ids: Vec<u32> = selected_set.into_iter().collect();
    let depth = depths_of(slab, &selected_net_ids);
    selected_net_ids.sort_by(|a, b| {
        depth(*a)
            .cmp(&depth(*b))
            .then_with(|| priority_rank.get(a).cmp(&priority_rank.get(b)))
            .then_with(|| a.cmp(b))
    });

    // 9. Commit selected entities into seat baseline & build new name table bindings.
    let mut names: Vec<(u32, String)> = Vec::new();
    let mut bin_entities: Vec<BinaryEntityDelta> = Vec::with_capacity(selected_net_ids.len());
    let mut json_entities: Vec<Value> = Vec::with_capacity(selected_net_ids.len());
    let mut json_changed = serde_json::Map::new();
    let mut selected_ids = Vec::with_capacity(selected_net_ids.len());

    for net_id in selected_net_ids {
        let ent = &slab.current[&net_id];
        if seat_state.known_names.insert(net_id) {
            names.push((net_id, ent.id.clone()));
        }
        // Also ensure parent's name is known if referenced.
        if ent.parent_net_id != 0
            && seat_state.known_names.insert(ent.parent_net_id)
            && let Some(pname) = slab.table.get_name(ent.parent_net_id)
        {
            names.push((ent.parent_net_id, pname.to_owned()));
        }
        let (delta, filtered_comps, _) = candidates.remove(&net_id).unwrap();
        // Build ordered JSON entity object mirroring exact binary content.
        let mut obj = serde_json::Map::new();
        obj.insert("id".into(), json!(ent.id));
        obj.insert("netId".into(), json!(net_id));
        if let Some(parent) = &ent.parent_id {
            obj.insert("parent".into(), json!(parent));
        }
        if delta.field_mask & BIT_POS != 0 {
            obj.insert("at".into(), json!(dequantize_pos(ent.pos)));
        }
        if delta.field_mask & BIT_ROT != 0 {
            obj.insert("rotation".into(), json!(unpack_quat_smallest_three(ent.rot)));
        }
        if delta.field_mask & BIT_SCALE != 0 {
            obj.insert("scale".into(), json!(dequantize_scale(ent.scale)));
        }
        if delta.field_mask & BIT_VIS != 0 {
            obj.insert("visible".into(), json!(ent.visible));
        }
        if delta.field_mask & BIT_ANIM != 0 {
            obj.insert("clip".into(), json!(ent.clip));
            obj.insert("seconds".into(), json!(ent.seconds_ms as f32 / 1000.0));
        }
        if delta.field_mask & BIT_STYLE != 0 {
            obj.insert("tint".into(), json!(dequantize_tint(ent.tint)));
            obj.insert("emission".into(), json!(dequantize_emission(ent.emission)));
            obj.insert("opacity".into(), json!(dequantize_opacity(ent.opacity)));
        }
        if delta.field_mask & BIT_COMPONENTS != 0 {
            obj.insert("components".into(), json!(filtered_comps));
        }
        json_changed.insert(
            ent.id.clone(),
            json!({"at": dequantize_pos(ent.pos), "rotation": unpack_quat_smallest_three(ent.rot)}),
        );
        json_entities.push(Value::Object(obj));
        selected_ids.push(ent.id.clone());
        bin_entities.push(delta);

        // Update seat baseline & clear starvation accumulator!
        seat_state.sent_baselines.insert(net_id, ent.clone());
        seat_state.sent_components.insert(net_id, filtered_comps);
        seat_state.starvation.remove(&net_id);
        seat_state.total_delivered += 1;
    }
    seat_state.total_deferred += deferred_ids.len() as u64;
    seat_state.last_tick = slab.tick;
    if include_state {
        seat_state.last_state_hash = state_hash;
    }

    // 10. Compute projected view digest (covers ONLY this seat's visible state — never secret server state!).
    let mut hasher = blake3::Hasher::new();
    hasher.update(&slab.tick.to_le_bytes());
    for (&nid, ent) in &seat_state.sent_baselines {
        hasher.update(&nid.to_le_bytes());
        hasher.update(&ent.state_hash.to_le_bytes());
        if let Some(comps) = seat_state.sent_components.get(&nid)
            && let Ok(bytes) = serde_json::to_vec(comps)
        {
            hasher.update(&bytes);
        }
    }
    if let Some(sb) = &state_bytes {
        hasher.update(sb);
    }
    let projected_digest = hasher.finalize().to_hex().to_string();

    let mut flags = FLAG_PROJECTED;
    if is_baseline {
        flags |= FLAG_BASELINE;
    }
    if rewound {
        flags |= FLAG_REWOUND;
    }
    if viewer.ack_seq.is_some() {
        flags |= FLAG_ACK_SEQ;
    }
    let seat_byte = viewer.seat.map_or(world::PLAYER_NONE, |s| s as u8);
    let binary = BinaryDeltaFrame {
        flags,
        from_tick,
        to_tick: slab.tick,
        server_tick: state.tick,
        ack: viewer.ack,
        next_seq: viewer.next_seq,
        seat: seat_byte,
        generation: viewer.generation,
        digest: projected_digest.clone(),
        names,
        entities: bin_entities,
        removed: removed_net_ids,
        state_json: state_json_payload,
        events: visible_events.clone(),
        clock_json: clock_bytes,
        commits: vec![],
        ack_seq: viewer.ack_seq,
        ack_tick: viewer.ack_tick,
    };
    let wire_binary_bytes = encode_delta(&binary)?.len();

    let slot = viewer
        .seat
        .and_then(|s| cfg.seats.get(s))
        .cloned()
        .unwrap_or_default();
    let mut json = json!({
        "protocol": PROTOCOL,
        "mode": "projected",
        "baseline": is_baseline,
        "role": if viewer.seat.is_some() { "player" } else { "spectator" },
        "spectator": viewer.seat.is_none(),
        "client": viewer.client_id,
        "generation": viewer.generation,
        "seat": viewer.seat,
        "handshake": cfg.handshake(),
        "slot": slot,
        "serverTick": state.tick,
        "status": viewer.status,
        "from": from_tick,
        "to": slab.tick,
        "ack": viewer.ack,
        "next": viewer.next_seq,
        "maxPrediction": if viewer.seat.is_some() { cfg.max_prediction } else { 0 },
        "lastRequested": viewer.last_requested,
        "digest": projected_digest,
        "entities": json_entities,
        "changed": json_changed,
        "removed": removed_ids,
        "deferred": deferred_ids.len(),
        "budgetBytes": if is_baseline { Value::Null } else { json!(rel.byte_budget) },
    });
    if rewound {
        json["rewound"] = json!(true);
    }
    if let Some(ack_seq) = viewer.ack_seq {
        json["ackSeq"] = json!(ack_seq);
        json["lastAckSeq"] = json!(ack_seq);
        json["ackTick"] = json!(viewer.ack_tick.unwrap_or(slab.tick));
    }
    if include_state
        && let Some(state_val) = projected_state
    {
        json["state"] = state_val;
    }
    if !visible_events.is_empty() {
        json["events"] = json!(visible_events.iter().map(|e| json!({
            "tick": e.tick, "id": e.id, "kind": e.kind, "detail": e.detail
        })).collect::<Vec<_>>());
    }
    if let Some(clock) = clock_json {
        json["clock"] = clock;
    }

    Ok(ProjectedPacket {
        binary,
        json,
        projected_digest,
        selected_ids,
        deferred_ids,
        removed_ids,
        wire_binary_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;

    fn projected_scene(script: &str, entities: Value, net_cfg: Value) -> (Project, Vec<u8>) {
        let mut p = project::template("blank").unwrap();
        p.game.play.as_mut().unwrap().sdk = None;
        p.game.play.as_mut().unwrap().network = Some(serde_json::from_value(net_cfg).unwrap());
        p.game.play.as_mut().unwrap().state = json!({
            "publicScore": 10,
            "secretSeed": "top-secret-42",
            "hand0": "royal-flush",
            "hand1": "pair-of-twos",
            "blueIntel": "flank-left"
        });
        let extra: Vec<world::Entity> = serde_json::from_value(entities).unwrap();
        p.scene.entities.extend(extra);
        p.scripts.insert(p.game.rules.clone(), script.into());
        let code = world::cook_rules(script).unwrap();
        (p, code)
    }

    #[test]
    fn wire_redaction_relevancy_dormancy_and_parent_before_child_ordering() {
        let script = r#"return {step(f){
            return {
                actors: {
                    p0: {translation: [f.tick * 0.5, 0, 0]},
                    p1: {translation: [10, 0, 0]},
                    farActor: {translation: [500, 0, 0]},
                    serverVault: {translation: [1, 0, 0]},
                    p0Hand: {translation: [f.tick * 0.5, 1, 0]},
                    p1Hand: {translation: [10, 1, 0]},
                    turretBase: {translation: [4 + f.tick * 0.1, 0, 0]},
                    turretBarrel: {translation: [4 + f.tick * 0.1, 1.5, 0]},
                    turretTip: {translation: [4 + f.tick * 0.1, 1.5, 1.0]},
                }
            };
        }}"#;
        let entities = json!([
            {"id":"p0","name":"P0","components":{"Transform":{"translation":[0,0,0]},"Driver":{}}},
            {"id":"p1","name":"P1","components":{"Transform":{"translation":[10,0,0]},"Driver":{}}},
            {"id":"farActor","name":"Far","components":{"Transform":{"translation":[500,0,0]},"Driver":{}}},
            {"id":"serverVault","name":"Vault","components":{"Transform":{"translation":[1,0,0]},"Driver":{"visibility":"serverOnly","data":{"pin":"9999"}}}},
            {"id":"p0Hand","name":"P0Hand","components":{"Transform":{"translation":[0,1,0]},"Driver":{"visibility":"owner","data":{"cards":["AS","KS"]}}}},
            {"id":"p1Hand","name":"P1Hand","components":{"Transform":{"translation":[10,1,0]},"Driver":{"visibility":"owner","data":{"cards":["2C","7D"]}}}},
            {"id":"turretBase","name":"Base","components":{"Transform":{"translation":[4,0,0]},"Driver":{}}},
            {"id":"turretBarrel","name":"Barrel","parent":"turretBase","components":{"Transform":{"translation":[0,1.5,0]},"Driver":{}}},
            {"id":"turretTip","name":"Tip","parent":"turretBarrel","components":{"Transform":{"translation":[0,0,1]},"Driver":{}}},
            {"id":"statue","name":"Statue","components":{"Transform":{"translation":[2,0,0]},"Driver":{}}}
        ]);
        let net_cfg = json!({
            "relevancy": {"cellSize": 16, "radius": 50, "dormancyTicks": 3, "byteBudget": 1100},
            "stateVisibility": {
                "publicScore": "all",
                "secretSeed": "serverOnly",
                "hand0": "owner",
                "hand1": "owner",
                "blueIntel": "team"
            },
            "stateOwners": {"hand0": 0, "hand1": 1},
            "stateTeams": {"blueIntel": "blue"}
        });
        let (project, code) = projected_scene(script, entities, net_cfg);
        let mut run = project::run(&project, &code, 7, 0).unwrap();
        let source = Source {
            project: project.clone(),
            code,
            seal: "seal".into(),
        };
        let seats = vec![
            Seat { axes: vec!["a0".into()], entities: vec!["p0".into(), "p0Hand".into()], ui: false, team: Some("blue".into()) },
            Seat { axes: vec!["a1".into()], entities: vec!["p1".into(), "p1Hand".into()], ui: false, team: Some("red".into()) },
        ];
        let mut cfg = scripted_config(&source, seats);
        cfg.mode = ReplicationMode::Projected;

        let mut slab = TickSlab::new(&project);
        slab.capture(0, &run.state, &project);
        let grid = SpatialGrid::build(&slab, 16.0);

        let mut s0_state = SeatProjectionState::default();
        let mut s1_state = SeatProjectionState::default();
        let interest = Interest::default();

        // Seat 0 baseline projection.
        let v0 = ViewerContext {
            client_id: "alice",
            seat: Some(0),
            generation: 1,
            team: Some("blue"),
            interest: &interest,
            ack: 0,
            ack_seq: Some(0),
            ack_tick: Some(0),
            next_seq: 1,
            last_requested: 0,
            status: "connected",
        };
        let pkt0 = project_for_seat(&cfg, &project, &run, &slab, &grid, &v0, &mut s0_state, 0, true, false, vec![], None).unwrap();
        let wire0 = pkt0.json.to_string();
        assert!(!wire0.contains("serverVault"), "serverOnly entity leaked: {wire0}");
        assert!(!wire0.contains("top-secret-42"), "serverOnly state leaked: {wire0}");
        assert!(!wire0.contains("p1Hand"), "other seat's owner entity leaked: {wire0}");
        assert!(!wire0.contains("pair-of-twos"), "other seat's owner state leaked: {wire0}");
        assert!(!wire0.contains("farActor"), "out-of-range entity leaked: {wire0}");
        assert!(wire0.contains("p0Hand"), "own owner entity must be present");
        assert!(wire0.contains("royal-flush"), "own owner state must be present");
        assert!(wire0.contains("blueIntel"), "own team state must be present");

        // Parent-before-child invariant on BOTH JSON entities array AND 0xB1 binary stream!
        let pos_of = |list: &[String], name: &str| list.iter().position(|x| x == name).unwrap();
        assert!(pos_of(&pkt0.selected_ids, "turretBase") < pos_of(&pkt0.selected_ids, "turretBarrel"));
        assert!(pos_of(&pkt0.selected_ids, "turretBarrel") < pos_of(&pkt0.selected_ids, "turretTip"));
        let decoded0 = codec::decode_delta(&codec::encode_delta(&pkt0.binary).unwrap()).unwrap();
        let bin_names: Vec<String> = decoded0
            .entities
            .iter()
            .map(|e| slab.table.get_name(e.net_id).unwrap().to_owned())
            .collect();
        assert!(pos_of(&bin_names, "turretBase") < pos_of(&bin_names, "turretBarrel"));
        assert!(pos_of(&bin_names, "turretBarrel") < pos_of(&bin_names, "turretTip"));

        // Seat 1 (team red) sees p1Hand & hand1, NEVER p0Hand, hand0, blueIntel, serverVault, or farActor!
        let v1 = ViewerContext {
            client_id: "bob",
            seat: Some(1),
            generation: 1,
            team: Some("red"),
            interest: &interest,
            ack: 0,
            ack_seq: Some(0),
            ack_tick: Some(0),
            next_seq: 1,
            last_requested: 0,
            status: "connected",
        };
        let pkt1 = project_for_seat(&cfg, &project, &run, &slab, &grid, &v1, &mut s1_state, 0, true, false, vec![], None).unwrap();
        let wire1 = pkt1.json.to_string();
        assert!(!wire1.contains("serverVault") && !wire1.contains("top-secret-42"));
        assert!(!wire1.contains("p0Hand") && !wire1.contains("royal-flush") && !wire1.contains("blueIntel"));
        assert!(!wire1.contains("farActor"));
        assert!(wire1.contains("p1Hand") && wire1.contains("pair-of-twos"));

        // Advance 4 ticks: `statue` is unchanged since tick 0 -> dormant -> NEVER re-emitted on tick 4!
        for _ in 0..4 {
            run.step().unwrap();
            slab.capture(run.state.tick, &run.state, &project);
        }
        let grid = SpatialGrid::build(&slab, 16.0);
        let delta0 = project_for_seat(&cfg, &project, &run, &slab, &grid, &v0, &mut s0_state, 0, false, false, vec![], None).unwrap();
        assert!(!delta0.selected_ids.contains(&"statue".to_owned()), "dormant entity must not appear in delta");
        assert!(delta0.selected_ids.contains(&"p0".to_owned()), "moving entity must appear in delta");
    }

    #[test]
    fn a_deep_chain_arrives_whole_with_every_parent_first() {
        for n in [40, 512] {
            // Only the end is near, and names run against the depth.
            let name = |i: usize| format!("n{:04}", n - i);
            let entities = (0..n)
                .map(|i| {
                    let far = if i == 0 { 500 } else if i == n - 1 { -500 } else { 0 };
                    let mut e = json!({"id":name(i),"name":"Link","components":{
                        "Transform":{"translation":[far,0,0]},"Driver":{}}});
                    if i > 0 {
                        e["parent"] = json!(name(i - 1));
                    }
                    e
                })
                .collect::<Vec<_>>();
            let net = json!({"relevancy":{"cellSize":16,"radius":50,"byteBudget":65_536}});
            let (project, code) = projected_scene("return {step(f){return {}}}", json!(entities), net);
            let run = project::run(&project, &code, 7, 0).unwrap();
            let source = Source { project: project.clone(), code, seal: "seal".into() };
            let seats = vec![Seat { axes: vec!["a0".into()], entities: vec![], ui: false, team: None }];
            let mut cfg = scripted_config(&source, seats);
            cfg.mode = ReplicationMode::Projected;
            let mut slab = TickSlab::new(&project);
            slab.capture(0, &run.state, &project);
            let grid = SpatialGrid::build(&slab, 16.);
            let viewer = ViewerContext {
                client_id: "alice",
                seat: Some(0),
                generation: 1,
                team: None,
                interest: &Interest::default(),
                ack: 0,
                ack_seq: Some(0),
                ack_tick: Some(0),
                next_seq: 1,
                last_requested: 0,
                status: "connected",
            };
            let mut seat = SeatProjectionState::default();
            let packet = project_for_seat(&cfg, &project, &run, &slab, &grid, &viewer, &mut seat, 0, true, false, vec![], None).unwrap();
            let links: Vec<_> = packet.selected_ids.iter().filter(|id| id.starts_with('n')).cloned().collect();
            assert_eq!(links, (0..n).map(name).collect::<Vec<_>>());
        }
    }

    #[test]
    fn prioritizer_starvation_accumulator_delivers_all_entities_under_tight_byte_budget() {
        // 24 moving entities with a tight 160-byte per-tick budget -> forces multi-tick pacing!
        let mut entity_list = vec![json!({
            "id": "observer", "name": "Observer",
            "components": {"Transform": {"translation": [0, 0, 0]}, "Driver": {}}
        })];
        let mut updates = String::new();
        for i in 0..24 {
            let id = format!("unit_{i:02}");
            let dist = (i + 1) as f32 * 2.0;
            entity_list.push(json!({
                "id": id, "name": id,
                "components": {"Transform": {"translation": [dist, 0, -dist]}, "Driver": {}}
            }));
            updates.push_str(&format!(
                "actors['{id}']={{translation:[{dist}+f.tick*0.05,0,-{dist}]}};\n"
            ));
        }
        let script = format!("return {{step(f){{const actors={{}};{updates}return {{actors}};}}}}");
        let net_cfg = json!({
            "relevancy": {"cellSize": 16, "radius": 200, "dormancyTicks": 0, "byteBudget": 180}
        });
        let (project, code) = projected_scene(&script, Value::Array(entity_list), net_cfg);
        let mut run = project::run(&project, &code, 7, 0).unwrap();
        let source = Source { project: project.clone(), code, seal: "seal".into() };
        let seats = vec![Seat { axes: vec!["a0".into()], entities: vec!["observer".into()], ui: false, team: None }];
        let mut cfg = scripted_config(&source, seats);
        cfg.mode = ReplicationMode::Projected;

        let mut slab = TickSlab::new(&project);
        slab.capture(0, &run.state, &project);
        let mut seat_state = SeatProjectionState::default();
        let interest = Interest::default();
        let viewer = ViewerContext {
            client_id: "p0", seat: Some(0), generation: 1, team: None,
            interest: &interest, ack: 0, ack_seq: Some(0), ack_tick: Some(0), next_seq: 1, last_requested: 0, status: "connected",
        };
        // Initial baseline so all names are known.
        let grid0 = SpatialGrid::build(&slab, 16.0);
        project_for_seat(&cfg, &project, &run, &slab, &grid0, &viewer, &mut seat_state, 0, true, false, vec![], None).unwrap();

        // Now step 15 ticks under a tight 180-byte QUIC budget.
        let mut seen_updates: BTreeSet<String> = BTreeSet::new();
        let mut saw_deferral = false;
        for _ in 0..15 {
            run.step().unwrap();
            slab.capture(run.state.tick, &run.state, &project);
            let grid = SpatialGrid::build(&slab, 16.0);
            let pkt = project_for_seat(&cfg, &project, &run, &slab, &grid, &viewer, &mut seat_state, run.state.tick - 1, false, false, vec![], None).unwrap();
            assert!(
                pkt.wire_binary_bytes <= 180,
                "binary delta ({} B) exceeded per-seat 180 B budget!",
                pkt.wire_binary_bytes
            );
            if !pkt.deferred_ids.is_empty() {
                saw_deferral = true;
            }
            seen_updates.extend(pkt.selected_ids);
        }
        assert!(saw_deferral, "tight budget must cause multi-tick priority pacing");
        // Starvation accumulation guarantees EVERY ONE of the 24 entities is eventually delivered!
        for i in 0..24 {
            let id = format!("unit_{i:02}");
            assert!(
                seen_updates.contains(&id),
                "entity {id} starved under byte budget! delivered={seen_updates:?}"
            );
        }
    }

    #[test]
    fn occlusion_culls_entities_behind_static_physics_wall() {
        let script = r#"return {step(f){ return {}; }}"#;
        let entities = json!([
            {"id":"observer","name":"Obs","components":{"Transform":{"translation":[0,0,0]},"Driver":{}}},
            {"id":"wall","name":"Wall","components":{
                "Transform":{"translation":[5,2,0]},
                "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.5,4,6]}}
            }},
            {"id":"hidden","name":"Hidden","components":{"Transform":{"translation":[10,0,0]},"Driver":{}}},
            {"id":"visible","name":"Visible","components":{"Transform":{"translation":[-5,0,0]},"Driver":{}}}
        ]);
        let net_cfg = json!({
            "relevancy": {"cellSize": 16, "radius": 50, "occlusion": true, "occlusionEyeHeight": 1.5}
        });
        let (project, code) = projected_scene(script, entities, net_cfg);
        let run = project::run(&project, &code, 7, 0).unwrap();
        let source = Source { project: project.clone(), code, seal: "seal".into() };
        let seats = vec![Seat { axes: vec!["a0".into()], entities: vec!["observer".into()], ui: false, team: None }];
        let mut cfg = scripted_config(&source, seats);
        cfg.mode = ReplicationMode::Projected;

        let mut slab = TickSlab::new(&project);
        slab.capture(0, &run.state, &project);
        let grid = SpatialGrid::build(&slab, 16.0);
        let mut seat_state = SeatProjectionState::default();
        let interest = Interest::default();
        let viewer = ViewerContext {
            client_id: "p0", seat: Some(0), generation: 1, team: None,
            interest: &interest, ack: 0, ack_seq: Some(0), ack_tick: Some(0), next_seq: 1, last_requested: 0, status: "connected",
        };
        let pkt = project_for_seat(&cfg, &project, &run, &slab, &grid, &viewer, &mut seat_state, 0, true, false, vec![], None).unwrap();
        assert!(pkt.selected_ids.contains(&"visible".to_owned()), "unoccluded entity must be visible");
        assert!(!pkt.selected_ids.contains(&"hidden".to_owned()), "entity behind wall must be occluded out");
    }

    #[test]
    fn parallel_projection_is_bit_for_bit_identical_to_sequential_across_200_seats() {
        const SEAT_COUNT: usize = 200;
        let mut entity_list = Vec::with_capacity(SEAT_COUNT + 5);
        for i in 0..SEAT_COUNT {
            let x = (i % 20) as f32 * 10.0;
            let z = (i / 20) as f32 * 10.0;
            entity_list.push(json!({
                "id": format!("p{i}"), "name": format!("P{i}"),
                "components": {"Transform": {"translation": [x, 0, z]}, "Driver": {}}
            }));
        }
        entity_list.push(json!({
            "id": "secretVault", "name": "Vault",
            "components": {"Transform": {"translation": [10, 0, 10]}, "Driver": {"visibility": "serverOnly"}}
        }));
        entity_list.push(json!({
            "id": "turretBase", "name": "Base",
            "components": {"Transform": {"translation": [20, 0, 20]}, "Driver": {}}
        }));
        entity_list.push(json!({
            "id": "turretBarrel", "name": "Barrel", "parent": "turretBase",
            "components": {"Transform": {"translation": [0, 1.5, 0]}, "Driver": {}}
        }));
        entity_list.push(json!({
            "id": "statue", "name": "Statue",
            "components": {"Transform": {"translation": [5, 0, 5]}, "Driver": {}}
        }));

        let script = r#"return {step(f){
            const actors = {};
            for (let i = 0; i < 200; i++) {
                const bx = (i % 20) * 10;
                const bz = Math.floor(i / 20) * 10;
                actors['p' + i] = {translation: [bx + f.tick * 0.25, 0, bz + ((i % 3) - 1) * f.tick * 0.1]};
            }
            actors.turretBase = {translation: [20 + f.tick * 0.1, 0, 20]};
            actors.turretBarrel = {translation: [20 + f.tick * 0.1, 1.5, 20]};
            return {state: {publicScore: f.tick, secretSeed: "hidden", blueIntel: "north"}, actors};
        }}"#;
        let net_cfg = json!({
            "relevancy": {"cellSize": 16, "radius": 35, "dormancyTicks": 2, "byteBudget": 360},
            "stateVisibility": {
                "publicScore": "all",
                "secretSeed": "serverOnly",
                "blueIntel": "team"
            },
            "stateTeams": {"blueIntel": "blue"}
        });
        let (project, code) = projected_scene(script, Value::Array(entity_list), net_cfg);
        let mut run = project::run(&project, &code, 7, 0).unwrap();
        let source = Source {
            project: project.clone(),
            code,
            seal: "seal".into(),
        };
        let seats: Vec<Seat> = (0..SEAT_COUNT)
            .map(|i| Seat {
                axes: vec!["moveX".into(), "moveY".into()],
                entities: vec![format!("p{i}")],
                ui: false,
                team: Some(if i % 2 == 0 { "blue" } else { "red" }.into()),
            })
            .collect();
        let mut cfg = scripted_config(&source, seats);
        cfg.mode = ReplicationMode::Projected;
        cfg.compact_inputs = true;

        let mut slab = TickSlab::new(&project);
        slab.capture(0, &run.state, &project);

        let client_ids: Vec<String> = (0..SEAT_COUNT).map(|i| format!("player-{i}")).collect();
        let interests: Vec<Interest> = (0..SEAT_COUNT).map(|_| Interest::default()).collect();
        let mut seq_states: Vec<SeatProjectionState> =
            (0..SEAT_COUNT).map(|_| SeatProjectionState::default()).collect();
        let mut par_states: Vec<SeatProjectionState> =
            (0..SEAT_COUNT).map(|_| SeatProjectionState::default()).collect();

        // Compare baseline (tick 0) AND 4 incremental ticks under budget saturation & dormancy.
        for step_idx in 0..=4u32 {
            if step_idx > 0 {
                run.step().unwrap();
                slab.capture(run.state.tick, &run.state, &project);
            }
            let grid = SpatialGrid::build(&slab, 16.0);
            let is_baseline = step_idx == 0;
            let from_tick = step_idx.saturating_sub(1);
            let terrain = run.nav.stage.as_deref().map(|s| &s.terrain);

            let mut seq_packets = Vec::with_capacity(SEAT_COUNT);
            for i in 0..SEAT_COUNT {
                let viewer = ViewerContext {
                    client_id: &client_ids[i],
                    seat: Some(i),
                    generation: 1,
                    team: cfg.seats[i].team.as_deref(),
                    interest: &interests[i],
                    ack: step_idx,
                    ack_seq: Some(step_idx),
                    ack_tick: Some(step_idx),
                    next_seq: step_idx + 1,
                    last_requested: step_idx,
                    status: "connected",
                };
                let pkt = project_for_seat(
                    &cfg,
                    &project,
                    &run,
                    &slab,
                    &grid,
                    &viewer,
                    &mut seq_states[i],
                    from_tick,
                    is_baseline,
                    false,
                    vec![],
                    None,
                )
                .unwrap();
                seq_packets.push(pkt);
            }

            let mut jobs: Vec<SeatProjectionJob<'_>> = par_states
                .iter_mut()
                .enumerate()
                .map(|(i, st)| SeatProjectionJob {
                    viewer: ViewerContext {
                        client_id: &client_ids[i],
                        seat: Some(i),
                        generation: 1,
                        team: cfg.seats[i].team.as_deref(),
                        interest: &interests[i],
                        ack: step_idx,
                        ack_seq: Some(step_idx),
                        ack_tick: Some(step_idx),
                        next_seq: step_idx + 1,
                        last_requested: step_idx,
                        status: "connected",
                    },
                    state: st,
                    from_tick,
                    is_baseline,
                    rewound: false,
                    visible_events: vec![],
                    clock_json: None,
                })
                .collect();

            let par_packets = project_seats_parallel(
                &cfg,
                &project,
                &run.state,
                terrain,
                &slab,
                &grid,
                &mut jobs,
            );
            assert_eq!(par_packets.len(), SEAT_COUNT);

            for i in 0..SEAT_COUNT {
                let seq_pkt = &seq_packets[i];
                let par_pkt = par_packets[i].as_ref().unwrap();
                let seq_bytes = codec::encode_delta(&seq_pkt.binary).unwrap();
                let par_bytes = codec::encode_delta(&par_pkt.binary).unwrap();
                assert_eq!(
                    par_bytes, seq_bytes,
                    "tick {step_idx} seat {i} binary delta diverged between parallel and sequential projection"
                );
                assert_eq!(par_pkt.projected_digest, seq_pkt.projected_digest);
                assert_eq!(par_pkt.json, seq_pkt.json);
                assert_eq!(par_pkt.selected_ids, seq_pkt.selected_ids);
                assert_eq!(par_pkt.deferred_ids, seq_pkt.deferred_ids);
                assert_eq!(par_pkt.removed_ids, seq_pkt.removed_ids);
                assert_eq!(par_pkt.binary.seat, i as u8);
            }

            for i in 0..SEAT_COUNT {
                assert_eq!(par_states[i].known_names, seq_states[i].known_names);
                assert_eq!(par_states[i].sent_baselines, seq_states[i].sent_baselines);
                assert_eq!(par_states[i].sent_components, seq_states[i].sent_components);
                assert_eq!(par_states[i].starvation, seq_states[i].starvation);
                assert_eq!(par_states[i].last_state_hash, seq_states[i].last_state_hash);
                assert_eq!(par_states[i].last_tick, seq_states[i].last_tick);
                assert_eq!(par_states[i].total_delivered, seq_states[i].total_delivered);
                assert_eq!(par_states[i].total_deferred, seq_states[i].total_deferred);
            }
        }

        // Also verify sequential fallback path (< 8 seats) matches `project_for_seat` byte-for-byte.
        let grid = SpatialGrid::build(&slab, 16.0);
        let terrain = run.nav.stage.as_deref().map(|s| &s.terrain);
        let mut small_seq: Vec<SeatProjectionState> =
            (0..4).map(|_| SeatProjectionState::default()).collect();
        let mut small_par: Vec<SeatProjectionState> =
            (0..4).map(|_| SeatProjectionState::default()).collect();
        let mut small_jobs: Vec<SeatProjectionJob<'_>> = small_par
            .iter_mut()
            .enumerate()
            .map(|(i, st)| SeatProjectionJob {
                viewer: ViewerContext {
                    client_id: &client_ids[i],
                    seat: Some(i),
                    generation: 1,
                    team: cfg.seats[i].team.as_deref(),
                    interest: &interests[i],
                    ack: 0,
                    ack_seq: None,
                    ack_tick: None,
                    next_seq: 1,
                    last_requested: 0,
                    status: "connected",
                },
                state: st,
                from_tick: 0,
                is_baseline: true,
                rewound: false,
                visible_events: vec![],
                clock_json: None,
            })
            .collect();
        let small_out = project_seats_parallel(
            &cfg,
            &project,
            &run.state,
            terrain,
            &slab,
            &grid,
            &mut small_jobs,
        );
        for i in 0..4 {
            let viewer = ViewerContext {
                client_id: &client_ids[i],
                seat: Some(i),
                generation: 1,
                team: cfg.seats[i].team.as_deref(),
                interest: &interests[i],
                ack: 0,
                ack_seq: None,
                ack_tick: None,
                next_seq: 1,
                last_requested: 0,
                status: "connected",
            };
            let expected = project_for_seat(
                &cfg,
                &project,
                &run,
                &slab,
                &grid,
                &viewer,
                &mut small_seq[i],
                0,
                true,
                false,
                vec![],
                None,
            )
            .unwrap();
            assert_eq!(
                codec::encode_delta(&small_out[i].as_ref().unwrap().binary).unwrap(),
                codec::encode_delta(&expected.binary).unwrap()
            );
        }
    }

    #[test]
    fn projected_room_emits_ack_seq_in_json_and_binary_for_players_and_omits_for_spectators() {
        let script = r#"return {step(f){
            const x = (f.state.x || 0) + (f.input.moveX || 0) * 0.5;
            return {state: {x}, actors: {hero: {translation: [x, 0, 0]}}};
        }}"#;
        let entities = json!([
            {"id":"hero","name":"Hero","components":{"Transform":{"translation":[0,0,0]},"Driver":{}}}
        ]);
        let net_cfg = json!({"relevancy": {"cellSize": 16, "radius": 80, "dormancyTicks": 0, "byteBudget": 2048}});
        let (project, code) = projected_scene(script, entities, net_cfg);
        let source = Source { project, code, seal: "ack-seal".into() };
        let seats = vec![Seat { axes: vec!["moveX".into()], entities: vec!["hero".into()], ui: false, team: None }];
        let mut cfg = scripted_config(&source, seats);
        cfg.mode = ReplicationMode::Projected;
        cfg.diagnostics = DiagnosticsMode::Off;
        let mut room = Room::new(cfg, &source).unwrap();
        join(&mut room, &source, "alice", 0).unwrap();

        for seq in 1..=3u32 {
            room.apply(
                &source,
                "network.input",
                &json!({"client": "alice", "sequence": seq, "input": {"moveX": 1.0}}),
            )
            .unwrap();
            room.apply(&source, "network.advance", &json!({"ticks": 1}))
                .unwrap();
        }
        let pkt = room.sync_projected("alice", 1, Some(1), None, None).unwrap();
        assert_eq!(pkt.json["ackSeq"], json!(3));
        assert_eq!(pkt.json["lastAckSeq"], json!(3));
        assert_eq!(pkt.json["ackTick"], json!(3));
        let wire = codec::encode_delta(&pkt.binary).unwrap();
        assert_ne!(wire[2] & FLAG_ACK_SEQ, 0);
        let decoded = codec::decode_delta(&wire).unwrap();
        assert_eq!(decoded.ack_seq, Some(3));
        assert_eq!(decoded.ack_tick, Some(3));

        // Spectators do NOT carry per-seat ackSeq (`FLAG_ACK_SEQ` remains clear).
        let mut spec_state = SeatProjectionState::default();
        let spec_pkt = room
            .sync_spectator_projected("spec-1", None, None, &mut spec_state, None)
            .unwrap();
        assert!(spec_pkt.json.get("ackSeq").is_none());
        let spec_wire = codec::encode_delta(&spec_pkt.binary).unwrap();
        assert_eq!(spec_wire[2] & FLAG_ACK_SEQ, 0);
        assert_eq!(codec::decode_delta(&spec_wire).unwrap().ack_seq, None);
    }
}
