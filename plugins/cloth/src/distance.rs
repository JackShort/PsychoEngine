//! Cosmetic distant-clip continuation and motion capture without global mutable state.

use crate::indexed::{SOLVER, Sheet};
use crate::records::{ClipFrameData, ClipMotionData, Data, EntityClothRecords};
use crate::schema::{EntityPose, PanelFabric, QualityRangeComponent, fnv1a_32, pack_vec4, vec_limit};
use glam::Vec3;
use serde_json::{Value, json};
use world::Result;

pub type MotionLane = Vec<[u32; 4]>;

pub fn enabled(qr: Option<&QualityRangeComponent>) -> bool {
    qr.is_some_and(|q| q.distant[1] > 0.0)
}

pub fn query_json(p: &Sheet, qr: Option<&QualityRangeComponent>) -> Value {
    let mode = qr.map_or(0, |q| q.representation);
    let ready = !p.owner.is_empty() && !p.authority && p.tick != 0 && p.active && mode != 0;
    let q = qr.cloned().unwrap_or_default();
    json!({
        "ready": ready,
        "authority": p.authority,
        "tick": p.tick,
        "instance": if p.owner.is_empty() { 0 } else { fnv1a_32(&p.owner) },
        "active": p.active,
        "mode": if ready { mode } else { 0 },
        "refusal": if ready { q.refusal } else { 0 },
        "distance": q.distance,
        "near": q.near,
        "far": q.far,
        "distant": q.distant,
        "steps": p.substeps,
        "iterations": p.iterations,
    })
}

#[inline(always)]
fn mix(h: u32, v: u32) -> u32 {
    (h ^ v).wrapping_mul(16_777_619)
}

#[inline(always)]
fn mix_xyz(mut h: u32, p: Vec3) -> u32 {
    h = mix(h, p.x.to_bits());
    h = mix(h, p.y.to_bits());
    mix(h, p.z.to_bits())
}

fn before(p: &Sheet, d: &Data, c: &PanelFabric, tick: u32, gravity: Vec3) -> u32 {
    let mut h = fnv1a_32("cloth-motion-1");
    for v in [
        fnv1a_32(&p.owner),
        p.tick,
        p.topology,
        p.binding,
        p.n,
        p.events,
        tick,
        c.pressure.to_bits(),
        c.skin.to_bits(),
        d.surface.lift.to_bits(),
    ] {
        h = mix(h, v);
    }
    for x in [gravity, p.origin - d.frame, p.rebase + d.frame, c.wind] {
        h = mix_xyz(h, x);
    }
    for i in 0..p.n as usize {
        h = mix_xyz(mix_xyz(h, p.x[i]), p.v[i]);
        h = mix(h, p.pinned[i]);
        for e in d.textile.fabric[i] {
            h = mix(h, e.to_bits());
        }
    }
    for i in 0..d.surface.edges as usize {
        for e in d.textile.compliance[i] {
            h = mix(h, e.to_bits());
        }
        for e in d.textile.grain[i] {
            h = mix(h, e.to_bits());
        }
    }
    for &e in &d.textile.bend[..d.surface.bends as usize] {
        h = mix(h, e.to_bits());
    }
    for edit in &p.edits {
        h = mix(
            mix(mix(h, edit.property), edit.region),
            edit.value.to_bits(),
        );
    }
    for a in &p.bind[..p.mounts as usize] {
        h = mix(mix(h, a.id), u32::from(a.attached));
    }
    for w in &p.weld[..p.seams as usize] {
        h = mix(mix(mix(h, w.id), w.segment), w.cause);
    }
    h
}

fn digest(p: &Sheet, before_hash: u32) -> u32 {
    let mut h = mix(mix_xyz(before_hash, p.m.wind), p.m.pascals.to_bits());
    for i in 0..p.n as usize {
        h = mix(mix_xyz(mix_xyz(h, p.x[i]), p.v[i]), p.pinned[i]);
    }
    h
}

