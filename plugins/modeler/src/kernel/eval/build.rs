//! Run one operation on the shapes it reads.
use super::{inherit, store::Remark};
use crate::kernel::{
    bevel, csg,
    doc::{Anchor, EdgeQuery, Op, Ref},
    edges,
    fault::{Fault, Result},
    organic,
    place::{self, Frame, SIDES, Shape},
    reach,
    shapes,
    solid::{Bounds, MAX_TRIANGLES, Solid},
};
use glam::{DAffine3, DVec3};
use std::collections::BTreeMap;

/// `inputs` follow the order of [`Op::inputs`]. What was done differently from
/// what was asked comes beside the shape.
pub(super) fn run(op: &Op, inputs: &[&Shape]) -> Result<(Shape, Option<Remark>)> {
    run_again(op, inputs, &None)
}
/// The same for a cut whose first shape may have been read before.
pub(super) fn run_again(op: &Op, inputs: &[&Shape], read: &Option<csg::Read>) -> Result<(Shape, Option<Remark>)> {
    let mut remark = None;
    let out = make(op, inputs, &mut remark, read)?;
    let quick = matches!(op, Op::Paint { .. } | Op::Rename { .. } | Op::Mark { .. });
    if !quick {
        trust(op, &out.solid)?;
    }
    Ok((out, remark))
}

