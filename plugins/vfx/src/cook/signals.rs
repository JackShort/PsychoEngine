//! Resolve update IDs and scalar attribute names after lowering both endpoints.
//! Only numeric slots and keys cross the fixed-tick boundary.
use super::*;

#[derive(Clone, Copy)]
struct Scalar {
    lane: usize,
    min: f32,
    max: f32,
}

fn scalar(s: &System, doc: &Value, program: usize, id: &str, written: bool) -> Check<Scalar> {
    let report = &s.modules[program];
    let field = &report["attributes"][id];
    if field["type"] != "number" {
        return Err(format!("expected a declared number attribute, got {id:?}"));
    }
    if written && report["outputTypes"][id] != "number" {
        return Err(format!("module does not write {id:?}"));
    }
    let declaration = &doc["modules"][program]["attributes"][id];
    let lane = field["slot"].as_u64().ok_or("missing attribute lane")? as usize;
    Ok(Scalar {
        lane,
        min: declaration["min"].as_f64().unwrap_or(-1e12) as f32,
        max: declaration["max"].as_f64().unwrap_or(1e12) as f32,
    })
}

fn destination(s: &System, doc: &Value, target: usize, id: &str, from: Scalar) -> Check<usize> {
    let e = &s.plan.emitters[target];
    let mut slot = None;
    for m in &e.modules[..e.module_count as usize] {
        if m.op!=op::CUSTOM && !op::initializer(m.op) {
            continue;
        }
        let p = m.mode as usize;
        if s.modules[p]["attributes"].get(id).is_none() {
            continue;
        }
        let to = scalar(s, doc, p, id, false)?;
        if from.min < to.min || from.max > to.max {
            return Err(format!(
                "copy.{id}: source bounds [{},{}] exceed child bounds [{},{}]",
                from.min, from.max, to.min, to.max
            ));
        }
        // behavior::lower already checks matching slots and initializers.
        slot = Some(to.lane);
    }
    slot.ok_or_else(|| {
        format!(
            "copy.{id}: no declared child attribute on {}",
            s.names[target]
        )
    })
}

fn compile(s: &System, doc: &Value, i: usize, j: usize, v: &Value) -> Check<Signal> {
    if v.get("version").is_none() {
        return Err("version: module events require version 1".into());
    }
    uint(v, "version", 1, 1, 1)?;
    let id = name(string(v, "name")?)?;
    let code = key(id);
    if s.plan.signals[i][..j].iter().any(|prev| prev.key == code) {
        return Err(format!("name: duplicate or colliding event {id:?}"));
    }
    let source = &doc["emitters"][i];
    let step = string(v, "module")?;
    let step = arr(source, "update", 1, 16)?
        .iter()
        .position(|node| node["id"] == step)
        .ok_or_else(|| format!("module: expected a custom update ID, got {step:?}"))?;
    let e = &s.plan.emitters[i];
    let node = e.modules[step];
    if node.op != op::CUSTOM {
        return Err("module: expected a custom update step".into());
    }
    let program = node.mode as usize;
    let input = scalar(s, doc, program, string(v, "attribute")?, true)
        .map_err(|reason| format!("attribute: {reason}"))?;
    let mut signal = Signal {
        key: code,
        step: step as u32,
        lane: input.lane as u32,
        falling: selector(v, "crossing", "rising falling", "rising")?,
        threshold: float(&v["threshold"], "threshold", input.min, input.max)?,
        copy: [0; 4],
    };
    if let Some(map) = v.get("copy") {
        for (from, to) in obj(map, "copy")? {
            let to = to
                .as_str()
                .ok_or_else(|| format!("copy.{from}: expected a child attribute name"))?;
            let field =
                scalar(s, doc, program, from, true).map_err(|e| format!("copy.{from}: {e}"))?;
            let lane = destination(s, doc, e.events[j].target as usize, to, field)?;
            if signal.copy[lane] != 0 {
                return Err(format!("copy: duplicate destination {to:?}"));
            }
            signal.copy[lane] = field.lane as u32 + 1;
        }
    }
    Ok(signal)
}

pub fn link(s: &mut System, doc: &Value, emitters: &[Value]) -> Check<()> {
    for (i, source) in emitters.iter().enumerate() {
        let mut descriptions = vec![];
        for (j, v) in arr(source, "events", 0, 8)?.iter().enumerate() {
            if v["on"] != "module" {
                continue;
            }
            let spec = compile(s, doc, i, j, v)
                .map_err(|e| format!("emitters.{}.events.{j}.{e}", s.names[i]))?;
            s.plan.magic = EVENT_MAGIC;
            s.plan.signals[i][j] = spec;
            let e = &s.plan.emitters[i];
            descriptions.push(
                json!({"version":1,"index":j,"name":v["name"],"key":spec.key,
                "perTickUpperBound":{"groups":e.capacity,"childRequests":e.capacity*e.events[j].count},
                "module":v["module"],"step":spec.step,"attribute":v["attribute"],"slot":spec.lane,
                "threshold":spec.threshold,"crossing":if spec.falling==1{"falling"}else{"rising"},
                "emit":v["emit"],"copy":v["copy"],"delivery":"next simulation tick"}),
            );
        }
        if !descriptions.is_empty() {
            s.info[i]["moduleEvents"] = json!(descriptions)
        }
    }
    Ok(())
}
