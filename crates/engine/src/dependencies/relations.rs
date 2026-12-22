//! Semantic records embedded in larger files. No textual guesses about
//! arbitrary source code. Emit only declared, versioned relationships.
use super::{Graph, asset, entity, file};
use serde_json::json;
use std::collections::BTreeMap;
use world::{Project, digest, fingerprint, levels};

impl Graph {
    pub(super) fn domains(&mut self, p: &Project) {
        self.planes(p);
        self.graphics(p);
        self.materials(p);
        self.behaviors(p);
        self.audio(p);
        self.levels(p);
    }
    fn planes(&mut self, p: &Project) {
        if p.ui.is_null() {
            return;
        }
        for (form, kind) in [("fonts", "font"), ("images", "image")] {
            for (alias, id) in p.ui[form].as_object().into_iter().flatten() {
                let key = format!("ui:{kind}:{alias}");
                self.node(
                    key.clone(),
                    "binding",
                    &fingerprint(id),
                    json!({"role":kind,"alias":alias,"resource":id}),
                );
                self.edge("interface", &key, "compiled UI resource");
                self.edge(&key, "file:ui/config.json", "resource alias");
                if let Some(name) = id.as_str().filter(|n| p.assets.contains_key(*n)) {
                    self.edge(&key, &asset(name), "prepared UI resource");
                }
            }
        }
        let plane = &p.ui["plane"];
        if !plane.is_object() {
            return;
        }
        self.node(
            "plane".into(),
            "plane",
            &fingerprint(plane),
            json!({"axis":plane["axis"]}),
        );
        self.edge("interface", "plane", "orthographic rendering");
        self.edge("plane", "file:ui/config.json", "plane configuration");
        if let Some(target) = plane["follow"].as_str() {
            self.edge("plane", &entity(target), "camera target")
        }
        for (id, sprite) in plane["sprites"].as_object().into_iter().flatten() {
            let key = format!("sprite:{id}");
            self.node(
                key.clone(),
                "sprite",
                &fingerprint(sprite),
                json!({"image":sprite["image"],"region":sprite["region"]}),
            );
            self.edge("plane", &key, "sprite layer");
            self.edge(&key, &entity(id), "sprite pose");
            if let Some(image) = sprite["image"].as_str() {
                self.edge(&key, &format!("ui:image:{image}"), "sprite atlas")
            }
        }
        for (i, tile) in super::members(&plane["tiles"]).enumerate() {
            let key = format!("tiles:{i}");
            self.node(
                key.clone(),
                "tiles",
                &fingerprint(tile),
                json!({"image":tile["image"],"layer":tile["layer"]}),
            );
            self.edge("plane", &key, "tile map");
            if let Some(image) = tile["image"].as_str() {
                self.edge(&key, &format!("ui:image:{image}"), "tile atlas")
            }
        }
    }

    fn graphics(&mut self, p: &Project) {
        let Some(g) = &p.game.gpu else { return };
        self.node(
            "gpu".into(),
            "graphics",
            &fingerprint(g),
            json!({"version":g.version}),
        );
        self.edge("file:game.json", "gpu", "authored GPU work");
        let mut outputs = BTreeMap::<String, String>::new();
        for m in &g.materials {
            let key = format!("material:{}", m.id);
            let shader = format!("wgsl:{}", digest(m.source.as_bytes()));
            self.node(
                shader.clone(),
                "wgsl",
                &digest(m.source.as_bytes()),
                json!({"bytes":m.source.len()}),
            );
            self.node(
                key.clone(),
                "material",
                &fingerprint(m),
                json!({"terrain":m.terrain}),
            );
            self.edge("gpu", &key, "material function");
            self.edge(&key, &shader, "surface program");
            for id in &m.entities {
                self.edge(&entity(id), &key, "authored surface")
            }
        }
        for pass in &g.passes {
            let key = format!("pass:{}", pass.id);
            let shader = format!("wgsl:{}", digest(pass.source.as_bytes()));
            self.node(
                shader.clone(),
                "wgsl",
                &digest(pass.source.as_bytes()),
                json!({"bytes":pass.source.len()}),
            );
            self.node(
                key.clone(),
                "pass",
                &fingerprint(pass),
                json!({"stage":pass.stage,"reads":pass.inputs,"writes":pass.output}),
            );
            self.edge("gpu", &key, "screen pass");
            self.edge(&key, &shader, "shader function");
            for input in &pass.inputs {
                if let Some(id) = outputs.get(input) {
                    self.edge(&key, id, &format!("reads {input}"))
                } else if input == "scene" {
                    for m in &g.materials {
                        self.edge(&key, &format!("material:{}", m.id), "scene surface input")
                    }
                }
            }
            outputs.insert(pass.output.clone(), key);
        }
    }

