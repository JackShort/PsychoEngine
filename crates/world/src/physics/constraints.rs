//! Box3D Soft Step (`TGS_Soft`) island constraint pipeline.
//!
//! Replaces legacy split-impulse PGS, `JOINT_SWEEPS = 3`, and coplanar centroid
//! hacks with per-point `ContactConstraint` manifolds and Schur-complement
//! `JointWorkspace` rows operating on L1-hot [`SolverBody`] slices.
//!
//! - Fast path (`step_tick`): broadphase + parallel narrowphase once per tick
//!   with speculative margins, island-level sleeping, and all `config.substeps`
//!   substeps solved in-place per parallel island task.
//! - Substepped path (`step_substep` + `solve_impact`): used when `ccd: true`,
//!   custom `WaterField`, planar mode, or dynamic `Body.frame` requires
//!   per-substep narrowphase or `Scene::travel` CCD barriers.
use super::contact_solver::ContactConstraint;
use super::joint_solver::{self, JointRow, JointState, JointWorkspace};
use super::solver_types::{SLOP, SolverBody};
use super::*;
use crate::parallel::SyncMutPtr;
use std::cell::RefCell;
use std::ops::Range;
use std::sync::Mutex;

/// Least work worth waking other threads for, in weighted substep rows.
const ISLAND_WORK_THRESHOLD: usize = if cfg!(debug_assertions) { 8 } else { 128 };
/// Small islands share a task up to about this many weighted substep rows.
const TASK_WEIGHT: usize = if cfg!(debug_assertions) { 1 } else { 64 };

#[cfg(test)]
thread_local! {
    /// Constraint passes this thread solved across parallel dynamic islands.
    pub(crate) static ISLAND_SPLITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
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
    check_rows: Vec<JointRow>,
    touch_results: Vec<Option<(Pair, Contact, f64)>>,
    exported: Vec<Option<CachedManifold>>,
    dormant_manifolds: Vec<CachedManifold>,
    /// Per-active-island state held across drift in the per-substep path.
    substep_islands: Vec<IslandRows>,
    active_island_indices: Vec<usize>,
}

impl Scratch {
    /// Take patch memory back at the end of a tick without retaining any patch.
    pub(super) fn keep(&mut self, mut patches: Vec<Witnessed>) {
        patches.clear();
        self.earlier.clear();
        self.patches = patches;
    }
}

