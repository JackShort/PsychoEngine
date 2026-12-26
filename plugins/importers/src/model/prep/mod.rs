//! Project-local derived assets. Read from a verified immutable asset record,
//! create a new model under a different ID and retain all source attribution.
use super::*;
use engine::{
    assets,
    error::{fault, id, page},
    pose_binding,
};
use art::material;
use std::path::Path as DiskPath;
use world::{Asset, Project, Visual};

pub mod guide;
pub mod refinement;
pub mod mesh;
pub mod character;
mod drape;
mod inspect;
mod search;
mod live;
mod replace;
pub use inspect::inspect;
pub use live::dispatch;
pub use live::compare as compare_live;
pub use replace::{compatibility, replace};
pub(crate) use replace::validate_preserved;

fn load(root: &DiskPath, asset: &Asset) -> Result<Package> {
    ensure!(
        matches!(asset.format.as_str(), "model" | "glb" | "gltf"),
        "select a model, GLB or glTF asset"
    );
    decode(asset, &assets::bytes(root, asset)?)
}

fn decode(asset: &Asset, bytes: &[u8]) -> Result<Package> {
    let package = Package::for_asset(asset, bytes)?;
    for p in &package.imported.model.pieces {
        for slot in p.materials().flat_map(Finish::layers) {
            ensure!(
                (slot as usize) < package.maps.len(),
                "missing model material"
            );
        }
    }
    Ok(package)
}

/// For every cooked piece, the names of its node and that node's ancestors,
/// nearest first. `Visual.sectionMask` numbers pieces in this order.
pub fn piece_nodes(asset: &Asset, bytes: &[u8]) -> Result<Vec<Vec<String>>> {
    let package = Package::for_asset(asset, bytes)?;
    let model = &package.imported.model;
    Ok(model
        .pieces
        .iter()
        .map(|p| {
            let mut out = vec![];
            let mut at = p.node;
            while let Some(n) = at.and_then(|i| model.rig.nodes.get(i)) {
                out.push(n.name.clone());
                at = n.parent;
                if out.len() > model.rig.nodes.len() {
                    break;
                }
            }
            out
        })
        .collect())
}

/// The mesh and rig as a game loads them.
pub fn imported(asset: &Asset, bytes: &[u8]) -> Result<art::visual::Imported> {
    Ok(Package::for_asset(asset, bytes)?.imported)
}

/// What the textures of a model show, small, for pictures without a player.
pub struct Swatches(pixels::Maps);
impl Swatches {
    /// None for a model without textures.
    pub fn read(asset: &Asset, bytes: &[u8]) -> Result<Option<Self>> {
        let package = decode(asset, bytes)?;
        if package.maps.is_empty() {
            return Ok(None);
        }
        // Some textures come in one small size only.
        let maps = pixels::Maps::read(&package.maps, material::EDGES[1]).or_else(|_| pixels::Maps::read(&package.maps, material::EDGES[0]))?;
        Ok(Some(Self(maps)))
    }
    /// Colour as sRGB with opacity, then the normal's x and y, roughness and
    /// metallic, all 0 to 255.
    pub fn at(&self, slot: u32, uv: [f32; 2]) -> ([u8; 4], [u8; 4]) {
        self.0.sample(Some(slot), Vec2::from_array(uv))
    }
}

