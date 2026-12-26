//! Box3D Soft Step (`TGS_Soft`) island constraint pipeline.
//!
//! Replaces legacy split-impulse PGS, `JOINT_SWEEPS = 3`, and coplanar centroid
//! hacks with per-point `ContactConstraint` manifolds and Schur-complement
//! `JointWorkspace` rows operating on L1-hot [`SolverBody`] slices.
//!
//! - Fast path (`step_tick`): broadphase + parallel narrowphase once per tick
//!   with speculative margins, island-level sleeping, and all `config.substeps`
//!   substeps solved in-place per parallel island task (including 3D worlds
//!   whose `ccd: true` bodies stay inside the speculative envelope).
//! - Substepped path (`step_substep` + `ccd::travel_islands`): used when fast
//!   `ccd: true` bullet TOI, custom `WaterField`, planar mode, or dynamic
//!   `Body.frame` requires per-substep narrowphase or per-island CCD barriers.
use super::contact_solver::{ContactConstraint, ContactPoint};
use super::graph::{COLOR_COUNT, ColorGraph};
use super::joint_solver::{self, JointPasses, JointRow, JointState, JointWorkspace};
use super::joint_tree::{self, Bonds};
use super::solver_types::{LocalPair, SLOP, Softness, SolverBody};
use super::wide::{self, WIDE_LANES, WideColorBatch, WideContact1};
use super::*;
use crate::parallel::{
    SyncMutPtr, par_for_each_mut_chunks, par_for_each_mut_dynamic, par_ranges, par_stages, with_threads,
};
use std::cell::RefCell;
use std::ops::Range;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Least work worth waking other threads for, in weighted substep rows.
const ISLAND_WORK_THRESHOLD: usize = if cfg!(debug_assertions) { 8 } else { 128 };
/// Small islands share a task up to about this many weighted substep rows.
const TASK_WEIGHT: usize = if cfg!(debug_assertions) { 1 } else { 64 };
/// Minimum contact count in an active island to route through the deterministic
/// Box3D graph-colored 4-wide SoA solver instead of the in-place per-island solver.
/// Must NEVER depend on `threads()`.
const LARGE_ISLAND_GRAPH_THRESHOLD: usize = if cfg!(debug_assertions) { 32 } else { 128 };
/// Minimum joint count in a single active island to route through the outer
/// graph-colored solver (medium ragdoll clusters parallelize better across islands).
const LARGE_JOINT_ISLAND_GRAPH_THRESHOLD: usize = if cfg!(debug_assertions) { 64 } else { 512 };
/// Minimum dynamic bodies in a large island before parallelizing kick / drift.
const LARGE_BODY_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 256 } else { 1024 };
/// Minimum touches in a large island before parallelizing `ContactConstraint::prepare`.
const LARGE_PREPARE_PARALLEL_THRESHOLD: usize = 128;
/// Minimum total packed 4-wide blocks across all colors before parallelizing
/// single-barrier Jacobian refresh or Stage 2 unpack.
const LARGE_WIDE_FLAT_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 16 } else { 64 };
/// Minimum touches in a large island before parallelizing manifold/event export.
const LARGE_EXPORT_PARALLEL_THRESHOLD: usize = 256;
/// Target 4-wide SoA blocks per worker for per-color `solve_parallel` / `apply_restitution_parallel`.
/// Keeps tiny tail colors serial (0 barriers) while scaling workers proportionally to color size.
const WIDE_SOLVE_BLOCKS_PER_WORKER: usize = if cfg!(debug_assertions) { 4 } else { 12 };
/// Target 4-wide SoA blocks per worker for lighter per-color `warm_start_parallel`.
const WIDE_WARM_BLOCKS_PER_WORKER: usize = if cfg!(debug_assertions) { 4 } else { 128 };
/// Target multi-point contacts per worker for per-color multi-point passes.
const MULTI_CONTACTS_PER_WORKER: usize = 16;
/// Minimum joint groups in a color before dispatching parallel joint passes.
const JOINT_COLOR_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 16 } else { 128 };
/// Minimum chunk of joint groups per worker in a parallel joint color pass.
const JOINT_COLOR_MIN_CHUNK: usize = if cfg!(debug_assertions) { 4 } else { 16 };
/// Threads share a colour in pieces of so many joints.
const JOINTS_PER_SHARE: usize = if cfg!(debug_assertions) { 4 } else { 16 };
/// From this many coloured joints on, threads share the passes over them. With
/// fewer, waiting for each other costs more than it spares.
const SHARED_COLORED_JOINTS: usize = if cfg!(debug_assertions) { 32 } else { 1000 };
/// More threads than this gain nothing there.
const MOST_JOINT_THREADS: usize = 8;
/// So many joints of one colour make a part of the gradient step.
const JOINTS_PER_PART: usize = if cfg!(debug_assertions) { 8 } else { 128 };

#[cfg(test)]
thread_local! {
    /// Constraint passes this thread solved across parallel dynamic islands.
    pub(crate) static ISLAND_SPLITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Large-island graph-colored wide-SoA solves this thread dispatched in parallel.
    pub(crate) static GRAPH_SPLITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
#[unsafe(no_mangle)]
extern "C" fn __pe_world_test_graph_splits() -> usize {
    GRAPH_SPLITS.with(std::cell::Cell::get)
}

/// One candidate solid dynamic contact pair entering island construction.
#[derive(Clone, Copy)]
struct Touch {
    /// Index of the pair's patch in `Memory::patches`.
    patch: u32,
    /// Index of the pair's cached warm-start manifold, or `u32::MAX` if none.
    cached: u32,
    /// Contact point count in `patch` (1..=4).
    rows: u32,
}

/// A group of dynamic bodies connected by contacts and joints. No impulse
/// leaves an island, so islands solve in parallel with bit-identical results.
#[derive(Clone, Default)]
struct Island {
    bodies: Range<usize>,
    touches: Range<usize>,
    links: Range<usize>,
    weight: usize,
    dormant: bool,
}

/// Reusable per-island working buffers for the Soft Step substep loop.
#[derive(Default)]
struct IslandRows {
    moving: Vec<SolverBody>,
    contacts: Vec<ContactConstraint>,
    joint_states: Vec<JointState>,
    joint_ws: JointWorkspace,
    assemblies: Vec<Assembly>,
    /// How many of them are in use.
    assembled: usize,
    /// Maps each contact slot in `contacts` back to its global `touch` index.
    touch_indices: Vec<u32>,
}

/// Consecutive active islands dispatched together to one worker thread.
struct Task {
    islands: Range<usize>,
    weight: usize,
}

/// Sparse cross-island results merged deterministically after workers join.
#[derive(Default)]
struct Shared {
    /// `(touch_idx, body_global, support_global, normal_toward_body)` for
    /// kinematic bodies touched by multiple islands.
    supports: Vec<(u32, u32, u32, V)>,
    /// Earliest failing `(body_global, message)` across parallel islands.
    error: Option<(usize, String)>,
}

impl Shared {
    fn record_error(&mut self, body_idx: usize, err: String) {
        if self.error.as_ref().is_none_or(|(old, _)| body_idx < *old) {
            self.error = Some((body_idx, err));
        }
    }
}

/// Reusable per-color joint batch for large jointed islands.
#[derive(Default)]
struct JointColorBatch {
    /// Contiguous [`JointRow`]s for all active joints in this color, with
    /// `row.pair` mapped to `(0, 1)` for conflict-free 2-body local solves.
    rows: Vec<JointRow>,
    /// `(row_range, orig_pair, local_joint_state_index)` per active joint in this color.
    groups: Vec<(Range<usize>, LocalPair, u32)>,
}

/// Reusable large-island graph-colored wide-SoA solver workspace retained inside
/// [`Scratch`] across ticks for zero per-tick heap allocations after warmup.
#[derive(Default)]
struct LargeIslandScratch {
    rows: IslandRows,
    color_graph: ColorGraph,
    /// One reusable [`WideColorBatch`] per active parallel contact color.
    wide_batches: Vec<WideColorBatch>,
    /// One reusable [`JointColorBatch`] per active parallel joint color.
    joint_batches: Vec<JointColorBatch>,
    /// Serial fallback bucket for overflow joints.
    joint_overflow: JointColorBatch,
    /// Pre-resolved local `(a, b)` body indices for every touch in the large island.
    touch_pairs: Vec<LocalPair>,
    /// Pre-resolved local `(a, b)` body indices for every joint in the large island.
    joint_pairs: Vec<LocalPair>,
    /// `global_body_idx -> local_moving_idx` lookup for non-active bodies in a
    /// large island (`NONE` when unmapped). Always reset via `non_active_dirty`.
    non_active_local: Vec<u32>,
    /// Global indices touched in `non_active_local` so reset is `O(K)`.
    non_active_dirty: Vec<u32>,
}

#[derive(Clone, Copy)]
struct TouchResult {
    pair: Pair,
    contact: Contact,
    feature: geometry::Feature,
    impulse: f64,
    tangent_impulse: f64,
    closing_speed: f64,
    tangent_speed: f64,
}

/// Reusable scratch memory kept on the calling thread between ticks.
/// Carries zero simulation state: every tick refills all buffers from scratch.
#[derive(Default)]
pub(super) struct Scratch {
    /// Memory of `Memory::patches` between ticks (always cleared).
    pub(super) patches: Vec<Witnessed>,
    earlier: Vec<Witnessed>,
    fresh: Vec<usize>,
    unseen: Vec<(Pair, Observation)>,
    pending_sensors: Vec<Pair>,
    pending_kinematic: Vec<Pair>,
    touches: Vec<Touch>,
    has_resting_support: Vec<bool>,
    parent: Vec<usize>,
    /// Island index of each body, then its local index inside that island.
    slot: Vec<u32>,
    islands: Vec<Island>,
    island_bodies: Vec<u32>,
    island_touches: Vec<u32>,
    island_links: Vec<u32>,
    tasks: Vec<Task>,
    large_island_indices: Vec<usize>,
    large_scratch: LargeIslandScratch,
    check_rows: Vec<JointRow>,
    touch_results: Vec<Option<TouchResult>>,
    exported: Vec<Option<CachedManifold>>,
    dormant_manifolds: Vec<CachedManifold>,
    /// Per-active-island state held across drift in the per-substep path.
    substep_islands: Vec<IslandRows>,
    active_island_indices: Vec<usize>,
}

#[cfg(test)]
impl Scratch {
    /// Bytes of all buffers. A new buffer must be named here to compile.
    pub(super) fn bytes(&self) -> usize {
        fn of<T>(list: &Vec<T>) -> usize {
            list.capacity() * size_of::<T>()
        }
        fn assembly(a: &Assembly) -> usize {
            of(&a.states) + a.ws.bytes() + of(&a.bodies) + of(&a.places)
        }
        fn island_rows(r: &IslandRows) -> usize {
            let IslandRows {
                moving,
                contacts,
                joint_states,
                joint_ws,
                assemblies,
                assembled: _,
                touch_indices,
            } = r;
            let rows = joint_ws.bytes() + assemblies.iter().map(assembly).sum::<usize>();
            of(moving) + of(contacts) + of(joint_states) + rows + of(assemblies) + of(touch_indices)
        }
        fn joint_batch(b: &JointColorBatch) -> usize {
            of(&b.rows) + of(&b.groups)
        }
        fn wide_batch(b: &WideColorBatch) -> usize {
            of(&b.blocks) + of(&b.multi)
        }
        let Self {
            patches,
            earlier,
            fresh,
            unseen,
            pending_sensors,
            pending_kinematic,
            touches,
            has_resting_support,
            parent,
            slot,
            islands,
            island_bodies,
            island_touches,
            island_links,
            tasks,
            large_island_indices,
            large_scratch,
            check_rows,
            touch_results,
            exported,
            dormant_manifolds,
            substep_islands,
            active_island_indices,
        } = self;
        let LargeIslandScratch {
            rows,
            color_graph,
            wide_batches,
            joint_batches,
            joint_overflow,
            touch_pairs,
            joint_pairs,
            non_active_local,
            non_active_dirty,
        } = large_scratch;
        of(patches)
            + of(earlier)
            + of(fresh)
            + of(unseen)
            + of(pending_sensors)
            + of(pending_kinematic)
            + of(touches)
            + of(has_resting_support)
            + of(parent)
            + of(slot)
            + of(islands)
            + of(island_bodies)
            + of(island_touches)
            + of(island_links)
            + of(tasks)
            + of(large_island_indices)
            + island_rows(rows)
            + color_graph.bytes()
            + of(wide_batches)
            + wide_batches.iter().map(wide_batch).sum::<usize>()
            + of(joint_batches)
            + joint_batches.iter().map(joint_batch).sum::<usize>()
            + joint_batch(joint_overflow)
            + of(touch_pairs)
            + of(joint_pairs)
            + of(non_active_local)
            + of(non_active_dirty)
            + of(check_rows)
            + of(touch_results)
            + of(exported)
            + of(dormant_manifolds)
            + of(substep_islands)
            + substep_islands.iter().map(island_rows).sum::<usize>()
            + of(active_island_indices)
    }
}

impl Scratch {
    /// Take the retained patch buffer for this tick (cleared, keeping capacity).
    pub(super) fn take_patches(&mut self) -> Vec<Witnessed> {
        let mut patches = std::mem::take(&mut self.patches);
        patches.clear();
        self.earlier.clear();
        patches
    }
    /// Take patch memory back at the end of a tick without retaining any patch.
    pub(super) fn keep(&mut self, mut patches: Vec<Witnessed>) {
        patches.clear();
        self.patches = patches;
        self.earlier.clear();
    }
}

thread_local! {
    /// Kept by every worker for as long as it lives. Only islands below
    /// `LARGE_ISLAND_GRAPH_THRESHOLD` come here, so it stays small.
    static ISLAND_ROWS: RefCell<IslandRows> = RefCell::default();
}

const NONE: u32 = u32::MAX;
const ACTIVE: u32 = NONE - 1;

#[inline]
fn find_cached(cached: &[CachedManifold], a: &str, b: &str) -> u32 {
    cached
        .binary_search_by(|m| m.key().cmp(&(a, b)))
        .ok()
        .map_or(u32::MAX, |i| i as u32)
}

#[inline]
fn body_still(sb: &SolverBody) -> bool {
    if sb.dynamic {
        sb.sleeping && !sb.woken
    } else {
        sb.v == V::ZERO && sb.w == V::ZERO
    }
}

/// Build `SolverBody` array, `ContactConstraint`s, and `JointState`s for one island.
#[allow(clippy::too_many_arguments)]
unsafe fn prepare_island_ptr<'a>(
    scene: &Scene,
    bodies: &SyncMutPtr<Rigid<'a>>,
    patches: &[Witnessed],
    touches: &[Touch],
    slot: &[u32],
    island_bodies: &[u32],
    island_touches: &[u32],
    island_links: &[u32],
    impulses: &SyncMutPtr<[V; 2]>,
    cached_manifolds: &[CachedManifold],
    island: &Island,
    hertz: f64,
    h: f64,
    rows: &mut IslandRows,
) {
    let body = |i: usize| -> &Rigid<'a> {
        // SAFETY: Dynamic bodies belong exclusively to this island; non-dynamic are read-only.
        unsafe { &*bodies.add(i) }
    };
    let IslandRows {
        moving,
        contacts,
        joint_states,
        joint_ws,
        assemblies: _,
        assembled: _,
        touch_indices,
    } = rows;
    moving.clear();
    contacts.clear();
    joint_states.clear();
    joint_ws.clear();
    touch_indices.clear();

    for &i in &island_bodies[island.bodies.clone()] {
        moving.push(body(i as usize).to_solver_body(i as usize));
    }
    let dynamic_count = moving.len();
    let local = |i: usize, moving: &mut Vec<SolverBody>| -> u32 {
        let r = body(i);
        if r.dynamic() && !r.sleeping {
            return slot[i];
        }
        // Reuse existing non-active slot if already cloned for this island.
        for (idx, m) in moving[dynamic_count..].iter().enumerate() {
            if m.global == i as u32 {
                return (dynamic_count + idx) as u32;
            }
        }
        let sb = if r.dynamic() {
            r.to_immovable_solver_body(i)
        } else {
            r.to_solver_body(i)
        };
        moving.push(sb);
        (moving.len() - 1) as u32
    };

    let damping_ratio = f64::from(scene.config.contact_damping_ratio);
    let contact_speed = f64::from(scene.config.contact_speed);

    for &t_idx in &island_touches[island.touches.clone()] {
        let touch = &touches[t_idx as usize];
        let Witnessed {
            pair: (i, j),
            ref patch,
            ..
        } = patches[touch.patch as usize];
        let pair = (local(i, moving), local(j, moving));
        let (a_rig, b_rig) = (body(i), body(j));
        let friction = (f64::from(a_rig.body.friction) * f64::from(b_rig.body.friction)).sqrt();
        let restitution = f64::from(a_rig.body.restitution.max(b_rig.body.restitution));
        let cached = (touch.cached != u32::MAX).then(|| &cached_manifolds[touch.cached as usize]);
        let c = ContactConstraint::prepare(
            pair,
            (i, j),
            t_idx,
            &moving[pair.0 as usize],
            &moving[pair.1 as usize],
            patch,
            friction,
            restitution,
            hertz,
            damping_ratio,
            contact_speed,
            SLOP,
            h,
            cached,
        );
        contacts.push(c);
        touch_indices.push(t_idx);
    }

    for &l_idx in &island_links[island.links.clone()] {
        let link = &scene.links[l_idx as usize];
        let pair = (local(link.pair.0, moving), local(link.pair.1, moving));
        // SAFETY: Each joint belongs exclusively to this island.
        let stored = unsafe { *impulses.add(l_idx as usize) };
        joint_states.push(JointState::from_impulses(pair, l_idx, stored));
    }
}

