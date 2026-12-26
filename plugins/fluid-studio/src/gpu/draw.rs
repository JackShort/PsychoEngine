//! Pictures of a [`Volume`]: smoke and fire on a plain stage, or what one of
//! its fields holds. It reads the volume as files keep it and nothing of the
//! simulator, so a picture never depends on how the volume came about.
use super::{
    device::{Gpu, Kernel, ROW, Res},
    solver::packed,
};
use crate::{
    doc::{Doc, Shape, Stage},
    mesh::{Field, Stand},
    order::{Camera, Channel, RINGS, Range},
    volume::{self, CELLS, EDGE, Volume},
};
use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use half::f16;
use wgpu::Buffer;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// The number at the top of the scale. 0 for the camera's picture.
    pub most: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct View {
    eye: [f32; 4],
    right: [f32; 4],
    up: [f32; 4],
    ahead: [f32; 4],
    low: [f32; 4],
    size: [i32; 4],
    range_low: [f32; 4],
    range_high: [f32; 4],
    sun: [f32; 4],
    sunlight: [f32; 4],
    zenith: [f32; 4],
    horizon: [f32; 4],
    smoke: [f32; 4],
    fire: [f32; 4],
    frame: [u32; 4],
    lines: [f32; 4],
    sky: [f32; 4],
    back: [f32; 4],
    detail: [f32; 4],
    turns: [f32; 4],
    flames: [f32; 4],
}
#[repr(C)]
#[derive(Clone, Copy, Default, Pod, Zeroable)]
struct Lamp {
    at: [f32; 4],
    power: [f32; 4],
}

const SAMPLES: u32 = 8;
/// A film plays the same grain again and again, so it has less of it.
const FILM_SAMPLES: u32 = 32;
/// Bounces of light between smoke and smoke. Odd, so that the last one ends
/// in the buffer that pictures read.
const ROUNDS: u32 = 9;
/// Rows drawn at once, so that the machine stays usable.
const ROWS: u32 = 128;
/// Places in the table of bricks at most.
const PLACES: i64 = 1 << 26;

/// Where the light comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lamps {
    /// As the recipe's look says.
    Stage,
    /// For sheets of gas: a red sun left of a camera at this azimuth, or to
    /// its right, and a blue sky, each of strength 1, on smoke as bright as the recipe's but
    /// without its hue. So one picture tells how much of either reaches the gas.
    Beside { azimuth: f32, right: bool },
    /// Nothing but its own fire, on smoke of the recipe's color.
    Fire,
}
impl Lamps {
    pub fn of(channel: Channel, camera: &Camera) -> Self {
        match channel {
            Channel::Gas | Channel::Light => Self::Beside { azimuth: camera.azimuth, right: camera.right },
            Channel::Glow => Self::Fire,
            _ => Self::Stage,
        }
    }
}
struct Light {
    sun: Vec3,
    sunlight: Vec3,
    zenith: Vec3,
    horizon: Vec3,
    /// Brightness of a black body at 1900 K beside white paper in the sun of
    /// the day stage.
    fire: f32,
    /// How bright the sky behind the stage is, beside the light it gives.
    back: f32,
}
fn light(stage: Stage) -> Light {
    match stage {
        Stage::Day => Light { sun: Vec3::new(0.8, 0.65, 0.05), sunlight: Vec3::new(4.2, 3.9, 3.45), zenith: Vec3::new(0.04, 0.08, 0.18), horizon: Vec3::new(0.11, 0.15, 0.2), fire: 1.6, back: 0.8 },
        Stage::Dusk => Light { sun: Vec3::new(0.8, 0.35, 0.3), sunlight: Vec3::new(0.3, 0.24, 0.2), zenith: Vec3::new(0.018, 0.026, 0.05), horizon: Vec3::new(0.07, 0.066, 0.075), fire: 3., back: 0.6 },
        Stage::Night => Light { sun: Vec3::new(-0.4, 0.8, 0.4), sunlight: Vec3::new(0.02, 0.025, 0.035), zenith: Vec3::new(0.002, 0.003, 0.007), horizon: Vec3::new(0.007, 0.008, 0.012), fire: 3., back: 1. },
    }
}
/// The stage for a recipe that names none: fire shows in the dusk.
pub fn stage(doc: &Doc) -> Stage {
    doc.look.stage.unwrap_or(if doc.burns() { Stage::Dusk } else { Stage::Day })
}

/// The share of light that a bit of smoke throws back, for the color that
/// thick smoke of it has (Kulla and Conty 2017).
fn whiteness(color: f32) -> f32 {
    let a = color.clamp(0., 0.999);
    1. - (-5.09406 * a + 2.61188 * a * a - 4.31805 * a * a * a).exp()
}

