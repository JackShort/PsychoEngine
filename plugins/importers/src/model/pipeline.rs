//! Common geometry, animation and material processing for local and Fab sources.
//! Readers receive only a bounded in-memory archive, never a path or URL loader.
use engine::{error::Args, surfaces};
use anyhow::{Context, Result, bail, ensure};
use art::{Mat4, Quat, Vec2, Vec3, visual::*};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path as FilePath;

#[path = "maps.rs"]
mod maps;
#[path = "usage.rs"]
mod usage;
#[path = "strands.rs"]
mod strands;
/// The version of the settings a file may carry for its materials.
pub(super) const CARRIED: u64 = 1;
#[path = "closed.rs"]
mod closed;
#[path = "coarse_uv.rs"]
mod coarse_uv;
#[path = "foliage.rs"]
mod foliage;
#[path = "optimize.rs"]
mod optimize;
#[path = "shells.rs"]
mod shells;
#[path = "morph.rs"]
mod morph;
use morph::RawDelta;
#[path = "prep/mod.rs"]
pub mod prep;
#[path = "timing.rs"]
mod timing;
#[path = "locomotion.rs"]
mod locomotion;
pub use timing::separate_motion;
#[path = "bundle.rs"]
pub(crate) mod bundle;
#[path = "layers.rs"]
mod layers;
#[path = "fbx_scene.rs"]
mod fbx_scene;
#[path = "vertex_colors.rs"]
mod vertex_colors;
#[path = "variants.rs"]
pub mod variants;
#[path = "lightmap.rs"]
mod lightmap;
#[path = "gltf_scene.rs"]
mod gltf_scene;
#[path = "metahuman/mod.rs"]
mod metahuman;
#[path = "obj_scene.rs"]
mod obj_scene;
#[path = "usd_scene.rs"]
mod usd_scene;
pub use bundle::{
    describe, for_project, from_fab, geometry_usage, import_local, import_local_with_limit, unpack,
};
pub use layers::texture_usage;
/// True for a GLB or glTF with Draco, meshopt or quantized geometry.
pub fn compressed_gltf(bytes: &[u8]) -> bool {
    gltf_scene::needs_expansion(bytes)
}
/// Refuses a GLB or glTF that would make the `gltf` crate's validating reader
/// panic. Call it before `gltf::Gltf::from_slice` on bytes from outside.
pub fn check_gltf(bytes: &[u8]) -> Result<()> {
    gltf_scene::check_document(bytes)
}
#[cfg(feature = "test-hooks")]
pub fn convert_for_test(file: &str, bytes: &[u8], settings: &Value) -> Result<()> {
    let _ = convert(file, bytes, settings)?;
    Ok(())
}
#[cfg(feature = "test-hooks")]
pub fn distribute_chunk_caps_for_test(
    weights: &[usize],
    total_cap: usize,
    per_batch_cap: usize,
) -> Vec<usize> {
    optimize::distribute_chunk_caps(weights, total_cap, per_batch_cap)
}
#[cfg(feature = "test-hooks")]
pub fn allocate_coarse_budgets_for_test(chunk_tris: &[usize], total_budget: usize) -> Vec<usize> {
    optimize::allocate_coarse_budgets(chunk_tris, total_budget)
}
#[cfg(feature = "test-hooks")]
pub fn weld_and_pack_for_test(
    positions: &[[f32; 3]],
    indices: &[u32],
    chunk_split: usize,
) -> Result<(Vec<[f32; 3]>, Vec<Vec<u32>>)> {
    let mut piece = RawPiece {
        vertices: positions
            .iter()
            .map(|&p| ModelVertex::new(Vec3::from_array(p), Vec3::Y, Vec2::ZERO))
            .collect(),
        indices: indices.to_vec(),
        ..Default::default()
    };
    let _ = optimize::weld(&mut piece);
    let tri_count = piece.indices.len() / 3;
    let split = chunk_split.min(tri_count);
    let mut chunks = Vec::new();
    if split > 0 {
        chunks.push(piece.indices[..split * 3].to_vec());
    }
    if split < tri_count {
        chunks.push(piece.indices[split * 3..].to_vec());
    }
    let (packed, out_chunks) = optimize::pack_shared_chunks(&piece.vertices, chunks)?;
    Ok((packed.into_iter().map(|v| v.pos).collect(), out_chunks))
}
type Files = BTreeMap<String, Vec<u8>>;

