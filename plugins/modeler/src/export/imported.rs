//! A stored model as a file, whatever it was made from: what the game shows,
//! with its nodes, skins, blend shapes and clips.
use crate::kernel::glb::{File, number, numbers};
use anyhow::{Context, Result};
use art::visual::{Curve, Finish, Imported, ModelVertex, MorphWeights, Path, Piece, Pose, Stream, Tress, tangent};
use glam::{Mat4, Vec3};
use pe_importers::model::pipeline::prep::Textures;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use world::shading::Family;

pub struct Written {
    pub file: Vec<u8>,
    pub notices: Vec<String>,
}

/// One level of an asset. It brings the tangents that it has, and without a
/// word on them only for surfaces with a texture.
pub fn write(id: &str, model: &Imported, textures: Option<&Textures>, level: usize, tangents: Option<bool>) -> Result<Written> {
    let rig = &model.model.rig;
    let mut out = File::default();
    out.portable = true;
    let mut paint = Paint { textures, images: vec![], list: vec![], lost: vec![] };
    let mut roots: Vec<usize> = vec![];
    for n in &rig.nodes {
        let mut node = json!({"name": n.name});
        match n.matrix {
            Some(m) => node["matrix"] = floats(&m),
            None => {
                let r = &n.rest;
                for (key, x, plain) in [("translation", &r.translation[..], &[0.; 3][..]), ("rotation", &r.rotation[..], &[0., 0., 0., 1.][..]), ("scale", &r.scale[..], &[1.; 3][..])] {
                    if x != plain {
                        node[key] = floats(x);
                    }
                }
            }
        }
        let at = out.nodes.len();
        match n.parent {
            Some(p) => child(&mut out.nodes[p], at),
            None => roots.push(at),
        }
        out.nodes.push(node);
    }

    // All that hangs on one node and moves with one skin is one mesh.
    let mut groups: Vec<((Option<usize>, Option<usize>), Vec<usize>)> = vec![];
    for (k, p) in model.model.pieces.iter().enumerate() {
        // Strands only show from near, over the cards that are here too.
        if p.tress == Some(Tress::Strands) {
            paint.lost.push("strands of hair".into());
            continue;
        }
        match groups.iter_mut().find(|g| g.0 == (p.node, p.skin)) {
            Some(g) => g.1.push(k),
            None => groups.push(((p.node, p.skin), vec![k])),
        }
    }
    let coarse = level + 1 >= crate::mesh::count(model);
    for ((node, skin), list) in groups {
        let name = node.and_then(|n| rig.nodes.get(n)).map_or_else(|| id.to_owned(), |n| n.name.clone());
        // Only the finest level and the one that is always there keep them.
        let shapes = node.and_then(|n| rig.morphs.get(&n)).filter(|_| (level == 0 || coarse) && list.iter().any(|&k| model.model.pieces[k].morph.is_some()));
        let mut prims = vec![];
        for &k in &list {
            let p = &model.model.pieces[k];
            let (stream, own, triangles) = triangles(model, level, k);
            let material = p.material_at(level);
            let mut prim = json!({"attributes": attributes(&mut out, stream, &own, p, material, textures.is_some(), tangents), "indices": out.indices(&triangles)});
            prim["material"] = json!(paint.index(&mut out, material, p.material_name.as_deref())?);
            if let Some(shapes) = shapes {
                prim["targets"] = targets(&mut out, stream, &own, p, level == 0 && !coarse, node, shapes.len());
            }
            prims.push(prim);
        }
        let mut mesh = json!({"name": name, "primitives": prims});
        if let Some(shapes) = shapes {
            mesh["weights"] = shapes.iter().map(|s| number(f64::from(s.weight))).collect();
            mesh["extras"] = json!({"targetNames": shapes.iter().map(|s| &s.name).collect::<Vec<_>>()});
        }
        out.meshes.push(mesh);
        let mesh = json!(out.meshes.len() - 1);
        match (node, skin) {
            // Clips give shapes to the node that they belong to.
            (Some(n), None) => out.nodes[n]["mesh"] = mesh,
            (Some(n), Some(s)) if shapes.is_some() && out.nodes[n]["mesh"].is_null() => {
                out.nodes[n]["mesh"] = mesh;
                out.nodes[n]["skin"] = json!(s);
            }
            _ => {
                roots.push(out.nodes.len());
                let mut leaf = json!({"name": if skin.is_some() { format!("{name}.skin") } else { name }, "mesh": mesh});
                if let Some(s) = skin {
                    leaf["skin"] = json!(s);
                }
                out.nodes.push(leaf);
            }
        }
    }
    for s in &rig.skins {
        let inverse: Vec<f32> = s.inverse.iter().flatten().copied().collect();
        let inverse = out.floats(&inverse, "MAT4", false);
        out.skins.push(json!({"joints": s.joints, "inverseBindMatrices": inverse}));
    }
    for c in &rig.clips {
        clip(&mut out, model, c, &mut paint.lost)?;
    }
    // What the settings of the import changed about the model as a whole.
    if let Some(m) = model.model.correction.filter(|m| Mat4::from_cols_array(m) != Mat4::IDENTITY) {
        out.nodes.push(json!({"name": format!("{id}.placed"), "matrix": floats(&m), "children": roots}));
        roots = vec![out.nodes.len() - 1];
    }
    let mut notices = vec![];
    paint.lost.sort_unstable();
    paint.lost.dedup();
    if !paint.lost.is_empty() {
        notices.push(format!("A GLB file cannot say everything that the game shows. Left out: {}.", paint.lost.join(", ")));
    }
    Ok(Written { file: out.finish(&roots, id, json!({}))?, notices })
}