/// What a metre of gas sends out.
pub(super) fn flames(bodies: &[[f32; 4]], doc: &Doc) -> impl Fn([f32; 4]) -> Vec3 {
    let dark = 1. - doc.look.smoke.map(whiteness).iter().sum::<f32>() / 3.;
    let (hotter, density) = (doc.look.warmer + doc.air - 500., doc.look.density);
    move |g| {
        if g[1] < 250. {
            return Vec3::ZERO;
        }
        // Forty kelvin make half as much light again, so the table alone is too coarse.
        let x = ((g[1] + hotter) / 40.).clamp(0., 254.99);
        let [a, b] = [0, 1].map(|k| Vec3::from_slice(&bodies[x as usize + k]));
        a.lerp(b, x.fract()) * density * (g[3] + g[0] * dark)
    }
}
/// Light that leaves the gas from each cell, as strong as a lamp's of so many
/// watts for each steradian: the mean to the four sides, as that is what gets to
/// the floor around. Gas before it hides some, so thick fire shines with its outside
/// alone.
pub(super) fn sent(v: &Volume, density: f32, glow: impl Fn([f32; 4]) -> Vec3) -> Vec<Vec3> {
    const STEPS: [usize; 3] = [1, EDGE as usize, (EDGE * EDGE) as usize];
    let mut out = vec![Vec3::ZERO; v.gas.len()];
    if v.most.iter().all(|m| m[1] <= 250.) {
        return out;
    }
    let mut order: Vec<usize> = (0..v.places.len()).filter(|b| v.most[*b][0] + v.most[*b][3] > 0.).collect();
    for (axis, far) in [(0, false), (0, true), (2, false), (2, true)] {
        let (across, along) = ((axis + 1) % 3, (axis + 2) % 3);
        order.sort_by_key(|&b| if far { -v.places[b][axis] } else { v.places[b][axis] });
        // What gets through so far, for each row of cells.
        let mut left = std::collections::HashMap::<[i32; 2], [f32; 64]>::new();
        for &b in &order {
            let clear = left.entry([v.places[b][across], v.places[b][along]]).or_insert([1.; 64]);
            for (row, clear) in clear.iter_mut().enumerate() {
                let first = b * CELLS + row % 8 * STEPS[across] + row / 8 * STEPS[along];
                for n in 0..8 {
                    let i = first + if far { 7 - n } else { n } * STEPS[axis];
                    let g = v.gas[i].map(f16::to_f32);
                    let thick = density * (g[0] + g[3]);
                    if thick > 1e-4 {
                        let passes = (-thick * v.cell).exp();
                        out[i] += glow(g) * (*clear * (1. - passes) / thick);
                        *clear *= passes;
                    }
                }
            }
        }
    }
    out.iter_mut().for_each(|light| *light *= v.cell * v.cell / 4.);
    out
}

/// Linear sRGB of a black body, 1 in brightness at 1900 K. Planck's law with
/// the color matching functions of Wyman, Sloan and Shirley 2013.
pub fn black_body(kelvin: f64) -> [f64; 3] {
    let lobe = |x: f64, m: f64, a: f64, b: f64| (-0.5 * ((x - m) * if x < m { a } else { b }).powi(2)).exp();
    let xyz = |t: f64| {
        let mut sum = [0f64; 3];
        for n in 0..95 {
            let l = 360. + 5. * f64::from(n);
            let power = 1. / ((l * 1e-3).powi(5) * ((14387.77 / (l * 1e-3) / t).exp() - 1.));
            sum[0] += power * (0.362 * lobe(l, 442., 0.0624, 0.0374) + 1.056 * lobe(l, 599.8, 0.0264, 0.0323) - 0.065 * lobe(l, 501.1, 0.0490, 0.0382));
            sum[1] += power * (0.821 * lobe(l, 568.8, 0.0213, 0.0247) + 0.286 * lobe(l, 530.9, 0.0613, 0.0322));
            sum[2] += power * (1.217 * lobe(l, 437., 0.0845, 0.0278) + 0.681 * lobe(l, 459., 0.0385, 0.0725));
        }
        sum
    };
    let one = xyz(1900.)[1];
    let [x, y, z] = xyz(kelvin).map(|v| v / one);
    [3.2406 * x - 1.5372 * y - 0.4986 * z, -0.9689 * x + 1.8758 * y + 0.0415 * z, 0.0557 * x - 0.204 * y + 1.057 * z].map(|v| v.max(0.))
}
pub(super) fn bodies() -> Vec<[f32; 4]> {
    (0..256)
        .map(|i| {
            let [r, g, b] = black_body(500. + 40. * f64::from(i));
            [r as f32, g as f32, b as f32, 0.]
        })
        .collect()
}

