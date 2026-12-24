//! Psychoscript query, command, and schema parity for `pe-cloth` (all 22 methods).

use crate::indexed::{Edit, Measured, Sheet};
use crate::pattern::{N, ROWS, fixed, node};
use crate::rig::BoneHistory;
use crate::schema::{
    AnchorsComponent, EdgeCurvesComponent, EmblemComponent, FabricComponent, GarmentComponent,
    GarmentSetComponent, Metrics, PlaybackComponent, QualityRangeComponent, ReactionBodyComponent,
    RenderComponent, ScatterComponent, StitchesComponent, SupportStartComponent, SurfaceComponent,
    TextileComponent, WardrobeComponent, fnv1a_32, vec_limit,
};
use crate::sim::ClothState;
use crate::solve::Panel;
use glam::Vec3;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use world::Result;
use world::plugin::{
    ComponentSchemaDesc, PluginScriptSchema, QueryCtx, ScriptMethodDesc, TickCtx,
};

fn arg_str<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn arg_u32(args: &Value, key: &str) -> u32 {
    args.get(key)
        .and_then(|v| {
            v.as_u64()
                .map(|n| n as u32)
                .or_else(|| v.as_bool().map(u32::from))
                .or_else(|| v.as_f64().map(|f| f.max(0.0) as u32))
        })
        .unwrap_or(0)
}

fn arg_bool(args: &Value, key: &str) -> bool {
    args.get(key)
        .and_then(|v| v.as_bool().or_else(|| v.as_u64().map(|n| n != 0)))
        .unwrap_or(false)
}

fn arg_f32(args: &Value, key: &str) -> f32 {
    args.get(key)
        .and_then(Value::as_f64)
        .map_or(0.0, |v| v as f32)
}

fn arg_vec3(args: &Value, key: &str) -> Vec3 {
    let Some(arr) = args.get(key).and_then(Value::as_array) else {
        return Vec3::ZERO;
    };
    if arr.len() < 3 {
        return Vec3::ZERO;
    }
    Vec3::new(
        arr[0].as_f64().unwrap_or(0.0) as f32,
        arr[1].as_f64().unwrap_or(0.0) as f32,
        arr[2].as_f64().unwrap_or(0.0) as f32,
    )
}

pub fn report_metrics(m: &Metrics, tick: u32, broken: u32) -> Value {
    json!({
        "ready": tick != 0,
        "tick": tick,
        "wind": m.wind.to_array(),
        "air": m.air.to_array(),
        "reaction": m.reaction.to_array(),
        "torque": m.torque.to_array(),
        "center": m.center.to_array(),
        "strain": m.strain,
        "tension": m.tension,
        "opening": m.opening,
        "area": m.area,
        "pascals": m.pascals,
        "projection": m.depth,
        "energy": m.kinetic,
        "speed": m.speed,
        "pins": m.fixed,
        "contacts": m.contacts,
        "torn": broken,
        "transferred": m.transferred != 0,
    })
}

fn indexed_only(method: &str) -> bool {
    matches!(
        method,
        "attach"
            | "setDistance"
            | "representation"
            | "activate"
            | "release"
            | "setConstraint"
            | "setMaterial"
            | "submit"
            | "attachment"
            | "nodes"
            | "contacts"
            | "events"
            | "stitch"
            | "budget"
    )
}

fn query_panel(p: &Panel, method: &str, args: &Value) -> Result<Value> {
    match method {
        "inspect" => Ok(report_metrics(&p.m, p.tick, p.broken)),
        "flow" => Ok(p.flow.report(&p.m, p.tick)),
        "vertex" => {
            let row = (arg_u32(args, "row") as usize).min(ROWS - 1);
            let col = (arg_u32(args, "column") as usize).min(6);
            let right = arg_bool(args, "right");
            let i = node(col, row, right);
            Ok(json!({
                "ready": p.tick != 0,
                "position": p.x[i].to_array(),
                "velocity": p.v[i].to_array(),
                "pinned": fixed(p.pins, i),
                "split": ((p.broken >> row) & 1) != 0,
            }))
        }
        "mesh" => {
            let positions: Vec<[f32; 3]> = p.x.iter().map(|v| v.to_array()).collect();
            let velocities: Vec<[f32; 3]> = p.v.iter().map(|v| v.to_array()).collect();
            let pinned: Vec<bool> = (0..N).map(|i| fixed(p.pins, i)).collect();
            Ok(json!({
                "ready": p.tick != 0,
                "tick": p.tick,
                "torn": p.broken,
                "positions": positions,
                "velocities": velocities,
                "pinned": pinned,
            }))
        }
        _ => Err(format!("unknown cloth query method: {method}")),
    }
}

