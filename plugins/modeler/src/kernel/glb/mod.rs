//! Write a model as one self-contained GLB that the engine's ordinary importer
//! reads. Owner: export.
//!
//! Every part is one node with its name, its parent and its pivot as the
//! translation. Parts rest unrotated. Parts with the same solid and materials
//! share a mesh, and a mesh has one primitive for each material.
//!
//! # What the engine needs beyond glTF
//!
//! Joints, sockets, colliders and digests live in the file's top-level
//! `extras.modeler`, and `metadata` returns the same object:
//!
//! ```json
//! {
//!   "version": 1,
//!   "name": "lantern",
//!   "size": [0.2, 0.41, 0.2],
//!   "triangles": 3120,
//!   "parts": [{
//!     "name": "door", "node": 3, "parent": "frame", "digest": "9f2c…",
//!     "origin": [0.05, 0.2, 0],
//!     "joint": {"kind": "hinge", "axis": [0, 1, 0], "limits": [0, 1.92], "physics": {}},
//!     "sockets": [{"name": "flame", "translation": [0, 0.1, 0], "rotation": [0, 0, 0, 1], "accepts": ["fire"]}],
//!     "colliders": [{"shape": {"type": "box", "halfExtents": [0.05, 0.1, 0.002]},
//!       "translation": [0.05, 0, 0], "rotation": [0, 0, 0, 1], "error": 0.0004}]
//!   }],
//!   "clips": [{"name": "open", "seconds": 1.5, "looping": false}]
//! }
//! ```
//!
//! Lengths are metres and angles radians. `origin` is in model space. Joint
//! axes, sockets and colliders are in the part's own space. Rotations are XYZW
//! and a socket's +Y points out of the surface. `shape` is what the engine's
//! `Body.shape` takes, before `translation` and `rotation`. `error` is the
//! furthest the shape strays from the part in metres. `parent`, `joint`,
//! `limits`, `sockets` and `name` are left out when there are none. A part
//! that asks for no collider has an empty list. One that says nothing gets the
//! simplest shape that fits.
//!
//! A material keeps its recipe's preset and settings in its own
//! `extras.modeler`, for tools that make textures later.
mod coats;
mod collider;
mod file;
mod fits;
mod levels;
mod material;
mod mesh;
mod pieces;
mod set;
#[cfg(test)]
mod level_tests;
#[cfg(test)]
mod tests;
mod validate;

pub use coats::{Fur, Worn, drawn, is_coat};
pub use collider::{Fit, Form, fit};
pub use file::{File, container, number, numbers};
pub use fits::{Fits, marks};
pub use set::write_set;
pub use validate::{Issue, Severity, validate};

use crate::kernel::{
    fault::{Fault, Result},
    doc::JointKind,
    levels::Level,
    model::{Clip, Model, Target},
    weight,
};
use crate::kernel::{coat::Reader, finish::{Coat, shared}};
use glam::{DAffine3, DMat4, DVec3};
use rayon::prelude::*;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap};

/// Layout of `extras.modeler`.
pub const VERSION: u32 = 1;

/// What later steps add to the bare shapes.
#[derive(Clone, Debug, Default)]
pub struct Dressing {
    /// The recipe's name.
    pub name: String,
    /// For a part, the UV of each corner of each triangle of its solid.
    pub uvs: BTreeMap<usize, Vec<[[f32; 2]; 3]>>,
    /// PNG files. `maps` refers to them by position.
    pub textures: Vec<Vec<u8>>,
    /// Textures of each material, by its index in the model.
    pub maps: BTreeMap<u32, Maps>,
    /// Materials that repeat images of their own on some faces.
    pub repeats: Vec<Repeat>,
    /// For a part, which of its faces do. The numbers count `repeats` from one.
    pub coats: BTreeMap<usize, Coat>,
    /// The materials of coats, and what wears them.
    pub furs: Vec<Fur>,
    pub worn: Vec<Worn>,
    /// For other programs, which read nodes and not `extras.modeler`. Sockets
    /// become empty nodes, a joint is written on its part, and a skinned mesh
    /// and its bones hang where the glTF validator wants them.
    pub portable: bool,
}
/// A material's images for wide faces, written as a material of its own.
#[derive(Clone, Copy, Debug)]
pub struct Repeat {
    pub material: u32,
    /// For faces that look up or down.
    pub level: bool,
    /// Metres that the images cover.
    pub size: [f32; 2],
    /// Linear, multiplies the colour image.
    pub color: [f32; 3],
    /// Texels along a side.
    pub edge: u32,
    pub maps: Maps,
}
/// Positions in `Dressing::textures`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Maps {
    pub color: Option<usize>,
    /// Tangent space, green up.
    pub normal: Option<usize>,
    /// Occlusion in red, roughness in green, metal in blue.
    pub orm: Option<usize>,
    pub emissive: Option<usize>,
    /// Masks of the shape, which nothing draws. See `finish::MASKS`.
    pub masks: Option<usize>,
    /// The direction of brushing in red and green, its strength in blue.
    pub brush: Option<usize>,
    /// How bright white is in the emissive texture.
    pub strength: f32,
}