/// The textures of a model in every size, for a baker that reads them.
pub struct Textures(Vec<Vec<material::Tile>>);
impl Textures {
    /// None for a model without textures.
    pub fn read(asset: &Asset, bytes: &[u8]) -> Result<Option<Self>> {
        let package = decode(asset, bytes)?;
        let all = package.maps.iter().map(|raw| pixels::every(raw)).collect::<Result<Vec<_>>>()?;
        Ok((!all.is_empty()).then_some(Self(all)))
    }
    /// How many texels each texture has along a side, without unpacking any.
    pub fn edges(asset: &Asset, bytes: &[u8]) -> Result<Vec<u32>> {
        let edge = |raw: &Vec<u8>| Ok(material::parse(raw).map_err(anyhow::Error::msg)?.iter().map(|t| t.edge).max().unwrap_or(0));
        decode(asset, bytes)?.maps.iter().map(edge).collect()
    }
    /// All of a texture at its full size, with its edge in texels: four bytes
    /// for the colour and opacity of each, and four for the normal's x and y,
    /// roughness and metallic. `at` says how they are stored.
    pub fn whole(&self, slot: u32) -> Option<(u32, &[u8], &[u8])> {
        self.0.get(slot as usize).and_then(|t| t.first()).map(|t| (t.edge, t.color.as_slice(), t.response.as_slice()))
    }
    /// Colour as stored with opacity, then the normal's x and y, roughness and
    /// metallic, all 0 to 1. `width` is how much of the texture is seen at
    /// once, 1 for all of it.
    pub fn at(&self, slot: u32, uv: [f32; 2], width: f32) -> ([f32; 4], [f32; 4]) {
        let Some(sizes) = self.0.get(slot as usize) else { return ([1.; 4], [128. / 255., 128. / 255., 1., 1.]) };
        let last = sizes.len() - 1;
        let level = (width * sizes[0].edge as f32).max(1.).log2().min(last as f32);
        let (k, t) = (level as usize, level.fract());
        let a = pixels::filtered(&sizes[k], Vec2::from_array(uv));
        if t < 0.02 || k == last {
            return a;
        }
        let b = pixels::filtered(&sizes[k + 1], Vec2::from_array(uv));
        let mix = |a: [f32; 4], b: [f32; 4]| std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t);
        (mix(a.0, b.0), mix(a.1, b.1))
    }
}

fn correction(m: &Model) -> Mat4 {
    m.correction
        .as_ref()
        .map_or(Mat4::IDENTITY, Mat4::from_cols_array)
}

/// Access an existing variant directly, without reconstructing a bind pose
/// or changing vertex order. Detail indices belong to a separate page.
fn geometry(asset: &Imported, fine: bool, index: usize) -> (&Stream, &[u32]) {
    let part = &asset.model.pieces[index];
    let (stream, start, len) = match (&asset.model.detail, fine) {
        (Some(detail), true) => {
            let [start, len] = detail.ranges[index];
            (&asset.detail, start, len)
        }
        _ => (&asset.stream, part.first, part.count),
    };
    (stream, &stream.indices[start as usize..][..len as usize])
}

fn model_point(m: Mat4, part: &Piece, pose: &Pose, vertex: &ModelVertex, p: Vec3) -> Vec3 {
    let point = if let Some(skin) = part.skin {
        vertex
            .joints
            .iter()
            .zip(vertex.weights)
            .filter(|(_, w)| *w > 0)
            .map(|(&j, w)| {
                pose.joints[pose.starts[skin] + j as usize].transform_point3(p) * (w as f32 / 255.)
            })
            .sum()
    } else {
        part.node.map_or(p, |i| pose.world[i].transform_point3(p))
    };
    m.transform_point3(point)
}

fn bounds(asset: &Imported, pose: &Pose, fine: bool) -> (Vec3, Vec3) {
    let m = correction(&asset.model);
    let mut lo = Vec3::splat(f32::MAX);
    let mut hi = -lo;
    for (i, p) in asset.model.pieces.iter().enumerate() {
        let (g, indices) = geometry(asset, fine, i);
        for &j in indices {
            let point = model_point(
                m,
                p,
                pose,
                &g.vertices[j as usize],
                p.deformed(g, fine, j, pose).0,
            );
            lo = lo.min(point);
            hi = hi.max(point);
        }
    }
    (lo, hi)
}

mod atlas;
pub(super) use atlas::{intersect, reorient};
mod measurements;
mod lod;
pub mod levels;
mod pixels;
pub(super) mod retarget;
mod rigging;
mod topology;
mod uvinfo;

