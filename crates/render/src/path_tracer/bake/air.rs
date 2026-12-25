//! Probes through the air of a level: the light that whatever moves takes in
//! the baked level. They have the form of the live probes (`Probe` in
//! light.wgsl), so one read serves both. A first round of short rays finds
//! where each can stand, as walls and tables are in the way of some, and a
//! second follows the light. Shader: `path_air` in path_bake.wgsl.
use super::walk::{Desk, Extra, Walk};
use super::*;
use art::{Vec3, vec3, visual::light::{Air, PROBE}};

/// Words of a probe under way, in fours: match PA_WORDS.
pub(super) const WORDS: usize = 9;
const WIDTH: usize = WORDS * 4;
const LOOK: u32 = 64;
/// Paths of a probe for each of a texel: there are few, and all read them.
const MORE: u32 = 4;
/// More than this and they stand farther apart.
const MOST: usize = 1 << 15;
/// Room above the highest lit surface for who stands on it.
const HEAD: f32 = 2.2;
/// How far a probe can step aside, in cells.
const ASIDE: f32 = 0.45;
/// The distances of a probe stop at so many cells, as in `update_probes`.
pub(super) const REACH: f32 = 1.5;
/// The factors of the first harmonics: match PROBE_SLOPE in light.wgsl.
const LEAN: Vec3 = vec3(1.83, 2., 1.83);

/// The box of all lit parts, filled with probes about `spacing` metres apart.
pub(super) fn plan(scene: &Scene, gathered: &[crate::visual::Gathered], spacing: f32) -> Option<Air> {
    let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for c in scene.models.values().flat_map(|l| &l.chunks).filter(|c| gathered[c.placement as usize].place != 0) {
        for t in c.out..c.out + c.triangles {
            for k in [0, 3, 6] {
                let p = Vec3::from_slice(&scene.corners[t as usize * scene::POINT_WORDS + k..]);
                (lo, hi) = (lo.min(p), hi.max(p));
            }
        }
    }
    (spacing > 0. && lo.x <= hi.x).then(|| fill(lo, hi + Vec3::Y * HEAD, spacing))
}
fn fill(lo: Vec3, hi: Vec3, mut spacing: f32) -> Air {
    let size = (hi - lo).max(Vec3::splat(0.1));
    loop {
        let cells = (size / spacing).ceil().max(Vec3::ONE);
        let dims = cells.to_array().map(|c| c as u32 + 1);
        let air = Air { dims, origin: lo.to_array(), step: (size / cells).to_array() };
        if air.count() <= MOST {
            return air;
        }
        spacing *= 1.05;
    }
}

