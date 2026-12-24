//! Colour for every pixel of one tile.
use super::{
    around::Around,
    camera::Camera,
    layers::layers,
    light::{Dome, Studio},
    material::{encode, hex},
    raster::{EMPTY, INSIDE, Role, SAMPLES, Seen, offset, see},
    scene::{HARD, INNER, SEAM, Scene},
    surface::{DOME, KEY, tone},
};
use glam::Vec3;
use rayon::prelude::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Studio,
    /// Black on white.
    Silhouette,
    /// One plain colour for each part or surface.
    Parts,
    Surfaces,
}
pub struct Tile<'a> {
    pub scene: &'a Scene,
    pub camera: &'a Camera,
    pub size: [usize; 2],
    pub style: Style,
    pub wire: bool,
    /// For `Parts` and `Surfaces`: the name each part or surface is listed under.
    pub names: &'a [u32],
    /// Parts drawn in full. The others appear as pale glass.
    pub solid: Vec<bool>,
}
/// A painted tile and what each pixel shows.
pub struct Painted {
    /// Opaque sRGB.
    pub rgba: Vec<u8>,
    /// Depth in metres of the nearest solid surface in each pixel.
    pub depth: Vec<f32>,
    /// The triangle at each pixel, or `EMPTY`.
    pub ids: Vec<u32>,
}

/// Fixed colours, in linear light.
pub struct Inks {
    wall: Vec3,
    pub glass: Vec3,
    cut: Vec3,
    /// Where two solids share the cut.
    clash: Vec3,
    /// An outward face seen from behind, which a closed solid never shows.
    wrong: Vec3,
}
impl Inks {
    pub fn new() -> Self {
        let [wall, glass, cut, clash, wrong] = [0xbcc0c5, 0x5d6b7c, 0xe8743b, 0xc3123f, 0xff00d4].map(hex);
        Self { wall, glass, cut, clash, wrong }
    }
    /// Cut material: flat colour with a hatch that turns from part to part.
    pub fn cap(&self, (solids, part): (u64, u64), x: usize, y: usize) -> Vec3 {
        let (x, y) = (x as i32, y as i32);
        if solids > 1 {
            return if (x / 3 + y / 3) % 2 == 0 { self.clash } else { self.clash * 0.35 };
        }
        let turn = part as usize % 4;
        let line = [x + y, x - y + (1 << 20), y * 2, x * 2][turn].rem_euclid(9) < 2;
        let base = self.cut * [1., 0.8, 1.1, 0.68][turn];
        if line { base * 0.62 } else { base }
    }
}

/// A colour that stays apart from its neighbours in the list.
pub fn distinct(i: usize) -> [u8; 3] {
    let hue = (i as f32 * 0.618_034 + 0.03).fract() * 6.;
    let (light, strong) = [(0.78, 0.85), (0.50, 0.75), (0.95, 0.45)][i / 7 % 3];
    let c = |shift: f32| {
        let k = ((hue + shift).rem_euclid(6.) - 3.).abs() - 1.;
        (light * (1. - strong + strong * k.clamp(0., 1.)) * 255.).round() as u8
    };
    [c(0.), c(4.), c(2.)]
}
fn plain(i: u32) -> Vec3 {
    let [r, g, b] = distinct(i as usize).map(u32::from);
    hex(r << 16 | g << 8 | b)
}

/// Where a line of sight meets a triangle.
pub struct Hit {
    pub p: Vec3,
    /// Shading and face normals, turned to the viewer.
    pub n: Vec3,
    pub g: Vec3,
    pub view: Vec3,
    pub weights: Vec3,
}

pub struct Painter<'a> {
    pub tile: &'a Tile<'a>,
    pub dome: &'a Dome,
    pub studio: &'a Studio,
    pub seen: &'a Seen,
    /// See-through materials, nearest layer first.
    pub clear: Vec<Seen>,
    /// Parts out of focus.
    pub ghosts: Option<Seen>,
    pub ids: &'a [u32],
    pub around: Vec<Around>,
    pub inks: Inks,
    /// Parts with see-through surfaces, whose insides may show.
    pub open: Vec<bool>,
    /// A colour for each part or surface, when coloured by name.
    pub names: Vec<Vec3>,
}

