//! Parts, their place in the tree, and digests of what shaped them.
use super::{Hash, Shapes, hash, line, store::{Cache, Item}, unknown_part};
use crate::kernel::{
    check::body::Body,
    coat::{self, Pelt},
    doc::{self, Anchor, Doc, JointKind, Ref},
    fault::{Fault, Result},
    model::{Collider, Decal, Joint, Part, Socket},
    place::{self, Frame, Shape},
    reach::Reach,
    solid::Solid,
};
use blake3::Hasher;
use glam::{DAffine3, DVec3};
use std::{collections::BTreeSet, sync::Arc};

pub(super) fn resolve(doc: &Doc, shapes: &Shapes, cache: &mut Cache) -> Result<Vec<Part>> {
    let order = order(doc)?;
    let place = |name: &str| order.iter().position(|&(i, _)| doc.parts[i].name == name);
    let mut out: Vec<Part> = Vec::with_capacity(order.len());
    // Where each part's origin is in model space.
    let mut origins: Vec<DVec3> = Vec::with_capacity(order.len());
    for &(index, parent) in &order {
        let p = &doc.parts[index];
        let above = parent.map_or(DVec3::ZERO, |i| origins[i]);
        let inherited = parent.and_then(|i| out[i].material);
        let made = one(doc, p, shapes, cache, above, inherited).map_err(|e| e.part(&p.name).line(line(doc, p.node)));
        let (mut part, origin) = made?;
        part.parent = parent;
        if let (Some(r), Some(to)) = (&p.reach, p.reach.as_ref().and_then(|r| place(&r.on))) {
            let far = anchor(&r.to, shapes.get(p.node), shapes).map_err(|e| e.part(&p.name).line(line(doc, p.node)))?.point;
            part.reach = Some(Reach { from: part.origin, to, at: far - origins[to], way: far - origin, run: None });
        }
        out.push(part);
        origins.push(origin);
    }
    Ok(out)
}

/// Document indices with parents first, and each one's parent in the new order.
/// Otherwise the document's own order stays.
fn order(doc: &Doc) -> Result<Vec<(usize, Option<usize>)>> {
    let fault = |i: usize, e: Box<Fault>| Err(e.part(&doc.parts[i].name).line(line(doc, doc.parts[i].node)));
    let mut parents = vec![None; doc.parts.len()];
    let mut faces = vec![None; doc.parts.len()];
    for (i, p) in doc.parts.iter().enumerate() {
        if let Some(r) = &p.reach {
            faces[i] = doc.parts.iter().position(|o| o.name == r.on);
            if faces[i].is_none() || p.parent.is_none() {
                return fault(i, unknown_part(doc, p.parent.as_ref().map_or("", |_| &r.on), &format!("Part `{}` reaches to", p.name)));
            }
        }
        for name in p.parent.iter().chain(&p.touches) {
            let Some(at) = doc.parts.iter().position(|o| o.name == *name) else {
                let what = if p.parent.as_ref() == Some(name) { "is attached to" } else { "is allowed to touch" };
                return fault(i, unknown_part(doc, name, &format!("Part `{}` {what}", p.name)));
            };
            if p.parent.as_ref() == Some(name) {
                parents[i] = Some(at);
            }
        }
    }
    let mut place = vec![None; doc.parts.len()];
    let mut out = vec![];
    for i in 0..doc.parts.len() {
        // Down to what each part waits for: its parent, and what it faces.
        let mut chain = vec![i];
        while let Some(&k) = chain.last() {
            let next = [parents[k], faces[k]].into_iter().flatten().find(|&w| place[w].is_none());
            let Some(next) = next.filter(|_| place[k].is_none()) else {
                chain.pop();
                if place[k].is_none() {
                    place[k] = Some(out.len());
                    out.push((k, parents[k].and_then(|p| place[p])));
                }
                continue;
            };
            if let Some(start) = chain.iter().position(|&c| c == next) {
                let circle = &chain[start..];
                let names: Vec<_> = circle.iter().chain([&next]).map(|&c| format!("`{}`", doc.parts[c].name)).collect();
                if let Some(&r) = circle.iter().find(|&&c| faces[c].is_some()) {
                    let e = Fault::new("reach_cycle", format!("These parts wait for each other to know where they are: {}.", names.join(" to ")));
                    return fault(r, e.fix(format!("Let `{}` reach between places on parts that do not hang on it or reach for it.", doc.parts[r].name)));
                }
                let e = Fault::new("parent_cycle", format!("Parts are attached in a circle: {}.", names.join(" to ")));
                return fault(next, e.fix(format!("Remove the parent of `{}`.", doc.parts[next].name)));
            }
            chain.push(next);
        }
    }
    Ok(out)
}

