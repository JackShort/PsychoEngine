//! Particle update module compiler. Authoring dependency: serde_json only.
//! Runtime consumes a fixed-size VIR1 register program. No source code
//! or interpreter for gameplay scripts is shipped in the particle loop.
use crate::ir::{self, BOOL, HEADER, Program, field, lanes, op};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
#[path = "inputs.rs"]
mod inputs;
#[path = "syntax.rs"]
mod syntax;
#[path = "wgsl.rs"]
mod wgsl;
type Res<T> = Result<T, String>;
type Values = BTreeMap<String, Input>;
type Fields = BTreeMap<String, Field>;

#[derive(Clone)]
struct Field {
    ty: u32,
    index: u32,
    writable: bool,
    bounds: Vec<u32>,
}
#[derive(Clone)]
struct Input {
    op: u32,
    ty: u32,
    arg: u32,
    data: Vec<u32>,
}
#[derive(Copy, Clone)]
struct Reg {
    id: u8,
    ty: u32,
}
#[derive(Clone, Copy)]
struct Loc {
    line: usize,
    col: usize,
    byte: usize,
}
impl Loc {
    fn err(self, msg: impl std::fmt::Display) -> String {
        format!("source:{}:{}: {msg}", self.line, self.col)
    }
}
fn type_name(ty: u32) -> &'static str {
    match ty {
        1 => "number",
        2 => "vec2",
        3 => "vec3",
        4 => "vec4",
        BOOL => "boolean",
        _ => "invalid",
    }
}
fn identifier(name: &str) -> bool {
    let mut letters = name.bytes();
    name.len() <= 48
        && letters
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && letters.all(|c| c.is_ascii_alphanumeric() || c == b'_')
        && !matches!(
            name,
            "constructor"
                | "prototype"
                | "__proto__"
                | "this"
                | "export"
                | "function"
                | "const"
                | "return"
                | "class"
                | "eval"
                | "null"
                | "true"
                | "false"
                | "async"
                | "await"
                | "arguments"
                | "new"
                | "let"
                | "var"
                | "import"
                | "super"
                | "break"
                | "if"
                | "else"
                | "for"
                | "while"
        )
}

