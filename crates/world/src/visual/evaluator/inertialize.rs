//! Velocity-preserving C² quintic inertialization decay and single-pose cut cache.
//!
//! At a cut boundary, the evaluator computes the pose and velocity offset
//! `(P_from - P_to, V_from - V_to)` ONCE from the frozen cut boundary samples,
//! caches it in `Pose`, and on every subsequent tick and subframe evaluates ONLY
//! the destination clip plus the closed-form quintic decay. Because the cache is
//! a pure function of the serializable `Inertialize` record, a seek or restored
//! snapshot reproduces the exact same bits as continuous playback.
use super::*;
use crate::visual::{CutSample, Inertialize};

const MAX_LIN_VEL: f32 = 200.;
const MAX_ANG_VEL: f32 = 40.;

/// Portable axis-angle quaternion via glam's libm `Vec2::from_angle`.
#[inline]
pub(super) fn quat_axis_angle(axis: Vec3, angle: f32) -> Quat {
    let [c, s] = glam::Vec2::from_angle(angle * 0.5).to_array();
    Quat::from_xyzw(axis.x * s, axis.y * s, axis.z * s, c)
}

/// Exponential map from a 3D rotation vector `axis * angle` to a unit quaternion.
#[inline]
fn quat_exp(v: Vec3) -> Quat {
    let angle = v.length();
    if angle < 1e-7 {
        return Quat::IDENTITY;
    }
    quat_axis_angle(v / angle, angle)
}

/// Logarithmic map from a unit quaternion to its shortest-arc 3D rotation vector.
#[inline]
fn quat_log(mut q: Quat) -> Vec3 {
    if q.w < 0. {
        q = -q;
    }
    let v = q.xyz();
    let sin_half = v.length();
    if sin_half < 1e-7 {
        return Vec3::ZERO;
    }
    let angle = 2. * glam::Vec2::new(q.w, sin_half).to_angle();
    v * (angle / sin_half)
}

/// C² quintic decay `(x(t), x'(t))` from initial offset `x0` and velocity `v0`
/// over `duration`. Guarantees:
/// - `x(0) = x0`, `x'(0) = v0` (exact C¹ continuity at the cut)
/// - `x(t1) = x'(t1) = x''(t1) = 0` (C² landing)
/// - Zero overshoot when `v0` points toward zero (`t1 <= -2.5 * x0 / v0`)
/// - Uses only add, multiply, divide and clamp -> byte-identical native & Wasm.
#[inline]
pub(super) fn quintic_decay(x0: f32, v0: f32, elapsed: f32, duration: f32) -> (f32, f32) {
    if !(duration > 1e-7) || (x0 == 0. && v0 == 0.) {
        return (0., 0.);
    }
    let t = elapsed.max(0.);
    let t1 = if x0 * v0 < 0. {
        duration.min((-2.5 * x0 / v0).max(1e-5))
    } else {
        duration
    };
    if t >= t1 {
        return (0., 0.);
    }
    let u = t / t1;
    let om = 1. - u;
    let om2 = om * om;
    let om3 = om2 * om;
    let vt = v0 * t1;
    let c0 = x0;
    let c1 = 3. * x0 + vt;
    let c2 = 6. * x0 + 3. * vt;
    let poly = c0 + u * (c1 + u * c2);
    let x = om3 * poly;
    let dpoly = c1 + 2. * c2 * u;
    let dx_du = -3. * om2 * poly + om3 * dpoly;
    (x, dx_du / t1)
}

#[inline]
fn decay_vec3(x0: Vec3, v0: Vec3, elapsed: f32, duration: f32) -> (Vec3, Vec3) {
    let (x, vx) = quintic_decay(x0.x, v0.x, elapsed, duration);
    let (y, vy) = quintic_decay(x0.y, v0.y, elapsed, duration);
    let (z, vz) = quintic_decay(x0.z, v0.z, elapsed, duration);
    (Vec3::new(x, y, z), Vec3::new(vx, vy, vz))
}

#[derive(Clone, Copy, Debug, Default)]
struct NodeOffset {
    pos: Vec3,
    pos_vel: Vec3,
    rot: Vec3,
    rot_vel: Vec3,
    scale: Vec3,
    scale_vel: Vec3,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct InertialCache {
    key: u64,
    nodes: Vec<NodeOffset>,
    morphs: BTreeMap<usize, Vec<(f32, f32)>>,
}

fn fnv_bytes(hash: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *hash = (*hash ^ b as u64).wrapping_mul(0x100_0000_01b3);
    }
}

