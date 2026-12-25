//! Coarse levels of trees and shrubs, for `keepFoliage`. The ordinary pass
//! spends one ratio on everything and drops the smallest islands first, which
//! are the top of a crown and the twigs its leaves hang from.
//! Here a leaf card stays whole or goes. One card stands in for each group of
//! neighbours and grows from the point where it meets its twig, until the
//! crown hides as much of the sky as before.
use super::{RawPiece, SimplifyPolicy, reduce_with, simplify_piece_with};
use anyhow::{Result, ensure};
use art::{Vec2, Vec3};
use serde_json::{Value, json};
use std::collections::HashMap;

/// A card may at most double its length. Beyond that single needles show.
const GROWTH: f32 = 2.;
/// Triangles for the shortest twig: one length of tube with four sides. With
/// fewer, the ends close up and a bend turns into a blade.
const TWIG: usize = 8;
/// Limits on how far a bent card may be flattened, as shares of its size.
const FLATTEN: [f32; 5] = [0.02, 0.05, 0.1, 0.15, 0.25];
/// A cutout with fewer separate cards is a fence, a decal or a single plant.
const CARDS: usize = 16;
const SIDE: usize = 128;

/// One material batch with its two levels and the target of the coarse one.
pub(super) struct Level<'a> {
    pub fine: &'a RawPiece,
    pub coarse: &'a mut RawPiece,
    pub budget: usize,
}

/// Where a cutout's texture is opaque.
pub(super) struct Opacity {
    edge: usize,
    solid: Vec<bool>,
}
impl Opacity {
    /// `texture` is the material's packed stream, if it has one.
    pub(super) fn read(texture: Option<&[u8]>, cutoff: f32) -> Result<Self> {
        let Some(bytes) = texture else {
            return Ok(Self { edge: 1, solid: vec![true] });
        };
        let tiles = art::material::parse(bytes).map_err(anyhow::Error::msg)?;
        let tile = tiles.iter().filter(|t| t.edge <= 512).max_by_key(|t| t.edge);
        let tile = tile.unwrap_or(&tiles[0]).decode().map_err(anyhow::Error::msg)?;
        let solid = tile.color.chunks_exact(4).map(|p| f32::from(p[3]) >= cutoff * 255.).collect();
        Ok(Self { edge: tile.edge as usize, solid })
    }
    fn at(&self, uv: Vec2) -> bool {
        let texel = |x: f32| ((x - x.floor()) * self.edge as f32) as usize % self.edge;
        self.solid[texel(uv.y) * self.edge + texel(uv.x)]
    }
    /// The opaque share of a triangle.
    fn share(&self, uv: [Vec2; 3]) -> f32 {
        const N: usize = 8;
        let mut hits = 0;
        for i in 0..N {
            for j in 0..N {
                let (mut a, mut b) = ((i as f32 + 0.5) / N as f32, (j as f32 + 0.5) / N as f32);
                if a + b > 1. {
                    (a, b) = (1. - a, 1. - b);
                }
                hits += self.at(uv[0] + (uv[1] - uv[0]) * a + (uv[2] - uv[0]) * b) as usize;
            }
        }
        hits as f32 / (N * N) as f32
    }
}

fn pos(p: &RawPiece, i: u32) -> Vec3 {
    Vec3::from_array(p.vertices[i as usize].pos)
}
fn corners(p: &RawPiece, f: &[u32]) -> [Vec3; 3] {
    [pos(p, f[0]), pos(p, f[1]), pos(p, f[2])]
}
fn area([a, b, c]: [Vec3; 3]) -> f32 {
    (b - a).cross(c - a).length() * 0.5
}

/// Triangles joined through shared corners, in order of their first one.
/// Leaf cards also part where the texture does.
fn islands(p: &RawPiece, charts: bool) -> Vec<Vec<usize>> {
    fn root(v: &mut [usize], mut i: usize) -> usize {
        while v[i] != i {
            v[i] = v[v[i]];
            i = v[i];
        }
        i
    }
    let mut parents = (0..p.indices.len() / 3).collect::<Vec<_>>();
    let mut seen = HashMap::with_capacity(p.vertices.len());
    for (k, &i) in p.indices.iter().enumerate() {
        let v = &p.vertices[i as usize];
        // Adding zero joins the two signs of zero.
        let uv = if charts { v.uv.map(|x| (x + 0.).to_bits()) } else { [0; 2] };
        let other = *seen.entry((v.pos.map(|x| (x + 0.).to_bits()), uv)).or_insert(k / 3);
        let (a, b) = (root(&mut parents, other), root(&mut parents, k / 3));
        parents[a.max(b)] = a.min(b);
    }
    let mut slots = vec![usize::MAX; parents.len()];
    let mut out: Vec<Vec<usize>> = vec![];
    for i in 0..parents.len() {
        let r = root(&mut parents, i);
        if slots[r] == usize::MAX {
            slots[r] = out.len();
            out.push(vec![]);
        }
        out[slots[r]].push(i);
    }
    out
}