pub(super) fn material(doc: &Doc, index: u32) -> Result<()> {
    if (index as usize) < doc.materials.len() {
        return Ok(());
    }
    Err(Fault::new("unknown_material", format!("Material {index} is not in the document, which has {}.", doc.materials.len()))
        .fix("Declare the material before using it."))
}

/// An anchor that names no shape means the part's own.
fn anchor(a: &Anchor, own: &Shape, shapes: &Shapes) -> Result<Frame> {
    let frame = place::frame(a, Some(a.of.map_or(own, |r| shapes.get(r).as_ref())))?;
    Ok(match a.home {
        Some(h) => frame.moved(place::since_home(shapes.get(h))?),
        None => frame,
    })
}

fn one(
    doc: &Doc,
    p: &doc::Part,
    shapes: &Shapes,
    cache: &mut Cache,
    above: DVec3,
    inherited: Option<u32>,
) -> Result<(Part, DVec3)> {
    let own = shapes.get(p.node).clone();
    p.material.map_or(Ok(()), |m| material(doc, m))?;
    if let Some(m) = p.mass.filter(|m| !doc::MASS.contains(m)) {
        let (least, most) = doc::MASS.into_inner();
        return Err(Fault::new("part_mass", format!("A mass of {m} kg is not possible. It goes from {least} to {most}.")).fix("mass: 12"));
    }
    let origin = match (&p.joint, &p.reach) {
        (Some(j), _) => anchor(&j.pivot, &own, shapes)?.point,
        (None, Some(r)) => anchor(&r.from, &own, shapes)?.point,
        (None, None) => above,
    };
    let mut joint = p.joint.as_ref().map(joint).transpose()?;
    if let (Some(made), Some(home)) = (&mut joint, p.joint.as_ref().and_then(|j| j.pivot.home)) {
        // Through a frame, which clears the dust of quarter turns.
        made.axis = Frame::new(DVec3::ZERO, place::since_home(shapes.get(home))?.transform_vector3(made.axis)).normal;
    }
    let mut names = BTreeSet::new();
    let mut sockets = vec![];
    for s in &p.sockets {
        if s.name.is_empty() || !names.insert(&s.name) {
            return Err(Fault::new("socket_name", format!("Every socket on a part needs its own name. `{}` is empty or used twice.", s.name))
                .fix(format!("`{}_2`", if s.name.is_empty() { "socket" } else { &s.name })));
        }
        let mut frame = anchor(&s.anchor, &own, shapes)?.stand();
        frame.translation -= origin;
        sockets.push(Socket { name: s.name.clone(), frame, accepts: s.accepts.clone() });
    }
    let mut decals = vec![];
    for d in &p.decals {
        let mut frame = anchor(&d.anchor, &own, shapes)?;
        frame.point += frame.u * d.offset[0] + frame.v * d.offset[1] - origin;
        let (sin, cos) = (libm::sin(d.angle.to_radians()), libm::cos(d.angle.to_radians()));
        (frame.u, frame.v) = (frame.u * cos + frame.v * sin, frame.v * cos - frame.u * sin);
        decals.push(Decal { frame, look: d.clone() });
    }
    let colliders = p
        .colliders
        .iter()
        .map(|c| Collider { kind: c.kind, solid: c.node.map(|n| moved(shapes, cache, n, origin)) })
        .collect();
    let mut part = Part {
        name: p.name.clone(),
        parent: None,
        origin: origin - above,
        solid: moved(shapes, cache, p.node, origin),
        material: p.material.or(inherited),
        joint,
        reach: None,
        sockets,
        decals,
        pelts: vec![],
        colliders,
        touches: p.touches.clone(),
        mass: p.mass,
        digest: String::new(),
    };
    part.pelts = p.coats.iter().map(|c| pelt(c, p, &part, shapes, cache, origin)).collect::<Result<_>>()?;
    part.digest = digest(doc, p, &part, shapes, cache, origin);
    Ok((part, origin))
}