/// Expand just one material section into its own index space. Keep UV
/// seams and every morph target aligned across the two prepared levels.
fn raw_piece(imported:&Imported, fine:bool, i:usize, lookup:&mut [u32]) -> RawPiece {
    let part=&imported.model.pieces[i];
    let (g, list) = geometry(imported, fine, i);
    let mut vertices = vec![];
    let mut targets = vec![Vec::new(); part.targets(fine).map_or(0, |s| s.scales.len())];
    let mut indices = Vec::with_capacity(list.len());
    for &index in list {
        let target = &mut lookup[index as usize];
        if *target == u32::MAX {
            *target = vertices.len() as u32;
            vertices.push(g.vertices[index as usize]);
            if let Some(span) = part.targets(fine) {
                for (t, to) in targets.iter_mut().enumerate() {
                    let d = span.delta(g, t, index);
                    to.push(RawDelta {
                        position: d.displacement(span.scales[t]),
                        normal: d.direction(),
                    });
                }
            }
        }
        indices.push(*target);
    }
    for &index in list {
        lookup[index as usize] = u32::MAX;
    }
    RawPiece {
        vertices,
        targets,
        indices,
        node: part.node,
        skin: part.skin,
        material: part.material.clone(),
        material_name: part.material_name.clone(),
        tress: part.tress,
    }
}

impl Source {
    fn from_package(data: Package) -> Result<Self> {
        let imported = data.imported;
        let fine = imported.model.detail.is_some();
        let mut source = Source {
            maps: data.maps,
            basis: Some(correction(&imported.model)),
            ..Default::default()
        };
        let mut lookup = vec![
            u32::MAX;
            if fine {
                imported.detail.vertices.len()
            } else {
                imported.stream.vertices.len()
            }
        ];
        for i in 0..imported.model.pieces.len() {
            source.add(raw_piece(&imported,fine,i,&mut lookup))?;
        }
        source.rig = imported.model.rig;
        source.keys = imported.stream.keys;
        for name in data.report["materials"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            source.material_names.insert(name.to_owned());
        }
        for piece in &source.pieces {
            if let Some(mref) = &piece.material.material_ref {
                let slot = piece.material_name.as_deref().unwrap_or("default");
                source.material_refs.insert(slot.to_owned(), mref.clone());
            }
        }
        if let Some(refs) = data.report["materialRefs"].as_object() {
            for (slot, val) in refs {
                if let Some(mref) = val.as_str() {
                    source.material_refs.insert(slot.clone(), mref.to_owned());
                }
            }
        }
        Ok(source)
    }

