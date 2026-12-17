//! Articulated profile evaluation for fixed ticks and presentation.
use super::*;
use crate::visual::ensemble;
use crate::{Pos, Role, State};
pub mod contacts;
pub type Pose = [Mat4; JOINTS];
pub const REST: Pose = [Mat4::IDENTITY; JOINTS];
#[derive(Clone, Copy)]
pub struct Clip {
    pub name: &'static str,
    // root speed, angular velocity and predicted displacement over the search interval
    features: Vec3,
    stride: f32,
    rise: f32,
    lean: f32,
}
pub const CLIPS: [Clip; 8] = [
    Clip {
        name: "rest",
        features: Vec3::ZERO,
        stride: 1.6,
        rise: 0.0,
        lean: 0.0,
    },
    Clip {
        name: "start",
        features: Vec3::new(1.2, 0., 0.65),
        stride: 1.45,
        rise: 0.08,
        lean: 0.07,
    },
    Clip {
        name: "stride",
        features: Vec3::new(3., 0., 1.),
        stride: 1.7,
        rise: 0.139,
        lean: 0.12,
    },
    Clip {
        name: "run",
        features: Vec3::new(4.2, 0., 1.42),
        stride: 1.95,
        rise: 0.193,
        lean: 0.17,
    },
    Clip {
        name: "veer-left",
        features: Vec3::new(2.3, 2.2, 0.91),
        stride: 1.6,
        rise: 0.134,
        lean: 0.09,
    },
    Clip {
        name: "veer-right",
        features: Vec3::new(2.3, -2.2, 0.91),
        stride: 1.6,
        rise: 0.134,
        lean: 0.09,
    },
    Clip {
        name: "trot",
        features: Vec3::new(3.4, 0., 1.24),
        stride: 2.44,
        rise: 0.202,
        lean: 0.054,
    },
    Clip {
        name: "canter",
        features: Vec3::new(5.8, 0., 2.06),
        stride: 3.18,
        rise: 0.28,
        lean: 0.162,
    },
];
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Motion {
    pub speed: f32,
    pub heading: f32,
    pub cycle: f32,
    pub guard: f32,
    pub clip: usize,
    pub last: u32,
    pub frame_dist: f32,
    pub signature: u32,
}
impl Default for Motion {
    fn default() -> Self {
        Self {
            speed: 0.,
            heading: 0.,
            cycle: 0.,
            guard: 0.,
            clip: 0,
            last: 0,
            frame_dist: 0.,
            signature: u32::MAX,
        }
    }
}
pub fn wrap(x: f32) -> f32 {
    (x + PI).rem_euclid(TAU) - PI
}
pub fn facing(v: Pos) -> f32 {
    Vec2::new(v.1 as f32, v.0 as f32).to_angle()
}
impl Motion {
    pub fn sample(&mut self, i: usize, state: &State, reset: bool, phase: f32) {
        let u = &state.units[i];
        let g = &state.groups[u.group];
        self.track(
            state,
            reset,
            phase,
            u.dir,
            u.walked,
            (u.p - u.prev).len(),
            g.role == Role::Cavalry,
            g.in_contact,
            (!g.path.is_empty()).then_some(g.speed()),
        );
    }
    #[allow(clippy::too_many_arguments)]
    pub fn track(
        &mut self,
        state: &State,
        reset: bool,
        phase: f32,
        dir: Pos,
        walked: u32,
        moved: i32,
        horse: bool,
        contact: bool,
        planned: Option<i32>,
    ) {
        let heading = facing(dir);
        let gap = state.tick.saturating_sub(self.last);
        let cut = reset || gap > 15 || self.signature != state.seed || state.tick < self.last;
        if !cut && self.last == state.tick {
            return;
        }
        let dist = walked as f32 * 0.01;
        let speed = if cut {
            moved as f32 * 0.6
        } else {
            (dist - self.frame_dist) * 60. / gap.max(1) as f32
        };
        let rate = if cut {
            0.
        } else {
            (wrap(heading - self.heading) * 60. / gap.max(1) as f32).clamp(-2.2, 2.2)
        };
        self.speed = if cut {
            speed
        } else {
            self.speed + (speed - self.speed) * (0.29 * gap as f32).min(0.78)
        };
        let trajectory = planned.map_or(self.speed * 0.29, |v| v as f32 * 0.6 * 0.34);
        let feature = vec3(self.speed, rate, trajectory);
        let mut best = f32::INFINITY;
        let mut candidate = 0;
        for (k, clip) in CLIPS.iter().enumerate() {
            if (!horse && k >= 6) || (horse && (2..=5).contains(&k)) {
                continue;
            }
            let cost =
                (clip.features - feature).length_squared() + if k == self.clip { 0. } else { 0.51 };
            if cost < best {
                best = cost;
                candidate = k
            }
        }
        self.clip = candidate;
        let stride = if horse {
            CLIPS[candidate].stride
        } else {
            1.55 + 0.99 * gait(self.speed)
        };
        let target = if contact { 1.0 } else { 0.0 };
        self.guard = if cut {
            target
        } else {
            self.guard + (target - self.guard) * (0.143 * gap as f32).min(1.)
        };
        self.cycle = if cut {
            (dist / stride + phase).fract()
        } else {
            (self.cycle + (dist - self.frame_dist) / stride).fract()
        };
        self.frame_dist = dist;
        self.heading = heading;
        self.last = state.tick;
        self.signature = state.seed;
    }
}