fn query_sheet(
    p: &Sheet,
    qr: Option<&QualityRangeComponent>,
    method: &str,
    args: &Value,
) -> Result<Value> {
    let available = p.active && p.tick != 0 && p.authority;
    let instance_tok = if p.owner.is_empty() {
        0
    } else {
        fnv1a_32(&p.owner)
    };
    match method {
        "representation" => Ok(crate::distance::query_json(p, qr)),
        "inspect" => {
            if available {
                Ok(report_metrics(&p.m, p.tick, p.broken))
            } else {
                Ok(report_metrics(&Metrics::default(), 0, 0))
            }
        }
        "flow" => {
            if available {
                Ok(p.flow.report(&p.m, p.tick))
            } else {
                Ok(crate::flow::Flow::default().report(&Metrics::default(), 0))
            }
        }
        "nodes" => {
            let n = p.n as usize;
            let mut pos = vec![[0.0f32; 3]; n];
            let mut vel = vec![[0.0f32; 3]; n];
            let mut pins = vec![false; n];
            if available {
                for i in 0..n {
                    pos[i] = (p.origin + p.x[i]).to_array();
                    vel[i] = p.v[i].to_array();
                    pins[i] = p.pinned[i] != 0;
                }
            }
            let strain = if available {
                p.strain.clone()
            } else {
                vec![0.0; n]
            };
            let mass = if available {
                p.masses.clone()
            } else {
                vec![0.0; n]
            };
            Ok(json!({
                "ready": available,
                "tick": p.tick,
                "instance": instance_tok,
                "authority": p.authority,
                "count": p.n,
                "positions": pos,
                "velocities": vel,
                "pinned": pins,
                "strain": strain,
                "mass": mass,
            }))
        }
        "mesh" => {
            let n = p.n as usize;
            let mut x = vec![[0.0f32; 3]; n];
            let mut v = vec![[0.0f32; 3]; n];
            let mut b = vec![false; n];
            if available {
                for i in 0..n {
                    x[i] = (p.origin + p.x[i]).to_array();
                    v[i] = p.v[i].to_array();
                    b[i] = p.pinned[i] != 0;
                }
            }
            Ok(json!({
                "ready": available,
                "tick": p.tick,
                "torn": if available { p.broken } else { 0 },
                "positions": x,
                "velocities": v,
                "pinned": b,
            }))
        }
        "vertex" => {
            let index = arg_u32(args, "index");
            let i = index as usize;
            let found = available && index < p.n;
            let split = p.weld[..p.seams as usize]
                .iter()
                .any(|s| s.cause != 0 && (s.a == index || s.b == index));
            Ok(json!({
                "ready": found,
                "position": if found { (p.origin + p.x[i]).to_array() } else { [0.0; 3] },
                "velocity": if found { p.v[i].to_array() } else { [0.0; 3] },
                "pinned": found && p.pinned[i] != 0,
                "split": found && split,
            }))
        }
        "attachment" => {
            let target = arg_u32(args, "attachment");
            let a = p.bind[..p.mounts as usize]
                .iter()
                .find(|a| available && a.id == target)
                .cloned()
                .unwrap_or_default();
            Ok(json!({
                "ready": available,
                "tick": p.tick,
                "instance": instance_tok,
                "authority": p.authority,
                "available": a.id != 0,
                "attached": a.attached,
                "automatic": a.automatic,
                "submitted": a.submitted,
                "id": a.id,
                "entity": if a.body.is_empty() { Value::Null } else { Value::String(a.body) },
                "pinned": a.count,
                "point": a.application.to_array(),
                "reaction": a.reaction.to_array(),
                "torque": a.torque.to_array(),
                "error": a.error,
                "strength": a.strength,
                "distance": a.distance,
                "compliance": a.compliance,
            }))
        }
        "contacts" => {
            let s = if available {
                p.stats
            } else {
                Measured::default()
            };
            let depth = if available {
                p.depth.clone()
            } else {
                vec![0.0; p.n as usize]
            };
            Ok(json!({
                "ready": available,
                "tick": p.tick,
                "instance": instance_tok,
                "authority": p.authority,
                "hits": s.contacts,
                "checks": s.checks,
                "residual": s.residual,
                "projection": if available { p.m.depth } else { 0.0 },
                "exhausted": s.exhausted != 0,
                "selfHits": s.self_hits,
                "contactLimit": if available { p.limit } else { 0 },
                "remaining": if available { p.limit.saturating_sub(s.contacts) } else { 0 },
                "requested": s.contacts + s.exhausted,
                "rejections": s.rejections,
                "firstRejected": s.first_rejected,
                "initialTests": s.initial_tests,
                "initialOverlaps": s.initial_overlaps,
                "initialDepth": s.initial_depth,
                "coupledHits": s.coupled_hits,
                "swept": s.sweeps,
                "depth": depth,
            }))
        }
        "stitch" => {
            let seam = arg_u32(args, "seam");
            let segment = arg_u32(args, "segment");
            let s = p.weld[..p.seams as usize]
                .iter()
                .find(|s| available && s.id == seam && s.segment == segment)
                .copied()
                .unwrap_or_default();
            let damage = if s.cause != 0 {
                1.0
            } else {
                s.over as f32 / s.duration.max(1) as f32
            };
            Ok(json!({
                "ready": available,
                "tick": p.tick,
                "instance": instance_tok,
                "authority": p.authority,
                "available": s.id != 0,
                "opened": s.cause != 0,
                "tension": s.tension,
                "damage": damage,
                "gap": s.gap,
                "openedTick": s.at,
                "cause": s.cause,
            }))
        }
        "events" => {
            let mut times = [0u32; 16];
            let mut causes = [0u32; 16];
            let mut seams = [0u32; 16];
            let mut segments = [0u32; 16];
            let offset = arg_u32(args, "offset");
            let count = if available {
                p.events.min(p.history.len() as u32)
            } else {
                0
            };
            let n = count.saturating_sub(offset).min(16);
            for j in 0..n as usize {
                let s = p.weld[p.history[offset as usize + j] as usize];
                times[j] = s.at;
                causes[j] = s.cause;
                seams[j] = s.id;
                segments[j] = s.segment;
            }
            Ok(json!({
                "ready": available,
                "tick": p.tick,
                "instance": instance_tok,
                "authority": p.authority,
                "count": count,
                "returned": n,
                "timestamps": times,
                "causes": causes,
                "seams": seams,
                "segments": segments,
            }))
        }
        "budget" => {
            let s = p.stats;
            Ok(json!({
                "ready": available || p.tick != 0,
                "tick": p.tick,
                "instance": instance_tok,
                "authority": p.authority,
                "version": 1u32,
                "topology": p.topology,
                "binding": p.binding,
                "quality": p.quality,
                "vertices": p.n,
                "triangles": p.triangles,
                "constraints": p.constraints,
                "renderVertices": p.rv,
                "renderFaces": p.rf,
                "substeps": p.substeps,
                "iterations": p.iterations,
                "active": p.active,
                "bytes": if p.active { p.packet_bytes } else { 0 },
                "mass": s.mass,
                "contactLimit": p.limit,
                "limitation": s.limiting,
                "requested": if s.exhausted != 0 { s.contacts + 1 } else { 0 },
                "capacity": if s.exhausted != 0 { p.limit } else { 0 },
                "work": s.work,
                "panels": s.panels,
                "samples": s.samples,
                "origin": p.origin.to_array(),
                "limited": (s.clipped | p.m.clipped) != 0,
                "teleported": s.teleported != 0,
                "tearCount": if available { p.events } else { 0 },
                "anchorError": if available { s.pin_error } else { 0.0 },
            }))
        }
        _ => Err(format!("unknown cloth query method: {method}")),
    }
}

