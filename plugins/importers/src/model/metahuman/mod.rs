//! MetaHuman character exports. A character arrives as separate body and
//! face meshes (or a combined full-body FBX from Geometry Export) with
//! authored levels of detail, a face skeleton of several hundred joints,
//! optional DCC Export `.dna` files and PNG textures, and packed UE5 maps
//! (`SRMF`/`ORM`). This module plans one import from that folder, unpacks
//! packed channels, splits misassigned teeth-on-face sections, compiles
//! binary `.dna` expression and `AnimatedMaps` tables in pure Rust, preserves
//! up to 8-influence skinning metadata alongside the 4-influence fallback,
//! inspects hair groom readiness, and reports what could not be carried over.
use super::*;
use serde::Deserialize;
use world::shading::{Family, Shading};

mod dna;
mod face;
mod names;
mod scan;
mod skeleton;
mod textures;
#[cfg(test)]
pub(crate) mod fbx_writer;
#[cfg(test)]
pub(crate) mod fixture;
#[cfg(test)]
mod tests;

use names::{Component, Part, Role};
use scan::Inventory;

pub(super) const LICENCE_URL: &str = "https://www.metahuman.com/license";
pub(super) const EULA_URL: &str = "https://www.unrealengine.com/eula/unrealengine";
const JAW_CLIP: &str = "face.jawOpen";
const PARTS: [Part; 13] = [
    Part::Head,
    Part::Body,
    Part::Teeth,
    Part::Eye,
    Part::Eyelashes,
    Part::EyeShell,
    Part::EyeEdge,
    Part::Saliva,
    Part::Cartilage,
    Part::HairCards,
    Part::HairMesh,
    Part::Clothing,
    Part::Other,
];

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Options {
    lod: Value,
    hair: String,
    face_joints: String,
    shapes: String,
    poses: Option<Value>,
    texture_edge: u32,
    #[serde(rename = "budgetMiB")]
    budget: f64,
    hair_color: String,
    overlays: bool,
    jaw_clip: bool,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            lod: json!("auto"),
            hair: "cards".into(),
            face_joints: "driven".into(),
            shapes: "auto".into(),
            poses: None,
            texture_edge: 1024,
            budget: 24.,
            hair_color: "#3b2a20".into(),
            overlays: false,
            jaw_clip: true,
        }
    }
}
impl Options {
    fn validate_with_max(&self, max_mib: f64) -> Result<()> {
        ensure!(
            matches!(self.hair.as_str(), "cards" | "none")
                && matches!(self.face_joints.as_str(), "driven" | "all")
                && matches!(self.shapes.as_str(), "auto" | "all" | "none"),
            "metahuman accepts hair cards or none, faceJoints driven or all, shapes auto, all or none"
        );
        ensure!(
            matches!(self.texture_edge, 512 | 1024 | 2048)
                && self.budget > 0.
                && self.budget <= max_mib
                && world::valid_color(&self.hair_color),
            "metahuman accepts textureEdge 512, 1024 or 2048, budgetMiB up to {max_mib:.0} and hairColor as #RRGGBB"
        );
        let level = |v: &Value| v == "auto" || v.as_u64().is_some_and(|n| n < 16);
        ensure!(
            level(&self.lod)
                || self.lod.as_object().is_some_and(|o| o
                    .iter()
                    .all(|(k, v)| matches!(k.as_str(), "face" | "body" | "hair" | "other") && level(v))),
            "metahuman.lod is auto, a level, or levels for face, body, hair and other"
        );
        Ok(())
    }
    fn level(&self, component: Component) -> Option<usize> {
        let v = match &self.lod {
            Value::Object(o) => o.get(component.label())?,
            v => v,
        };
        v.as_u64().map(|n| n as usize)
    }
}

fn contains(bytes: &[u8], needle: &[u8]) -> bool {
    bytes.windows(needle.len()).any(|w| w == needle)
}
/// A cheap test on raw bytes, so ordinary imports are not scanned twice.
fn hinted(files: &Files) -> bool {
    files.iter().any(|(path, bytes)| {
        let lower = path.to_ascii_lowercase();
        (lower.ends_with(".fbx") || lower.ends_with(".glb") || lower.ends_with(".gltf"))
            && (contains(bytes, b"FACIAL_C_") || contains(bytes, b"_lod0_mesh"))
    })
}
fn evidence(inventory: &Inventory) -> Vec<String> {
    let mut out = vec![];
    let facial = inventory
        .models
        .iter()
        .flat_map(|m| m.joints.iter().chain(&m.nodes))
        .filter(|n| names::facial(n))
        .collect::<BTreeSet<_>>()
        .len();
    if facial >= 8 {
        out.push(format!("{facial} FACIAL_ joints"));
    }
    let dna = inventory
        .models
        .iter()
        .flat_map(|m| &m.meshes)
        .filter(|m| {
            let list = names::words(&m.name);
            list.last().is_some_and(|w| w == "mesh") && names::lod(&m.name).is_some()
        })
        .count();
    if dna >= 2 {
        out.push(format!("{dna} meshes named as in a MetaHuman DNA"));
    }
    out
}

/// One material section of one mesh node in the archive.
struct Row {
    file: usize,
    mesh: usize,
    material: String,
    part: Part,
    lod: usize,
    triangles: usize,
}
#[derive(Clone, Copy)]
struct Attempt {
    head: u32,
    body: u32,
    triangles: usize,
    coarse: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExportLayout {
    SeparateFiles,
    CombinedSingleFile,
    CombinedSingleMesh,
}
impl ExportLayout {
    fn label(self) -> &'static str {
        match self {
            Self::SeparateFiles => "separate-files",
            Self::CombinedSingleFile => "combined-single-file",
            Self::CombinedSingleMesh => "combined-single-mesh",
        }
    }
}

struct Plan<'a> {
    files: &'a Files,
    settings: &'a Value,
    options: Options,
    inventory: Inventory,
    detected: Vec<String>,
    rows: Vec<Row>,
    /// Mesh nodes containing both `Component::Body` and `Component::Face` sections.
    combined_meshes: BTreeSet<(usize, usize)>,
    /// Chosen level and reason for combined face+body meshes, if any.
    combined_lod: Option<(usize, String)>,
    combined_lod_conflict: Option<String>,
    layout: ExportLayout,
    /// Chosen level and the reason, by component.
    levels: BTreeMap<Component, (usize, String)>,
    manual: bool,
    order: Vec<usize>,
    poses: Option<face::Poses>,
    dna: Vec<dna::CompiledDna>,
    dna_skipped: Vec<String>,
    alembic_grooms: Vec<strands::AlembicGroomInfo>,
    /// Extracted once per import (outside the budget retry loop) for the chosen LODs.
    raw_skin8: Vec<scan::RawSkin8Mesh>,
}

fn tag(part: Part) -> Shading {
    let k = PARTS.iter().position(|p| *p == part).unwrap();
    // Skin parts keep `Family::Skin` (with weight 0 so `maps.rs` leaves the
    // roughness factor intact while accepting skin `cavity` and `wrinkles` maps).
    let family = match part {
        Part::Head | Part::Body | Part::Cartilage => Family::Skin,
        _ => Family::Glass,
    };
    Shading {
        family,
        weight: 0.,
        roughness: 0.,
        ior: 2. + k as f32 / 64.,
        ..Default::default()
    }
}
fn finish(part: Part, overlays: bool) -> Option<Option<Shading>> {
    let layer = |family, weight, roughness, ior| Shading {
        family,
        weight,
        roughness,
        ior,
        ..Default::default()
    };
    Some(Some(match part {
        Part::Head | Part::Body | Part::Cartilage => layer(Family::Skin, 1., 0.18, 1.4),
        Part::Teeth => layer(Family::Clearcoat, 0.35, 0.2, 1.5),
        // The eye family refracts the view through the cornea onto the iris.
        Part::Eye => layer(Family::Eye, 1., 0.04, 1.376),
        Part::Eyelashes | Part::HairCards | Part::HairMesh => layer(Family::Hair, 1., 0.18, 1.55),
        Part::Clothing => layer(Family::Fabric, 1., 0.18, 1.5),
        Part::EyeShell | Part::EyeEdge | Part::Saliva if overlays => {
            layer(Family::Glass, 0.3, 0.05, 1.34)
        }
        Part::EyeShell | Part::EyeEdge | Part::Saliva => return None,
        Part::Other => return Some(None),
    }))
}