/// Two-link bend constrained in a pole plane, with final alignment solved in world space.
fn bend(from: Vec3, to: Vec3, pole: Vec3, a: f32, b: f32) -> Vec3 {
    let v = to - from;
    let l = v.length().max(0.0001);
    let axis = v / l;
    let mid = (a * a - b * b + l * l) / (2. * l);
    let flex = (a * a - mid * mid).max(0.).sqrt();
    from + axis * mid + (pole - axis * axis.dot(pole)).normalize_or_zero() * flex
}
fn segment(a: Vec3, b: Vec3, yaw: f32) -> Mat4 {
    let rot = Quat::from_rotation_arc(Vec3::NEG_Y, (b - a).normalize_or(Vec3::NEG_Y))
        * Quat::from_rotation_y(yaw);
    Mat4::from_rotation_translation(rot, a)
}
fn toe(cycle: f32, phase: f32, stride: f32, rise: f32) -> (f32, f32) {
    let x = (cycle + phase).rem_euclid(1.);
    if x < 0.43 {
        ((0.215 - x) * stride, 0.)
    } else {
        let u = (x - 0.43) / 0.57;
        (
            (landscape::smooth(0., 1., u) - 0.5) * 0.43 * stride,
            Vec2::splat(sin(u * PI).max(0.)).powf(1.3).x * rise,
        )
    }
}
pub fn rx(a: f32) -> Mat4 {
    Mat4::from_rotation_x(a)
}
pub fn rz(a: f32) -> Mat4 {
    Mat4::from_rotation_z(a)
}
pub fn horsemotion(
    terrain: &world::Terrain,
    base: Vec3,
    m: &Motion,
    time: f32,
    phase: f32,
) -> Pose {
    let mut a = REST;
    let moving = (m.speed * 0.5).min(1.);
    let clip = CLIPS[m.clip];
    let walk = m.cycle * TAU;
    let breathe = sin(time * 2.54 + phase * TAU);
    let sway = sin(walk * 2.) * moving;
    let h = MOUNT + 0.023 * breathe + 0.062 * sway;
    let root = Mat4::from_translation(base) * rot(m.heading);
    a[0] = root * tr(0., h, 0.) * rx(0.034 * sway);
    a[1] = a[0]
        * tr(0., 0.16, 0.435)
        * rx(-0.021 + 0.064 * breathe + 0.088 * sway)
        * rot(0.052 * breathe);
    a[2] = a[1] * tr(0., 0.718, 0.331) * rx(-0.067 * breathe + 0.055 * sway);
    a[3] = a[0]
        * tr(0., 0.194, -1.04)
        * rx(0.23 + 0.27 * moving)
        * rz(0.166 * sin(time * 3.43 + phase * TAU));
    for i in 0..4 {
        let s = if i % 2 == 0 { -1. } else { 1. };
        let front = i < 2;
        let z = if front { 0.508 } else { -0.697 };
        let pivot = a[0].transform_point3(vec3(s * 0.215, -0.172, z));
        let offset = if m.clip == 7 {
            [0.12, 0.34, 0.69, 0.84][i]
        } else {
            [0., 0.5, 0.5, 0.][i]
        };
        let (advance, lift) = toe(m.cycle, offset, clip.stride, clip.rise);
        let mut end = root.transform_point3(vec3(s * 0.213, 0., z + advance * moving + 0.037 * s));
        end.y = terrain.height(end.x, end.z) + 0.109 + lift * moving;
        let pole = root.transform_vector3(Vec3::Z * if front { 1. } else { -1. });
        let knee = bend(
            pivot,
            end,
            pole,
            0.474 + 0.047 * moving,
            0.466 + 0.04 * moving,
        );
        a[4 + i] = segment(pivot, knee, m.heading);
        a[8 + i] = segment(knee, end, m.heading);
        a[12 + i] = Mat4::from_translation(end) * rot(m.heading) * rx(lift * 0.39)
    }
    a
}
pub fn bodymotion(
    terrain: &world::Terrain,
    base: Vec3,
    m: &Motion,
    time: f32,
    phase: f32,
    gesture: f32,
    steed: Option<&Pose>,
) -> Pose {
    let ride = steed.is_some();
    let mut a = REST;
    let speed = (m.speed * 0.56).clamp(0., 1.);
    let walk = m.cycle * TAU;
    let swing = sin(walk) * speed;
    let breathe = sin(phase * TAU + time * 2.79);
    let clip = CLIPS[m.clip];
    let body = Mat4::from_translation(base) * rot(m.heading);
    a[0] = if let Some(horse) = steed {
        horse[0] * Mat4::from_translation(SADDLE)
    } else {
        body * tr(
            0.038 * swing,
            HIP - 0.039 + 0.034 * sin(2. * walk) * speed,
            0.,
        ) * rot(-0.126 * swing)
    };
    a[1] = a[0]
        * tr(0., 0.01 * breathe, 0.)
        * rot(if ride { 0.027 * breathe } else { 0.254 * swing } - 0.37 * gesture)
        * rx(clip.lean + 0.025 * breathe);
    a[2] = a[1]
        * tr(0., 0.588, 0.031)
        * rot(0.116 * sin(phase * TAU + time * 0.83) - 0.081 * swing)
        * rx(-0.04 + 0.052 * breathe - clip.lean * 0.6);
    for i in 0..2 {
        let side = i as f32 * 2. - 1.;
        let shoulder = a[1] * tr(0.271 * side, 0.433, 0.);
        let lift = if i == 0 {
            0.978 * gesture + 0.336 + 0.428 * swing
        } else {
            0.47 - 0.23 * swing
        };
        a[3 + i] = shoulder * rz(side * 0.242) * rx(-lift);
        a[5 + i] = a[3 + i] * tr(0., -0.284, 0.) * rx(if i == 0 { -0.637 } else { -0.93 });
        let wrist = a[5 + i].transform_point3(Vec3::NEG_Y * 0.281);
        let held = Mat4::from_translation(wrist) * rot(m.heading);
        if i == 1 {
            a[13] = held
                * tr(if ride { 0.172 } else { 0.025 }, 0.057, 0.061)
                * rot(if ride { 1.19 } else { 0.45 - 0.194 * swing })
                * rx(-0.118)
        } else {
            a[14] = held * rz(0.076 + 0.086 * breathe) * rx(0.074 + 0.88 * gesture)
        }
        let hip = a[0].transform_point3(vec3(side * if ride { 0.211 } else { 0.139 }, 0.0, 0.));
        let (advance, lift) = toe(m.cycle, 0.5 * i as f32, clip.stride, clip.rise);
        let target = if ride {
            a[0].transform_point3(vec3(side * 0.413, -0.582, 0.103))
        } else {
            let mut p =
                body.transform_point3(vec3(side * 0.147, 0., advance * speed + side * 0.04));
            p.y = terrain.height(p.x, p.z) + 0.109 + lift * speed;
            p
        };
        let pole =
            body.transform_vector3(vec3(if ride { side * 0.675 } else { side * 0.085 }, 0., 1.));
        let knee = bend(hip, target, pole, LEG, LEG);
        a[7 + i] = segment(hip, knee, m.heading);
        a[9 + i] = segment(knee, target, m.heading);
        a[11 + i] = Mat4::from_translation(target)
            * rot(m.heading + side * if ride { 0.442 } else { 0.074 })
            * rx(if ride { 0.114 } else { lift * 0.73 })
    }
    a[15] = a[1] * tr(0., 0.521, -0.231) * rx(0.097);
    a
}
fn posed_link(rig: &ensemble::Animation, i: usize, root: Mat4, start: Vec3, end: Vec3) -> Mat4 {
    let from = rig.rest(i);
    let axis = (rig.rest(i + 1) - from).normalize_or(Vec3::NEG_Y);
    let dir = (end - start).normalize_or(Vec3::NEG_Y);
    let delta =
        Quat::from_rotation_arc(root.transform_vector3(axis).normalize_or(Vec3::NEG_Y), dir);
    Mat4::from_translation(start) * Mat4::from_quat(delta) * root * Mat4::from_translation(-from)
}
fn pivot(pos: Vec3, rotation: Mat4) -> Mat4 {
    Mat4::from_translation(pos) * rotation * Mat4::from_translation(-pos)
}
fn gait(speed: f32) -> f32 {
    landscape::smooth(1.78, 2.9, speed)
}