/// Many small separate cutouts. A solid or see-through surface never counts.
fn leafy(p: &RawPiece) -> bool {
    if p.material.cutoff <= 0. || p.material.blend || p.tress.is_some() {
        return false;
    }
    let cards = islands(p, true);
    let small: usize = cards.iter().map(Vec::len).filter(|&n| n <= 64).sum();
    cards.len() >= CARDS && small * 10 >= p.indices.len() / 3 * 9
}

fn part(p: &RawPiece, faces: &[usize]) -> RawPiece {
    let mut map = HashMap::new();
    let mut out = RawPiece {
        vertices: vec![],
        targets: vec![],
        indices: vec![],
        node: p.node,
        skin: p.skin,
        material: p.material.clone(),
        material_name: p.material_name.clone(),
        tress: p.tress,
    };
    for &i in &p.indices_of(faces) {
        let next = out.vertices.len() as u32;
        let id = *map.entry(i).or_insert(next);
        if id == next {
            out.vertices.push(p.vertices[i as usize]);
        }
        out.indices.push(id);
    }
    out
}
impl RawPiece {
    fn indices_of(&self, faces: &[usize]) -> Vec<u32> {
        faces.iter().flat_map(|&i| &self.indices[i * 3..][..3]).copied().collect()
    }
}

/// Nearest point on a set of triangles. A tree of boxes, split at the median.
#[derive(Default)]
struct Surface {
    faces: Vec<([Vec3; 3], usize)>,
    boxes: Vec<(Vec3, Vec3)>,
}
const LEAF: usize = 4;
impl Surface {
    fn new(mut faces: Vec<([Vec3; 3], usize)>) -> Self {
        let mut boxes = vec![(Vec3::ZERO, Vec3::ZERO); (4 * faces.len()).max(1)];
        fn build(node: usize, faces: &mut [([Vec3; 3], usize)], boxes: &mut Vec<(Vec3, Vec3)>) {
            let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
            for p in faces.iter().flat_map(|f| f.0) {
                (lo, hi) = (lo.min(p), hi.max(p));
            }
            if node >= boxes.len() {
                boxes.resize(node + 1, (Vec3::ZERO, Vec3::ZERO));
            }
            boxes[node] = (lo, hi);
            if faces.len() > LEAF {
                let axis = longest(hi - lo);
                let key = |f: &([Vec3; 3], usize)| f.0[0][axis] + f.0[1][axis] + f.0[2][axis];
                faces.sort_by(|a, b| key(a).total_cmp(&key(b)));
                let (a, b) = faces.split_at_mut(faces.len() / 2);
                build(node * 2 + 1, a, boxes);
                build(node * 2 + 2, b, boxes);
            }
        }
        build(0, &mut faces, &mut boxes);
        Self { faces, boxes }
    }
    fn of(p: &RawPiece) -> Self {
        Self::new(p.indices.chunks_exact(3).map(|f| (corners(p, f), 0)).collect())
    }
    /// How far any part of `p` lies from this surface.
    fn farthest(&self, p: &RawPiece) -> f32 {
        let samples = |f: &[u32]| {
            let [a, b, c] = corners(p, f);
            [a, b, c, a.midpoint(b), b.midpoint(c), c.midpoint(a), (a + b + c) / 3.]
        };
        p.indices.chunks_exact(3).flat_map(samples).map(|q| self.nearest(q).0).fold(0., f32::max)
    }
    /// Distance, and the triangle's label.
    fn nearest(&self, p: Vec3) -> (f32, usize) {
        let mut best = (f32::INFINITY, usize::MAX);
        if !self.faces.is_empty() {
            self.visit(0, 0, self.faces.len(), p, &mut best);
        }
        (best.0.sqrt(), best.1)
    }
    fn visit(&self, node: usize, from: usize, n: usize, p: Vec3, best: &mut (f32, usize)) {
        let away = |k: usize| {
            let (lo, hi) = self.boxes[k];
            (p - p.clamp(lo, hi)).length_squared()
        };
        if away(node) >= best.0 {
            return;
        }
        if n <= LEAF {
            for (f, label) in &self.faces[from..from + n] {
                let d = (p - closest(p, *f)).length_squared();
                if d < best.0 {
                    *best = (d, *label);
                }
            }
            return;
        }
        let mut sides = [(node * 2 + 1, from, n / 2), (node * 2 + 2, from + n / 2, n - n / 2)];
        if away(sides[1].0) < away(sides[0].0) {
            sides.swap(0, 1);
        }
        for (k, from, n) in sides {
            self.visit(k, from, n, p, best);
        }
    }
}
fn longest(v: Vec3) -> usize {
    if v.x >= v.y && v.x >= v.z {
        0
    } else if v.y >= v.z {
        1
    } else {
        2
    }
}
fn closest(p: Vec3, [a, b, c]: [Vec3; 3]) -> Vec3 {
    let n = (b - a).cross(c - a);
    let inside = |a: Vec3, b: Vec3| (b - a).cross(p - a).dot(n) >= 0.;
    if n.length_squared() > 0. && inside(a, b) && inside(b, c) && inside(c, a) {
        return p - n * ((p - a).dot(n) / n.length_squared());
    }
    let edge = |a: Vec3, b: Vec3| {
        let e = b - a;
        a + e * ((p - a).dot(e) / e.length_squared().max(1e-30)).clamp(0., 1.)
    };
    let all = [edge(a, b), edge(b, c), edge(c, a)];
    let far = |q: Vec3| (p - q).length_squared();
    all.into_iter().min_by(|x, y| far(*x).total_cmp(&far(*y))).unwrap()
}

