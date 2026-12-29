//! Box3D-style per-island continuous collision detection (bullet TOI) and
//! tick-level fast-mover classification.
//!
//! Replaces the legacy stop-the-world `Scene::travel` loop (which halted the
//! entire scene on every single impact and enforced a global 32-impact cap)
//! with independent, deterministic dynamic CCD sub-islands:
//! - Static and kinematic bodies NEVER merge two CCD sub-islands.
//! - Uninvolved dynamic bodies drift across the full substep undisturbed.
//! - Each CCD sub-island advances independently (in parallel when multiple
//!   sub-islands are active) with its own `MAX_ISLAND_IMPACTS = 32` budget,
//!   local sensor occlusion (`hit.fraction <= local_fraction + 1e-10`), and
//!   joint-coupled local rigid impact resolution.
use super::contact_solver::ContactConstraint;
use super::geometry::{self, Bounds, Cast, Feature, Patch, surface};
use super::joint_solver::{JointState, JointWorkspace};
use super::solver_types::{SLOP, SolverBody};
use super::*;
use glam::DMat3 as Mat;

/// Maximum TOI impact barriers solved per independent CCD sub-island within
/// one substep (per sub-island, not global across the whole scene).
const MAX_ISLAND_IMPACTS: usize = 32;
/// Maximum deterministic merge/escalation rounds if a post-rebound bullet
/// encounters a previously uncoupled dynamic body in the same substep.
const MAX_ESCALATION_ROUNDS: usize = 4;
/// Minimum independent CCD sub-islands before parallelizing sub-island stepping.
const CCD_ISLAND_PARALLEL_THRESHOLD: usize = 2;

#[inline]
fn canon(i: usize, j: usize) -> Pair {
    (i.min(j), i.max(j))
}

#[inline]
fn pairs_collide(scene: &Scene, a: &Body, b: &Body, pair: Pair) -> bool {
    a.layer & b.mask != 0
        && b.layer & a.mask != 0
        && (a.group == 0 || a.group != b.group)
        && scene.excluded.binary_search(&pair).is_err()
}

#[inline]
fn patch_pair(scene: &Scene, a: &Rigid, b: &Rigid, is_terrain: bool, margin: f64) -> Patch {
    if is_terrain {
        surface::contacts(a.collider(), scene.terrain, margin)
    } else {
        geometry::contacts_in(a.collider(), b.collider(), margin, scene.config.plane)
    }
}

#[inline]
fn cast_pair(
    scene: &Scene,
    a: &Rigid,
    b: &Rigid,
    is_terrain: bool,
    dt: f64,
    solved: Option<Feature>,
) -> Option<Cast> {
    if is_terrain {
        surface::cast(a.motion(dt), scene.terrain, |h| h.fraction > 1e-10)
    } else {
        geometry::cast_in(a.motion(dt), b.motion(dt), scene.config.plane, solved, |h| {
            h.fraction > 1e-10
        })
    }
}

/// Geometric angular reach used for swept motion bounds (matches
/// `Collider::swept_bounds`, including kinematic mesh radius and CoM offset).
fn angular_reach(r: &Rigid) -> f64 {
    let com = vec(r.body.center_of_mass).length();
    let shape_radius = match (&r.body.shape, r.body.tree()) {
        (Shape::Sphere { .. }, _) => 0.0,
        (Shape::Mesh { .. }, Some(tree)) => tree.radius,
        _ => r.collider().angular_radius(),
    };
    shape_radius + com
}

/// Conservative upper bound on how far any point on `r` can travel over `dt`,
/// including current velocity, estimated linear acceleration, angular spin,
/// and applied torque.
fn travel_bound(scene: &Scene, bodies: &[Rigid], r: &Rigid, dt: f64) -> f64 {
    if !r.enabled || r.sleeping || r.body.kind == BodyKind::Static {
        return 0.0;
    }
    let accel = scene.estimated_accel(bodies, r);
    let v0 = r.v;
    let v1 = v0 + accel * dt;
    let linear = (v0 * dt + accel * (0.5 * dt * dt))
        .length()
        .max(v0.length() * dt)
        .max(v1.length() * dt);
    let w_accel = if r.dynamic() && r.torque != V::ZERO {
        r.inverse * r.torque
    } else {
        V::ZERO
    };
    let w_max = r.w.length().max((r.w + w_accel * dt).length());
    let angular = if w_max > 0.0 {
        w_max * angular_reach(r) * dt
    } else {
        0.0
    };
    linear + angular
}

