//! Follow contacts from the ground up. What cannot be reached floats. Loose
//! pieces inside one part are followed too, because a union of shapes that
//! miss each other still makes one part.
use super::{Contact, Space, space};
use crate::kernel::check::{
    body::{Body, Node},
    scene::{Scene, apart},
    tri,
};
use crate::kernel::solid::Bounds;
use glam::{DAffine3, DVec3};
use rayon::prelude::*;

/// Islands measured in full. A model with more has one mistake in common.
const MOST: usize = 48;

/// Pieces that touch each other and nothing that leads to the ground.
#[derive(Clone, Debug)]
pub struct Island {
    /// Parts that float whole, largest first.
    pub parts: Vec<usize>,
    /// Parts of which only some pieces float, with how many.
    pub pieces: Vec<(usize, usize)>,
    pub at: DVec3,
    pub size: DVec3,
    /// Share of its part's volume, for a single loose piece.
    pub share: f64,
    pub nearest: Option<(usize, Space)>,
}

#[derive(Clone)]
struct Union(Vec<usize>);
impl Union {
    fn find(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }
    fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a.max(b)] = a.min(b);
    }
}

/// One connected shell of one part.
struct Piece {
    part: usize,
    /// Negative for the wall of a closed hollow.
    volume: f64,
    bounds: Bounds,
}

pub fn find(scene: &Scene, pairs: &[Contact]) -> Vec<Island> {
    let mut first = vec![0; scene.items.len()];
    let mut pieces: Vec<Piece> = vec![];
    for (i, first) in first.iter_mut().enumerate() {
        *first = pieces.len();
        if !scene.items[i].again {
            pieces.extend(shells(scene, i));
        }
    }
    let mut union = Union((0..pieces.len()).collect());
    for i in scene.solid().filter(|&i| scene.items[i].body.shells > 1) {
        hollows(&pieces, first[i]..first[i] + scene.items[i].body.shells, &mut union);
        join(scene, i, i, scene.touch, &first, &mut union);
    }
    // Fixed neighbours first. What they leave apart is judged on its own.
    let (fixed, moving): (Vec<&Contact>, Vec<&Contact>) = pairs.iter().partition(|c| scene.rigid(c.parts[0], c.parts[1]));
    let mut own = None;
    for (k, c) in fixed.iter().chain(&moving).enumerate() {
        if k == fixed.len() {
            own = Some(union.clone());
        }
        let [a, b] = c.parts;
        let reach = reach(scene, a, b);
        if scene.items[a].body.shells == 1 && scene.items[b].body.shells == 1 {
            if c.overlap.is_some() || c.gap.is_some_and(|g| g.distance <= reach) {
                union.join(first[a], first[b]);
            }
        } else {
            join(scene, a, b, reach, &first, &mut union);
        }
    }
    let own = own.unwrap_or_else(|| union.clone());
    for a in scene.solid() {
        for b in scene.solid().filter(|&b| b > a && scene.intended(a, b)) {
            for k in 0..scene.items[a].body.shells {
                union.join(first[a] + k, first[b]);
            }
            for k in 0..scene.items[b].body.shells {
                union.join(first[a], first[b] + k);
            }
        }
    }
    let roots: Vec<usize> = (0..pieces.len()).map(|i| union.find(i)).collect();
    let held = held(scene, &pieces, &roots);
    let mut loose: Vec<usize> = roots.iter().copied().filter(|r| !held.contains(r)).collect();
    loose.sort_unstable();
    loose.dedup();
    loose.truncate(MOST);
    let mut out: Vec<Island> =
        loose.par_iter().map(|&root| describe(scene, &pieces, &roots, root, None)).collect();
    let mut stray = stray(scene, &pieces, &first, own);
    stray.retain(|(_, group)| !group.iter().any(|&k| loose.contains(&roots[k])));
    stray.truncate(MOST);
    out.par_extend(stray.into_par_iter().map(|(part, group)| {
        let mut roots = vec![usize::MAX; pieces.len()];
        group.iter().for_each(|&k| roots[k] = 0);
        describe(scene, &pieces, &roots, 0, Some(part))
    }));
    out
}
/// How far apart two parts may be and still hold each other.
fn reach(scene: &Scene, a: usize, b: usize) -> f64 {
    if scene.rigid(a, b) {
        scene.touch
    } else {
        // A moving part needs room, so a gap here is what holds it.
        (scene.items[a].diagonal.min(scene.items[b].diagonal) * 0.02).clamp(2e-3, super::CLEARANCE)
    }
}

