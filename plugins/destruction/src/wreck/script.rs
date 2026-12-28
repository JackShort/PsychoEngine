//! What a game's script can ask of breakable models and do to them.
use super::fall::Strike;
use super::*;
use crate::requests::{arg_f32, arg_u32, arg_vec3};
use crate::{ABSENT, MALFORMED, Reply};
use serde_json::{Value, json};
use world::plugin::ScriptMethodDesc;

/// Rows of one page of `breaks`.
const PAGE: usize = 64;

pub fn methods() -> Vec<ScriptMethodDesc> {
    let vec3 = json!({"type": "array", "items": {"type": "number"}, "minItems": 3, "maxItems": 3});
    let entity = json!({"type": "entity"});
    let list = |of: Value| json!({"type": "array", "items": of});
    let (int, num) = (json!({"type": "integer"}), json!({"type": "number"}));
    let ack = json!({"type": "object", "required": ["accepted", "code", "affected", "effective"], "properties": {
        "accepted": {"type": "boolean"}, "code": int, "affected": int, "effective": int
    }});
    vec![
        ScriptMethodDesc::query(
            "condition",
            "Read the health of a breakable model, how many of its pieces stand or move, and the height that still stands.",
            json!({"type": "object", "properties": {"target": entity}}),
            json!({"type": "object", "properties": {
                "available": {"type": "boolean"}, "health": num, "most": num, "standing": int, "pieces": int, "moving": int,
                "top": num, "broken": {"type": "boolean"}, "falling": {"type": "boolean"}
            }}),
        ),
        ScriptMethodDesc::query(
            "breaks",
            "Read up to 64 things that happened to breakable models after a sequence number, oldest first: hit, loose, crumble, land and collapse.",
            json!({"type": "object", "properties": {"after": int}}),
            json!({"type": "object", "properties": {
                "through": int, "missed": int, "count": int, "sequence": list(int.clone()), "tick": list(int.clone()), "target": list(json!({"type": "string"})),
                "kind": list(json!({"type": "string"})), "point": list(vec3.clone()), "size": list(num.clone()), "volume": list(num.clone()),
                "speed": list(num.clone()), "cause": list(int.clone()), "material": list(json!({"type": "string"}))
            }}),
        ),
        ScriptMethodDesc::command(
            "holdWrecks",
            "Hold or resume all breakable models while the game keeps ticking. Returns BUSY if loose pieces are in shared physics.",
            json!({"type": "object", "required": ["on"], "properties": {"on": {"type": "boolean"}}}),
            ack.clone(),
        ),
        ScriptMethodDesc::command(
            "strike",
            "Damage breakable models around a world point, or along the line to another point. Without a target it reaches all of them within the radius. Pieces that are worn out break off.",
            json!({"type": "object", "properties": {
                "target": entity, "point": vec3, "to": vec3, "radius": {"type": "number", "minimum": 0}, "damage": {"type": "number", "minimum": 0},
                "impulse": {"type": "number", "minimum": 0}, "cause": int
            }}),
            ack.clone(),
        ),
        ScriptMethodDesc::command(
            "collapse",
            "Bring a breakable model down, whatever is left of it.",
            json!({"type": "object", "properties": {"target": entity, "cause": int}}),
            ack.clone(),
        ),
        ScriptMethodDesc::command(
            "repair",
            "Make a breakable model whole again and take its loose pieces and heaps away.",
            json!({"type": "object", "properties": {"target": entity}}),
            ack.clone(),
        ),
        ScriptMethodDesc::command(
            "applyField",
            "Apply an immediate or scheduled spatial field (strain, impulse, radialVelocity, crumble, anchor, releaseAnchor, wake, sleep, repair) across one or all breakable models.",
            json!({"type": "object", "properties": {
                "target": entity,
                "shape": {"type": "string", "enum": ["uniform", "sphere", "box", "slab", "cylinder", "ray"]},
                "mode": {"type": "string", "enum": ["strain", "impulse", "radialVelocity", "crumble", "anchor", "releaseAnchor", "wake", "sleep", "repair"]},
                "falloff": {"type": "string", "enum": ["none", "linear", "quadratic"]},
                "point": vec3, "to": vec3, "extent": vec3, "radius": num,
                "amount": num, "damage": num, "impulse": num, "direction": vec3,
                "cause": int, "delay": int, "duration": int
            }}),
            ack.clone(),
        ),
        ScriptMethodDesc::command(
            "cancelField",
            "Cancel an active scheduled spatial field on breakable models by its field ID.",
            json!({"type": "object", "properties": {"field": int}}),
            ack.clone(),
        ),
        ScriptMethodDesc::command(
            "union",
            "Weld multiple breakable entities into a shared Cluster Union so structural support and collapse span across entity seams.",
            json!({"type": "object", "required": ["group", "targets"], "properties": {
                "group": {"type": "string"}, "targets": list(entity.clone())
            }}),
            ack.clone(),
        ),
        ScriptMethodDesc::command(
            "unweld",
            "Detach a breakable entity from its Cluster Union, re-evaluating support for it and its former partners.",
            json!({"type": "object", "required": ["target"], "properties": {"target": entity}}),
            ack.clone(),
        ),
        ScriptMethodDesc::query(
            "fields",
            "List active scheduled spatial fields on breakable models.",
            json!({"type": "object", "properties": {}}),
            json!({"type": "object", "properties": {"count": int, "fields": list(json!({"type": "object"}))}}),
        ),
        ScriptMethodDesc::query(
            "unions",
            "Inspect active cross-entity Cluster Unions and their member entity IDs.",
            json!({"type": "object", "properties": {}}),
            json!({"type": "object", "properties": {"count": int, "groups": {"type": "object"}}}),
        ),
        ScriptMethodDesc::query(
            "inspectBreakable",
            "Inspect live structural stress ratios, per-piece states, cluster IDs, lump colliders, and ready-to-render debugLines for debug-draw overlays.",
            json!({"type": "object", "required": ["target"], "properties": {
                "target": entity, "lines": {"type": "boolean"}, "hulls": {"type": "boolean"}, "clusters": {"type": "boolean"}
            }}),
            json!({"type": "object", "properties": {
                "available": {"type": "boolean"}, "broken": {"type": "boolean"}, "falling": {"type": "boolean"},
                "levels": int, "maxStressRatio": num, "parts": list(json!({"type": "object"})),
                "joins": list(json!({"type": "object"})), "lumps": list(json!({"type": "object"})),
                "debugLines": list(json!({"type": "object"}))
            }}),
        ),
        ScriptMethodDesc::command(
            "cacheRecord",
            "Start or stop recording a deterministic destruction cache track for a breakable entity.",
            json!({"type": "object", "required": ["target"], "properties": {
                "target": entity, "name": {"type": "string"}, "stop": {"type": "boolean"}
            }}),
            ack.clone(),
        ),
        ScriptMethodDesc::command(
            "cachePlay",
            "Play back a recorded destruction cache track on a breakable entity with zero rigid-body physics overhead.",
            json!({"type": "object", "required": ["target", "name"], "properties": {
                "target": entity, "name": {"type": "string"}, "tick": num, "rate": num,
                "loop": {"type": "boolean"}, "paused": {"type": "boolean"}, "emitEvents": {"type": "boolean"}
            }}),
            ack.clone(),
        ),
        ScriptMethodDesc::command(
            "cacheSeek",
            "Scrub an active destruction cache playback forward or backward to any tick.",
            json!({"type": "object", "required": ["target", "tick"], "properties": {
                "target": entity, "tick": num, "paused": {"type": "boolean"}
            }}),
            ack.clone(),
        ),
        ScriptMethodDesc::command(
            "cacheStop",
            "Stop active destruction cache playback on a breakable entity.",
            json!({"type": "object", "required": ["target"], "properties": {"target": entity}}),
            ack.clone(),
        ),
        ScriptMethodDesc::command(
            "cacheLoad",
            "Load an exported deterministic destruction cache track by name.",
            json!({"type": "object", "required": ["name", "track"], "properties": {
                "name": {"type": "string"}, "track": {"type": "object"}
            }}),
            ack,
        ),
        ScriptMethodDesc::query(
            "cacheExport",
            "Export a recorded or loaded deterministic destruction cache track as JSON.",
            json!({"type": "object", "required": ["name"], "properties": {"name": {"type": "string"}}}),
            json!({"type": "object", "properties": {"available": {"type": "boolean"}, "name": {"type": "string"}, "track": {"type": "object"}}}),
        ),
        ScriptMethodDesc::query(
            "caches",
            "List stored destruction caches, active recorders, and active playbacks.",
            json!({"type": "object", "properties": {}}),
            json!({"type": "object", "properties": {
                "tracks": list(json!({"type": "object"})),
                "recording": list(json!({"type": "string"})),
                "playing": list(json!({"type": "object"}))
            }}),
        ),
    ]
}