pub fn handle_query(
    state: &ClothState,
    method: &str,
    args: &Value,
    _ctx: &QueryCtx<'_>,
) -> Result<Value> {
    let target = arg_str(args, "target").unwrap_or("");
    let is_sheet = state.sheets.contains_key(target)
        || state
            .entity_records
            .get(target)
            .is_some_and(|r| r.has_indexed_surface());
    if is_sheet || indexed_only(method) {
        let blank = Sheet::default();
        let sheet = state.sheets.get(target).unwrap_or(&blank);
        let qr = state
            .entity_records
            .get(target)
            .and_then(|r| r.quality_range.as_ref());
        return query_sheet(sheet, qr, method, args);
    }
    if let Some(panel) = state.panels.get(target) {
        return query_panel(panel, method, args);
    }
    let blank = Panel::new(target.to_string());
    query_panel(&blank, method, args)
}

pub fn handle_command(
    state: &mut ClothState,
    method: &str,
    args: &Value,
    ctx: &mut TickCtx<'_>,
) -> Result<Value> {
    let target = arg_str(args, "target").unwrap_or("").to_string();
    let is_sheet = state.sheets.contains_key(&target)
        || state
            .entity_records
            .get(&target)
            .is_some_and(|r| r.has_indexed_surface());
    if is_sheet || indexed_only(method) {
        return handle_sheet_command(state, &target, method, args, ctx);
    }
    handle_panel_command(state, &target, method, args)
}

