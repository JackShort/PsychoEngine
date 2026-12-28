//! The pipelines that only some scenes draw with.
//!
//! Each holds a large share of the lighting shader, and a browser with an
//! empty shader cache needs most of a minute of processor time for every one.
//! `opening` finds those a world's own models can ask for, which compile before
//! the first frame. The rest compile behind the game, one at a time. A draw
//! that needs one sooner creates it on the spot, so no picture lacks it.
use crate::visual::{Program, Visuals};
use art::scene::Manifest;
use world::{Project, Visual, shading::Family};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Kind {
    /// The forward programs of opaque models.
    Solid,
    Deep,
    Living,
    Hair,
    Coat,
    /// See-through models: those that the plain program would draw if they were
    /// opaque, the others, and all of the first-person pass.
    Sheer,
    Blend,
    ViewmodelBlend,
    /// The visibility buffer's shading, for clustered models.
    Resolve,
    /// Every pass of the volumetric clouds.
    Clouds,
    /// Streamed ground under lamps.
    LitGround,
    /// The compute passes of simulated cloth and hair.
    Cloth,
}
#[cfg(test)]
thread_local! {
    /// Draws every see-through piece with the full program, for a test that
    /// compares the two.
    pub(crate) static ONE_BLEND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}
#[cfg(test)]
fn one_blend() -> bool {
    ONE_BLEND.get()
}
#[cfg(not(test))]
const fn one_blend() -> bool {
    false
}
impl Kind {
    pub const ALL: [Self; 12] =
        [Self::Solid, Self::Deep, Self::Living, Self::Hair, Self::Coat, Self::Sheer, Self::Blend, Self::ViewmodelBlend, Self::Resolve, Self::Clouds, Self::LitGround, Self::Cloth];
    /// The forward programs with their pipelines, in drawing order.
    pub const OPAQUE: [(Program, Self); 5] = [
        (Program::Plain, Self::Solid),
        (Program::Deep, Self::Deep),
        (Program::Living, Self::Living),
        (Program::Hair, Self::Hair),
        (Program::Coat, Self::Coat),
    ];
    fn of(program: Program) -> Self {
        Self::OPAQUE[program as usize].1
    }
    /// What draws a see-through piece that this program would draw opaque.
    pub fn blended(program: Program) -> Self {
        if program == Program::Plain && !one_blend() { Self::Sheer } else { Self::Blend }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Kinds(u16);
impl Kinds {
    pub const ALL: Self = Self(u16::MAX >> (16 - Kind::ALL.len()));
    /// The pipelines that draw models.
    pub const MODELS: Self = Self((1 << Kind::Clouds as u8) - 1);
    pub fn one(kind: Kind) -> Self {
        Self(1 << kind as u8)
    }
    pub fn add(&mut self, kind: Kind, when: bool) {
        if when {
            *self = self.union(Self::one(kind));
        }
    }
    pub fn has(self, kind: Kind) -> bool {
        self.0 & (1 << kind as u8) != 0
    }
    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
    pub fn shared(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
    /// As one number, for a host that keeps them.
    pub fn bits(self) -> u16 {
        self.0
    }
    pub fn from_bits(bits: u16) -> Self {
        Self(bits)
    }
    pub fn iter(self) -> impl Iterator<Item = Kind> {
        Kind::ALL.into_iter().filter(move |&k| self.has(k))
    }
}

/// What the models of a world draw with as their files describe them.
pub fn opening(manifest: &Manifest, project: &Project) -> Kinds {
    let mut kinds = Kinds::default();
    if manifest.visuals.is_empty() {
        return kinds;
    }
    let relief = |slot: Option<u32>| slot.is_some_and(|s| manifest.materials.iter().any(|m| m.slot == s && m.relief.is_some()));
    let any_relief = manifest.materials.iter().any(|m| m.relief.is_some());
    let mut add = |family: Family, blend: bool, relief: bool, coat: bool| {
        // Glass and blended pieces draw after the opaque ones.
        let blend = blend || family == Family::Glass;
        let program = Program::of(family as usize, relief, coat);
        kinds.add(if blend { Kind::blended(program) } else { Kind::of(program) }, true);
    };
    for piece in manifest.visuals.models.iter().flat_map(|m| &m.pieces) {
        let look = &piece.material;
        add(look.shading.map_or(Family::Standard, |s| s.family), look.blend, relief(look.texture), look.shading.is_some_and(|s| s.coated()));
    }
    // An entity can give its parts another shading, opacity or material.
    // A driven animated actor can also fade out mid-flight even when every part
    // starts opaque: prewarm the exact built-in transparent pass for its
    // non-custom visible pieces so its first fade never stalls on pipeline compile.
    let mut held = false;
    let mut fading_held = false;
    for entity in &project.scene.entities {
        let Some(root) = entity.components.visual.as_ref() else { continue };
        let entity_animated = entity.components.driver.is_some() && has_any_clip(root);
        let mut stack: Vec<(&Visual, bool, bool, f32)> = vec![(root, false, false, 1.0)];
        while let Some((part, parent_held, parent_shadow_only, parent_opacity)) = stack.pop() {
            let part_held = parent_held || part.viewmodel;
            let part_shadow_only = parent_shadow_only || part.shadow_only;
            let part_opacity = parent_opacity * part.opacity;
            held |= part_held;
            for child in &part.parts {
                stack.push((child, part_held, part_shadow_only, part_opacity));
            }
            if let Some(shading) = part.shading {
                add(shading.family, false, false, shading.coated());
            }
            if part.opacity < 1. {
                add(Family::Standard, true, false, false);
            }
            if part.material.is_some() && any_relief {
                add(Family::Standard, false, true, false);
            }
            if part_shadow_only || !part.visible || !(entity_animated || part_opacity < 0.9999) {
                continue;
            }
            if part.kind == "group" {
                continue;
            }
            let part_layer_relief = part
                .material
                .as_deref()
                .filter(|id| world::materials::resolve(project, id).is_none())
                .is_some_and(|id| manifest.materials.iter().any(|m| m.id == id && m.relief.is_some()));
            let source = part.asset.as_deref().unwrap_or(&part.kind);
            if let Some(model) = manifest.visuals.models.iter().find(|m| m.source == source) {
                for (piece_idx, piece) in model.pieces.iter().enumerate() {
                    let slot_key = piece_idx.to_string();
                    let override_id = part
                        .materials
                        .get(&slot_key)
                        .map(String::as_str)
                        .or_else(|| {
                            piece
                                .material_name
                                .as_deref()
                                .and_then(|name| part.materials.get(name).map(String::as_str))
                        })
                        .or(part.material.as_deref());
                    if override_id.is_some_and(|id| {
                        world::materials::resolve(project, id).is_some_and(|r| r.is_programmable())
                    }) {
                        continue;
                    }
                    let override_relief = override_id
                        .filter(|id| world::materials::resolve(project, id).is_none())
                        .is_some_and(|id| manifest.materials.iter().any(|m| m.id == id && m.relief.is_some()));
                    let shading = part.shading.or(piece.material.shading);
                    let family = shading.map_or(Family::Standard, |s| s.family);
                    let has_relief = override_relief || part_layer_relief || relief(piece.material.texture);
                    let coated = shading.is_some_and(|s| s.coated());
                    if part_held {
                        fading_held = true;
                    } else {
                        add(family, true, has_relief, coated);
                    }
                }
            } else if !part.material.as_deref().is_some_and(|id| {
                world::materials::resolve(project, id).is_some_and(|r| r.is_programmable())
            }) {
                let family = part.shading.map_or(Family::Standard, |s| s.family);
                let coated = part.shading.is_some_and(|s| s.coated());
                if part_held {
                    fading_held = true;
                } else {
                    add(family, true, part_layer_relief, coated);
                }
            }
        }
    }
    kinds.add(Kind::ViewmodelBlend, fading_held || (held && (kinds.has(Kind::Sheer) || kinds.has(Kind::Blend))));
    kinds.add(Kind::Resolve, !manifest.visuals.hierarchy.is_empty());
    kinds
}

fn has_any_clip(visual: &Visual) -> bool {
    visual.clip.is_some() || visual.parts.iter().any(has_any_clip)
}

impl Visuals {
    /// What the last `update` draws with. Every view of a frame shares it.
    pub fn kinds(&self, resolve: bool) -> Kinds {
        let mut kinds = Kinds::default();
        for (program, kind) in Kind::OPAQUE {
            kinds.add(kind, self.draws(program) || self.uses_viewmodel(program));
        }
        for draw in self.transparent_draws_slice() {
            kinds.add(Kind::blended(draw.program), true);
        }
        kinds.add(Kind::ViewmodelBlend, self.has_viewmodel_transparent());
        kinds.add(Kind::Resolve, resolve);
        kinds
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_world_opens_with_the_pipelines_its_models_ask_for() {
        let piece = |family: Option<&str>, blend: bool, texture: Option<u32>| {
            let mut material = serde_json::json!({"blend":blend,"texture":texture});
            if let Some(family) = family {
                material["shading"] = serde_json::json!({"family":family});
            }
            serde_json::json!({"first":0,"count":3,"min":[0,0,0],"max":[1,1,1],"material":material})
        };
        let project: Project = world::fixtures::example();
        let kinds = |pieces: Vec<serde_json::Value>| {
            let mut manifest = Manifest::default();
            manifest.materials = serde_json::from_value(serde_json::json!([
                {"slot":3,"id":"tile","flags":0,"reliefMap":4},{"slot":4,"id":"height","flags":0},{"slot":5,"id":"flat","flags":0}
            ]))
            .unwrap();
            let mut model = art::visual::Model::default();
            model.pieces = pieces.into_iter().map(|p| serde_json::from_value(p).unwrap()).collect();
            manifest.visuals.models.push(model);
            opening(&manifest, &project).iter().collect::<Vec<_>>()
        };
        assert_eq!(opening(&Manifest::default(), &project), Kinds::default());
        assert_eq!(kinds(vec![piece(None, false, Some(5))]), [Kind::Solid]);
        assert_eq!(kinds(vec![piece(None, false, Some(3))]), [Kind::Deep]);
        assert_eq!(kinds(vec![piece(Some("eye"), false, None)]), [Kind::Deep]);
        assert_eq!(kinds(vec![piece(Some("skin"), false, None), piece(None, false, None)]), [Kind::Solid, Kind::Living]);
        assert_eq!(kinds(vec![piece(Some("hair"), false, None), piece(Some("skin"), false, None)]), [Kind::Living, Kind::Hair]);
        assert_eq!(kinds(vec![piece(Some("clearcoat"), false, None), piece(None, false, None)]), [Kind::Solid, Kind::Coat]);
        assert_eq!(kinds(vec![piece(Some("clearcoat"), false, Some(3))]), [Kind::Deep]);
        assert_eq!(kinds(vec![piece(Some("glass"), false, None), piece(None, true, None)]), [Kind::Sheer]);
        assert_eq!(kinds(vec![piece(Some("clearcoat"), true, None)]), [Kind::Blend]);
        assert_eq!(kinds(vec![piece(Some("hair"), true, None)]), [Kind::Blend]);
    }

    #[test]
    fn sets_of_kinds_combine() {
        let mut a = Kinds::default();
        a.add(Kind::Blend, true);
        a.add(Kind::Clouds, true);
        a.add(Kind::Solid, false);
        assert_eq!(a.iter().collect::<Vec<_>>(), [Kind::Blend, Kind::Clouds]);
        assert_eq!(Kinds::ALL.iter().count(), Kind::ALL.len());
        assert!(Kinds::from_bits(Kinds::ALL.bits()).has(Kind::Cloth));
        assert_eq!(Kinds::MODELS.iter().last(), Some(Kind::Resolve));
        assert!(a.without(Kinds::ALL).is_empty());
        assert_eq!(a.union(Kinds::MODELS).without(Kinds::MODELS).iter().collect::<Vec<_>>(), [Kind::Clouds]);
    }

    #[test]
    fn driven_animated_actors_prewarm_builtin_fade_kinds_without_widening_static_or_custom() {
        let piece = |family: Option<&str>, name: Option<&str>| {
            let mut material = serde_json::json!({"blend":false});
            if let Some(family) = family {
                material["shading"] = serde_json::json!({"family":family});
            }
            let mut value = serde_json::json!({"first":0,"count":3,"min":[0,0,0],"max":[1,1,1],"material":material});
            if let Some(name) = name {
                value["materialName"] = serde_json::json!(name);
            }
            serde_json::from_value::<art::visual::Piece>(value).unwrap()
        };

        let mut manifest = Manifest::default();
        let mut unit = art::visual::Model::default();
        unit.source = "soldier".into();
        unit.pieces = vec![piece(None, Some("armor")), piece(Some("skin"), Some("face"))];
        manifest.visuals.models.push(unit);

        let mut project = world::fixtures::example();
        project.materials.clear();
        project.material_instances.clear();
        project.materials.insert(
            "custom_armor".into(),
            world::materials::MaterialAsset {
                surface: Some("return oe_surface(p);".into()),
                ..Default::default()
            },
        );
        let mut actor = project.scene.entities[0].clone();
        actor.components.driver = None;
        actor.components.visual = Some(Visual {
            kind: "model".into(),
            asset: Some("soldier".into()),
            clip: Some("idle".into()),
            ..Default::default()
        });
        project.scene.entities = vec![actor.clone()];

        // Static (non-driven) opaque actor does NOT prewarm transparent fade passes.
        let static_kinds = opening(&manifest, &project);
        assert!(static_kinds.has(Kind::Solid) && static_kinds.has(Kind::Living));
        assert!(!static_kinds.has(Kind::Sheer) && !static_kinds.has(Kind::Blend));

        // Driven actor without any clip does NOT prewarm transparent fade passes.
        actor.components.driver = Some(Default::default());
        actor.components.visual.as_mut().unwrap().clip = None;
        project.scene.entities = vec![actor.clone()];
        let unclipped = opening(&manifest, &project);
        assert!(!unclipped.has(Kind::Sheer) && !unclipped.has(Kind::Blend));

        // Driven actor with clip on a child part prewarms Sheer (plain) + Blend (skin).
        let child_clip = Visual {
            kind: "group".into(),
            clip: Some("walk".into()),
            ..Default::default()
        };
        actor.components.visual.as_mut().unwrap().parts = vec![child_clip];
        project.scene.entities = vec![actor.clone()];
        let driven_kinds = opening(&manifest, &project);
        assert!(driven_kinds.has(Kind::Sheer) && driven_kinds.has(Kind::Blend));

        // Overriding piece 0 with a programmable custom master leaves only Blend (piece 1).
        actor.components.visual.as_mut().unwrap().materials.insert("0".into(), "custom_armor".into());
        project.scene.entities = vec![actor.clone()];
        let partial_custom = opening(&manifest, &project);
        assert!(!partial_custom.has(Kind::Sheer) && partial_custom.has(Kind::Blend));

        // Shadow-only animated actor does NOT prewarm built-in transparent passes.
        actor.components.visual.as_mut().unwrap().shadow_only = true;
        project.scene.entities = vec![actor.clone()];
        let shadow_kinds = opening(&manifest, &project);
        assert!(!shadow_kinds.has(Kind::Sheer) && !shadow_kinds.has(Kind::Blend));

        // Driven animated viewmodel prewarms ViewmodelBlend instead of world Sheer/Blend.
        let v = actor.components.visual.as_mut().unwrap();
        v.shadow_only = false;
        v.viewmodel = true;
        project.scene.entities = vec![actor];
        let vm_kinds = opening(&manifest, &project);
        assert!(vm_kinds.has(Kind::ViewmodelBlend));
        assert!(!vm_kinds.has(Kind::Sheer) && !vm_kinds.has(Kind::Blend));
    }
}