    fn inline(&mut self, p: &Project, v: &Visual, parent: Mat4, opacity: f32) -> Result<()> {
        ensure!(
            v.asset.is_none(),
            "inline geometry accepts primitives and indexed meshes. Assign a surface in settings"
        );
        let material_ref = match v.material.as_deref() {
            None => None,
            Some(mat_id)
                if p.materials.contains_key(mat_id)
                    || p.material_instances.contains_key(mat_id) =>
            {
                Some(mat_id.to_owned())
            }
            Some(_) => {
                bail!("inline geometry accepts primitives and indexed meshes. Assign a surface in settings")
            }
        };
        let local = parent
            * Mat4::from_scale_rotation_translation(
                Vec3::from_array(v.scale),
                Quat::from_array(v.rotation).normalize(),
                Vec3::from_array(v.translation),
            );
        let alpha = opacity * v.opacity;
        if v.kind != "group" && v.visible {
            let g = art::visual::primitive(v)
                .map_err(anyhow::Error::msg)?
                .stream;
            if let Some(indexed) = &mut self.inline_indices
                && v.kind == "mesh" && !v.indices.is_empty()
                && v.indices == g.indices
                && v.positions.iter().copied().eq(g.vertices.iter().map(|row| row.pos))
            {
                indexed.insert(self.pieces.len(), v.positions.len());
            }
            let rgb = art::linear(art::to_rgb(&v.color));
            let material = Finish {
                color: rgb.extend(alpha).to_array(),
                roughness: v.roughness,
                metallic: v.metallic,
                shading: v.shading,
                glow: (rgb * v.emission).to_array(),
                repeat: v.repeat,
                blend: alpha < 1.,
                wetness: v.wetness.unwrap_or(1.),
                material_ref: material_ref.clone(),
                ..Default::default()
            };
            if let Some(ref mref) = material_ref {
                self.material_names.insert(mref.clone());
                self.material_refs.insert(mref.clone(), mref.clone());
            }
            let mut part = RawPiece {
                vertices: g.vertices,
                indices: g.indices,
                material,
                material_name: material_ref,
                ..Default::default()
            };
            part.bake(local * Mat4::from_scale(Vec3::from_array(v.size)))?;
            self.add(part)?;
        }
        if v.visible {
            for child in &v.parts {
                self.inline(p, child, local, alpha)?;
            }
        }
        Ok(())
    }
    fn recount(&mut self) -> Result<()> {
        self.morph_samples = self.pieces.iter().map(RawPiece::target_count).sum();
        self.check_morph_budget(0, 0)?;
        for p in &self.pieces {
            p.check_morphs()?;
        }
        self.vertices = self.pieces.iter().map(|p| p.vertices.len()).sum();
        self.triangles = self.pieces.iter().map(|p| p.indices.len() / 3).sum();
        ensure!(
            self.vertices <= MAX_VERTICES && self.triangles <= MAX_TRIANGLES && self.triangles > 0,
            "derived geometry exceeds model capacity or has no triangles"
        );
        Ok(())
    }
    fn use_surface(&mut self, root: &DiskPath, surface: &Asset) -> Result<()> {
        let (data, flags) = replace::surface_bytes(root, surface, 0, None, true)?;
        let alpha = flags & material::ALPHA != 0;
        let index = self.texture(data)?;
        let maps = pixels::Maps::read(&self.maps, 64)?;
        let average = maps.average(index);
        for p in &mut self.pieces {
            p.material.texture = Some(index);
            p.material.roughness = 1.;
            p.material.metallic = 1.;
            p.material.average = average;
            p.material.cutoff = if alpha { 0.5 } else { 0. };
        }
        self.discard_unused_maps()
    }
    fn discard_unused_maps(&mut self) -> Result<()> {
        let used = self
            .pieces
            .iter()
            .flat_map(|p| [p.material.texture, p.material.emissive_map, p.material.relief_map, p.material.layer_map, p.material.stretched_map, p.material.compressed_map])
            .flatten()
            .collect::<BTreeSet<_>>();
        let mut mapping = BTreeMap::new();
        let mut maps = vec![];
        for (i, map) in std::mem::take(&mut self.maps).into_iter().enumerate() {
            if used.contains(&(i as u32)) {
                mapping.insert(i as u32, maps.len() as u32);
                maps.push(map);
            }
        }
        for p in &mut self.pieces {
            for index in [&mut p.material.texture, &mut p.material.emissive_map, &mut p.material.relief_map, &mut p.material.layer_map, &mut p.material.stretched_map, &mut p.material.compressed_map]
                .into_iter()
                .flatten()
            {
                *index = *mapping.get(index).context("unknown source material")?;
            }
        }
        self.maps = maps;
        Ok(())
    }
}