fn handle_panel_command(
    state: &mut ClothState,
    target: &str,
    method: &str,
    args: &Value,
) -> Result<Value> {
    let Some(p) = state.panels.get_mut(target) else {
        return Ok(json!({"accepted": false}));
    };
    let accepted = match method {
        "airflow" => {
            p.flow.set(
                arg_bool(args, "enabled"),
                arg_vec3(args, "mean"),
                arg_vec3(args, "gust"),
                arg_u32(args, "sourceTick"),
                arg_u32(args, "responseTicks"),
            );
            true
        }
        "cut" => {
            let first = arg_u32(args, "first");
            let last = arg_u32(args, "last");
            let seam = arg_u32(args, "seam");
            if first > last || last >= ROWS as u32 || seam != 0 {
                false
            } else {
                for row in first..=last {
                    p.broken |= 1 << row;
                }
                true
            }
        }
        "reset" => {
            p.tick = 0;
            if !arg_bool(args, "preserve") {
                p.broken = 0;
            }
            p.m = Metrics::default();
            true
        }
        "pluck" => {
            let point = arg_vec3(args, "point");
            let delta = arg_vec3(args, "delta");
            let r = arg_f32(args, "radius");
            let mut changed = false;
            if p.tick != 0 && r > 0.0 {
                let r2 = r * r;
                for i in 0..N {
                    let a = 1.0 - (p.x[i] - point).length_squared() / r2;
                    if a > 0.0 && !fixed(p.pins, i) {
                        p.v[i] = vec_limit(p.v[i] + delta * (a * a), 32.0);
                        changed = true;
                    }
                }
            }
            changed
        }
        _ => return Err(format!("unknown cloth command method: {method}")),
    };
    Ok(json!({"accepted": accepted}))
}