struct Card {
    /// This card alone, flattened as far as its level needs.
    mesh: RawPiece,
    /// Opaque area.
    cover: f32,
    center: Vec3,
    /// Where it meets the wood, else its centre.
    anchor: Vec3,
    /// How much farther from the wood the anchor is at the coarse level.
    adrift: f32,
}

pub(super) fn keep(
    mut levels: Vec<Level>,
    opacity: impl Fn(&RawPiece) -> Result<Opacity>,
) -> Result<Option<Value>> {
    let leaves = levels.iter().map(|l| leafy(l.fine)).collect::<Vec<_>>();
    if !leaves.contains(&true) {
        return Ok(None);
    }
    let wooden = |p: &RawPiece| p.material.cutoff <= 0. && !p.material.blend && p.tress.is_none();
    // Label every solid triangle with its batch and island.
    let mut names = vec![];
    let mut faces = vec![];
    for (slot, l) in levels.iter().enumerate().filter(|(_, l)| wooden(l.fine)) {
        for island in islands(l.fine, false) {
            faces.extend(island.iter().map(|&i| (corners(l.fine, &l.fine.indices[i * 3..]), names.len())));
            names.push(slot);
        }
    }
    let wood = Surface::new(faces);
    let mut crowns = vec![];
    let mut carried = vec![0f32; names.len()];
    for (slot, l) in levels.iter().enumerate().filter(|(i, _)| leaves[*i]) {
        let solid = opacity(l.fine)?;
        let mut cards = vec![];
        for island in islands(l.fine, true) {
            let mesh = part(l.fine, &island);
            let mut cover = 0.;
            let mut whole = 0.;
            let mut center = Vec3::ZERO;
            let mut near = (f32::INFINITY, usize::MAX, Vec3::ZERO);
            for f in mesh.indices.chunks_exact(3) {
                let p = corners(&mesh, f);
                let size = area(p);
                let uv = [f[0], f[1], f[2]].map(|i| Vec2::from(mesh.vertices[i as usize].uv));
                cover += size * solid.share(uv);
                whole += size;
                let [a, b, c] = p;
                center += (a + b + c) / 3. * size;
                for q in [a, b, c, (a + b) / 2., (b + c) / 2., (c + a) / 2., (a + b + c) / 3.] {
                    let (d, label) = wood.nearest(q);
                    if d < near.0 {
                        near = (d, label, q);
                    }
                }
            }
            if whole <= 0. {
                continue;
            }
            center /= whole;
            let attached = near.0 < whole.sqrt();
            if attached {
                carried[near.1] += cover;
            }
            cards.push(Card {
                mesh,
                cover,
                center,
                anchor: if attached { near.2 } else { center },
                adrift: if attached { near.0 } else { f32::INFINITY },
            });
        }
        crowns.push((slot, solid, cards));
    }

    // Wood first. Leaves then take what is left of the whole target.
    for slot in 0..levels.len() {
        let l = &mut levels[slot];
        if wooden(l.fine) && l.budget < l.fine.indices.len() / 3 {
            let first = names.partition_point(|n| *n < slot);
            let load = |k: usize| carried[first + k];
            if let Some(mesh) = branches(l.fine, l.budget, load)? {
                *l.coarse = mesh;
            }
        }
    }
    let mut stumps = vec![];
    for l in levels.iter().filter(|l| wooden(l.fine)) {
        stumps.extend(l.coarse.indices.chunks_exact(3).map(|f| (corners(l.coarse, f), 0)));
    }
    let stumps = Surface::new(stumps);
    let count = |p: &RawPiece| p.indices.len() / 3;
    let target: usize = levels.iter().map(|l| l.budget).sum();
    let fixed: usize = levels.iter().zip(&leaves).filter(|(_, leaf)| !**leaf).map(|(l, _)| count(l.coarse)).sum();
    let share: usize = levels.iter().zip(&leaves).filter(|(_, leaf)| **leaf).map(|(l, _)| l.budget).sum();
    let room = target.saturating_sub(fixed);
    let (mut before, mut after, mut largest) = (0, 0, 1f32);
    let mut cover = vec![];
    for (slot, solid, mut cards) in crowns {
        let l = &mut levels[slot];
        let budget = (room as u64 * l.budget as u64 / share.max(1) as u64) as usize;
        before += cards.len();
        if budget >= count(l.fine) || cards.is_empty() {
            after += cards.len();
            continue;
        }
        for c in &mut cards {
            c.adrift = if c.adrift.is_finite() { (stumps.nearest(c.anchor).0 - c.adrift).max(0.) } else { 0. };
        }
        let Some((mesh, kept, growth, ratio)) = thin(l.fine, cards, budget, &solid)? else {
            continue;
        };
        *l.coarse = mesh;
        after += kept;
        largest = largest.max(growth);
        cover.push(ratio);
    }
    let round = |x: f32| (f64::from(x) * 1000.).round() / 1000.;
    Ok(Some(json!({"cards":before,"coarseCards":after,"largestGrowth":round(largest),
        "coverage":cover.into_iter().map(round).collect::<Vec<_>>()})))
}

