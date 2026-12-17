//! Pose constraints evaluated in fitted character coordinates. Each anchor is
//! acquired once in its owner frame. Body transforms come from post-physics.
use crate::{geometry::*, *};
const RIG: u32 = key("Rig");
const POSE: u32 = key("Posture");
const N: usize = 48;
const MAX: usize = 12;

#[derive(Default, Clone, Copy)]
#[repr(C)]
struct Goal {
    id: u32,
    space: u32,
    owner: u32,
    priority: u32,
    manual: u32,
    start: u32,
    span: u32,
    release: u32,
    grip: u32,
    amount: f32,
    desired: f32,
    initial: f32,
    tolerance: f32,
    point: V3,
    rotation: V4,
    fingers: V4,
    thumb: f32,
    endpoint: V3,
    achieved: V3,
    error: f32,
    limit: u32,
}
impl Goal {
    fn fade(&mut self, t: u32, n: u32, to: f32) {
        self.start = t;
        self.span = n;
        self.initial = self.amount;
        self.desired = to;
    }
    fn evaluate(&mut self, t: u32) {
        let u = if self.span == 0 {
            1.
        } else {
            smooth(t.saturating_sub(self.start) as f32 / self.span as f32)
        };
        self.amount = self.initial + u * (self.desired - self.initial);
        if self.desired == 0. && u == 1. {
            *self = Self::default();
        }
    }
}
#[derive(Default, Clone, Copy)]
#[repr(C)]
struct Body {
    id: u32,
    tick: u32,
    root: V3,
    goals: [Goal; MAX],
    velocity: [V3; 8],
    prev: [V3; 8],
    pelvis: V3,
    lean: V3,
}
#[repr(C)]
pub struct ControlRoom {
    actors: [Body; ACTORS],
}
fn get_field<T: psy::Words>(id: u32, k: &str) -> T {
    component(id, POSE, k)
}
fn put<T: psy::Words>(id: u32, k: &str, v: &T) {
    write(id, POSE, k, v)
}
fn reply(code: u32) {
    output("accepted", (code == 0) as u32);
    output("code", code)
}

