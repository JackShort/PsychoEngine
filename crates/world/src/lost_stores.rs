//! Warns a maker about a store that a Vulkan driver was seen to lose:
//! `v[k] = x`, a component of a vector picked while the shader runs. The value
//! is right in a browser and with Direct3D 12, and on Vulkan nothing says that
//! it never arrived. Where `k` was the counter itself of a loop up to a number
//! it always arrived, so that is let through.
//!
//! The engine's own shaders have the same rule in `render/tests/lost_stores.rs`.
use crate::materials::shader::{eval_const_int, expand_repeats, loop_counter};
use naga::{Expression as E, Handle, LocalVariable, Statement as S, TypeInner as T};
use serde_json::{Value, json};

struct Found {
    at: usize,
    end: usize,
    size: usize,
    /// How WGSL ends the name of the vector: `f` in `vec3f`.
    of: &'static str,
}

/// What a pointer points at, or the column of a matrix.
fn target(module: &naga::Module, func: &naga::Function, at: Handle<E>) -> Option<T> {
    let within = |t: T, member: Option<u32>| match t {
        T::Array { base, .. } => Some(module.types[base].inner.clone()),
        T::Matrix { rows, scalar, .. } => Some(T::Vector { size: rows, scalar }),
        T::Struct { members, .. } => Some(module.types[members.get(member? as usize)?.ty].inner.clone()),
        _ => None,
    };
    match func.expressions[at] {
        E::LocalVariable(v) => Some(module.types[func.local_variables[v].ty].inner.clone()),
        E::FunctionArgument(i) => match module.types[func.arguments[i as usize].ty].inner {
            T::Pointer { base, .. } => Some(module.types[base].inner.clone()),
            _ => None,
        },
        E::AccessIndex { base, index } => within(target(module, func, base)?, Some(index)),
        E::Access { base, .. } => within(target(module, func, base)?, None),
        _ => None,
    }
}

fn walk(module: &naga::Module, func: &naga::Function, block: &naga::Block, counters: &mut Vec<Handle<LocalVariable>>, out: &mut Vec<Found>) {
    for (statement, span) in block.span_iter() {
        match statement {
            S::Store { pointer, .. } => {
                let E::Access { base, index } = func.expressions[*pointer] else { continue };
                let Some(T::Vector { size, scalar }) = target(module, func, base) else { continue };
                let counter = match func.expressions[index] {
                    E::Load { pointer } => matches!(func.expressions[pointer], E::LocalVariable(v) if counters.contains(&v)),
                    _ => false,
                };
                if counter || eval_const_int(module, &func.expressions, index, 0).is_some() {
                    continue;
                }
                let of = match scalar.kind {
                    naga::ScalarKind::Sint => "i",
                    naga::ScalarKind::Uint => "u",
                    naga::ScalarKind::Bool => "<bool>",
                    _ => "f",
                };
                if let Some(range) = span.to_range() {
                    out.push(Found { at: range.start, end: range.end, size: size as usize, of });
                }
            }
            S::Block(inner) => walk(module, func, inner, counters, out),
            S::If { accept, reject, .. } => {
                walk(module, func, accept, counters, out);
                walk(module, func, reject, counters, out);
            }
            S::Switch { cases, .. } => cases.iter().for_each(|c| walk(module, func, &c.body, counters, out)),
            S::Loop { body, continuing, break_if } => {
                let had = counters.len();
                counters.extend(loop_counter(module, func, body, *break_if));
                walk(module, func, body, counters, out);
                walk(module, func, continuing, counters, out);
                counters.truncate(had);
            }
            _ => {}
        }
    }
}

/// The line of `written` that each line of its expansion came from, from 1.
fn origins(written: &str) -> Vec<Option<usize>> {
    let numbered: String = written
        .lines()
        .enumerate()
        .map(|(i, l)| if l.trim().starts_with("// oe:") { format!("{l}\n") } else { format!("{}\n", i + 1) })
        .collect();
    expand_repeats(&numbered).map(|t| t.lines().map(|l| l.parse().ok()).collect()).unwrap_or_default()
}

/// The vector and the index of `vector[index] += value`.
fn place(statement: &str) -> (&str, &str) {
    let mut open = vec![];
    let mut last = ("the vector", "k");
    for (i, c) in statement.char_indices() {
        match c {
            '(' | '[' => open.push(i),
            ')' => drop(open.pop()),
            ']' => {
                if let (Some(from), true) = (open.pop(), open.is_empty()) {
                    last = (statement[..from].trim(), statement[from + 1..i].trim());
                }
            }
            '=' if open.is_empty() => break,
            _ => {}
        }
    }
    last
}

