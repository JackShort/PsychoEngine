//! The bridge to `manifold-rust`, a port of Manifold (Emmett Lalish and
//! others, Apache-2.0). Solids go in with a face number on every triangle, and
//! the library hands the number back on every piece it cuts that triangle into.
use super::{clean::{clean, folds}, scan::{exact_is_quick, overlaps, overlaps_itself}, snap::Stage};
use crate::kernel::{
    fault::{Fault, Result},
    solid::{Bounds, Solid, Surface, SurfaceKind},
};
use glam::DVec3;
use manifold_rust::{
    csg_tree::CsgNode,
    manifold::Manifold,
    types::{BooleanEngine, Error, MeshGLP, OpType, WindingRule},
};
use std::collections::BTreeSet;

/// A triangle mesh with a face number on every triangle. Faces stay apart
/// through cleaning, and each belongs to one surface.
#[derive(Clone, Debug, Default)]
pub struct Raw {
    pub points: Vec<DVec3>,
    pub triangles: Vec<[u32; 3]>,
    pub face: Vec<u32>,
}

/// Surfaces of every solid taking part, and the surface of each face number.
#[derive(Default)]
pub struct Pool {
    pub surfaces: Vec<Surface>,
    pub faces: Vec<u32>,
}

/// A solid and what the library made of it. One that runs through itself takes
/// long to read.
pub struct Read {
    solid: Solid,
    item: Manifold,
}

/// The solids of one operation, ready for the library.
pub struct Bench {
    pub pool: Pool,
    pub stage: Stage,
    pub items: Vec<Manifold>,
}
impl Bench {
    /// `label` goes in front of the surfaces of every solid but the first.
    pub fn new(solids: &[&Solid], label: Option<&str>, role: impl Fn(usize) -> Role) -> Result<Self> {
        Self::labelled(solids, |i| label.filter(|_| i > 0), role)
    }
    pub fn labelled<'a>(solids: &[&Solid], label: impl Fn(usize) -> Option<&'a str>, role: impl Fn(usize) -> Role) -> Result<Self> {
        Self::again(solids, label, role, &None)
    }
    /// The same, for a first solid that may have been read before.
    pub fn again<'a>(
        solids: &[&Solid], label: impl Fn(usize) -> Option<&'a str>, role: impl Fn(usize) -> Role, first: &Option<Read>,
    ) -> Result<Self> {
        accept(solids, &role)?;
        let (mut pool, stage) = (Pool::default(), Stage::new(solids));
        let items = (stage.solids.iter().enumerate())
            .map(|(i, s)| {
                let face = faces(s, &mut pool, label(i));
                match first {
                    Some(r) if i == 0 && r.solid == *s => Ok(r.item.clone()),
                    _ => import(s, face, role(i)),
                }
            })
            .collect::<Result<_>>()?;
        Ok(Self { pool, stage, items })
    }
    /// Keep the first solid for another try. Its face numbers start at zero
    /// whatever comes with it.
    pub fn first(self) -> Option<Read> {
        let (solid, item) = (self.stage.solids.into_iter().next()?, self.items.into_iter().next()?);
        Some(Read { solid, item })
    }
    pub fn combine(&self, op: OpType) -> Result<Manifold> {
        combine(op, self.items.clone())
    }
    /// The finished solid for a combination made with `combine`.
    pub fn finish(&self, m: &Manifold, op: OpType) -> Solid {
        let mut out = self.quick(m);
        let folds = folds(&out);
        let small = self.items.len() <= 24 && self.items.iter().map(Manifold::num_tri).sum::<usize>() <= 4000;
        if folds > 0 && small && exact_is_quick(&self.items.iter().map(Manifold::as_impl).collect::<Vec<_>>()) {
            // The library's other way works in exact fractions. It is far slower, and
            // a limit by size rather than time keeps results repeatable.
            let again = Manifold::batch_boolean_with_engine(&self.items, op, BooleanEngine::Robust);
            if check(&again).is_ok() {
                let other = clean(&export(&again), &self.pool);
                if self::folds(&other) < folds {
                    out = other;
                }
            }
        }
        self.stage.back(&mut out.points);
        out
    }
    /// The same without a second try, for many flush pieces, which take the
    /// exact engine minutes.
    pub fn finish_quick(&self, m: &Manifold) -> Solid {
        let mut out = self.quick(m);
        self.stage.back(&mut out.points);
        out
    }
    fn quick(&self, m: &Manifold) -> Solid {
        clean(&export(m), &self.pool)
    }
}

