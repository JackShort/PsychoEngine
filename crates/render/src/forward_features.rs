//! Forward-stage specialization from resource declarations at connection.
//! A zero mask retains the complete runtime path. Frame values, momentary
//! visibility, uploaded mip counts and dynamic light lists never decide it.
use serde_json::{Value, json};
use world::{Project, illumination::Shadow};

const AIR_CELLS: u32 = 1;
const GROUND_TILES: u32 = 2;
const REFLECTION_BOXES: u32 = 4;
const LOCAL_DEPTH: u32 = 8;
const SKY_IMAGE: u32 = 16;
const LAMPS: u32 = 32;
const LAMP_SHAPES: u32 = 64;
const TRACED: u32 = 128;
const LIT: u32 = 256;
const STANDARD: u32 = 512;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ForwardFeatures(u32);
impl ForwardFeatures {
    pub fn raw_mask(self) -> u32 {
        self.0
    }
    #[cfg(test)]
    pub fn from_raw_mask(mask: u32) -> Self {
        Self(mask)
    }
    pub fn new(project: &Project, active_level: bool) -> Self {
        // Level projections replace terrain, lights and the environment
        // without rebuilding the forward pipelines. Check the active context
        // as well, since a projected project can omit the source catalog.
        if active_level || world::levels::config(project).is_some() {
            return Self::default();
        }
        let env = &project.game.environment;
        let mut absent = 0;
        // Weather, atmospheric scattering and cloud shadows stay in, as they
        // can change at any time.
        if env.atmosphere.as_ref().is_none_or(|a| a.volumes.is_empty()) {
            absent |= AIR_CELLS;
        }
        if project.game.terrain().surfaces.is_none() {
            absent |= GROUND_TILES;
        }
        if env.reflection_probes.is_empty() {
            absent |= REFLECTION_BOXES;
        }
        // Mirror Atlas::new. A mapped light can start dark and acquire a
        // depth slot later. Proxy and overridden lights still use live BVH
        // visibility with or without the depth-atlas branch.
        if !project
            .scene
            .entities
            .iter()
            .any(|e| e.components.light.as_ref().and_then(|l| l.shadow) == Some(Shadow::Map))
        {
            absent |= LOCAL_DEPTH;
        }
        if env.sky.is_none() {
            absent |= SKY_IMAGE;
        }
        let (lit, shaped) = lamps(project);
        absent |= if lit { 0 } else { LAMPS } | if shaped { 0 } else { LAMP_SHAPES };
        Self(absent)
    }
    /// Whether these programs light surfaces with lamps, and with rectangles,
    /// tubes and spheres.
    pub fn lamps(self) -> (bool, bool) {
        (self.0 & LAMPS == 0, self.0 & LAMP_SHAPES == 0)
    }
    pub fn with_lamps(self, lit: bool, shaped: bool) -> Self {
        Self(self.0 & !(if lit { LAMPS } else { 0 } | if shaped { LAMP_SHAPES } else { 0 }))
    }
    /// The profile is fixed at renderer construction. Drop Standard-only shader
    /// branches in Compact as well as triangle tracing, independent of quality settings.
    pub fn for_profile(self, compact: bool) -> Self {
        Self(if compact { self.0 | TRACED | STANDARD } else { self.0 })
    }
    /// What `other` has as well as what these have.
    pub fn union(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    /// For surfaces that bring their light with them. Their program leaves out
    /// all that lights a surface, and glass, skin and decals with it.
    pub fn unlit(self) -> Self {
        Self(self.0 | LIT)
    }

    pub fn constants(self) -> [(&'static str, f64); 1] {
        [("oe_forward_absent", self.0 as f64)]
    }

    /// Paths retained at pipeline creation, independent of current visibility.
    pub fn report(self) -> Value {
        json!({
            "volumeCells": self.0 & AIR_CELLS == 0,
            "terrainLayers": self.0 & GROUND_TILES == 0,
            "reflectionBoxes": self.0 & REFLECTION_BOXES == 0,
            "localShadowAtlas": self.0 & LOCAL_DEPTH == 0,
            "skyImage": self.0 & SKY_IMAGE == 0,
            "lamps": self.lamps().0,
            "lampShapes": self.lamps().1,
            "tracedModels": self.0 & TRACED == 0,
        })
    }
}

/// Whether a project has a lamp, and one with a shape. A script can give a lamp
/// a shape later, and a request can bring lamps for one picture: see `Needs` in
/// surfaces_later.rs.
fn lamps(project: &Project) -> (bool, bool) {
    fn see(c: &world::Components, found: &mut (bool, bool)) {
        if let Some(light) = &c.light {
            found.0 = true;
            found.1 |= light.source.is_some();
        }
    }
    fn walk(node: &world::PrefabTree, found: &mut (bool, bool)) {
        node.components.iter().for_each(|c| see(c, found));
        if node.overrides.keys().any(|k| k.contains("Light")) {
            *found = (true, true);
        }
        node.children.values().for_each(|child| walk(child, found));
    }
    let mut found = (false, false);
    let scene = &project.scene;
    scene.entities.iter().map(|e| &e.components).chain(scene.prefabs.values()).for_each(|c| see(c, &mut found));
    scene.prefab_trees.values().for_each(|tree| walk(tree, &mut found));
    let shots = project.game.play.iter().flat_map(|p| p.sequences.values()).filter_map(|s| s["shots"].as_array()).flatten();
    found.0 |= shots.into_iter().any(|shot| shot["lights"].as_object().is_some_and(|l| !l.is_empty()));
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty() -> Project {
        let mut p = world::fixtures::example();
        p.game.environment = Default::default();
        p.game.terrain = Some(Default::default());
        p.game.play = None;
        p.scene.entities.clear();
        p
    }

    #[test]
    fn classification_follows_allocations_even_when_invisible() {
        let mut p = empty();
        let mask = |p: &Project| ForwardFeatures::new(p, false).0;
        let dark = LAMPS | LAMP_SHAPES;
        assert_eq!(mask(&p), 31 | dark);
        p.game.environment.atmosphere = Some(
            serde_json::from_value(json!({
                "snow": 0.3, "lightning": 0.1, "volumes": []
            }))
            .unwrap(),
        );
        assert_eq!(mask(&p), 31 | dark);
        p.game
            .environment
            .atmosphere
            .as_mut()
            .unwrap()
            .volumes
            .push(world::climate::Volume {
                density: 0.,
                ..Default::default()
            });
        assert_eq!(mask(&p), 31 ^ AIR_CELLS | dark);
        p.game.terrain.as_mut().unwrap().surfaces = Some(
            serde_json::from_value(json!({
                "ground": {"material":"loam","meters":1.0}
            }))
            .unwrap(),
        );
        assert_eq!(mask(&p), REFLECTION_BOXES | LOCAL_DEPTH | SKY_IMAGE | dark);
        p.game.environment.reflection_probes.push(
            serde_json::from_value(json!({
                "id":"room","halfExtents":[1,2,3],"center":[1,2,3],"strength":0.0
            }))
            .unwrap(),
        );
        assert_eq!(mask(&p), LOCAL_DEPTH | SKY_IMAGE | dark);
        // A cutscene brings lamps too, but none with a shape.
        p.game.play = Some(
            serde_json::from_value(json!({
                "sequences":{"arrival":{"shots":[{"id":"a"},{"id":"b","lights":{"key":{"tracks":{}}}}]}}
            }))
            .unwrap(),
        );
        assert_eq!(mask(&p), LOCAL_DEPTH | SKY_IMAGE | LAMP_SHAPES);
        p.game.play = None;
        p.scene.entities = serde_json::from_value(json!([{
            "id":"lamp","name":"Lamp","components":{"Light":{
                "color":"#ffffff","lumens":0.0,"radius":6.0
            }}
        }]))
        .unwrap();
        assert_eq!(mask(&p), LOCAL_DEPTH | SKY_IMAGE | LAMP_SHAPES);
        // One that nothing has made yet counts as well.
        let mut bulb = p.scene.entities[0].components.clone();
        bulb.light.as_mut().unwrap().source = Some(world::illumination::Source::Sphere { radius: 0.1 });
        p.scene.prefabs.insert("bulb".into(), bulb);
        assert_eq!(mask(&p), LOCAL_DEPTH | SKY_IMAGE);
        p.scene.entities[0]
            .components
            .light
            .as_mut()
            .unwrap()
            .shadow = Some(Shadow::Map);
        assert_eq!(mask(&p), SKY_IMAGE);
        // A tint-only declaration still has a different sky branch.
        p.game.environment.sky = Some(Default::default());
        assert_eq!(mask(&p), 0);
        assert!(
            ForwardFeatures::new(&p, false)
                .report()
                .as_object()
                .unwrap()
                .values()
                .all(|v| v == true)
        );
    }

    #[test]
    fn scene_transitions_keep_future_resources() {
        let mut p = empty();
        assert_eq!(ForwardFeatures::new(&p, true).0, 0);
        p.game.play = Some(
            serde_json::from_value(json!({
                "levels":{"version":1,"initial":"field","scenes":{"field":{},"cave":{}}}
            }))
            .unwrap(),
        );
        assert_eq!(ForwardFeatures::new(&p, false).0, 0);
    }

    #[test]
    fn mask_matches_shader_flags() {
        let global = include_str!("shaders/global.wgsl");
        assert!(global.contains("override oe_forward_absent:u32=0u;"));
        for (name, bit) in [
            ("air_cells", AIR_CELLS),
            ("ground_tiles", GROUND_TILES),
            ("reflection_boxes", REFLECTION_BOXES),
            ("local_depth", LOCAL_DEPTH),
            ("sky_image", SKY_IMAGE),
            ("lamps", LAMPS),
            ("lamp_shapes", LAMP_SHAPES),
            ("traced", TRACED),
            ("standard", STANDARD),
        ] {
            assert!(global.contains(&format!("const oe_{name}:u32={bit}u;")));
        }
        assert_eq!(
            ForwardFeatures::new(&empty(), false).constants(),
            [("oe_forward_absent", 127.)]
        );
        // A running game can add lamps, and an edit anything.
        let dark = ForwardFeatures::new(&empty(), false);
        assert_eq!((dark.lamps(), dark.with_lamps(true, false).lamps()), ((false, false), (true, false)));
        assert_eq!(dark.union(ForwardFeatures(AIR_CELLS | LAMPS)).0, AIR_CELLS | LAMPS);
        // Levels change everything but the profile.
        let compact = ForwardFeatures::new(&empty(), true).for_profile(true);
        assert_eq!(compact.0, TRACED | STANDARD);
        assert_eq!(compact.with_lamps(true, true).0, TRACED | STANDARD);
        assert_eq!(compact.union(dark.for_profile(true)).0, TRACED | STANDARD);
        assert_eq!(compact.union(dark.for_profile(false)).0, 0);
        assert_eq!(ForwardFeatures::new(&empty(), true).for_profile(false).0, 0);
    }
}
