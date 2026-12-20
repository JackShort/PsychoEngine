//! Composable deterministic PCG pipeline emitting flat or nested Scene Graph
//! prefab instances with 3-way override preservation and tombstones.
use super::*;
use std::collections::{BTreeMap, BTreeSet};
use world::geometry::PcgGraph;
use world::{Entity, Instance, PrefabNodeOriginal, Transform, apply_component_override};

fn pcg_node_entity_id(root_id: &str, path: &str) -> Result<String> {
    if path.is_empty() {
        return Ok(root_id.to_string());
    }
    let candidate = format!("{root_id}--{}", path.replace('/', "--"));
    let out = if candidate.len() <= 96 && world::valid_id(&candidate) {
        candidate
    } else {
        let keep = root_id.len().min(72);
        format!(
            "{}--n_{}",
            &root_id[..keep],
            &world::fingerprint(&(root_id, path))[..18]
        )
    };
    id(&out)?;
    Ok(out)
}

fn apply_pcg_override(entity: &mut Entity, patch: &Value) -> Result<()> {
    let obj = patch.as_object().context("PCG override must be an object")?;
    let mut comp_patch = serde_json::Map::new();
    for (k, v) in obj {
        match k.as_str() {
            "name" => entity.name = v.as_str().context("override name must be a string")?.into(),
            "tags" => entity.tags = serde_json::from_value(v.clone())?,
            "components" => {
                let inner = v.as_object().context("override components must be an object")?;
                for (ck, cv) in inner {
                    comp_patch.insert(ck.clone(), cv.clone());
                }
            }
            _ => {
                comp_patch.insert(k.clone(), v.clone());
            }
        }
    }
    if !comp_patch.is_empty() {
        apply_component_override(&mut entity.components, &Value::Object(comp_patch))
            .map_err(anyhow::Error::msg)?;
    }
    Ok(())
}