/// Propagate wakefulness deterministically before island construction:
/// - Any enabled joint that violates `JOINT_REST`, drives a motor, or has one
///   awake dynamic end wakes both dynamic ends transitively.
/// - Moving non-frame kinematic partners approaching a sleeper wake it.
/// - Awake dynamic bodies wake touching sleepers when supporting the sleeper,
///   moving/closing fast enough (`|v| > 0.20 m/s` or closing `> 0.08 m/s`),
///   heavier (`> 2x` mass), or sharing a `Body.frame`. Gently rolling top-layer
///   bodies (`|v| <= 0.20 m/s`) solve cleanly against sleeping supports below
///   without waking an entire settled granular pile.
fn propagate_wake(
    scene: &Scene,
    bodies: &mut [Rigid],
    patches: &[Witnessed],
    touches: &[Touch],
    check_rows: &mut Vec<JointRow>,
) {
    // 1. Wake sleeping jointed pairs when a motor, spring, or snapped kinematic
    //    violates dormancy.
    for link in &scene.links {
        let (i, j) = link.pair;
        if !bodies[i].enabled || !bodies[j].enabled {
            continue;
        }
        let any_sleeper = (bodies[i].dynamic() && bodies[i].sleeping)
            || (bodies[j].dynamic() && bodies[j].sleeping);
        if !any_sleeper {
            continue;
        }
        let sa = bodies[i].to_solver_body(i);
        let sb = bodies[j].to_solver_body(j);
        if joint_solver::wakes_dormant(link.joint, &sa, &sb, scene.h, scene.tick_dt, check_rows) {
            if bodies[i].dynamic() {
                bodies[i].wake();
            }
            if bodies[j].dynamic() {
                bodies[j].wake();
            }
        }
    }

    // 2. Wake sleepers approached within tick_dt by moving non-frame kinematics.
    let wake_speed_sq = 0.20 * 0.20;
    let wake_closing = 0.08;
    for t in touches {
        let Witnessed {
            pair: (i, j),
            patch,
            ..
        } = &patches[t.patch as usize];
        let Some(c) = patch.deepest() else { continue };
        let (a_dyn, b_dyn) = (bodies[*i].dynamic(), bodies[*j].dynamic());
        if a_dyn && !b_dyn && bodies[*i].sleeping && bodies[*i].frame != Some(*j) {
            let b = &bodies[*j];
            if b.v != V::ZERO || b.w != V::ZERO {
                let vb = b.v + b.w.cross(c.p - b.p);
                if c.gap <= MARGIN || vb.dot(c.n) * scene.tick_dt >= c.gap - MARGIN {
                    bodies[*i].wake();
                }
            }
        } else if b_dyn && !a_dyn && bodies[*j].sleeping && bodies[*j].frame != Some(*i) {
            let a = &bodies[*i];
            if a.v != V::ZERO || a.w != V::ZERO {
                let va = a.v + a.w.cross(c.p - a.p);
                if c.gap <= MARGIN || va.dot(-c.n) * scene.tick_dt >= c.gap - MARGIN {
                    bodies[*j].wake();
                }
            }
        }
    }

    // 3. Deterministic fixed-point wake propagation across joints and contacts.
    let wakes_sleeper = |awake: &Rigid, sleeper: &Rigid, c: Contact, n_to_sleeper: V| -> bool {
        let touching = c.gap <= MARGIN;
        let va = awake.v + awake.w.cross(c.p - awake.p);
        let closing = va.dot(n_to_sleeper);
        let will_hit = touching || (closing > 0.0 && closing * scene.tick_dt >= c.gap - MARGIN);
        if !will_hit {
            return false;
        }
        let fast = awake.v.length_squared() > wake_speed_sq
            || awake.w.length_squared() * awake.reach().powi(2) > wake_speed_sq
            || closing > wake_closing;
        if fast {
            return true;
        }
        if !touching {
            return false;
        }
        let supports_sleeper = n_to_sleeper.dot(sleeper.up) > 0.05;
        let much_heavier = awake.mass_inv < 0.5 * sleeper.mass_inv;
        let framed = awake.frame.is_some() || sleeper.frame.is_some();
        supports_sleeper || much_heavier || framed
    };

    loop {
        let mut changed = false;
        for link in &scene.links {
            let (i, j) = link.pair;
            if !bodies[i].enabled
                || !bodies[j].enabled
                || !bodies[i].dynamic()
                || !bodies[j].dynamic()
            {
                continue;
            }
            if !bodies[i].sleeping && bodies[j].sleeping {
                bodies[j].wake();
                changed = true;
            } else if !bodies[j].sleeping && bodies[i].sleeping {
                bodies[i].wake();
                changed = true;
            }
        }
        for t in touches {
            let Witnessed {
                pair: (i, j),
                patch,
                ..
            } = &patches[t.patch as usize];
            if !bodies[*i].dynamic() || !bodies[*j].dynamic() {
                continue;
            }
            let (si, sj) = (bodies[*i].sleeping, bodies[*j].sleeping);
            if si == sj {
                continue;
            }
            let Some(c) = patch.deepest() else { continue };
            if !si && sj {
                // `i` awake, `j` sleeping; `c.n` points `j -> i`, so `-c.n` points toward `j`.
                if wakes_sleeper(&bodies[*i], &bodies[*j], c, -c.n) {
                    bodies[*j].wake();
                    changed = true;
                }
            } else if si && !sj {
                // `j` awake, `i` sleeping; `c.n` points `j -> i`, toward `i`.
                if wakes_sleeper(&bodies[*j], &bodies[*i], c, c.n) {
                    bodies[*i].wake();
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
}

/// Wake sleeping dynamic bodies under gravity that have neither a resting
/// contact support nor an anchored joint chain holding them up, and that don't
/// lie at the edge of the world.
fn wake_unsupported_sleepers(
    scene: &Scene,
    bodies: &mut [Rigid],
    has_resting_support: &[bool],
    parent: &mut Vec<usize>,
) {
    if scene.gravity == V::ZERO {
        return;
    }
    let n = bodies.len();
    let held = if scene.links.is_empty() {
        None
    } else {
        parent.clear();
        parent.extend(0..n);
        let mut anchored = bodies
            .iter()
            .enumerate()
            .map(|(i, r)| r.enabled && (!r.dynamic() || has_resting_support[i]))
            .collect::<Vec<_>>();
        for link in &scene.links {
            let (i, j) = link.pair;
            if !bodies[i].enabled || !bodies[j].enabled {
                continue;
            }
            let a = root(parent, i);
            let b = root(parent, j);
            let r = a.min(b);
            parent[a.max(b)] = r;
            anchored[r] = anchored[a] || anchored[b];
        }
        Some((0..n).map(|i| anchored[root(parent, i)]).collect::<Vec<_>>())
    };
    for (i, r) in bodies.iter_mut().enumerate() {
        if r.enabled
            && r.dynamic()
            && r.sleeping
            && r.body.gravity_scale != 0.0
            && !has_resting_support[i]
            && !held.as_ref().is_some_and(|h| h[i])
            && !r.pulled_out(scene.gravity)
        {
            r.wake();
        }
    }
}

/// Partition touching and jointed dynamic bodies into connected islands.
/// Every island lists its bodies, touches, and joints in scene order.
#[allow(clippy::too_many_arguments)]
fn build_islands(
    scene: &Scene,
    bodies: &[Rigid],
    memory: &mut Memory,
    weight_scale: usize,
    timed: bool,
) {
    let Scratch {
        touches,
        parent,
        slot,
        islands,
        island_bodies,
        island_touches,
        island_links,
        ..
    } = &mut memory.scratch;
    let patches = &memory.patches;
    let n = bodies.len();
    parent.clear();
    parent.extend(0..n);
    slot.clear();
    slot.resize(n, NONE);

    let active_dyn = |k: usize| bodies[k].dynamic() && !bodies[k].sleeping;
    let mut unite = |(i, j): Pair| {
        let both = [i, j].map(|k| {
            let active = active_dyn(k);
            if active {
                slot[k] = ACTIVE;
            }
            active
        });
        if both == [true; 2] {
            let (a, b) = (root(parent, i), root(parent, j));
            parent[a.max(b)] = a.min(b);
        }
    };
    let enabled = |(i, j): Pair| bodies[i].enabled && bodies[j].enabled;
    for t in &*touches {
        unite(patches[t.patch as usize].pair);
    }
    for (index, link) in scene.links.iter().enumerate() {
        if enabled(link.pair) {
            unite(link.pair);
        } else if timed {
            memory.impulses[index] = [V::ZERO; 2];
        }
    }

    islands.clear();
    for i in 0..n {
        if slot[i] == NONE {
            continue;
        }
        let r = root(parent, i);
        if r == i {
            slot[i] = islands.len() as u32;
            islands.push(Island::default());
        } else {
            slot[i] = slot[r];
        }
    }

    let links = || (0u32..).zip(&scene.links).filter(|(_, l)| enabled(l.pair));
    let still_idx = islands.len();
    let moves = |(i, j): Pair| active_dyn(i) || active_dyn(j);
    if links().any(|(_, l)| !moves(l.pair))
        || touches
            .iter()
            .any(|t| !moves(patches[t.patch as usize].pair))
    {
        islands.push(Island::default());
    }
    let island_of = |(i, j): Pair| match [i, j].into_iter().find(|&k| active_dyn(k)) {
        Some(k) => slot[k] as usize,
        None => still_idx,
    };

    let mut active = 0usize;
    for &k in slot.iter().filter(|&&k| k != NONE) {
        islands[k as usize].bodies.end += 1;
        active += 1;
    }
    for t in &*touches {
        let island = &mut islands[island_of(patches[t.patch as usize].pair)];
        island.touches.end += 1;
        island.weight += (t.rows as usize) * weight_scale;
    }
    let mut linked = 0usize;
    for (_, link) in links() {
        let island = &mut islands[island_of(link.pair)];
        island.links.end += 1;
        island.weight += 9 * weight_scale;
        linked += 1;
    }

    let (mut b, mut t, mut l) = (0, 0, 0);
    for island in islands.iter_mut() {
        for (range, next) in [
            (&mut island.bodies, &mut b),
            (&mut island.touches, &mut t),
            (&mut island.links, &mut l),
        ] {
            let count = range.end;
            *range = *next..*next;
            *next += count;
        }
    }

    fn fill(list: &mut [u32], range: &mut Range<usize>, value: u32) {
        list[range.end] = value;
        range.end += 1;
    }

    for (list, count) in [
        (&mut *island_bodies, active),
        (&mut *island_touches, touches.len()),
        (&mut *island_links, linked),
    ] {
        list.clear();
        list.resize(count, 0);
    }
    for (k, touch) in (0u32..).zip(&*touches) {
        fill(
            island_touches,
            &mut islands[island_of(patches[touch.patch as usize].pair)].touches,
            k,
        );
    }
    for (k, link) in links() {
        fill(island_links, &mut islands[island_of(link.pair)].links, k);
    }
    for (i, s) in (0u32..).zip(slot.iter_mut()).filter(|(_, s)| **s != NONE) {
        let b_range = &mut islands[*s as usize].bodies;
        *s = b_range.len() as u32;
        fill(island_bodies, b_range, i);
    }
}

/// Mark dormant islands (all dynamic bodies asleep, no moving non-dynamic
/// partners outside their reference frame, no waking joints), recording their
/// resting observations/supports and preserving their cached warm-start manifolds.
#[allow(clippy::too_many_arguments)]
fn classify_dormant_islands(
    scene: &Scene,
    bodies: &mut [Rigid],
    memory: &mut Memory,
    cached_manifolds: &[CachedManifold],
    frame_traj: Option<&FrameTraj>,
) -> Result<()> {
    let Scratch {
        touches,
        islands,
        island_bodies,
        island_touches,
        island_links,
        unseen,
        check_rows,
        dormant_manifolds,
        ..
    } = &mut memory.scratch;
    let patches = &memory.patches;
    dormant_manifolds.clear();

    for island in islands.iter_mut() {
        if !island.bodies.is_empty() {
            // Active islands contain only awake dynamic bodies (sleeping bodies
            // were partitioned into the dormant `island.bodies.is_empty()` bucket).
            island.dormant = false;
            continue;
        }
        // Dormant bucket: sleeping-only contacts and sleeping/immovable joints.
        // Record resting observations, supports, and preserve cached manifolds
        // and joint impulses verbatim with zero solver work.
        island.dormant = true;
        island.weight = 0;
        for &t_idx in &island_touches[island.touches.clone()] {
            let touch = &touches[t_idx as usize];
            let Witnessed {
                pair: pair @ (i, j),
                ref patch,
                ..
            } = patches[touch.patch as usize];
            if let Some((c, feat)) = patch.deepest_feature()
                && c.gap <= MARGIN
            {
                let (vn, vt) = relative_contact_speeds(&bodies[i], &bodies[j], c);
                unseen.push((
                    pair,
                    Observation {
                        contact: c,
                        feature: feat,
                        sensor: false,
                        impulse: 0.0,
                        tangent_impulse: 0.0,
                        closing_speed: vn,
                        tangent_speed: vt,
                    },
                ));
                let [a, b] = bodies
                    .get_disjoint_mut([i, j])
                    .expect("distinct validated body indices");
                for w in patch.contacts() {
                    if w.gap <= MARGIN {
                        a.mark_support(j, w.n.dot(a.up));
                        b.mark_support(i, (-w.n).dot(b.up));
                    }
                }
                if touch.cached != u32::MAX && (a.dynamic() || b.dynamic()) {
                    dormant_manifolds.push(cached_manifolds[touch.cached as usize].clone());
                }
            }
        }
    }
    let _ = (scene, frame_traj, island_bodies, island_links, check_rows);
    Ok(())
}

/// Record touching pairs from `patches` into `unseen` (sensors / non-dynamic),
/// `pending_*` (end-of-tick checks), `has_resting_support`, and `touches`.
#[allow(clippy::too_many_arguments)]
fn collect_touches(
    bodies: &mut [Rigid],
    patches: &[Witnessed],
    cached_manifolds: &[CachedManifold],
    scratch: &mut Scratch,
    allow_deferred_checks: bool,
) {
    let Scratch {
        unseen,
        pending_sensors,
        pending_kinematic,
        touches,
        has_resting_support,
        ..
    } = scratch;
    unseen.clear();
    pending_sensors.clear();
    pending_kinematic.clear();
    touches.clear();
    has_resting_support.clear();
    has_resting_support.resize(bodies.len(), false);

    for (k, Witnessed { pair, patch, .. }) in patches.iter().enumerate() {
        let pair @ (i, j) = *pair;
        let sensor = bodies[i].body.sensor || bodies[j].body.sensor;
        if sensor {
            if let Some((c, feat)) = patch.deepest_feature()
                && c.gap <= MARGIN
            {
                let (vn, vt) = relative_contact_speeds(&bodies[i], &bodies[j], c);
                unseen.push((
                    pair,
                    Observation {
                        contact: c,
                        feature: feat,
                        sensor: true,
                        impulse: 0.0,
                        tangent_impulse: 0.0,
                        closing_speed: vn,
                        tangent_speed: vt,
                    },
                ));
            } else if allow_deferred_checks {
                pending_sensors.push(pair);
            }
            continue;
        }

        let any_dynamic = bodies[i].dynamic() || bodies[j].dynamic();
        if !any_dynamic {
            if let Some((c, feat)) = patch.deepest_feature()
                && c.gap <= MARGIN
            {
                let (vn, vt) = relative_contact_speeds(&bodies[i], &bodies[j], c);
                unseen.push((
                    pair,
                    Observation {
                        contact: c,
                        feature: feat,
                        sensor: false,
                        impulse: 0.0,
                        tangent_impulse: 0.0,
                        closing_speed: vn,
                        tangent_speed: vt,
                    },
                ));
                let [a, b] = bodies
                    .get_disjoint_mut([i, j])
                    .expect("distinct validated body indices");
                for w in patch.contacts() {
                    if w.gap <= MARGIN {
                        a.mark_support(j, w.n.dot(a.up));
                        b.mark_support(i, (-w.n).dot(b.up));
                    }
                }
            } else if allow_deferred_checks
                && (bodies[i].v != V::ZERO
                    || bodies[i].w != V::ZERO
                    || bodies[j].v != V::ZERO
                    || bodies[j].w != V::ZERO)
            {
                pending_kinematic.push(pair);
            }
            continue;
        }

        let Some(c) = patch.deepest() else {
            continue;
        };
        let cached = find_cached(cached_manifolds, bodies[i].id, bodies[j].id);
        if c.gap <= MARGIN {
            let [a, b] = bodies
                .get_disjoint_mut([i, j])
                .expect("distinct validated body indices");
            if b.body.kind == BodyKind::Kinematic
                && (b.v != V::ZERO || b.w != V::ZERO)
                && a.frame != Some(j)
            {
                a.wake();
            }
            if a.body.kind == BodyKind::Kinematic
                && (a.v != V::ZERO || a.w != V::ZERO)
                && b.frame != Some(i)
            {
                b.wake();
            }
            if c.gap < -MARGIN && (a.sleeping || b.sleeping) {
                let changed = if cached == u32::MAX {
                    true
                } else {
                    let m = &cached_manifolds[cached as usize];
                    let ao = a.origin();
                    let bo = b.origin();
                    let tol = 4.0 * MARGIN;
                    c.n.dot(vec(m.normal)) < 0.999
                        || !m.points.iter().any(|pt| {
                            let wa = pt.world_a(ao, a.q);
                            let wb = pt.world_b(bo, b.q);
                            (c.p - wa).dot(c.n).abs() <= tol
                                && (c.p - wb).dot(c.n).abs() <= tol
                        })
                };
                if changed {
                    a.wake();
                    b.wake();
                }
            }
            for w in patch.contacts() {
                if w.gap <= MARGIN {
                    if w.n.dot(a.up) > 0.05 {
                        has_resting_support[i] = true;
                    }
                    if (-w.n).dot(b.up) > 0.05 {
                        has_resting_support[j] = true;
                    }
                }
            }
        }
        touches.push(Touch {
            patch: k as u32,
            cached,
            rows: patch.contacts().len() as u32,
        });
    }
}

/// Merge `unseen` and solved `touch_results` into `seen` in canonical pair order.
fn merge_observations(
    seen: &mut Observations,
    unseen: &mut Vec<(Pair, Observation)>,
    touch_results: &mut [Option<TouchResult>],
) -> Result<()> {
    for item in touch_results.iter_mut() {
        if let Some(tr) = item.take() {
            unseen.push((
                tr.pair,
                Observation {
                    contact: tr.contact,
                    feature: tr.feature,
                    sensor: false,
                    impulse: tr.impulse,
                    tangent_impulse: tr.tangent_impulse,
                    closing_speed: tr.closing_speed,
                    tangent_speed: tr.tangent_speed,
                },
            ));
        }
    }
    if unseen.is_empty() {
        return Ok(());
    }
    unseen.sort_unstable_by_key(|(pair, _)| *pair);
    for (pair, obs) in unseen.drain(..) {
        match seen.0.binary_search_by(|(known, _)| known.cmp(&pair)) {
            Ok(k) => {
                seen.0[k].1.deepen(
                    obs.contact,
                    obs.feature,
                    obs.closing_speed,
                    obs.tangent_speed,
                );
                seen.0[k].1.impulse += obs.impulse;
                seen.0[k].1.tangent_impulse += obs.tangent_impulse;
            }
            Err(k) => seen.0.insert(k, (pair, obs)),
        }
    }
    seen.check()
}

/// Shared read/write view of a parallel `step_tick` pass.
struct TickPass<'s, 'sc, 'a> {
    scene: &'s Scene<'sc>,
    bodies: SyncMutPtr<Rigid<'a>>,
    impulses: SyncMutPtr<[V; 2]>,
    peak_impulses: SyncMutPtr<[f64; 2]>,
    touch_results: SyncMutPtr<Option<TouchResult>>,
    exported: SyncMutPtr<Option<CachedManifold>>,
    patches: &'s [Witnessed],
    touches: &'s [Touch],
    cached_manifolds: &'s [CachedManifold],
    slot: &'s [u32],
    island_bodies: &'s [u32],
    island_touches: &'s [u32],
    island_links: &'s [u32],
    frame_traj: &'s FrameTraj,
    shared: Mutex<Shared>,
}

impl<'a> TickPass<'_, '_, 'a> {
    fn body(&self, i: usize) -> &Rigid<'a> {
        // SAFETY: Dynamic bodies are partitioned across islands; non-dynamic bodies are read-only.
        unsafe { &*self.bodies.add(i) }
    }

    fn share(&self, f: impl FnOnce(&mut Shared)) {
        f(&mut self.shared.lock().unwrap_or_else(|e| e.into_inner()));
    }

    fn solve_island(&self, island: &Island, rows: &mut IslandRows) {
        let substeps = usize::from(self.scene.config.substeps);
        let h = self.scene.h;
        let inv_h = 1.0 / h;
        let hertz = f64::from(self.scene.config.contact_hertz);

        // SAFETY: Reading `self.bodies` slice header only for read-only non-disjoint refs;
        // every index touched is either in `island.bodies` (exclusive to this island) or
        // non-dynamic (read-only across all islands).
        let IslandRows {
            moving,
            contacts,
            joint_states,
            joint_ws: _,
            assemblies,
            assembled: _,
            touch_indices,
        } = rows;
        moving.clear();
        contacts.clear();
        joint_states.clear();
        touch_indices.clear();

        for &i in &self.island_bodies[island.bodies.clone()] {
            moving.push(self.body(i as usize).to_solver_body(i as usize));
        }
        let dynamic_count = moving.len();
        let local = |i: usize, moving: &mut Vec<SolverBody>| -> u32 {
            let r = self.body(i);
            if r.dynamic() && !r.sleeping {
                return self.slot[i];
            }
            for (idx, m) in moving[dynamic_count..].iter().enumerate() {
                if m.global == i as u32 {
                    return (dynamic_count + idx) as u32;
                }
            }
            let sb = if r.dynamic() {
                r.to_immovable_solver_body(i)
            } else {
                r.to_solver_body(i)
            };
            moving.push(sb);
            (moving.len() - 1) as u32
        };

        let damping_ratio = f64::from(self.scene.config.contact_damping_ratio);
        let contact_speed = f64::from(self.scene.config.contact_speed);
        for &t_idx in &self.island_touches[island.touches.clone()] {
            let touch = &self.touches[t_idx as usize];
            let Witnessed {
                pair: (i, j),
                ref patch,
                ..
            } = self.patches[touch.patch as usize];
            let pair = (local(i, moving), local(j, moving));
            let (a_rig, b_rig) = (self.body(i), self.body(j));
            let friction = (f64::from(a_rig.body.friction) * f64::from(b_rig.body.friction)).sqrt();
            let restitution = f64::from(a_rig.body.restitution.max(b_rig.body.restitution));
            let cached =
                (touch.cached != u32::MAX).then(|| &self.cached_manifolds[touch.cached as usize]);
            contacts.push(ContactConstraint::prepare(
                pair,
                (i, j),
                t_idx,
                &moving[pair.0 as usize],
                &moving[pair.1 as usize],
                patch,
                friction,
                restitution,
                hertz,
                damping_ratio,
                contact_speed,
                SLOP,
                h,
                cached,
            ));
            touch_indices.push(t_idx);
        }

        for &l_idx in &self.island_links[island.links.clone()] {
            let link = &self.scene.links[l_idx as usize];
            let pair = (local(link.pair.0, moving), local(link.pair.1, moving));
            // SAFETY: Each joint belongs to exactly one island.
            let stored = unsafe { *self.impulses.add(l_idx as usize) };
            joint_states.push(JointState::from_impulses(pair, l_idx, stored));
        }

        let assembled = Assembly::divide(assemblies, joint_states, moving, usize::MAX);
        let assemblies = &mut assemblies[..assembled.unwrap_or(0)];

        // Execute all substeps of the tick in L1 cache for this island.
        for s in 0..substeps {
            // 1. Velocity kick (gravity / frame-local gravity / buoyancy / external forces / damping).
            for sb in &mut moving[..dynamic_count] {
                if sb.sleeping && !sb.woken {
                    continue;
                }
                let rigid = self.body(sb.global as usize);
                let frame = rigid.frame.map(|fi| self.frame_traj.at(fi, s));
                if let Err(err) = rigid.kick_solver_body(
                    sb,
                    self.scene.gravity,
                    self.scene.terrain,
                    self.scene.water_y,
                    frame,
                    h,
                ) {
                    self.share(|sh| sh.record_error(sb.global as usize, err));
                    return;
                }
            }

            // 2. Refresh contact Jacobians after prior substep rotations.
            if s > 0 {
                for c in &mut *contacts {
                    c.refresh_jacobians(&moving[c.pair.0 as usize], &moving[c.pair.1 as usize]);
                }
            }

            // 3. Build substep joint rows and warm-start joints & contacts.
            Assembly::each(assemblies, moving, false, true, |Assembly { states, ws, .. }, bodies| {
                let joint = |idx| self.scene.links[idx as usize].joint;
                ws.build_substep_with(joint, states, bodies, h, self.scene.tick_dt, s == 0);
                ws.warm_start(bodies);
            });
            for c in &mut *contacts {
                c.warm_start(moving, 1.0);
            }

            // 4. Biased Soft Step symmetric Gauss–Seidel solve passes.
            solve_small(assemblies, moving, contacts, inv_h, self.scene);

            // 5. Integrate positions & orientations (dynamic + kinematic partners).
            for sb in &mut moving[..dynamic_count] {
                let rigid = self.body(sb.global as usize);
                let frame = rigid
                    .frame
                    .map(|fi| (self.frame_traj.at(fi, s), self.frame_traj.at(fi, s + 1)));
                if let Err(err) = rigid.drift_solver_body(sb, frame, h) {
                    self.share(|sh| sh.record_error(sb.global as usize, err));
                    return;
                }
            }
            for sb in &mut moving[dynamic_count..] {
                if sb.v != V::ZERO || sb.w != V::ZERO {
                    sb.dp += sb.v * h;
                    if sb.w != V::ZERO {
                        sb.q = (Q::from_scaled_axis(sb.w * h) * sb.q).normalize();
                    }
                }
            }

            // 6. Refresh contact Jacobians for rotating pairs before velocity relaxation.
            for c in &mut *contacts {
                let a = &moving[c.pair.0 as usize];
                let b = &moving[c.pair.1 as usize];
                if a.w != V::ZERO || b.w != V::ZERO {
                    c.refresh_jacobians(a, b);
                }
            }

            // 7. Bias-free velocity relaxation (symmetric pass).
            Assembly::each(assemblies, moving, false, true, |Assembly { ws, .. }, bodies| {
                ws.relax(bodies, inv_h, &self.scene.joint_passes, true);
            });
            for c in contacts.iter_mut().rev() {
                c.solve(moving, inv_h, false);
            }
            if contacts.len() > 1 {
                for c in &mut *contacts {
                    c.solve(moving, inv_h, false);
                }
            }

            // 8. Post-relaxation restitution.
            for c in &mut *contacts {
                c.apply_restitution(moving);
            }

            // 9. Commit substep impulses into JointState and event totals.
            for assembly in &mut *assemblies {
                assembly.ws.commit_impulses(&mut assembly.states);
            }
            for c in &mut *contacts {
                c.record_substep_impulse();
            }
        }

        // Write back solved dynamic bodies.
        for sb in &moving[..dynamic_count] {
            // SAFETY: Dynamic bodies belong exclusively to this island.
            let r = unsafe { &mut *self.bodies.add(sb.global as usize) };
            r.p = sb.com_pos();
            r.q = sb.q;
            r.v = sb.v;
            r.w = sb.w;
            r.inverse = sb.inv_inertia;
            r.up = sb.up;
            if sb.woken {
                r.wake();
            }
            if r.body.buoyancy > 0. && r.frame.is_none() {
                let fraction =
                    surface::immersion(r.collider(), self.scene.terrain, self.scene.water_y);
                r.lift = Some(zero((fraction * f64::from(r.body.buoyancy)) as f32));
            }
        }

        // Write back joint warm-start impulses and peak substep magnitudes.
        for state in assemblies.iter().flat_map(|assembly| &assembly.states) {
            // SAFETY: Each joint belongs exclusively to this island.
            unsafe {
                *self.impulses.add(state.joint_index as usize) = state.impulses;
                let pk = &mut *self.peak_impulses.add(state.joint_index as usize);
                pk[0] = pk[0].max(state.peak_push);
                pk[1] = pk[1].max(state.peak_twist);
            }
        }

        // Export touched contact events, supports, and next-tick cached manifolds.
        for (&t_idx, c) in touch_indices.iter().zip(contacts.iter()) {
            let touch = &self.touches[t_idx as usize];
            let a = &moving[c.pair.0 as usize];
            let b = &moving[c.pair.1 as usize];
            if !c.any_touched() {
                continue;
            }
            if let Some((contact, feature, closing_speed, tangent_speed)) =
                c.deepest_touched_detail(moving)
            {
                // SAFETY: Each touch belongs exclusively to this island.
                unsafe {
                    *self.touch_results.add(t_idx as usize) = Some(TouchResult {
                        pair: c.global_pair,
                        contact,
                        feature,
                        impulse: c.total_event_impulse(),
                        tangent_impulse: c.total_tangent_impulse(),
                        closing_speed,
                        tangent_speed,
                    });
                }
            }
            c.check_supports(moving, |body_g, sup_g, n| {
                let r = self.body(body_g);
                if r.dynamic() && !r.sleeping {
                    let y = n.dot(r.up);
                    // SAFETY: Awake dynamic body belongs exclusively to this island.
                    unsafe { &mut *self.bodies.add(body_g) }.mark_support(sup_g, y);
                } else if r.dynamic() || r.body.kind == BodyKind::Kinematic {
                    self.share(|sh| sh.supports.push((t_idx, body_g as u32, sup_g as u32, n)));
                }
            });

            let manifold = if body_still(a) && body_still(b) {
                (touch.cached != u32::MAX && (a.dynamic || b.dynamic))
                    .then(|| self.cached_manifolds[touch.cached as usize].clone())
            } else {
                c.export_manifold(
                    self.body(c.global_pair.0).id,
                    self.body(c.global_pair.1).id,
                    a,
                    b,
                )
            };
            // SAFETY: Each touch belongs exclusively to this island.
            unsafe { *self.exported.add(t_idx as usize) = manifold };
        }
    }
}

#[inline]
fn dummy_contact() -> ContactConstraint {
    ContactConstraint {
        pair: (0, 0),
        global_pair: (0, 0),
        seen_index: 0,
        friction: 0.0,
        restitution: 0.0,
        softness: Softness::RIGID,
        contact_speed: 0.0,
        slop: SLOP,
        points: [ContactPoint::default(); 4],
        count: 0,
    }
}

/// Unpack a single [`WideContact1`] block back into its disjoint
/// [`ContactConstraint`] slots through a [`SyncMutPtr`] (for single-barrier
/// parallel Stage 2 unpack across all graph colors).
///
/// # Safety
/// Every active lane's `block.contact_index[k]` must be strictly unique across
/// all concurrently executing blocks and in bounds of the slice backing `contacts`.
#[inline]
unsafe fn unpack_block_ptr(block: &WideContact1, contacts: &SyncMutPtr<ContactConstraint>) {
    let lanes = (block.lane_count as usize).min(WIDE_LANES);
    for k in 0..lanes {
        let idx = block.contact_index[k] as usize;
        // SAFETY: `ColorGraph` partitions contact indices into strictly disjoint sets.
        let cp = unsafe { &mut (*contacts.add(idx)).points[0] };
        cp.normal_impulse = block.normal_impulse[k];
        cp.tangent_impulse = [block.tangent_0[k], block.tangent_1[k]];
        cp.twist_impulse = block.twist_impulse[k];
        cp.roll_impulse = [block.roll_0[k], block.roll_1[k]];
        cp.accumulated_event_impulse = block.accumulated_event_impulse[k];
        cp.bounced = block.bounced[k];
        cp.touched = block.touched[k];

        cp.ra_n = dvec3(block.ra_n_x[k], block.ra_n_y[k], block.ra_n_z[k]);
        cp.rb_n = dvec3(block.rb_n_x[k], block.rb_n_y[k], block.rb_n_z[k]);
        cp.ia_n = dvec3(block.ia_n_x[k], block.ia_n_y[k], block.ia_n_z[k]);
        cp.ib_n = dvec3(block.ib_n_x[k], block.ib_n_y[k], block.ib_n_z[k]);
        cp.normal_mass = block.normal_mass[k];

        cp.ra_t = dvec3(block.ra_t_x[k], block.ra_t_y[k], block.ra_t_z[k]);
        cp.rb_t = dvec3(block.rb_t_x[k], block.rb_t_y[k], block.rb_t_z[k]);
        cp.ia_t = dvec3(block.ia_t_x[k], block.ia_t_y[k], block.ia_t_z[k]);
        cp.ib_t = dvec3(block.ib_t_x[k], block.ib_t_y[k], block.ib_t_z[k]);

        cp.ra_u = dvec3(block.ra_u_x[k], block.ra_u_y[k], block.ra_u_z[k]);
        cp.rb_u = dvec3(block.rb_u_x[k], block.rb_u_y[k], block.rb_u_z[k]);
        cp.ia_u = dvec3(block.ia_u_x[k], block.ia_u_y[k], block.ia_u_z[k]);
        cp.ib_u = dvec3(block.ib_u_x[k], block.ib_u_y[k], block.ib_u_z[k]);

        cp.tangent_inv = [block.t_inv_aa[k], block.t_inv_ab[k], block.t_inv_bb[k]];
    }
}

/// Compute load-proportional worker count (`1..=max_threads`) for a single
/// conflict-free color batch so small tail colors stay serial (0 barriers)
/// while large colors saturate available cores.
#[inline]
fn color_workers(
    batch: &WideColorBatch,
    max_threads: usize,
    blocks_per_worker: usize,
) -> usize {
    if max_threads <= 1 {
        return 1;
    }
    let wb = batch.blocks.len() / blocks_per_worker;
    let wm = batch.multi.len() / MULTI_CONTACTS_PER_WORKER;
    wb.max(wm).min(max_threads).max(1)
}

#[cfg(debug_assertions)]
fn debug_assert_joint_color_disjoint(batch: &JointColorBatch, bodies: &[SolverBody]) {
    let mut dyn_ids = Vec::with_capacity(batch.groups.len() * 2);
    for &(_, (ai, bi), _) in &batch.groups {
        debug_assert_ne!(ai, bi, "joint pair must reference two distinct bodies");
        if bodies[ai as usize].dynamic {
            dyn_ids.push(ai);
        }
        if bodies[bi as usize].dynamic {
            dyn_ids.push(bi);
        }
    }
    dyn_ids.sort_unstable();
    for w in dyn_ids.windows(2) {
        debug_assert_ne!(
            w[0], w[1],
            "parallel JointColorBatch has conflicting dynamic body {}",
            w[0]
        );
    }
}

impl JointColorBatch {
    fn clear(&mut self) {
        self.rows.clear();
        self.groups.clear();
    }

    #[allow(clippy::too_many_arguments)]
    fn build(
        &mut self,
        bucket: &[u32],
        links: &[Link],
        states: &mut [JointState],
        bodies: &[SolverBody],
        h: f64,
        dt: f64,
        is_first_substep: bool,
    ) {
        self.clear();
        for &ji in bucket {
            let state = &mut states[ji as usize];
            let orig_pair = state.pair;
            let a = &bodies[orig_pair.0 as usize];
            let b = &bodies[orig_pair.1 as usize];
            let start = self.rows.len();
            state.pair = (0, 1);
            joint_solver::build_substep_rows(
                links[state.joint_index as usize].joint,
                state,
                a,
                b,
                h,
                dt,
                is_first_substep,
                &mut self.rows,
            );
            state.pair = orig_pair;
            let end = self.rows.len();
            if end > start {
                self.groups.push((start..end, orig_pair, ji));
            }
        }
    }

    /// Build rows for a conflict-free color using disjoint `SyncMutPtr<JointState>` access.
    ///
    /// # Safety
    /// Every `ji` in `bucket` must be unique and in bounds of `states`, and no
    /// concurrent thread may access the same `JointState` indices.
    #[allow(clippy::too_many_arguments)]
    unsafe fn build_ptr(
        &mut self,
        bucket: &[u32],
        links: &[Link],
        states: &SyncMutPtr<JointState>,
        bodies: &[SolverBody],
        h: f64,
        dt: f64,
        is_first_substep: bool,
    ) {
        self.clear();
        for &ji in bucket {
            // SAFETY: Caller guarantees unique in-bounds `ji` per color.
            let state = unsafe { &mut *states.add(ji as usize) };
            let orig_pair = state.pair;
            let a = &bodies[orig_pair.0 as usize];
            let b = &bodies[orig_pair.1 as usize];
            let start = self.rows.len();
            state.pair = (0, 1);
            joint_solver::build_substep_rows(
                links[state.joint_index as usize].joint,
                state,
                a,
                b,
                h,
                dt,
                is_first_substep,
                &mut self.rows,
            );
            state.pair = orig_pair;
            let end = self.rows.len();
            if end > start {
                self.groups.push((start..end, orig_pair, ji));
            }
        }
    }

    fn warm_start(&self, bodies: &mut [SolverBody], parallel: bool) {
        if self.groups.is_empty() {
            return;
        }
        #[cfg(debug_assertions)]
        if parallel {
            debug_assert_joint_color_disjoint(self, bodies);
        }
        if parallel && self.groups.len() >= JOINT_COLOR_PARALLEL_THRESHOLD {
            let body_ptr = SyncMutPtr::new(bodies);
            let rows = &self.rows;
            let groups = &self.groups;
            par_ranges(
                groups.len(),
                JOINT_COLOR_PARALLEL_THRESHOLD,
                JOINT_COLOR_MIN_CHUNK,
                |range| {
                    for (row_range, (ai, bi), _) in &groups[range] {
                        // SAFETY: Dynamic bodies in this color are strictly disjoint;
                        // non-dynamic bodies are read-only across all threads.
                        let mut pair_bodies = unsafe {
                            [*body_ptr.add(*ai as usize), *body_ptr.add(*bi as usize)]
                        };
                        joint_solver::warm_start_rows(&rows[row_range.clone()], &mut pair_bodies);
                        if pair_bodies[0].dynamic {
                            unsafe { *body_ptr.add(*ai as usize) = pair_bodies[0] };
                        }
                        if pair_bodies[1].dynamic {
                            unsafe { *body_ptr.add(*bi as usize) = pair_bodies[1] };
                        }
                    }
                },
            );
        } else {
            for (row_range, (ai, bi), _) in &self.groups {
                let mut pair_bodies = [bodies[*ai as usize], bodies[*bi as usize]];
                joint_solver::warm_start_rows(&self.rows[row_range.clone()], &mut pair_bodies);
                if pair_bodies[0].dynamic {
                    bodies[*ai as usize] = pair_bodies[0];
                }
                if pair_bodies[1].dynamic {
                    bodies[*bi as usize] = pair_bodies[1];
                }
            }
        }
    }

    fn commit(&self, states: &mut [JointState]) {
        for (row_range, _, ji) in &self.groups {
            joint_solver::commit_substep_impulses(
                &self.rows[row_range.clone()],
                &mut states[*ji as usize],
            );
        }
    }
}

/// Solve the joints of these colours one after the other, each forwards or
/// backwards. The colour after the last is the overflow, whose joints share
/// bodies. If `MEASURE`, return the largest change, otherwise zero. Neither
/// depends on the number of threads.
fn sweep_joints<const MEASURE: bool>(
    batches: &mut [JointColorBatch],
    overflow: &mut JointColorBatch,
    order: &[(usize, bool)],
    bodies: &mut [SolverBody],
    inv_h: f64,
    use_bias: bool,
    threads: usize,
) -> f64 {
    #[cfg(debug_assertions)]
    if threads > 1 {
        batches.iter().for_each(|batch| debug_assert_joint_color_disjoint(batch, bodies));
    }
    let colors = batches.len();
    let bodies = SyncMutPtr::new(bodies);
    let lists: Vec<_> = batches
        .iter_mut()
        .chain([overflow])
        .map(|batch| (SyncMutPtr::new(&mut batch.rows), &batch.groups[..]))
        .collect();
    let solve = |color: usize, (range, (a, b), _): &(Range<usize>, LocalPair, u32)| {
        // SAFETY: Each joint has rows of its own. Threads share only joints of one
        // colour, which have no moving body in common, and a body that cannot move
        // is copied, not written.
        unsafe {
            let rows = std::slice::from_raw_parts_mut(lists[color].0.add(range.start), range.len());
            let [a, b] = [a, b].map(|&i| bodies.add(i as usize));
            match ((*a).dynamic, (*b).dynamic) {
                (true, true) => joint_solver::solve_joint::<MEASURE>(rows, &mut *a, &mut *b, inv_h, use_bias),
                (true, false) => joint_solver::solve_joint::<MEASURE>(rows, &mut *a, &mut { *b }, inv_h, use_bias),
                (false, _) => joint_solver::solve_joint::<MEASURE>(rows, &mut { *a }, &mut *b, inv_h, use_bias),
            }
        }
    };
    if threads <= 1 {
        let mut change = 0f64;
        for &(color, forward) in order {
            let groups = lists[color].1.iter();
            let solve = |group| solve(color, group);
            change = if forward {
                groups.map(solve).fold(change, f64::max)
            } else {
                groups.rev().map(solve).fold(change, f64::max)
            };
        }
        return change;
    }
    let share = |color: usize| if color < colors { JOINTS_PER_SHARE } else { usize::MAX };
    let stages: Vec<_> = order.iter().map(|&(color, _)| lists[color].1.len().div_ceil(share(color))).collect();
    // Squares are never negative, so their bits order as they do.
    let change = AtomicU64::new(0);
    par_stages(&stages, threads, |stage, item| {
        let (color, forward) = order[stage];
        let groups = lists[color].1.chunks(share(color)).nth(item).unwrap_or(&[]).iter();
        let solve = |group| solve(color, group);
        let largest = if forward {
            groups.map(solve).fold(0f64, f64::max)
        } else {
            groups.rev().map(solve).fold(0f64, f64::max)
        };
        if MEASURE {
            change.fetch_max(largest.to_bits(), Ordering::Relaxed);
        }
    });
    f64::from_bits(change.into_inner())
}

/// The rows of each coloured joint with its bodies, in parts of a fixed size and
/// order.
fn colored_joints<'a>(
    batches: &'a [JointColorBatch],
    overflow: &'a JointColorBatch,
) -> impl Iterator<Item: Iterator<Item = (LocalPair, &'a [JointRow])> + Clone + Send> {
    batches.iter().chain([overflow]).flat_map(|batch| {
        let part = |groups: &'a [(Range<usize>, LocalPair, u32)]| {
            groups.iter().map(|(range, pair, _)| (*pair, &batch.rows[range.clone()]))
        };
        batch.groups.chunks(JOINTS_PER_PART).map(part)
    })
}

