//! Objects that stand elsewhere than when their scene was made: those that a hand holds in the
//! editor, and those that a live change has placed anew.
//!
//! What nothing in a game moves is known to the traced scene and to the kept shadows as it was
//! when the scene was made. From its first move on, such an object is followed like one that the
//! game moves, which costs nothing while it rests.
use super::*;
use serde::Deserialize;
use std::collections::BTreeSet;

/// Where a hand holds an object, as its `Transform` in the project would say it. It lasts for one
/// picture, and nothing but the picture knows of it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct HeldPose {
    pub id: String,
    /// The model of an object that the project does not have yet. It shows if the scene has loaded
    /// this model for something else, and if the model has no skin.
    #[serde(default)]
    pub asset: Option<String>,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}
/// An object in a hand, and the roots that follow it. One that is new has a root of its own, which
/// stands behind those of the scene.
pub(super) struct Held {
    id: String,
    asset: Option<String>,
    roots: Vec<usize>,
}
/// New objects that a hand can show at once.
const MOST_NEW: usize = 32;

/// The place and the look that a tree of the traced scene starts with.
pub(super) struct Replaced {
    pub slot: usize,
    /// `None` where the first picture says it.
    pub world: Option<Mat4>,
    pub tint: Vec3,
    pub emission: f32,
}

/// An object that is in no project.
fn nobody() -> world::Entity {
    world::Entity { id: String::new(), name: String::new(), parent: None, tags: vec![], components: Default::default() }
}
/// The same object at another place.
fn at(entity: &world::Entity, there: world::Transform) -> world::Entity {
    let mut entity = entity.clone();
    entity.components.transform = there;
    entity
}
impl Root {
    /// Whether it can stand elsewhere than when its scene was made.
    pub(super) fn wanders(&self) -> bool {
        self.controller.is_some() || self.placed
    }
}
impl Planner {
    /// Draw these objects, and all that hangs on them, where a hand holds them.
    pub(super) fn hold(&mut self, p: &Project, manifest: &Manifest, held: &[HeldPose]) {
        if held.is_empty() && self.grasp.is_empty() {
            return;
        }
        if self.grasp.len() != held.len() || self.grasp.iter().zip(held).any(|(a, b)| a.id != b.id || a.asset != b.asset) {
            self.let_go();
            for h in held {
                let roots = match &h.asset {
                    Some(asset) => self.add(p, manifest, asset).into_iter().collect(),
                    None => {
                        let above = |r: &Root| std::iter::successors(p.by_id(&r.id), |e| p.by_id(e.parent.as_deref()?)).take(p.scene.entities.len()).any(|e| e.id == h.id);
                        self.roots.iter().enumerate().filter(|(_, r)| r.home.is_none() && above(r)).map(|(i, _)| i).collect()
                    }
                };
                self.grasp.push(Held { id: h.id.clone(), asset: h.asset.clone(), roots });
            }
        }
        for (h, held) in held.iter().zip(&self.grasp) {
            let there = world::Transform { translation: h.translation, rotation: h.rotation, scale: h.scale };
            let shift = match p.by_id(&h.id).filter(|_| h.asset.is_none()) {
                Some(entity) => art::scene::entity_matrix(p, &at(entity, there)) * art::scene::entity_matrix(p, entity).inverse(),
                None => art::scene::entity_matrix(p, &at(&nobody(), there)),
            };
            if !shift.is_finite() {
                continue;
            }
            for &i in &held.roots {
                if let Some(prop) = self.props.get_mut(i) { *prop = None; }
                let root = &mut self.roots[i];
                root.hand = Some(Box::new(shift * root.fallback));
                root.placed = true;
            }
        }
    }
    /// An actor that shows a model of the scene once more. It counts for no light and no ray.
    fn add(&mut self, p: &Project, manifest: &Manifest, asset: &str) -> Option<usize> {
        let new = self.guests();
        // The cells of a streamed world number their own roots behind those of the scene.
        if new >= MOST_NEW || self.roots.len() - new > self.cells.shared || world::levels::stream::enabled(p) {
            return None;
        }
        let slot = manifest.visuals.models.iter().position(|m| m.source == asset && m.page.is_none() && m.rig.skins.is_empty())?;
        let mut entity = nobody();
        entity.components.visual = Some(Visual { kind: "model".into(), asset: Some(asset.into()), gi: false, ..Default::default() });
        let tag = 2000 + p.scene.entities.len() + new;
        let mut root = Root::of(p, &entity, tag as u32, manifest, &Default::default(), &mut |_| Some(slot as u32)).ok()?;
        root.rigged = root.has_rig(&manifest.visuals);
        self.roots.push(root);
        Some(self.roots.len() - 1)
    }
    /// How many roots at the end of the list are only in a hand.
    pub(super) fn guests(&self) -> usize {
        self.grasp.iter().filter(|h| h.asset.is_some()).map(|h| h.roots.len()).sum()
    }
    fn let_go(&mut self) {
        self.roots.truncate(self.roots.len() - self.guests());
        for i in std::mem::take(&mut self.grasp).into_iter().filter(|h| h.asset.is_none()).flat_map(|h| h.roots) {
            self.roots[i].hand = None;
        }
    }
    /// The parts of a run of instances that show the scene itself. A hand has to see what is
    /// behind the new object that it holds.
    pub(super) fn own(&self, run: Range<u32>) -> Vec<Range<u32>> {
        let guests = self.guests();
        if guests == 0 {
            return vec![run];
        }
        let first = self.roots[self.roots.len() - guests].tag;
        let own = |i: &u32| self.instances[*i as usize].meta[0] & 0x00ff_ffff < first;
        run.collect::<Vec<_>>().chunk_by(|a, b| own(a) == own(b)).filter(|c| own(&c[0])).map(|c| c[0]..c[c.len() - 1] + 1).collect()
    }

