//! The last look at a document: typed, finite, in order and without leftovers.
use crate::kernel::{
    check::{Finding, Level},
    doc::{Anchor, Doc, Op, Ref},
    fault::{Fault, Result},
};
use serde_json::{Value, json};

/// Read the prelude's JSON, drop shapes that no part uses and report them.
pub fn document(mut value: Value) -> Result<(Doc, Vec<Finding>)> {
    whole_numbers(&mut value);
    let mut calls = vec![];
    for n in value["nodes"].as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut) {
        calls.push(n.remove("call").and_then(|c| c.as_str().map(str::to_owned)).unwrap_or_default());
    }
    for p in value["parts"].as_array_mut().into_iter().flatten().filter_map(Value::as_object_mut) {
        p.remove("line");
        p.remove("site");
    }
    let mut doc: Doc = serde_json::from_value(value).map_err(|e| broken(&e.to_string()))?;
    let count = doc.nodes.len();
    for (i, n) in doc.nodes.iter().enumerate() {
        if n.op.inputs().iter().any(|&r| r as usize >= i) {
            return Err(broken("a shape reads a later one").line(n.line));
        }
    }
    let mut used = vec![false; count];
    let mut read = vec![false; count];
    for r in roots(&mut doc) {
        *used.get_mut(*r as usize).ok_or_else(|| broken("a part reads a shape that is not there"))? = true;
    }
    for i in (0..count).rev() {
        for r in doc.nodes[i].op.inputs() {
            read[r as usize] = true;
            used[r as usize] |= used[i];
        }
    }
    // A line inside a loop is one mistake, however often it runs.
    let mut told = std::collections::BTreeSet::new();
    let idle = (0..count).filter(|&i| !used[i] && !read[i]).filter(|&i| told.insert((doc.nodes[i].line, &calls[i])));
    let notes = idle.map(|i| unused(&calls[i], doc.nodes[i].line)).collect();
    let mut next = 0;
    let moved: Vec<Ref> = used.iter().map(|&u| { let at = next; next += u32::from(u); at }).collect();
    let mut keep = used.iter();
    doc.nodes.retain(|_| *keep.next().unwrap_or(&false));
    for n in &mut doc.nodes {
        for r in inputs_mut(&mut n.op) {
            *r = moved[*r as usize];
        }
    }
    for r in roots(&mut doc) {
        *r = moved[*r as usize];
    }
    parents_first(&mut doc);
    Ok((doc, notes))
}

fn broken(why: &str) -> Box<Fault> {
    Fault::new("recipe_internal", format!("The modeler wrote a document it cannot read back: {why}. This is a fault in the modeler, not in the recipe."))
}

fn unused(call: &str, line: Option<u32>) -> Finding {
    let at = line.map_or(String::new(), |l| format!("Line {l}: "));
    let plain = ["box", "cylinder", "tube", "sphere", "capsule", "torus", "wedge", "mesh", "extrude", "revolve", "sweep", "loft", "union", "hull", "blend", "scatter", "part", "assembly"];
    let (message, fix) = if plain.contains(&call) {
        (format!("{at}the shape made by {call}() is never used."), "Add it to a part, or remove it.".into())
    } else {
        (format!("{at}the result of .{call}() is never used. Shapes do not change. Each method returns a new shape."), format!("shape = shape.{call}(...)"))
    };
    Finding { level: Level::Warning, code: "unused_shape".into(), message, fix, parts: vec![], at: None, pose: Default::default() }
}

/// The interpreter's numbers are all floating point. Counts must be whole.
fn whole_numbers(v: &mut Value) {
    match v {
        Value::Array(items) => items.iter_mut().for_each(whole_numbers),
        Value::Object(fields) => fields.values_mut().for_each(whole_numbers),
        Value::Number(n) if n.is_f64() => {
            if let Some(f) = n.as_f64().filter(|f| f.fract() == 0. && f.abs() < 9e15) {
                *v = json!(f as i64);
            }
        }
        _ => {}
    }
}

/// Every shape a part refers to.
fn roots(doc: &mut Doc) -> Vec<&mut Ref> {
    let mut out = vec![];
    for p in &mut doc.parts {
        out.push(&mut p.node);
        out.extend(p.joint.as_mut().into_iter().flat_map(|j| j.pivot.refs_mut()));
        out.extend(p.reach.as_mut().into_iter().flat_map(|r| r.from.refs_mut().chain(r.to.refs_mut())));
        out.extend(p.sockets.iter_mut().flat_map(|s| s.anchor.refs_mut()));
        out.extend(p.decals.iter_mut().flat_map(|d| d.anchor.refs_mut()));
        out.extend(p.coats.iter_mut().flat_map(|c| c.shapes_mut()));
        out.extend(p.colliders.iter_mut().filter_map(|c| c.node.as_mut()));
    }
    out
}
fn inputs_mut(op: &mut Op) -> Vec<&mut Ref> {
    fn anchor(a: &mut Anchor) -> Option<&mut Ref> {
        a.of.as_mut()
    }
    match op {
        Op::Union { items } | Op::Intersect { items } | Op::Hull { items } | Op::Group { items } => items.iter_mut().collect(),
        Op::Follow { of, to } => vec![of, to],
        Op::Cut { from, tools, .. } => std::iter::once(from).chain(tools).collect(),
        Op::Blend { items, minus, .. } => items.iter_mut().chain(minus).collect(),
        Op::Place { of, from, to, .. } | Op::Reach { of, from, to } => [Some(of), anchor(from), anchor(to)].into_iter().flatten().collect(),
        Op::Slice { of, .. } | Op::Bevel { of, .. } | Op::Shell { of, .. } | Op::Bend { of, .. } | Op::Twist { of, .. }
        | Op::Taper { of, .. } | Op::Subdivide { of, .. } | Op::Reduce { of, .. } | Op::Displace { of, .. } | Op::Transform { of, .. } | Op::Mirror { of, .. }
        | Op::Array { of, .. } | Op::Paint { of, .. } | Op::Rename { of, .. } | Op::Mark { of, .. } => vec![of],
        Op::Box { .. } | Op::Cylinder { .. } | Op::Tube { .. } | Op::Sphere { .. } | Op::Capsule { .. } | Op::Torus { .. }
        | Op::Wedge { .. } | Op::Mesh { .. } | Op::Extrude { .. } | Op::Revolve { .. } | Op::Sweep { .. } | Op::Loft { .. } => vec![],
    }
}

/// Keep the recipe's order, except that a parent never follows its child.
/// The prelude has already refused loops and unknown parents.
fn parents_first(doc: &mut Doc) {
    let mut waiting = std::mem::take(&mut doc.parts);
    while !waiting.is_empty() {
        let ready = waiting.iter().position(|p| p.parent.as_ref().is_none_or(|up| doc.parts.iter().any(|d| d.name == *up)));
        doc.parts.push(waiting.remove(ready.unwrap_or(0)));
    }
}
