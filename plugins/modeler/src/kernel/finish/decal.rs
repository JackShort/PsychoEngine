//! Lettering, signs, fittings and pictures laid onto a surface.
//!
//! A decal is projected straight onto the faces that look its way, close to
//! its spot, so it follows bevels and gentle curves.
use super::{
    letters, seat,
    noise::{haze, smooth},
    surface::Film,
};
use crate::kernel::{
    doc::Sign,
    fault::{Fault, Result},
    model::Part,
    preview::material::{hex, linear},
};
use glam::{Vec2, Vec3};
use std::{collections::BTreeMap, sync::Arc};

/// A picture in linear light, with cover in `w`.
#[derive(Debug)]
pub struct Bitmap {
    width: usize,
    height: usize,
    data: Vec<glam::Vec4>,
}
enum Face {
    Text(letters::Line),
    Sign(Sign),
    Image(Arc<Bitmap>),
}
pub struct Stamp {
    point: Vec3,
    right: Vec3,
    up: Vec3,
    out: Vec3,
    /// Half the width and height.
    half: Vec2,
    reach: f32,
    face: Face,
    color: Option<Vec3>,
    pub glow: Vec3,
    depth: f32,
    seed: u32,
}

/// Where a decal lies.
#[derive(Clone, Debug)]
pub struct Outline {
    point: Vec3,
    right: Vec3,
    up: Vec3,
    out: Vec3,
    /// Half the width and height, and how far it reaches in.
    most: Vec3,
}
impl Outline {
    /// Whether any of the decal may fall on a triangle that faces along `n`.
    pub fn touches(&self, corners: [Vec3; 3], n: Vec3) -> bool {
        if n.dot(self.out) < 0.25 {
            return false;
        }
        let at = corners.map(|c| Vec3::new((c - self.point).dot(self.right), (c - self.point).dot(self.up), (c - self.point).dot(self.out)));
        let (lo, hi) = (at[0].min(at[1]).min(at[2]), at[0].max(at[1]).max(at[2]));
        hi.cmpge(-self.most).all() && lo.cmple(self.most).all()
    }
}

pub fn color(text: &str) -> Vec3 {
    u32::from_str_radix(text.trim_start_matches('#'), 16).map_or(Vec3::ONE, hex)
}
pub fn bitmap(name: &str, bytes: &[u8]) -> Result<Bitmap> {
    let bad = |why: String| {
        Fault::new("decal_image", format!("The picture \"{name}\" cannot be read: {why}.")).fix("Use a PNG of at most 4096 x 4096.")
    };
    let mut d = png::Decoder::new(std::io::Cursor::new(bytes));
    d.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut r = d.read_info().map_err(|e| bad(e.to_string()))?;
    let (w, h) = (r.info().width as usize, r.info().height as usize);
    if w > 4096 || h > 4096 || w == 0 || h == 0 {
        return Err(bad(format!("it is {w} x {h}")));
    }
    let mut buffer = vec![0; r.output_buffer_size().ok_or_else(|| bad("it is too large".into()))?];
    let info = r.next_frame(&mut buffer).map_err(|e| bad(e.to_string()))?;
    let many = info.color_type.samples();
    let data = buffer[..info.buffer_size()]
        .chunks_exact(many)
        .map(|p| {
            let c = |k: usize| linear(f32::from(p[k]) / 255.);
            let a = f32::from(p[many - 1]) / 255.;
            if many < 3 { Vec3::splat(c(0)).extend(a) } else { Vec3::new(c(0), c(1), c(2)).extend(a) }
        })
        .collect();
    Ok(Bitmap { width: w, height: h, data })
}
impl Bitmap {
    /// `p` from 0 to 1, right and down. Averages `wide` pixels.
    fn at(&self, p: Vec2, wide: f32) -> glam::Vec4 {
        let n = (wide.ceil() as i32).clamp(1, 16);
        let mut sum = glam::Vec4::ZERO;
        for i in 0..n * n {
            let off = Vec2::new((i % n) as f32 + 0.5, (i / n) as f32 + 0.5) / n as f32 - 0.5;
            let q = p * Vec2::new(self.width as f32, self.height as f32) + off * wide.max(1.);
            let (x, y) = (q.x.clamp(0., self.width as f32 - 1.) as usize, q.y.clamp(0., self.height as f32 - 1.) as usize);
            let c = self.data[y * self.width + x];
            sum += (c.truncate() * c.w).extend(c.w);
        }
        let a = sum.w.max(1e-6);
        (sum.truncate() / a).extend(sum.w / (n * n) as f32)
    }
}