pub struct Painter<'a> {
    gpu: &'a Gpu,
    sun_depth: Kernel,
    gather: Kernel,
    even: Kernel,
    fill: Kernel,
    soften: Kernel,
    bend: Kernel,
    sharp: Kernel,
    draw: Kernel,
    /// The tile of bumps, once a picture needs it.
    bumps: std::cell::OnceCell<Vec<f32>>,
    bodies: Vec<[f32; 4]>,
}
/// A volume on the card with its light worked out.
pub struct Scene {
    table: Buffer,
    most: Buffer,
    gas: Buffer,
    motion: Buffer,
    shade: Buffer,
    around: Buffer,
    bent: Buffer,
    /// Same for all scenes, but here they come again with a scene that lost work.
    body: Buffer,
    bumps: Buffer,
    lamps: Buffer,
    things: Buffer,
    fields: Buffer,
    view: View,
    /// The top of the scale for each channel.
    tops: [f32; 10],
    heat: f32,
}

impl<'a> Painter<'a> {
    pub fn new(gpu: &'a Gpu) -> Res<Self> {
        let (look, glow) = (include_str!("../shaders/look.wgsl"), include_str!("../shaders/glow.wgsl"));
        let light = [look, include_str!("../shaders/light.wgsl"), glow].concat();
        let draw = [look, include_str!("../shaders/things.wgsl"), include_str!("../shaders/model.wgsl"), include_str!("../shaders/draw.wgsl"), include_str!("../shaders/fine.wgsl"), glow].concat();
        let skin = [look, include_str!("../shaders/skin.wgsl")].concat();
        let bodies = bodies();
        let out = Self {
            gpu,
            sun_depth: gpu.kernel("sun depth", &light, "sun_depth", "urrrrwrwr"),
            gather: gpu.kernel("gather", &light, "gather", "urrrrwrwr"),
            even: gpu.kernel("even", &[look, include_str!("../shaders/even.wgsl")].concat(), "even", "urrrrw"),
            fill: gpu.kernel("fill", &skin, "fill", "urrrrrwrw"),
            soften: gpu.kernel("soften", &skin, "soften", "urrrrrwrw"),
            bend: gpu.kernel("bend", &skin, "bend", "urrrrrwrw"),
            sharp: gpu.kernel("sharp", &[look, include_str!("../shaders/sharp.wgsl")].concat(), "sharp", "urrrrrw"),
            draw: gpu.kernel("draw", &draw, "draw", "urrrrrrrrrwrrr"),
            bumps: std::cell::OnceCell::new(),
            bodies,
        };
        gpu.check()?;
        Ok(out)
    }