/// The rows of the parts of [`colored_joints`].
fn colored_rows<'a>(
    batches: &'a mut [JointColorBatch],
    overflow: &'a mut JointColorBatch,
) -> impl Iterator<Item = &'a mut [JointRow]> {
    batches.iter_mut().chain([overflow]).flat_map(|batch| {
        let mut rest = &mut batch.rows[..];
        batch.groups.chunks(JOINTS_PER_PART).map(move |groups| {
            let count = groups[groups.len() - 1].0.end - groups[0].0.start;
            let part;
            (part, rest) = std::mem::take(&mut rest).split_at_mut(count);
            part
        })
    })
}

/// Joints of an island that share no moving body with its other joints, like one
/// ragdoll in a pile.
#[derive(Default)]
struct Assembly {
    states: Vec<JointState>,
    ws: JointWorkspace,
    /// Copies of its bodies, and their places in the island. Empty if it is the
    /// only one, which works on the bodies of the island.
    bodies: Vec<SolverBody>,
    places: Vec<u32>,
    /// Whether the contacts of this substep need another pass.
    busy: bool,
}

impl Assembly {
    /// Sort the joints of an island into `assemblies` and return how many of them
    /// are in use, or `None` if one would have at least `most` joints.
    fn divide(
        assemblies: &mut Vec<Self>,
        states: &[JointState],
        bodies: &[SolverBody],
        most: usize,
    ) -> Option<usize> {
        if states.is_empty() {
            return Some(0);
        }
        let mut bonds = Bonds::new(bodies.len());
        for state in states {
            bonds.join(state.pair, bodies);
        }
        let mut owner = vec![NONE; bodies.len()];
        let mut count = 0;
        for state in states {
            let (a, b) = state.pair;
            let own = &mut owner[bonds.root(if bodies[a as usize].dynamic { a } else { b }) as usize];
            if *own == NONE {
                *own = count as u32;
                if assemblies.len() == count {
                    assemblies.push(Self::default());
                }
                assemblies[count].states.clear();
                count += 1;
            }
            assemblies[*own as usize].states.push(*state);
        }
        let used = &mut assemblies[..count];
        if used.iter().any(|assembly| assembly.states.len() >= most) {
            return None;
        }
        for Self { states, ws, places, .. } in used {
            ws.clear();
            places.clear();
            if count == 1 {
                break;
            }
            places.extend(states.iter().flat_map(|state| [state.pair.0, state.pair.1]));
            places.sort_unstable();
            places.dedup();
            let place = |i: u32| places.partition_point(|&place| place < i) as u32;
            for state in states {
                state.pair = (place(state.pair.0), place(state.pair.1));
            }
        }
        Some(count)
    }