    /// Take over the places and the colours that `ids` have in `p`, and keep all else as it is.
    /// `None`, and nothing done, if one of them takes a new scene.
    pub(super) fn rearrange(&mut self, p: &Project, manifest: &Manifest, ids: &BTreeSet<String>) -> Result<Option<Vec<Replaced>>, String> {
        if self.origin != Vec3::ZERO || self.roots.len() - self.guests() > self.cells.shared || manifest.visuals.light.is_some() {
            return Ok(None);
        }
        let screens: BTreeMap<&str, u32> = self.rtt_slots.iter().map(|(id, slot)| (id.as_str(), *slot)).collect();
        let mut fresh = vec![];
        for (i, root) in self.roots.iter().enumerate().filter(|(_, r)| ids.contains(&r.id)) {
            let index = (root.tag as usize).wrapping_sub(2000);
            let Some(entity) = p.scene.entities.get(index).filter(|e| e.id == root.id) else { return Ok(None) };
            if entity.components.visual.is_none() {
                return Ok(None);
            }
            let mut slots = root.parts.iter().map(|p| p.slot as u32);
            let new = Root::of(p, entity, root.tag, manifest, &screens, &mut |_| slots.next())?;
            let same = |a: &Part, b: &Part| {
                a.slot == b.slot && a.form == b.form && a.gi == b.gi && a.section_mask == b.section_mask
                    && a.override_layer == b.override_layer && a.finish.color[3] == b.finish.color[3]
            };
            if new.controller != root.controller || new.visible != root.visible || new.parts.len() != root.parts.len()
                || !root.parts.iter().zip(&new.parts).all(|(a, b)| same(a, b))
                || self.pres_sim.moves_root(i) || self.pres_sim.needs_pose(i)
            {
                return Ok(None);
            }
            fresh.push((i, new));
        }
        self.let_go();
        let mut told = vec![];
        for (i, new) in fresh {
            if let Some(prop) = self.props.get_mut(i) { *prop = None; }
            let root = &mut self.roots[i];
            (root.relative, root.fallback, root.last_parent) = (new.relative, new.fallback, new.fallback);
            (root.look, root.dress, root.beat) = (None, None, Default::default());
            root.placed = true;
            for (part, new) in root.parts.iter_mut().zip(new.parts) {
                part.local = new.local;
                part.finish = new.finish;
                part.explicit_roughness = new.explicit_roughness;
                part.explicit_metallic = new.explicit_metallic;
                part.piece_materials = new.piece_materials;
                part.paints = Default::default();
                (part.rest, part.held, part.told, part.broken_told) = (None, None, None, None);
                part.stamped = false;
                // It has not come from where it was, so it leaves no trace on its way.
                part.drawn = false;
                let tint = traced::instance_tint(part, Vec3::ONE);
                let world = root.fallback * part.local;
                told.extend(part.trees.iter().map(|tree| Replaced {
                    slot: tree.slot,
                    world: (!part.on_nodes).then_some(world),
                    tint,
                    emission: part.emission,
                }));
            }
        }
        Ok(Some(told))
    }
}
impl Visuals {
    /// See `Planner::hold`.
    pub(crate) fn hold(&mut self, project: &Project, manifest: &Manifest, held: &[HeldPose]) {
        self.planner.hold(project, manifest, held);
    }
    /// See `Planner::rearrange`. Returns whether it was done.
    pub(crate) fn rearrange(&mut self, project: &Project, manifest: &Manifest, ids: &BTreeSet<String>) -> Result<bool, String> {
        let Some(told) = self.planner.rearrange(project, manifest, ids)? else { return Ok(false) };
        // The next picture tells the traced scene. This is for one that is assembled anew.
        for new in told {
            if let Some(instance) = self.traced.instances.get_mut(new.slot) {
                instance.world = new.world.unwrap_or(instance.world);
                (instance.tint, instance.emission) = (new.tint, new.emission);
            }
        }
        Ok(true)
    }
}
