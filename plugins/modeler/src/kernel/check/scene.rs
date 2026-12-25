//! A model prepared for measuring: one search tree for each solid, where every
//! part rests, and which joints lie between two parts.
use super::{
    body::{self, Body},
    memo::Cache,
};
use crate::kernel::{
    doc::JointKind,
    model::{Model, Part},
    reach::{self, Paths},
    solid::Bounds,
};
use glam::{DAffine3, DVec3};
use rayon::prelude::*;
use std::{collections::BTreeMap, sync::Arc};

pub struct Item {
    /// Parts with the same solid share one.
    pub body: Arc<Body>,
    /// Names the solid by its content. Empty when nothing is kept.
    pub key: Vec<u8>,
    /// At rest, in model space. None for an empty part.
    pub bounds: Option<Bounds>,
    pub diagonal: f64,
    pub area: f64,
    /// Parts with joints from the model's root down to this part. One that
    /// reaches moves with those of both its ends.
    pub joints: Vec<usize>,
    paths: Paths,
    /// Another piece of a part that stretches, which looks like the first.
    pub again: bool,
}

pub struct Scene<'a> {
    pub model: &'a Model,
    pub items: Vec<Item>,
    /// Part to model at rest.
    pub world: Vec<DAffine3>,
    pub bounds: Option<Bounds>,
    pub size: f64,
    /// Parts closer than this are in contact.
    pub touch: f64,
    cache: Option<&'a Cache>,
}