fn cut_key(cut: &Inertialize, speed: f32, looping: bool, node_count: usize) -> u64 {
    fn feed(hash: &mut u64, cut: &Inertialize) {
        fnv_bytes(hash, &cut.serial.to_le_bytes());
        fnv_bytes(hash, &cut.duration.to_bits().to_le_bytes());
        for list in [&cut.from, &cut.to] {
            fnv_bytes(hash, &(list.len() as u32).to_le_bytes());
            for s in list {
                if let Some(c) = &s.clip {
                    fnv_bytes(hash, c.as_bytes());
                }
                fnv_bytes(hash, &[0xff, s.looping as u8, s.scaled as u8]);
                fnv_bytes(hash, &s.seconds.to_bits().to_le_bytes());
                fnv_bytes(hash, &s.rate.to_bits().to_le_bytes());
                fnv_bytes(hash, &s.weight.to_bits().to_le_bytes());
            }
        }
        if let Some(prior) = &cut.prior {
            fnv_bytes(hash, &[1]);
            fnv_bytes(hash, &prior.elapsed.to_bits().to_le_bytes());
            feed(hash, prior);
        } else {
            fnv_bytes(hash, &[0]);
        }
    }
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    fnv_bytes(&mut hash, &speed.to_bits().to_le_bytes());
    fnv_bytes(&mut hash, &[looping as u8]);
    fnv_bytes(&mut hash, &(node_count as u32).to_le_bytes());
    feed(&mut hash, cut);
    hash
}

impl Rig {
    /// A track in Presentation units does not know whether its part loops, so
    /// `looping` says that, unless locomotion has chosen it for each clip.
    fn sample_cut_list(
        &self,
        keys: Keys<'_>,
        samples: &[CutSample],
        dt_offset: f32,
        speed: f32,
        looping: bool,
        local: &mut Vec<Local>,
        morphs: &mut MorphWeights,
        scratch: &mut Vec<Local>,
        scratch_morphs: &mut MorphWeights,
    ) {
        let mut total = 0f32;
        for s in samples {
            if !(s.weight > 0.) || !s.seconds.is_finite() {
                continue;
            }
            let index = s.clip.as_deref().and_then(|c| self.clip_index(c));
            let looping = s.looping && (looping || !s.scaled);
            let time = if s.scaled {
                let sec = s.seconds + dt_offset * s.rate;
                self.clock(index, sec, speed, looping)
            } else {
                s.seconds + dt_offset * s.rate
            };
            let share = (total > 0.).then(|| s.weight / (total + s.weight));
            total += s.weight;
            if share.is_some() {
                std::mem::swap(local, scratch);
                std::mem::swap(morphs, scratch_morphs);
            }
            self.locals(keys, index, time, looping, local, morphs);
            if let Some(w) = share {
                for (from, to) in scratch.iter().zip(local.iter_mut()) {
                    *to = from.mix(*to, w);
                }
                for (node, to) in morphs.iter_mut() {
                    if let Some(from_row) = scratch_morphs.get(node) {
                        for (&from, dst) in from_row.iter().zip(to.iter_mut()) {
                            *dst = from + (*dst - from) * w;
                        }
                    }
                }
            }
        }
        if total == 0. {
            self.locals(keys, None, 0., true, local, morphs);
        }
    }

