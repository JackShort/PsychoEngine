//! Portable object geometry. A Visual is local to its owning entity. Parts can be
//! nested without adding gameplay entities, IDs, rigid bodies or script state.
use crate::{Project, Result, valid_color};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Maximum byte length of an animation clip name across visuals, rigs,
/// animation graphs, dynamic presentations, and network views.
pub const MAX_CLIP_NAME: usize = 512;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct Visual {
    pub kind: String,
    #[serde(skip_serializing_if = "unit3")]
    pub size: [f32; 3],
    #[serde(skip_serializing_if = "zero3")]
    pub translation: [f32; 3],
    #[serde(skip_serializing_if = "identity")]
    pub rotation: [f32; 4],
    #[serde(skip_serializing_if = "unit3")]
    pub scale: [f32; 3],
    #[serde(skip_serializing_if = "white", alias = "tint")]
    pub color: String,
    #[serde(skip_serializing_if = "default_roughness")]
    pub roughness: f32,
    #[serde(skip_serializing_if = "zero")]
    pub metallic: f32,
    /// Optional rain wetness response multiplier in `[0, 1]`. Overrides imported piece materials when set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wetness: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shading: Option<crate::shading::Shading>,
    #[serde(skip_serializing_if = "zero")]
    pub emission: f32,
    #[serde(skip_serializing_if = "one")]
    pub opacity: f32,
    #[serde(skip_serializing_if = "yes")]
    pub casts_shadow: bool,
    /// Cast shadows without appearing in any view or in bounce light. Inherited by nested `parts`.
    #[serde(skip_serializing_if = "no")]
    pub shadow_only: bool,
    /// Let projected decals paint this geometry. Turn it off for whatever moves over marked
    /// ground, so that a footprint or a scorch mark does not climb its feet. Inherited by nested `parts`.
    #[serde(skip_serializing_if = "yes")]
    pub receives_decals: bool,
    /// Metres added to the distance by which see-through pieces are sorted. Below 0 it draws later,
    /// over things that stand nearer. Adds up through nested `parts`.
    #[serde(skip_serializing_if = "zero")]
    pub sort_offset: f32,
    #[serde(skip_serializing_if = "yes")]
    pub gi: bool,
    #[serde(skip_serializing_if = "yes")]
    pub visible: bool,
    /// Render in the dedicated first-person viewmodel pass (independent FOV, tight near clip,
    /// and isolated depth so held equipment never clips into world walls). Inherited by nested `parts`.
    #[serde(skip_serializing_if = "no")]
    pub viewmodel: bool,
    /// Allow a `viewmodel` piece to cast world shadows. Disabled by default so first-person
    /// arms and weapons do not cast severed-arm shadows unless explicitly opted in.
    #[serde(skip_serializing_if = "no")]
    pub viewmodel_shadow: bool,
    /// Per-instance 32-bit visibility bitmask over authored model pieces (bit `i` = piece `i`).
    #[serde(default = "all_sections", skip_serializing_if = "is_all_sections")]
    pub section_mask: u32,
    /// The state of a breakable model that this part shows, or always if unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub form: Option<Form>,
    #[serde(skip_serializing_if = "default_segments")]
    pub segments: u32,
    #[serde(skip_serializing_if = "default_tube")]
    pub tube: f32,
    #[serde(skip_serializing_if = "zero")]
    pub bevel: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub material: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub materials: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render_target: Option<String>,
    #[serde(skip_serializing_if = "one")]
    pub repeat: f32,
    /// Physical size of one UV tile in the primitive's local metre space.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uv_meters: Option<[f32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub clip: Option<String>,
    #[serde(skip_serializing_if = "one")]
    pub speed: f32,
    #[serde(skip_serializing_if = "yes")]
    pub looping: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub positions: Vec<[f32; 3]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub indices: Vec<u32>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub normals: Vec<[f32; 3]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uv: Vec<[f32; 2]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Visual>,
}

/// The largest `sortOffset`, in metres.
pub const MAX_SORT_OFFSET: f32 = 10_000.;

