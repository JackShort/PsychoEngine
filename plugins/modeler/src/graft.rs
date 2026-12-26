//! Take single parts out of a document and put them into another. A document
//! is plain data in model space, so an earlier version of one part can replace
//! the current one without touching anything else.
use crate::kernel::{
    Fault, Result,
    doc::{self, Doc, Node, Op},
    fault::nearest,
};
use std::collections::{BTreeMap, BTreeSet};

/// Rewrite every node index an operation reads.
pub fn renumber(op: &mut Op, map: impl Fn(u32) -> u32) {
    match op {
        Op::Union { items } | Op::Intersect { items } | Op::Hull { items } | Op::Group { items } => {
            items.iter_mut().for_each(|i| *i = map(*i));
        }
        Op::Cut { from, tools, .. } => {
            *from = map(*from);
            tools.iter_mut().for_each(|i| *i = map(*i));
        }
        Op::Blend { items, minus, .. } => items.iter_mut().chain(minus).for_each(|i| *i = map(*i)),
        Op::Follow { of, to } => (*of, *to) = (map(*of), map(*to)),
        Op::Place { of, from, to, .. } | Op::Reach { of, from, to } => {
            *of = map(*of);
            anchor(from, &map);
            anchor(to, &map);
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
        | Op::Mark { of, .. } => *of = map(*of),
        _ => {}
    }
}
fn anchor(a: &mut doc::Anchor, map: impl Fn(u32) -> u32) {
    a.refs_mut().for_each(|i| *i = map(*i));
}
/// Every node index a part names directly.
pub fn roots(p: &mut doc::Part) -> Vec<&mut u32> {
    let mut out = vec![&mut p.node];
    out.extend(p.joint.as_mut().into_iter().flat_map(|j| j.pivot.refs_mut()));
    out.extend(p.reach.as_mut().into_iter().flat_map(|r| r.from.refs_mut().chain(r.to.refs_mut())));
    out.extend(p.sockets.iter_mut().flat_map(|s| s.anchor.refs_mut()));
    out.extend(p.decals.iter_mut().flat_map(|d| d.anchor.refs_mut()));
    out.extend(p.coats.iter_mut().flat_map(|c| c.shapes_mut()));
    out.extend(p.colliders.iter_mut().filter_map(|c| c.node.as_mut()));
    out
}
/// A joint moves on its own when what it follows is not there.
pub fn only(p: &mut doc::Part, there: impl Fn(&str) -> bool) {
    if let Some(j) = &mut p.joint {
        j.follows = j.follows.take().filter(|f| there(&f.joint) && f.keeps.as_ref().is_none_or(|k| there(k)));
    }
}
/// Whether everything the document refers to is there, and before its user. A
/// recipe's own result is. One that was stored may have been edited by hand.
pub fn whole(doc: &Doc) -> Result<()> {
    let broken = |what: String| Err(Fault::new("invalid_document", what));
    let shade = |m: u32| (m as usize) < doc.materials.len();
    for (i, node) in doc.nodes.iter().enumerate() {
        let mut op = node.op.clone();
        let read = std::cell::RefCell::new(vec![]);
        renumber(&mut op, |r| {
            read.borrow_mut().push(r);
            r
        });
        let read = read.into_inner();
        if read.iter().any(|&r| r as usize >= i) || read != node.op.inputs() {
            return broken(format!("operation {i} reads one that does not come before it"));
        }
        if matches!(op, Op::Paint { material, .. } if !shade(material)) {
            return broken(format!("operation {i} uses a material that is not there"));
        }
    }
    for p in &doc.parts {
        if let Some(r) = roots(&mut p.clone()).into_iter().find(|r| **r as usize >= doc.nodes.len()) {
            return broken(format!("`{}` uses operation {r}, and there are {}", p.name, doc.nodes.len()));
        }
        if p.material.is_some_and(|m| !shade(m)) {
            return broken(format!("`{}` has a material that is not there", p.name));
        }
    }
    Ok(())
}
fn copy(node: &Node, nodes: impl Fn(u32) -> u32, materials: impl Fn(u32) -> u32) -> Result<Node> {
    let mut out = node.clone();
    renumber(&mut out.op, &nodes);
    // A new operation must be added to `renumber` before it can be moved.
    if out.op.inputs() != node.op.inputs().into_iter().map(&nodes).collect::<Vec<_>>() {
        return Err(Fault::new("cannot_move", "An operation of this part cannot be copied between recipes."));
    }
    if let Op::Paint { material, .. } = &mut out.op {
        *material = materials(*material);
    }
    Ok(out)
}
pub fn unknown(what: &str, name: &str, known: &[&str]) -> Box<Fault> {
    let mut list = known.iter().take(24).copied().collect::<Vec<_>>().join(", ");
    if known.len() > 24 {
        list += &format!(" and {} more", known.len() - 24);
    }
    let fault = Fault::new(&format!("unknown_{what}"), format!("There is no {what} `{name}`. This model has: {list}."));
    match nearest(name, known.iter().copied()) {
        Some(n) => fault.fix(format!("`{n}`")),
        None => fault,
    }
}
fn names(doc: &Doc) -> Vec<&str> {
    doc.parts.iter().map(|p| p.name.as_str()).collect()
}

/// A document with only these parts and what they are made from.
pub fn extract(source: &Doc, parts: &[String]) -> Result<Doc> {
    let mut picked = vec![];
    for name in parts {
        if !source.parts.iter().any(|p| p.name == *name) {
            return Err(unknown("part", name, &names(source)));
        }
    }
    let mut used = BTreeSet::new();
    let mut open = vec![];
    for p in source.parts.iter().filter(|p| parts.contains(&p.name)) {
        let mut p = p.clone();
        p.parent = p.parent.filter(|n| parts.contains(n));
        // Without both of its ends it stays where it stands.
        p.reach = p.reach.filter(|r| p.parent.is_some() && parts.contains(&r.on));
        only(&mut p, |n| parts.iter().any(|p| p == n));
        open.extend(roots(&mut p).into_iter().map(|i| *i));
        p.touches.retain(|n| parts.contains(n));
        picked.push(p);
    }
    while let Some(i) = open.pop() {
        if used.insert(i) {
            let Some(node) = source.nodes.get(i as usize) else {
                return Err(Fault::new("invalid_document", format!("Node {i} does not exist.")));
            };
            open.extend(node.op.inputs());
        }
    }
    let node: BTreeMap<u32, u32> = used.iter().enumerate().map(|(new, &old)| (old, new as u32)).collect();
    let mut shades = picked.iter().filter_map(|p| p.material).collect::<BTreeSet<_>>();
    for &i in &used {
        if let Op::Paint { material, .. } = source.nodes[i as usize].op {
            shades.insert(material);
        }
    }
    let shade: BTreeMap<u32, u32> = shades.iter().enumerate().map(|(new, &old)| (old, new as u32)).collect();
    let mut out = Doc {
        version: source.version,
        materials: shades.iter().filter_map(|&i| source.materials.get(i as usize).cloned()).collect(),
        finish: source.finish.clone(),
        ..Doc::default()
    };
    for &i in &used {
        out.nodes.push(copy(&source.nodes[i as usize], |i| node[&i], |i| shade[&i])?);
    }
    for mut p in picked {
        roots(&mut p).into_iter().for_each(|i| *i = node[i]);
        p.material = p.material.map(|i| shade[&i]);
        out.parts.push(p);
    }
    out.clips = source
        .clips
        .iter()
        .filter_map(|c| {
            let mut c = c.clone();
            c.tracks.retain(|t| parts.contains(&t.part));
            (!c.tracks.is_empty()).then_some(c)
        })
        .collect();
    Ok(out)
}

/// What the recipe itself makes of one part, whatever line it is written on.
pub fn fingerprint(source: &Doc, part: &str) -> Result<String> {
    let mut piece = extract(source, &[part.to_owned()])?;
    piece.nodes.iter_mut().for_each(|n| n.line = None);
    piece.clips.clear();
    piece.finish.clear();
    Ok(world::fingerprint(&piece))
}

/// Replace one part with the only part of `piece`. Its material names keep
/// their current meaning, so recolouring the model also recolours the part.
pub fn graft(into: &mut Doc, piece: &Doc) -> Result<()> {
    let [part] = piece.parts.as_slice() else {
        return Err(Fault::new("invalid_document", "Expected exactly one part."));
    };
    let first = into.nodes.len() as u32;
    let mut shade = vec![];
    for m in &piece.materials {
        shade.push(match into.materials.iter().position(|x| x.name == m.name) {
            Some(i) => i as u32,
            None => {
                into.materials.push(m.clone());
                into.materials.len() as u32 - 1
            }
        });
    }
    for n in &piece.nodes {
        let mut n = copy(n, |i| i + first, |i| shade[i as usize])?;
        n.line = None;
        into.nodes.push(n);
    }
    let mut part = part.clone();
    roots(&mut part).into_iter().for_each(|i| *i += first);
    part.material = part.material.map(|i| shade[i as usize]);
    let known: Vec<String> = into.parts.iter().map(|p| p.name.clone()).collect();
    if let Some(slot) = into.parts.iter_mut().find(|p| p.name == part.name) {
        // Where the part hangs and what it may touch belong to the whole
        // model. `extract` could not keep names of other parts.
        part.parent = slot.parent.clone();
        part.touches = slot.touches.clone();
        part.reach = slot.reach.clone();
        if let (Some(j), Some(s)) = (&mut part.joint, &slot.joint) {
            j.follows = s.follows.clone();
        }
        *slot = part;
    } else {
        part.parent = part.parent.filter(|p| known.contains(p));
        part.reach = part.reach.filter(|r| part.parent.is_some() && known.contains(&r.on));
        only(&mut part, |n| known.iter().any(|p| p == n));
        into.parts.push(part);
    }
    Ok(())
}

/// The recipe lines that made a part, first and last.
pub fn lines(source: &Doc, part: &str) -> Option<[u32; 2]> {
    let piece = extract(source, &[part.to_owned()]).ok()?;
    let at = piece.nodes.iter().filter_map(|n| n.line);
    Some([at.clone().min()?, at.max()?])
}
