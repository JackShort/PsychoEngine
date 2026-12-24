//! The level a placed model belongs to: the ground it stands on there, and the
//! lists that keep its bodies together.
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use world::{
    Project, Terrain,
    levels::{self, Layout, cells, stream},
    terrain_surface,
};

/// Whose the bodies are.
#[derive(Debug, PartialEq)]
enum Owner {
    /// The opening level, or no levels at all. Nothing has to be written.
    Opening,
    Shared,
    Level(String),
}
enum Ground {
    One(Box<Terrain>),
    /// The cells of a streamed world, and the one that positions count from.
    Cells { world: Box<stream::World>, start: cells::Cell, seen: RefCell<BTreeMap<cells::Cell, Terrain>> },
}
pub struct Level {
    name: String,
    owner: Owner,
    ground: Ground,
}

impl Level {
    /// The level of the entity `name`, or the one a new entity comes to.
    pub fn of(p: &Project, name: &str) -> Self {
        Self::find(p, name).unwrap_or_else(|| Self { name: name.into(), owner: Owner::Opening, ground: Ground::One(Box::new(p.game.terrain().clone())) })
    }
    /// The player drives `name`. The world has to load where the car goes.
    pub fn follow(&self, play: &mut Value, name: &str, notices: &mut Vec<String>) {
        if !self.streamed() {
            return;
        }
        let cells = &mut play["levels"]["cells"];
        if cells["focus"] == name || holds(&cells["stream"]["focus"], name) {
            return;
        }
        // Without a focus the camera decides, and it follows the car.
        if let Some(first) = cells["focus"].as_str().map(str::to_owned) {
            add(&mut cells["stream"]["focus"], name);
            notices.push(format!("The world now loads around `{name}` as well as `{first}`. If the player only drives, set `levels.cells.focus` to `{name}`, so that the frame goes with the car."));
        }
    }
    fn find(p: &Project, name: &str) -> Option<Self> {
        let c = levels::config(p)?;
        // A new entity is in no list yet.
        let root = p.by_id(name);
        let listed = |level: &str| {
            c.scenes.get(level).zip(root).is_some_and(|(s, e)| s.roots.contains(&e.id) || e.tags.iter().any(|t| s.tags.contains(t)))
        };
        let owner = match root {
            Some(e) if c.shared.contains(&e.id) => Owner::Shared,
            Some(_) => c.scenes.keys().find(|k| listed(k)).map_or(Owner::Opening, |k| Owner::Level(k.clone())),
            None => Owner::Opening,
        };
        let level = if let Owner::Level(k) = &owner { k } else { &c.initial };
        let ground = if stream::enabled(p) {
            let world = stream::World::new(Arc::new(p.clone())).ok()?;
            Ground::Cells { start: world.cell(level)?, world: Box::new(world), seen: RefCell::default() }
        } else {
            let terrain = Layout::new(p, c).ok()?.project(p, c, level).ok()?.game.terrain().clone();
            Ground::One(Box::new(terrain))
        };
        Some(Self { name: name.into(), owner, ground })
    }
    /// The ground at a place, as the running game has it.
    pub fn height(&self, x: f32, z: f32) -> f32 {
        match &self.ground {
            Ground::One(t) => t.height(x, z),
            Ground::Cells { world, start, seen } => {
                let Ok(at) = cells::Address::new(*start, [x, 0., z], world.size()) else { return 0. };
                let mut seen = seen.borrow_mut();
                if !seen.contains_key(&at.cell) {
                    let Ok(t) = world.ground(at.cell, 1) else { return 0. };
                    seen.insert(at.cell, t);
                }
                seen[&at.cell].height(at.local[0], at.local[2])
            }
        }
    }
    pub fn under(&self, at: glam::DVec3) -> f64 {
        f64::from(self.height(at.x as f32, at.z as f32))
    }
    /// The terrain of the `terrain` plugin at a place: the surfaces one can
    /// stand on, from the lowest up. They are meshes over the ground that the
    /// game counts heights from, so each is told as its height above that.
    pub fn floors(&self, p: &Project, x: f32, z: f32) -> Vec<f32> {
        if !terrain_surface::has_mesh_terrain(p) {
            return vec![];
        }
        let ground = self.height(x, z);
        terrain_surface::sample_column(p, x, z).iter().filter(|s| s.normal[1] > 0.).map(|s| s.point[1] - ground).collect()
    }
    /// No ground at all, only what the scene has.
    pub fn empty(&self) -> bool {
        matches!(&self.ground, Ground::One(t) if t.form == world::Landform::Void)
    }
    pub fn streamed(&self) -> bool {
        matches!(self.ground, Ground::Cells { .. })
    }
    /// Enter the bodies of a model that has several, or that drives, in the
    /// lists of `play`, and take out what is `gone`. `bodies` are roots.
    pub fn enlist(&self, play: &mut Value, bodies: &BTreeSet<String>, gone: impl Fn(&str) -> bool, notices: &mut Vec<String>) {
        if !play["levels"].is_object() {
            return;
        }
        let levels = &mut play["levels"];
        keep(&mut levels["shared"], &gone);
        for (_, scene) in levels["scenes"].as_object_mut().into_iter().flatten() {
            keep(&mut scene["roots"], &gone);
        }
        // The cells of a streamed world come and go on their own, and a joint
        // cannot hold on to a body that left.
        let list = if self.streamed() && self.owner == Owner::Opening {
            if bodies.iter().any(|b| !holds(&levels["shared"], b)) {
                notices.push("In a streamed world, joints and cars need bodies that never leave, so they are in `levels.shared` now.".into());
            }
            &mut levels["shared"]
        } else {
            match &self.owner {
                Owner::Opening => return,
                Owner::Shared => &mut levels["shared"],
                Owner::Level(k) => &mut levels["scenes"][k]["roots"],
            }
        };
        for b in bodies {
            // A tag may have put the model where it is.
            if !holds(list, b) && !(*b == self.name && matches!(self.owner, Owner::Level(_))) {
                add(list, b);
            }
        }
    }
}
fn holds(list: &Value, id: &str) -> bool {
    list.as_array().is_some_and(|l| l.iter().any(|x| x == id))
}
fn add(list: &mut Value, id: &str) {
    if !list.is_array() {
        *list = json!([]);
    }
    if let Some(list) = list.as_array_mut() {
        list.push(json!(id));
    }
}
fn keep(list: &mut Value, gone: impl Fn(&str) -> bool) {
    if let Some(list) = list.as_array_mut() {
        list.retain(|x| !x.as_str().is_some_and(&gone));
    }
}