fn white(s: &str) -> bool {
    s == "#ffffff"
}
fn zero(x: &f32) -> bool {
    *x == 0.0
}
fn one(x: &f32) -> bool {
    *x == 1.0
}
fn yes(x: &bool) -> bool {
    *x
}
fn no(x: &bool) -> bool {
    !*x
}
fn all_sections() -> u32 {
    u32::MAX
}
fn is_all_sections(x: &u32) -> bool {
    *x == u32::MAX
}
fn unit3(x: &[f32; 3]) -> bool {
    *x == [1.; 3]
}
fn zero3(x: &[f32; 3]) -> bool {
    *x == [0.; 3]
}
fn identity(x: &[f32; 4]) -> bool {
    *x == [0., 0., 0., 1.]
}
fn default_roughness(x: &f32) -> bool {
    *x == 0.55
}
fn default_segments(x: &u32) -> bool {
    *x == 24
}
fn default_tube(x: &f32) -> bool {
    *x == 0.12
}

impl Default for Visual {
    fn default() -> Self {
        Self {
            kind: "group".into(),
            size: [1.; 3],
            translation: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
            color: "#ffffff".into(),
            roughness: 0.55,
            metallic: 0.,
            wetness: None,
            shading: None,
            emission: 0.,
            opacity: 1.,
            casts_shadow: true,
            shadow_only: false,
            receives_decals: true,
            sort_offset: 0.,
            gi: true,
            visible: true,
            viewmodel: false,
            viewmodel_shadow: false,
            section_mask: u32::MAX,
            form: None,
            segments: 24,
            tube: 0.12,
            bevel: 0.,
            material: None,
            materials: BTreeMap::new(),
            render_target: None,
            repeat: 1.,
            uv_meters: None,
            asset: None,
            clip: None,
            speed: 1.,
            looping: true,
            positions: vec![],
            indices: vec![],
            normals: vec![],
            uv: vec![],
            parts: vec![],
        }
    }
}

impl Visual {
    pub fn uses(&self, id: &str) -> bool {
        self.asset.as_deref() == Some(id)
            || self.material.as_deref() == Some(id)
            || self.materials.values().any(|v| v == id)
            || self.parts.iter().any(|p| p.uses(id))
    }

    /// Whether any part of it waits for the model to break.
    pub fn breaks(&self) -> bool {
        self.form == Some(Form::Broken) || self.parts.iter().any(Self::breaks)
    }

    /// Names the mesh this part draws, apart from its placement and material.
    /// Parts with equal keys share one cooked model.
    pub fn geometry_key(&self) -> String {
        if let Some(name) = &self.asset {
            return format!("asset/{name}");
        }
        let cap = || 0.5 * glam::Vec3::from_array(self.size).min_element() / self.size[1];
        let base = match self.kind.as_str() {
            "mesh" => crate::fingerprint(&(&self.positions, &self.indices, &self.normals, &self.uv)),
            "box" if self.bevel > 0. => format!("bevel/{:?}/{}/{}", self.size, self.bevel, self.segments),
            "box" | "plane" => self.kind.clone(),
            "capsule" => format!("capsule/{}/{}", self.segments, cap()),
            "tube" | "torus" => format!("{}/{}/{}", self.kind, self.segments, self.tube),
            _ => format!("{}/{}", self.kind, self.segments),
        };
        match self.uv_meters {
            Some(tile) => format!("{base}/metres/{:?}/{tile:?}", self.size),
            None => base,
        }
    }

    /// Every part that has a mesh and can appear. A hidden nested part hides
    /// its own parts with it. The root can still be shown by its actor.
    pub fn drawable(&self, visit: &mut impl FnMut(&Visual)) {
        if self.kind != "group" {
            visit(self)
        }
        for part in self.parts.iter().filter(|p| p.visible) {
            part.drawable(visit)
        }
    }

    pub fn validate(&self, project: &Project) -> Result<()> {
        self.validate_node(project, 0, &mut 0, false)
    }

