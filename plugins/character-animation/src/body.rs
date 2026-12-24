//! Multi-effector analytic 2-bone IK, pelvis shift & spine lean iteration, foot planting
//! via `world::Physics::query`, swing-foot sole alignment, 5-finger digit curls, secondary
//! spring chains with sphere colliders, and `Adaptation` stride/heading/slope control.

use crate::impl_bin_struct;
use crate::math::{
    ActorPose, FORWARD, IDENTITY, UP, V3, V4, actor_pose, add, axis_angle_quat, dot, len_sq,
    length, lerp, limit_cone, limited, normalized, qinv, qmix, qmul, qnorm, rot, row, saturate,
    scale, smooth, sqrt_f32, sub, turn, xyz,
};
use crate::schema::{
    AdaptationComponent, MAX_RIG_CHAINS, MAX_RIG_JOINTS, MotionDetailsComponent, MoverComponent,
    PostureComponent, RigComponent, pad_v4_vec,
};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use world::arcade::Presentation;
use world::physics::{GROUND_ID, Hit, Physics, PhysicsQuery, QueryFilter};
use world::{Result, Terrain};

const N: usize = MAX_RIG_JOINTS;
const MAX: usize = MAX_RIG_CHAINS;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Goal {
    pub id: u32,
    pub space: u32,
    pub owner: Option<String>,
    pub priority: u32,
    pub manual: bool,
    pub start: u32,
    pub span: u32,
    pub release: u32,
    pub grip: u32,
    pub amount: f32,
    pub desired: f32,
    pub initial: f32,
    pub tolerance: f32,
    pub point: V3,
    pub rotation: V4,
    pub fingers: V4,
    pub thumb: f32,
    pub endpoint: V3,
    pub achieved: V3,
    pub error: f32,
    pub limit: u32,
}

impl_bin_struct!(Goal {
    id,
    space,
    owner,
    priority,
    manual,
    start,
    span,
    release,
    grip,
    amount,
    desired,
    initial,
    tolerance,
    point,
    rotation,
    fingers,
    thumb,
    endpoint,
    achieved,
    error,
    limit
});

impl Goal {
    fn fade(&mut self, tick: u32, span: u32, to: f32) {
        self.start = tick;
        self.span = span;
        self.initial = self.amount;
        self.desired = to;
    }

