//! Points that were meant to be one.
use super::Mesh;
use glam::{IVec3, Vec3};
use std::collections::HashMap;

/// Of the size of a mesh. Rounding in files stays far below, and nothing that
/// can be seen is that small.
const NEAR: f32 = 2e-6;

impl Mesh {
    /// Put points in one place that rounding moved apart. Files often have
    /// such a gap at a texture seam and at the poles of a sphere, and without
    /// this the surface would be open there.
    pub fn snapped(mut self) -> Self {
        let near = self.bounds().map_or(0., |b| b.size().length() as f32) * NEAR;
        if near <= 0. {
            return self;
        }
        // The points of a cell twice as wide as the gap, and of those around.
        let cell = |p: Vec3| (p / (near * 2.)).round().as_ivec3();
        let mut seen: HashMap<IVec3, Vec<Vec3>> = HashMap::new();
        for p in &mut self.positions {
            let at = cell(*p);
            let around = (0..27).map(|k| at.saturating_add(IVec3::new(k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1)));
            let known = around.filter_map(|c| seen.get(&c)).flatten().copied().filter(|q| q.distance(*p) <= near).min_by(|a, b| a.distance(*p).total_cmp(&b.distance(*p)));
            match known {
                Some(q) => *p = q,
                None => seen.entry(at).or_default().push(*p),
            }
        }
        self
    }
}
