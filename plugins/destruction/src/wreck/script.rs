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
            ack,
        ),
    ]
}

pub fn query(w: &Wrecks, method: &str, args: &Value) -> Option<Value> {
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
                "material": each(&|r| w.defs.get(&r.target).map_or("", |d| &d.table.matter.name).into()),
            }))
        }
        _ => None,
    }
}

pub fn command(w: &mut Wrecks, method: &str, args: &Value, ctx: &mut TickCtx<'_>) -> Result<Option<Value>> {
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
        _ => return Ok(None),
    };
    Ok(Some(reply.to_json()))
}
