//! 2D floorplan blueprint to 1:1 walkable 3D multi-storey interior generator.
//! Produces floors with automatic stairwell cutouts, walls with doorway and
//! window cutouts, connected walkable staircases, static physics colliders,
//! and nested fixture/prefab slots packaged as a reusable Scene Graph PrefabTree.
use super::*;
use world::{
    Body, BodyKind, Components, Light, PrefabNode, PrefabTree, Shape, Transform, Visual,
    valid_color, valid_id,
};
use glam::{Mat3, Quat, Vec3};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

fn default_storey_height() -> f32 {
    3.0
}
fn default_wall_thickness() -> f32 {
    0.2
}
fn default_slab_thickness() -> f32 {
    0.2
}
fn default_stair_width() -> f32 {
    1.4
}
fn default_step_height() -> f32 {
    0.2
}
fn default_stair_collider() -> String {
    "ramp".into()
}
fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct SurfaceStyle {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub roughness: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metallic: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uv_meters: Option<[f32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shading: Option<world::shading::Shading>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub opacity: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub emission: Option<f32>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoomSpec {
    pub id: String,
    /// Axis-aligned room footprint `[minX, minZ, maxX, maxZ]` in metres.
    pub bounds: [f32; 4],
    #[serde(default)]
    pub floor_material: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct OpeningSpec {
    /// `"door"` or `"window"`.
    pub kind: String,
    /// Center distance along the wall from `from` toward `to` in metres.
    pub at: f32,
    #[serde(default)]
    pub width: Option<f32>,
    #[serde(default)]
    pub height: Option<f32>,
    #[serde(default)]
    pub sill_height: Option<f32>,
    #[serde(default)]
    pub prefab: Option<String>,
    #[serde(default)]
    pub prefab_overrides: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WallSpec {
    pub id: String,
    pub from: [f32; 2],
    pub to: [f32; 2],
    #[serde(default)]
    pub thickness: Option<f32>,
    #[serde(default)]
    pub height: Option<f32>,
    #[serde(default)]
    pub material: Option<String>,
    #[serde(default)]
    pub openings: Vec<OpeningSpec>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FloorPlan {
    #[serde(default)]
    pub level: Option<usize>,
    pub rooms: Vec<RoomSpec>,
    #[serde(default)]
    pub walls: Vec<WallSpec>,
    #[serde(default)]
    pub auto_walls: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct StairSpec {
    pub id: String,
    pub from_floor: usize,
    pub to_floor: usize,
    pub from: [f32; 2],
    pub to: [f32; 2],
    #[serde(default = "default_stair_width")]
    pub width: f32,
    #[serde(default = "default_step_height")]
    pub step_height: f32,
    #[serde(default = "default_stair_collider")]
    pub collider: String,
    #[serde(default = "default_true")]
    pub railings: bool,
    #[serde(default)]
    pub material: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FixtureSpec {
    pub id: String,
    #[serde(default)]
    pub floor: usize,
    pub at: [f32; 3],
    #[serde(default)]
    pub yaw_degrees: f32,
    #[serde(default)]
    pub prefab: Option<String>,
    #[serde(default)]
    pub overrides: BTreeMap<String, Value>,
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
    #[serde(default)]
    pub lumens: Option<f32>,
    #[serde(default)]
    pub radius: Option<f32>,
    #[serde(default)]
    pub components: Option<Components>,
    #[serde(default)]
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InteriorBlueprint {
    #[serde(default = "default_storey_height")]
    pub storey_height: f32,
    #[serde(default = "default_wall_thickness")]
    pub wall_thickness: f32,
    #[serde(default = "default_slab_thickness")]
    pub slab_thickness: f32,
    #[serde(default = "default_true")]
    pub roof: bool,
    #[serde(default)]
    pub materials: BTreeMap<String, SurfaceStyle>,
    pub floors: Vec<FloorPlan>,
    #[serde(default)]
    pub stairs: Vec<StairSpec>,
    #[serde(default)]
    pub fixtures: Vec<FixtureSpec>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InteriorStats {
    pub storeys: usize,
    pub rooms: usize,
    pub floor_slabs: usize,
    pub wall_segments: usize,
    pub doorways: usize,
    pub windows: usize,
    pub stairs: usize,
    pub fixtures: usize,
    pub nodes: usize,
    pub bounds: [f32; 6],
}

#[derive(Clone, Debug, PartialEq)]
pub struct InteriorOutput {
    pub tree: PrefabTree,
    pub stats: InteriorStats,
}

fn default_style(role: &str) -> (&'static str, f32, f32) {
    match role {
        "floor" => ("#b8a890", 0.72, 0.0),
        "wall" => ("#d8d2c6", 0.80, 0.0),
        "ceiling" | "roof" => ("#6d5a4c", 0.78, 0.0),
        "stairs" => ("#8f7254", 0.68, 0.0),
        "trim" | "railing" => ("#4d463e", 0.55, 0.2),
        "glass" => ("#a8d4f0", 0.12, 0.0),
        _ => ("#cccccc", 0.70, 0.0),
    }
}

fn styled_box(
    size: [f32; 3],
    role: &str,
    materials: &BTreeMap<String, SurfaceStyle>,
    default_opacity: f32,
) -> Result<Visual> {
    let (def_color, def_rough, def_metal) = default_style(role);
    let custom = materials.get(role);
    let color = custom
        .and_then(|s| s.color.clone())
        .unwrap_or_else(|| def_color.into());
    if !valid_color(&color) {
        return Err(format!("interior material {role}: invalid color {color}"));
    }
    let roughness = custom.and_then(|s| s.roughness).unwrap_or(def_rough);
    let metallic = custom.and_then(|s| s.metallic).unwrap_or(def_metal);
    let opacity = custom.and_then(|s| s.opacity).unwrap_or(default_opacity);
    let emission = custom.and_then(|s| s.emission).unwrap_or(0.0);
    let shading = custom.and_then(|s| s.shading);
    if !(0.0..=1.).contains(&roughness)
        || !(0.0..=1.).contains(&metallic)
        || !(0.0..=1.).contains(&opacity)
    {
        return Err(format!("interior material {role}: roughness/metallic/opacity out of [0,1]"));
    }
    if !(0.0..=128.).contains(&emission) {
        return Err(format!("interior material {role}: emission out of [0,128]"));
    }
    if shading.is_some_and(|s| !s.valid()) {
        return Err(format!("interior material {role}: invalid shading"));
    }
    Ok(Visual {
        kind: "box".into(),
        size,
        color,
        roughness,
        metallic,
        shading,
        emission,
        opacity,
        material: custom.and_then(|s| s.material.clone()),
        uv_meters: custom.and_then(|s| s.uv_meters),
        ..Visual::default()
    })
}

fn static_box_body(size: [f32; 3]) -> Body {
    Body {
        kind: BodyKind::Static,
        shape: Shape::Box {
            half_extents: [size[0] * 0.5, size[1] * 0.5, size[2] * 0.5],
        },
        terrain: false,
        ..Body::default()
    }
}

fn subtract_rect(rect: [f32; 4], cut: [f32; 4]) -> Vec<[f32; 4]> {
    let [x0, z0, x1, z1] = rect;
    let [cx0, cz0, cx1, cz1] = cut;
    let ix0 = x0.max(cx0);
    let iz0 = z0.max(cz0);
    let ix1 = x1.min(cx1);
    let iz1 = z1.min(cz1);
    if ix0 >= ix1 - 1e-4 || iz0 >= iz1 - 1e-4 {
        return vec![rect];
    }
    let mut out = Vec::new();
    const MIN_STRIP: f32 = 0.05;
    if ix0 - x0 > MIN_STRIP {
        out.push([x0, z0, ix0, z1]);
    }
    if x1 - ix1 > MIN_STRIP {
        out.push([ix1, z0, x1, z1]);
    }
    if iz0 - z0 > MIN_STRIP {
        out.push([ix0, z0, ix1, iz0]);
    }
    if z1 - iz1 > MIN_STRIP {
        out.push([ix0, iz1, ix1, z1]);
    }
    out
}

fn subtract_many(rect: [f32; 4], cuts: &[[f32; 4]]) -> Vec<[f32; 4]> {
    let mut pieces = vec![rect];
    for &cut in cuts {
        let mut next = Vec::new();
        for p in pieces {
            next.extend(subtract_rect(p, cut));
        }
        pieces = next;
    }
    pieces
}

fn stair_cutout_rect(stair: &StairSpec) -> [f32; 4] {
    let dx = stair.to[0] - stair.from[0];
    let dz = stair.to[1] - stair.from[1];
    let len = dx.hypot(dz).max(1e-4);
    let ux = dx / len;
    let uz = dz / len;
    let px = -uz * (stair.width * 0.5 + 0.02);
    let pz = ux * (stair.width * 0.5 + 0.02);
    let corners = [
        [stair.from[0] + px, stair.from[1] + pz],
        [stair.from[0] - px, stair.from[1] - pz],
        [stair.to[0] + px, stair.to[1] + pz],
        [stair.to[0] - px, stair.to[1] - pz],
    ];
    let mut min_x = f32::INFINITY;
    let mut min_z = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_z = f32::NEG_INFINITY;
    for [x, z] in corners {
        min_x = min_x.min(x);
        min_z = min_z.min(z);
        max_x = max_x.max(x);
        max_z = max_z.max(z);
    }
    [min_x, min_z, max_x, max_z]
}

fn wall_quaternion(ux: f32, uz: f32) -> [f32; 4] {
    let x_axis = Vec3::new(ux, 0., uz).normalize();
    let y_axis = Vec3::Y;
    let z_axis = x_axis.cross(y_axis).normalize();
    Quat::from_mat3(&Mat3::from_cols(x_axis, y_axis, z_axis))
        .normalize()
        .to_array()
        .map(canonical)
}

fn push_child(
    children: &mut BTreeMap<String, PrefabNode>,
    key: String,
    node: PrefabNode,
) -> Result<()> {
    if !valid_id(&key) {
        return Err(format!("invalid generated interior node ID {key}"));
    }
    if children.len() + 1 >= world::MAX_PREFAB_NODES {
        return Err(format!(
            "interior blueprint exceeds {} prefab nodes",
            world::MAX_PREFAB_NODES
        ));
    }
    if children.insert(key.clone(), node).is_some() {
        return Err(format!("duplicate interior node ID {key}"));
    }
    Ok(())
}

impl InteriorBlueprint {
    pub fn build(&self, name: &str) -> Result<InteriorOutput> {
        if !valid_id(name) {
            return Err(format!("invalid interior prefab name {name}"));
        }
        if !(2.4..=8.0).contains(&self.storey_height)
            || !(0.08..=1.0).contains(&self.wall_thickness)
            || !(0.08..=0.6).contains(&self.slab_thickness)
        {
            return Err(
                "interior expects storeyHeight 2.4–8 m, wallThickness 0.08–1 m and slabThickness 0.08–0.6 m"
                    .into(),
            );
        }
        if self.floors.is_empty() || self.floors.len() > 8 {
            return Err("interior blueprint requires 1–8 floors".into());
        }

        let mut floor_levels = BTreeSet::new();
        let mut resolved_floors: Vec<(usize, &FloorPlan)> = Vec::with_capacity(self.floors.len());
        for (idx, floor) in self.floors.iter().enumerate() {
            let lvl = floor.level.unwrap_or(idx);
            if lvl >= 8 || !floor_levels.insert(lvl) {
                return Err(format!("duplicate or out-of-range floor level {lvl}"));
            }
            if floor.rooms.is_empty() || floor.rooms.len() > 32 {
                return Err(format!("floor {lvl} requires 1–32 rooms"));
            }
            resolved_floors.push((lvl, floor));
        }
        resolved_floors.sort_by_key(|(lvl, _)| *lvl);

        // Pre-validate staircases & collect stairwell cutouts per upper floor.
        let mut stair_ids = BTreeSet::new();
        let mut cutouts_by_floor: BTreeMap<usize, Vec<[f32; 4]>> = BTreeMap::new();
        for stair in &self.stairs {
            if !valid_id(&stair.id) || !stair_ids.insert(stair.id.clone()) {
                return Err(format!("invalid or duplicate stair ID {}", stair.id));
            }
            if !floor_levels.contains(&stair.from_floor)
                || !floor_levels.contains(&stair.to_floor)
                || stair.to_floor <= stair.from_floor
            {
                return Err(format!(
                    "stair {}: toFloor must be strictly above fromFloor and both floors must exist",
                    stair.id
                ));
            }
            if !(0.8..=6.0).contains(&stair.width) || !(0.1..=0.28).contains(&stair.step_height) {
                return Err(format!(
                    "stair {}: width must be 0.8–6 m and stepHeight 0.1–0.28 m",
                    stair.id
                ));
            }
            if !matches!(stair.collider.as_str(), "ramp" | "steps") {
                return Err(format!("stair {}: collider must be 'ramp' or 'steps'", stair.id));
            }
            let rise = (stair.to_floor - stair.from_floor) as f32 * self.storey_height;
            let run = (stair.to[0] - stair.from[0]).hypot(stair.to[1] - stair.from[1]);
            if run < 1.0 || rise.atan2(run).to_degrees() > 42.0 {
                return Err(format!(
                    "stair {}: run ({run:.2} m) is too steep for rise ({rise:.2} m); keep slope <= 42 degrees",
                    stair.id
                ));
            }
            let cut = stair_cutout_rect(stair);
            for lvl in (stair.from_floor + 1)..=stair.to_floor {
                cutouts_by_floor.entry(lvl).or_default().push(cut);
            }
        }

        let mut children = BTreeMap::<String, PrefabNode>::new();
        let mut stats = InteriorStats {
            storeys: resolved_floors.len(),
            rooms: 0,
            floor_slabs: 0,
            wall_segments: 0,
            doorways: 0,
            windows: 0,
            stairs: 0,
            fixtures: 0,
            nodes: 1,
            bounds: [f32::INFINITY, f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY],
        };
        let mut expand_bounds = |cx: f32, cy: f32, cz: f32, sx: f32, sy: f32, sz: f32| {
            stats.bounds[0] = stats.bounds[0].min(cx - sx * 0.5);
            stats.bounds[1] = stats.bounds[1].min(cy - sy * 0.5);
            stats.bounds[2] = stats.bounds[2].min(cz - sz * 0.5);
            stats.bounds[3] = stats.bounds[3].max(cx + sx * 0.5);
            stats.bounds[4] = stats.bounds[4].max(cy + sy * 0.5);
            stats.bounds[5] = stats.bounds[5].max(cz + sz * 0.5);
        };

        // 1. Floors and walls per storey.
        for &(lvl, floor) in &resolved_floors {
            let y_floor = lvl as f32 * self.storey_height;
            let cuts = cutouts_by_floor.get(&lvl).map(Vec::as_slice).unwrap_or(&[]);
            let mut room_ids = BTreeSet::new();

            for room in &floor.rooms {
                if !valid_id(&room.id) || !room_ids.insert(room.id.clone()) {
                    return Err(format!("floor {lvl}: invalid or duplicate room ID {}", room.id));
                }
                let [x0, z0, x1, z1] = room.bounds;
                if !room.bounds.iter().all(|v| v.is_finite() && v.abs() <= 500.)
                    || x1 - x0 < 0.8
                    || z1 - z0 < 0.8
                {
                    return Err(format!("floor {lvl} room {}: invalid bounds", room.id));
                }
                stats.rooms += 1;
                let mat_role = room.floor_material.as_deref().unwrap_or("floor");
                let pieces = subtract_many(room.bounds, cuts);
                for (pi, [px0, pz0, px1, pz1]) in pieces.into_iter().enumerate() {
                    let w = px1 - px0;
                    let d = pz1 - pz0;
                    let h = self.slab_thickness;
                    let cx = (px0 + px1) * 0.5;
                    let cy = y_floor - h * 0.5;
                    let cz = (pz0 + pz1) * 0.5;
                    let size = [canonical(w), canonical(h), canonical(d)];
                    let visual = styled_box(size, mat_role, &self.materials, 1.0)?;
                    let body = static_box_body(size);
                    let mut tags = vec!["floor".into(), format!("floor_{lvl}")];
                    for t in &room.tags {
                        if !tags.contains(t) { tags.push(t.clone()); }
                    }
                    let node_key = format!("f{lvl}_floor_{}_{pi}", room.id);
                    push_child(
                        &mut children,
                        node_key.clone(),
                        PrefabNode {
                            name: Some(node_key),
                            at: Some([canonical(cx), canonical(cy), canonical(cz)]),
                            tags,
                            components: Some(Box::new(Components {
                                visual: Some(visual),
                                body: Some(body),
                                ..Components::default()
                            })),
                            ..PrefabNode::default()
                        },
                    )?;
                    expand_bounds(cx, cy, cz, w, h, d);
                    stats.floor_slabs += 1;
                }
            }

            // Collect walls: explicit + optional auto perimeter walls.
            let mut all_walls: Vec<WallSpec> = floor.walls.clone();
            if floor.auto_walls.unwrap_or(floor.walls.is_empty()) {
                let mut min_x = f32::INFINITY;
                let mut min_z = f32::INFINITY;
                let mut max_x = f32::NEG_INFINITY;
                let mut max_z = f32::NEG_INFINITY;
                for r in &floor.rooms {
                    min_x = min_x.min(r.bounds[0]);
                    min_z = min_z.min(r.bounds[1]);
                    max_x = max_x.max(r.bounds[2]);
                    max_z = max_z.max(r.bounds[3]);
                }
                let perimeter = [
                    ("auto_north", [min_x, min_z], [max_x, min_z]),
                    ("auto_south", [min_x, max_z], [max_x, max_z]),
                    ("auto_west", [min_x, min_z], [min_x, max_z]),
                    ("auto_east", [max_x, min_z], [max_x, max_z]),
                ];
                for (wid, a, b) in perimeter {
                    all_walls.push(WallSpec {
                        id: wid.into(),
                        from: a,
                        to: b,
                        thickness: None,
                        height: None,
                        material: None,
                        openings: vec![],
                    });
                }
            }

            let mut wall_ids = BTreeSet::new();
            for wall in &all_walls {
                if !valid_id(&wall.id) || !wall_ids.insert(wall.id.clone()) {
                    return Err(format!("floor {lvl}: invalid or duplicate wall ID {}", wall.id));
                }
                let dx = wall.to[0] - wall.from[0];
                let dz = wall.to[1] - wall.from[1];
                let len = dx.hypot(dz);
                if !len.is_finite() || len < 0.2 || len > 500. {
                    return Err(format!("floor {lvl} wall {}: length must be 0.2–500 m", wall.id));
                }
                let thickness = wall.thickness.unwrap_or(self.wall_thickness);
                let wall_h = wall.height.unwrap_or(self.storey_height - self.slab_thickness).max(2.2);
                if !(0.05..=2.0).contains(&thickness) || !(1.0..=12.0).contains(&wall_h) {
                    return Err(format!("floor {lvl} wall {}: invalid thickness or height", wall.id));
                }
                let ux = dx / len;
                let uz = dz / len;
                let rot = wall_quaternion(ux, uz);
                let mat_role = wall.material.as_deref().unwrap_or("wall");

                let mut openings = wall.openings.clone();
                openings.sort_by(|a, b| a.at.total_cmp(&b.at));

                let mut cursor = 0.0f32;
                let mut seg_idx = 0usize;
                let mut emit_segment = |children: &mut BTreeMap<String, PrefabNode>, start_s: f32, end_s: f32, bot_y: f32, top_y: f32, tag: &str| -> Result<()> {
                    let seg_len = end_s - start_s;
                    let seg_h = top_y - bot_y;
                    if seg_len < 0.04 || seg_h < 0.04 {
                        return Ok(());
                    }
                    let mid_s = (start_s + end_s) * 0.5;
                    let cx = wall.from[0] + ux * mid_s;
                    let cz = wall.from[1] + uz * mid_s;
                    let cy = y_floor + (bot_y + top_y) * 0.5;
                    let size = [canonical(seg_len), canonical(seg_h), canonical(thickness)];
                    let visual = styled_box(size, mat_role, &self.materials, 1.0)?;
                    let body = static_box_body(size);
                    let key = format!("f{lvl}_wall_{}_{seg_idx}", wall.id);
                    seg_idx += 1;
                    push_child(
                        children,
                        key.clone(),
                        PrefabNode {
                            name: Some(key),
                            at: Some([canonical(cx), canonical(cy), canonical(cz)]),
                            rotation: Some(rot),
                            tags: vec!["wall".into(), format!("floor_{lvl}"), tag.into()],
                            components: Some(Box::new(Components {
                                visual: Some(visual),
                                body: Some(body),
                                ..Components::default()
                            })),
                            ..PrefabNode::default()
                        },
                    )?;
                    expand_bounds(cx, cy, cz, seg_len.max(thickness), seg_h, seg_len.max(thickness));
                    stats.wall_segments += 1;
                    Ok(())
                };

                for (oi, open) in openings.iter().enumerate() {
                    let is_door = match open.kind.as_str() {
                        "door" => true,
                        "window" => false,
                        other => return Err(format!("floor {lvl} wall {}: unknown opening kind {other}", wall.id)),
                    };
                    let ow = open.width.unwrap_or(1.2);
                    let oh = open.height.unwrap_or(if is_door { 2.2 } else { 1.1 });
                    let sill = open.sill_height.unwrap_or(if is_door { 0.0 } else { 0.9 });
                    let s0 = open.at - ow * 0.5;
                    let s1 = open.at + ow * 0.5;
                    if ow < 0.4 || oh < 0.4 || sill < 0.0 || s0 < cursor - 1e-4 || s1 > len + 1e-4 || sill + oh > wall_h + 1e-4 {
                        return Err(format!(
                            "floor {lvl} wall {} opening {oi}: cutout [{s0:.2}..{s1:.2}] x [{sill:.2}..{:.2}] out of wall bounds or overlaps previous opening",
                            wall.id,
                            sill + oh
                        ));
                    }
                    if is_door { stats.doorways += 1; } else { stats.windows += 1; }
                    // Left jamb before this opening
                    emit_segment(&mut children, cursor, s0, 0.0, wall_h, "pier")?;
                    // Sill below opening (for windows)
                    if sill > 0.04 {
                        emit_segment(&mut children, s0, s1, 0.0, sill, "sill")?;
                    }
                    // Lintel above opening
                    if wall_h - (sill + oh) > 0.04 {
                        emit_segment(&mut children, s0, s1, sill + oh, wall_h, "lintel")?;
                    }
                    // Glass visual for window openings
                    if !is_door {
                        let mid_s = (s0 + s1) * 0.5;
                        let cx = wall.from[0] + ux * mid_s;
                        let cz = wall.from[1] + uz * mid_s;
                        let cy = y_floor + sill + oh * 0.5;
                        let gsize = [canonical(ow), canonical(oh), canonical((thickness * 0.25).max(0.03))];
                        let gvis = styled_box(gsize, "glass", &self.materials, 0.35)?;
                        let gkey = format!("f{lvl}_win_{}_{oi}", wall.id);
                        push_child(
                            &mut children,
                            gkey.clone(),
                            PrefabNode {
                                name: Some(gkey),
                                at: Some([canonical(cx), canonical(cy), canonical(cz)]),
                                rotation: Some(rot),
                                tags: vec!["window".into(), format!("floor_{lvl}")],
                                components: Some(Box::new(Components {
                                    visual: Some(gvis),
                                    ..Components::default()
                                })),
                                ..PrefabNode::default()
                            },
                        )?;
                    }
                    // Optional mounted prefab (e.g. slidingDoor in doorway!)
                    if let Some(prefab_name) = &open.prefab {
                        let mid_s = (s0 + s1) * 0.5;
                        let cx = wall.from[0] + ux * mid_s;
                        let cz = wall.from[1] + uz * mid_s;
                        let cy = y_floor + sill;
                        let pkey = format!("f{lvl}_open_{}_{oi}", wall.id);
                        push_child(
                            &mut children,
                            pkey.clone(),
                            PrefabNode {
                                name: Some(pkey),
                                prefab: Some(prefab_name.clone()),
                                at: Some([canonical(cx), canonical(cy), canonical(cz)]),
                                rotation: Some(rot),
                                tags: vec![open.kind.clone(), format!("floor_{lvl}")],
                                overrides: open.prefab_overrides.clone(),
                                ..PrefabNode::default()
                            },
                        )?;
                        stats.fixtures += 1;
                    }
                    cursor = s1;
                }
                // Trailing wall pier after last opening
                emit_segment(&mut children, cursor, len, 0.0, wall_h, "pier")?;
            }
        }

        // 2. Optional roof slab above top storey.
        if self.roof && let Some(&(top_lvl, top_floor)) = resolved_floors.last() {
            let y_roof = (top_lvl + 1) as f32 * self.storey_height;
            for (ri, room) in top_floor.rooms.iter().enumerate() {
                let [x0, z0, x1, z1] = room.bounds;
                let w = x1 - x0;
                let d = z1 - z0;
                let h = self.slab_thickness;
                let cx = (x0 + x1) * 0.5;
                let cy = y_roof - h * 0.5;
                let cz = (z0 + z1) * 0.5;
                let size = [canonical(w), canonical(h), canonical(d)];
                let visual = styled_box(size, "roof", &self.materials, 1.0)?;
                let body = static_box_body(size);
                let key = format!("roof_{}_{ri}", room.id);
                push_child(
                    &mut children,
                    key.clone(),
                    PrefabNode {
                        name: Some(key),
                        at: Some([canonical(cx), canonical(cy), canonical(cz)]),
                        tags: vec!["roof".into()],
                        components: Some(Box::new(Components {
                            visual: Some(visual),
                            body: Some(body),
                            ..Components::default()
                        })),
                        ..PrefabNode::default()
                    },
                )?;
                expand_bounds(cx, cy, cz, w, h, d);
            }
        }

        // 3. Connected walkable staircases between storeys.
        for stair in &self.stairs {
            let y0 = stair.from_floor as f32 * self.storey_height;
            let y1 = stair.to_floor as f32 * self.storey_height;
            let rise = y1 - y0;
            let dx = stair.to[0] - stair.from[0];
            let dz = stair.to[1] - stair.from[1];
            let run = dx.hypot(dz);
            let ux = dx / run;
            let uz = dz / run;
            let mat_role = stair.material.as_deref().unwrap_or("stairs");
            let n_steps = ((rise / stair.step_height).ceil() as usize).clamp(2, 48);
            let step_rise = rise / n_steps as f32;
            let step_run = run / n_steps as f32;

            if stair.collider == "ramp" {
                let slope_len = run.hypot(rise);
                let pitch = rise.atan2(run);
                let t_axis = Vec3::new(ux * pitch.cos(), pitch.sin(), uz * pitch.cos()).normalize();
                let n_axis = Vec3::new(-ux * pitch.sin(), pitch.cos(), -uz * pitch.sin()).normalize();
                let r_axis = n_axis.cross(t_axis).normalize();
                let ramp_q = Quat::from_mat3(&Mat3::from_cols(r_axis, n_axis, t_axis))
                    .normalize()
                    .to_array()
                    .map(canonical);
                let ramp_thick = self.slab_thickness;
                let mid_top = Vec3::new(
                    (stair.from[0] + stair.to[0]) * 0.5,
                    (y0 + y1) * 0.5,
                    (stair.from[1] + stair.to[1]) * 0.5,
                );
                let center = mid_top - n_axis * (ramp_thick * 0.5);
                let ramp_size = [
                    canonical(stair.width),
                    canonical(ramp_thick),
                    canonical(slope_len + 0.08),
                ];
                let ramp_key = format!("stair_{}_ramp", stair.id);
                push_child(
                    &mut children,
                    ramp_key.clone(),
                    PrefabNode {
                        name: Some(ramp_key),
                        at: Some(center.to_array().map(canonical)),
                        rotation: Some(ramp_q),
                        tags: vec!["stairs".into(), "walkable".into()],
                        components: Some(Box::new(Components {
                            body: Some(static_box_body(ramp_size)),
                            ..Components::default()
                        })),
                        ..PrefabNode::default()
                    },
                )?;

                // Crisp architectural visual treads + risers + optional guardrails as Visual.parts
                let mut parts = Vec::with_capacity(n_steps + 4);
                let tread_base = styled_box([1., 1., 1.], mat_role, &self.materials, 1.0)?;
                for i in 0..n_steps {
                    let s_mid = (i as f32 + 0.5) * step_run;
                    let top_y = (i + 1) as f32 * step_rise;
                    let h = step_rise.max(0.08);
                    let mut tread = tread_base.clone();
                    tread.size = [canonical(stair.width), canonical(h), canonical(step_run + 0.02)];
                    tread.translation = [0., canonical(top_y - h * 0.5), canonical(s_mid)];
                    parts.push(tread);
                }
                if stair.railings {
                    let rail_base = styled_box([1., 1., 1.], "railing", &self.materials, 1.0)?;
                    let rail_h = 0.95f32;
                    let rail_pitch_q = Quat::from_rotation_x(-pitch).normalize().to_array().map(canonical);
                    for side in [-1.0f32, 1.0f32] {
                        let x_off = side * (stair.width * 0.5 - 0.04);
                        let mut rail = rail_base.clone();
                        rail.size = [0.06, 0.06, canonical(slope_len)];
                        rail.translation = [canonical(x_off), canonical(rise * 0.5 + rail_h), canonical(run * 0.5)];
                        rail.rotation = rail_pitch_q;
                        parts.push(rail);
                        for frac in [0.0f32, 0.5, 1.0] {
                            let mut post = rail_base.clone();
                            post.size = [0.06, rail_h, 0.06];
                            post.translation = [canonical(x_off), canonical(rise * frac + rail_h * 0.5), canonical(run * frac)];
                            parts.push(post);
                        }
                    }
                }
                let z_axis = Vec3::new(ux, 0., uz).normalize();
                let x_axis = Vec3::Y.cross(z_axis).normalize();
                let stair_q = Quat::from_mat3(&Mat3::from_cols(x_axis, Vec3::Y, z_axis))
                    .normalize()
                    .to_array()
                    .map(canonical);
                let vis_key = format!("stair_{}_visual", stair.id);
                push_child(
                    &mut children,
                    vis_key.clone(),
                    PrefabNode {
                        name: Some(vis_key),
                        at: Some([canonical(stair.from[0]), canonical(y0), canonical(stair.from[1])]),
                        rotation: Some(stair_q),
                        tags: vec!["stairs".into()],
                        components: Some(Box::new(Components {
                            visual: Some(Visual {
                                kind: "group".into(),
                                parts,
                                ..Visual::default()
                            }),
                            ..Components::default()
                        })),
                        ..PrefabNode::default()
                    },
                )?;
            } else {
                // Individual stepped box colliders
                let z_axis = Vec3::new(ux, 0., uz).normalize();
                let x_axis = Vec3::Y.cross(z_axis).normalize();
                let stair_q = Quat::from_mat3(&Mat3::from_cols(x_axis, Vec3::Y, z_axis))
                    .normalize()
                    .to_array()
                    .map(canonical);
                for i in 0..n_steps {
                    let s_mid = (i as f32 + 0.5) * step_run;
                    let top_y = y0 + (i + 1) as f32 * step_rise;
                    let h = step_rise.max(0.08);
                    let cx = stair.from[0] + ux * s_mid;
                    let cz = stair.from[1] + uz * s_mid;
                    let cy = top_y - h * 0.5;
                    let size = [canonical(stair.width), canonical(h), canonical(step_run + 0.02)];
                    let visual = styled_box(size, mat_role, &self.materials, 1.0)?;
                    let key = format!("stair_{}_s{i}", stair.id);
                    push_child(
                        &mut children,
                        key.clone(),
                        PrefabNode {
                            name: Some(key),
                            at: Some([canonical(cx), canonical(cy), canonical(cz)]),
                            rotation: Some(stair_q),
                            tags: vec!["stairs".into(), "walkable".into()],
                            components: Some(Box::new(Components {
                                visual: Some(visual),
                                body: Some(static_box_body(size)),
                                ..Components::default()
                            })),
                            ..PrefabNode::default()
                        },
                    )?;
                }
            }
            expand_bounds(
                (stair.from[0] + stair.to[0]) * 0.5,
                (y0 + y1) * 0.5,
                (stair.from[1] + stair.to[1]) * 0.5,
                run.max(stair.width),
                rise,
                run.max(stair.width),
            );
            stats.stairs += 1;
        }

        // 4. Fixtures & nested prefab slots (doors, lamps, props, etc.).
        let mut fixture_ids = BTreeSet::new();
        for fix in &self.fixtures {
            if !valid_id(&fix.id) || !fixture_ids.insert(fix.id.clone()) {
                return Err(format!("invalid or duplicate fixture ID {}", fix.id));
            }
            if !floor_levels.contains(&fix.floor) {
                return Err(format!("fixture {}: unknown floor {}", fix.id, fix.floor));
            }
            let y_floor = fix.floor as f32 * self.storey_height;
            let pos = [
                canonical(fix.at[0]),
                canonical(y_floor + fix.at[1]),
                canonical(fix.at[2]),
            ];
            let yaw = fix.yaw_degrees.to_radians();
            let rot = [0., canonical((yaw * 0.5).sin()), 0., canonical((yaw * 0.5).cos())];
            let mut tags = fix.tags.clone();
            if !tags.iter().any(|t| t == "fixture") {
                tags.push("fixture".into());
            }
            tags.push(format!("floor_{}", fix.floor));

            let node = if let Some(prefab_name) = &fix.prefab {
                PrefabNode {
                    name: Some(fix.id.clone()),
                    prefab: Some(prefab_name.clone()),
                    at: Some(pos),
                    rotation: Some(rot),
                    tags,
                    overrides: fix.overrides.clone(),
                    components: fix.components.clone().map(Box::new),
                    ..PrefabNode::default()
                }
            } else if fix.kind.as_deref() == Some("light") {
                let color = fix.color.clone().unwrap_or_else(|| "#ffeedd".into());
                let lumens = fix.lumens.unwrap_or(200.0);
                let radius = fix.radius.unwrap_or(8.0);
                if !valid_color(&color) || !(0.0..=200000.).contains(&lumens) || !(0.1..=100.).contains(&radius) {
                    return Err(format!("fixture {}: invalid light parameters", fix.id));
                }
                let mut comps = fix.components.clone().unwrap_or_default();
                comps.light = Some(Light {
                    color: color.clone(),
                    lumens,
                    radius,
                    spot: None,
                    shadow: None,
                    scattering: None,
                    source: None,
                    profile: None,
                    emissive: None,
                    flicker: None,
                });
                if comps.visual.is_none() {
                    comps.visual = Some(Visual {
                        kind: "sphere".into(),
                        size: [0.16, 0.16, 0.16],
                        color,
                        emission: 1.5,
                        casts_shadow: false,
                        ..Visual::default()
                    });
                }
                PrefabNode {
                    name: Some(fix.id.clone()),
                    at: Some(pos),
                    rotation: Some(rot),
                    tags,
                    components: Some(Box::new(comps)),
                    ..PrefabNode::default()
                }
            } else if let Some(comps) = &fix.components {
                PrefabNode {
                    name: Some(fix.id.clone()),
                    at: Some(pos),
                    rotation: Some(rot),
                    tags,
                    components: Some(Box::new(comps.clone())),
                    ..PrefabNode::default()
                }
            } else {
                return Err(format!(
                    "fixture {}: specify prefab, kind:'light', or components",
                    fix.id
                ));
            };
            push_child(&mut children, format!("fixture_{}", fix.id), node)?;
            stats.fixtures += 1;
        }

        stats.nodes = 1 + children.len();
        let tree = PrefabTree {
            name: Some(name.into()),
            tags: vec!["interior".into()],
            components: Some(Box::new(Components {
                transform: Transform::default(),
                ..Components::default()
            })),
            children,
            ..PrefabTree::default()
        };
        Ok(InteriorOutput { tree, stats })
    }
}