impl<'a> Plan<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        files: &'a Files,
        settings: &'a Value,
        options: Options,
        inventory: Inventory,
        detected: Vec<String>,
        dna: Vec<dna::CompiledDna>,
        dna_skipped: Vec<String>,
        alembic_grooms: Vec<strands::AlembicGroomInfo>,
    ) -> Result<Self> {
        let mut plan = Self {
            files,
            settings,
            options,
            inventory,
            detected,
            rows: vec![],
            combined_meshes: BTreeSet::new(),
            combined_lod: None,
            combined_lod_conflict: None,
            layout: ExportLayout::SeparateFiles,
            levels: BTreeMap::new(),
            manual: ["nodes", "excludeNodes", "allNodes"]
                .iter()
                .any(|k| settings.get(*k).is_some()),
            order: vec![],
            poses: None,
            dna,
            dna_skipped,
            alembic_grooms,
            raw_skin8: vec![],
        };
        for (file, model) in plan.inventory.models.iter().enumerate() {
            for (mesh, info) in model.meshes.iter().enumerate() {
                let lod = names::lod(&info.name)
                    .or_else(|| info.ancestors.iter().find_map(|a| names::lod(a)))
                    .or(info.group_slot)
                    .unwrap_or(0);
                let mut mesh_components = BTreeSet::new();
                for s in &info.sections {
                    let part = names::part_for_section(&info.name, &s.material, info.sections.len());
                    mesh_components.insert(part.component());
                    plan.rows.push(Row {
                        file,
                        mesh,
                        material: s.material.clone(),
                        part,
                        lod,
                        triangles: s.triangles,
                    });
                }
                if mesh_components.contains(&Component::Body)
                    && mesh_components.contains(&Component::Face)
                {
                    plan.combined_meshes.insert((file, mesh));
                }
            }
        }
        ensure!(
            !plan.rows.is_empty(),
            "no mesh geometry in the MetaHuman export. Export the face and body skeletal meshes as FBX"
        );
        if !plan.combined_meshes.is_empty() {
            plan.layout = ExportLayout::CombinedSingleMesh;
        } else {
            let single_file_combined = (0..plan.inventory.models.len()).any(|f| {
                let comps: BTreeSet<Component> = plan
                    .rows
                    .iter()
                    .filter(|r| r.file == f)
                    .map(|r| r.part.component())
                    .collect();
                comps.contains(&Component::Body) && comps.contains(&Component::Face)
            });
            if single_file_combined {
                plan.layout = ExportLayout::CombinedSingleFile;
            }
        }
        plan.choose_levels()?;
        // Read the body (or combined full-body file) first, so separate face meshes fold into it.
        let rank = |file: usize| {
            let parts = plan
                .rows
                .iter()
                .filter(|r| r.file == file)
                .map(|r| r.part.component())
                .collect::<BTreeSet<_>>();
            if parts.contains(&Component::Body) {
                0
            } else if parts.contains(&Component::Face) {
                1
            } else if !parts.is_empty() {
                2
            } else {
                3
            }
        };
        plan.order = (0..plan.inventory.models.len()).collect();
        plan.order.sort_by_key(|&f| (rank(f), f));
        let clips = plan
            .inventory
            .models
            .iter()
            .flat_map(|m| m.clips.iter().cloned())
            .collect::<Vec<_>>();
        plan.poses = face::Poses::resolve(plan.options.poses.as_ref(), &clips)?;
        // Extract up-to-8-influence skinning tables once for the selected nodes
        // so budget retries never re-parse FBX/glTF scenes.
        for &file in &plan.order {
            let model = &plan.inventory.models[file];
            let rows = plan
                .rows
                .iter()
                .filter(|r| r.file == file && plan.included(r))
                .collect::<Vec<_>>();
            if rows.is_empty() {
                continue;
            }
            let wanted: BTreeSet<String> = rows
                .iter()
                .map(|r| model.meshes[r.mesh].name.clone())
                .collect();
            let filter = (!plan.manual).then_some(&wanted);
            if model.path.to_ascii_lowercase().ends_with(".fbx") {
                plan.raw_skin8.extend(scan::extract_skin8_fbx(
                    &model.path,
                    &plan.files[&model.path],
                    filter,
                )?);
            } else {
                plan.raw_skin8.extend(scan::extract_skin8_gltf(
                    plan.files,
                    &model.path,
                    filter,
                )?);
            }
        }
        Ok(plan)
    }

    /// The component of a non-combined mesh node is that of its largest section.
    fn component(&self, file: usize, mesh: usize) -> Component {
        self.rows
            .iter()
            .filter(|r| r.file == file && r.mesh == mesh)
            .max_by_key(|r| r.triangles)
            .map_or(Component::Other, |r| r.part.component())
    }

    fn choose_levels(&mut self) -> Result<()> {
        let requested = self.settings.int("triangles", 32_000)? as usize;
        let mut sizes = BTreeMap::<Component, BTreeMap<usize, usize>>::new();
        let mut combined_sizes = BTreeMap::<usize, usize>::new();
        for r in &self.rows {
            if self.combined_meshes.contains(&(r.file, r.mesh)) {
                *combined_sizes.entry(r.lod).or_default() += r.triangles;
            } else {
                *sizes
                    .entry(self.component(r.file, r.mesh))
                    .or_default()
                    .entry(r.lod)
                    .or_default() += r.triangles;
            }
        }
        let weight = |c: Component| match c {
            Component::Face => 0.45,
            Component::Body => 0.4,
            Component::Hair => 0.1,
            Component::Other => 0.05,
        };
        let combined_weight = if combined_sizes.is_empty() { 0. } else { 0.85 };
        let total = combined_weight + sizes.keys().map(|c| weight(*c)).sum::<f64>();

        if !combined_sizes.is_empty() {
            let target = (requested as f64 * combined_weight / total) as usize;
            let finest = *combined_sizes.keys().next().unwrap();
            let want_face = self.options.level(Component::Face);
            let want_body = self.options.level(Component::Body);
            let want = match (want_face, want_body) {
                (Some(f), Some(b)) if f != b => {
                    let chosen = f.min(b);
                    self.combined_lod_conflict = Some(format!(
                        "face and body share a combined full-body mesh, so metahuman.lod face={f} and body={b} resolved to level {chosen}"
                    ));
                    Some(chosen)
                }
                (Some(f), _) => Some(f),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            };
            let (level, reason) = if self.manual {
                (finest, "node selection supplied in settings (combined face+body mesh)".to_string())
            } else if let Some(want) = want {
                let level = *combined_sizes
                    .keys()
                    .min_by_key(|l| (l.abs_diff(want), **l))
                    .unwrap();
                (
                    level,
                    if level == want {
                        "requested in metahuman.lod (combined face+body mesh)".to_string()
                    } else {
                        format!("level {want} is not in the export (combined face+body mesh)")
                    },
                )
            } else {
                let level = combined_sizes
                    .iter()
                    .rev()
                    .find(|(_, n)| **n >= target)
                    .map_or(finest, |(l, _)| *l);
                (
                    level,
                    format!(
                        "coarsest authored level with at least {target} triangles (combined face+body mesh)"
                    ),
                )
            };
            self.combined_lod = Some((level, reason.clone()));
            self.levels.insert(Component::Face, (level, reason.clone()));
            self.levels.insert(Component::Body, (level, reason));
        }

        for (&component, levels) in &sizes {
            let target = (requested as f64 * weight(component) / total) as usize;
            let finest = *levels.keys().next().unwrap();
            let (level, reason) = if self.manual {
                (finest, "node selection supplied in settings".to_string())
            } else if let Some(want) = self.options.level(component) {
                let level = *levels
                    .keys()
                    .min_by_key(|l| (l.abs_diff(want), **l))
                    .unwrap();
                (
                    level,
                    if level == want {
                        "requested in metahuman.lod".to_string()
                    } else {
                        format!("level {want} is not in the export")
                    },
                )
            } else {
                // The coarsest authored level that still has the triangles
                // this component may keep, so the simplifier does least.
                let level = levels
                    .iter()
                    .rev()
                    .find(|(_, n)| **n >= target)
                    .map_or(finest, |(l, _)| *l);
                (
                    level,
                    format!("coarsest authored level with at least {target} triangles"),
                )
            };
            self.levels.insert(component, (level, reason));
        }
        Ok(())
    }

    fn included(&self, row: &Row) -> bool {
        if self.combined_meshes.contains(&(row.file, row.mesh)) {
            if row.part.component() == Component::Hair && self.options.hair == "none" {
                return false;
            }
            return self.manual || self.combined_lod.as_ref().is_some_and(|l| l.0 == row.lod);
        }
        let component = self.component(row.file, row.mesh);
        if component == Component::Hair && self.options.hair == "none" {
            return false;
        }
        self.manual || self.levels.get(&component).is_some_and(|l| l.0 == row.lod)
    }

    /// The best texture for a part and channel, and whether others competed.
    fn texture(&self, part: Part, role: Role) -> Option<(&str, usize)> {
        let mut found = self
            .inventory
            .textures
            .iter()
            .filter(|path| matches!(names::texture(path), names::Texture::Map(p, r) if p == part && r == role))
            .map(String::as_str)
            .collect::<Vec<_>>();
        found.sort_by_key(|p| (p.len(), *p));
        found.first().map(|p| (*p, found.len()))
    }

    /// The best packed UE5 texture (`SRMF`/`SRM`/`ORM`) for a part, if any.
    fn packed_texture(&self, part: Part) -> Option<(&str, textures::PackedLayout)> {
        let mut found = self
            .inventory
            .textures
            .iter()
            .filter_map(|path| match names::texture(path) {
                names::Texture::Packed(p, layout) if p == part => Some((path.as_str(), layout)),
                _ => None,
            })
            .collect::<Vec<_>>();
        found.sort_by_key(|(p, l)| (*l, p.len(), *p));
        found.first().copied()
    }

    /// Settings for one file: its nodes, clips and the shared material plan.
    fn file_settings(&self, file: usize, attempt: Attempt, materials: &Value) -> Result<Value> {
        let mut out = self.settings.clone();
        let fields = out.as_object_mut().context("model settings must be an object")?;
        fields.remove("metahuman");
        fields.remove("file");
        fields.insert("triangles".into(), json!(attempt.triangles));
        fields.insert("coarseTriangles".into(), json!(attempt.coarse));
        fields.insert("materials".into(), materials.clone());
        if !self.manual {
            let model = &self.inventory.models[file];
            let nodes = self
                .rows
                .iter()
                .filter(|r| r.file == file && self.included(r))
                .map(|r| model.meshes[r.mesh].name.clone())
                .collect::<BTreeSet<_>>();
            fields.insert("nodes".into(), json!(nodes));
        }
        let available = &self.inventory.models[file].clips;
        if let Some(wanted) = self.settings.get("clips") {
            let list = wanted
                .as_array()
                .map_or(std::slice::from_ref(wanted), Vec::as_slice);
            let mut mine = vec![];
            for key in list {
                let name = key
                    .as_str()
                    .context("select MetaHuman clips by name. An index is ambiguous across files")?;
                ensure!(
                    self.inventory.models.iter().any(|m| m.clips.iter().any(|c| c == name)),
                    "unknown clip {name}"
                );
                if available.iter().any(|c| c == name) {
                    mine.push(name.to_string());
                }
            }
            if let Some(p) = &self.poses {
                if available.contains(&p.clip) && !mine.contains(&p.clip) {
                    mine.push(p.clip.clone());
                }
            }
            fields.insert("clips".into(), json!(mine));
        }
        Ok(out)
    }

    /// Build one material's map bindings, unpacking SRMF/ORM textures into
    /// `extra_files` and recording channel provenance.
    #[allow(clippy::too_many_arguments)]
    fn plan_material_entry(
        &self,
        material_name: &str,
        part: Part,
        user: &Value,
        attempt: Attempt,
        use_tag: bool,
        has_dna_animated_maps: bool,
        head_wrinkles: &textures::WrinkleSlots,
        extra_files: &mut Files,
        used_textures: &mut BTreeSet<String>,
        packed_reports: &mut Vec<Value>,
        notes: &mut Notes,
    ) -> Result<(Value, Value)> {
        let mut entry = user.clone();
        let mut maps = serde_json::Map::new();
        let source = match part {
            Part::Cartilage => Part::Head,
            Part::HairMesh => Part::HairCards,
            p => p,
        };
        let is_skin = matches!(part, Part::Head | Part::Body);
        let cutout = matches!(part, Part::Eyelashes | Part::HairCards);
        let has_override = |key: &str| {
            user.get(key).is_some() || self.settings["maps"].get(key).is_some()
        };

        for role in [
            Role::Color,
            Role::Normal,
            Role::Roughness,
            Role::Metallic,
            Role::Alpha,
        ] {
            if (role == Role::Alpha && !cutout)
                || part == Part::Cartilage
                || has_override(role.key())
            {
                continue;
            }
            if let Some((path, candidates)) = self.texture(source, role) {
                entry[role.key()] = json!(path);
                maps.insert(role.key().into(), json!(path));
                used_textures.insert(path.to_string());
                if candidates > 1 {
                    notes.approximated.insert(format!(
                        "{candidates} textures match the {} {} map. {path} was used",
                        source.label(),
                        role.key()
                    ));
                }
            }
        }

        // Cavity & occlusion binding: standalone cavity binds skin's cavity
        // relief channel AND preserves occlusion binding for backward compatibility.
        if part != Part::Cartilage {
            if let Some((path, candidates)) = self.texture(source, Role::Cavity) {
                if !has_override("occlusion") {
                    entry["occlusion"] = json!(path);
                    maps.insert("occlusion".into(), json!(path));
                    used_textures.insert(path.to_string());
                }
                if is_skin && !has_override("cavity") {
                    entry["cavity"] = json!(path);
                    maps.insert("cavity".into(), json!(path));
                    used_textures.insert(path.to_string());
                }
                if candidates > 1 {
                    notes.approximated.insert(format!(
                        "{candidates} textures match the {} cavity map. {path} was used",
                        source.label(),
                    ));
                }
            } else if !has_override("occlusion") {
                if let Some((path, candidates)) = self.texture(source, Role::Occlusion) {
                    entry["occlusion"] = json!(path);
                    maps.insert("occlusion".into(), json!(path));
                    used_textures.insert(path.to_string());
                    if candidates > 1 {
                        notes.approximated.insert(format!(
                            "{candidates} textures match the {} occlusion map. {path} was used",
                            source.label(),
                        ));
                    }
                }
            }
        }

        // Unpack UE5 SRMF / SRM / ORM packed textures into roughness/metallic/cavity/occlusion.
        let mut packed_info = Value::Null;
        if part != Part::Cartilage {
            if let Some((path, layout)) = self.packed_texture(source) {
                if let Some(raw_bytes) = self.files.get(path) {
                    let occupied = textures::ChannelMask {
                        roughness: entry.get("roughness").is_some() || has_override("roughness"),
                        metallic: entry.get("metallic").is_some() || has_override("metallic"),
                        cavity: entry.get("cavity").is_some() || has_override("cavity"),
                        occlusion: entry.get("occlusion").is_some() || has_override("occlusion"),
                    };
                    let unpacked =
                        textures::unpack(path, raw_bytes, source, layout, is_skin, occupied)?;
                    let mut mapped_channels = Vec::new();
                    if let Some((vpath, png)) = unpacked.roughness {
                        entry["roughness"] = json!(vpath);
                        maps.insert("roughness".into(), json!(format!("{path}#G")));
                        extra_files.insert(vpath, png);
                        mapped_channels.push("G->roughness");
                    }
                    if let Some((vpath, png)) = unpacked.metallic {
                        entry["metallic"] = json!(vpath);
                        maps.insert("metallic".into(), json!(format!("{path}#B")));
                        extra_files.insert(vpath, png);
                        mapped_channels.push("B->metallic");
                    }
                    if let Some((vpath, png)) = unpacked.cavity {
                        entry["cavity"] = json!(vpath);
                        maps.insert("cavity".into(), json!(format!("{path}#R")));
                        extra_files.insert(vpath, png);
                        mapped_channels.push("R->cavity");
                    }
                    if let Some((vpath, png)) = unpacked.occlusion {
                        entry["occlusion"] = json!(vpath);
                        maps.insert("occlusion".into(), json!(format!("{path}#R")));
                        extra_files.insert(vpath, png);
                        mapped_channels.push("R->occlusion");
                    }
                    used_textures.insert(path.to_string());
                    packed_info = json!({
                        "source": unpacked.source,
                        "part": unpacked.part.label(),
                        "layout": unpacked.layout.label(),
                        "dimensions": [unpacked.width, unpacked.height],
                        "channels": unpacked.channels,
                    });
                    if !packed_reports
                        .iter()
                        .any(|r| r["source"] == unpacked.source && r["part"] == unpacked.part.label())
                    {
                        packed_reports.push(packed_info.clone());
                    }
                    if !mapped_channels.is_empty() {
                        notes.mapped.insert(format!(
                            "unpacked {} texture {} for {} ({})",
                            layout.label(),
                            path,
                            source.label(),
                            mapped_channels.join(", ")
                        ));
                    }
                    if layout == textures::PackedLayout::Srmf {
                        notes.approximated.insert(format!(
                            "SRMF texture {} alpha channel (peach fuzz) has no shader slot and was omitted",
                            path
                        ));
                    }
                }
            }
        }

        // Bind animated wrinkle normal maps onto Head skin when compiled DNA AnimatedMaps exist.
        let mut wrinkle_info = Value::Null;
        if part == Part::Head
            && has_dna_animated_maps
            && head_wrinkles.has_maps()
            && !has_override("wrinkles")
        {
            let mut w = serde_json::Map::new();
            if let Some(c) = &head_wrinkles.compressed {
                w.insert("compressed".into(), json!(c));
                used_textures.insert(c.clone());
            }
            if let Some(s) = &head_wrinkles.stretched {
                w.insert("stretched".into(), json!(s));
                used_textures.insert(s.clone());
            }
            if let Some(r) = &head_wrinkles.regions {
                w.insert("regions".into(), json!(r));
                used_textures.insert(r.clone());
            }
            entry["wrinkles"] = Value::Object(w);
            wrinkle_info = head_wrinkles.report_json();
            notes.mapped.insert(format!(
                "bound animated wrinkle normal maps to head skin from DNA AnimatedMaps ({})",
                head_wrinkles
                    .slots
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }

        let edge = match part {
            Part::Head => attempt.head,
            Part::Body => attempt.body,
            _ => 512,
        };
        if edge > 512
            && user.get("textureEdge").is_none()
            && self.settings.get("textureEdge").is_none()
        {
            entry["textureEdge"] = json!(edge);
        }
        let tagged = user.get("shading").is_none() && self.settings.get("shading").is_none();
        if tagged {
            if use_tag {
                entry["shading"] = json!(tag(part));
            } else if let Some(Some(layer)) = finish(part, self.options.overlays) {
                entry["shading"] = json!(layer);
            }
        }
        let mut row = json!({
            "material": material_name,
            "part": part.label(),
            "maps": maps,
            "textureEdge": edge,
            "planned": tagged,
        });
        if !packed_info.is_null() {
            row["packedChannels"] = packed_info;
        }
        if !wrinkle_info.is_null() {
            row["wrinkles"] = wrinkle_info;
        }
        Ok((entry, row))
    }

    /// Material overrides by source name. Anything the caller set wins.
    #[allow(clippy::too_many_arguments)]
    fn materials(
        &self,
        attempt: Attempt,
        extra_files: &mut Files,
        used_textures: &mut BTreeSet<String>,
        packed_reports: &mut Vec<Value>,
        report: &mut Vec<Value>,
        notes: &mut Notes,
    ) -> Result<Value> {
        let mut out = self.settings["materials"].clone();
        if !out.is_object() {
            out = json!({});
        }
        let has_dna_animated_maps = self.dna.iter().any(|d| !d.animated_map_drivers.is_empty());
        let head_wrinkles = textures::WrinkleSlots::discover(&self.inventory.textures, Part::Head);
        let mut seen = BTreeMap::<&str, Part>::new();
        for row in self.rows.iter().filter(|r| self.included(r)) {
            if let Some(&first) = seen.get(row.material.as_str()) {
                if first != row.part {
                    notes.approximated.insert(format!(
                        "material {} is used by {} and {} sections. It is treated as {}",
                        row.material,
                        first.label(),
                        row.part.label(),
                        first.label()
                    ));
                }
                continue;
            }
            seen.insert(&row.material, row.part);
            let user = out.get(&row.material).cloned().unwrap_or_else(|| json!({}));
            let (entry, row_report) = self.plan_material_entry(
                &row.material,
                row.part,
                &user,
                attempt,
                true,
                has_dna_animated_maps,
                &head_wrinkles,
                extra_files,
                used_textures,
                packed_reports,
                notes,
            )?;
            out[&row.material] = entry;
            report.push(row_report);
        }
        Ok(out)
    }
}

#[derive(Default)]
struct Notes {
    mapped: BTreeSet<String>,
    approximated: BTreeSet<String>,
    dropped: BTreeSet<String>,
}

fn is_teeth_joint(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    names::facial(name)
        && (lower.contains("teeth") || lower.contains("tooth") || lower.contains("tongue"))
}

/// Cook a standalone `Finish` for a split-out Head or Teeth section using the
/// archive's planned textures and PsychoEngine shading family.
#[allow(clippy::too_many_arguments)]
fn cook_part_finish(
    source: &mut Source,
    plan: &Plan,
    part: Part,
    attempt: Attempt,
    work_files: &mut Files,
    used_textures: &mut BTreeSet<String>,
    packed_reports: &mut Vec<Value>,
    material_rows: &mut Vec<Value>,
    notes: &mut Notes,
    file_label: &str,
) -> Result<Finish> {
    let synth_name = match part {
        Part::Head => "MI_MetaHuman_Split_Head",
        Part::Teeth => "MI_MetaHuman_Split_Teeth",
        _ => "MI_MetaHuman_Split_Part",
    };
    let has_dna_animated_maps = plan.dna.iter().any(|d| !d.animated_map_drivers.is_empty());
    let head_wrinkles = textures::WrinkleSlots::discover(&plan.inventory.textures, Part::Head);
    let mut extra = Files::new();
    let (entry, row_report) = plan.plan_material_entry(
        synth_name,
        part,
        &json!({}),
        attempt,
        false,
        has_dna_animated_maps,
        &head_wrinkles,
        &mut extra,
        used_textures,
        packed_reports,
        notes,
    )?;
    work_files.extend(extra);
    if !material_rows.iter().any(|m| m["material"] == synth_name) {
        material_rows.push(row_report);
    }
    let synth_settings = json!({
        "materials": { synth_name: entry },
        "flipGreen": plan.settings.flag("flipGreen"),
    });
    let (maps, base) = maps::load(source, &synth_settings, synth_name, |s| {
        let mut t = maps::Textures::default();
        t.override_maps(s, work_files, file_label, &synth_settings, synth_name)?;
        Ok(t)
    })?;
    let mut base_finish = Finish {
        color: [0.8, 0.8, 0.8, 1.0],
        roughness: 0.65,
        metallic: 0.0,
        ..Default::default()
    };
    if base.as_ref().unwrap_or(&maps).data.color.is_some() {
        base_finish.color[..3].fill(1.);
    }
    if maps.data.orm.is_some() || maps.data.roughness.is_some() {
        base_finish.roughness = 1.;
    }
    if maps.data.orm.is_some() || maps.data.metallic.is_some() {
        base_finish.metallic = 1.;
    }
    maps.cook(source, base_finish, &synth_settings, synth_name, base)
}

/// Detect and split UE5 MetaHuman sections where teeth geometry is embedded
/// inside the face skin section OR the teeth material was erroneously assigned
/// to the face mesh section (using `FACIAL_C_TeethUpper`/`Lower` skin weights
/// before face joint folding).
#[allow(clippy::too_many_arguments)]
fn split_teeth_on_face(
    source: &mut Source,
    pieces: &mut Vec<Option<Part>>,
    plan: &Plan,
    attempt: Attempt,
    work_files: &mut Files,
    used_textures: &mut BTreeSet<String>,
    packed_reports: &mut Vec<Value>,
    material_rows: &mut Vec<Value>,
    notes: &mut Notes,
    file_label: &str,
) -> Result<Vec<Value>> {
    let has_head_piece = pieces.contains(&Some(Part::Head));
    let mut splits = Vec::new();
    let old_pieces = std::mem::take(&mut source.pieces);
    let old_parts = std::mem::take(pieces);
    let mut new_pieces = Vec::with_capacity(old_pieces.len());
    let mut new_parts = Vec::with_capacity(old_parts.len());

    let mut cached_head_finish: Option<Finish> = None;
    let mut cached_teeth_finish: Option<Finish> = None;

    for (piece, part) in old_pieces.into_iter().zip(old_parts) {
        let Some(p_kind) = part else {
            new_pieces.push(piece);
            new_parts.push(part);
            continue;
        };
        if !matches!(p_kind, Part::Head | Part::Teeth) {
            new_pieces.push(piece);
            new_parts.push(part);
            continue;
        }
        let Some(skin_idx) = piece.skin else {
            new_pieces.push(piece);
            new_parts.push(part);
            continue;
        };
        let skin = &source.rig.skins[skin_idx];
        let teeth_slots: Vec<bool> = skin
            .joints
            .iter()
            .map(|&j| is_teeth_joint(&source.rig.nodes[j].name))
            .collect();
        if !teeth_slots.iter().any(|&t| t) {
            new_pieces.push(piece);
            new_parts.push(part);
            continue;
        }

        let is_teeth_vertex = |vi: u32| -> bool {
            let v = &piece.vertices[vi as usize];
            let teeth_w: u16 = v
                .joints
                .iter()
                .zip(v.weights)
                .filter(|&(&j, w)| w > 0 && teeth_slots.get(j as usize).copied().unwrap_or(false))
                .map(|(_, w)| w as u16)
                .sum();
            teeth_w >= 192
        };

        let mut teeth_indices = Vec::new();
        let mut head_indices = Vec::new();
        for tri in piece.indices.chunks_exact(3) {
            if is_teeth_vertex(tri[0]) && is_teeth_vertex(tri[1]) && is_teeth_vertex(tri[2]) {
                teeth_indices.extend_from_slice(tri);
            } else {
                head_indices.extend_from_slice(tri);
            }
        }

        let node_name = piece
            .node
            .map_or_else(String::new, |n| source.rig.nodes[n].name.clone());

        if p_kind == Part::Head && !teeth_indices.is_empty() && !head_indices.is_empty() {
            // Teeth geometry embedded inside a Head material section -> split out Teeth.
            let (h_verts, h_targets) = piece.compact(&mut head_indices);
            let (t_verts, t_targets) = piece.compact(&mut teeth_indices);
            let teeth_finish = match cached_teeth_finish {
                Some(ref f) => f.clone(),
                None => {
                    let f = cook_part_finish(
                        source,
                        plan,
                        Part::Teeth,
                        attempt,
                        work_files,
                        used_textures,
                        packed_reports,
                        material_rows,
                        notes,
                        file_label,
                    )?;
                    cached_teeth_finish = Some(f.clone());
                    f
                }
            };
            let head_tris = head_indices.len() / 3;
            let teeth_tris = teeth_indices.len() / 3;
            new_pieces.push(RawPiece {
                vertices: h_verts,
                targets: h_targets,
                indices: head_indices,
                node: piece.node,
                skin: piece.skin,
                material: piece.material,
                material_name: piece.material_name.clone(),
                tress: piece.tress,
            });
            new_parts.push(Some(Part::Head));
            new_pieces.push(RawPiece {
                vertices: t_verts,
                targets: t_targets,
                indices: teeth_indices,
                node: piece.node,
                skin: piece.skin,
                material: teeth_finish,
                material_name: Some("teeth".into()),
                tress: None,
            });
            new_parts.push(Some(Part::Teeth));
            splits.push(json!({
                "node": node_name,
                "reason": "teeth geometry embedded in head section",
                "sourcePart": "head",
                "headTriangles": head_tris,
                "teethTriangles": teeth_tris,
            }));
            notes.mapped.insert(format!(
                "split {teeth_tris} teeth-skinned triangles out of head section on {node_name} into a dedicated clearcoat teeth piece"
            ));
        } else if p_kind == Part::Teeth && !head_indices.is_empty() && !teeth_indices.is_empty() {
            // Teeth material misassigned onto a combined Head+Teeth face section -> split into Head + Teeth.
            let (h_verts, h_targets) = piece.compact(&mut head_indices);
            let (t_verts, t_targets) = piece.compact(&mut teeth_indices);
            let head_finish = match cached_head_finish {
                Some(ref f) => f.clone(),
                None => {
                    let f = cook_part_finish(
                        source,
                        plan,
                        Part::Head,
                        attempt,
                        work_files,
                        used_textures,
                        packed_reports,
                        material_rows,
                        notes,
                        file_label,
                    )?;
                    cached_head_finish = Some(f.clone());
                    f
                }
            };
            let head_tris = head_indices.len() / 3;
            let teeth_tris = teeth_indices.len() / 3;
            new_pieces.push(RawPiece {
                vertices: h_verts,
                targets: h_targets,
                indices: head_indices,
                node: piece.node,
                skin: piece.skin,
                material: head_finish,
                material_name: Some("head".into()),
                tress: None,
            });
            new_parts.push(Some(Part::Head));
            new_pieces.push(RawPiece {
                vertices: t_verts,
                targets: t_targets,
                indices: teeth_indices,
                node: piece.node,
                skin: piece.skin,
                material: piece.material,
                material_name: piece.material_name.clone(),
                tress: piece.tress,
            });
            new_parts.push(Some(Part::Teeth));
            splits.push(json!({
                "node": node_name,
                "reason": "teeth material assigned to mixed head+teeth face section",
                "sourcePart": "teeth",
                "headTriangles": head_tris,
                "teethTriangles": teeth_tris,
            }));
            notes.approximated.insert(format!(
                "teeth material on {node_name} covered {head_tris} face skin triangles and {teeth_tris} teeth triangles. Split into separate skin head and clearcoat teeth pieces"
            ));
        } else if p_kind == Part::Teeth && teeth_indices.is_empty() && !has_head_piece {
            // Teeth material erroneously assigned to the entire face skin section (zero teeth-skinned tris).
            let head_finish = match cached_head_finish {
                Some(ref f) => f.clone(),
                None => {
                    let f = cook_part_finish(
                        source,
                        plan,
                        Part::Head,
                        attempt,
                        work_files,
                        used_textures,
                        packed_reports,
                        material_rows,
                        notes,
                        file_label,
                    )?;
                    cached_head_finish = Some(f.clone());
                    f
                }
            };
            let head_tris = piece.indices.len() / 3;
            let mut moved = piece;
            moved.material = head_finish;
            new_pieces.push(moved);
            new_parts.push(Some(Part::Head));
            splits.push(json!({
                "node": node_name,
                "reason": "teeth material assigned to head-skinned face section",
                "sourcePart": "teeth",
                "headTriangles": head_tris,
                "teethTriangles": 0,
            }));
            notes.approximated.insert(format!(
                "teeth material on {node_name} had no teeth-skinned vertices ({head_tris} face triangles). Reclassified as head skin"
            ));
        } else {
            new_pieces.push(piece);
            new_parts.push(part);
        }
    }

    source.pieces = new_pieces;
    *pieces = new_parts;
    Ok(splits)
}

/// Build and validate the optional 8-influence skinning sidecar (`SKN8`) from
/// extracted source meshes mapped against the final cooked `source.rig`.
fn build_skin8_sidecar(
    raw_meshes: &[scan::RawSkin8Mesh],
    source: &Source,
    folded_to: &BTreeMap<String, String>,
) -> Result<(art::visual::skin::Skin8Sidecar, Value)> {
    use art::visual::skin::{SKIN8_VERSION, Skin8Piece, Skin8Sidecar, Skin8Vertex};
    let mut sidecar = Skin8Sidecar {
        version: SKIN8_VERSION,
        pieces: Vec::new(),
    };
    let mut mesh_details = Vec::new();
    let mut seen_nodes = BTreeSet::new();

    for raw in raw_meshes {
        if raw.vertices.is_empty() || !seen_nodes.insert(raw.name.clone()) {
            continue;
        }
        // Find the surviving skin used by this mesh node.
        let skin_idx = source.pieces.iter().find_map(|p| {
            let n = p.node?;
            (source.rig.nodes.get(n)?.name == raw.name)
                .then_some(p.skin)
                .flatten()
        });
        let Some(skin_idx) = skin_idx else {
            continue;
        };
        let skin = &source.rig.skins[skin_idx];
        let mut slot_by_name: BTreeMap<&str, u16> = BTreeMap::new();
        for (slot, &node_idx) in skin.joints.iter().enumerate() {
            slot_by_name
                .entry(source.rig.nodes[node_idx].name.as_str())
                .or_insert(slot as u16);
        }
        let cluster_to_final: Vec<Option<u16>> = raw
            .cluster_joints
            .iter()
            .map(|name| {
                let mut cur = name.as_str();
                // Follow any collapse chain to the surviving ancestor joint.
                for _ in 0..8 {
                    if let Some(&slot) = slot_by_name.get(cur) {
                        return Some(slot);
                    }
                    if let Some(next) = folded_to.get(cur) {
                        cur = next.as_str();
                    } else {
                        break;
                    }
                }
                slot_by_name.get(cur).copied()
            })
            .collect();

        let joint_count = skin.joints.len();
        let mut vertices = Vec::with_capacity(raw.vertices.len());
        let mut preserved_over_four = 0u32;
        let mut preserved_over_eight = 0u32;
        let mut max_preserved = 0u8;
        for row in &raw.vertices {
            let mapped = row.iter().filter_map(|&(c, w)| {
                let slot = cluster_to_final.get(c as usize).copied().flatten()?;
                Some((slot, w))
            });
            let (v8, loss) = Skin8Vertex::pack(mapped, joint_count).map_err(anyhow::Error::msg)?;
            preserved_over_four += (v8.active_count() > 4) as u32;
            preserved_over_eight += (loss.raw_influences > 8) as u32;
            max_preserved = max_preserved.max(v8.active_count() as u8);
            vertices.push(v8);
        }
        mesh_details.push(json!({
            "mesh": raw.name,
            "skin": skin_idx,
            "vertices": vertices.len(),
            "sourceMaxInfluences": raw.source_max_influences,
            "sourceVerticesOverFour": raw.source_vertices_over_four,
            "sourceVerticesOverEight": raw.source_vertices_over_eight,
            "preservedMaxInfluences": max_preserved,
            "preservedVerticesOverFour": preserved_over_four,
        }));
        sidecar.pieces.push(Skin8Piece {
            name: raw.name.clone(),
            skin: skin_idx,
            vertices,
            source_max_influences: raw.source_max_influences,
            vertices_over_four: preserved_over_four,
            vertices_over_eight: preserved_over_eight.max(raw.source_vertices_over_eight),
        });
    }

    let skin_joint_counts: Vec<usize> = source.rig.skins.iter().map(|s| s.joints.len()).collect();
    sidecar
        .validate(&skin_joint_counts)
        .map_err(anyhow::Error::msg)?;
    let summary = sidecar.summary();
    let report = json!({
        "preserved": !sidecar.is_empty(),
        "format": "SKN8",
        "version": art::visual::skin::SKIN8_VERSION,
        "compactFallback": "top4-renormalized",
        "pieces": summary.pieces,
        "vertices": summary.vertices,
        "verticesOverFour": summary.vertices_over_four,
        "verticesOverEight": summary.vertices_over_eight,
        "maxSourceInfluences": summary.max_source_influences,
        "maxPreservedInfluences": summary.max_preserved_influences,
        "meanCompactWeightLoss": (summary.mean_compact_weight_loss as f64 * 10000.).round() / 10000.,
        "maxCompactWeightLoss": (summary.max_compact_weight_loss as f64 * 10000.).round() / 10000.,
        "binaryBytes": summary.binary_bytes,
        "meshDetails": mesh_details,
    });
    Ok((sidecar, report))
}

/// A one-key clip that opens the jaw joint, for exports without a jaw-open
/// shape. Lips and cheeks only follow as far as their skin weights reach.
fn jaw_clip(source: &mut Source, basis: Mat4) -> Result<bool> {
    let rig = &source.rig;
    let Some(jaw) = rig.node_index(names::JAW) else {
        return Ok(false);
    };
    if rig.nodes[jaw].matrix.is_some() || rig.clip_index(JAW_CLIP).is_some() {
        return Ok(false);
    }
    let mut pose = Pose::default();
    rig.sample(&source.keys, None, 0., false, &mut pose);
    let mut center = Vec3::ZERO;
    let mut total = 0.;
    for p in &source.pieces {
        let Some(skin) = p.skin else { continue };
        let Some(slot) = rig.skins[skin].joints.iter().position(|&j| j == jaw) else {
            continue;
        };
        for v in &p.vertices {
            for (j, w) in v.joints.into_iter().zip(v.weights) {
                if j as usize == slot && w > 0 {
                    let x = Vec3::from_array(v.pos);
                    let at = pose.joints[pose.starts[skin] + slot].transform_point3(x);
                    center += at * w as f32;
                    total += w as f32;
                }
            }
        }
    }
    if total == 0. {
        return Ok(false);
    }
    let world = pose.world[jaw];
    let origin = world.w_axis.truncate();
    let lever = center / total - origin;
    let inverse = basis.inverse();
    let Some(axis) = inverse.transform_vector3(Vec3::X).try_normalize() else {
        return Ok(false);
    };
    let height = |q: Quat| basis.transform_vector3(q * lever).y;
    let angle = 0.35f32;
    let turn = if height(Quat::from_axis_angle(axis, angle)) < height(Quat::from_axis_angle(axis, -angle)) {
        Quat::from_axis_angle(axis, angle)
    } else {
        Quat::from_axis_angle(axis, -angle)
    };
    let parent = rig.nodes[jaw].parent.map_or(Mat4::IDENTITY, |p| pose.world[p]);
    let (_, parent_rotation, _) = parent.to_scale_rotation_translation();
    let rest = Quat::from_array(rig.nodes[jaw].rest.rotation);
    let opened = (parent_rotation.conjugate() * turn * parent_rotation * rest).normalize();
    if !opened.is_finite() || source.keys.len() >= NATIVE_MAX_KEYS || rig.clips.len() >= MAX_CLIPS {
        return Ok(false);
    }
    let first = source.keys.len() as u32;
    source.keys.push(Key {
        time: 0.,
        value: opened.to_array(),
    });
    source.rig.clips.push(Clip {
        name: JAW_CLIP.into(),
        length: 1.,
        channels: vec![Channel {
            node: jaw,
            path: Path::Rotation,
            curve: Curve::Step,
            first,
            count: 1,
        }],
    });
    Ok(true)
}

struct Built {
    package: Package,
    report: Value,
}

fn build(plan: &Plan, attempt: Attempt) -> Result<Built> {
    let options = &plan.options;
    let mut notes = Notes::default();
    if let Some(conflict) = &plan.combined_lod_conflict {
        notes.approximated.insert(conflict.clone());
    }
    let mut material_rows = vec![];
    let mut extra_files = Files::new();
    let mut used_textures = BTreeSet::new();
    let mut packed_reports = Vec::new();
    let materials = plan.materials(
        attempt,
        &mut extra_files,
        &mut used_textures,
        &mut packed_reports,
        &mut material_rows,
        &mut notes,
    )?;
    let mut work_files = plan.files.clone();
    work_files.extend(extra_files);

    let mut source = Source::default();
    let mut extent = 1f32;
    let mut merged = BTreeSet::new();
    let mut apart = BTreeSet::new();
    let mut shapes = json!({"source":0,"standard":0,"correctives":0,"read":0});
    let dna_shapes: BTreeSet<String> = plan
        .dna
        .iter()
        .flat_map(|d| d.referenced_shapes.iter().cloned())
        .collect();
    let dna_joints: BTreeSet<String> = plan
        .dna
        .iter()
        .flat_map(|d| d.referenced_joints.iter().cloned())
        .collect();
    let mut fbx = false;
    let mut read = vec![];
    for &file in &plan.order {
        let model = &plan.inventory.models[file];
        let rows = plan
            .rows
            .iter()
            .filter(|r| r.file == file && plan.included(r))
            .collect::<Vec<_>>();
        if rows.is_empty() && model.clips.is_empty() {
            continue;
        }
        let settings = plan.file_settings(file, attempt, &materials)?;
        let mut keep = BTreeSet::new();
        let meshes = rows.iter().map(|r| r.mesh).collect::<BTreeSet<_>>();
        for &mesh in &meshes {
            let info = &model.meshes[mesh];
            if info.over_four > 0 {
                notes.approximated.insert(format!(
                    "{} of {} vertices on {} have up to {} skin influences. The four strongest are kept in ModelVertex (up to 8 preserved in SKN8 sidecar metadata)",
                    info.over_four, info.vertices, info.name, info.max_influences
                ));
            }
            if info.shapes.is_empty() || plan.settings["morphs"] == false {
                continue;
            }
            let chosen = face::select(
                &info.shapes,
                &options.shapes,
                (!dna_shapes.is_empty()).then_some(&dna_shapes),
            );
            for (key, n) in [
                ("source", info.shapes.len()),
                ("standard", chosen.standard),
                ("correctives", chosen.correctives),
                ("read", chosen.keep.len()),
            ] {
                shapes[key] = json!(shapes[key].as_u64().unwrap() as usize + n);
            }
            let unkept_correctives = chosen.correctives.saturating_sub(chosen.dna_correctives);
            if unkept_correctives > 0 && options.shapes != "all" {
                notes.dropped.insert(format!(
                    "{unkept_correctives} corrective blend shapes on {}. They refine poses of Epic's joint rig and are not expressions on their own",
                    info.name
                ));
            } else if chosen.dropped > 0 {
                notes.dropped.insert(format!(
                    "{} blend shapes on {} beyond the limit of {MAX_MORPH_TARGETS} per mesh",
                    chosen.dropped, info.name
                ));
            }
            keep.extend(chosen.keep);
        }
        let first = source.rig.nodes.len();
        source.morph_keep = Some(keep);
        if model.path.to_ascii_lowercase().ends_with(".fbx") {
            fbx = true;
            source.read_fbx(&work_files, &model.path, &settings)?;
        } else {
            source.read_gltf(&work_files, &model.path, &settings)?;
        }
        source.morph_keep = None;
        if first == 0 {
            if let Ok((_, lo, hi)) = source.fits(&json!({})) {
                extent = (hi - lo).max_element();
            }
        } else {
            let (same, different) = skeleton::merge(&mut source, first, extent)?;
            merged.extend(same);
            apart.extend(different);
        }
        read.push(model.path.clone());
    }
    ensure!(
        !source.pieces.is_empty(),
        "no geometry was selected from the MetaHuman export"
    );
    // Each piece carries the part its material was planned as.
    let tint = art::linear(art::to_rgb(&options.hair_color));
    let mut kept = vec![];
    let mut pieces = vec![];
    for mut p in std::mem::take(&mut source.pieces) {
        let part = PARTS
            .iter()
            .copied()
            .find(|part| p.material.shading == Some(tag(*part)));
        if let Some(part) = part {
            let Some(layer) = finish(part, options.overlays) else {
                continue;
            };
            p.material.shading = layer;
            match part {
                Part::Eyelashes if p.material.cutoff == 0. => continue,
                Part::Eyelashes | Part::HairCards | Part::HairMesh => {
                    if part == Part::HairCards && p.material.cutoff == 0. {
                        notes.approximated.insert(
                            "hair cards have no coverage texture and render as solid strips. Supply settings.materials.<name>.alpha".into(),
                        );
                    }
                    p.material.color[..3].copy_from_slice(&tint.to_array());
                    if p.material.texture.is_none() {
                        p.material.average = tint.to_array();
                    }
                }
                Part::EyeShell | Part::EyeEdge | Part::Saliva => p.material.blend = true,
                _ => {}
            }
        }
        pieces.push(part);
        kept.push(p);
    }
    let count = |part: Part| plan.rows.iter().filter(|r| plan.included(r) && r.part == part).count();
    if !options.overlays {
        for part in [Part::EyeShell, Part::EyeEdge, Part::Saliva] {
            if count(part) > 0 {
                notes.dropped.insert(format!(
                    "{} sections. They are translucent overlays for a dedicated Unreal Engine shader. Set metahuman.overlays to keep them as glass",
                    part.label()
                ));
            }
        }
    }
    if count(Part::Eyelashes) > 0 && !pieces.contains(&Some(Part::Eyelashes)) {
        notes.dropped.insert(
            "eyelashes. No coverage texture matched. Supply settings.materials.<name>.alpha".into(),
        );
    }
    ensure!(!kept.is_empty(), "every MetaHuman section was dropped");
    source.pieces = kept;

    let label = read.first().cloned().unwrap_or_default();
    let section_splits = split_teeth_on_face(
        &mut source,
        &mut pieces,
        plan,
        attempt,
        &mut work_files,
        &mut used_textures,
        &mut packed_reports,
        &mut material_rows,
        &mut notes,
        &label,
    )?;

    source.discard_unused_maps_after_drop()?;
    let basis = source
        .fits(&plan.file_settings(plan.order[0], attempt, &materials)?)?
        .0;
    let sampled = match &plan.poses {
        Some(poses) => Some(face::sample(&source, poses)?),
        None => None,
    };
    let mut face_report = json!({"shapes":shapes});
    if let Some(poses) = &plan.poses {
        if !poses.keep {
            let index = source.rig.clip_index(&poses.clip).context("missing pose clip")?;
            source.rig.clips.remove(index);
        }
    }
    let joints = plan
        .inventory
        .models
        .iter()
        .flat_map(|m| m.joints.iter().cloned())
        .collect::<BTreeSet<_>>();
    let mut skeleton_report = json!({"sourceNodes":source.rig.nodes.len(),"mergedJoints":merged.len()});
    let mut folded_to = BTreeMap::new();
    if options.face_joints == "driven" {
        let mut keep: BTreeSet<String> = [names::JAW, names::EYE_LEFT, names::EYE_RIGHT]
            .map(String::from)
            .into_iter()
            .collect();
        for name in dna_joints.iter().take(dna::MAX_DNA_FACIAL_JOINTS) {
            keep.insert(name.clone());
        }
        let folded = skeleton::collapse(&mut source, &keep)?;
        folded_to = folded.folded_to;
        if folded.facial > 0 {
            skeleton_report["facialJoints"] = json!(folded.facial);
            skeleton_report["keptFacial"] = json!(folded.kept.iter().take(dna::MAX_DNA_FACIAL_JOINTS).collect::<Vec<_>>());
            skeleton_report["reboundVertices"] = json!(folded.rebound);
            notes.approximated.insert(format!(
                "{} face joints folded into {} that the engine can drive. Skinning is unchanged at rest. Epic's rig logic is not evaluated",
                folded.facial - folded.kept.len(),
                folded.kept.len().max(1)
            ));
        }
    } else {
        let facial = source.rig.nodes.iter().filter(|n| names::facial(&n.name)).count();
        skeleton_report["facialJoints"] = json!(facial);
        if facial > 64 {
            source.warnings.insert(format!(
                "{facial} face joints are kept. Each instance poses all of them every frame"
            ));
        }
    }
    skeleton_report["removedNodes"] = json!(skeleton::prune(&mut source, &joints)?);

    // Cook and validate optional 8-influence skinning sidecar metadata (`SKN8`).
    let (_skin8_sidecar, skin8_report) = build_skin8_sidecar(&plan.raw_skin8, &source, &folded_to)?;
    skeleton_report["skinning8"] = skin8_report;
    if skeleton_report["skinning8"]["verticesOverFour"]
        .as_u64()
        .unwrap_or(0)
        > 0
    {
        notes.mapped.insert(format!(
            "8-influence skinning sidecar (SKN8): preserved {} vertices with >4 influences (up to {} influences) alongside 4-influence ModelVertex fallback",
            skeleton_report["skinning8"]["verticesOverFour"].as_u64().unwrap_or(0),
            skeleton_report["skinning8"]["maxPreservedInfluences"].as_u64().unwrap_or(0),
        ));
    }

    if let (Some(poses), Some(sampled)) = (&plan.poses, &sampled) {
        let baked = face::bake(&mut source, poses, sampled)?;
        notes.approximated.insert(format!(
            "{} face poses baked from clip {} into blend shapes. Between rest and a full pose the surface moves in straight lines",
            sampled.frames, poses.clip
        ));
        if sampled.frames < poses.names.len() {
            notes.dropped.insert(format!(
                "{} pose names beyond the end of clip {}",
                poses.names.len() - sampled.frames,
                poses.clip
            ));
        }
        face_report["poses"] = baked;
    }
    source.morph_samples = source.pieces.iter().map(RawPiece::target_count).sum();
    source.check_morph_budget(0, 0)?;

    let head_wrinkles = textures::WrinkleSlots::discover(&plan.inventory.textures, Part::Head);
    if !plan.dna.is_empty() {
        let mut compiled_rules = Vec::new();
        let mut dna_summaries = Vec::new();
        let mut all_wrinkle_weights: BTreeMap<String, [f32; 4]> = BTreeMap::new();
        for compiled in &plan.dna {
            let bound_dna = compiled.bind(&source.rig, Some(&head_wrinkles))?;
            let room = world::visual::evaluator::MAX_EXPRESSION_RULES
                .saturating_sub(compiled_rules.len());
            let added = bound_dna.rules.len().min(room);
            compiled_rules.extend(bound_dna.rules.into_iter().take(room));
            for (shape, weights) in bound_dna.wrinkle_weights {
                let entry = all_wrinkle_weights.entry(shape).or_insert([0.; 4]);
                for k in 0..4 {
                    if weights[k].abs() > entry[k].abs() {
                        entry[k] = weights[k];
                    }
                }
            }
            let anim_drivers = bound_dna.summary["animatedMaps"]["drivers"]
                .as_u64()
                .unwrap_or(0);
            let anim_bound = bound_dna.summary["animatedMaps"]["boundDrivers"]
                .as_u64()
                .unwrap_or(0);
            let anim_suffix = if anim_drivers > 0 {
                format!(", {anim_bound}/{anim_drivers} animated wrinkle drivers")
            } else {
                String::new()
            };
            notes.mapped.insert(format!(
                "DNA {} (v{}): compiled {added} expression rules ({} PSD correctives, {} morph drives, {} joint drives{anim_suffix})",
                compiled.path,
                compiled.version,
                bound_dna.summary["psdRules"].as_u64().unwrap_or(0),
                bound_dna.summary["morphDrives"].as_u64().unwrap_or(0),
                bound_dna.summary["jointDrives"].as_u64().unwrap_or(0),
            ));
            dna_summaries.push(bound_dna.summary);
        }
        source.rig.expressions = compiled_rules;
        if !all_wrinkle_weights.is_empty() {
            for targets in source.rig.morphs.values_mut() {
                for target in targets {
                    if let Some(&w) = all_wrinkle_weights.get(&target.name) {
                        target.wrinkle = w;
                    }
                }
            }
            face_report["wrinkles"] = json!({
                "morphWeights": all_wrinkle_weights,
                "textureSlots": head_wrinkles.report_json(),
                "mapsBound": head_wrinkles.has_maps(),
            });
        }
        face_report["dna"] = json!(dna_summaries);
    }

    let (expressions, bindings, missing) = face::controls(&source.rig);
    let has_jaw_shape = expressions.get("jawOpen").is_some();
    if options.jaw_clip && !has_jaw_shape && jaw_clip(&mut source, basis)? {
        face_report["jawClip"] = json!(JAW_CLIP);
        notes.approximated.insert(format!(
            "no jaw-open shape. Clip {JAW_CLIP} rotates the jaw joint as an additive layer"
        ));
    }
    let rig = &source.rig;
    let unique = |name: &str| rig.node_index(name).map(|_| name.to_string());
    let mut roles = serde_json::Map::new();
    for (role, node) in [
        ("chest", "spine_04"),
        ("jaw", names::JAW),
        ("eye.L", names::EYE_LEFT),
        ("eye.R", names::EYE_RIGHT),
    ] {
        if let Some(name) = unique(node) {
            roles.insert(role.into(), json!(name));
        }
    }
    let body = [
        "pelvis", "spine_01", "neck_01", "head", "upperarm_l", "upperarm_r", "lowerarm_l",
        "lowerarm_r", "hand_l", "hand_r", "thigh_l", "thigh_r", "calf_l", "calf_r", "foot_l",
        "foot_r",
    ];
    let found = body.iter().filter(|n| rig.node_index(n).is_some()).count();
    if found == body.len() {
        notes.mapped.insert(format!(
            "body skeleton: all {found} joints the retargeter and locomotion index look for are present under their Unreal Engine names"
        ));
    } else if found > 0 {
        let absent = body
            .iter()
            .filter(|n| rig.node_index(n).is_none())
            .collect::<Vec<_>>();
        source.warnings.insert(format!(
            "body joints missing or repeated: {absent:?}. Supply settings.retarget.map and settings.locomotion by node"
        ));
    }
    if !merged.is_empty() {
        notes.mapped.insert(format!(
            "{} joints shared by the body and face files merged into one skeleton",
            merged.len()
        ));
    } else if matches!(
        plan.layout,
        ExportLayout::CombinedSingleFile | ExportLayout::CombinedSingleMesh
    ) {
        notes.mapped.insert(format!(
            "body and face arrived in one combined skeleton ({})",
            plan.layout.label()
        ));
    }
    if !apart.is_empty() {
        source.warnings.insert(format!(
            "{} joints share a name across files but sit at different rest positions and stay separate, for example {}. Export every part in the same pose and units",
            apart.len(),
            apart.iter().next().unwrap()
        ));
    }
    skeleton_report["nodes"] = json!(rig.nodes.len());
    skeleton_report["roles"] = Value::Object(roles.clone());
    skeleton_report["retargetMaps"] = names::retarget_maps();

    // Inspect hair cards + Alembic `.abc` grooms for structured groom readiness.
    let mut rest_pose = Pose::default();
    source.rig.sample(&source.keys, None, 0., false, &mut rest_pose);
    let scale_of = |m: &Mat4| m.determinant().abs().cbrt();
    let piece_unit = |p: &RawPiece| {
        let first = p.vertices.first().map_or(0, |v| v.joints[0] as usize);
        let joint = p
            .skin
            .and_then(|s| rest_pose.joints.get(rest_pose.starts.get(s)? + first));
        scale_of(&basis) * joint.or_else(|| rest_pose.world.get(p.node?)).map_or(1., scale_of)
    };
    let mut card_links = Vec::new();
    let default_strand_setting = strands::Setting::default();
    for (p, part) in source.pieces.iter().zip(&pieces) {
        let Some(p_kind) = *part else { continue };
        if !matches!(p_kind, Part::HairCards | Part::HairMesh) {
            continue;
        }
        let mesh_name = p
            .node
            .and_then(|n| source.rig.nodes.get(n))
            .map_or_else(|| p_kind.label().to_string(), |n| n.name.clone());
        let mat_name = material_rows
            .iter()
            .find(|m| m["part"] == p_kind.label())
            .and_then(|m| m["material"].as_str())
            .unwrap_or("hair");
        card_links.push(strands::inspect_card_piece(
            p,
            piece_unit(p),
            &default_strand_setting,
            &mesh_name,
            mat_name,
            p_kind.label(),
            0,
        ));
    }
    let (groom_report, groom_readiness) =
        strands::build_groom_report(&plan.alembic_grooms, &card_links);

    let groups = expressions.as_object().map_or(0, |o| o.len());
    if groups > 0 {
        notes.mapped.insert(format!(
            "{groups} expression groups from {} of the 52 standard face shapes",
            52 - missing.len()
        ));
    } else if face_report["jawClip"].is_null() {
        notes.dropped.insert(
            "facial expressions. The export has no standard face shapes and no pose clip to bake them from".into(),
        );
    } else {
        notes.dropped.insert(
            "facial expressions other than the jaw. The export has no standard face shapes and no pose clip to bake them from".into(),
        );
    }
    face_report["expressions"] =
        json!(expressions.as_object().map(|o| o.keys().collect::<Vec<_>>()));
    face_report["missingStandardShapes"] = json!(missing);

    for (idx, g) in plan.alembic_grooms.iter().enumerate() {
        let linked = groom_report["alembicGrooms"][idx]["fallbackCards"]["linked"]
            .as_bool()
            .unwrap_or(false);
        let readiness = groom_report["alembicGrooms"][idx]["readiness"]
            .as_str()
            .unwrap_or("unsupported");
        notes.dropped.insert(format!(
            "strand groom {} ({}, {} curves, readiness={readiness}). Direct Alembic strand rendering is not evaluated; {}",
            g.path,
            g.container,
            g.curve_count,
            if linked {
                "linked to fallback hair cards"
            } else {
                "export hair cards as a skeletal or static mesh"
            }
        ));
        if linked || g.curve_count > 0 {
            notes.mapped.insert(format!(
                "inspected groom {} ({}, {} curves, {} guide root samples, readiness={readiness})",
                g.path,
                g.container,
                g.curve_count,
                g.guide_roots.len()
            ));
        }
    }
    if !card_links.is_empty() && plan.alembic_grooms.is_empty() {
        notes.mapped.insert(format!(
            "cooked hair card groom metadata for {} mesh(es) (readiness={})",
            card_links.len(),
            groom_readiness.label()
        ));
    }

    for path in &plan.dna_skipped {
        notes.dropped.insert(format!(
            "{path}. Non-binary DNA placeholder skipped. Supply a binary MetaHuman .dna (v2.1 or v2.2+) to compile expression and wrinkle-map rules"
        ));
    }
    let mut unused = BTreeMap::<&str, usize>::new();
    let bound = material_rows
        .iter()
        .flat_map(|m| m["maps"].as_object().into_iter().flat_map(|o| o.values()))
        .filter_map(Value::as_str)
        .collect::<BTreeSet<_>>();
    for path in &plan.inventory.textures {
        if used_textures.contains(path.as_str()) || bound.contains(path.as_str()) {
            continue;
        }
        match names::texture(path) {
            names::Texture::Unused(reason) => *unused.entry(reason).or_default() += 1,
            names::Texture::Wrinkle(..) => {
                *unused
                    .entry("animated wrinkle maps need a binary .dna with AnimatedMaps or settings.materials.<name>.wrinkles")
                    .or_default() += 1;
            }
            _ => *unused.entry("no material in the import uses them").or_default() += 1,
        }
    }
    for (reason, n) in unused {
        notes.dropped.insert(format!("{n} textures: {reason}"));
    }
    for m in &material_rows {
        let part = PARTS.iter().copied().find(|p| p.label() == m["part"]);
        // Sections that were dropped are listed there, not as mapped.
        if !pieces.contains(&part) {
            continue;
        }
        let family = part
            .and_then(|p| finish(p, options.overlays))
            .flatten()
            .map_or("standard", |s| world::shading::FAMILIES[s.family as usize]);
        if m["planned"] == true && m["part"] != "other" {
            notes.mapped.insert(format!(
                "material {} as {} with the {family} family",
                m["material"].as_str().unwrap_or(""),
                m["part"].as_str().unwrap_or("")
            ));
        }
    }
    let has_bound_wrinkles = face_report
        .get("wrinkles")
        .and_then(|w| w["mapsBound"].as_bool())
        .unwrap_or(false);
    let head_note = if has_bound_wrinkles {
        "skin uses the local skin approximation with bound wrinkle normal maps, without Epic's scatter profile or peach fuzz"
    } else {
        "skin uses the local skin approximation without Epic's scatter profile, animated wrinkle maps or peach fuzz"
    };
    for (part, text) in [
        (Part::Head, head_note),
        (Part::Eye, "eyes use the eye family: the view refracts through the cornea onto the iris, centred on the texture with a radius of 0.16. Set shading.iris for another layout. The eye occlusion and lacrimal overlays are not drawn"),
        (Part::Teeth, "teeth use a partial clear coat in place of Epic's teeth shader"),
        (Part::HairCards, "hair cards use one colour from metahuman.hairColor with the hair family. Melanin, root and tip variation are not read"),
    ] {
        if pieces.contains(&Some(part)) {
            notes.approximated.insert(text.into());
        }
    }

    let levels = plan
        .levels
        .iter()
        .map(|(component, (level, reason))| {
            let row_matches = |r: &Row| {
                if plan.combined_meshes.contains(&(r.file, r.mesh)) {
                    r.part.component() == *component
                } else {
                    plan.component(r.file, r.mesh) == *component
                }
            };
            let available = plan
                .rows
                .iter()
                .filter(|r| row_matches(r))
                .map(|r| r.lod)
                .collect::<BTreeSet<_>>();
            let triangles = plan
                .rows
                .iter()
                .filter(|r| row_matches(r) && plan.included(r))
                .map(|r| r.triangles)
                .sum::<usize>();
            if available.len() > 1 && triangles > 0 {
                notes.dropped.insert(format!(
                    "{} other authored {} levels of detail. The engine builds its own coarse level from level {level}",
                    available.len() - 1,
                    component.label()
                ));
            }
            (
                component.label(),
                json!({"chosen":level,"available":available,"triangles":triangles,"reason":reason}),
            )
        })
        .collect::<BTreeMap<_, _>>();

    let mut settings = plan.file_settings(plan.order[0], attempt, &materials)?;
    for key in ["nodes", "clips"] {
        settings.as_object_mut().unwrap().remove(key);
    }
    let colors = if fbx {
        Some(vertex_colors::source(&mut source, &settings)?)
    } else {
        None
    };
    let mut package = prep::import(source, &label, &settings)?;
    if let Some(colors) = colors {
        package.report["vertexColors"] = colors;
    }

    let dcc_textures: Vec<&String> = used_textures
        .iter()
        .filter(|p| textures::is_dcc_texture_name(p))
        .collect();
    let dcc_reuse = json!({
        "dccTexturesBound": dcc_textures.len(),
        "dccTexturePaths": dcc_textures,
        "dnaFilesCompiled": plan.dna.len(),
        "wrinkleMapsBound": has_bound_wrinkles,
    });
    if !dcc_textures.is_empty() {
        notes.mapped.insert(format!(
            "reused {} MetaHuman DCC Export texture(s) paired with FBX/glTF geometry",
            dcc_textures.len()
        ));
    }

    let profile = json!({"roles":roles,"expressions":expressions});
    let mut report = json!({
        "version":1,
        "layout":plan.layout.label(),
        "detected":plan.detected,
        "files":{"read":read,
            "layout":plan.layout.label(),
            "models":plan.inventory.models.iter().map(|m| json!({"path":m.path,"meshes":m.meshes.len(),
                "joints":m.joints.len(),"clips":m.clips})).collect::<Vec<_>>(),
            "textures":plan.inventory.textures.len(),"dna":plan.inventory.dna,"grooms":plan.inventory.grooms,
            "other":plan.inventory.other.len()},
        "lod":levels,
        "skeleton":skeleton_report,
        "face":face_report,
        "materials":material_rows,
        "packedTextures":packed_reports,
        "grooms":groom_report,
        "dccReuse":dcc_reuse,
        "pieces":pieces.iter().map(|p| p.map_or("unplanned", Part::label)).collect::<Vec<_>>(),
        "mapped":notes.mapped,
        "approximated":notes.approximated,
        "dropped":notes.dropped,
        "profile":profile,
        "characterAnimation":{"face":bindings,"eyes":{"left":roles.get("eye.L"),"right":roles.get("eye.R")}},
        "licence":{"terms":[LICENCE_URL,EULA_URL],
            "note":"MetaHuman characters are Epic Games content under the Unreal Engine licence. Check the current terms before use outside Unreal Engine. The importer records no acceptance."},
    });
    if !section_splits.is_empty() {
        report["sectionSplits"] = json!(section_splits);
    }
    Ok(Built { package, report })
}

impl Source {
    /// Dropped sections may leave texture layers without a user.
    fn discard_unused_maps_after_drop(&mut self) -> Result<()> {
        let used = self
            .pieces
            .iter()
            .flat_map(|p| {
                [
                    p.material.texture,
                    p.material.emissive_map,
                    p.material.relief_map,
                    p.material.layer_map,
                    p.material.stretched_map,
                    p.material.compressed_map,
                ]
            })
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
            for index in [
                &mut p.material.texture,
                &mut p.material.emissive_map,
                &mut p.material.relief_map,
                &mut p.material.layer_map,
                &mut p.material.stretched_map,
                &mut p.material.compressed_map,
            ]
            .into_iter()
            .flatten()
            {
                *index = mapping[index];
            }
        }
        self.maps = maps;
        self.triangles = self.pieces.iter().map(|p| p.indices.len() / 3).sum();
        self.vertices = self.pieces.iter().map(|p| p.vertices.len()).sum();
        Ok(())
    }
}