impl Dressing {
    fn coated(&self, model: &Model, part: usize, place: &DAffine3, weights: mesh::Weights) -> Vec<mesh::Primitive> {
        let mine = self.worn.iter().filter(|w| w.part == part);
        mine.map(|w| w.primitive(&model.parts[part].solid, place, weights, self.repeats.len())).filter(|p| !p.indices.is_empty()).collect()
    }
    /// What the material for the faces that repeat an image is called.
    pub fn repeat_name(&self, model: &Model, k: usize) -> String {
        let r = &self.repeats[k];
        let taken = |n: &str| model.materials.iter().any(|m| m.name == n);
        let mut name = format!("{}.{}", model.materials[r.material as usize].name, if r.level { "level" } else { "wide" });
        while taken(&name) {
            name.push('_');
        }
        name
    }
}

/// The material that a name from `Dressing::repeat_name` stands for.
pub fn plain_name(name: &str) -> &str {
    let short = name.trim_end_matches('_');
    short.strip_suffix(".level").or(short.strip_suffix(".wide")).unwrap_or(name)
}

/// Write a model with the textures it has.
pub fn write(model: &Model) -> Result<Vec<u8>> {
    write_named(model, "")
}
/// The same, with the recipe's name.
pub fn write_named(model: &Model, name: &str) -> Result<Vec<u8>> {
    write_with(model, &dressing(model, name))
}
/// The textures a model has, ready for `write_described`.
pub fn dressing(model: &Model, name: &str) -> Dressing {
    dressing_for(model, name, Reader::Exact)
}
/// With coats in the colours that match the body's images for this reader.
pub fn dressing_for(model: &Model, name: &str, reader: Reader) -> Dressing {
    let bare = || Dressing { name: name.into(), ..Dressing::default() };
    let mut out = model.finish.as_ref().map_or_else(bare, |f| f.dressing(name));
    shared::lay(model, &mut out.uvs);
    coats::wear(model, &mut out, reader);
    out
}

/// Write a model with a name, UVs and textures of the caller's own.
pub fn write_with(model: &Model, dressing: &Dressing) -> Result<Vec<u8>> {
    write_described(model, dressing, None)
}