/// Decide deterministically from snapshot state whether any `ccd: true` body
/// needs bullet TOI during this tick.
///
/// When `false` in a 3D world without `WaterField` or dynamic `Body.frame`,
/// the entire tick stays on the fast once-per-tick speculative `step_tick` path
/// even when slow or resting `ccd: true` bodies exist in the scene.
pub(super) fn needs_bullet_toi(scene: &Scene, bodies: &[Rigid]) -> bool {
    let end = bodies.len() - 1;
    let dt = scene.tick_dt;
    let spec_cfg = f64::from(scene.config.speculative_distance);
    let threshold = 0.5 * spec_cfg;

    let mut any_sensor = false;
    let mut ccd_indices = Vec::new();
    let mut fast_non_ccd = Vec::new();

    for (i, r) in bodies[..end].iter().enumerate() {
        if !r.enabled {
            continue;
        }
        if r.body.sensor {
            any_sensor = true;
        }
        if r.body.ccd {
            let bound = travel_bound(scene, bodies, r, dt);
            if bound > threshold {
                return true;
            }
            ccd_indices.push((i, bound));
        } else if r.body.kind != BodyKind::Static && !r.sleeping {
            let bound = travel_bound(scene, bodies, r, dt);
            if bound > threshold {
                fast_non_ccd.push(i);
            }
        }
    }

    if ccd_indices.is_empty() {
        return false;
    }

    // Motorized joints directly driving a `ccd: true` body can spin/slide it
    // past the speculative envelope on the very first tick from rest.
    for link in &scene.links {
        let (i, j) = link.pair;
        if !bodies[i].enabled || !bodies[j].enabled {
            continue;
        }
        if !bodies[i].body.ccd && !bodies[j].body.ccd {
            continue;
        }
        let motor_travel = match link.joint.kind {
            JointKind::Hinge {
                motor_speed,
                max_torque,
                ..
            } if max_torque > 0.0 && motor_speed != 0.0 => {
                let reach = if bodies[i].body.ccd {
                    angular_reach(&bodies[i])
                } else {
                    0.0
                }
                .max(if bodies[j].body.ccd {
                    angular_reach(&bodies[j])
                } else {
                    0.0
                });
                f64::from(motor_speed.abs()) * reach * dt
            }
            JointKind::Slider {
                motor_speed,
                max_force,
                ..
            } if max_force > 0.0 && motor_speed != 0.0 => f64::from(motor_speed.abs()) * dt,
            _ => 0.0,
        };
        if motor_travel > threshold {
            return true;
        }
    }

    let swept_bounds = |idx: usize| -> Bounds {
        let r = &bodies[idx];
        let accel = scene.estimated_accel(bodies, r);
        r.motion_with_accel(accel, dt)
            .bounds_in(scene.config.plane)
            .grow(MARGIN)
    };

    // A fast non-CCD mobile body sweeping into a slow/resting `ccd: true` body
    // still requires bullet TOI for that pair.
    if !fast_non_ccd.is_empty() {
        let ccd_bounds: Vec<(usize, Bounds)> = ccd_indices
            .iter()
            .map(|&(i, _)| (i, swept_bounds(i)))
            .collect();
        for &j in &fast_non_ccd {
            let bj = swept_bounds(j);
            for &(i, bi) in &ccd_bounds {
                let pair = canon(i, j);
                if bi.intersects(bj)
                    && pairs_collide(scene, bodies[i].body, bodies[j].body, pair)
                {
                    return true;
                }
            }
        }
    }

    // Sensors do not use speculative margins on `step_tick`, so a moving
    // `ccd: true` body sweeping near any sensor requires bullet TOI.
    if any_sensor {
        let ccd_bounds: Vec<(usize, f64, Bounds)> = ccd_indices
            .iter()
            .map(|&(i, b)| (i, b, swept_bounds(i)))
            .collect();
        for (s, rs) in bodies[..end].iter().enumerate() {
            if !rs.enabled || !rs.body.sensor {
                continue;
            }
            let s_bound = travel_bound(scene, bodies, rs, dt);
            let bs = swept_bounds(s);
            for &(i, c_bound, bi) in &ccd_bounds {
                if i == s || (c_bound <= MARGIN && s_bound <= MARGIN) {
                    continue;
                }
                let pair = canon(i, s);
                if bi.intersects(bs) && pairs_collide(scene, bodies[i].body, rs.body, pair) {
                    return true;
                }
            }
        }
    }

    false
}

#[derive(Clone, Copy)]
struct InitialHit {
    pair: Pair,
    cast: Cast,
    sensor: bool,
    passthrough: bool,
}

struct CcdIsland {
    members: Vec<usize>,
    links: Vec<usize>,
    init_fraction: f64,
    init_passthroughs: Vec<(Pair, Cast, bool)>,
    any_ccd: bool,
}

#[derive(Clone, Copy)]
struct MemberState {
    index: usize,
    p: V,
    q: Q,
    v: V,
    w: V,
    inverse: Mat,
    sleeping: bool,
    quiet: u16,
    up: V,
}

struct IslandDone {
    members: Vec<MemberState>,
    member_swept: Vec<Bounds>,
    swept_bounds: Bounds,
    observations: Vec<(Pair, Observation)>,
    supports: Vec<(usize, usize, f64)>,
}

enum IslandOutcome {
    Done(IslandDone),
    Escalate(Pair),
}

#[inline]
fn body_moves(r: &Rigid) -> bool {
    r.enabled
        && r.body.kind != BodyKind::Static
        && (r.frame.is_some() || (!r.sleeping && (r.v != V::ZERO || r.w != V::ZERO)))
}

fn frame_state_at(base_bodies: &[Rigid], fi: usize, t: f64) -> (V, Q, V, V) {
    let f = &base_bodies[fi];
    if t <= 0.0 || !f.enabled || f.body.kind == BodyKind::Static || f.sleeping {
        return (f.p, f.q, f.v, f.w);
    }
    let p = f.p + f.v * t;
    let (q, w) = if f.w != V::ZERO {
        f.body.drift_rotation(f.q, f.w, f.moments, t)
    } else {
        (f.q, f.w)
    };
    (p, q, f.v, w)
}

fn body_at_time<'a>(base_bodies: &[Rigid<'a>], idx: usize, t: f64) -> Result<Rigid<'a>> {
    let mut r = base_bodies[idx].clone();
    if t <= 0.0 || !body_moves(&r) {
        return Ok(r);
    }
    if let Some(fi) = r.frame
        && r.dynamic()
    {
        let f0 = frame_state_at(base_bodies, fi, 0.0);
        let f1 = frame_state_at(base_bodies, fi, t);
        r.drift_in_frame(f0, f1, t)?;
        return Ok(r);
    }
    r.drift(t)?;
    Ok(r)
}

/// Cache of lazily evaluated non-member poses at a fixed local time `t`.
struct NonMemberCache<'s, 'a> {
    base_bodies: &'s [Rigid<'a>],
    t: f64,
    moved: Vec<(usize, Rigid<'a>)>,
}