fn make(op: &Op, inputs: &[&Shape], remark: &mut Option<Remark>, read: &Option<csg::Read>) -> Result<Shape> {
    let of = || inputs[0].clone();
    let solids = || inputs.iter().map(|s| &s.solid).collect::<Vec<_>>();
    let keep = |solid: Solid| Shape { solid, marks: inputs[0].marks.clone() };
    Ok(match op {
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
        | Op::Loft { .. } => {
            let (solid, joined) = shapes::build_noted(op)?;
            *remark = joined.map(Remark::Joined);
            solid.into()
        }

        Op::Union { items } => {
            some(items, "union")?;
            Shape { solid: csg::union(&solids())?, marks: marks(inputs, None) }
        }
        Op::Intersect { items } => {
            some(items, "intersect")?;
            Shape { solid: csg::intersect(&solids())?, marks: marks(inputs, None) }
        }
        Op::Hull { items } => {
            some(items, "hull")?;
            Shape { solid: csg::hull(&solids())?, marks: marks(inputs, None) }
        }
        Op::Cut { tools, label, .. } => {
            some(tools, "cut")?;
            let label = label.as_deref();
            let mut kept = inputs[0].marks.clone();
            for (name, frame) in marks(&inputs[1..], label) {
                kept.entry(name).or_insert(frame);
            }
            let tools: Vec<_> = inputs[1..].iter().map(|t| inherit::open(&inputs[0].solid, &t.solid)).collect();
            let mut solid = csg::cut_again(&inputs[0].solid, &tools.iter().map(AsRef::as_ref).collect::<Vec<_>>(), label, read)?;
            inherit::close(&mut solid);
            Shape { solid, marks: kept }
        }
        Op::Slice { point, normal, label, .. } => {
            let normal = direction(*normal, "The plane's normal")?;
            let mut solid = csg::slice(&inputs[0].solid, DVec3::from_array(*point), normal, label.as_deref())?;
            inherit::open_new(&inputs[0].solid, &mut solid);
            inherit::close(&mut solid);
            keep(solid)
        }
        Op::Bevel { edges, width, segments, shape, fit, .. } => {
            let (solid, used) = bevel_edges(&inputs[0].solid, edges, *width, (*segments, *shape), *fit)?;
            *remark = (used < *width).then_some(Remark::Narrowed(used));
            keep(solid)
        }
        Op::Shell { wall, open, .. } => {
            let (solid, off) = csg::shell_noted(&inputs[0].solid, *wall, open)?;
            *remark = off.map(Remark::Rounded);
            keep(solid)
        }
        Op::Bend { axis, angle, toward, hold, .. } => {
            let mut s = of();
            place::bend(&mut s, *axis, *angle, toward.map(DVec3::from_array), *hold)?;
            s
        }
        Op::Twist { axis, angle, .. } => {
            let mut s = of();
            place::twist(&mut s, *axis, *angle)?;
            s
        }
        Op::Taper { axis, scale, .. } => {
            let mut s = of();
            place::taper(&mut s, *axis, *scale)?;
            s
        }
        Op::Subdivide { .. } | Op::Reduce { .. } | Op::Displace { .. } | Op::Blend { .. } => organic(op, inputs)?,

        Op::Transform { move_by, rotate, scale, pivot, .. } => {
            let mut s = of();
            place::transform(&mut s, motion(*move_by, *rotate, *scale, *pivot)?);
            s
        }
        Op::Place { from, to, gap, offset, spin, face, contact, tilt, .. } => {
            let mut s = of();
            let mut rest = inputs[1..].iter();
            let own = from.of.and_then(|_| rest.next().copied()).unwrap_or(inputs[0]);
            let target = to.of.and_then(|_| rest.next().copied());
            let start = place::frame(&whole(from), Some(own))?;
            let mut to = place::frame(to, target)?;
            let mut m = place::snap(start, to, *gap, *offset, *spin, *face);
            if let Some(target) = target.filter(|_| *tilt) {
                let middle = place::frame(&Anchor { uv: None, ..whole(from) }, Some(own))?;
                (m, to) = place::tilt(m, m.transform_point3(middle.point), to, &target.solid, *gap)?;
            }
            place::transform(&mut s, m);
            if let Some(target) = target.filter(|_| *contact)
                && let Some(free) = place::travel(&s.solid, &target.solid, to.normal)
            {
                place::transform(&mut s, DAffine3::from_translation(to.normal * (gap - free)));
            }
            s
        }
        Op::Reach { from, to, .. } => {
            let mut rest = inputs[1..].iter();
            let mut read = |a: &Anchor| place::frame(a, a.of.and_then(|_| rest.next().copied())).map(|f| f.point);
            let (from, to) = (read(from)?, read(to)?);
            let Some(turn) = reach::stand(to - from) else {
                return Err(Fault::new("reach_nowhere", format!("The two places that it reaches between are one point, {:?}, so there is no way to turn it.", from.to_array().map(|x| (x * 1e4).round() / 1e4)))
                    .fix("reach: { from: boom.at(\"pin\"), to: stick.at(\"pin\") }, with a distance between the two"));
            };
            let mut s = of();
            place::transform(&mut s, DAffine3::from_rotation_translation(turn, from));
            s
        }
        Op::Mirror { axis, at, both, .. } => {
            let along = axis.vector();
            let m = DAffine3::from_scale(DVec3::ONE - along * 2.);
            let m = DAffine3::from_translation(along * (2. * at)) * m;
            repeat(inputs[0], if *both { vec![DAffine3::IDENTITY, m] } else { vec![m] })?
        }
        Op::Array { layout, .. } => repeat(inputs[0], place::copies(layout)?)?,

        Op::Paint { material, surfaces, bare, grain, .. } => {
            let mut s = of();
            for i in surfaces_named(&s.solid, surfaces.as_deref(), "paint")? {
                let own = &mut s.solid.surfaces[i as usize];
                if *bare && own.material.is_some() {
                    continue;
                }
                own.material = Some(*material);
                own.grain = grain.map(|a| a.vector());
            }
            s
        }
        Op::Rename { surfaces, name, .. } => {
            let mut s = of();
            named(name)?;
            for i in surfaces_named(&s.solid, surfaces.as_deref(), "rename")? {
                let own = &mut s.solid.surfaces[i as usize].name;
                *own = match surfaces {
                    Some(query) => renamed(own, query, name),
                    None => format!("{name}.{own}"),
                };
            }
            s
        }
        Op::Group { items } => {
            some(items, "group")?;
            let mut solid = inputs[0].solid.clone();
            inputs[1..].iter().for_each(|s| solid.append(&s.solid));
            Shape { solid, marks: inputs[0].marks.clone() }
        }
        Op::Follow { .. } => {
            let mut s = of();
            place::transform(&mut s, place::since_home(inputs[1])?);
            s
        }
        Op::Mark { name, point, normal, .. } => {
            named(name)?;
            if SIDES.contains(&name.as_str()) {
                return Err(Fault::new("mark_name", format!("`{name}` always means a side of the bounds, so a mark cannot use it."))
                    .fix(format!("`{name}_mark`")));
            }
            let mut s = of();
            let point = DVec3::from_array(*point);
            s.marks.insert(name.clone(), Frame::new(point, direction(*normal, "The mark's normal")?));
            s
        }
    })
}

/// Soft forms. Marks stay where they were.
fn organic(op: &Op, inputs: &[&Shape]) -> Result<Shape> {
    let solids: Vec<&Solid> = inputs.iter().map(|s| &s.solid).collect();
    let solid = match op {
        Op::Blend { items, radius, cell, .. } => {
            some(items, "blend")?;
            let (add, minus) = solids.split_at(items.len());
            return Ok(Shape { solid: organic::blend(add, minus, *radius, *cell)?, marks: marks(&inputs[..items.len()], None) });
        }
        Op::Subdivide { levels, keep, hold, .. } => organic::subdivide(solids[0], *levels, keep.as_ref(), *hold)?,
        Op::Reduce { triangles, .. } => organic::reduce(solids[0], *triangles)?,
        Op::Displace { by, size, relief, seed, detail, stretch, .. } => {
            let rough = organic::Rough { by: *by, size: *size, relief: *relief, seed: *seed, detail: *detail, stretch: *stretch };
            organic::displace(solids[0], &rough)?
        }
        _ => return Err(Fault::new("not_organic", "This operation belongs elsewhere. This is a fault in the modeler, not in the recipe.")),
    };
    Ok(Shape { solid, marks: inputs[0].marks.clone() })
}

