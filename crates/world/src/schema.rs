use serde::{Serialize, Deserialize};
use std::collections::{BTreeSet,BTreeMap};
use crate::{ENGINE_API,MAX_SOLDIERS,MAX_GROUPS,Result,fingerprint};

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct Project {
    pub game: Game,
    pub scene: Scene,
    #[serde(default,skip_serializing_if="serde_json::Value::is_null")] pub ui:serde_json::Value,
    #[serde(default)] pub routes:BTreeMap<String,serde_json::Value>,
    #[serde(default)] pub kits:BTreeMap<String,serde_json::Value>,
    #[serde(default)] pub scripts:BTreeMap<String,String>,
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")] pub documents:BTreeMap<String,serde_json::Value>,
    #[serde(default)] pub assets:BTreeMap<String,Asset>,
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct Asset {
    pub digest:String,
    pub format:String,
    pub source:String,
    pub license:String,
    #[serde(default)] pub author:String,
    #[serde(default)] pub distribute:bool,
    #[serde(default)] pub bytes:usize,
    #[serde(default)] pub settings:serde_json::Value,
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct Game {
    pub schema:u32,pub id:String,pub name:String,pub scene:String,pub seed:u32,
    pub tick_limit:u32,pub armies:Vec<Army>,pub rules:String,
    pub environment:Environment,
    #[serde(default,skip_serializing_if="Option::is_none")]pub gpu:Option<crate::graphics::Graph>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub budgets:Option<crate::Budgets>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub play:Option<crate::Play>,
    /// Extension host for a world with a separate controller.
    #[serde(default,skip_serializing_if="Option::is_none")] pub passive:Option<crate::Play>,
    /// Exact project-owned pins. Local paths, account names and credentials are never game data.
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub package_lock:BTreeMap<String,PackagePin>,
    /// Authoring pins and typed delivery proofs. Stripped after checking the web target.
    #[cfg(feature="compiler")]
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub native_extensions:BTreeMap<String,serde_json::Value>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub terrain:Option<crate::Terrain>,
    /// Enabled compiled Tier 1 plugin crates and their typed project-level configuration.
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]pub plugin_configs:BTreeMap<String,serde_json::Value>,
    #[serde(default)] pub requirements:Vec<String>,
    #[serde(default)] pub description:String,
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct PackagePin {
    pub version:String,
    pub registry:String,
    /// Optional only for earlier checkouts produced before source-qualified locks.
    #[serde(default,skip_serializing_if="Option::is_none")]pub source:Option<PackageSource>,
    /// SHA-256 of the individual, immutable release archive.
    pub sha256:String,
    /// Fingerprint of the expanded manifest, grants and compiled guest.
    pub runtime:String,
    pub permissions:BTreeSet<String>,
    pub dependencies:BTreeMap<String,String>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub request:Option<String>,
}
/// Portable provenance, excluding paths and account names. The engine checks
/// the SemVer range when importing a project and before it builds a player.
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct PackageSource {
    pub kind:String,
    pub identity:String,
    #[serde(default,skip_serializing_if="Option::is_none")]pub index:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")]pub commit:Option<String>,
    pub engine:String,
    pub abi:u32,
    pub targets:BTreeSet<String>,
}
impl PackageSource {
    pub fn valid(&self, archive:&str)->bool{
        let hex=|s:&str,n:usize|s.len()==n&&s.bytes().all(|b|b.is_ascii_hexdigit()&&!b.is_ascii_uppercase());
        if !hex(&self.identity,64)||self.engine.is_empty()||self.engine.len()>96||
            self.index.as_ref().is_some_and(|d|!hex(d,64)){return false}
        match self.kind.as_str(){
            "github"|"githubMirror"=>self.index.is_some()&&self.commit.as_ref().is_some_and(|c|hex(c,40)),
            "snapshot"=>self.index.as_ref()==Some(&self.identity)&&self.commit.is_none(),
            "archive"=>self.identity==archive&&self.index.is_none()&&self.commit.is_none(),
            _=>false,
        }
    }
}
impl Game {
    pub fn host(&self)->Option<&crate::Play>{self.play.as_ref().or(self.passive.as_ref())}
    /// Installation opts controller-driven worlds into fixed-step hooks.
    pub fn host_or_insert(&mut self)->&mut crate::Play{
        if let Some(play)=&mut self.play{return play}
        self.passive.get_or_insert_with(crate::Play::default)
    }
    pub fn prune_host(&mut self){
        if let Some(host)=&mut self.passive{
            host.bindings.retain(|_,components|{
                components.retain(|key,_|host.plugins.contains_key(key));
                !components.is_empty()
            });
            if host.plugins.is_empty()&&host.extension_requirements.is_empty(){self.passive=None}
        }
    }
    fn packages_match(&self)->bool{
        let lock=&self.package_lock;
        if lock.is_empty(){return true}
        let Some(play)=self.host() else{return false};
        if lock.len()>crate::plugins::MAX_PLUGINS{return false}
        let mut used=BTreeSet::new();
        let mut ready=BTreeSet::new();
        for (id,pin) in lock{
            let Some(plugin)=play.plugins.get(id) else{return false};
            if let Some(source)=&pin.source{
                if !source.valid(&pin.sha256)||source.abi!=plugin.manifest.abi||
                    source.targets!=plugin.manifest.targets{return false}
            }
            if !valid_id(&pin.registry)||pin.sha256.len()!=64||!pin.sha256.bytes().all(|b|b.is_ascii_hexdigit())||
                pin.version!=plugin.manifest.version||pin.permissions!=plugin.grants||
                pin.runtime!=fingerprint(plugin)||pin.request.as_ref().is_some_and(|v|v.is_empty()||v.len()>96)||
                pin.dependencies.len()>lock.len()||pin.dependencies.values().any(|v|v.is_empty()||v.len()>96){return false}
            if pin.request.is_some(){used.insert(id);}
            used.extend(pin.dependencies.keys());
        }
        // Every pin is either requested directly or reachable from a direct root.
        // Repeatedly eliminating leaves also rejects cycles and missing dependencies.
        for _ in 0..lock.len(){
            for (id,pin) in lock{
                if used.contains(id)&&pin.dependencies.keys().all(|k|ready.contains(k)){
                    ready.insert(id);
                }
            }
            if ready.len()==lock.len(){return true}
        }
        false
    }
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Army {
   pub id:String,pub name:String,pub color:String,pub emblem:String,
}

#[derive(Clone,Debug,Serialize,PartialEq)]
#[serde(rename_all="camelCase")]
pub struct Environment {
    pub sun:[f32;3],pub sun_strength:f32,pub fog:f32,pub exposure:f32,
    pub wind:f32,pub clouds:f32,pub rain:f32,pub water_y:f32,
    pub vegetation:f32,pub day_cycle:f32,pub terrain_seed:u32,
    #[serde(skip_serializing_if="Option::is_none")] pub sky:Option<Sky>,
    #[serde(skip_serializing_if="Option::is_none")] pub grade:Option<crate::grading::Grade>,
    #[serde(skip_serializing_if="Vec::is_empty")] pub reflection_probes:Vec<crate::reflections::ReflectionProbe>,
    #[serde(skip_serializing_if="Option::is_none")] pub atmosphere:Option<crate::climate::Atmosphere>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum CloudsInput {
    Scalar(f32),
    Config(Box<crate::climate::Clouds>),
}
impl Default for CloudsInput {
    fn default() -> Self {
        Self::Scalar(0.45)
    }
}
impl<'de> Deserialize<'de> for Environment {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all="camelCase",default,deny_unknown_fields)]
        struct Wire {
            sun:[f32;3],sun_strength:f32,fog:f32,exposure:f32,
            wind:f32,clouds:CloudsInput,rain:f32,water_y:f32,
            vegetation:f32,day_cycle:f32,terrain_seed:u32,
            sky:Option<Sky>,
            grade:Option<crate::grading::Grade>,
            reflection_probes:Vec<crate::reflections::ReflectionProbe>,
            atmosphere:Option<crate::climate::Atmosphere>,
        }
        impl Default for Wire {
            fn default() -> Self {
                let d = Environment::default();
                Self {
                    sun: d.sun, sun_strength: d.sun_strength, fog: d.fog, exposure: d.exposure,
                    wind: d.wind, clouds: CloudsInput::Scalar(d.clouds), rain: d.rain, water_y: d.water_y,
                    vegetation: d.vegetation, day_cycle: d.day_cycle, terrain_seed: d.terrain_seed,
                    sky: d.sky, grade: d.grade, reflection_probes: d.reflection_probes, atmosphere: d.atmosphere,
                }
            }
        }
        let w = Wire::deserialize(d)?;
        let mut atmosphere = w.atmosphere;
        let clouds = match w.clouds {
            CloudsInput::Scalar(v) => v,
            CloudsInput::Config(cfg) => {
                if atmosphere.as_ref().is_some_and(|a| a.clouds.is_some()) {
                    return Err(serde::de::Error::custom(
                        "specify clouds either as an object on environment.clouds or on environment.atmosphere.clouds, not both",
                    ));
                }
                let scalar = cfg.coverage.unwrap_or(0.45);
                atmosphere.get_or_insert_default().clouds = Some(*cfg);
                scalar
            }
        };
        Ok(Self {
            sun: w.sun, sun_strength: w.sun_strength, fog: w.fog, exposure: w.exposure,
            wind: w.wind, clouds, rain: w.rain, water_y: w.water_y,
            vegetation: w.vegetation, day_cycle: w.day_cycle, terrain_seed: w.terrain_seed,
            sky: w.sky, grade: w.grade, reflection_probes: w.reflection_probes, atmosphere,
        })
    }
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
pub struct Sky{
    pub asset:Option<String>,pub tint:String,pub brightness:f32,pub yaw:f32,pub ambient:f32,
    #[serde(skip_serializing_if="Option::is_none")] pub filter:Option<SkyFilter>,
}
#[derive(Clone,Copy,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub enum SkyFilter{ Ggx, Box }
impl Default for Sky{
    fn default()->Self{Self{asset:None,filter:None,tint:"#FFFFFF".into(),brightness:1.,yaw:0.,ambient:1.}}
}
impl Default for Environment {
    fn default()->Self { Self{sun:[-0.64,0.59,-0.49],sun_strength:3.6,fog:0.7,exposure:1.05,wind:1.,clouds:0.45,rain:0.,water_y:-0.6,vegetation:1.,day_cycle:0.,terrain_seed:83,sky:None,grade:None,reflection_probes:vec![],atmosphere:None}}
}

pub const MAX_PREFAB_DEPTH: usize = 8;
pub const MAX_PREFAB_NODES: usize = 256;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct PrefabNode {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prefab: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rotation: Option<[f32; 4]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub components: Option<Components>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<String, serde_json::Value>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub children: BTreeMap<String, PrefabNode>,
}
pub type PrefabTree = PrefabNode;

#[derive(Clone, Debug, PartialEq)]
pub struct ExpandedPrefabNode {
    pub path: String,
    pub parent: Option<String>,
    pub name: String,
    pub tags: Vec<String>,
    pub components: Components,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct PrefabNodeOriginal {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    pub components: Components,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub schema: u32,
    pub scene: String,
    pub entities: Vec<Entity>,
    pub prefabs: BTreeMap<String, Components>,
    pub prefab_trees: BTreeMap<String, PrefabTree>,
    pub recipes: BTreeMap<String, serde_json::Value>,
    pub instances: BTreeMap<String, Instance>,
}

#[derive(Serialize)]
#[serde(untagged)]
enum PrefabWire {
    Tree { tree: PrefabTree },
    Flat(Components),
}
impl<'de> Deserialize<'de> for PrefabWire {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let v = serde_json::Value::deserialize(d)?;
        if v.as_object().is_some_and(|o| o.contains_key("tree")) {
            #[derive(Deserialize)]
            #[serde(deny_unknown_fields)]
            struct TreeWrap {
                tree: PrefabTree,
            }
            let wrap: TreeWrap = serde_json::from_value(v).map_err(serde::de::Error::custom)?;
            Ok(PrefabWire::Tree { tree: wrap.tree })
        } else {
            let comps: Components = serde_json::from_value(v).map_err(serde::de::Error::custom)?;
            Ok(PrefabWire::Flat(comps))
        }
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SceneWire {
    schema: u32,
    scene: String,
    entities: Vec<Entity>,
    #[serde(default)]
    prefabs: BTreeMap<String, PrefabWire>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    recipes: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    instances: BTreeMap<String, Instance>,
}
impl Serialize for Scene {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        let mut prefabs = BTreeMap::new();
        for (k, root_comps) in &self.prefabs {
            if let Some(tree) = self.prefab_trees.get(k) {
                let mut synced = tree.clone();
                if synced.prefab.is_none()
                    && (synced.components.is_some() || *root_comps != Components::default())
                {
                    let mut root = root_comps.clone();
                    if let Some(at) = synced.at {
                        root.transform.translation = at;
                    }
                    if let Some(rot) = synced.rotation {
                        root.transform.rotation = rot;
                    }
                    if let Some(scale) = synced.scale {
                        root.transform.scale = scale;
                    }
                    synced.components = Some(root);
                }
                prefabs.insert(k.clone(), PrefabWire::Tree { tree: synced });
            } else {
                prefabs.insert(k.clone(), PrefabWire::Flat(root_comps.clone()));
            }
        }
        SceneWire {
            schema: self.schema,
            scene: self.scene.clone(),
            entities: self.entities.clone(),
            prefabs,
            recipes: self.recipes.clone(),
            instances: self.instances.clone(),
        }
        .serialize(serializer)
    }
}
impl<'de> Deserialize<'de> for Scene {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        let wire = SceneWire::deserialize(d)?;
        let mut prefabs = BTreeMap::new();
        let mut prefab_trees = BTreeMap::new();
        for (k, entry) in wire.prefabs {
            match entry {
                PrefabWire::Flat(c) => {
                    prefabs.insert(k, c);
                }
                PrefabWire::Tree { tree } => {
                    prefabs.insert(k.clone(), tree.local_root_components());
                    prefab_trees.insert(k, tree);
                }
            }
        }
        Ok(Scene {
            schema: wire.schema,
            scene: wire.scene,
            entities: wire.entities,
            prefabs,
            prefab_trees,
            recipes: wire.recipes,
            instances: wire.instances,
        })
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Instance {
    pub prefab: String,
    pub original: Components,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub nodes: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub originals: BTreeMap<String, PrefabNodeOriginal>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub overrides: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub removed: BTreeSet<String>,
}

impl PrefabNode {
    pub fn local_root_components(&self) -> Components {
        let mut c = self.components.clone().unwrap_or_default();
        if let Some(at) = self.at {
            c.transform.translation = at;
        }
        if let Some(rot) = self.rotation {
            c.transform.rotation = rot;
        }
        if let Some(scale) = self.scale {
            c.transform.scale = scale;
        }
        c
    }
    pub fn references_prefab(&self, target: &str) -> bool {
        self.prefab.as_deref() == Some(target)
            || self.children.values().any(|child| child.references_prefab(target))
    }
}

fn overlay_json(dst: &mut serde_json::Value, src: &serde_json::Value) {
    if let (Some(a), Some(b)) = (dst.as_object_mut(), src.as_object()) {
        for (k, v) in b {
            if let Some(d) = a.get_mut(k) {
                overlay_json(d, v);
            } else {
                a.insert(k.clone(), v.clone());
            }
        }
    } else {
        *dst = src.clone();
    }
}

pub fn apply_component_override(dst: &mut Components, patch: &serde_json::Value) -> Result<()> {
    let obj = patch
        .as_object()
        .ok_or_else(|| "prefab node override must be a JSON object".to_string())?;
    let mut val = serde_json::to_value(&*dst).map_err(|e| e.to_string())?;
    for (k, v) in obj {
        if matches!(k.as_str(), "at" | "rotation" | "scale") {
            let tr = val
                .get_mut("Transform")
                .and_then(serde_json::Value::as_object_mut)
                .ok_or_else(|| "missing Transform".to_string())?;
            let field = if k == "at" { "translation" } else { k.as_str() };
            tr.insert(field.into(), v.clone());
        } else {
            let map = val.as_object_mut().unwrap();
            if let Some(existing) = map.get_mut(k) {
                overlay_json(existing, v);
            } else {
                map.insert(k.clone(), v.clone());
            }
        }
    }
    *dst = serde_json::from_value(val).map_err(|e| format!("invalid prefab override: {e}"))?;
    Ok(())
}

fn join_prefab_path(base: &str, child: &str) -> String {
    if base.is_empty() {
        child.to_string()
    } else if child.is_empty() {
        base.to_string()
    } else {
        format!("{base}/{child}")
    }
}

fn merge_components_onto(base: &mut Components, overlay: &Components) {
    if overlay.transform != Transform::default() {
        base.transform = overlay.transform.clone();
    }
    for (k, v) in &overlay.extensions {
        base.extensions.insert(k.clone(), v.clone());
    }
    for (k, v) in &overlay.plugin_data {
        base.plugin_data.insert(k.clone(), v.clone());
    }
    if overlay.visual.is_some() { base.visual = overlay.visual.clone(); }
    if overlay.body.is_some() { base.body = overlay.body.clone(); }
    if overlay.driver.is_some() { base.driver = overlay.driver.clone(); }
    if overlay.formation.is_some() { base.formation = overlay.formation.clone(); }
    if overlay.player.is_some() { base.player = overlay.player.clone(); }
    if overlay.walkable.is_some() { base.walkable = overlay.walkable.clone(); }
    if overlay.goal.is_some() { base.goal = overlay.goal.clone(); }
    if overlay.interaction.is_some() { base.interaction = overlay.interaction.clone(); }
    if overlay.prop.is_some() { base.prop = overlay.prop.clone(); }
    if overlay.collider.is_some() { base.collider = overlay.collider.clone(); }
    if overlay.light.is_some() { base.light = overlay.light.clone(); }
    if overlay.camera.is_some() { base.camera = overlay.camera.clone(); }
    if overlay.render_target.is_some() { base.render_target = overlay.render_target.clone(); }
    if overlay.emitter.is_some() { base.emitter = overlay.emitter.clone(); }
    if overlay.decal.is_some() { base.decal = overlay.decal.clone(); }
    if overlay.bend_volume.is_some() { base.bend_volume = overlay.bend_volume.clone(); }
    for (k, v) in &overlay.custom {
        base.custom.insert(k.clone(), v.clone());
    }
}

impl Scene {
    pub fn is_tree_prefab(&self, name: &str) -> bool {
        self.prefab_trees.contains_key(name)
    }

    pub fn prefab_references(&self, root_prefab: &str, target: &str) -> bool {
        if root_prefab == target {
            return true;
        }
        let mut stack = vec![root_prefab.to_string()];
        let mut seen = BTreeSet::new();
        while let Some(cur) = stack.pop() {
            if !seen.insert(cur.clone()) {
                continue;
            }
            if let Some(tree) = self.prefab_trees.get(&cur) {
                fn collect(node: &PrefabNode, out: &mut Vec<String>) {
                    if let Some(r) = &node.prefab {
                        out.push(r.clone());
                    }
                    for child in node.children.values() {
                        collect(child, out);
                    }
                }
                let mut refs = Vec::new();
                collect(tree, &mut refs);
                for r in refs {
                    if r == target {
                        return true;
                    }
                    stack.push(r);
                }
            }
        }
        false
    }

    pub fn expand_prefab(&self, name: &str) -> Result<Vec<ExpandedPrefabNode>> {
        if let Some(tree) = self.prefab_trees.get(name) {
            let mut out = Vec::new();
            let mut visiting = vec![name.to_string()];
            self.expand_node(tree, "", None, name, 0, 0, &mut visiting, &mut out)?;
            if out.len() > MAX_PREFAB_NODES {
                return Err(format!("prefab {name} exceeds {MAX_PREFAB_NODES} nodes"));
            }
            let parents: BTreeSet<&str> = out.iter().filter_map(|n| n.parent.as_deref()).collect();
            for node in &out {
                if parents.contains(node.path.as_str()) && node.components.transform.scale != [1.; 3] {
                    return Err(format!(
                        "prefab {name} node {:?}: parent node must have unit scale [1,1,1]",
                        node.path
                    ));
                }
            }
            Ok(out)
        } else if let Some(flat) = self.prefabs.get(name) {
            Ok(vec![ExpandedPrefabNode {
                path: String::new(),
                parent: None,
                name: name.to_string(),
                tags: vec![],
                components: flat.clone(),
            }])
        } else {
            Err(format!("unknown prefab {name}"))
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn expand_node(
        &self,
        node: &PrefabNode,
        path: &str,
        parent: Option<String>,
        default_name: &str,
        prefab_depth: usize,
        tree_depth: usize,
        visiting: &mut Vec<String>,
        out: &mut Vec<ExpandedPrefabNode>,
    ) -> Result<()> {
        if prefab_depth > MAX_PREFAB_DEPTH || tree_depth > MAX_PREFAB_DEPTH {
            return Err(format!(
                "prefab nesting or hierarchy depth exceeds maximum {MAX_PREFAB_DEPTH}"
            ));
        }
        let start_idx = out.len();
        if let Some(ref_name) = &node.prefab {
            if !valid_id(ref_name) {
                return Err(format!("invalid nested prefab name {ref_name}"));
            }
            if visiting.iter().any(|v| v == ref_name) {
                return Err(format!(
                    "prefab cycle detected: {} -> {ref_name}",
                    visiting.join(" -> ")
                ));
            }
            if prefab_depth + 1 > MAX_PREFAB_DEPTH {
                return Err(format!(
                    "prefab nesting depth exceeds maximum {MAX_PREFAB_DEPTH}"
                ));
            }
            if let Some(sub_tree) = self.prefab_trees.get(ref_name) {
                visiting.push(ref_name.clone());
                self.expand_node(
                    sub_tree,
                    path,
                    parent.clone(),
                    default_name,
                    prefab_depth + 1,
                    tree_depth,
                    visiting,
                    out,
                )?;
                visiting.pop();
            } else if let Some(flat) = self.prefabs.get(ref_name) {
                out.push(ExpandedPrefabNode {
                    path: path.to_string(),
                    parent: parent.clone(),
                    name: default_name.to_string(),
                    tags: vec![],
                    components: flat.clone(),
                });
            } else {
                return Err(format!("unknown prefab {ref_name}"));
            }
            let root = &mut out[start_idx];
            if let Some(n) = &node.name {
                root.name = n.clone();
            }
            if let Some(c) = &node.components {
                merge_components_onto(&mut root.components, c);
            }
            if let Some(at) = node.at {
                root.components.transform.translation = at;
            }
            if let Some(rot) = node.rotation {
                root.components.transform.rotation = rot;
            }
            if let Some(scale) = node.scale {
                root.components.transform.scale = scale;
            }
            for tag in &node.tags {
                if !root.tags.contains(tag) {
                    root.tags.push(tag.clone());
                }
            }
        } else {
            let comps = node.local_root_components();
            out.push(ExpandedPrefabNode {
                path: path.to_string(),
                parent,
                name: node.name.clone().unwrap_or_else(|| default_name.to_string()),
                tags: node.tags.clone(),
                components: comps,
            });
        }

        if out.len() > MAX_PREFAB_NODES {
            return Err(format!("prefab exceeds {MAX_PREFAB_NODES} nodes"));
        }

        for (child_key, child_node) in &node.children {
            if !valid_id(child_key) {
                return Err(format!("invalid prefab child node name {child_key}"));
            }
            let child_path = join_prefab_path(path, child_key);
            if let Some(existing_pos) = out[start_idx..].iter().position(|n| n.path == child_path) {
                let mut sub = Vec::new();
                self.expand_node(
                    child_node,
                    &child_path,
                    Some(path.to_string()),
                    child_key,
                    prefab_depth,
                    tree_depth + 1,
                    visiting,
                    &mut sub,
                )?;
                let idx = start_idx + existing_pos;
                if let Some(first) = sub.first() {
                    merge_components_onto(&mut out[idx].components, &first.components);
                    if child_node.name.is_some() {
                        out[idx].name = first.name.clone();
                    }
                    for tag in &first.tags {
                        if !out[idx].tags.contains(tag) {
                            out[idx].tags.push(tag.clone());
                        }
                    }
                }
                for extra in sub.into_iter().skip(1) {
                    if let Some(pos) = out[start_idx..].iter().position(|n| n.path == extra.path) {
                        out[start_idx + pos] = extra;
                    } else {
                        out.push(extra);
                    }
                }
            } else {
                self.expand_node(
                    child_node,
                    &child_path,
                    Some(path.to_string()),
                    child_key,
                    prefab_depth,
                    tree_depth + 1,
                    visiting,
                    out,
                )?;
            }
        }

        for (ov_path, patch) in &node.overrides {
            let full = if ov_path.is_empty()
                || (ov_path == "root"
                    && !out[start_idx..]
                        .iter()
                        .any(|n| n.path == join_prefab_path(path, "root")))
            {
                path.to_string()
            } else {
                join_prefab_path(path, ov_path)
            };
            let target = out[start_idx..]
                .iter_mut()
                .find(|n| n.path == full)
                .ok_or_else(|| format!("unknown prefab override target {ov_path}"))?;
            apply_component_override(&mut target.components, patch)?;
        }

        Ok(())
    }
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Entity {
    pub id:String,pub name:String,
    #[serde(default,skip_serializing_if="Option::is_none")] pub parent:Option<String>,
    #[serde(default)] pub tags:Vec<String>,
    pub components:Components
}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Default)]
#[serde(default,deny_unknown_fields,rename_all="PascalCase")]
pub struct Components {
    pub transform:Transform,
    #[serde(skip_serializing_if="BTreeMap::is_empty")]
    pub extensions:crate::plugins::simulation::Attachments,
    /// Native compiled Tier 1 plugin component data attached to this entity.
    #[serde(default,skip_serializing_if="BTreeMap::is_empty")]
    pub plugin_data:BTreeMap<String,serde_json::Value>,
    #[serde(skip_serializing_if="Option::is_none")] pub visual:Option<crate::Visual>,
    #[serde(skip_serializing_if="Option::is_none")] pub body:Option<crate::Body>,
    #[serde(skip_serializing_if="Option::is_none")] pub driver:Option<crate::Driver>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub ragdoll:Option<crate::visual::ragdoll::Config>,
    #[serde(skip_serializing_if="Option::is_none", rename="battle.Formation")]
    pub formation:Option<Formation>,
    #[serde(skip_serializing_if="Option::is_none")]pub player:Option<crate::Player>,
    #[serde(skip_serializing_if="Option::is_none")]pub walkable:Option<crate::Walkable>,
    #[serde(skip_serializing_if="Option::is_none")]pub goal:Option<crate::Objective>,
    #[serde(skip_serializing_if="Option::is_none")]pub interaction:Option<crate::Interaction>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub prop:Option<Prop>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub collider:Option<Collider>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub light:Option<Light>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub camera:Option<Camera>,
    #[serde(rename="RenderTarget",default,skip_serializing_if="Option::is_none")]
    pub render_target:Option<RenderTarget>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub emitter:Option<Emitter>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub decal:Option<Decal>,
    #[serde(rename="BendVolume",default,skip_serializing_if="Option::is_none")]
    pub bend_volume:Option<BendVolume>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub policy:Option<crate::npc::PolicyBinding>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub spot:Option<crate::npc::Spot>,
    #[serde(default,skip_serializing_if="Option::is_none",alias="visibility")]
    pub visibility:Option<crate::network_view::Visibility>,
    #[serde(skip_serializing_if="BTreeMap::is_empty")]
    pub custom:BTreeMap<String,serde_json::Value>
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(default,deny_unknown_fields)]
pub struct Transform {pub translation:[f32;3],pub rotation:[f32;4],pub scale:[f32;3]}
impl Default for Transform {fn default()->Self{ Self{translation:[0.;3],rotation:[0.,0.,0.,1.],scale:[1.;3]} }}
impl Transform {
    pub fn at(x:f32,y:f32,z:f32)->Self { Self{translation:[x,y,z],..Self::default()} }
    pub fn yaw(&self)->f32 {2.*self.rotation[1].atan2(self.rotation[3])}
    pub fn with_yaw(mut self,t:f32)->Self {
      self.rotation=[0.,(t*0.5).sin(),0.,(t*0.5).cos()];self
    }
}
#[derive(Clone,Copy,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="lowercase")]
pub enum Role {Foot,Cavalry,Siege}
impl Role {
    pub fn name(&self)->&'static str{match self{Self::Foot=>"foot",Self::Cavalry=>"cavalry",Self::Siege=>"siege"}}
    pub fn radius(self)->i32{match self{Self::Foot=>42,Self::Cavalry=>72,Self::Siege=>102}}
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Formation {
 pub owner:String,pub kind:Role,pub count:u16,pub columns:u16,
 pub spacing_m:f32,pub facing:[i32;2],
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(default,deny_unknown_fields,rename_all="camelCase")]
pub struct Prop {pub kind:String,pub tint:String,pub roughness:f32,pub metallic:f32,pub casts_shadow:bool,pub asset:Option<String>,pub size:[f32;3],pub variant:u32}
impl Default for Prop {fn default()->Self{Self{kind:"box".into(),tint:"#ffffff".into(),roughness:0.72,metallic:0.,casts_shadow:true,asset:None,size:[1.;3],variant:0}}}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Collider {pub radius:f32,#[serde(default)] pub sensor:bool}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Light {
    pub color:String,pub lumens:f32,pub radius:f32,
    #[serde(default,skip_serializing_if="Option::is_none")] pub spot:Option<crate::illumination::Spot>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub shadow:Option<crate::illumination::Shadow>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub scattering:Option<f32>,
    /// Size and shape of the emitter. A point light without one.
    #[serde(default,skip_serializing_if="Option::is_none")] pub source:Option<crate::illumination::Source>,
    /// A spot's photometric or projected distribution, from a profile asset.
    #[serde(default,skip_serializing_if="Option::is_none")] pub profile:Option<crate::illumination::Profile>,
    /// Optional source of the switch and the lamp mesh to drive with it.
    #[serde(default,rename="whenComplete",skip_serializing_if="Option::is_none")] pub when_complete:Option<String>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub emissive:Option<String>,
}
pub const DEFAULT_NEAR_METERS:f32=0.07;
pub const DEFAULT_FAR_METERS:f32=490.;
pub const DEFAULT_VIEWMODEL_NEAR_METERS:f32=0.01;
pub const DEFAULT_VIEWMODEL_FAR_METERS:f32=100.;
/// Validate optional first-person viewmodel FOV (10–120 degrees) and near clip
/// distance (0.002–1.0 metres).
pub fn validate_viewmodel(viewmodel_fov:Option<f32>,viewmodel_near_meters:Option<f32>)->Result<(Option<f32>,f32)>{
    if let Some(fov)=viewmodel_fov && (!fov.is_finite()||!(10.0..=120.).contains(&fov)){
        return Err("viewmodelFov requires a finite field of view in 10–120 degrees".into())
    }
    let near=viewmodel_near_meters.unwrap_or(DEFAULT_VIEWMODEL_NEAR_METERS);
    if !near.is_finite()||!(0.002..=1.0).contains(&near){
        return Err("viewmodelNearMeters requires a finite distance in 0.002–1.0 metres".into())
    }
    Ok((viewmodel_fov,near))
}
/// Validate camera near/far clip planes in metres. Matches offline cinema rules:
/// 0.01 <= near < far <= 10000, far >= near * 1.0001, and far / near <= 100000.
pub fn validate_clip_planes(near:Option<f32>,far:Option<f32>)->Result<(f32,f32)>{
    let n=near.unwrap_or(DEFAULT_NEAR_METERS);
    let f=far.unwrap_or(DEFAULT_FAR_METERS);
    if !n.is_finite()||!f.is_finite()||!(0.01..=10000.).contains(&n)||!(0.01..=10000.).contains(&f)
        ||f<n*1.0001||f>n*100000.{
        return Err("nearMeters and farMeters require 0.01 <= near < far <= 10000, far >= near * 1.0001 and far / near <= 100000".into())
    }
    Ok((n,f))
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Camera {pub target:[f32;3],pub fov:f32,
    #[serde(default,skip_serializing_if="Option::is_none")] pub grade:Option<crate::grading::Grade>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub optics:Option<crate::grading::Optics>,
    #[serde(default,rename="nearMeters",skip_serializing_if="Option::is_none")] pub near_meters:Option<f32>,
    #[serde(default,rename="farMeters",skip_serializing_if="Option::is_none")] pub far_meters:Option<f32>,
    #[serde(default,rename="viewmodelFov",skip_serializing_if="Option::is_none")] pub viewmodel_fov:Option<f32>,
    #[serde(default,rename="viewmodelNearMeters",skip_serializing_if="Option::is_none")] pub viewmodel_near_meters:Option<f32>,
    #[serde(default,skip_serializing_if="Option::is_none")] pub viewmodel:Option<bool>,
}
pub const MAX_RENDER_TARGETS:usize=4;
#[derive(Clone,Copy,Debug,Default,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub enum RttMode{#[default]Optical,Monitor}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(default,rename_all="camelCase",deny_unknown_fields)]
pub struct RenderTarget{
    pub target:[f32;3],
    pub fov:f32,
    #[serde(skip_serializing_if="is_zero")]
    pub roll:f32,
    #[serde(skip_serializing_if="Option::is_none")]
    pub near_meters:Option<f32>,
    #[serde(skip_serializing_if="Option::is_none")]
    pub far_meters:Option<f32>,
    pub size:[u32;2],
    pub active:bool,
    pub every:u32,
    pub mode:RttMode,
    pub exposure:f32,
    pub taa:bool,
    #[serde(skip_serializing_if="Vec::is_empty")]
    pub hide:Vec<String>,
}
impl Default for RenderTarget{
    fn default()->Self{
        Self{
            target:[0.,0.,-1.],
            fov:50.,
            roll:0.,
            near_meters:None,
            far_meters:None,
            size:[512,512],
            active:true,
            every:1,
            mode:RttMode::Optical,
            exposure:1.,
            taa:false,
            hide:vec![],
        }
    }
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Emitter {pub kind:String,pub rate:f32,pub color:String,
    #[serde(default,skip_serializing_if="Option::is_none")]pub simulation:Option<crate::particles::Config>}
/// A box that projects a colour onto the surfaces inside it, along the
/// entity's local -Y axis. `size` is its width, depth along the projection
/// and length in metres, before the transform's scale.
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Decal {pub size:[f32;3],pub color:String,
    #[serde(default="decal_opacity")]pub opacity:f32,
    /// `box` fills the footprint. `disc` fills the ellipse inside it.
    #[serde(default="decal_shape")]pub shape:String,
    /// Fraction of the footprint, from the rim inward, over which it fades.
    #[serde(default="decal_edge")]pub edge:f32,
    /// Replaces the roughness of the surface under the decal.
    #[serde(default,skip_serializing_if="Option::is_none")]pub roughness:Option<f32>,
    /// A named surface painted through the box: its colour times `color`,
    /// its opacity, normal, roughness and metalness.
    #[serde(default,skip_serializing_if="Option::is_none")]pub texture:Option<String>,
    /// Replaces the metalness of the surface under the decal.
    #[serde(default,skip_serializing_if="Option::is_none")]pub metallic:Option<f32>,
    /// Strength of the texture's normal map, 0 to 2.
    #[serde(default="decal_normal",skip_serializing_if="is_one")]pub normal:f32,
    /// Light the decal gives off, as a multiple of its colour, or of the
    /// colour of `emissive` when that names a surface.
    #[serde(default,skip_serializing_if="is_zero")]pub emission:f32,
    #[serde(default,skip_serializing_if="Option::is_none")]pub emissive:Option<String>}
fn decal_opacity()->f32{1.}
fn decal_normal()->f32{1.}
fn is_one(v:&f32)->bool{*v==1.}
fn is_zero(v:&f32)->bool{*v==0.}
fn decal_shape()->String{"box".into()}
fn decal_edge()->f32{0.1}
impl Decal {
    pub const LIMIT:usize=256;
    pub fn valid(&self)->bool{
        valid_color(&self.color)&&self.size.iter().all(|v|(0.01..=64.).contains(v))&&(0.0..=1.).contains(&self.opacity)
            &&matches!(self.shape.as_str(),"box"|"disc")&&(0.0..=1.).contains(&self.edge)&&self.roughness.is_none_or(|v|(0.0..=1.).contains(&v))
            &&self.metallic.is_none_or(|v|(0.0..=1.).contains(&v))&&(0.0..=2.).contains(&self.normal)&&(0.0..=128.).contains(&self.emission)
    }
    /// Surfaces the decal reads, in the order texture, emissive.
    pub fn surfaces(&self)->impl Iterator<Item=&String>{self.texture.iter().chain(&self.emissive)}
}
/// A box that presses flexible foliage down to its underside, along the
/// entity's local -Y axis, and lets it rise again when it goes. Only model
/// vertices with a wind bend weight move. The transform's scale is not applied.
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct BendVolume{
    /// Width, height above the underside and length in metres.
    pub size:[f32;3],
    /// Centre of the underside in the entity's space.
    #[serde(default,skip_serializing_if="is_origin")]pub offset:[f32;3],
    /// Turns the box in the entity's space, for a model whose up is not +Y.
    #[serde(default="bend_rotation",skip_serializing_if="is_unturned")]pub rotation:[f32;4],
    /// Metres outside the box over which the press fades to nothing.
    #[serde(default="bend_edge")]pub edge:f32,
    #[serde(default="bend_strength",skip_serializing_if="is_one")]pub strength:f32,
    /// Bend weight from which a leaf goes all the way down. Lighter weights
    /// move in proportion.
    #[serde(default="bend_flex")]pub flex:f32,
    /// Seconds to press down and to rise.
    #[serde(default="bend_ease_in")]pub ease_in:f32,
    #[serde(default="bend_ease_out")]pub ease_out:f32,
    #[serde(default="bend_active",skip_serializing_if="is_on")]pub active:bool,
}
fn bend_edge()->f32{0.15}
fn bend_strength()->f32{1.}
fn bend_flex()->f32{0.1}
fn bend_ease_in()->f32{0.2}
fn bend_ease_out()->f32{0.5}
fn bend_active()->bool{true}
fn is_on(v:&bool)->bool{*v}
fn is_origin(v:&[f32;3])->bool{*v==[0.;3]}
fn bend_rotation()->[f32;4]{[0.,0.,0.,1.]}
fn is_unturned(v:&[f32;4])->bool{*v==bend_rotation()}
impl BendVolume{
    pub(crate) fn sized(size:[f32;3])->Self{
        Self{size,offset:[0.;3],rotation:bend_rotation(),edge:bend_edge(),strength:bend_strength(),flex:bend_flex(),ease_in:bend_ease_in(),ease_out:bend_ease_out(),active:true}
    }
    pub fn check(&self)->crate::Result<()>{
        let ok=|v:f32,lo:f32,hi:f32|(lo..=hi).contains(&v);
        if !self.size.iter().all(|v|ok(*v,0.05,16.)){return Err("size axes must be within 0.05-16 m".into())}
        if !self.offset.iter().all(|v|ok(*v,-100.,100.)){return Err("offset must be within ±100 m".into())}
        if !((self.rotation.iter().map(|v|v*v).sum::<f32>()-1.).abs()<0.001){return Err("rotation must be a unit quaternion".into())}
        if !ok(self.edge,0.01,4.){return Err("edge must be within 0.01-4 m".into())}
        if !ok(self.strength,0.,1.){return Err("strength must be within 0-1".into())}
        if !ok(self.flex,0.01,1.){return Err("flex must be within 0.01-1".into())}
        if !ok(self.ease_in,0.,10.)||!ok(self.ease_out,0.,10.){return Err("easeIn and easeOut must be within 0-10 seconds".into())}
        Ok(())
    }
}

pub fn valid_id(s:&str)->bool{
    !s.is_empty()&&s.len()<=96&&s.as_bytes()[0].is_ascii_alphanumeric()&&s.chars().all(|c|c.is_ascii_alphanumeric()||"_-.".contains(c))
}
pub fn valid_color(s:&str)->bool{s.len()==7&&s.starts_with('#')&&s[1..].chars().all(|v| v.is_ascii_hexdigit())}
#[derive(Debug,Serialize,Deserialize,Clone,PartialEq)]
pub struct Issue{pub rule:String,pub path:String,pub message:String}
#[derive(Default,Debug,Serialize,Deserialize,Clone,PartialEq)]
pub struct Counts {#[serde(default,skip_serializing_if="zero")]pub players:usize,pub soldiers:usize,pub horses:usize,pub siege:usize,pub groups:usize,pub sides:Vec<usize>}

fn zero(v:&usize)->bool{*v==0}
impl Project {
    pub fn by_id(&self,id:&str)->Option<&Entity> {self.scene.entities.iter().find(|e|e.id==id)}
    pub fn budgets(&self)->crate::ResolvedBudgets{
        self.game.budgets.as_ref().and_then(|b|b.resolve().ok()).unwrap_or_default()
    }
    pub fn side(&self,id:&str)->Option<usize> {self.game.armies.iter().position(|a|a.id==id)}
    pub fn counts(&self)->Counts{
        let mut c=Counts{sides:vec![0;self.game.armies.len()],..Default::default()};
        c.players=self.scene.entities.iter().filter(|e|e.components.player.is_some()).count();
        for f in self.scene.entities.iter().filter_map(|e|e.components.formation.as_ref()){
            c.groups+=1;c.soldiers+=f.count as usize;
            if let Some(t)=self.side(&f.owner){c.sides[t]+=f.count as usize;}
            if f.kind==Role::Cavalry{c.horses+=f.count as usize;}
            if f.kind==Role::Siege{c.siege+=1;}
        } c
    }
    pub fn validate(&self)->Result<()>{
        let v=self.issues();
        if v.is_empty(){Ok(())}else{Err(serde_json::to_string(&v).unwrap())}
    }
    pub fn validate_with_plugins(&self,registry:&crate::plugin::PluginRegistry)->Result<()>{
        let v=self.issues_with_plugins(registry);
        if v.is_empty(){Ok(())}else{Err(serde_json::to_string(&v).unwrap())}
    }
    pub fn issues(&self)->Vec<Issue>{
        self.issues_with_plugins(&crate::plugin::global_sim_registry())
    }
    pub fn issues_with_plugins(&self,registry:&crate::plugin::PluginRegistry)->Vec<Issue>{
        let mut issues=Vec::new();
        let mut check=|ok:bool,rule:&str,path:&str,message:&str|if !ok{issues.push(Issue{rule:rule.into(),path:path.into(),message:message.into()})};
        let resolved_budgets=match &self.game.budgets{
            Some(b)=>match b.resolve(){
                Ok(r)=>r,
                Err(e)=>{check(false,"game.budgets","game.budgets",&e);crate::ResolvedBudgets::default()}
            },
            None=>crate::ResolvedBudgets::default(),
        };
        if !self.game.plugin_configs.is_empty() {
            for id in self.game.plugin_configs.keys() {
                check(
                    valid_id(id),
                    "plugin.id",
                    &format!("game.pluginConfigs.{id}"),
                    "Invalid plugin ID in game.pluginConfigs",
                );
                if let Some(plugin) = registry.get(id) {
                    for &dep in plugin.dependencies() {
                        check(
                            self.game.plugin_configs.contains_key(dep),
                            "plugin.dependency",
                            &format!("game.pluginConfigs.{id}"),
                            &format!(
                                "Plugin {id} requires dependency {dep} to be enabled in game.pluginConfigs"
                            ),
                        );
                    }
                }
            }
        }
        check(self.game.packages_match(),"package.lock","game.packageLock","Package graph, runtime or permissions disagree with the project lock");
        if let Some(passive)=&self.game.passive{
            check(self.game.play.is_none(),"plugin.conflict","game.passive","Choose exactly one extension host");
            check(!passive.plugins.is_empty(),"plugin.missing","game.passive","Install a plugin or omit the passive host");
            check(passive.levels.is_none()&&passive.sdk.is_none()&&passive.npc.is_none()
                && passive.state.is_null()&&passive.controls.is_null()&&passive.ui.is_null()&&passive.audio.is_null(),
                "plugin.controller","game.passive","A passive host may configure plugins, bindings, navigation and physics");
            if let Err(e)=passive.validate(){check(false,"plugin.invalid","game.passive",&e)}
            if let Err(e)=crate::plugins::Plan::from_project(self){check(false,"plugin.invalid","game.passive.plugins",&e)}
        }
        if let Some(play)=&self.game.play{
            check(play.bindings.is_empty(),"plugin.controller","game.play.bindings","Use Extensions on authored scene entities");
            if let Some(levels)=&play.levels && let Err(e)=levels.validate_project(self){
                check(false,"level.invalid","game.play.levels",&e)
            }
            if let Err(e)=crate::plugins::Plan::from_project(self){check(false,"plugin.invalid","game.play.plugins",&e)}
            if let Some(plan)=&play.sdk{
                if let Err(e)=plan.validate_project(self){check(false,"sdk.invalid","game.play.sdk",&e)}
            }
            if let Err(e)=play.validate(){check(false,"play.invalid","game.play",&e)}
            if let Err(e)=crate::npc::validate_project_entities(self){check(false,"npc.invalid","scene",&e)}
            check(self.game.armies.is_empty()&&!self.scene.entities.iter().any(|e|e.components.player.is_some()),"play.conflict","game.play","Script control owns its own player");
        }
        if let Err(message)=self.level(){check(false,"journey.level","scene",&message);}
        if let Err(message)=self.battle_settings(){check(false,"kit.parameters","kits/battle.companies",&message);}
        check(self.scene.schema==ENGINE_API&&self.game.schema==ENGINE_API,"schema.version","schema","Expected schema 1");
        check(self.game.scene==self.scene.scene&&valid_id(&self.scene.scene),"scene.reference","game.scene","Missing startup scene");
        check(valid_id(&self.game.id)&&!self.game.name.is_empty()&&self.game.name.len()<=100,"game.identity","game","Invalid game ID or name");
        check((1..=crate::MAX_PLAY_TICKS).contains(&self.game.tick_limit),"time.range","game.tickLimit",&format!("Must be within 1..{}", crate::MAX_PLAY_TICKS));
        check(self.game.armies.is_empty()||(2..=4).contains(&self.game.armies.len()),"armies.size","game.armies","Expected two to four seats");
        check(self.scripts.contains_key(&self.game.rules),"script.missing","game.rules","Gameplay script is missing");
        let mut ids=BTreeSet::new();
        for f in &self.game.armies {
            check(valid_id(&f.id)&&ids.insert(&f.id),"army.id",&f.id,"Invalid or repeated army ID");
            check(valid_color(&f.color)&&!f.name.is_empty()&&f.name.len()<64,"army.color",&f.id,"Expected name and #RRGGBB color");
            check(["oak","sun","river","thorn"].contains(&f.emblem.as_str()),"army.emblem",&f.id,"Expected oak, sun, river or thorn");
        }
        if let Err(message)=self.game.terrain().validate(){check(false,"terrain.invalid","game.terrain",&message)}
        if let Some(s)=&self.game.terrain().surfaces && let Err(e)=s.check_assets(self){
            check(false,"terrain.surface","game.terrain.surfaces",&e)
        }
        if let Some(water)=&self.game.terrain().hydrology && let Err(e)=water.validate_owners(self){
            check(false,"water.owner","game.terrain.hydrology",&e);
        }
        self.game.environment.check(self,&mut check);
        if let Some(graph)=&self.game.gpu{
            if let Err(message)=graph.check_project(self){check(false,"gpu.program","game.gpu",&message)}
        }
        let entity_limit = resolved_budgets.world.entities;
        if self.scene.entities.len() > entity_limit {
            let msg = format!(
                "Too many entities: {} exceeds configured limit {entity_limit} (raise game.budgets.world.entities)",
                self.scene.entities.len()
            );
            check(false, "scene.limit", "scene", &msg);
        }
        ids.clear();
        let (mut emitters,mut slots)=(0usize,0u32);
        let mut render_targets=0usize;
        let mut bends=0usize;
        let mut driven=BTreeSet::new();
        for e in &self.scene.entities {
            let id=&e.id;
            check(valid_id(id)&&ids.insert(id),"entity.id",id,"Invalid or repeated ID");
            let mut parent=e.parent.as_ref(); let mut seen=BTreeSet::new();
            while let Some(p)=parent {
                if !seen.insert(p)||seen.len()>32{check(false,"transform.cycle",id,"Parent cycle or hierarchy depth above 32");break;}
                let Some(pe)=self.by_id(p) else {check(false,"parent.missing",id,"Parent does not exist");break};
                check(pe.components.transform.scale==[1.;3],"transform.parent_scale",id,"Parent must have unit scale");
                parent=pe.parent.as_ref();
            }
            let c=&e.components;
            let tr=&c.transform;
            check(tr.translation.iter().all(|t| t.is_finite())&&tr.scale.iter().all(|v| v.is_finite()&&*v>0.)&&(tr.rotation.iter().map(|v|v*v).sum::<f32>()-1.).abs()<0.001,"transform.bounds",id,"Invalid position, scale or rotation quaternion");
            if let Some(f)=&c.formation{
                check(self.side(&f.owner).is_some(),"formation.owner",id,"Unknown owner");
                check(e.parent.is_none()&&tr.translation[0].abs()<=50.&&tr.translation[2].abs()<=50.,"formation.spawn",id,"Formation spawn must be a map root inside 50m");
                check(f.count>0&&f.count<=64&&f.columns>0&&f.columns<=f.count&&f.spacing_m>=f.kind.radius()as f32/50.&&f.spacing_m<=5.&&f.facing!=[0,0]&&f.facing.iter().all(|v|(-1000..=1000).contains(v)),"formation.slots",id,"Invalid rank width, facing or spacing");
                check(f.kind!=Role::Siege||f.count==2,"formation.crew",id,"Each siege group must have exactly two crew");
            }
            if let Some(p)=&c.prop{
                check(valid_color(&p.tint)&&(0.0..=1.).contains(&p.roughness)&&(0.0..=1.).contains(&p.metallic)&&p.size.iter().all(|s|s.is_finite()&&*s>0.),"material.range",id,"Invalid material or dimensions");
                check(["box","tree","pine","rock","ruin","arch","cart","tower","wall","shrub","tent","banner","bridge","house","mesh","torch","water","windmill","fence"].contains(&p.kind.as_str()),"prop.kind",id,"Unknown prop type");
                if let Some(a)=&p.asset{check(self.assets.contains_key(a),"asset.missing",id,"Unknown source asset")}
                check(p.kind!="mesh"||p.asset.is_some(),"asset.reference",id,"A mesh requires an asset");
            }
            if let Some(l)=&c.light{
                if let Some(link)=&l.when_complete{
                    check(self.by_id(link).is_some_and(|e|e.components.interaction.is_some()),"light.trigger",id,"whenComplete needs an existing interaction");
                }
                if let Some(link)=&l.emissive{
                    check(driven.insert(link)&&self.by_id(link).is_some_and(|e|e.components.prop.as_ref().is_some_and(|p|p.kind=="torch")),"light.emissive",id,"emissive needs a torch driven by a single light");
                }
                check(l.scattering.is_none_or(|g|(0.0..=4.).contains(&g)),"light.scattering",id,"Use an in-scattering gain in 0–4");
                check(l.spot.as_ref().is_none_or(|s|s.valid()),"light.spot",id,"Use a nonzero local direction and 0 ≤ inner < outer ≤ 89 degrees");
                if let Some(Err(message))=l.source.as_ref().map(|s|s.check(l.radius,l.spot.is_some())){check(false,"light.source",id,message)}
                check(l.profile.as_ref().is_none_or(|q|l.spot.is_some()&&q.roll.is_finite()&&q.roll.abs()<=360.&&self.assets.get(&q.asset).is_some_and(|a|a.format=="profile")),"light.profile",id,"A profile needs a spot light, a roll within ±360° and an imported profile asset");
                check(valid_color(&l.color)&&l.radius.is_finite()&&l.radius>0.&&l.lumens.is_finite()&&l.lumens>=0.,"light.range",id,"Invalid light units");
            }
            if let Some(d)=&c.collider{check(d.radius.is_finite()&&d.radius>0.,"collider.radius",id,"Radius must be finite and positive")}
            if let Some(d)=&c.camera{
                if let Some(g)=d.grade{if let Err(msg)=g.validate(){check(false,"camera.grade",id,&msg)}}
                if let Some(o)=d.optics{if let Err(msg)=o.compile(d.fov,1.){check(false,"camera.optics",id,&msg)}}
                if let Err(msg)=validate_clip_planes(d.near_meters,d.far_meters){check(false,"camera.clip",id,&msg)}
                if let Err(msg)=validate_viewmodel(d.viewmodel_fov,d.viewmodel_near_meters){check(false,"camera.viewmodel",id,&msg)}
                check(d.fov>=1.&&d.fov<=175.&&d.target.iter().all(|v|v.is_finite()),"camera.bounds",id,"Invalid camera target or field of view")}
            if let Some(rt)=&c.render_target{
                render_targets+=1;
                check(render_targets<=MAX_RENDER_TARGETS,"renderTarget.capacity",id,"Scene has more than 4 render targets");
                if let Err(msg)=validate_clip_planes(rt.near_meters,rt.far_meters){check(false,"renderTarget.clip",id,&msg)}
                let eye=self.position(e);
                let distinct=(glam::Vec3::from_array(eye)-glam::Vec3::from_array(rt.target)).length_squared()>=0.0001;
                check(
                    rt.target.iter().all(|v|v.is_finite()&&v.abs()<=10000.)
                        &&distinct
                        &&rt.fov.is_finite()&&(5.0..=155.).contains(&rt.fov)
                        &&rt.roll.is_finite()&&rt.roll.abs()<=100.
                        &&rt.size.iter().all(|&s|(64..=1024).contains(&s)&&s%2==0)
                        &&rt.every<=60
                        &&rt.exposure.is_finite()&&(0.05..=16.).contains(&rt.exposure),
                    "renderTarget.bounds",
                    id,
                    "Invalid renderTarget target, FOV (5-155), roll, even size (64-1024), cadence (0-60) or exposure (0.05-16)"
                );
                check(
                    rt.hide.len()<=2&&rt.hide.iter().all(|h|self.by_id(h).is_some()),
                    "renderTarget.hide",
                    id,
                    "renderTarget.hide accepts up to 2 existing entity IDs"
                );
            }
            if let Some(v)=&c.visual{if let Err(message)=v.validate(self){check(false,"visual.invalid",id,&message)}}
            if let Some(driver)=&c.driver{
                check(self.game.play.as_ref().is_some_and(|s|s.sdk.is_some())||(driver.pool.is_none()&&driver.bindings.is_empty()&&driver.components.is_empty()),"sdk.required",id,"Actor bindings and pools need a play.sdk contract");
            }
            if !c.extensions.is_empty() && self.game.host().is_none(){check(false,"plugin.invalid",id,"Extensions require an installed module")}
            for pid in c.plugin_data.keys() {
                check(
                    valid_id(pid),
                    "plugin.data_id",
                    &format!("{id}.PluginData.{pid}"),
                    "Invalid plugin ID in entity pluginData",
                );
            }
            if let Some(v)=&c.body{if let Err(message)=v.validate(){check(false,"physics.invalid",id,&message)}}
            if let Some(d)=&c.decal{
                check(d.valid(),"decal.bounds",id,"Invalid decal settings");
                check(d.surfaces().all(|s|self.assets.get(s).is_some_and(|a|a.format=="surface")),"decal.texture",id,"A decal texture or emissive map must name a surface asset");
            }
            if let Some(v)=&c.bend_volume{
                bends+=1;
                check(bends<=crate::MAX_BENDS,"bendVolume.capacity",id,"Scene has more than 8 bend volumes");
                if let Err(message)=v.check(){check(false,"bendVolume.bounds",id,&message)}
            }
            if let Some(d)=&c.emitter{check(matches!(d.kind.as_str(),"smoke"|"dust"|"mist"|"motes"|"embers")&&valid_color(&d.color)&&d.rate.is_finite()&&d.rate>=0.,"emitter.bounds",id,"Invalid emitter settings");
                if let Some(config)=&d.simulation{
                    emitters+=1;slots=slots.saturating_add(config.capacity);
                    let pb=resolved_budgets.particles;
                    if let Err(error)=config.validate_with_max(pb.per_emitter){check(false,"emitter.simulation",id,&error)}
                    if emitters>pb.emitters||slots>pb.slots{
                        let msg=format!("Particle budget exceeded: observed {emitters} GPU emitters and {slots} slots, configured limit is {} emitters and {} slots per scene",pb.emitters,pb.slots);
                        check(false,"emitter.capacity",id,&msg);
                    }
                }
            }
        }
        for (id,instance) in &self.scene.instances{
            check(self.by_id(id).is_some()&&self.scene.prefabs.contains_key(&instance.prefab),"prefab.binding",id,"Missing prefab or instance");
            for (node_path, child_id) in &instance.nodes {
                check(self.by_id(child_id).is_some(), "prefab.binding", &format!("{id}/{node_path}"), "Missing prefab instance child entity");
            }
        }
        for k in self.scene.prefabs.keys(){check(valid_id(k),"prefab.name",k,"Invalid prefab name");}
        for k in self.scene.prefab_trees.keys(){
            check(valid_id(k)&&self.scene.prefabs.contains_key(k),"prefab.name",k,"Invalid or unindexed prefab tree");
            match self.scene.expand_prefab(k) {
                Ok(nodes) => {
                    for node in &nodes {
                        let tr = &node.components.transform;
                        check(
                            tr.translation.iter().all(|t| t.is_finite())
                                && tr.scale.iter().all(|v| v.is_finite() && *v > 0.)
                                && (tr.rotation.iter().map(|v| v * v).sum::<f32>() - 1.).abs() < 0.001,
                            "transform.bounds",
                            &format!("{k}/{}", node.path),
                            "Invalid prefab node position, scale or rotation quaternion",
                        );
                    }
                }
                Err(msg) => {
                    let rule = if msg.contains("cycle") {
                        "prefab.cycle"
                    } else if msg.contains("depth") {
                        "prefab.depth"
                    } else if msg.contains("unknown prefab") {
                        "prefab.missing"
                    } else {
                        "prefab.tree"
                    };
                    check(false, rule, k, &msg);
                }
            }
        }
        let c=self.counts();
        check(c.groups<=MAX_GROUPS&&c.soldiers<=MAX_SOLDIERS,"scene.capacity","scene","Scene exceeds group or member capacity");
        check(c.sides.iter().all(|v|*v>0),"army.empty","game.armies","All armies need members");
        for r in &self.game.requirements{check(self.kits.contains_key(r),"kit.missing",r,"Required kit not installed")}
        issues
    }
    /// Root-relative position before adding the height of the root's ground.
    pub fn position(&self,e:&Entity)->[f32;3]{
        use glam::{Vec3,Quat};
        let mut v=Vec3::from_array(e.components.transform.translation);
        let mut current=e;
        for _ in 0..32{
            let Some(parent)=current.parent.as_ref().and_then(|id|self.by_id(id))else{break};
            let tr=&parent.components.transform;
            v=Vec3::from_array(tr.translation)+Quat::from_array(tr.rotation).normalize()*v;
            current=parent;
        }
        v.to_array()
    }
    pub fn uses_scene_graph(&self)->bool{
        self.game.play.as_ref().and_then(|p|p.sdk.as_ref()).is_some_and(crate::sdk::Config::uses_scene_graph)
    }
    pub fn simulation_id(&self)->String{
        let items=self.scene.entities.iter().filter(|e| e.components.formation.is_some()||e.components.collider.is_some())
        .map(|e|(&e.id,e.components.formation.as_ref().map(|_|&e.name),self.position(e),&e.components.formation,&e.components.collider,&e.components.custom)).collect::<Vec<_>>();
        let gameplay=self.scene.entities.iter().filter(|e|e.components.player.is_some()||e.components.walkable.is_some()||e.components.goal.is_some()||e.components.interaction.is_some()).map(|e|(&e.id,self.position(e),&e.components.player,&e.components.goal,&e.components.interaction,&e.components.walkable,&e.components.custom)).collect::<Vec<_>>();
        let actors=self.scene.entities.iter().filter(|e|e.components.driver.is_some()||e.components.body.is_some()).map(|e|(&e.id,&e.components.transform,&e.components.driver,&e.components.body,crate::visual::signature(self,e.components.visual.as_ref()))).collect::<Vec<_>>();
        let ground=self.game.terrain.as_ref().map(|t|(&t.form,&t.water,t.seed,t.elevation,t.relief,t.wavelength,t.center,t.radius,t.shore,t.max_grade,t.wade_depth,&t.brushes,&t.field,self.game.environment.water_y));
        // The export cache changes package bytes only, never replay identity.
        let mut play=std::borrow::Cow::Borrowed(&self.game.play);
        if crate::levels::stream::cooked::budget(self)>0
            && let Some(s)=play.to_mut().as_mut().and_then(|g|g.levels.as_mut())
                .and_then(|l|l.cells.as_mut()).and_then(|g|g.stream.as_mut()){
            s.budget.navigation_cache_kib=0;
        }
        let base=fingerprint(&(ENGINE_API,(&*play,actors),ground,gameplay,self.game.seed,self.game.tick_limit,&self.game.armies.iter().map(|a|&a.id).collect::<Vec<_>>(),items,&self.game.rules,self.battle_settings().ok()));
        let base=if self.uses_scene_graph(){
            let graph=self.scene.entities.iter().map(|e|(&e.id,&e.name,&e.parent,&e.tags,&e.components.transform,&e.components.light,&e.components.emitter)).collect::<Vec<_>>();
            fingerprint(&(base,"sceneGraph.v1",graph))
        }else{base};
        let base=if let Some(host)=&self.game.passive{fingerprint(&(base,"passive.v1",host))}else{base};
        let base=crate::plugins::simulation::bind(self,base);
        let base=if let Some(h)=&self.game.terrain().hydrology{fingerprint(&(base,h))}else{base};
        let npc_entities:Vec<_>=self.scene.entities.iter().filter(|e|e.components.policy.is_some()||e.components.spot.is_some()).map(|e|(&e.id,&e.parent,&e.components.transform,&e.components.policy,&e.components.spot)).collect();
        let base=if !npc_entities.is_empty(){fingerprint(&(base,"npc-components.v1",npc_entities))}else{base};
        let base=if self.game.budgets.is_some(){fingerprint(&(base,"budgets.v1",self.budgets()))}else{base};
        let world_emitters:Vec<_>=self.scene.entities.iter()
            .filter(|e|e.components.emitter.as_ref().and_then(|em|em.simulation.as_ref()).is_some_and(|c|c.space==crate::particles::Space::World))
            .map(|e|(&e.id,&e.parent,&e.components.transform,&e.components.emitter))
            .collect();
        let base=if !world_emitters.is_empty(){fingerprint(&(base,"world-emitters.v1",world_emitters))}else{base};
        let base=if let Some(gpu)=&self.game.gpu{
            let m_ids:Vec<&str>=gpu.materials.iter().map(|m|m.id.as_str()).collect();
            let p_ids:Vec<&str>=gpu.passes.iter().map(|p|p.id.as_str()).collect();
            fingerprint(&(base,"gpu-ids.v1",m_ids,p_ids))
        }else{base};
        let render_targets:Vec<_>=self.scene.entities.iter()
            .filter(|e|e.components.render_target.is_some())
            .map(|e|(&e.id,self.position(e),&e.components.render_target))
            .collect();
        let base=if !render_targets.is_empty(){fingerprint(&(base,"render-targets.v1",render_targets))}else{base};
        let bends:Vec<_>=self.scene.entities.iter()
            .filter(|e|e.components.bend_volume.is_some())
            .map(|e|(&e.id,&e.parent,self.position(e),&e.components.transform,&e.components.bend_volume))
            .collect();
        let base=if !bends.is_empty(){fingerprint(&(base,"bend-volumes.v1",bends))}else{base};
        let base=if !self.game.plugin_configs.is_empty(){fingerprint(&(base,"plugin-configs.v1",&self.game.plugin_configs))}else{base};
        let plugin_data:Vec<_>=self.scene.entities.iter()
            .filter(|e|!e.components.plugin_data.is_empty())
            .map(|e|(&e.id,&e.parent,&e.components.transform,&e.components.plugin_data))
            .collect();
        let base=if !plugin_data.is_empty(){fingerprint(&(base,"plugin-data.v1",plugin_data))}else{base};
        if let Some(layout)=crate::levels::layout_signature(self){fingerprint(&(base,layout))}else{base}
    }
}

impl Environment{
    fn check(&self,p:&Project,check:&mut dyn FnMut(bool,&str,&str,&str)){
        let env=self;
        if let Some(a)=&env.atmosphere{
            if let Err(error)=a.validate(){check(false,"environment.atmosphere","game.environment.atmosphere",&error)}
        }
        if let Some(grade)=env.grade{
            if let Err(msg)=grade.validate(){check(false,"environment.grade","game.environment.grade",&msg)}
        }
        if let Err(error)=crate::reflections::validate(&env.reflection_probes){
            check(false,"environment.reflections","game.environment.reflectionProbes",&error)
        }
        if let Some(s)=&env.sky{
            check(s.asset.as_ref().is_none_or(|k|p.assets.get(k).is_some_and(|v|v.format=="sky")),"sky.reference","game.environment.sky","Import the sky asset before selecting it");
            check(valid_color(&s.tint)&&s.yaw.abs()<100.&&(0.0..=64.).contains(&s.brightness)&&(0.0..=64.).contains(&s.ambient),"sky.parameters","game.environment.sky","Sky tint, orientation or radiance out of range");
        }
        check((0.0..=10.).contains(&env.sun_strength)&&(0.1..=4.).contains(&env.exposure)&&(0.0..=2.).contains(&env.vegetation)&&(0.0..=4.).contains(&env.fog)&&crate::climate::light::valid_direction(env.sun)&&env.wind.abs()<=10.&&(0.0..=1.).contains(&env.rain)&&(0.0..=1.).contains(&env.clouds)&&env.water_y.abs()<=10.&&(0.0..=60.).contains(&env.day_cycle),"environment.range","environment","Invalid sun, weather or exposure value");
    }
    pub(crate) fn validate_level(&self,p:&Project)->Result<()>{
        let mut result=Ok(());
        self.check(p,&mut |ok,_,_,message|if !ok {result=Err(message.to_owned())});
        result
    }
}
