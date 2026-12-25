//! The coats of a model as primitives. All coats that differ in colour alone
//! share a material, since the colours are in the vertices.
use super::{Dressing, file::{File, number}, mesh::{Primitive, quantize}};
use crate::kernel::{
    coat::{self, CUTOFF, Kind, Pelt, Picture, Reader, Tints},
    model::Model,
    solid::Solid,
};
use glam::DAffine3;
use rayon::prelude::*;
use serde_json::{Value, json};
use std::sync::Arc;

/// A material for coats.
#[derive(Clone, Debug)]
pub struct Fur {
    pub name: String,
    pub kind: Option<Kind>,
    /// The position of its picture in `Dressing::textures`.
    pub picture: Option<usize>,
    /// Whether the picture has clear places.
    pub cut: bool,
    pub roughness: f32,
    pub metal: f32,
}
/// A coat of a part, ready to be written.
#[derive(Clone, Debug)]
pub struct Worn {
    pub part: usize,
    pub pelt: Arc<Pelt>,
    pub tints: Arc<Tints>,
    /// Which of `Dressing::furs`.
    pub fur: usize,
}

const MARK: &str = ".coat";
/// Whether a material with this name belongs to a coat, whose pieces are loose.
pub fn is_coat(name: &str) -> bool {
    name.trim_end_matches('_').ends_with(MARK)
}
/// The picture on the pieces of a coat, by the name of its material.
pub fn drawn(name: &str) -> Option<Arc<Picture>> {
    let kind = name.trim_end_matches('_').strip_suffix(MARK)?;
    serde_json::from_value(json!(kind)).ok().map(Picture::of)
}

/// Give a model's dressing its coats.
pub(super) fn wear(model: &Model, out: &mut Dressing, reader: Reader) {
    for (part, p) in model.parts.iter().enumerate() {
        for pelt in &p.pelts {
            let tints = Arc::new(coat::tints(model, part, pelt, reader));
            let kind = pelt.blade.picture;
            let same = |f: &Fur| f.kind == kind && f.roughness == tints.roughness && f.metal == tints.metal;
            let fur = out.furs.iter().position(same).unwrap_or_else(|| {
                let taken = |n: &str| model.materials.iter().any(|m| m.name == n) || out.furs.iter().any(|f| f.name == n);
                let mut name = format!("{}{MARK}", pelt.coat.name());
                while taken(&name) {
                    name.push('_');
                }
                let known = kind.and_then(|k| out.furs.iter().find(|f| f.kind == Some(k)).and_then(|f| f.picture));
                let drawn = kind.map(Picture::of);
                let picture = known.or_else(|| {
                    out.textures.push(drawn.as_ref()?.png());
                    Some(out.textures.len() - 1)
                });
                out.furs.push(Fur { name, kind, picture, cut: drawn.is_some_and(|p| p.cut), roughness: tints.roughness, metal: tints.metal });
                out.furs.len() - 1
            });
            out.worn.push(Worn { part, pelt: pelt.clone(), tints, fur });
        }
    }
}

impl Worn {
    /// `place` and `weights` as for the part's own mesh. `after` is how many
    /// repeating images come before the coats.
    pub(super) fn primitive(&self, solid: &Solid, place: &DAffine3, weights: Option<&[[(u16, f32); 4]]>, after: usize) -> Primitive {
        let (pelt, blade) = (&*self.pelt, &*self.pelt.blade);
        let n = blade.points.len();
        let mut out = Primitive { material: None, coat: (after + self.fur + 1) as u16, ..Primitive::default() };
        out.positions = pelt.points.iter().flat_map(|&p| place.transform_point3(p).as_vec3().to_array()).collect();
        out.normals = pelt.normals.iter().flat_map(|&p| place.transform_vector3(p).normalize_or(glam::DVec3::Y).as_vec3().to_array()).collect();
        out.tints = self.tints.colors.par_iter().map(|c| [c.x, c.y, c.z, 1.].map(|x| (x.clamp(0., 1.) * 65535.).round() as u16)).collect();
        if blade.picture.is_some() {
            out.uvs = (0..pelt.points.len()).flat_map(|v| pelt.uv(v / n, v % n)).collect();
        }
        if let Some(w) = weights {
            for hung in pelt.weights(solid, w).iter().map(quantize) {
                out.joints.extend(std::iter::repeat_n(hung.0, n));
                out.weights.extend(std::iter::repeat_n(hung.1, n));
            }
        }
        out.indices = pelt.corners().flatten().collect();
        out
    }
}

impl Fur {
    pub(super) fn material(&self, mut slot: impl FnMut(usize) -> Value) -> Value {
        let mut value = json!({
            "name": self.name,
            "pbrMetallicRoughness": {
                "baseColorFactor": [1, 1, 1, 1],
                "metallicFactor": number(f64::from(self.metal)),
                "roughnessFactor": number(f64::from(self.roughness)),
            },
        });
        if let Some(t) = self.picture {
            value["pbrMetallicRoughness"]["baseColorTexture"] = slot(t);
        }
        if self.cut {
            value["alphaMode"] = json!("MASK");
            value["alphaCutoff"] = json!(CUTOFF);
        }
        // A sheet has two sides.
        if !matches!(self.kind, None | Some(Kind::Scales | Kind::Shingles)) {
            value["doubleSided"] = json!(true);
        }
        value
    }
}

impl File {
    /// Colours with 16 bits, because dark ones would show steps with 8. Those
    /// that were made with 8 keep them.
    pub(super) fn tints(&mut self, x: &[[u16; 4]]) -> usize {
        if x.as_flattened().iter().all(|x| x % 257 == 0) {
            return self.weights(&x.iter().map(|c| c.map(|x| (x / 257) as u8)).collect::<Vec<_>>());
        }
        let bytes: Vec<u8> = x.as_flattened().iter().flat_map(|x| x.to_le_bytes()).collect();
        self.shares(&bytes, x.len())
    }
}