pub(super) fn generate(p: &mut Project, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    ensure!(name.len() <= 64, "PCG recipe IDs may use 64 characters");
    let key = recipes::key(name);
    let old = p.scene.recipes.get(&key).cloned().unwrap_or(Value::Null);
    ensure!(
        old.is_null() || (old["kind"] == "pcg" && old["version"] == 1),
        "Geometry ID already used by a different recipe"
    );
    let spec = a.get("recipe").unwrap_or(&old["spec"]).clone();
    ensure!(!spec.is_null(), "Provide a PCG graph recipe");
    let graph: PcgGraph = decode(&spec)?;

    let prior: BTreeMap<String, Value> = decode(
        &old.get("originals")
            .cloned()
            .unwrap_or_else(|| json!({})),
    )?;
    // Evaluate clearance and tag exclusions against scene entities outside this recipe.
    let mut clean = p.clone();
    if !prior.is_empty() {
        let skip: BTreeSet<&str> = prior.keys().map(String::as_str).collect();
        clean.scene.entities.retain(|e| !skip.contains(e.id.as_str()));
        if let Some(play) = &mut clean.game.play {
            play.physics
                .joints
                .retain(|j| !skip.contains(j.a.as_str()) && !skip.contains(j.b.as_str()));
        }
    }
    let space = checked(AuthoredSpace::new(&clean))?;
    let eval = checked(graph.evaluate(&clean, Some(&space)))?;

    let terrain = p.game.terrain();
    let multi_sink = eval.sink_count > 1;
    let mut outputs = Vec::new();
    let mut new_bindings = BTreeMap::<String, Instance>::new();
    let mut spawned_roots = 0usize;

    for spawn in &eval.spawns {
        let root_id = if multi_sink {
            format!("{name}--{}--{}", spawn.node_id, spawn.slot)
        } else {
            format!("{name}--{}", spawn.slot)
        };
        let root_id = if root_id.len() <= 80 && world::valid_id(&root_id) {
            root_id
        } else {
            format!(
                "{}--p_{}",
                &name[..name.len().min(54)],
                &world::fingerprint(&(name, &spawn.node_id, spawn.slot))[..18]
            )
        };
        let expanded = checked(p.scene.expand_prefab(&spawn.prefab))?;
        if expanded.len() > 1 && spawn.transform.scale != [1., 1., 1.] {
            bail!(
                "PCG spawnPrefab {}: nested prefab {} with children requires unit scale [1,1,1]",
                spawn.node_id,
                spawn.prefab
            );
        }

        let valid_paths: BTreeSet<&str> = expanded.iter().map(|n| n.path.as_str()).collect();
        let mut norm_overrides = BTreeMap::new();
        for (ok, ov) in &spawn.overrides {
            let target = if ok.is_empty() || (ok == "root" && !valid_paths.contains("root")) {
                String::new()
            } else {
                ok.clone()
            };
            ensure!(
                valid_paths.contains(target.as_str()),
                "PCG spawnPrefab {}: unknown prefab node {target} in {}",
                spawn.node_id,
                spawn.prefab
            );
            norm_overrides.insert(target, ov.clone());
        }

        let mut node_ids: BTreeMap<String, String> = BTreeMap::new();
        let mut originals = BTreeMap::new();
        let mut root_original = world::Components::default();
        let mut stored_overrides = BTreeMap::new();

        for node in &expanded {
            let ent_id = pcg_node_entity_id(&root_id, &node.path)?;
            let parent_id = if node.path.is_empty() {
                None
            } else {
                let pp = node.parent.as_deref().unwrap_or("");
                Some(
                    node_ids
                        .get(pp)
                        .context("missing parent node in PCG prefab expansion")?
                        .clone(),
                )
            };
            let mut comps = node.components.clone();
            let mut tags = node.tags.clone();
            if node.path.is_empty() {
                root_original = node.components.clone();
                let t = &spawn.transform;
                let mut pos = t.translation;
                if terrain.form != world::Landform::Void {
                    pos[1] -= terrain.height(pos[0], pos[2]);
                }
                let q = (glam::Quat::from_array(t.rotation).normalize()
                    * glam::Quat::from_array(comps.transform.rotation).normalize())
                .normalize();
                comps.transform = Transform {
                    translation: pos,
                    rotation: q.to_array(),
                    scale: [
                        t.scale[0] * comps.transform.scale[0],
                        t.scale[1] * comps.transform.scale[1],
                        t.scale[2] * comps.transform.scale[2],
                    ],
                };
                if let Some(prop) = &mut comps.prop {
                    prop.variant = spawn.variation % 100;
                }
                for tag in &spawn.tags {
                    if !tags.contains(tag) {
                        tags.push(tag.clone());
                    }
                }
                if !tags.iter().any(|t| t == name) {
                    tags.push(name.into());
                }
            }
            let orig = PrefabNodeOriginal {
                name: node.name.clone(),
                parent: node.parent.clone(),
                tags: node.tags.clone(),
                components: node.components.clone(),
            };
            let mut ent = Entity {
                id: ent_id.clone(),
                name: node.name.clone(),
                parent: parent_id,
                tags,
                components: comps,
            };
            if let Some(ov) = norm_overrides.get(&node.path) {
                apply_pcg_override(&mut ent, ov)?;
                stored_overrides.insert(node.path.clone(), ov.clone());
            }
            node_ids.insert(node.path.clone(), ent_id);
            originals.insert(node.path.clone(), orig);
            outputs.push(ent);
        }
        new_bindings.insert(
            root_id,
            Instance {
                prefab: spawn.prefab.clone(),
                original: root_original,
                nodes: node_ids,
                originals,
                overrides: stored_overrides,
                removed: BTreeSet::new(),
            },
        );
        spawned_roots += 1;
    }

    let info = json!({
        "instances": spawned_roots,
        "entities": outputs.len(),
        "nodes": eval.stats,
    });
    let before_world: BTreeMap<String, glam::Mat4> = p
        .scene
        .entities
        .iter()
        .filter(|e| e.parent.is_some())
        .map(|e| (e.id.clone(), art::scene::entity_matrix(p, e)))
        .collect();
    let report = instances::sync(
        p,
        a,
        instances::Batch {
            kind: "pcg",
            spec,
            info,
            bounds: eval.bounds,
            outputs,
        },
    )?;

    detach_orphaned_children(p, &before_world);

    // Keep prefab instance bindings consistent with living PCG entities.
    let live_ids: BTreeSet<String> = p.scene.entities.iter().map(|e| e.id.clone()).collect();
    for (root_id, mut binding) in new_bindings {
        if live_ids.contains(&root_id) {
            binding.nodes.retain(|_, eid| live_ids.contains(eid));
            p.scene.instances.entry(root_id).or_insert(binding);
        }
    }
    p.scene.instances.retain(|rid, _| live_ids.contains(rid));

    Ok(report)
}

fn detach_orphaned_children(p: &mut Project, before_world: &BTreeMap<String, glam::Mat4>) {
    let live_ids: BTreeSet<String> = p.scene.entities.iter().map(|e| e.id.clone()).collect();
    let terrain = p.game.terrain().clone();
    for e in &mut p.scene.entities {
        if let Some(pid) = &e.parent {
            if !live_ids.contains(pid) {
                if let Some(m) = before_world.get(&e.id) {
                    let (scale, rot, mut tr) = m.to_scale_rotation_translation();
                    tr.y -= terrain.height(tr.x, tr.z);
                    e.components.transform = Transform {
                        translation: tr.to_array(),
                        rotation: rot.normalize().to_array(),
                        scale: scale.to_array(),
                    };
                }
                e.parent = None;
            }
        }
    }
}

pub(super) fn remove(p: &mut Project, name: &str) -> Result<Value> {
    let before_world: BTreeMap<String, glam::Mat4> = p
        .scene
        .entities
        .iter()
        .filter(|e| e.parent.is_some())
        .map(|e| (e.id.clone(), art::scene::entity_matrix(p, e)))
        .collect();
    let report = instances::remove(p, name)?;
    detach_orphaned_children(p, &before_world);
    let live_ids: BTreeSet<String> = p.scene.entities.iter().map(|e| e.id.clone()).collect();
    p.scene.instances.retain(|rid, _| live_ids.contains(rid));
    Ok(report)
}
