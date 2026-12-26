//! Rays through a whole scene of placed things.
use super::Placed;
use crate::kernel::solid::Bounds;
use glam::{DAffine3, DVec3};

/// Things to look at, each with a box that most rays miss.
pub struct Rays<'a> {
    list: Vec<(usize, &'a Placed, Bounds, DAffine3)>,
}
impl<'a> Rays<'a> {
    /// Hits name the numbers given here.
    pub fn new(things: impl Iterator<Item = (usize, &'a Placed)>) -> Self {
        Self { list: things.filter_map(|(i, p)| Some((i, p, p.bounds()?, p.place.inverse()))).collect() }
    }
    /// How far the first surface is that lies nearer than `reach`, and whose.
    pub fn first(&self, from: DVec3, way: DVec3, reach: f64) -> Option<(f64, usize)> {
        let mut best: Option<(f64, usize)> = None;
        for (i, p, bounds, back) in &self.list {
            let most = best.map_or(reach, |b| b.0);
            if !meets(bounds, from, way, most) {
                continue;
            }
            let (from, way) = (back.transform_point3(from), back.transform_vector3(way));
            let shells = p.shape.shells.iter().filter(|s| meets(&s.bounds, from, way, most)).map(|s| &s.body);
            for body in shells.chain([&p.shape.sheets]) {
                if let Some(h) = body.ray(from, way, 0., best.map_or(reach, |b| b.0)) {
                    best = Some((h.distance, *i));
                }
            }
        }
        best
    }
}
fn meets(b: &Bounds, from: DVec3, way: DVec3, most: f64) -> bool {
    // A ray along a face of the box gives NaN, which min and max discard.
    let (a, b) = ((b.min - from) / way, (b.max - from) / way);
    let enter = a.x.min(b.x).max(a.y.min(b.y)).max(a.z.min(b.z));
    let leave = a.x.max(b.x).min(a.y.max(b.y)).min(a.z.max(b.z));
    enter <= leave + 1e-9 && leave >= -1e-9 && enter <= most + 1e-9
}