/// Pieces of one part that are apart from the rest of it, though something
/// else touches them. A fixed neighbour or the ground can hold a piece. Across
/// a joint only a piece on the axis stays held, as two wheels on one axle do. A
/// hasp that rests on the box hovers once its lid opens. A `touches` that
/// another piece already fulfils excuses nothing.
fn stray(scene: &Scene, pieces: &[Piece], first: &[usize], mut own: Union) -> Vec<(usize, Vec<usize>)> {
    let ground = scene.bounds.map_or(0., |b| b.min.y) + scene.touch.max(5e-4);
    let mut out = vec![];
    for i in scene.solid().filter(|&i| scene.items[i].body.shells > 1) {
        let mine = first[i]..first[i] + scene.items[i].body.shells;
        let mut groups: std::collections::BTreeMap<usize, Vec<usize>> = Default::default();
        for k in mine {
            groups.entry(own.find(k)).or_default().push(k);
        }
        if groups.len() < 2 {
            continue;
        }
        let volume = |g: &[usize]| g.iter().map(|&k| pieces[k].volume.abs()).sum::<f64>();
        let whole: f64 = groups.values().map(|g| volume(g)).sum();
        let largest = groups.iter().fold((0., 0), |a, (&r, g)| if volume(g) > a.0 { (volume(g), r) } else { a }).1;
        let mut above = vec![];
        let mut at = scene.part(i).parent;
        while let Some(p) = at {
            above.push(p);
            at = scene.part(p).parent;
        }
        let mut held: Vec<usize> = vec![largest];
        let pivot = |g: &[usize]| {
            let joint = scene.part(i).joint.as_ref().filter(|j| j.kind != crate::kernel::doc::JointKind::Slider);
            let bounds = g.iter().map(|&k| pieces[k].bounds).reduce(Bounds::union);
            joint.zip(bounds).is_some_and(|(j, b)| {
                // The axis as a line through a box, by slabs.
                let way = scene.world[i].transform_vector3(j.axis).recip();
                let at = scene.world[i].translation;
                let (p, q) = ((b.min - at) * way, (b.max - at) * way);
                let enter = (0..3).map(|k| p[k].min(q[k])).fold(f64::NEG_INFINITY, f64::max);
                enter <= (0..3).map(|k| p[k].max(q[k])).fold(f64::INFINITY, f64::min)
            })
        };
        for j in scene.solid().filter(|&j| j != i) {
            let declared = scene.part(i).touches.iter().any(|t| t == scene.name(j));
            if !declared && (scene.rigid(i, j) || !above.contains(&j)) {
                continue;
            }
            let mut with = own.clone();
            join(scene, i, j, reach(scene, i, j), first, &mut with);
            let other: Vec<usize> = (0..scene.items[j].body.shells).map(|k| with.find(first[j] + k)).collect();
            let may = |r: &usize| scene.rigid(i, j) || pivot(&groups[r]);
            let touching: Vec<usize> = groups.keys().copied().filter(|&r| other.contains(&with.find(r))).collect();
            if touching.is_empty() && declared {
                held.extend(groups.keys().copied().filter(may));
            } else if above.contains(&j) {
                held.extend(touching.into_iter().filter(may));
            }
        }
        for (root, group) in groups {
            let stands = above.is_empty()
                && volume(&group) > whole * 0.02
                && group.iter().any(|&k| pieces[k].bounds.min.y <= ground);
            if !held.contains(&root) && !stands {
                out.push((i, group));
            }
        }
    }
    out
}