pub fn paint(tile: &Tile, dome: &Dome, studio: &Studio) -> Painted {
    let studio_shot = tile.style == Style::Studio;
    let seen = see(tile.scene, tile.camera, tile.size, &|part, clear| match (tile.solid[part as usize], clear) {
        (false, _) => Role::Skip,
        (true, true) if studio_shot => Role::Count,
        (true, _) => Role::Show,
    });
    let clear = if studio_shot { layers(tile, &seen) } else { vec![] };
    let ghosts = (studio_shot && tile.solid.iter().any(|x| !x)).then(|| {
        let role = |part: u32, _| if tile.solid[part as usize] { Role::Skip } else { Role::Show };
        see(tile.scene, tile.camera, tile.size, &role)
    });
    let (depth, ids) = nearest(tile, &seen);
    let open = (0..tile.solid.len() as u32).map(|p| tile.scene.see_through(p)).collect();
    let mut painter = Painter {
        tile,
        dome,
        studio,
        seen: &seen,
        clear,
        ghosts,
        ids: &ids,
        around: vec![],
        inks: Inks::new(),
        open,
        names: vec![],
    };
    if matches!(tile.style, Style::Parts | Style::Surfaces) {
        painter.names = tile.names.iter().map(|&i| plain(i)).collect();
    }
    if tile.style == Style::Studio {
        painter.around = painter.surroundings(&depth);
    }
    // Fine enough that the darkest greys are still one step apart.
    const TONES: usize = 1 << 14;
    let table: Vec<u8> = (0..TONES).map(|i| (encode(i as f32 / (TONES - 1) as f32) * 255.).round() as u8).collect();
    let mut rgba = vec![255; tile.size[0] * tile.size[1] * 4];
    rgba.par_chunks_mut(tile.size[0] * 4).enumerate().for_each(|(y, row)| {
        for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let c = painter.pixel(x, y);
            for (out, c) in pixel.iter_mut().zip(c.to_array()) {
                *out = table[(c.clamp(0., 1.) * (TONES - 1) as f32 + 0.5) as usize];
            }
        }
    });
    Painted { rgba, depth, ids }
}

/// What is nearest in a pixel.
#[derive(Clone, Copy, PartialEq)]
pub enum Face {
    Nothing,
    /// The solid inside of a cut model.
    Cut,
    /// A triangle, and where in the pixel it was met. A thin one may miss the
    /// pixel's middle.
    Of(u32, [f64; 2]),
}
pub fn faces(tile: &Tile) -> Vec<Face> {
    let seen = see(tile.scene, tile.camera, tile.size, &|part, _| if tile.solid[part as usize] { Role::Show } else { Role::Skip });
    let one = |i: usize| {
        let at = i * SAMPLES;
        let best = (at + 1..at + SAMPLES).fold(at, |a, b| if seen.keys[b] < seen.keys[a] { b } else { a });
        match seen.ids[best] {
            _ if seen.cut(best).is_some() => Face::Cut,
            EMPTY => Face::Nothing,
            id => Face::Of(id, offset(best - at)),
        }
    };
    (0..tile.size[0] * tile.size[1]).into_par_iter().map(one).collect()
}
pub fn nearest(tile: &Tile, seen: &Seen) -> (Vec<f32>, Vec<u32>) {
    let metres = |key: f32| if tile.camera.perspective { -1. / key } else { key };
    let one = |(keys, ids): (&[f32], &[u32])| {
        let mut best = 0;
        for s in 1..SAMPLES {
            if keys[s] < keys[best] {
                best = s;
            }
        }
        if ids[best] == EMPTY { (f32::INFINITY, EMPTY) } else { (metres(keys[best]), ids[best]) }
    };
    seen.keys.par_chunks_exact(SAMPLES).zip(seen.ids.par_chunks_exact(SAMPLES)).map(one).unzip()
}

