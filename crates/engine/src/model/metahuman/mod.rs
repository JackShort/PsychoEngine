//! MetaHuman character exports. A character arrives as separate body and
//! face meshes with authored levels of detail, a face skeleton of several
//! hundred joints and textures that no file links to a material. This module
//! plans one import from that folder, compiles any binary `.dna` behavior
//! tables into deterministic expression rules in pure Rust, and reports what
//! it could not carry over.
use super::*;
use serde::Deserialize;
use world::shading::{Family, Shading};

mod dna;
mod face;
mod names;
mod scan;
mod skeleton;
#[cfg(test)]
mod fbx_writer;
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
    fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.hair.as_str(), "cards" | "none")
                && matches!(self.face_joints.as_str(), "driven" | "all")
                && matches!(self.shapes.as_str(), "auto" | "all" | "none"),
            "metahuman accepts hair cards or none, faceJoints driven or all, shapes auto, all or none"
        );
        ensure!(
            matches!(self.texture_edge, 512 | 1024 | 2048)
                && self.budget > 0.
                && self.budget <= 24.
                && world::valid_color(&self.hair_color),
            "metahuman accepts textureEdge 512, 1024 or 2048, budgetMiB up to 24 and hairColor as #RRGGBB"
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

struct Plan<'a> {
    files: &'a Files,
    settings: &'a Value,
    options: Options,
    inventory: Inventory,
    detected: Vec<String>,
    rows: Vec<Row>,
    /// Chosen level and the reason, by component.
    levels: BTreeMap<Component, (usize, String)>,
    manual: bool,
    order: Vec<usize>,
    poses: Option<face::Poses>,
    dna: Vec<dna::CompiledDna>,
    dna_skipped: Vec<String>,
}

fn tag(part: Part) -> Shading {
    let k = PARTS.iter().position(|p| *p == part).unwrap();
    Shading {
        family: Family::Glass,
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
    fn new(
        files: &'a Files,
        settings: &'a Value,
        options: Options,
        inventory: Inventory,
        detected: Vec<String>,
        dna: Vec<dna::CompiledDna>,
        dna_skipped: Vec<String>,
    ) -> Result<Self> {
        let mut plan = Self {
            files,
            settings,
            options,
            inventory,
            detected,
            rows: vec![],
            levels: BTreeMap::new(),
            manual: ["nodes", "excludeNodes", "allNodes"]
                .iter()
                .any(|k| settings.get(*k).is_some()),
            order: vec![],
            poses: None,
            dna,
            dna_skipped,
        };
        for (file, model) in plan.inventory.models.iter().enumerate() {
            for (mesh, info) in model.meshes.iter().enumerate() {
                let lod = names::lod(&info.name)
                    .or_else(|| info.ancestors.iter().find_map(|a| names::lod(a)))
                    .or(info.group_slot)
                    .unwrap_or(0);
                for s in &info.sections {
                    plan.rows.push(Row {
                        file,
                        mesh,
                        material: s.material.clone(),
                        part: names::part(&info.name, &s.material),
                        lod,
                        triangles: s.triangles,
                    });
                }
            }
        }
        ensure!(
            !plan.rows.is_empty(),
            "no mesh geometry in the MetaHuman export. Export the face and body skeletal meshes as FBX"
        );
        plan.choose_levels()?;
        // Read the body first, so the face skeleton folds into it.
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
        Ok(plan)
    }

    /// The component of a mesh node is that of its largest section.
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
        for r in &self.rows {
            *sizes
                .entry(self.component(r.file, r.mesh))
                .or_default()
                .entry(r.lod)
                .or_default() += r.triangles;
        }
        let weight = |c: Component| match c {
            Component::Face => 0.45,
            Component::Body => 0.4,
            Component::Hair => 0.1,
            Component::Other => 0.05,
        };
        let total = sizes.keys().map(|c| weight(*c)).sum::<f64>();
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
                (level, if level == want {
                    "requested in metahuman.lod".to_string()
                } else {
                    format!("level {want} is not in the export")
                })
            } else {
                // The coarsest authored level that still has the triangles
                // this component may keep, so the simplifier does least.
                let level = levels
                    .iter()
                    .rev()
                    .find(|(_, n)| **n >= target)
                    .map_or(finest, |(l, _)| *l);
                (level, format!("coarsest authored level with at least {target} triangles"))
            };
            self.levels.insert(component, (level, reason));
        }
        Ok(())
    }

    fn included(&self, row: &Row) -> bool {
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

    /// Material overrides by source name. Anything the caller set wins.
    fn materials(&self, attempt: Attempt, report: &mut Vec<Value>, notes: &mut Notes) -> Value {
        let mut out = self.settings["materials"].clone();
        if !out.is_object() {
            out = json!({});
        }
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
            let mut entry = user.clone();
            let mut maps = serde_json::Map::new();
            let source = match row.part {
                Part::Cartilage => Part::Head,
                Part::HairMesh => Part::HairCards,
                p => p,
            };
            let cutout = matches!(row.part, Part::Eyelashes | Part::HairCards);
            for role in [Role::Color, Role::Normal, Role::Roughness, Role::Occlusion, Role::Alpha] {
                if (role == Role::Alpha) != (cutout && role == Role::Alpha)
                    || row.part == Part::Cartilage
                    || user.get(role.key()).is_some()
                    || self.settings["maps"].get(role.key()).is_some()
                {
                    continue;
                }
                if let Some((path, candidates)) = self.texture(source, role) {
                    entry[role.key()] = json!(path);
                    maps.insert(role.key().into(), json!(path));
                    if candidates > 1 {
                        notes.approximated.insert(format!(
                            "{candidates} textures match the {} {} map. {path} was used",
                            source.label(),
                            role.key()
                        ));
                    }
                }
            }
            let edge = match row.part {
                Part::Head => attempt.head,
                Part::Body => attempt.body,
                _ => 512,
            };
            if edge > 512 && user.get("textureEdge").is_none() && self.settings.get("textureEdge").is_none() {
                entry["textureEdge"] = json!(edge);
            }
            let tagged = user.get("shading").is_none() && self.settings.get("shading").is_none();
            if tagged {
                entry["shading"] = json!(tag(row.part));
            }
            out[&row.material] = entry;
            report.push(json!({"material":row.material,"part":row.part.label(),"maps":maps,
                "textureEdge":edge,"planned":tagged}));
        }
        out
    }
}