fn shells(scene: &Scene, i: usize) -> Vec<Piece> {
    let body = &scene.items[i].body;
    let mut out: Vec<(f64, Option<Bounds>)> = vec![(0., None); body.shells];
    for t in 0..body.triangles.len() as u32 {
        let c = body.corners(t).map(|p| scene.world[i].transform_point3(p));
        let slot = &mut out[body.shell[t as usize] as usize];
        slot.0 += c[0].dot(c[1].cross(c[2])) / 6.;
        slot.1 = Bounds::of(c).into_iter().chain(slot.1).reduce(Bounds::union);
    }
    let zero = Bounds { min: DVec3::ZERO, max: DVec3::ZERO };
    out.into_iter().map(|(volume, b)| Piece { part: i, volume, bounds: b.unwrap_or(zero) }).collect()
}
/// The wall of a closed hollow belongs to the piece around it.
fn hollows(pieces: &[Piece], range: std::ops::Range<usize>, union: &mut Union) {
    for i in range.clone().filter(|&i| pieces[i].volume < 0.) {
        let b = pieces[i].bounds;
        let around = range
            .clone()
            .filter(|&j| {
                let o = pieces[j].bounds;
                pieces[j].volume > 0. && o.min.cmple(b.min).all() && o.max.cmpge(b.max).all()
            })
            .min_by(|&x, &y| pieces[x].volume.total_cmp(&pieces[y].volume));
        if let Some(j) = around {
            union.join(i, j);
        }
    }
}
/// Join the pieces of two parts, or of one, that come within `reach`.
fn join(scene: &Scene, a: usize, b: usize, reach: f64, first: &[usize], union: &mut Union) {
    let pieces = |i: usize| first[i]..first[i] + scene.items[i].body.shells;
    let ids: Vec<usize> = if a == b { pieces(a).collect() } else { pieces(a).chain(pieces(b)).collect() };
    // Which of these pieces are joined already, by the first of each group.
    let roots: Vec<usize> = ids.iter().map(|&i| union.find(i)).collect();
    let state: Vec<usize> = roots.iter().map(|r| roots.iter().position(|q| q == r).unwrap_or(0)).collect();
    let mut rest = reach.to_le_bytes().to_vec();
    state.iter().for_each(|&i| rest.extend((i as u64).to_le_bytes()));
    let links = scene.kept("modeler check join", &[a, b], &rest, || links(scene, a, b, reach, Union(state.clone())));
    for [i, j] in links {
        union.join(ids[i], ids[j]);
    }
}
/// The pieces that `join` finds together, numbered through both parts.
fn links(scene: &Scene, a: usize, b: usize, reach: f64, union: Union) -> Vec<[usize; 2]> {
    let mut out: Vec<[usize; 2]> = vec![];
    let after = if a == b { 0 } else { scene.items[a].body.shells };
    let mut first = std::collections::BTreeMap::from([(b, after)]);
    first.insert(a, 0);
    let (p, q) = (&*scene.items[a].body, &*scene.items[b].body);
    let place = Scene::place(&scene.world, a, b);
    let back = place.inverse();
    let most = |b: &Body| b.sag.iter().fold(0f64, |x, y| x.max(*y));
    let wide = reach + most(p) + most(q);
    let union = std::cell::RefCell::new(union);
    let done = |s: u32, t: u32| {
        let mut u = union.borrow_mut();
        u.find(first[&a] + s as usize) == u.find(first[&b] + t as usize)
    };
    let enter = |m: &Node, n: &Node| m.shell == u32::MAX || n.shell == u32::MAX || !done(m.shell, n.shell);
    p.pairs(q, &place, wide, enter, |s, t| {
        let (x, y) = (p.shell[s as usize], q.shell[t as usize]);
        if done(x, y) {
            return true;
        }
        let far = q.corners(t).map(|c| place.transform_point3(c));
        let n = place.matrix3 * q.normals[t as usize];
        let (near, m) = (p.corners(s), p.normals[s as usize]);
        // Most neighbours are too far apart, and that is quick to see.
        if tri::apart(near, far, m, n) > wide {
            return true;
        }
        let (d, from, to) = tri::between(near, far, m, n);
        let bulge = || {
            let way = to - from;
            p.bulge(s, from, way) + q.bulge(t, back.transform_point3(to), back.transform_vector3(-way))
        };
        if d <= reach || (d <= wide && d - bulge() <= reach) {
            let link = [first[&a] + x as usize, first[&b] + y as usize];
            union.borrow_mut().join(link[0], link[1]);
            out.push(link);
        }
        true
    });
    if a == b {
        return out;
    }
    // A piece swallowed whole touches nothing, yet it is held.
    for (x, y, i, j, place) in [(p, q, a, b, back), (q, p, b, a, place)] {
        let Some(box_) = y.bounds() else { continue };
        for (shell, &head) in x.heads.iter().enumerate() {
            let at = place.transform_point3(x.points[head as usize]);
            if y.closed
                && at.cmpge(box_.min).all()
                && at.cmple(box_.max).all()
                && let Some(near) = y.nearest(at, f64::INFINITY)
                && near.signed < 0.
            {
                out.push([first[&i] + shell, first[&j] + y.shell[near.triangle as usize] as usize]);
            }
        }
    }
    out
}