pub(super) struct Run {
    air: Air,
    desk: Desk,
    walk: Walk,
    looking: bool,
    /// Whether each has a place to stand.
    valid: Vec<bool>,
    samples: u32,
    inside: u32,
    moved: u32,
}
/// Rows for `path_air`, which start with a place.
fn rows(at: impl Iterator<Item = Vec3>) -> Vec<f32> {
    at.flat_map(|p| std::array::from_fn::<_, WIDTH, _>(|k| if k < 3 { p[k] } else { 0. })).collect()
}
fn at(rows: &[f32]) -> Vec3 {
    Vec3::from_slice(rows)
}
impl Run {
    pub fn new(air: Air, samples: u32, desk: Desk) -> Self {
        let step = Vec3::from_array(air.step);
        let sides = [Vec3::ZERO, Vec3::Y, Vec3::NEG_Y, Vec3::X, Vec3::NEG_X, Vec3::Z, Vec3::NEG_Z];
        let spots = (0..air.count()).flat_map(|i| sides.map(|s| Vec3::from_array(air.place(i)) + s * step * ASIDE));
        Self { walk: Walk::new(rows(spots), LOOK, 0), air, desk, looking: true, valid: vec![], samples: samples * MORE, inside: 0, moved: 0 }
    }
    /// Give each probe the first place that is free, or the best of them.
    fn settle(&mut self) {
        let least = 0.1 * self.air.step.iter().fold(f32::MAX, |a, b| a.min(*b));
        let mut spots = Vec::with_capacity(self.air.count());
        for (looked, asked) in self.walk.done.chunks_exact(7 * WIDTH).zip(self.walk.rows.chunks_exact(7 * WIDTH)) {
            let looks: Vec<_> = looked.chunks_exact(WIDTH).map(look).collect();
            let free = looks.iter().position(|l| l.0 < 0.02 && l.1 > least);
            let pick = free.unwrap_or_else(|| (0..7).min_by(|&a, &b| looks[a].0.total_cmp(&looks[b].0).then(looks[b].1.total_cmp(&looks[a].1))).unwrap());
            let valid = looks[pick].0 < 0.25;
            self.inside += u32::from(!valid);
            self.moved += u32::from(valid && pick > 0);
            self.valid.push(valid);
            spots.push(at(&asked[pick * WIDTH..]));
        }
        self.walk = Walk::new(rows(spots.into_iter()), self.samples, u32::MAX);
        self.looking = false;
    }
}
impl Extra for Run {
    fn work(&mut self) -> (&Desk, &mut Walk) {
        (&self.desk, &mut self.walk)
    }
    fn area(&self) -> u64 {
        self.air.count() as u64 * u64::from(MORE)
    }
    fn share(&self) -> f64 {
        if self.looking { 0. } else { self.walk.share() }
    }
    fn turn(&mut self, report: &mut Value, ready: &mut Vec<Finished>) -> bool {
        if self.looking {
            self.settle();
            return true;
        }
        let rows = self.walk.done.chunks_exact(WIDTH).zip(self.walk.rows.chunks_exact(WIDTH));
        let texels = rows.zip(&self.valid).flat_map(|((sums, asked), valid)| pack(sums, at(asked), *valid)).collect();
        ready.push(Finished { place: 0, size: [PROBE as u32, self.air.count() as u32], texels });
        report["probes"] = json!({"count": self.air.count(), "spacing": self.air.step, "moved": self.moved, "inside": self.inside, "samples": self.samples});
        false
    }
}
/// The share of rays that met the inside of something, and how near the
/// nearest wall is along the axes.
fn look(r: &[f32]) -> (f32, f32) {
    let (plus, minus) = distances(r, 20);
    (r[3] / r[7].max(1.), plus.min(minus).min_element())
}
/// Mean over the rays around each half axis.
fn distances(r: &[f32], at: usize) -> (Vec3, Vec3) {
    let ahead = vec3(r[11], r[15], r[19]).max(Vec3::splat(1e-5));
    let back = vec3(r[23], r[27], r[31]).max(Vec3::splat(1e-5));
    (Vec3::from_slice(&r[at..]) / ahead, Vec3::from_slice(&r[at + 4..]) / back)
}
/// A probe as `Probe` in light.wgsl has it.
fn pack(r: &[f32], at: Vec3, valid: bool) -> [u32; PROBE] {
    let n = r[7].max(1.);
    let light = Vec3::from_slice(&r[4..]) / n;
    // For each colour how far it leans along x, y and z.
    let lean = [8, 12, 16].map(|k| Vec3::from_slice(&r[k..]) * LEAN / n);
    // Match probe_balance.
    let high = r[35] / n / again::brightness(light.to_array()).max(1e-6);
    let balance = (high.clamp(-0.5, 1.) * 2047.).round() as i32 as u32;
    let along = |axis: usize| lean.map(|l| l[axis]);
    let (x, y, z) = (along(0), along(1), along(2));
    let ((p, m), (p2, m2)) = (distances(r, 20), distances(r, 28));
    let two = |a: f32, b: f32| [a, b].map(|v| u32::from(half::f16::from_f32(v.clamp(-65000., 65000.)).to_bits())).into_iter().rev().fold(0, |w, v| w << 16 | v);
    [
        at.x.to_bits(), at.y.to_bits(), at.z.to_bits(), u32::from(valid) | (n as u32).min(1023) << 1 | balance << 20,
        two(light.x, light.y), two(light.z, z[0]), two(x[0], x[1]), two(x[2], z[1]),
        two(y[0], y[1]), two(y[2], z[2]), two(p.x, p.y), two(p.z, m.x),
        two(m.y, m.z), two(p2.x, p2.y), two(p2.z, m2.x), two(m2.y, m2.z),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn probes_fill_the_box_and_stay_within_their_number() {
        let air = fill(vec3(-3., 0., -3.), vec3(3., 5., 3.), 1.);
        assert_eq!((air.dims, air.step), ([7, 6, 7], [1.; 3]));
        let far = fill(Vec3::splat(-200.), Vec3::splat(200.), 1.);
        assert!(far.count() <= MOST && far.count() > MOST / 2 && far.check().is_ok(), "{far:?}");
        let last = far.place(far.count() - 1);
        assert!(last.iter().all(|v| (v - 200.).abs() < 0.01), "{last:?}");
    }
}
