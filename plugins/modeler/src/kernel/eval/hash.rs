//! Content hashes. Changing how any operation builds its result does not need a
//! new salt, because hashes only live as long as a session.
use super::Hash;
use crate::kernel::{
    doc::{Doc, Op, Ref},
    solid::Solid,
};
use blake3::Hasher;
use serde_json::Value;

/// One hash per node, in order. Inputs must come before their users.
pub(super) fn nodes(doc: &Doc) -> Vec<Hash> {
    let mut out: Vec<Hash> = Vec::with_capacity(doc.nodes.len());
    for node in &doc.nodes {
        // References become their place in the list of inputs, whose hashes
        // follow. Which node number they had does not matter.
        let mut op = node.op.clone();
        let mut inputs = vec![];
        each_ref(&mut op, &mut |r| {
            inputs.push(*r);
            *r = inputs.len() as Ref - 1;
        });
        let mut h = Hasher::new();
        h.update(serde_json::to_string(&op).unwrap_or_default().as_bytes());
        for r in inputs {
            h.update(&out[r as usize]);
        }
        out.push(*h.finalize().as_bytes());
    }
    out
}
/// Visit references in the order of [`Op::inputs`].
fn each_ref(op: &mut Op, f: &mut dyn FnMut(&mut Ref)) {
    match op {
        Op::Union { items } | Op::Intersect { items } | Op::Hull { items } | Op::Group { items } => items.iter_mut().for_each(f),
        Op::Follow { of, to } => {
            f(of);
            f(to);
        }
        Op::Cut { from, tools, .. } => {
            f(from);
            tools.iter_mut().for_each(f);
        }
        Op::Blend { items, minus, .. } => items.iter_mut().chain(minus).for_each(f),
        Op::Place { of, from, to, .. } | Op::Reach { of, from, to } => {
            f(of);
            from.of.iter_mut().chain(&mut to.of).for_each(f);
        }
        Op::Slice { of, .. }
        | Op::Bevel { of, .. }
        | Op::Shell { of, .. }
        | Op::Bend { of, .. }
        | Op::Twist { of, .. }
        | Op::Taper { of, .. }
        | Op::Subdivide { of, .. }
        | Op::Reduce { of, .. }
        | Op::Displace { of, .. }
        | Op::Transform { of, .. }
        | Op::Mirror { of, .. }
        | Op::Array { of, .. }
        | Op::Paint { of, .. }
        | Op::Rename { of, .. }
        | Op::Mark { of, .. } => f(of),
        Op::Box { .. }
        | Op::Cylinder { .. }
        | Op::Tube { .. }
        | Op::Sphere { .. }
        | Op::Capsule { .. }
        | Op::Torus { .. }
        | Op::Wedge { .. }
        | Op::Mesh { .. }
        | Op::Extrude { .. }
        | Op::Revolve { .. }
        | Op::Sweep { .. }
        | Op::Loft { .. } => {}
    }
}

/// Points, triangles and surface names. Materials are left out, because their
/// numbers mean nothing without the document.
pub(in crate::kernel) fn solid(s: &Solid) -> Hash {
    let mut h = Hasher::new();
    let mut buffer: Vec<u8> = vec![];
    for p in &s.points {
        p.to_array().iter().for_each(|&x| buffer.extend(bits(x)));
    }
    h.update(&(s.points.len() as u64).to_le_bytes()).update(&buffer);
    buffer.clear();
    for (t, o) in s.triangles.iter().zip(&s.owner) {
        t.iter().chain([o]).for_each(|i| buffer.extend(i.to_le_bytes()));
    }
    h.update(&(s.triangles.len() as u64).to_le_bytes()).update(&buffer);
    for x in &s.surfaces {
        text(&mut h, &x.name);
        h.update(&[x.kind as u8]);
    }
    *h.finalize().as_bytes()
}
/// Negative zero is zero.
fn bits(x: f64) -> [u8; 8] {
    (x + 0.).to_bits().to_le_bytes()
}
pub(super) fn number(h: &mut Hasher, x: f64) {
    h.update(&bits(x));
}
pub(super) fn text(h: &mut Hasher, s: &str) {
    h.update(&(s.len() as u64).to_le_bytes()).update(s.as_bytes());
}
/// Independent of the order of an object's keys.
pub(super) fn value(h: &mut Hasher, v: &Value) {
    match v {
        Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            h.update(b"{").update(&(keys.len() as u64).to_le_bytes());
            for k in keys {
                text(h, k);
                value(h, &map[k]);
            }
        }
        Value::Array(list) => {
            h.update(b"[").update(&(list.len() as u64).to_le_bytes());
            list.iter().for_each(|v| value(h, v));
        }
        other => text(h, &other.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::doc::Node;
    use serde_json::json;

    #[test]
    fn references_are_visited_in_the_order_inputs_gives() {
        for op in [
            json!({"op":"union","items":[4,2,9]}),
            json!({"op":"cut","from":7,"tools":[1,3]}),
            json!({"op":"blend","items":[5,6],"radius":1.,"minus":[2]}),
            json!({"op":"place","of":3,"from":{"of":8,"at":"top"},"to":{"of":1,"at":"top"}}),
            json!({"op":"place","of":3,"from":{"at":"top"},"to":{"of":1,"at":"top"}}),
            json!({"op":"mark","of":6,"name":"a","point":[0.,0.,0.],"normal":[0.,1.,0.]}),
        ] {
            let mut op: Op = serde_json::from_value(op).unwrap();
            let (inputs, mut seen) = (op.inputs(), vec![]);
            each_ref(&mut op, &mut |r| seen.push(*r));
            assert_eq!(seen, inputs);
        }
    }
    #[test]
    fn hashes_ignore_lines_and_indices_but_not_roles() {
        let doc = |ops: Vec<Value>| Doc {
            nodes: ops.into_iter().map(|v| serde_json::from_value::<Node>(v).unwrap()).collect(),
            ..Doc::default()
        };
        let a = nodes(&doc(vec![
            json!({"op":"sphere","radius":1.,"line":1}),
            json!({"op":"sphere","radius":2.}),
            json!({"op":"cut","from":0,"tools":[1]}),
        ]));
        let b = nodes(&doc(vec![
            json!({"op":"sphere","radius":2.,"line":9}),
            json!({"op":"sphere","radius":5.}),
            json!({"op":"sphere","radius":1.}),
            json!({"op":"cut","from":2,"tools":[0],"line":4}),
            json!({"op":"cut","from":0,"tools":[2]}),
        ]));
        assert_eq!((a[0], a[1], a[2]), (b[2], b[0], b[3]));
        assert_ne!(b[3], b[4]);
        let split = nodes(&doc(vec![
            json!({"op":"sphere","radius":1.}),
            json!({"op":"blend","items":[0,0],"minus":[0],"radius":1.}),
            json!({"op":"blend","items":[0],"minus":[0,0],"radius":1.}),
        ]));
        assert_ne!(split[1], split[2]);
    }
}