    /// Run `f` on every assembly and its bodies. If `parallel`, threads share them.
    /// Only the speeds of the bodies may have changed since the last time, unless
    /// they are `moved`.
    fn each(
        assemblies: &mut [Self],
        moving: &mut [SolverBody],
        parallel: bool,
        moved: bool,
        f: impl Fn(&mut Self, &mut [SolverBody]) + Sync,
    ) {
        if let [only] = assemblies {
            f(only, moving);
            return;
        }
        let moving = SyncMutPtr::new(moving);
        par_for_each_mut_dynamic(assemblies, if parallel { 2 } else { usize::MAX }, |_, assembly| {
            let mut bodies = std::mem::take(&mut assembly.bodies);
            // SAFETY: No two assemblies share a dynamic body, and only those are
            // written.
            let island = |i: u32| unsafe { moving.add(i as usize) };
            if moved {
                bodies.clear();
                bodies.extend(assembly.places.iter().map(|&i| unsafe { *island(i) }));
            } else {
                for (body, &i) in bodies.iter_mut().zip(&assembly.places) {
                    let from = unsafe { &*island(i) };
                    (body.v, body.w, body.woken) = (from.v, from.w, from.woken);
                }
            }
            f(assembly, &mut bodies);
            for (body, &i) in bodies.iter().zip(&assembly.places) {
                if body.dynamic {
                    let to = unsafe { &mut *island(i) };
                    (to.v, to.w, to.woken) = (body.v, body.w, body.woken);
                }
            }
            assembly.bodies = bodies;
        });
    }