/// How messages refer to one input.
#[derive(Clone, Copy)]
pub enum Role {
    Item(usize),
    Body,
    Tool(usize, usize),
}
impl Role {
    pub fn name(self, solid: &Solid) -> String {
        let own = surfaces(solid);
        match self {
            Self::Item(i) => format!("Item {} ({own})", i + 1),
            Self::Body => format!("The solid ({own})"),
            Self::Tool(_, 1) => format!("The tool ({own})"),
            Self::Tool(i, n) => format!("Tool {} of {n} ({own})", i + 1),
        }
    }
}
/// `` `top`, `side` and 3 more ``.
pub fn surfaces(solid: &Solid) -> String {
    names(solid.surfaces.iter().map(|s| s.name.as_str()))
}
pub fn names<'a>(all: impl IntoIterator<Item = &'a str>) -> String {
    let mut seen = BTreeSet::new();
    let list: Vec<String> = all.into_iter().filter(|n| seen.insert(*n)).map(|n| format!("`{n}`")).collect();
    match list.len() {
        0 => "no surfaces".into(),
        1..=6 => list.join(", "),
        n => format!("{} and {} more", list[..5].join(", "), n - 5),
    }
}

/// Refuse input that no operation can use.
pub fn accept(solids: &[&Solid], role: impl Fn(usize) -> Role) -> Result<()> {
    for (i, s) in solids.iter().enumerate() {
        s.validate()?;
        if s.is_empty() {
            return Err(Fault::new("empty_input", format!("{} has no triangles.", role(i).name(s)))
                .fix("remove it, or check the operation that made it"));
        }
    }
    Ok(())
}
/// Does a closed mesh pass through itself?
pub fn crosses(solid: &Solid) -> Result<bool> {
    Ok(!crossings(solid, 1)?.is_empty())
}
/// Pairs of triangles of a closed mesh that pass through each other, and
/// where. Stops after `most`.
pub fn crossings(solid: &Solid, most: usize) -> Result<Vec<([usize; 2], DVec3)>> {
    let m = Manifold::from_mesh_glp(&MeshGLP::<f64, u32> {
        num_prop: 3,
        vert_properties: solid.points.iter().flat_map(|p| p.to_array()).collect(),
        tri_verts: solid.triangles.iter().flatten().copied().collect(),
        face_id: (0..solid.triangles.len() as u32).collect(),
        ..Default::default()
    });
    check(&m)?;
    let own = |t: usize| m.as_impl().mesh_relation.tri_ref[t].face_id as usize;
    Ok(overlaps(m.as_impl(), most).into_iter().map(|(pair, at)| (pair.map(own), at)).collect())
}