fn person_keys(
    rig: &Animation,
    m: &Motion,
    time: f32,
    seed: f32,
    ride: bool,
    first: usize,
    keys: &mut [Mat4],
) -> (f32, f32) {
    let moving = if ride {
        0.
    } else {
        landscape::smooth(0.025, 1.01, m.speed)
    };
    let run = gait(m.speed);
    let guard = if ride { 0. } else { m.guard };
    let cycle = m.cycle;
    let stand = time / rig.info.clips[0].length + seed;
    let watch = time / rig.info.clips[3].length + seed;

    let standing = (moving < 1.).then(|| rig.frames(0, stand));
    let watching = (moving < 1. && guard > 0.).then(|| rig.frames(3, watch));
    let slow = (moving > 0. && run < 1.).then(|| rig.frames(1, cycle));
    let fast = (moving > 0. && run > 0.).then(|| rig.frames(2, cycle + 0.28));
    for (j, dst) in keys.iter_mut().enumerate() {
        let i = first + j;
        let mut idle = Key::default();
        if let Some(frames) = standing {
            idle = frames.sample(i);
            if let Some(frames) = watching {
                idle = idle.mix(frames.sample(i), guard)
            }
        }
        if moving > 0. {
            let walk = if let Some(frames) = slow {
                let mut walk = frames.sample(i);
                if let Some(frames) = fast {
                    walk = walk.mix(frames.sample(i), run)
                }
                walk
            } else {
                fast.unwrap().sample(i)
            };
            idle = if moving >= 1. {
                walk
            } else {
                idle.mix(walk, moving)
            };
        }
        *dst = idle.matrix()
    }
    (moving, guard)
}

