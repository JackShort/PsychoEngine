//! Opt-in sealed geometry mode for authored model and prop placement.
//! Keep immutable triangles in local space and share them across instances.
//! Proxy mode remains the default for unbuilt scenes and existing films.
use super::*;
use glam::{DMat4, Mat4};
use std::collections::BTreeMap;

mod catalog;
mod face;
mod tree;

#[derive(Default)]
pub(super) struct Survey {
    trees: Vec<tree::Tree>,
    placements: Vec<Placement>,
    replaced: BTreeSet<String>,
    summary: Value,
}
struct Placement {
    id: String,
    world: DMat4,
    tree: usize,
}
impl Survey {
    pub fn covers(&self, id: &str) -> bool {
        self.replaced.contains(id)
    }
    pub fn summary(&self) -> &Value {
        &self.summary
    }
    pub fn contact<'a>(
        &'a self,
        a: DVec3,
        b: DVec3,
        radius: f64,
        ignore: Option<&str>,
        budget: &mut usize,
    ) -> Result<Option<(&'a str, f64)>> {
        let mut best = f64::INFINITY;
        let mut result = None;
        for p in &self.placements {
            if Some(p.id.as_str()) == ignore {
                continue;
            }
            let hit = self.trees[p.tree].contact(p.world, a, b, radius, best, budget)?;
            if hit < best {
                best = hit;
                result = Some((p.id.as_str(), hit));
            }
        }
        Ok(result)
    }
    pub fn measure(
        &self,
        start: DVec3,
        end: DVec3,
        near: &Plane,
        r: f64,
        mut record: impl FnMut(&str, Sweep),
        hits: &mut BTreeSet<String>,
    ) {
        for p in &self.placements {
            let (result, penetrating) = self.trees[p.tree].measure(p.world, start, end, near, r);
            record(&p.id, result);
            if penetrating {
                hits.insert(p.id.clone());
            }
        }
    }
    pub fn cast<'a>(
        &'a self,
        a: DVec3,
        b: DVec3,
        ignore: &str,
        stop: f64,
    ) -> Option<(&'a str, f64)> {
        let mut best = stop;
        let mut result = None;
        for p in &self.placements {
            if p.id == ignore {
                continue;
            }
            if let Some(t) = self.trees[p.tree].cast(p.world, a, b, best) {
                result = Some((p.id.as_str(), t));
                best = t;
            }
        }
        result
    }
}
