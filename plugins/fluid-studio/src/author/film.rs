//! From the numbers of drawn moments to the texels of a sheet that particles
//! play, and back: what such a particle looks like. The format is the one of
//! docs/particle-sheets.md, the way back that of the particle's own shader.
use half::f16;

/// Light on white gas in full sun and under the whole sky, for the particle.
const SUN: f32 = 0.42;
const SKY: f32 = 0.67;
/// Brightness in a game of a black body at 1900 K: as much beside white paper
/// in the sun as on the studio's stage by day, for the sun that a new project
/// has.
const BODY: f32 = 1.5;
/// Gas that hides less than this, or glows less, may be cut off.
const FAINT: f32 = 0.03;
/// Share of a picture's width or height at its edges over which gas fades out,
/// so that nobody sees where it was cut.
const FADE: f32 = 0.05;

pub type Rgb = [f32; 3];

/// One picture as drawn: light of the sun and the sky that it throws back and
/// how much it hides, then the light of its fire.
pub struct Plane {
    pub width: u32,
    pub height: u32,
    /// Sun, sky, cover, and the fire in three colors. Sun and sky are already
    /// times cover.
    pub texels: Vec<[f32; 6]>,
}
/// How the emitter shows heat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fire {
    pub strength: f32,
    pub color: [u8; 3],
}
/// Bytes of a sheet: color with alpha as a surface keeps them, then the heat of
/// the fire, which is its color, and how bright it is.
pub struct Sheet {
    pub edge: u32,
    pub rgba: Vec<u8>,
    pub heat: Vec<u8>,
    pub bright: Vec<u8>,
}

fn lum([r, g, b]: Rgb) -> f32 {
    0.2126 * r + 0.7152 * g + 0.0722 * b
}
fn step(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0., 1.);
    t * t * (3. - 2. * t)
}
/// The engine's curve for colors is the square.
fn curve(x: f32) -> u8 {
    (x.clamp(0., 1.).sqrt() * 255.).round() as u8
}
fn linear(x: u8) -> f32 {
    (f32::from(x) / 255.).powi(2)
}
/// The share of a fire's brightness that a texel stands for. The lowest steps
/// are dark, as the blocks of a surface cannot keep air at exactly nothing.
pub fn share(x: f32) -> f32 {
    ((x * 255. - 4.) / 251.).max(0.).powi(2)
}
fn bright(share: f32) -> u8 {
    if share > 0. { (4. + 251. * share.min(1.).sqrt()).round() as u8 } else { 0 }
}
pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}
pub fn bytes(hex: &str) -> Option<[u8; 3]> {
    let all = u32::from_str_radix(hex.strip_prefix('#')?, 16).ok()?;
    Some([(all >> 16) as u8, (all >> 8) as u8, all as u8])
}
/// A linear color as the engine writes it.
pub fn color(c: Rgb) -> [u8; 3] {
    c.map(curve)
}