fn child(node: &mut Value, i: usize) {
    match node["children"].as_array_mut() {
        Some(list) => list.push(json!(i)),
        None => node["children"] = json!([i]),
    }
}
fn floats(x: &[f32]) -> Value {
    x.iter().map(|x| number(f64::from(*x))).collect()
}

/// The vertices of a piece at a level by their place in its stream, and the
/// triangles between them.
fn triangles(model: &Imported, level: usize, k: usize) -> (&Stream, Vec<u32>, Vec<u32>) {
    let (stream, list) = crate::mesh::piece(model, level, k);
    let (mut new, mut own) = (HashMap::new(), vec![]);
    let local = list.iter().map(|&v| *new.entry(v).or_insert_with(|| { own.push(v); own.len() as u32 - 1 })).collect();
    (stream, own, local)
}

fn attributes(out: &mut File, stream: &Stream, own: &[u32], p: &Piece, m: &Finish, textured: bool, tangents: Option<bool>) -> Value {
    let list: Vec<&ModelVertex> = own.iter().map(|&v| &stream.vertices[v as usize]).collect();
    let normal = |v: &ModelVertex| Vec3::new(f32::from(v.normal[0]), f32::from(v.normal[1]), f32::from(v.normal[2])).normalize_or(Vec3::Y);
    let mut a = json!({
        "POSITION": out.vertices(&list.iter().flat_map(|v| v.pos).collect::<Vec<_>>(), "VEC3", true),
        "NORMAL": out.vertices(&list.iter().flat_map(|v| normal(v).to_array()).collect::<Vec<_>>(), "VEC3", false),
    });
    if list.iter().any(|v| v.uv != [0.; 2]) {
        a["TEXCOORD_0"] = json!(out.vertices(&list.iter().flat_map(|v| v.uv.map(|x| x * m.repeat)).collect::<Vec<_>>(), "VEC2", false));
        if tangents.unwrap_or(textured && m.texture.is_some()) && list.iter().any(|v| v.tangent[3] != 0) {
            let of = |v: &&ModelVertex| tangent::decode(v.tangent).map_or_else(|| normal(v).any_orthonormal_vector().extend(1.), |(t, w)| t.extend(w)).to_array();
            a["TANGENT"] = json!(out.vertices(&list.iter().flat_map(of).collect::<Vec<_>>(), "VEC4", false));
        }
    }
    if list.iter().any(|v| v.color != [255; 4]) && m.vertex_layers.is_none() {
        // The game squares what is stored, and a file holds the light itself.
        let of = |v: &&ModelVertex| {
            let [r, g, b, a] = v.color.map(f32::from);
            [r * r / 255., g * g / 255., b * b / 255., a].map(|x| (x * 257.).round() as u16)
        };
        let bytes: Vec<u8> = list.iter().flat_map(of).flat_map(u16::to_le_bytes).collect();
        a["COLOR_0"] = json!(out.shares(&bytes, list.len()));
    }
    if p.skin.is_some() {
        // A joint without weight has to be the first.
        let used = |v: &&ModelVertex| std::array::from_fn(|k| if v.weights[k] > 0 { v.joints[k] } else { 0 });
        let merged: Vec<([u16; 4], [u8; 4])> = list.iter().map(|v| once(used(v), v.weights)).collect();
        a["JOINTS_0"] = json!(out.joints(&merged.iter().map(|m| m.0).collect::<Vec<_>>()));
        a["WEIGHTS_0"] = json!(out.weights(&merged.iter().map(|m| m.1).collect::<Vec<_>>()));
    }
    a
}
/// A file may name each joint of a vertex only once.
fn once(joints: [u16; 4], weights: [u8; 4]) -> ([u16; 4], [u8; 4]) {
    let (mut j, mut w) = ([0; 4], [0; 4]);
    let mut n = 0;
    for k in (0..4).filter(|&k| weights[k] > 0) {
        match (0..n).find(|&i| j[i] == joints[k]) {
            Some(i) => w[i] += weights[k],
            None => {
                (j[n], w[n]) = (joints[k], weights[k]);
                n += 1;
            }
        }
    }
    (j, w)
}

