// Optional, cosmetic-only use of a clip at distance. The live state remains
// the fallback for every incompatible sample. No cache can drive a load.
use crate::{
    Config,
    indexed::{LIVE, SOLVER, Sheet, VERTS},
    key,
    math::{V, ZERO},
    psy,
    records::Data,
};
const RANGE: u32 = key("QualityRange");
const MOTION: u32 = key("ClipMotion");
const ROWS: usize = 98;
type Lane = [[u32; 4]; ROWS];
static mut FRAMES: [Lane; LIVE] = [[[0; 4]; ROWS]; LIVE];
static mut VELOCITY: [[f32; 3]; VERTS] = [[0.; 3]; VERTS];

fn read<T: psy::Words + Default>(owner: u32, field: u32) -> T {
    let mut v = T::default();
    if owner != 0 {
        psy::get(owner, RANGE, field, &mut v);
    }
    v
}
pub fn enabled(owner: u32) -> bool {
    read::<[f32; 2]>(owner, key("distant"))[1] > 0.
}
pub fn query(p: &Sheet) {
    let owner = p.owner;
    let mode = read::<u32>(owner, key("representation"));
    let ready = owner != 0 && p.authority == 0 && p.tick != 0 && p.active != 0 && mode != 0;
    psy::result(key("ready"), &u32::from(ready));
    psy::result(key("authority"), &p.authority);
    psy::result(key("tick"), &p.tick);
    psy::result(key("instance"), &owner);
    psy::result(key("active"), &p.active);
    psy::result(key("mode"), &if ready { mode } else { 0 });
    psy::result(
        key("refusal"),
        &if ready {
            read::<u32>(owner, key("refusal"))
        } else {
            0
        },
    );
    psy::result(key("distance"), &read::<f32>(owner, key("distance")));
    psy::result(key("near"), &read::<f32>(owner, key("near")));
    psy::result(key("far"), &read::<f32>(owner, key("far")));
    psy::result(key("distant"), &read::<[f32; 2]>(owner, key("distant")));
    psy::result(key("steps"), &p.substeps);
    psy::result(key("iterations"), &p.iterations);
}

// FNV over exact loaded f32 words, for catching stale cache data. This is
// a consistency check for trusted project assets, not package authentication.
#[inline(always)]
fn mix(h: u32, v: u32) -> u32 {
    (h ^ v).wrapping_mul(16777619)
}
#[inline(always)]
fn xyz(mut h: u32, p: V) -> u32 {
    h = mix(h, p.0.to_bits());
    h = mix(h, p.1.to_bits());
    mix(h, p.2.to_bits())
}
#[inline(never)]
fn before(p: &Sheet, d: &Data, c: &Config, f: &psy::Frame) -> u32 {
    let mut h = key("cloth-motion-1");
    for v in [
        p.owner,
        p.tick,
        p.topology,
        p.binding,
        p.n,
        p.events,
        f.tick,
        c.pressure.to_bits(),
        c.skin.to_bits(),
        d.surface.lift.to_bits(),
    ] {
        h = mix(h, v)
    }
    for x in [V::from(f.gravity), p.origin, p.rebase, c.wind] {
        h = xyz(h, x)
    }
    for i in 0..p.n as usize {
        h = xyz(xyz(h, p.x[i]), p.v[i]);
        h = mix(h, p.pinned[i]);
        for e in d.textile.fabric[i] {
            h = mix(h, e.to_bits())
        }
    }
    for i in 0..d.surface.edges as usize {
        for e in d.textile.compliance[i] {
            h = mix(h, e.to_bits())
        }
        for e in d.textile.grain[i] {
            h = mix(h, e.to_bits())
        }
    }
    for &e in &d.textile.bend[..d.surface.bends as usize] {
        h = mix(h, e.to_bits())
    }
    for edit in &p.edits {
        h = mix(
            mix(mix(h, edit.property), edit.region),
            edit.value.to_bits(),
        )
    }
    for a in &p.bind[..p.mounts as usize] {
        h = mix(mix(h, a.id), a.attached)
    }
    for w in &p.weld[..p.seams as usize] {
        h = mix(mix(mix(h, w.id), w.segment), w.cause)
    }
    h
}
fn digest(p: &Sheet, before: u32) -> u32 {
    let mut h = mix(xyz(before, p.m.wind), p.m.pascals.to_bits());
    for i in 0..p.n as usize {
        h = mix(xyz(xyz(h, p.x[i]), p.v[i]), p.pinned[i]);
    }
    h
}

