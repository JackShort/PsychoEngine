//! Hair that grows strands on its cards when it is imported.
//!
//! `groom` on a hair material asks for it. The cards stay as they are and
//! the strands join them as a second piece of the detailed level. The player
//! draws the strands over the cards once the hair is large on screen.
use super::*;
use art::visual::groom::{self, Pigment, Spec};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Setting {
    /// Zero grows by the width of the cards.
    pub strands: u32,
    pub segments: u32,
    /// Least root width in metres.
    pub width: f32,
    pub cover: f32,
    /// Most the width grows to, in metres.
    pub widest: f32,
    /// How far a strand may sink under a curved card, in metres.
    pub sag: f32,
    /// Spread above the cards in metres.
    pub depth: f32,
    pub taper: f32,
    pub clump: f32,
    pub spread: f32,
    /// Width of the hair on screen at which strands join the cards.
    pub pixels: f32,
    pub seed: u32,
}
impl Default for Setting {
    fn default() -> Self {
        let spec = Spec::default();
        Self {
            strands: 0,
            segments: spec.segments,
            width: spec.width,
            cover: spec.cover,
            widest: spec.widest,
            sag: spec.sag,
            depth: spec.depth,
            taper: spec.taper,
            clump: spec.clump,
            spread: spec.spread,
            pixels: 280.,
            seed: spec.seed,
        }
    }
}
impl Setting {
    /// `true` takes every default, `false` or `null` grows nothing.
    pub fn parse(value: &Value) -> Result<Option<Self>> {
        let mut setting = Self::default();
        let fields = match value {
            Value::Null | Value::Bool(false) => return Ok(None),
            Value::Bool(true) => return Ok(Some(setting)),
            Value::Object(fields) => fields,
            _ => bail!("groom must be true, false or an object"),
        };
        for (key, value) in fields {
            let number = value.as_f64().filter(|v| v.is_finite());
            let within = |lo: f64, hi: f64| {
                number
                    .filter(|v| (lo..=hi).contains(v))
                    .with_context(|| format!("groom.{key} must be in {lo}..{hi}"))
            };
            match key.as_str() {
                "strands" => setting.strands = within(1., 200_000.)?.round() as u32,
                "segments" => setting.segments = within(1., 32.)?.round() as u32,
                "widthMm" => setting.width = within(0.01, 5.)? as f32 * 1e-3,
                "cover" => setting.cover = within(0., 16.)? as f32,
                "widestMm" => setting.widest = within(0.01, 5.)? as f32 * 1e-3,
                "sagMm" => setting.sag = within(0.05, 50.)? as f32 * 1e-3,
                "depthMm" => setting.depth = within(0., 50.)? as f32 * 1e-3,
                "taper" => setting.taper = within(0., 1.)? as f32,
                "clump" => setting.clump = within(0., 1.)? as f32,
                "spread" => setting.spread = within(0., 1.)? as f32,
                "pixels" => setting.pixels = within(1., 8192.)? as f32,
                "seed" => setting.seed = within(0., u32::MAX as f64)?.round() as u32,
                _ => bail!("unknown groom setting {key}"),
            }
        }
        Ok(Some(setting))
    }
}

#[derive(Default)]
pub(super) struct Summary {
    pub strands: usize,
    pub cards: usize,
    pub bare: usize,
    pub vertices: usize,
    pub triangles: usize,
    /// Summed strand length in metres.
    pub length: f32,
    pub width: f32,
    pub pixels: f32,
}
impl Summary {
    pub fn add(&mut self, other: &Self) {
        self.strands += other.strands;
        self.cards += other.cards;
        self.bare += other.bare;
        self.vertices += other.vertices;
        self.triangles += other.triangles;
        self.length += other.length;
        self.width = self.width.max(other.width);
        self.pixels = if self.pixels > 0. { self.pixels.min(other.pixels) } else { other.pixels };
    }
    pub fn report(&self) -> Value {
        json!({"strands":self.strands,"cards":self.cards,"bare":self.bare,"vertices":self.vertices,"triangles":self.triangles,
            "meanLengthMm":((self.length / self.strands.max(1) as f32) as f64 * 1e4).round() / 10.,
            "widthMm":(self.width as f64 * 1e6).round() / 1e3,"pixels":self.pixels})
    }
}