const MAX_TRIANGLES: usize = 100_000_000;
const MAX_VERTICES: usize = 200_000_000;
const MAX_PARTS: usize = 1_048_576;
const MAX_TEXTURES: usize = art::material::MAX_LAYERS;
#[derive(Clone, Default)]
struct RawPiece {
    vertices: Vec<ModelVertex>,
    targets: Vec<Vec<RawDelta>>,
    indices: Vec<u32>,
    node: Option<usize>,
    skin: Option<usize>,
    material: Finish,
    material_name: Option<String>,
    /// Set on hair that has both cards and strands, and on those strands.
    tress: Option<art::visual::Tress>,
}
#[derive(Default)]
struct Source {
    basis: Option<Mat4>,
    // Only populated for requested weight copies on unchanged inline meshes.
    // Cooked streams and imported sections have no authored index guarantee.
    inline_indices: Option<BTreeMap<usize, usize>>,
    atlas_coarse: Vec<Option<RawPiece>>,
    pieces: Vec<RawPiece>,
    rig: Rig,
    keys: Vec<Key>,
    triangles: usize,
    vertices: usize,
    morph_samples: usize,
    images: BTreeMap<String, image::RgbaImage>,
    /// What the last material's images became. Several materials often share
    /// one set, and encoding it is the slowest part of an import.
    packed: maps::Packed,
    image_edge: u32,
    maps: Vec<Vec<u8>>,
    warnings: BTreeSet<String>,
    material_names: BTreeSet<String>,
    /// Material or surface references assigned per material slot via `settings.materials.<slot>.material`.
    material_refs: BTreeMap<String, String>,
    /// Materials asked to grow strands, by their cooked finish.
    grooms: Vec<(Finish, strands::Setting)>,
    /// Opt-in wind weight recipes, by cooked finish.
    wind_specs: Vec<(Finish, maps::WindSpec)>,
    /// Model-wide wind fallback for primitives carrying `_WIND_WEIGHT`.
    wind_fallback: Option<maps::WindSpec>,
    /// Finishes that explicitly opted out via `wind: false`.
    wind_disabled: Vec<Finish>,
    /// Piece indices whose per-vertex wind weights were authored directly
    /// (from `_WIND_WEIGHT` or a `COLOR_0` channel).
    wind_authored: BTreeSet<usize>,
    /// Materials that took settings the file carries for them.
    carried: BTreeSet<String>,
    /// What each material's relief map holds, by material name.
    relief: BTreeMap<String, Value>,
    /// What their cards are painted with, by texture layer.
    pigments: BTreeMap<u32, art::visual::groom::Pigment>,
    /// How far each named blend shape stretches or compresses skin's four
    /// wrinkle regions, from the materials' `wrinkles` settings.
    wrinkles: BTreeMap<String, [f32; 4]>,
    lightmaps: Vec<Value>,
    // FBX blend shape channels to read. None reads every channel.
    morph_keep: Option<BTreeSet<String>>,
}
struct Package {
    imported: Imported,
    maps: Vec<Vec<u8>>,
    report: Value,
}
impl Source {
    pub(super) fn wind_spec_for(&self, finish: &Finish) -> Option<maps::WindSpec> {
        self.wind_specs
            .iter()
            .find(|(m, _)| m == finish)
            .map(|(_, s)| *s)
            .or(self.wind_fallback)
    }
    pub(super) fn is_wind_disabled(&self, finish: &Finish) -> bool {
        self.wind_disabled.iter().any(|m| m == finish)
    }
    fn add(&mut self, part: RawPiece) -> Result<()> {
        if part.indices.is_empty() {
            return Ok(());
        }
        self.triangles += part.indices.len() / 3;
        self.vertices += part.vertices.len();
        part.check_morphs()?;
        self.morph_samples += part.target_count();
        self.check_morph_budget(0, 0)?;
        ensure!(
            self.triangles <= MAX_TRIANGLES
                && self.vertices <= MAX_VERTICES
                && self.pieces.len() < MAX_PARTS,
            "expanded geometry exceeds import capacity"
        );
        ensure!(
            part.indices.len() % 3 == 0
                && part
                    .indices
                    .iter()
                    .all(|&i| (i as usize) < part.vertices.len()),
            "invalid triangle list"
        );
        ensure!(
            part.vertices
                .iter()
                .all(|v| v.pos.iter().chain(&v.uv).all(|x| x.abs() <= 1.0e10)),
            "invalid geometry coordinate"
        );
        self.pieces.push(part);
        Ok(())
    }
    fn select_clips<'a>(
        settings: &Value,
        names: impl Iterator<Item = &'a str>,
    ) -> Result<Vec<bool>> {
        let names = names.map(str::trim).collect::<Vec<_>>();
        let selected = names
            .iter()
            .enumerate()
            .map(|(i, name)| choose(settings, "clips", name, i))
            .collect::<Vec<_>>();
        if let Some(value) = settings.get("clips") {
            for key in value
                .as_array()
                .map_or(std::slice::from_ref(value), Vec::as_slice)
            {
                let valid = key.as_u64().is_some_and(|i| i < names.len() as u64)
                    || key.as_str().is_some_and(|s| names.contains(&s));
                ensure!(
                    valid,
                    "unknown clip {key}. Choose by source index or name from {:?}",
                    &names[..names.len().min(24)]
                );
            }
        }
        ensure!(
            selected.iter().filter(|&&s| s).count() <= MAX_CLIPS,
            "more than {MAX_CLIPS} selected clips. Supply settings.clips with names or indices"
        );
        Ok(selected)
    }
    fn clip_name(&self, source: &str) -> String {
        let label = source.trim();
        let base = if label.is_empty() {
            format!("clip-{}", self.rig.clips.len())
        } else {
            label.to_string()
        };
        let mut name = base.clone();
        for k in 1.. {
            if self.rig.clips.iter().all(|c| c.name != name) {
                break;
            }
            name = format!("{base}-{k}");
        }
        name
    }
    fn fits(&self, settings: &Value) -> Result<(Mat4, Vec3, Vec3)> {
        let scale = settings["metresPerUnit"].as_f64().unwrap_or(1.) as f32;
        ensure!((0.000001..=10_000.).contains(&scale), "invalid unit scale");
        let up = match settings.opt("up").unwrap_or("Y") {
            "Y" => Mat4::IDENTITY,
            "Z" => Mat4::from_rotation_x(-art::FRAC_PI_2),
            "X" => Mat4::from_rotation_z(art::FRAC_PI_2),
            _ => bail!("up must be X, Y or Z"),
        };
        let triple = |name: &str| -> Result<Vec3> {
            let value = if let Some(v) = settings.get(name) {
                serde_json::from_value(v.clone())?
            } else {
                [0.; 3]
            };
            let v = Vec3::from_array(value);
            ensure!(
                v.is_finite() && v.abs().max_element() < 1.0e6,
                "invalid {name}"
            );
            Ok(v)
        };
        let m = art::trs(Vec3::ZERO, triple("rotation")?, Vec3::splat(scale))
            * up
            * self.basis.unwrap_or(Mat4::IDENTITY);
        let mut pose = Pose::default();
        self.rig.sample(&self.keys, None, 0., false, &mut pose);
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = -lo;
        for p in &self.pieces {
            let node = p.node.map_or(Mat4::IDENTITY, |i| pose.world[i]);
            let mut seen = vec![false; p.vertices.len()];
            for &index in &p.indices {
                let i = index as usize;
                if seen[i] {
                    continue;
                }
                seen[i] = true;
                let v = &p.vertices[i];
                let x = p.position(i, &pose);
                let pos = if let Some(i) = p.skin {
                    v.joints
                        .iter()
                        .zip(v.weights)
                        .filter(|(_, w)| *w > 0)
                        .map(|(&j, w)| {
                            pose.joints[pose.starts[i] + j as usize].transform_point3(x)
                                * (w as f32 / 255.)
                        })
                        .sum()
                } else {
                    node.transform_point3(x)
                };
                let point = m.transform_point3(pos);
                ensure!(point.is_finite(), "nonfinite bind transform");
                lo = lo.min(point);
                hi = hi.max(point);
            }
        }
        let mut fit = None;
        for (axis, name) in ["fitWidth", "fitHeight", "fitDepth"]
            .into_iter()
            .enumerate()
        {
            if let Some(v) = settings.get(name) {
                let target = v.as_f64().context("expected a number of metres")? as f32;
                ensure!(
                    fit.is_none() && (0.00001..=4096.).contains(&target) && (hi - lo)[axis] > 1e-10,
                    "choose one positive, non-flat fitted dimension"
                );
                fit = Some(target / (hi - lo)[axis]);
            }
        }
        let fit = fit.unwrap_or(1.);
        let center = (lo + hi) * 0.5;
        let pivot = match settings.opt("pivot").unwrap_or("source") {
            "source" => Vec3::ZERO,
            "center" => center,
            "floor" => Vec3::new(center.x, lo.y, center.z),
            _ => bail!("pivot must be source, center or floor"),
        };
        let offset = triple("offset")? - pivot * fit;
        let correction = Mat4::from_translation(offset) * Mat4::from_scale(Vec3::splat(fit)) * m;
        let lo = lo * fit + offset;
        let hi = hi * fit + offset;
        ensure!(
            lo.abs().max(hi.abs()).max_element() < 1.0e6 && correction.is_finite(),
            "model out of range. Set fitHeight, fitWidth or fitDepth"
        );
        Ok((correction, lo, hi))
    }
    fn finish(self, file: &str, settings: &Value) -> Result<Package> {
        self.finish_indexed(file, settings, &Value::Null)
    }
    fn finish_indexed(mut self, file: &str, settings: &Value, inherited: &Value) -> Result<Package> {
        ensure!(
            settings.get("lodAdvice").is_none() && settings.get("coarseAllocation").is_none(),
            "use models.prepare with a cooked source asset for lodAdvice or coarseAllocation"
        );
        ensure!(
            self.triangles > 0,
            "no triangle geometry matched the selected scene or nodes"
        );
        self.rig.validate(&self.keys).map_err(anyhow::Error::msg)?;
        // Tangents follow the final texture coordinates, so they are made
        // after any atlas and before reduction, which keeps vertices whole.
        let pieces = self.pieces.iter_mut().chain(self.atlas_coarse.iter_mut().flatten());
        for p in pieces {
            art::visual::tangent::generate(&mut p.vertices, &p.indices);
        }
        let (matrix, lo, hi) = self.fits(settings)?;
        let mut motion = self.motion(settings, matrix)?;
        let locomotion = self.index_motion(settings, matrix, lo, &mut motion, inherited)?;
        let requested = settings.int("triangles", 32_000)? as usize;
        let coarse =
            settings.int("coarseTriangles", (requested / 12).clamp(64, 2400) as u32)? as usize;
        let threshold = settings.int("threshold", 112)?;
        let lock_borders = match settings.get("lockBorders") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(v)) => *v,
            Some(_) => bail!("lockBorders must be true or false"),
        };
        #[cfg(fault = "coarse_drop_lock_borders")]
        let lock_borders = false;
        let preserve_shells = match settings.get("preserveShells") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(v)) => *v,
            Some(_) => bail!("preserveShells must be true or false"),
        };
        let max_coarse_error = match settings.get("maxCoarseError") {
            None | Some(Value::Null) => None,
            Some(v) => {
                let e = v
                    .as_f64()
                    .context("maxCoarseError must be a number in (0, 1]")? as f32;
                ensure!(
                    e.is_finite() && e > 0. && e <= 1.,
                    "maxCoarseError must be in (0, 1]"
                );
                Some(e)
            }
        };
        let keep_foliage = match settings.get("keepFoliage") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(v)) => *v,
            Some(_) => bail!("keepFoliage must be true or false"),
        };
        let spatial_chunks = match settings.get("spatialChunks") {
            None | Some(Value::Null) => true,
            Some(Value::Bool(v)) => *v,
            Some(_) => bail!("spatialChunks must be true or false"),
        };
        let levels = Between::read(settings, requested, coarse, threshold)?;
        ensure!(
            levels.is_empty() || self.atlas_coarse.is_empty() && self.rig.morphs.is_empty(),
            "levels needs a model without blend shapes and baked UVs"
        );
        let coarse_policy = SimplifyPolicy {
            lock_borders,
            max_error: max_coarse_error,
            chain: !levels.is_empty(),
            preserve_shells,
        };
        let mut coarse_achieved_error = 0.0f32;
        art::refinement::Settings::resolve(settings).map_err(anyhow::Error::msg)?;
        ensure!(
            (1..=MAX_TRIANGLES).contains(&requested)
                && (1..=MAX_TRIANGLES).contains(&coarse)
                && (1..=1_048_576).contains(&threshold),
            "triangles must be in 1..{MAX_TRIANGLES}, coarseTriangles in 1..{MAX_TRIANGLES} and threshold in 1..1048576"
        );
        // Keep each source island's triangle share during reduction. Only after
        // both LODs exist may a static scene be batched by material. This preserves
        // handles, railings and other small disconnected pieces under low budgets.
        let source_nodes = self.rig.nodes.len();
        let source_pieces = self.pieces.len();
        let merge = settings["mergeStatic"].as_bool().unwrap_or(true)
            && self.rig.clips.is_empty()
            && self.rig.morphs.is_empty()
            && self.rig.skins.is_empty();
        let clustered_explicit = art::refinement::is_explicitly_requested(settings);
        let mut pose = Pose::default();
        if merge {
            self.rig.sample(&self.keys, None, 0., false, &mut pose);
        }
        struct MergedBatch {
            lite: RawPiece,
            fine: RawPiece,
            mergeable: bool,
            combined: bool,
            coarse_budget: usize,
        }
        let mut batches = Vec::<MergedBatch>::new();
        let mut seen = BTreeMap::new();
        let atlas = !self.atlas_coarse.is_empty();
        ensure!(
            !atlas || self.atlas_coarse.len() == self.pieces.len(),
            "incomplete UV levels"
        );
        let mut prepared = self.atlas_coarse.into_iter();
        // Skin thickness is in metres. A piece still in the units of its node
        // or of its skin takes their scale at rest, then the import fit.
        let mut rest = Pose::default();
        self.rig.sample(&self.keys, None, 0., false, &mut rest);
        let grown = |m: &Mat4| m.determinant().abs().cbrt();
        let unit = |p: &RawPiece| {
            let first = p.vertices.first().map_or(0, |v| v.joints[0] as usize);
            let joint = p.skin.and_then(|s| rest.joints.get(rest.starts.get(s)? + first));
            grown(&matrix) * joint.or_else(|| rest.world.get(p.node?)).map_or(1., grown)
        };
        let mut depths = None::<skin::Summary>;
        let mut tresses = None::<strands::Summary>;
        let mut welded_vertices = 0usize;
        #[derive(Default)]
        struct WindSummary {
            pieces: usize,
            vertices: usize,
            authored: usize,
            anchored: usize,
            moving: usize,
        }
        let mut wind_summary = WindSummary::default();
        // Resolve per-vertex wind weights in the fitted Y-up frame before
        // reduction and merging so anchored roots stay at exact zero and
        // completely rigid pieces drop wind overhead.
        let wind_specs = &self.wind_specs;
        let wind_fallback = self.wind_fallback;
        let wind_authored = &self.wind_authored;
        for (piece_idx, p) in self.pieces.iter_mut().enumerate() {
            if p.material.wind.is_none() {
                continue;
            }
            let authored = wind_authored.contains(&piece_idx);
            let spec = wind_specs
                .iter()
                .find(|(m, _)| m == &p.material)
                .map(|(_, s)| *s)
                .or(wind_fallback)
                .unwrap_or_default();
            let derive_height = spec.source == maps::WindSource::Height
                || (spec.source == maps::WindSource::Auto && !authored);
            if derive_height {
                let node_world = p
                    .node
                    .and_then(|n| rest.world.get(n).copied())
                    .unwrap_or(Mat4::IDENTITY);
                let to_fitted = matrix * node_world;
                let root_y = spec.root_height.unwrap_or(lo.y);
                let tip_y = spec.tip_height.unwrap_or(hi.y);
                let span = (tip_y - root_y).max(1e-4);
                for v in &mut p.vertices {
                    let y = to_fitted.transform_point3(Vec3::from_array(v.pos)).y;
                    let t = ((y - root_y) / span).clamp(0., 1.);
                    let w = if t <= 0. { 0. } else { t.powf(spec.exponent) };
                    v.normal[3] = art::visual::wind::encode_weight(w);
                }
            }
            let moving = p.vertices.iter().filter(|v| v.normal[3] > 0).count();
            if moving == 0 {
                p.material.wind = None;
            } else {
                wind_summary.pieces += 1;
                wind_summary.vertices += p.vertices.len();
                if authored && !derive_height {
                    wind_summary.authored += p.vertices.len();
                }
                wind_summary.anchored += p.vertices.len() - moving;
                wind_summary.moving += moving;
            }
        }
        // Hair that asks for strands without a number shares one budget.
        let wanted = self
            .pieces
            .iter()
            .filter_map(|p| {
                let (_, setting) = self.grooms.iter().find(|(finish, _)| *finish == p.material)?;
                Some(strands::wanted(p, setting, unit(p)))
            })
            .sum::<f32>();
        let share = if wanted > strands::BUDGET { strands::BUDGET / wanted } else { 1. };
        for mut p in self.pieces {
            let mut coarse_uv = prepared.next().flatten();
            if merge {
                if let Some(index) = p.node.take() {
                    p.bake(pose.world[index])?;
                    if let Some(low) = &mut coarse_uv {
                        low.node = None;
                        low.bake(pose.world[index])?;
                    }
                }
            }
            // Measured on the source triangles. Reduced levels keep vertices
            // of this one, and with them the bytes.
            if let Some(part) = p.gauge(unit(&p)) {
                let all = depths.get_or_insert(skin::Summary { least: skin::THICK, ..Default::default() });
                all.vertices += part.vertices;
                all.authored += part.authored;
                all.thin += part.thin;
                all.least = all.least.min(part.least);
            }
            if let Some(low) = &mut coarse_uv {
                low.gauge(unit(low));
            }
            // Hair asked to grow strands keeps its cards and gains a piece.
            let mut grown = None;
            if let Some((_, setting)) = self.grooms.iter().find(|(finish, _)| *finish == p.material) {
                let pigment = p.material.texture.and_then(|layer| self.pigments.get(&layer));
                if let Some((hair, stub, part)) = strands::grow(&p, setting, unit(&p), share, pigment) {
                    p.tress = Some(Tress::Cards);
                    if let Some(low) = &mut coarse_uv {
                        low.tress = Some(Tress::Cards);
                    }
                    tresses.get_or_insert_with(Default::default).add(&part);
                    grown = Some((stub, hair));
                }
            }
            if merge && !atlas && p.tress.is_none() {
                welded_vertices += optimize::weld(&mut p);
            }
            let count = p.indices.len() / 3;
            let budget = |n: usize| {
                ((n as f64 * count as f64 / self.triangles as f64).round() as usize).max(1)
            };
            let piece_coarse = budget(coarse.min(requested));
            let fine = if atlas {
                p
            } else {
                reduce(&p, budget(requested), false)?
            };
            let lite = if atlas {
                coarse_uv.unwrap_or_else(|| fine.clone())
            } else {
                reduce_with(
                    &fine,
                    piece_coarse,
                    true,
                    coarse_policy,
                    &mut coarse_achieved_error,
                )?
            };
            let mergeable = merge
                && fine.tress.is_none()
                && !fine.material.blend
                && fine.material.color[3] >= 1.;
            if mergeable {
                let key = serde_json::to_vec(&(&fine.material, &fine.material_name))?;
                let slot = *seen.entry(key).or_insert(batches.len());
                if let Some(batch) = batches.get_mut(slot) {
                    batch.lite.combine(lite);
                    batch.fine.combine(fine);
                    batch.combined = true;
                    batch.coarse_budget += piece_coarse;
                    continue;
                }
            }
            batches.push(MergedBatch {
                lite,
                fine,
                mergeable,
                combined: false,
                coarse_budget: piece_coarse,
            });
            if let Some((stub, hair)) = grown {
                let stub_tris = stub.indices.len() / 3;
                batches.push(MergedBatch {
                    lite: stub,
                    fine: hair,
                    mergeable: false,
                    combined: false,
                    coarse_budget: stub_tris,
                });
            }
        }
        let foliage = if keep_foliage {
            ensure!(
                merge && !atlas && !lock_borders && max_coarse_error.is_none(),
                "keepFoliage needs a static model with mergeStatic, without baked UVs, lockBorders or maxCoarseError"
            );
            let levels = batches.iter_mut().map(|b| foliage::Level {
                fine: &b.fine,
                coarse: &mut b.lite,
                budget: b.coarse_budget,
            });
            let kept = foliage::keep(levels.collect(), |p| {
                let map = p.material.texture.map(|layer| self.maps[layer as usize].as_slice());
                foliage::Opacity::read(map, p.material.cutoff / p.material.color[3].max(1e-8))
            })?;
            if kept.is_none() {
                self.warnings.insert("keepFoliage found no material with an alpha cutoff on many separate leaf cards, so it changed nothing.".into());
            }
            kept
        } else {
            None
        };
        let mut pack = Imported::default();
        pack.model.correction = Some(matrix.to_cols_array());
        pack.model.strand_pixels = tresses.as_ref().map_or(0., |t| t.pixels);
        // Blend shapes carry their wrinkle weights, so they keep them
        // wherever a character takes its parts.
        for (shape, weights) in &self.wrinkles {
            let mut found = false;
            for target in self.rig.morphs.values_mut().flatten().filter(|t| &t.name == shape) {
                target.wrinkle = *weights;
                found = true;
            }
            ensure!(found, "wrinkles.shapes names {shape:?}, which no blend shape of this model has");
        }
        if !merge {
            pack.model.rig = self.rig;
            pack.stream.keys = self.keys;
        }
        // Plan per-batch spatial chunk budgets for large conventional static
        // pieces so frustum and shadow culling stay effective without clusters.
        let mut chunk_caps = vec![1usize; batches.len()];
        if merge && spatial_chunks && !clustered_explicit && !atlas {
            let mut eligible = Vec::new();
            let mut weights = Vec::new();
            for (i, b) in batches.iter().enumerate() {
                let tris = b.fine.indices.len() / 3;
                if b.mergeable
                    && tris >= optimize::CHUNK_MIN_TRIANGLES
                    && optimize::fitted_span(&b.fine, matrix) > optimize::CHUNK_MIN_EXTENT
                {
                    eligible.push(i);
                    weights.push(tris);
                }
            }
            if !eligible.is_empty() {
                let max_total = optimize::MAX_MODEL_CHUNKS
                    .min(MAX_PARTS.saturating_sub(batches.len()) + eligible.len());
                let caps = optimize::distribute_chunk_caps(
                    &weights,
                    max_total,
                    optimize::MAX_CHUNKS_PER_BATCH,
                );
                for (slot, cap) in eligible.into_iter().zip(caps) {
                    let b = &batches[slot];
                    let cap = if b.lite.indices.len() < b.fine.indices.len() {
                        cap.min(b.coarse_budget.max(1))
                    } else {
                        cap
                    };
                    chunk_caps[slot] = cap;
                }
            }
        }
        let mut high = Vec::new();
        let mut deferred = false;
        let mut fibres = None::<flow::Summary>;
        // A spatial cut through one connected surface is a real boundary
        // for each independent reduction. Remember it for intermediate LODs.
        let auto_lock = !levels.is_empty() && settings["lockBorders"].is_null();
        let mut locked_cuts = BTreeSet::new();
        let mut chunked_batches = 0usize;
        let mut total_chunks = 0usize;
        let mut max_chunk_span = 0.0f32;
        for (slot, mut batch) in batches.into_iter().enumerate() {
            if let Some(part) = batch.fine.comb() {
                let all = fibres.get_or_insert_with(Default::default);
                all.kept += part.kept;
                all.assigned += part.assigned;
                all.open += part.open;
                all.collapsed += part.collapsed;
                all.mirrored += part.mirrored;
            }
            if batch.mergeable && !atlas {
                welded_vertices += optimize::weld(&mut batch.fine);
            }
            let cap = chunk_caps[slot];
            let planned = if cap > 1 {
                optimize::plan_chunks(&batch.fine, matrix, cap)
            } else {
                None
            };
            if let Some(mut chunks) = planned {
                let mut ready = if foliage.is_some() {
                    foliage::split(&mut chunks, &batch.fine, &batch.lite)
                } else {
                    Vec::new()
                }
                .into_iter();
                let (packed_verts, fine_chunks) =
                    optimize::pack_shared_chunks(&batch.fine.vertices, chunks)?;
                chunked_batches += 1;
                total_chunks += fine_chunks.len();
                for ids in &fine_chunks {
                    let mut c_lo = Vec3::splat(f32::MAX);
                    let mut c_hi = Vec3::splat(-f32::MAX);
                    for &idx in ids {
                        let p = matrix.transform_point3(Vec3::from_array(
                            packed_verts[idx as usize].pos,
                        ));
                        c_lo = c_lo.min(p);
                        c_hi = c_hi.max(p);
                    }
                    if c_lo.x <= c_hi.x {
                        max_chunk_span = max_chunk_span.max((c_hi - c_lo).max_element());
                    }
                }
                let same_lod = batch.lite.indices.len() == batch.fine.indices.len();
                if same_lod {
                    let pieces = append_shared(
                        &mut pack.stream,
                        packed_verts.clone(),
                        &fine_chunks,
                        &batch.fine,
                    )?;
                    let infos = append_shared(
                        &mut pack.detail,
                        packed_verts,
                        &fine_chunks,
                        &batch.fine,
                    )?;
                    for (piece, info) in pieces.into_iter().zip(infos) {
                        high.push([info.first, info.count]);
                        pack.model.pieces.push(piece);
                    }
                } else {
                    let chunk_tris: Vec<usize> =
                        fine_chunks.iter().map(|ids| ids.len() / 3).collect();
                    let fine_tris: usize = chunk_tris.iter().sum();
                    let budgets = optimize::allocate_coarse_budgets(
                        &chunk_tris,
                        batch.coarse_budget.min(fine_tris),
                    );
                    let mut scratch = vec![u32::MAX; packed_verts.len()];
                    let mut chunk_policy = coarse_policy;
                    if auto_lock
                        && optimize::shared_relief(&packed_verts, &fine_chunks, &mut scratch)
                    {
                        let first = pack.model.pieces.len();
                        locked_cuts.extend(first..first + fine_chunks.len());
                        chunk_policy.lock_borders = true;
                    }
                    let mut coarse_pieces = Vec::with_capacity(fine_chunks.len());
                    for (chunk_ids, &chunk_budget) in fine_chunks.iter().zip(&budgets) {
                        if let Some(mut chunk_lite) = ready.next() {
                            deferred |= chunk_lite.indices.len() != chunk_ids.len();
                            optimize::weld(&mut chunk_lite);
                            optimize::reorder(&mut chunk_lite)?;
                            coarse_pieces.push(append(&mut pack.stream, chunk_lite)?);
                            continue;
                        }
                        let chunk_fine = optimize::extract_chunk_piece(
                            &packed_verts,
                            chunk_ids,
                            &batch.fine,
                            &mut scratch,
                        );
                        // These reductions replace the original coarse mesh. Each
                        // new internal border must obey the same policy as the tile.
                        let mut chunk_lite = reduce_with(
                            &chunk_fine,
                            chunk_budget,
                            true,
                            chunk_policy,
                            &mut coarse_achieved_error,
                        )?;
                        // A tighter bound on these smaller chunks can retain
                        // every triangle. Don't stream a second identical LOD.
                        deferred |= chunk_lite.indices.len() != chunk_ids.len();
                        optimize::weld(&mut chunk_lite);
                        optimize::reorder(&mut chunk_lite)?;
                        coarse_pieces.push(append(&mut pack.stream, chunk_lite)?);
                    }
                    let infos = append_shared(
                        &mut pack.detail,
                        packed_verts,
                        &fine_chunks,
                        &batch.fine,
                    )?;
                    for (mut piece, info) in coarse_pieces.into_iter().zip(infos) {
                        piece.detail_morph = info.morph;
                        for k in 0..3 {
                            piece.min[k] = piece.min[k].min(info.min[k]);
                            piece.max[k] = piece.max[k].max(info.max[k]);
                        }
                        high.push([info.first, info.count]);
                        pack.model.pieces.push(piece);
                    }
                }
                continue;
            }
            let same_lod = batch.lite.indices.len() == batch.fine.indices.len();
            if batch.mergeable
                && !atlas
                && (batch.combined || batch.fine.indices.len() / 3 >= 1_024)
            {
                optimize::reorder(&mut batch.fine)?;
                if same_lod {
                    batch.lite = batch.fine.clone();
                } else {
                    batch.lite.comb();
                    optimize::weld(&mut batch.lite);
                    optimize::reorder(&mut batch.lite)?;
                }
            }
            deferred |= !same_lod;
            let mut piece = append(&mut pack.stream, batch.lite)?;
            let info = append(&mut pack.detail, batch.fine)?;
            piece.detail_morph = info.morph;
            for k in 0..3 {
                piece.min[k] = piece.min[k].min(info.min[k]);
                piece.max[k] = piece.max[k].max(info.max[k]);
            }
            high.push([info.first, info.count]);
            pack.model.pieces.push(piece);
        }
        ensure!(
            deferred || levels.is_empty(),
            "levels has nothing to go between: this model has no more than coarseTriangles"
        );
        // They follow the finest level on its page, each reduced from that.
        let fine_vertices = pack.detail.vertices.len();
        let fine_triangles = pack.detail.indices.len() / 3;
        let mut delivered = Vec::new();
        for level in &levels {
            let counts: Vec<usize> = high.iter().map(|r: &[u32; 2]| r[1] as usize / 3).collect();
            let budgets = optimize::allocate_coarse_budgets(&counts, level.triangles);
            let mut scratch = vec![u32::MAX; fine_vertices];
            let mut error = 0f32;
            let before = pack.detail.indices.len();
            let mut ranges = Vec::with_capacity(high.len());
            for (slot, ((piece, &[first, count]), &budget)) in
                pack.model.pieces.iter_mut().zip(&high).zip(&budgets).enumerate()
            {
                let look = RawPiece {
                    vertices: Vec::new(),
                    targets: Vec::new(),
                    indices: Vec::new(),
                    node: piece.node,
                    skin: piece.skin,
                    material: piece.material.clone(),
                    material_name: piece.material_name.clone(),
                    tress: piece.tress,
                };
                let ids = pack.detail.indices[first as usize..(first + count) as usize].to_vec();
                let fine = optimize::extract_chunk_piece(&pack.detail.vertices, &ids, &look, &mut scratch);
                let mut policy = coarse_policy;
                policy.lock_borders |= locked_cuts.contains(&slot);
                let mut low = reduce_with(&fine, budget, true, policy, &mut error)?;
                optimize::weld(&mut low);
                optimize::reorder(&mut low)?;
                let info = append(&mut pack.detail, low)?;
                for k in 0..3 {
                    piece.min[k] = piece.min[k].min(info.min[k]);
                    piece.max[k] = piece.max[k].max(info.max[k]);
                }
                ranges.push([info.first, info.count]);
            }
            delivered.push(json!({"below": level.below, "triangles": (pack.detail.indices.len() - before) / 3}));
            pack.model.steps.push(art::visual::Step { below: level.below, ranges });
        }
        if deferred {
            pack.model.detail = Some(Detail {
                page: 0,
                threshold: threshold as f32,
                ranges: high,
            });
        } else {
            pack.detail = Stream::default();
            for part in &mut pack.model.pieces {
                part.detail_morph = None;
            }
        }
        // One import serves every project, so only the desktop ceiling applies
        // here. The build holds the models of a scene to the project's own.
        ensure!(
            pack.stream.deltas.len() + pack.detail.deltas.len() <= NATIVE_MAX_MORPH_DELTAS,
            "model blend shapes exceed {NATIVE_MAX_MORPH_DELTAS} deltas across LODs. Reduce triangles or disable morphs"
        );
        pack.stream.validate_for(true).map_err(anyhow::Error::msg)?;
        pack.detail.validate_for(true).map_err(anyhow::Error::msg)?;
        pack.model
            .validate_detail_for(&pack.detail, true)
            .map_err(anyhow::Error::msg)?;
        pack.model
            .validate_for(&pack.stream, true)
            .map_err(anyhow::Error::msg)?;
        if pack.stream.indices.len() / 3 > coarse + coarse / 10 {
            if lock_borders || max_coarse_error.is_some() {
                self.warnings.insert(format!(
                    "Coarse simplification stopped at {} triangles (requested {coarse}) to honor locked borders / error bound.",
                    pack.stream.indices.len() / 3
                ));
            } else {
                self.warnings.insert("Surface islands constrained coarse simplification. See coarseTriangles for the delivered count.".into());
            }
        }
        let delivered_triangles = fine_triangles.max(pack.stream.indices.len() / 3);
        let cluster_eligible = pack.model.rig.morphs.is_empty()
            && pack.model.pieces.iter().all(|p| {
                p.morph.is_none()
                    && !p.material.blend
                    && !(p.material.color[3] < 0.9999 && p.material.cutoff == 0.)
                    && !p.material.shading.is_some_and(|s| s.transmission() > 0.)
            });
        if settings.get("clustered").is_none()
            && cluster_eligible
            && delivered_triangles >= art::refinement::ADVICE_MODEL_TRIANGLES
        {
            self.warnings.insert(format!(
                "Dense non-clustered model delivers {delivered_triangles} triangles (>= {}). Set settings.clustered to true or \"auto\" (or run models.refinement mode:\"on\") if placed in dense near-camera scenes.",
                art::refinement::ADVICE_MODEL_TRIANGLES
            ));
        }
        let rig = &pack.model.rig;
        clips::Precision::read(settings).and_then(|p| p.check(rig)).map_err(anyhow::Error::msg)?;
        let clips = rig
            .clips
            .iter()
            .map(|c| {
                json!({"name":c.name,"seconds":c.length,"channels":c.channels.len(),
            "markers":motion[&c.name].markers,"rootSamples":motion[&c.name].root.len()})
            })
            .collect::<Vec<_>>();
        let mut report = json!({"file":file,"importer":2,"materials":self.material_names,"textureLayers":self.maps.len(),
            "inputTriangles":self.triangles,"triangles":delivered_triangles,"coarseTriangles":pack.stream.indices.len()/3,
            "vertices":pack.detail.vertices.len().max(pack.stream.vertices.len()),"parts":pack.model.pieces.len(),
            "inputParts":source_pieces,"nodes":source_nodes,"runtimeNodes":rig.nodes.len(),"skins":rig.skins.len(),"joints":rig.joint_count(),"clips":clips,
            "min":lo.to_array(),"max":hi.to_array(),"size":(hi-lo).to_array(),"meters":true,"warnings":self.warnings});
        if !delivered.is_empty() {
            report["levels"] = json!(delivered);
        }
        if welded_vertices > 0 {
            report["weldedVertices"] = json!(welded_vertices);
        }
        if lock_borders || max_coarse_error.is_some() || preserve_shells {
            report["coarsePolicy"] = json!({
                "lockBorders": lock_borders,
                "maxCoarseError": max_coarse_error,
                "achievedError": coarse_achieved_error,
            });
            if preserve_shells {
                report["coarsePolicy"]["preserveShells"] = json!(true);
            }
        }
        if let Some(kept) = &foliage {
            report["foliage"] = kept.clone();
        }
        if chunked_batches > 0 {
            report["spatialChunks"] = json!({
                "batches": chunked_batches,
                "chunks": total_chunks,
                "maxSpanMetres": (max_chunk_span * 100.0).round() / 100.0
            });
        }
        if !self.lightmaps.is_empty() {
            report["lightmaps"] = json!(self.lightmaps);
        }
        if let Some(f) = fibres {
            // Root to tip directions on hair vertices at the detailed level.
            report["fibreFlow"] = json!({"authored":f.kept,"fromUv":f.assigned,"perPixel":f.open,
                "collapsedTriangles":f.collapsed,"mirroredTriangles":f.mirrored});
        }
        if let Some(t) = &tresses {
            // Strands grown on hair cards, drawn over them up close.
            report["groom"] = t.report();
        }
        if !self.carried.is_empty() {
            report["carried"] = json!({"version":CARRIED,"materials":self.carried});
        }
        if !self.relief.is_empty() {
            // Occlusion, height and anisotropy held apart from the colour map.
            report["relief"] = json!({"materials":self.relief});
        }
        if !self.material_refs.is_empty() {
            report["materialRefs"] = json!(self.material_refs);
        }
        if wind_summary.pieces > 0 {
            report["wind"] = json!({
                "pieces": wind_summary.pieces,
                "vertices": wind_summary.vertices,
                "authored": wind_summary.authored,
                "anchoredVertices": wind_summary.anchored,
                "movingVertices": wind_summary.moving
            });
        }
        if let Some(d) = depths {
            // Body under skin vertices, measured at rest. Thin ones pass light.
            report["skinThickness"] = json!({"vertices":d.vertices,"authored":d.authored,"thinVertices":d.thin,
                "thinnestMm":(d.least * 1e4).round() / 10.});
        }
        if !rig.nodes.is_empty() {
            report["nodeNames"] = json!(rig.nodes.iter().map(|n| &n.name).collect::<Vec<_>>());
            if !rig.morphs.is_empty() {
                let count = pack.stream.deltas.len() + pack.detail.deltas.len();
                report["morphTargets"] = json!(rig.morph_count());
                if rig.morph_count() <= MAX_MORPH_TARGETS {
                    report["morphs"] = json!(rig.morphs);
                } else {
                    report["morphsOmitted"] = json!(true);
                }
                report["morphDeltas"] = json!(count);
                report["morphBytes"] = json!(count * size_of::<MorphDelta>());
            }
        }
        if !motion.is_empty() {
            report["motion"] = json!(motion);
        }
        maps::report_detail(&self.maps, &mut report)?;
        if let Some(summary) = locomotion {
            report["locomotion"] = summary;
        }
        Ok(Package {
            imported: pack,
            maps: self.maps,
            report,
        })
    }
}

