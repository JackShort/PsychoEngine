//! What the level's reflection volumes show: cube pictures from the middle of
//! each, traced once and made rougher level by level, for polished surfaces.
//! Shader: `path_mirror` in path_bake.wgsl, read by `baked_mirror` in
//! baked.wgsl.
use super::walk::{Desk, Extra, Walk};
use super::*;
use art::{Vec3, vec3, visual::light::Mirror};

/// Words of a texel under way, in fours: match PM_WORDS.
pub(super) const WORDS: usize = 2;
const WIDTH: usize = WORDS * 4;
/// The roughness of the last level: match `baked_mirror`.
const ROUGHEST: f32 = 0.7;
/// Directions that a texel of a rough level takes its light from.
const TAPS: u32 = 128;
/// One texel in this many is compared with the picture of the last bake. No
/// divisor of a side, so that they lie across the faces.
const LOOK: u32 = 13;
/// As many as the layers of an array hold on every device.
const MOST: usize = 256 / 6;
/// All volumes together stay below this, with smaller faces if need be.
const BYTES: usize = 32 << 20;

/// Pictures for the volumes of an environment. The second is why there are none.
pub(super) fn plan(volumes: &[world::reflections::ReflectionProbe], edge: u32) -> (Option<Mirror>, Option<String>) {
    if volumes.is_empty() || edge == 0 {
        return (None, None);
    }
    if volumes.len() > MOST {
        return (None, Some(format!("the level has {} reflection volumes, and a bake holds {MOST}", volumes.len())));
    }
    let mut out = Mirror { side: edge, levels: 0, captures: volumes.iter().map(|v| v.origin().to_array()).collect() };
    loop {
        out.levels = out.side.ilog2() - 1;
        if out.texels() * 4 <= BYTES || out.side <= 16 {
            return (Some(out), None);
        }
        out.side /= 2;
    }
}

pub(super) struct Run {
    mirror: Mirror,
    desk: Desk,
    walk: Walk,
    /// The volumes still to trace, first the one under way.
    left: Vec<usize>,
    /// Pictures of the last bake that may still be right, by their volume.
    known: BTreeMap<usize, Vec<u32>>,
    looking: bool,
    kept: usize,
    count: usize,
    samples: u32,
    /// Volumes that look out from inside of something.
    inside: Vec<usize>,
}
impl Run {
    pub fn new(mirror: Mirror, left: Vec<usize>, samples: u32, desk: Desk, known: &mut BTreeMap<u32, Finished>) -> Self {
        let known = left.iter().filter_map(|&v| Some((v, known.remove(&(1 + v as u32)).filter(|f| f.texels.len() == mirror.each())?.texels))).collect();
        let mut out = Self { count: left.len(), walk: Walk::new(vec![], samples, 0), mirror, desk, left, known, looking: false, kept: 0, samples, inside: vec![] };
        out.next();
        out
    }
    /// Begin with the first volume that is left. Returns whether there is one.
    fn next(&mut self) -> bool {
        let Some(volume) = self.left.first() else { return false };
        self.looking = self.known.contains_key(volume);
        self.walk = Walk::new(rows(&self.mirror, *volume, if self.looking { LOOK } else { 1 }), self.samples, u32::MAX);
        true
    }
    /// Whether the picture of the last bake shows what rays find now.
    fn holds(&self, picture: &[u32]) -> bool {
        let side = self.mirror.side;
        let found: Vec<again::Found> = self.walk.done.chunks_exact(WIDTH).enumerate().map(|(i, r)| {
            let texel = i as u32 * LOOK + LOOK / 2;
            let was = light::unpack(picture[texel as usize]);
            // Faces one below the other.
            again::Found { at: [texel % side, texel / side], more: [0, 1, 2].map(|k| r[4 + k] / r[7].max(1.) - was[k]), was: again::brightness(was), error: again::brightness(was) * 0.3 }
        }).collect();
        !again::changed(&found, [side, side * 6]).contains(&true)
    }
}
/// One direction in `every` of a picture.
fn rows(mirror: &Mirror, volume: usize, every: u32) -> Vec<f32> {
    let [x, y, z] = mirror.captures[volume];
    let side = mirror.side;
    (0..6 * side * side / every).map(|i| i * every + every / 2).flat_map(|i| [x, y, z, f32::from_bits(i / (side * side) | (i % side) << 3 | (i / side % side) << 13 | side.ilog2() << 23), 0., 0., 0., 0.]).collect()
}
impl Extra for Run {
    fn work(&mut self) -> (&Desk, &mut Walk) {
        (&self.desk, &mut self.walk)
    }
    fn area(&self) -> u64 {
        (self.count * self.mirror.level(0)) as u64
    }
    fn share(&self) -> f64 {
        (self.count as f64 - self.left.len() as f64 + self.walk.share()) / self.count as f64
    }
    fn turn(&mut self, report: &mut Value, ready: &mut Vec<Finished>) -> bool {
        if self.looking {
            let picture = self.known.remove(&self.left[0]).unwrap();
            if self.holds(&picture) {
                ready.push(Finished { place: 1 + self.left.remove(0) as u32, size: [6, picture.len() as u32 / 6], texels: picture });
                self.kept += 1;
            }
            return self.next() || self.over(report);
        }
        let volume = self.left.remove(0);
        let mut seen = 0.;
        let cube: Vec<Vec3> = self
            .walk
            .done
            .chunks_exact(WIDTH)
            .map(|r| {
                seen += r[7];
                vec3(r[4], r[5], r[6]) / r[7].max(1.)
            })
            .collect();
        if seen < 0.5 * self.samples as f32 * cube.len() as f32 {
            self.inside.push(volume);
        }
        let texels: Vec<u32> = levels(cube, self.mirror.side, self.mirror.levels).into_iter().map(|c| light::pack(c.to_array())).collect();
        ready.push(Finished { place: 1 + volume as u32, size: [6, texels.len() as u32 / 6], texels });
        self.next() || self.over(report)
    }
}
impl Run {
    fn over(&self, report: &mut Value) -> bool {
        report["reflections"] = json!({"volumes": self.mirror.captures.len(), "side": self.mirror.side, "levels": self.mirror.levels, "traced": self.count - self.kept, "inside": self.inside});
        false
    }
}

