//! Spatial scene audits (`scene.audit`) and causal live actor diagnostics (`play.why`).
//!
//! Both commands are deterministic, text-first inspection tools built directly on
//! `world::Physics`, `world::navigation::walk::Mesh`, and `world::npc::Storage`.
use crate::error::Args;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use world::{
    Arcade, BodyKind, Landform, Project, Run, Stage, Terrain,
    geometry::AuthoredSpace,
    navigation::walk::{Frame, MAX_EXPANSIONS, Mesh, Request},
    physics::{Physics, PhysicsQuery, QueryFilter, Shape},
};

const MAX_ITEMS: usize = 1024;
const IDENTITY: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

pub fn example(op: &str, a: &mut Value) {
    match op {
        "scene.audit" => {
            a["checks"] = json!(["floating", "overlaps"]);
            a["floatTolerance"] = json!(0.02);
            a["overlapTolerance"] = json!(0.005);
        }
        "play.why" => {
            a["id"] = json!("watcher");
            a["target"] = json!("player");
            a["history"] = json!(4);
        }
        _ => {}
    }
}

pub fn schema(op: &str, input: &mut Value) {
    let props = &mut input["properties"];
    match op {
        "scene.audit" => {
            props["checks"]["items"] = json!({
                "type": "string",
                "enum": ["floating", "overlaps", "clearance", "sightlines", "reachability", "terrain"]
            });
            props["checks"]["description"] = json!(
                "Checks to run. Defaults to ['floating','overlaps'] plus any check whose explicit parameter object/array is supplied."
            );
            props["ids"]["items"] = json!({"type": "string"});
            props["ids"]["description"] =
                json!("Optional list of entity IDs to focus floating and overlap checks on.");
            props["floatTolerance"]["description"] =
                json!("Maximum gap in metres above a supporting surface before a body is reported as floating (default 0.02).");
            props["maxDrop"]["description"] =
                json!("Downward sweep range in metres when searching for supporting surfaces beneath a body (default 4.0).");
            props["overlapTolerance"]["description"] =
                json!("Minimum collider penetration depth in metres to report as an overlap (default 0.005).");
            props["clearance"]["description"] = json!(
                "Up to 1024 sweep checks: {name?, id?, shape?, from?:[x,y,z], to?:[x,y,z], displacement?:[x,y,z], rotation?:[x,y,z,w], ignore?, terrain?:boolean, sensors?:boolean}."
            );
            props["sightlines"]["description"] = json!(
                "Up to 1024 line-of-sight checks: {name?, from: string|[x,y,z], to: string|[x,y,z], eyeHeight?:number, targetHeight?:number, ignore?:string|string[], terrain?:boolean, sensors?:boolean}."
            );
            props["reachability"]["description"] = json!(
                "Navigation reachability batch: {from: string|[x,y,z], targets: (string|[x,y,z])[], profile?:string, budget?:integer}."
            );
        }
        "play.why" => {
            props["id"]["description"] = json!("Actor entity ID to explain at the committed tick.");
            props["target"]["description"] =
                json!("Optional target entity ID or [x,y,z] point to probe for line-of-sight occlusion.");
            props["targets"]["description"] =
                json!("Optional list of up to 256 target entity IDs or [x,y,z] points to probe for line-of-sight occlusion.");
            props["history"]["description"] =
                json!("Maximum number of recent NPC decision traces to include (0..16, default 4).");
        }
        _ => {}
    }
}

fn parse_point_ref(
    value: &Value,
    physics: &Physics,
    poses: Option<&BTreeMap<String, world::Presentation>>,
    entity_positions: Option<&BTreeMap<String, [f32; 3]>>,
    y_offset: f32,
) -> Result<([f32; 3], Option<String>)> {
    if let Some(id) = value.as_str() {
        let base = physics
            .pose(id)
            .map(|p| p.translation)
            .or_else(|| poses.and_then(|m| m.get(id)).map(|p| p.translation))
            .or_else(|| entity_positions.and_then(|m| m.get(id)).copied())
            .with_context(|| format!("unknown entity '{id}'"))?;
        Ok(([base[0], base[1] + y_offset, base[2]], Some(id.to_owned())))
    } else {
        let pt: [f32; 3] =
            serde_json::from_value(value.clone()).context("expected entity ID or [x,y,z] metres")?;
        ensure!(
            pt.iter().all(|x| x.is_finite()),
            "coordinate must be finite"
        );
        Ok((pt, None))
    }
}

fn foot_position(
    value: &Value,
    physics: &Physics,
    poses: Option<&BTreeMap<String, world::Presentation>>,
    entity_positions: Option<&BTreeMap<String, [f32; 3]>>,
) -> Result<([f32; 3], Option<String>)> {
    if let Some(id) = value.as_str() {
        if let (Some(pose), Some((min, _))) = (physics.pose(id), physics.bounds(id)) {
            return Ok(([pose.translation[0], min[1], pose.translation[2]], Some(id.to_owned())));
        }
        let base = poses
            .and_then(|m| m.get(id))
            .map(|p| p.translation)
            .or_else(|| entity_positions.and_then(|m| m.get(id)).copied())
            .with_context(|| format!("unknown entity '{id}'"))?;
        Ok((base, Some(id.to_owned())))
    } else {
        let pt: [f32; 3] =
            serde_json::from_value(value.clone()).context("expected entity ID or [x,y,z] metres")?;
        ensure!(
            pt.iter().all(|x| x.is_finite()),
            "coordinate must be finite"
        );
        Ok((pt, None))
    }
}