// Ordinary gameplay writes round decimals to eight places. A cache needs
// every f32 mantissa bit, including prior positions and final velocities.
// Treat words as untrusted input and reject malformed and nonfinite lanes
// before they can affect a single material point or renderer.
#[inline(never)]
fn unpack(p: &Sheet, d: &mut Data) -> Result<Option<(u32, u32)>, u32> {
    const CLIP: u32 = key("ClipFrame");
    let mut enabled = 0u32;
    if !psy::get(p.owner, CLIP, key("enabled"), &mut enabled) || enabled == 0 {
        return Ok(None);
    }
    let b = &mut d.playback;
    let mut w = [0u32; 896];
    if b.enabled != 0
        || !psy::get(p.owner, CLIP, key("words"), &mut w)
        || w[0] != 1
        || w[5] != p.n
        || w[18] > 64
        || w[19] > 1
        || w[25..32].iter().any(|&x| x != 0)
        || w[(32 + 9 * p.n as usize)..].iter().any(|&x| x != 0)
    {
        return Err(13);
    }
    let scalar = |i: usize| -> Result<f32, u32> {
        let f = f32::from_bits(w[i]);
        if !f.is_finite() {
            return Err(13);
        }
        Ok(f)
    };
    let vec =
        |i: usize| -> Result<[f32; 3], u32> { Ok([scalar(i)?, scalar(i + 1)?, scalar(i + 2)?]) };
    b.solver = w[1];
    b.topology = w[2];
    b.binding = w[3];
    b.sample_tick = w[4];
    b.origin = vec(8)?;
    b.previous_origin = vec(11)?;
    b.wind = vec(14)?;
    b.pressure = scalar(17)?;
    b.events = w[18];
    b.discontinuity = w[19];
    b.opened = [w[20], w[21]];
    let velocities = unsafe { &mut *(&raw mut VELOCITY) };
    for i in 0..VERTS {
        b.pinned[i] = (w[22 + i / 32] >> (i % 32)) & 1;
        if i >= p.n as usize {
            if b.pinned[i] != 0 {
                return Err(13);
            }
            continue;
        }
        let offset = 32 + i * 9;
        b.current[i] = vec(offset)?;
        b.previous[i] = vec(offset + 3)?;
        velocities[i] = vec(offset + 6)?;
    }
    b.enabled = 1;
    Ok(Some((w[6], w[7])))
}

#[inline(never)]
fn compatible(
    p: &Sheet,
    d: &mut Data,
    c: &Config,
    pose: &psy::Pose,
    f: &psy::Frame,
) -> Result<u32, u32> {
    let proof = unpack(p, d)?;
    let b = &d.playback;
    if b.enabled == 0 {
        return Err(1);
    }
    if b.solver != SOLVER || b.binding != p.binding || b.topology != p.topology {
        return Err(2);
    }
    if p.tick == 0 || p.tick + 1 != f.tick || b.sample_tick != f.tick {
        return Err(3);
    }
    if b.discontinuity != 0 || p.restart != 0 || p.active == 0 {
        return Err(4);
    }
    let mut opened = 0u64;
    for (k, w) in p.weld[..p.seams as usize].iter().enumerate() {
        if w.cause != 0 {
            opened |= 1 << k;
        }
        if w.at == f.tick || d.stitches.load[k] > 0. {
            return Err(5);
        }
    }
    if p.events != b.events || [opened as u32, (opened >> 32) as u32] != b.opened {
        return Err(5);
    }
    // Restrict continuation to static frames with owner-local fixed pins.
    // A moved model, live skin or a contact partner requires the live solve.
    if V::from(pose.translation) + c.offset != p.origin
        || pose.rotation != [0., 0., 0., 1.]
        || p.origin != V::from(b.origin)
        || p.origin != V::from(b.previous_origin)
        || p.rebase != V::from(d.surface.rebase)
        || p.rebase != ZERO
        || c.rotation != [0., 0., 0., 1.]
    {
        return Err(6);
    }
    if c.terrain != 0
        || c.collide_owner != 0
        || c.supports != [0, 0]
        || d.surface.self_contact != 0
        || d.surface.scene_contact != 0
        || p.flow.active != 0
        || c.climate != ZERO
        || c.advection != 0.
        || c.wind.limit(48.) != V::from(b.wind)
    {
        return Err(9);
    }
    for a in &p.bind[..p.mounts as usize] {
        if a.attached != 0
            && (a.body != p.owner
                || a.space != 0
                || a.mode != 0
                || a.relocated != 0
                || a.compliance != 0.
                || a.strength != 1.)
        {
            return Err(10);
        }
    }
    let velocities = unsafe { &mut *(&raw mut VELOCITY) };
    let (mut from, mut to) = (0u32, 0u32);
    if let Some((a, b)) = proof {
        from = a;
        to = b
    } else if !psy::get(p.owner, MOTION, key("before"), &mut from)
        || !psy::get(p.owner, MOTION, key("after"), &mut to)
        || !psy::get(p.owner, MOTION, key("velocity"), velocities)
    {
        return Err(7);
    }
    let fingerprint = before(p, d, c, f);
    if from != fingerprint {
        return Err(11);
    }
    let mut seal = mix(xyz(from, V::from(b.wind)), b.pressure.to_bits());
    for (i, &v) in velocities[..p.n as usize].iter().enumerate() {
        let x = V::from(b.current[i]);
        let v = V::from(v);
        if p.x[i] != V::from(b.previous[i]) || p.pinned[i] != b.pinned[i] {
            return Err(11);
        }
        let index = d.anchors.slots[i] as usize;
        let pinned = index != 0 && p.bind[index - 1].attached != 0;
        if pinned
            && (d.anchors.weight[i] != 1.
                || V::from(d.anchors.local[i]) != p.target[i]
                || p.x[i] != x)
            || pinned != (p.pinned[i] != 0)
        {
            return Err(10);
        }
        if (p.x[i] - x).sq() > 0.25 || v.sq() > 2304. || x.sq() > 1e8 {
            return Err(12);
        }
        seal = mix(xyz(xyz(seal, x), v), b.pinned[i]);
    }
    if to != seal {
        return Err(8);
    }
    Ok(fingerprint)
}

