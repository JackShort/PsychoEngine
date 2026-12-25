//! One posed, cut and shaded triangle list for the whole model, in `f32`
//! around its own centre. Every tile with the same pose and cut shares it.
use super::{Shot, material::Look, texture};
use crate::kernel::{
    model::Model,
    shade::{Shaded, shade},
};
use glam::{DAffine3, DVec3, Vec2, Vec3};
use rayon::prelude::*;
use std::{collections::{BTreeMap, HashMap}, ops::Range};

/// How a triangle's edge is drawn as wire.
pub const HIDDEN: u8 = 0;
/// Between two triangles of one surface.
pub const INNER: u8 = 1;
/// Between two surfaces that shade smoothly into each other.
pub const SEAM: u8 = 2;
/// A crease, or an edge without a partner.
pub const HARD: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tag {
    pub part: u32,
    /// Counts through the surfaces of every part in order.
    pub surface: u32,
    pub look: u32,
    pub wire: [u8; 3],
}
#[derive(Default)]
pub struct Scene {
    /// Everything below is relative to this point in model space.
    pub center: DVec3,
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub triangles: Vec<[u32; 3]>,
    pub tags: Vec<Tag>,
    /// Where each triangle lies in the model's textures, if it has some.
    pub uvs: Vec<[Vec2; 3]>,
    /// The repeating image each triangle shows, counted from one, and its
    /// tint. Empty when none does.
    pub coats: Vec<(u16, [Vec3; 3])>,
    pub finish: Option<std::sync::Arc<crate::kernel::finish::Finish>>,
    /// What a mesh from elsewhere looks like, and where each triangle lies on
    /// its own: which one it is, and the shares of that one's corners.
    pub wear: Option<std::sync::Arc<super::pair::Wear>>,
    pub roots: Vec<(u32, [Vec3; 3])>,
    /// Triangles that show an eye, and their places in its picture.
    pub eyes: HashMap<usize, [Vec2; 3]>,
    /// The colours of the materials that eyes are made of.
    pub paints: Vec<Option<crate::kernel::eye::Paint>>,
    /// What the triangles of coats show.
    pub tufts: HashMap<usize, Tuft>,
    /// The triangles of each part.
    pub parts: Vec<Range<usize>>,
    /// The first surface number of each part, and one more at the end.
    pub surfaces: Vec<u32>,
    pub looks: Vec<Look>,
    /// The cut, facing the removed side.
    pub plane: Option<(Vec3, Vec3)>,
    /// Height of the lowest point before cutting.
    pub floor: f32,
}

/// A triangle of a coat. It has two sides, and only its picture says where it
/// is solid.
pub struct Tuft {
    pub picture: Option<std::sync::Arc<crate::kernel::coat::Picture>>,
    pub uv: [Vec2; 3],
    pub tint: [Vec3; 3],
    pub roughness: f32,
    pub metal: f32,
}

/// What stays the same between poses.
pub struct Stock {
    shaded: Vec<Shaded>,
    wires: Vec<Vec<[u8; 3]>>,
    /// The colours of each part's coats.
    tints: Vec<Vec<crate::kernel::coat::Tints>>,
}
impl Stock {
    pub fn of(model: &Model) -> Self {
        let (shaded, wires) = model
            .parts
            .par_iter()
            .map(|p| {
                let s = shade(&p.solid);
                let wires = wires(&s, &p.solid.triangles);
                (s, wires)
            })
            .unzip();
        let colors = |(i, p): (usize, &crate::kernel::model::Part)| p.pelts.iter().map(|c| crate::kernel::coat::tints(model, i, c, Default::default())).collect();
        Self { shaded, wires, tints: model.parts.iter().enumerate().map(colors).collect() }
    }
}