/// Names of archive members the model reader does not load directly (`.dna`,
/// `.abc`, manifests, etc.).
fn aside(bytes: &[u8]) -> Vec<String> {
    if !bytes.starts_with(b"PK") {
        return vec![];
    }
    let Ok(zip) = zip::ZipArchive::new(std::io::Cursor::new(bytes)) else {
        return vec![];
    };
    zip.file_names()
        .filter(|n| !n.ends_with('/') && !n.contains("__MACOSX") && n.len() <= 512)
        .filter(|n| {
            let ext = n.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
            !["png", "jpg", "jpeg", "tga", "webp", "bin", "gltf", "glb", "fbx", "obj", "mtl"]
                .contains(&ext.as_str())
        })
        .map(str::to_string)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn read_archive_entry(
    files: &Files,
    zip: &mut Option<zip::ZipArchive<std::io::Cursor<&[u8]>>>,
    path: &str,
    limit: usize,
    kind: &str,
) -> Result<Option<Vec<u8>>> {
    if let Some(b) = files.get(path) {
        ensure!(
            b.len() <= limit,
            "MetaHuman {kind} {path} exceeds {limit} bytes"
        );
        return Ok(Some(b.clone()));
    }
    let Some(archive) = zip.as_mut() else {
        return Ok(None);
    };
    let entry = archive
        .by_name(path)
        .with_context(|| format!("missing {kind} archive entry {path}"))?;
    ensure!(
        entry.size() <= limit as u64,
        "MetaHuman {kind} {path} exceeds {limit} bytes"
    );
    let mut buf = Vec::with_capacity(entry.size() as usize);
    std::io::Read::read_to_end(
        &mut std::io::Read::take(entry, limit as u64 + 1),
        &mut buf,
    )
    .with_context(|| format!("could not read MetaHuman {kind} {path}"))?;
    ensure!(
        buf.len() <= limit,
        "MetaHuman {kind} {path} exceeds {limit} bytes"
    );
    Ok(Some(buf))
}

/// Read binary `.dna` entries from a ZIP archive (or loose files map) and
/// compile them into deterministic expression and wrinkle-map tables.
fn read_dna_entries(
    files: &Files,
    bytes: &[u8],
    paths: &[String],
) -> Result<(Vec<dna::CompiledDna>, Vec<String>)> {
    if paths.is_empty() {
        return Ok((vec![], vec![]));
    }
    let mut zip = if bytes.starts_with(b"PK") {
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()
    } else {
        None
    };
    let mut compiled = Vec::new();
    let mut skipped = Vec::new();
    for path in paths {
        let Some(raw) = read_archive_entry(files, &mut zip, path, dna::MAX_DNA_BYTES, "DNA")?
        else {
            skipped.push(path.clone());
            continue;
        };
        if dna::is_dna_binary(&raw) {
            compiled.push(dna::CompiledDna::compile(path, &raw)?);
        } else {
            skipped.push(path.clone());
        }
    }
    Ok((compiled, skipped))
}

/// Inspect `.abc` strand groom entries within strict memory bounds.
fn read_groom_entries(
    files: &Files,
    bytes: &[u8],
    paths: &[String],
) -> Vec<strands::AlembicGroomInfo> {
    if paths.is_empty() {
        return vec![];
    }
    let mut zip = if bytes.starts_with(b"PK") {
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()
    } else {
        None
    };
    let mut out = Vec::with_capacity(paths.len());
    for path in paths {
        match read_archive_entry(files, &mut zip, path, strands::MAX_GROOM_BYTES, "groom") {
            Ok(Some(raw)) => out.push(strands::inspect_alembic(path, &raw)),
            Ok(None) => {
                let mut info = strands::inspect_alembic(path, &[]);
                info.issues = vec!["groom archive entry could not be read".into()];
                out.push(info);
            }
            Err(err) => {
                let mut info = strands::inspect_alembic(path, &[]);
                info.container = "oversized".into();
                info.issues = vec![err.to_string()];
                out.push(info);
            }
        }
    }
    out
}

/// Build a structured diagnostic message for a geometry-less MetaHuman DCC
/// Export ZIP (containing `.dna` and/or DCC PNG textures without FBX/glTF meshes).
fn dcc_geometryless_diagnostic(file: &str, files: &Files, bytes: &[u8], aside: &[String]) -> String {
    let mut dna_paths: Vec<String> = files
        .keys()
        .chain(aside.iter())
        .filter(|p| p.to_ascii_lowercase().ends_with(".dna"))
        .cloned()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    dna_paths.sort();

    let mut zip = if bytes.starts_with(b"PK") {
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).ok()
    } else {
        None
    };
    let mut dna_details = Vec::new();
    for path in &dna_paths {
        match read_archive_entry(files, &mut zip, path, dna::MAX_DNA_BYTES, "DNA") {
            Ok(Some(raw)) if dna::is_dna_binary(&raw) => {
                match dna::CompiledDna::compile(path, &raw) {
                    Ok(c) => dna_details.push(json!({
                        "path": path,
                        "binary": true,
                        "version": c.version,
                        "character": c.character,
                        "rawControls": c.raw_controls,
                        "psdCount": c.psd_count,
                        "animatedMapDrivers": c.animated_map_drivers.len(),
                        "reusable": true,
                    })),
                    Err(e) => dna_details.push(json!({
                        "path": path,
                        "binary": true,
                        "reusable": false,
                        "error": e.to_string(),
                    })),
                }
            }
            _ => dna_details.push(json!({
                "path": path,
                "binary": false,
                "reusable": false,
            })),
        }
    }

    let mut matched_textures = BTreeMap::<String, usize>::new();
    let mut packed_textures = Vec::new();
    let mut wrinkle_textures = Vec::new();
    let mut total_textures = 0usize;
    for path in files.keys() {
        let ext = path.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "tga" | "webp") {
            continue;
        }
        total_textures += 1;
        match names::texture(path) {
            names::Texture::Map(part, role) => {
                *matched_textures
                    .entry(format!("{}.{}", part.label(), role.key()))
                    .or_default() += 1;
            }
            names::Texture::Packed(part, layout) => {
                packed_textures.push(format!("{}:{} ({})", part.label(), layout.label(), path));
            }
            names::Texture::Wrinkle(part, role) => {
                wrinkle_textures.push(format!("{}:{} ({})", part.label(), role.key(), path));
            }
            names::Texture::Unused(_) | names::Texture::Unknown => {}
        }
    }
    let grooms: Vec<&String> = aside
        .iter()
        .filter(|p| p.to_ascii_lowercase().ends_with(".abc"))
        .collect();
    let diag = json!({
        "kind": "metahuman-dcc-no-geometry",
        "archive": file,
        "dna": dna_details,
        "textures": {
            "total": total_textures,
            "reusableMaps": matched_textures,
            "packedTextures": packed_textures,
            "wrinkleMaps": wrinkle_textures,
        },
        "grooms": grooms,
        "action": "Keep the binary .dna files and DCC PNG textures in this ZIP and add the skeletal mesh FBX/glTF exports (SKM_*_BodyMesh.fbx + SKM_*_FaceMesh.fbx or a combined full-body FBX from Unreal Engine Geometry Export).",
    });
    format!(
        "{file} is a geometry-less MetaHuman DCC export (no FBX, GLB or glTF meshes found; detected {} DNA file(s) and {total_textures} texture(s)). Keep these DNA files and DCC PNG textures and add the exported Unreal Engine FBX skeletal meshes to the ZIP. See docs/metahuman.md. Diagnostic: {diag}",
        dna_paths.len()
    )
}