impl<'a> Scene<'a> {
    pub fn new(model: &'a Model) -> Self {
        Self::with(model, None)
    }
    pub fn with(model: &'a Model, cache: Option<&'a Cache>) -> Self {
        // Equal solids are measured once.
        let mut first: Vec<usize> = vec![];
        for (i, p) in model.parts.iter().enumerate() {
            let same = (0..i).find(|&j| first[j] == j && Arc::ptr_eq(&model.parts[j].solid, &p.solid));
            first.push(same.unwrap_or(i));
        }
        let built: Vec<Option<(Arc<Body>, Vec<u8>)>> = model
            .parts
            .par_iter()
            .enumerate()
            .map(|(i, p)| {
                let make = || Arc::new(Body::new(&p.solid));
                (first[i] == i).then(|| match cache {
                    Some(cache) => {
                        let key = body::key(&p.solid).to_vec();
                        (cache.get("modeler check body", &[&key], make), key)
                    }
                    None => (make(), vec![]),
                })
            })
            .collect();
        let world = model.world(&BTreeMap::new());
        let mut items: Vec<Item> = Vec::with_capacity(model.parts.len());
        for ((i, p), paths) in model.parts.iter().enumerate().zip(reach::paths(&model.parts)) {
            let mut joints = paths.concat();
            joints.sort_unstable();
            joints.dedup();
            let bounds = p.solid.bounds().map(|b| moved(b, &world[i]));
            let (body, key) = built[first[i]].clone().unwrap_or_default();
            items.push(Item {
                body,
                key,
                bounds,
                diagonal: bounds.map_or(0., |b| b.size().length()),
                area: p.solid.area(),
                joints,
                paths,
                again: p.reach.as_ref().and_then(|r| r.run).is_some_and(|r| r.piece > 0),
            });
        }
        let bounds = items.iter().filter_map(|i| i.bounds).reduce(Bounds::union);
        let size = bounds.map_or(0., |b| b.size().length());
        Self { model, items, world, bounds, size, touch: (size * 5e-5).clamp(1e-5, 5e-4), cache }
    }
    /// Measure some parts, unless that was done lately. `rest` must hold all
    /// that the result depends on beside their solids and where they are.
    pub fn kept<T: Clone + Send + Sync + 'static>(&self, what: &'static str, parts: &[usize], rest: &[u8], make: impl FnOnce() -> T) -> T {
        let Some(cache) = self.cache else { return make() };
        let mut places = vec![];
        for &i in parts {
            places.extend_from_slice(&self.items[i].key);
            self.world[i].to_cols_array().iter().for_each(|x| places.extend(x.to_le_bytes()));
        }
        cache.get(what, &[&places, rest], make)
    }
    pub fn part(&self, i: usize) -> &'a Part {
        &self.model.parts[i]
    }
    pub fn name(&self, i: usize) -> &'a str {
        &self.model.parts[i].name
    }
    /// Parts with a shape. Of one that stretches only the first piece, since
    /// the others slide over it.
    pub fn solid(&self) -> impl Iterator<Item = usize> + Clone + '_ {
        self.shown().filter(|&i| !self.items[i].again)
    }
    /// The same with every piece.
    pub fn shown(&self) -> impl Iterator<Item = usize> + Clone + '_ {
        (0..self.items.len()).filter(|&i| !self.items[i].body.is_empty())
    }
    pub fn reaches(&self, i: usize) -> bool {
        self.part(i).reach.is_some()
    }
    /// The part that says what holds for all pieces of one that stretches.
    pub fn first(&self, i: usize) -> usize {
        self.part(i).reach.as_ref().and_then(|r| r.run).map_or(i, |r| r.first)
    }
    /// Parts that lie in each other by design: pieces of one that stretches,
    /// and the halves of a ram.
    pub fn nested(&self, a: usize, b: usize) -> bool {
        let (a, b) = (self.first(a), self.first(b));
        a == b || reach::halves(&self.model.parts, a, b)
    }
    /// Either part says that meeting the other is intended.
    pub fn intended(&self, a: usize, b: usize) -> bool {
        let lists = |a: usize, b: usize| self.part(a).touches.iter().any(|t| t == self.name(b));
        lists(a, self.first(b)) || lists(b, self.first(a)) || self.nested(a, b)
    }
    /// Joints that change how the two parts sit relative to each other.
    pub fn between(&self, a: usize, b: usize) -> Vec<usize> {
        reach::between(&self.items[a].paths, &self.items[b].paths)
    }
    pub fn rigid(&self, a: usize, b: usize) -> bool {
        // One that reaches turns with the joints between its ends.
        a == b || self.between(a, b).is_empty()
    }
    /// From `b`'s space to `a`'s.
    pub fn place(world: &[DAffine3], a: usize, b: usize) -> DAffine3 {
        world[a].inverse() * world[b]
    }
    /// Pairs of parts whose boxes come within `reach` at rest.
    pub fn close(&self, reach: f64) -> Vec<[usize; 2]> {
        let mut out = vec![];
        for a in self.solid() {
            for b in self.solid().filter(|&b| b > a) {
                if let (Some(p), Some(q)) = (self.items[a].bounds, self.items[b].bounds)
                    && apart(p, q) <= reach
                {
                    out.push([a, b]);
                }
            }
        }
        out
    }
    /// Parts that touch or cross the box in model space, except some.
    pub fn blocked(&self, from: DVec3, direction: DVec3, reach: f64, by: impl Fn(usize) -> bool) -> bool {
        self.solid().filter(|&i| by(i)).any(|i| {
            let back = self.world[i].inverse();
            let (o, d) = (back.transform_point3(from), back.transform_vector3(direction));
            self.items[i].body.ray(o, d, 0., reach).is_some()
        })
    }
    /// A joint value in the recipe's units.
    pub fn units(&self, joint: usize, value: f64) -> f64 {
        let x = match self.part(joint).joint.as_ref().map(|j| j.kind) {
            Some(JointKind::Slider) => value,
            _ => value.to_degrees(),
        };
        (x * 1e4).round() / 1e4
    }
}

pub fn moved(b: Bounds, m: &DAffine3) -> Bounds {
    let (c, h) = (m.transform_point3(b.center()), b.size() * 0.5);
    let r = m.matrix3;
    let h = r.x_axis.abs() * h.x + r.y_axis.abs() * h.y + r.z_axis.abs() * h.z;
    Bounds { min: c - h, max: c + h }
}
/// Distance between two boxes, negative when they overlap on every axis.
pub fn apart(a: Bounds, b: Bounds) -> f64 {
    let d = (a.min - b.max).max(b.min - a.max);
    let most = d.max_element();
    if most <= 0. { most } else { d.max(DVec3::ZERO).length() }
}