fn handle_sheet_command(
    state: &mut ClothState,
    target: &str,
    method: &str,
    args: &Value,
    ctx: &mut TickCtx<'_>,
) -> Result<Value> {
    let mut changed = 0u32;
    if state.entity_records.get(target).is_some_and(|r| r.has_indexed_surface()) {
        // Ensure sheet exists and is initialized from current record data.
        let d = state
            .entity_records
            .get(target)
            .unwrap()
            .load_data(false)?;
        let qr_clone = state
            .entity_records
            .get(target)
            .and_then(|r| r.quality_range.clone());
        let sheet = state
            .sheets
            .entry(target.to_string())
            .or_insert_with(|| Sheet::new(target.to_string()));
        sheet.init(&d, qr_clone.as_ref())?;

        match method {
            "setDistance" => {
                if !sheet.authority && d.level != 0 {
                    let dist = arg_f32(args, "distance");
                    if dist.is_finite()
                        && let Some(qr) = state
                            .entity_records
                            .get_mut(target)
                            .and_then(|r| r.quality_range.as_mut())
                    {
                        qr.distance = dist;
                        changed = 1;
                    }
                }
            }
            "activate" => {
                let active = arg_bool(args, "active");
                if let Some(surf) = state
                    .entity_records
                    .get_mut(target)
                    .and_then(|r| r.surface.as_mut())
                {
                    surf.active = active;
                    changed = 1;
                }
            }
            "airflow" => {
                sheet.flow.set(
                    arg_bool(args, "enabled"),
                    arg_vec3(args, "mean"),
                    arg_vec3(args, "gust"),
                    arg_u32(args, "sourceTick"),
                    arg_u32(args, "responseTicks"),
                );
                changed = 1;
            }
            "cut" => {
                let seam = arg_u32(args, "seam");
                let first = arg_u32(args, "first");
                let last = arg_u32(args, "last");
                if first <= last && seam != 0 {
                    let mut matches = BTreeSet::new();
                    for s in &sheet.weld[..sheet.seams as usize] {
                        if s.id == seam && (first..=last).contains(&s.segment) {
                            matches.insert(s.segment);
                        }
                    }
                    if matches.len() as u64 == (last as u64) - (first as u64) + 1 {
                        for k in 0..sheet.seams as usize {
                            let s = sheet.weld[k];
                            if s.id == seam && (first..=last).contains(&s.segment) {
                                sheet.tear(k, ctx.tick, 1);
                            }
                        }
                        changed = 1;
                    }
                }
            }
            "reset" => {
                if !arg_bool(args, "preserve") {
                    sheet.broken = 0;
                    sheet.events = 0;
                    sheet.history.clear();
                    for s in &mut sheet.weld {
                        s.at = 0;
                        s.cause = 0;
                        s.tension = 0.0;
                        s.over = 0;
                        s.gap = 0.0;
                    }
                }
                sheet.restart = true;
                for a in &mut sheet.bind {
                    a.queued = false;
                }
                changed = 1;
            }
            "pluck" => {
                let r = arg_f32(args, "radius");
                if sheet.tick != 0 && sheet.active && r > 0.0 {
                    let point = arg_vec3(args, "point") - sheet.origin;
                    let dv = arg_vec3(args, "delta");
                    let r2 = r * r;
                    for i in 0..sheet.n as usize {
                        let s = 1.0 - (sheet.x[i] - point).length_squared() / r2;
                        if s > 0.0 && sheet.pinned[i] == 0 {
                            sheet.v[i] = vec_limit(sheet.v[i] + dv * (s * s), 48.0);
                            changed += 1;
                        }
                    }
                }
            }
            "setMaterial" => {
                let region = arg_u32(args, "region");
                let property = arg_u32(args, "property");
                let value = arg_f32(args, "value");
                let bounds = match property {
                    1 => Some((0.01, 20.0)),
                    2 => Some((0.0001, 0.25)),
                    3 => Some((0.0, 1.0)),
                    4 => Some((0.0, 50.0)),
                    5..=8 => Some((0.0, 25.0)),
                    9 => Some((0.0, 360.0)),
                    _ => None,
                };
                if let Some((lo, hi)) = bounds
                    && (lo..=hi).contains(&value)
                    && crate::surface::material_target(&d, region, property)
                {
                    if let Some(slot) = sheet
                        .edits
                        .iter_mut()
                        .find(|e| e.property == property && e.region == region)
                    {
                        slot.value = value;
                    } else {
                        sheet.edits.push(Edit {
                            region,
                            property,
                            value,
                        });
                    }
                    changed = 1;
                }
            }
            "attach" | "release" | "setConstraint" | "submit" => {
                let id = arg_u32(args, "attachment");
                let pos_idx = sheet.bind[..sheet.mounts as usize]
                    .iter()
                    .position(|a| a.id == id);
                if let Some(a_idx) = pos_idx {
                    match method {
                        "attach" => {
                            let body = arg_str(args, "entity")
                                .filter(|s| !s.is_empty())
                                .unwrap_or(target)
                                .to_string();
                            let space = arg_u32(args, "space");
                            let k_opt = d.anchors.ids[..sheet.mounts as usize]
                                .iter()
                                .position(|&v| v == id);
                            let mut valid = k_opt.is_some();
                            if valid && space >= 2 {
                                let k = k_opt.unwrap();
                                valid = BoneHistory::probe_joint(
                                    ctx.pose(),
                                    &body,
                                    d.anchors.nodes[k],
                                )
                                .is_ok();
                            }
                            let has_pose = ctx.physics.pose(&body).is_some()
                                || ctx.poses.contains_key(&body)
                                || state.entity_poses.contains_key(&body);
                            let auto = sheet.bind[a_idx].automatic;
                            let auth_ok = !auto
                                || crate::surface::authorized(
                                    target,
                                    &body,
                                    &state.entity_records,
                                    ctx.physics,
                                );
                            if valid && has_pose && auth_ok {
                                for i in 0..sheet.n as usize {
                                    let slot = d.anchors.slots[i] as usize;
                                    if slot != 0 && d.anchors.ids[slot - 1] == id {
                                        sheet.target[i] = sheet.x[i];
                                    }
                                }
                                let a = &mut sheet.bind[a_idx];
                                a.attached = true;
                                a.relocated = true;
                                a.mode = arg_u32(args, "mode");
                                a.space = space;
                                a.point = arg_vec3(args, "point");
                                if space == 1 {
                                    // As authored: `sheet.rebase` holds the moves of the origin.
                                    a.point -= state.frame;
                                }
                                a.body = body;
                                changed = 1;
                            }
                        }
                        "release" => {
                            let a = &mut sheet.bind[a_idx];
                            a.attached = false;
                            a.queued = false;
                            changed = 1;
                        }
                        "setConstraint" => {
                            let a = &mut sheet.bind[a_idx];
                            a.strength = arg_f32(args, "strength");
                            a.distance = arg_f32(args, "distance");
                            a.compliance = arg_f32(args, "compliance");
                            changed = 1;
                        }
                        "submit" => {
                            let a = &sheet.bind[a_idx];
                            let ok = sheet.authority
                                && !a.automatic
                                && !a.queued
                                && !a.submitted
                                && a.attached
                                && sheet.tick != 0
                                && arg_u32(args, "tick") == sheet.tick
                                && crate::surface::authorized(
                                    target,
                                    &a.body,
                                    &state.entity_records,
                                    ctx.physics,
                                );
                            if ok {
                                let a = &mut sheet.bind[a_idx];
                                a.queued = true;
                                a.scale = arg_f32(args, "scale");
                                changed = 1;
                            }
                        }
                        _ => {}
                    }
                }
            }
            _ => return Err(format!("unknown cloth command method: {method}")),
        }
    }

    if indexed_only(method) && method != "setDistance" {
        Ok(json!({
            "accepted": changed > 0,
            "changed": changed,
            "recook": false,
        }))
    } else {
        Ok(json!({
            "accepted": changed > 0,
        }))
    }
}