impl<'s, 'a> NonMemberCache<'s, 'a> {
    fn new(base_bodies: &'s [Rigid<'a>], t: f64) -> Self {
        Self {
            base_bodies,
            t,
            moved: Vec::new(),
        }
    }

    fn ensure(&mut self, idx: usize) -> Result<()> {
        if self.t <= 0.0 || !body_moves(&self.base_bodies[idx]) {
            return Ok(());
        }
        if self.moved.iter().any(|(k, _)| *k == idx) {
            return Ok(());
        }
        let advanced = body_at_time(self.base_bodies, idx, self.t)?;
        self.moved.push((idx, advanced));
        Ok(())
    }

    fn get(&self, idx: usize) -> &Rigid<'a> {
        if self.t > 0.0 {
            for (k, r) in &self.moved {
                if *k == idx {
                    return r;
                }
            }
        }
        &self.base_bodies[idx]
    }
}

fn drift_island_members(
    scene: &Scene,
    base_bodies: &[Rigid],
    body_island: &[u32],
    island_id: u32,
    island: &CcdIsland,
    local_members: &mut [Rigid],
    member_swept: &mut [Option<Bounds>],
    t_elapsed: f64,
    step_dt: f64,
) -> Result<()> {
    let any_frame = local_members.iter().any(|r| r.frame.is_some());
    let t_next = t_elapsed + step_dt;

    for (li, r) in local_members.iter().enumerate() {
        let seg = r.motion(step_dt).bounds_in(scene.config.plane).grow(MARGIN);
        member_swept[li] = Some(match member_swept[li] {
            Some(old) => old.union(seg),
            None => seg,
        });
    }

    if !any_frame {
        for r in local_members.iter_mut() {
            r.drift(step_dt)?;
        }
    } else {
        let before: Vec<(V, Q, V, V)> = local_members
            .iter()
            .map(|r| (r.p, r.q, r.v, r.w))
            .collect();
        for r in local_members.iter_mut() {
            if r.frame.is_none() || !r.dynamic() {
                r.drift(step_dt)?;
            }
        }
        let after: Vec<(V, Q, V, V)> = local_members
            .iter()
            .map(|r| (r.p, r.q, r.v, r.w))
            .collect();
        for r in local_members.iter_mut() {
            let Some(fi) = r.frame else { continue };
            if !r.enabled || !r.dynamic() {
                continue;
            }
            let (f0, f1) = if body_island[fi] == island_id {
                let fl = island
                    .members
                    .binary_search(&fi)
                    .expect("dynamic frame partner belongs to same CCD island");
                (before[fl], after[fl])
            } else {
                (
                    frame_state_at(base_bodies, fi, t_elapsed),
                    frame_state_at(base_bodies, fi, t_next),
                )
            };
            r.drift_in_frame(f0, f1, step_dt)?;
        }
    }

    // Union post-drift bounds to stay exact under curved reference frames.
    if any_frame {
        for (li, r) in local_members.iter().enumerate() {
            let end_b = r.collider().bounds_in(scene.config.plane).grow(MARGIN);
            member_swept[li] = Some(match member_swept[li] {
                Some(old) => old.union(end_b),
                None => end_b,
            });
        }
    }
    Ok(())
}