fn targets(out: &mut File, stream: &Stream, own: &[u32], p: &Piece, fine: bool, node: Option<usize>, count: usize) -> Value {
    let rest = Pose::default();
    (0..count)
        .map(|t| {
            let mut pose = Pose::default();
            let mut weights = vec![0.; count];
            weights[t] = 1.;
            pose.morphs = MorphWeights::from([(node.unwrap_or_default(), weights)]);
            let (mut at, mut n) = (vec![], vec![]);
            for &v in own {
                let (a, b) = (p.deformed(stream, fine, v, &rest), p.deformed(stream, fine, v, &pose));
                at.extend((b.0 - a.0).to_array());
                n.extend((b.1 - a.1).to_array());
            }
            json!({"POSITION": out.vertices(&at, "VEC3", true), "NORMAL": out.vertices(&n, "VEC3", false)})
        })
        .collect()
}

fn clip(out: &mut File, model: &Imported, c: &art::visual::Clip, lost: &mut Vec<String>) -> Result<()> {
    let (mut channels, mut samplers) = (vec![], vec![]);
    let mut inputs: Vec<(Vec<f32>, usize)> = vec![];
    let mut groups: BTreeMap<usize, Vec<(u16, usize)>> = BTreeMap::new();
    let records = |i: usize| {
        let c = &c.channels[i];
        let each = if c.curve == Curve::Cubic { 3 } else { 1 };
        model.stream.keys.get(c.first as usize..c.first as usize + c.count as usize * each).map(|k| (k, each)).context("a clip without keys")
    };
    let mut put = |out: &mut File, node: usize, path: &str, curve: Curve, times: Vec<f32>, kind: &str, values: Vec<f32>| {
        let input = inputs.iter().find(|t| t.0 == times).map(|t| t.1).unwrap_or_else(|| {
            let i = out.floats(&times, "SCALAR", true);
            inputs.push((times, i));
            i
        });
        let output = out.floats(&values, kind, false);
        let way = match curve { Curve::Step => "STEP", Curve::Linear => "LINEAR", Curve::Cubic => "CUBICSPLINE" };
        channels.push(json!({"sampler": samplers.len(), "target": {"node": node, "path": path}}));
        samplers.push(json!({"input": input, "output": output, "interpolation": way}));
    };
    for (i, ch) in c.channels.iter().enumerate() {
        let (path, width) = match ch.path {
            Path::Translation => ("translation", 3),
            Path::Rotation => ("rotation", 4),
            Path::Scale => ("scale", 3),
            Path::Weights(first) => {
                groups.entry(ch.node).or_default().push((first, i));
                continue;
            }
        };
        let (keys, each) = records(i)?;
        let times = keys.iter().skip(each / 2).step_by(each).map(|k| k.time).collect();
        put(out, ch.node, path, ch.curve, times, if width == 4 { "VEC4" } else { "VEC3" }, keys.iter().flat_map(|k| k.value[..width].to_vec()).collect());
    }
    // Shapes come in fours, and a file wants all of a node's at once.
    for (node, list) in groups {
        let count = model.model.rig.morphs.get(&node).map_or(0, Vec::len);
        let (first, each) = records(list[0].1)?;
        let times: Vec<f32> = first.iter().map(|k| k.time).collect();
        let mut values = vec![0.; times.len() * count];
        let mut same = out.nodes[node]["mesh"].is_u64() && count > 0;
        for &(at, i) in &list {
            let (keys, n) = records(i)?;
            same &= n == each && c.channels[i].curve == c.channels[list[0].1].curve && keys.iter().map(|k| k.time).eq(times.iter().copied());
            for (r, k) in keys.iter().enumerate().filter(|_| same) {
                for (j, v) in k.value.iter().enumerate().filter(|(j, _)| at as usize + j < count) {
                    values[r * count + at as usize + j] = *v;
                }
            }
        }
        if !same {
            lost.push(format!("the blend shapes of the clip {}", c.name));
            continue;
        }
        let times = times.into_iter().skip(each / 2).step_by(each).collect();
        put(out, node, "weights", c.channels[list[0].1].curve, times, "SCALAR", values);
    }
    if !channels.is_empty() {
        out.animations.push(json!({"name": c.name, "channels": channels, "samplers": samplers}));
    }
    Ok(())
}