fn authored_positions(p: &Project) -> Result<BTreeMap<String, [f32; 3]>> {
    let terrain = p.game.terrain();
    let map: BTreeMap<&str, &world::Entity> =
        p.scene.entities.iter().map(|e| (e.id.as_str(), e)).collect();
    let mut out = BTreeMap::new();
    for (&id, e) in &map {
        let tr = &e.components.transform;
        let mut pos = glam::Vec3::from_array(tr.translation);
        let mut cur = *e;
        let mut visited = BTreeSet::from([id]);
        while let Some(parent) = cur.parent.as_deref() {
            ensure!(visited.insert(parent), "entity hierarchy cycle at {parent}");
            cur = *map
                .get(parent)
                .with_context(|| format!("missing parent {parent}"))?;
            let pt = &cur.components.transform;
            let pq = glam::Quat::from_array(pt.rotation).normalize();
            pos = glam::Vec3::from_array(pt.translation)
                + pq * (glam::Vec3::from_array(pt.scale) * pos);
        }
        let [rx, _, rz] = cur.components.transform.translation;
        pos.y += terrain.height(rx, rz);
        out.insert(id.to_owned(), pos.to_array());
    }
    Ok(out)
}

fn check_floating(
    physics: &Physics,
    terrain: &Terrain,
    ids_filter: Option<&BTreeSet<String>>,
    float_tol: f32,
    max_drop: f32,
) -> Result<Vec<Value>> {
    let mut rows = Vec::new();
    let index = physics.query_index();
    for (id, pose) in physics.poses() {
        if let Some(allow) = ids_filter
            && !allow.contains(id)
        {
            continue;
        }
        let Some(body) = physics.body(id) else {
            continue;
        };
        if !pose.enabled || body.sensor {
            continue;
        }
        let Some((min, max)) = physics.bounds(id) else {
            continue;
        };
        let filter = QueryFilter {
            limit: 1,
            ignore: Some(id.to_owned()),
            sensors: false,
            terrain: body.terrain,
            layer: body.layer,
            mask: body.mask,
            hit_regions: false,
            subtick: None,
        };
        let hit = if matches!(body.shape, Shape::Mesh { .. }) {
            // Non-solid meshes cannot be swept directly; cast 5 downward rays from their bottom footprint.
            let cx = 0.5 * (min[0] + max[0]);
            let cz = 0.5 * (min[2] + max[2]);
            let samples = [
                [cx, min[1] + 0.005, cz],
                [min[0], min[1] + 0.005, min[2]],
                [max[0], min[1] + 0.005, min[2]],
                [min[0], min[1] + 0.005, max[2]],
                [max[0], min[1] + 0.005, max[2]],
            ];
            let mut nearest: Option<world::physics::Hit> = None;
            for origin in samples {
                let q = PhysicsQuery::Ray {
                    origin,
                    direction: [0.0, -1.0, 0.0],
                    distance: max_drop + 0.005,
                    filter: filter.clone(),
                };
                if let Some(mut h) = index
                    .query(terrain, &q)
                    .map_err(anyhow::Error::msg)?
                    .into_iter()
                    .next()
                {
                    h.distance = (h.distance - 0.005).max(0.0);
                    if nearest
                        .as_ref()
                        .is_none_or(|best| h.distance < best.distance)
                    {
                        nearest = Some(h);
                    }
                }
            }
            nearest
        } else {
            let q = PhysicsQuery::Sweep {
                shape: body.shape.clone(),
                translation: pose.translation,
                rotation: pose.rotation,
                displacement: [0.0, -max_drop, 0.0],
                filter,
            };
            index
                .query(terrain, &q)
                .map_err(anyhow::Error::msg)?
                .into_iter()
                .next()
        };

        match hit {
            Some(h) if h.penetration <= 0.0 && h.distance > float_tol => {
                rows.push(json!({
                    "id": id,
                    "kind": body.kind,
                    "bottomY": min[1],
                    "support": h.id,
                    "supportY": min[1] - h.distance,
                    "gap": h.distance,
                    "point": h.point,
                    "unsupported": false
                }));
            }
            None if body.kind != BodyKind::Static && body.gravity_scale != 0.0 && !pose.grounded => {
                rows.push(json!({
                    "id": id,
                    "kind": body.kind,
                    "bottomY": min[1],
                    "support": Value::Null,
                    "supportY": Value::Null,
                    "gap": Value::Null,
                    "point": Value::Null,
                    "unsupported": true
                }));
            }
            _ => {}
        }
    }
    rows.sort_by(|a, b| {
        let ga = a["gap"].as_f64().unwrap_or(f64::INFINITY);
        let gb = b["gap"].as_f64().unwrap_or(f64::INFINITY);
        gb.total_cmp(&ga)
            .then_with(|| a["id"].as_str().cmp(&b["id"].as_str()))
    });
    Ok(rows)
}

fn check_overlaps(
    physics: &Physics,
    ids_filter: Option<&BTreeSet<String>>,
    overlap_tol: f32,
    include_sensors: bool,
) -> Result<Vec<Value>> {
    #[cfg(fault = "audit_skip_overlaps")]
    {
        let _ = (physics, ids_filter, overlap_tol, include_sensors);
        return Ok(Vec::new());
    }
    let pairs = physics
        .overlapping_pairs(overlap_tol, include_sensors)
        .map_err(anyhow::Error::msg)?;
    let mut rows = Vec::new();
    for pair in pairs {
        if let Some(allow) = ids_filter
            && !allow.contains(&pair.a)
            && !allow.contains(&pair.b)
        {
            continue;
        }
        rows.push(json!({
            "a": pair.a,
            "b": pair.b,
            "penetration": pair.penetration,
            "point": pair.point,
            "normal": pair.normal
        }));
    }
    Ok(rows)
}