/// The decals of one part. `images` are PNG files by name.
pub fn stamps(part: &Part, images: &BTreeMap<String, Vec<u8>>, read: &mut BTreeMap<String, Arc<Bitmap>>) -> Result<Vec<Stamp>> {
    let mut out = vec![];
    for (i, d) in part.decals.iter().enumerate() {
        let look = &d.look;
        let face = if let Some(text) = &look.text {
            Face::Text(letters::Line::new(text))
        } else if let Some(name) = &look.image {
            let map = match read.get(name) {
                Some(m) => m.clone(),
                None => {
                    let bytes = images.get(name).ok_or_else(|| {
                        let names: Vec<&str> = images.keys().map(String::as_str).collect();
                        let has = if names.is_empty() { "No pictures came with it.".into() } else { format!("It came with {}.", names.join(", ")) };
                        Fault::new("decal_image", format!("The recipe asks for the picture \"{name}\". {has}")).part(&part.name)
                    })?;
                    let m = Arc::new(bitmap(name, bytes).map_err(|f| f.part(&part.name))?);
                    read.insert(name.clone(), m.clone());
                    m
                }
            };
            Face::Image(map)
        } else {
            Face::Sign(look.sign.unwrap_or_default())
        };
        let size = if let Face::Image(m) = &face { Some([m.width, m.height]) } else { None };
        let half = seat::half(look, size);
        // A decal over nothing stays where it was, and the checks name it.
        let f = &seat::seat(&part.solid, &d.frame, half).map_or_else(|| d.frame, |s| s.frame);
        let half = half.as_vec2();
        let depth = look.depth.map_or_else(|| if let Face::Sign(s) = &face { s.depth(half * 2.) } else { 0. }, |x| x as f32);
        out.push(Stamp {
            point: f.point.as_vec3(),
            right: f.u.as_vec3(),
            up: f.v.as_vec3(),
            out: f.normal.as_vec3(),
            half,
            reach: half.max_element() * 0.8,
            face,
            color: look.color.as_deref().map(color),
            glow: look.glow.as_deref().map_or(Vec3::ZERO, color) * look.strength.unwrap_or(1.) as f32,
            depth,
            seed: i as u32 * 131 + 7,
        });
    }
    Ok(out)
}

/// Distance to a rounded box, below zero inside.
fn slab(p: Vec2, half: Vec2, round: f32) -> f32 {
    let d = p.abs() - half + round;
    d.max(Vec2::ZERO).length() + d.x.max(d.y).min(0.) - round
}
fn line(p: Vec2, a: Vec2, b: Vec2) -> f32 {
    let (p, d) = (p - a, b - a);
    (p - d * (p.dot(d) / d.length_squared().max(1e-12)).clamp(0., 1.)).length()
}