pub fn query(w: &Wrecks, method: &str, args: &Value, ctx: &world::plugin::QueryCtx<'_>) -> Option<Value> {
    match method {
        "condition" => Some(match w.condition(args["target"].as_str().unwrap_or("")) {
            None => json!({"available": false, "health": 0., "most": 0., "standing": 0, "pieces": 0, "moving": 0, "top": 0., "broken": false, "falling": false}),
            Some(c) => json!({"available": true, "health": c.health, "most": c.most, "standing": c.standing, "pieces": c.pieces, "moving": c.moving,
                "top": c.top, "broken": c.broken, "falling": c.falling}),
        }),
        "breaks" => {
            let after = arg_u32(args, "after");
            let rows: Vec<&Break> = w.log.rows.iter().filter(|r| r.sequence > after).take(PAGE).collect();
            let oldest = w.log.rows.front().map_or(w.log.sequence + 1, |r| r.sequence);
            let each = |f: &dyn Fn(&Break) -> Value| Value::Array(rows.iter().map(|r| f(r)).collect());
            Some(json!({
                "through": rows.last().map_or(w.log.sequence.min(after), |r| r.sequence), "missed": oldest.saturating_sub(after + 1), "count": rows.len(),
                "sequence": each(&|r| r.sequence.into()), "tick": each(&|r| r.tick.into()), "target": each(&|r| r.target.clone().into()),
                "kind": each(&|r| json!(r.kind)), "point": each(&|r| json!(r.point)), "size": each(&|r| json!(r.size)), "volume": each(&|r| json!(r.volume)),
                "speed": each(&|r| json!(r.speed)), "cause": each(&|r| r.cause.into()),
                "material": each(&|r| w.defs.get(&r.target).map_or("", |d| {
                    d.table.materials.get(usize::from(r.material)).unwrap_or(&d.table.matter).name.as_str()
                }).into()),
            }))
        }
        "fields" => {
            let list: Vec<Value> = w
                .scheduled_fields()
                .iter()
                .map(|sf| {
                    json!({
                        "id": sf.id,
                        "target": sf.target,
                        "start": sf.start,
                        "end": sf.end,
                        "shape": sf.field.shape,
                        "mode": sf.field.mode,
                        "point": sf.field.point,
                        "extent": sf.field.extent,
                        "amount": sf.field.amount,
                    })
                })
                .collect();
            Some(json!({"count": list.len(), "fields": list}))
        }
        "unions" => {
            let groups: serde_json::Map<String, Value> = w
                .unions()
                .iter()
                .map(|(g, m)| (g.clone(), json!(m.iter().collect::<Vec<_>>())))
                .collect();
            Some(json!({"count": groups.len(), "groups": groups}))
        }
        "inspectBreakable" => {
            let target = args["target"].as_str().unwrap_or("");
            Some(w.inspect(target, args, ctx))
        }
        "cacheExport" => {
            let name = args["name"].as_str().unwrap_or("");
            Some(match w.cache_track(name) {
                Some(track) => json!({"available": true, "name": name, "track": track}),
                None => json!({"available": false, "name": name}),
            })
        }
        "caches" => {
            let tracks: Vec<Value> = w
                .caches
                .iter()
                .map(|(n, t)| json!({"name": n, "length": t.length, "frames": t.frames.len(), "events": t.events.len(), "parts": t.parts}))
                .collect();
            let recording: Vec<&str> = w.recorders.keys().map(String::as_str).collect();
            let playing: Vec<Value> = w
                .playbacks
                .iter()
                .map(|(t, p)| json!({"target": t, "name": p.name, "tick": p.tick_f, "rate": p.rate, "paused": p.paused, "loop": p.looping}))
                .collect();
            Some(json!({"tracks": tracks, "recording": recording, "playing": playing}))
        }
        _ => None,
    }
}

