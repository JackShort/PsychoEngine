//! Contact correction takes a supplied previous palette. Its validity is
//! decided by the caller's fixed step or display clock.
use super::*;
#[derive(Clone, Copy)]
pub struct Step<'a> {
    pub previous: &'a Pose,
    pub dt: f32,
}

fn xy(v: Vec3) -> Vec2 {
    vec2(v.x, v.z)
}
fn gap(t: &world::Terrain, point: Vec3, height: f32) -> f32 {
    point.y - height - t.height(point.x, point.z)
}

/// Retain the loaded foot's direction and seat the opposite end on its
/// local support height. Pitch releases first on toe-off so the heel can
/// rise while a turning torso still rotates around a stationary toe.
fn boot_rotation(axis: Vec3, planted: Vec3, gap: f32, support_dy: f32, on_toe: bool) -> Quat {
    let hold = 1. - landscape::smooth(0.035, 0.079, gap);
    if hold <= 0. || axis.length_squared() < 1e-8 || planted.length_squared() < 1e-8 {
        return Quat::IDENTITY;
    }
    let a = xy(axis);
    let b = xy(planted);
    let turn = Vec2::new(a.dot(b), a.y * b.x - a.x * b.y).to_angle();
    let yaw = Quat::from_rotation_y(turn.clamp(-1.15, 1.15) * hold);
    if gap >= 0.041 {
        return yaw;
    }
    let seated = 1. - landscape::smooth(0.021, 0.041, gap);
    let dir = (yaw * axis).normalize();
    // A tight turn rolls the foot onto one end before the ankle reaches
    // its twist limit. Keep that end on the ground throughout the swivel.
    let release = landscape::smooth(0.68, 1.08, turn.abs());
    let rise = if on_toe {
        -0.027 * release
    } else {
        0.027 * release
    };
    let y = ((support_dy + rise) / axis.length()).clamp(-0.905, 0.905);
    let xz = xy(dir).normalize_or(Vec2::Y) * (1. - y * y).sqrt();
    let tilt = Quat::from_rotation_arc(dir, vec3(xz.x, y, xz.y));
    Quat::IDENTITY.slerp(tilt, seated) * yaw
}