/// The images that a file has instead of the engine's packed pairs.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Color { clear: bool },
    Normal,
    /// Occlusion from another texture, roughness and metal.
    Orm(Option<u32>),
}
struct Paint<'a> {
    textures: Option<&'a Textures>,
    images: Vec<(u32, Kind, Option<usize>)>,
    list: Vec<(String, Finish)>,
    /// What a file has no words for.
    lost: Vec<String>,
}
impl Paint<'_> {
    fn index(&mut self, out: &mut File, m: &Finish, name: Option<&str>) -> Result<usize> {
        let name = name.unwrap_or("material");
        if let Some(i) = self.list.iter().position(|x| x.0 == name && x.1 == *m) {
            return Ok(i);
        }
        let clear = m.blend || m.cutoff > 0.;
        let mut pbr = json!({"baseColorFactor": floats(&m.color), "roughnessFactor": number(f64::from(m.roughness)), "metallicFactor": number(f64::from(m.metallic))});
        if !clear {
            pbr["baseColorFactor"][3] = json!(1);
        }
        // Skin keeps something else there.
        let relief = m.relief_map.filter(|_| m.shading.is_none_or(|s| s.family != Family::Skin));
        let mut value = json!({"name": name});
        if let Some(t) = m.texture {
            if let Some(i) = self.image(out, t, Kind::Color { clear })? {
                pbr["baseColorTexture"] = json!({"index": i});
            }
            if let Some(i) = self.image(out, t, Kind::Normal)? {
                value["normalTexture"] = json!({"index": i});
            }
            if let Some(i) = self.image(out, t, Kind::Orm(relief))? {
                pbr["metallicRoughnessTexture"] = json!({"index": i});
                if relief.is_some() {
                    value["occlusionTexture"] = json!({"index": i});
                }
            }
        }
        value["pbrMetallicRoughness"] = pbr;
        let most = m.glow.iter().fold(0f32, |a, b| a.max(*b));
        if most > 0. {
            let scale = most.max(1.);
            value["emissiveFactor"] = numbers(m.glow.map(|x| f64::from(x / scale)));
            if scale > 1. {
                out.extension("KHR_materials_emissive_strength");
                value["extensions"]["KHR_materials_emissive_strength"] = json!({"emissiveStrength": number(f64::from(scale))});
            }
            if let Some(i) = m.emissive_map.map(|t| self.image(out, t, Kind::Color { clear: false })).transpose()?.flatten() {
                value["emissiveTexture"] = json!({"index": i});
            }
        }
        if m.cutoff > 0. {
            value["alphaMode"] = json!("MASK");
            value["alphaCutoff"] = number(f64::from(m.cutoff));
            value["doubleSided"] = json!(true);
        } else if m.blend {
            value["alphaMode"] = json!("BLEND");
        }
        if let Some(s) = m.shading {
            match s.family {
                Family::Standard => {}
                Family::Glass => {
                    out.extension("KHR_materials_transmission");
                    value["extensions"]["KHR_materials_transmission"] = json!({"transmissionFactor": number(f64::from(s.transmission()))});
                }
                other => self.lost.push(format!("the {} shading of {name}", world::shading::FAMILIES[other as usize])),
            }
        }
        if m.material_ref.is_some() {
            self.lost.push(format!("the project's material on {name}"));
        }
        for (some, what) in [(m.layer_map.is_some(), "second layer"), (m.vertex_layers.is_some(), "painted layers"), (m.height > 0., "relief"), (m.wind.is_some(), "wind"), (m.stretched_map.is_some() || m.compressed_map.is_some(), "wrinkles")] {
            if some {
                self.lost.push(format!("the {what} of {name}"));
            }
        }
        out.materials.push(value);
        self.list.push((name.into(), m.clone()));
        Ok(self.list.len() - 1)
    }
    /// The number of a texture in the file. None if it would say nothing.
    fn image(&mut self, out: &mut File, slot: u32, kind: Kind) -> Result<Option<usize>> {
        if let Some(known) = self.images.iter().find(|i| i.0 == slot && i.1 == kind) {
            return Ok(known.2);
        }
        let Some((edge, color, response)) = self.textures.and_then(|t| t.whole(slot)) else { return Ok(None) };
        let texels = |of: &[u8], f: &dyn Fn([u8; 4]) -> [u8; 3]| -> Vec<u8> { of.as_chunks::<4>().0.iter().flat_map(|c| f(*c)).collect() };
        let (bytes, form) = match kind {
            // The importer keeps the bytes of an image as they came.
            Kind::Color { clear: true } => (color.to_vec(), image::ExtendedColorType::Rgba8),
            Kind::Color { clear: false } => (texels(color, &|c| [c[0], c[1], c[2]]), image::ExtendedColorType::Rgb8),
            Kind::Normal => {
                let up = |c: [u8; 4]| {
                    let [x, y] = [c[0], c[1]].map(|x| (f32::from(x) - 128.) / 127.);
                    let v = Vec3::new(x, y, (1. - x * x - y * y).max(0.).sqrt()).normalize_or(Vec3::Z);
                    (v * 127.5 + 127.5).to_array().map(|x| x.round() as u8)
                };
                (texels(response, &up), image::ExtendedColorType::Rgb8)
            }
            Kind::Orm(relief) => {
                let open = relief.and_then(|r| self.textures?.whole(r));
                let shade = |i: usize| open.map_or(255, |(n, c, _)| {
                    let (x, y) = (i as u32 % edge * n / edge, i as u32 / edge * n / edge);
                    let c = f32::from(c[(y * n + x) as usize * 4]) / 255.;
                    (c * c * 255.).round() as u8
                });
                (response.as_chunks::<4>().0.iter().enumerate().flat_map(|(i, c)| [shade(i), c[2], c[3]]).collect::<Vec<u8>>(), image::ExtendedColorType::Rgb8)
            }
        };
        let says = match kind {
            Kind::Normal => response.as_chunks::<4>().0.iter().any(|c| c[0].abs_diff(128) > 1 || c[1].abs_diff(128) > 1),
            _ => bytes.iter().any(|x| *x != 255),
        };
        let texture = if says {
            let mut png = vec![];
            image::ImageEncoder::write_image(image::codecs::png::PngEncoder::new(&mut png), &bytes, edge, edge, form)?;
            let image = out.image(&png);
            out.textures.push(json!({"source": image}));
            Some(out.textures.len() - 1)
        } else {
            None
        };
        self.images.push((slot, kind, texture));
        Ok(texture)
    }
}