/// Write a model whose `metadata` is already known. Fitting colliders is the
/// slowest part of an export, so a caller that needs both does it once.
pub fn write_described(model: &Model, dressing: &Dressing, info: Option<Value>) -> Result<Vec<u8>> {
    write_levels(model, dressing, info, &[])
}
/// The model with cheaper versions of it, from fine to coarse, as `MSFT_lod`.
/// Programs that do not know it show the model itself. `levels` must come from
/// `Set::of` this model in this dressing.
pub fn write_levels(model: &Model, dressing: &Dressing, info: Option<Value>, levels: &[Level]) -> Result<Vec<u8>> {
    write_all(model, dressing, info, None, levels)
}
/// One level in place of the model, with the same parts, joints and clips.
pub fn write_level(model: &Model, dressing: &Dressing, info: Option<Value>, level: &Level) -> Result<Vec<u8>> {
    write_all(model, dressing, info, Some(level), &[])
}
fn write_all(model: &Model, dressing: &Dressing, info: Option<Value>, instead: Option<&Level>, lower: &[Level]) -> Result<Vec<u8>> {
    if model.triangles() == 0 {
        return Err(Fault::new("model_empty", "The model has no triangles to export.").fix("Return at least one part with a solid."));
    }
    let dressing = &*crate::kernel::eye::dress(model, dressing);
    let mut out = File::default();
    out.portable = dressing.portable;
    let mut paint = material::Paint::new(model, dressing);
    let world = model.world(&BTreeMap::new());
    let skeleton = model.skeleton.as_ref().filter(|s| !s.bones.is_empty());
    let weights = |i: usize| skeleton.and_then(|s| s.weights.get(&i));

    let hair = |m: u32| model.materials.get(m as usize).is_some_and(|m| m.family() == crate::kernel::shading::Family::Hair);
    // Prepare each distinct mesh once, in parallel, then write them in order.
    let keys: Vec<[u8; 32]> = (0..model.parts.len())
        .into_par_iter()
        .map(|i| mesh::key(model, i, dressing.uvs.get(&i).map(Vec::as_slice), weights(i).map(Vec::as_slice), dressing.coats.get(&i), dressing.worn.iter().any(|w| w.part == i)))
        .collect();
    let mut first: HashMap<[u8; 32], usize> = HashMap::new();
    // Equal parts may lose different triangles, so then none of them share.
    let keys: Vec<[u8; 32]> = if instead.is_some() { (0..keys.len()).map(|i| *blake3::hash(&i.to_le_bytes()).as_bytes()).collect() } else { keys };
    for (i, key) in keys.iter().enumerate() {
        first.entry(*key).or_insert(i);
    }
    // The pieces of a set are the parts that have a shape.
    let shaped: Vec<usize> = (0..model.parts.len()).filter(|&i| !model.parts[i].solid.is_empty()).collect();
    let repeats: Vec<Option<u32>> = dressing.repeats.iter().map(|r| Some(r.material)).chain(dressing.furs.iter().map(|_| None)).collect();
    let count = model.materials.len() as u32;
    if instead.iter().copied().chain(lower).any(|l| l.set.pieces.len() != shaped.len()) {
        return Err(Fault::new("export_mismatch", "The levels do not belong to this model."));
    }
    let built: Vec<Option<Result<Vec<mesh::Primitive>>>> = (0..model.parts.len())
        .into_par_iter()
        .map(|i| {
            let part = &model.parts[i];
            (first[&keys[i]] == i && !part.solid.is_empty()).then(|| {
                if let Some(level) = instead {
                    let k = shaped.iter().position(|&s| s == i).unwrap_or(0);
                    return Ok(mesh::primitives(&level.set.pieces[k].mesh, count, &repeats));
                }
                // A skin moves points of the whole model, not of one part.
                let place = if weights(i).is_some() { world[i] } else { DAffine3::IDENTITY };
                let mut all = mesh::build(part, &place, dressing.uvs.get(&i).map(Vec::as_slice), weights(i).map(Vec::as_slice), dressing.coats.get(&i), &hair)
                    .map_err(|e| e.part(&part.name))?;
                all.extend(dressing.coated(model, i, &place, weights(i).map(Vec::as_slice)));
                Ok(all)
            })
        })
        .collect();
    let mut meshes: Vec<Option<u32>> = vec![None; model.parts.len()];
    for (i, primitives) in built.into_iter().enumerate() {
        let Some(primitives) = primitives else { continue };
        meshes[i] = Some(mesh::emit(&mut out, &model.parts[i].name, primitives?, &mut paint)?);
    }

    let bones = model.parts.len();
    let portable = dressing.portable;
    // Nothing above a skinned mesh moves it, so it stands beside the parts. A
    // part that others hang on keeps its place and only its mesh moves out.
    let leaf = |i: usize| !model.parts.iter().any(|p| p.parent == Some(i));
    let ways = Ways::of(model);
    let loose = |i: usize| portable && weights(i).is_some() && leaf(i) && ways.0[i].is_empty();
    // A player moves a skinned mesh by its bones alone. Where a clip also moves
    // the part, or one above it, the bones hang below the part. Bound parts
    // that go different ways need a skeleton each.
    let mut worn: Vec<&Way> = vec![];
    for i in (0..model.parts.len()).filter(|&i| weights(i).is_some()) {
        if !worn.contains(&&ways.0[i]) {
            worn.push(&ways.0[i]);
        }
    }
    let still = Way::new();
    if worn.is_empty() {
        worn.push(&still);
    }
    // The one that stands still keeps the plain names.
    worn.sort_by_key(|w| !w.is_empty());
    let skin = |i: usize| worn.iter().position(|w| **w == ways.0[i]);
    let mut extra: Vec<Value> = vec![];
    let after = bones + skeleton.map_or(0, |s| s.bones.len());
    let mut roots: Vec<usize> = (0..model.parts.len()).filter(|&i| model.parts[i].parent.is_none() || loose(i)).collect();
    let mut taken: std::collections::BTreeSet<&str> = model.parts.iter().map(|p| p.name.as_str()).collect();
    taken.extend(skeleton.iter().flat_map(|s| &s.bones).map(|b| b.name.as_str()));
    for (i, part) in model.parts.iter().enumerate() {
        let mut node = json!({"name": part.name});
        if part.origin != DVec3::ZERO && !loose(i) {
            node["translation"] = numbers(part.origin.to_array());
        }
        let mesh = meshes[first[&keys[i]]];
        if portable && weights(i).is_some() && !loose(i) {
            roots.push(after + extra.len());
            extra.push(json!({"name": format!("{}.skin", part.name), "mesh": mesh, "skin": skin(i)}));
        } else {
            if let Some(m) = mesh {
                node["mesh"] = json!(m);
            }
            if weights(i).is_some() {
                node["skin"] = json!(skin(i));
            }
        }
        let mut children: Vec<usize> =
            (0..model.parts.len()).filter(|&c| model.parts[c].parent == Some(i) && !loose(c)).collect();
        if portable {
            for s in &part.sockets {
                let (_, rotation, translation) = s.frame.to_scale_rotation_translation();
                let name = if taken.insert(&s.name) { s.name.clone() } else { format!("{}.{}", part.name, s.name) };
                let mut socket = json!({"name": name, "extras": {"socket": {"accepts": s.accepts}}});
                let above = if loose(i) { world[i].translation } else { DVec3::ZERO };
                socket["translation"] = numbers((translation + above).to_array());
                socket["rotation"] = numbers(rotation.normalize().to_array());
                let at = after + extra.len();
                if loose(i) { roots.push(at) } else { children.push(at) }
                extra.push(socket);
            }
            if let Some(joint) = joint(model, part) {
                node["extras"] = json!({"joint": joint});
            }
            if mesh.is_some() {
                // Kilograms, and metres in the space of the part.
                let small = |x: f64| number((x * 1e6).round() / 1e6);
                let above = if loose(i) { world[i].translation } else { DVec3::ZERO };
                node["extras"]["mass"] = small(weight::kilograms(model, i));
                node["extras"]["centerOfMass"] = (weight::centre(&part.solid) + above).to_array().map(small).into_iter().collect();
            }
        }
        if !children.is_empty() {
            node["children"] = json!(children);
        }
        out.nodes.push(node);
    }
    // Where the nodes of each skeleton start.
    let mut starts = vec![];
    if let Some(s) = skeleton {
        let mut inverse = None;
        for (k, way) in worn.iter().enumerate() {
            let start = if k == 0 { bones } else { after + extra.len() };
            starts.push(start);
            let carrier = (!way.is_empty()).then(|| ways.0.iter().zip(0..).position(|(w, i)| w == *way && weights(i).is_some())).flatten();
            let free = |name: String| {
                let mut name = name;
                while k > 0 && model.parts.iter().map(|p| &p.name).chain(s.bones.iter().map(|b| &b.name)).any(|n| *n == name) {
                    name.push('_');
                }
                name
            };
            for (i, b) in s.bones.iter().enumerate() {
                let above = b.parent.map_or(DVec3::ZERO, |p| s.bones[p].head);
                let name = match carrier {
                    Some(c) if k > 0 => free(format!("{}.{}", model.parts[c].name, b.name)),
                    _ => b.name.clone(),
                };
                let mut node = json!({"name": name, "translation": numbers((b.head - above).to_array())});
                let children: Vec<usize> =
                    (0..s.bones.len()).filter(|&c| s.bones[c].parent == Some(i)).map(|c| c + start).collect();
                if !children.is_empty() {
                    node["children"] = json!(children);
                }
                if k == 0 { out.nodes.push(node) } else { extra.push(node) }
            }
            let tops: Vec<usize> = (0..s.bones.len()).filter(|&i| s.bones[i].parent.is_none()).map(|i| i + start).collect();
            let mut skin = Map::new();
            if let Some(c) = carrier {
                // Below the part, but around the middle of the model.
                let at = after + extra.len();
                extra.push(json!({"name": free(format!("{}.skeleton", model.parts[c].name)), "translation": numbers((-world[c].translation).to_array()), "children": tops}));
                if portable && tops.len() > 1 {
                    skin.insert("skeleton".into(), json!(at));
                }
                match out.nodes[c]["children"].as_array_mut() {
                    Some(list) => list.push(json!(at)),
                    None => out.nodes[c]["children"] = json!([at]),
                }
            } else if portable && tops.len() > 1 {
                // The joints of a skin need one node above them all.
                roots.push(after + extra.len());
                skin.insert("skeleton".into(), json!(after + extra.len()));
                extra.push(json!({"name": "skeleton", "children": tops}));
            } else {
                roots.extend(tops);
            }
            let inverse = *inverse.get_or_insert_with(|| {
                let all: Vec<f32> =
                    s.bones.iter().flat_map(|b| DMat4::from_translation(-b.head).to_cols_array()).map(|x| x as f32).collect();
                out.floats(&all, "MAT4", false)
            });
            let joints: Vec<usize> = (0..s.bones.len()).map(|i| i + start).collect();
            skin.insert("joints".into(), json!(joints));
            skin.insert("inverseBindMatrices".into(), json!(inverse));
            // A skin that nothing wears would be an unused object.
            if !portable || out.nodes.iter().chain(&extra).any(|n| !n["skin"].is_null()) {
                out.skins.push(Value::Object(skin));
            }
        }
    }
    out.nodes.extend(extra);
    for clip in &model.clips {
        animate(&mut out, model, clip, &starts);
    }
    if !lower.is_empty() {
        let own: Vec<(usize, u32)> = shaped.iter().filter_map(|&i| Some((i, meshes[first[&keys[i]]]?))).collect();
        levels::add(&mut out, &mut paint, model, &own, lower, &repeats)?;
    }
    paint.finish(&mut out)?;
    let mut info = info.unwrap_or_else(|| metadata(model));
    if !dressing.name.is_empty() {
        info["name"] = json!(dressing.name);
    }
    out.finish(&roots, &dressing.name, info)
}