/// Complete Psychoscript component & method schema for `pe-cloth`.
pub fn build_script_schema() -> PluginScriptSchema {
    let vec3 = json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3});
    let target_prop = json!({"type": ["string", "null"]});
    let accepted = json!({"type": "object", "required": ["accepted"], "properties": {"accepted": {"type": "boolean"}}});
    let indexed_ack = json!({
        "type": "object",
        "required": ["accepted", "changed", "recook"],
        "properties": {
            "accepted": {"type": "boolean"},
            "changed": {"type": "integer"},
            "recook": {"type": "boolean"}
        }
    });
    let target_only = json!({"type": "object", "properties": {"target": target_prop}});

    PluginScriptSchema {
        components: vec![
            ComponentSchemaDesc {
                name: FabricComponent::COMPONENT_NAME,
                summary: FabricComponent::COMPONENT_SUMMARY,
                schema: FabricComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: ReactionBodyComponent::COMPONENT_NAME,
                summary: ReactionBodyComponent::COMPONENT_SUMMARY,
                schema: ReactionBodyComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: SurfaceComponent::COMPONENT_NAME,
                summary: SurfaceComponent::COMPONENT_SUMMARY,
                schema: SurfaceComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: TextileComponent::COMPONENT_NAME,
                summary: TextileComponent::COMPONENT_SUMMARY,
                schema: TextileComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: AnchorsComponent::COMPONENT_NAME,
                summary: AnchorsComponent::COMPONENT_SUMMARY,
                schema: AnchorsComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: StitchesComponent::COMPONENT_NAME,
                summary: StitchesComponent::COMPONENT_SUMMARY,
                schema: StitchesComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: RenderComponent::COMPONENT_NAME,
                summary: RenderComponent::COMPONENT_SUMMARY,
                schema: RenderComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: ScatterComponent::COMPONENT_NAME,
                summary: ScatterComponent::COMPONENT_SUMMARY,
                schema: ScatterComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: PlaybackComponent::COMPONENT_NAME,
                summary: PlaybackComponent::COMPONENT_SUMMARY,
                schema: PlaybackComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: GarmentComponent::COMPONENT_NAME,
                summary: GarmentComponent::COMPONENT_SUMMARY,
                schema: GarmentComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: WardrobeComponent::COMPONENT_NAME,
                summary: WardrobeComponent::COMPONENT_SUMMARY,
                schema: WardrobeComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: GarmentSetComponent::COMPONENT_NAME,
                summary: GarmentSetComponent::COMPONENT_SUMMARY,
                schema: GarmentSetComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: SupportStartComponent::COMPONENT_NAME,
                summary: SupportStartComponent::COMPONENT_SUMMARY,
                schema: SupportStartComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: QualityRangeComponent::COMPONENT_NAME,
                summary: QualityRangeComponent::COMPONENT_SUMMARY,
                schema: QualityRangeComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: EdgeCurvesComponent::COMPONENT_NAME,
                summary: EdgeCurvesComponent::COMPONENT_SUMMARY,
                schema: EdgeCurvesComponent::component_schema(),
            },
            ComponentSchemaDesc {
                name: EmblemComponent::COMPONENT_NAME,
                summary: EmblemComponent::COMPONENT_SUMMARY,
                schema: EmblemComponent::component_schema(),
            },
        ],
        methods: vec![
            // 11 Queries
            ScriptMethodDesc::query(
                "inspect",
                "Inspect physical telemetry (wind, air force, reaction, torque, strain, tension, opening, energy, contacts, torn) for a cloth panel or indexed sheet.",
                target_only.clone(),
                json!({"type": "object"}),
            ),
            ScriptMethodDesc::query(
                "flow",
                "Inspect script-mediated airflow filter state for a cloth target.",
                target_only.clone(),
                json!({"type": "object"}),
            ),
            ScriptMethodDesc::query(
                "vertex",
                "Read world position, velocity, pin flag, and seam-split flag for one cloth vertex.",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "row": {"type": "integer"},
                        "column": {"type": "integer"},
                        "right": {"type": "boolean"},
                        "index": {"type": "integer"}
                    }
                }),
                json!({"type": "object"}),
            ),
            ScriptMethodDesc::query(
                "mesh",
                "Read all 56 split-leaf node positions, velocities, and pin flags.",
                target_only.clone(),
                json!({"type": "object"}),
            ),
            ScriptMethodDesc::query(
                "nodes",
                "Read all indexed cloth vertex positions, velocities, pin flags, strain, and nodal masses.",
                target_only.clone(),
                json!({"type": "object"}),
            ),
            ScriptMethodDesc::query(
                "contacts",
                "Read collision contact counts, residual penetration, self-hits, swept counts, and per-node contact depths.",
                target_only.clone(),
                json!({"type": "object"}),
            ),
            ScriptMethodDesc::query(
                "attachment",
                "Inspect one named attachment group (reaction force, torque, pin error, compliance, target entity).",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "attachment": {"type": "integer"}
                    }
                }),
                json!({"type": "object"}),
            ),
            ScriptMethodDesc::query(
                "stitch",
                "Inspect tension, damage fraction, opening gap, and tear cause for one seam stitch segment.",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "seam": {"type": "integer"},
                        "segment": {"type": "integer"}
                    }
                }),
                json!({"type": "object"}),
            ),
            ScriptMethodDesc::query(
                "events",
                "Read chronological seam-tear event log for an indexed cloth sheet.",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "offset": {"type": "integer"}
                    }
                }),
                json!({"type": "object"}),
            ),
            ScriptMethodDesc::query(
                "budget",
                "Read topology/binding IDs, vertex/triangle/constraint counts, solver work, and active budget diagnostics.",
                target_only.clone(),
                json!({"type": "object"}),
            ),
            ScriptMethodDesc::query(
                "representation",
                "Read cosmetic LOD quality representation mode, distance thresholds, and clip refusal status.",
                target_only.clone(),
                json!({"type": "object"}),
            ),
            // 11 Commands
            ScriptMethodDesc::command(
                "airflow",
                "Supply a script-mediated mean and gust wind velocity override for a cloth entity.",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "enabled": {"type": "boolean"},
                        "mean": vec3,
                        "gust": vec3,
                        "sourceTick": {"type": "integer"},
                        "responseTicks": {"type": "integer"}
                    }
                }),
                accepted.clone(),
            ),
            ScriptMethodDesc::command(
                "cut",
                "Cut a contiguous range of seam segments on a split-leaf panel or indexed sheet.",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "seam": {"type": "integer"},
                        "first": {"type": "integer"},
                        "last": {"type": "integer"}
                    }
                }),
                accepted.clone(),
            ),
            ScriptMethodDesc::command(
                "reset",
                "Reset cloth particles to rest shape (optionally preserving torn seams).",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "preserve": {"type": "boolean"}
                    }
                }),
                accepted.clone(),
            ),
            ScriptMethodDesc::command(
                "pluck",
                "Inject a smooth radial velocity impulse into unpinned cloth vertices.",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "point": vec3,
                        "delta": vec3,
                        "radius": {"type": "number"}
                    }
                }),
                accepted.clone(),
            ),
            ScriptMethodDesc::command(
                "activate",
                "Enable or pause simulation of an indexed cloth sheet.",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "active": {"type": "boolean"}
                    }
                }),
                indexed_ack.clone(),
            ),
            ScriptMethodDesc::command(
                "attach",
                "Re-attach or relocate a named attachment group to a body, world point, socket, or bone.",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "attachment": {"type": "integer"},
                        "entity": target_prop,
                        "mode": {"type": "integer"},
                        "space": {"type": "integer"},
                        "point": vec3
                    }
                }),
                indexed_ack.clone(),
            ),
            ScriptMethodDesc::command(
                "release",
                "Release a named attachment group.",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "attachment": {"type": "integer"}
                    }
                }),
                indexed_ack.clone(),
            ),
            ScriptMethodDesc::command(
                "setConstraint",
                "Update strength, max distance, and compliance on a named attachment group.",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "attachment": {"type": "integer"},
                        "strength": {"type": "number"},
                        "distance": {"type": "number"},
                        "compliance": {"type": "number"}
                    }
                }),
                indexed_ack.clone(),
            ),
            ScriptMethodDesc::command(
                "setMaterial",
                "Override a bounded material property (density, thickness, friction, damping, compliance, bend, grain) on a region or edge group.",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "region": {"type": "integer"},
                        "property": {"type": "integer"},
                        "value": {"type": "number"}
                    }
                }),
                indexed_ack.clone(),
            ),
            ScriptMethodDesc::command(
                "submit",
                "Submit an attachment group's measured reaction force and torque to an authorized dynamic body.",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "attachment": {"type": "integer"},
                        "tick": {"type": "integer"},
                        "scale": {"type": "number"}
                    }
                }),
                indexed_ack,
            ),
            ScriptMethodDesc::command(
                "setDistance",
                "Update the camera distance for cosmetic QualityRange LOD selection.",
                json!({
                    "type": "object",
                    "properties": {
                        "target": target_prop,
                        "distance": {"type": "number"}
                    }
                }),
                accepted,
            ),
        ],
    }
}
