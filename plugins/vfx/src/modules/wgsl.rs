//! Lower validated VIR1 records into pure WGSL. No caller string is pasted
//! into the shader body. Dynamic parameters share the CPU slot order.
use super::*;
use ir::Inst;
pub(super) const TYPES: &str = "struct VfxParticle {
    position:vec3f, previous:vec3f, velocity:vec3f,
    age:f32, life:f32, size:f32, rotation:f32, tint:vec4f, attrs:vec4f,
}\n";

fn kind(ty: u32) -> &'static str {
    match ty {
        1 => "f32",
        2 => "vec2f",
        3 => "vec3f",
        4 => "vec4f",
        _ => "bool",
    }
}
fn f(v: u32) -> String {
    format!("{:?}f", f32::from_bits(v))
}
fn scalar(ty: u32, x: &str) -> String {
    if ty == 1 {
        x.to_string()
    } else {
        format!("{}({x})", kind(ty))
    }
}
fn literal(ty: u32, vals: &[u32]) -> String {
    if ty == BOOL {
        return (vals[0] != 0).to_string();
    }
    if ty == 1 {
        return f(vals[0]);
    }
    format!(
        "{}({})",
        kind(ty),
        vals[..lanes(ty)]
            .iter()
            .map(|v| f(*v))
            .collect::<Vec<_>>()
            .join(", ")
    )
}
fn swizzle(offset: u32, ty: u32) -> &'static str {
    let lo = offset as usize;
    &"xyzw"[lo..lo + lanes(ty)]
}
fn attr(slot: u32, ty: u32, root: &str) -> String {
    use field::*;
    match slot {
        DT => "dt".into(),
        ORDINAL => "f32(ordinal & 16777215u)".into(),
        BIRTH_RANDOM => "birthRandom".into(),
        EVENT_POSITION..=EVENT_VELOCITY => format!("eventData[{}].xyz",slot-EVENT_POSITION),
        EVENT_TINT => "eventData[3]".into(),
        EVENT_KIND..=EVENT_ORDINAL => {
            let i=slot-EVENT_KIND;
            format!("eventData[{}].{}",4+i/4,swizzle(i%4,1))
        }
        AGE | POSITION | PREVIOUS | VELOCITY | LIFE | TINT | SIZE | ROTATION => {
            let id = match slot {
                AGE => "age",
                LIFE => "life",
                TINT => "tint",
                POSITION => "position",
                PREVIOUS => "previous",
                VELOCITY => "velocity",
                SIZE => "size",
                _ => "rotation",
            };
            format!("{root}.{id}")
        }

        NORMALIZED => {
            "select(clamp(p.age / max(abs(p.life), 1e-12f), 0.0f, 1.0f), 0.0f, p.life < 1e-12f)"
                .into()
        }
        _ => format!("{root}.attrs.{}", swizzle(slot - CUSTOM, ty)),
    }
}
fn divide(x: &str, y: &str, ty: u32) -> String {
    let small = format!("abs({y}) < {}", scalar(ty, "1e-12f"));
    let safe = format!("select({y}, {}, {small})", scalar(ty, "1.0f"));
    format!("select(({x}) / {safe}, {}, {small})", scalar(ty, "0.0f"))
}
fn curve(out: &mut Vec<String>, i: usize, ins: Inst<'_>, a: &str) -> String {
    let n = lanes(ins.ty) + 1;
    let keys = ins.payload.chunks_exact(n).collect::<Vec<_>>();
    let lo = f(keys[0][0]);
    let hi = f(keys.last().unwrap()[0]);
    let t = format!("t{i}");
    if ins.arg >= 2 {
        out.push(format!("let unit{i} = ({a} - {lo}) / ({hi} - {lo});"));
        let unit = if ins.arg >= 4 {
            format!("1.0f - abs(2.0f * fract(unit{i} * 0.5f) - 1.0f)")
        } else {
            format!("fract(unit{i})")
        };
        out.push(format!("let {t} = {lo} + ({hi} - {lo}) * ({unit});"));
    } else {
        out.push(format!("let {t} = {a};"))
    }
    let result = format!("sampled{i}");
    out.push(format!(
        "var {result} = {};",
        literal(ins.ty, &keys[0][1..])
    ));
    for pair in keys.windows(2) {
        let left = f(pair[0][0]);
        let right = f(pair[1][0]);
        let low = literal(ins.ty, &pair[0][1..]);
        let high = literal(ins.ty, &pair[1][1..]);

        if ins.arg & 1 == 1 {
            out.push(format!("if ({t} >= {right}) {{ {result} = {high}; }}"));
        } else {
            out.push(format!("if ({t} >= {left}) {{ {result} = mix({low}, {high}, clamp(({t} - {left}) / ({right} - {left}), 0.0f, 1.0f)); }}"));
        }
    }
    result
}
fn grid(out: &mut Vec<String>, i: usize, ins: Inst<'_>, a: &str) -> String {
    let n = lanes(ins.ty);
    let values = ins.payload[3..]
        .chunks_exact(n)
        .map(|v| literal(ins.ty, v))
        .collect::<Vec<_>>();
    let dims = [0, 1, 2].map(|j| f32::from_bits(ins.payload[j]) as u32);
    let uv = if ins.op == op::TEXTURE {
        format!("vec3f({a},0.0f)")
    } else {
        a.to_string()
    };
    let grid = format!("map{i}");
    out.push(format!(
        "var {grid} = array<{},{}>({});",
        kind(ins.ty),
        values.len(),
        values.join(", ")
    ));
    out.push(format!(
        "let edge{i} = vec3u({}u,{}u,{}u);",
        dims[0] - 1,
        dims[1] - 1,
        dims[2] - 1
    ));
    out.push(format!(
        "let tc{i} = clamp({uv}, vec3f(0.0f), vec3f(1.0f)) * vec3f(edge{i});"
    ));
    let stride = dims[0];
    let plane = dims[0] * dims[1];
    if ins.arg == 1 {
        out.push(format!(
            "let ijk{i} = min(vec3u(tc{i} + vec3f(0.5f)), edge{i});"
        ));
        return format!("{grid}[ijk{i}.x + ijk{i}.y * {stride}u + ijk{i}.z * {plane}u]");
    }

    out.push(format!("let lower{i} = vec3u(tc{i});"));
    out.push(format!(
        "let upper{i} = min(lower{i} + vec3u(1u), edge{i});"
    ));
    out.push(format!("let wt{i} = fract(tc{i});"));
    let row = |y: &str, z: &str| {
        let base = format!("{y}{i}.y * {stride}u + {z}{i}.z * {plane}u");
        format!("mix({grid}[{base} + lower{i}.x],{grid}[{base} + upper{i}.x],wt{i}.x)")
    };
    let layer = |z: &str| format!("mix({},{},wt{i}.y)", row("lower", z), row("upper", z));
    if ins.op == op::TEXTURE {
        layer("lower")
    } else {
        format!("mix({},{},wt{i}.z)", layer("lower"), layer("upper"))
    }
}
fn expr(lines: &mut Vec<String>, i: usize, ins: Inst<'_>) -> String {
    use op::*;
    let Inst {
        op,
        ty,
        arg,
        ids,
        payload: data,
    } = ins;
    let n = lanes(ty);
    let regs = ids.map(|v| format!("r{v}"));
    let [a, b, c, _] = &regs;
    let zero = scalar(ty, "0.0f");
    let one = scalar(ty, "1.0f");
    match op {
        LITERAL => literal(ty, data),
        GET | PARAM => {
            let value = if op == GET {
                attr(arg, ty, "p")
            } else {
                format!("params[{arg}].{}", swizzle(0, ty))
            };
            if ty == BOOL {
                format!("({value} != 0.0f)")
            } else {
                value
            }
        }
        PUT => {
            if ty == BOOL {
                a.clone()
            } else {
                format!(
                    "clamp({a}, {}, {})",
                    literal(ty, data),
                    literal(ty, &data[n..])
                )
            }
        }
        SWIZZLE => format!(
            "{a}.{}",
            (0..n)
                .map(|k| b"xyzw"[((arg >> (2 * k)) & 3) as usize] as char)
                .collect::<String>()
        ),

        BROADCAST => scalar(ty, a),
        PACK => format!("{}({})", kind(ty), regs[..n].join(", ")),
        ADD | SUB | MUL | LESS | GREATER | LE | GE | EQ | NE | AND | OR => {
            let s = match op {
                ADD => "+",
                SUB => "-",
                MUL => "*",
                LESS => "<",
                GREATER => ">",
                EQ => "==",
                LE => "<=",
                GE => ">=",
                NE => "!=",
                AND => "&&",
                _ => "||",
            };
            format!("{a} {s} {b}")
        }
        DIV => divide(a, b, ty),
        MIN | MAX | STEP | DOT | CROSS => {
            let name = match op {
                MIN => "min",
                MAX => "max",
                DOT => "dot",
                CROSS => "cross",
                _ => "step",
            };
            format!("{name}({a}, {b})")
        }
        MIX => format!("{a} + ({b} - {a}) * {c}"),
        CLAMP => format!("min(max({a}, {b}), {c})"),
        SELECT => format!("select({c}, {b}, {a})"),
        SMOOTH => {
            let t = divide(&format!("{c} - {a}"), &format!("({b} - {a})"), ty);
            lines.push(format!("let smooth{i} = clamp({t}, {zero}, {one});"));
            format!(
                "smooth{i} * smooth{i} * ({} - 2.0f * smooth{i})",
                scalar(ty, "3.0f")
            )
        }
        NEG => format!("-{a}"),
        NOT => format!("!{a}"),
        SQRT => format!("sqrt(max({a}, {zero}))"),
        NORMALIZE => {
            let norm = format!("length({a})");
            format!("select({a} / max({norm}, 1e-12f), {zero}, {norm} < 1e-12f)")
        }
        SATURATE => format!("clamp({a}, {zero}, {one})"),
        CURVE | GRADIENT => curve(lines, i, ins, a),
        TEXTURE | FIELD => grid(lines, i, ins, a),

        _ => {
            let name = match op {
                ABS => "abs",
                FLOOR => "floor",
                FRACT => "fract",
                CEIL => "ceil",
                SIGN => "sign",
                SIN => "sin",
                COS => "cos",
                LENGTH => "length",
                _ => unreachable!(),
            };
            format!("{name}({a})")
        }
    }
}
pub(super) fn lower(name: &str, program: &Program, locations: &mut [Value], spawn: bool, response: bool) -> Res<String> {
    let mut pc = HEADER;
    let extra = if response {", birthRandom: vec4f, eventData: array<vec4f,6>"} else if spawn {", birthRandom: vec4f"} else {""};
    let mut lines = vec![
        format!(
            "fn bound_{name}(p: VfxParticle, dt: f32, ordinal: u32, params: array<vec4f,16>{extra}) -> VfxParticle {{"
        ),
        "var result = p;".to_string(),
    ];
    let mut defaults = Vec::new();
    for (i, loc) in locations.iter_mut().enumerate() {
        let ins =
            ir::decode(program, &mut pc).ok_or("invalid word count during shader lowering")?;
        let ty = ins.ty;
        let n = lanes(ty);
        loc["wgslLine"] = json!(lines.len() + 1);
        let body = expr(&mut lines, i, ins);
        lines.push(format!("let r{i}: {} = {body};", kind(ty)));
        if ins.op == op::PARAM {
            let mut v = [0u32; 4];
            v[..n].copy_from_slice(ins.payload);
            defaults.push(format!("params[{}] = {};", ins.arg, literal(4, &v)))
        }
        if ins.op == op::PUT {
            if ins.arg >= field::CUSTOM {
                for j in 0..n {
                    let target = swizzle(ins.arg - field::CUSTOM + j as u32, 1);
                    let value = if ty == BOOL {
                        format!("select(0.0f, 1.0f, r{i})")
                    } else if n > 1 {
                        format!("r{i}.{}", swizzle(j as u32, 1))
                    } else {
                        format!("r{i}")
                    };
                    lines.push(format!("result.attrs.{target} = {value};"));
                }
            } else {
                lines.push(format!("{} = r{i};", attr(ins.arg, ty, "result")))
            }
        }

        loc["wgslThrough"] = json!(lines.len());
    }
    lines.push("return result;".into());
    lines.push("}".into());
    lines.push(format!(
        "fn {name}(p: VfxParticle, dt: f32) -> VfxParticle {{"
    ));
    lines.push("var params: array<vec4f,16>;".into());
    lines.extend(defaults);
    let random = if response {",vec4f(0.0f),array<vec4f,6>()"} else if spawn {",vec4f(0.0f)"} else {""};
    lines.push(format!("return bound_{name}(p,dt,0u,params{random});"));
    lines.push("}".into());
    let source = lines.join("\n") + "\n";
    if source.len() > 65536 {
        return Err("generated WGSL exceeds 64 KiB".into());
    }
    Ok(source)
}