/// A node's solid relative to an origin. Unchanged parts keep the same `Arc`.
fn moved(shapes: &Shapes, cache: &mut Cache, node: Ref, origin: DVec3) -> Arc<Solid> {
    let mut h = Hasher::new_derive_key("modeler part solid");
    h.update(&shapes.hashes[node as usize]);
    // To the bit: the sign of a zero shows in the points.
    origin.to_array().iter().for_each(|x| _ = h.update(&x.to_bits().to_le_bytes()));
    let key = *h.finalize().as_bytes();
    if let Some(Item::Solid(s)) = cache.get(&key) {
        return s;
    }
    let mut solid = shapes.get(node).solid.clone();
    solid.transform(DAffine3::from_translation(-origin));
    let solid = Arc::new(solid);
    cache.put(key, Item::Solid(solid.clone()));
    solid
}
/// Everything about a coat that its shapes and numbers say.
fn ask(h: &mut Hasher, c: &coat::Coat, shapes: &Shapes, cache: &mut Cache) {
    // The numbers of nodes change with the recipe, what they made does not.
    let mut plain = c.clone();
    plain.shapes_mut().into_iter().for_each(|r| *r = 0);
    hash::value(h, &serde_json::to_value(&plain).unwrap_or_default());
    c.shapes().into_iter().for_each(|r| _ = h.update(&geometry(shapes, cache, r)));
}
fn pelt(c: &coat::Coat, p: &doc::Part, part: &Part, shapes: &Shapes, cache: &mut Cache, origin: DVec3) -> Result<Arc<Pelt>> {
    let mut h = Hasher::new_derive_key("modeler coat");
    h.update(&geometry(shapes, cache, p.node));
    origin.to_array().iter().for_each(|&x| hash::number(&mut h, x));
    ask(&mut h, &c.form(), shapes, cache);
    // The materials of a piece are the document's.
    let paints = c.piece.iter().flat_map(|&r| &shapes.get(r).solid.surfaces);
    paints.for_each(|s| _ = h.update(&s.material.unwrap_or(u32::MAX).to_le_bytes()));
    let key = *h.finalize().as_bytes();
    if let Some(Item::Pelt(grown)) = cache.get(&key) {
        // The colours may be new. They move nothing.
        return Ok(if grown.coat == *c { grown } else { Arc::new(Pelt { coat: c.clone(), ..(*grown).clone() }) });
    }
    let mut area = |r: &coat::Region| match r {
        coat::Region::Inside(n) => Ok(coat::Area::Inside(Body::new(&moved(shapes, cache, *n, origin)))),
        coat::Region::Named(name) => {
            let list: Vec<u32> = part.solid.surfaces.iter().zip(0..).filter(|(s, _)| s.answers(name)).map(|(_, i)| i).collect();
            if list.is_empty() {
                let known: BTreeSet<&str> = part.solid.surfaces.iter().map(|s| s.name.as_str()).collect();
                let known: Vec<&str> = known.into_iter().take(12).collect();
                return Err(Fault::new("unknown_surface", format!("The coat names the surface `{name}`, and the part has {}.", known.join(", ")))
                    .fix("Name one of them, or lay a shape around the place: `bare: sphere(0.05).at([0, 1, 0])`"));
            }
            Ok(coat::Area::Surfaces(list))
        }
    };
    let on = c.on.iter().map(&mut area).collect::<Result<_>>()?;
    let bare = c.bare.iter().map(&mut area).collect::<Result<_>>()?;
    let piece = c.piece.map(|r| Arc::new(shapes.get(r).solid.clone()));
    let grown = Arc::new(coat::grow(c, &part.solid, &coat::Shapes { piece, on, bare })?);
    cache.put(key, Item::Pelt(grown.clone()));
    Ok(grown)
}
fn geometry(shapes: &Shapes, cache: &mut Cache, node: Ref) -> Hash {
    let mut h = Hasher::new_derive_key("modeler solid digest");
    h.update(&shapes.hashes[node as usize]);
    let key = *h.finalize().as_bytes();
    if let Some(Item::Digest(d)) = cache.get(&key) {
        return d;
    }
    let digest = hash::solid(&shapes.get(node).solid);
    cache.put(key, Item::Digest(digest));
    digest
}