/// Reject a result that later steps could not trust.
pub(super) fn trust(op: &Op, solid: &Solid) -> Result<()> {
    solid.validate()?;
    let name = serde_json::to_value(op).ok().and_then(|v| v["op"].as_str().map(str::to_owned)).unwrap_or_default();
    if solid.is_empty() {
        return Err(Fault::new("empty_shape", format!("Nothing is left after `{name}`.")).fix(match op {
            Op::Cut { .. } => "Make the tools smaller, or check that they are where you expect.",
            Op::Intersect { .. } => "Check that the shapes overlap.",
            Op::Slice { .. } => "Move the plane, or turn its normal around. The side it points to is kept.",
            _ => "Check the sizes.",
        }));
    }
    let holes = holes(solid);
    if holes > 0 {
        return Err(Fault::new("not_closed", format!("`{name}` left {holes} open edges. This is a fault in the modeler, not in the recipe."))
            .fix("Change a size or position slightly."));
    }
    Ok(())
}
/// Directed edges that no other triangle runs back along.
fn holes(solid: &Solid) -> usize {
    let key = |a: u32, b: u32| (u64::from(a.min(b)) << 32 | u64::from(a.max(b)), a < b);
    let mut all: Vec<(u64, bool)> =
        solid.triangles.iter().flat_map(|t| [key(t[0], t[1]), key(t[1], t[2]), key(t[2], t[0])]).collect();
    all.sort_unstable();
    all.chunk_by(|a, b| a.0 == b.0).map(|run| run.iter().map(|e| if e.1 { 1i64 } else { -1 }).sum::<i64>().unsigned_abs() as usize).sum()
}

fn some(items: &[Ref], name: &str) -> Result<()> {
    if items.is_empty() {
        return Err(Fault::new("no_shapes", format!("`{name}` was given no shapes.")).fix("Pass at least one shape."));
    }
    Ok(())
}
fn direction(v: [f64; 3], what: &str) -> Result<DVec3> {
    let v = DVec3::from_array(v);
    v.try_normalize().filter(|_| v.is_finite()).ok_or_else(|| {
        Fault::new("no_direction", format!("{what} {:?} has no direction.", v.to_array())).fix("[0, 1, 0]")
    })
}
fn named(name: &str) -> Result<()> {
    if name.trim().is_empty() {
        return Err(Fault::new("empty_name", "A name cannot be empty.").fix("\"handle\""));
    }
    Ok(())
}
/// An anchor on the shape being placed. An empty one means its middle.
fn whole(a: &Anchor) -> Anchor {
    let mut a = a.clone();
    if a.at.is_empty() && a.point.is_none() {
        a.at = "center".into();
    }
    a
}

/// The first shape to use a name keeps it.
pub(super) fn marks(shapes: &[&Shape], label: Option<&str>) -> BTreeMap<String, Frame> {
    let mut out = BTreeMap::new();
    for (name, frame) in shapes.iter().flat_map(|s| &s.marks) {
        let name = label.map_or_else(|| name.clone(), |l| format!("{l}.{name}"));
        out.entry(name).or_insert(*frame);
    }
    out
}

/// Scale and turn about `pivot`, then move.
fn motion(move_by: [f64; 3], rotate: [f64; 3], scale: [f64; 3], pivot: [f64; 3]) -> Result<DAffine3> {
    let [move_by, turn, size, pivot] = [move_by, rotate, scale, pivot].map(DVec3::from_array);
    if !(move_by.is_finite() && turn.is_finite() && pivot.is_finite()) {
        return Err(Fault::new("bad_transform", "A move, rotation or pivot is not a finite number."));
    }
    if !size.is_finite() || size.abs().min_element() < 1e-6 {
        return Err(Fault::new("flat_scale", format!("The scale {scale:?} would flatten the shape. Every number must differ from 0."))
            .fix("Use 1 along directions that keep their size."));
    }
    let m = place::euler(rotate) * glam::DMat3::from_diagonal(size);
    Ok(DAffine3::from_mat3_translation(m, move_by + pivot - m * pivot))
}