    /// All passes of an island before its bodies move. `contacts` solves the
    /// contacts once, in each of the first `contact_passes` between the way there
    /// and back over the joints, and after the passes over joints that follow. As
    /// those leave the contacts out, each assembly runs them alone until it has
    /// settled. `free` tells that there are no contacts.
    fn solve(
        assemblies: &mut [Self],
        moving: &mut [SolverBody],
        inv_h: f64,
        passes: &JointPasses,
        free: bool,
        parallel: bool,
        contact_passes: usize,
        mut contacts: impl FnMut(&mut [SolverBody]),
    ) {
        for pass in 0..contact_passes {
            Self::each(assemblies, moving, parallel, false, |Self { ws, .. }, bodies| {
                ws.solve_there(bodies, inv_h, free);
            });
            contacts(moving);
            Self::each(assemblies, moving, parallel, false, |Self { ws, busy, .. }, bodies| {
                let settled = passes.settled(ws.solve_back(bodies, inv_h, pass, passes, free));
                *busy = !settled && passes.bias > contact_passes;
                if *busy && pass + 1 == contact_passes {
                    if !ws.settle(bodies, inv_h, contact_passes, passes) {
                        ws.solve_there(bodies, inv_h, free);
                    } else if free {
                        *busy = false;
                    } else {
                        ws.forget();
                    }
                }
            });
        }
        if assemblies.iter().any(|assembly| assembly.busy) {
            contacts(moving);
            Self::each(assemblies, moving, parallel, false, |Self { ws, busy, .. }, bodies| {
                if *busy {
                    ws.solve_back(bodies, inv_h, passes.bias - 1, passes, free);
                } else {
                    ws.solve_dir(bodies, inv_h, true, false);
                }
            });
        }
    }
}

/// All passes of a small island before its bodies move. Those over contacts go
/// there and back.
fn solve_small(
    assemblies: &mut [Assembly],
    moving: &mut [SolverBody],
    contacts: &mut [ContactConstraint],
    inv_h: f64,
    scene: &Scene,
) {
    let free = contacts.is_empty();
    Assembly::solve(assemblies, moving, inv_h, &scene.joint_passes, free, false, scene.bias_iters, |moving| {
        for c in &mut *contacts {
            c.solve(moving, inv_h, true);
        }
        if contacts.len() > 1 {
            for c in contacts.iter_mut().rev() {
                c.solve(moving, inv_h, true);
            }
        }
    });
}

/// Solve all contacts of a large island once before its bodies move.
fn solve_contacts(
    batches: &mut [WideColorBatch],
    overflow: &[u32],
    contacts: &mut [ContactConstraint],
    moving: &mut [SolverBody],
    inv_h: f64,
    max_threads: usize,
) {
    for batch in batches {
        let workers = color_workers(batch, max_threads, WIDE_SOLVE_BLOCKS_PER_WORKER);
        if workers > 1 {
            // SAFETY: `ColorGraph` guarantees strictly disjoint dynamic bodies per color.
            with_threads(workers, || unsafe {
                batch.solve_parallel(contacts, moving, inv_h, true);
            });
        } else {
            batch.solve(contacts, moving, inv_h, true);
        }
    }
    for &idx in overflow {
        contacts[idx as usize].solve(moving, inv_h, true);
    }
}

/// Fewer joints than this are not worth waking other threads for.
const SHARED_JOINTS: usize = if cfg!(debug_assertions) { 2 } else { 32 };

/// The exact solve of coloured joints runs on one thread, so it takes turns with
/// this many passes.
const PASSES_PER_TREE_SOLVE: usize = 4;

/// Solve coloured joints that form trees exactly if the passes take long. The
/// trees need all rows side by side, so `ws` holds a copy for each substep.
fn solve_colored_trees(
    ws: &mut JointWorkspace,
    batches: &mut [JointColorBatch],
    overflow: &mut JointColorBatch,
    bodies: &mut [SolverBody],
    inv_h: f64,
    bias: bool,
    pass: usize,
) {
    if !(pass + 1).is_multiple_of(PASSES_PER_TREE_SOLVE) {
        return;
    }
    if ws.rows.is_empty() {
        for batch in batches.iter().chain([&*overflow]) {
            for (range, pair, _) in &batch.groups {
                let rows = &batch.rows[range.clone()];
                ws.rows.extend(rows.iter().map(|row| row.between(*pair)));
            }
        }
    } else {
        let rows = batches.iter().chain([&*overflow]).flat_map(|batch| &batch.rows);
        for (copy, row) in ws.rows.iter_mut().zip(rows) {
            copy.impulse = row.impulse;
        }
    }
    ws.solve_trees(bodies, inv_h, bias, pass, false);
    let rows = batches.iter_mut().chain([overflow]).flat_map(|batch| &mut batch.rows);
    for (row, copy) in rows.zip(&ws.rows) {
        row.impulse = copy.impulse;
    }
}