/// The face number of every triangle.
fn faces(solid: &Solid, pool: &mut Pool, label: Option<&str>) -> Vec<u32> {
    let base = pool.surfaces.len() as u32;
    pool.surfaces.extend(solid.surfaces.iter().map(|s| Surface {
        name: label.map_or_else(|| s.name.clone(), |l| format!("{l}.{}", s.name)),
        ..s.clone()
    }));
    // A flat or curved surface is one face number, so pieces of it can rejoin.
    // Free triangles keep their own, because their density is deliberate.
    let first = pool.faces.len() as u32;
    pool.faces.extend(solid.surfaces.iter().enumerate().map(|(i, _)| base + i as u32));
    let mut face = Vec::with_capacity(solid.triangles.len());
    for &o in &solid.owner {
        face.push(if solid.surfaces[o as usize].kind == SurfaceKind::Free {
            pool.faces.push(base + o);
            pool.faces.len() as u32 - 1
        } else {
            first + o
        });
    }
    face
}
/// Bring a solid into the library. Inside-out solids are turned over, and ones
/// that overlap themselves are resolved, so later steps see one clean body.
fn import(solid: &Solid, face: Vec<u32>, role: Role) -> Result<Manifold> {
    let turned = solid.volume() < 0.;
    let mesh = MeshGLP::<f64, u32> {
        num_prop: 3,
        vert_properties: solid.points.iter().flat_map(|p| p.to_array()).collect(),
        tri_verts: solid.triangles.iter().flat_map(|&[a, b, c]| if turned { [a, c, b] } else { [a, b, c] }).collect(),
        face_id: face,
        ..Default::default()
    };
    let mut out = Manifold::from_mesh_glp(&mesh);
    // Reading also tidies, and a triangle without area can mislead that into
    // moving a whole wall. The other reader takes the triangles as they are.
    let volume = solid.volume().abs();
    let changed = |m: &Manifold| (m.volume() - volume).abs() > super::SKIN * m.surface_area().max(solid.area());
    if out.status() == Error::NotManifold || out.status() == Error::NoError && changed(&out) {
        let other = Manifold::from_mesh_glp_robust(&mesh);
        if out.status() == Error::NotManifold || other.status() == Error::NoError && !changed(&other) {
            out = other;
        }
        // Both can trip over a sheet without thickness. The exact engine takes
        // that apart, and then the volume tells whether it is the same shape.
        if out.status() == Error::NoError && changed(&out) && exact_is_quick(&[out.as_impl()]) {
            let exact = out.rebuild_solid(WindingRule::Positive);
            if exact.status() == Error::NoError && !changed(&exact) {
                out = exact;
            }
        }
        if out.status() == Error::NoError && changed(&out) {
            return Err(Fault::new(
                "csg_failed",
                format!("{} has faces folded onto each other, and reading it would change its shape.", role.name(solid)),
            )
            .fix("move one of the tools that made it by a millimetre"));
        }
    }
    if matches!(out.status(), Error::NotClosed | Error::NotManifold) {
        return Err(open(solid, role));
    }
    check(&out)?;
    if inverted(solid, turned) {
        out = out.repair_orientation();
    }
    if out.as_impl().is_soup || overlaps_itself(out.as_impl()) {
        if !exact_is_quick(&[out.as_impl()]) {
            return Err(tangled(solid, role));
        }
        out = out.rebuild_solid(WindingRule::Positive);
        check(&out)?;
    }
    Ok(out)
}

fn tangled(solid: &Solid, role: Role) -> Box<Fault> {
    Fault::new(
        "shape_tangled",
        format!("{} runs through itself in too many places to be taken apart for this step.", role.name(solid)),
    )
    .fix("make the detail that runs into itself coarser or shallower, or combine shapes before it is added")
}

/// Some shell faces inward without being a cavity in the others.
fn inverted(solid: &Solid, turned: bool) -> bool {
    let shells = solid.shells();
    let sign = if turned { -1. } else { 1. };
    let volume = |shell: &[u32]| {
        shell.iter().map(|&t| solid.corners(t as usize)).map(|[a, b, c]| a.dot(b.cross(c))).sum::<f64>() * sign
    };
    // How often the other shells wrap around a point, by solid angles. Those
    // whose box does not hold the point do not.
    let boxes: Vec<Bounds> = shells
        .iter()
        .map(|s| {
            let points = s.iter().flat_map(|&t| solid.corners(t as usize));
            points.fold(Bounds { min: DVec3::INFINITY, max: DVec3::NEG_INFINITY }, |b, p| Bounds { min: b.min.min(p), max: b.max.max(p) })
        })
        .collect();
    let around = |p: DVec3, without: usize| {
        let holds = |i: usize| i != without && boxes[i].min.cmple(p).all() && boxes[i].max.cmpge(p).all();
        let others = shells.iter().enumerate().filter(|(i, _)| holds(*i)).flat_map(|(_, s)| s);
        let angle = |&t: &u32| {
            let [a, b, c] = solid.corners(t as usize).map(|q| q - p);
            let (x, y, z) = (a.length(), b.length(), c.length());
            2. * libm::atan2(a.dot(b.cross(c)), x * y * z + a.dot(b) * z + b.dot(c) * x + c.dot(a) * y)
        };
        others.map(angle).sum::<f64>() * sign / (4. * std::f64::consts::PI)
    };
    shells.len() > 1
        && shells.iter().enumerate().any(|(i, shell)| {
            let size = |t: u32| solid.cross(t as usize).length_squared();
            let Some(&large) = shell.iter().max_by(|&&a, &&b| size(a).total_cmp(&size(b)).then(b.cmp(&a))) else { return false };
            let [a, b, c] = solid.corners(large as usize);
            volume(shell) < 0. && around((a + b + c) / 3., i) < 0.75
        })
}