pub fn prepare(
    p: &Sheet,
    d: &mut Data,
    c: &Config,
    pose: &psy::Pose,
    f: &psy::Frame,
) -> Result<u32, i32> {
    if d.level == 0 {
        return Ok(0);
    }
    let owner = p.owner;
    let [exit, enter] = read::<[f32; 2]>(owner, key("distant"));
    let far = read::<f32>(owner, key("far"));
    let distance = read::<f32>(owner, key("distance"));
    if (enter != 0. || exit != 0.) && (exit < far || exit >= enter) {
        return Err(91);
    }
    let prior = read::<u32>(owner, key("atDistance"));
    let far_visible = enter > 0.
        && d.level == 2
        && if prior == 0 {
            distance >= enter
        } else {
            distance > exit
        };
    d.distant = u32::from(far_visible);
    d.capture = read::<u32>(owner, key("capture"));
    let mut mode = d.level;
    let mut why = 0u32;
    let mut fingerprint = 0u32;
    if far_visible {
        match compatible(p, d, c, pose, f) {
            Ok(guard) => {
                mode = 4;
                fingerprint = guard
            }
            Err(code) => {
                mode = 3;
                why = code
            }
        }
    }
    if mode != 4 {
        d.playback.enabled = 0
    }
    if d.capture != 0 && mode != 4 {
        fingerprint = before(p, d, c, f)
    }
    psy::set(owner, RANGE, key("atDistance"), &d.distant);
    psy::set(owner, RANGE, key("representation"), &mode);
    psy::set(owner, RANGE, key("refusal"), &why);
    Ok(fingerprint)
}

pub struct Samples {
    frames: &'static mut [Lane; LIVE],
    count: usize,
}
impl Samples {
    pub fn begin() -> Self {
        Self {
            frames: unsafe { &mut *(&raw mut FRAMES) },
            count: 0,
        }
    }
    pub fn finish(&mut self, p: &mut Sheet, d: &Data, fingerprint: u32) {
        if d.level == 0 {
            return;
        }
        if d.playback.enabled != 0 {
            // A verified clip stores the actual final substep velocity.
            // Position differences across one tick cannot reconstruct that
            // state. Preserve the active solver for seamless resumption.
            let v = unsafe { &*(&raw const VELOCITY) };
            for (i, &value) in v[..p.n as usize].iter().enumerate() {
                p.v[i] = V::from(value)
            }
            p.restart = 0;
        }
        if d.capture == 0 {
            return;
        }
        let lane = &mut self.frames[self.count];
        lane[0] = [p.tick, p.owner, p.topology, p.binding];
        lane[1] = [fingerprint, digest(p, fingerprint), p.n, SOLVER];
        for i in 0..p.n as usize {
            lane[2 + i] = p.v[i].packed(0.).map(f32::to_bits)
        }
        self.count += 1;
    }
    pub fn publish(self) {
        psy::publish(key("qualityMotion"), &self.frames[..self.count])
    }
}