fn check_clearance(
    physics: &Physics,
    terrain: &Terrain,
    items: &[Value],
) -> Result<Vec<Value>> {
    ensure!(
        items.len() <= MAX_ITEMS,
        "at most {MAX_ITEMS} clearance checks per request"
    );
    let index = physics.query_index();
    let mut rows = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        ensure!(item.is_object(), "clearance[{i}] must be an object");
        let entity_id = item.opt("id");
        let shape: Shape = if let Some(s) = item.get("shape") {
            serde_json::from_value(s.clone())
                .with_context(|| format!("invalid clearance[{i}].shape"))?
        } else if let Some(id) = entity_id {
            physics
                .body(id)
                .with_context(|| format!("clearance[{i}]: unknown body '{id}'"))?
                .shape
                .clone()
        } else {
            bail!("clearance[{i}] requires either 'id' or 'shape'");
        };
        ensure!(
            !matches!(shape, Shape::Mesh { .. }),
            "clearance[{i}].shape must be a solid collider shape"
        );
        let from: [f32; 3] = if let Some(v) = item.get("from") {
            serde_json::from_value(v.clone())
                .with_context(|| format!("invalid clearance[{i}].from"))?
        } else if let Some(id) = entity_id {
            physics
                .pose(id)
                .with_context(|| format!("clearance[{i}]: unknown body '{id}'"))?
                .translation
        } else {
            bail!("clearance[{i}] requires 'from' or 'id'");
        };
        let rotation: [f32; 4] = if let Some(v) = item.get("rotation") {
            serde_json::from_value(v.clone())
                .with_context(|| format!("invalid clearance[{i}].rotation"))?
        } else if let Some(id) = entity_id {
            physics
                .pose(id)
                .with_context(|| format!("clearance[{i}]: unknown body '{id}'"))?
                .rotation
        } else {
            IDENTITY
        };
        let (to, displacement) = match (item.get("to"), item.get("displacement")) {
            (Some(v), None) => {
                let to: [f32; 3] = serde_json::from_value(v.clone())
                    .with_context(|| format!("invalid clearance[{i}].to"))?;
                (to, [to[0] - from[0], to[1] - from[1], to[2] - from[2]])
            }
            (None, Some(v)) => {
                let d: [f32; 3] = serde_json::from_value(v.clone())
                    .with_context(|| format!("invalid clearance[{i}].displacement"))?;
                ([from[0] + d[0], from[1] + d[1], from[2] + d[2]], d)
            }
            _ => bail!("clearance[{i}] requires exactly one of 'to' or 'displacement'"),
        };
        let mut ignored = BTreeSet::new();
        if let Some(id) = entity_id {
            ignored.insert(id.to_owned());
        }
        if let Some(ig) = item.get("ignore") {
            if let Some(s) = ig.as_str() {
                ignored.insert(s.to_owned());
            } else if let Some(arr) = ig.as_array() {
                for v in arr {
                    if let Some(s) = v.as_str() {
                        ignored.insert(s.to_owned());
                    }
                }
            }
        }
        let filter = QueryFilter {
            limit: ignored
                .len()
                .saturating_add(8)
                .min(physics.max_bodies().saturating_add(1)),
            ignore: if ignored.len() == 1 {
                ignored.iter().next().cloned()
            } else {
                None
            },
            sensors: item.flag("sensors"),
            terrain: item.get("terrain").and_then(Value::as_bool).unwrap_or(true),
            layer: u32::MAX,
            mask: u32::MAX,
            hit_regions: false,
            subtick: None,
        };
        let q = PhysicsQuery::Sweep {
            shape,
            translation: from,
            rotation,
            displacement,
            filter,
        };
        let dir = glam::Vec3::from_array(displacement).normalize_or_zero();
        let hits = index.query(terrain, &q).map_err(anyhow::Error::msg)?;
        let hit = hits.into_iter().find(|h| {
            if ignored.contains(&h.id) {
                return false;
            }
            // Ignore non-penetrating grazing contacts whose normal does not oppose travel
            // (for example, a capsule standing flush on a floor while sweeping horizontally).
            let n = glam::Vec3::from_array(h.normal);
            !(h.penetration <= 0.001 && h.distance <= 0.001 && n.dot(dir) >= -1e-3)
        });
        let total_dist = glam::Vec3::from_array(displacement).length();
        rows.push(json!({
            "index": i,
            "name": item.opt("name"),
            "id": entity_id,
            "from": from,
            "to": to,
            "distance": total_dist,
            "clear": hit.is_none(),
            "blocker": hit.as_ref().map(|h| h.id.as_str()),
            "hitDistance": hit.as_ref().map(|h| h.distance),
            "fraction": hit.as_ref().map(|h| h.fraction),
            "point": hit.as_ref().map(|h| h.point),
            "normal": hit.as_ref().map(|h| h.normal),
            "penetration": hit.as_ref().map(|h| h.penetration)
        }));
    }
    Ok(rows)
}