/// Deterministic Box3D graph-colored 4-wide SoA solver for large connected islands.
///
/// Always executes on the outer thread (outside `IN_PARALLEL_SCOPE`) so every
/// stage — contact preparation, color packing, body integration, per-color
/// warm-start/bias/relax/restitution, Jacobian refresh, and manifold export —
/// uses the full worker pool. The choice to enter this path depends solely on
/// deterministic scene geometry (`touches + links >= LARGE_ISLAND_GRAPH_THRESHOLD`),
/// and every parallel color executes the exact IEEE-754 operation sequence of
/// serial execution (`1T == 2T == 4T == 8T == 16T == wasm32`).
#[allow(clippy::too_many_arguments)]
fn solve_large_island(
    scene: &Scene,
    bodies: &mut [Rigid],
    impulses: &mut [[V; 2]],
    peak_impulses: &mut [[f64; 2]],
    touch_results: &mut [Option<TouchResult>],
    exported: &mut [Option<CachedManifold>],
    patches: &[Witnessed],
    touches: &[Touch],
    cached_manifolds: &[CachedManifold],
    slot: &[u32],
    island_bodies: &[u32],
    island_touches: &[u32],
    island_links: &[u32],
    frame_traj: &FrameTraj,
    island: &Island,
    large: &mut LargeIslandScratch,
    shared_supports: &mut Vec<(u32, u32, u32, V)>,
) -> Result<()> {
    let substeps = usize::from(scene.config.substeps);
    let h = scene.h;
    let inv_h = 1.0 / h;
    let hertz = f64::from(scene.config.contact_hertz);
    let max_threads = threads();
    let use_parallel = max_threads > 1;

    let LargeIslandScratch {
        rows,
        color_graph,
        wide_batches,
        joint_batches,
        joint_overflow,
        touch_pairs,
        joint_pairs,
        non_active_local,
        non_active_dirty,
    } = large;

    let body_ids = &island_bodies[island.bodies.clone()];
    let touch_ids = &island_touches[island.touches.clone()];
    let link_ids = &island_links[island.links.clone()];
    let dynamic_count = body_ids.len();
    let touch_count = touch_ids.len();

    // -----------------------------------------------------------------------
    // Stage 0: Gather SolverBodies, prepare contacts (parallel), color & pack
    // -----------------------------------------------------------------------
    rows.moving.clear();
    rows.moving.reserve(dynamic_count);
    let mut has_frame = false;
    for &i in body_ids {
        let r = &bodies[i as usize];
        has_frame |= r.frame.is_some();
        rows.moving.push(r.to_solver_body(i as usize));
    }

    if non_active_local.len() < bodies.len() {
        non_active_local.resize(bodies.len(), NONE);
    }
    debug_assert!(non_active_dirty.is_empty());

    let mut resolve_local = |i: usize, moving: &mut Vec<SolverBody>| -> u32 {
        let r = &bodies[i];
        if r.dynamic() && !r.sleeping {
            return slot[i];
        }
        let existing = non_active_local[i];
        if existing != NONE {
            return existing;
        }
        let idx = moving.len() as u32;
        let sb = if r.dynamic() {
            r.to_immovable_solver_body(i)
        } else {
            r.to_solver_body(i)
        };
        moving.push(sb);
        non_active_local[i] = idx;
        non_active_dirty.push(i as u32);
        idx
    };

    rows.touch_indices.clear();
    rows.touch_indices.extend_from_slice(touch_ids);
    touch_pairs.clear();
    touch_pairs.reserve(touch_count);
    let mut any_restitution = false;
    for &t_idx in touch_ids {
        let touch = &touches[t_idx as usize];
        let (i, j) = patches[touch.patch as usize].pair;
        any_restitution |=
            bodies[i].body.restitution > 0.0 || bodies[j].body.restitution > 0.0;
        let la = resolve_local(i, &mut rows.moving);
        let lb = resolve_local(j, &mut rows.moving);
        touch_pairs.push((la, lb));
    }

    rows.joint_states.clear();
    rows.joint_states.reserve(link_ids.len());
    rows.joint_ws.clear();
    joint_pairs.clear();
    joint_pairs.reserve(link_ids.len());
    for &l_idx in link_ids {
        let link = &scene.links[l_idx as usize];
        let la = resolve_local(link.pair.0, &mut rows.moving);
        let lb = resolve_local(link.pair.1, &mut rows.moving);
        rows.joint_states
            .push(JointState::from_impulses((la, lb), l_idx, impulses[l_idx as usize]));
        joint_pairs.push((la, lb));
    }

    // Reset O(K) non-active lookup entries immediately so early error returns stay clean.
    for g in non_active_dirty.drain(..) {
        non_active_local[g as usize] = NONE;
    }

    // Build ContactConstraints in parallel into reusable buffer without redundant zero-fill.
    if rows.contacts.len() < touch_count {
        rows.contacts.resize(touch_count, dummy_contact());
    }
    let contacts = &mut rows.contacts[..touch_count];
    {
        let bodies_ref: &[Rigid] = bodies;
        let moving_ref: &[SolverBody] = &rows.moving;
        let touch_pairs_ref: &[LocalPair] = touch_pairs;
        let damping_ratio = f64::from(scene.config.contact_damping_ratio);
        let contact_speed = f64::from(scene.config.contact_speed);
        let prepare_one = |k: usize, slot_c: &mut ContactConstraint| {
            let t_idx = touch_ids[k];
            let touch = &touches[t_idx as usize];
            let Witnessed {
                pair: (i, j),
                ref patch,
                ..
            } = patches[touch.patch as usize];
            let pair = touch_pairs_ref[k];
            let (a_rig, b_rig) = (&bodies_ref[i], &bodies_ref[j]);
            let friction =
                (f64::from(a_rig.body.friction) * f64::from(b_rig.body.friction)).sqrt();
            let restitution = f64::from(a_rig.body.restitution.max(b_rig.body.restitution));
            let cached =
                (touch.cached != u32::MAX).then(|| &cached_manifolds[touch.cached as usize]);
            *slot_c = ContactConstraint::prepare(
                pair,
                (i, j),
                t_idx,
                &moving_ref[pair.0 as usize],
                &moving_ref[pair.1 as usize],
                patch,
                friction,
                restitution,
                hertz,
                damping_ratio,
                contact_speed,
                SLOP,
                h,
                cached,
            );
        };
        if use_parallel && touch_count >= LARGE_PREPARE_PARALLEL_THRESHOLD {
            par_for_each_mut_chunks(
                contacts,
                LARGE_PREPARE_PARALLEL_THRESHOLD,
                64,
                |start, chunk| {
                    for (off, slot_c) in chunk.iter_mut().enumerate() {
                        prepare_one(start + off, slot_c);
                    }
                },
            );
        } else {
            for (k, slot_c) in contacts.iter_mut().enumerate() {
                prepare_one(k, slot_c);
            }
        }
    }

    // Build deterministic ColorGraph once for the tick (independent of `threads()`).
    let body_count = rows.moving.len();
    // Joints without loops can be solved exactly. If nothing touches them, that
    // leaves no passes for the threads to share.
    let loops = rows.joint_states.len() >= LARGE_JOINT_ISLAND_GRAPH_THRESHOLD
        && joint_tree::loops(joint_pairs, &rows.moving) > 0;
    let trees = !loops;
    let most = if trees && touch_count == 0 { usize::MAX } else { LARGE_JOINT_ISLAND_GRAPH_THRESHOLD };
    let assembled = Assembly::divide(&mut rows.assemblies, &rows.joint_states, &rows.moving, most);
    let use_colored_joints = assembled.is_none();
    let assemblies = &mut rows.assemblies[..assembled.unwrap_or(0)];
    let free = touch_count == 0;
    let shared = link_ids.len() >= SHARED_COLORED_JOINTS;
    let joint_threads = if shared { max_threads.min(MOST_JOINT_THREADS) } else { 1 };
    let share_joints = use_parallel && link_ids.len() >= SHARED_JOINTS;
    if !use_colored_joints {
        rows.joint_states.clear();
    }
    {
        let moving_ref: &[SolverBody] = &rows.moving;
        let is_dynamic = |idx: u32| moving_ref[idx as usize].dynamic;
        if use_colored_joints {
            color_graph.build(body_count, is_dynamic, touch_pairs, joint_pairs);
        } else {
            color_graph.build_contacts_only(body_count, is_dynamic, touch_pairs);
        }
    }

    let active_contact_colors = color_graph.contact_parallel_colors();
    if wide_batches.len() < active_contact_colors {
        wide_batches.resize_with(active_contact_colors, WideColorBatch::new);
    }
    if use_parallel
        && active_contact_colors > 1
        && touch_count >= LARGE_PREPARE_PARALLEL_THRESHOLD
    {
        let cg_ref = &*color_graph;
        let contacts_ref: &[ContactConstraint] = contacts;
        par_for_each_mut_dynamic(&mut wide_batches[..active_contact_colors], 2, |c, batch| {
            batch.pack(cg_ref.contact_bucket(c), contacts_ref);
        });
    } else {
        for c in 0..active_contact_colors {
            wide_batches[c].pack(color_graph.contact_bucket(c), contacts);
        }
    }
    let overflow_contacts = color_graph.overflow_contacts();

    // Prefix sum of 4-wide block counts across active colors so Jacobian refresh
    // and Stage 2 unpack run in ONE single parallel dispatch across all colors.
    let mut color_block_offsets = [0usize; COLOR_COUNT + 1];
    let mut total_blocks = 0usize;
    let mut any_multi = false;
    for (c, batch) in wide_batches[..active_contact_colors].iter().enumerate() {
        color_block_offsets[c] = total_blocks;
        total_blocks += batch.blocks.len();
        any_multi |= !batch.multi.is_empty();
    }
    color_block_offsets[active_contact_colors] = total_blocks;

    let active_joint_colors = if use_colored_joints {
        let n = color_graph.joint_parallel_colors();
        if joint_batches.len() < n {
            joint_batches.resize_with(n, JointColorBatch::default);
        }
        n
    } else {
        0
    };
    let overflow_joints = color_graph.overflow_joints();

    #[cfg(test)]
    if use_parallel {
        let any_wide_parallel = wide_batches[..active_contact_colors]
            .iter()
            .any(|b| color_workers(b, max_threads, WIDE_SOLVE_BLOCKS_PER_WORKER) > 1);
        let any_joint_parallel = use_colored_joints
            && (0..active_joint_colors)
                .any(|c| color_graph.joint_bucket(c).len() >= JOINT_COLOR_PARALLEL_THRESHOLD)
            || assemblies.len() > 1;
        if any_wide_parallel || any_joint_parallel {
            GRAPH_SPLITS.with(|n| n.set(n.get() + 1));
        }
    }

    // -----------------------------------------------------------------------
    // Stage 1: Substep loop (all stages parallel across the full worker pool)
    // -----------------------------------------------------------------------
    for s in 0..substeps {
        // 1. Integrate dynamic body velocities (parallel when dynamic_count >= 1024).
        {
            let bodies_ref: &[Rigid] = bodies;
            if use_parallel && dynamic_count >= LARGE_BODY_PARALLEL_THRESHOLD {
                let kick_err: Mutex<Option<(usize, String)>> = Mutex::new(None);
                par_for_each_mut_chunks(
                    &mut rows.moving[..dynamic_count],
                    LARGE_BODY_PARALLEL_THRESHOLD,
                    32,
                    |_, chunk| {
                        for sb in chunk {
                            if sb.sleeping && !sb.woken {
                                continue;
                            }
                            let rigid = &bodies_ref[sb.global as usize];
                            let frame = rigid.frame.map(|fi| frame_traj.at(fi, s));
                            if let Err(err) = rigid.kick_solver_body(
                                sb,
                                scene.gravity,
                                scene.terrain,
                                scene.water_y,
                                frame,
                                h,
                            ) {
                                let mut guard =
                                    kick_err.lock().unwrap_or_else(|e| e.into_inner());
                                if guard
                                    .as_ref()
                                    .is_none_or(|(old, _)| (sb.global as usize) < *old)
                                {
                                    *guard = Some((sb.global as usize, err));
                                }
                            }
                        }
                    },
                );
                if let Some((_, err)) = kick_err.into_inner().unwrap_or_else(|e| e.into_inner()) {
                    return Err(err);
                }
            } else {
                for sb in &mut rows.moving[..dynamic_count] {
                    if sb.sleeping && !sb.woken {
                        continue;
                    }
                    let rigid = &bodies_ref[sb.global as usize];
                    let frame = rigid.frame.map(|fi| frame_traj.at(fi, s));
                    rigid.kick_solver_body(
                        sb,
                        scene.gravity,
                        scene.terrain,
                        scene.water_y,
                        frame,
                        h,
                    )?;
                }
            }
        }

        // 2. Build substep joint rows (if any) & warm-start joints and contacts.
        let has_joint_rows = if use_colored_joints {
            if joint_threads > 1 && active_joint_colors > 1 {
                let states_ptr = SyncMutPtr::new(&mut rows.joint_states);
                let moving_ref: &[SolverBody] = &rows.moving;
                let cg_ref = &*color_graph;
                par_for_each_mut_dynamic(
                    &mut joint_batches[..active_joint_colors],
                    2,
                    |c, batch| {
                        // SAFETY: Each color bucket contains disjoint `JointState` indices.
                        unsafe {
                            batch.build_ptr(
                                cg_ref.joint_bucket(c),
                                &scene.links,
                                &states_ptr,
                                moving_ref,
                                h,
                                scene.tick_dt,
                                s == 0,
                            );
                        }
                    },
                );
            } else {
                for c in 0..active_joint_colors {
                    joint_batches[c].build(
                        color_graph.joint_bucket(c),
                        &scene.links,
                        &mut rows.joint_states,
                        &rows.moving,
                        h,
                        scene.tick_dt,
                        s == 0,
                    );
                }
            }
            if !overflow_joints.is_empty() {
                joint_overflow.build(
                    overflow_joints,
                    &scene.links,
                    &mut rows.joint_states,
                    &rows.moving,
                    h,
                    scene.tick_dt,
                    s == 0,
                );
            } else {
                joint_overflow.clear();
            }

            rows.joint_ws.begin(&rows.moving);
            for batch in &joint_batches[..active_joint_colors] {
                batch.warm_start(&mut rows.moving, joint_threads > 1);
            }
            joint_overflow.warm_start(&mut rows.moving, false);

            joint_batches[..active_joint_colors]
                .iter()
                .any(|b| !b.groups.is_empty())
                || !joint_overflow.groups.is_empty()
        } else {
            Assembly::each(assemblies, &mut rows.moving, share_joints, true, |Assembly { states, ws, .. }, bodies| {
                let joint = |idx| scene.links[idx as usize].joint;
                ws.build_substep_with(joint, states, bodies, h, scene.tick_dt, s == 0);
                ws.warm_start(bodies);
            });
            assemblies.iter().any(|assembly| !assembly.ws.rows.is_empty())
        };

        for batch in &mut wide_batches[..active_contact_colors] {
            let workers = color_workers(batch, max_threads, WIDE_WARM_BLOCKS_PER_WORKER);
            if workers > 1 {
                // SAFETY: `ColorGraph` guarantees strictly disjoint dynamic bodies per color
                // and unique in-bounds contact indices in `batch.multi`.
                with_threads(workers, || unsafe {
                    batch.warm_start_parallel(contacts, &mut rows.moving, 1.0);
                });
            } else {
                batch.warm_start(contacts, &mut rows.moving, 1.0);
            }
        }
        for &idx in overflow_contacts {
            contacts[idx as usize].warm_start(&mut rows.moving, 1.0);
        }

        // The colours of a pass there and back. The way back begins with the one
        // that came last, which has nothing left to do if nothing ran since.
        let there: Vec<_> = (0..=active_joint_colors).map(|color| (color, true)).collect();
        let back: Vec<_> = (0..=active_joint_colors).rev().map(|color| (color, false)).collect();
        let again = if joint_overflow.groups.is_empty() { 2 } else { 0 };
        let around: Vec<_> = there.iter().chain(back.iter().skip(again)).copied().collect();
        let around_again: Vec<_> = back.iter().chain(&there[1..]).copied().collect();

        // 3. Bias solve (`use_bias = true`): color-by-color parallel contacts + joints.
        let (contact_iters, joint_passes) = (scene.bias_iters, &scene.joint_passes);
        let mut solve = |moving: &mut [SolverBody]| {
            let batches = &mut wide_batches[..active_contact_colors];
            solve_contacts(batches, overflow_contacts, contacts, moving, inv_h, max_threads);
        };
        if !has_joint_rows {
            (0..contact_iters).for_each(|_| solve(&mut rows.moving));
        } else if !use_colored_joints {
            Assembly::solve(assemblies, &mut rows.moving, inv_h, joint_passes, free, share_joints, contact_iters, solve);
        } else {
            let passes = contact_iters.max(joint_passes.bias);
            let mut done = false;
            for p in 0..passes {
                let run_contacts = p < contact_iters || done || p + 1 == passes;
                let gradient = &mut rows.joint_ws.gradient;
                let guided = loops && (!run_contacts || free);
                if guided {
                    let joints = colored_joints(&joint_batches[..active_joint_colors], joint_overflow);
                    gradient.before(joints, &rows.moving, inv_h, true, joint_threads);
                } else {
                    gradient.interrupt();
                }
                let batches = &mut joint_batches[..active_joint_colors];
                let mut change = 0f64;
                if guided && !run_contacts {
                    sweep_joints::<false>(batches, joint_overflow, &around, &mut rows.moving, inv_h, true, joint_threads);
                } else {
                    sweep_joints::<false>(batches, joint_overflow, &there, &mut rows.moving, inv_h, true, joint_threads);
                    if run_contacts {
                        solve(&mut rows.moving);
                    }
                    change = sweep_joints::<true>(batches, joint_overflow, &back, &mut rows.moving, inv_h, true, joint_threads);
                }
                if guided {
                    change = rows.joint_ws.gradient.after(colored_rows(batches, joint_overflow), &mut rows.moving, joint_threads);
                } else if trees && !joint_passes.settled(change) {
                    solve_colored_trees(&mut rows.joint_ws, batches, joint_overflow, &mut rows.moving, inv_h, true, p);
                }
                if done {
                    break;
                }
                // The contacts have the last word, so they get one more pass if this
                // one left them out.
                done = p + 1 >= contact_iters && joint_passes.settled(change);
                if done && (run_contacts || free) {
                    break;
                }
            }
        }

        // 4. Integrate positions & orientations (parallel when dynamic_count >= 1024).
        {
            let bodies_ref: &[Rigid] = bodies;
            if use_parallel && dynamic_count >= LARGE_BODY_PARALLEL_THRESHOLD {
                let drift_err: Mutex<Option<(usize, String)>> = Mutex::new(None);
                par_for_each_mut_chunks(
                    &mut rows.moving[..dynamic_count],
                    LARGE_BODY_PARALLEL_THRESHOLD,
                    32,
                    |_, chunk| {
                        for sb in chunk {
                            let rigid = &bodies_ref[sb.global as usize];
                            let frame = rigid.frame.map(|fi| {
                                (frame_traj.at(fi, s), frame_traj.at(fi, s + 1))
                            });
                            if let Err(err) = rigid.drift_solver_body(sb, frame, h) {
                                let mut guard =
                                    drift_err.lock().unwrap_or_else(|e| e.into_inner());
                                if guard
                                    .as_ref()
                                    .is_none_or(|(old, _)| (sb.global as usize) < *old)
                                {
                                    *guard = Some((sb.global as usize, err));
                                }
                            }
                        }
                    },
                );
                if let Some((_, err)) = drift_err.into_inner().unwrap_or_else(|e| e.into_inner()) {
                    return Err(err);
                }
            } else {
                for sb in &mut rows.moving[..dynamic_count] {
                    let rigid = &bodies_ref[sb.global as usize];
                    let frame = rigid
                        .frame
                        .map(|fi| (frame_traj.at(fi, s), frame_traj.at(fi, s + 1)));
                    rigid.drift_solver_body(sb, frame, h)?;
                }
            }
        }
        for sb in &mut rows.moving[dynamic_count..] {
            if sb.v != V::ZERO || sb.w != V::ZERO {
                sb.dp += sb.v * h;
                if sb.w != V::ZERO {
                    sb.q = (Q::from_scaled_axis(sb.w * h) * sb.q).normalize();
                }
            }
        }

        // Refresh contact Jacobians after rotation in ONE single parallel dispatch
        // across all colors (`rows.moving` is read-only and blocks are disjoint).
        if use_parallel && total_blocks >= LARGE_WIDE_FLAT_PARALLEL_THRESHOLD {
            let moving_ref: &[SolverBody] = &rows.moving;
            let mut block_ptrs: [Option<SyncMutPtr<WideContact1>>; COLOR_COUNT] =
                std::array::from_fn(|_| None);
            for (c, batch) in wide_batches[..active_contact_colors].iter_mut().enumerate() {
                if !batch.blocks.is_empty() {
                    block_ptrs[c] = Some(SyncMutPtr::new(&mut batch.blocks));
                }
            }
            let offsets = &color_block_offsets[..=active_contact_colors];
            par_ranges(
                total_blocks,
                LARGE_WIDE_FLAT_PARALLEL_THRESHOLD,
                16,
                |range| {
                    let mut c = 0usize;
                    while c + 1 < active_contact_colors && offsets[c + 1] <= range.start {
                        c += 1;
                    }
                    let mut idx = range.start;
                    while idx < range.end {
                        while idx >= offsets[c + 1] {
                            c += 1;
                        }
                        let end_in_color = range.end.min(offsets[c + 1]);
                        let ptr = block_ptrs[c].as_ref().expect("non-empty color block ptr");
                        let base = offsets[c];
                        for flat in idx..end_in_color {
                            // SAFETY: Disjoint flat ranges map to unique `(c, flat - base)` blocks.
                            let block = unsafe { &mut *ptr.add(flat - base) };
                            if has_frame {
                                wide::refresh_jacobians_block(block, moving_ref);
                            } else {
                                wide::refresh_rotating_jacobians_block(block, moving_ref);
                            }
                        }
                        idx = end_in_color;
                    }
                },
            );
            if any_multi {
                for batch in &mut wide_batches[..active_contact_colors] {
                    for &idx in &batch.multi {
                        let c = &mut contacts[idx as usize];
                        let a = &rows.moving[c.pair.0 as usize];
                        let b = &rows.moving[c.pair.1 as usize];
                        if has_frame || a.w != V::ZERO || b.w != V::ZERO {
                            c.refresh_jacobians(a, b);
                        }
                    }
                }
            }
        } else {
            for batch in &mut wide_batches[..active_contact_colors] {
                if has_frame {
                    batch.refresh_jacobians(contacts, &rows.moving);
                } else {
                    batch.refresh_rotating_jacobians(contacts, &rows.moving);
                }
            }
        }
        for &idx in overflow_contacts {
            let c = &mut contacts[idx as usize];
            let a = &rows.moving[c.pair.0 as usize];
            let b = &rows.moving[c.pair.1 as usize];
            if has_frame || a.w != V::ZERO || b.w != V::ZERO {
                c.refresh_jacobians(a, b);
            }
        }

        // 5. Bias-free velocity relaxation (`use_bias = false`): joints + reverse color sweep.
        if has_joint_rows {
            if use_colored_joints {
                rows.joint_ws.gradient.interrupt();
                for pass in 0..scene.joint_passes.relax {
                    if loops {
                        let joints = colored_joints(&joint_batches[..active_joint_colors], joint_overflow);
                        rows.joint_ws.gradient.before(joints, &rows.moving, inv_h, false, joint_threads);
                    }
                    let batches = &mut joint_batches[..active_joint_colors];
                    let mut change = 0f64;
                    if loops {
                        sweep_joints::<false>(batches, joint_overflow, &around_again, &mut rows.moving, inv_h, false, joint_threads);
                    } else {
                        sweep_joints::<false>(batches, joint_overflow, &back, &mut rows.moving, inv_h, false, joint_threads);
                        change = sweep_joints::<true>(batches, joint_overflow, &there, &mut rows.moving, inv_h, false, joint_threads);
                    }
                    if loops {
                        change = rows.joint_ws.gradient.after(colored_rows(batches, joint_overflow), &mut rows.moving, joint_threads);
                    }
                    if scene.joint_passes.settled(change) {
                        break;
                    }
                    if trees {
                        let batches = &mut joint_batches[..active_joint_colors];
                        solve_colored_trees(&mut rows.joint_ws, batches, joint_overflow, &mut rows.moving, inv_h, false, pass);
                    }
                }
            } else {
                Assembly::each(assemblies, &mut rows.moving, share_joints, true, |Assembly { ws, .. }, bodies| {
                    ws.relax(bodies, inv_h, &scene.joint_passes, true);
                });
            }
        }
        for &idx in overflow_contacts.iter().rev() {
            contacts[idx as usize].solve(&mut rows.moving, inv_h, false);
        }
        for batch in wide_batches[..active_contact_colors].iter_mut().rev() {
            let workers = color_workers(batch, max_threads, WIDE_SOLVE_BLOCKS_PER_WORKER);
            if workers > 1 {
                // SAFETY: `ColorGraph` guarantees strictly disjoint dynamic bodies per color.
                with_threads(workers, || unsafe {
                    batch.solve_parallel(contacts, &mut rows.moving, inv_h, false);
                });
            } else {
                batch.solve(contacts, &mut rows.moving, inv_h, false);
            }
        }

        // 6. Post-relaxation restitution (skipped completely when all pairs have restitution == 0).
        if any_restitution {
            for batch in &mut wide_batches[..active_contact_colors] {
                let workers = color_workers(batch, max_threads, WIDE_SOLVE_BLOCKS_PER_WORKER);
                if workers > 1 {
                    // SAFETY: `ColorGraph` guarantees strictly disjoint dynamic bodies per color.
                    with_threads(workers, || unsafe {
                        batch.apply_restitution_parallel(contacts, &mut rows.moving);
                    });
                } else {
                    batch.apply_restitution(contacts, &mut rows.moving);
                }
            }
            for &idx in overflow_contacts {
                contacts[idx as usize].apply_restitution(&mut rows.moving);
            }
        }

        // 7. Record substep impulses & commit joint impulses.
        if use_colored_joints {
            for batch in &joint_batches[..active_joint_colors] {
                batch.commit(&mut rows.joint_states);
            }
            joint_overflow.commit(&mut rows.joint_states);
        }
        for assembly in &mut *assemblies {
            assembly.ws.commit_impulses(&mut assembly.states);
        }
        for batch in &mut wide_batches[..active_contact_colors] {
            batch.record_substep_impulse(contacts);
        }
        for &idx in overflow_contacts {
            contacts[idx as usize].record_substep_impulse();
        }
    }

    // -----------------------------------------------------------------------
    // Stage 2: Unpack wide batches & write back bodies, joints, events, supports
    // -----------------------------------------------------------------------
    if use_parallel && total_blocks >= LARGE_WIDE_FLAT_PARALLEL_THRESHOLD {
        let contacts_ptr = SyncMutPtr::new(contacts);
        let batches_ref: &[WideColorBatch] = &wide_batches[..active_contact_colors];
        let offsets = &color_block_offsets[..=active_contact_colors];
        par_ranges(
            total_blocks,
            LARGE_WIDE_FLAT_PARALLEL_THRESHOLD,
            16,
            |range| {
                let mut c = 0usize;
                while c + 1 < active_contact_colors && offsets[c + 1] <= range.start {
                    c += 1;
                }
                let mut idx = range.start;
                while idx < range.end {
                    while idx >= offsets[c + 1] {
                        c += 1;
                    }
                    let end_in_color = range.end.min(offsets[c + 1]);
                    let base = offsets[c];
                    let blocks = &batches_ref[c].blocks;
                    for flat in idx..end_in_color {
                        // SAFETY: Every lane across all colors owns a distinct `contact_index`.
                        unsafe { unpack_block_ptr(&blocks[flat - base], &contacts_ptr) };
                    }
                    idx = end_in_color;
                }
            },
        );
    } else {
        for batch in &wide_batches[..active_contact_colors] {
            batch.unpack_back(contacts);
        }
    }

    for sb in &rows.moving[..dynamic_count] {
        let r = &mut bodies[sb.global as usize];
        r.p = sb.com_pos();
        r.q = sb.q;
        r.v = sb.v;
        r.w = sb.w;
        r.inverse = sb.inv_inertia;
        r.up = sb.up;
        if sb.woken {
            r.wake();
        }
        if r.body.buoyancy > 0. && r.frame.is_none() {
            let fraction = surface::immersion(r.collider(), scene.terrain, scene.water_y);
            r.lift = Some(zero((fraction * f64::from(r.body.buoyancy)) as f32));
        }
    }

    for state in rows.joint_states.iter().chain(assemblies.iter().flat_map(|assembly| &assembly.states)) {
        let idx = state.joint_index as usize;
        impulses[idx] = state.impulses;
        peak_impulses[idx][0] = peak_impulses[idx][0].max(state.peak_push);
        peak_impulses[idx][1] = peak_impulses[idx][1].max(state.peak_twist);
    }

    // Export touched contact events & cached manifolds in parallel (disjoint `t_idx` slots).
    {
        let bodies_ref: &[Rigid] = bodies;
        let moving_ref: &[SolverBody] = &rows.moving;
        let contacts_ref: &[ContactConstraint] = contacts;
        let touch_indices_ref: &[u32] = &rows.touch_indices;
        let results_ptr = SyncMutPtr::new(touch_results);
        let exported_ptr = SyncMutPtr::new(exported);
        let export_one = |k: usize| {
            let t_idx = touch_indices_ref[k];
            let c = &contacts_ref[k];
            if !c.any_touched() {
                return;
            }
            let touch = &touches[t_idx as usize];
            let a = &moving_ref[c.pair.0 as usize];
            let b = &moving_ref[c.pair.1 as usize];
            if let Some((contact, feature, closing_speed, tangent_speed)) =
                c.deepest_touched_detail(moving_ref)
            {
                // SAFETY: Every `k` maps to a distinct `t_idx` owned exclusively by this island.
                unsafe {
                    *results_ptr.add(t_idx as usize) = Some(TouchResult {
                        pair: c.global_pair,
                        contact,
                        feature,
                        impulse: c.total_event_impulse(),
                        tangent_impulse: c.total_tangent_impulse(),
                        closing_speed,
                        tangent_speed,
                    });
                }
            }
            let manifold = if body_still(a) && body_still(b) {
                (touch.cached != u32::MAX && (a.dynamic || b.dynamic))
                    .then(|| cached_manifolds[touch.cached as usize].clone())
            } else {
                c.export_manifold(
                    bodies_ref[c.global_pair.0].id,
                    bodies_ref[c.global_pair.1].id,
                    a,
                    b,
                )
            };
            // SAFETY: Every `k` maps to a distinct `t_idx` owned exclusively by this island.
            unsafe { *exported_ptr.add(t_idx as usize) = manifold };
        };
        if use_parallel && touch_count >= LARGE_EXPORT_PARALLEL_THRESHOLD {
            par_ranges(touch_count, LARGE_EXPORT_PARALLEL_THRESHOLD, 128, |range| {
                for k in range {
                    export_one(k);
                }
            });
        } else {
            for k in 0..touch_count {
                export_one(k);
            }
        }
    }

    // Record supports in canonical `touch_indices` order so equal-normal tie-breaking
    // (`y > old`) is 100% bit-identical across all thread counts.
    for (&t_idx, c) in rows.touch_indices.iter().zip(contacts.iter()) {
        if !c.any_touched() {
            continue;
        }
        c.check_supports(&rows.moving, |body_g, sup_g, n| {
            let r = &mut bodies[body_g];
            if r.dynamic() && !r.sleeping {
                let y = n.dot(r.up);
                r.mark_support(sup_g, y);
            } else if r.dynamic() || r.body.kind == BodyKind::Kinematic {
                shared_supports.push((t_idx, body_g as u32, sup_g as u32, n));
            }
        });
    }

    Ok(())
}