    fn validate_node(
        &self,
        project: &Project,
        depth: usize,
        count: &mut usize,
        in_viewmodel: bool,
    ) -> Result<()> {
        *count += 1;
        if depth > 16 || *count > 2048 {
            return Err("A Visual may nest 16 levels and contain up to 2048 parts".into());
        }
        let in_viewmodel = in_viewmodel || self.viewmodel;
        if self.shadow_only && (in_viewmodel || !self.casts_shadow) {
            return Err(
                "shadowOnly needs castsShadow and cannot be part of a viewmodel; use viewmodelShadow there"
                    .into(),
            );
        }
        if self.viewmodel_shadow && !in_viewmodel {
            return Err(
                "viewmodelShadow requires viewmodel: true on this Visual or an ancestor group"
                    .into(),
            );
        }
        if !(self.sort_offset.abs() <= MAX_SORT_OFFSET) {
            return Err("sortOffset must be between -10000 and 10000 metres".into());
        }
        if !self.translation.iter().all(|v| v.abs() <= 2000.)
            || !self
                .scale
                .iter()
                .chain(self.size.iter())
                .all(|v| (0.00001..=4096.).contains(v))
            || !(0.999..=1.001).contains(&self.rotation.iter().map(|v| v * v).sum::<f32>())
        {
            return Err("Expected positive size and scale, local translation within ±2000 and a unit xyzw quaternion".into());
        }
        if !valid_color(&self.color)
            || ![self.roughness, self.metallic, self.opacity]
                .iter()
                .all(|v| (0.0..=1.).contains(v))
            || !(0.0..=128.).contains(&self.emission)
            || !(0.001..=1024.).contains(&self.repeat)
        {
            return Err("Expected #RRGGBB, roughness, metallic and opacity in [0,1], emission in [0,128] and repeat in [0.001,1024]".into());
        }
        if !(3..=128).contains(&self.segments)
            || !(0.001..0.5).contains(&self.tube)
            || (self.kind == "torus" && self.tube >= 0.25)
            || !(0.0..=2048.).contains(&self.bevel)
        {
            return Err(
                "Expected 3–128 segments, tube in [0.001,0.5) and a nonnegative bevel".into(),
            );
        }
        if self
            .wetness
            .is_some_and(|v| !(0.0..=1.).contains(&v) || self.kind == "group")
        {
            return Err("Expected wetness in [0,1] on geometry".into());
        }
        if self
            .shading
            .is_some_and(|v| !v.valid() || self.kind == "group")
        {
            return Err("Shading belongs on geometry. Expected weight and roughness in [0,1], ior in [1,2.5] and skinSpecular in [0,1] on skin only".into());
        }
        if self.form == Some(Form::Broken) && self.kind != "model" {
            return Err("form broken belongs on a model, made with destruction.breakable".into());
        }
        if self.uv_meters.is_some_and(|m| {
            !matches!(
                self.kind.as_str(),
                "box" | "plane" | "cylinder" | "tube" | "cone"
            ) || !m.into_iter().all(|x| (0.001..=4096.).contains(&x))
        }) {
            return Err("uvMeters needs two positive distances in [0.001,4096] on a box, plane, cylinder, cone or tube".into());
        }
        let valid_material_ref = |id: &str| {
            project
                .assets
                .get(id)
                .is_some_and(|asset| asset.format == "surface")
                || project.materials.contains_key(id)
                || project.material_instances.contains_key(id)
        };
        if let Some(id) = &self.material {
            if !valid_material_ref(id) || self.kind == "group" {
                return Err(format!(
                    "material requires a surface asset, material, or materialInstance on geometry, got {id}"
                ));
            }
        }
        if !self.materials.is_empty() {
            if self.kind == "group" {
                return Err("materials belongs on geometry, not a group".into());
            }
            if self.materials.len() > material_override::MAX_MATERIAL_OVERRIDES_PER_ACTOR {
                return Err(format!(
                    "materials allows at most {} slot bindings (got {})",
                    material_override::MAX_MATERIAL_OVERRIDES_PER_ACTOR,
                    self.materials.len()
                ));
            }
            for (slot, id) in &self.materials {
                if !material_override::valid_material_slot(slot) {
                    return Err(format!("invalid material slot {slot:?}"));
                }
                if !valid_material_ref(id) {
                    return Err(format!(
                        "materials.{slot} requires a surface asset, material, or materialInstance, got {id}"
                    ));
                }
            }
        }
        if let Some(id) = &self.render_target {
            if self.kind == "group"
                || !project
                    .by_id(id)
                    .is_some_and(|e| e.components.render_target.is_some())
            {
                return Err(format!(
                    "renderTarget requires an existing RenderTarget entity on geometry, got {id}"
                ));
            }
        }
        if !(-32.0..=32.).contains(&self.speed)
            || self
                .clip
                .as_deref()
                .is_some_and(|c| c.is_empty() || c.len() > MAX_CLIP_NAME)
        {
            return Err(format!(
                "Expected speed between -32 and 32 and a nonempty clip name of at most {MAX_CLIP_NAME} bytes"
            ));
        }
        if self.kind != "model" && (self.asset.is_some() || self.clip.is_some()) {
            return Err("asset and clip belong on a model".into());
        }
        if self.kind != "mesh"
            && !(self.positions.is_empty()
                && self.indices.is_empty()
                && self.normals.is_empty()
                && self.uv.is_empty())
        {
            return Err("positions, indices, normals and uv belong on a mesh".into());
        }
        match self.kind.as_str() {
            "group" if self.parts.is_empty() => {
                return Err("A group needs at least one part".into());
            }
            "group" | "box" | "plane" | "sphere" | "cylinder" | "cone" | "capsule" | "tube"
            | "torus" => {}
            "model" => {
                let name = self.asset.as_deref().ok_or("A model needs an asset ID")?;
                let asset = project
                    .assets
                    .get(name)
                    .ok_or_else(|| format!("Unknown model asset {name}"))?;
                if !matches!(
                    asset.format.as_str(),
                    "glb" | "gltf" | "prototype" | "model"
                ) {
                    return Err(format!(
                        "Expected a glTF, GLB or prototype asset, got {name}"
                    ));
                }
            }
            "mesh" => {
                let n = self.positions.len();
                if !(3..=240_000).contains(&n)
                    || self.indices.len() > 720_000
                    || (if self.indices.is_empty() {
                        n
                    } else {
                        self.indices.len()
                    }) % 3
                        != 0
                    || self.indices.iter().any(|&i| i as usize >= n)
                    || !self.positions.iter().flatten().all(|v| v.abs() <= 4096.)
                {
                    return Err("Expected triangle positions and optional zero-based indices within the mesh".into());
                }
                if (!self.normals.is_empty() && self.normals.len() != n)
                    || !self
                        .normals
                        .iter()
                        .all(|v| (1e-12..=1e12).contains(&v.iter().map(|x| x * x).sum::<f32>()))
                {
                    return Err("Expected one nonzero normal per position or no normals".into());
                }
                if (!self.uv.is_empty() && self.uv.len() != n)
                    || !self.uv.iter().flatten().all(|v| v.abs() <= 1024.)
                {
                    return Err("Expected one UV pair per position or no UVs".into());
                }
            }
            other => return Err(format!("Unknown Visual kind {other}")),
        }
        for (index, part) in self.parts.iter().enumerate() {
            part.validate_node(project, depth + 1, count, in_viewmodel)
                .map_err(|e| format!("parts[{index}]: {e}"))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    fn visual(v: Value) -> Visual {
        serde_json::from_value(v).unwrap()
    }

    #[test]
    fn nested_geometry_defaults_and_asset_references() {
        let mut p = crate::fixtures::example();
        for (id, format) in [("vehicle", "model"), ("tiles", "surface")] {
            p.assets.insert(
                id.into(),
                serde_json::from_value(json!({
                    "format":format,"digest":"abc","source":"file","license":"fixture"
                }))
                .unwrap(),
            );
        }
        let v = visual(json!({"parts":[
            {"kind":"model","asset":"vehicle","clip":"drive","speed":-1},
            {"parts":[{"kind":"plane","material":"tiles","repeat":2}]}
        ]}));
        v.validate(&p).unwrap();
        assert!(v.uses("vehicle") && v.uses("tiles") && !v.uses("other"));
        assert_eq!(v, visual(serde_json::to_value(&v).unwrap()));
        assert_eq!(
            serde_json::to_value(visual(json!({"kind":"sphere"}))).unwrap(),
            json!({"kind":"sphere"})
        );
        assert!(
            serde_json::from_value::<Visual>(json!({"kind":"model","assset":"vehicle"})).is_err()
        );
        assert!(
            visual(json!({"kind":"model","asset":"tiles"}))
                .validate(&p)
                .is_err()
        );
        assert!(
            visual(json!({"kind":"box","material":"vehicle"}))
                .validate(&p)
                .is_err()
        );
    }

    #[test]
    fn malformed_mesh_and_hierarchy_are_rejected_at_authoring_time() {
        let p = crate::fixtures::example();
        let face = json!([[0, 0, 0], [1, 0, 0], [0, 1, 0]]);
        let valid = visual(json!({"kind":"mesh","positions":face}));
        valid.validate(&p).unwrap();
        for value in [
            json!({"kind":"mesh","positions":face,"indices":[1,2,3]}),
            json!({"kind":"mesh","positions":face,"indices":[0,1]}),
            json!({"kind":"mesh","positions":face,"normals":[[0,0,0],[0,0,0],[0,0,0]]}),
            json!({"kind":"mesh","positions":face,"uv":[[0,1]]}),
            json!({"kind":"box","positions":face}),
            json!({"kind":"torus","tube":0.25}),
            json!({"kind":"sphere","segments":129}),
            json!({"kind":"sphere","rotation":[0,0,0,0]}),
            json!({"kind":"group","parts":[]}),
            json!({"kind":"model"}),
            json!({"kind":"box","clip":"idle"}),
            json!({"kind":"unknown"}),
        ] {
            assert!(
                visual(value.clone()).validate(&p).is_err(),
                "accepted {value}"
            );
        }
        let mut v = valid;
        for _ in 0..17 {
            v = Visual {
                parts: vec![v],
                ..Default::default()
            };
        }
        assert!(v.validate(&p).unwrap_err().contains("parts[0]"));
    }

    #[test]
    fn viewmodel_flags_serialize_cleanly_and_validate_shadow_opt_in() {
        let p = crate::fixtures::example();
        // Omitting viewmodel serializes identically without extra keys.
        let plain = visual(json!({"kind":"box"}));
        assert!(!plain.viewmodel && !plain.viewmodel_shadow);
        assert_eq!(serde_json::to_value(&plain).unwrap(), json!({"kind":"box"}));

        // Direct geometry and nested group inheritance both validate.
        let direct = visual(json!({"kind":"box","viewmodel":true}));
        direct.validate(&p).unwrap();
        assert_eq!(
            serde_json::to_value(&direct).unwrap(),
            json!({"kind":"box","viewmodel":true})
        );

        let group = visual(json!({
            "kind":"group",
            "viewmodel":true,
            "parts":[
                {"kind":"box"},
                {"kind":"cylinder","viewmodelShadow":true}
            ]
        }));
        group.validate(&p).unwrap();
        assert_eq!(group, visual(serde_json::to_value(&group).unwrap()));

        // A caster that is never seen needs its shadow, and a viewmodel has its own switch.
        assert!(visual(json!({"kind":"box","shadowOnly":true})).validate(&p).is_ok());
        for bad in [
            json!({"kind":"box","shadowOnly":true,"castsShadow":false}),
            json!({"kind":"box","shadowOnly":true,"viewmodel":true}),
        ] {
            assert!(visual(bad).validate(&p).is_err());
        }

        // viewmodelShadow without viewmodel on self or ancestor is rejected.
        assert!(
            visual(json!({"kind":"box","viewmodelShadow":true}))
                .validate(&p)
                .is_err()
        );
        assert!(
            visual(json!({"parts":[{"kind":"box","viewmodelShadow":true}]}))
                .validate(&p)
                .is_err()
        );
    }

    #[test]
    fn render_target_schema_visual_prefab_and_simulation_id() {
        let base = crate::fixtures::example();
        let base_sim_id = base.simulation_id();

        let mut p = base.clone();
        p.scene.entities.push(
            serde_json::from_value(json!({
                "id": "housing",
                "name": "Housing",
                "components": { "Transform": { "translation": [0., 2., 4.] }, "Visual": { "kind": "box" } }
            }))
            .unwrap(),
        );
        p.scene.entities.push(
            serde_json::from_value(json!({
                "id": "scope_cam",
                "name": "Scope Cam",
                "components": {
                    "Transform": { "translation": [0., 2., 4.] },
                    "RenderTarget": {
                        "target": [0., 2., -20.],
                        "fov": 8.0,
                        "size": [512, 512],
                        "mode": "optical",
                        "exposure": 1.0,
                        "every": 1,
                        "hide": ["housing"]
                    }
                }
            }))
            .unwrap(),
        );
        p.scene.entities.push(
            serde_json::from_value(json!({
                "id": "scope_lens",
                "name": "Scope Lens",
                "components": {
                    "Transform": { "translation": [0., 2., 3.9] },
                    "Visual": { "kind": "plane", "renderTarget": "scope_cam" }
                }
            }))
            .unwrap(),
        );
        assert!(p.issues().is_empty(), "valid RTT project had issues: {:?}", p.issues());
        // Adding a RenderTarget changes simulation_id; non-RTT project keeps exact digest.
        assert_ne!(p.simulation_id(), base_sim_id);
        assert_eq!(crate::fixtures::example().simulation_id(), base_sim_id);

        // Visual.renderTarget rejects groups and non-RenderTarget / missing entities.
        assert!(visual(json!({"kind":"group","renderTarget":"scope_cam","parts":[{"kind":"box"}]})).validate(&p).is_err());
        assert!(visual(json!({"kind":"plane","renderTarget":"housing"})).validate(&p).is_err());
        assert!(visual(json!({"kind":"plane","renderTarget":"missing"})).validate(&p).is_err());

        // Prefab expansion propagates RenderTarget via merge_components_onto.
        let mut prefab_scene = p.scene.clone();
        prefab_scene.prefabs.insert(
            "camera_base".into(),
            p.scene.entities.iter().find(|e| e.id == "scope_cam").unwrap().components.clone(),
        );
        prefab_scene.prefab_trees.insert(
            "camera_rig".into(),
            serde_json::from_value(json!({
                "name": "Rig",
                "prefab": "camera_base",
                "components": { "RenderTarget": { "fov": 22.0, "mode": "monitor" } }
            }))
            .unwrap(),
        );
        let expanded = prefab_scene.expand_prefab("camera_rig").unwrap();
        let rt = expanded[0].components.render_target.as_ref().expect("merged RenderTarget");
        assert_eq!(rt.fov, 22.0);
        assert_eq!(rt.mode, crate::RttMode::Monitor);

        // Invalid RenderTarget fields (FOV, size, odd size, exposure, cadence, hide) fail issues().
        for bad_rt in [
            json!({"fov": 4.0}),
            json!({"fov": 160.0}),
            json!({"size": [32, 512]}),
            json!({"size": [512, 16386]}),
            json!({"size": [513, 512]}),
            json!({"exposure": 0.01}),
            json!({"exposure": 20.0}),
            json!({"every": 61}),
            json!({"nearMeters": 10.0, "farMeters": 5.0}),
            json!({"hide": ["nonexistent"]}),
            json!({"hide": vec!["housing"; 257]}),
        ] {
            let mut bad = p.clone();
            bad.scene.entities.iter_mut().find(|e| e.id == "scope_cam").unwrap().components.render_target =
                Some(serde_json::from_value(bad_rt.clone()).unwrap());
            assert!(!bad.issues().is_empty(), "expected issues for bad RenderTarget {bad_rt}");
        }
        // RenderTarget supports >2 hidden entities and up to 16384x16384 size.
        let mut large_rt = p.clone();
        large_rt.scene.entities.iter_mut().find(|e| e.id == "scope_cam").unwrap().components.render_target =
            Some(serde_json::from_value(json!({"size": [4096, 16384], "hide": ["housing", "scope_lens", "scope_cam"]})).unwrap());
        assert!(large_rt.issues().is_empty(), "expected large RenderTarget with 3 hidden actors to validate: {:?}", large_rt.issues());
        // Up to MAX_RENDER_TARGETS (16) at up to 2048x2048 validate cleanly.
        let mut at_limit = base.clone();
        for i in 0..crate::MAX_RENDER_TARGETS {
            at_limit.scene.entities.push(
                serde_json::from_value(json!({
                    "id": format!("cam_{i}"),
                    "name": format!("Cam {i}"),
                    "components": { "RenderTarget": { "size": [2048, 2048] } }
                }))
                .unwrap(),
            );
        }
        assert!(at_limit.issues().is_empty(), "expected {} 2048px render targets to validate: {:?}", crate::MAX_RENDER_TARGETS, at_limit.issues());
        // Capacity > MAX_RENDER_TARGETS (16) fails issues().
        let mut too_many = at_limit;
        too_many.scene.entities.push(
            serde_json::from_value(json!({
                "id": format!("cam_{}", crate::MAX_RENDER_TARGETS),
                "name": "Cam Extra",
                "components": { "RenderTarget": {} }
            }))
            .unwrap(),
        );
        assert!(too_many.issues().iter().any(|i| i.rule == "renderTarget.capacity"));
    }
}

pub mod bones;
pub mod evaluator;
pub mod film;
pub mod joints;
pub mod material_override;
pub mod pieces;
pub mod placement;
mod animation;
pub use animation::*;
pub use material_override::*;
pub use pieces::{Form, Pieces};