    fn build_cut_offsets(
        &self,
        keys: Keys<'_>,
        cut: &Inertialize,
        speed: f32,
        looping: bool,
    ) -> (Vec<NodeOffset>, BTreeMap<usize, Vec<(f32, f32)>>) {
        let dt = 1. / crate::HZ as f32;
        let hz = crate::HZ as f32;
        let mut from_now = Vec::with_capacity(self.nodes.len());
        let mut from_prev = Vec::with_capacity(self.nodes.len());
        let mut to_now = Vec::with_capacity(self.nodes.len());
        let mut to_next = Vec::with_capacity(self.nodes.len());
        let mut m_from_now = MorphWeights::new();
        let mut m_from_prev = MorphWeights::new();
        let mut m_to_now = MorphWeights::new();
        let mut m_to_next = MorphWeights::new();
        let mut scratch = Vec::with_capacity(self.nodes.len());
        let mut scratch_m = MorphWeights::new();

        self.sample_cut_list(keys, &cut.from, 0., speed, looping, &mut from_now, &mut m_from_now, &mut scratch, &mut scratch_m);
        self.sample_cut_list(keys, &cut.from, -dt, speed, looping, &mut from_prev, &mut m_from_prev, &mut scratch, &mut scratch_m);
        self.sample_cut_list(keys, &cut.to, 0., speed, looping, &mut to_now, &mut m_to_now, &mut scratch, &mut scratch_m);
        self.sample_cut_list(keys, &cut.to, dt, speed, looping, &mut to_next, &mut m_to_next, &mut scratch, &mut scratch_m);

        // If interrupted mid-decay, include the residual offset & velocity of the prior cut!
        let prior = cut.prior.as_deref().map(|p| {
            let (p_nodes, p_morphs) = self.build_cut_offsets(keys, p, speed, looping);
            (p.elapsed, p.duration, p_nodes, p_morphs)
        });

        let mut offsets = Vec::with_capacity(self.nodes.len());
        for i in 0..self.nodes.len() {
            let (mut p_from, mut vp_from) = (
                Vec3::from_array(from_now[i].translation),
                (Vec3::from_array(from_now[i].translation) - Vec3::from_array(from_prev[i].translation)) * hz,
            );
            let (mut s_from, mut vs_from) = (
                Vec3::from_array(from_now[i].scale),
                (Vec3::from_array(from_now[i].scale) - Vec3::from_array(from_prev[i].scale)) * hz,
            );
            let q_f0 = Quat::from_array(from_now[i].rotation).normalize();
            let q_fm = Quat::from_array(from_prev[i].rotation).normalize();
            let mut q_from = q_f0;
            let mut w_from = quat_log((q_f0 * q_fm.conjugate()).normalize()) * hz;

            if let Some((pe, pd, ref p_nodes, _)) = prior {
                let po = p_nodes[i];
                let (dp, dvp) = decay_vec3(po.pos, po.pos_vel, pe, pd);
                let (ds, dvs) = decay_vec3(po.scale, po.scale_vel, pe, pd);
                let (dr, dwr) = decay_vec3(po.rot, po.rot_vel, pe, pd);
                p_from += dp;
                vp_from += dvp;
                s_from += ds;
                vs_from += dvs;
                q_from = (quat_exp(dr) * q_from).normalize();
                w_from += dwr;
            }

            let p_to = Vec3::from_array(to_now[i].translation);
            let vp_to = (Vec3::from_array(to_next[i].translation) - p_to) * hz;
            let s_to = Vec3::from_array(to_now[i].scale);
            let vs_to = (Vec3::from_array(to_next[i].scale) - s_to) * hz;
            let q_t0 = Quat::from_array(to_now[i].rotation).normalize();
            let q_tp = Quat::from_array(to_next[i].rotation).normalize();
            let w_to = quat_log((q_tp * q_t0.conjugate()).normalize()) * hz;

            offsets.push(NodeOffset {
                pos: p_from - p_to,
                pos_vel: (vp_from - vp_to).clamp_length_max(MAX_LIN_VEL),
                rot: quat_log((q_from * q_t0.conjugate()).normalize()),
                rot_vel: (w_from - w_to).clamp_length_max(MAX_ANG_VEL),
                scale: s_from - s_to,
                scale_vel: (vs_from - vs_to).clamp_length_max(MAX_LIN_VEL),
            });
        }

        let mut morph_offsets = BTreeMap::new();
        for (&node, to_row) in &m_to_now {
            let from_row = &m_from_now[&node];
            let from_p = &m_from_prev[&node];
            let to_n = &m_to_next[&node];
            let prior_row = prior
                .as_ref()
                .and_then(|(pe, pd, _, pm)| pm.get(&node).map(|r| (*pe, *pd, r)));
            let mut row = Vec::with_capacity(to_row.len());
            for k in 0..to_row.len() {
                let mut f_val = from_row[k];
                let mut f_vel = (from_row[k] - from_p[k]) * hz;
                if let Some((pe, pd, pr)) = prior_row {
                    let (dm, dvm) = quintic_decay(pr[k].0, pr[k].1, pe, pd);
                    f_val += dm;
                    f_vel += dvm;
                }
                let t_val = to_row[k];
                let t_vel = (to_n[k] - t_val) * hz;
                row.push((
                    f_val - t_val,
                    (f_vel - t_vel).clamp(-MAX_LIN_VEL, MAX_LIN_VEL),
                ));
            }
            morph_offsets.insert(node, row);
        }

        (offsets, morph_offsets)
    }