fn unpack(
    p: &Sheet,
    d: &mut Data,
    clip: Option<&ClipFrameData>,
    velocities: &mut Vec<[f32; 3]>,
) -> std::result::Result<Option<(u32, u32)>, u32> {
    let Some(clip) = clip else {
        return Ok(None);
    };
    if !clip.enabled {
        return Ok(None);
    }
    let frame = d.frame;
    let b = &mut d.playback;
    if b.enabled || p.n > 96 || clip.words.len() < 896 {
        return Err(13);
    }
    let w = &clip.words;
    if w[0] != 1
        || w[5] != p.n
        || w[18] > 64
        || w[19] > 1
        || w[25..32].iter().any(|&x| x != 0)
        || w[(32 + 9 * p.n as usize)..896].iter().any(|&x| x != 0)
    {
        return Err(13);
    }
    let scalar = |i: usize| -> std::result::Result<f32, u32> {
        let f = f32::from_bits(w[i]);
        if !f.is_finite() {
            return Err(13);
        }
        Ok(f)
    };
    let vec = |i: usize| -> std::result::Result<[f32; 3], u32> {
        Ok([scalar(i)?, scalar(i + 1)?, scalar(i + 2)?])
    };
    let n = p.n as usize;
    b.solver = w[1];
    b.topology = w[2];
    b.binding = w[3];
    b.sample_tick = w[4];
    b.origin = (Vec3::from_array(vec(8)?) + frame).to_array();
    b.previous_origin = (Vec3::from_array(vec(11)?) + frame).to_array();
    b.wind = vec(14)?;
    b.pressure = scalar(17)?;
    b.events = w[18];
    b.discontinuity = w[19] != 0;
    b.opened = vec![w[20], w[21]];
    if b.pinned.len() < n {
        b.pinned.resize(n, 0);
    }
    if b.current.len() < n {
        b.current.resize(n, [0.0; 3]);
    }
    if b.previous.len() < n {
        b.previous.resize(n, [0.0; 3]);
    }
    velocities.resize(n, [0.0; 3]);
    for i in 0..96 {
        let pin_bit = (w[22 + i / 32] >> (i % 32)) & 1;
        if i >= n {
            if pin_bit != 0 {
                return Err(13);
            }
            continue;
        }
        b.pinned[i] = pin_bit;
        let offset = 32 + i * 9;
        b.current[i] = vec(offset)?;
        b.previous[i] = vec(offset + 3)?;
        velocities[i] = vec(offset + 6)?;
    }
    b.enabled = true;
    Ok(Some((w[6], w[7])))
}

#[allow(clippy::too_many_arguments)]
fn compatible(
    p: &Sheet,
    d: &mut Data,
    c: &PanelFabric,
    pose: &EntityPose,
    tick: u32,
    gravity: Vec3,
    clip_frame: Option<&ClipFrameData>,
    clip_motion: Option<&ClipMotionData>,
    velocities: &mut Vec<[f32; 3]>,
) -> std::result::Result<u32, u32> {
    let proof = unpack(p, d, clip_frame, velocities)?;
    let b = &d.playback;
    if !b.enabled {
        return Err(1);
    }
    if b.solver != SOLVER || b.binding != p.binding || b.topology != p.topology {
        return Err(2);
    }
    if p.tick == 0 || p.tick + 1 != tick || b.sample_tick != tick {
        return Err(3);
    }
    if b.discontinuity || p.restart || !p.active {
        return Err(4);
    }
    let words_needed = (p.seams as usize).div_ceil(32).max(2).max(b.opened.len());
    let mut opened = vec![0u32; words_needed];
    for (k, w) in p.weld[..p.seams as usize].iter().enumerate() {
        if w.cause != 0 {
            opened[k / 32] |= 1u32 << (k % 32);
        }
        if w.at == tick || d.stitches.load[k] > 0.0 {
            return Err(5);
        }
    }
    let opened_match = (0..words_needed).all(|wi| {
        opened[wi] == b.opened.get(wi).copied().unwrap_or(0)
    });
    if p.events != b.events || !opened_match {
        return Err(5);
    }
    if pose.translation + c.offset != p.origin
        || pose.rotation != [0.0, 0.0, 0.0, 1.0]
        || p.origin != Vec3::from_array(b.origin)
        || p.origin != Vec3::from_array(b.previous_origin)
        || p.rebase != Vec3::from_array(d.surface.rebase)
        || p.rebase != -d.frame
        || c.rotation != [0.0, 0.0, 0.0, 1.0]
    {
        return Err(6);
    }
    if c.terrain
        || c.collide_owner
        || c.supports[0].is_some()
        || c.supports[1].is_some()
        || d.surface.self_contact
        || d.surface.scene_contact
        || p.flow.active
        || c.climate != Vec3::ZERO
        || c.advection != 0.0
        || vec_limit(c.wind, 48.0) != Vec3::from_array(b.wind)
    {
        return Err(9);
    }
    for a in &p.bind[..p.mounts as usize] {
        if a.attached
            && (a.body != p.owner
                || a.space != 0
                || a.mode != 0
                || a.relocated
                || a.compliance != 0.0
                || a.strength != 1.0)
        {
            return Err(10);
        }
    }
    let (from, to) = if let Some(pair) = proof {
        pair
    } else if let Some(cm) = clip_motion {
        let n = p.n as usize;
        velocities.resize(n, [0.0; 3]);
        let copy_n = cm.velocity.len().min(n);
        velocities[..copy_n].copy_from_slice(&cm.velocity[..copy_n]);
        (cm.before, cm.after)
    } else {
        return Err(7);
    };
    let fingerprint = before(p, d, c, tick, gravity);
    if from != fingerprint {
        return Err(11);
    }
    let mut seal = mix(
        mix_xyz(from, Vec3::from_array(b.wind)),
        b.pressure.to_bits(),
    );
    for (i, &vel) in velocities[..p.n as usize].iter().enumerate() {
        let x = Vec3::from_array(b.current[i]);
        let v = Vec3::from_array(vel);
        if p.x[i] != Vec3::from_array(b.previous[i]) || p.pinned[i] != b.pinned[i] {
            return Err(11);
        }
        let index = d.anchors.slots[i] as usize;
        let pinned = index != 0 && p.bind[index - 1].attached;
        if pinned
            && (d.anchors.weight[i] != 1.0
                || Vec3::from_array(d.anchors.local[i]) != p.target[i]
                || p.x[i] != x)
            || pinned != (p.pinned[i] != 0)
        {
            return Err(10);
        }
        if (p.x[i] - x).length_squared() > 0.25
            || v.length_squared() > 2304.0
            || x.length_squared() > 1e8
        {
            return Err(12);
        }
        seal = mix(mix_xyz(mix_xyz(seal, x), v), b.pinned[i]);
    }
    if to != seal {
        return Err(8);
    }
    Ok(fingerprint)
}