fn hold(w: &mut Wrecks, args: &Value, tick: u32) -> Reply {
    let Some(on) = args["on"].as_bool() else { return Reply::fail(MALFORMED) };
    let changed = on != w.clock.since.is_some();
    if changed && on {
        // The shared solver would keep moving these while we were held.
        // Refuse a partial pause rather than lose contacts or velocities.
        if w.live.iter().any(|(_, w)| w.groups.iter().any(|g| g.solid)) {
            return Reply::fail(crate::BUSY);
        }
        w.clock.since = Some(tick);
    } else if !on && let Some(start) = w.clock.since.take() {
        w.clock.skipped = w.clock.skipped.saturating_add(tick.saturating_sub(start));
    }
    Reply::ok(u32::from(changed), w.clock.tick(tick))
}

pub fn command(w: &mut Wrecks, method: &str, args: &Value, ctx: &mut TickCtx<'_>) -> Result<Option<Value>> {
    if method == "holdWrecks" {
        return Ok(Some(hold(w, args, ctx.tick).to_json()));
    }
    if w.clock.since.is_some() {
        return Ok(Some(Reply::fail(crate::BUSY).to_json()));
    }
    let ctx = &mut w.clock.local(ctx);
    let target = args["target"].as_str().filter(|t| !t.is_empty());
    let known = |w: &Wrecks| target.is_some_and(|t| w.defs.contains_key(t));
    let reply = match method {
        "strike" => {
            let (damage, radius) = (arg_f32(args, "damage"), arg_f32(args, "radius"));
            let from = Vec3::from_array(arg_vec3(args, "point"));
            if target.is_some() && !known(w) {
                Reply::fail(ABSENT)
            } else if args["point"].as_array().is_none_or(|p| p.len() != 3) || !(0. ..=1e9).contains(&damage) || !(0. ..=1e4).contains(&radius) || from.length() > 1e6 {
                Reply::fail(MALFORMED)
            } else {
                let to = if args["to"].is_array() { arg_vec3(args, "to").into() } else { from };
                let impulse = args["impulse"].as_f64().map(|v| (v as f32).clamp(0., 1e12));
                let blow = Strike { from, to, radius, damage, impulse, cause: arg_u32(args, "cause") };
                Reply::ok(w.strike(ctx, target, &blow).len() as u32, ctx.tick)
            }
        }
        "collapse" => match target.filter(|_| known(w)) {
            Some(t) => Reply::ok(w.collapse(ctx, t, arg_u32(args, "cause")).into(), ctx.tick),
            None => Reply::fail(ABSENT),
        },
        "repair" => match target.filter(|_| known(w)) {
            Some(t) => Reply::ok(w.repair(ctx, t)?.into(), ctx.tick),
            None => Reply::fail(ABSENT),
        },
        "applyField" => {
            if target.is_some() && !known(w) {
                Reply::fail(ABSENT)
            } else {
                match parse_field(args) {
                    Ok(field) => match w.submit_field(ctx, target, field) {
                        Ok((count, eff)) => Reply::ok(count, eff),
                        Err(_) => Reply::fail(crate::BUSY),
                    },
                    Err(code) => Reply::fail(code),
                }
            }
        }
        "cancelField" => {
            let id = arg_u32(args, "field");
            if id == 0 {
                Reply::fail(crate::RANGE)
            } else if w.cancel_field(id) {
                Reply::ok(1, ctx.tick)
            } else {
                Reply::fail(crate::NO_MATCH)
            }
        }
        "union" => {
            let Some(group) = args.get("group").and_then(Value::as_str).filter(|g| world::valid_id(g)) else {
                return Ok(Some(Reply::fail(MALFORMED).to_json()));
            };
            let Some(targets) = args.get("targets").and_then(Value::as_array) else {
                return Ok(Some(Reply::fail(MALFORMED).to_json()));
            };
            let ids: Vec<String> = targets.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect();
            if ids.is_empty() {
                Reply::fail(crate::NO_MATCH)
            } else {
                let added = w.join_union(group, &ids);
                if added == 0 { Reply::fail(ABSENT) } else { Reply::ok(added, ctx.tick) }
            }
        }
        "unweld" => match target.filter(|_| known(w)) {
            Some(t) => {
                if w.leave_union(t) {
                    Reply::ok(1, ctx.tick)
                } else {
                    Reply::fail(crate::NO_MATCH)
                }
            }
            None => Reply::fail(ABSENT),
        },
        "cacheRecord" => match target.filter(|_| known(w)) {
            Some(t) => {
                if args.get("stop").and_then(Value::as_bool).unwrap_or(false) {
                    if w.cache_record_stop(t).is_some() {
                        Reply::ok(1, ctx.tick)
                    } else {
                        Reply::fail(crate::NO_MATCH)
                    }
                } else {
                    let Some(name) = args.get("name").and_then(Value::as_str).filter(|n| world::valid_id(n)) else {
                        return Ok(Some(Reply::fail(MALFORMED).to_json()));
                    };
                    match w.cache_record_start(ctx, t, name) {
                        Ok(true) => Reply::ok(1, ctx.tick),
                        Ok(false) => Reply::fail(ABSENT),
                        Err(_) => Reply::fail(crate::BUSY),
                    }
                }
            }
            None => Reply::fail(ABSENT),
        },
        "cachePlay" => match target.filter(|_| known(w)) {
            Some(t) => {
                let Some(name) = args.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()) else {
                    return Ok(Some(Reply::fail(MALFORMED).to_json()));
                };
                let tick = args.get("tick").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                let rate = args.get("rate").and_then(Value::as_f64).unwrap_or(1.0) as f32;
                let looping = args.get("loop").and_then(Value::as_bool).unwrap_or(false);
                let paused = args.get("paused").and_then(Value::as_bool).unwrap_or(false);
                let emit_events = args.get("emitEvents").and_then(Value::as_bool).unwrap_or(true);
                if !tick.is_finite() || !rate.is_finite() {
                    Reply::fail(MALFORMED)
                } else {
                    match w.cache_play(ctx, t, name, tick, rate, looping, paused, emit_events) {
                        Ok(true) => Reply::ok(1, ctx.tick),
                        Ok(false) => Reply::fail(crate::NO_MATCH),
                        Err(_) => Reply::fail(MALFORMED),
                    }
                }
            }
            None => Reply::fail(ABSENT),
        },
        "cacheSeek" => match target.filter(|_| known(w)) {
            Some(t) => {
                let Some(tick) = args.get("tick").and_then(Value::as_f64).map(|v| v as f32).filter(|v| v.is_finite()) else {
                    return Ok(Some(Reply::fail(MALFORMED).to_json()));
                };
                let paused = args.get("paused").and_then(Value::as_bool);
                if w.cache_seek(t, tick, paused) {
                    Reply::ok(1, ctx.tick)
                } else {
                    Reply::fail(crate::NO_MATCH)
                }
            }
            None => Reply::fail(ABSENT),
        },
        "cacheStop" => match target.filter(|_| known(w)) {
            Some(t) => {
                if w.cache_stop(ctx, t)? {
                    Reply::ok(1, ctx.tick)
                } else {
                    Reply::fail(crate::NO_MATCH)
                }
            }
            None => Reply::fail(ABSENT),
        },
        "cacheLoad" => {
            let Some(name) = args.get("name").and_then(Value::as_str).filter(|n| world::valid_id(n)) else {
                return Ok(Some(Reply::fail(MALFORMED).to_json()));
            };
            let Some(raw) = args.get("track") else {
                return Ok(Some(Reply::fail(MALFORMED).to_json()));
            };
            match serde_json::from_value::<CacheTrack>(raw.clone()) {
                Ok(track) => match w.cache_load(name, track) {
                    Ok(()) => Reply::ok(1, ctx.tick),
                    Err(_) => Reply::fail(MALFORMED),
                },
                Err(_) => Reply::fail(MALFORMED),
            }
        }
        _ => return Ok(None),
    };
    Ok(Some(reply.to_json()))
}