impl RawPiece {
    fn bake(&mut self, m: Mat4) -> Result<()> {
        if m == Mat4::IDENTITY {
            return Ok(());
        }
        let det = m.determinant();
        ensure!(det.is_finite(), "invalid static node matrix");
        // Cofactors also give the normal of a surface flattened along one axis.
        let x = m.x_axis.truncate();
        let y = m.y_axis.truncate();
        let z = m.z_axis.truncate();
        let normal = glam::Mat3::from_cols(y.cross(z), z.cross(x), x.cross(y)) * det.signum();
        // Skin thickness and foliage wind bend weights are scalar values in the
        // spare byte; neither turns with the node transform.
        let scalar_spare = self
            .material
            .shading
            .as_ref()
            .is_some_and(|s| s.family == world::shading::Family::Skin)
            || self.material.wind.is_some();
        for (i, vertex) in self.vertices.iter_mut().enumerate() {
            vertex.pos = m.transform_point3(Vec3::from_array(vertex.pos)).to_array();
            let n = Vec3::from_array(
                [vertex.normal[0], vertex.normal[1], vertex.normal[2]].map(f32::from),
            );
            let before = n;
            let spare = vertex.normal[3];
            let along = if scalar_spare { None } else { flow::decode(vertex.normal).map(|d| m.transform_vector3(d)) };
            let n = (normal * n).normalize_or(Vec3::Y);
            for shape in &mut self.targets {
                let d = &mut shape[i];
                d.position = m.transform_vector3(d.position);
                d.normal = (normal * (before / 127. + d.normal)).normalize_or(n) - n;
            }
            vertex.normal = n.extend(0.).to_array().map(|x| (x * 127.).round() as i8);
            art::visual::tangent::transform(vertex, glam::Mat3::from_mat4(m));
            if scalar_spare {
                vertex.normal[3] = spare;
            } else if let Some(along) = along {
                vertex.normal[3] = flow::encode(vertex.normal, along);
            }
        }
        if det < 0. {
            for tri in self.indices.chunks_exact_mut(3) {
                tri.swap(1, 2);
            }
        }
        Ok(())
    }
    fn combine(&mut self, src: Self) {
        debug_assert!(self.targets.is_empty() && src.targets.is_empty());
        let base = self.vertices.len() as u32;
        self.vertices.extend(src.vertices);
        self.indices
            .extend(src.indices.into_iter().map(|i| base + i));
    }
}
impl RawPiece {
    /// Hair needs a root to tip direction at every vertex. An authored one
    /// stays, the rest follow the texture's V axis. Filled bytes are final,
    /// so a second call changes nothing.
    fn comb(&mut self) -> Option<flow::Summary> {
        let hair = self
            .material
            .shading
            .as_ref()
            .is_some_and(|s| s.family == world::shading::Family::Hair);
        // Grown strands hold their direction already. Their texture
        // coordinates say nothing of it.
        (hair && self.tress != Some(Tress::Strands)).then(|| flow::from_uv(&mut self.vertices, &self.indices))
    }
    /// Skin records how much body lies under each vertex, which the shader
    /// turns into light through ears and nostrils. `scale` is metres per unit.
    fn gauge(&mut self, scale: f32) -> Option<skin::Summary> {
        let family = self.material.shading.as_ref().map(|s| s.family);
        (family == Some(world::shading::Family::Skin)).then(|| skin::measure(&mut self.vertices, &self.indices, scale))
    }
}
fn append(stream: &mut Stream, mut p: RawPiece) -> Result<Piece> {
    p.comb();
    let first = stream.indices.len();
    let base = stream.vertices.len() as u32;
    let morph = p.encode_morphs(stream, base)?;
    stream.vertices.extend(p.vertices);
    stream
        .indices
        .extend(p.indices.into_iter().map(|i| base + i));
    let mut piece = Piece::measure(stream, first).map_err(anyhow::Error::msg)?;
    piece.node = p.node;
    piece.skin = p.skin;
    piece.material = p.material;
    piece.material_name = p.material_name;
    piece.tress = p.tress;
    piece.morph = morph;
    Ok(piece)
}
fn append_shared(
    stream: &mut Stream,
    vertices: Vec<ModelVertex>,
    chunks: &[Vec<u32>],
    template: &RawPiece,
) -> Result<Vec<Piece>> {
    debug_assert!(template.targets.is_empty());
    let base = stream.vertices.len() as u32;
    stream.vertices.extend(vertices);
    let mut out = Vec::with_capacity(chunks.len());
    for ids in chunks {
        let first = stream.indices.len();
        stream.indices.extend(ids.iter().map(|&i| base + i));
        let mut piece = Piece::measure(stream, first).map_err(anyhow::Error::msg)?;
        piece.node = template.node;
        piece.skin = template.skin;
        piece.material = template.material.clone();
        piece.material_name = template.material_name.clone();
        piece.tress = template.tress;
        out.push(piece);
    }
    Ok(out)
}
#[derive(Clone, Copy, Default)]
struct SimplifyPolicy {
    lock_borders: bool,
    max_error: Option<f32>,
    /// The model names several levels. A change of vertex colour counts as an error.
    chain: bool,
    /// Let the fallback keep a large disconnected component intact even if
    /// a level in a chain exceeds twice its requested triangle budget.
    preserve_shells: bool,
}
/// What a change of a vertex colour from none to all of one channel costs, as
/// a part of the size of the piece.
const PAINT: f32 = 0.02;
/// Most levels between the finest and the coarse one.
const MAX_BETWEEN: usize = 6;
/// A level that `levels` asks for.
struct Between {
    triangles: usize,
    below: f32,
}
impl Between {
    /// From fine to coarse.
    fn read(settings: &Value, fine: usize, coarse: usize, threshold: u32) -> Result<Vec<Self>> {
        let list = match settings.get("levels") {
            None | Some(Value::Null) => return Ok(Vec::new()),
            Some(Value::Array(list)) => list,
            Some(_) => bail!("levels must be a list like [{{\"triangles\":1200,\"below\":300}}]"),
        };
        ensure!(list.len() <= MAX_BETWEEN, "levels holds at most {MAX_BETWEEN} entries");
        let mut out = Vec::<Self>::new();
        for (i, level) in list.iter().enumerate() {
            let fields = level.as_object().with_context(|| format!("levels[{i}] must be an object with triangles and below"))?;
            if let Some(other) = fields.keys().find(|k| *k != "triangles" && *k != "below") {
                bail!("levels[{i}] has an unknown field {other:?}. It takes triangles and below");
            }
            let triangles = level["triangles"].as_u64().with_context(|| format!("levels[{i}].triangles must be a whole number"))? as usize;
            let below = level["below"].as_f64().with_context(|| format!("levels[{i}].below must be a size in pixels"))? as f32;
            let finer = out.last().map_or(fine, |l| l.triangles);
            ensure!(
                triangles < finer && triangles > coarse,
                "levels[{i}].triangles must lie below that of the level before, or triangles ({finer}), and above coarseTriangles ({coarse})"
            );
            let limit = out.last().map_or(8192., |l| l.below);
            ensure!(
                below >= threshold as f32 && (below < limit || out.is_empty() && below == limit),
                "levels[{i}].below must lie below that of the level before (at most 8192) and not below threshold ({threshold})"
            );
            out.push(Self { triangles, below });
        }
        Ok(out)
    }
}
fn reduce(piece: &RawPiece, limit: usize, coarse: bool) -> Result<RawPiece> {
    let mut err = 0.0f32;
    simplify_piece_with(piece, limit, coarse, false, SimplifyPolicy::default(), Some(&mut err))
}
fn reduce_with(
    piece: &RawPiece,
    limit: usize,
    coarse: bool,
    policy: SimplifyPolicy,
    achieved_error: &mut f32,
) -> Result<RawPiece> {
    let mut local = 0.0f32;
    let out = simplify_piece_with(piece, limit, coarse, false, policy, Some(&mut local))?;
    *achieved_error = achieved_error.max(local);
    Ok(out)
}
fn simplify_piece(piece: &RawPiece, limit: usize, coarse: bool, preserve: bool) -> Result<RawPiece> {
    simplify_piece_with(piece, limit, coarse, preserve, SimplifyPolicy::default(), None)
}
fn simplify_piece_with(
    piece: &RawPiece,
    limit: usize,
    coarse: bool,
    preserve: bool,
    policy: SimplifyPolicy,
    mut achieved_error: Option<&mut f32>,
) -> Result<RawPiece> {
    use meshopt::{SimplifyOptions as S, VertexDataAdapter};
    let v = &piece.vertices;
    let max = limit.saturating_mul(3);
    let mut indices = if piece.indices.len() <= max {
        piece.indices.clone()
    } else {
        let adapter = VertexDataAdapter::new(
            bytemuck::cast_slice(v),
            std::mem::size_of::<ModelVertex>(),
            0,
        )?;
        // Compare skin weights by joint identity, independent of the order
        // influences happened to occupy in the authoring file. Keep the eight
        // most frequent joints in the simplifier's bounded attribute stride.
        let mut influence = vec![0usize; if piece.skin.is_some() { MAX_NODES } else { 0 }];
        if piece.skin.is_some() {
            for p in v {
                for (joint, weight) in p.joints.into_iter().zip(p.weights) {
                    influence[joint as usize] += weight as usize;
                }
            }
        }
        let mut joints = (0..influence.len())
            .filter(|&i| influence[i] != 0)
            .collect::<Vec<_>>();
        joints.sort_unstable_by_key(|&i| (std::cmp::Reverse(influence[i]), i));
        joints.truncate(8);
        let mut weights = vec![0.008, 0.008, 0.008, 0.05, 0.05];
        weights.resize(5 + joints.len(), 0.065);
        // Preserve moving details such as a lip, eyelid or foliage bend weights during reduction.
        let deformation = piece.deformation_attribute();
        if deformation.is_some() {
            weights.extend([0.08; 3]);
        }
        let has_wind = piece.material.wind.is_some();
        if has_wind {
            weights.push(0.08);
        }
        let painted = policy.chain && v.iter().any(|p| p.color != v[0].color);
        if painted {
            weights.extend([PAINT; 4]);
        }
        let mut attr = Vec::with_capacity(v.len() * weights.len());
        for (vi, p) in v.iter().enumerate() {
            attr.extend([
                p.normal[0] as f32 / 127.,
                p.normal[1] as f32 / 127.,
                p.normal[2] as f32 / 127.,
                p.uv[0],
                p.uv[1],
            ]);
            for &i in &joints {
                attr.push(
                    p.joints
                        .iter()
                        .position(|&j| j as usize == i)
                        .map_or(0., |n| p.weights[n] as f32 / 255.),
                );
            }
            if let Some(d) = &deformation {
                attr.extend(d[vi].to_array());
            }
            if has_wind {
                attr.push(art::visual::wind::decode_weight(p.normal[3]));
            }
            if painted {
                attr.extend(p.color.map(|c| c as f32 / 255.));
            }
        }
        let strict_shape = policy.lock_borders || policy.max_error.is_some();
        // Pin the geometric outline without pinning every interior paint
        // seam. Pruning and the loose-shell fallbacks can erase whole strips.
        let rigid_chain = policy.chain && piece.skin.is_none() && piece.targets.is_empty()
            && !has_wind && piece.material.texture.is_none() && piece.material.emissive_map.is_none();
        let mut options = if policy.lock_borders && rigid_chain {
            S::Permissive | S::LockBorder
        } else if policy.lock_borders {
            S::Regularize | S::LockBorder
        } else if policy.chain && piece.skin.is_none() {
            // Even triangles would cost a painted sheet its lines, and nothing bends it.
            S::Permissive
        } else {
            S::Regularize | S::Permissive
        };
        if !strict_shape && (coarse || piece.skin.is_none()) {
            options |= S::Prune;
        }
        let target_error = policy.max_error.unwrap_or(1.);
        let locks = if policy.lock_borders && rigid_chain {
            optimize::boundary_locks(v, &piece.indices)
        } else {
            vec![false; v.len()]
        };
        let simplify = |flags: S, err_out: Option<&mut f32>| {
            art::simplify::simplify_with_bool_locks(
                &piece.indices,
                bytemuck::cast_slice(v),
                v.len(),
                std::mem::size_of::<ModelVertex>(),
                &attr,
                &weights,
                &locks,
                max,
                target_error,
                flags.bits(),
                err_out,
            )
        };
        let initial_flags = if preserve {
            if policy.lock_borders {
                S::Regularize | S::LockBorder
            } else {
                S::Regularize
            }
        } else {
            options
        };
        let mut off = 0.;
        let mut result = simplify(initial_flags, Some(&mut off));
        if let Some(error) = achieved_error.as_deref_mut() {
            *error = off;
        }
        let stuck = result.is_empty() || result.len() > max * 2;
        if !preserve && !strict_shape && (stuck || coarse && off > shells::TORN) {
            // Taking edges from loose planks and boxes ends in shreds. Seams
            // stay if that does not cost too much.
            let keep = |flags: S| {
                let some = |indices: &[u32], off| {
                    art::simplify::simplify_with_bool_locks(
                        indices,
                        bytemuck::cast_slice(v),
                        v.len(),
                        std::mem::size_of::<ModelVertex>(),
                        &attr,
                        &weights,
                        &locks,
                        max,
                        off,
                        flags.bits(),
                        None,
                    )
                };
                shells::keep(piece, max, some)
            };
            let firm = if coarse {
                keep(S::Regularize | S::Prune)
                    .filter(|f| f.len() <= max * 2)
                    .or_else(|| {
                        keep(initial_flags).filter(|f| {
                            !policy.chain || policy.preserve_shells || f.len() <= max * 2
                        })
                    })
            } else {
                None
            };
            if let Some(firm) = firm {
                result = firm;
            } else if stuck {
                let simpler = meshopt::simplify_sloppy(&piece.indices, &adapter, max, 1., None);
                if !simpler.is_empty() {
                    result = simpler;
                }
            }
        }
        if coarse && !preserve && !strict_shape && piece.skin.is_none()
            && piece.targets.is_empty() && !has_wind
            && let Some(fixed) = closed::recover(v, &piece.indices, &result, max)
        {
            result = fixed;
        }
        // Even an extremely small material island retains at least one face.
        if result.is_empty() && (preserve || strict_shape) {
            return Ok(piece.clone());
        }
        if result.is_empty() {
            result.extend_from_slice(&piece.indices[..3]);
        }
        if !preserve && coarse && (piece.material.texture.is_some() || piece.material.emissive_map.is_some()) {
            let guard_flags = if policy.lock_borders {
                S::Regularize | S::LockBorder
            } else {
                S::Regularize
            };
            coarse_uv::guard(piece, result, max, || simplify(guard_flags, None))
        } else {
            result
        }
    };
    indices = meshopt::optimize_vertex_cache(&indices, v.len());
    let (vertices, targets) = if piece.targets.is_empty() {
        (meshopt::optimize_vertex_fetch(&mut indices, v), Vec::new())
    } else {
        piece.compact(&mut indices)
    };
    Ok(RawPiece {
        tress: piece.tress,
        vertices,
        targets,
        indices,
        node: piece.node,
        skin: piece.skin,
        material: piece.material.clone(),
        material_name: piece.material_name.clone(),
    })
}