/// One part's triangles as the file has them, and whether a skin moves them.
/// Materials past the model's own are the repeating images, the coats and then
/// `plain`.
pub(in crate::kernel) fn plain(model: &Model, dressing: &Dressing, i: usize, world: &DAffine3, plain: u32) -> Result<(crate::kernel::mesh::Mesh, bool)> {
    let weights = model.skeleton.as_ref().filter(|s| !s.bones.is_empty()).and_then(|s| s.weights.get(&i));
    let hair = |m: u32| model.materials.get(m as usize).is_some_and(|m| m.family() == crate::kernel::shading::Family::Hair);
    let place = if weights.is_some() { *world } else { DAffine3::IDENTITY };
    let part = &model.parts[i];
    let mut primitives = mesh::build(part, &place, dressing.uvs.get(&i).map(Vec::as_slice), weights.map(Vec::as_slice), dressing.coats.get(&i), &hair)
        .map_err(|e| e.part(&part.name))?;
    primitives.extend(dressing.coated(model, i, &place, weights.map(Vec::as_slice)));
    let mut out = mesh::gather(primitives, model.materials.len() as u32, plain);
    if !out.uvs.is_empty() {
        out.make_tangents()?;
    }
    Ok((out, weights.is_some()))
}

/// How clips move a part in the model: for each clip that does, what they add
/// up to, or the part they turn. Parts with the same way move as one.
type Way = Vec<(usize, Step)>;
#[derive(Clone, Debug, PartialEq)]
enum Step {
    /// Times and shifts, which are the same for every part.
    Shift(Vec<[f64; 4]>),
    /// Turned or scaled about the pivot of this part.
    Turn(usize),
}
struct Ways(Vec<Way>);
impl Ways {
    fn of(model: &Model) -> Self {
        let mut out: Vec<Way> = vec![];
        for (i, part) in model.parts.iter().enumerate() {
            let mut way = part.parent.map_or(vec![], |p| out[p].clone());
            for (k, clip) in model.clips.iter().enumerate() {
                for t in clip.tracks.iter().filter(|t| t.target == Target::Part(i)) {
                    let plain = t.keys.iter().all(|k| k.rotation == glam::DQuat::IDENTITY && k.scale == DVec3::ONE);
                    way.push((k, if plain {
                        // The same shift may differ by rounding between parts.
                        let round = |x: f64| (x * 1e9).round() / 1e9 + 0.;
                        let shift = |k: &crate::kernel::model::Key| (k.translation - part.origin).to_array().map(round);
                        Step::Shift(t.keys.iter().map(|k| { let [x, y, z] = shift(k); [k.time, x, y, z] }).collect())
                    } else {
                        Step::Turn(i)
                    }));
                }
            }
            out.push(way);
        }
        Self(out)
    }
}

