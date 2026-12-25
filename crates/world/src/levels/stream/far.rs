//! Visual-only data for streamed worlds. A catalogue page covers 16 x 16
//! cells with far terrain heights on a coarse lattice and a few stand-in
//! boxes per cell. A cell package lists every visual of one cell. Both are
//! pure functions of the catalog and never enter simulation state, so the
//! player can draw whatever has arrived and skip the rest.
use super::*;
use glam::{Mat3, Quat, Vec3};
use window::{noise, rgb};

/// Cells per catalogue page edge.
pub const PAGE: i32 = 16;
/// Stand-in boxes kept per cell in a page.
pub const PROXIES: usize = 6;
/// Far terrain samples per cell edge in a page.
pub const FAR_SAMPLES: u32 = 4;
/// Floats per proxy: kind, centre, half extents, rotation, rgb.
pub const STRIDE: usize = 12;

fn is_all_sections(mask: &u32) -> bool {
    *mask == u32::MAX
}

/// Structured visual entry in a cell package for model, material, and HLOD rendering.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VisualRef {
    pub entity: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub actor: Option<String>,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset_digest: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material_digest: Option<String>,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub bounds_half: [f32; 3],
    pub color: String,
    pub roughness: f32,
    pub metallic: f32,
    pub emission: f32,
    pub opacity: f32,
    pub casts_shadow: bool,
    #[serde(skip_serializing_if = "is_all_sections")]
    pub section_mask: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    pub static_placement: bool,
    pub lod_radius: f32,
}

/// Asset summary referenced by visuals in a cell package.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetRef {
    pub role: &'static str,
    pub format: String,
    pub digest: String,
    pub instances: u32,
}

/// Spatial HLOD cluster of static visuals inside a cell (cell-local metres).
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HlodCluster {
    pub id: String,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    pub center: [f32; 3],
    pub radius: f32,
    pub visual_count: u32,
    pub model_count: u32,
    pub assets: Vec<String>,
    pub dominant_color: String,
}

/// Cell-level HLOD metadata for far-field and GPU model/HLOD streaming.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HlodSummary {
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    pub radius: f32,
    pub static_visuals: u32,
    pub dynamic_visuals: u32,
    pub model_visuals: u32,
    pub clusters: Vec<HlodCluster>,
}

fn safe_quat(r: [f32; 4]) -> Quat {
    let q = Quat::from_array(r);
    if q.is_finite() && q.length_squared() > 1e-8 {
        q.normalize()
    } else {
        Quat::IDENTITY
    }
}

fn round3(v: [f32; 3]) -> [f32; 3] {
    [round(v[0]), round(v[1]), round(v[2])]
}

fn round4(v: [f32; 4]) -> [f32; 4] {
    [round(v[0]), round(v[1]), round(v[2]), round(v[3])]
}

fn rotated_half_extents(rot: Quat, half: Vec3) -> Vec3 {
    let m = Mat3::from_quat(rot);
    let ax = m.x_axis.abs();
    let ay = m.y_axis.abs();
    let az = m.z_axis.abs();
    Vec3::new(
        ax.x * half.x + ay.x * half.y + az.x * half.z,
        ax.y * half.x + ay.y * half.y + az.y * half.z,
        ax.z * half.x + ay.z * half.y + az.z * half.z,
    )
}

fn record_asset(
    w: &World,
    assets: &mut Map<String, AssetRef>,
    id: &str,
    role: &'static str,
) -> Option<String> {
    let (format, digest) = if let Some(info) = w.project.assets.get(id) {
        (info.format.clone(), info.digest.clone())
    } else if role == "material"
        && let Some(resolved) = crate::materials::resolve(&w.project, id)
    {
        let fmt = if resolved.instance.is_some() {
            "materialInstance"
        } else {
            "material"
        };
        let funcs: Vec<(&str, Option<&crate::materials::MaterialFunction>)> = resolved
            .master
            .functions
            .iter()
            .map(|f| (f.as_str(), w.project.material_functions.get(f)))
            .collect();
        (
            fmt.to_string(),
            crate::fingerprint(&(resolved.master, resolved.instance, funcs)),
        )
    } else {
        (String::new(), String::new())
    };
    let entry = assets.entry(id.to_string()).or_insert_with(|| AssetRef {
        role,
        format,
        digest: digest.clone(),
        instances: 0,
    });
    entry.instances = entry.instances.saturating_add(1);
    (!digest.is_empty()).then_some(digest)
}