/// Split a finished coarse level along the spatial chunks of the fine one.
/// Leaf cards stay whole. Chunks left without a coarse triangle join their
/// nearest neighbour, since every chunk draws at both levels.
pub(super) fn split(chunks: &mut Vec<Vec<u32>>, fine: &RawPiece, coarse: &RawPiece) -> Vec<RawPiece> {
    let bounds = |p: &RawPiece, ids: &[u32]| {
        let start = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        ids.iter().fold(start, |(lo, hi), &i| (lo.min(pos(p, i)), hi.max(pos(p, i))))
    };
    let mut boxes = chunks.iter().map(|ids| bounds(fine, ids)).collect::<Vec<_>>();
    let near = |boxes: &[(Vec3, Vec3)], p: Vec3, skip: usize| {
        let far = |&k: &usize| {
            let (lo, hi) = boxes[k];
            (p - p.clamp(lo, hi)).length_squared()
        };
        (0..boxes.len()).filter(|&k| k != skip).min_by(|a, b| far(a).total_cmp(&far(b))).unwrap()
    };
    let mut faces = vec![vec![]; chunks.len()];
    let groups = if leafy(fine) {
        islands(coarse, true)
    } else {
        (0..coarse.indices.len() / 3).map(|i| vec![i]).collect()
    };
    for group in groups {
        let (lo, hi) = bounds(coarse, &coarse.indices_of(&group));
        faces[near(&boxes, (lo + hi) / 2., usize::MAX)].extend(group);
    }
    while let Some(k) = faces.iter().position(Vec::is_empty) {
        let (lo, hi) = boxes[k];
        let to = near(&boxes, (lo + hi) / 2., k);
        boxes[to] = (boxes[to].0.min(lo), boxes[to].1.max(hi));
        let ids = std::mem::take(&mut chunks[k]);
        chunks[to].extend(ids);
        chunks.remove(k);
        faces.remove(k);
        boxes.remove(k);
    }
    faces.iter().map(|f| part(coarse, f)).collect()
}

/// Reduce wood without losing the twigs that hold leaves up. They are the
/// smallest islands, so one ratio for all removes them first. The thicker
/// islands give up at most half of their share for them.
fn branches(fine: &RawPiece, budget: usize, load: impl Fn(usize) -> f32) -> Result<Option<RawPiece>> {
    let all = islands(fine, false);
    let ratio = budget as f64 / (fine.indices.len() / 3) as f64;
    let fair = |k: usize| (all[k].len() as f64 * ratio) as usize;
    let (mut twigs, mut thick, mut rest) = (vec![], vec![], vec![]);
    for (k, faces) in all.iter().enumerate() {
        if fair(k) >= 2 * TWIG {
            thick.push(k);
        } else if load(k) > 0. {
            twigs.push((k, load(k)));
        } else {
            rest.extend_from_slice(faces);
        }
    }
    if (0..all.len()).all(|k| load(k) <= 0.) {
        return Ok(None);
    }
    // Every island on its own, so none is pruned for being small.
    let trim = |k: usize, n: usize| -> Result<RawPiece> {
        let piece = part(fine, &all[k]);
        let kept = branch(&piece, n)?;
        if kept.indices.len() <= n * 3 {
            return Ok(kept);
        }
        reduce_with(&piece, n, true, SimplifyPolicy::default(), &mut 0.)
    };
    twigs.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let others = (rest.len() as f64 * ratio) as usize;
    let solid: usize = thick.iter().map(|&k| fair(k)).sum();
    let mut left = budget.saturating_sub(others + solid.div_ceil(2));
    let mut spare = budget.saturating_sub(others);
    let mut out = part(fine, &[]);
    for (k, _) in twigs {
        let n = fair(k).max(TWIG).min(all[k].len());
        if n <= left {
            let piece = trim(k, n)?;
            let n = piece.indices.len() / 3;
            left = left.saturating_sub(n);
            spare = spare.saturating_sub(n);
            out.combine(piece);
        }
    }
    for k in thick {
        let n = (spare as u64 * fair(k) as u64 / solid as u64) as usize;
        out.combine(trim(k, n.clamp(1, all[k].len()))?);
    }
    if others > 0 {
        out.combine(reduce_with(&part(fine, &rest), others, true, SimplifyPolicy::default(), &mut 0.)?);
    }
    Ok((!out.indices.is_empty()).then_some(out))
}