    /// Apply cached single-pose velocity-preserving inertialization decay on top
    /// of the already-sampled destination pose `out.local` / `out.morphs`.
    pub(super) fn apply_inertialize(
        &self,
        keys: Keys<'_>,
        cut: &Inertialize,
        speed: f32,
        looping: bool,
        out: &mut Pose,
        stats: &mut PoseStats,
    ) {
        if !(cut.duration > 0.) || cut.elapsed >= cut.duration {
            return;
        }
        let key = cut_key(cut, speed, looping, self.nodes.len());
        if out.inertial_cache.key != key || out.inertial_cache.nodes.len() != self.nodes.len() {
            let (nodes, morphs) = self.build_cut_offsets(keys, cut, speed, looping);
            out.inertial_cache = InertialCache { key, nodes, morphs };
        }
        let elapsed = cut.elapsed.max(0.);
        let duration = cut.duration;
        for (dst, off) in out.local.iter_mut().zip(&out.inertial_cache.nodes) {
            let (dp, _) = decay_vec3(off.pos, off.pos_vel, elapsed, duration);
            let (ds, _) = decay_vec3(off.scale, off.scale_vel, elapsed, duration);
            let (dr, _) = decay_vec3(off.rot, off.rot_vel, elapsed, duration);
            dst.translation = (Vec3::from_array(dst.translation) + dp).to_array();
            dst.scale = (Vec3::from_array(dst.scale) + ds).to_array();
            if dr.length_squared() > 1e-12 {
                let q = Quat::from_array(dst.rotation);
                dst.rotation = (quat_exp(dr) * q).normalize().to_array();
            }
        }
        for (node, row) in &mut out.morphs {
            if let Some(offs) = out.inertial_cache.morphs.get(node) {
                for (dst, &(m0, mv0)) in row.iter_mut().zip(offs) {
                    let (dm, _) = quintic_decay(m0, mv0, elapsed, duration);
                    *dst = (*dst + dm).clamp(-MORPH_LIMIT, MORPH_LIMIT);
                }
            }
        }
        stats.inertialized += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quintic_decay_preserves_position_velocity_and_never_overshoots_approach() {
        let (x0, v0, dur) = (1.5f32, -4.0f32, 0.3f32);
        let (p0, vel0) = quintic_decay(x0, v0, 0., dur);
        assert!((p0 - x0).abs() < 1e-6);
        assert!((vel0 - v0).abs() < 1e-5);
        // Approaching zero never crosses negative.
        let mut prev = p0;
        for i in 1..=60 {
            let t = dur * i as f32 / 60.;
            let (x, _) = quintic_decay(x0, v0, t, dur);
            assert!(x >= -1e-6 && x <= prev + 1e-6, "overshoot at t={t}: x={x} prev={prev}");
            prev = x;
        }
        let (pend, vend) = quintic_decay(x0, v0, dur, dur);
        assert_eq!((pend, vend), (0., 0.));
    }

    #[test]
    fn inertialization_preserves_continuity_and_matches_fresh_pose_after_seek() {
        // Two clips moving at different positions and velocities.
        let rig = Rig {
            nodes: vec![Node::default()],
            clips: vec![
                Clip {
                    name: "a".into(),
                    length: 1.,
                    channels: vec![
                        Channel { node: 0, path: Path::Translation, curve: Curve::Linear, first: 0, count: 2 },
                        Channel { node: 0, path: Path::Rotation, curve: Curve::Linear, first: 2, count: 2 },
                    ],
                },
                Clip {
                    name: "b".into(),
                    length: 1.,
                    channels: vec![
                        Channel { node: 0, path: Path::Translation, curve: Curve::Linear, first: 4, count: 2 },
                        Channel { node: 0, path: Path::Rotation, curve: Curve::Linear, first: 6, count: 2 },
                    ],
                },
            ],
            ..Default::default()
        };
        let keys = vec![
            Key { time: 0., value: [0., 0., 0., 0.] },
            Key { time: 1., value: [2., 0., 0., 0.] },
            Key { time: 0., value: Quat::IDENTITY.to_array() },
            Key { time: 1., value: Quat::from_rotation_y(1.0).to_array() },
            Key { time: 0., value: [5., 0., 0., 0.] },
            Key { time: 1., value: [4., 0., 0., 0.] },
            Key { time: 0., value: Quat::from_rotation_y(-0.5).to_array() },
            Key { time: 1., value: Quat::from_rotation_y(-1.0).to_array() },
        ];
        // Cut at t=0.5 of clip "a" (x = 1.0, v = +2) into t=0.0 of clip "b" (x = 5.0, v = -1).
        let mut anim = crate::visual::Animation {
            inertialize: Some(Box::new(Inertialize {
                serial: 2,
                elapsed: 0.,
                duration: 0.25,
                from: vec![CutSample { clip: Some("a".into()), seconds: 0.5, rate: 1., looping: true, weight: 1., scaled: false }],
                to: vec![CutSample { clip: Some("b".into()), seconds: 0., rate: 1., looping: true, weight: 1., scaled: false }],
                prior: None,
            })),
            ..Default::default()
        };
        let mut continuous = Pose::default();
        let stats0 = rig.controlled(&keys, Playback { clip: Some(1), seconds: 0., speed: 1., looping: true, animation: Some(&anim), model: Mat4::IDENTITY }, &mut continuous);
        assert_eq!((stats0.fades, stats0.inertialized), (0, 1));
        // Exact C0 continuity at t=0: matches outgoing clip "a" at 0.5 (x = 1.0)!
        assert!((continuous.local[0].translation[0] - 1.0).abs() < 1e-5, "got {}", continuous.local[0].translation[0]);

        // Advance one tick (1/60s): velocity continuity carries x forward at ~+2 m/s (from 1.0 -> ~1.033).
        anim.inertialize.as_mut().unwrap().elapsed = 1. / 60.;
        rig.controlled(&keys, Playback { clip: Some(1), seconds: 1. / 60., speed: 1., looping: true, animation: Some(&anim), model: Mat4::IDENTITY }, &mut continuous);
        assert!(continuous.local[0].translation[0] > 1.02 && continuous.local[0].translation[0] < 1.12, "got {}", continuous.local[0].translation[0]);

        // Fresh Pose (as after seek/restore) produces BIT-IDENTICAL result to cached Pose!
        let mut after_seek = Pose::default();
        rig.controlled(&keys, Playback { clip: Some(1), seconds: 1. / 60., speed: 1., looping: true, animation: Some(&anim), model: Mat4::IDENTITY }, &mut after_seek);
        assert_eq!(continuous.local, after_seek.local);
        assert_eq!(continuous.world, after_seek.world);

        // At end of duration, lands cleanly on clip "b" at t=0.25 (x = 4.75).
        anim.inertialize.as_mut().unwrap().elapsed = 0.25;
        rig.controlled(&keys, Playback { clip: Some(1), seconds: 0.25, speed: 1., looping: true, animation: Some(&anim), model: Mat4::IDENTITY }, &mut continuous);
        assert!((continuous.local[0].translation[0] - 4.75).abs() < 1e-5);

        // A switch that starts the clip at any time, in the same command or the next, also begins
        // on the pose that was showing. That includes a one-shot clip that has passed its end.
        let mut show = |p: &crate::Presentation, looping| {
            let clip = rig.clip_index(p.clip.as_deref().unwrap());
            let animation = p.animation.as_ref();
            rig.controlled(&keys, Playback { clip, seconds: p.seconds, speed: 1., looping, animation, model: Mat4::IDENTITY }, &mut continuous);
            continuous.local[0].translation[0]
        };
        for (looping, from) in [(true, 0.4), (true, 1.3), (false, 0.4), (false, 1.3)] {
            for (seek, apart) in [(0., false), (0.43, false), (0.43, true), (0.9, false)] {
                let mut p = crate::Presentation { clip: Some("a".into()), seconds: from, ..Default::default() };
                let before = show(&p, looping);
                for (clip, seek) in [("b", seek), ("a", 0.7)] {
                    let fade = serde_json::from_str(r#"{"fade":0.12,"fadeMode":"inertialize","rate":0}"#).unwrap();
                    p.animate(Some(clip.into()), (!apart).then_some(seek), Some(fade)).unwrap();
                    if apart {
                        p.animate(None, Some(seek), None).unwrap();
                    }
                    let now = show(&p, looping);
                    assert!((now - before).abs() < 1e-5, "{clip} at {seek} from {from}, {looping}: {before} to {now}");
                }
            }
        }
    }
}
