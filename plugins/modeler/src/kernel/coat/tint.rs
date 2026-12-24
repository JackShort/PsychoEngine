//! The colours of a coat: what the body wears under each piece.
use super::{Kind, Pelt, Picture};
use crate::kernel::{model::Model, preview::material::{Look, encode, linear}};
use glam::Vec3;
use rayon::prelude::*;

/// A linear colour for each point of a coat, and its roughness and metal.
#[derive(Clone, Debug, Default)]
pub struct Tints {
    pub colors: Vec<Vec3>,
    pub roughness: f32,
    pub metal: f32,
}

/// How dark a piece is at its root, where others cover it.
fn root(kind: Option<Kind>) -> f32 {
    match kind {
        Some(Kind::Fur) => 0.36,
        Some(Kind::Down) => 0.42,
        Some(Kind::Feathers) => 0.45,
        Some(Kind::Straw | Kind::Leaves) => 0.4,
        Some(Kind::Scales | Kind::Shingles) => 0.3,
        None => 0.,
    }
}
/// How bright a coat looks from outside against its tips, as the darker roots
/// show here and there. Measured with rays on an egg, through what is cut out.
fn shown(kind: Option<Kind>) -> f32 {
    match kind {
        Some(Kind::Fur) => 0.99,
        Some(Kind::Feathers) => 0.93,
        Some(Kind::Down) => 0.925,
        Some(Kind::Scales) => 0.89,
        Some(Kind::Shingles) => 0.89,
        Some(Kind::Straw) => 0.99,
        Some(Kind::Leaves) => 0.855,
        None => 1.,
    }
}
fn rough(kind: Option<Kind>) -> f32 {
    match kind {
        Some(Kind::Scales) => 0.38,
        Some(Kind::Leaves) => 0.55,
        _ => 0.82,
    }
}
fn hex(c: &str) -> Option<Vec3> {
    let c = u32::from_str_radix(c.strip_prefix('#').filter(|h| h.len() == 6)?, 16).ok()?;
    Some(Vec3::from_array([c >> 16 & 255, c >> 8 & 255, c & 255].map(|x| linear(x as f32 / 255.))))
}

/// How a reader of the finished model turns the bytes of an image into light.
/// Colours in images and colours of vertices only agree if a coat knows it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Reader {
    /// By the curve of sRGB, as the standard for exported files says.
    #[default]
    Exact,
    /// By squaring, as this engine's shaders do. That is up to a quarter
    /// brighter in dark colours. Colours of vertices and plain ones are exact.
    Squares,
}
impl Reader {
    /// What it sees where an image was meant to have this linear colour.
    pub fn sees(self, c: Vec3) -> Vec3 {
        match self {
            Self::Exact => c,
            Self::Squares => Vec3::from_array(c.to_array().map(|x| encode(x).powi(2))),
        }
    }
}

/// The colours of one coat of a part. On average they are those of the paint
/// below, so that a far level without the coat looks the same to `reader`.
pub fn tints(model: &Model, part: usize, pelt: &Pelt, reader: Reader) -> Tints {
    let (p, blade) = (&model.parts[part], &pelt.blade);
    let kind = blade.picture;
    let of = |surface: u32| p.solid.surfaces.get(surface as usize).and_then(|s| s.material).or(p.material);
    let look = |m: Option<u32>| m.and_then(|m| model.materials.get(m as usize)).map_or_else(Look::clay, Look::of);
    let mut out = Tints { colors: vec![], roughness: rough(kind), metal: 0. };
    let own = pelt.coat.color.as_deref().and_then(hex);
    let tip = pelt.coat.tip.as_deref().and_then(hex);
    let finish = model.finish.as_deref();
    let width = pelt.size[0].min(pelt.size[1]) as f32 * 0.5;
    let under: Vec<Vec3> = pelt.under.par_iter().map(|r| {
        if let Some(c) = own {
            return c;
        }
        let t = r.triangle as usize;
        let material = of(p.solid.owner[t]);
        let textured = |f: &&crate::kernel::finish::Finish| material.is_some_and(|m| f.textured.get(m as usize) == Some(&true));
        let Some((f, uv)) = finish.filter(textured).and_then(|f| Some((f, f.uvs.get(part)?.get(t)?))) else { return look(material).color };
        let at = |w: [f64; 3]| [0, 1].map(|k| (0..3).map(|c| uv[c][k] * w[c] as f32).sum::<f32>());
        let corners = p.solid.corners(t);
        let [a, b, c] = corners;
        let real = (b - a).cross(c - a).length() as f32;
        let flat = ((uv[1][0] - uv[0][0]) * (uv[2][1] - uv[0][1]) - (uv[2][0] - uv[0][0]) * (uv[1][1] - uv[0][1])).abs();
        let scale = if real > 0. { (flat / real).sqrt() } else { 0. };
        match f.coats.get(part).filter(|c| c.of.get(t).is_some_and(|&k| k > 0)) {
            Some(c) => {
                let k = c.of[t] as usize - 1;
                let tint: Vec3 = (0..3).map(|i| Vec3::from_array(c.tint[t][i].map(|x| f32::from(x) / 255.)) * r.weights[i] as f32).sum();
                // The image by itself, as only its bytes are read.
                let whole = f.tiles[k].color;
                let image = f.repeated(k, at(r.weights), width * scale * f.tiles[k].image.size() as f32).color / whole.max(Vec3::splat(1e-6));
                reader.sees(image) * whole * tint
            }
            // From as wide a place as a piece, so that no speck of the paint
            // colours one alone. All of it lies in the triangle: beyond that
            // the image may show some other part.
            None => {
                let texels = (width * scale * f.size() as f32).min(2.);
                let place = r.mix(corners);
                let mut sum = f.sample(at(r.weights), texels).color;
                for k in 0..3 {
                    let far = (f64::from(width) / corners[k].distance(place).max(1e-12)).min(0.8);
                    let mut w = r.weights.map(|w| w * (1. - far));
                    w[k] += far;
                    sum += f.sample(at(w), texels).color;
                }
                reader.sees(sum / 4.)
            }
        }
    }).collect();
    let dark = root(kind);
    let mean = kind.map_or(1., |k| Picture::of(k).mean(reader));
    let level = 1. / (mean * shown(kind));
    // A shape of the recipe wears its own materials.
    let worn: Vec<Vec3> = blade.surfaces.iter().map(|&s| pelt.paints.get(s as usize).map_or(Vec3::ONE, |&m| if m == u32::MAX { Vec3::ZERO } else { look(Some(m)).color })).collect();
    if let Some(&m) = pelt.paints.iter().find(|&&m| m != u32::MAX) {
        let l = look(Some(m));
        (out.roughness, out.metal) = (l.roughness, l.metal);
    }
    if let Some(r) = pelt.coat.roughness {
        out.roughness = r as f32;
    }
    out.colors = (0..pelt.points.len()).into_par_iter().map(|i| {
        let (piece, k) = (i / blade.points.len(), i % blade.points.len());
        let point = &blade.points[k];
        let along = point.along.clamp(0., 1.) as f32;
        let below = under[piece * blade.columns + point.column];
        let mut c = match (worn.get(k), pelt.paints.is_empty() || own.is_some()) {
            (Some(w), false) if *w != Vec3::ZERO => *w,
            _ => below,
        };
        if let Some(t) = tip {
            c = c.lerp(t, along * along * (3. - 2. * along));
        }
        let c = c * level * pelt.bright[piece] * (1. - dark * (1. - along));
        // What is too bright for a picture with shades keeps its hue.
        c.max(Vec3::ZERO) / c.max_element().max(1.)
    }).collect();
    out
}