    fn materials(&mut self, p: &Project) {
        for (id, func) in &p.material_functions {
            let key = format!("material-function:{id}");
            let shader = format!("wgsl:{}", digest(func.body.as_bytes()));
            self.node(
                shader.clone(),
                "wgsl",
                &digest(func.body.as_bytes()),
                json!({"bytes": func.body.len()}),
            );
            self.node(
                key.clone(),
                "materialFunction",
                &fingerprint(func),
                json!({"returns": func.returns, "params": func.params.len()}),
            );
            self.edge(&key, &file(&format!("material-functions/{id}.json")), "material function source");
            self.edge(&key, &shader, "WGSL helper body");
        }
        for (id, mat) in &p.materials {
            let key = format!("material:{id}");
            self.node(
                key.clone(),
                "material",
                &fingerprint(mat),
                json!({"blend": mat.blend, "programmable": mat.is_programmable(), "params": mat.params.len()}),
            );
            self.edge("scene", &key, "project material");
            self.edge(&key, &file(&format!("materials/{id}.json")), "material definition");
            for fn_name in &mat.functions {
                self.edge(&key, &format!("material-function:{fn_name}"), "imports material function");
            }
            for surf in mat.referenced_surfaces() {
                if p.assets.contains_key(&surf) {
                    self.edge(&key, &asset(&surf), "material surface texture");
                }
            }
            for (reason, src) in [("surface shader", &mat.surface), ("mask shader", &mat.mask)] {
                if let Some(code) = src {
                    let shader = format!("wgsl:{}", digest(code.as_bytes()));
                    self.node(
                        shader.clone(),
                        "wgsl",
                        &digest(code.as_bytes()),
                        json!({"bytes": code.len()}),
                    );
                    self.edge(&key, &shader, reason);
                }
            }
        }
        for (id, inst) in &p.material_instances {
            let key = format!("material-instance:{id}");
            self.node(
                key.clone(),
                "materialInstance",
                &fingerprint(inst),
                json!({"parent": inst.parent, "overrides": inst.params.len()}),
            );
            self.edge("scene", &key, "project material instance");
            self.edge(&key, &file(&format!("material-instances/{id}.json")), "material instance definition");
            self.edge(&key, &format!("material:{}", inst.parent), "parent material");
            if let Some(surf) = &inst.base_surface
                && p.assets.contains_key(surf)
            {
                self.edge(&key, &asset(surf), "instance base surface");
            }
            if let Some(parent) = p.materials.get(&inst.parent) {
                for (name, val) in &inst.params {
                    if parent
                        .params
                        .get(name)
                        .is_some_and(|s| s.kind == world::materials::ParamKind::Surface)
                        && let world::materials::ParamValue::Text(surf) = val
                        && !surf.is_empty()
                        && p.assets.contains_key(surf)
                    {
                        self.edge(&key, &asset(surf), "instance surface parameter");
                    }
                }
            }
        }
        if let Some(surfaces) = &p.game.terrain().surfaces {
            for id in p.materials.keys() {
                for reason in surfaces.users(id) {
                    self.edge("scene", &format!("material:{id}"), &reason);
                }
            }
            for id in p.material_instances.keys() {
                for reason in surfaces.users(id) {
                    self.edge("scene", &format!("material-instance:{id}"), &reason);
                }
            }
        }
        for (asset_id, a) in &p.assets {
            if !matches!(a.format.as_str(), "model" | "glb" | "gltf") {
                continue;
            }
            if let Some(refs) = a.settings["report"]["materialRefs"].as_object() {
                for (slot, val) in refs {
                    let Some(target) = val.as_str() else { continue };
                    let reason = format!("model slot {slot}");
                    if p.materials.contains_key(target) {
                        self.edge(&asset(asset_id), &format!("material:{target}"), &reason);
                    } else if p.material_instances.contains_key(target) {
                        self.edge(&asset(asset_id), &format!("material-instance:{target}"), &reason);
                    } else if p.assets.contains_key(target) {
                        self.edge(&asset(asset_id), &asset(target), &reason);
                    }
                }
            }
        }
    }