/// The warnings of the function `name` in `linked`, whose body the maker wrote
/// as `written`. `path` says where in the project that is.
pub(crate) fn warnings(module: &naga::Module, linked: &str, name: &str, written: &str, path: &str) -> Vec<Value> {
    let Some((_, func)) = module.functions.iter().find(|(_, f)| f.name.as_deref() == Some(name)) else { return vec![] };
    let mut found = vec![];
    walk(module, func, &func.body, &mut vec![], &mut found);
    let Some(head) = linked.find(&format!("fn {name}(")) else { return vec![] };
    let Some(start) = linked[head..].find("{\n").map(|b| head + b + 2) else { return vec![] };
    let origins = origins(written);
    let mut out: Vec<Value> = vec![];
    for f in found {
        let Some(before) = linked.get(start..f.at) else { continue };
        let Some(line) = origins.get(before.matches('\n').count()).copied().flatten() else { continue };
        let column = before.len() - before.rfind('\n').map_or(0, |n| n + 1) + 1;
        let (vector, index) = place(&linked[f.at..f.end]);
        let kind = format!("vec{}", f.size);
        let numbers = &["0u", "1u", "2u", "3u"][..f.size];
        let row = json!({"rule":"shader.lost_store","path":path,"line":line,"column":column,
            "message":format!("the value stored in {vector}[{index}] can get lost with a Vulkan driver, because the component is picked while the shader runs. Write {vector}.x, {vector}.y and so on by name, or pick the whole vector: {vector} = select({vector}, {kind}{}(value), {kind}u({}) == {kind}u({index}));", f.of, numbers.join(", "))});
        // An unrolled line comes once for every round.
        if !out.contains(&row) {
            out.push(row);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use crate::materials::{MaterialAsset, MaterialFunction, shader_warnings, validate_project_materials};
    use serde_json::json;

    fn function(body: &str) -> Vec<(u64, u64, String)> {
        let mut p = crate::fixtures::example();
        let f: MaterialFunction = serde_json::from_value(json!({"params":[{"name":"n","type":"u32"}],"returns":"f32","body":body})).unwrap();
        p.material_functions.insert("mine".into(), f);
        validate_project_materials(&p).unwrap_or_else(|e| panic!("{body}\n{e}"));
        let rows = shader_warnings(&p);
        rows.iter().map(|w| (w["line"].as_u64().unwrap(), w["column"].as_u64().unwrap(), w["message"].as_str().unwrap().into())).collect()
    }

    #[test]
    fn a_store_through_an_index_is_named_with_line_column_and_a_way_out() {
        let found = function("var v = vec3f(0.0);\n  v[n % 3u] = 1.0;\nreturn v.x;");
        assert_eq!((found.len(), found[0].0, found[0].1), (1, 2, 3), "{found:?}");
        assert!(found[0].2.contains("v = select(v, vec3f(value), vec3u(0u, 1u, 2u) == vec3u(n % 3u));"), "{found:?}");
        for (at, body) in [
            ((3, 1), "var v = vec2i(0);\nfor (var i = 0u; i < 6u; i++) {\nv[min(i, 1u)] += 2;\n}\nreturn f32(v.x);"),
            ((2, 1), "var a = array<vec4f, 2>();\na[n & 1u][select(0u, 1u, n == 2u)] = 1.0;\nreturn a[0].x;"),
            ((3, 2), "var m = mat2x2f();\nfor (var i = 0u; i < 2u; i++) {\n\tm[i][n & 1u] = 1.0;\n}\nreturn m[0].x;"),
            // The second round of an unrolled block is the same line.
            ((4, 1), "var v = vec4f(0.0);\n// oe:repeat 3 i\nv[i] = 1.0;\nv[(n + i) & 3u] = 1.0;\n// oe:end\nreturn v.x;"),
        ] {
            let found = function(body);
            assert_eq!(found.iter().map(|f| (f.0, f.1)).collect::<Vec<_>>(), [at], "{body}\n{found:?}");
        }
        let nested = &function("var a = array<vec4f, 2>();\na[n & 1u][select(0u, 1u, n == 2u)] = 1.0;\nreturn a[0].x;")[0].2;
        assert!(nested.contains("a[n & 1u] = select(a[n & 1u], vec4f(value), vec4u(0u, 1u, 2u, 3u) == vec4u(select(0u, 1u, n == 2u)));"), "{nested}");
    }

    #[test]
    fn stores_that_arrive_are_let_through() {
        for body in [
            "var v = vec3f(0.0);\nfor (var i = 0u; i < 3u; i++) { if n > i { v[i] = 1.0; } }\nreturn v.x;",
            "var v = array<f32, 3>();\nv[n % 3u] = 1.0;\nreturn v[0];",
            "var v = vec3f(0.0);\nv[1] = 1.0;\nlet read = v[n % 3u];\nreturn read;",
            "var v = vec3f(0.0);\nv = select(v, vec3f(1.0), vec3u(0u, 1u, 2u) == vec3u(n));\nreturn v.x;",
        ] {
            assert_eq!(function(body), [], "{body}");
        }
    }

    #[test]
    fn materials_and_passes_say_which_body_it_is() {
        let mut p = crate::fixtures::example();
        let line = "var c = vec3f(0.1);\nc[u32(p.uv.x * 9.0) % 3u] = 1.0;\n";
        let mat: MaterialAsset = serde_json::from_value(json!({"surface": format!("{line}var o = oe_surface(p);\no.base = c;\nreturn o;"), "mask": format!("{line}return c.x;")})).unwrap();
        p.materials.insert("wall".into(), mat);
        p.game.gpu = Some(serde_json::from_value(json!({"version":1,"budget":{"width":640,"height":360,"bytes":9000000,"operationsPerPixel":512},
            "passes":[{"id":"grade","stage":"post","inputs":["scene"],"output":"graded","source":format!("{line}return c;")}]})).unwrap());
        validate_project_materials(&p).unwrap();
        let rows = shader_warnings(&p);
        let paths: Vec<_> = rows.iter().map(|w| w["path"].as_str().unwrap()).collect();
        assert_eq!(paths, ["materials.wall.surface", "materials.wall.mask", "game.gpu.passes.grade.source"], "{rows:?}");
        assert!(rows.iter().all(|w| w["line"] == 2 && w["column"] == 1), "{rows:?}");
        let report = p.game.gpu.unwrap().report().unwrap();
        assert_eq!(report["warnings"].as_array().unwrap().len(), 1);
    }
}