/// Reduce one branch. It is so thin for its length that collapsing its tip or
/// its waist costs next to nothing, and it would draw back from its leaves or
/// break in two. Blown up along the normals that no longer pays, but then a
/// bend can turn into a blade. So try a few sizes, with the bend and with the
/// branch pulled straight, and take the result closest to the real branch.
fn branch(piece: &RawPiece, limit: usize) -> Result<RawPiece> {
    let v = &piece.vertices;
    if piece.indices.len() <= limit * 3 {
        return Ok(piece.clone());
    }
    // The two ends: the vertex farthest from any, and the one farthest from it.
    let far = |from: Vec3| {
        let d = |p: &&art::visual::ModelVertex| from.distance_squared(p.pos.into());
        Vec3::from(v.iter().max_by(|a, b| d(a).total_cmp(&d(b))).unwrap().pos)
    };
    let foot = far(v[0].pos.into());
    let span = far(foot) - foot;
    let length = span.length().max(1e-12);
    let axis = span / length;
    let normal = |p: &art::visual::ModelVertex| Vec3::from([0, 1, 2].map(|k| p.normal[k] as f32 / 127.));
    let attributes = v.iter().flat_map(|p| {
        let n = normal(p);
        [n.x, n.y, n.z, p.uv[0], p.uv[1]]
    });
    let attributes = attributes.collect::<Vec<_>>();
    let source = Surface::of(piece);
    let mut best = (f32::INFINITY, piece.clone());
    for (swell, straight) in [(0., false), (0.01, false), (0.02, false), (0.04, false), (0.1, false), (0.1, true)] {
        let stout = v.iter().map(|p| {
            let at = Vec3::from(p.pos);
            let at = if straight { foot + axis * (at - foot).dot(axis) } else { at };
            (at + normal(p) * swell * length).to_array()
        });
        let stout = stout.collect::<Vec<_>>();
        let adapter = meshopt::VertexDataAdapter::new(bytemuck::cast_slice(&stout), size_of::<[f32; 3]>(), 0)?;
        let indices = meshopt::simplify_with_attributes_and_locks(
            &piece.indices,
            &adapter,
            &attributes,
            &[0.008, 0.008, 0.008, 0.05, 0.05],
            5 * size_of::<f32>(),
            &vec![false; v.len()],
            limit * 3,
            1.,
            meshopt::SimplifyOptions::Regularize,
            None,
        );
        if indices.is_empty() || indices.len() > limit * 3 {
            continue;
        }
        let mut out = part(piece, &[]);
        out.vertices = v.clone();
        out.indices = indices;
        let out = part(&out, &(0..out.indices.len() / 3).collect::<Vec<_>>());
        // Extra surface is a blade. Over the length, half of it is its width.
        // Count that fourfold, since needles hide a gap but not a blade.
        let size = |p: &RawPiece| p.indices.chunks_exact(3).map(|f| area(corners(p, f))).sum::<f32>();
        let blade = (size(&out) - size(piece)).max(0.) / length * 2.;
        let error = source.farthest(&out).max(Surface::of(&out).farthest(piece)) + blade;
        if error < best.0 {
            best = (error, out);
        }
    }
    Ok(best.1)
}

/// Returns the crown, its card count, the largest growth and its coverage
/// against the full one. None if not even one card fits.
fn thin(
    fine: &RawPiece,
    mut cards: Vec<Card>,
    budget: usize,
    solid: &Opacity,
) -> Result<Option<(RawPiece, usize, f32, f32)>> {
    let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
    for v in cards.iter().flat_map(|c| &c.mesh.vertices) {
        (lo, hi) = (lo.min(v.pos.into()), hi.max(v.pos.into()));
    }
    let eye = Views::new(lo, hi);
    let full = eye.cover(cards.iter().map(|c| (&c.mesh, c.anchor, 1.)), solid);
    let faces = |c: &Card| c.mesh.indices.len() / 3;
    // Flatten bent cards before removing any, the smallest first, and only as
    // many as it takes.
    let mut total = cards.iter().map(faces).sum::<usize>();
    let mut order = (0..cards.len()).collect::<Vec<_>>();
    order.sort_by(|&a, &b| cards[a].cover.total_cmp(&cards[b].cover).then(a.cmp(&b)));
    for limit in FLATTEN {
        let policy = SimplifyPolicy { max_error: Some(limit), ..Default::default() };
        for &i in &order {
            if total > budget && faces(&cards[i]) > 2 {
                let mesh = simplify_piece_with(&cards[i].mesh, 2, true, true, policy, None)?;
                total = total + mesh.indices.len() / 3 - faces(&cards[i]);
                cards[i].mesh = mesh;
            }
        }
    }
    let mut groups = cards.len();
    let chosen = loop {
        let picks = choose(&cards, groups);
        let sum: usize = picks.iter().map(|&(i, _)| faces(&cards[i])).sum();
        if sum <= budget {
            break picks;
        }
        groups = (groups * budget / sum).min(groups - 1);
        if groups == 0 {
            return Ok(None);
        }
    };
    // The top of a crown must not rise and its models keep their bounds.
    let limit = |c: &Card| {
        let mut room = GROWTH;
        for v in &c.mesh.vertices {
            let d = Vec3::from(v.pos) - c.anchor;
            for k in 0..3 {
                let edge = if d[k] > 0. { hi[k] } else { lo[k] };
                if d[k].abs() > 1e-6 * (hi - lo).max_element() {
                    room = room.min((edge - c.anchor[k]) / d[k]);
                }
            }
        }
        room.max(1.)
    };
    let limits = chosen.iter().map(|&(i, _)| limit(&cards[i])).collect::<Vec<_>>();
    let scaled = |t: f32| {
        let sizes = chosen.iter().zip(&limits);
        sizes.map(|(&(i, s), &max)| (i, (1. + (s - 1.) * t).min(max))).collect::<Vec<_>>()
    };
    let seen = |picks: &[(usize, f32)]| {
        eye.cover(picks.iter().map(|&(i, s)| (&cards[i].mesh, cards[i].anchor, s)), solid)
    };
    // Fewer cards overlap less, so equal area would hide more sky than before.
    let (mut a, mut b) = (0f32, 1f32);
    for _ in 0..7 {
        let mid = (a + b) / 2.;
        if seen(&scaled(mid)) < full { a = mid } else { b = mid }
    }
    let picks = scaled(b);
    let mut out = part(fine, &[]);
    for &(i, s) in &picks {
        let mut mesh = cards[i].mesh.clone();
        for v in &mut mesh.vertices {
            v.pos = (cards[i].anchor + (Vec3::from(v.pos) - cards[i].anchor) * s).to_array();
        }
        out.combine(mesh);
    }
    ensure!(!out.indices.is_empty(), "empty foliage level");
    let growth = picks.iter().map(|p| p.1).fold(1., f32::max);
    Ok(Some((out, picks.len(), growth, seen(&picks) as f32 / full.max(1) as f32)))
}