impl Tile<'_> {
    /// How far along its two sides a triangle's plane is hit, also outside it.
    /// None when seen edge on.
    pub fn across(&self, t: usize, x: f64, y: f64) -> Option<[f64; 2]> {
        let [a, b, c] = self.scene.corners(t);
        let (from, along) = self.camera.ray(x, y);
        let (e1, e2) = ((b - a).as_dvec3(), (c - a).as_dvec3());
        let (h, s) = (along.cross(e2), from - a.as_dvec3());
        let det = e1.dot(h);
        (det.abs() > 1e-30).then(|| [s.dot(h) / det, along.dot(s.cross(e1)) / det])
    }
    pub fn hit(&self, id: u32, x: f64, y: f64) -> Hit {
        let (scene, t) = (self.scene, (id & !INSIDE) as usize);
        let [a, b, c] = scene.corners(t);
        let along = self.camera.ray(x, y).1;
        let [u, v] = self.across(t, x, y).unwrap_or([1. / 3.; 2]);
        let u = u.clamp(0., 1.);
        let v = v.clamp(0., 1. - u);
        let weights = Vec3::new((1. - u - v) as f32, u as f32, v as f32);
        let mix = |v: [Vec3; 3]| v[0] * weights.x + v[1] * weights.y + v[2] * weights.z;
        let view = -along.as_vec3();
        let mut g = (b - a).as_dvec3().cross((c - a).as_dvec3()).normalize_or_zero().as_vec3();
        let mut n = mix(scene.triangles[t].map(|v| scene.normals[v as usize])).normalize_or(g);
        if id & INSIDE != 0 {
            (g, n) = (-g, -n);
        }
        // The pieces of a coat take light on both sides as the body does.
        if g.dot(view) < 0. && scene.tufts.contains_key(&t) {
            g = -g;
        }
        // Interpolated normals can tip past the horizon at a silhouette.
        let facing = n.dot(view);
        if facing < 0.02 {
            n = (n + view * (0.02 - facing)).normalize();
        }
        Hit { p: mix([a, b, c]), n, g, view, weights }
    }

    /// Lines about one pixel wide along the triangle's sides.
    pub fn wire(&self, color: Vec3, id: u32, hit: &Hit) -> Vec3 {
        let t = (id & !INSIDE) as usize;
        let [a, b, c] = self.scene.corners(t);
        let camera = self.camera;
        let scale = camera.scale_at(camera.depth(hit.p.as_dvec3())) as f32;
        let double = (b - a).cross(c - a).length();
        let tilt = hit.g.dot(hit.view).abs().max(0.15);
        let dark = self.scene.looks[self.scene.tags[t].look as usize].color.element_sum() < 0.3;
        let mut out = color;
        for (k, (from, to)) in [(a, b), (b, c), (c, a)].into_iter().enumerate() {
            let length = to.distance(from).max(1e-12);
            // The weight of the corner across from a side is the height above it.
            let height = double / length;
            let away = hit.weights[(k + 2) % 3] * height * scale * tilt.sqrt();
            // Lines closer together than a few pixels fade to a tint.
            let room = ((height * scale - 2.) / 8.).clamp(0.12, 1.);
            let strong = if dark { Vec3::new(0.55, 0.75, 1.) } else { Vec3::new(0., 0.02, 0.12) };
            let weak = if dark { Vec3::new(0.3, 0.45, 0.65) } else { Vec3::new(0.02, 0.05, 0.16) };
            let (ink, width, strength) = match self.scene.tags[t].wire[k] {
                HARD => (strong, 1.0, 0.4 + 0.55 * room),
                SEAM => (strong, 0.65, 0.85 * room),
                INNER => (weak, 0.55, 0.75 * room),
                _ => continue,
            };
            out = out.lerp(ink, strength * (width + 0.5 - away).clamp(0., 1.));
        }
        out
    }
}