/// The derivative inherits every input's grant. Individual origins survive
/// model-to-model retargeting, texture baking and later removal of an input.
#[derive(Default)]
struct Inputs {
    ids: BTreeSet<String>,
    inline: Option<(String, String, bool, String)>,
}
impl Inputs {
    fn read<'a>(&mut self, p: &'a Project, key: &str) -> Result<&'a Asset> {
        let data = p
            .assets
            .get(id(key)?)
            .with_context(|| format!("unknown asset {key}"))?;
        self.ids.insert(key.to_string());
        Ok(data)
    }
    // A cooker can derive new topology from immutable mesh pages. Resolve
    // the pins at the same revision and verify every source before baking.
    fn include_pins(&mut self, root: &DiskPath, p: &Project, pins: &Value) -> Result<()> {
        let rows = pins.as_array().context("derivedFrom must be an array of asset pins")?;
        ensure!((1..=64).contains(&rows.len()), "derivedFrom requires 1–64 source assets");
        for (i, row) in rows.iter().enumerate() {
            ensure!(row.as_object().is_some_and(|fields| fields.len()==2 && fields.contains_key("id") && fields.contains_key("digest")),
                "derivedFrom[{i}] expects exactly id and digest");
            let key = row.text("id")?;
            let digest = row.text("digest")?;
            ensure!(!self.ids.contains(key), "duplicate derivedFrom asset {key}");
            let record = self.read(p, key)?;
            ensure!(record.digest == digest, "derivedFrom[{i}] source digest mismatch for {key}");
            assets::bytes(root, record).with_context(||format!("derivedFrom[{i}] could not verify {key}"))?;
        }
        Ok(())
    }
    fn record(&self, p: &Project, settings: &mut Value) -> Result<(String, String, bool)> {
        let mut sources = vec![];
        let mut origins = BTreeMap::new();
        // The same geometry can have several attribution records. Keep the
        // digest as the primary sort key, and deduplicate only exact credits.
        let mut local = BTreeMap::new();
        let mut credit = |digest: &str, record: Value| {
            local.insert((digest.to_owned(), world::fingerprint(&record)), record);
        };
        let mut authors = BTreeSet::new();
        let mut licenses = BTreeSet::new();
        let mut allowed = true;
        if let Some((author, license, permission, digest)) = &self.inline {
            sources.push(json!({"kind":"inline","digest":digest,"author":author,"license":license,"distribute":permission}));
            credit(digest,json!({"title":"Authored geometry","author":author,"license":license,"digest":digest}));
            authors.insert(author.clone());
            licenses.insert(license.clone());
            allowed &= *permission;
        }
        for key in &self.ids {
            let record = &p.assets[key];
            allowed &= record.distribute;
            authors.insert(record.author.clone());
            licenses.insert(record.license.clone());
            sources.push(json!({"id":key,"digest":record.digest,"author":record.author,"license":record.license,"distribute":record.distribute}));
            let meta = &record.settings;
            if let Some(v) = meta.get("provenance").filter(|v| v["provider"] == "Fab") {
                origins.insert(
                    world::fingerprint(v),
                    json!({"provenance":v,"license":record.license}),
                );
            }
            if let Some(list) = meta["localCredits"].as_array() {
                for entry in list {
                    credit(entry.text("digest")?, entry.clone());
                }
            } else if meta["provenance"]["provider"] != "Fab" {
                credit(&record.digest,json!({"title":key,"author":record.author,"license":record.license,"digest":record.digest}));
            }
            for origin in meta["origins"].as_array().into_iter().flatten() {
                origins.insert(world::fingerprint(&origin["provenance"]), origin.clone());
            }
        }
        ensure!(!sources.is_empty(), "missing model source");
        settings["inputs"] = json!(sources);
        if !local.is_empty() {
            settings["localCredits"] = json!(local.into_values().collect::<Vec<_>>());
        }
        let origins = origins.into_values().collect::<Vec<_>>();
        if let Some(first) = origins.first() {
            settings["provenance"] = first["provenance"].clone();
            settings["origins"] = json!(origins);
        }
        let author = authors.into_iter().collect::<Vec<_>>().join(", ");
        let license = licenses.into_iter().collect::<Vec<_>>().join(" + ");
        Ok((
            if author.len() <= 256 {
                author
            } else {
                "Multiple authors (see inputs)".to_string()
            },
            license,
            allowed,
        ))
    }
}

pub(crate) fn requested(settings: &Value) -> bool {
    settings.flag("measure")
        || ["rig", "animations", "retarget", "topology", "uv", "locomotion"]
            .iter()
            .any(|k| settings.get(*k).is_some())
}

pub(super) fn import(source: Source, file: &str, settings: &Value) -> Result<Package> {
    ensure!(
        settings.get("surface").is_none(),
        "select a project surface through models.prepare"
    );
    if !requested(settings) {
        return source.finish(file, settings);
    }
    ensure!(settings.is_object(), "model settings must be an object");
    process(source, file, settings, &mut Value::Null, None)
}