/// Instantaneous rigid impact resolution scoped strictly to one CCD sub-island
/// at local substep time `t_elapsed`.
#[allow(clippy::too_many_arguments)]
fn solve_local_impact<'a>(
    scene: &Scene,
    base_bodies: &[Rigid<'a>],
    body_island: &[u32],
    mobile_t0_bounds: &[(usize, Bounds)],
    island_id: u32,
    island: &CcdIsland,
    local_members: &mut [Rigid<'a>],
    t_elapsed: f64,
    allow_escalate: bool,
    local_observations: &mut Vec<(Pair, Observation)>,
    local_supports: &mut Vec<(usize, usize, f64)>,
) -> Result<Option<Pair>> {
    let terrain_idx = base_bodies.len() - 1;
    let flat = surface::plane(scene.terrain);
    let elev = f64::from(scene.terrain.elevation);

    let member_bounds: Vec<Bounds> = local_members
        .iter()
        .map(|r| r.collider().bounds_in(scene.config.plane).grow(MARGIN))
        .collect();

    let mut impact_pairs = Vec::new();
    for (li, &m) in island.members.iter().enumerate() {
        let rm = &local_members[li];
        if !rm.enabled {
            continue;
        }
        let bm = member_bounds[li];
        if scene.ground(rm) && (!flat || bm.min.y <= elev + MARGIN) {
            impact_pairs.push((m, terrain_idx));
        }
        for &(s, bs) in &scene.fixed {
            if bm.intersects(bs) {
                let pair = canon(m, s);
                if pairs_collide(scene, rm.body, base_bodies[s].body, pair) {
                    impact_pairs.push(pair);
                }
            }
        }
        for (lj, &m2) in island.members.iter().enumerate().skip(li + 1) {
            let rm2 = &local_members[lj];
            if rm2.enabled && bm.intersects(member_bounds[lj]) {
                let pair = (m, m2);
                if pairs_collide(scene, rm.body, rm2.body, pair) {
                    impact_pairs.push(pair);
                }
            }
        }
        for &(other, b_other) in mobile_t0_bounds {
            if body_island[other] == island_id || !bm.intersects(b_other) {
                continue;
            }
            let pair = canon(m, other);
            if pairs_collide(scene, rm.body, base_bodies[other].body, pair) {
                impact_pairs.push(pair);
            }
        }
    }
    if impact_pairs.is_empty() {
        return Ok(None);
    }
    impact_pairs.sort_unstable();
    impact_pairs.dedup();

    let mut cache = NonMemberCache::new(base_bodies, t_elapsed);
    for &(i, j) in &impact_pairs {
        if body_island[i] != island_id {
            cache.ensure(i)?;
        }
        if j != terrain_idx && body_island[j] != island_id {
            cache.ensure(j)?;
        }
    }

    fn lookup<'b, 'a>(
        idx: usize,
        island_id: u32,
        body_island: &[u32],
        island: &CcdIsland,
        members: &'b [Rigid<'a>],
        cache: &'b NonMemberCache<'_, 'a>,
    ) -> &'b Rigid<'a> {
        if body_island[idx] == island_id {
            let li = island
                .members
                .binary_search(&idx)
                .expect("member index present in island");
            &members[li]
        } else {
            cache.get(idx)
        }
    }

    let mut active_patches: Vec<(Pair, Patch)> = Vec::new();
    for pair @ (i, j) in impact_pairs {
        let is_terrain = j == terrain_idx;
        let a = lookup(i, island_id, body_island, island, local_members, &cache);
        let b = if is_terrain {
            &base_bodies[terrain_idx]
        } else {
            lookup(j, island_id, body_island, island, local_members, &cache)
        };
        let patch = patch_pair(scene, a, b, is_terrain, MARGIN);
        let Some((c, feat)) = patch.deepest_feature() else {
            continue;
        };
        let sensor = a.body.sensor || b.body.sensor;
        if sensor {
            let (vn, vt) = relative_contact_speeds(a, b, c);
            local_observations.push((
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
            continue;
        }
        if !a.dynamic() && !b.dynamic() {
            let (vn, vt) = relative_contact_speeds(a, b, c);
            local_observations.push((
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
            continue;
        }
        let i_outside_dyn = body_island[i] != island_id && a.dynamic();
        let j_outside_dyn = !is_terrain && body_island[j] != island_id && b.dynamic();
        if (i_outside_dyn || j_outside_dyn) && allow_escalate {
            return Ok(Some(pair));
        }
        active_patches.push((pair, patch));
    }

    if active_patches.is_empty() {
        return Ok(None);
    }

    // Ensure non-member joint anchors are also evaluated at `t_elapsed`.
    for &l_idx in &island.links {
        let (i, j) = scene.links[l_idx].pair;
        if body_island[i] != island_id {
            cache.ensure(i)?;
        }
        if body_island[j] != island_id {
            cache.ensure(j)?;
        }
    }

    let mut moving: Vec<SolverBody> = Vec::with_capacity(island.members.len() + 4);
    let ensure_sb = |idx: usize, moving: &mut Vec<SolverBody>| -> u32 {
        if let Some(pos) = moving.iter().position(|sb| sb.global == idx as u32) {
            return pos as u32;
        }
        let r = if idx == terrain_idx {
            &base_bodies[terrain_idx]
        } else {
            lookup(idx, island_id, body_island, island, local_members, &cache)
        };
        let sb = if body_island[idx] != island_id && r.dynamic() {
            // Bounded escalation fallback: never mutate an outside dynamic body.
            r.to_immovable_solver_body(idx)
        } else {
            r.to_solver_body(idx)
        };
        moving.push(sb);
        (moving.len() - 1) as u32
    };

    let mut contacts = Vec::with_capacity(active_patches.len());
    for (idx, &(pair @ (i, j), ref patch)) in active_patches.iter().enumerate() {
        let la = ensure_sb(i, &mut moving);
        let lb = ensure_sb(j, &mut moving);
        let (a_rig, b_rig) = (&base_bodies[i], &base_bodies[j]);
        let friction = (f64::from(a_rig.body.friction) * f64::from(b_rig.body.friction)).sqrt();
        let restitution = f64::from(a_rig.body.restitution.max(b_rig.body.restitution));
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

    let mut joint_ws = JointWorkspace::new();
    let mut joint_states = Vec::with_capacity(island.links.len());
    for &l_idx in &island.links {
        let (i, j) = scene.links[l_idx].pair;
        let la = ensure_sb(i, &mut moving);
        let lb = ensure_sb(j, &mut moving);
        joint_states.push(JointState::from_impulses(
            (la, lb),
            l_idx as u32,
            [V::ZERO; 2],
        ));
    }
    if !joint_states.is_empty() {
        joint_ws.build_substep_with(
            |idx| scene.links[idx as usize].joint,
            &mut joint_states,
            &moving,
            0.0,
            0.0,
            false,
        );
    }

    let iters = scene.bias_iters.max(4);
    let joint_iters = if joint_ws.rows.is_empty() {
        0
    } else {
        scene.joint_passes.bias
    };
    let passes = iters.max(joint_iters);
    for p in 0..passes {
        if !joint_ws.rows.is_empty() {
            joint_ws.solve_dir(&mut moving, 0.0, false, true);
        }
        if p < iters || (!joint_ws.rows.is_empty() && p + 1 == passes) {
            for c in &mut contacts {
                c.solve(&mut moving, 0.0, true);
            }
        }
        if !joint_ws.rows.is_empty() {
            joint_ws.solve_dir(&mut moving, 0.0, false, false);
        }
    }
    for c in &mut contacts {
        c.apply_restitution(&mut moving);
        c.record_substep_impulse();
    }
    if !joint_ws.rows.is_empty() {
        joint_ws.relax(&mut moving, 0.0, &scene.joint_passes, contacts.is_empty());
    }

    for sb in &moving {
        let g = sb.global as usize;
        if body_island[g] != island_id {
            continue;
        }
        let li = island
            .members
            .binary_search(&g)
            .expect("member index present in island");
        let r = &mut local_members[li];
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
        if let Some((contact, feature, closing_speed, tangent_speed)) =
            c.deepest_touched_detail(&moving)
        {
            local_observations.push((
                c.global_pair,
                Observation {
                    contact,
                    feature,
                    sensor: false,
                    impulse: c.total_event_impulse(),
                    tangent_impulse: c.total_tangent_impulse(),
                    closing_speed,
                    tangent_speed,
                },
            ));
        }
        c.check_supports(&moving, |body_g, sup_g, n| {
            let up = moving
                .iter()
                .find(|sb| sb.global == body_g as u32)
                .map_or(base_bodies[body_g].up, |sb| sb.up);
            local_supports.push((body_g, sup_g, n.dot(up)));
        });
    }

    Ok(None)
}

/// Advance one independent dynamic CCD sub-island across `[0, dt]`.
#[allow(clippy::too_many_arguments)]
fn advance_island(
    scene: &Scene,
    base_bodies: &[Rigid],
    body_island: &[u32],
    mobile_t0_bounds: &[(usize, Bounds)],
    island_id: u32,
    island: &CcdIsland,
    dt: f64,
    allow_escalate: bool,
) -> Result<IslandOutcome> {
    let terrain_idx = base_bodies.len() - 1;
    let flat = surface::plane(scene.terrain);
    let elev = f64::from(scene.terrain.elevation);

    let mut local_members: Vec<Rigid> = island
        .members
        .iter()
        .map(|&m| base_bodies[m].clone())
        .collect();
    let mut member_swept: Vec<Option<Bounds>> = vec![None; island.members.len()];
    let mut local_observations: Vec<(Pair, Observation)> = Vec::new();
    let mut last_solve = 0usize;
    let mut local_supports: Vec<(usize, usize, f64)> = Vec::new();

    let mut t_elapsed = 0.0;
    let mut left = dt;

    for impact_iter in 0..=MAX_ISLAND_IMPACTS {
        let mut local_fraction = 1.0;

        if impact_iter == 0 {
            local_fraction = island.init_fraction;
            for &(pair, hit, sensor) in &island.init_passthroughs {
                if hit.fraction <= local_fraction + 1e-10 {
                    let (vn, vt) = relative_contact_speeds(&base_bodies[pair.0], &base_bodies[pair.1], hit.contact);
                    local_observations.push((
                        pair,
                        Observation {
                            contact: hit.contact,
                            feature: hit.feature,
                            sensor,
                            impulse: 0.0,
                            tangent_impulse: 0.0,
                            closing_speed: vn,
                            tangent_speed: vt,
                        },
                    ));
                }
            }
        } else {
            let member_motion_bounds: Vec<Bounds> = local_members
                .iter()
                .map(|r| r.motion(left).bounds_in(scene.config.plane).grow(MARGIN))
                .collect();

            let mut local_candidates = Vec::new();
            for (li, &m) in island.members.iter().enumerate() {
                let rm = &local_members[li];
                if !rm.enabled {
                    continue;
                }
                let bm = member_motion_bounds[li];
                if scene.ground(rm) && rm.body.ccd && (!flat || bm.min.y <= elev + MARGIN) {
                    local_candidates.push((m, terrain_idx));
                }
                for &(s, bs) in &scene.fixed {
                    if (rm.body.ccd || base_bodies[s].body.ccd) && bm.intersects(bs) {
                        let pair = canon(m, s);
                        if pairs_collide(scene, rm.body, base_bodies[s].body, pair) {
                            local_candidates.push(pair);
                        }
                    }
                }
                for (lj, &m2) in island.members.iter().enumerate().skip(li + 1) {
                    let rm2 = &local_members[lj];
                    if rm2.enabled
                        && (rm.body.ccd || rm2.body.ccd)
                        && bm.intersects(member_motion_bounds[lj])
                    {
                        let pair = (m, m2);
                        if pairs_collide(scene, rm.body, rm2.body, pair) {
                            local_candidates.push(pair);
                        }
                    }
                }
                for &(other, b_other) in mobile_t0_bounds {
                    if body_island[other] == island_id {
                        continue;
                    }
                    if (rm.body.ccd || base_bodies[other].body.ccd) && bm.intersects(b_other) {
                        let pair = canon(m, other);
                        if pairs_collide(scene, rm.body, base_bodies[other].body, pair) {
                            local_candidates.push(pair);
                        }
                    }
                }
            }

            if !local_candidates.is_empty() {
                local_candidates.sort_unstable();
                local_candidates.dedup();

                let mut cache = NonMemberCache::new(base_bodies, t_elapsed);
                for &(i, j) in &local_candidates {
                    if body_island[i] != island_id {
                        cache.ensure(i)?;
                    }
                    if j != terrain_idx && body_island[j] != island_id {
                        cache.ensure(j)?;
                    }
                }

                let mut local_passthroughs: Vec<(Pair, Cast, bool)> = Vec::new();
                let mut best_outside_hit: Option<(f64, Pair)> = None;

                for pair @ (i, j) in local_candidates {
                    let is_terrain = j == terrain_idx;
                    let a = if body_island[i] == island_id {
                        let li = island.members.binary_search(&i).unwrap();
                        &local_members[li]
                    } else {
                        cache.get(i)
                    };
                    let b = if is_terrain {
                        &base_bodies[terrain_idx]
                    } else if body_island[j] == island_id {
                        let lj = island.members.binary_search(&j).unwrap();
                        &local_members[lj]
                    } else {
                        cache.get(j)
                    };
                    if a.v == b.v && a.w == V::ZERO && b.w == V::ZERO {
                        continue;
                    }
                    if !is_terrain
                        && !a
                            .motion(left)
                            .bounds_in(scene.config.plane)
                            .grow(MARGIN)
                            .intersects(b.motion(left).bounds_in(scene.config.plane).grow(MARGIN))
                    {
                        continue;
                    }
                    let mut solved = None;
                    for (obs_pair, obs) in &local_observations[last_solve..] {
                        if *obs_pair == pair && !obs.sensor {
                            // Use the actual manifold point. A separation
                            // query outside CAST_EPS may only have an axis
                            // and a gap, with a placeholder point at zero.
                            let witness = obs.contact;
                            let va = a.v + a.w.cross(witness.p - a.p);
                            let vb = b.v + b.w.cross(witness.p - b.p);
                            if (va - vb).dot(witness.n).abs() * left <= SLOP {
                                solved = Some(obs.feature);
                            }
                            break;
                        }
                    }
                    let Some(hit) = cast_pair(scene, a, b, is_terrain, left, solved) else {
                        continue;
                    };
                    if hit.fraction <= 1e-10 {
                        continue;
                    }
                    let sensor = a.body.sensor || b.body.sensor;
                    let passthrough = sensor || (!a.dynamic() && !b.dynamic());
                    if passthrough {
                        local_passthroughs.push((pair, hit, sensor));
                    } else {
                        let outside_dyn = (body_island[i] != island_id && a.dynamic())
                            || (!is_terrain && body_island[j] != island_id && b.dynamic());
                        if outside_dyn && allow_escalate {
                            if best_outside_hit.is_none_or(|(f, _)| hit.fraction < f) {
                                best_outside_hit = Some((hit.fraction, pair));
                            }
                        } else if hit.fraction < local_fraction {
                            local_fraction = hit.fraction;
                        }
                    }
                }

                if let Some((out_frac, out_pair)) = best_outside_hit
                    && out_frac <= local_fraction + 1e-10
                {
                    return Ok(IslandOutcome::Escalate(out_pair));
                }

                for (pair, hit, sensor) in local_passthroughs {
                    if hit.fraction <= local_fraction + 1e-10 {
                        let (vn, vt) = relative_contact_speeds(&base_bodies[pair.0], &base_bodies[pair.1], hit.contact);
                        local_observations.push((
                            pair,
                            Observation {
                                contact: hit.contact,
                                feature: hit.feature,
                                sensor,
                                impulse: 0.0,
                                tangent_impulse: 0.0,
                                closing_speed: vn,
                                tangent_speed: vt,
                            },
                        ));
                    }
                }
            }
        }

        let step_dt = left * local_fraction;
        drift_island_members(
            scene,
            base_bodies,
            body_island,
            island_id,
            island,
            &mut local_members,
            &mut member_swept,
            t_elapsed,
            step_dt,
        )?;
        t_elapsed += step_dt;

        if local_fraction >= 1.0 {
            let member_swept: Vec<Bounds> = member_swept
                .into_iter()
                .enumerate()
                .map(|(li, b)| {
                    b.unwrap_or_else(|| {
                        local_members[li]
                            .collider()
                            .bounds_in(scene.config.plane)
                            .grow(MARGIN)
                    })
                })
                .collect();
            let swept_bounds = member_swept[1..]
                .iter()
                .copied()
                .fold(member_swept[0], Bounds::union);
            let members = island
                .members
                .iter()
                .zip(&local_members)
                .map(|(&index, r)| MemberState {
                    index,
                    p: r.p,
                    q: r.q,
                    v: r.v,
                    w: r.w,
                    inverse: r.inverse,
                    sleeping: r.sleeping,
                    quiet: r.quiet,
                    up: r.up,
                })
                .collect();
            return Ok(IslandOutcome::Done(IslandDone {
                members,
                member_swept,
                swept_bounds,
                observations: local_observations,
                supports: local_supports,
            }));
        }

        left *= 1.0 - local_fraction;
        last_solve = local_observations.len();
        if let Some(esc_pair) = solve_local_impact(
            scene,
            base_bodies,
            body_island,
            mobile_t0_bounds,
            island_id,
            island,
            &mut local_members,
            t_elapsed,
            allow_escalate,
            &mut local_observations,
            &mut local_supports,
        )? {
            return Ok(IslandOutcome::Escalate(esc_pair));
        }

        if left < 1e-12 {
            let member_swept: Vec<Bounds> = member_swept
                .into_iter()
                .enumerate()
                .map(|(li, b)| {
                    b.unwrap_or_else(|| {
                        local_members[li]
                            .collider()
                            .bounds_in(scene.config.plane)
                            .grow(MARGIN)
                    })
                })
                .collect();
            let swept_bounds = member_swept[1..]
                .iter()
                .copied()
                .fold(member_swept[0], Bounds::union);
            let members = island
                .members
                .iter()
                .zip(&local_members)
                .map(|(&index, r)| MemberState {
                    index,
                    p: r.p,
                    q: r.q,
                    v: r.v,
                    w: r.w,
                    inverse: r.inverse,
                    sleeping: r.sleeping,
                    quiet: r.quiet,
                    up: r.up,
                })
                .collect();
            return Ok(IslandOutcome::Done(IslandDone {
                members,
                member_swept,
                swept_bounds,
                observations: local_observations,
                supports: local_supports,
            }));
        }
    }

    Err("Physics CCD impact budget exceeded".into())
}

/// Advance all bodies across substep `scene.h` with Box3D-style per-island
/// bullet TOI.
///
/// Independent dynamic CCD sub-islands advance in parallel with their own
/// `MAX_ISLAND_IMPACTS = 32` budget, local sensor occlusion, and joint-coupled
/// local impact resolution; all uninvolved bodies drift smoothly across `scene.h`.
pub(super) fn travel_islands(
    scene: &Scene,
    bodies: &mut [Rigid],
    seen: &mut Observations,
    _memory: &mut Memory,
) -> Result<()> {
    let dt = scene.h;
    if !bodies.iter().any(|r| r.enabled && r.body.ccd) && !scene.part.is_some_and(Groups::ccd) {
        return scene.drift_all(bodies, dt);
    }

    // Phase A: collect initial CCD swept candidates and evaluate casts over [0, dt].
    let candidates = scene.candidates(bodies, BroadMode::Ccd(dt))?;
    if candidates.is_empty() {
        return scene.drift_all(bodies, dt);
    }

    let eval_cast = |pair @ (i, j): Pair| -> Option<InitialHit> {
        let a = &bodies[i];
        let b = &bodies[j];
        if a.v == b.v && a.w == V::ZERO && b.w == V::ZERO {
            return None;
        }
        let hit = scene.cast(bodies, pair, dt)?;
        if hit.fraction <= 1e-10 {
            return None;
        }
        let sensor = a.body.sensor || b.body.sensor;
        let passthrough = sensor || (!a.dynamic() && !b.dynamic());
        Some(InitialHit {
            pair,
            cast: hit,
            sensor,
            passthrough,
        })
    };

    let mut solid_hits = Vec::new();
    let mut passthrough_hits = Vec::new();
    if candidates.len() >= CCD_PARALLEL_THRESHOLD && threads() > 1 {
        let hits = crate::parallel::par_map_indexed(
            &candidates,
            CCD_PARALLEL_THRESHOLD,
            |_, &pair| eval_cast(pair),
        );
        for hit in hits.into_iter().flatten() {
            if hit.passthrough {
                passthrough_hits.push(hit);
            } else {
                solid_hits.push(hit);
            }
        }
    } else {
        for pair in candidates {
            if let Some(hit) = eval_cast(pair) {
                if hit.passthrough {
                    passthrough_hits.push(hit);
                } else {
                    solid_hits.push(hit);
                }
            }
        }
    }

    // Fast exit: no solid CCD impacts anywhere in the scene.
    if solid_hits.is_empty() {
        for h in passthrough_hits {
            let (vn, vt) = relative_contact_speeds(&bodies[h.pair.0], &bodies[h.pair.1], h.cast.contact);
            seen.record(h.pair, h.cast.contact, h.cast.feature, h.sensor, vn, vt)?;
        }
        return scene.drift_all(bodies, dt);
    }

    // Phase B: dynamic-only Union-Find sub-island partitioning.
    // Static and kinematic bodies NEVER merge two CCD sub-islands.
    let n = bodies.len();
    let base_bodies: Vec<Rigid> = bodies.to_vec();
    let mobile_t0_bounds: Vec<(usize, Bounds)> = scene
        .mobile
        .iter()
        .map(|&i| {
            (
                i,
                base_bodies[i]
                    .motion(dt)
                    .bounds_in(scene.config.plane)
                    .grow(MARGIN),
            )
        })
        .collect();

    let mut parent: Vec<usize> = (0..n).collect();
    let mut in_ccd = vec![false; n];
    let unite_dyn = |parent: &mut [usize], i: usize, j: usize| {
        let a = root(parent, i);
        let b = root(parent, j);
        parent[a.max(b)] = a.min(b);
    };

    // Union enabled dynamic-dynamic joints and dynamic reference frames so
    // any impacted body automatically brings its jointed/framed partners along.
    for link in &scene.links {
        let (i, j) = link.pair;
        if base_bodies[i].enabled
            && base_bodies[j].enabled
            && base_bodies[i].dynamic()
            && base_bodies[j].dynamic()
        {
            unite_dyn(&mut parent, i, j);
        }
    }
    for (i, r) in base_bodies.iter().enumerate() {
        if r.enabled
            && r.dynamic()
            && let Some(fi) = r.frame
            && base_bodies[fi].enabled
            && base_bodies[fi].dynamic()
        {
            unite_dyn(&mut parent, i, fi);
        }
    }

    for h in &solid_hits {
        let (i, j) = h.pair;
        let di = base_bodies[i].dynamic();
        let dj = base_bodies[j].dynamic();
        if di {
            in_ccd[i] = true;
        }
        if dj {
            in_ccd[j] = true;
        }
        if di && dj {
            unite_dyn(&mut parent, i, j);
        }
    }

    let propagate_ccd = |parent: &mut [usize], in_ccd: &mut [bool]| {
        let mut active_root = vec![false; n];
        for i in 0..n {
            if in_ccd[i] {
                active_root[root(parent, i)] = true;
            }
        }
        for i in 0..n {
            if base_bodies[i].dynamic() && active_root[root(parent, i)] {
                in_ccd[i] = true;
            }
        }
    };
    propagate_ccd(&mut parent, &mut in_ccd);

    // If a dynamic-dynamic sensor hit connects two bodies already in active
    // CCD sub-islands, keep them in the same sub-island for exact occlusion.
    for h in &passthrough_hits {
        let (i, j) = h.pair;
        if in_ccd[i] && in_ccd[j] {
            unite_dyn(&mut parent, i, j);
        }
    }

    // Phase C: parallel per-island advancement with bounded deterministic escalation.
    let mut final_done: Vec<IslandDone> = Vec::new();
    let mut final_body_island = vec![u32::MAX; n];

    for round in 0..=MAX_ESCALATION_ROUNDS {
        let mut body_island = vec![u32::MAX; n];
        let mut root_to_island = vec![u32::MAX; n];
        let mut islands: Vec<CcdIsland> = Vec::new();

        for i in 0..n {
            if !in_ccd[i] {
                continue;
            }
            let r = root(&mut parent, i);
            let id = if root_to_island[r] == u32::MAX {
                let id = islands.len() as u32;
                root_to_island[r] = id;
                islands.push(CcdIsland {
                    members: Vec::new(),
                    links: Vec::new(),
                    init_fraction: 1.0,
                    init_passthroughs: Vec::new(),
                    any_ccd: false,
                });
                id
            } else {
                root_to_island[r]
            };
            body_island[i] = id;
            let isl = &mut islands[id as usize];
            isl.members.push(i);
            if base_bodies[i].body.ccd {
                isl.any_ccd = true;
            }
        }

        for (l_idx, link) in scene.links.iter().enumerate() {
            let (i, j) = link.pair;
            if !base_bodies[i].enabled || !base_bodies[j].enabled {
                continue;
            }
            let id = if body_island[i] != u32::MAX {
                body_island[i]
            } else {
                body_island[j]
            };
            if id != u32::MAX {
                islands[id as usize].links.push(l_idx);
            }
        }

        for h in &solid_hits {
            let (i, j) = h.pair;
            let id = if body_island[i] != u32::MAX {
                body_island[i]
            } else {
                body_island[j]
            };
            if id != u32::MAX {
                let isl = &mut islands[id as usize];
                if h.cast.fraction < isl.init_fraction {
                    isl.init_fraction = h.cast.fraction;
                }
            }
        }

        for h in &passthrough_hits {
            let (i, j) = h.pair;
            let id = if body_island[i] != u32::MAX {
                body_island[i]
            } else {
                body_island[j]
            };
            if id != u32::MAX {
                islands[id as usize]
                    .init_passthroughs
                    .push((h.pair, h.cast, h.sensor));
            }
        }

        let allow_escalate = round < MAX_ESCALATION_ROUNDS;
        let outcomes = crate::parallel::par_try_map_indexed(
            &islands,
            CCD_ISLAND_PARALLEL_THRESHOLD,
            |island_id, island| {
                advance_island(
                    scene,
                    &base_bodies,
                    &body_island,
                    &mobile_t0_bounds,
                    island_id as u32,
                    island,
                    dt,
                    allow_escalate,
                )
            },
        )?;

        let mut merges: Vec<Pair> = Vec::new();
        let mut done_list: Vec<IslandDone> = Vec::with_capacity(outcomes.len());
        for outcome in outcomes {
            match outcome {
                IslandOutcome::Done(done) => done_list.push(done),
                IslandOutcome::Escalate(pair) => merges.push(pair),
            }
        }

        // If all islands finished cleanly and escalation rounds remain, verify
        // no two distinct sub-islands had overlapping post-rebound swept paths.
        if merges.is_empty() && allow_escalate && done_list.len() > 1 {
            let check_pair = |ia: usize, ib: usize, merges: &mut Vec<Pair>| {
                if !islands[ia].any_ccd && !islands[ib].any_ccd {
                    return;
                }
                if !done_list[ia]
                    .swept_bounds
                    .intersects(done_list[ib].swept_bounds)
                {
                    return;
                }
                for (la, &ma) in islands[ia].members.iter().enumerate() {
                    let ba = done_list[ia].member_swept[la];
                    for (lb, &mb) in islands[ib].members.iter().enumerate() {
                        if !(base_bodies[ma].body.ccd || base_bodies[mb].body.ccd) {
                            continue;
                        }
                        if ba.intersects(done_list[ib].member_swept[lb]) {
                            let pair = canon(ma, mb);
                            if pairs_collide(
                                scene,
                                base_bodies[ma].body,
                                base_bodies[mb].body,
                                pair,
                            ) {
                                merges.push(pair);
                                return;
                            }
                        }
                    }
                }
            };

            if done_list.len() <= 64 {
                for ia in 0..done_list.len() {
                    for ib in (ia + 1)..done_list.len() {
                        check_pair(ia, ib, &mut merges);
                    }
                }
            } else {
                let island_intervals: Vec<super::broad::Interval> = done_list
                    .iter()
                    .enumerate()
                    .map(|(k, d)| (k, d.swept_bounds))
                    .collect();
                let mut pairs = Vec::new();
                super::broad::overlaps(&island_intervals, &[], |(ia, _), (ib, _)| {
                    pairs.push(canon(ia, ib));
                    Ok(())
                })?;
                pairs.sort_unstable();
                for (ia, ib) in pairs {
                    check_pair(ia, ib, &mut merges);
                }
            }
        }

        if merges.is_empty() {
            final_done = done_list;
            final_body_island = body_island;
            break;
        }

        for (i, j) in merges {
            if base_bodies[i].dynamic() {
                in_ccd[i] = true;
            }
            if base_bodies[j].dynamic() {
                in_ccd[j] = true;
            }
            if base_bodies[i].dynamic() && base_bodies[j].dynamic() {
                unite_dyn(&mut parent, i, j);
            }
        }
        propagate_ccd(&mut parent, &mut in_ccd);
        for h in &passthrough_hits {
            let (i, j) = h.pair;
            if in_ccd[i] && in_ccd[j] {
                unite_dyn(&mut parent, i, j);
            }
        }
    }

    // Phase D: verify post-rebound paths did not reach any left-out group, then
    // merge global passthroughs, sub-island observations, supports, and poses.
    scene.alone(
        final_done
            .iter()
            .flat_map(|d| d.member_swept.iter().map(|&b| (b, 0.0))),
    )?;
    for h in passthrough_hits {
        let (i, j) = h.pair;
        if final_body_island[i] == u32::MAX && final_body_island[j] == u32::MAX {
            let (vn, vt) = relative_contact_speeds(&bodies[i], &bodies[j], h.cast.contact);
            seen.record(h.pair, h.cast.contact, h.cast.feature, h.sensor, vn, vt)?;
        }
    }

    let any_frame = bodies.iter().any(|r| r.frame.is_some());
    for done in final_done {
        for ms in done.members {
            let r = &mut bodies[ms.index];
            r.p = ms.p;
            r.q = ms.q;
            r.v = ms.v;
            r.w = ms.w;
            r.inverse = ms.inverse;
            r.sleeping = ms.sleeping;
            r.quiet = ms.quiet;
            r.up = ms.up;
        }
        for (pair, obs) in done.observations {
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
        for (body_g, sup_g, y) in done.supports {
            bodies[body_g].mark_support(sup_g, y);
        }
    }
    seen.check()?;

    // Drift all bodies not owned by any CCD sub-island across full `dt`.
    if !any_frame {
        for (i, r) in bodies.iter_mut().enumerate() {
            if final_body_island[i] == u32::MAX {
                r.drift(dt)?;
            }
        }
    } else {
        for (i, r) in bodies.iter_mut().enumerate() {
            if final_body_island[i] == u32::MAX && (r.frame.is_none() || !r.dynamic()) {
                r.drift(dt)?;
            }
        }
        let after: Vec<(V, Q, V, V)> = bodies.iter().map(|r| (r.p, r.q, r.v, r.w)).collect();
        for (i, r) in bodies.iter_mut().enumerate() {
            if final_body_island[i] != u32::MAX {
                continue;
            }
            let Some(fi) = r.frame else { continue };
            if !r.enabled || !r.dynamic() {
                continue;
            }
            let f0 = (
                base_bodies[fi].p,
                base_bodies[fi].q,
                base_bodies[fi].v,
                base_bodies[fi].w,
            );
            r.drift_in_frame(f0, after[fi], dt)?;
        }
    }

    Ok(())
}