#[derive(Default)]
struct Notes {
    mapped: BTreeSet<String>,
    approximated: BTreeSet<String>,
    dropped: BTreeSet<String>,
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
    if !opened.is_finite() || source.keys.len() >= MAX_KEYS || rig.clips.len() >= 255 {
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
    let mut material_rows = vec![];
    let materials = plan.materials(attempt, &mut material_rows, &mut notes);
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
            if info.over_four > 0 {
                notes.approximated.insert(format!(
                    "{} of {} vertices on {} have up to {} skin influences. The four strongest are kept",
                    info.over_four, info.vertices, info.name, info.max_influences
                ));
            }
        }
        let first = source.rig.nodes.len();
        source.morph_keep = Some(keep);
        if model.path.to_ascii_lowercase().ends_with(".fbx") {
            fbx = true;
            source.read_fbx(plan.files, &model.path, &settings)?;
        } else {
            source.read_gltf(plan.files, &model.path, &settings)?;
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
    source.discard_unused_maps_after_drop()?;
    let basis = source.fits(&plan.file_settings(plan.order[0], attempt, &materials)?)?.0;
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
    if options.face_joints == "driven" {
        let mut keep: BTreeSet<String> = [names::JAW, names::EYE_LEFT, names::EYE_RIGHT]
            .map(String::from)
            .into_iter()
            .collect();
        for name in dna_joints.iter().take(dna::MAX_DNA_FACIAL_JOINTS) {
            keep.insert(name.clone());
        }
        let folded = skeleton::collapse(&mut source, &keep)?;
        if folded.facial > 0 {
            skeleton_report["facialJoints"] = json!(folded.facial);
            skeleton_report["keptFacial"] = json!(folded.kept.iter().take(64).collect::<Vec<_>>());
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
    if !plan.dna.is_empty() {
        let mut compiled_rules = Vec::new();
        let mut dna_summaries = Vec::new();
        for compiled in &plan.dna {
            let (rules, summary) = compiled.bind(&source.rig)?;
            let room = world::visual::evaluator::MAX_EXPRESSION_RULES
                .saturating_sub(compiled_rules.len());
            let added = rules.len().min(room);
            compiled_rules.extend(rules.into_iter().take(room));
            notes.mapped.insert(format!(
                "DNA {} (v{}): compiled {added} expression rules ({} PSD correctives, {} morph drives, {} joint drives)",
                compiled.path,
                compiled.version,
                summary["psdRules"].as_u64().unwrap_or(0),
                summary["morphDrives"].as_u64().unwrap_or(0),
                summary["jointDrives"].as_u64().unwrap_or(0),
            ));
            dna_summaries.push(summary);
        }
        source.rig.expressions = compiled_rules;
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
    let body = ["pelvis", "spine_01", "neck_01", "head", "upperarm_l", "upperarm_r", "lowerarm_l",
        "lowerarm_r", "hand_l", "hand_r", "thigh_l", "thigh_r", "calf_l", "calf_r", "foot_l", "foot_r"];
    let found = body.iter().filter(|n| rig.node_index(n).is_some()).count();
    if found == body.len() {
        notes.mapped.insert(format!(
            "body skeleton: all {found} joints the retargeter and locomotion index look for are present under their Unreal Engine names"
        ));
    } else if found > 0 {
        let absent = body.iter().filter(|n| rig.node_index(n).is_none()).collect::<Vec<_>>();
        source.warnings.insert(format!(
            "body joints missing or repeated: {absent:?}. Supply settings.retarget.map and settings.locomotion by node"
        ));
    }
    if !merged.is_empty() {
        notes.mapped.insert(format!(
            "{} joints shared by the body and face files merged into one skeleton",
            merged.len()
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
    face_report["expressions"] = json!(expressions.as_object().map(|o| o.keys().collect::<Vec<_>>()));
    face_report["missingStandardShapes"] = json!(missing);
    for path in &plan.inventory.grooms {
        notes.dropped.insert(format!(
            "strand groom {path}. Strand hair is not supported. Export hair cards as a skeletal or static mesh"
        ));
    }
    for path in &plan.dna_skipped {
        notes.dropped.insert(format!(
            "{path}. DNA files are not read. Rig logic, joint-driven expressions and corrective shapes stay in Unreal Engine"
        ));
    }
    let mut unused = BTreeMap::<&str, usize>::new();
    let bound = material_rows
        .iter()
        .flat_map(|m| m["maps"].as_object().into_iter().flat_map(|o| o.values()))
        .filter_map(Value::as_str)
        .collect::<BTreeSet<_>>();
    for path in &plan.inventory.textures {
        match names::texture(path) {
            names::Texture::Unused(reason) => *unused.entry(reason).or_default() += 1,
            names::Texture::Map(..) if bound.contains(path.as_str()) => {}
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
    for (part, text) in [
        (Part::Head, "skin uses the local skin approximation without Epic's scatter profile, animated wrinkle maps or peach fuzz"),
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
            let available = plan
                .rows
                .iter()
                .filter(|r| plan.component(r.file, r.mesh) == *component)
                .map(|r| r.lod)
                .collect::<BTreeSet<_>>();
            let triangles = plan
                .rows
                .iter()
                .filter(|r| plan.component(r.file, r.mesh) == *component && plan.included(r))
                .map(|r| r.triangles)
                .sum::<usize>();
            if available.len() > 1 && triangles > 0 {
                notes.dropped.insert(format!(
                    "{} other authored {} levels of detail. The engine builds its own coarse level from level {level}",
                    available.len() - 1,
                    component.label()
                ));
            }
            (component.label(), json!({"chosen":level,"available":available,"triangles":triangles,"reason":reason}))
        })
        .collect::<BTreeMap<_, _>>();
    let label = read.first().cloned().unwrap_or_default();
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
    let profile = json!({"roles":roles,"expressions":expressions});
    let report = json!({
        "version":1,
        "detected":plan.detected,
        "files":{"read":read,
            "models":plan.inventory.models.iter().map(|m| json!({"path":m.path,"meshes":m.meshes.len(),
                "joints":m.joints.len(),"clips":m.clips})).collect::<Vec<_>>(),
            "textures":plan.inventory.textures.len(),"dna":plan.inventory.dna,"grooms":plan.inventory.grooms,
            "other":plan.inventory.other.len()},
        "lod":levels,
        "skeleton":skeleton_report,
        "face":face_report,
        "materials":material_rows,
        "pieces":pieces.iter().map(|p| p.map_or("unplanned", Part::label)).collect::<Vec<_>>(),
        "mapped":notes.mapped,
        "approximated":notes.approximated,
        "dropped":notes.dropped,
        "profile":profile,
        "characterAnimation":{"face":bindings,"eyes":{"left":roles.get("eye.L"),"right":roles.get("eye.R")}},
        "licence":{"terms":[LICENCE_URL,EULA_URL],
            "note":"MetaHuman characters are Epic Games content under the Unreal Engine licence. Check the current terms before use outside Unreal Engine. The importer records no acceptance."},
    });
    Ok(Built { package, report })
}

impl Source {
    /// Dropped sections may leave texture layers without a user.
    fn discard_unused_maps_after_drop(&mut self) -> Result<()> {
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
                *index = mapping[index];
            }
        }
        self.maps = maps;
        self.triangles = self.pieces.iter().map(|p| p.indices.len() / 3).sum();
        self.vertices = self.pieces.iter().map(|p| p.vertices.len()).sum();
        Ok(())
    }
}

/// Names of archive members the model reader does not load. Strand grooms
/// and DNA files are only reported, so their bytes are never read.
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

/// Read binary `.dna` entries from a ZIP archive (or loose files map) and
/// compile them into deterministic expression tables. Non-binary placeholders
/// (not starting with `b"DNA"`) are listed as skipped rather than failing import.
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
        let raw = if let Some(b) = files.get(path) {
            ensure!(
                b.len() <= dna::MAX_DNA_BYTES,
                "MetaHuman DNA {path} exceeds {} bytes",
                dna::MAX_DNA_BYTES
            );
            b.clone()
        } else if let Some(archive) = zip.as_mut() {
            let entry = archive
                .by_name(path)
                .with_context(|| format!("missing DNA archive entry {path}"))?;
            ensure!(
                entry.size() <= dna::MAX_DNA_BYTES as u64,
                "MetaHuman DNA {path} exceeds {} bytes",
                dna::MAX_DNA_BYTES
            );
            let mut buf = Vec::with_capacity(entry.size() as usize);
            std::io::Read::read_to_end(
                &mut std::io::Read::take(entry, dna::MAX_DNA_BYTES as u64 + 1),
                &mut buf,
            )
            .with_context(|| format!("could not read MetaHuman DNA {path}"))?;
            ensure!(
                buf.len() <= dna::MAX_DNA_BYTES,
                "MetaHuman DNA {path} exceeds {} bytes",
                dna::MAX_DNA_BYTES
            );
            buf
        } else {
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

/// `None` leaves the archive to the ordinary single-model import.
pub(super) fn convert(files: &Files, bytes: &[u8], file: &str, settings: &Value) -> Result<Option<Package>> {
    let aside = aside(bytes);
    let options = match settings.get("metahuman") {
        Some(Value::Bool(false)) => return Ok(None),
        None if !hinted(files) => {
            let model = files.keys().any(|k| {
                let lower = k.to_ascii_lowercase();
                [".fbx", ".glb", ".gltf", ".obj"].iter().any(|e| lower.ends_with(e))
            });
            ensure!(
                model || !aside.iter().any(|p| p.to_ascii_lowercase().ends_with(".dna")),
                "{file} holds MetaHuman DNA files and no model. A DCC export is not read. Export the face and body skeletal meshes from Unreal Engine as FBX. See docs/metahuman.md"
            );
            return Ok(None);
        }
        None | Some(Value::Bool(true)) => Options::default(),
        Some(v) => {
            ensure!(v.is_object(), "metahuman must be true, false or an object");
            serde_json::from_value::<Options>(v.clone()).context(
                "metahuman accepts lod, hair, faceJoints, shapes, poses, textureEdge, budgetMiB, hairColor, overlays and jawClip",
            )?
        }
    };
    options.validate()?;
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
    for path in aside {
        match path.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
            "dna" => inventory.dna.push(path),
            "abc" => inventory.grooms.push(path),
            _ => inventory.other.push(path),
        }
    }
    let detected = evidence(&inventory);
    if detected.is_empty() && !forced {
        return Ok(None);
    }
    ensure!(
        !inventory.models.is_empty(),
        "no FBX, GLB or glTF model in {file}. A MetaHuman DCC export holds DNA files, which are not read. Export the skeletal meshes from Unreal Engine as FBX"
    );
    let (compiled_dna, dna_skipped) = read_dna_entries(files, bytes, &inventory.dna)?;
    let plan = Plan::new(
        files,
        settings,
        options,
        inventory,
        detected,
        compiled_dna,
        dna_skipped,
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
            format!("triangles to {} fine and {} coarse", attempt.triangles, attempt.coarse)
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