    pub fn scene(&self, doc: &Doc, v: &Volume, range: Range, lamps: Lamps) -> Res<Scene> {
        let gpu = self.gpu;
        let (min, size) = volume::bounds(v.places.iter().copied()).unwrap_or(([0; 3], [1; 3]));
        if size.iter().map(|&s| i64::from(s)).product::<i64>() > PLACES {
            return Err("the smoke is spread too far to draw in one picture".into());
        }
        let mut table = vec![0u32; size.iter().map(|&s| s as usize).product()];
        let mut list = vec![];
        for (i, p) in v.places.iter().enumerate() {
            let q: [i32; 3] = std::array::from_fn(|k| p[k] - min[k]);
            table[(q[0] + size[0] * (q[1] + size[1] * q[2])) as usize] = i as u32 + 1;
            list.push([q[0], q[1], q[2], 0]);
        }
        let bricks = v.places.len().max(1);
        let mut at = light(stage(doc));
        let mut color = doc.look.smoke;
        if let Lamps::Beside { azimuth, right } = lamps {
            // A little above and before the camera, so that the lit side shows.
            let a = azimuth.to_radians();
            let (left, near) = (Vec3::new(a.cos(), 0., a.sin()), Vec3::new(a.sin(), 0., -a.cos()));
            at = Light { sun: left * if right { -0.8 } else { 0.8 } + near * 0.35 + Vec3::Y * 0.5, sunlight: Vec3::X, zenith: Vec3::Z, horizon: Vec3::Z, fire: 0., back: 0. };
            // Dark smoke swallows light at every bounce and so keeps deep shade,
            // where white smoke lights up its own.
            color = [color.iter().sum::<f32>() / 3.; 3];
        }
        if lamps == Lamps::Fire {
            at = Light { sunlight: Vec3::ZERO, zenith: Vec3::ZERO, horizon: Vec3::ZERO, fire: 1., back: 0., ..at };
        }
        let (things, fields) = things(doc, v)?;
        let edge = v.cell * EDGE as f32;
        let low = Vec3::from(v.origin) + Vec3::from(min.map(|x| x as f32)) * edge;
        let (lo, hi) = (Vec3::from(range.0), Vec3::from(range.1));
        let round = ((hi - lo).length() * 0.5).max(v.cell);
        let fires = if at.fire > 0. && lamps == Lamps::Stage { self.lamps(doc, v, at.fire * doc.look.glow) } else { vec![] };
        // Lines at a round number of metres, about eight across the stage.
        let every = 10f32.powf((round / 2.).log10().floor());
        let every = [1., 2., 5., 10.].map(|m| m * every).into_iter().find(|m| *m >= round / 4.).unwrap_or(every);
        let detail = doc.detail.as_ref().filter(|d| (d.depth > 0. || d.crisp > 0.) && !v.drift.is_empty());
        let view = View {
            eye: [0.; 4],
            right: [0.; 4],
            up: [0.; 4],
            ahead: [0.; 4],
            low: low.extend(v.cell).to_array(),
            size: [size[0], size[1], size[2], doc.colliders.len() as i32],
            range_low: lo.extend(doc.ground.unwrap_or(0.)).to_array(),
            range_high: hi.extend(f32::from(u8::from(doc.ground.is_some() && lamps == Lamps::Stage))).to_array(),
            sun: at.sun.normalize().extend(0.55).to_array(),
            sunlight: at.sunlight.extend(0.).to_array(),
            zenith: at.zenith.extend(0.).to_array(),
            horizon: at.horizon.extend(0.).to_array(),
            smoke: Vec3::from(color.map(whiteness)).extend(doc.look.density).to_array(),
            fire: [at.fire * doc.look.glow, doc.look.warmer, doc.air, doc.look.exposure],
            frame: [0; 4],
            lines: [every, 0., round, fires.len() as f32],
            // A sheet is lit by its scene, which has a ground of its own.
            sky: if lamps == Lamps::Stage { [1., 1., 1., 0.3] } else { [0., 0., 1., 0.25] },
            back: [at.back, at.back, at.back, 0.4],
            detail: detail.map_or([0.; 4], |d| [d.size, d.size * d.depth / v.cell, d.rough, d.crisp]),
            turns: [v.turns[0], v.turns[1], 0.25 * 0.56 / (soft(detail.map_or(0., |d| d.size * d.depth / v.cell)) as f32).sqrt(), 0.],
            flames: detail.map_or([0.; 4], |d| [d.licks, d.cracks, 0., 0.]),
        };
        let top = |k: usize| v.most.iter().map(|m| m[k]).fold(0f32, f32::max);
        let still: [f16; 4] = [f16::ZERO; 4];
        let fast = v.motion.iter().map(|m| Vec3::new(m[0].to_f32(), m[1].to_f32(), m[2].to_f32()).length()).fold(0f32, f32::max);
        let turning = v.motion.iter().map(|m| m[3].to_f32()).fold(0f32, f32::max);
        let of = |name, cells: &[[f16; 4]]| if cells.is_empty() { gpu.filled(name, &[still; CELLS]) } else { gpu.filled(name, cells) };
        let mut scene = Scene {
            table: gpu.filled("table", &table),
            most: gpu.filled("most", &if v.most.is_empty() { vec![[0f32; 4]] } else { v.most.clone() }),
            gas: of("gas", &v.gas),
            motion: of("motion", &v.motion),
            shade: gpu.buffer("shade", (bricks * CELLS * 4) as u64),
            around: gpu.buffer("around", (bricks * 64 * 16) as u64),
            bent: gpu.buffer("bent", if detail.is_some() { (bricks * 64 * 48) as u64 } else { 16 }),
            body: gpu.filled("black bodies", &self.bodies),
            bumps: if detail.is_some_and(|d| d.size > 0.) { gpu.filled("bumps", self.bumps.get_or_init(super::noise::bumps)) } else { gpu.buffer("no bumps", 16) },
            lamps: gpu.filled("lamps", &if fires.is_empty() { vec![Lamp::default()] } else { fires.clone() }),
            things: gpu.filled("things", &things),
            fields: gpu.filled("fields", &fields),
            view,
            tops: [0., top(0) * round * 0.5, top(1), top(2), fast, turning, top(0), 0., 0., 0.].map(|t: f32| t.max(1e-6)),
            heat: top(1),
        };
        if v.places.is_empty() {
            gpu.fetch(&[])?;
            return Ok(scene);
        }
        let set = gpu.uniform(&scene.view);
        let list = gpu.filled("list", &list);
        let groups = [(bricks as u32).min(ROW), (bricks as u32).div_ceil(ROW)];
        let mut lit = scene.gas.clone();
        if detail.is_some() {
            let rounder = gpu.buffer("gas, rounder", (bricks * CELLS * 8) as u64);
            let mut w = gpu.work();
            w.run(&self.even, &[&set, &scene.table, &scene.most, &scene.gas, &list, &rounder], [groups[0], groups[1], 2]);
            w.go();
            scene.gas = rounder;
            self.bend(&scene, &list, &v.drift, groups);
            lit = gpu.buffer("gas, sharper", (bricks * CELLS * 8) as u64);
            let mut w = gpu.work();
            w.run(&self.sharp, &[&set, &scene.table, &scene.most, &scene.gas, &list, &scene.bent, &lit], [groups[0], groups[1], 2]);
            w.go();
        }
        let nothing = gpu.buffer("around, before", (bricks * 64 * 16) as u64);
        let spare = gpu.buffer("around, next", 16);
        let mut w = gpu.work();
        w.run(&self.sun_depth, &[&set, &scene.table, &scene.most, &lit, &list, &scene.shade, &nothing, &spare, &scene.body], [groups[0], groups[1], 2]);
        w.go();
        // Each round adds a bounce. White smoke needs many of them.
        for round in 0..ROUNDS {
            let mut view = scene.view;
            view.frame[2] = round;
            let set = gpu.uniform(&view);
            let (from, to) = if round % 2 == 0 { (&nothing, &scene.around) } else { (&scene.around, &nothing) };
            let mut w = gpu.work();
            w.run(&self.gather, &[&set, &scene.table, &scene.most, &lit, &list, &scene.shade, from, to, &scene.body], [groups[0], groups[1], 1]);
            w.go();
            gpu.fetch(&[])?;
        }
        if !fires.is_empty() {
            let drawn = self.scene(doc, v, range, Lamps::Fire)?;
            let mut fires = self.as_bright_as_drawn(&drawn, at.fire, fires)?;
            if doc.ground.is_some() {
                self.shaded(doc, v, &mut fires)?;
            }
            scene.lamps = gpu.filled("lamps", &fires);
        }
        Ok(scene)
    }