fn wires(s: &Shaded, points: &[[u32; 3]]) -> Vec<[u8; 3]> {
    let mut edges: Vec<(u64, u32, [u32; 2])> = Vec::with_capacity(points.len() * 3);
    for (t, c) in points.iter().enumerate() {
        for k in 0..3 {
            let j = (k + 1) % 3;
            let (a, b) = (c[k], c[j]);
            let mut ends = [s.triangles[t][k], s.triangles[t][j]];
            if a > b {
                ends.swap(0, 1);
            }
            edges.push((u64::from(a.min(b)) << 32 | u64::from(a.max(b)), (t * 3 + k) as u32, ends));
        }
    }
    edges.sort_unstable();
    let mut out = vec![[HARD; 3]; points.len()];
    for run in edges.chunk_by(|a, b| a.0 == b.0) {
        let [a, b] = run else { continue };
        let normal = |v: u32| s.normals[v as usize];
        let kind = if a.2 == b.2 {
            INNER
        } else if (0..2).all(|k| normal(a.2[k]).dot(normal(b.2[k])) > 0.999) {
            SEAM
        } else {
            HARD
        };
        for e in run {
            out[e.1 as usize / 3][e.1 as usize % 3] = kind;
        }
    }
    out
}

impl Scene {
    pub fn build(model: &Model, stock: &Stock, shot: &Shot, wear: Option<std::sync::Arc<super::pair::Wear>>) -> Self {
        let world = model.world(&shot.pose);
        let points =
            || model.parts.iter().zip(&world).flat_map(|(p, m)| p.solid.points.iter().map(|&x| m.transform_point3(x)));
        let bounds = crate::kernel::solid::Bounds::of(points());
        let mut out = Self {
            center: bounds.map_or(DVec3::ZERO, |b| b.center()),
            floor: bounds.map_or(0., |b| -b.size().y * 0.5) as f32,
            looks: model.materials.iter().map(Look::of).chain([Look::clay()]).collect(),
            finish: model.finish.clone(),
            wear,
            paints: model.materials.iter().map(|m| crate::kernel::eye::is_eye(m).then(|| crate::kernel::eye::Paint::of(m))).collect(),
            ..Self::default()
        };
        let plane = shot.section.map(|(p, n)| (DVec3::from_array(p), DVec3::from_array(n).normalize_or(DVec3::X)));
        out.plane = plane.map(|(p, n)| ((p - out.center).as_vec3(), n.as_vec3()));
        let eyes = crate::kernel::eye::places(model);
        let mut surfaces = 0;
        for (i, part) in model.parts.iter().enumerate() {
            let start = out.triangles.len();
            out.surfaces.push(surfaces);
            out.add(i, part, &stock.shaded[i], &stock.wires[i], world[i], plane, eyes.get(&i));
            out.dress(i, part, &stock.tints[i], world[i], plane);
            surfaces += part.solid.surfaces.len() as u32;
            out.parts.push(start..out.triangles.len());
        }
        out.surfaces.push(surfaces);
        out
    }
    fn add(
        &mut self,
        index: usize,
        part: &crate::kernel::model::Part,
        shaded: &Shaded,
        wires: &[[u8; 3]],
        world: DAffine3,
        plane: Option<(DVec3, DVec3)>,
        eyes: Option<&BTreeMap<[u32; 3], [[f32; 2]; 3]>>,
    ) {
        let base = self.positions.len() as u32;
        let first = self.surfaces[index];
        let fallback = self.looks.len() as u32 - 1;
        let place: Vec<DVec3> = shaded.positions.iter().map(|&p| world.transform_point3(p)).collect();
        let side: Vec<f64> = plane.map_or(vec![], |(p, n)| place.iter().map(|&x| (x - p).dot(n)).collect());
        self.positions.extend(place.iter().map(|&p| (p - self.center).as_vec3()));
        self.normals.extend(shaded.normals.iter().map(|&n| world.transform_vector3(n).normalize_or_zero().as_vec3()));
        let finish = self.finish.clone();
        let uvs = texture::corners(finish.as_deref(), index);
        let coat = finish.as_deref().and_then(|f| f.coats.get(index)).filter(|c| !c.of.is_empty());
        for (t, corners) in shaded.triangles.iter().enumerate() {
            let surface = part.solid.owner[t];
            let look = part.solid.surfaces[surface as usize].material.or(part.material);
            let look = look.filter(|&m| m < fallback).unwrap_or(fallback);
            let tag = Tag { part: index as u32, surface: first + surface, look, wire: wires[t] };
            let out = corners.map(|v| side.get(v as usize).is_some_and(|&d| d > 0.));
            let first = self.triangles.len();
            if out == [false; 3] {
                self.push(corners.map(|v| v + base), tag);
            } else if out != [true; 3] {
                self.clip(corners.map(|v| v + base), corners.map(|v| side[v as usize]), tag);
            }
            if let Some(wear) = self.wear.clone() {
                let ends = corners.map(|v| self.positions[(v + base) as usize]);
                for new in first..self.triangles.len() {
                    let share = |v: u32| match corners.iter().position(|c| c + base == v) {
                        Some(k) => Vec3::AXES[k],
                        None => texture::weights(ends, self.positions[v as usize]),
                    };
                    let ends = self.triangles[new].map(share);
                    self.roots.push((t as u32, ends));
                    if let Some(tuft) = wear.tuft(index, t, ends) {
                        self.tufts.insert(new, tuft);
                    }
                }
            }
            if let Some(uv) = eyes.and_then(|e| e.get(&part.solid.triangles[t])) {
                let ends = corners.map(|v| self.positions[(v + base) as usize]);
                for new in first..self.triangles.len() {
                    let at = self.triangles[new].map(|v| texture::within(ends, *uv, self.positions[v as usize]));
                    self.eyes.insert(new, at);
                }
            }
            if let Some(uv) = uvs.get(t) {
                self.uvs.resize(first, texture::NONE);
                for new in first..self.triangles.len() {
                    let at = |v| {
                        texture::within(
                            corners.map(|v| self.positions[(v + base) as usize]),
                            *uv,
                            self.positions[v as usize],
                        )
                    };
                    let at = self.triangles[new].map(at);
                    self.uvs.push(at);
                }
                if let Some(c) = coat.filter(|c| c.of[t] > 0) {
                    self.coats.resize(first, (0, [Vec3::ONE; 3]));
                    let ends = corners.map(|v| self.positions[(v + base) as usize]);
                    let tint = c.tint[t].map(|c| Vec3::from_array(c.map(|x| f32::from(x) / 255.)));
                    for new in first..self.triangles.len() {
                        let at = self.triangles[new].map(|v| {
                            let w = texture::weights(ends, self.positions[v as usize]);
                            tint[0] * w.x + tint[1] * w.y + tint[2] * w.z
                        });
                        self.coats.push((c.of[t], at));
                    }
                }
            }
        }
    }
    /// The coats of a part. A cut leaves out every piece that it meets.
    fn dress(&mut self, index: usize, part: &crate::kernel::model::Part, tints: &[crate::kernel::coat::Tints], world: DAffine3, plane: Option<(DVec3, DVec3)>) {
        for (pelt, tints) in part.pelts.iter().zip(tints) {
            let base = self.positions.len() as u32;
            let n = pelt.blade.points.len();
            let place: Vec<DVec3> = pelt.points.iter().map(|&p| world.transform_point3(p)).collect();
            let gone: Vec<bool> = place.chunks(n).map(|c| plane.is_some_and(|(p, n)| c.iter().any(|&x| (x - p).dot(n) > 0.))).collect();
            self.positions.extend(place.iter().map(|&p| (p - self.center).as_vec3()));
            self.normals.extend(pelt.normals.iter().map(|&n| world.transform_vector3(n).normalize_or_zero().as_vec3()));
            let picture = pelt.blade.picture.map(crate::kernel::coat::Picture::of);
            let tag = Tag { part: index as u32, surface: self.surfaces[index], look: self.looks.len() as u32 - 1, wire: [HARD; 3] };
            for (k, c) in pelt.corners().enumerate() {
                if gone[k / pelt.blade.triangles.len()] {
                    continue;
                }
                let uv = c.map(|v| Vec2::from_array(pelt.uv(v as usize / n, v as usize % n)));
                let tint = c.map(|v| tints.colors[v as usize]);
                self.tufts.insert(self.triangles.len(), Tuft { picture: picture.clone(), uv, tint, roughness: tints.roughness, metal: tints.metal });
                self.push(c.map(|v| v + base), tag);
            }
        }
    }
    fn push(&mut self, corners: [u32; 3], tag: Tag) {
        self.triangles.push(corners);
        self.tags.push(tag);
    }
    /// Keep the part of a triangle where the distance is not positive.
    fn clip(&mut self, corners: [u32; 3], distance: [f64; 3], tag: Tag) {
        // Kept corners, each with the kind of the edge that leaves it.
        let mut ring: Vec<(u32, u8)> = Vec::with_capacity(4);
        for k in 0..3 {
            let j = (k + 1) % 3;
            let (a, b) = (distance[k], distance[j]);
            if a <= 0. {
                ring.push((corners[k], tag.wire[k]));
            }
            if (a <= 0.) != (b <= 0.) {
                let new = self.mix(corners[k], corners[j], a, b);
                ring.push((new, if a <= 0. { HARD } else { tag.wire[k] }));
            }
        }
        for i in 1..ring.len() - 1 {
            let last = if i + 2 == ring.len() { ring[i + 1].1 } else { HIDDEN };
            let first = if i == 1 { ring[0].1 } else { HIDDEN };
            self.push([ring[0].0, ring[i].0, ring[i + 1].0], Tag { wire: [first, ring[i].1, last], ..tag });
        }
    }
    /// A vertex where an edge meets the plane. Both triangles of the edge get
    /// exactly the same position, so the cut stays watertight.
    fn mix(&mut self, a: u32, b: u32, da: f64, db: f64) -> u32 {
        let (mut a, mut b, mut da, mut db) = (a as usize, b as usize, da, db);
        if self.positions[a].to_array() > self.positions[b].to_array() {
            (a, b, da, db) = (b, a, db, da);
        }
        let k = (da / (da - db)) as f32;
        self.positions.push(self.positions[a].lerp(self.positions[b], k));
        self.normals.push(self.normals[a].lerp(self.normals[b], k).normalize_or_zero());
        self.positions.len() as u32 - 1
    }
    pub fn corners(&self, t: usize) -> [Vec3; 3] {
        self.triangles[t].map(|v| self.positions[v as usize])
    }
    /// Whether a part can be seen into without anything being wrong with it.
    pub fn see_through(&self, part: u32) -> bool {
        self.parts[part as usize].clone().any(|t| self.look(t).clear())
    }
    pub fn look(&self, t: usize) -> &Look {
        &self.looks[self.tags[t].look as usize]
    }
    /// The direction a triangle's plane faces.
    pub fn face(&self, t: u32) -> Vec3 {
        let [a, b, c] = self.corners(t as usize);
        (b - a).cross(c - a).normalize_or_zero()
    }
    /// Corner positions of the chosen parts, for framing.
    pub fn points(&self, chosen: impl Fn(usize) -> bool) -> Vec<DVec3> {
        let mut used = vec![false; self.positions.len()];
        for (part, range) in self.parts.iter().enumerate().filter(|(i, _)| chosen(*i)) {
            debug_assert!(range.is_empty() || self.tags[range.start].part as usize == part);
            for v in self.triangles[range.clone()].iter().flatten() {
                used[*v as usize] = true;
            }
        }
        used.iter().zip(&self.positions).filter(|(u, _)| **u).map(|(_, p)| p.as_dvec3()).collect()
    }
}