/// The direction of a place on a face, both from -1 to 1, as the graphics
/// card has it: +X, -X, +Y, -Y, +Z, -Z.
fn direction(face: usize, [x, y]: [f32; 2]) -> Vec3 {
    match face {
        0 => vec3(1., -y, -x),
        1 => vec3(-1., -y, x),
        2 => vec3(x, 1., y),
        3 => vec3(x, -1., -y),
        4 => vec3(x, -y, 1.),
        _ => vec3(-x, -y, -1.),
    }
}
fn place(d: Vec3) -> (usize, [f32; 2]) {
    let a = d.abs();
    let axis = if a.x >= a.y && a.x >= a.z { 0 } else { 2 - usize::from(a.y >= a.z) };
    let (face, m) = (axis * 2 + usize::from(d[axis] < 0.), a[axis].max(1e-20));
    let p = match face {
        0 => [-d.z, -d.y],
        1 => [d.z, -d.y],
        2 => [d.x, d.z],
        3 => [d.x, -d.z],
        4 => [d.x, -d.y],
        _ => [-d.x, -d.y],
    };
    (face, p.map(|v| v / m))
}
fn center(side: usize, i: usize) -> Vec3 {
    direction(i / (side * side), [i % side, i / side % side].map(|v| (v as f32 + 0.5) * 2. / side as f32 - 1.)).normalize()
}
/// The mean of two by two texels.
fn half(from: &[Vec3], side: usize) -> Vec<Vec3> {
    let small = side / 2;
    let at = |i: usize, x: usize, y: usize| from[(i / (small * small) * side + i / small % small * 2 + y) * side + i % small * 2 + x];
    (0..6 * small * small).map(|i| (at(i, 0, 0) + at(i, 1, 0) + at(i, 0, 1) + at(i, 1, 1)) * 0.25).collect()
}
fn sample(from: &[Vec3], side: usize, d: Vec3) -> Vec3 {
    let (face, p) = place(d);
    let [x, y] = p.map(|v| ((v + 1.) * 0.5 * side as f32 - 0.5).clamp(0., side as f32 - 1.));
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(side - 1), (y0 + 1).min(side - 1));
    let at = |x: usize, y: usize| from[(face * side + y) * side + x];
    at(x0, y0).lerp(at(x1, y0), x.fract()).lerp(at(x0, y1).lerp(at(x1, y1), x.fract()), y.fract())
}
/// The picture and rougher copies of it, one after the other: what a surface
/// that is looked at from straight above mirrors around each direction.
fn levels(first: Vec<Vec3>, side: u32, count: u32) -> Vec<Vec3> {
    let side = side as usize;
    let mut chain = vec![first];
    while side >> chain.len() > 0 {
        chain.push(half(chain.last().unwrap(), side >> (chain.len() - 1)));
    }
    let mut out = chain[0].clone();
    for l in 1..count {
        let alpha = (ROUGHEST * l as f32 / (count - 1) as f32).powi(2);
        // Half vectors by how many tiny mirrors look that way.
        let taps: Vec<(Vec3, usize)> = (0..TAPS)
            .filter_map(|i| {
                let (u, v) = ((i as f32 + 0.5) / TAPS as f32, i.reverse_bits() as f32 / 2f32.powi(32));
                let c2 = (1. - u) / (1. + (alpha * alpha - 1.) * u);
                let (c, s) = (c2.sqrt(), (1. - c2).max(0.).sqrt());
                let (sin, cos) = (v * std::f32::consts::TAU).sin_cos();
                let to = vec3(2. * c * s * cos, 2. * c * s * sin, 2. * c2 - 1.);
                let density = alpha * alpha / (std::f32::consts::PI * (c2 * (alpha * alpha - 1.) + 1.).powi(2)) * 0.25;
                // Each stands for a patch of sky, and reads the level whose texels are as large.
                let texels = 6. * (side * side) as f32 / (4. * std::f32::consts::PI * TAPS as f32 * density);
                (to.z > 0.).then(|| (to, (0.5 * texels.log2() + 0.5).clamp(0., (chain.len() - 1) as f32) as usize))
            })
            .collect();
        let own = side >> l;
        out.extend((0..6 * own * own).map(|i| {
            let n = center(own, i);
            let (a, b) = n.any_orthonormal_pair();
            let (sum, weight) = taps.iter().fold((Vec3::ZERO, 0.), |(sum, weight), (t, level)| (sum + sample(&chain[*level], side >> level, a * t.x + b * t.y + n * t.z) * t.z, weight + t.z));
            sum / weight
        }));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_place_on_a_cube_comes_back() {
        for i in 0..6 * 64 {
            let d = center(8, i);
            let (face, p) = place(d);
            assert_eq!(face, i / 64);
            assert!(direction(face, p).normalize().distance(d) < 1e-5);
        }
    }
    #[test]
    fn rougher_levels_spread_light_and_lose_none() {
        let sky = |f: &dyn Fn(Vec3) -> f32| (0..6 * 32 * 32).map(|i| Vec3::splat(f(center(32, i)))).collect::<Vec<_>>();
        let count = 4;
        let even = levels(sky(&|_| 2.), 32, count);
        assert_eq!(even.len(), Mirror { side: 32, levels: count, captures: vec![[0.; 3]] }.texels());
        assert!(even.iter().all(|c| (c.x - 2.).abs() < 1e-4));
        // A spot straight up grows dimmer and wider.
        let spot = levels(sky(&|d| if d.y > 0.98 { 10. } else { 0. }), 32, count);
        let mut at = 0;
        let mut last = f32::MAX;
        for l in 0..count {
            let side = 32usize >> l;
            let level = &spot[at..at + 6 * side * side];
            let (up, tilted) = (sample(level, side, Vec3::Y).x, sample(level, side, vec3(0.5, 1., 0.)).x);
            assert!(up < last * 1.001 && (l == 0) == (tilted == 0.), "level {l}: {up} above, {tilted} beside");
            (at, last) = (at + level.len(), up);
        }
        assert!(last < 6.);
    }
}