impl Fire {
    pub const NONE: Self = Self { strength: 0., color: [255, 126, 35] };
    /// What the particle's shader makes of heat.
    pub fn glow(&self, heat: f32) -> Rgb {
        let c = self.color.map(linear);
        let part = [step(0.02, 0.25, heat), step(0.22, 0.52, heat), step(0.48, 0.78, heat), step(0.76, 1., heat)];
        c.map(|c| self.strength * (c * c * 0.09 * part[0] + c * 0.36 * part[1] + c.sqrt() * 0.62 * part[2] + (c.sqrt() * 0.2 + 0.8) * 0.62 * part[3]))
    }
    /// What the particle shows at a heat and a brightness.
    pub fn shown(&self, heat: u8, bright: u8) -> Rgb {
        self.glow(f32::from(heat) / 255.).map(|x| x * share(f32::from(bright) / 255.))
    }
    /// The heats that are as bright by themselves as each of these lights.
    pub fn heats(&self, lights: &[Rgb]) -> Vec<u8> {
        let scale: Vec<f32> = (0..=255u8).map(|h| lum(self.glow(f32::from(h) / 255.))).collect();
        lights.iter().map(|c| {
            let light = lum(*c);
            let above = scale.partition_point(|s| *s < light).min(255);
            let below = above.saturating_sub(1);
            (if light - scale[below] < scale[above] - light { below } else { above }) as u8
        }).collect()
    }
    #[cfg(test)]
    pub fn fit(planes: &[Plane]) -> Self {
        Self::fit_glow(planes, 1.)
    }
    /// The film already includes the recipe's gain. Fit the palette at unit
    /// gain so the visibility threshold and nonlinear screen curve cannot
    /// change the chosen hue or brightness ratio when only glow changes.
    pub fn fit_glow(planes: &[Plane], glow: f32) -> Self {
        if glow <= 0. { return Self::NONE }
        let mut lights: Vec<(f32, Rgb)> = planes.iter().flat_map(|p| &p.texels).map(|t| [t[3], t[4], t[5]].map(|x| x / glow * BODY)).map(|c| (lum(c), c)).filter(|c| c.0 > 2e-3).collect();
        lights.sort_by(|a, b| a.0.total_cmp(&b.0));
        let Some(top) = lights.get((lights.len() as f32 * 0.998) as usize).map(|c| c.0).filter(|t| *t > 0.02) else { return Self::NONE };
        let some: Vec<Rgb> = lights.iter().step_by((lights.len() / 1000).max(1)).map(|c| c.1).collect();
        let mut best = (f32::INFINITY, Self::NONE);
        // The hottest gas of a particle is nearly white. A fire that never gets
        // there has to stay below, with more strength.
        for (green, blue, room) in (30..=230u32).step_by(8).flat_map(|g| (0..=g).step_by(10).flat_map(move |b| [1., 1.3, 1.7, 2.3, 3.2].map(|r| (g, b, r)))) {
            let color = [255, green as u8, blue as u8];
            let one = Self { strength: 1., color };
            let fire = Self { strength: room * top / lum(one.glow(1.)), color };
            let hues = Hues::new(&fire, 8);
            let apart = |c: &Rgb| {
                let (heat, bright) = hues.of(*c);
                let (a, b) = (c.map(film), fire.shown(heat, bright).map(film));
                (0..3).map(|k| (a[k] - b[k]).powi(2)).sum::<f32>()
            };
            let error: f32 = some.iter().map(apart).sum();
            if error < best.0 {
                best = (error, fire);
            }
        }
        // Apply the gain before rounding the stored strength to two decimals.
        Self { strength: (best.1.strength * glow * 100.).round() / 100., ..best.1 }
    }
}
/// The colors that a fire can have, to find the one of a drawn light.
struct Hues {
    /// Heat, brightness, and the color of light that is 1 bright, as the eye
    /// compares it.
    all: Vec<(u8, f32, Rgb)>,
}
impl Hues {
    /// Every `each`th heat, from the hottest down.
    fn new(fire: &Fire, each: usize) -> Self {
        let all = (0..=255u8).rev().step_by(each).map(|h| (h, fire.glow(f32::from(h) / 255.))).map(|(h, c)| (h, lum(c), c)).filter(|(_, l, _)| *l > 1e-6);
        Self { all: all.map(|(h, l, c)| (h, l, c.map(|x| (x / l).sqrt()))).collect() }
    }
    /// The heat with the color of this light, and how bright it is there. A heat
    /// that is never as bright as the light does not count.
    fn of(&self, light: Rgb) -> (u8, u8) {
        let all = lum(light);
        let Some(most) = self.all.first().filter(|_| all > 0.) else { return (0, 0) };
        let color = light.map(|x| (x / all).max(0.).sqrt());
        // How much a part more or less of each color shows on the screen.
        let shows: Rgb = std::array::from_fn(|k| (film(light[k] * 1.1) - film(light[k])) / color[k].max(1e-3));
        let off = |c: &Rgb| (0..3).map(|k| ((c[k] - color[k]) * shows[k]).powi(2)).sum::<f32>();
        let near = self.all.iter().take_while(|h| h.1 >= all).map(|h| (off(&h.2), h)).min_by(|a, b| a.0.total_cmp(&b.0)).map_or(most, |h| h.1);
        (near.0, bright(all / near.1))
    }
}
/// How much a particle hides of what is behind it.
fn hides(cover: f32, flame: Rgb) -> f32 {
    cover.max(0.9 * (flame[0].max(flame[1]).max(flame[2]) * 1.4).clamp(0., 1.))
}