impl ControlRoom {
    fn take(&mut self, id: u32) -> Option<&mut Body> {
        if id == 0 || get_field::<u32>(id, "rig") == 0 {
            return None;
        }
        let j = self
            .actors
            .iter()
            .position(|b| b.id == id)
            .or_else(|| self.actors.iter().position(|b| b.id == 0))?;
        self.actors[j].id = id;
        Some(&mut self.actors[j])
    }
    fn request(&mut self, k: u32) -> u32 {
        let id = param("actor");
        let constraint = param("id");
        let tick = psy::frame().tick;
        let Some(body) = self.take(id) else { return 1 };
        if k == key("reach") {
            let index = param::<u32>("slot") as usize;
            let count = component::<u32>(get_field(id, "rig"), RIG, "count");
            if index >= count as usize {
                return 2;
            }
            if body
                .goals
                .iter()
                .enumerate()
                .any(|(i, g)| i != index && g.id == constraint)
            {
                return 3;
            }
            let space = param("space");
            let owner: u32 = param("relativeTo");
            if space >= 2 && (owner == 0 || psy::pose(owner).is_none()) {
                return 4;
            }
            let g = &mut body.goals[index];
            if g.id != 0 && g.id != constraint && g.manual != 0 {
                return 3;
            }
            let amount = g.amount;
            let is_new = g.id != constraint;
            if is_new {
                *g = Goal::default()
            }
            g.amount = amount;
            g.id = constraint;
            g.space = space;
            g.owner = owner;
            g.manual = 1;
            g.tolerance = param("tolerance");
            g.priority = param("priority");
            g.point = param("point");
            g.rotation = param("orientation");
            g.release = param("releaseTicks");
            let weight = param("weight");
            if is_new || weight != g.desired {
                g.fade(tick, param("fadeTicks"), weight)
            }
            return 0;
        }
        let Some(g) = body
            .goals
            .iter_mut()
            .find(|g| g.id == constraint && constraint != 0)
        else {
            return 5;
        };
        if k == key("grip") {
            g.grip = param("name");
            g.fingers = param("fingers");
            g.thumb = param("thumb");
        } else {
            g.fade(tick, param("fadeTicks"), 0.)
        }
        0
    }
    pub fn reset(&mut self, id: u32) -> bool {
        if let Some(b) = self.take(id) {
            *b = Body {
                id,
                ..Default::default()
            };
            true
        } else {
            false
        }
    }
    pub fn command(&mut self, k: u32) -> bool {
        if k == key("reach") || k == key("release") || k == key("grip") {
            reply(self.request(k));
            return true;
        }
        if k == key("constraint") {
            let actor: u32 = param("actor");
            let slot: u32 = param("slot");
            let b = self.actors.iter().find(|b| b.id == actor && actor != 0);
            let g = b.map(|b| b.goals[slot as usize]).unwrap_or_default();
            output("found", (g.id != 0) as u32);
            output("id", g.id);
            output("owner", g.owner);
            output("space", g.space);
            output("slot", slot);
            output("weight", g.amount);
            output("priority", g.priority);
            output("grip", g.grip);
            output("local", g.point);
            output("goal", g.endpoint);
            output("achieved", g.achieved);
            output("error", g.error);
            output("limit", g.limit);
            output("tolerance", g.tolerance);
            output("converged", (g.id != 0 && g.error <= g.tolerance) as u32);
            output("tick", b.map_or(0, |s| s.tick));
            return true;
        }
        if k == key("joint") {
            let id = param("actor");
            let i = param::<u32>("index") as usize;
            let rig: u32 = get_field(id, "rig");
            let valid = id != 0 && rig != 0 && i < component::<u32>(rig, RIG, "joints") as usize;
            output("found", valid as u32);
            let base: [V4; N] = if get_field::<u32>(id, "manualBase") > 0 {
                get_field(id, "base")
            } else {
                component(rig, RIG, "bind")
            };
            output("base", xyz(base[i]));
            output("solved", xyz(get_field::<[V4; N]>(id, "achieved")[i]));
            output("rotation", get_field::<[V4; N]>(id, "orientation")[i]);
            output("tick", get_field::<u32>(id, "solvedTick"));
            output("active", get_field::<u32>(id, "active"));
            output("iterations", get_field::<u32>(id, "used"));
            output("status", get_field::<u32>(id, "status"));
            return true;
        }
        false
    }
    pub fn update(&mut self) -> i32 {
        let mut ids = [0; ACTORS + 1];
        let n = psy::members(POSE, 0, &mut ids);
        if n > ACTORS {
            return 11;
        }
        let frame = psy::frame();
        for b in &mut self.actors {
            if b.id != 0 && !ids[..n].contains(&b.id) {
                *b = Body::default()
            }
        }
        for &id in &ids[..n] {
            let Some(b) = self.take(id) else { return 12 };
            if !b.solve(frame) {
                return 13;
            }
        }
        0
    }
}

#[derive(Copy, Clone, Default)]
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
    fn set(&mut self, chain: V4, points: &[V3; N], limits: &[V4; N], n: usize) -> bool {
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
        self.min = d[0].max((self.x - self.y).abs() + 0.00001);
        self.max = if d[1] <= 0. {
            self.x + self.y
        } else {
            d[1].min(self.x + self.y)
        };
        self.cone = limits[a][2].clamp(-1., 1.);
        self.stiffness = saturate(limits[a][3]);
        self.max >= self.min
    }
    fn pull(&self, origin: V3) -> V3 {
        let ray = sub(self.target, origin);
        let dist = length(ray);
        let d = dist.clamp(self.min, self.max);
        if dist < 0.000001 {
            return scale(UP, -d);
        }
        scale(ray, (1. - d / dist) * self.weight)
    }
    fn fit(&self, p: &mut [V3; N], q: &mut [V4; N], bind: &[V4; N]) -> u32 {
        let (a, b, c) = (self.a, self.b, self.c);
        let first = sub(p[b], p[a]);
        let last = sub(p[c], p[b]);
        let desired = sub(lerp(p[c], self.target, self.weight), p[a]);
        let dist = length(desired);
        let d = dist.clamp(self.min, self.max);
        let axis = normalized(sub(xyz(bind[c]), xyz(bind[a])), normalized(first, UP));
        let wanted = normalized(desired, axis);
        let dir = limit_cone(axis, wanted, self.cone);
        let h = (self.x * self.x - self.y * self.y + d * d) / (2. * d);
        let radius = root(self.x * self.x - h * h);
        let projected = |v| sub(v, scale(dir, dot(dir, v)));
        let fold = normalized(projected(first), orthogonal(dir));
        let guide = normalized(projected(self.pole), fold);
        let side = normalized(lerp(fold, guide, self.weight), guide);
        let u = add(scale(dir, h), scale(side, radius));
        p[b] = add(p[a], u);
        p[c] = add(p[a], scale(dir, d));
        q[a] = qmul(turn(first, u), q[a]);
        q[b] = qmul(turn(last, sub(p[c], p[b])), q[b]);
        q[c] = qmix(q[c], self.rotation, self.weight);
        if dot(wanted, axis) < self.cone - 0.0001 {
            a as u32 + 1
        } else if (d - dist).abs() > 0.0001 {
            b as u32 + 1
        } else {
            0
        }
    }
}