#[allow(clippy::too_many_arguments)]
fn collect_visual_tree(
    w: &World,
    entity_id: &str,
    actor: Option<&str>,
    parent_at: Vec3,
    parent_rot: Quat,
    parent_scale: Vec3,
    v: &crate::Visual,
    out: &mut Vec<VisualRef>,
    assets: &mut Map<String, AssetRef>,
) {
    // The boxes of far cells cast no shadows, so a piece that is only a caster has nothing to draw.
    if !v.visible || v.shadow_only {
        return;
    }
    let v_rot = safe_quat(v.rotation);
    let v_scale = Vec3::from_array(v.scale);
    let at = parent_at + parent_rot * (parent_scale * Vec3::from_array(v.translation));
    let rot = (parent_rot * v_rot).normalize();
    let scale = parent_scale * v_scale;

    if v.kind != "group" || v.asset.is_some() {
        let half = (Vec3::from_array(v.size) * scale * 0.5).abs();
        let asset_digest = v
            .asset
            .as_deref()
            .and_then(|id| record_asset(w, assets, id, "model"));
        let material_digest = v
            .material
            .as_deref()
            .and_then(|id| record_asset(w, assets, id, "material"));
        for mat_id in v.materials.values() {
            record_asset(w, assets, mat_id, "material");
        }
        out.push(VisualRef {
            entity: entity_id.to_string(),
            actor: actor.map(str::to_string),
            kind: v.kind.clone(),
            asset: v.asset.clone(),
            asset_digest,
            material: v.material.clone(),
            material_digest,
            translation: round3(at.to_array()),
            rotation: round4(rot.to_array()),
            scale: round3(scale.to_array()),
            bounds_half: round3(half.to_array()),
            color: v.color.clone(),
            roughness: round(v.roughness),
            metallic: round(v.metallic),
            emission: round(v.emission),
            opacity: round(v.opacity),
            casts_shadow: v.casts_shadow,
            section_mask: v.section_mask,
            clip: v.clip.clone(),
            static_placement: actor.is_none(),
            lod_radius: round(half.length()),
        });
    }
    for part in &v.parts {
        collect_visual_tree(w, entity_id, actor, at, rot, scale, part, out, assets);
    }
}

