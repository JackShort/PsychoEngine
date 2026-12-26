//! What differs between two states of a project whose objects only moved or look different.
//!
//! Such a change needs none of the shared work that a scene is made with, so a build can reuse all
//! but its world, and a running picture keeps its meshes, textures and light.
use crate::{Components, Entity, Project, Scene, Visual};
use std::collections::BTreeSet;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rearranged {
    /// Objects that differ themselves, in their place or in how they look.
    pub changed: BTreeSet<String>,
    /// Objects whose place is another one, or that hang on such an object.
    pub moved: BTreeSet<String>,
}
impl Rearranged {
    /// None if anything else changed as well.
    pub fn between(old: &Project, new: &Project) -> Option<Self> {
        let (was, now) = (&old.scene.entities, &new.scene.entities);
        if was.len() != now.len() || bare(old) != bare(new) {
            return None;
        }
        let mut found = Self::default();
        for (a, b) in was.iter().zip(now).filter(|(a, b)| a != b) {
            if !alike(a, b) {
                return None;
            }
            if a.components.transform != b.components.transform {
                found.moved.insert(b.id.clone());
            }
            found.changed.insert(b.id.clone());
        }
        if !found.moved.is_empty() {
            let carried = |e: &&Entity| {
                std::iter::successors(Some(*e), |e| new.by_id(e.parent.as_deref()?)).take(now.len()).any(|e| found.moved.contains(&e.id))
            };
            found.moved = now.iter().filter(carried).map(|e| e.id.clone()).collect();
        }
        Some(found)
    }
    /// Whether something that moved goes into the geometry or the light that all objects share.
    pub fn shares(&self, new: &Project) -> bool {
        let shared = |c: &Components| c.prop.is_some() || c.light.is_some() || c.clearing.is_some() || !c.plugin_data.is_empty();
        self.moved.iter().filter_map(|id| new.by_id(id)).any(|e| shared(&e.components))
    }
}
/// A project without its objects. An instance only says how its objects came about, and they are
/// in the scene themselves.
fn bare(p: &Project) -> Project {
    let scene = Scene { entities: vec![], instances: Default::default(), places: Default::default(), ..p.scene.clone() };
    Project { scene, ..p.clone() }
}
/// Whether two states of an object differ at most in its place and in how its surfaces look.
fn alike(a: &Entity, b: &Entity) -> bool {
    fn plain(v: &Visual) -> Visual {
        let d = Visual::default();
        Visual {
            translation: d.translation, rotation: d.rotation, scale: d.scale,
            color: d.color, roughness: d.roughness, metallic: d.metallic,
            parts: v.parts.iter().map(plain).collect(),
            ..v.clone()
        }
    }
    let bare = |e: &Entity| {
        let mut e = e.clone();
        e.components.transform = Default::default();
        e.components.visual = e.components.visual.as_ref().map(plain);
        e
    };
    bare(a) == bare(b)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn it_names_what_moved_with_all_that_hangs_on_it() {
        let mut old = crate::fixtures::example();
        old.scene.entities = serde_json::from_value(json!([
            {"id":"desk","name":"Desk","components":{"Transform":{},"Visual":{"kind":"box"}}},
            {"id":"lamp","name":"Lamp","parent":"desk","components":{"Transform":{},"Visual":{"kind":"box"}}},
            {"id":"bulb","name":"Bulb","parent":"lamp","components":{"Transform":{},"Light":{"color":"#ffffff","lumens":100,"radius":2}}},
            {"id":"crate","name":"Crate","components":{"Transform":{},"Visual":{"kind":"box"}}}
        ])).unwrap();
        let with = |id: &str, change: &dyn Fn(&mut Entity)| {
            let mut p = old.clone();
            change(p.scene.entities.iter_mut().find(|e| e.id == id).unwrap());
            Rearranged::between(&old, &p).map(|r| (r.shares(&p), r))
        };
        let names = |ids: &[&str]| ids.iter().map(|s| s.to_string()).collect::<BTreeSet<_>>();
        assert_eq!(Rearranged::between(&old, &old), Some(Rearranged::default()));
        let (shared, desk) = with("desk", &|e| e.components.transform.translation = [1., 0., 0.]).unwrap();
        assert_eq!((desk.changed, desk.moved), (names(&["desk"]), names(&["bulb", "desk", "lamp"])));
        assert!(shared, "a lamp shines on others");
        let (shared, look) = with("lamp", &|e| e.components.visual.as_mut().unwrap().color = "#ff0000".into()).unwrap();
        assert_eq!((look.changed, look.moved, shared), (names(&["lamp"]), names(&[]), false));
        assert!(!with("crate", &|e| e.components.transform.scale = [2.; 3]).unwrap().0);
        assert!(with("crate", &|e| e.name = "Box".into()).is_none());
        assert!(with("crate", &|e| e.components.visual.as_mut().unwrap().size = [2.; 3]).is_none());
        assert!(with("bulb", &|e| e.components.light.as_mut().unwrap().lumens = 5.).is_none());
        let mut fewer = old.clone();
        fewer.scene.entities.pop();
        assert_eq!(Rearranged::between(&old, &fewer), None);
    }
}