    /// Lamps that together give as much light as the drawn fire: that is hotter in its
    /// heads and sharper at its edges than the cells, and smoke throws much of a blast's
    /// light back. `scene` has no other light than the fire, and `fire` is its brightness.
    fn as_bright_as_drawn(&self, scene: &Scene, fire: f32, mut lamps: Vec<Lamp>) -> Res<Vec<Lamp>> {
        const EDGE: u32 = 96;
        let view = &scene.view;
        let (lo, hi) = (Vec3::from_slice(&view.low), Vec3::from_slice(&view.low) + Vec3::from_slice(&view.size.map(|n| n as f32)) * view.low[3] * 8.);
        let wide = (hi - lo).length();
        let mut drawn = Vec3::ZERO;
        for azimuth in [0., 90.] {
            let camera = Camera { azimuth, elevation: 0., zoom: 1., at: Some(((lo + hi) * 0.5).to_array()), span: Some([wide; 2]), hide: false, right: false, width: EDGE, height: EDGE };
            let light = self.numbers(scene, &camera, Channel::Glow)?.iter().map(|p| Vec3::from_slice(p)).sum::<Vec3>();
            drawn += light * fire * (wide / EDGE as f32).powi(2) / 2.;
        }
        let all = lamps.iter().map(|l| Vec3::from_slice(&l.power)).sum::<Vec3>();
        let more = drawn / all.max(Vec3::splat(1e-9));
        lamps.iter_mut().for_each(|l| (0..3).for_each(|k| l.power[k] *= more[k]));
        Ok(lamps)
    }