/// A derivative can drop unused animations without altering the original
/// asset. Repack keys so discarded clips consume no startup bandwidth.
fn select_tracks(source: &mut Source, recipe: &Value, inherited: &mut Value) -> Result<()> {
    ensure!(
        recipe.get("morphs").is_none_or(Value::is_boolean),
        "morphs must be true or false"
    );
    let drop_morphs = recipe["morphs"].as_bool() == Some(false) && !source.rig.morphs.is_empty();
    if recipe.get("clips").is_none() && !drop_morphs {
        return Ok(());
    }
    if drop_morphs {
        source.rig.morphs.clear();
        for p in &mut source.pieces {
            p.targets.clear();
        }
        source
            .warnings
            .insert("Morphs disabled by settings. Geometry uses the base shape.".into());
    }
    let selected = Source::select_clips(
        recipe,
        source.rig.clips.iter().map(|clip| clip.name.as_str()),
    )?;
    let previous = std::mem::take(&mut source.keys);
    for (mut clip, keep) in std::mem::take(&mut source.rig.clips)
        .into_iter()
        .zip(selected)
    {
        if !keep {
            continue;
        }
        if drop_morphs {
            clip.channels
                .retain(|c| !matches!(c.path, Path::Weights(_)));
            if clip.channels.is_empty() {
                continue;
            }
        }
        for c in &mut clip.channels {
            let len = c.count as usize * if c.curve == Curve::Cubic { 3 } else { 1 };
            let first = c.first as usize;
            c.first = source.keys.len() as u32;
            source.keys.extend_from_slice(&previous[first..first + len]);
        }
        source.rig.clips.push(clip);
    }
    if let Some(tracks) = inherited.as_object_mut() {
        tracks.retain(|name, _| source.rig.clip_index(name).is_some());
    }
    Ok(())
}

fn process(
    mut source: Source,
    file: &str,
    recipe: &Value,
    inherited: &mut Value,
    external: Option<(Package, &Asset)>,
) -> Result<Package> {
    let mut settings = recipe.clone();
    source.recount()?;
    source
        .rig
        .validate(&source.keys)
        .map_err(anyhow::Error::msg)?;
    let (matrix, _, _) = source.fits(&settings)?;
    if inherited.is_object()
        && recipe.as_object().unwrap().keys().any(|k| {
            matches!(
                k.as_str(),
                "rotation" | "up" | "fitWidth" | "fitHeight" | "fitDepth" | "metresPerUnit" | "offset" | "pivot" | "rootMotion"
            )
        })
    {
        let old = source.basis.unwrap_or(Mat4::IDENTITY);
        ensure!(
            old.determinant().abs() > 1e-26,
            "cannot resize a singular root transform"
        );
        let delta = matrix * old.inverse();
        let mut tracks: world::visual::Motion = serde_json::from_value(inherited.clone())?;
        for clip in tracks.values_mut() {
            if clip.locomotion.take().is_some() && recipe.get("locomotion").is_none() {
                source.warnings.insert("Pose basis changed. Supply settings.locomotion to regenerate the locomotion index.".into());
            }
            for p in &mut clip.root {
                *p = delta.transform_vector3(Vec3::from_array(*p)).to_array();
            }
        }
        *inherited = json!(tracks);
    }
    source.basis = Some(matrix);
    for field in [
        "fitWidth",
        "fitHeight",
        "fitDepth",
        "metresPerUnit",
        "up",
        "rotation",
        "pivot",
        "offset",
    ] {
        settings.as_object_mut().unwrap().remove(field);
    }
    let mut preparation =
        json!({"sourceTriangles":source.triangles,"sourceVertices":source.vertices});
    if let Some(rig) = settings.get("rig") {
        if rig.get("weightCopies").is_some() {
            ensure!(
                settings.get("topology").is_none() && settings.get("uv").is_none(),
                "rig.weightCopies requires authored mesh topology and UVs. Omit settings.topology and settings.uv"
            );
        }
        preparation["rigging"] = rigging::generate(&mut source, rig)?;
        *inherited = Value::Null;
    }
    if let Some(animations) = settings.get("animations") {
        preparation["authored"] = retarget::author(&mut source, animations)?;
    }
    if let Some(request) = settings.get("retarget") {
        let (package, asset) =
            external.context("retarget requires models.prepare with an imported source")?;
        preparation["retarget"] =
            retarget::transfer(&mut source, package, asset, request, inherited)?;
    }
    let before = measurements::Baseline::capture(&source)?;
    if let Some(request) = settings.get("topology") {
        preparation["topology"] = topology::rebuild(&mut source, request)?;
    }
    if settings.get("uv").is_some() {
        preparation["uv"] = atlas::generate(&mut source, &settings)?;
    }
    let mut package = source.finish_indexed(file, &settings, inherited)?;
    preparation["variants"] = before.measure(&package)?;
    if settings.get("uv").is_some() {
        let fine = uvinfo::Analysis::read(&package.imported, true)?.summary;
        let coarse = if package.imported.model.detail.is_some() {
            uvinfo::Analysis::read(&package.imported, false)?.summary
        } else {
            fine.clone()
        };
        preparation["uv"]["fine"] = fine;
        preparation["uv"]["coarse"] = coarse;
    }
    package.report["preparation"] = preparation;
    Ok(package)
}