pub struct GuardedMotion {
    pub fingerprint: u32,
    pub velocities: Vec<[f32; 3]>,
}

pub fn prepare(
    p: &Sheet,
    d: &mut Data,
    c: &PanelFabric,
    pose: &EntityPose,
    tick: u32,
    gravity: Vec3,
    rec: &mut EntityClothRecords,
) -> Result<GuardedMotion> {
    let mut guarded = GuardedMotion {
        fingerprint: 0,
        velocities: vec![[0.0; 3]; p.n as usize],
    };
    if d.level == 0 {
        return Ok(guarded);
    }
    let qr = rec
        .quality_range
        .as_ref()
        .ok_or("cloth QualityRange missing during distance prepare")?;
    let [exit, enter] = qr.distant;
    let far = qr.far;
    let distance = qr.distance;
    if (enter != 0.0 || exit != 0.0) && (exit < far || exit >= enter) {
        return Err("cloth QualityRange distant thresholds require far <= exit < enter".into());
    }
    let far_visible = enter > 0.0
        && d.level == 2
        && if !qr.at_distance {
            distance >= enter
        } else {
            distance > exit
        };
    d.distant = far_visible;
    d.capture = qr.capture;
    let mut mode = d.level;
    let mut why = 0u32;
    let mut fingerprint = 0u32;
    if far_visible {
        match compatible(
            p,
            d,
            c,
            pose,
            tick,
            gravity,
            rec.clip_frame.as_ref(),
            rec.clip_motion.as_ref(),
            &mut guarded.velocities,
        ) {
            Ok(guard) => {
                mode = 4;
                fingerprint = guard;
            }
            Err(code) => {
                mode = 3;
                why = code;
            }
        }
    }
    if mode != 4 {
        d.playback.enabled = false;
    }
    if d.capture && mode != 4 {
        fingerprint = before(p, d, c, tick, gravity);
    }
    if let Some(qr_mut) = rec.quality_range.as_mut() {
        qr_mut.at_distance = d.distant;
        qr_mut.representation = mode;
        qr_mut.refusal = why;
    }
    guarded.fingerprint = fingerprint;
    Ok(guarded)
}

#[derive(Clone, Debug, Default)]
pub struct Samples {
    pub frames: Vec<MotionLane>,
}

impl Samples {
    pub fn finish(&mut self, p: &mut Sheet, d: &Data, guarded: &GuardedMotion) {
        if d.level == 0 {
            return;
        }
        if d.playback.enabled {
            for (i, &value) in guarded.velocities.iter().take(p.n as usize).enumerate() {
                p.v[i] = Vec3::from_array(value);
            }
            p.restart = false;
        }
        if !d.capture {
            return;
        }
        let n = p.n as usize;
        let mut lane = Vec::with_capacity(2 + n);
        lane.push([p.tick, fnv1a_32(&p.owner), p.topology, p.binding]);
        lane.push([
            guarded.fingerprint,
            digest(p, guarded.fingerprint),
            p.n,
            SOLVER,
        ]);
        for i in 0..n {
            lane.push(pack_vec4(p.v[i], 0.0).map(f32::to_bits));
        }
        self.frames.push(lane);
    }
}