/// Channels for everything a clip moves. A track that never leaves its rest
/// pose is left out, unless the clip would be empty without it.
fn animate(out: &mut File, model: &Model, clip: &Clip, skeletons: &[usize]) {
    let mut channels: Vec<Value> = vec![];
    let mut samplers: Vec<Value> = vec![];
    let mut times: Vec<(Vec<f32>, usize)> = vec![];
    for (k, track) in clip.tracks.iter().enumerate() {
        let (nodes, rest) = match track.target {
            Target::Part(i) => (vec![i], model.parts[i].origin),
            Target::Bone(i) => {
                let all = model.skeleton.as_ref().map_or(&[][..], |s| &s.bones);
                let Some(b) = all.get(i) else { continue };
                (skeletons.iter().map(|s| s + i).collect(), b.head - b.parent.map_or(DVec3::ZERO, |p| all[p].head))
            }
        };
        let Some(end) = track.keys.last() else { continue };
        let mut keys = track.keys.clone();
        if end.time < clip.seconds {
            keys.push(crate::kernel::model::Key { time: clip.seconds, ..*end });
        }
        let mut at: Vec<f32> = Vec::with_capacity(keys.len());
        for key in &keys {
            // A step is two keys at one moment. glTF wants times that rise.
            let t = key.time as f32;
            at.push(at.last().map_or(t, |&last| if t <= last { last.next_up() } else { t }));
        }
        let still = |f: &dyn Fn(&crate::kernel::model::Key) -> bool| keys.iter().all(f);
        let moves = !still(&|k| k.translation.distance(rest) < 1e-9);
        let turns = !still(&|k| k.rotation.angle_between(glam::DQuat::IDENTITY) < 1e-9);
        let grows = !still(&|k| k.scale.distance(DVec3::ONE) < 1e-9);
        let alone = !(moves || turns || grows) && channels.is_empty() && k + 1 == clip.tracks.len();
        let mut values: Vec<(&str, &str, Vec<f32>)> = vec![];
        if moves || alone {
            values.push(("translation", "VEC3", keys.iter().flat_map(|k| k.translation.as_vec3().to_array()).collect()));
        }
        if turns {
            let mut last = glam::DQuat::IDENTITY;
            let turned = keys.iter().flat_map(|k| {
                // The short way round between neighbouring keys.
                let q = k.rotation.normalize();
                last = if q.dot(last) < 0. { -q } else { q };
                last.as_quat().normalize().to_array()
            });
            values.push(("rotation", "VEC4", turned.collect()));
        }
        if grows {
            values.push(("scale", "VEC3", keys.iter().flat_map(|k| k.scale.as_vec3().to_array()).collect()));
        }
        if values.is_empty() {
            continue;
        }
        let input = match times.iter().find(|t| t.0 == at) {
            Some(t) => t.1,
            None => {
                let i = out.floats(&at, "SCALAR", true);
                times.push((at, i));
                i
            }
        };
        for (path, kind, values) in values {
            let output = out.floats(&values, kind, false);
            channels.extend(nodes.iter().map(|node| json!({"sampler": samplers.len(), "target": {"node": node, "path": path}})));
            samplers.push(json!({"input": input, "output": output, "interpolation": "LINEAR"}));
        }
    }
    if !channels.is_empty() {
        out.animations.push(json!({"name": clip.name, "channels": channels, "samplers": samplers}));
    }
}