/// This translation changes y only. The four support heights remain valid
/// through centering unless pre-IK controls subsequently move a joint.
fn ground(t: &world::Terrain, rig: &Animation, pose: &Pose, body: Mat4) -> (Mat4, [f32; 4]) {
    let mut adjust = -0.025f32;
    let mut heights = [0.; 4];
    for (lane, i) in [18, 19, 22, 23].into_iter().enumerate() {
        let v = (body * pose[16 + i]).transform_point3(rig.rest(i));
        let height = if i % 2 == 0 { 0.109 } else { 0.047 };
        heights[lane] = t.height(v.x, v.z);
        adjust = adjust.max(heights[lane] + height - v.y);
    }
    (tr(0., adjust, 0.) * body, heights)
}

#[allow(clippy::too_many_arguments)]
pub fn retarget(
    terrain: &world::Terrain,
    rig: &ensemble::Animation,
    pose: &mut Pose,
    base: Vec3,
    m: &Motion,
    time: f32,
    seed: f32,
    gesture: f32,
    ride: bool,
    step: Option<contacts::Step<'_>>,
    layer: crate::visual::joints::Blend<'_>,
) {
    let yaw = rot(m.heading);
    let body = Mat4::from_translation(base) * yaw;
    let (moving, guard) = person_keys(rig, m, time, seed, ride, 0, &mut pose[16..46]);
    let keys = &mut pose[16..46];
    let pelvis = keys[0].transform_point3(rig.rest(0));
    if ride {
        let seat = pose[0];
        let root = seat
            * rx(0.039 + 0.114 * landscape::smooth(0., 6., m.speed))
            * Mat4::from_translation(-pelvis);
        for k in &mut pose[16..46] {
            *k = root * *k
        }
        controlled::apply(rig, body, pose, layer, false);
        if layer.base {
            return;
        }
        for (side, i, j, leg) in [(1., 16, 7, 1), (-1., 20, 12, 0)] {
            let hip = pose[16].transform_point3(rig.rest(i))
                + yaw.transform_vector3(Vec3::X * 0.036 * side);
            let foot = pose[11 + leg].w_axis.truncate();
            let knee = bend(
                hip,
                foot,
                yaw.transform_vector3(vec3(side * 1.16, 0., 1.)),
                rig.rest(i).distance(rig.rest(i + 1)),
                rig.rest(i + 1).distance(rig.rest(i + 2)),
            );
            pose[16 + i] = posed_link(rig, i, yaw, hip, knee);
            pose[17 + i] = posed_link(rig, i + 1, yaw, knee, foot);
            pose[18 + i] = pose[11 + leg] * Mat4::from_translation(-rig.rest(i + 2));
            pose[19 + i] = pose[18 + i];
            for (panel, angle) in [(26 + 1 - leg, 0.64), (28 + 1 - leg, 0.85)] {
                let p = pose[16 + panel].transform_point3(rig.rest(panel));
                pose[16 + panel] = pivot(p, yaw * rz(side * angle) * rx(-0.61) * rot(-m.heading))
                    * pose[16 + panel];
            }
            let shoulder = pose[16 + j].transform_point3(rig.rest(j));
            let wrist = seat.transform_point3(if side > 0. {
                vec3(0.376, 0.097, 0.244)
            } else {
                vec3(-0.094, 0.196, 0.36)
            });
            let elbow = bend(
                shoulder,
                wrist,
                yaw.transform_vector3(vec3(side * 0.65, -1., -0.32)),
                rig.rest(j).distance(rig.rest(j + 1)),
                rig.rest(j + 1).distance(rig.rest(j + 2)),
            );
            pose[16 + j] = posed_link(rig, j, yaw, shoulder, elbow);
            pose[17 + j] = posed_link(rig, j + 1, yaw, elbow, wrist);
            pose[18 + j] = pose[17 + j];
        }
    } else {
        let (center, heights) = ground(terrain, rig, pose, body);
        let twist = pivot(pelvis, rot(-0.32 * gesture) * rx(0.093 * gesture));
        for (i, k) in pose[16..46].iter_mut().enumerate() {
            *k = if (1..16).contains(&i) {
                center * twist
            } else {
                center
            } * *k
        }
        controlled::apply(rig, body, pose, layer, false);
        if layer.base {
            return;
        }
        if let Some(history) = step {
            let heights = (!layer.writes(false)).then_some(heights);
            history.legs(terrain, rig, pose, yaw, m.speed, heights, true)
        }
    }
    controlled::apply(rig, body, pose, layer, true);
    if !ride {
        for (i, j) in [(18, 12), (22, 11)] {
            pose[j] = Mat4::from_translation(pose[16 + i].transform_point3(rig.rest(i))) * yaw;
        }
    }
    let hand = pose[25].transform_point3(rig.rest(9));
    let shield_angle = if ride {
        1.316
    } else {
        0.934 + 0.248 * sin(seed * 51.) - 0.596 * guard - 0.16 * moving
    };
    pose[13] = Mat4::from_translation(hand)
        * yaw
        * tr(
            if ride { 0.127 } else { 0.096 },
            if ride { -0.064 } else { 0.039 - 0.155 * guard },
            0.067,
        )
        * rot(shield_angle)
        * rx(-0.147 - 0.129 * guard)
        * Mat4::from_scale(Vec3::splat(if ride { 0.876 } else { 0.942 + seed * 0.093 }));
    // The collar turns with the ribcage, independently of travel direction.
    // Keep the fall vertical when the upper body leans into a stride.
    let back = pose[19].transform_point3(rig.rest(3) + vec3(0., 0.21, -0.197));
    let axis = pose[19].x_axis.truncate();
    let right = vec3(axis.x, 0., axis.z).normalize_or(yaw.x_axis.truncate());
    let shoulder = Mat4::from_cols(
        right.extend(0.),
        Vec4::Y,
        right.cross(Vec3::Y).extend(0.),
        back.extend(1.),
    );
    pose[15] = shoulder
        * rx(if ride { 0.103 } else { 0.074 })
        * Mat4::from_scale(vec3(
            0.887,
            if ride {
                0.867 + seed * 0.047
            } else {
                0.924 + seed * 0.121
            },
            0.911,
        ));
}