impl Goal {
    fn acquire(
        &mut self,
        id: u32,
        index: usize,
        mask: u32,
        p: V3,
        q: V4,
        root: &psy::Pose,
        tick: u32,
    ) {
        let contact = world(root, p);
        let Some(h) = surface(id, mask, contact) else {
            return;
        };
        let contact_q = qmul(root.rotation, q);
        let aligned = qmul(turn(rot(contact_q, UP), h.normal), contact_q);
        let owner = if h.id == psy::GROUND { 0 } else { h.id };
        let pose = if owner == 0 {
            identity()
        } else {
            psy::pose(owner).unwrap_or_else(identity)
        };
        self.id = 16777000 + index as u32;
        self.owner = owner;
        self.space = if owner == 0 { 0 } else { 2 };
        self.priority = 255;
        self.tolerance = 0.01;
        self.release = 4;
        self.point = local(&pose, h.point);
        self.rotation = qmul(qinv(pose.rotation), aligned);
        self.fade(tick, 3, 1.);
    }
    fn resolve(
        &mut self,
        root: &psy::Pose,
        socket: V4,
        orientation: V4,
        tip: V3,
        l: &mut Limb,
    ) -> bool {
        let mut owner = match self.space {
            0 => identity(),
            1 => *root,
            _ => {
                if let Some(p) = psy::pose(self.owner) {
                    p
                } else {
                    return false;
                }
            }
        };
        if self.space == 3 {
            if socket[3] <= 0. {
                return false;
            }
            owner.translation = world(&owner, xyz(socket));
            owner.rotation = qmul(owner.rotation, orientation);
        }
        self.endpoint = world(&owner, self.point);
        l.rotation = qmul(qinv(root.rotation), qmul(owner.rotation, self.rotation));
        l.tip = tip;
        l.weight = self.amount;
        l.target = sub(local(root, self.endpoint), rot(l.rotation, l.tip));
        true
    }
}

fn surface(id: u32, mask: u32, contact: V3) -> Option<psy::Hit> {
    let ray = psy::Query {
        kind: psy::RAY,
        position: add(contact, [0., 0.48, 0.]),
        displacement: [0., -1.08, 0.],
        layer: u32::MAX,
        mask,
        ignore: id,
        rotation: IDENTITY,
        flags: psy::QUERY_TERRAIN,
        ..Default::default()
    };
    let mut hits = [psy::Hit::default(); 1];
    if psy::cast(&ray, &mut hits) == 0 {
        return None;
    }
    Some(hits[0])
}

// A pelvis adjustment is meant to preserve a planted contact. It should
// not also drag an airborne foot through the floor. Keep the adapted
// trajectory in actor space and align a landing sole near the surface.
// No owner, weights, support bit or manual constraints are changed here.
fn transfer(
    limb: &Limb,
    incoming: V4,
    orientation: V4,
    root: &psy::Pose,
    id: u32,
    mask: u32,
) -> Limb {
    let mut free = *limb;
    let w = limb.weight;
    free.weight = 1.;
    free.target = lerp(xyz(incoming), limb.target, w);
    free.rotation = if w > 0. {
        qmix(orientation, limb.rotation, w)
    } else {
        orientation
    };
    let foot = add(free.target, rot(free.rotation, limb.tip));
    let center = world(root, foot);
    if let Some(h) = surface(id, mask, center) {
        let up = rot(qinv(root.rotation), h.normal);
        let clearance = dot(sub(center, h.point), h.normal);
        let altitude = saturate(clearance / 0.028);
        let flat = 1. - altitude * altitude * (3. - 2. * altitude);
        let aligned = qmul(turn(rot(free.rotation, UP), up), free.rotation);
        free.rotation = qmix(free.rotation, aligned, flat);
        let cosine = dot(rot(free.rotation, UP), up).clamp(-1., 1.);
        let rim = incoming[3] * crate::math::root(1. - cosine * cosine);
        let lift = (rim - clearance).max(0.);
        free.target = sub(add(foot, scale(up, lift)), rot(free.rotation, limb.tip));
    }
    free
}