/// Fast once-per-tick Box3D Soft Step pipeline for 3D non-CCD worlds.
#[allow(clippy::too_many_arguments)]
pub(super) fn step_tick(
    scene: &Scene,
    bodies: &mut [Rigid],
    seen: &mut Observations,
    memory: &mut Memory,
    cached_manifolds: &[CachedManifold],
    frame_traj: &FrameTraj,
) -> Result<Vec<CachedManifold>> {
    for r in bodies.iter_mut() {
        r.support = None;
        r.supported_up = false;
    }
    // Check water immersion for buoyant dynamic bodies (not in a frame) so
    // water_y changes wake sleeping buoyant bodies before island building.
    let end = bodies.len() - 1;
    for r in &mut bodies[..end] {
        if r.enabled && r.dynamic() && r.body.buoyancy > 0. && r.frame.is_none() {
            let fraction = surface::immersion(r.collider(), scene.terrain, scene.water_y);
            let lift = fraction * f64::from(r.body.buoyancy);
            r.sleeps_on(lift);
        }
    }

    let spec = if scene.config.speculative_distance > 0.0 {
        f64::from(scene.config.speculative_distance).max(MARGIN)
    } else {
        MARGIN
    };

    let candidates = scene.candidates(bodies, BroadMode::TickSwept(spec))?;
    {
        let Memory {
            patches, scratch, ..
        } = memory;
        let Scratch { fresh, .. } = scratch;
        patches.clear();
        fresh.clear();
        patches.reserve(candidates.len());
        for pair @ (i, j) in candidates {
            let poses = [pose_bits(&bodies[i]), pose_bits(&bodies[j])];
            fresh.push(patches.len());
            patches.push(Witnessed {
                pair,
                poses,
                patch: Patch::default(),
            });
        }
        scene.examine_tick(bodies, patches, fresh);
    }

    collect_touches(
        bodies,
        &memory.patches,
        cached_manifolds,
        &mut memory.scratch,
        true,
    );
    wake_unsupported_sleepers(
        scene,
        bodies,
        &memory.scratch.has_resting_support,
        &mut memory.scratch.parent,
    );
    propagate_wake(
        scene,
        bodies,
        &memory.patches,
        &memory.scratch.touches,
        &mut memory.scratch.check_rows,
    );
    build_islands(scene, bodies, memory, usize::from(scene.config.substeps), true);
    classify_dormant_islands(
        scene,
        bodies,
        memory,
        cached_manifolds,
        Some(frame_traj),
    )?;

    let touch_count = memory.scratch.touches.len();
    memory.scratch.touch_results.clear();
    memory.scratch.touch_results.resize(touch_count, None);
    memory.scratch.exported.clear();
    memory.scratch.exported.resize(touch_count, None);

    {
        let Scratch {
            touches,
            slot,
            islands,
            island_bodies,
            island_touches,
            island_links,
            tasks,
            large_island_indices,
            large_scratch,
            touch_results,
            exported,
            ..
        } = &mut memory.scratch;

        tasks.clear();
        large_island_indices.clear();
        let mut small_total = 0usize;
        for (k, island) in islands.iter().enumerate() {
            if island.dormant {
                continue;
            }
            if island.touches.len() >= LARGE_ISLAND_GRAPH_THRESHOLD
                || island.links.len() >= LARGE_JOINT_ISLAND_GRAPH_THRESHOLD
            {
                large_island_indices.push(k);
                continue;
            }
            small_total += island.weight;
            match tasks.last_mut() {
                Some(t) if t.islands.end == k && t.weight < TASK_WEIGHT => {
                    t.islands.end = k + 1;
                    t.weight += island.weight;
                }
                _ => tasks.push(Task {
                    islands: k..k + 1,
                    weight: island.weight,
                }),
            }
        }
        // Heaviest small tasks first (LPT scheduling) so longer islands start immediately.
        tasks.sort_by_key(|t| std::cmp::Reverse(t.weight));

        // 1. Solve all small independent islands in parallel via L1-hot in-place tasks.
        let mut supports = Vec::new();
        if !tasks.is_empty() {
            let pass = TickPass {
                scene,
                bodies: SyncMutPtr::new(bodies),
                impulses: SyncMutPtr::new(&mut memory.impulses),
                peak_impulses: SyncMutPtr::new(&mut memory.peak_impulses),
                touch_results: SyncMutPtr::new(touch_results),
                exported: SyncMutPtr::new(exported),
                patches: &memory.patches,
                touches,
                cached_manifolds,
                slot,
                island_bodies,
                island_touches,
                island_links,
                frame_traj,
                shared: Mutex::default(),
            };

            let run = |task: &mut Task| {
                ISLAND_ROWS.with_borrow_mut(|rows| {
                    for island in &islands[task.islands.clone()] {
                        if !island.dormant {
                            pass.solve_island(island, rows);
                        }
                    }
                });
            };
            if small_total >= ISLAND_WORK_THRESHOLD && tasks.len() > 1 && threads() > 1 {
                #[cfg(test)]
                ISLAND_SPLITS.with(|n| n.set(n.get() + 1));
                par_for_each_mut_dynamic(tasks, 2, |_, task| run(task));
            } else {
                tasks.iter_mut().for_each(run);
            }

            let Shared {
                supports: small_supports,
                error,
            } = pass.shared.into_inner().unwrap_or_else(|e| e.into_inner());
            if let Some((_, err)) = error {
                return Err(err);
            }
            supports = small_supports;
        }

        // 2. Solve each large island on the outer thread using deterministic Box3D
        //    graph coloring + 4-wide SoA batches across the full worker pool.
        for &k in &*large_island_indices {
            solve_large_island(
                scene,
                bodies,
                &mut memory.impulses,
                &mut memory.peak_impulses,
                touch_results,
                exported,
                &memory.patches,
                touches,
                cached_manifolds,
                slot,
                island_bodies,
                island_touches,
                island_links,
                frame_traj,
                &islands[k],
                large_scratch,
                &mut supports,
            )?;
        }

        supports.sort_by_key(|s| s.0);
        for (_, i, j, n) in supports {
            let r = &mut bodies[i as usize];
            r.mark_support(j as usize, n.dot(r.up));
        }
    }

    merge_observations(
        seen,
        &mut memory.scratch.unseen,
        &mut memory.scratch.touch_results,
    )?;

    // Step free-flying dynamic bodies (not in any island) and all kinematic bodies.
    let substeps = usize::from(scene.config.substeps);
    let h = scene.h;
    for (i, r) in bodies.iter_mut().enumerate() {
        if !r.enabled {
            continue;
        }
        if r.dynamic() {
            if memory.scratch.slot[i] != NONE {
                continue;
            }
            if r.sleeping {
                if let Some(fi) = r.frame {
                    for s in 0..substeps {
                        let (p0, q0, _, _) = frame_traj.at(fi, s);
                        let (p1, q1, v1, w1) = frame_traj.at(fi, s + 1);
                        let dq = (q1 * q0.conjugate()).normalize();
                        r.p = p1 + dq * (r.p - p0);
                        r.q = (dq * r.q).normalize();
                        r.v = v1 + w1.cross(r.p - p1);
                        r.w = w1;
                        r.up = (q1 * V::Y).normalize();
                        r.refresh();
                        r.check()?;
                    }
                }
                continue;
            }
            for s in 0..substeps {
                let half_h = 0.5 * h;
                if let Some(fi) = r.frame {
                    let (p0, q0, v0, w0) = frame_traj.at(fi, s);
                    let (p1, q1, v1, w1) = frame_traj.at(fi, s + 1);
                    r.kick_in_frame(scene.gravity, p0, q0, v0, w0, half_h)?;
                    r.drift_in_frame((p0, q0, v0, w0), (p1, q1, v1, w1), h)?;
                    r.kick_in_frame(scene.gravity, p1, q1, v1, w1, half_h)?;
                } else {
                    r.kick(scene.gravity, scene.terrain, scene.water_y, half_h)?;
                    r.drift(h)?;
                    r.kick(scene.gravity, scene.terrain, scene.water_y, half_h)?;
                }
            }
        } else if r.body.kind == BodyKind::Kinematic {
            for _ in 0..substeps {
                r.drift(h)?;
            }
        }
    }

    // In a partial tick, verify no post-solve drifted mobile body reached a
    // left-out static or resting group before end-of-tick checks.
    if scene.part.is_some() {
        scene.alone(scene.mobile.iter().map(|&i| {
            (
                bodies[i]
                    .collider()
                    .bounds_in(scene.config.plane)
                    .grow(MARGIN),
                0.0,
            )
        }))?;
    }

    // Re-check deferred sensor and moving kinematic-static candidate pairs at end-of-tick poses.
    for &pair @ (i, j) in &memory.scratch.pending_sensors {
        let patch = scene.patch_at(bodies, pair, MARGIN);
        if let Some((c, feat)) = patch.deepest_feature()
            && c.gap <= MARGIN
        {
            let (vn, vt) = relative_contact_speeds(&bodies[i], &bodies[j], c);
            seen.record(pair, c, feat, true, vn, vt)?;
        }
    }
    for &pair @ (i, j) in &memory.scratch.pending_kinematic {
        let patch = scene.patch_at(bodies, pair, MARGIN);
        if let Some((c, feat)) = patch.deepest_feature()
            && c.gap <= MARGIN
        {
            let (vn, vt) = relative_contact_speeds(&bodies[i], &bodies[j], c);
            seen.record(pair, c, feat, false, vn, vt)?;
            let [a, b] = bodies
                .get_disjoint_mut([i, j])
                .expect("distinct validated body indices");
            for w in patch.contacts() {
                if w.gap <= MARGIN {
                    a.mark_support(j, w.n.dot(a.up));
                    b.mark_support(i, (-w.n).dot(b.up));
                }
            }
        }
    }

    // Collect exported manifolds in canonical `(a, b)` order.
    let mut out = Vec::with_capacity(
        memory.scratch.dormant_manifolds.len() + memory.scratch.exported.len(),
    );
    out.append(&mut memory.scratch.dormant_manifolds);
    for m in memory.scratch.exported.drain(..).flatten() {
        out.push(m);
    }
    out.sort_unstable_by(|a, b| a.key().cmp(&b.key()));
    Ok(out)
}

