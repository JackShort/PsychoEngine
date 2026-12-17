//! Typed resource declarations used by the particle compiler.
use super::*;
pub(super) fn resource(op: u32) -> &'static str {
    match op {
        op::CURVE => "curve",
        op::GRADIENT => "gradient",
        op::TEXTURE => "texture",
        op::FIELD => "field",
        _ => "value",
    }
}
fn literal_type(ty: &str) -> Res<u32> {
    match ty {
        "number" | "float" | "f32" | "scalar" => Ok(1),
        "vec2" => Ok(2),
        "vector" | "vec3" => Ok(3),
        "vec4" | "color" => Ok(4),
        "bool" | "boolean" => Ok(BOOL),
        _ => Err(format!("unknown type {ty:?}")),
    }
}
fn number(v: &Value) -> Res<f32> {
    let x = v.as_f64().ok_or("expected number")? as f32;
    if !x.is_finite() || x.abs() > 1e12 {
        return Err("expected finite number with magnitude <= 1e12".into());
    }
    Ok(x)
}
fn color(s: &str) -> Res<Vec<f32>> {
    if !s.starts_with('#') || !(s.len() == 7 || s.len() == 9) || !s.is_ascii() {
        return Err("expected #RRGGBB or #RRGGBBAA".into());
    }
    let mut values = vec![1.; 4];
    for (i, v) in values.iter_mut().enumerate().take((s.len() - 1) / 2) {
        let x = u8::from_str_radix(&s[1 + 2 * i..3 + 2 * i], 16)
            .map_err(|_| "expected hexadecimal color")? as f32
            / 255.;
        *v = if i == 3 {
            x
        } else if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        };
    }
    Ok(values)
}
fn vector(v: &Value, ty: u32) -> Res<Vec<f32>> {
    if ty == BOOL {
        return v
            .as_bool()
            .map(|v| vec![u8::from(v) as f32])
            .ok_or("expected boolean".into());
    }
    if ty == 1 {
        return Ok(vec![number(v)?]);
    }

    if ty == 4
        && let Some(s) = v.as_str()
    {
        return color(s);
    }
    let a = v
        .as_array()
        .filter(|a| a.len() == lanes(ty))
        .ok_or_else(|| format!("expected {} with {} components", type_name(ty), lanes(ty)))?;
    a.iter().map(number).collect()
}
fn bound(v: Option<&Value>, ty: u32, default: f32) -> Res<Vec<f32>> {
    match v {
        None => Ok(vec![default; lanes(ty)]),
        Some(x) if x.is_number() && ty != BOOL => Ok(vec![number(x)?; lanes(ty)]),
        Some(x) => vector(x, ty),
    }
}
fn fields(v: &Value, allowed: &[&str]) -> Res<()> {
    for k in v.as_object().ok_or("expected an object")?.keys() {
        if !allowed.contains(&k.as_str()) {
            return Err(format!("unknown field {k:?}"));
        }
    }
    Ok(())
}
fn parse_input(v: &Value) -> Res<Input> {
    if !v.is_object() {
        let ty = if v.is_boolean() {
            BOOL
        } else if v.is_number() {
            1
        } else if let Some(a) = v.as_array().filter(|a| (2..=4).contains(&a.len())) {
            a.len() as u32
        } else if v.is_string() {
            4
        } else {
            return Err("expected number, boolean, color, vector or typed input".into());
        };
        let data = vector(v, ty)?.into_iter().map(f32::to_bits).collect();
        return Ok(Input {
            op: op::LITERAL,
            ty,
            arg: 0,
            data,
        });
    }
    let name = v["type"].as_str().ok_or("expected input type")?;
    match name {
        "gradient" | "curve" => {
            fields(
                v,
                &[
                    "type",
                    "keys",
                    "mode",
                    "interpolation",
                    "wrap",
                    "extrapolation",
                ],
            )?;
            let ty = if name == "gradient" { 4 } else { 1 };
            let keys = v["keys"]
                .as_array()
                .filter(|a| (2..=16).contains(&a.len()))
                .ok_or("expected 2–16 keys")?;
            let mut data = Vec::new();
            let mut prior = f32::NEG_INFINITY;

            for (i, key) in keys.iter().enumerate() {
                let kv = key
                    .as_array()
                    .filter(|a| a.len() == 2)
                    .ok_or_else(|| format!("keys[{i}] expects [time,value]"))?;
                let t = number(&kv[0])?;
                if t <= prior {
                    return Err(format!(
                        "keys[{i}] requires strictly increasing times after f32 conversion"
                    ));
                }
                prior = t;
                data.push(t.to_bits());
                data.extend(
                    vector(&kv[1], ty)
                        .map_err(|e| format!("keys[{i}][1]: {e}"))?
                        .into_iter()
                        .map(f32::to_bits),
                );
            }
            let step = match v.get("interpolation").or_else(|| v.get("mode")) {
                None => 0,
                Some(x) if x == "linear" => 0,
                Some(x) if x == "step" => 1,
                _ => return Err("interpolation expects linear or step".into()),
            };
            let wrap = match v.get("extrapolation").or_else(|| v.get("wrap")) {
                None => 0,
                Some(x) if x == "clamp" => 0,
                Some(x) if x == "repeat" => 2,
                Some(x) if x == "mirror" => 4,
                _ => return Err("extrapolation expects clamp, repeat or mirror".into()),
            };
            Ok(Input {
                op: if ty == 4 { op::GRADIENT } else { op::CURVE },
                ty,
                arg: step + wrap,
                data,
            })
        }
        "texture" | "field" => {
            fields(v, &["type", "size", "values", "filter"])?;
            let rank = if name == "texture" { 2 } else { 3 };
            let ty = if rank == 2 { 4 } else { 3 };
            let sizes = v["size"]
                .as_array()
                .filter(|a| a.len() == rank)
                .ok_or_else(|| format!("expected size with {rank} dimensions"))?;
            let mut dims = [1usize; 3];
            for (i, n) in sizes.iter().enumerate() {
                dims[i] = n
                    .as_u64()
                    .filter(|x| (1..=64).contains(x))
                    .ok_or_else(|| format!("size[{i}] expects 1–64"))?
                    as usize;
            }

            let total = dims.iter().product::<usize>();
            if total > 128 {
                return Err("baked texture or field exceeds 128 cells".into());
            }
            let values = v["values"]
                .as_array()
                .filter(|a| a.len() == total)
                .ok_or_else(|| {
                    format!(
                        "values expects {total} {} samples in x-fastest order",
                        type_name(ty)
                    )
                })?;
            let mut data = dims.map(|v| (v as f32).to_bits()).to_vec();
            for (i, cell) in values.iter().enumerate() {
                data.extend(
                    vector(cell, ty)
                        .map_err(|e| format!("values[{i}]: {e}"))?
                        .into_iter()
                        .map(f32::to_bits),
                );
            }
            let arg = match v.get("filter") {
                None => 0,
                Some(x) if x == "linear" => 0,
                Some(x) if x == "nearest" => 1,
                _ => return Err("filter expects linear or nearest".into()),
            };
            Ok(Input {
                op: if rank == 2 { op::TEXTURE } else { op::FIELD },
                ty,
                arg,
                data,
            })
        }
        _ => {
            fields(v, &["type", "default", "value", "slot"])?;
            let ty = literal_type(name)?;
            let raw = v
                .get("value")
                .or_else(|| v.get("default"))
                .ok_or("expected value or default")?;
            let data = vector(raw, ty)?.into_iter().map(f32::to_bits).collect();
            let (op, arg) = if let Some(slot) = v.get("slot") {
                let i = slot
                    .as_u64()
                    .filter(|&n| n < 16)
                    .ok_or("parameter slot expects 0–15")?;
                (op::PARAM, i as u32)
            } else {
                (op::LITERAL, 0)
            };
            Ok(Input { op, ty, arg, data })
        }
    }
}
fn list<'a>(def: &'a Value, key: &str, max: usize) -> Res<Vec<(&'a str, &'a Value)>> {
    let Some(raw) = def.get(key) else {
        return Ok(Vec::new());
    };
    let obj = raw
        .as_object()
        .filter(|v| v.len() <= max)
        .ok_or_else(|| format!("{key} expects a map of at most {max} entries"))?;

    let mut rows = Vec::new();
    for (k, v) in obj {
        if !identifier(k) {
            return Err(format!("{key}.{k}: invalid identifier"));
        }
        rows.push((k.as_str(), v));
    }
    rows.sort_unstable_by_key(|(k, _)| *k);
    Ok(rows)
}
fn builtin() -> Fields {
    use field::*;
    let mut map = Fields::new();
    for (name, index, ty, writable, min, max) in [
        ("age", AGE, 1, false, 0., 1e6),
        ("normalizedAge", NORMALIZED, 1, false, 0., 1.),
        ("life", LIFE, 1, true, 0.0001, 1e6),
        ("id", ORDINAL, 1, false, 0., 16777215.),
        ("position", POSITION, 3, true, -1e7, 1e7),
        ("velocity", VELOCITY, 3, true, -1e6, 1e6),
        ("previous", PREVIOUS, 3, false, -1e7, 1e7),
        ("size", SIZE, 1, true, 0., 1e6),
        ("rotation", ROTATION, 1, true, -1e7, 1e7),
        ("tint", TINT, 4, true, 0., 65504.0f32),
    ] {
        let n = lanes(ty);
        let mut bounds = [vec![(min as f32).to_bits(); n], vec![max.to_bits(); n]].concat();
        if index == TINT {
            bounds[7] = 1.0f32.to_bits()
        }
        map.insert(
            name.to_string(),
            Field {
                ty,
                index,
                writable,
                bounds,
            },
        );
    }
    map
}
pub(super) fn declarations(def: &Value) -> Res<Builder> {
    let mut program = Program::default();
    program.words[0] = ir::FORMAT;
    program.words[2] = HEADER as u32;
    let mut inputs = Values::new();
    let mut slots = BTreeSet::new();
    for (k, v) in list(def, "inputs", 32)? {
        let input = parse_input(v).map_err(|e| format!("inputs.{k}: {e}"))?;
        if input.op == op::PARAM && !slots.insert(input.arg) {
            return Err(format!(
                "inputs.{k}: duplicate parameter slot {}",
                input.arg
            ));
        }
        inputs.insert(k.into(), input);
    }

    let mut schema = builtin();
    if def["stage"] == "particleSpawn" || def["stage"] == "particleEvent" {
        if def["attributes"].get("birthRandom").is_some() {
            return Err("attributes.birthRandom is reserved for a read-only vec4 at spawn".into());
        }
        schema.insert("birthRandom".into(), Field {
            ty: 4, index: field::BIRTH_RANDOM, writable: false, bounds: Vec::new(),
        });
    }
    if def["stage"] == "particleEvent" {
        use field::*;
        for (name,index,ty) in [
            ("eventPosition",EVENT_POSITION,3), ("eventNormal",EVENT_NORMAL,3),
            ("eventVelocity",EVENT_VELOCITY,3), ("eventTint",EVENT_TINT,4),
            ("eventKind",EVENT_KIND,1), ("eventIndex",EVENT_INDEX,1),
            ("eventCount",EVENT_COUNT,1), ("eventParent",EVENT_PARENT,1),
            ("eventTick",EVENT_TICK,1), ("eventOrdinal",EVENT_ORDINAL,1),
        ] {
            if def["attributes"].get(name).is_some(){
                return Err(format!("attributes.{name}: reserved read-only event input"));
            }
            schema.insert(name.into(), Field {ty,index,writable:false,bounds:Vec::new()});
        }
    }
    let mut initial = [0.; 4];
    let mut occupied = 0u32;
    let mut required = BTreeSet::<String>::new();
    let mut attrs = list(def, "attributes", 14)?;
    // Reserve explicit slots before deterministic first-fit packing.
    attrs.sort_by_key(|(_, v)| v.get("slot").is_none());
    for (k, v) in attrs {
        let parse = || -> Res<(Field, Vec<f32>)> {
            fields(v, &["type", "slot", "initial", "min", "max", "writable"])?;
            let ty = literal_type(v["type"].as_str().ok_or("expected a type")?)?;
            let n = lanes(ty);
            let writable = match v.get("writable") {
                None => true,
                Some(x) => x.as_bool().ok_or("writable expects boolean")?,
            };
            if let Some(base) = schema.get(k) {
                if ty != base.ty
                    || writable && !base.writable
                    || ["slot", "initial", "min", "max"]
                        .iter()
                        .any(|key| v.get(key).is_some())
                {
                    return Err(format!(
                        "built-in {k} keeps its engine declaration ({})",
                        type_name(base.ty)
                    ));
                }
                return Ok((
                    Field {
                        writable,
                        ..base.clone()
                    },
                    vec![],
                ));
            }
            let init = vector(
                v.get("initial")
                    .ok_or("uninitialized attribute, expected initial")?,
                ty,
            )?;
            let low = bound(v.get("min"), ty, if ty == BOOL { 0. } else { -1e12 })?;
            let high = bound(v.get("max"), ty, if ty == BOOL { 1. } else { 1e12 })?;
            if !(0..n).all(|i| low[i] <= init[i] && init[i] <= high[i]) {
                return Err("initial value must be inside the declared min and max".into());
            }
            let mask = (1u32 << n) - 1;
            let start = if let Some(slot) = v.get("slot") {
                slot.as_u64()
                    .filter(|&s| s <= 4 - n as u64)
                    .ok_or("expected a contiguous attribute slot in 0–3")? as usize
            } else {
                (0..=4 - n)
                    .find(|&i| occupied & (mask << i) == 0)
                    .ok_or("attribute storage exceeds four scalar lanes")?
            };
            if occupied & (mask << start) != 0 {
                return Err("attribute slots overlap".into());
            }
            let bounds = low.into_iter().chain(high).map(f32::to_bits).collect();
            Ok((
                Field {
                    ty,
                    index: field::CUSTOM + start as u32,
                    writable,
                    bounds,
                },
                init,
            ))
        };
        let (attr, value) = parse().map_err(|e| format!("attributes.{k}: {e}"))?;
        if !value.is_empty() {
            let i = (attr.index - field::CUSTOM) as usize;
            initial[i..i + value.len()].copy_from_slice(&value);
            occupied |= ((1u32 << value.len()) - 1) << i;
        }
        if def.get("writes").is_none() && v["writable"] == true {
            required.insert(k.to_string());
        }
        schema.insert(k.to_string(), attr);
    }
    if let Some(names) = def.get("writes") {
        let names = names
            .as_array()
            .filter(|a| a.len() <= 12)
            .ok_or("writes expects an array of at most 12 attribute names")?;
        for value in names {
            let k = value
                .as_str()
                .ok_or("write targets must be attribute names")?;
            if !schema.get(k).is_some_and(|f| f.writable) {
                return Err(format!(
                    "writes.{k}: undeclared, uninitialized or read-only attribute"
                ));
            }
            if !required.insert(k.into()) {
                return Err(format!("writes.{k}: duplicate declaration"));
            }
        }
    }
    Ok(Builder {
        program,
        initial,
        fields: schema,
        inputs,
        required,
        writes: BTreeMap::new(),
        reads: BTreeSet::new(),
        used: BTreeSet::new(),
        locations: vec![],
        common: BTreeMap::new(),
        cost: 0,
    })
}