fn choose(settings: &Value, key: &str, name: &str, index: usize) -> bool {
    let matches = |v: &Value| v.as_str() == Some(name) || v.as_u64() == Some(index as u64);
    match settings.get(key) {
        None => true,
        Some(Value::Array(list)) => list.iter().any(matches),
        Some(value) => matches(value),
    }
}
fn include_node(settings: &Value, name: &str, index: usize) -> bool {
    let lower = name;
    let default_visible = if settings.get("nodes").is_some() || settings.flag("allNodes") {
        true
    } else {
        let name = lower.to_ascii_lowercase();
        !["ucx_", "ubx_", "usp_", "ucp_", "collision_"]
            .iter()
            .any(|s| name.starts_with(s))
            && !(1..=9)
                .any(|i| name.contains(&format!("lod{i}")) || name.contains(&format!("lod_{i}")))
    };
    default_visible
        && choose(settings, "nodes", name, index)
        && (settings.get("excludeNodes").is_none()
            || !choose(settings, "excludeNodes", name, index))
}
fn weights(
    vertex: &mut ModelVertex,
    items: impl Iterator<Item = (u16, f32)>,
    count: usize,
) -> Result<()> {
    let mut best = [(0u16, 0f32); 4];
    for (i, w) in items {
        ensure!(
            w.is_finite() && w >= 0. && (w == 0. || (i as usize) < count),
            "invalid joint index or influence"
        );
        if w <= best[3].1 {
            continue;
        }
        best[3] = (i, w);
        best.sort_by(|a, b| b.1.total_cmp(&a.1));
    }
    let total = best.iter().map(|v| v.1).sum::<f32>();
    if total <= 1e-12 {
        return Ok(());
    }
    ensure!(total.is_finite(), "invalid skin weight");
    let mut left = 255u8;
    let mut sum = 0.;
    for (n, (j, w)) in best.into_iter().enumerate() {
        sum += w;
        let next = if n == 3 {
            0
        } else {
            255 - ((sum / total * 255.).round() as u8)
        };
        vertex.joints[n] = j;
        vertex.weights[n] = left.saturating_sub(next);
        left = next;
    }
    Ok(())
}
fn convert(file: &str, bytes: &[u8], settings: &Value) -> Result<Package> {
    convert_with_limit(file, bytes, settings, world::budgets::UNLIMITED_BYTES)
}
/// Room for a whole import, whatever thread asks for one. The readers follow
/// the nesting of a file: the USD text parser takes a call per prim, variant
/// or dictionary, up to its own limit of 256, and FBX nodes go 512 deep. What
/// builds the model has long functions, with up to 70 KiB in a single call
/// where nothing is optimized.
const STACK: usize = 32 << 20;
/// Read a file with that room.
pub(crate) fn with_room<T: Send>(read: impl FnOnce() -> Result<T> + Send) -> Result<T> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("model import".into())
            .stack_size(STACK)
            .spawn_scoped(scope, read)
            .context("the model importer could not start")?
            .join()
            .map_err(|_| anyhow::anyhow!("the model importer stopped unexpectedly"))?
    })
}

