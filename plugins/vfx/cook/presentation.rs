//! Stateless display programs. A cook supplies data to a fixed signed graph.
//! Source strings never enter a shader or the simulation checkpoint.
use super::*;

const REGISTERS: usize = 24;
pub(super) const WORDS: usize = 8 + 8 * REGISTERS;

fn writer(field: u32) -> Option<usize> {
    use ir::field::*;
    Some(match field {
        POSITION => 1,
        VELOCITY => 2,
        SIZE => 3,
        ROTATION => 4,
        TINT => 5,
        _ => return None,
    })
}

pub(super) fn compile(s: &mut System, i: usize, e: &Emitter, def: &Value) -> Check<()> {
    if def["version"] != 1 || def["stage"] != "presentation" {
        return Err("expected version 1 and stage presentation".into());
    }
    if e.flags & NATIVE_LIGHT != 0 {
        return Err(
            "native lights use committed positions. Put visual-only motion on a separate emitter"
                .into(),
        );
    }
    let mut display = def.clone();
    let stage = display.as_object_mut().and_then(|m| m.remove("grid"));
    let (program, meta) = program(&display, &s.definitions, i * WORDS, false, stage.is_some())?;
    s.info[i]["presentation"] = json!({
        "version":1,"stage":"presentation","id":meta["id"],"ir":"VIR1","execution":"WebGPU particle pass",
        "reads":meta["reads"],"writes":meta["writes"],"inputs":meta["inputs"],"sourceMap":meta["sourceMap"],
        "instructions":program.words[1],"limit":REGISTERS,"upperInstructions":e.capacity*program.words[1],
        "stateful":false,"reference":"previewDisplay","reducedFlash":"committed row","simulation":"unchanged",
        "timing":null
    });
    if let Some(stage) = stage {
        if !meta["reads"]
            .as_array()
            .is_some_and(|v| v.iter().any(|k| k == "field"))
        {
            return Err(
                "grid: consume the generated vec4 using p.field in the presentation function"
                    .into(),
            );
        }
        grid::compile(s, i, &stage).map_err(|e| format!("grid.{e}"))?;
    }
    s.display.insert(i, program);
    s.plan.flags |= PRESENTATION;
    Ok(())
}