    /// Lamps know nothing of the soot below the flames or of logs in them. So they
    /// get weaker until the floor around has what [`super::ground`] finds, on average:
    /// a log gives no shadow of its own.
    fn shaded(&self, doc: &Doc, v: &Volume, lamps: &mut [Lamp]) -> Res<()> {
        let lum = |c: Vec3| c.dot(Vec3::new(0.2126, 0.7152, 0.0722));
        let floor = doc.ground.unwrap_or(0.);
        let all: f32 = lamps.iter().map(|l| lum(Vec3::from_slice(&l.power))).sum();
        if all <= 0. {
            return Ok(());
        }
        let middle = lamps.iter().map(|l| Vec3::from_slice(&l.at) * lum(Vec3::from_slice(&l.power))).sum::<Vec3>() / all;
        let wide = lamps.iter().map(|l| (Vec3::from_slice(&l.at) - middle).length() + l.at[3]).fold(middle.y - floor, f32::max);
        let rings = [2., 3., 4.5].map(|r| r * wide);
        let found = super::ground::light(doc, v, middle, &rings, flames(&self.bodies, doc))?;
        let mut shares = vec![];
        for ((light, share), far) in found.rings.iter().zip(rings) {
            // As the floor of `draw.wgsl` adds them up.
            let gets = (0..16).flat_map(|n| lamps.iter().map(move |l| (n, l))).map(|(n, l)| {
                let (z, x) = (n as f32 / 16. * std::f32::consts::TAU).sin_cos();
                let d = Vec3::from_slice(&l.at) - Vec3::new(middle.x + x * far, floor, middle.z + z * far);
                lum(Vec3::from_slice(&l.power)) * (d.y.max(0.) + 0.2122 * l.at[3]) / (d.length_squared() + l.at[3] * l.at[3]).powf(1.5)
            });
            if *share > 0. {
                shares.push(lum(*light) * 16. / gets.sum::<f32>());
            }
        }
        // `found` is of the plain cells, and the lamps are of the drawn fire.
        let by = shares.iter().sum::<f32>() / shares.len().max(1) as f32 * all / lum(found.sides);
        if by.is_finite() && by > 0. {
            lamps.iter_mut().for_each(|l| (0..3).for_each(|k| l.power[k] *= by));
        }
        Ok(())
    }

    /// The way out of the gas, from how full it is around. That is made soft
    /// first, over as many cells as the creases are deep, so that they reach
    /// down to their bottom.
    fn bend(&self, scene: &Scene, list: &Buffer, drift: &[[[f16; 4]; 2]], [x, y]: [u32; 2]) {
        let gpu = self.gpu;
        let set = gpu.uniform(&scene.view);
        let half = |name| gpu.buffer(name, (drift.len() * 4) as u64);
        let mut full = [half("full"), half("full, softer")];
        let drift = gpu.filled("drift", drift);
        let rounds = soft(scene.view.detail[1]);
        let mut w = gpu.work();
        for kernel in std::iter::once(&self.fill).chain(std::iter::repeat_n(&self.soften, rounds)).chain([&self.bend]) {
            w.run(kernel, &[&set, &scene.table, &scene.most, &scene.gas, list, &full[0], &full[1], &drift, &scene.bent], [x, y, 1]);
            full.swap(0, 1);
        }
        w.go();
    }

    /// The fire as a few lamps, for the light on the floor.
    fn lamps(&self, doc: &Doc, v: &Volume, bright: f32) -> Vec<Lamp> {
        let sent: Vec<Vec3> = sent(v, doc.look.density, flames(&self.bodies, doc)).chunks(CELLS).map(|c| c.iter().sum()).collect();
        let mut shift = 0;
        loop {
            let mut groups = std::collections::BTreeMap::<[i32; 3], (Vec3, Vec3)>::new();
            for (p, light) in v.places.iter().zip(&sent).filter(|(_, light)| light.element_sum() > 0.) {
                let middle = Vec3::from(v.origin) + (Vec3::from(p.map(|x| x as f32)) + 0.5) * v.cell * EDGE as f32;
                let e = groups.entry(p.map(|x| x >> shift)).or_default();
                *e = (e.0 + light, e.1 + middle * light.element_sum());
            }
            if groups.len() > 40 {
                shift += 1;
                continue;
            }
            let wide = v.cell * (EDGE << shift) as f32;
            return groups
                .values()
                .map(|(light, at)| Lamp { at: (*at / light.element_sum()).extend(wide * 0.35).to_array(), power: (*light * bright).extend(0.).to_array() })
                .collect();
        }
    }

    /// The numbers of [`Channel::Ground`].
    pub fn ground(&self, doc: &Doc, v: &Volume, camera: &Camera) -> Res<Vec<[f32; 4]>> {
        let glow = doc.look.glow;
        let rings = RINGS.map(|r| r * camera.span.map_or(1., |s| s[0]));
        let found = super::ground::light(doc, v, Vec3::from(camera.at.unwrap_or_default()), &rings, flames(&self.bodies, doc))?;
        let mut out: Vec<_> = found.rings.into_iter().map(|(light, share)| (light * glow).extend(share).to_array()).collect();
        out.push((found.sides * glow).extend(0.).to_array());
        Ok(out)
    }