    fn behaviors(&mut self, p: &Project) {
        let Some(play) = p.game.play.as_ref() else { return };
        for (id, plugin) in &play.plugins {
            let key = format!("plugin:{id}");
            let bytes = format!("wasm:{}", plugin.digest);
            self.node(key.clone(),"plugin",&fingerprint(plugin),json!({"version":plugin.manifest.version,"abi":plugin.manifest.abi,"grants":plugin.grants}));
            self.node(bytes.clone(), "wasm", &plugin.digest, json!({}));
            self.edge(&key, &bytes, "extension module");
            self.edge("file:game.json", &key, "pinned extension");
        }
        let Some(sdk) = &play.sdk else { return };
        for (name, schema) in &sdk.components {
            let key = format!("component:{name}");
            self.node(key.clone(), "component", &fingerprint(schema), json!({}));
            self.edge("file:game.json", &key, "component schema");
        }
        for (name, schema) in &sdk.events {
            let key = format!("event:{name}");
            self.node(key.clone(), "event", &fingerprint(schema), json!({}));
            self.edge("file:game.json", &key, "event schema");
        }
        let mut pools: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for e in &p.scene.entities {
            let Some(driver) = &e.components.driver else {
                continue;
            };
            if let Some(pool) = &driver.pool {
                pools.entry(pool).or_default().push(&e.id)
            }
            for name in driver.components.keys() {
                self.edge(
                    &entity(&e.id),
                    &format!("component:{name}"),
                    "instantiated data",
                )
            }
        }
        for (id, entities) in pools {
            let key = format!("pool:{id}");
            self.node(
                key.clone(),
                "pool",
                &fingerprint(&entities),
                json!({"capacity":entities.len()}),
            );
            for name in entities {
                self.edge(&key, &entity(name), "bounded spawn slot")
            }
            if p.scene.prefabs.contains_key(id) {
                self.edge(&key, &format!("prefab:{id}"), "spawn prefab")
            }
        }
        for (id, script) in &sdk.libraries {
            let key = format!("library:{id}");
            self.node(key.clone(), "library", &fingerprint(script), json!({"script":script}));
            self.edge("file:game.json", &key, "registered library");
            self.edge(&key, &format!("script:{script}"), "library implementation");
        }
        for (id, b) in &sdk.behaviors {
            let key = format!("behavior:{id}");
            self.node(
                key.clone(),
                "behavior",
                &fingerprint(b),
                json!({"version":b.version,"interval":b.interval,"batch":b.batch}),
            );
            self.edge("file:game.json", &key, "registered behavior");
            self.edge(&key, &format!("script:{}", b.script), "behavior module");
            for plugin in &b.plugins {
                self.edge(&key, &format!("plugin:{plugin}"), "declared extension")
            }
            for name in &b.spawn {
                self.edge(&key, &format!("pool:{name}"), "spawn capability")
            }
            for (fields, kind, reason) in [
                (&b.read, "component", "reads"),
                (&b.write, "component", "writes"),
                (&b.subscribe, "event", "subscribes"),
                (&b.publish, "event", "publishes"),
            ] {
                for name in fields {
                    let target = format!("{kind}:{name}");
                    if self.nodes.contains_key(&target) {
                        self.edge(&key, &target, reason)
                    }
                }
            }
            for (kit, data) in &p.kits {
                if data["sdk"]["behaviors"].get(id).is_some() {
                    self.edge(
                        &key,
                        &file(&format!("kits/{kit}.json")),
                        "behavior contract",
                    )
                }
            }
        }
    }
    fn audio(&mut self, p: &Project) {
        let audio = crate::audio::effective(p);
        if !audio.is_object() {
            return;
        }
        self.node("audio".into(), "audio", &fingerprint(&audio), json!({}));
        if p.game.play.as_ref().is_some_and(|g| g.audio.is_object()) {
            self.edge("file:game.json", "audio", "simulation sound configuration")
        }
        if p.ui["presentation"]["audio"].is_object() {
            self.edge("interface", "audio", "presentation sounds")
        }
        for (name, data, loaded) in crate::audio::budget::entries(&audio) {
            if data.is_null() {
                continue;
            }
            let key = format!("audio:{name}");
            self.node(
                key.clone(),
                "cue",
                &fingerprint(data),
                json!({"route":name,"inLoadOrder":loaded}),
            );
            self.edge("audio", &key, "sample route");
            if let Some(id) = data["file"].as_str() {
                self.edge(&key, &asset(id), "sound sample")
            }
        }
        for (name, graph) in audio["graphs"].as_object().into_iter().flatten() {
            let key = format!("graph:{name}");
            self.node(
                key.clone(),
                "soundGraph",
                &fingerprint(graph),
                json!({"bus":graph["bus"]}),
            );
            self.edge("audio", &key, "procedural sound")
        }
    }
    fn levels(&mut self, p: &Project) {
        let Some(config) = levels::config(p) else {
            return;
        };
        let layout = levels::Layout::new(p, config);
        if let Err(message) = &layout {
            self.warnings
                .push(json!({"reason":message,"kind":"levels"}))
        }
        for (name, def) in &config.scenes {
            let key = format!("level:{name}");
            self.node(
                key.clone(),
                "level",
                &fingerprint(def),
                json!({"initial":&config.initial==name,"camera":def.camera}),
            );
            self.edge("scene", &key, "streamable level");
            self.edge(&key, "file:game.json", "level settings");
            if let Ok(layout) = &layout {
                for e in &p.scene.entities {
                    if layout.includes(&e.id, name) {
                        self.edge(&key, &entity(&e.id), "level membership")
                    }
                }
            }
            if let Some(camera) = &def.camera {
                self.edge(&key, &entity(camera), "level camera")
            }
            if let Some(id) = def
                .environment
                .as_ref()
                .unwrap_or(&p.game.environment)
                .sky
                .as_ref()
                .and_then(|s| s.asset.as_ref())
            {
                self.edge(&key, &asset(id), "sky source")
            }
            if let Some(surfaces) = def
                .terrain
                .as_ref()
                .unwrap_or_else(|| p.game.terrain())
                .surfaces
                .as_ref()
            {
                for id in p.assets.keys() {
                    for reason in surfaces.users(id) {
                        self.edge(&key, &asset(id), &reason)
                    }
                }
            }
        }
    }
}