/// Everything the engine needs beside the meshes. See the top of this module
/// for the layout.
pub fn metadata(model: &Model) -> Value {
    metadata_with(model, &mut Fits::default())
}
/// `metadata` that fits only the solids it has not seen lately.
pub fn metadata_with(model: &Model, fits: &mut Fits) -> Value {
    let mut out = outline(model);
    for (i, fits) in fits.of(model).into_iter().enumerate() {
        out["parts"][i]["colliders"] = fits;
    }
    out
}

fn joint(model: &Model, p: &crate::kernel::model::Part) -> Option<Value> {
    let j = p.joint.as_ref()?;
    let mut out = json!({"kind": j.kind, "axis": numbers(j.axis.to_array())});
    if let Some(l) = j.limits {
        out["limits"] = numbers(l);
    }
    if j.pitch != 0. {
        out["pitch"] = json!(j.pitch);
    }
    if let Some(f) = &j.follows {
        let lead = &model.parts[f.leader];
        out["follows"] = json!(f.way);
        out["follows"]["joint"] = json!(lead.name);
        if lead.joint.as_ref().is_some_and(|j| j.kind == JointKind::Slider) {
            out["follows"]["slides"] = json!(true);
        }
        if let Some(k) = f.keeps {
            out["follows"]["keeps"] = json!(model.parts[k].name);
        }
    }
    if !j.physics.is_empty() {
        out["physics"] = json!(j.physics);
    }
    Some(out)
}
/// `metadata` without the colliders, which take most of the time.
pub fn outline(model: &Model) -> Value {
    let world = model.world(&BTreeMap::new());
    let parts: Vec<Value> = model
        .parts
        .par_iter()
        .enumerate()
        .map(|(i, p)| {
            let mut out = Map::new();
            out.insert("name".into(), json!(p.name));
            out.insert("node".into(), json!(i));
            if let Some(k) = p.parent {
                out.insert("parent".into(), json!(model.parts[k].name));
            }
            out.insert("digest".into(), json!(p.digest));
            out.insert("origin".into(), numbers(world[i].translation.to_array()));
            if let Some(joint) = joint(model, p) {
                out.insert("joint".into(), joint);
            }
            if !p.sockets.is_empty() {
                let socket = |s: &crate::kernel::model::Socket| {
                    let (_, rotation, translation) = s.frame.to_scale_rotation_translation();
                    json!({"name": s.name, "translation": numbers(translation.to_array()),
                        "rotation": numbers(rotation.normalize().to_array()), "accepts": s.accepts})
                };
                out.insert("sockets".into(), p.sockets.iter().map(socket).collect());
            }
            Value::Object(out)
        })
        .collect();
    let mut out = json!({
        "version": VERSION,
        "size": numbers(model.bounds().map_or([0.; 3], |b| b.size().to_array())),
        "triangles": model.triangles(),
        "parts": parts,
    });
    if !model.clips.is_empty() {
        let clip = |c: &Clip| json!({"name": c.name, "seconds": number(c.seconds), "looping": c.looping});
        out["clips"] = model.clips.iter().map(clip).collect();
    }
    out
}