impl Painter<'_> {
    fn pixel(&self, x: usize, y: usize) -> Vec3 {
        let at = (y * self.seen.width + x) * SAMPLES;
        let ids = &self.seen.ids[at..at + SAMPLES];
        let mut code = [0u64; SAMPLES];
        for s in 0..SAMPLES {
            code[s] = self.seen.cut(at + s).map_or(u64::from(ids[s]), |(solids, part)| 1 << 40 | u64::from(solids) << 32 | u64::from(part));
        }
        let mut sum = Vec3::ZERO;
        for s in 0..SAMPLES {
            if code[..s].contains(&code[s]) {
                continue;
            }
            let (mut middle, mut count) = ([0f64; 2], 0f64);
            for k in (s..SAMPLES).filter(|&k| code[k] == code[s]) {
                let o = offset(k);
                middle = [middle[0] + o[0], middle[1] + o[1]];
                count += 1.;
            }
            let (px, py) = (x as f64 + middle[0] / count, y as f64 + middle[1] / count);
            let color = if code[s] >> 40 == 1 {
                if self.tile.style == Style::Silhouette { Vec3::splat(0.004) } else { self.inks.cap((code[s] >> 32 & 3, code[s] & 0xffff), x, y) }
            } else if ids[s] == EMPTY {
                self.background(px, py, x, y)
            } else {
                self.surface(ids[s], px, py, x, y)
            };
            sum += color * count as f32;
        }
        let color = sum / SAMPLES as f32;
        let outlined = matches!(self.tile.style, Style::Parts | Style::Surfaces);
        let color = if outlined && self.crosses(x, y) { color * 0.35 } else { color };
        if self.clear.is_empty() && self.ghosts.is_none() {
            return color;
        }
        // Whatever lies behind a cut face stays behind it.
        let capped = code.map(|c| c >> 40 == 1);
        self.ghosts(self.clear(color, x, y, &capped), x, y, &capped)
    }

    fn surface(&self, id: u32, px: f64, py: f64, x: usize, y: usize) -> Vec3 {
        let mut hit = self.tile.hit(id, px, py);
        let tag = self.tile.scene.tags[(id & !INSIDE) as usize];
        let color = match self.tile.style {
            Style::Silhouette => return Vec3::splat(0.004),
            Style::Parts | Style::Surfaces => {
                let i = if self.tile.style == Style::Parts { tag.part } else { tag.surface };
                self.names[i as usize] * (0.72 + 0.28 * hit.n.dot(hit.view).max(0.))
            }
            Style::Studio if id & INSIDE != 0 && !self.open[tag.part as usize] => {
                self.inks.wrong * (0.4 + 0.6 * hit.n.dot(hit.view).max(0.))
            }
            Style::Studio => {
                let around = self.nearby(id, hit.g, x, y).unwrap_or_else(|| self.look_around(&hit, None));
                let look = self.tile.material(id, &mut hit).0;
                let light = self.shade(&look, &hit, around);
                tone(light.body + light.shine + light.glow)
            }
        };
        if self.tile.wire { self.tile.wire(color, id, &hit) } else { color }
    }

    fn background(&self, px: f64, py: f64, x: usize, y: usize) -> Vec3 {
        if self.tile.style != Style::Studio {
            return Vec3::splat(1.);
        }
        let [w, h] = self.tile.size.map(|x| x as f64);
        let (u, v) = (px / w - 0.5, py / h - 0.42);
        let glow = 1. - (0.95 * (u * u + v * v)) as f32;
        let wall = self.inks.wall * glow;
        let (from, along) = self.tile.camera.ray(px, py);
        if along.y.abs() < 1e-6 && from.y < f64::from(self.tile.scene.floor) {
            // Level views see the floor edge on.
            return wall * 0.86;
        }
        let Some(p) = self.floor(px, py) else { return wall };
        let around = self.nearby(EMPTY, Vec3::Y, x, y).unwrap_or_else(|| self.floor_around(p, None));
        let full = self.studio.key(Vec3::Y) * KEY;
        let shade = (DOME * around.share + full * around.key) / (DOME + full) * (0.5 + 0.5 * around.crease);
        wall * (0.18 + 0.82 * shade.min(1.))
    }
    /// Where a line of sight meets the floor, seen from above.
    pub fn floor(&self, px: f64, py: f64) -> Option<Vec3> {
        let (from, along) = self.tile.camera.ray(px, py);
        let t = (f64::from(self.tile.scene.floor) - from.y) / along.y;
        (along.y < -1e-6 && t > 0.).then(|| (from + along * t).as_vec3() + Vec3::Y * self.dome.grain() * 0.3)
    }

    fn crosses(&self, x: usize, y: usize) -> bool {
        let [w, h] = self.tile.size;
        let name = |x: usize, y: usize| {
            let id = self.seen.ids[(y * w + x) * SAMPLES];
            let tag = |id: u32| self.tile.scene.tags[(id & !INSIDE) as usize];
            match self.tile.style {
                _ if id == EMPTY => EMPTY,
                Style::Parts => self.tile.names[tag(id).part as usize],
                _ => self.tile.names[tag(id).surface as usize],
            }
        };
        let own = name(x, y);
        (x + 1 < w && name(x + 1, y) != own) || (y + 1 < h && name(x, y + 1) != own)
    }
}