fn ray_sightline(
    physics: &Physics,
    terrain: &Terrain,
    from: [f32; 3],
    to: [f32; 3],
    ignored: &BTreeSet<String>,
    use_terrain: bool,
    sensors: bool,
) -> Result<(f32, Option<world::physics::Hit>)> {
    let mut p0 = glam::DVec3::from_array(from.map(f64::from));
    let mut p1 = glam::DVec3::from_array(to.map(f64::from));
    if let Some(plane) = physics.config().plane {
        match plane {
            world::physics::Plane::Xy => {
                p0.z = 0.0;
                p1.z = 0.0;
            }
            world::physics::Plane::Xz => {
                p0.y = 0.0;
                p1.y = 0.0;
            }
        }
    } else if use_terrain && terrain.form != Landform::Void {
        for p in [&mut p0, &mut p1] {
            let h = f64::from(terrain.height(p.x as f32, p.z as f32));
            if (p.y - h).abs() <= 0.002 {
                p.y = h + 0.003;
            }
        }
    }
    let delta = p1 - p0;
    let dist = delta.length();
    if dist < 0.002 {
        return Ok((dist as f32, None));
    }
    let dir = (delta / dist).as_vec3().to_array();
    let filter = QueryFilter {
        limit: ignored
            .len()
            .saturating_add(2)
            .min(physics.max_bodies().saturating_add(1)),
        ignore: None,
        sensors,
        terrain: use_terrain,
        layer: u32::MAX,
        mask: u32::MAX,
        hit_regions: false,
        subtick: None,
    };
    let q = PhysicsQuery::Ray {
        origin: p0.as_vec3().to_array(),
        direction: dir,
        distance: (dist - 0.001) as f32,
        filter,
    };
    let hits = physics.query(terrain, &q).map_err(anyhow::Error::msg)?;
    let blocker = hits.into_iter().find(|h| !ignored.contains(&h.id));
    Ok((dist as f32, blocker))
}

fn check_sightlines(
    physics: &Physics,
    terrain: &Terrain,
    poses: Option<&BTreeMap<String, world::Presentation>>,
    entity_positions: Option<&BTreeMap<String, [f32; 3]>>,
    items: &[Value],
) -> Result<Vec<Value>> {
    ensure!(
        items.len() <= MAX_ITEMS,
        "at most {MAX_ITEMS} sightlines per request"
    );
    let mut rows = Vec::with_capacity(items.len());
    for (i, item) in items.iter().enumerate() {
        ensure!(item.is_object(), "sightlines[{i}] must be an object");
        let eye_h = item["eyeHeight"].as_f64().unwrap_or(0.0) as f32;
        let target_h = item["targetHeight"].as_f64().unwrap_or(eye_h as f64) as f32;
        let (from_pt, from_id) = parse_point_ref(
            item.get("from")
                .with_context(|| format!("sightlines[{i}] requires 'from'"))?,
            physics,
            poses,
            entity_positions,
            eye_h,
        )?;
        let (to_pt, to_id) = parse_point_ref(
            item.get("to")
                .with_context(|| format!("sightlines[{i}] requires 'to'"))?,
            physics,
            poses,
            entity_positions,
            target_h,
        )?;
        let mut ignored = BTreeSet::new();
        if let Some(id) = &from_id {
            ignored.insert(id.clone());
        }
        if let Some(id) = &to_id {
            ignored.insert(id.clone());
        }
        if let Some(ig) = item.get("ignore") {
            if let Some(s) = ig.as_str() {
                ignored.insert(s.to_owned());
            } else if let Some(arr) = ig.as_array() {
                for v in arr {
                    if let Some(s) = v.as_str() {
                        ignored.insert(s.to_owned());
                    }
                }
            }
        }
        let use_terrain = item.get("terrain").and_then(Value::as_bool).unwrap_or(true);
        let sensors = item.flag("sensors");
        let (dist, blocker) =
            ray_sightline(physics, terrain, from_pt, to_pt, &ignored, use_terrain, sensors)?;
        rows.push(json!({
            "index": i,
            "name": item.opt("name"),
            "from": item["from"],
            "to": item["to"],
            "fromPoint": from_pt,
            "toPoint": to_pt,
            "distance": dist,
            "visible": blocker.is_none(),
            "blocker": blocker.as_ref().map(|h| h.id.as_str()),
            "hitDistance": blocker.as_ref().map(|h| h.distance),
            "point": blocker.as_ref().map(|h| h.point),
            "normal": blocker.as_ref().map(|h| h.normal)
        }));
    }
    Ok(rows)
}

#[allow(clippy::too_many_arguments)]
fn check_reachability(
    mesh: Option<&Mesh>,
    frame: &Frame<'_>,
    terrain: &Terrain,
    physics: &Physics,
    poses: Option<&BTreeMap<String, world::Presentation>>,
    entity_positions: Option<&BTreeMap<String, [f32; 3]>>,
    spec: &Value,
) -> Result<Value> {
    let Some(mesh) = mesh else {
        return Ok(json!({
            "configured": false,
            "reachableCount": 0,
            "unreachableCount": 0,
            "targets": []
        }));
    };
    ensure!(spec.is_object(), "reachability must be an object");
    let from_val = spec
        .get("from")
        .context("reachability requires 'from' (entity ID or [x,y,z])")?;
    let targets = spec["targets"]
        .as_array()
        .context("reachability requires 'targets' array")?;
    ensure!(
        !targets.is_empty() && targets.len() <= MAX_ITEMS,
        "reachability.targets expects 1..={MAX_ITEMS} entries"
    );
    let profile = spec
        .opt("profile")
        .unwrap_or_else(|| mesh.config().profiles.keys().next().unwrap().as_str())
        .to_owned();
    let budget = spec
        .get("budget")
        .and_then(Value::as_u64)
        .map(|v| (v as usize).clamp(1, MAX_EXPANSIONS))
        .unwrap_or(MAX_EXPANSIONS);

    let (from_pt, from_actor) = foot_position(from_val, physics, poses, entity_positions)?;
    let mut probe_physics;
    let query_physics: &Physics = if let Some(ref fid) = from_actor
        && physics
            .body(fid)
            .is_some_and(|b| b.kind != BodyKind::Static && !b.sensor)
    {
        probe_physics = physics.clone();
        let _ = probe_physics.apply(fid, world::BodyAction::Enabled(false));
        &probe_physics
    } else {
        physics
    };

    let mut rows = Vec::with_capacity(targets.len());
    let mut reachable_count = 0usize;
    let mut unreachable_count = 0usize;
    for target in targets {
        let (to_pt, target_id) = foot_position(target, physics, poses, entity_positions)?;
        let mut target_physics;
        let eval_physics: &Physics = if let Some(ref tid) = target_id
            && query_physics
                .body(tid)
                .is_some_and(|b| b.kind != BodyKind::Static && !b.sensor)
        {
            target_physics = query_physics.clone();
            let _ = target_physics.apply(tid, world::BodyAction::Enabled(false));
            &target_physics
        } else {
            query_physics
        };
        let req = Request {
            profile: profile.clone(),
            actor: None,
            from: Some(from_pt),
            to: to_pt,
            budget: Some(budget),
            to_level: None,
            polygons: false,
            exit: None,
        };
        let route = mesh
            .route_in(terrain, eval_physics, &req, budget, frame)
            .map_err(anyhow::Error::msg)?;
        let reachable = route["reachable"] == true;
        if reachable {
            reachable_count += 1;
        } else {
            unreachable_count += 1;
        }
        rows.push(json!({
            "target": target_id.map(Value::String).unwrap_or_else(|| target.clone()),
            "to": to_pt,
            "reachable": reachable,
            "status": route["status"],
            "cost": route["cost"],
            "reason": route["reason"],
            "blocked": route["blocked"]
        }));
    }
    Ok(json!({
        "configured": true,
        "profile": profile,
        "from": from_val,
        "fromPoint": from_pt,
        "reachableCount": reachable_count,
        "unreachableCount": unreachable_count,
        "targets": rows
    }))
}