fn keep_timing(package:&mut Package, metadata:&mut Value, inherited:&Value, recipe:&Value) -> Result<()> {
    separate_motion(metadata, &mut package.report);
    if let Some(tracks) = metadata.get_mut("motion").and_then(Value::as_object_mut) {
        for (name, clip) in tracks.iter_mut() {
            let origin = &inherited[name];
            if origin["seconds"] != clip["seconds"] {
                continue;
            }
            if origin["markers"].is_array() && recipe["markers"].get(name).is_none() {
                clip["markers"] = origin["markers"].clone();
            }
            if origin["root"].is_array() && !clip["root"].is_array() {
                clip["root"] = origin["root"].clone();
            }
        }
        // Inherited event and displacement tracks are intentionally outside the
        // model stream. The import summary must describe the published clocks.
        for row in package.report["clips"].as_array_mut().into_iter().flatten() {
            let name = row["name"].as_str().context("missing clip name")?;
            let timing = tracks.get(name).context("missing clip timing")?;
            row["markers"] = timing.get("markers").cloned().unwrap_or_else(|| json!([]));
            row["rootSamples"] = json!(timing["root"].as_array().map_or(0, Vec::len));
        }
    }
    Ok(())
}

pub fn prepare(root: &DiskPath, p: &mut Project, a: &Value) -> Result<Value> {
    let key = id(a.text("id")?)?;
    ensure!(
        !p.assets.contains_key(key),
        "choose a new derived asset ID. Use models.replace to update a stable reference"
    );
    let mut inputs = Inputs::default();
    if let Some(pins) = a.get("derivedFrom") {
        inputs.include_pins(root, p, pins)?;
    }
    let mut inherited = Value::Null;
    let recipe = a.get("settings").cloned().unwrap_or_else(|| json!({}));
    ensure!(recipe.is_object(), "settings must be an object");
    if recipe.get("lodAdvice").is_some() || recipe.get("coarseAllocation").is_some() {
        return lod::prepare(root, p, key, a, inputs);
    }
    let mut cloth=None;
    let mut source = match (a.opt("source"), a.get("geometry")) {
        (Some(name), None) => {
            let asset = inputs.read(p, name)?;
            inherited = asset.settings["motion"].clone();
            Source::from_package(load(root, asset)?)?
        }
        (None, Some(v)) if v["kind"]=="drape" => {
            ensure!(v.get("motion").is_none_or(Value::is_null)||recipe.get("rig").is_none(),
                "an animated drape keeps its panel node. Use a socket to attach it to a rig");
            let surface=recipe.opt("surface").map(|key|inputs.read(p,key).map(|asset|(root,asset))).transpose()?;
            let (panel,report)=drape::create(v,surface)?;
            inputs.inline=Some((a.text("author")?.into(),a.text("license")?.into(),
                a.flag("distribute"),world::fingerprint(&report["panel"])));
            cloth=Some(report);
            panel
        }
        (None, Some(v)) => {
            let vis: Visual = serde_json::from_value(v.clone())?;
            vis.validate(p).map_err(anyhow::Error::msg)?;
            inputs.inline = Some((
                a.text("author")?.into(),
                a.text("license")?.into(),
                a.flag("distribute"),
                world::fingerprint(&vis),
            ));
            let mut source = Source::default();
            if recipe["rig"].get("weightCopies").is_some() {
                source.inline_indices = Some(BTreeMap::new());
            }
            source.inline(p, &vis, Mat4::IDENTITY, 1.)?;
            source
        }
        _ => bail!(
            "provide either source asset ID or inline geometry with author, license and distribute"
        ),
    };
    if recipe.get("material").is_some() || recipe.get("materials").is_some() {
        for piece in &mut source.pieces {
            let slot = piece.material_name.as_deref().unwrap_or("default");
            if let Some(value) = maps::material_option(&recipe, slot, "material") {
                if value.is_null() {
                    piece.material.material_ref = None;
                    source.material_refs.remove(slot);
                } else {
                    let mat_id = value
                        .as_str()
                        .filter(|s| world::valid_id(s))
                        .with_context(|| {
                            format!(
                                "materials.{slot}.material must be a valid material or surface ID, or null"
                            )
                        })?;
                    piece.material.material_ref = Some(mat_id.to_owned());
                    source
                        .material_refs
                        .insert(slot.to_owned(), mat_id.to_owned());
                }
            }
        }
    }
    select_tracks(&mut source, &recipe, &mut inherited)?;
    if let Some(name) = recipe.opt("surface").filter(|_|cloth.is_none()) {
        source.use_surface(root, inputs.read(p, name)?)?;
    }
    let external = if let Some(request) = recipe.get("retarget") {
        let asset = inputs.read(p, request.text("source")?)?;
        Some((load(root, asset)?, asset))
    } else {
        None
    };
    let mut package = process(source, "derived", &recipe, &mut inherited, external)?;
    if let Some(report)=cloth{package.report["preparation"]["drape"]=report;}
    let mut metadata = json!({"recipe":recipe,"importer":2});
    keep_timing(&mut package,&mut metadata,&inherited,&recipe)?;
    publish(root,p,key,inputs,metadata,package,a.flag("dryRun"))
}