    /// The linear numbers of a picture, before they become bytes.
    pub fn numbers(&self, scene: &Scene, camera: &Camera, channel: Channel) -> Res<Vec<[f32; 4]>> {
        let gpu = self.gpu;
        let (width, height) = (camera.width, camera.height);
        let mut view = scene.view;
        let lo = Vec3::from_slice(&view.range_low);
        let hi = Vec3::from_slice(&view.range_high);
        let middle = camera.at.map_or((lo + hi) * 0.5, Vec3::from);
        let (a, e) = (camera.azimuth.to_radians(), camera.elevation.clamp(-89.9, 89.9).to_radians());
        // Azimuth 0 stands before the front (-z) and looks along +z.
        let ahead = -Vec3::new(a.sin() * e.cos(), e.sin(), -a.cos() * e.cos());
        let right = ahead.cross(Vec3::Y).normalize_or(Vec3::X);
        let up = right.cross(ahead);
        // A long lens, so that shapes keep their proportions. It stands where
        // every corner of the range is inside the picture.
        let half: f32 = if camera.span.is_some() { 0.5 } else { 15. };
        let tall = half.to_radians().tan();
        let aspect = camera.span.map_or(width as f32 / height as f32, |[w, h]| w / h);
        let mut back = 0f32;
        for k in 0..8 {
            let c = Vec3::new(if k & 1 == 0 { lo.x } else { hi.x }, if k & 2 == 0 { lo.y } else { hi.y }, if k & 4 == 0 { lo.z } else { hi.z }) - middle;
            back = back.max((c.dot(up).abs() / tall).max(c.dot(right).abs() / (tall * aspect)) - c.dot(ahead));
        }
        let back = camera.span.map_or(back * 1.06 / camera.zoom, |[_, h]| h * 0.5 / tall);
        let mut eye = middle - ahead * back;
        if view.range_high[3] > 0. {
            eye.y = eye.y.max(view.range_low[3] + back * 0.01);
        }
        view.eye = eye.extend(tall).to_array();
        view.right = right.extend(aspect).to_array();
        view.up = up.extend((channel as u32 + if camera.hide { 32 } else { 0 }) as f32).to_array();
        let most = scene.tops[channel as usize];
        view.ahead = ahead.extend(most).to_array();
        view.zenith[3] = scene.heat;
        view.lines[1] = height as f32;
        let image = gpu.buffer("image", u64::from(width) * u64::from(height) * 16);
        let samples = if channel.film() { FILM_SAMPLES } else { SAMPLES };
        for sample in 0..samples {
            for row in (0..height).step_by(ROWS as usize) {
                view.frame = [width, row, sample, samples];
                let set = gpu.uniform(&view);
                let mut w = gpu.work();
                w.run(
                    &self.draw,
                    &[&set, &scene.table, &scene.most, &scene.gas, &scene.motion, &scene.shade, &scene.around, &scene.body, &scene.lamps, &scene.things, &image, &scene.bent, &scene.bumps, &scene.fields],
                    [width.div_ceil(8), ROWS.min(height - row).div_ceil(8), 1],
                );
                w.go();
            }
            gpu.finish()?;
        }
        let raw = gpu.fetch(&[(&image, u64::from(width) * u64::from(height) * 16)])?;
        Ok(bytemuck::pod_collect_to_vec(&raw[0]))
    }