/// Copies joined into one shape. Marks on the original keep their names and
/// those on copies gain `.1`, `.2` and so on.
fn repeat(shape: &Shape, copies: Vec<DAffine3>) -> Result<Shape> {
    let total = shape.solid.triangles.len().saturating_mul(copies.len());
    if total > MAX_TRIANGLES {
        return Err(Fault::new(
            "too_many_triangles",
            format!("{} copies of {} triangles is over the limit of {MAX_TRIANGLES}.", copies.len(), shape.solid.triangles.len()),
        )
        .fix("Use fewer copies, or lower `segments` on the shape."));
    }
    let families = families(&shape.marks);
    let mut out = BTreeMap::new();
    let mut solids = Vec::with_capacity(copies.len());
    for (i, m) in copies.into_iter().enumerate() {
        let mut copy = shape.clone();
        if m != DAffine3::IDENTITY {
            place::transform(&mut copy, m);
        }
        for (name, frame) in copy.marks {
            let (stem, own, many) = &families[&name];
            out.insert(if i == 0 { name } else { format!("{stem}.{}", i * many + own) }, frame);
        }
        solids.push(copy.solid);
    }
    let solid = if apart(&solids) {
        let mut all = solids.remove(0);
        solids.iter().for_each(|s| all.append(s));
        all
    } else {
        csg::union(&solids.iter().collect::<Vec<_>>())?
    };
    Ok(Shape { solid, marks: out })
}
/// Marks that an earlier pattern copied are `pin`, `pin.1` and so on. Gives the
/// first name, the number and the count, so that copies of copies keep counting.
fn families(marks: &BTreeMap<String, Frame>) -> BTreeMap<String, (String, usize, usize)> {
    let count = |stem: &str| 1 + (1..).take_while(|k| marks.contains_key(&format!("{stem}.{k}"))).count();
    let one = |name: &String| {
        let split = name.rsplit_once('.').and_then(|(stem, k)| Some((stem, k.parse::<usize>().ok()?)));
        let copy = split.filter(|&(stem, k)| k > 0 && marks.contains_key(stem) && k < count(stem));
        let (stem, own) = copy.unwrap_or((name, 0));
        (name.clone(), (stem.to_owned(), own, count(stem)))
    };
    marks.keys().map(one).collect()
}
/// No two bounds touch, so there is nothing to join.
fn apart(solids: &[Solid]) -> bool {
    let mut all: Vec<Bounds> = solids.iter().filter_map(Solid::bounds).collect();
    all.sort_by(|a, b| a.min.x.total_cmp(&b.min.x));
    all.iter().enumerate().all(|(i, a)| {
        let near = all[i + 1..].iter().take_while(|b| b.min.x <= a.max.x + 1e-6);
        near.into_iter().all(|b| (b.min - a.max).cmpgt(DVec3::splat(1e-6)).any() || (a.min - b.max).cmpgt(DVec3::splat(1e-6)).any())
    })
}

fn bevel_edges(solid: &Solid, query: &EdgeQuery, width: f64, profile: (Option<u32>, Option<f64>), fit: Option<f64>) -> Result<(Solid, f64)> {
    let (segments, shape) = profile;
    // Asking for segments or for a shape means round. Neither means a chamfer.
    let segments = segments.unwrap_or(if shape.is_some_and(|s| s != 0.) { 6 } else { 1 });
    let shape = shape.unwrap_or(if segments > 1 { 1. } else { 0. });
    let chains = edges::select(solid, query)?;
    bevel::fitted(solid, &chains, bevel::Settings { width, segments, shape }, fit.unwrap_or(1.))
}

fn surfaces_named(solid: &Solid, query: Option<&str>, verb: &str) -> Result<Vec<u32>> {
    let Some(query) = query else { return Ok((0..solid.surfaces.len() as u32).collect()) };
    let found: Vec<u32> = (0..solid.surfaces.len()).filter(|&i| solid.surfaces[i].answers(query)).map(|i| i as u32).collect();
    if !found.is_empty() {
        return Ok(found);
    }
    let fault = Fault::new(
        "unknown_surface",
        format!("Cannot {verb} `{query}`, because no surface has that name. Surfaces: {}.", place::names_facing(solid)),
    );
    Err(fault.fix(place::towards(solid, query).or_else(|| place::suggest(solid, query, [])).map_or("Use a name from the list.".into(), |s| format!("`{s}`"))))
}
/// Replace the part of the name that was asked for: with `side` to `wall`,
/// `side.2` becomes `wall.2`. This keeps several matches apart.
fn renamed(own: &str, query: &str, name: &str) -> String {
    if let Some(tail) = own.strip_prefix(query).filter(|t| t.is_empty() || t.starts_with('.')) {
        return format!("{name}{tail}");
    }
    match own.strip_suffix(query).filter(|h| h.ends_with('.')) {
        Some(head) => format!("{head}{name}"),
        None => name.into(),
    }
}