impl Stamp {
    /// The thinnest line that must stay readable, in metres.
    pub fn finest(&self) -> f32 {
        let small = self.half.min_element() * 2.;
        match &self.face {
            Face::Text(_) => small * letters::STROKE * 2.,
            Face::Sign(Sign::Screw) => small * 0.2,
            Face::Sign(_) => small * 0.1,
            Face::Image(m) => (small / m.height as f32).max(small / 96.),
        }
    }
    pub fn outline(&self) -> Outline {
        Outline { point: self.point, right: self.right, up: self.up, out: self.out, most: self.half.extend(self.reach) }
    }
    /// Lay the decal over a surface. `chips` is how much of the coat is gone.
    pub fn lay(&self, q: Vec3, n: Vec3, texel: f32, chips: f32, film: Film, glow: &mut Vec3) -> Film {
        let d = q - self.point;
        let away = d.dot(self.out);
        let facing = n.dot(self.out);
        if facing < 0.25 || away < -self.reach || away > self.reach * 0.35 {
            return film;
        }
        let p = Vec2::new(d.dot(self.right), d.dot(self.up));
        if p.x.abs() > self.half.x + texel || p.y.abs() > self.half.y + texel {
            return film;
        }
        let soft = texel * 0.7;
        let cover = |d: f32| smooth(soft, -soft, d);
        let own = self.color.unwrap_or(Vec3::splat(0.82));
        let mut film = film;
        // How deep the shape sinks in, how dark it is there, and where paint is.
        let (mut sink, mut shade) = (0f32, 0f32);
        let mut coat: Option<(Vec3, f32)> = None;
        match &self.face {
            Face::Text(t) => {
                let unit = self.half.y * 2.;
                let squeeze = t.width * unit / (self.half.x * 2.);
                let at = Vec2::new((p.x + self.half.x) * squeeze, p.y + self.half.y) / unit;
                let c = cover(t.distance(at) * unit);
                coat = (self.depth == 0. || self.color.is_some()).then_some((own, c));
                (sink, shade) = (c, c * 0.45);
            }
            Face::Image(m) => {
                let at = Vec2::new(p.x / self.half.x, -p.y / self.half.y) * 0.5 + 0.5;
                let c = m.at(at, texel / (self.half.y * 2.) * m.height as f32);
                let inside = cover(slab(p, self.half, 0.));
                coat = Some((c.truncate() * self.color.unwrap_or(Vec3::ONE), c.w * inside));
                sink = c.w * inside;
            }
            Face::Sign(sign) => {
                self.sign(*sign, p, texel, &mut sink, &mut shade, &mut coat);
                // A painted sign with a depth is cut in, and one without a
                // color is only cut.
                if let Some((_, c)) = coat.filter(|_| self.depth != 0. && sink == 0.) {
                    (sink, shade) = (c, c * 0.3);
                    coat = coat.filter(|_| self.color.is_some() || matches!(sign, Sign::Hazard | Sign::Warning));
                }
            }
        }
        if let Some((color, c)) = coat {
            let fade = 1. - 0.12 * haze(q, 0.02, 3, 0.6, self.seed, texel);
            let c = c * (1. - chips);
            film = film.mix(Film { color: color * fade, rough: film.rough.max(0.42), metal: 0., height: film.height.max(2e-5) + 3e-5 }, c);
            *glow = glow.lerp(self.glow, c);
        }
        if self.depth != 0. {
            film.height -= sink * self.depth;
            if coat.is_none() && self.depth > 0. {
                film.color *= 1. - shade * 0.6;
                film.rough = (film.rough + shade * 0.15).min(1.);
            }
        }
        film
    }
    fn sign(&self, sign: Sign, p: Vec2, texel: f32, sink: &mut f32, shade: &mut f32, coat: &mut Option<(Vec3, f32)>) {
        let half = self.half;
        let small = half.min_element();
        let soft = texel * 0.7;
        let cover = |d: f32| smooth(soft, -soft, d);
        let dark = hex(0x17181a);
        match sign {
            Sign::Stripe => *coat = Some((self.color.unwrap_or(Vec3::splat(0.82)), cover(slab(p, half, 0.)))),
            Sign::Hazard => {
                // Bars at 45 degrees, as wide as they are far apart.
                let wide = small * 0.9;
                let t = (p.x + p.y) * std::f32::consts::FRAC_1_SQRT_2 / wide;
                let d = ((t - 2. * (t * 0.5).round()).abs() - 0.5) * wide;
                let c = self.color.unwrap_or(hex(0xe0a80c)).lerp(dark, cover(d));
                *coat = Some((c, cover(slab(p, half, 0.))));
            }
            Sign::Arrow => {
                // Points up. Turn it with `angle`.
                let head = half.x.min(half.y);
                let tip = Vec2::new(p.x.abs(), half.y - p.y);
                let head = ((tip.x - tip.y * half.x / head) * 0.72).max(tip.y - head);
                let tail = slab(p + Vec2::new(0., half.x.min(half.y) * 0.45), Vec2::new(half.x * 0.36, half.y - half.x.min(half.y) * 0.45), 0.);
                *coat = Some((self.color.unwrap_or(Vec3::splat(0.82)), cover(head.min(tail))));
            }
            Sign::Warning => {
                let r = small;
                let q = Vec2::new(p.x.abs(), p.y + r * 0.22);
                // A rounded triangle with a border and an exclamation mark.
                let side = q.dot(Vec2::new(0.866, 0.5)).max(-q.y) - r * 0.52;
                let bar = line(p, Vec2::new(0., r * 0.34), Vec2::new(0., -r * 0.12)) - r * 0.085;
                let dot = (p - Vec2::new(0., -r * 0.40)).length() - r * 0.10;
                let ink = cover(bar.min(dot)).max(cover((side + r * 0.13).abs() - r * 0.045));
                *coat = Some((self.color.unwrap_or(hex(0xe8b00e)).lerp(dark, ink), cover(side - r * 0.07)));
            }
            Sign::Circle => {
                let d = p.length();
                let wide = small * 0.16;
                *coat = Some((self.color.unwrap_or(Vec3::splat(0.82)), cover((d - small + wide * 0.5).abs() - wide * 0.5)));
            }
            Sign::Panel => {
                // A groove around a separate plate.
                let wide = (small * 0.05).clamp(texel * 1.1, 0.004f32.max(texel * 1.1));
                let c = cover((slab(p, half - wide, small * 0.12) + wide * 0.5).abs() - wide * 0.5);
                (*sink, *shade) = (c, c);
            }
            Sign::Screw => {
                let r = small * 0.94;
                let d = p.length();
                let slot = (p.x.abs().min(p.y.abs()) - r * 0.13).max(p.x.abs().max(p.y.abs()) - r * 0.62);
                let slot = cover(slot);
                let rim = cover((d - r).abs() - r * 0.08);
                // The head stands a little proud of a dark ring.
                *sink = rim + slot * 1.3 - cover(d - r * 0.9) * 0.35 * smooth(r, r * 0.5, d);
                *shade = rim.max(slot);
                if let Some(c) = self.color {
                    *coat = Some((c, cover(d - r * 0.9) * (1. - slot)));
                }
            }
            Sign::Vent => {
                let count = (half.y / (half.x * 0.16).max(texel * 2.2)).round().clamp(2., 12.);
                let step = half.y * 2. / count;
                let row = ((p.y + half.y) / step).floor().clamp(0., count - 1.);
                let y = p.y + half.y - (row + 0.5) * step;
                let c = cover(slab(Vec2::new(p.x, y), Vec2::new(half.x, step * 0.27), step * 0.27));
                // Louvres slope inward from their top edge.
                *sink = c * (0.65 + 0.35 * (y / (step * 0.27)).clamp(-1., 1.));
                *shade = c * 1.5;
            }
        }
    }
}