/// Structured visuals, resolved asset references, and spatial HLOD clusters for a cell.
pub fn visuals(w: &World, content: &Content) -> (Vec<VisualRef>, Map<String, AssetRef>, HlodSummary) {
    let mut out = Vec::new();
    let mut assets = Map::new();
    for &(i, end) in &content.trees {
        let tree = &content.entities[i..end];
        let actor = super::world::mobile(&tree[0].components).then_some(tree[0].id.as_str());
        let mut frames: Vec<(Vec3, Quat, Vec3)> = Vec::with_capacity(tree.len());
        for e in tree {
            let t = &e.components.transform;
            let local_t = Vec3::from_array(t.translation);
            let local_r = safe_quat(t.rotation);
            let local_s = Vec3::from_array(t.scale);
            let parent = e
                .parent
                .as_ref()
                .and_then(|p| tree.iter().position(|x| &x.id == p))
                .map(|k| frames[k]);
            let (at, rot, scale) = match parent {
                Some((pa, pr, ps)) => (pa + pr * (ps * local_t), (pr * local_r).normalize(), ps * local_s),
                None => {
                    let mut a = local_t;
                    a.y += content.ground.height(a.x, a.z);
                    (a, local_r, local_s)
                }
            };
            frames.push((at, rot, scale));
            if let Some(v) = &e.components.visual {
                collect_visual_tree(w, &e.id, actor, at, rot, scale, v, &mut out, &mut assets);
            }
            if let Some(prop) = &e.components.prop {
                let half = (Vec3::from_array(prop.size) * scale * 0.5).abs();
                let asset_digest = prop
                    .asset
                    .as_deref()
                    .and_then(|id| record_asset(w, &mut assets, id, "model"));
                out.push(VisualRef {
                    entity: e.id.clone(),
                    actor: actor.map(str::to_string),
                    kind: prop.kind.clone(),
                    asset: prop.asset.clone(),
                    asset_digest,
                    material: None,
                    material_digest: None,
                    translation: round3(at.to_array()),
                    rotation: round4(rot.to_array()),
                    scale: round3(scale.to_array()),
                    bounds_half: round3(half.to_array()),
                    color: prop.tint.clone(),
                    roughness: round(prop.roughness),
                    metallic: round(prop.metallic),
                    emission: 0.,
                    opacity: 1.,
                    casts_shadow: prop.casts_shadow,
                    section_mask: u32::MAX,
                    clip: None,
                    static_placement: actor.is_none(),
                    lod_radius: round(half.length()),
                });
            }
        }
    }

    let mut static_visuals = 0u32;
    let mut dynamic_visuals = 0u32;
    let mut model_visuals = 0u32;
    let mut all_min = Vec3::splat(f32::INFINITY);
    let mut all_max = Vec3::splat(f32::NEG_INFINITY);

    #[derive(Default)]
    struct Bucket {
        min: Vec3,
        max: Vec3,
        count: u32,
        models: u32,
        assets: Set<String>,
        best_vol: f32,
        color: String,
    }
    let mut buckets: [Option<Bucket>; 4] = [None, None, None, None];

    for v in &out {
        let is_model = v.asset.is_some() || v.kind == "model";
        if is_model {
            model_visuals += 1;
        }
        if !v.static_placement {
            dynamic_visuals += 1;
            continue;
        }
        static_visuals += 1;
        let center = Vec3::from_array(v.translation);
        let ext = rotated_half_extents(safe_quat(v.rotation), Vec3::from_array(v.bounds_half));
        let vmin = center - ext;
        let vmax = center + ext;
        all_min = all_min.min(vmin);
        all_max = all_max.max(vmax);
        let q = usize::from(center.x >= 0.) | (usize::from(center.z >= 0.) << 1);
        let vol = (v.bounds_half[0] * v.bounds_half[1] * v.bounds_half[2]).max(0.);
        let bucket = buckets[q].get_or_insert_with(|| Bucket {
            min: Vec3::splat(f32::INFINITY),
            max: Vec3::splat(f32::NEG_INFINITY),
            count: 0,
            models: 0,
            assets: Set::new(),
            best_vol: -1.,
            color: v.color.clone(),
        });
        bucket.min = bucket.min.min(vmin);
        bucket.max = bucket.max.max(vmax);
        bucket.count += 1;
        if is_model {
            bucket.models += 1;
        }
        if let Some(id) = &v.asset {
            bucket.assets.insert(id.clone());
        }
        if vol > bucket.best_vol {
            bucket.best_vol = vol;
            bucket.color = v.color.clone();
        }
    }

    let mut clusters = Vec::new();
    for (q, slot) in buckets.into_iter().enumerate() {
        let Some(b) = slot else { continue };
        let center = (b.min + b.max) * 0.5;
        let radius = ((b.max - b.min) * 0.5).length();
        clusters.push(HlodCluster {
            id: format!("q{q}"),
            bounds_min: round3(b.min.to_array()),
            bounds_max: round3(b.max.to_array()),
            center: round3(center.to_array()),
            radius: round(radius),
            visual_count: b.count,
            model_count: b.models,
            assets: b.assets.into_iter().collect(),
            dominant_color: b.color,
        });
    }

    let (bounds_min, bounds_max, radius) = if static_visuals > 0 {
        let r = ((all_max - all_min) * 0.5).length();
        (round3(all_min.to_array()), round3(all_max.to_array()), round(r))
    } else {
        ([0.; 3], [0.; 3], 0.)
    };
    let hlod = HlodSummary {
        bounds_min,
        bounds_max,
        radius,
        static_visuals,
        dynamic_visuals,
        model_visuals,
        clusters,
    };
    (out, assets, hlod)
}