    pub fn draw(&self, scene: &Scene, camera: &Camera, channel: Channel) -> Res<Picture> {
        let pixels = self.numbers(scene, camera, channel)?;
        let (width, height, most) = (camera.width, camera.height, scene.tops[channel as usize]);
        // A smooth sky in steps of a 255th would show bands without grain.
        let mut seed = 1u32;
        let mut grain = || {
            seed = seed.wrapping_mul(747796405).wrapping_add(2891336453);
            (seed >> 16) as f32 / 65536.
        };
        let whole = channel == Channel::Gas;
        let pixels: Vec<[f32; 4]> = if whole { pixels.into_iter().map(apart).collect() } else { pixels };
        let mut byte = |c: f32| (c.clamp(0., 1.) * 255. + grain()) as u8;
        let rgba = pixels.iter().flat_map(|p| [byte(p[0]), byte(p[1]), byte(p[2]), if whole { byte(p[3]) } else { 255 }]).collect();
        Ok(Picture { width, height, rgba, most: if channel == Channel::Beauty { 0. } else { most } })
    }
}
/// Rounds that make the fullness soft over creases so many cells deep. Each
/// adds half a block to the square of its width.
fn soft(deep: f32) -> usize {
    ((deep * 0.5).powi(2).ceil() as usize).clamp(2, 24)
}
/// The light of a sheet's pixel by itself, without how much there is of it.
fn apart([r, g, b, a]: [f32; 4]) -> [f32; 4] {
    let curve = |x: f32| {
        let x = (x / a.max(1e-4)).clamp(0., 1.);
        if x <= 0.0031308 { x * 12.92 } else { 1.055 * x.powf(1. / 2.4) - 0.055 }
    };
    [curve(r), g / a.max(1e-4), curve(b), a]
}
/// The colliders, in the simulator's form.
type Things = Vec<[[f32; 4]; 9]>;
fn things(doc: &Doc, v: &Volume) -> Res<(Things, Vec<[u32; 4]>)> {
    let time = v.time;
    let mut fields = vec![];
    let mut out = doc
        .colliders
        .iter()
        .map(|c| {
            let (kind, size) = match &c.body.shape {
                Shape::Sphere { radius } => (0., [*radius, 0., 0., 0.]),
                Shape::Box { size: [x, y, z] } => (1., [*x, *y, *z, 0.]),
                Shape::Capsule { radius, height } => (2., [*radius, *height, 0., 0.]),
                Shape::Ring { radius, thick } => (3., [*radius, *thick, 0., 0.]),
                Shape::Cone { radius, top, height } => (4., [*radius, *top, *height, 0.]),
                Shape::Model(m) => {
                    let solid = m.solid.as_ref().ok_or("a model was not loaded")?;
                    let (at, speed) = c.body.place(time);
                    let stand = Stand { solid, time: time * m.pace, pace: m.pace, scale: Vec3::from(m.scale), turn: c.body.rotation(), at: at - Vec3::from(v.origin), speed, cell: v.cell };
                    fields.push(Field::new(&stand, 3., false)?);
                    // Between cells a wall thinner than they are would have holes.
                    // The simulator makes it about as thick as this.
                    let grown = if m.thick() < 2. * v.cell { 0.75 * v.cell } else { 0. };
                    (5., [2. * (fields.len() - 1) as f32, grown, v.cell, 0.])
                }
            };
            let mut row = [[0.; 4]; 9];
            row[0] = c.body.place(time).0.extend(kind).to_array();
            row[1] = size;
            row[2] = c.body.rotation().conjugate().to_array();
            // Where its cells are counted from.
            row[3] = Vec3::from(v.origin).extend(0.).to_array();
            Ok(row)
        })
        .collect::<Res<Things>>()?;
    if out.is_empty() {
        out.push([[0.; 4]; 9]);
    }
    Ok((out, packed(&fields.iter().collect::<Vec<_>>())))
}
impl Picture {
    pub fn png(&self) -> Res<Vec<u8>> {
        use image::ImageEncoder;
        let mut out = vec![];
        image::codecs::png::PngEncoder::new(&mut out)
            .write_image(&self.rgba, self.width, self.height, image::ExtendedColorType::Rgba8)
            .map_err(|e| e.to_string())?;
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hot_things_go_from_red_over_yellow_to_white() {
        let [r, g, b] = black_body(1900.);
        assert!((0.2126 * r + 0.7152 * g + 0.0722 * b - 1.).abs() < 0.01);
        assert!(r > 2. * g && g > 5. * b, "{r} {g} {b}");
        let [r, g, b] = black_body(6500.);
        assert!((r / g - 1.).abs() < 0.12 && (b / g - 1.).abs() < 0.12, "{r} {g} {b}");
        assert!(black_body(1100.)[1] < 0.01);
    }
    /// Thin gas shines with all of itself, and thick gas with its outside.
    #[test]
    fn a_block_of_fire_sends_as_much_light_as_one_sees_of_it() {
        let block = |soot: f32| {
            let mut v = Volume { cell: 0.125, ..Volume::default() };
            v.places = (0..8).map(|n| [n % 2 - 1, n / 2 % 2, n / 4 - 1]).collect();
            v.gas = vec![[0., 1500., 0., soot].map(f16::from_f32); 8 * CELLS];
            v.bound();
            sent(&v, 10., |g| Vec3::new(3., 2., 1.) * 10. * (g[0] + g[3])).into_iter().sum::<Vec3>()
        };
        // 2 m wide, so 8 m³ of gas behind 4 m² of each side.
        let (thin, thick) = (block(1e-4), block(100.));
        assert!((thin / (Vec3::new(3., 2., 1.) * 10. * 1e-4 * 8.) - 1.).abs().max_element() < 0.01, "{thin}");
        assert!((thick / (Vec3::new(3., 2., 1.) * 4.) - 1.).abs().max_element() < 1e-3, "{thick}");
    }
}