impl Plane {
    pub fn new(width: u32, height: u32, light: &[u8], glow: Option<&[u8]>) -> Self {
        let read = |bytes: &[u8]| -> Vec<[f32; 4]> { bytes.chunks_exact(8).map(|b| std::array::from_fn(|k| f16::from_le_bytes([b[2 * k], b[2 * k + 1]]).to_f32())).collect() };
        let glow = glow.map(read);
        let texels = read(light).into_iter().enumerate().map(|(i, l)| {
            let [r, g, b, _] = glow.as_ref().map_or([0.; 4], |g| g[i]);
            [l[0], l[2], l[3], r, g, b]
        });
        Self { width, height, texels: texels.collect() }
    }
    /// The numbers as bytes, and back.
    pub fn bytes(&self) -> Vec<u8> {
        self.texels.iter().flatten().flat_map(|x| f16::from_f32(*x).to_le_bytes()).collect()
    }
    pub fn read(width: u32, height: u32, bytes: &[u8]) -> Self {
        Self { width, height, texels: bytes.chunks_exact(12).map(|b| std::array::from_fn(|k| f16::from_le_bytes([b[2 * k], b[2 * k + 1]]).to_f32())).collect() }
    }
    /// Whether every number is one.
    pub fn sound(&self) -> bool {
        self.texels.iter().flatten().all(|x| x.is_finite())
    }
    /// How far the gas reaches from the point at `foot` on the lower half of
    /// the picture's middle line: to either side, down and up, in shares of
    /// the picture's width and height. None if there is nothing to see.
    pub fn reach(&self, foot: f32) -> Option<[f32; 3]> {
        let mut out: Option<[f32; 3]> = None;
        for (i, t) in self.texels.iter().enumerate() {
            if t[2] < FAINT && lum([t[3], t[4], t[5]]) < FAINT {
                continue;
            }
            let (x, y) = (i as u32 % self.width, i as u32 / self.width);
            let side = (x as f32 / self.width as f32 - 0.5).abs().max(((x + 1) as f32 / self.width as f32 - 0.5).abs());
            let (low, high) = (1. - (y + 1) as f32 / self.height as f32, 1. - y as f32 / self.height as f32);
            let r = out.get_or_insert([0.; 3]);
            *r = [r[0].max(side), r[1].max(foot - low), r[2].max(high - foot)];
        }
        out
    }
    /// The part that a smaller lens shows, given by its left, upper, right and
    /// lower ends in shares of this picture. Every pixel is the mean of what it
    /// covers. Outside of the picture there is nothing.
    pub fn cut(&self, [left, top, right, bottom]: [f32; 4], width: u32, height: u32) -> Self {
        let weights = |from: f32, to: f32, all: u32, out: u32| -> Vec<Vec<(usize, f32)>> {
            let one = (to - from) * all as f32 / out as f32;
            (0..out).map(|i| {
                let a = from * all as f32 + one * i as f32;
                let b = a + one;
                (a.floor().max(0.) as u32..(b.ceil().max(0.) as u32).min(all)).map(|k| (k as usize, (b.min((k + 1) as f32) - a.max(k as f32)).max(0.) / one)).collect()
            }).collect()
        };
        let (across, down) = (weights(left, right, self.width, width), weights(top, bottom, self.height, height));
        let mut texels = vec![[0f32; 6]; (width * height) as usize];
        for (texel, (y, x)) in texels.iter_mut().zip(down.iter().flat_map(|y| across.iter().map(move |x| (y, x)))) {
            for (j, v) in y {
                for (i, u) in x {
                    let t = &self.texels[j * self.width as usize + i];
                    for k in 0..6 {
                        texel[k] += u * v * t[k];
                    }
                }
            }
        }
        Self { width, height, texels }
    }
    /// Nothing at the edges, but for the lower one if the gas `stands` there.
    pub fn fade(&mut self, stands: bool) {
        let (w, h) = (self.width as f32, self.height as f32);
        for (i, t) in self.texels.iter_mut().enumerate() {
            let (x, y) = ((i as u32 % self.width) as f32 + 0.5, (i as u32 / self.width) as f32 + 0.5);
            let low = if stands { 1. } else { 1. - y / h };
            let part = step(0., FADE, (x / w).min(1. - x / w).min(y / h).min(low));
            t.iter_mut().for_each(|v| *v *= part);
        }
    }
    /// Half as wide and high.
    pub fn half(&self) -> Self {
        let (w, h) = (self.width / 2, self.height / 2);
        let texels = (0..w * h).map(|i| {
            let (x, y) = (i % w * 2, i / w * 2);
            let four = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(a, b)| self.texels[((y + b) * self.width + x + a) as usize]);
            std::array::from_fn(|k| four.iter().map(|t| t[k]).sum::<f32>() / 4.)
        });
        Self { width: w, height: h, texels: texels.collect() }
    }
}
impl Sheet {
    /// All pictures in rows from the top left.
    pub fn new(planes: &[Plane], columns: u32, fire: &Fire) -> Self {
        let edge = planes.first().map_or(0, |p| p.width * columns);
        let mut out = Self { edge, rgba: vec![0; (edge * edge * 4) as usize], heat: vec![0; (edge * edge) as usize], bright: vec![0; (edge * edge) as usize] };
        let hues = Hues::new(fire, 1);
        for (n, plane) in planes.iter().enumerate() {
            let n = n as u32;
            let (x0, y0) = (n % columns * plane.width, n / columns * plane.height);
            let lights = plane.texels.iter().map(|t| [t[3], t[4], t[5]].map(|x| x * BODY));
            let hot: Vec<(u8, u8)> = lights.map(|l| if film(l[0].max(l[1]).max(l[2])) > DARK { hues.of(l) } else { (0, 0) }).collect();
            let heats = spread(&hot, plane.width as usize);
            for (i, t) in plane.texels.iter().enumerate() {
                let (heat, bright) = (heats[i], hot[i].1);
                let i = i as u32;
                let at = ((y0 + i / plane.width) * edge + x0 + i % plane.width) as usize;
                let cover = (t[2].clamp(0., 1.) * 255.).round() as u8;
                let by = 1. / t[2].max(1e-4);
                let (sun, sky) = (curve(t[0] * by), curve(t[1] * by));
                // Green says nothing. In the middle of the others it lets the
                // surface keep them best.
                out.rgba[4 * at..4 * at + 4].copy_from_slice(&[sun, ((u16::from(sun) + u16::from(sky)) / 2) as u8, sky, cover]);
                (out.heat[at], out.bright[at]) = (heat, bright);
            }
        }
        out.close();
        out
    }
    /// A surface gives a wholly transparent texel all that its neighbor has,
    /// which would make cold air beside a flame glow. So those hide the least
    /// that a texel can.
    fn close(&mut self) {
        let edge = self.edge as usize;
        for at in 0..edge * edge {
            if self.rgba[4 * at + 3] > 0 {
                continue;
            }
            let (x, y) = (at % edge, at / edge);
            let near = (y.saturating_sub(1)..=(y + 1).min(edge - 1)).flat_map(|j| (x.saturating_sub(1)..=(x + 1).min(edge - 1)).map(move |i| j * edge + i));
            if let Some(hot) = near.max_by_key(|n| self.bright[*n]).filter(|n| self.bright[*n] > 0) {
                self.rgba.copy_within(4 * hot..4 * hot + 3, 4 * at);
                self.rgba[4 * at + 3] = 1;
            }
        }
    }
    /// Picture `n` in the light of a game, over a background: what the
    /// particle's shader does with the texels.
    pub fn play(&self, columns: u32, rows: u32, n: u32, fire: &Fire, smoke: Rgb, scene: &Scene) -> Vec<Rgb> {
        let (w, h) = (self.edge / columns, self.edge / rows);
        let (x0, y0) = (n % columns * w, n / columns * h);
        let texel = |i: u32| ((y0 + i / w) * self.edge + x0 + i % w) as usize;
        (0..w * h).map(|i| {
            let p = &self.rgba[4 * texel(i)..][..4];
            let flame = fire.shown(self.heat[texel(i)], self.bright[texel(i)]);
            scene.show(linear(p[0]), linear(p[2]), f32::from(p[3]) / 255., flame, smoke)
        }).collect()
    }
}
/// Squares of 1, 2, 4 and 8 pixels, in which `spread` looks for fire.
const NEAR: usize = 4;
/// Light that nobody sees on a screen from 0 to 1. Warm smoke has such a glow
/// nearly everywhere, and its heats took more room than all the rest of a film.
const DARK: f32 = 0.3 / 255.;
/// The heats of a picture, where air without fire has that of the fire near by.
/// Between two texels and in smaller pictures heats are mixed, and cold air
/// would turn the edge of every flame red.
fn spread(hot: &[(u8, u8)], width: usize) -> Vec<u8> {
    // Means over larger and larger squares, by how bright each part is.
    let sums = hot.iter().map(|(h, b)| [f32::from(*h) * f32::from(*b), f32::from(*b)]).collect();
    let mut levels: Vec<(usize, Vec<[f32; 2]>)> = vec![(width, sums)];
    while let Some((w, now)) = levels.last().filter(|l| l.1.len() > 1) {
        let (w, h) = (*w, now.len() / w);
        let (to, tall) = (w.div_ceil(2), h.div_ceil(2));
        let mut next = vec![[0.; 2]; to * tall];
        for (i, s) in now.iter().enumerate() {
            let n = &mut next[i / w / 2 * to + i % w / 2];
            *n = [n[0] + s[0], n[1] + s[1]];
        }
        levels.push((to, next));
    }
    // Far from any fire one heat for the whole picture does, which takes no room.
    if levels.len() > NEAR + 1 {
        levels.drain(NEAR..levels.len() - 1);
    }
    let mean = |i: usize| {
        let (mut x, mut y) = (i % width, i / width);
        for (w, sums) in &levels {
            let [heat, bright] = if sums.len() == 1 { sums[0] } else { sums[y * w + x] };
            if bright > 0. {
                return (heat / bright).round() as u8;
            }
            (x, y) = (x / 2, y / 2);
        }
        0
    };
    hot.iter().enumerate().map(|(i, h)| if h.1 > 0 { h.0 } else { mean(i) }).collect()
}
/// Light and background to judge a film by.
pub struct Scene {
    pub sun: Rgb,
    pub sky: Rgb,
    pub back: Rgb,
}
impl Scene {
    pub const DAY: Self = Self { sun: [3.6, 3.4, 3.], sky: [0.35, 0.45, 0.6], back: [0.12, 0.14, 0.17] };
    pub fn show(&self, sun: f32, sky: f32, cover: f32, flame: Rgb, smoke: Rgb) -> Rgb {
        let hide = hides(cover, flame);
        std::array::from_fn(|k| smoke[k] * (self.sun[k] * SUN * sun + self.sky[k] * SKY * sky) * cover + flame[k] + self.back[k] * (1. - hide))
    }
    /// The drawn numbers in the same light, without a sheet between.
    pub fn studio(&self, plane: &Plane, smoke: Rgb) -> Vec<Rgb> {
        plane.texels.iter().map(|t| {
            let by = 1. / t[2].max(1e-4);
            self.show((t[0] * by).min(1.), (t[1] * by).min(1.), t[2].clamp(0., 1.), [t[3], t[4], t[5]].map(|x| x * BODY), smoke)
        }).collect()
    }
}
/// Light that the fire sends each way at each moment, as a lamp's at a distance
/// of 1 m, and how high above the particle the middle of all of it is. `size` is
/// that of the picture at each moment.
pub fn shine(planes: &[Plane], foot: f32, size: impl Fn(usize) -> [f32; 2]) -> (Vec<Rgb>, f32) {
    let (mut lights, mut high) = (vec![], 0f32);
    for (i, p) in planes.iter().enumerate() {
        let [w, h] = size(i);
        let area = w * h / p.texels.len() as f32 * BODY;
        let mut light = [0f32; 3];
        for (n, t) in p.texels.iter().enumerate() {
            let c = [t[3], t[4], t[5]].map(|x| x * area);
            (0..3).for_each(|k| light[k] += c[k]);
            high += lum(c) * (1. - foot - ((n as u32 / p.width) as f32 + 0.5) / p.height as f32) * h;
        }
        lights.push(light);
    }
    let all: f32 = lights.iter().map(|l| lum(*l)).sum();
    (lights, high / all.max(1e-9))
}
/// Light on the screen, 0 to 1, with a film's curve.
fn film(x: f32) -> f32 {
    let y = (x * (2.51 * x + 0.03) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0., 1.);
    if y <= 0.0031308 { y * 12.92 } else { 1.055 * y.powf(1. / 2.4) - 0.055 }
}
/// The same in bytes.
pub fn screen(c: Rgb) -> [u8; 3] {
    c.map(|x| film(x).mul_add(255., 0.5) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Light that a black body gives, drawn as a row of texels.
    fn flames() -> Plane {
        let texels = (0..256).map(|i| {
            let x = i as f32 / 255.;
            [0.3 * x, 0.2 * x, x, 6. * x * x, 2.2 * x * x * x, 0.4 * x.powi(5)]
        });
        Plane { width: 16, height: 16, texels: texels.collect() }
    }
    #[test]
    fn glow_scales_strength_without_reselecting_the_palette() {
        let reference = Fire::fit(&[flames()]);
        assert!(reference.strength > 0.);
        for gain in [0.125, 0.5, 1., 3.] {
            let mut scaled = flames();
            for texel in &mut scaled.texels {
                for x in &mut texel[3..6] { *x *= gain }
            }
            let fire = Fire::fit_glow(&[scaled], gain);
            assert_eq!(fire.color, reference.color);
            // Both strengths are rounded independently to a hundredth.
            assert!((fire.strength - reference.strength * gain).abs() <= 0.0051 * (1. + gain));
        }
        assert_eq!(Fire::fit_glow(&[flames()], 0.), Fire::NONE);
        assert_eq!(Fire::fit_glow(&[flames()], -1.), Fire::NONE);
    }
    #[test]
    fn the_particle_shader_still_shows_heat_the_way_that_the_fit_assumes() {
        let shader = include_str!("../../../vfx/shaders/particle_sheets.wgsl");
        for line in [
            "const GAS_SUN:f32=.42;",
            "const GAS_SKY:f32=.67;",
            "s.fire.w*(c*c*.09*smoothstep(.02,.25,h)+c*.36*smoothstep(.22,.52,h)",
            "+sqrt(c)*.62*smoothstep(.48,.78,h)+mix(sqrt(c),vec3f(1.),.8)*.62*smoothstep(.76,1.,h))",
            "max(0.,(picture.bright*255.-4.)/251.)",
            "select(1.,step*step,sheet_flag(s,SHEET_FIRE_MAP))",
            "bright*s.fire.w*(c*c",
            "max(cover,.9*sat(max(flame.r,max(flame.g,flame.b))*1.4))",
        ] {
            assert!(shader.contains(line), "{line}");
        }
    }
    #[test]
    fn a_sheet_shows_the_fire_that_was_drawn() {
        let plane = flames();
        let fire = Fire::fit(std::slice::from_ref(&plane));
        assert!(fire.strength > 1. && fire.color[1] > fire.color[2], "{fire:?}");
        let sheet = Sheet::new(std::slice::from_ref(&plane), 1, &fire);
        let smoke = [0.2; 3];
        let (a, b) = (Scene::DAY.studio(&plane, smoke), sheet.play(1, 1, 0, &fire, smoke, &Scene::DAY));
        // Color counts as much as brightness, so that is compared on the screen.
        let apart: Vec<f32> = a.iter().zip(&b).map(|(a, b)| screen(*a).iter().zip(screen(*b)).map(|(a, b)| f32::from(a.abs_diff(b))).sum::<f32>() / 3.).collect();
        let most = apart.iter().copied().fold(0., f32::max);
        println!("apart by {:.2} steps, {most:.2} at worst", apart.iter().sum::<f32>() / apart.len() as f32);
        assert!(most < 10., "{apart:?}");
    }
    #[test]
    fn a_number_that_is_none_is_noticed() {
        let mut plane = flames();
        assert!(plane.sound());
        plane.texels[7][3] = f32::NAN;
        assert!(!plane.sound() && !plane.half().sound() && !plane.cut([0., 0., 1., 1.], 4, 4).sound());
    }
    #[test]
    fn a_fire_that_is_orange_at_its_hottest_does_not_turn_white() {
        let texels = (0..256).map(|i| i as f32 / 255.).map(|x| [0., 0., 0.5, 3. * x, 1.05 * x.powf(1.5), 0.12 * x.powi(3)]);
        let plane = Plane { width: 16, height: 16, texels: texels.collect() };
        let fire = Fire::fit(std::slice::from_ref(&plane));
        let sheet = Sheet::new(std::slice::from_ref(&plane), 1, &fire);
        let [r, g, b] = fire.shown(sheet.heat[255], sheet.bright[255]);
        assert!((g / r - 0.35).abs() < 0.12 && b / r < 0.25, "{fire:?} {r} {g} {b}");
    }
    #[test]
    fn a_thin_veil_of_white_gas_gets_no_orange_rim() {
        // White gas that is as bright as orange gas of the same film, and
        // hides nearly nothing.
        let fire = Fire { strength: 29., color: [255, 166, 50] };
        let veil = [0.01, 0.01, 0.05, 0.3, 0.27, 0.2];
        let plane = Plane { width: 8, height: 8, texels: vec![veil; 64] };
        let sheet = Sheet::new(std::slice::from_ref(&plane), 1, &fire);
        let blue = |c: Vec<Rgb>| f32::from(screen(c[0])[2]);
        let drawn = blue(Scene::DAY.studio(&plane, [0.2; 3]));
        let same = fire.heats(&[[0.3, 0.27, 0.2].map(|x| x * BODY)])[0];
        let before = f32::from(screen(Scene::DAY.show(0.2, 0.2, 0.05, fire.glow(f32::from(same) / 255.), [0.2; 3]))[2]);
        let now = blue(sheet.play(1, 1, 0, &fire, [0.2; 3], &Scene::DAY));
        println!("blue drawn {drawn}, by brightness alone {before}, now {now}");
        assert!((now - drawn).abs() < 0.5 * (before - drawn).abs(), "drawn {drawn}, by brightness alone {before}, now {now}");
        // No gas of this fire is whiter than its hottest.
        assert_eq!(sheet.heat[0], 255);
    }
    #[test]
    fn warm_smoke_that_does_not_glow_has_one_heat() {
        let glow = |i: usize| 8e-5 * (1. + (i * 7919 % 97) as f32 / 97.);
        let texels = (0..256).map(|i| if i < 16 { [0., 0., 0.5, 4., 1.5, 0.3] } else { [0., 0., 0.5, glow(i), 0.3 * glow(i + 1), 0.05 * glow(i + 2)] });
        let plane = Plane { width: 16, height: 16, texels: texels.collect() };
        let fire = Fire::fit(std::slice::from_ref(&plane));
        let sheet = Sheet::new(std::slice::from_ref(&plane), 1, &fire);
        assert!(sheet.heat.iter().all(|h| *h == sheet.heat[0]) && sheet.bright[16..].iter().all(|b| *b == 0));
        let (a, b) = (Scene::DAY.studio(&plane, [0.2; 3]), sheet.play(1, 1, 0, &fire, [0.2; 3], &Scene::DAY));
        let most = a.iter().zip(&b).skip(16).flat_map(|(a, b)| screen(*a).into_iter().zip(screen(*b))).map(|(a, b)| a.abs_diff(b)).max();
        assert!(most <= Some(1), "{most:?}");
    }
    #[test]
    fn embers_in_a_film_with_a_flash_keep_their_shades() {
        // From a thousandth to a hundredth of the flash, in a color of its own.
        let texels = (0..256).map(|i| if i < 8 { [0., 0., 0.5, 60., 45., 25.] } else { let x = 0.06 * 10f32.powf(i as f32 / 255.); [0., 0., 0.5, x, 0.25 * x, 0.01 * x] });
        let plane = Plane { width: 16, height: 16, texels: texels.collect() };
        let fire = Fire::fit(std::slice::from_ref(&plane));
        let sheet = Sheet::new(std::slice::from_ref(&plane), 1, &fire);
        let shades: std::collections::BTreeSet<_> = sheet.bright[8..].iter().collect();
        assert!(shades.len() > 12, "{shades:?} {fire:?}");
        let (a, b) = (Scene::DAY.studio(&plane, [0.2; 3]), sheet.play(1, 1, 0, &fire, [0.2; 3], &Scene::DAY));
        let most = a.iter().zip(&b).skip(8).flat_map(|(a, b)| screen(*a).into_iter().zip(screen(*b))).map(|(a, b)| a.abs_diff(b)).max();
        assert!(most < Some(9), "{most:?}");
        // What the blocks of a surface add to air without fire stays dark.
        assert_eq!(fire.shown(255, 4), [0.; 3]);
    }
    #[test]
    fn air_beside_fire_has_its_color_and_no_light() {
        let mut p = Plane { width: 16, height: 16, texels: vec![[0.; 6]; 256] };
        p.texels[8 * 16 + 8] = [0., 0., 0.4, 4., 1.5, 0.3];
        let fire = Fire::fit(std::slice::from_ref(&flames()));
        let s = Sheet::new(std::slice::from_ref(&p), 1, &fire);
        assert!(s.heat.iter().all(|h| *h == s.heat[8 * 16 + 8] && *h > 0));
        assert_eq!(s.bright.iter().filter(|b| **b > 0).count(), 1);
    }
    #[test]
    fn a_smaller_lens_cuts_out_what_it_shows() {
        // One bright pixel of 8, seen by a lens of half the size.
        let mut p = Plane { width: 8, height: 8, texels: vec![[0.; 6]; 64] };
        p.texels[2 * 8 + 5] = [0.5, 0.25, 1., 0., 0., 0.];
        let [side, down, up] = p.reach(0.).unwrap();
        assert_eq!((side, down, up), (0.25, 0., 0.75));
        let c = p.cut([0.25, 0., 0.75, 0.75], 4, 6);
        assert_eq!((c.texels[2 * 4 + 3], c.texels.iter().map(|t| t[2]).sum::<f32>()), ([0.5, 0.25, 1., 0., 0., 0.], 1.));
        // Pixels that do not line up share it, and none of it is lost.
        let c = p.cut([-0.1, -0.1, 1.1, 1.1], 5, 5);
        assert!((c.texels.iter().map(|t| t[2]).sum::<f32>() * (1.2f32 * 8. / 5.).powi(2) - 1.).abs() < 1e-4);
        p.texels.fill([0.; 6]);
        assert!(p.reach(0.).is_none());
    }
    #[test]
    fn edges_fade_and_a_lamp_stands_in_the_fire() {
        let mut p = Plane { width: 64, height: 64, texels: vec![[1.; 6]; 4096] };
        p.fade(true);
        assert!(p.texels[..64].iter().all(|t| t[2] < 0.1) && p.texels[63 * 64 + 32][2] == 1. && p.texels[32 * 64 + 32][2] == 1.);
        let mut p = Plane { width: 8, height: 8, texels: vec![[0.; 6]; 64] };
        p.texels[6 * 8 + 4] = [0., 0., 0., 2., 1., 0.];
        // A pixel of 0.25 by 0.5 m, 1.5 pixels above the lower edge.
        let (light, high) = shine(&[p], 0., |_| [2., 4.]);
        assert_eq!((light, high), (vec![[2. * 0.125 * BODY, 0.125 * BODY, 0.]], 0.75));
    }
    #[test]
    fn cold_air_beside_a_flame_stays_dark() {
        let mut p = Plane { width: 16, height: 16, texels: vec![[0.; 6]; 256] };
        p.texels[8 * 16 + 8] = [0., 0., 0.4, 4., 1.5, 0.3];
        let fire = Fire { strength: 5., color: [255, 126, 35] };
        let s = Sheet::new(std::slice::from_ref(&p), 1, &fire);
        assert_eq!((s.bright.iter().filter(|h| **h > 0).count(), s.rgba.chunks_exact(4).filter(|p| p[3] == 1).count()), (1, 8));
    }
    #[test]
    fn cold_smoke_has_no_fire_and_a_smaller_sheet_the_same_light() {
        let mut plane = flames();
        plane.texels.iter_mut().for_each(|t| t[3..].fill(0.));
        assert_eq!(Fire::fit(std::slice::from_ref(&plane)), Fire::NONE);
        let sum = |p: &Plane, k: usize| p.texels.iter().map(|t| t[k]).sum::<f32>() / p.texels.len() as f32;
        let half = plane.half();
        assert_eq!((half.width, half.height), (8, 8));
        assert!(Plane::read(8, 8, &half.bytes()).texels.iter().flatten().zip(half.texels.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-3 * (1. + b)));
        assert!((0..3).all(|k| (sum(&plane, k) - sum(&half, k)).abs() < 1e-5));
        assert!(Sheet::new(&[half], 1, &Fire::NONE).bright.iter().all(|h| *h == 0));
    }
}