#[allow(clippy::too_many_arguments)]
fn hoof_frame(
    terrain: &world::Terrain,
    rig: &Animation,
    m: &Motion,
    i: usize,
    level: Mat4,
    yaw: Mat4,
    traction: f32,
    step: Option<contacts::Step<'_>>,
    realtime: bool,
) -> (Mat4, Vec3, f32, f32) {
    let first = 8 + 5 * i;
    let clip = CLIPS[m.clip];
    let front = i < 2;
    let sign = if i % 2 == 0 { 1. } else { -1. };
    let stride = if m.clip == 7 {
        [0.12, 0.34, 0.69, 0.84][i]
    } else if m.clip == 1 {
        [0., 0.5, 0.27, 0.77][i]
    } else {
        [0., 0.5, 0.5, 0.][i]
    };
    let (z, lift) = toe(m.cycle, stride, clip.stride, clip.rise);
    let foot = rig.rest(first + 4);
    let mut target = level
        .transform_point3(foot + vec3(sign * 0.022 * traction, 0., z * traction + 0.027 * sign));
    let ground = terrain.height(target.x, target.z);
    let sole = if front { 0.0048 } else { 0.0038 };
    // Turn around the actual contact patch. Pinning the ankle instead
    // makes a point on the sole trace a small arc on every bank or nod.
    let patch = if realtime {
        vec3(foot.x, -sole, foot.z)
    } else {
        foot
    };
    target.y = if realtime {
        ground + lift * traction
    } else {
        ground + foot.y + (sole + lift * traction)
    };
    if let Some(history) = step {
        target = history.hoof(terrain, target, patch, 16 + first + 4, m.speed, ground)
    }
    let flex = rx(lift * traction * if front { 1.34 } else { 0.97 });
    let normal = terrain.normal(target.x, target.z);
    let on_slope = Mat4::from_quat(Quat::from_rotation_arc(Vec3::Y, normal));
    let hoof =
        Mat4::from_translation(target) * on_slope * yaw * flex * Mat4::from_translation(-patch);

    (hoof, target, 0.109 - foot.y - sole, lift)
}

