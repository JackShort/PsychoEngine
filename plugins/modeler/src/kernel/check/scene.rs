//! A model prepared for measuring: one search tree for each solid, where every
//! part rests, and which joints lie between two parts.
use super::{
    body::{self, Body},
    memo::Cache,
};
use crate::kernel::{
    doc::JointKind,
    model::{Model, Part},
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
    /// Parts with joints from the model's root down to this part.
    pub joints: Vec<usize>,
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
        for (i, p) in model.parts.iter().enumerate() {
            let mut joints = p.parent.map_or_else(Vec::new, |k| items[k].joints.clone());
            if p.joint.is_some() {
                joints.push(i);
            }
            let bounds = p.solid.bounds().map(|b| moved(b, &world[i]));
            let (body, key) = built[first[i]].clone().unwrap_or_default();
            items.push(Item {
                body,
                key,
                bounds,
                diagonal: bounds.map_or(0., |b| b.size().length()),
                area: p.solid.area(),
                joints,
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
    pub fn solid(&self) -> impl Iterator<Item = usize> + Clone + '_ {
        (0..self.items.len()).filter(|&i| !self.items[i].body.is_empty())
    }
    /// Either part says that meeting the other is intended.
    pub fn intended(&self, a: usize, b: usize) -> bool {
        let lists = |a: usize, b: usize| self.part(a).touches.iter().any(|t| t == self.name(b));
        lists(a, b) || lists(b, a)
    }
    /// Joints that change how the two parts sit relative to each other.
    pub fn between(&self, a: usize, b: usize) -> Vec<usize> {
        let (a, b) = (&self.items[a].joints, &self.items[b].joints);
        let same = a.iter().zip(b).take_while(|(x, y)| x == y).count();
        let mut out = [&a[same..], &b[same..]].concat();
        out.sort_unstable();
        out
    }
    pub fn rigid(&self, a: usize, b: usize) -> bool {
        self.items[a].joints == self.items[b].joints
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