fn convert_with_limit(file: &str, bytes: &[u8], settings: &Value, max_file_bytes: u64) -> Result<Package> {
    with_room(|| convert_here(file, bytes, settings, max_file_bytes))
}
fn convert_here(file: &str, bytes: &[u8], settings: &Value, max_file_bytes: u64) -> Result<Package> {
    surfaces::texture_edge(settings)?;
    let lightmaps = lightmap::requested(settings)?;
    for values in settings["materials"].as_object().into_iter().flat_map(|m|m.values()) {
        surfaces::texture_edge(values)?;
    }
    for name in settings["materials"].as_object().into_iter().flat_map(|m| m.keys()).map(String::as_str).chain([""]) {
        maps::skin_map_edge(settings, name)?;
    }
    ensure!(
        settings.get("morphs").is_none_or(Value::is_boolean),
        "morphs must be true or false"
    );
    let files = if bytes.starts_with(b"PK") {
        surfaces::archive(bytes)?
    } else {
        Files::from([(file.to_string(), bytes.to_vec())])
    };
    if let Some(package) = metahuman::convert_with_limit(&files, bytes, file, settings, max_file_bytes)? {
        return Ok(package);
    }
    let lower = |s: &str| s.to_lowercase();
    // Earlier tiers win, so an archive that pairs an FBX with an OBJ copy
    // still selects the same file as before the later formats existed.
    let tiers: [&[&str]; 3] = [&[".glb", ".gltf", ".fbx"], &[".obj"], &usd_scene::EXTENSIONS];
    // A USDZ package names its own root: the first member.
    let packaged = (settings.opt("file").is_none() && lower(file).ends_with(".usdz"))
        .then(|| usd_scene::default_layer(bytes))
        .flatten()
        .filter(|name| files.contains_key(name));
    let supported = |s: &str| tiers.iter().any(|t| t.iter().any(|x| lower(s).ends_with(x)));
    let path = if let Some(name) = settings.opt("file") {
        ensure!(
            files.contains_key(name),
            "model file {name} is missing. Use a path in the archive"
        );
        name
    } else if let Some(name) = &packaged {
        name
    } else {
        let candidates = tiers
            .iter()
            .map(|tier| {
                files
                    .keys()
                    .filter(|k| {
                        tier.iter().any(|x| lower(k).ends_with(x)) && !k.contains("__MACOSX")
                    })
                    .collect::<Vec<_>>()
            })
            .find(|list| !list.is_empty())
            .unwrap_or_default();
        ensure!(
            candidates.len() == 1,
            "choose settings.file from the GLB, glTF, FBX, OBJ or USD files: {:?}",
            candidates.iter().take(12).collect::<Vec<_>>()
        );
        candidates[0]
    };
    ensure!(supported(path), "expected GLB, glTF, FBX, OBJ or USD");
    let mut source = Source::default();
    if path.to_lowercase().ends_with(".fbx") {
        ensure!(!lightmaps, "lightmap requires a GLB or glTF model");
        source.read_fbx(&files, path, settings)?;
        let colors = vertex_colors::source(&mut source, settings)?;
        let mut data = prep::import(source, path, settings)?;
        data.report["vertexColors"] = colors;
        Ok(data)
    } else if path.to_lowercase().ends_with(".obj") {
        ensure!(!lightmaps, "lightmap requires a GLB or glTF model");
        source.read_obj(&files, path, settings)?;
        prep::import(source, path, settings)
    } else if usd_scene::EXTENSIONS.iter().any(|e| lower(path).ends_with(e)) {
        ensure!(!lightmaps, "lightmap requires a GLB or glTF model");
        source.read_usd(&files, path, settings)?;
        prep::import(source, path, settings)
    } else {
        source.read_gltf(&files, path, settings)?;
        if lightmaps {
            lightmap::check_import(settings, &source.lightmaps)?;
        }
        // Without a choice the colors stay as glTF defines them.
        let colors = settings.get("vertexColors").map(|_| vertex_colors::source(&mut source, settings)).transpose()?;
        let mut data = prep::import(source, path, settings)?;
        if let Some(colors) = colors {
            data.report["vertexColors"] = colors;
        }
        Ok(data)
    }
}

/// Archive-only relative lookup. Never touch the host's files, even when a
/// model contains an exporter machine's absolute texture filename.
fn lookup<'a>(files: &'a Files, file: &str, name: &str) -> Option<&'a [u8]> {
    if name.len() > 2048 || name.contains("://") || name.starts_with("data:") {
        return None;
    }
    let clean = name.replace('\\', "/").replace("%20", " ");
    let parent = FilePath::new(file).parent().unwrap_or(FilePath::new(""));
    let joined = parent.join(&clean);
    let mut normal = std::path::PathBuf::new();
    for item in joined.components() {
        match item {
            std::path::Component::Normal(s) => normal.push(s),
            std::path::Component::ParentDir => {
                normal.pop();
            }
            _ => {}
        }
    }
    let key = normal.to_str()?;
    if let Some(data) = files.get(key).or_else(|| files.get(&clean)) {
        return Some(data);
    }
    let leaf = normal.file_name()?.to_str()?;
    let mut candidates = files.iter().filter(|(k, _)| {
        k.rsplit('/')
            .next()
            .is_some_and(|x| x.eq_ignore_ascii_case(leaf))
    });
    let first = candidates.next()?;
    candidates.next().is_none().then_some(first.1.as_slice())
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