pub(super) fn program(
    def: &Value,
    definitions: &Value,
    offset: usize,
    producer: bool,
    consumer: bool,
) -> Check<(ir::Program, Value)> {
    if def.get("attributes").is_some() {
        return Err(
            "presentation has no persistent attributes. Use a particleUpdate module for state"
                .into(),
        );
    }
    if let Some(map) = def["inputs"].as_object() {
        for (key, input) in map {
            if input.get("slot").is_some() {
                return Err(format!("inputs.{key}: use a symbolic param binding"));
            }
        }
    }
    let mut checked = compiler::bind(def, definitions)?;
    checked["stage"] = json!("particleUpdate");
    if producer || consumer {
        checked["attributes"] = json!({"field":{"type":"vec4","slot":0,"initial":[0,0,0,0],
            "min":-10000,"max":10000,"writable":producer}});
    }
    let (program, mut meta) = compiler::compile(&checked)?;
    let mut pc = ir::HEADER;
    for step in 0..program.words[1] as usize {
        let loc = &meta["sourceMap"][step];
        let site = format!("source:{}:{}", loc["line"], loc["column"]);
        if step >= REGISTERS {
            return Err(format!(
                "{site}: display programs permit {REGISTERS} instructions including writes"
            ));
        }
        let ins = ir::decode(&program, &mut pc).ok_or("invalid register program")?;
        match ins.op {
            ir::op::GET
                if producer
                    && !matches!(
                        ins.arg,
                        ir::field::DT | ir::field::POSITION | ir::field::AGE | ir::field::ORDINAL
                    ) =>
            {
                return Err(format!(
                    "{site}: grid programs can read only p.position, p.age, p.id, inputs and dt"
                ));
            }
            ir::op::PUT if producer => {
                if ins.arg != ir::field::CUSTOM || ins.ty != 4 {
                    return Err(format!("{site}: grid programs return only field as a vec4"));
                }
            }
            ir::op::PUT if writer(ins.arg).is_none() => {
                return Err(format!(
                    "{site}: write only position, velocity, size, rotation or tint. Change lifetime in particleUpdate"
                ));
            }
            ir::op::CURVE | ir::op::GRADIENT | ir::op::TEXTURE | ir::op::FIELD => {
                return Err(format!(
                    "{site}: table sampling is available in particleUpdate only"
                ));
            }
            1..=39 | ir::op::STEP | ir::op::SMOOTH => {}
            _ => return Err(format!("{site}: unsupported GPU operation")),
        }
    }
    // The compiler also emits a standalone shader. Its line numbers and
    // compact CPU offsets would be misleading for this fixed GPU layout.
    for (step, loc) in meta["sourceMap"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .enumerate()
    {
        let map = loc.as_object_mut().unwrap();
        map.remove("wgslLine");
        map.remove("wgslThrough");
        map.remove("offset");
        map.insert("productOffset".into(), json!((offset + 8 + step * 8) * 4));
    }
    Ok((program, meta))
}

pub(super) fn encode(program: &ir::Program, dst: &mut [u32]) {
    // Result indices are one-based. Zero keeps the committed value.
    dst[0] = program.words[1];
    let mut pc = ir::HEADER;
    for i in 0..dst[0] as usize {
        let ins = ir::decode(program, &mut pc).unwrap();
        if ins.op == ir::op::PUT {
            dst[if ins.arg == ir::field::CUSTOM {
                6
            } else {
                writer(ins.arg).unwrap()
            }] = ins.ids[0] as u32 + 1;
        }
        let base = 8 + i * 8;
        dst[base..base + 4].copy_from_slice(&[
            ins.op,
            ins.arg,
            u32::from_le_bytes(ins.ids.map(|x| x as u8)),
            ir::lanes(ins.ty) as u32,
        ]);
        if ins.op == ir::op::LITERAL {
            dst[base + 4..base + 4 + ins.payload.len()].copy_from_slice(ins.payload);
        }
    }
}

pub(super) fn product(s: &System, report: &mut Value, products: &mut Vec<Product>) {
    let Some((&last, _)) = s.display.last_key_value() else {
        return;
    };
    let mut words = vec![0u32; WORDS * (last + 1)];
    for (&i, program) in &s.display {
        encode(program, &mut words[i * WORDS..(i + 1) * WORDS]);
    }
    grid::append(s, &mut words);
    let bytes: Vec<u8> = words.into_iter().flat_map(u32::to_le_bytes).collect();
    report["graphics"]["looks"] = json!({
        "product":"presentation","sha256":format!("{:x}",Sha256::digest(&bytes)),"bytes":bytes.len(),
        "emitters":s.display.len(),"controlBytes":sim::INSTANCES*17*16,
        "headless":"fixed-step measurements exclude visual-only programs. previewDisplay evaluates supplied rows."
    });
    products.push(Product::new("presentation", RAW, bytes));
}

pub(super) fn sample(s: &System, args: &Value) -> Check<Value> {
    let i = s.emitter(string(args, "emitter")?)? as usize;
    let program = s
        .display
        .get(&i)
        .ok_or("emitter has no presentation program")?;
    let x = &args["particle"];
    fields(
        x,
        "position previous velocity size tint rotation age life id reducedFlash",
    )?;
    let position = xyz(x, "position", [0.; 3])?;
    let mut row = ir::Particle {
        position,
        previous: xyz(x, "previous", position)?,
        velocity: xyz(x, "velocity", [0.; 3])?,
        size: num(x, "size", 1., 0., 1e5)?,
        rotation: num(x, "rotation", 0., -1e5, 1e5)?,
        age: num(x, "age", 0., 0., 1e6)?,
        life: num(x, "life", 1., 0.0001, 1e6)?,
        tint: if let Some(tint) = x.get("tint") {
            color(tint)?
        } else {
            [1.; 4]
        },
        attrs: [0.; 4],
    };
    let id = uint(x, "id", 0, 0, u32::MAX)?;
    let mut params = s.plan.params.map(|p| p.default);
    if let Some(controls) = args.get("params") {
        for (name, value) in obj(controls, "params")? {
            let k = (s.lookup(name)? - 1) as usize;
            let spec = s.plan.params[k];
            let v = match spec.kind {
                2 if value.is_boolean() => [value.as_bool().unwrap() as u32 as f32, 0., 0., 0.],
                3 if value.is_string() => {
                    let index = s.definitions[name]["values"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .position(|v| v == value)
                        .ok_or_else(|| format!("{name}: unknown choice"))?;
                    [index as f32, 0., 0., 0.]
                }
                0..=3 => [float(value, name, spec.min[0], spec.max[0])?, 0., 0., 0.],
                5 if value.is_string() => color(value)?,
                4 | 5 => vector(value, name)?,
                _ => return Err(format!("{name}: use an evaluated numeric parameter")),
            };
            if (matches!(spec.kind, 1..=3) && v[0].fract() != 0.)
                || v.iter()
                    .enumerate()
                    .any(|(j, x)| *x < spec.min[j] || *x > spec.max[j])
            {
                return Err(format!("{name}: value outside declared bounds"));
            }
            params[k] = v;
        }
    }
    let reduced = flag(x, "reducedFlash")?;
    let grid = if let Some(grid) = s.grids.get(&i) {
        if reduced {
            Some(json!({"applied":false,"reason":"reducedFlash"}))
        } else {
            args.get("instanceTick")
                .ok_or("instanceTick: supply the elapsed instance ticks, excluding pauses")?;
            let tick = uint(args, "instanceTick", 0, 0, u32::MAX)?;
            let (sample, trace) = grid.sample(position, tick, &params)?;
            row.attrs = sample;
            Some(trace)
        }
    } else {
        None
    };
    let alpha = row.tint[3];
    if !reduced && !ir::evaluate_bound(program, &mut row, sim::DT, id, &params) {
        return Err("non-finite display sample".into());
    }
    row.tint[3] = alpha.min(row.tint[3]);
    let previous: Vec3 = std::array::from_fn(|j| row.previous[j] + (row.position[j] - position[j]));
    let mut result = json!({"basis":"CPU interpreter on supplied row","gpuMeasured":false,
        "applied":!reduced,"position":row.position,"previous":previous,"velocity":row.velocity,
        "size":row.size,"tint":row.tint,"rotation":row.rotation,"id":id});
    if let Some(trace) = grid {
        result["grid"] = trace;
    }
    Ok(result)
}