/// The page holding a cell, and the cell's index inside it.
pub fn page_of(c: Cell) -> ([i32; 2], usize) {
    let p = [c[0].div_euclid(PAGE), c[2].div_euclid(PAGE)];
    (p, (c[2].rem_euclid(PAGE) * PAGE + c[0].rem_euclid(PAGE)) as usize)
}
pub fn page_name(p: [i32; 2], y: i32) -> String {
    format!("p{}_{}_{}", p[0], y, p[1])
}
fn kind(k: &str) -> f32 {
    match k {
        "sphere" | "ellipsoid" => 1.,
        "cylinder" | "capsule" | "cone" | "tube" | "torus" => 2.,
        _ => 0.,
    }
}
fn round(v: f32) -> f32 {
    (v * 1000.).round() / 1000.
}
/// Proxies for every visual in a cell, in cell-local metres, actors flagged.
pub fn proxies(content: &Content) -> (Vec<f32>, Vec<String>) {
    proxies_of(content, |_| true)
}
fn proxies_of(content: &Content, shown: impl Fn(usize) -> bool) -> (Vec<f32>, Vec<String>) {
    let mut out = vec![];
    let mut ids = vec![];
    for &(i, end) in content.trees.iter().filter(|t| shown(t.0)) {
        let tree = &content.entities[i..end];
        let mut frames: Vec<(Vec3, Quat)> = vec![];
        for e in tree {
            let t = &e.components.transform;
            let local = (Vec3::from_array(t.translation), Quat::from_array(t.rotation).normalize());
            let parent = e.parent.as_ref().and_then(|p| tree.iter().position(|x| &x.id == p)).map(|k| frames[k]);
            let (at, rot) = match parent {
                Some((pa, pr)) => (pa + pr * local.0, pr * local.1),
                None => {
                    let mut a = local.0;
                    a.y += content.ground.height(a.x, a.z);
                    (a, local.1)
                }
            };
            frames.push((at, rot));
            let Some(v) = e.components.visual.as_ref().filter(|v| v.visible && !v.shadow_only) else { continue };
            let scale = Vec3::from_array(t.scale) * Vec3::from_array(v.scale);
            let centre = at + rot * Vec3::from_array(v.translation);
            let r = rot * Quat::from_array(v.rotation).normalize();
            let half = Vec3::from_array(v.size) * scale * 0.5;
            let row = [kind(&v.kind), centre.x, centre.y, centre.z, half.x.abs(), half.y.abs(), half.z.abs(), r.x, r.y, r.z, r.w, (rgb(&v.color) & 0xff_ffff) as f32];
            // Colour is an exact 24-bit integer. Rounding it would lose bits.
            out.extend(row.iter().enumerate().map(|(i, &v)| if i == 11 { v } else { round(v) }));
            // Only trees that can move follow live poses. Static bodies draw
            // where they were authored, and serve as far stand-ins.
            ids.push(if super::world::mobile(&tree[0].components) { tree[0].id.clone() } else { String::new() });
        }
    }
    (out, ids)
}
/// Plain opaque shapes of the static trees that `picked` picks by their first
/// entity: centre, turn and half extents in cell-local metres. Only those that
/// cast a shadow. What has a mesh is not here.
pub fn solids(content: &Content, picked: impl Fn(usize) -> bool) -> Vec<(Vec3, Quat, Vec3)> {
    fn add(v: &crate::Visual, (at, turn, size): (Vec3, Quat, Vec3), out: &mut Vec<(Vec3, Quat, Vec3)>) {
        if !v.visible || v.shadow_only {
            return;
        }
        let at = at + turn * (size * Vec3::from_array(v.translation));
        let turn = (turn * safe_quat(v.rotation)).normalize();
        let size = size * Vec3::from_array(v.scale);
        // A box around something round reaches past it. This one is as large.
        let part = match v.kind.as_str() {
            "box" | "plane" => 1.,
            "sphere" | "ellipsoid" | "cylinder" | "capsule" => 0.8,
            _ => 0.,
        };
        if part > 0. && v.asset.is_none() && v.opacity >= 1. && v.casts_shadow {
            out.push((at, turn, (Vec3::from_array(v.size) * size * 0.5 * part).abs()));
        }
        v.parts.iter().for_each(|p| add(p, (at, turn, size), out));
    }
    let mut out = vec![];
    for &(i, end) in content.trees.iter().filter(|t| picked(t.0)) {
        let tree = &content.entities[i..end];
        if super::world::mobile(&tree[0].components) {
            continue;
        }
        let mut frames: Vec<(Vec3, Quat, Vec3)> = Vec::with_capacity(tree.len());
        for e in tree {
            let t = &e.components.transform;
            let (at, turn, size) = (Vec3::from_array(t.translation), safe_quat(t.rotation), Vec3::from_array(t.scale));
            let frame = match e.parent.as_ref().and_then(|p| tree.iter().position(|x| &x.id == p)).map(|k| frames[k]) {
                Some((a, r, s)) => (a + r * (s * at), (r * turn).normalize(), s * size),
                None => (at + Vec3::Y * content.ground.height(at.x, at.z), turn, size),
            };
            frames.push(frame);
            if let Some(v) = &e.components.visual {
                add(v, frame, &mut out);
            }
        }
    }
    out
}
/// The largest static proxies of a cell, merged to at most `PROXIES`.
pub fn standins(content: &Content) -> Vec<f32> {
    standins_of(content, |_| true)
}
/// The same for the trees whose first entity `shown` picks.
pub fn standins_of(content: &Content, shown: impl Fn(usize) -> bool) -> Vec<f32> {
    let (all, ids) = proxies_of(content, shown);
    let mut rows = all.chunks(STRIDE).zip(&ids).filter(|(_, id)| id.is_empty()).map(|(r, _)| r).collect::<Vec<_>>();
    rows.sort_by(|a, b| (b[4] * b[5] * b[6]).total_cmp(&(a[4] * a[5] * a[6])));
    rows.truncate(PROXIES);
    rows.into_iter().flatten().copied().collect()
}
/// A static tree of a cell with a look that no stand-in box has.
#[derive(Clone, Debug)]
pub struct Stand {
    /// First entity of the tree and the end of it.
    pub tree: (usize, usize),
    /// Equal for trees that look the same apart from where their root is.
    pub look: u64,
    /// Placement of the root in cell-local metres.
    pub at: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}