thread_local! {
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
/// contact support nor an anchored joint chain holding them up.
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
            if let Some(c) = patch.deepest()
                && c.gap <= MARGIN
            {
                unseen.push((
                    pair,
                    Observation {
                        contact: c,
                        sensor: false,
                        impulse: 0.0,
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
            if let Some(c) = patch.deepest()
                && c.gap <= MARGIN
            {
                unseen.push((
                    pair,
                    Observation {
                        contact: c,
                        sensor: true,
                        impulse: 0.0,
                    },
                ));
            } else if allow_deferred_checks {
                pending_sensors.push(pair);
            }
            continue;
        }

        let any_dynamic = bodies[i].dynamic() || bodies[j].dynamic();
        if !any_dynamic {
            if let Some(c) = patch.deepest()
                && c.gap <= MARGIN
            {
                unseen.push((
                    pair,
                    Observation {
                        contact: c,
                        sensor: false,
                        impulse: 0.0,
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
            if c.gap < -MARGIN && cached == u32::MAX && (a.sleeping || b.sleeping) {
                a.wake();
                b.wake();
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
    touch_results: &mut [Option<(Pair, Contact, f64)>],
) -> Result<()> {
    for item in touch_results.iter_mut() {
        if let Some((pair, contact, impulse)) = item.take() {
            unseen.push((
                pair,
                Observation {
                    contact,
                    sensor: false,
                    impulse,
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
                seen.0[k].1.deepen(obs.contact);
                seen.0[k].1.impulse += obs.impulse;
            }
            Err(k) => seen.0.insert(k, (pair, obs)),
        }
    }
    seen.check()
}

/// Shared read/write view of a parallel `step_tick` pass.
struct TickPass<'s, 'a> {
    scene: &'s Scene<'s>,
    bodies: SyncMutPtr<Rigid<'a>>,
    impulses: SyncMutPtr<[V; 2]>,
    touch_results: SyncMutPtr<Option<(Pair, Contact, f64)>>,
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

impl<'a> TickPass<'_, 'a> {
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
            joint_ws,
            touch_indices,
        } = rows;
        moving.clear();
        contacts.clear();
        joint_states.clear();
        joint_ws.clear();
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
            if !joint_states.is_empty() {
                joint_ws.build_substep(
                    &self.scene.config.joints,
                    joint_states,
                    moving,
                    h,
                    self.scene.tick_dt,
                    s == 0,
                );
                joint_ws.warm_start(moving);
            }
            for c in &mut *contacts {
                c.warm_start(moving, 1.0);
            }

            // 4. Biased Soft Step symmetric Gauss–Seidel solve passes.
            let joint_iters = if joint_ws.rows.is_empty() {
                0
            } else {
                self.scene.bias_iters.max(16)
            };
            let contact_iters = self.scene.bias_iters;
            let passes = contact_iters.max(joint_iters);
            for p in 0..passes {
                let run_joints = !joint_ws.rows.is_empty();
                let run_contacts =
                    p < contact_iters || (run_joints && p + 1 == passes);
                if run_joints {
                    joint_ws.solve_dir(moving, inv_h, true, true);
                }
                if run_contacts {
                    for c in &mut *contacts {
                        c.solve(moving, inv_h, true);
                    }
                    if contacts.len() > 1 {
                        for c in contacts.iter_mut().rev() {
                            c.solve(moving, inv_h, true);
                        }
                    }
                }
                if run_joints {
                    joint_ws.solve_dir(moving, inv_h, true, false);
                }
            }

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
            if !joint_ws.rows.is_empty() {
                for _ in 0..12 {
                    joint_ws.solve_dir(moving, inv_h, false, false);
                    joint_ws.solve_dir(moving, inv_h, false, true);
                }
            }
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
            if !joint_states.is_empty() {
                joint_ws.commit_impulses(joint_states);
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
        }

        // Write back joint warm-start impulses.
        for state in joint_states.iter() {
            // SAFETY: Each joint belongs exclusively to this island.
            unsafe { *self.impulses.add(state.joint_index as usize) = state.impulses };
        }

        // Export touched contact events, supports, and next-tick cached manifolds.
        for (&t_idx, c) in touch_indices.iter().zip(contacts.iter()) {
            let touch = &self.touches[t_idx as usize];
            let a = &moving[c.pair.0 as usize];
            let b = &moving[c.pair.1 as usize];
            if !c.any_touched() {
                continue;
            }
            if let Some(contact) = c.deepest_touched(moving) {
                // SAFETY: Each touch belongs exclusively to this island.
                unsafe {
                    *self.touch_results.add(t_idx as usize) =
                        Some((c.global_pair, contact, c.total_event_impulse()));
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

/// Fast once-per-tick Box3D Soft Step pipeline for 3D non-CCD worlds.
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
            touch_results,
            exported,
            ..
        } = &mut memory.scratch;

        let pass = TickPass {
            scene,
            bodies: SyncMutPtr::new(bodies),
            impulses: SyncMutPtr::new(&mut memory.impulses),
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

        tasks.clear();
        let mut total = 0usize;
        for (k, island) in islands.iter().enumerate() {
            if island.dormant {
                continue;
            }
            total += island.weight;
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
        // Heaviest tasks first (LPT scheduling) so long islands start immediately.
        tasks.sort_by_key(|t| std::cmp::Reverse(t.weight));

        let run = |task: &mut Task| {
            ISLAND_ROWS.with_borrow_mut(|rows| {
                for island in &islands[task.islands.clone()] {
                    if !island.dormant {
                        pass.solve_island(island, rows);
                    }
                }
            });
        };
        if total >= ISLAND_WORK_THRESHOLD && tasks.len() > 1 && threads() > 1 {
            #[cfg(test)]
            ISLAND_SPLITS.with(|n| n.set(n.get() + 1));
            crate::parallel::par_for_each_mut_dynamic(tasks, 2, |_, task| run(task));
        } else {
            tasks.iter_mut().for_each(run);
        }

        let Shared {
            mut supports,
            error,
        } = pass.shared.into_inner().unwrap_or_else(|e| e.into_inner());
        if let Some((_, err)) = error {
            return Err(err);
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

    // Re-check deferred sensor and moving kinematic-static candidate pairs at end-of-tick poses.
    for &pair in &memory.scratch.pending_sensors {
        let patch = scene.patch_at(bodies, pair, MARGIN);
        if let Some(c) = patch.deepest()
            && c.gap <= MARGIN
        {
            seen.record(pair, c, true)?;
        }
    }
    for &pair @ (i, j) in &memory.scratch.pending_kinematic {
        let patch = scene.patch_at(bodies, pair, MARGIN);
        if let Some(c) = patch.deepest()
            && c.gap <= MARGIN
        {
            seen.record(pair, c, false)?;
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
    let margin = if scene.config.plane.is_some() || any_ccd {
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
        scene.examine_at(bodies, patches, fresh, margin);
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
                if !rows.joint_states.is_empty() {
                    rows.joint_ws.build_substep(
                        &scene.config.joints,
                        &mut rows.joint_states,
                        &rows.moving,
                        h,
                        scene.tick_dt,
                        is_first_substep,
                    );
                    rows.joint_ws.warm_start(&mut rows.moving);
                }
                for c in &mut rows.contacts {
                    c.warm_start(&mut rows.moving, 1.0);
                }
                let joint_iters = if rows.joint_ws.rows.is_empty() {
                    0
                } else {
                    scene.bias_iters.max(16)
                };
                let contact_iters = scene.bias_iters;
                let passes = contact_iters.max(joint_iters);
                for p in 0..passes {
                    let run_joints = !rows.joint_ws.rows.is_empty();
                    let run_contacts =
                        p < contact_iters || (run_joints && p + 1 == passes);
                    if run_joints {
                        rows.joint_ws.solve_dir(&mut rows.moving, inv_h, true, true);
                    }
                    if run_contacts {
                        for c in &mut rows.contacts {
                            c.solve(&mut rows.moving, inv_h, true);
                        }
                        if rows.contacts.len() > 1 {
                            for c in rows.contacts.iter_mut().rev() {
                                c.solve(&mut rows.moving, inv_h, true);
                            }
                        }
                    }
                    if run_joints {
                        rows.joint_ws.solve_dir(&mut rows.moving, inv_h, true, false);
                    }
                }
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

    // Drift all bodies over substep `h` (with swept CCD barriers if `any_ccd`).
    if any_ccd {
        scene.travel(bodies, seen, memory)?;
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
                if !rows.joint_ws.rows.is_empty() {
                    for _ in 0..12 {
                        rows.joint_ws.solve_dir(&mut rows.moving, inv_h, false, false);
                        rows.joint_ws.solve_dir(&mut rows.moving, inv_h, false, true);
                    }
                }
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
                if !rows.joint_states.is_empty() {
                    rows.joint_ws.commit_impulses(&mut rows.joint_states);
                    for state in &rows.joint_states {
                        // SAFETY: Each joint belongs exclusively to this island.
                        unsafe { *impulses_ptr.add(state.joint_index as usize) = state.impulses };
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
                    if let Some(contact) = c.deepest_touched(&rows.moving) {
                        // SAFETY: Each touch belongs exclusively to this island.
                        unsafe {
                            *results_ptr.add(t_idx as usize) =
                                Some((c.global_pair, contact, c.total_event_impulse()));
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
            if let Some(c) = patch.deepest()
                && c.gap <= MARGIN
            {
                seen.record(pair, c, sensor)?;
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

/// Instantaneous rigid impact solve invoked inside `Scene::travel` when a swept
/// CCD cast intercepts a solid barrier mid-substep. Takes zero time: no gravity,
/// springs, motors, or warm-start overwrites.
pub(super) fn solve_impact(
    scene: &Scene,
    bodies: &mut [Rigid],
    seen: &mut Observations,
    memory: &mut Memory,
) -> Result<()> {
    let candidates = scene.candidates(bodies, BroadMode::Static(MARGIN))?;
    let mut patches = Vec::with_capacity(candidates.len());
    for pair @ (i, j) in candidates {
        let patch = scene.patch_at(bodies, pair, MARGIN);
        if !patch.contacts().is_empty() {
            patches.push(Witnessed {
                pair,
                poses: [pose_bits(&bodies[i]), pose_bits(&bodies[j])],
                patch,
            });
        }
    }
    if patches.is_empty() {
        return Ok(());
    }

    // Separate sensor / non-dynamic touches from dynamic solid contacts.
    let mut moving = Vec::new();
    let mut global_to_local = vec![u32::MAX; bodies.len()];
    let ensure = |i: usize, moving: &mut Vec<SolverBody>, map: &mut [u32]| -> u32 {
        if map[i] == u32::MAX {
            map[i] = moving.len() as u32;
            moving.push(bodies[i].to_solver_body(i));
        }
        map[i]
    };

    let mut contacts = Vec::new();
    for (idx, Witnessed { pair, patch, .. }) in patches.iter().enumerate() {
        let pair @ (i, j) = *pair;
        let Some(c) = patch.deepest() else { continue };
        let sensor = bodies[i].body.sensor || bodies[j].body.sensor;
        if sensor {
            seen.record(pair, c, true)?;
            continue;
        }
        if !bodies[i].dynamic() && !bodies[j].dynamic() {
            seen.record(pair, c, false)?;
            continue;
        }
        let la = ensure(i, &mut moving, &mut global_to_local);
        let lb = ensure(j, &mut moving, &mut global_to_local);
        let (a_rig, b_rig) = (&bodies[i], &bodies[j]);
        let friction = (f64::from(a_rig.body.friction) * f64::from(b_rig.body.friction)).sqrt();
        let restitution = f64::from(a_rig.body.restitution.max(b_rig.body.restitution));
        // `hertz = 0.0` selects `Softness::RIGID` (`bias_rate = 0, mass_scale = 1, impulse_scale = 0`).
        contacts.push(ContactConstraint::prepare(
            (la, lb),
            pair,
            idx as u32,
            &moving[la as usize],
            &moving[lb as usize],
            patch,
            friction,
            restitution,
            0.0,
            0.0,
            f64::from(scene.config.contact_speed),
            SLOP,
            0.0,
            None,
        ));
    }

    if contacts.is_empty() {
        return Ok(());
    }

    // Include any enabled joints touching bodies involved in this impact so
    // rigid linkages transmit the impact instantaneously.
    let mut joint_ws = JointWorkspace::new();
    let mut joint_states = Vec::new();
    for (l_idx, link) in scene.links.iter().enumerate() {
        let (i, j) = link.pair;
        if !bodies[i].enabled || !bodies[j].enabled {
            continue;
        }
        if global_to_local[i] == u32::MAX && global_to_local[j] == u32::MAX {
            continue;
        }
        let la = ensure(i, &mut moving, &mut global_to_local);
        let lb = ensure(j, &mut moving, &mut global_to_local);
        joint_states.push(JointState::from_impulses((la, lb), l_idx as u32, [V::ZERO; 2]));
    }
    if !joint_states.is_empty() {
        // `h = 0.0` disables springs/motors and yields `Softness::RIGID` for joints.
        joint_ws.build_substep(&scene.config.joints, &mut joint_states, &moving, 0.0, 0.0, false);
    }

    let iters = scene.bias_iters.max(4);
    for _ in 0..iters {
        if !joint_ws.rows.is_empty() {
            joint_ws.solve(&mut moving, 0.0, false);
        }
        // `inv_h = 0.0` with `use_bias = true` and `Softness::RIGID` resolves both
        // `eff_sep > 0` (at CAST_EPS) and `eff_sep <= 0` rigidly with zero bias.
        for c in &mut contacts {
            c.solve(&mut moving, 0.0, true);
        }
    }
    for c in &mut contacts {
        c.apply_restitution(&mut moving);
        c.record_substep_impulse();
    }

    for sb in &moving {
        if !sb.dynamic {
            continue;
        }
        let r = &mut bodies[sb.global as usize];
        r.v = sb.v;
        r.w = sb.w;
        if sb.woken {
            r.wake();
        }
    }

    for c in &contacts {
        if !c.any_touched() {
            continue;
        }
        if let Some(contact) = c.deepest_touched(&moving) {
            let pair = c.global_pair;
            let imp = c.total_event_impulse();
            match seen.0.binary_search_by(|(known, _)| known.cmp(&pair)) {
                Ok(k) => {
                    seen.0[k].1.deepen(contact);
                    seen.0[k].1.impulse += imp;
                }
                Err(k) => seen.0.insert(
                    k,
                    (
                        pair,
                        Observation {
                            contact,
                            sensor: false,
                            impulse: imp,
                        },
                    ),
                ),
            }
        }
        c.check_supports(&moving, |body_g, sup_g, n| {
            let r = &mut bodies[body_g];
            r.mark_support(sup_g, n.dot(r.up));
        });
    }
    seen.check()?;
    let _ = memory;
    Ok(())
}