fn parse_field(args: &Value) -> std::result::Result<Field, u32> {
    let shape = match args.get("shape") {
        None | Some(Value::Null) => FieldShape::Sphere,
        Some(v) => serde_json::from_value(v.clone()).map_err(|_| MALFORMED)?,
    };
    let mode = match args.get("mode") {
        None | Some(Value::Null) => FieldMode::Strain,
        Some(v) => serde_json::from_value(v.clone()).map_err(|_| MALFORMED)?,
    };
    let falloff = match args.get("falloff") {
        None | Some(Value::Null) => FieldFalloff::Quadratic,
        Some(v) => serde_json::from_value(v.clone()).map_err(|_| MALFORMED)?,
    };
    let point = if args["point"].is_array() { arg_vec3(args, "point") } else { [0.; 3] };
    if !point.iter().all(|v| v.is_finite() && v.abs() <= 1e6) {
        return Err(MALFORMED);
    }
    let to = if args["to"].is_array() { Some(arg_vec3(args, "to")) } else { None };
    let extent = if args["extent"].is_array() {
        arg_vec3(args, "extent")
    } else if let Some(r) = args.get("radius").and_then(Value::as_f64) {
        [r as f32; 3]
    } else {
        [3.0; 3]
    };
    if !extent.iter().all(|v| v.is_finite() && v.abs() <= 1e4) {
        return Err(MALFORMED);
    }
    let amount = args
        .get("amount")
        .or_else(|| args.get("damage"))
        .and_then(Value::as_f64)
        .map(|v| v as f32)
        .unwrap_or(0.0);
    if !amount.is_finite() || !(-1e9..=1e9).contains(&amount) {
        return Err(MALFORMED);
    }
    let impulse = args.get("impulse").and_then(Value::as_f64).map(|v| (v as f32).clamp(0., 1e12));
    let direction = if args["direction"].is_array() { Some(arg_vec3(args, "direction")) } else { None };
    let cause = arg_u32(args, "cause");
    let delay = arg_u32(args, "delay");
    let duration = arg_u32(args, "duration").max(1);
    if delay > 36_000 || duration > 36_000 {
        return Err(crate::RANGE);
    }
    Ok(Field { shape, mode, falloff, point, to, extent, amount, impulse, direction, cause, delay, duration })
}