fn publish(root:&DiskPath, p:&mut Project, key:&str, inputs:Inputs, mut metadata:Value,
    package:Package,dry_run:bool) -> Result<Value> {
    metadata["report"] = package.report.clone();
    let (author, license, distribute) = inputs.record(p, &mut metadata)?;
    let bytes = package.encode()?;
    let max_bytes = p.budgets().assets.max_file_bytes;
    ensure!(
        (bytes.len() as u64) <= max_bytes,
        "derived model is over {} MiB. Reduce triangle, image or animation budgets or raise game.budgets.assets.maxFileBytes",
        max_bytes / (1024 * 1024)
    );
    let digest = world::digest(&bytes);
    let record = Asset {
        format: "model".into(),
        digest: digest.clone(),
        source: assets::source_name(&digest, "model"),
        settings: metadata,
        license,
        author,
        distribute,
        bytes: bytes.len(),
    };
    p.assets.insert(key.into(), record);
    assets::validate(p)?;
    if !dry_run {
        assets::persist(root, &digest, &bytes)?;
    }
    let asset = &p.assets[key];
    Ok(
        json!({"id":key,"digest":digest,"inputs":asset.settings["inputs"],"author":asset.author,"license":asset.license,
        "distribute":distribute,"bytes":bytes.len(),"report":package.report}),
    )
}

#[cfg(test)]
mod tests;