/// Per-substep Soft Step solve (used when `ccd: true`, `WaterField`, planar
/// mode, or dynamic `Body.frame` is active).
#[allow(clippy::too_many_arguments)]
pub(super) fn step_substep(
    scene: &Scene,
    bodies: &mut [Rigid],
    seen: &mut Observations,
    memory: &mut Memory,
    substep_cache: &mut Vec<CachedManifold>,
    is_first_substep: bool,
    is_last_substep: bool,
    any_ccd: bool,
) -> Result<()> {
    for r in bodies.iter_mut() {
        r.support = None;
        r.supported_up = false;
    }
    let margin = if scene.config.plane.is_some() {
        MARGIN
    } else if scene.config.speculative_distance > 0.0 {
        f64::from(scene.config.speculative_distance).max(MARGIN)
    } else {
        MARGIN
    };
    let candidates = scene.candidates(bodies, BroadMode::Static(margin))?;
    {
        let Memory {
            patches, scratch, ..
        } = memory;
        let Scratch { earlier, fresh, .. } = scratch;
        std::mem::swap(patches, earlier);
        patches.clear();
        fresh.clear();
        patches.reserve(candidates.len());
        let mut cursor = 0;
        for pair @ (i, j) in candidates {
            let poses = [pose_bits(&bodies[i]), pose_bits(&bodies[j])];
            while earlier.get(cursor).is_some_and(|w| w.pair < pair) {
                cursor += 1;
            }
            let patch = match earlier.get(cursor) {
                Some(w) if w.pair == pair && w.poses == poses => w.patch,
                _ => {
                    fresh.push(patches.len());
                    Patch::default()
                }
            };
            patches.push(Witnessed { pair, poses, patch });
        }
        scene.examine_at(bodies, patches, fresh, margin, any_ccd);
    }

    collect_touches(bodies, &memory.patches, substep_cache, &mut memory.scratch, false);
    wake_unsupported_sleepers(
        scene,
        bodies,
        &memory.scratch.has_resting_support,
        &mut memory.scratch.parent,
    );
    propagate_wake(
        scene,
        bodies,
        &memory.patches,
        &memory.scratch.touches,
        &mut memory.scratch.check_rows,
    );
    build_islands(scene, bodies, memory, 1, true);
    classify_dormant_islands(scene, bodies, memory, substep_cache, None)?;

    let h = scene.h;
    let inv_h = 1.0 / h;
    let hertz = f64::from(scene.config.contact_hertz);

    // Prepare active islands and run pre-drift warm-start + symmetric bias solve (parallel).
    let mut total_weight = 0usize;
    {
        let Scratch {
            touches,
            slot,
            islands,
            island_bodies,
            island_touches,
            island_links,
            tasks,
            substep_islands,
            active_island_indices,
            ..
        } = &mut memory.scratch;

        active_island_indices.clear();
        tasks.clear();
        for (k, island) in islands.iter().enumerate() {
            if island.dormant {
                continue;
            }
            let slot_idx = active_island_indices.len();
            active_island_indices.push(k);
            total_weight += island.weight;
            match tasks.last_mut() {
                Some(t) if t.islands.end == slot_idx && t.weight < TASK_WEIGHT => {
                    t.islands.end = slot_idx + 1;
                    t.weight += island.weight;
                }
                _ => tasks.push(Task {
                    islands: slot_idx..slot_idx + 1,
                    weight: island.weight,
                }),
            }
        }
        while substep_islands.len() < active_island_indices.len() {
            substep_islands.push(IslandRows::default());
        }
        tasks.sort_by_key(|t| std::cmp::Reverse(t.weight));

        let bodies_ptr = SyncMutPtr::new(bodies);
        let impulses_ptr = SyncMutPtr::new(&mut memory.impulses);
        let substep_ptr = SyncMutPtr::new(substep_islands);
        let patches_ref = &memory.patches;
        let touches_ref = &*touches;
        let slot_ref = &*slot;
        let islands_ref = &*islands;
        let island_bodies_ref = &*island_bodies;
        let island_touches_ref = &*island_touches;
        let island_links_ref = &*island_links;
        let active_ref = &*active_island_indices;
        let cache_ref = &*substep_cache;

        let run_pre = |task: &mut Task| {
            for slot_idx in task.islands.clone() {
                let island = &islands_ref[active_ref[slot_idx]];
                // SAFETY: Each `slot_idx` belongs to one task; dynamic bodies are disjoint per island.
                let rows = unsafe { &mut *substep_ptr.add(slot_idx) };
                unsafe {
                    prepare_island_ptr(
                        scene,
                        &bodies_ptr,
                        patches_ref,
                        touches_ref,
                        slot_ref,
                        island_bodies_ref,
                        island_touches_ref,
                        island_links_ref,
                        &impulses_ptr,
                        cache_ref,
                        island,
                        hertz,
                        h,
                        rows,
                    );
                }
                let IslandRows { moving, contacts, joint_states, assemblies, assembled, .. } = rows;
                *assembled = Assembly::divide(assemblies, joint_states, moving, usize::MAX).unwrap_or(0);
                let assemblies = &mut assemblies[..*assembled];
                Assembly::each(assemblies, moving, false, true, |Assembly { states, ws, .. }, bodies| {
                    let joint = |idx| scene.links[idx as usize].joint;
                    ws.build_substep_with(joint, states, bodies, h, scene.tick_dt, is_first_substep);
                    ws.warm_start(bodies);
                });
                for c in &mut *contacts {
                    c.warm_start(moving, 1.0);
                }
                solve_small(assemblies, moving, contacts, inv_h, scene);
                let dynamic_count = island.bodies.len();
                for sb in &rows.moving[..dynamic_count] {
                    // SAFETY: Dynamic bodies belong exclusively to this island.
                    let r = unsafe { &mut *bodies_ptr.add(sb.global as usize) };
                    r.v = sb.v;
                    r.w = sb.w;
                    if sb.woken {
                        r.wake();
                    }
                }
            }
        };

        if total_weight >= ISLAND_WORK_THRESHOLD && tasks.len() > 1 && threads() > 1 {
            #[cfg(test)]
            ISLAND_SPLITS.with(|n| n.set(n.get() + 1));
            crate::parallel::par_for_each_mut_dynamic(tasks, 2, |_, task| run_pre(task));
        } else {
            tasks.iter_mut().for_each(run_pre);
        }
    }

    // Drift all bodies over substep `h` (with per-island swept CCD barriers if `any_ccd`).
    if any_ccd {
        ccd::travel_islands(scene, bodies, seen, memory)?;
    } else {
        scene.drift_all(bodies, h)?;
    }

    // Post-drift bias-free velocity relaxation, restitution, impulse commit & export (parallel).
    let touch_count = memory.scratch.touches.len();
    memory.scratch.touch_results.clear();
    memory.scratch.touch_results.resize(touch_count, None);
    memory.scratch.exported.clear();
    memory.scratch.exported.resize(touch_count, None);

    {
        let Scratch {
            touches,
            islands,
            tasks,
            substep_islands,
            active_island_indices,
            touch_results,
            exported,
            ..
        } = &mut memory.scratch;

        let bodies_ptr = SyncMutPtr::new(bodies);
        let impulses_ptr = SyncMutPtr::new(&mut memory.impulses);
        let peak_ptr = SyncMutPtr::new(&mut memory.peak_impulses);
        let substep_ptr = SyncMutPtr::new(substep_islands);
        let results_ptr = SyncMutPtr::new(touch_results);
        let exported_ptr = SyncMutPtr::new(exported);
        let touches_ref = &*touches;
        let islands_ref = &*islands;
        let active_ref = &*active_island_indices;
        let cache_ref = &*substep_cache;
        let shared = Mutex::new(Shared::default());

        let run_post = |task: &mut Task| {
            for slot_idx in task.islands.clone() {
                let island = &islands_ref[active_ref[slot_idx]];
                // SAFETY: Each `slot_idx` belongs to one task; dynamic bodies are disjoint per island.
                let rows = unsafe { &mut *substep_ptr.add(slot_idx) };
                let dynamic_count = island.bodies.len();

                // Sync drifted body states into `SolverBody`s and refresh contact Jacobians.
                for sb in &mut rows.moving {
                    let r = unsafe { &*bodies_ptr.add(sb.global as usize) };
                    sb.dp = r.p - sb.p0;
                    sb.q = r.q;
                    sb.up = r.up;
                    if sb.dynamic || !r.dynamic() {
                        sb.v = r.v;
                        sb.w = r.w;
                        sb.inv_inertia = r.inverse;
                        if !r.sleeping {
                            sb.woken = true;
                        }
                    }
                }
                for c in &mut rows.contacts {
                    c.refresh_jacobians(
                        &rows.moving[c.pair.0 as usize],
                        &rows.moving[c.pair.1 as usize],
                    );
                }

                // Bias-free velocity relaxation (symmetric pass).
                let assemblies = &mut rows.assemblies[..rows.assembled];
                Assembly::each(assemblies, &mut rows.moving, false, true, |Assembly { ws, .. }, bodies| {
                    ws.relax(bodies, inv_h, &scene.joint_passes, true);
                });
                for c in rows.contacts.iter_mut().rev() {
                    c.solve(&mut rows.moving, inv_h, false);
                }
                if rows.contacts.len() > 1 {
                    for c in &mut rows.contacts {
                        c.solve(&mut rows.moving, inv_h, false);
                    }
                }
                for c in &mut rows.contacts {
                    c.apply_restitution(&mut rows.moving);
                }
                for assembly in assemblies {
                    assembly.ws.commit_impulses(&mut assembly.states);
                    for state in &assembly.states {
                        // SAFETY: Each joint belongs exclusively to this island.
                        unsafe {
                            *impulses_ptr.add(state.joint_index as usize) = state.impulses;
                            let pk = &mut *peak_ptr.add(state.joint_index as usize);
                            pk[0] = pk[0].max(state.peak_push);
                            pk[1] = pk[1].max(state.peak_twist);
                        }
                    }
                }
                for sb in &rows.moving[..dynamic_count] {
                    // SAFETY: Dynamic bodies belong exclusively to this island.
                    let r = unsafe { &mut *bodies_ptr.add(sb.global as usize) };
                    r.v = sb.v;
                    r.w = sb.w;
                    if sb.woken {
                        r.wake();
                    }
                }
                for (&t_idx, c) in rows.touch_indices.iter().zip(rows.contacts.iter_mut()) {
                    c.record_substep_impulse();
                    if !c.any_touched() {
                        continue;
                    }
                    if let Some((contact, feature, closing_speed, tangent_speed)) =
                        c.deepest_touched_detail(&rows.moving)
                    {
                        // SAFETY: Each touch belongs exclusively to this island.
                        unsafe {
                            *results_ptr.add(t_idx as usize) = Some(TouchResult {
                                pair: c.global_pair,
                                contact,
                                feature,
                                impulse: c.total_event_impulse(),
                                tangent_impulse: c.total_tangent_impulse(),
                                closing_speed,
                                tangent_speed,
                            });
                        }
                    }
                    c.check_supports(&rows.moving, |body_g, sup_g, n| {
                        let r = unsafe { &*bodies_ptr.add(body_g) };
                        if r.dynamic() && !r.sleeping {
                            let y = n.dot(r.up);
                            unsafe { &mut *bodies_ptr.add(body_g) }.mark_support(sup_g, y);
                        } else if r.dynamic() || r.body.kind == BodyKind::Kinematic {
                            shared
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .supports
                                .push((t_idx, body_g as u32, sup_g as u32, n));
                        }
                    });
                    let touch = &touches_ref[t_idx as usize];
                    let a = &rows.moving[c.pair.0 as usize];
                    let b = &rows.moving[c.pair.1 as usize];
                    let manifold = if body_still(a) && body_still(b) {
                        (touch.cached != u32::MAX && (a.dynamic || b.dynamic))
                            .then(|| cache_ref[touch.cached as usize].clone())
                    } else {
                        let a_id = unsafe { (&*bodies_ptr.add(c.global_pair.0)).id };
                        let b_id = unsafe { (&*bodies_ptr.add(c.global_pair.1)).id };
                        c.export_manifold(a_id, b_id, a, b)
                    };
                    // SAFETY: Each touch belongs exclusively to this island.
                    unsafe { *exported_ptr.add(t_idx as usize) = manifold };
                }
            }
        };

        if total_weight >= ISLAND_WORK_THRESHOLD && tasks.len() > 1 && threads() > 1 {
            crate::parallel::par_for_each_mut_dynamic(tasks, 2, |_, task| run_post(task));
        } else {
            tasks.iter_mut().for_each(run_post);
        }

        let Shared { mut supports, .. } = shared.into_inner().unwrap_or_else(|e| e.into_inner());
        supports.sort_by_key(|s| s.0);
        for (_, i, j, n) in supports {
            let r = &mut bodies[i as usize];
            r.mark_support(j as usize, n.dot(r.up));
        }
    }

    merge_observations(
        seen,
        &mut memory.scratch.unseen,
        &mut memory.scratch.touch_results,
    )?;

    // Update `substep_cache` from this substep's dormant + active exported manifolds.
    substep_cache.clear();
    substep_cache.append(&mut memory.scratch.dormant_manifolds);
    for m in memory.scratch.exported.drain(..).flatten() {
        substep_cache.push(m);
    }
    substep_cache.sort_unstable_by(|a, b| a.key().cmp(&b.key()));

    // On the final substep, also detect any sensor or non-dynamic contacts reached
    // during the last drift so end-of-tick observations match legacy timing.
    if is_last_substep {
        let end_candidates = scene.candidates(bodies, BroadMode::Static(MARGIN))?;
        for pair @ (i, j) in end_candidates {
            let sensor = bodies[i].body.sensor || bodies[j].body.sensor;
            let non_dynamic = !bodies[i].dynamic() && !bodies[j].dynamic();
            if !sensor && !non_dynamic {
                continue;
            }
            let patch = scene.patch_at(bodies, pair, MARGIN);
            if let Some((c, feat)) = patch.deepest_feature()
                && c.gap <= MARGIN
            {
                let (vn, vt) = relative_contact_speeds(&bodies[i], &bodies[j], c);
                seen.record(pair, c, feat, sensor, vn, vt)?;
                if !sensor {
                    let [a, b] = bodies
                        .get_disjoint_mut([i, j])
                        .expect("distinct validated body indices");
                    for w in patch.contacts() {
                        if w.gap <= MARGIN {
                            a.mark_support(j, w.n.dot(a.up));
                            b.mark_support(i, (-w.n).dot(b.up));
                        }
                    }
                }
            }
        }
    }

    Ok(())
}