/// Groups that need no support: those on the ground with a part of their own,
/// or the largest one when every group on the ground hangs from another part.
fn held(scene: &Scene, pieces: &[Piece], roots: &[usize]) -> Vec<usize> {
    let ground = scene.bounds.map_or(0., |b| b.min.y) + scene.touch.max(5e-4);
    let free = |p: &Piece| scene.part(p.part).parent.is_none();
    let mut out: Vec<usize> = vec![];
    for (p, &root) in pieces.iter().zip(roots) {
        let own = pieces.iter().zip(roots).any(|(q, &r)| r == root && free(q));
        if p.bounds.min.y <= ground && own && !out.contains(&root) {
            // A crumb of a larger part is not a support.
            let share = p.volume.abs() / scene.part(p.part).solid.volume().abs().max(1e-300);
            if share > 0.02 {
                out.push(root);
            }
        }
    }
    if out.is_empty() {
        let mut sums: std::collections::BTreeMap<usize, f64> = Default::default();
        for (p, &root) in pieces.iter().zip(roots) {
            *sums.entry(root).or_default() += if free(p) { p.volume.abs() } else { 0. };
        }
        let best = sums.into_iter().rev().max_by(|a, b| a.1.total_cmp(&b.1));
        out.extend(best.map(|b| b.0));
    }
    out
}

/// `within` looks for the nearest surface in that part alone.
fn describe(scene: &Scene, pieces: &[Piece], roots: &[usize], root: usize, within: Option<usize>) -> Island {
    let mine = |i: usize| roots[i] == root;
    let mut parts: Vec<usize> = vec![];
    let mut some: Vec<(usize, usize)> = vec![];
    let mut box_: Option<Bounds> = None;
    let mut share = 0.;
    for (_, p) in pieces.iter().enumerate().filter(|(i, _)| mine(*i)) {
        box_ = box_.into_iter().chain([p.bounds]).reduce(Bounds::union);
        if parts.contains(&p.part) || some.iter().any(|s| s.0 == p.part) {
            continue;
        }
        let of = |all: bool| {
            pieces.iter().enumerate().filter(|(j, q)| q.part == p.part && (all || mine(*j))).count()
        };
        share = p.volume.abs() / scene.part(p.part).solid.volume().abs().max(1e-300);
        if of(false) == of(true) { parts.push(p.part) } else { some.push((p.part, of(false))) }
    }
    parts.sort_by(|&a, &b| scene.items[b].diagonal.total_cmp(&scene.items[a].diagonal).then(a.cmp(&b)));
    let mut first = 0;
    let firsts: Vec<usize> = scene
        .items
        .iter()
        .map(|i| {
            first += i.body.shells;
            first - i.body.shells
        })
        .collect();
    // Whole bodies where possible, otherwise the pieces on one side.
    let side = |part: usize, inside: bool| -> Option<Body> {
        let body = &scene.items[part].body;
        let keep = |shell: u32| mine(firsts[part] + shell as usize) == inside;
        if (0..body.shells as u32).all(keep) {
            return Some((**body).clone());
        }
        let mut s = (*scene.part(part).solid).clone();
        s.retain(|t, _| keep(body.shell[t]));
        (!s.is_empty()).then(|| Body::new(&s))
    };
    let inside: Vec<(usize, Body)> = parts
        .iter()
        .copied()
        .chain(some.iter().map(|s| s.0))
        .filter_map(|p| side(p, true).map(|b| (p, b)))
        .collect();
    let mut nearest: Option<(usize, Space)> = None;
    let mut others: Vec<(f64, usize)> = scene
        .solid()
        .filter(|p| !parts.contains(p) && within.is_none_or(|w| w == *p))
        .filter_map(|p| Some((apart(scene.items[p].bounds?, box_?), p)))
        .collect();
    others.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    for (bound, o) in others {
        let limit = nearest.map_or(f64::INFINITY, |n| n.1.distance);
        if bound > limit {
            break;
        }
        let Some(other) = side(o, false) else { continue };
        for (p, body) in &inside {
            let place: DAffine3 = Scene::place(&scene.world, *p, o);
            let limit = nearest.map_or(f64::INFINITY, |n| n.1.distance);
            if let Some((distance, g)) = space(body, &other, &place, limit * (1. + 1e-9))
                && distance < limit
            {
                let to = |x| scene.world[*p].transform_point3(x);
                nearest = Some((o, Space { distance, from: to(g.from), to: to(g.to), facing: false }));
            }
        }
    }
    let (at, size) = box_.map_or_else(Default::default, |b| (b.center(), b.size()));
    Island { parts, pieces: some, at, size, share, nearest }
}
