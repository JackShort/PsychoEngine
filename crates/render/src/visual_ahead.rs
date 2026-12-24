//! What a model that can break needs once it does. Until then the graphics
//! card knows nothing of its pieces, and to start asking for their detail at
//! the first hit would show their coarsest shape for a moment.
use super::Bounds;
use art::{Mat4, visual::Catalog};
use crate::rig::Sight;
use std::collections::{BTreeMap, BTreeSet};

struct Mesh {
    whole: Bounds,
    /// See `Group::pixels`.
    pixels: f32,
    /// Error and page of each whole level, finest first.
    levels: Vec<(f32, u32)>,
    roots: BTreeSet<u32>,
}
pub(super) struct Ahead {
    /// By the slot of a model of pieces.
    meshes: BTreeMap<usize, Vec<Mesh>>,
    /// Pages that would be drawn from if the models in view broke now. They
    /// come while there is free room, after all that is drawn already.
    pub(super) pages: BTreeSet<u32>,
}
impl Ahead {
    pub(super) fn new(catalog: &Catalog, breaks: &BTreeSet<usize>) -> Self {
        let mut meshes = BTreeMap::<_, Vec<_>>::new();
        for g in catalog.hierarchy.iter().filter(|g| breaks.contains(&(g.slot as usize)) && g.streams_roots()) {
            let roots = &g.nodes[..g.roots as usize];
            let mut whole = Bounds::default();
            for n in roots {
                whole.union(Bounds { lo: n.min.into(), hi: n.max.into() });
            }
            meshes.entry(g.slot as usize).or_default().push(Mesh {
                whole,
                pixels: g.pixels,
                levels: g.apex.iter().map(|a| (a.error, a.page)).collect(),
                roots: roots.iter().map(|n| n.geometry[0]).collect(),
            });
        }
        Self { meshes, pages: BTreeSet::new() }
    }
    /// The model in `slot` stands whole at `world`. Errors are projected as in
    /// `beyond` of refinement.wgsl, which is near enough here.
    pub(super) fn ask(&mut self, slot: usize, world: Mat4, sight: Sight<'_>) {
        let Some(meshes) = self.meshes.get(&slot) else { return };
        for m in meshes {
            let b = m.whole.transform(world);
            let (center, r) = (b.center(), b.radius());
            let view = sight.nearest(center, r);
            if !view.visible_box(b.lo, b.hi, 0.05) {
                continue;
            }
            let scale = crate::refinement::stretch(world) * view.px / (center.distance(view.eye) - r).max(0.05);
            let limit = 0.8 * m.pixels * if view.compact { 1.65 } else { 1. };
            match m.levels.iter().rev().find(|l| l.0 * scale < limit) {
                Some(&(_, 0)) => {}
                Some(&(_, page)) => {
                    self.pages.insert(page);
                }
                None => self.pages.extend(&m.roots),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rig::View;
    use art::{Vec3, refinement::{Apex, Group, Node}, vec3};

    #[test]
    fn a_model_that_can_break_asks_for_the_level_its_pieces_would_need() {
        let root = |page| Node { min: [-5.; 3], max: [5.; 3], geometry: [page, 0, 300], error: 0.02, ..Default::default() };
        let apex = [(42, 0.05), (43, 0.2), (0, 1.)].map(|(page, error)| Apex { page, first: 0, count: 30, error }).to_vec();
        let g = Group { slot: 3, nodes: vec![root(40), root(41)], roots: 2, pixels: 1.25, apex, ..Default::default() };
        let mut catalog = Catalog::default();
        catalog.hierarchy = vec![g.clone(), Group { slot: 4, ..g }];
        let mut a = Ahead::new(&catalog, &BTreeSet::from([3]));
        let view = View { eye: Vec3::ZERO, clip: Mat4::perspective_infinite_reverse_rh(1., 1.5, 0.1), px: 1000., compact: false };
        let mut at = |slot, z: f32| {
            a.pages.clear();
            a.ask(slot, Mat4::from_translation(vec3(0., 0., z)), Sight::from(&view));
            a.pages.iter().copied().collect::<Vec<_>>()
        };
        assert_eq!(at(3, -30.), [40, 41]);
        assert_eq!(at(3, -100.), [42]);
        assert_eq!(at(3, -400.), [43]);
        assert!(at(3, -2000.).is_empty(), "the last level is always there");
        assert!(at(3, 100.).is_empty(), "nothing behind the camera");
        assert!(at(4, -100.).is_empty(), "this one does not break");
    }
}