/// Covers the part's shape, origin, materials, joint, sockets and colliders in
/// model space. The parent, the name and the numbers of materials are left out,
/// so a part keeps its digest when only something else moved. A part without a
/// joint shares the origin of the part it is fixed to, so moving that pivot
/// does change it, because its vertices really are different.
fn digest(doc: &Doc, p: &doc::Part, part: &Part, shapes: &Shapes, cache: &mut Cache, origin: DVec3) -> String {
    let mut h = Hasher::new_derive_key("modeler part digest");
    let paint = |h: &mut Hasher, m: Option<u32>| match m.and_then(|m| doc.materials.get(m as usize)) {
        Some(m) => hash::value(h, &serde_json::to_value(m).unwrap_or_default()),
        None => hash::text(h, ""),
    };
    let point = |h: &mut Hasher, p: DVec3| p.to_array().iter().for_each(|&x| hash::number(h, x));
    let count = |h: &mut Hasher, n: usize| {
        h.update(&(n as u64).to_le_bytes());
    };
    h.update(&geometry(shapes, cache, p.node));
    point(&mut h, origin);
    paint(&mut h, part.material);
    for s in &part.solid.surfaces {
        paint(&mut h, s.material);
        if let Some(way) = s.grain {
            hash::text(&mut h, "grain");
            point(&mut h, way);
        }
    }
    match &part.joint {
        None => count(&mut h, 0),
        Some(j) => {
            h.update(&[1 + j.kind as u8]);
            point(&mut h, j.axis);
            match j.limits {
                None => count(&mut h, 0),
                Some(l) => l.iter().for_each(|&x| hash::number(&mut h, x)),
            }
            if j.pitch != 0. {
                hash::number(&mut h, j.pitch);
            }
            hash::value(&mut h, &j.physics.clone().into());
        }
    }
    count(&mut h, part.sockets.len());
    for s in &part.sockets {
        hash::text(&mut h, &s.name);
        s.frame.to_cols_array().iter().for_each(|&x| hash::number(&mut h, x));
        count(&mut h, s.accepts.len());
        s.accepts.iter().for_each(|a| hash::text(&mut h, a));
    }
    count(&mut h, p.colliders.len());
    for c in &p.colliders {
        h.update(&[c.kind as u8, u8::from(c.node.is_some())]);
        if let Some(n) = c.node {
            h.update(&geometry(shapes, cache, n));
        }
    }
    for d in &part.decals {
        [d.frame.point, d.frame.u, d.frame.v].iter().for_each(|&p| point(&mut h, p));
        // The frame says where. The anchor's node number changes with the recipe.
        let look = doc::Decal { anchor: Default::default(), ..d.look.clone() };
        hash::value(&mut h, &serde_json::to_value(&look).unwrap_or_default());
    }
    for c in &p.coats {
        hash::text(&mut h, "coat");
        ask(&mut h, c, shapes, cache);
    }
    if let Some(m) = part.mass {
        hash::text(&mut h, "mass");
        hash::number(&mut h, m);
    }
    h.finalize().to_hex().to_string()
}

fn joint(j: &doc::Joint) -> Result<Joint> {
    let axis = DVec3::from_array(j.axis);
    let axis = axis.try_normalize().filter(|_| axis.is_finite()).ok_or_else(|| {
        Fault::new("joint_axis", format!("The joint's axis {:?} has no direction.", j.axis)).fix("axis: [0, 1, 0]")
    })?;
    if let Some([low, high]) = j.limits
        && !(low.is_finite() && high.is_finite() && low <= high)
    {
        return Err(Fault::new("joint_limits", format!("The joint's limits [{low}, {high}] are not in order. The lower one comes first."))
            .fix(format!("limits: [{}, {}]", low.min(high), low.max(high))));
    }
    let limits = j.limits.map(|l| match j.kind {
        JointKind::Slider => l,
        JointKind::Ball => [-l[1], l[1]].map(f64::to_radians),
        _ => l.map(f64::to_radians),
    });
    let pitch = j.pitch.unwrap_or(0.);
    if (j.kind == JointKind::Screw) != (pitch != 0.) || !pitch.is_finite() {
        return Err(Fault::new("joint_pitch", "A screw needs a pitch, the metres it moves along its axis in one turn. No other joint has one.").fix("pitch: 0.004"));
    }
    Ok(Joint { kind: j.kind, axis, limits, pitch, follows: None, physics: j.physics.clone() })
}