fn descend(i: usize, spine: usize, bind: &[V4; N]) -> bool {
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
impl Body {
    fn solve(&mut self, f: psy::Frame) -> bool {
        let id = self.id;
        let rig = get_field(id, "rig");
        let n = component::<u32>(rig, RIG, "joints") as usize;
        let m = component::<u32>(rig, RIG, "count") as usize;
        let spine = component::<u32>(rig, RIG, "spine") as usize;
        if n == 0 || n > N || m > MAX || spine >= n {
            return false;
        }
        let bind: [V4; N] = component(rig, RIG, "bind");
        let limits: [V4; N] = component(rig, RIG, "limits");
        let frame: [V4; N] = component(rig, RIG, "frame");
        let control: V4 = component(rig, RIG, "control");
        let chains: [V4; MAX] = component(rig, RIG, "chains");
        let poles: [V4; MAX] = component(rig, RIG, "poles");
        let tips: [V4; MAX] = component(rig, RIG, "tips");
        let mask: u32 = get_field(id, "plantMask");
        let terrain = get_field(id, "groundMask");
        let manual = get_field::<u32>(id, "manualBase") > 0;
        let mut p = if manual {
            get_field::<[V4; N]>(id, "base")
        } else {
            bind
        }
        .map(xyz);
        let mut q = if manual {
            get_field::<[V4; N]>(id, "basis")
        } else {
            frame
        };
        let socket: [V4; MAX] = get_field(id, "socket");
        let orientations: [V4; MAX] = get_field(id, "socketRotation");
        let offsets: [V4; MAX] = get_field(id, "offsets");
        let root = psy::pose(id).unwrap_or_else(identity);
        let teleport = self.tick == 0
            || self.tick.saturating_add(1) != f.tick
            || length(sub(root.translation, self.root)) > control[3].max(0.1)
            || get_field::<u32>(id, "reset") != 0;
        let mut status = 0u32;
        let mut active = 0u32;
        let mut limbs = [Limb::default(); MAX];
        let mut order = [0usize; MAX];
        let mut total = 0;
        let mut occupied = 0u64;
        for j in 0..n {
            if !(0.0..=j as f32).contains(&bind[j][3]) {
                return false;
            }
            q[j] = normalized(q[j], IDENTITY);
        }
        for i in 0..m {
            let l = &mut limbs[i];
            if !l.set(chains[i], &p, &limits, n) {
                return false;
            }
            if bind[l.b][3] as usize != l.a + 1 || bind[l.c][3] as usize != l.b + 1 {
                return false;
            }
            let used = (1 << l.a) | (1 << l.b) | (1 << l.c);
            if used & occupied != 0 {
                return false;
            }
            occupied |= used;
            l.pole = xyz(poles[i]);
        }
        let mut landing = [[0., 0., 0., -1.]; MAX];
        let mask = adapt(
            id,
            &bind,
            &limbs[..m],
            &mut p,
            &mut q,
            mask,
            f.tick,
            &mut landing,
        );
        for i in 0..m {
            let goal = &mut self.goals[i];
            let l = &mut limbs[i];
            let tip = add(xyz(tips[i]), xyz(offsets[i]));
            l.tip = tip;
            if goal.manual == 0 && l.kind == 1 {
                let want = mask & (1 << i) != 0;
                if teleport {
                    *goal = Goal::default()
                }
                if want && goal.id == 0 {
                    let sole = add(p[l.c], rot(q[l.c], tip));
                    goal.acquire(id, i, terrain, sole, q[l.c], &root, f.tick);
                } else if want && goal.desired == 0. {
                    goal.fade(f.tick, 3, 1.)
                } else if !want && goal.desired > 0. {
                    goal.fade(f.tick, goal.release, 0.)
                }
                if want && goal.id == 0 {
                    status |= 2
                }
            }
            goal.evaluate(f.tick);
            if goal.id == 0 || goal.amount <= 0. {
                continue;
            }
            l.pole = xyz(poles[i]);
            if !goal.resolve(&root, socket[i], orientations[i], tip, l) {
                status |= 4;
                *goal = Goal::default();
                continue;
            }
            active |= 1 << i;
            let priority = goal.priority;
            let mut k = total;
            while k > 0 && self.goals[order[k - 1]].priority >= priority {
                order[k] = order[k - 1];
                k -= 1
            }
            order[k] = i;
            total += 1;
        }
        let attention = normalized(get_field(id, "attention"), FORWARD);
        let accel: V3 = get_field(id, "acceleration");
        let baseline = limited(
            [0.09 * attention[0] + 0.025 * accel[0], 0., 0.025 * accel[2]],
            control[1],
        );
        let ease = if teleport { 1. } else { saturate(control[2]) };
        let pivot = p[spine];
        let mut pelvis = scale(self.pelvis, 1. - ease);
        let mut lean = lerp(self.lean, baseline, ease);
        let iterations = get_field::<u32>(id, "iterations");
        let mut used = 0;
        if total > 0 {
            for turn in 0..iterations {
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
                        let length = (point[1] - pivot[1]).abs().max(0.10);
                        let change = scale([pull[0], 0., pull[2]], l.stiffness / length);
                        lean = limited(add(lean, change), control[1]);
                    }
                    let point = if torso {
                        lean_point(p[l.a], pivot, lean)
                    } else {
                        point
                    };
                    pelvis = limited(add(pelvis, l.pull(add(point, pelvis))), control[0]);
                }
                used = turn + 1;
                if len_sq(sub(prev, pelvis)) + len_sq(sub(angle, lean)) < 0.00000001 {
                    break;
                }
            }
        }
        let mut old = p;
        let mut basis = q;
        let torso = turn(UP, add(UP, lean));
        for j in 0..n {
            if spine != 0 && descend(j, spine, &bind) {
                p[j] = add(pivot, rot(torso, sub(p[j], pivot)));
                q[j] = qmul(torso, q[j]);
            }
            p[j] = add(p[j], pelvis);
        }
        old[..n].copy_from_slice(&p[..n]);
        basis[..n].copy_from_slice(&q[..n]);
        let mut targets = [[0.; 4]; MAX];
        let mut residuals = targets;
        let mut rotations = [IDENTITY; MAX];
        let mut grips = targets;
        let mut thumb = [0.; MAX];
        let mut owners = [0; MAX];
        let mut worst = 0f32;
        let mut controlled = 0u64;
        for i in 0..m {
            let l = &limbs[i];
            if landing[i][3] >= 0. && self.goals[i].manual == 0 && l.weight < 0.999 {
                let free = transfer(l, landing[i], q[l.c], &root, id, terrain);
                self.goals[i].limit = free.fit(&mut p, &mut q, &bind);
                controlled |= (1 << l.a) | (1 << l.b) | (1 << l.c);
            }
        }
        for &i in &order[..total] {
            let l = &limbs[i];
            let goal = &mut self.goals[i];
            if controlled & (1 << l.c) == 0 {
                goal.limit = l.fit(&mut p, &mut q, &bind);
            }
            goal.achieved = world(&root, add(p[l.c], rot(q[l.c], l.tip)));
            goal.error = length(sub(goal.achieved, goal.endpoint));
            worst = worst.max(goal.error);
            if goal.amount >= 0.999 && goal.error > goal.tolerance {
                status |= 1;
                if goal.limit == 0 {
                    goal.limit = l.a as u32 + 1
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
            owners[i] = goal.owner;
            controlled |= (1 << l.a) | (1 << l.b) | (1 << l.c);
        }
        let digits: [V4; 16] = component(rig, RIG, "digits");
        if digits[0][0] >= 1. {
            let axes: [V4; N] = component(rig, RIG, "axis");
            for row in digits {
                if row[0] < 1. {
                    break;
                }
                let j = row[0] as usize - 1;
                let index = row[1] as usize;
                let lane = row[2] as usize;
                if j >= n || index >= m || lane > 4 || controlled & (1 << j) != 0 {
                    return false;
                }
                let amount = if lane == 4 {
                    thumb[index]
                } else {
                    grips[index][lane]
                };
                let axis = normalized(xyz(axes[j]), [1., 0., 0.]);
                let phase = amount * row[3].clamp(-3.14, 3.14) / 12.56637 + 1.;
                let twist = crate::geometry::row(scale(axis, wave(phase)), wave(phase + 0.25));
                q[j] = qmul(q[j], normalized(twist, IDENTITY));
            }
        }
        for j in 1..n {
            if controlled & (1 << j) != 0 {
                continue;
            }
            let parent = bind[j][3] as usize;
            if parent == 0 {
                continue;
            }
            let k = parent - 1;
            if controlled & (1 << k) == 0 {
                continue;
            }
            let change = qmul(q[k], qinv(basis[k]));
            p[j] = add(p[k], rot(change, sub(old[j], old[k])));
            q[j] = qmul(change, q[j]);
            controlled |= 1 << j;
        }
        self.secondary(rig, n, &bind, &limits, &mut p, &mut q, root, f, teleport);
        self.pelvis = pelvis;
        self.lean = lean;
        self.tick = f.tick;
        self.root = root.translation;
        put(id, "pelvis", &pelvis);
        put(id, "lean", &lean);
        put(id, "active", &active);
        put(id, "solvedTick", &f.tick);
        put(id, "status", &status);
        put(id, "used", &used);
        put(id, "worst", &worst);
        put(id, "targets", &targets);
        put(id, "residuals", &residuals);
        put(
            id,
            "achieved",
            &core::array::from_fn::<_, N, _>(|i| row(p[i], bind[i][3])),
        );
        put(id, "orientation", &q);
        put(id, "rotation", &rotations);
        put(id, "grips", &grips);
        put(id, "thumb", &thumb);
        put(id, "owners", &owners);
        true
    }

    fn secondary(
        &mut self,
        rig: u32,
        n: usize,
        bind: &[V4; N],
        limits: &[V4; N],
        p: &mut [V3; N],
        q: &mut [V4; N],
        root: psy::Pose,
        f: psy::Frame,
        reset: bool,
    ) {
        let springs: [V4; 8] = component(rig, RIG, "springs");
        if springs[0][0] < 1. {
            return;
        }
        let colliders: [V4; 8] = component(rig, RIG, "colliders");
        let source = *p;
        let dt = f.dt.max(0.001);
        for (i, s) in springs.iter().enumerate() {
            if s[0] < 1. || s[0] > n as f32 {
                continue;
            }
            let j = s[0] as usize - 1;
            let parent = bind[j][3] as usize;
            if parent == 0 {
                continue;
            }
            let a = parent - 1;
            let target = world(&root, source[j]);
            if reset {
                self.prev[i] = target;
                self.velocity[i] = [0.; 3];
                continue;
            }
            let e = sub(target, self.prev[i]);
            let accel = add(
                scale(e, s[1].clamp(0., 1600.)),
                scale(f.gravity, s[3].clamp(-2., 2.)),
            );
            let v = scale(
                add(self.velocity[i], scale(accel, dt)),
                1. / (1. + dt * s[2].clamp(0., 100.)),
            );
            let mut next = local(&root, add(self.prev[i], scale(v, dt)));
            let goal = sub(source[j], source[a]);
            let length = length(goal);
            let axis = normalized(goal, UP);
            let cosine = limits[j][2].clamp(-1., 1.);
            for _ in 0..3 {
                for c in &colliders {
                    if c[0] < 1. || c[0] > n as f32 {
                        break;
                    }
                    let center = p[c[0] as usize - 1];
                    let delta = sub(next, center);
                    if len_sq(delta) < c[1] * c[1] {
                        next = add(center, scale(normalized(delta, axis), c[1]))
                    }
                }
                let dir = limit_cone(axis, normalized(sub(next, p[a]), axis), cosine);
                next = add(p[a], scale(dir, length));
            }
            let next_world = world(&root, next);
            self.velocity[i] = limited(scale(sub(next_world, self.prev[i]), 1. / dt), 15.);
            self.prev[i] = next_world;
            p[j] = next;
            q[a] = qmul(turn(goal, sub(p[j], p[a])), q[a]);
        }
    }
}

const ADAPT: u32 = key("Adaptation");
// Reuse the same analytic limb solver for inertial landmark offsets, stride,
// bounded lower-body yaw and ground alignment. World locks are solved last.
fn adapt(
    id: u32,
    bind: &[V4; N],
    limbs: &[Limb],
    p: &mut [V3; N],
    q: &mut [V4; N],
    mask: u32,
    tick: u32,
    landing: &mut [V4; MAX],
) -> u32 {
    let mut owned = 0u32;
    if !get(id, ADAPT, key("owned"), &mut owned) || owned == 0 {
        return mask;
    }
    let state: [[f32; 4]; 6] = component(id, key("Mover"), "state");
    if state[0][0] < 1. {
        return mask;
    }
    let inputs: [[f32; 4]; 6] = component(id, key("Mover"), "input");
    let pose: [V4; 8] = component(id, key("MotionDetails"), "pose");
    let corrections: [V4; 2] = component(id, key("MotionDetails"), "correction");
    let features: [u32; MAX] = component(id, ADAPT, "landmarks");
    let shift: [V4; MAX] = component(id, ADAPT, "shift");
    let limits: V4 = component(id, ADAPT, "limits");
    let mix: f32 = component(id, ADAPT, "mix");
    let mut targets = [[0.; 4]; MAX];
    let mut stance = mask;
    let acquisition = component::<u32>(id, ADAPT, "applyContacts") != 0;
    let [stride, heading, grade, rate] = corrections[1];
    let length = stride.clamp(1. - limits[0], 1. + limits[0]);
    let yaw = heading.clamp(-limits[1], limits[1]);
    let slope = grade.min(limits[2]);
    let mut clipped = 0u32;
    let applied = [length, yaw, slope, rate];
    for j in 0..4 {
        if (applied[j] - corrections[0][j]).abs() > 0.0001 {
            clipped |= 1 << j
        }
    }
    let heading_q = normalized(
        [
            0.,
            yaw * 0.5 * (1. - yaw * yaw / 24.),
            0.,
            1. - yaw * yaw / 8.,
        ],
        IDENTITY,
    );
    let gradient = limited([inputs[5][0], 0., inputs[5][1]], slope);
    let normal = normalized(sub(UP, gradient), UP);
    let tilt = qmul(turn(UP, normal), heading_q);
    for (i, limb) in limbs.iter().enumerate() {
        let point = features[i] as usize;
        if point == 0 || owned & (1 << i) == 0 {
            continue;
        }
        let mut goal = *limb;
        let ankle = goal.c;
        let mut target = add(xyz(pose[point - 1]), xyz(shift[i]));
        goal.rotation = q[ankle];
        if goal.kind == 1 {
            let center = xyz(bind[ankle]);
            let movement = sub(target, center);
            let mut adapted = rot(
                heading_q,
                [movement[0] * length, movement[1], movement[2] * length],
            );
            adapted[1] += dot(adapted, gradient).clamp(-limits[3], limits[3]);
            target = add(center, adapted);
            goal.rotation = qmul(tilt, goal.rotation);
            if acquisition {
                stance &= !(1 << i);
                if state[1][0] as u32 & (1 << (point - 1)) != 0 {
                    stance |= 1 << i
                }
            }
        }
        goal.target = target;
        goal.weight = mix;
        let mut status = 0.;
        if mix > 0. {
            status = goal.fit(p, q, bind) as f32
        }
        targets[i] = row(p[ankle], status);
        if goal.kind == 1 && acquisition && mix > 0. {
            landing[i] = row(p[ankle], shift[i][3].clamp(0., 2.));
        }
    }
    write(id, ADAPT, "corrected", &targets);
    write(id, ADAPT, "requested", &corrections[0]);
    write(id, ADAPT, "applied", &applied);
    write(id, ADAPT, "plantMask", &stance);
    write(id, ADAPT, "clipped", &clipped);
    write(id, ADAPT, "sourceTick", &tick);
    stance
}