/// Whether a box, ball or cylinder of one colour is not all there is to see.
fn modelled(v: &crate::Visual) -> bool {
    let mut found = false;
    v.drawable(&mut |p| {
        let plain = matches!(p.kind.as_str(), "box" | "plane" | "sphere" | "ellipsoid" | "cylinder" | "capsule");
        found |= p.asset.is_some() || p.material.is_some() || !p.materials.is_empty() || !plain;
    });
    found
}
/// Trees of a cell that never move and show more than plain shapes.
pub fn stands(w: &World, content: &Content) -> Vec<Stand> {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut out = vec![];
    for &tree in &content.trees {
        let all = &content.entities[tree.0..tree.1];
        let root = &all[0];
        if super::world::mobile(&root.components) || !all.iter().any(|e| e.components.visual.as_ref().is_some_and(|v| v.visible && modelled(v))) {
            continue;
        }
        let mut h = DefaultHasher::new();
        // Every copy of a stamp is its prefab.
        let stamp = root.id.split('.').next().filter(|_| super::stamp::home(&root.id).is_some());
        match stamp.and_then(|id| w.stream.stamps.iter().find(|s| s.id == id)) {
            Some(s) => ("stamp", &s.prefab).hash(&mut h),
            None => {
                for (k, e) in all.iter().enumerate() {
                    let parent = e.parent.as_ref().and_then(|p| all.iter().position(|x| &x.id == p));
                    let c = &e.components;
                    crate::fingerprint(&(parent, (k > 0).then_some(&c.transform), &c.visual)).hash(&mut h);
                }
            }
        }
        let t = &root.components.transform;
        let mut at = Vec3::from_array(t.translation);
        at.y += content.ground.height(at.x, at.z);
        out.push(Stand { tree, look: h.finish(), at, rotation: safe_quat(t.rotation), scale: Vec3::from_array(t.scale) });
    }
    out
}
/// Lattice intervals between the samples of a catalogue page.
fn stride(w: &World) -> i64 {
    (i64::from(w.tiles.segments) / i64::from(FAR_SAMPLES)).max(1)
}
/// The sRGB colour of the ground of layer `y` at a lattice point: that of the page sample at or before it.
pub fn tint(w: &World, at: [i64; 2], y: i32) -> u32 {
    let n = i64::from(w.tiles.segments);
    let [gx, gz] = at.map(|g| g - (g + n / 2).rem_euclid(stride(w)));
    let c = [(gx + n / 2).div_euclid(n) as i32, y, (gz + n / 2).div_euclid(n) as i32];
    // Past the last cell the ground goes on as the game's own, as its height does.
    let t = w.source(c).map_or_else(|| w.project.game.terrain(), |(_, t)| t);
    rgb(if noise(gx, gz, 8, w.tiles.seed ^ 151) > 0.82 { &t.beach } else { &t.turf })
}
/// One catalogue page: far terrain heights and stand-ins for 16 x 16 cells.
pub fn page(w: &World, p: [i32; 2], y: i32) -> Result<Value> {
    let n = i64::from(w.tiles.segments);
    let stride = stride(w);
    let side = PAGE as i64 * n / stride + 1;
    let base = [i64::from(p[0]) * PAGE as i64, i64::from(p[1]) * PAGE as i64];
    let mut heights = Vec::with_capacity((side * side) as usize);
    let mut colors = Vec::with_capacity((side * side) as usize);
    for j in 0..side {
        for i in 0..side {
            // Lattice point at the south-west corner of each sample slot.
            let gx = base[0] * n - n / 2 + i * stride;
            let gz = base[1] * n - n / 2 + j * stride;
            heights.push(w.lattice(gx, gz, y));
            colors.push(tint(w, [gx, gz], y));
        }
    }
    let mut cells = vec![];
    for dz in 0..PAGE {
        for dx in 0..PAGE {
            let c = [p[0] * PAGE + dx, y, p[1] * PAGE + dz];
            if !w.exists(c) {
                continue;
            }
            let content = w.content(c)?;
            let (_, _, hlod) = visuals(w, &content);
            cells.push(json!({
                "cell": c,
                "name": content.name,
                "entities": content.entities.len(),
                "proxies": standins(&content),
                "hlod": {
                    "boundsMin": hlod.bounds_min,
                    "boundsMax": hlod.bounds_max,
                    "radius": hlod.radius,
                    "staticVisuals": hlod.static_visuals,
                    "modelVisuals": hlod.model_visuals
                }
            }));
        }
    }
    Ok(json!({"page":p,"y":y,"size":w.size(),"segments":n,"stride":stride,"side":side,
        "origin":[base[0],base[1]],"heights":heights,"colors":colors,"cells":cells}))
}
/// One cell package: primitive proxies plus structured model, asset and HLOD references,
/// in cell-local metres.
pub fn package(w: &World, c: Cell) -> Result<Value> {
    let content = w.content(c)?;
    let (proxies, ids) = proxies(&content);
    let (visual_refs, asset_refs, hlod) = visuals(w, &content);
    let n = w.tiles.segments as i64;
    let side = n + 1;
    let mut heights = Vec::with_capacity((side * side) as usize);
    for j in 0..side {
        for i in 0..side {
            heights.push(w.lattice(i64::from(c[0]) * n - n / 2 + i, i64::from(c[2]) * n - n / 2 + j, c[1]));
        }
    }
    let roots = ids
        .iter()
        .filter(|id| !id.is_empty())
        .collect::<std::collections::BTreeSet<_>>()
        .into_iter()
        .map(|id| {
            let t = &content.root(id).unwrap().components.transform;
            let q = Quat::from_array(t.rotation).normalize();
            let y = t.translation[1] + content.ground.height(t.translation[0], t.translation[2]);
            (id.clone(), [t.translation[0], y, t.translation[2], q.x, q.y, q.z, q.w].map(round))
        })
        .collect::<Map<_, _>>();
    let tile = w.tile(c)?.map(|t| json!({"digest":t.digest(),"spans":t.spans(),"seams":t.seams()}));
    Ok(json!({
        "cell": c,
        "name": content.name,
        "size": w.size(),
        "segments": n,
        "heights": heights,
        "proxies": proxies,
        "actors": ids,
        "roots": roots,
        "entities": content.entities.len(),
        "navigation": tile,
        "visuals": visual_refs,
        "assets": asset_refs,
        "hlod": hlod
    }))
}