fn open(solid: &Solid, role: Role) -> Box<Fault> {
    let directed = solid.directed();
    let torn: Vec<_> = directed.iter().filter(|&(&(a, b), _)| !directed.contains_key(&(b, a))).collect();
    let at: BTreeSet<&str> =
        torn.iter().map(|&(_, &t)| solid.surfaces[solid.owner[t as usize] as usize].name.as_str()).collect();
    Fault::new(
        "open_input",
        format!(
            "{} is not closed: {} edges have a face on one side only, around {}.",
            role.name(solid),
            torn.len(),
            names(at)
        ),
    )
    .fix("close it before combining, for example by adding the missing faces to the mesh")
}

pub fn check(m: &Manifold) -> Result<()> {
    match m.status() {
        Error::NoError => Ok(()),
        e => Err(Fault::new("csg_failed", format!("The solids could not be combined: {e:?}."))
            .fix("simplify the shapes, or move faces that nearly touch apart by 1 mm")),
    }
}

/// The library pairs the operands in an order fixed by their sizes, never by
/// the thread that finishes first.
fn combine(op: OpType, items: Vec<Manifold>) -> Result<Manifold> {
    let nodes = items.into_iter().map(|m| CsgNode::leaf(m.into_impl())).collect();
    let out = Manifold::from_impl(CsgNode::op_n(op, nodes).evaluate());
    check(&out)?;
    Ok(out)
}

/// Points and triangles in an order that depends only on their positions.
pub fn export(m: &Manifold) -> Raw {
    let imp = m.as_impl();
    let refs = &imp.mesh_relation.tri_ref;
    let mut raw = Raw { points: imp.vert_pos.iter().map(|p| DVec3::new(p.x, p.y, p.z)).collect(), ..Raw::default() };
    for (t, h) in imp.halfedge.chunks(3).enumerate() {
        if h.iter().all(|h| h.paired_halfedge >= 0) {
            raw.triangles.push([0, 1, 2].map(|k| h[k].start_vert as u32));
            raw.face.push(refs[t].face_id as u32);
        }
    }
    raw.sort();
    raw
}
impl Raw {
    fn sort(&mut self) {
        // Minus zero would sort and hash apart from zero.
        for p in &mut self.points {
            *p += DVec3::ZERO;
        }
        let mut order: Vec<u32> = (0..self.points.len() as u32).collect();
        let key = |i: u32| self.points[i as usize];
        order.sort_by(|&a, &b| {
            let (p, q) = (key(a), key(b));
            p.x.total_cmp(&q.x).then(p.y.total_cmp(&q.y)).then(p.z.total_cmp(&q.z)).then(a.cmp(&b))
        });
        let mut place = vec![0; order.len()];
        for (new, &old) in order.iter().enumerate() {
            place[old as usize] = new as u32;
        }
        self.points = order.iter().map(|&i| self.points[i as usize]).collect();
        let mut list: Vec<([u32; 3], u32)> = self
            .triangles
            .iter()
            .zip(&self.face)
            .map(|(t, &f)| {
                let [a, b, c] = t.map(|i| place[i as usize]);
                let m = a.min(b).min(c);
                (if m == a { [a, b, c] } else if m == b { [b, c, a] } else { [c, a, b] }, f)
            })
            .collect();
        list.sort_unstable();
        (self.triangles, self.face) = list.into_iter().unzip();
    }
}