    fn evaluate(&mut self, tick: u32) {
        let u = if self.span == 0 {
            1.0
        } else {
            smooth(tick.saturating_sub(self.start) as f32 / self.span as f32)
        };
        self.amount = self.initial + u * (self.desired - self.initial);
        if self.desired == 0.0 && u == 1.0 {
            *self = Self::default();
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn acquire(
        &mut self,
        actor_id: &str,
        index: usize,
        mask: u32,
        p: V3,
        q: V4,
        root: &ActorPose,
        tick: u32,
        physics: &Physics,
        terrain: &Terrain,
        poses: &BTreeMap<String, Presentation>,
    ) {
        let contact = root.world_point(p);
        let Some(h) = surface_ray(actor_id, mask, contact, physics, terrain) else {
            return;
        };
        let contact_q = qmul(root.rotation.to_array(), q);
        let aligned = qmul(turn(rot(contact_q, UP), h.normal), contact_q);
        let owner = if h.id == GROUND_ID {
            None
        } else {
            Some(h.id.clone())
        };
        let pose = owner
            .as_deref()
            .and_then(|o| actor_pose(o, physics, poses))
            .unwrap_or(ActorPose::IDENTITY);
        self.id = 16_777_000 + index as u32;
        self.owner = owner;
        self.space = if self.owner.is_none() { 0 } else { 2 };
        self.priority = 255;
        self.tolerance = 0.01;
        self.release = 4;
        self.point = pose.local_point(h.point);
        self.rotation = qmul(qinv(pose.rotation.to_array()), aligned);
        self.fade(tick, 3, 1.0);
    }

    #[allow(clippy::too_many_arguments)]
    fn resolve(
        &mut self,
        root: &ActorPose,
        socket: V4,
        orientation: V4,
        tip: V3,
        l: &mut Limb,
        physics: &Physics,
        poses: &BTreeMap<String, Presentation>,
    ) -> bool {
        let mut owner = match self.space {
            0 => ActorPose::IDENTITY,
            1 => *root,
            _ => {
                let Some(o) = self.owner.as_deref() else {
                    return false;
                };
                let Some(p) = actor_pose(o, physics, poses) else {
                    return false;
                };
                p
            }
        };
        if self.space == 3 {
            if socket[3] <= 0.0 {
                return false;
            }
            let world_sock = owner.world_point(xyz(socket));
            owner.translation = world_sock.into();
            owner.rotation = (owner.rotation * crate::math::norm_quat(orientation)).normalize();
        }
        self.endpoint = owner.world_point(self.point);
        l.rotation = qmul(
            qinv(root.rotation.to_array()),
            qmul(owner.rotation.to_array(), self.rotation),
        );
        l.tip = tip;
        l.weight = self.amount;
        l.target = sub(root.local_point(self.endpoint), rot(l.rotation, l.tip));
        true
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BodyRuntime {
    pub tick: u32,
    pub root: V3,
    pub goals: Vec<Goal>,
    pub velocity: Vec<V3>,
    pub prev: Vec<V3>,
    pub pelvis: V3,
    pub lean: V3,
}

impl_bin_struct!(BodyRuntime {
    tick,
    root,
    goals,
    velocity,
    prev,
    pelvis,
    lean
});

/// Unbounded deterministic control room for all articulated `Posture` actors.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ControlRoom {
    pub actors: BTreeMap<String, BodyRuntime>,
}

impl_bin_struct!(ControlRoom { actors });

#[derive(Clone, Copy, Default)]
struct Limb {
    a: usize,
    b: usize,
    c: usize,
    kind: u32,
    x: f32,
    y: f32,
    min: f32,
    max: f32,
    cone: f32,
    stiffness: f32,
    target: V3,
    rotation: V4,
    weight: f32,
    tip: V3,
    pole: V3,
}

impl Limb {
    fn set(&mut self, chain: V4, points: &[V3], limits: &[V4], n: usize) -> bool {
        let [a, b, c] = xyz(chain).map(|i| i as usize);
        if a >= b || b >= c || c >= n {
            return false;
        }
        self.a = a;
        self.b = b;
        self.c = c;
        self.kind = chain[3] as u32;
        self.x = length(sub(points[b], points[a]));
        self.y = length(sub(points[c], points[b]));
        if self.x.min(self.y) < 0.0005 {
            return false;
        }
        let d = limits[b];
        self.min = d[0].max((self.x - self.y).abs() + 1e-5);
        self.max = if d[1] <= 0.0 {
            self.x + self.y
        } else {
            d[1].min(self.x + self.y)
        };
        self.cone = limits[a][2].clamp(-1.0, 1.0);
        self.stiffness = saturate(limits[a][3]);
        self.max >= self.min
    }

    fn pull(&self, origin: V3) -> V3 {
        let ray = sub(self.target, origin);
        let dist = length(ray);
        let d = dist.clamp(self.min, self.max);
        if dist < 1e-6 {
            return scale(UP, -d);
        }
        scale(ray, (1.0 - d / dist) * self.weight)
    }

    fn fit(&self, p: &mut [V3], q: &mut [V4], bind: &[V4]) -> u32 {
        let (a, b, c) = (self.a, self.b, self.c);
        let first = sub(p[b], p[a]);
        let last = sub(p[c], p[b]);
        let desired = sub(lerp(p[c], self.target, self.weight), p[a]);
        let dist = length(desired);
        let d = dist.clamp(self.min, self.max);
        let axis = normalized(sub(xyz(bind[c]), xyz(bind[a])), normalized(first, UP));
        let wanted = normalized(desired, axis);
        let dir = limit_cone(axis, wanted, self.cone);
        let h = (self.x * self.x - self.y * self.y + d * d) / (2.0 * d);
        let radius = sqrt_f32(self.x * self.x - h * h);
        let projected = |v| sub(v, scale(dir, dot(dir, v)));
        let fold = normalized(projected(first), crate::math::orthogonal(dir));
        let guide = normalized(projected(self.pole), fold);
        let side = normalized(lerp(fold, guide, self.weight), guide);
        let u = add(scale(dir, h), scale(side, radius));
        p[b] = add(p[a], u);
        p[c] = add(p[a], scale(dir, d));
        q[a] = qmul(turn(first, u), q[a]);
        q[b] = qmul(turn(last, sub(p[c], p[b])), q[b]);
        q[c] = qmix(q[c], self.rotation, self.weight);
        if dot(wanted, axis) < self.cone - 1e-4 {
            a as u32 + 1
        } else if (d - dist).abs() > 1e-4 {
            b as u32 + 1
        } else {
            0
        }
    }
}

fn surface_ray(
    actor_id: &str,
    mask: u32,
    contact: V3,
    physics: &Physics,
    terrain: &Terrain,
) -> Option<Hit> {
    let query = PhysicsQuery::Ray {
        origin: add(contact, [0.0, 0.48, 0.0]),
        direction: [0.0, -1.0, 0.0],
        distance: 1.08,
        filter: QueryFilter {
            layer: u32::MAX,
            mask,
            ignore: Some(actor_id.to_owned()),
            sensors: false,
            terrain: true,
            limit: 1,
            hit_regions: false,
            subtick: None,
        },
    };
    let hits = physics.query(terrain, &query).ok()?;
    hits.into_iter().next()
}

fn transfer(
    limb: &Limb,
    incoming: V4,
    orientation: V4,
    root: &ActorPose,
    actor_id: &str,
    mask: u32,
    physics: &Physics,
    terrain: &Terrain,
) -> Limb {
    let mut free = *limb;
    let w = limb.weight;
    free.weight = 1.0;
    free.target = lerp(xyz(incoming), limb.target, w);
    free.rotation = if w > 0.0 {
        qmix(orientation, limb.rotation, w)
    } else {
        orientation
    };
    let foot = add(free.target, rot(free.rotation, limb.tip));
    let center = root.world_point(foot);
    if let Some(h) = surface_ray(actor_id, mask, center, physics, terrain) {
        let up = rot(qinv(root.rotation.to_array()), h.normal);
        let clearance = dot(sub(center, h.point), h.normal);
        let altitude = saturate(clearance / 0.028);
        let flat = 1.0 - altitude * altitude * (3.0 - 2.0 * altitude);
        let aligned = qmul(turn(rot(free.rotation, UP), up), free.rotation);
        free.rotation = qmix(free.rotation, aligned, flat);
        let cosine = dot(rot(free.rotation, UP), up).clamp(-1.0, 1.0);
        let rim = incoming[3] * sqrt_f32(1.0 - cosine * cosine);
        let lift = (rim - clearance).max(0.0);
        free.target = sub(add(foot, scale(up, lift)), rot(free.rotation, limb.tip));
    }
    free
}

fn descend(i: usize, spine: usize, bind: &[V4]) -> bool {
    let mut node = i;
    loop {
        if node == spine {
            return true;
        }
        let parent = bind[node][3] as usize;
        if parent == 0 || parent > node {
            return false;
        }
        node = parent - 1;
    }
}

fn lean_point(point: V3, pivot: V3, lean: V3) -> V3 {
    add(pivot, rot(turn(UP, add(UP, lean)), sub(point, pivot)))
}

#[allow(clippy::too_many_arguments)]
fn adapt(
    actor_id: &str,
    bind: &[V4],
    limbs: &[Limb],
    p: &mut [V3],
    q: &mut [V4],
    mask: u32,
    tick: u32,
    landing: &mut [V4],
    adaptations: &mut BTreeMap<String, AdaptationComponent>,
    movers: &BTreeMap<String, MoverComponent>,
    details: &BTreeMap<String, MotionDetailsComponent>,
) -> u32 {
    let Some(ad) = adaptations.get_mut(actor_id) else {
        return mask;
    };
    if ad.owned == 0 {
        return mask;
    }
    let Some(mover) = movers.get(actor_id) else {
        return mask;
    };
    if mover.state[0][0] < 1.0 {
        return mask;
    }
    let det = details.get(actor_id);
    let pose: &[V4] = det.map_or(&[], |d| d.pose.as_slice());
    let corrections = det.map(|d| d.correction).unwrap_or([[0.0; 4]; 2]);
    let mut targets = vec![[0.0; 4]; limbs.len()];
    let mut stance = mask;
    let [stride, heading, grade, rate] = corrections[1];
    let len_clamped = stride.clamp(1.0 - ad.limits[0], 1.0 + ad.limits[0]);
    let yaw = heading.clamp(-ad.limits[1], ad.limits[1]);
    let slope = grade.min(ad.limits[2]);
    let mut clipped = 0u32;
    let applied = [len_clamped, yaw, slope, rate];
    for j in 0..4 {
        if (applied[j] - corrections[0][j]).abs() > 1e-4 {
            clipped |= 1 << j;
        }
    }
    let heading_q = axis_angle_quat(UP, yaw);
    let gradient = limited([mover.input[5][0], 0.0, mover.input[5][1]], slope);
    let normal = normalized(sub(UP, gradient), UP);
    let tilt = qmul(turn(UP, normal), heading_q);

    for (i, limb) in limbs.iter().enumerate() {
        let point = ad.landmarks.get(i).copied().unwrap_or(0) as usize;
        if point == 0 || i >= 32 || ad.owned & (1u32 << i) == 0 {
            continue;
        }
        let mut goal = *limb;
        let ankle = goal.c;
        let pose_pt = pose.get(point - 1).copied().unwrap_or([0.0; 4]);
        let shift_i = ad.shift.get(i).copied().unwrap_or([0.0; 4]);
        let mut target = add(xyz(pose_pt), xyz(shift_i));
        goal.rotation = q[ankle];
        if goal.kind == 1 {
            let center = xyz(bind[ankle]);
            let movement = sub(target, center);
            let mut adapted = rot(
                heading_q,
                [
                    movement[0] * len_clamped,
                    movement[1],
                    movement[2] * len_clamped,
                ],
            );
            adapted[1] += dot(adapted, gradient).clamp(-ad.limits[3], ad.limits[3]);
            target = add(center, adapted);
            goal.rotation = qmul(tilt, goal.rotation);
            if ad.apply_contacts {
                stance &= !(1u32 << i);
                if (point - 1) < 32 && (mover.state[1][0] as u32) & (1u32 << (point - 1)) != 0 {
                    stance |= 1u32 << i;
                }
            }
        }
        goal.target = target;
        goal.weight = ad.mix;
        let mut status = 0.0;
        if ad.mix > 0.0 {
            status = goal.fit(p, q, bind) as f32;
        }
        targets[i] = row(p[ankle], status);
        if goal.kind == 1 && ad.apply_contacts && ad.mix > 0.0 {
            landing[i] = row(p[ankle], shift_i[3].clamp(0.0, 2.0));
        }
    }
    ad.corrected = targets;
    ad.requested = corrections[0];
    ad.applied = applied;
    ad.plant_mask = stance;
    ad.clipped = clipped;
    ad.source_tick = tick;
    stance
}

impl BodyRuntime {
    #[allow(clippy::too_many_arguments)]
    fn secondary(
        &mut self,
        rig: &RigComponent,
        n: usize,
        bind: &[V4],
        limits: &[V4],
        p: &mut [V3],
        q: &mut [V4],
        root: ActorPose,
        dt: f32,
        gravity: V3,
        reset: bool,
    ) {
        let springs = rig.springs_vec();
        if springs.is_empty() || springs[0][0] < 1.0 {
            return;
        }
        if self.prev.len() < springs.len() {
            self.prev.resize(springs.len(), [0.0; 3]);
        }
        if self.velocity.len() < springs.len() {
            self.velocity.resize(springs.len(), [0.0; 3]);
        }
        let colliders = rig.colliders_vec();
        let source = p.to_vec();
        let dt = dt.max(0.001);
        for (i, s) in springs.iter().enumerate() {
            if s[0] < 1.0 || s[0] > n as f32 {
                continue;
            }
            let j = s[0] as usize - 1;
            let parent = bind[j][3] as usize;
            if parent == 0 {
                continue;
            }
            let a = parent - 1;
            let target = root.world_point(source[j]);
            if reset {
                self.prev[i] = target;
                self.velocity[i] = [0.0; 3];
                continue;
            }
            let e = sub(target, self.prev[i]);
            let accel = add(
                scale(e, s[1].clamp(0.0, 1600.0)),
                scale(gravity, s[3].clamp(-2.0, 2.0)),
            );
            let v = scale(
                add(self.velocity[i], scale(accel, dt)),
                1.0 / (1.0 + dt * s[2].clamp(0.0, 100.0)),
            );
            let mut next = root.local_point(add(self.prev[i], scale(v, dt)));
            let goal = sub(source[j], source[a]);
            let seg_len = length(goal);
            let axis = normalized(goal, UP);
            let cosine = limits[j][2].clamp(-1.0, 1.0);
            for _ in 0..3 {
                for c in &colliders {
                    if c[0] < 1.0 || c[0] > n as f32 {
                        break;
                    }
                    let center = p[c[0] as usize - 1];
                    let delta = sub(next, center);
                    if len_sq(delta) < c[1] * c[1] {
                        next = add(center, scale(normalized(delta, axis), c[1]));
                    }
                }
                let dir = limit_cone(axis, normalized(sub(next, p[a]), axis), cosine);
                next = add(p[a], scale(dir, seg_len));
            }
            let next_world = root.world_point(next);
            self.velocity[i] = limited(scale(sub(next_world, self.prev[i]), 1.0 / dt), 15.0);
            self.prev[i] = next_world;
            p[j] = next;
            q[a] = qmul(turn(goal, sub(p[j], p[a])), q[a]);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn solve(
        &mut self,
        actor_id: &str,
        posture: &mut PostureComponent,
        rig: &RigComponent,
        tick: u32,
        dt: f32,
        gravity: V3,
        physics: &Physics,
        terrain: &Terrain,
        poses: &BTreeMap<String, Presentation>,
        adaptations: &mut BTreeMap<String, AdaptationComponent>,
        movers: &BTreeMap<String, MoverComponent>,
        details: &BTreeMap<String, MotionDetailsComponent>,
    ) -> Result<()> {
        let n = rig.joints as usize;
        let m = rig.count as usize;
        let spine = rig.spine as usize;
        if n == 0 || n > N || m > MAX || spine >= n {
            return Err(format!("Posture {actor_id}: invalid Rig dimensions"));
        }
        let bind = rig.bind_vec();
        let limits = rig.limits_vec();
        let frame = rig.frame_vec();
        let control = rig.control;
        let chains = rig.chains_vec();
        let poles = rig.poles_vec();
        let tips = rig.tips_vec();

        if self.goals.len() < m {
            self.goals.resize(m, Goal::default());
        }

        let mask = posture.plant_mask;
        let ground_mask = posture.ground_mask;
        let mut p: Vec<V3> = if posture.manual_base {
            pad_v4_vec(&posture.base, n, [0.0; 4])
        } else {
            bind.clone()
        }
        .into_iter()
        .map(xyz)
        .collect();
        let mut q: Vec<V4> = if posture.manual_base {
            pad_v4_vec(&posture.basis, n, IDENTITY)
        } else {
            frame
        };
        let socket = pad_v4_vec(&posture.socket, m, [0.0; 4]);
        let orientations = pad_v4_vec(&posture.socket_rotation, m, IDENTITY);
        let offsets = pad_v4_vec(&posture.offsets, m, [0.0; 4]);

        let root = actor_pose(actor_id, physics, poses).unwrap_or(ActorPose::IDENTITY);
        let teleport = self.tick == 0
            || self.tick.saturating_add(1) != tick
            || length(sub(root.translation.to_array(), self.root)) > control[3].max(0.1)
            || posture.reset;

        let mut status = 0u32;
        let mut active = 0u32;
        let mut limbs = vec![Limb::default(); m];
        let mut order = vec![0usize; m];
        let mut total = 0usize;
        let mut occupied = vec![false; n];

        for j in 0..n {
            if !(0.0..=j as f32).contains(&bind[j][3]) {
                return Err(format!("Posture {actor_id}: non-topological parent at joint {j}"));
            }
            q[j] = qnorm(q[j]);
        }
        for i in 0..m {
            let l = &mut limbs[i];
            if !l.set(chains[i], &p, &limits, n) {
                return Err(format!("Posture {actor_id}: invalid chain {i}"));
            }
            if bind[l.b][3] as usize != l.a + 1 || bind[l.c][3] as usize != l.b + 1 {
                return Err(format!(
                    "Posture {actor_id}: chain {i} requires direct parent links"
                ));
            }
            if occupied[l.a] || occupied[l.b] || occupied[l.c] {
                return Err(format!("Posture {actor_id}: overlapping chains"));
            }
            occupied[l.a] = true;
            occupied[l.b] = true;
            occupied[l.c] = true;
            l.pole = xyz(poles[i]);
        }

        let mut landing = vec![[0.0, 0.0, 0.0, -1.0]; m];
        let mask = adapt(
            actor_id,
            &bind,
            &limbs[..m],
            &mut p,
            &mut q,
            mask,
            tick,
            &mut landing,
            adaptations,
            movers,
            details,
        );

        for i in 0..m {
            let goal = &mut self.goals[i];
            let l = &mut limbs[i];
            let tip = add(xyz(tips[i]), xyz(offsets[i]));
            l.tip = tip;
            if !goal.manual && l.kind == 1 {
                let want = i < 32 && (mask & (1u32 << i)) != 0;
                if teleport {
                    *goal = Goal::default();
                }
                if want && goal.id == 0 {
                    let sole = add(p[l.c], rot(q[l.c], tip));
                    goal.acquire(
                        actor_id,
                        i,
                        ground_mask,
                        sole,
                        q[l.c],
                        &root,
                        tick,
                        physics,
                        terrain,
                        poses,
                    );
                } else if want && goal.desired == 0.0 {
                    goal.fade(tick, 3, 1.0);
                } else if !want && goal.desired > 0.0 {
                    goal.fade(tick, goal.release, 0.0);
                }
                if want && goal.id == 0 {
                    status |= 2;
                }
            }
            goal.evaluate(tick);
            if goal.id == 0 || goal.amount <= 0.0 {
                continue;
            }
            l.pole = xyz(poles[i]);
            if !goal.resolve(&root, socket[i], orientations[i], tip, l, physics, poses) {
                status |= 4;
                *goal = Goal::default();
                continue;
            }
            if i < 32 {
                active |= 1u32 << i;
            }
            let priority = goal.priority;
            let mut k = total;
            while k > 0 && self.goals[order[k - 1]].priority >= priority {
                order[k] = order[k - 1];
                k -= 1;
            }
            order[k] = i;
            total += 1;
        }

        let attention = normalized(posture.attention, FORWARD);
        let accel = posture.acceleration;
        let baseline = limited(
            [0.09 * attention[0] + 0.025 * accel[0], 0.0, 0.025 * accel[2]],
            control[1],
        );
        let ease = if teleport { 1.0 } else { saturate(control[2]) };
        let pivot = p[spine];
        let mut pelvis = scale(self.pelvis, 1.0 - ease);
        let mut lean = lerp(self.lean, baseline, ease);
        let iterations = posture.iterations;
        let mut used = 0u32;
        if total > 0 {
            for iter in 0..iterations {
                let prev = pelvis;
                let angle = lean;
                for &i in &order[..total] {
                    let l = &limbs[i];
                    let torso = descend(l.a, spine, &bind) && spine != 0;
                    let point = if torso {
                        lean_point(p[l.a], pivot, lean)
                    } else {
                        p[l.a]
                    };
                    let pull = l.pull(add(point, pelvis));
                    if torso {
                        let lever = (point[1] - pivot[1]).abs().max(0.10);
                        let change = scale([pull[0], 0.0, pull[2]], l.stiffness / lever);
                        lean = limited(add(lean, change), control[1]);
                    }
                    let point = if torso {
                        lean_point(p[l.a], pivot, lean)
                    } else {
                        point
                    };
                    pelvis = limited(add(pelvis, l.pull(add(point, pelvis))), control[0]);
                }
                used = iter + 1;
                if len_sq(sub(prev, pelvis)) + len_sq(sub(angle, lean)) < 1e-8 {
                    break;
                }
            }
        }

        let torso_q = turn(UP, add(UP, lean));
        for j in 0..n {
            if spine != 0 && descend(j, spine, &bind) {
                p[j] = add(pivot, rot(torso_q, sub(p[j], pivot)));
                q[j] = qmul(torso_q, q[j]);
            }
            p[j] = add(p[j], pelvis);
        }
        let old = p.clone();
        let basis = q.clone();

        let mut targets = vec![[0.0; 4]; m];
        let mut residuals = vec![[0.0; 4]; m];
        let mut rotations = vec![IDENTITY; m];
        let mut grips = vec![[0.0; 4]; m];
        let mut thumb = vec![0.0f32; m];
        let mut owners: Vec<Option<String>> = vec![None; m];
        let mut worst = 0.0f32;
        let mut controlled = vec![false; n];

        for i in 0..m {
            let l = &limbs[i];
            if landing[i][3] >= 0.0 && !self.goals[i].manual && l.weight < 0.999 {
                let free = transfer(
                    l,
                    landing[i],
                    q[l.c],
                    &root,
                    actor_id,
                    ground_mask,
                    physics,
                    terrain,
                );
                self.goals[i].limit = free.fit(&mut p, &mut q, &bind);
                controlled[l.a] = true;
                controlled[l.b] = true;
                controlled[l.c] = true;
            }
        }

        for &i in &order[..total] {
            let l = &limbs[i];
            let goal = &mut self.goals[i];
            if !controlled[l.c] {
                goal.limit = l.fit(&mut p, &mut q, &bind);
            }
            goal.achieved = root.world_point(add(p[l.c], rot(q[l.c], l.tip)));
            goal.error = length(sub(goal.achieved, goal.endpoint));
            worst = worst.max(goal.error);
            if goal.amount >= 0.999 && goal.error > goal.tolerance {
                status |= 1;
                if goal.limit == 0 {
                    goal.limit = l.a as u32 + 1;
                }
            }
            targets[i] = row(l.target, goal.amount);
            rotations[i] = l.rotation;
            residuals[i] = [
                goal.error,
                goal.tolerance,
                goal.limit as f32,
                goal.priority as f32,
            ];
            grips[i] = scale(goal.fingers, goal.amount);
            thumb[i] = goal.thumb * goal.amount;
            owners[i] = goal.owner.clone();
            controlled[l.a] = true;
            controlled[l.b] = true;
            controlled[l.c] = true;
        }

        let digits = rig.digits_vec();
        if !digits.is_empty() && digits[0][0] >= 1.0 {
            let axes = rig.axis_vec();
            for drow in digits {
                if drow[0] < 1.0 {
                    break;
                }
                let j = drow[0] as usize - 1;
                let index = drow[1] as usize;
                let lane = drow[2] as usize;
                if j >= n || index >= m || lane > 4 || controlled[j] {
                    return Err(format!("Posture {actor_id}: invalid digit link"));
                }
                let amount = if lane == 4 {
                    thumb[index]
                } else {
                    grips[index][lane]
                };
                let axis = normalized(xyz(axes[j]), [1.0, 0.0, 0.0]);
                let radians = amount * drow[3].clamp(-3.14, 3.14);
                let twist = axis_angle_quat(axis, radians);
                q[j] = qmul(q[j], twist);
            }
        }

        for j in 1..n {
            if controlled[j] {
                continue;
            }
            let parent = bind[j][3] as usize;
            if parent == 0 {
                continue;
            }
            let k = parent - 1;
            if !controlled[k] {
                continue;
            }
            let change = qmul(q[k], qinv(basis[k]));
            p[j] = add(p[k], rot(change, sub(old[j], old[k])));
            q[j] = qmul(change, q[j]);
            controlled[j] = true;
        }

        self.secondary(rig, n, &bind, &limits, &mut p, &mut q, root, dt, gravity, teleport);

        self.pelvis = pelvis;
        self.lean = lean;
        self.tick = tick;
        self.root = root.translation.to_array();

        posture.pelvis = pelvis;
        posture.lean = lean;
        posture.active = active;
        posture.solved_tick = tick;
        posture.status = status;
        posture.used = used;
        posture.worst = worst;
        posture.targets = targets;
        posture.residuals = residuals;
        posture.achieved = (0..n).map(|i| row(p[i], bind[i][3])).collect();
        posture.orientation = q;
        posture.rotation = rotations;
        posture.grips = grips;
        posture.thumb = thumb;
        posture.owners = owners;
        Ok(())
    }
}

impl ControlRoom {
    pub fn reset(&mut self, actor_id: &str, postures: &BTreeMap<String, PostureComponent>) -> bool {
        if postures
            .get(actor_id)
            .and_then(|p| p.rig.as_deref())
            .is_some()
        {
            self.actors
                .insert(actor_id.to_owned(), BodyRuntime::default());
            true
        } else {
            false
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        tick: u32,
        dt: f32,
        gravity: V3,
        rigs: &BTreeMap<String, RigComponent>,
        postures: &mut BTreeMap<String, PostureComponent>,
        physics: &Physics,
        terrain: &Terrain,
        poses: &BTreeMap<String, Presentation>,
        adaptations: &mut BTreeMap<String, AdaptationComponent>,
        movers: &BTreeMap<String, MoverComponent>,
        details: &BTreeMap<String, MotionDetailsComponent>,
    ) -> Result<()> {
        self.actors.retain(|id, _| postures.contains_key(id));
        for (actor_id, posture) in postures.iter_mut() {
            let Some(rig_id) = posture.rig.as_deref() else {
                return Err(format!("Posture {actor_id}: missing rig reference"));
            };
            let Some(rig) = rigs.get(rig_id) else {
                return Err(format!("Posture {actor_id}: unknown Rig entity {rig_id}"));
            };
            let runtime = self.actors.entry(actor_id.clone()).or_default();
            runtime.solve(
                actor_id,
                posture,
                rig,
                tick,
                dt,
                gravity,
                physics,
                terrain,
                poses,
                adaptations,
                movers,
                details,
            )?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn handle_command(
        &mut self,
        method: &str,
        args: &Value,
        tick: u32,
        rigs: &BTreeMap<String, RigComponent>,
        postures: &BTreeMap<String, PostureComponent>,
        physics: &Physics,
        poses: &BTreeMap<String, Presentation>,
    ) -> Result<Value> {
        let actor_id = args.get("actor").and_then(Value::as_str).unwrap_or("");
        let constraint_id = args.get("id").and_then(Value::as_u64).unwrap_or(0) as u32;
        if !(1..=16_777_215).contains(&constraint_id) {
            return Err(format!(
                "character-animation.{method}: id must be in [1, 16777215]"
            ));
        }
        let Some(posture) = postures.get(actor_id) else {
            return Ok(json!({"accepted": false, "code": 1}));
        };
        let Some(rig_id) = posture.rig.as_deref() else {
            return Ok(json!({"accepted": false, "code": 1}));
        };
        let Some(rig) = rigs.get(rig_id) else {
            return Ok(json!({"accepted": false, "code": 1}));
        };
        let body = self.actors.entry(actor_id.to_owned()).or_default();
        let code = match method {
            "reach" => {
                let slot = args.get("slot").and_then(Value::as_u64).unwrap_or(0) as usize;
                if slot >= rig.count as usize || slot >= MAX {
                    2
                } else if body
                    .goals
                    .iter()
                    .enumerate()
                    .any(|(i, g)| i != slot && g.id == constraint_id)
                {
                    3
                } else {
                    let space = args.get("space").and_then(Value::as_u64).unwrap_or(0) as u32;
                    if space > 3 {
                        return Err("character-animation.reach: space must be in 0..=3".into());
                    }
                    let owner = args
                        .get("relativeTo")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(str::to_owned);
                    if space >= 2
                        && owner
                            .as_deref()
                            .and_then(|o| actor_pose(o, physics, poses))
                            .is_none()
                    {
                        4
                    } else {
                        if slot >= body.goals.len() {
                            body.goals.resize(slot + 1, Goal::default());
                        }
                        let g = &mut body.goals[slot];
                        if g.id != 0 && g.id != constraint_id && g.manual {
                            3
                        } else {
                            let point: V3 = match args.get("point") {
                                Some(v) => world::parse_json_value(v)
                                    .map_err(|e| format!("reach.point: {e}"))?,
                                None => [0.0; 3],
                            };
                            let orientation: V4 = match args.get("orientation") {
                                Some(v) => world::parse_json_value(v)
                                    .map_err(|e| format!("reach.orientation: {e}"))?,
                                None => IDENTITY,
                            };
                            let weight =
                                args.get("weight").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                            let priority = args
                                .get("priority")
                                .and_then(Value::as_u64)
                                .unwrap_or(40) as u32;
                            let tolerance = args
                                .get("tolerance")
                                .and_then(Value::as_f64)
                                .unwrap_or(0.01) as f32;
                            let fade_ticks = args
                                .get("fadeTicks")
                                .and_then(Value::as_u64)
                                .unwrap_or(6) as u32;
                            let release_ticks = args
                                .get("releaseTicks")
                                .and_then(Value::as_u64)
                                .unwrap_or(6) as u32;
                            if !point.iter().all(|x| x.is_finite() && x.abs() <= 100_000.0)
                                || !weight.is_finite()
                                || !(0.0..=1.0).contains(&weight)
                                || priority > 255
                                || !tolerance.is_finite()
                                || !(0.0001..=10.0).contains(&tolerance)
                                || fade_ticks > 600
                                || release_ticks > 600
                            {
                                return Err("character-animation.reach: parameter out of bounds".into());
                            }
                            let amount = g.amount;
                            let is_new = g.id != constraint_id;
                            if is_new {
                                *g = Goal::default();
                            }
                            g.amount = amount;
                            g.id = constraint_id;
                            g.space = space;
                            g.owner = owner;
                            g.manual = true;
                            g.tolerance = tolerance;
                            g.priority = priority;
                            g.point = point;
                            g.rotation = qnorm(orientation);
                            g.release = release_ticks;
                            if is_new || weight != g.desired {
                                g.fade(tick, fade_ticks, weight);
                            }
                            0
                        }
                    }
                }
            }
            "grip" => {
                if let Some(g) = body.goals.iter_mut().find(|g| g.id == constraint_id) {
                    let fingers: V4 = match args.get("fingers") {
                        Some(v) => world::parse_json_value(v)
                            .map_err(|e| format!("grip.fingers: {e}"))?,
                        None => [0.0; 4],
                    };
                    let thumb = args.get("thumb").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                    let name = args.get("name").and_then(Value::as_u64).unwrap_or(0) as u32;
                    if !fingers.iter().all(|x| x.is_finite() && (0.0..=1.0).contains(x))
                        || !thumb.is_finite()
                        || !(0.0..=1.0).contains(&thumb)
                    {
                        return Err("character-animation.grip: weights must be in [0, 1]".into());
                    }
                    g.grip = name;
                    g.fingers = fingers;
                    g.thumb = thumb;
                    0
                } else {
                    5
                }
            }
            "release" => {
                if let Some(g) = body.goals.iter_mut().find(|g| g.id == constraint_id) {
                    let fade_ticks = args
                        .get("fadeTicks")
                        .and_then(Value::as_u64)
                        .unwrap_or(6) as u32;
                    if fade_ticks > 600 {
                        return Err("character-animation.release: fadeTicks > 600".into());
                    }
                    g.fade(tick, fade_ticks, 0.0);
                    0
                } else {
                    5
                }
            }
            _ => return Err(format!("unknown body command {method}")),
        };
        Ok(json!({"accepted": code == 0, "code": code}))
    }

    pub fn query_constraint(&self, args: &Value) -> Value {
        let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
        let slot = args.get("slot").and_then(Value::as_u64).unwrap_or(0) as usize;
        let b = self.actors.get(actor);
        let g = b
            .and_then(|body| body.goals.get(slot))
            .cloned()
            .unwrap_or_default();
        json!({
            "found": g.id != 0,
            "id": g.id,
            "owner": g.owner,
            "space": g.space,
            "slot": slot as u32,
            "weight": g.amount,
            "priority": g.priority,
            "grip": g.grip,
            "local": g.point,
            "goal": g.endpoint,
            "achieved": g.achieved,
            "error": g.error,
            "limit": g.limit,
            "tolerance": g.tolerance,
            "converged": g.id != 0 && g.error <= g.tolerance,
            "tick": b.map_or(0, |s| s.tick),
        })
    }

    pub fn query_joint(
        args: &Value,
        rigs: &BTreeMap<String, RigComponent>,
        postures: &BTreeMap<String, PostureComponent>,
    ) -> Value {
        let actor = args.get("actor").and_then(Value::as_str).unwrap_or("");
        let idx = args.get("index").and_then(Value::as_u64).unwrap_or(0) as usize;
        let Some(posture) = postures.get(actor) else {
            return json!({
                "found": false,
                "base": [0.0, 0.0, 0.0],
                "solved": [0.0, 0.0, 0.0],
                "rotation": [0.0, 0.0, 0.0, 0.0],
                "tick": 0,
                "active": 0,
                "iterations": 0,
                "status": 0,
            });
        };
        let rig = posture.rig.as_deref().and_then(|r| rigs.get(r));
        let valid = rig.is_some_and(|r| idx < r.joints as usize);
        let base_p = if posture.manual_base {
            posture.base.get(idx).copied()
        } else {
            rig.and_then(|r| r.bind.get(idx).copied())
        }
        .map(xyz)
        .unwrap_or([0.0; 3]);
        let solved = posture
            .achieved
            .get(idx)
            .copied()
            .map(xyz)
            .unwrap_or([0.0; 3]);
        let rotation = posture.orientation.get(idx).copied().unwrap_or([0.0; 4]);
        json!({
            "found": valid,
            "base": base_p,
            "solved": solved,
            "rotation": rotation,
            "tick": posture.solved_tick,
            "active": posture.active,
            "iterations": posture.used,
            "status": posture.status,
        })
    }
}