struct Builder {
    program: Program,
    initial: [f32; 4],
    fields: Fields,
    inputs: Values,
    required: BTreeSet<String>,
    writes: BTreeMap<String, String>,
    reads: BTreeSet<String>,
    used: BTreeSet<String>,
    locations: Vec<Value>,
    common: BTreeMap<(u32, u32, Vec<u32>), Reg>,
    cost: usize,
}
impl Builder {
    fn emit(&mut self, l: Loc, op: u32, ty: u32, arg: u32, regs: &[Reg], data: &[u32]) -> Res<Reg> {
        let mut refs = [0u8; 4];
        for (i, v) in regs.iter().enumerate() {
            refs[i] = v.id
        }
        let header = op | (ty << 8) | (arg << 16);
        let packed = u32::from_le_bytes(refs);
        let key = (header, packed, data.to_vec());
        if op != op::PUT {
            if let Some(&r) = self.common.get(&key) {
                return Ok(r);
            }
        }
        let w = &mut self.program.words;
        let index = w[1] as usize;
        let pc = w[2] as usize;
        if index >= ir::MAX_OPS {
            return Err(l.err("module exceeds 96 output registers"));
        }
        let next = pc + 3 + data.len();
        if next > w.len() {
            return Err(l.err("module exceeds 4096 bytes including literal tables"));
        }
        w[pc] = header;
        w[pc + 1] = packed;
        w[pc + 2] = data.len() as u32;
        w[pc + 3..next].copy_from_slice(data);
        w[1] += 1;
        w[2] = next as u32;
        self.cost += match op {
            op::TEXTURE => 24,
            op::FIELD => 48,
            op::CURVE | op::GRADIENT => data.len(),
            op::NORMALIZE | op::LENGTH | op::SIN | op::COS | op::SQRT => 8 * lanes(ty),
            _ => lanes(ty),
        };

        self.locations.push(json!({"line":l.line,"column":l.col,"byte":l.byte,"instruction":index,"offset":pc*4,"type":type_name(ty),"op":op}));
        let reg = Reg {
            id: index as u8,
            ty,
        };
        self.common.insert(key, reg);
        Ok(reg)
    }
    fn field(&mut self, l: Loc, name: &str) -> Res<Reg> {
        let field = self
            .fields
            .get(name)
            .ok_or_else(|| l.err(format!("p.{name}: undeclared or uninitialized attribute")))?;
        self.reads.insert(name.into());
        self.emit(l, op::GET, field.ty, field.index, &[], &[])
    }
    fn input(&mut self, l: Loc, name: &str, sample: Option<(u32, Reg)>) -> Res<Reg> {
        let v = self
            .inputs
            .get(name)
            .ok_or_else(|| l.err(format!("inputs.{name}: no declaration")))?
            .clone();
        self.used.insert(name.into());
        if let Some((op, r)) = sample {
            if v.op != op {
                return Err(l.err(format!(
                    "inputs.{name}: expected {} resource",
                    inputs::resource(op)
                )));
            }
            let expected = match op {
                op::TEXTURE => 2,
                op::FIELD => 3,
                _ => 1,
            };
            if r.ty != expected {
                return Err(l.err(format!(
                    "{} sample expects {}, received {}",
                    inputs::resource(op),
                    type_name(expected),
                    type_name(r.ty)
                )));
            }
            return self.emit(l, v.op, v.ty, v.arg, &[r], &v.data);
        }
        if !matches!(v.op, op::LITERAL | op::PARAM) {
            return Err(l.err(format!(
                "inputs.{name}: sample the declared {} before arithmetic",
                inputs::resource(v.op)
            )));
        }
        self.emit(l, v.op, v.ty, v.arg, &[], &v.data)
    }
    fn write(&mut self, l: Loc, name: &str, value: Reg) -> Res<()> {
        let field = self
            .fields
            .get(name)
            .ok_or_else(|| l.err(format!("return.{name}: undeclared write")))?;
        if !self.required.contains(name) || !field.writable {
            return Err(l.err(format!("return.{name}: undeclared or read-only write")));
        }

        if field.ty != value.ty {
            return Err(l.err(format!(
                "return.{name}: expected {}, received {}",
                type_name(field.ty),
                type_name(value.ty)
            )));
        }
        if self
            .writes
            .insert(name.to_string(), type_name(value.ty).into())
            .is_some()
        {
            return Err(l.err(format!("duplicate write to {name}")));
        }
        let out = field.clone();
        self.emit(l, op::PUT, value.ty, out.index, &[value], &out.bounds)?;
        self.program.words[3] += 1;
        Ok(())
    }
    fn literal(&mut self, l: Loc, v: f32, ty: u32) -> Res<Reg> {
        if !v.is_finite() || v.abs() > 1e12 {
            return Err(l.err("expected finite literal with magnitude <= 1e12"));
        }
        self.emit(l, op::LITERAL, ty, 0, &[], &[v.to_bits()])
    }
    fn swizzle(&mut self, l: Loc, a: Reg, letters: &str) -> Res<Reg> {
        let names = if letters.bytes().all(|v| b"xyzw".contains(&v)) {
            b"xyzw"
        } else {
            b"rgba"
        };
        if !(2..=4).contains(&a.ty) || !(1..=4).contains(&letters.len()) {
            return Err(l.err(format!("invalid {} swizzle .{letters}", type_name(a.ty))));
        }
        let mut mask = 0;
        for (i, b) in letters.bytes().enumerate() {
            let index = names
                .iter()
                .position(|&v| v == b)
                .filter(|&j| j < a.ty as usize)
                .ok_or_else(|| l.err(format!("invalid {} swizzle .{letters}", type_name(a.ty))))?;
            mask |= (index as u32) << (i * 2);
        }
        self.emit(l, op::SWIZZLE, letters.len() as u32, mask, &[a], &[])
    }
    fn op(&mut self, l: Loc, op: u32, mut args: Vec<Reg>) -> Res<Reg> {
        use op::*;
        let count = match op {
            NEG | ABS | SATURATE | SQRT | FLOOR | FRACT | CEIL | SIGN | SIN | COS | LENGTH
            | NORMALIZE | NOT => 1,

            MIX | CLAMP | SELECT | SMOOTH => 3,
            _ => 2,
        };
        if args.len() != count {
            return Err(l.err(format!(
                "expected {count} arguments, received {}",
                args.len()
            )));
        }
        let a = args[0].ty;
        let b = args.get(1).map_or(0, |v| v.ty);
        let mut arg = 0;
        let mut ty = 0;
        match op {
            DOT if (2..=4).contains(&a) && a == b => {
                arg = a;
                ty = 1
            }
            LENGTH if (2..=4).contains(&a) => {
                arg = a;
                ty = 1
            }
            NORMALIZE if (2..=4).contains(&a) => ty = a,
            CROSS if a == 3 && b == 3 => ty = 3,
            NOT if a == BOOL => ty = BOOL,
            AND | OR if a == BOOL && b == BOOL => ty = BOOL,
            LESS | GREATER | LE | GE if a == 1 && b == 1 => ty = BOOL,
            EQ | NE if a == b && (a == 1 || a == BOOL) => ty = BOOL,
            SELECT if a == BOOL && b == args[2].ty => ty = b,
            DOT | LENGTH | NORMALIZE | CROSS | NOT | AND | OR | LESS | GREATER | LE | GE | EQ
            | NE | SELECT => {}
            _ => {
                let width = args.iter().map(|r| r.ty).max().unwrap();
                if width <= 4 && args.iter().all(|r| r.ty == 1 || r.ty == width) {
                    ty = width;
                    for r in &mut args {
                        if r.ty != width {
                            *r = self.emit(l, BROADCAST, width, 0, &[*r], &[])?
                        }
                    }
                }
            }
        }
        if ty == 0 {
            return Err(l.err(format!(
                "incompatible operand types ({})",
                args.iter()
                    .map(|r| type_name(r.ty))
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
        self.emit(l, op, ty, arg, &args, &[])
    }

    fn pack(&mut self, l: Loc, n: u32, args: Vec<Reg>) -> Res<Reg> {
        if args.len() == 1 && args[0].ty == 1 {
            return self.emit(l, op::BROADCAST, n, 0, &args, &[]);
        }
        let mut flat = Vec::new();
        for arg in args {
            if arg.ty == BOOL {
                return Err(l.err("vector constructors expect numeric arguments"));
            }
            if arg.ty == 1 {
                flat.push(arg)
            } else {
                for i in 0..arg.ty as usize {
                    flat.push(self.swizzle(l, arg, &"xyzw"[i..i + 1])?)
                }
            }
        }
        if flat.len() != n as usize {
            return Err(l.err(format!("vec{n} needs {n} lanes, received {}", flat.len())));
        }
        self.emit(l, op::PACK, n, 0, &flat, &[])
    }
}

pub fn compile(def: &Value) -> Result<(Program, Value), String> {
    let module = def["id"].as_str().unwrap_or("anonymous");
    compile_inner(def).map_err(|e| format!("module {module}: {e}"))
}

fn compile_inner(def: &Value) -> Res<(Program, Value)> {
    if !def.is_object() {
        return Err("expected module definition object".into());
    }
    if let Some(v) = def.get("version") {
        if v != 1 {
            return Err("version must be 1".into());
        }
    }
    if let Some(stage) = def.get("stage") {
        if stage != "update" && stage != "particleUpdate" && stage != "particleSpawn" && stage!="particleEvent" {
            return Err("stage expects particleSpawn, particleEvent or particleUpdate".into());
        }
    }
    let source = def["source"]
        .as_str()
        .ok_or("source: expected a Psychoscript function")?;
    if source.is_empty() || source.len() > 8192 {
        return Err("source: expected 1–8192 UTF-8 bytes".into());
    }
    if def.get("wgsl").is_some() || def.get("kernel").is_some() {
        return Err("WGSL kernels require a separately validated plugin GPU pass".into());
    }
    if let Some(key) = def.as_object().unwrap().keys().find(|key| !matches!(
        key.as_str(), "id"|"version"|"stage"|"source"|"attributes"|"inputs"|"writes"
    )) {
        return Err(format!("unknown module field {key:?}"));
    }
    if def.get("id").is_some_and(|id|!id.is_string()) {
        return Err("id: expected string".into());
    }
    let mut b = inputs::declarations(def)?;
    let function = syntax::parse(source, &mut b)?;
    let name = def["id"].as_str().unwrap_or(&function);

    if name.is_empty()
        || name.len() > 63
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"_.-".contains(&c))
    {
        return Err("id: expected a 1–63 character identifier".into());
    }
    if let Some(k) = b.required.iter().find(|k| !b.writes.contains_key(*k)) {
        return Err(format!("return.{k}: missing declared write"));
    }
    if b.writes.is_empty() {
        return Err("return: expected a declared output".into());
    }
    if !ir::validate(&b.program) {
        return Err("compiled instruction did not meet VIR1 validation".into());
    }
    let suffix = if identifier(name) && !name.starts_with("id_") {
        name.to_string()
    } else {
        format!(
            "id_{}",
            name.bytes().map(|v| format!("{v:02x}")).collect::<String>()
        )
    };
    let shader_name = format!("vfx_mod_{suffix}");
    let response = def["stage"] == "particleEvent";
    let spawn = response || def["stage"] == "particleSpawn";
    let shader = wgsl::lower(&shader_name, &b.program, &mut b.locations, spawn, response)?;
    let reads: Vec<_> = b.reads.iter().collect();
    let writes: Vec<_> = b.writes.keys().collect();
    let slots = b
        .fields
        .iter()
        .filter(|(_, v)| (field::CUSTOM..field::EVENT_POSITION).contains(&v.index))
        .map(|(k, v)| {
            (
                k,
                json!({"slot":v.index-field::CUSTOM,"type":type_name(v.ty)}),
            )
        })
        .collect::<BTreeMap<_, _>>();
    let stage = if response {"particleEvent"} else if spawn {"particleSpawn"} else {"particleUpdate"};
    let report = json!({"version":1,"id":name,"sourceName":function,"stage":stage,"ir":"VIR1",
     "bytes":b.program.words[2]*4,"reservedBytes":4096,"instructions":b.program.words[1],"unitsPerParticle":b.cost,
     "reads":reads,"writes":writes,"outputTypes":b.writes,"inputs":b.used,"attributes":slots,"initial":b.initial,
     "sourceMap":b.locations,"backends":["cpu","wgsl"],"gpuOnly":false,
     "function":shader_name,"wgslTypes":wgsl::TYPES,"wgsl":shader,
     "limits":{"sourceBytes":8192,"words":1024,"registers":ir::MAX_OPS,"attributeLanes":4,"dynamicInputs":16}});
    Ok((b.program, report))
}

/// Resolve symbolic slots against the same stable map used by the effect
/// compiler. An unlinked module remains independently testable with defaults.
pub fn bind(def: &Value, params: &Value) -> Res<Value> {
    let mut result = def.clone();
    let Some(inputs) = result.get_mut("inputs").and_then(Value::as_object_mut) else {
        return Ok(result);
    };
    for (key, spec) in inputs {
        if spec.get("param").is_none() && spec.get("slot").is_none() {
            continue;
        }
        let resolve = || -> Res<Value> {
            let map = params
                .as_object()
                .ok_or("module references missing effect parameters")?;
            let slot = if let Some(name) = spec.get("param") {
                if spec
                    .as_object()
                    .unwrap()
                    .keys()
                    .any(|k| k != "param" && k != "type")
                {
                    return Err("bind using param and optional type only".into());
                }
                let name = name.as_str().ok_or("expected parameter name")?;
                map.keys()
                    .position(|k| k == name)
                    .ok_or_else(|| format!("unknown parameter {name}"))?
            } else {
                spec.get("slot")
                    .and_then(Value::as_u64)
                    .filter(|&v| v < 16)
                    .ok_or("slot expects 0–15")? as usize
            };

            let row = map
                .values()
                .nth(slot)
                .ok_or("parameter slot exceeds effect declaration")?;
            let (name, base) = match row["type"].as_str().unwrap_or("number") {
                "boolean" => ("boolean", json!(false)),
                "color" => ("color", json!([1, 1, 1, 1])),
                "vector" => ("vec4", json!([0, 0, 0, 0])),
                "number" | "integer" => ("number", json!(0)),
                "enum" => {
                    let i = row["values"]
                        .as_array()
                        .and_then(|a| a.iter().position(|x| x == &row["default"]))
                        .ok_or("missing enum default")?;
                    return Ok(json!({"type":"number","slot":slot,"default":i}));
                }
                kind => return Err(format!("cannot bind effect parameter type {kind}")),
            };
            if let Some(given) = spec.get("type") {
                if given != name && !(given == "vector" && name == "vec4") {
                    return Err(format!("expected {name} binding, supplied {given}"));
                }
            }
            Ok(json!({"type":name,"slot":slot,"default":row.get("default").unwrap_or(&base)}))
        };
        *spec = resolve().map_err(|e| format!("inputs.{key}: {e}"))?;
    }
    Ok(result)
}