/// Split the crown into `count` groups of neighbours and pick the card of
/// each that best stands in for all of them, with the size it needs for that.
/// Small cards count for more than their area, so thin tops keep their share.
fn choose(cards: &[Card], count: usize) -> Vec<(usize, f32)> {
    let mut picks = vec![];
    let mut stack = vec![((0..cards.len()).collect::<Vec<_>>(), count.min(cards.len()))];
    while let Some((mut ids, k)) = stack.pop() {
        if k > 1 {
            let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
            for &i in &ids {
                (lo, hi) = (lo.min(cards[i].center), hi.max(cards[i].center));
            }
            let axis = longest(hi - lo);
            ids.sort_by(|&a, &b| cards[a].center[axis].total_cmp(&cards[b].center[axis]).then(a.cmp(&b)));
            let weight = |i: &usize| cards[*i].cover.sqrt();
            let half = ids.iter().map(weight).sum::<f32>() * (k / 2) as f32 / k as f32;
            let mut sum = 0.;
            let cut = ids.iter().position(|i| { sum += weight(i); sum > half }).unwrap_or(0);
            // Every group needs at least one card.
            let right = ids.split_off(cut.clamp(k / 2, ids.len() - (k - k / 2)));
            stack.push((right, k - k / 2));
            stack.push((ids, k / 2));
            continue;
        }
        let cover: f32 = ids.iter().map(|&i| cards[i].cover).sum();
        if cover <= 0. {
            picks.push((ids[0], 1.));
            continue;
        }
        let center = ids.iter().map(|&i| cards[i].center * cards[i].cover).sum::<Vec3>() / cover;
        let radius = cover.sqrt();
        let best = ids.iter().map(|&i| {
            let c = &cards[i];
            let grow = (cover / c.cover.max(1e-12)).sqrt().min(GROWTH);
            let moved = c.anchor + (c.center - c.anchor) * grow;
            let lost = 1. - c.cover * grow * grow / cover;
            (i, grow, (moved.distance(center) + c.adrift) / radius + lost)
        });
        let (i, grow, _) = best.min_by(|a, b| a.2.total_cmp(&b.2)).unwrap();
        picks.push((i, grow));
    }
    picks.sort_unstable_by_key(|p| p.0);
    picks
}