#[allow(clippy::too_many_arguments)]
pub fn courser(
    terrain: &world::Terrain,
    rig: &ensemble::Animation,
    pose: &mut Pose,
    base: Vec3,
    m: &Motion,
    time: f32,
    phase: f32,
    step: Option<contacts::Step<'_>>,
    realtime: bool,
    layer: crate::visual::joints::Blend<'_>,
) {
    let progress = time / rig.info.clips[0].length + phase;
    let pair = rig.frames(0, progress);
    let sample = |j| pair.sample(j).matrix();
    let yaw = rot(m.heading);
    let level = Mat4::from_translation(base) * yaw;
    let core = pose[0] * tr(0., -MOUNT, 0.);
    let traction = landscape::smooth(0., 1.77, m.speed);
    let bob = sin(m.cycle * TAU * 2.) * traction;
    let neutral = sample(2).inverse();
    for k in &mut pose[16..20] {
        *k = core
    }
    let nod = pivot(rig.rest(4), rx(0.049 * bob + 0.09 * traction));
    let retain = ensemble::Key::new(Mat4::IDENTITY);
    for i in 4..8 {
        let idle = ensemble::Key::new(neutral * sample(i));
        pose[16 + i] = core * nod * idle.mix(retain, 0.81 * traction).matrix();
    }
    let wave = pivot(
        rig.rest(28),
        rx(0.36 * traction + 0.048 * bob) * rz(0.07 * sin(time * 3.14 + phase * TAU)),
    );
    for i in 28..32 {
        let idle = ensemble::Key::new(neutral * sample(i));
        pose[16 + i] = core * wave * idle.mix(retain, 0.47 * traction).matrix();
    }
    let pre = layer.writes(false);
    if pre || layer.base {
        for x in &mut pose[24..44] {
            *x = core;
        }
        controlled::apply(rig, level, pose, layer, false);
    }
    if layer.base {
        return;
    }
    // The heel and toe stay together. Project the articulated chain back from
    // the planted hoof, then forward from the moving shoulder or haunch.
    for (i, first) in [8, 13, 18, 23].into_iter().enumerate() {
        let front = i < 2;
        let (hoof, target, offset, lift) =
            hoof_frame(terrain, rig, m, i, level, yaw, traction, step, realtime);
        pose[12 + i] = Mat4::from_translation(target + Vec3::Y * offset) * yaw;
        let mut p = std::array::from_fn::<Vec3, 4, _>(|j| {
            let matrix = if pre { pose[16 + first + j] } else { core };
            matrix.transform_point3(rig.rest(first + j))
        });
        // Keep the incoming pivot until the pre-IK chain is sampled.
        // A post-IK override must never influence the core leg solve.
        pose[16 + first + 3] = hoof;
        pose[16 + first + 4] = hoof;
        let a = p[0];
        let b = hoof.transform_point3(rig.rest(first + 3));
        let delta = b - p[3];
        p[1] += delta * 0.32;
        p[2] += delta * 0.63
            + yaw.transform_vector3(Vec3::Z * lift * traction * if front { 0.58 } else { -0.61 });
        let len = std::array::from_fn::<f32, 3, _>(|j| {
            rig.rest(first + j).distance(rig.rest(first + j + 1))
        });
        if a.distance_squared(b) >= (len.iter().sum::<f32>()).powi(2) {
            let axis = (b - a).normalize_or(Vec3::NEG_Y);
            p[1] = a + axis * len[0];
            p[2] = b - axis * len[2];
        } else {
            for _ in 0..6 {
                p[3] = b;
                for j in (0..3).rev() {
                    p[j] = p[j + 1] + (p[j] - p[j + 1]).normalize_or(Vec3::Y) * len[j]
                }
                p[0] = a;
                for j in 0..3 {
                    p[j + 1] = p[j] + (p[j + 1] - p[j]).normalize_or(Vec3::NEG_Y) * len[j]
                }
            }
        }
        p[3] = b;
        for j in 0..3 {
            pose[16 + first + j] = posed_link(rig, first + j, yaw, p[j], p[j + 1]);
        }
    }
    controlled::apply(rig, level, pose, layer, true);
    if pose[16] != core {
        pose[0] = pose[16] * tr(0., MOUNT, 0.)
    }
}

/// Only ground contacts feed the next fixed tick. Sample the same leg keys
/// and terrain as the unedited rig, without torso, facial, rider or helper
/// matrices. The visible rig and authored controls still use the full solve.
pub(super) fn project_supports(
    t: &world::Terrain,
    rig: &Animation,
    d: &Drive,
    step: Option<contacts::Step<'_>>,
    pose: &mut Pose,
) {
    let m = &d.motion;
    let yaw = rot(m.heading);
    let body = Mat4::from_translation(d.origin()) * yaw;
    if d.ride {
        let traction = landscape::smooth(0., 1.77, m.speed);
        for i in 0..4 {
            let (hoof, _, _, _) = hoof_frame(t, rig, m, i, body, yaw, traction, step, true);
            pose[16 + 12 + 5 * i] = hoof;
        }
    } else {
        person_keys(rig, m, d.seconds, d.seed, false, 16, &mut pose[32..40]);
        let (center, heights) = ground(t, rig, pose, body);
        for key in &mut pose[32..40] {
            *key = center * *key;
        }
        if let Some(history) = step {
            history.legs(t, rig, pose, yaw, m.speed, Some(heights), false)
        }
    }
}