/// Strands to a metre of card width when a material asks for no number, and
/// the most a whole model grows that way. One strand costs about a kilobyte.
pub(super) const DENSITY: f32 = 18_000.;
pub(super) const BUDGET: f32 = 12_000.;
/// What a piece would grow at that density.
pub(super) fn wanted(card: &RawPiece, setting: &Setting, unit: f32) -> f32 {
    if setting.strands > 0 {
        return 0.;
    }
    groom::across(&card.vertices, &card.indices) * unit * DENSITY
}

/// The strands of one hair piece and the single point that stands in for
/// them in the reduced level, where only cards draw. `unit` is metres per
/// unit of the piece's vertices. `share` scales the number a piece grows
/// when it asked for none, so a model's hair, beard and whiskers stay
/// within one budget.
pub(super) fn grow(card: &RawPiece, setting: &Setting, unit: f32, share: f32, pigment: Option<&Pigment>) -> Option<(RawPiece, RawPiece, Summary)> {
    let unit = if unit.is_finite() && unit > 0. { unit } else { 1. };
    let spec = Spec {
        strands: setting.strands,
        density: DENSITY * unit * share,
        segments: setting.segments,
        width: setting.width / unit,
        cover: setting.cover,
        widest: setting.widest / unit,
        sag: setting.sag / unit,
        depth: setting.depth / unit,
        taper: setting.taper,
        clump: setting.clump,
        spread: setting.spread,
        // Well under the card's own test, which each painted hair passes
        // and the mean of hairs and gaps does not.
        bare: (0.25 * card.material.cutoff).max(0.03),
        seed: setting.seed,
    };
    let grown = groom::grow(&card.vertices, &card.indices, &spec, pigment);
    if grown.strands == 0 {
        return None;
    }
    let targets = card
        .targets
        .iter()
        .map(|shape| {
            grown
                .anchors
                .iter()
                .map(|anchor| {
                    let mut delta = RawDelta { position: Vec3::ZERO, normal: Vec3::ZERO };
                    for (&i, &w) in anchor.corners.iter().zip(&anchor.weights) {
                        delta.position += shape[i as usize].position * w;
                        delta.normal += shape[i as usize].normal * w;
                    }
                    delta
                })
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    // The strands carry the texture's colour themselves and need no test.
    let mut material = card.material;
    material.texture = None;
    material.emissive_map = None;
    material.relief_map = None;
    material.height = 0.;
    material.layer_map = None;
    material.layer_edge = [0.; 2];
    (material.stretched_map, material.compressed_map) = (None, None);
    material.emissive_average = None;
    material.cutoff = 0.;
    material.blend = false;
    material.color[3] = 1.;
    let summary = Summary {
        strands: grown.strands,
        cards: grown.cards,
        bare: grown.bare,
        vertices: grown.vertices.len(),
        triangles: grown.indices.len() / 3,
        length: grown.length * unit,
        width: grown.width * unit,
        pixels: setting.pixels,
    };
    let stub = RawPiece {
        vertices: vec![grown.vertices[0]],
        targets: targets.iter().map(|shape| vec![RawDelta { position: shape[0].position, normal: shape[0].normal }]).collect(),
        indices: vec![0, 0, 0],
        node: card.node,
        skin: card.skin,
        material,
        tress: Some(Tress::Strands),
    };
    let strands = RawPiece {
        vertices: grown.vertices,
        targets,
        indices: grown.indices,
        node: card.node,
        skin: card.skin,
        material,
        tress: Some(Tress::Strands),
    };
    Some((strands, stub, summary))
}