/// Flat views from four sides and from high up, each sampled on a grid.
struct Views {
    center: Vec3,
    scale: f32,
    axes: [(Vec3, Vec3); 5],
}
impl Views {
    fn new(lo: Vec3, hi: Vec3) -> Self {
        let d = std::f32::consts::FRAC_1_SQRT_2;
        let side = |x, z| (Vec3::new(x, 0., z), Vec3::Y);
        Self {
            center: (lo + hi) / 2.,
            scale: (SIDE as f32 - 2.) / (hi - lo).length().max(1e-12),
            axes: [side(1., 0.), side(d, d), side(0., 1.), side(-d, d), (Vec3::X, Vec3::new(0., 0.5, -0.75f32.sqrt()))],
        }
    }
    /// Samples whose view ends on an opaque part of a card, over all views.
    fn cover<'a>(&self, cards: impl Iterator<Item = (&'a RawPiece, Vec3, f32)>, solid: &Opacity) -> usize {
        let mut hit = vec![false; SIDE * SIDE * self.axes.len()];
        for (mesh, anchor, size) in cards {
            for f in mesh.indices.chunks_exact(3) {
                let p = corners(mesh, f).map(|p| anchor + (p - anchor) * size - self.center);
                let uv = [f[0], f[1], f[2]].map(|i| Vec2::from(mesh.vertices[i as usize].uv));
                for (k, (right, up)) in self.axes.iter().enumerate() {
                    let half = SIDE as f32 / 2.;
                    let [a, b, c] = p.map(|p| Vec2::new(p.dot(*right), p.dot(*up)) * self.scale + half);
                    let det = (b - a).perp_dot(c - a);
                    if det.abs() < 1e-9 {
                        continue;
                    }
                    let lo = a.min(b).min(c).ceil().clamp(Vec2::ZERO, Vec2::splat(SIDE as f32));
                    let hi = (a.max(b).max(c).floor() + 1.).clamp(Vec2::ZERO, Vec2::splat(SIDE as f32));
                    for y in lo.y as usize..hi.y as usize {
                        for x in lo.x as usize..hi.x as usize {
                            let q = Vec2::new(x as f32, y as f32) - a;
                            let (v, w) = (q.perp_dot(c - a) / det, (b - a).perp_dot(q) / det);
                            let cell = &mut hit[(k * SIDE + y) * SIDE + x];
                            if v >= 0. && w >= 0. && v + w <= 1. && !*cell {
                                *cell = solid.at(uv[0] + (uv[1] - uv[0]) * v + (uv[2] - uv[0]) * w);
                            }
                        }
                    }
                }
            }
        }
        hit.into_iter().filter(|h| *h).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use art::visual::ModelVertex;

    /// An open tube with four sides, thinning towards its end.
    fn tube(p: &mut RawPiece, from: Vec3, to: Vec3, radius: f32, segments: u32) {
        let axis = (to - from).normalize();
        let side = axis.any_orthonormal_vector();
        let base = p.vertices.len() as u32;
        for i in 0..=segments {
            let t = i as f32 / segments as f32;
            // Sags a little, so the rings between the ends mean something.
            let center = from.lerp(to, t) - Vec3::Y * (t * (1. - t) * from.distance(to) * 0.1);
            for j in 0..4 {
                let n = art::Quat::from_axis_angle(axis, j as f32 * std::f32::consts::FRAC_PI_2) * side;
                let at = center + n * radius * (1. - 0.8 * t);
                p.vertices.push(ModelVertex::new(at, n, Vec2::new(j as f32 / 4., t)));
            }
        }
        for i in 0..segments {
            for j in 0..4 {
                let [a, b] = [i * 4 + j, i * 4 + (j + 1) % 4].map(|k| base + k);
                p.indices.extend([a, b, b + 4, a, b + 4, a + 4]);
            }
        }
    }

    /// A conifer of `height` metres: whorls of branches that shorten towards
    /// the top, each with four bent leaf cards.
    fn tree(height: f32) -> [RawPiece; 2] {
        let mut wood = RawPiece::default();
        let mut leaves = RawPiece::default();
        leaves.material.cutoff = 0.5;
        tube(&mut wood, Vec3::ZERO, Vec3::Y * height, height * 0.02, 40);
        for i in 0..120 {
            let t = (i as f32 + 0.5) / 120.;
            let (z, x) = (i as f32 * 2.4).sin_cos();
            let out = Vec3::new(x, 0., z);
            let from = Vec3::Y * height * (0.15 + 0.85 * t);
            let reach = height * (0.02 + 0.2 * (1. - t));
            tube(&mut wood, from, from + out * reach, reach * 0.02, 4);
            for k in 1..=4 {
                let root = from + out * reach * k as f32 / 4.;
                let size = reach * 0.4;
                let across = Vec3::new(-z, 0., x) * size * 0.4;
                let base = leaves.vertices.len() as u32;
                for (row, drop) in [0., 0.05, 0.2].into_iter().enumerate() {
                    let mid = root + (out * row as f32 * 0.5 - Vec3::Y * drop) * size;
                    for (u, p) in [mid - across, mid + across].into_iter().enumerate() {
                        let mut v = ModelVertex::new(p, Vec3::Y, Vec2::new(u as f32, row as f32 / 2.));
                        v.normal[3] = row as i8 * 60;
                        v.color = [i as u8, k as u8, 90, 255];
                        leaves.vertices.push(v);
                    }
                }
                for q in [0, 2] {
                    leaves.indices.extend([0, 1, 3, 0, 3, 2].map(|i| base + q + i));
                }
            }
        }
        [wood, leaves]
    }
    fn cook(fine: &[RawPiece; 2], target: usize) -> ([RawPiece; 2], Option<Value>) {
        let total: usize = fine.iter().map(|p| p.indices.len() / 3).sum();
        let budgets = [0, 1].map(|i| target * (fine[i].indices.len() / 3) / total);
        let mut out = [0, 1].map(|i| super::super::reduce(&fine[i], budgets[i], true).unwrap());
        let levels = fine.iter().zip(&mut out).zip(budgets);
        let levels = levels.map(|((fine, coarse), budget)| Level { fine, coarse, budget });
        let report = keep(levels.collect(), |p| Opacity::read(None, p.material.cutoff)).unwrap();
        (out, report)
    }
    fn covered(p: &RawPiece, lo: Vec3, hi: Vec3) -> f32 {
        let solid = Opacity { edge: 1, solid: vec![true] };
        Views::new(lo, hi).cover([(p, Vec3::ZERO, 1.)].into_iter(), &solid) as f32
    }
    #[test]
    fn a_coarse_crown_keeps_its_cover_whole_cards_and_twigs() {
        let fine = tree(12.);
        let total: usize = fine.iter().map(|p| p.indices.len() / 3).sum();
        for target in [total * 2 / 5, total / 5] {
            let ([wood, leaves], report) = cook(&fine, target);
            assert!((wood.indices.len() + leaves.indices.len()) / 3 <= target);
            let again = cook(&fine, target).0;
            assert_eq!(again[1].indices, leaves.indices);
            assert_eq!(report.unwrap()["cards"], 480);
            // The crown hides as much of the sky as before, and its top quarter
            // most of it, where the smallest cards are.
            let top = |p: &RawPiece| {
                let high = |i: &usize| corners(p, &p.indices[i * 3..]).iter().map(|v| v.y).sum::<f32>() > 27.;
                part(p, &(0..p.indices.len() / 3).filter(high).collect::<Vec<_>>())
            };
            let (lo, hi) = (Vec3::new(-3., 0., -3.), Vec3::new(3., 12.5, 3.));
            let tip = Vec3::new(-1., 9., -1.);
            let all = covered(&leaves, lo, hi) / covered(&fine[1], lo, hi);
            let high = covered(&top(&leaves), tip, hi) / covered(&top(&fine[1]), tip, hi);
            assert!((all - 1.).abs() < 0.05 && (high - 1.).abs() < 0.2, "{all} {high}");
            // Every card is one fine card at one scale, with its other data intact.
            let near = Surface::of(&wood);
            let mut loose = 0;
            let cards = islands(&leaves, true);
            for card in &cards {
                let mesh = part(&leaves, card);
                assert!(mesh.indices.len() >= 6, "half a card");
                let same = |v: &ModelVertex| {
                    fine[1].vertices.iter().find(|f| {
                        (f.uv, f.normal, f.color, f.tangent) == (v.uv, v.normal, v.color, v.tangent)
                    })
                };
                let old = mesh.vertices.iter().map(|v| same(v).unwrap()).collect::<Vec<_>>();
                let scale = |i: usize| {
                    let d = |a: &ModelVertex, b: &ModelVertex| Vec3::from(a.pos).distance(b.pos.into());
                    d(&mesh.vertices[0], &mesh.vertices[i]) / d(old[0], old[i])
                };
                for i in 1..old.len() {
                    assert!((scale(i) / scale(1) - 1.).abs() < 1e-3);
                    assert!(scale(i) < GROWTH + 1e-3);
                }
                let stalk = |f: &[u32]| {
                    let [a, b, c] = corners(&mesh, f);
                    [a.midpoint(b), b.midpoint(c), c.midpoint(a)]
                };
                let points = mesh.indices.chunks_exact(3).flat_map(stalk);
                let away = points.map(|p| near.nearest(p).0).fold(f32::MAX, f32::min);
                loose += (away > 0.1) as usize;
            }
            assert!(loose * 20 <= cards.len(), "{loose} of {} cards hang in the air", cards.len());
        }
    }

    #[test]
    fn only_separate_cutouts_change_and_chunks_keep_both_levels() {
        // The same shapes without a cutoff are no foliage.
        let mut plain = tree(12.);
        plain[1].material.cutoff = 0.;
        let before = [0, 1].map(|i| super::super::reduce(&plain[i], 300, true).unwrap());
        let mut after = before.clone();
        let levels = plain.iter().zip(&mut after).map(|(fine, coarse)| Level { fine, coarse, budget: 300 });
        assert!(keep(levels.collect(), |_| unreachable!()).unwrap().is_none());
        assert!(before.iter().zip(&after).all(|(a, b)| a.indices == b.indices && a.vertices.len() == b.vertices.len()));

        let fine = tree(80.);
        let (coarse, _) = cook(&fine, 500);
        for (fine, coarse) in fine.iter().zip(&coarse) {
            // More chunks than the coarse level can fill everywhere.
            let mut chunks = fine.indices.chunks(3 * 40).map(<[u32]>::to_vec).collect::<Vec<_>>();
            let parts = split(&mut chunks, fine, coarse);
            assert_eq!(chunks.len(), parts.len());
            assert_eq!(chunks.iter().map(Vec::len).sum::<usize>(), fine.indices.len());
            assert!(parts.iter().all(|p| !p.indices.is_empty()));
            assert_eq!(parts.iter().map(|p| p.indices.len()).sum::<usize>(), coarse.indices.len());
        }
        let whole = islands(&coarse[1], true).len();
        let mut chunks = fine[1].indices.chunks(3 * 40).map(<[u32]>::to_vec).collect::<Vec<_>>();
        let parts = split(&mut chunks, &fine[1], &coarse[1]);
        assert_eq!(parts.iter().map(|p| islands(p, true).len()).sum::<usize>(), whole);
    }
}
