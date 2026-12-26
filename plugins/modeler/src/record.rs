//! What a built model keeps beside its mesh. The recipe and its parameters can
//! always make the model again. The part table answers questions and explains
//! changes without running anything. An exported game carries none of it.
use super::graft;
use engine::error::fault;
use anyhow::Result;
use crate::kernel::{
    doc::{Anchor, ColliderKind, Decal, Doc, JointKind},
    follow::Way,
    glb,
    model::Model,
    solid::Bounds,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// The settings field of an asset that holds the record.
pub const FIELD: &str = "modeler";
pub const VERSION: u32 = 1;
/// Every revision keeps the whole project tree, so a recipe has to stay small.
pub const MAX_SOURCE: usize = 128 * 1024;
/// The recipe, its restored parts and the part table together.
pub const MAX_RECORD: usize = 1024 * 1024;
const MAX_FITS: usize = 256 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Record {
    pub version: u32,
    pub source: String,
    /// Values given by the caller. The recipe declares the rest.
    #[serde(skip_serializing_if = "Map::is_empty")]
    pub params: Map<String, Value>,
    /// Parts brought back from an earlier revision.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub kept: BTreeMap<String, Kept>,
    /// The library entries the recipe uses, as they were.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub libraries: super::shelf::Pins,
    /// The content digests of PNG files its decals show. The bytes are kept
    /// beside the asset, never in a game.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub images: BTreeMap<String, String>,
    pub quality: String,
    /// Changes whenever the shape, materials or joints change.
    pub digest: String,
    pub size: [f64; 3],
    pub min: [f64; 3],
    pub triangles: usize,
    /// Texels along a side that were chosen for it, before the limit of its
    /// quality. None when the recipe names a size.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub texture: Option<u32>,
    /// The materials that are the project's own: the name in the recipe and
    /// the ID in the project.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub shared: BTreeMap<String, String>,
    /// A short digest of each material's settings, by name.
    pub materials: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub clips: Vec<String>,
    pub parts: Vec<Part>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Kept {
    /// Where the part came from.
    pub revision: String,
    /// What the recipe made of this part when it was restored. A different
    /// result later means somebody edited the part, and the edit wins.
    pub instead: String,
    pub piece: Doc,
    /// Its pictures, by their names in `piece`.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub images: BTreeMap<String, String>,
    /// Set when a merge kept the part: what it hangs from and may touch. A
    /// restored part keeps the places the recipe gives it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hold: Option<Hold>,
    /// A merge left the part out, although the recipe still makes it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Hold {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows: Option<crate::kernel::doc::Follows>,
    pub parent: Option<String>,
    pub touches: Vec<String>,
}
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Part {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub digest: String,
    /// The mesh alone, relative to the part's own origin.
    pub shape: String,
    /// Origin in model space, which is the pivot of a jointed part.
    pub origin: [f64; 3],
    /// Bounds in model space at rest.
    pub min: [f64; 3],
    pub max: [f64; 3],
    pub volume: f64,
    pub area: f64,
    pub triangles: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub joint: Option<Joint>,
    /// For a part that reaches between its parent and another part.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reach: Option<Reaching>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sockets: Vec<Socket>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub colliders: Vec<ColliderKind>,
    /// The shapes those became, in the part's own space. None when a model has
    /// so many that they would crowd every revision. They are fitted again
    /// when somebody asks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fits: Option<Vec<Fit>>,
    /// What those were fitted to, from `glb::marks`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mark: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub touches: Vec<String>,
    /// Kilograms that the recipe states.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mass: Option<f64>,
    /// A digest of the signs, lettering and screws drawn on it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decals: Option<String>,
    /// The feathers, fur and so on that it wears, in words.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub coats: Vec<String>,
    /// Where its surface lies within its bounds, which tells a hole that
    /// moved from one that stayed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spread: Option<[f64; 9]>,
    /// Kilograms per cubic metre, which its materials decide.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub density: Option<f64>,
}
/// Where a part begins, on its parent, and what it faces, both in the space of
/// those parts.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Reaching {
    pub from: [f64; 3],
    pub to: String,
    pub at: [f64; 3],
    /// Pieces that one that stretches is drawn in, and which of them this is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pieces: Option<[usize; 2]>,
}
/// A row of `glb::metadata`, as are `Socket` and `Fit`. Radians or metres.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Joint {
    pub kind: JointKind,
    pub axis: [f64; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limits: Option<[f64; 2]>,
    /// Metres along the axis for each turn of a screw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follows: Option<Follows>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub physics: Map<String, Value>,
}
/// How a joint moves with another one, in radians and metres.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Follows {
    pub joint: String,
    /// The other one slides.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub slides: bool,
    /// The part whose length it keeps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keeps: Option<String>,
    #[serde(flatten)]
    pub way: Way,
}
impl Joint {
    /// Degrees for turning joints, metres for a slider, as in the recipe.
    pub fn range(&self) -> Option<[f64; 2]> {
        self.limits.map(|l| l.map(|x| tidy(if turns(self.kind) { x.to_degrees() } else { x })))
    }
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Socket {
    pub name: String,
    pub translation: [f64; 3],
    /// Turns +Y to the way out of the surface.
    pub rotation: [f64; 4],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub accepts: Vec<String>,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Fit {
    pub shape: Value,
    pub translation: [f64; 3],
    pub rotation: [f64; 4],
    pub error: f64,
}

pub fn turns(kind: JointKind) -> bool {
    kind != JointKind::Slider
}
/// Six decimals. Enough for a micrometre, and short in JSON.
pub fn tidy(x: f64) -> f64 {
    let y = (x * 1e6).round() / 1e6;
    if y == 0. { 0. } else { y }
}
fn tidy3(v: glam::DVec3) -> [f64; 3] {
    v.to_array().map(tidy)
}
fn shape(solid: &crate::kernel::Solid) -> String {
    let mut hash = blake3::Hasher::new();
    let mut lead = |n: usize| {
        hash.update(&(n as u64).to_le_bytes());
    };
    lead(solid.points.len());
    lead(solid.triangles.len());
    for p in &solid.points {
        for x in p.to_array() {
            // Joining minus zero with zero keeps equal shapes equal.
            hash.update(&(x + 0.).to_le_bytes());
        }
    }
    for (t, o) in solid.triangles.iter().zip(&solid.owner) {
        for i in t.iter().chain([o]) {
            hash.update(&i.to_le_bytes());
        }
    }
    hash.finalize().to_hex()[..16].to_owned()
}

/// First and second moments of the surface about the middle of its bounds, as
/// shares of its size.
fn spread(solid: &crate::kernel::Solid) -> Option<[f64; 9]> {
    let b = Bounds::of(solid.points.iter().copied())?;
    let (middle, wide) = ((b.min + b.max) * 0.5, b.size().max_element());
    let mut sums = [0.; 9];
    let mut total = 0.;
    for t in &solid.triangles {
        let [p, q, r] = t.map(|i| (solid.points[i as usize] - middle) / wide);
        let area = (q - p).cross(r - p).length() * 0.5;
        let m = (p + q + r) / 3.;
        total += area;
        for (sum, x) in sums.iter_mut().zip([m.x, m.y, m.z, m.x * m.x, m.y * m.y, m.z * m.z, m.x * m.y, m.y * m.z, m.z * m.x]) {
            *sum += x * area;
        }
    }
    (total > 0. && wide > 0.).then(|| sums.map(|x| (x / total * 1e9).round() / 1e9 + 0.))
}

impl Part {
    /// Equal but for rounding. A part that only moved is not reshaped.
    pub fn same_shape(&self, o: &Self) -> bool {
        let near = |a: f64, b: f64| (a - b).abs() <= 1e-7 * a.abs().max(b.abs());
        self.shape == o.shape
            || self.triangles == o.triangles
                && near(self.volume, o.volume)
                && near(self.area, o.area)
                && (0..3).all(|i| (self.size()[i] - o.size()[i]).abs() < 3e-6)
                && match (&self.spread, &o.spread) {
                    (Some(a), Some(b)) => a.iter().zip(b).all(|(a, b)| (a - b).abs() < 3e-7),
                    _ => true,
                }
    }
    pub fn size(&self) -> [f64; 3] {
        std::array::from_fn(|i| self.max[i] - self.min[i])
    }
    pub fn center(&self) -> [f64; 3] {
        std::array::from_fn(|i| (self.max[i] + self.min[i]) * 0.5)
    }
}

impl Kept {
    /// Where it came from, in a table.
    pub fn from(&self) -> String {
        if self.gone { format!("deleted in {}", self.revision) } else { self.revision.clone() }
    }
}
impl Record {
    /// The record in an asset's settings. Asset files are project files, which
    /// people edit and merge by hand, so nothing in one is taken on trust.
    pub fn read(id: &str, value: &Value) -> Result<Self> {
        let made = serde_json::from_value::<Self>(value.clone()).map_err(|e| e.to_string()).and_then(|r| r.check().map(|()| r));
        made.or_else(|why| {
            fault(
                "bad_record",
                &format!("The stored recipe of {id} cannot be read: {why}."),
                json!({"fix":format!("Restore assets/{id}.asset.json from an earlier revision, or build {id} again under another id from its source.")}),
            )
        })
    }
    /// Digests of the pictures of the recipe and of the parts it kept.
    pub fn pictures(&self) -> impl Iterator<Item = &String> {
        self.images.values().chain(self.kept.values().flat_map(|k| k.images.values()))
    }
    fn check(&self) -> std::result::Result<(), String> {
        if self.version > VERSION {
            return Err(format!("it has version {}, and this engine reads up to {VERSION}", self.version));
        }
        for (name, digest) in self.images.iter().chain(self.kept.values().flat_map(|k| &k.images)) {
            if digest.len() != 64 || !digest.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
                return Err(format!("the picture {name} has no valid digest"));
            }
        }
        for (name, k) in &self.kept {
            graft::whole(&k.piece).map_err(|e| format!("in the kept `{name}`, {}", e.message))?;
            if !name.contains(':') && !k.gone && !matches!(k.piece.parts.as_slice(), [p] if p.name == *name) {
                return Err(format!("the kept `{name}` is not that one part"));
            }
        }
        Ok(())
    }
    pub fn describe(model: &Model) -> Result<Self> {
        let facts = glb::outline(model);
        let world = model.world(&BTreeMap::new());
        let label = |i: u32| model.materials.get(i as usize).map_or_else(|| format!("#{i}"), |m| m.name.clone());
        let mut parts: Vec<Part> = model
            .parts
            .iter()
            .zip(&world)
            .zip(facts["parts"].as_array().into_iter().flatten())
            .map(|((p, at), facts)| -> Result<Part> {
                let b = Bounds::of(p.solid.points.iter().map(|&x| at.transform_point3(x)))
                    .unwrap_or(Bounds { min: at.translation, max: at.translation });
                let mut used: Vec<u32> = vec![];
                for (i, s) in p.solid.surfaces.iter().enumerate() {
                    if let Some(m) = s.material.or(p.material)
                        && !used.contains(&m)
                        && p.solid.owner.contains(&(i as u32))
                    {
                        used.push(m);
                    }
                }
                Ok(Part {
                    name: p.name.clone(),
                    parent: p.parent.map(|i| model.parts[i].name.clone()),
                    digest: p.digest.clone(),
                    shape: shape(&p.solid),
                    origin: tidy3(at.translation),
                    min: tidy3(b.min),
                    max: tidy3(b.max),
                    volume: p.solid.volume(),
                    area: p.solid.area(),
                    triangles: p.solid.triangles.len(),
                    materials: used.into_iter().map(label).collect(),
                    joint: facts.get("joint").map(|j| serde_json::from_value(j.clone())).transpose()?,
                    reach: p.reach.as_ref().map(|r| Reaching {
                        from: tidy3(r.from),
                        to: model.parts[r.to].name.clone(),
                        at: tidy3(r.at),
                        pieces: r.run.map(|r| [r.count, r.piece]),
                    }),
                    sockets: facts.get("sockets").map(|s| serde_json::from_value(s.clone())).transpose()?.unwrap_or_default(),
                    colliders: p.colliders.iter().map(|c| c.kind).collect(),
                    fits: None,
                    touches: p.touches.clone(),
                    mass: p.mass,
                    decals: (!p.decals.is_empty())
                        .then(|| {
                            let looks: Vec<_> = p
                                .decals
                                .iter()
                                .map(|d| (tidy3(d.frame.point), tidy3(d.frame.u), Decal { anchor: Anchor::default(), ..d.look.clone() }))
                                .collect();
                            world::fingerprint(&looks)[..8].to_owned()
                        }),
                    coats: p.pelts.iter().map(|c| c.words()).collect(),
                    spread: None,
                    mark: None,
                    density: None,
                })
            })
            .collect::<Result<_>>()?;
        let b = model.bounds().unwrap_or(Bounds { min: glam::DVec3::ZERO, max: glam::DVec3::ZERO });
        let clips: Vec<String> = model.clips.iter().map(|c| c.name.clone()).collect();
        let digest = world::fingerprint(&(&parts, &model.materials, &clips))[..16].to_owned();
        // Added after the digest, which stays what it was for models that
        // were stored without it.
        for (i, (row, p)) in parts.iter_mut().zip(&model.parts).enumerate() {
            row.spread = spread(&p.solid);
            row.density = Some(tidy(super::place::density(model, i)));
        }
        Ok(Self {
            version: VERSION,
            digest,
            size: tidy3(b.size()),
            min: tidy3(b.min),
            triangles: model.triangles(),
            materials: model
                .materials
                .iter()
                .map(|m| {
                    let look = world::fingerprint(&(&m.preset, &m.settings));
                    // Records from before there was shading keep their digest.
                    let plain = m.shading.is_none() && m.anisotropy.is_none();
                    let look = if plain { look } else { world::fingerprint(&(&look, &m.shading, &m.anisotropy)) };
                    let look = m.shared.as_ref().map_or(look.clone(), |id| world::fingerprint(&(&look, id)));
                    (m.name.clone(), look[..8].to_owned())
                })
                .collect(),
            shared: crate::kernel::finish::shared::worn(model),
            clips,
            parts,
            ..Self::default()
        })
    }
    /// Keep the shapes from `glb::metadata`, unless there are too many. They
    /// follow from the parts, so they are not part of the digest.
    pub fn attach(&mut self, facts: &Value) -> Result<()> {
        let list: Vec<&Value> = facts["parts"].as_array().into_iter().flatten().map(|p| &p["colliders"]).collect();
        if list.iter().map(|v| v.to_string().len()).sum::<usize>() > MAX_FITS {
            return Ok(());
        }
        for (p, v) in self.parts.iter_mut().zip(list) {
            p.fits = Some(Vec::deserialize(v)?);
        }
        Ok(())
    }
    /// Remember what the colliders were fitted to, so that the next build can
    /// use them again, and the texture size, so that it can tell of a change.
    pub fn remember(&mut self, model: &Model, marks: Vec<String>, asked: bool) {
        self.texture = model.finish.as_ref().filter(|_| !asked).map(|f| f.wanted);
        for (p, mark) in self.parts.iter_mut().zip(marks) {
            p.mark = p.fits.is_some().then_some(mark);
        }
    }
    /// Stored colliders by what they were fitted to.
    pub fn fitted(&self) -> Vec<(String, Value)> {
        let row = |p: &Part| Some((p.mark.clone()?, serde_json::to_value(p.fits.as_ref()?).ok()?));
        self.parts.iter().filter_map(row).collect()
    }
    /// Whether a model placed in a scene would get the same bodies and joints.
    /// Colours, decals and textures do not matter to those. What its parts
    /// weigh does, and which materials they have, since each is a piece.
    pub fn same_bodies(&self, o: &Self) -> bool {
        self.parts.len() == o.parts.len()
            && self.parts.iter().zip(&o.parts).all(|(a, b)| {
                (&a.name, &a.parent, &a.joint, &a.colliders, &a.materials, a.density, a.mass) == (&b.name, &b.parent, &b.joint, &b.colliders, &b.materials, b.density, b.mass)
                    && a.origin == b.origin
                    && a.touches == b.touches
                    && a.reach == b.reach
                    && a.same_shape(b)
                    && a.fits == b.fits
            })
    }
    pub fn find(&self, name: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.name == name)
    }
}