/// Run spatial scene audits (`scene.audit`) against either an authored revision
/// or a committed live simulation run.
pub fn scene_audit(p: &Project, rev: &str, a: &Value, run: Option<Run>) -> Result<Value> {
    let float_tol = a["floatTolerance"].as_f64().unwrap_or(0.02) as f32;
    let max_drop = a["maxDrop"].as_f64().unwrap_or(4.0) as f32;
    let overlap_tol = a["overlapTolerance"].as_f64().unwrap_or(0.005) as f32;
    ensure!(
        float_tol.is_finite() && (0.0..=1.0).contains(&float_tol),
        "floatTolerance must be in 0..=1 m"
    );
    ensure!(
        max_drop.is_finite() && (0.05..=100.0).contains(&max_drop),
        "maxDrop must be in 0.05..=100 m"
    );
    ensure!(
        overlap_tol.is_finite() && (0.0..=1.0).contains(&overlap_tol),
        "overlapTolerance must be in 0..=1 m"
    );
    let include_sensors = a.flag("includeSensors");

    let ids_filter: Option<BTreeSet<String>> = a
        .get("ids")
        .map(|v| {
            let arr = v.as_array().context("ids must be an array of strings")?;
            let mut set = BTreeSet::new();
            for item in arr {
                set.insert(item.as_str().context("ids entries must be strings")?.to_owned());
            }
            Ok::<_, anyhow::Error>(set)
        })
        .transpose()?;

    let mut requested = BTreeSet::<String>::new();
    if let Some(arr) = a.get("checks").and_then(Value::as_array) {
        for v in arr {
            let name = v.as_str().context("checks entries must be strings")?;
            ensure!(
                matches!(
                    name,
                    "floating" | "overlaps" | "clearance" | "sightlines" | "reachability" | "terrain"
                ),
                "unknown scene.audit check '{name}'"
            );
            requested.insert(name.to_owned());
        }
    } else {
        requested.insert("floating".into());
        requested.insert("overlaps".into());
    }
    if a.get("clearance").is_some() {
        requested.insert("clearance".into());
    }
    if a.get("sightlines").is_some() {
        requested.insert("sightlines".into());
    }
    if a.get("reachability").is_some() {
        requested.insert("reachability".into());
    }
    if a.get("terrain").is_some() {
        requested.insert("terrain".into());
    }

    let (source, tick, level_name, mut checks_obj, body_count) = if let Some(run) = run {
        ensure!(
            a.opt("level").is_none(),
            "level selection applies only to authored scene.audit; live runs audit the active level"
        );
        let game = run
            .state
            .play
            .as_ref()
            .context("live scene.audit requires a scripted run")?;
        let stage = run.nav.stage.as_deref().context("missing stage in run")?;
        let physics = &game.physics;
        let terrain = &stage.terrain;
        let poses = Some(&*game.poses);
        let mut checks = serde_json::Map::new();
        if requested.contains("floating") {
            checks.insert(
                "floating".into(),
                json!(check_floating(
                    physics,
                    terrain,
                    ids_filter.as_ref(),
                    float_tol,
                    max_drop
                )?),
            );
        }
        if requested.contains("overlaps") {
            checks.insert(
                "overlaps".into(),
                json!(check_overlaps(
                    physics,
                    ids_filter.as_ref(),
                    overlap_tol,
                    include_sensors
                )?),
            );
        }
        if requested.contains("clearance") {
            let items = a
                .get("clearance")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            checks.insert(
                "clearance".into(),
                json!(check_clearance(physics, terrain, items)?),
            );
        }
        if requested.contains("sightlines") {
            let items = a
                .get("sightlines")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            checks.insert(
                "sightlines".into(),
                json!(check_sightlines(physics, terrain, poses, None, items)?),
            );
        }
        if requested.contains("reachability") {
            let spec = a
                .get("reachability")
                .context("reachability check requires a reachability:{from,targets} object")?;
            let walk_mesh = stage
                .walk
                .as_ref()
                .map_err(|e| anyhow::anyhow!("{e}"))?
                .as_deref();
            let mesh = game.walk_mesh(stage).or(walk_mesh);
            let frame = Frame::of(stage);
            checks.insert(
                "reachability".into(),
                check_reachability(mesh, &frame, terrain, physics, poses, None, spec)?,
            );
        }
        (
            "live",
            run.state.tick,
            stage.level.as_ref().map(|l| l.id.clone()),
            checks,
            physics.len(),
        )
    } else {
        let catalog = world::levels::config(p);
        let frame = Frame {
            level: catalog.map(|c| a.opt("level").unwrap_or(&c.initial)),
            grid: catalog.and_then(|c| c.cells.as_ref()),
        };
        let scoped = crate::levels::scope(p, a)?;
        let space = AuthoredSpace::new(&scoped).map_err(anyhow::Error::msg)?;
        let physics = &space.physics;
        let terrain = scoped.game.terrain();
        let ent_pos = authored_positions(&scoped)?;
        let mut checks = serde_json::Map::new();
        if requested.contains("floating") {
            checks.insert(
                "floating".into(),
                json!(check_floating(
                    physics,
                    terrain,
                    ids_filter.as_ref(),
                    float_tol,
                    max_drop
                )?),
            );
        }
        if requested.contains("overlaps") {
            checks.insert(
                "overlaps".into(),
                json!(check_overlaps(
                    physics,
                    ids_filter.as_ref(),
                    overlap_tol,
                    include_sensors
                )?),
            );
        }
        if requested.contains("clearance") {
            let items = a
                .get("clearance")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            checks.insert(
                "clearance".into(),
                json!(check_clearance(physics, terrain, items)?),
            );
        }
        if requested.contains("sightlines") {
            let items = a
                .get("sightlines")
                .and_then(Value::as_array)
                .map(Vec::as_slice)
                .unwrap_or(&[]);
            checks.insert(
                "sightlines".into(),
                json!(check_sightlines(
                    physics,
                    terrain,
                    None,
                    Some(&ent_pos),
                    items
                )?),
            );
        }
        if requested.contains("reachability") {
            let spec = a
                .get("reachability")
                .context("reachability check requires a reachability:{from,targets} object")?;
            let baked = if let Some(cfg) =
                scoped.game.play.as_ref().and_then(|v| v.navigation.as_ref())
            {
                Some(
                    Mesh::bake(cfg, terrain, scoped.game.environment.water_y, physics)
                        .map_err(anyhow::Error::msg)?,
                )
            } else {
                None
            };
            checks.insert(
                "reachability".into(),
                check_reachability(
                    baked.as_ref(),
                    &frame,
                    terrain,
                    physics,
                    None,
                    Some(&ent_pos),
                    spec,
                )?,
            );
        }
        (
            "authored",
            0,
            Some(scoped.game.scene.clone()),
            checks,
            physics.len(),
        )
    };

    if requested.contains("terrain")
        && let Some(res) = crate::plugin::global_author_registry().audit_check("terrain", p, a)
    {
        checks_obj.insert("terrain".into(), res?);
    }

    let mut issues = Vec::<String>::new();
    let floating_count = checks_obj
        .get("floating")
        .and_then(Value::as_array)
        .map_or(0, |rows| {
            for r in rows {
                let id = r["id"].as_str().unwrap_or("?");
                if r["unsupported"] == true {
                    issues.push(format!(
                        "floating: '{id}' has no supporting surface within {max_drop:.2}m below"
                    ));
                } else {
                    let gap = r["gap"].as_f64().unwrap_or(0.0);
                    let sup = r["support"].as_str().unwrap_or("?");
                    issues.push(format!(
                        "floating: '{id}' sits {gap:.3}m above '{sup}'"
                    ));
                }
            }
            rows.len()
        });
    let overlap_count = checks_obj
        .get("overlaps")
        .and_then(Value::as_array)
        .map_or(0, |rows| {
            for r in rows {
                let a_id = r["a"].as_str().unwrap_or("?");
                let b_id = r["b"].as_str().unwrap_or("?");
                let pen = r["penetration"].as_f64().unwrap_or(0.0);
                issues.push(format!(
                    "overlap: '{a_id}' and '{b_id}' penetrate by {pen:.3}m"
                ));
            }
            rows.len()
        });
    let clearance_blocked = checks_obj
        .get("clearance")
        .and_then(Value::as_array)
        .map_or(0, |rows| {
            let mut n = 0;
            for r in rows {
                if r["clear"] == false {
                    n += 1;
                    let label = r["name"]
                        .as_str()
                        .or_else(|| r["id"].as_str())
                        .unwrap_or("sweep");
                    let blocker = r["blocker"].as_str().unwrap_or("?");
                    let hd = r["hitDistance"].as_f64().unwrap_or(0.0);
                    issues.push(format!(
                        "clearance: '{label}' blocked by '{blocker}' at {hd:.3}m"
                    ));
                }
            }
            n
        });
    let sightlines_blocked = checks_obj
        .get("sightlines")
        .and_then(Value::as_array)
        .map_or(0, |rows| {
            let mut n = 0;
            for r in rows {
                if r["visible"] == false {
                    n += 1;
                    let label = r["name"].as_str().unwrap_or("sightline");
                    let blocker = r["blocker"].as_str().unwrap_or("?");
                    let hd = r["hitDistance"].as_f64().unwrap_or(0.0);
                    issues.push(format!(
                        "sightline: '{label}' occluded by '{blocker}' at {hd:.3}m"
                    ));
                }
            }
            n
        });
    let unreachable_count = checks_obj.get("reachability").map_or(0, |r| {
        if r["configured"] == false {
            issues.push("reachability: navigation is not configured on this level".into());
            return 1;
        }
        if let Some(rows) = r["targets"].as_array() {
            for row in rows {
                if row["reachable"] == false {
                    let target = row["target"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| row["target"].to_string());
                    let reason = row["reason"].as_str().unwrap_or("blocked");
                    issues.push(format!(
                        "reachability: cannot reach {target} ({reason})"
                    ));
                }
            }
        }
        r["unreachableCount"].as_u64().unwrap_or(0) as usize
    });
    let terrain_issues = checks_obj.get("terrain").map_or(0, |t| {
        let mut count = 0usize;
        if let Some(arr) = t["terrains"].as_array() {
            for item in arr {
                let tid = item["id"].as_str().unwrap_or("?");
                if let Some(list) = item["audit"]["issues"].as_array() {
                    for iss in list {
                        if iss["severity"] == "error" {
                            count += 1;
                            let msg = iss["message"].as_str().unwrap_or("terrain invariant violated");
                            issues.push(format!("terrain({tid}): {msg}"));
                        }
                    }
                }
            }
        }
        count
    });

    let ok = issues.is_empty();
    let mut out = json!({
        "source": source,
        "revision": rev,
        "tick": tick,
        "level": level_name,
        "ok": ok,
        "summary": {
            "bodies": body_count,
            "floating": floating_count,
            "overlaps": overlap_count,
            "clearanceBlocked": clearance_blocked,
            "sightlinesBlocked": sightlines_blocked,
            "unreachable": unreachable_count,
            "terrainIssues": terrain_issues,
            "issueCount": issues.len()
        },
        "checks": Value::Object(checks_obj),
        "issues": issues
    });
    if let Some(run_id) = a.opt("run") {
        out["run"] = json!(run_id);
    }
    Ok(out)
}