/// Cache only exact samples at the same XZ. Surface methods are pure and
/// may evaluate a detailed height field or a procedural terrain.
#[derive(Clone, Copy)]
struct Support {
    point: Vec3,
    ground: f32,
}
impl Support {
    fn sample(t: &world::Terrain, point: Vec3) -> Self {
        Self {
            point,
            ground: t.height(point.x, point.z),
        }
    }
    fn gap(self, height: f32) -> f32 {
        self.point.y - height - self.ground
    }
}
impl Step<'_> {
    /// Hold a planted pivot until toe-off or the reach limit. A fast turn or
    /// change in stride can invalidate a pin before the original clip lifts.
    /// In that case take a short recovery step, preserving sole clearance.
    #[cfg(test)]
    fn pin(
        self,
        t: &world::Terrain,
        p: Vec3,
        last: Vec3,
        height: f32,
        limit: f32,
        speed: f32,
    ) -> Vec3 {
        self.pin_to(
            t,
            Support::sample(t, p),
            Support::sample(t, last),
            height,
            limit,
            speed,
        )
    }
    fn pin_to(
        self,
        t: &world::Terrain,
        current: Support,
        previous: Support,
        height: f32,
        limit: f32,
        speed: f32,
    ) -> Vec3 {
        let (p, last) = (current.point, previous.point);
        if self.dt == 0. {
            return last;
        }
        let now = current.gap(height);
        let before = previous.gap(height);
        let distance = xy(p).distance(xy(last));
        if distance > 1.9 {
            return p;
        }
        let contact = now < 0.018 && before < 0.018;
        if contact && distance <= limit {
            return vec3(last.x, previous.ground + height + now.max(0.), last.z);
        }
        let stride = (speed * 1.2 + 3.1).clamp(3.1, 11.) * self.dt;
        let xz = xy(last).lerp(xy(p), (stride / distance.max(0.00001)).min(1.));
        let lift = landscape::smooth(limit * 0.45, limit * 1.33, distance) * limit * 0.22;
        let ground = if xz == xy(p) {
            current.ground
        } else if xz == xy(last) {
            previous.ground
        } else {
            t.height(xz.x, xz.y)
        };
        let y = ground + height + now.max(lift);
        vec3(xz.x, y, xz.y)
    }

    pub(super) fn hoof(
        self,
        t: &world::Terrain,
        p: Vec3,
        patch: Vec3,
        palette: usize,
        speed: f32,
        ground: f32,
    ) -> Vec3 {
        let previous = self.previous[palette].transform_point3(patch);
        self.pin_to(
            t,
            Support { point: p, ground },
            Support::sample(t, previous),
            0.,
            0.37,
            speed,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn legs(
        self,
        t: &world::Terrain,
        rig: &ensemble::Animation,
        pose: &mut Pose,
        yaw: Mat4,
        speed: f32,
        heights: Option<[f32; 4]>,
        solve_links: bool,
    ) {
        let mut lower = 0f32;
        let mut targets = [Vec3::ZERO; 2];
        for (side, root) in [16, 20].into_iter().enumerate() {
            let index = 16 + root;
            let point = |n: usize| pose[index + n].transform_point3(rig.rest(root + n));
            let (hip, knee, mut heel, mut toe) = (point(0), point(1), point(2), point(3));
            let foot = |point: Vec3, lane: usize| Support {
                point,
                ground: heights.map_or_else(|| t.height(point.x, point.z), |h| h[2 * side + lane]),
            };
            let (a, b) = (foot(heel, 0), foot(toe, 1));
            let heel_gap = a.gap(0.109);
            let toe_gap = b.gap(0.047);
            let old = |n: usize| {
                Support::sample(
                    t,
                    self.previous[index + n].transform_point3(rig.rest(root + n)),
                )
            };
            let (pa, pb) = (old(2), old(3));
            // During heel-to-toe transfer, keep the end that already has
            // support until both ends have touched or the first lifts.
            let prev_heel = pa.gap(0.109);
            let prev_toe = pb.gap(0.047);
            let heel_held = heel_gap < 0.018 && prev_heel < 0.018;
            let toe_held = toe_gap < 0.018 && prev_toe < 0.018;
            let prefer_toe = if toe_held != heel_held {
                toe_held
            } else {
                toe_gap < heel_gap
            };
            let (current, old, height) = if prefer_toe {
                (b, pb, 0.047)
            } else {
                (a, pa, 0.109)
            };
            let (pivot, previous) = (current.point, old.point);
            let next = self.pin_to(t, current, old, height, 0.21, speed);
            if heel_gap.max(toe_gap) < 0.079 && xy(next).distance_squared(xy(previous)) < 1e-8 {
                let target_dy = (pb.point.y - prev_toe) - (pa.point.y - prev_heel);
                let rotation = boot_rotation(
                    toe - heel,
                    pb.point - pa.point,
                    heel_gap.max(toe_gap),
                    target_dy,
                    prefer_toe,
                );
                let spin = Mat4::from_rotation_translation(rotation, pivot - rotation * pivot);
                pose[index + 2] = spin * pose[index + 2];
                pose[index + 3] = spin * pose[index + 3];
                heel = spin.transform_point3(heel);
                toe = spin.transform_point3(toe);
            }
            let mut delta = next - pivot;
            let clearance = gap(t, heel + delta, 0.109).min(gap(t, toe + delta, 0.047));
            delta.y -= clearance.min(0.);
            targets[side] = heel + delta;
            let (a, b) = (hip.distance(knee), knee.distance(heel));
            let reach = a + b;
            let radius = xy(hip).distance_squared(xy(targets[side]));
            let drop = hip.y - targets[side].y - (reach * reach - radius).max(0.).sqrt();
            lower = lower.max(drop);
        }
        // Both legs share a pelvis. Lowering it slightly extends the support
        // interval without lengthening a shin or stretching a planted boot.
        let drop = Vec3::NEG_Y * lower.min(0.066);
        if solve_links && lower > 0. {
            for (node, matrix) in pose[16..46].iter_mut().enumerate() {
                if !(16..24).contains(&node) {
                    matrix.w_axis += drop.extend(0.)
                }
            }
        }
        for (side, root) in [16, 20].into_iter().enumerate() {
            let index = 16 + root;
            let point = |n: usize| pose[index + n].transform_point3(rig.rest(root + n));
            let (old_hip, knee, heel, toe) = (point(0), point(1), point(2), point(3));
            let hip = old_hip + drop;
            let (a, b) = (old_hip.distance(knee), knee.distance(heel));
            let reach = a + b;
            if reach < 0.01 {
                continue;
            }
            // Respect the source leg length even on a laterally offset step.
            let mut target = targets[side];
            let mut delta = target - heel;
            if delta.length_squared() + drop.length_squared() < 1e-12 {
                continue;
            }
            if hip.distance_squared(target) > reach * reach {
                let horizontal = xy(target) - xy(hip);
                // The planted leg has run out of reach. Lift into the
                // recovery step before allowing the anchor to travel.
                let span = (reach * reach - horizontal.length_squared()).max(0.).sqrt();
                target.y += (hip.y - target.y - span).clamp(0., 0.09);
                let max_horizontal = (reach * reach - (target.y - hip.y).powi(2)).max(0.).sqrt();
                let clipped = horizontal.clamp_length_max(max_horizontal);
                target.x = hip.x + clipped.x;
                target.z = hip.z + clipped.y;
                target.y = target.y.max(hip.y - reach);
                delta = target - heel;
                delta.y -= gap(t, heel + delta, 0.109)
                    .min(gap(t, toe + delta, 0.047))
                    .min(0.);
                target = heel + delta;
            }
            if solve_links {
                let forward = yaw.transform_vector3(Vec3::Z);
                let pole = knee - old_hip.lerp(heel, a / reach) + forward * 0.16;
                let mid = bend(hip, target, pole, a, b);
                let link = |from: Vec3, to: Vec3, start: Vec3, end: Vec3| {
                    let q = Quat::from_rotation_arc(
                        (to - from).normalize_or(Vec3::NEG_Y),
                        (end - start).normalize_or(Vec3::NEG_Y),
                    );
                    Mat4::from_rotation_translation(q, start - q * from)
                };
                // Compose the correction with the authored twist.
                pose[index] = link(old_hip, knee, hip, mid) * pose[index];
                pose[index + 1] = link(knee, heel, mid, target) * pose[index + 1];
            }
            let shift = Mat4::from_translation(delta);
            pose[index + 2] = shift * pose[index + 2];
            pose[index + 3] = shift * pose[index + 3];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_loaded_boot_preserves_heading_and_length_and_seats_on_two_heights() {
        let axis = vec3(0.054, -0.051, 0.113);
        let planted = vec3(0., -0.062, 0.125);
        for dy in [-0.068, -0.055, -0.02, 0.01] {
            let flat = boot_rotation(axis, planted, 0.009, dy, true) * axis;
            assert!(flat.x.abs() < 1e-5 && flat.z > 0.);
            assert!((flat.y - dy).abs() < 1e-5);
            assert!((flat.length() - axis.length()).abs() < 1e-5);
            let toe_off = boot_rotation(axis, planted, 0.045, dy, true) * axis;
            assert!((toe_off.y - axis.y).abs() < 1e-5);
            assert_eq!(boot_rotation(axis, planted, 0.08, dy, true), Quat::IDENTITY);
        }
        assert_eq!(
            boot_rotation(Vec3::ZERO, planted, 0., 0., false),
            Quat::IDENTITY
        );
        let twist = vec3(0.14, -0.060, 0.019);
        for on_toe in [true, false] {
            let rolled = boot_rotation(twist, planted, 0., -0.060, on_toe) * twist;
            let raise = if on_toe { -0.027 } else { 0.027 };
            assert!((rolled.y + 0.060 - raise).abs() < 1e-5);
        }
    }
    #[test]
    fn a_hoof_banks_and_flexes_around_the_same_patch_on_the_ground() {
        let p = world::fixtures::example();
        let t = p.game.terrain();
        let at = t.position(-3., 2.);
        let patch = vec3(0.17, -0.0048, 0.63);
        let mut previous = REST;
        previous[28] = Mat4::from_translation(at) * rx(0.15) * Mat4::from_translation(-patch);
        let step = Step {
            previous: &previous,
            dt: 1. / 60.,
        };
        let point = t.position(-3.1, 2.);
        let pin = step.hoof(t, point, patch, 28, 3., point.y);
        let next =
            Mat4::from_translation(pin) * rz(0.18) * rx(-0.21) * Mat4::from_translation(-patch);
        assert!(next.transform_point3(patch).distance(at) < 1e-5);
    }
    #[test]
    fn support_holds_then_lifts_and_recovers_without_following_teleports() {
        let p = world::fixtures::example();
        let t = p.game.terrain();
        let old = t.position(-3., 2.) + Vec3::Y * 0.1;
        let target = |x: f32| t.position(-3. + x, 2.) + Vec3::Y * 0.1;
        let hold = Step {
            previous: &REST,
            dt: 0.,
        };
        assert_eq!(hold.pin(t, target(1.), old, 0.1, 0.21, 2.), old);
        let step = Step {
            previous: &REST,
            dt: 1. / 60.,
        };
        let planted = step.pin(t, target(0.1), old, 0.1, 0.21, 2.);
        assert!(old.distance(planted) < 1e-5);
        let recovery = step.pin(t, target(0.36), old, 0.1, 0.21, 2.);
        assert!(recovery.x > old.x && recovery.x < target(0.36).x);
        assert!(gap(t, recovery, 0.1) > 0.);
        assert_eq!(step.pin(t, target(2.2), old, 0.1, 0.21, 2.), target(2.2));
    }
}