/// `None` leaves the archive to the ordinary single-model import.
pub(super) fn convert_with_limit(files: &Files, bytes: &[u8], file: &str, settings: &Value, max_file_bytes: u64) -> Result<Option<Package>> {
    let max_mib = (max_file_bytes as f64) / (1024. * 1024.);
    let aside = aside(bytes);
    let options = match settings.get("metahuman") {
        Some(Value::Bool(false)) => return Ok(None),
        None if !hinted(files) => {
            let model = files.keys().any(|k| {
                let lower = k.to_ascii_lowercase();
                [".fbx", ".glb", ".gltf", ".obj"].iter().any(|e| lower.ends_with(e))
            });
            let has_dna = aside.iter().any(|p| p.to_ascii_lowercase().ends_with(".dna"))
                || files.keys().any(|p| p.to_ascii_lowercase().ends_with(".dna"));
            if !model && has_dna {
                bail!("{}", dcc_geometryless_diagnostic(file, files, bytes, &aside));
            }
            return Ok(None);
        }
        None | Some(Value::Bool(true)) => Options {
            budget: max_mib,
            ..Options::default()
        },
        Some(v) => {
            ensure!(v.is_object(), "metahuman must be true, false or an object");
            let mut opts = serde_json::from_value::<Options>(v.clone()).context(
                "metahuman accepts lod, hair, faceJoints, shapes, poses, textureEdge, budgetMiB, hairColor, overlays and jawClip",
            )?;
            if v.get("budgetMiB").is_none() {
                opts.budget = max_mib;
            }
            opts
        }
    };
    options.validate_with_max(max_mib)?;
    let forced = settings.get("metahuman").is_some();
    let single;
    let files = if let Some(name) = settings.opt("file") {
        ensure!(
            files.contains_key(name),
            "model file {name} is missing. Use a path in the archive"
        );
        let model = |k: &str| {
            let lower = k.to_ascii_lowercase();
            lower.ends_with(".fbx") || lower.ends_with(".glb") || lower.ends_with(".gltf")
        };
        single = files
            .iter()
            .filter(|(k, _)| !model(k) || k.as_str() == name)
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect::<Files>();
        &single
    } else {
        files
    };
    let mut inventory = Inventory::read(files)?;
    for path in &aside {
        match path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
            "dna" => inventory.dna.push(path.clone()),
            "abc" => inventory.grooms.push(path.clone()),
            _ => inventory.other.push(path.clone()),
        }
    }
    let detected = evidence(&inventory);
    if detected.is_empty() && !forced {
        return Ok(None);
    }
    if inventory.models.is_empty() {
        bail!("{}", dcc_geometryless_diagnostic(file, files, bytes, &aside));
    }
    let (compiled_dna, dna_skipped) = read_dna_entries(files, bytes, &inventory.dna)?;
    let alembic_grooms = read_groom_entries(files, bytes, &inventory.grooms);
    let plan = Plan::new(
        files,
        settings,
        options,
        inventory,
        detected,
        compiled_dna,
        dna_skipped,
        alembic_grooms,
    )?;
    let triangles = settings.int("triangles", 32_000)? as usize;
    let mut attempt = Attempt {
        head: plan.options.texture_edge,
        body: plan.options.texture_edge.min(1024),
        triangles,
        coarse: settings.int("coarseTriangles", (triangles / 12).clamp(64, 2400) as u32)? as usize,
    };
    let limit = (plan.options.budget * 1024. * 1024.) as usize;
    let mut steps = vec![];
    loop {
        let mut built = build(&plan, attempt)?;
        let bytes = built.package.encode()?.len();
        if bytes <= limit {
            let mut report = built.report;
            report["budget"] = json!({"limitBytes":limit,"bytes":bytes,"steps":steps,
                "triangles":attempt.triangles,"coarseTriangles":attempt.coarse,
                "headTextureEdge":attempt.head,"bodyTextureEdge":attempt.body});
            if !steps.is_empty() {
                let list = report["approximated"].as_array_mut().unwrap();
                list.push(json!(format!(
                    "{} reductions to fit {:.1} MiB. See budget.steps",
                    steps.len(),
                    plan.options.budget
                )));
            }
            built.package.report["metahuman"] = report;
            return Ok(Some(built.package));
        }
        let before = attempt;
        let change = if attempt.head > 512 {
            attempt.head /= 2;
            format!("head textures to {} pixels", attempt.head)
        } else if attempt.body > 512 {
            attempt.body /= 2;
            format!("body textures to {} pixels", attempt.body)
        } else if attempt.triangles > 2_000 {
            attempt.triangles = attempt.triangles * 3 / 4;
            attempt.coarse = (attempt.coarse * 3 / 4).max(64);
            format!(
                "triangles to {} fine and {} coarse",
                attempt.triangles, attempt.coarse
            )
        } else {
            bail!(
                "MetaHuman import is {bytes} bytes at the smallest textures and {} triangles, over the {limit} byte budget. Import fewer parts or disable morphs",
                before.triangles
            );
        };
        steps.push(json!({"bytes":bytes,"change":change}));
        ensure!(steps.len() <= 24, "MetaHuman budget reduction did not converge");
    }
}