/// Explain why an actor stopped, collided, failed to navigate, missed a target,
/// or made an NPC decision at the committed run tick (`play.why`).
pub fn play_why(game: &Arcade, stage: &Stage, tick: u32, a: &Value) -> Result<Value> {
    let id = a.text("id")?;
    let history = a.int("history", 4)?.min(16) as usize;
    ensure!(
        game.poses.contains_key(id) || game.physics.pose(id).is_some(),
        "unknown actor '{id}'"
    );

    let mut summary = Vec::<String>::new();
    let mut blockers = Vec::<Value>::new();

    // 1. Physics & controller diagnostics
    let physics_info = if let (Some(body), Some(pose)) = (game.physics.body(id), game.physics.pose(id)) {
        let mut status_parts = Vec::<String>::new();
        if !pose.enabled {
            status_parts.push("disabled".into());
        } else if pose.sleeping {
            status_parts.push("sleeping".into());
        } else if let Some(sup) = &pose.support {
            status_parts.push(format!("grounded on '{sup}'"));
        } else {
            status_parts.push("airborne".into());
        }
        if let Some(frame) = &pose.frame {
            status_parts.push(format!("in local frame '{frame}'"));
        }
        summary.push(format!(
            "body '{id}' ({:?}) is {}",
            body.kind,
            status_parts.join(", ")
        ));

        let movement_info = pose.movement.as_ref().map(|m| {
            let mut seen = BTreeSet::new();
            for h in &m.hits {
                if seen.insert(h.id.clone()) {
                    blockers.push(json!({
                        "source": "movement",
                        "id": h.id,
                        "distance": h.distance,
                        "normal": h.normal,
                        "point": h.point,
                        "penetration": h.penetration
                    }));
                }
            }
            if m.blocked {
                let names: Vec<&str> = m
                    .hits
                    .iter()
                    .map(|h| h.id.as_str())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
                if names.is_empty() {
                    summary.push("last moveAndSlide was blocked".into());
                } else {
                    summary.push(format!(
                        "last moveAndSlide was blocked by {}",
                        names.join(", ")
                    ));
                }
            }
            json!({
                "blocked": m.blocked,
                "stepped": m.stepped,
                "grounded": m.grounded,
                "support": m.support,
                "normal": m.normal,
                "displacement": m.displacement,
                "hits": m.hits
            })
        });

        json!({
            "present": true,
            "kind": body.kind,
            "sensor": body.sensor,
            "enabled": pose.enabled,
            "sleeping": pose.sleeping,
            "grounded": pose.grounded,
            "support": pose.support,
            "frame": pose.frame,
            "translation": pose.translation,
            "rotation": pose.rotation,
            "velocity": pose.velocity,
            "angularVelocity": pose.angular_velocity,
            "movement": movement_info
        })
    } else {
        let pres = &game.poses[id];
        summary.push(format!(
            "actor '{id}' has no physics Body (translation {:?})",
            pres.translation
        ));
        json!({
            "present": false,
            "translation": pres.translation,
            "rotation": pres.rotation
        })
    };

    // 2. Contacts involving this actor
    let mut contacts = Vec::<Value>::new();
    for ev in game.physics.events() {
        let (other, flip) = if ev.a == id {
            (&ev.b, false)
        } else if ev.b == id {
            (&ev.a, true)
        } else {
            continue;
        };
        let normal = if flip {
            [-ev.normal[0], -ev.normal[1], -ev.normal[2]]
        } else {
            ev.normal
        };
        contacts.push(json!({
            "other": other,
            "phase": ev.phase,
            "sensor": ev.sensor,
            "impulse": ev.impulse,
            "penetration": ev.penetration,
            "point": ev.point,
            "normal": normal
        }));
    }
    if !contacts.is_empty() {
        let desc: Vec<String> = contacts
            .iter()
            .take(4)
            .map(|c| {
                let other = c["other"].as_str().unwrap_or("?");
                let phase = c["phase"].as_str().unwrap_or("?");
                if c["sensor"] == true {
                    format!("'{other}' ({phase}, sensor)")
                } else {
                    format!("'{other}' ({phase})")
                }
            })
            .collect();
        summary.push(format!(
            "{} contact(s): {}",
            contacts.len(),
            desc.join(", ")
        ));
    }

    // 3. Navigation follower diagnostics
    let navigation_info = if let Some(agents) = &game.navigation {
        let walk_mesh = stage
            .walk
            .as_ref()
            .ok()
            .and_then(|m| m.as_deref());
        let mesh = game.walk_mesh(stage).or(walk_mesh);
        if let Some(mesh) = mesh {
            let details = agents
                .details(mesh, &stage.terrain, &game.physics, id)
                .map_err(anyhow::Error::msg)?;
            if let Some(ref d) = details {
                let status = d["status"].as_str().unwrap_or("unknown");
                if let Some(blk) = d.get("blocked").filter(|v| !v.is_null()) {
                    blockers.push(json!({
                        "source": "navigation",
                        "detail": blk
                    }));
                    summary.push(format!("navigation is '{status}' (blocked: {blk})"));
                } else if d["stuck"] == true {
                    summary.push(format!("navigation is '{status}' and marked stuck"));
                } else {
                    summary.push(format!("navigation status is '{status}'"));
                }
            }
            details.unwrap_or(Value::Null)
        } else {
            Value::Null
        }
    } else {
        Value::Null
    };

    // 4. NPC perception, memory, policy & decision trace diagnostics
    let npc_info = if let Some(mut npc) = game.npc.as_ref().and_then(|s| s.inspect(id)) {
        if let Some(traces) = npc.get_mut("traces").and_then(Value::as_array_mut) {
            if traces.len() > history {
                let drop_n = traces.len() - history;
                traces.drain(0..drop_n);
            }
        }
        let latest_decision = npc
            .get("traces")
            .and_then(Value::as_array)
            .and_then(|t| t.last())
            .cloned();
        if let Some(pol) = npc.get("policy").filter(|v| !v.is_null()) {
            let mode = pol["mode"].as_str().unwrap_or("?");
            let age = pol["ticksInMode"].as_u64().unwrap_or(0);
            summary.push(format!("npc policy mode is '{mode}' ({age} ticks)"));
        }
        if let Some(dec) = &latest_decision {
            let sel = dec["selected"].as_str().unwrap_or("?");
            let dec_tick = dec["tick"].as_u64().unwrap_or(0);
            let reason = dec["reason"]
                .as_str()
                .map(|r| format!(" ({r})"))
                .unwrap_or_default();
            summary.push(format!(
                "latest npc decision at tick {dec_tick}: '{sel}'{reason}"
            ));
        }
        if let Some(probes) = npc.get("probes").and_then(Value::as_array) {
            for probe in probes {
                let tid = probe["id"].as_str().unwrap_or("?");
                let status = probe["status"].as_str().unwrap_or("?");
                if status != "visible" {
                    let blk = probe["blocker"]
                        .as_str()
                        .map(|b| format!(" by '{b}'"))
                        .unwrap_or_default();
                    let dist = probe["distance"]
                        .as_f64()
                        .map(|d| format!(" at {d:.2}m"))
                        .unwrap_or_default();
                    summary.push(format!("npc cannot see '{tid}': {status}{blk}{dist}"));
                    if let Some(b) = probe["blocker"].as_str() {
                        blockers.push(json!({
                            "source": "npc.sight",
                            "target": tid,
                            "id": b,
                            "status": status
                        }));
                    }
                }
            }
        }
        npc["latestDecision"] = latest_decision.unwrap_or(Value::Null);
        npc
    } else {
        Value::Null
    };

    // 5. Optional explicit sightline probes for target / targets
    let mut probe_targets = Vec::<Value>::new();
    if let Some(t) = a.get("target") {
        probe_targets.push(t.clone());
    }
    if let Some(arr) = a.get("targets").and_then(Value::as_array) {
        ensure!(arr.len() <= 256, "at most 256 targets per play.why request");
        probe_targets.extend(arr.iter().cloned());
    }
    let mut target_probes = Vec::<Value>::new();
    if !probe_targets.is_empty() {
        let (from_pt, _) =
            parse_point_ref(&json!(id), &game.physics, Some(&game.poses), None, 0.0)?;
        for target in &probe_targets {
            let (to_pt, to_id) =
                parse_point_ref(target, &game.physics, Some(&game.poses), None, 0.0)?;
            let mut ignored = BTreeSet::new();
            ignored.insert(id.to_owned());
            if let Some(tid) = &to_id {
                ignored.insert(tid.clone());
            }
            let (dist, hit) = ray_sightline(
                &game.physics,
                &stage.terrain,
                from_pt,
                to_pt,
                &ignored,
                true,
                false,
            )?;
            let label = to_id
                .as_deref()
                .map(str::to_owned)
                .unwrap_or_else(|| target.to_string());
            if let Some(h) = &hit {
                summary.push(format!(
                    "sightline to '{label}' blocked by '{}' at {:.2}m",
                    h.id, h.distance
                ));
                blockers.push(json!({
                    "source": "sightline",
                    "target": label,
                    "id": h.id,
                    "distance": h.distance,
                    "point": h.point
                }));
            } else {
                summary.push(format!("sightline to '{label}' is clear ({dist:.2}m)"));
            }
            target_probes.push(json!({
                "target": target,
                "distance": dist,
                "visible": hit.is_none(),
                "blocker": hit.as_ref().map(|h| h.id.as_str()),
                "hitDistance": hit.as_ref().map(|h| h.distance),
                "point": hit.as_ref().map(|h| h.point)
            }));
        }
    }

    let mut out = json!({
        "tick": tick,
        "id": id,
        "summary": summary,
        "physics": physics_info,
        "contacts": contacts,
        "blockers": blockers,
        "navigation": navigation_info,
        "npc": npc_info
    });
    if !target_probes.is_empty() {
        out["targetProbes"] = json!(target_probes);
    }
    Ok(out)
}
