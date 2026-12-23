//! Dense placement cooks ordinary Visual instances. Model and primitive
//! geometry are shared by the existing visual catalog and draw planner.
use super::*;
use glam::{Quat, Vec3};
use std::collections::{BTreeMap, BTreeSet};
use crate::geometry::{Bounds, Footprint, Placement, Scatter, ScatterResult};
use world::{Body, Components, Entity, Shape, Transform, Visual};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Copies {
    curve: Curve,
    count: usize,
    #[serde(default)]
    scale_width: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Source {
    #[serde(default)]
    scatter: Option<Scatter>,
    #[serde(default)]
    path: Option<Copies>,
    #[serde(default)]
    transforms: Vec<Transform>,
    #[serde(default)]
    visual: Option<Visual>,
    #[serde(default)]
    body: Option<Body>,
    #[serde(default)]
    prefab: Option<String>,
    #[serde(default)]
    tags: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Window {
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    limit: Option<usize>,
}

fn summary(data: &ScatterResult) -> Value {
    json!({
        "requested": data.requested,
        "accepted": data.placements.len(),
        "attempts": data.attempts,
        "rejected": data.rejected,
        "next": data.next
    })
}

pub(super) fn preview(
    p: &Project,
    space: &AuthoredSpace,
    item: &Value,
    a: &Value,
) -> Result<Value> {
    let input: Scatter = decode(item)?;
    let data = checked(input.build(
        p.game.terrain(),
        p.game.environment.water_y,
        Some(&space.physics),
    ))?;
    let mut report = summary(&data);
    let window: Window = decode(&a.get("slice").cloned().unwrap_or_else(|| json!({})))?;
    let start = window.offset;
    let limit = window.limit.unwrap_or(2048);
    ensure!(
        start <= data.placements.len() && (1..=4096).contains(&limit),
        "Expected placement offset in range and limit 1–4096"
    );
    let end = (start + limit).min(data.placements.len());
    report["placements"] = json!(data.placements[start..end]);
    report["nextOffset"] = json!((end < data.placements.len()).then_some(end));
    Ok(report)
}

impl Source {
    fn template(&self, p: &Project) -> Result<Components> {
        let mut template = match (&self.visual, &self.prefab) {
            (Some(v), None) => Components {
                visual: Some(v.clone()),
                ..Default::default()
            },
            (None, Some(name)) => p
                .scene
                .prefabs
                .get(name)
                .context("Unknown instance prefab")?
                .clone(),
            _ => bail!("Provide one Visual template or prefab ID"),
        };
        ensure!(template.camera.is_none(), "Expected a scenery prefab");
        if let Some(v) = &template.visual {
            checked(v.validate(p))?;
        }
        if let Some(b) = &self.body {
            template.body = Some(b.clone())
        }
        if let Some(b) = &template.body {
            checked(b.validate())?;
        }
        Ok(template)
    }
    fn place(
        &self,
        p: &Project,
        owned: &BTreeMap<String, Value>,
    ) -> Result<(Vec<Placement>, Footprint, Value)> {
        match (&self.scatter, &self.path, self.transforms.is_empty()) {
            (Some(scatter), None, true) => {
                let mut context = None;
                if scatter.clearance.is_some() {
                    // Avoid self-hits when refreshing an existing grove.
                    let mut scene = p.clone();
                    let mut skip = owned.keys().map(String::as_str).collect::<BTreeSet<_>>();
                    for r in p
                        .scene
                        .recipes
                        .values()
                        .filter(|r| r["kind"] == "collision")
                    {
                        if r["spec"]
                            .opt("entity")
                            .is_some_and(|id| owned.contains_key(id))
                        {
                            skip.extend(
                                r["originals"]
                                    .as_object()
                                    .context("Missing collision baselines")?
                                    .keys()
                                    .map(String::as_str),
                            );
                        }
                    }
                    scene
                        .scene
                        .entities
                        .retain(|e| !skip.contains(e.id.as_str()));
                    if let Some(play) = &mut scene.game.play {
                        play.physics.joints.retain(|j| {
                            !skip.contains(j.a.as_str()) && !skip.contains(j.b.as_str())
                        });
                    }
                    context = Some(checked(AuthoredSpace::new(&scene))?.physics);
                }
                let result = checked(scatter.build(
                    p.game.terrain(),
                    p.game.environment.water_y,
                    context.as_ref(),
                ))?;
                let report = summary(&result);
                Ok((result.placements, scatter.bounds, report))
            }
            (None, Some(path), true) => {
                ensure!((1..=8192).contains(&path.count), "Use 1–8192 path copies");
                let arc = checked(path.curve.prepare(p.game.terrain()))?;
                let mut places = vec![];
                for i in 0..path.count {
                    let fraction = if path.count == 1 {
                        0.5
                    } else if path.curve.closed {
                        i as f64 / path.count as f64
                    } else {
                        i as f64 / (path.count - 1) as f64
                    };
                    let sample = checked(arc.at_distance(arc.length() * fraction))?;
                    let s = if path.scale_width { sample.width } else { 1. };
                    places.push(Placement {
                        slot: i as u32,
                        variation: world::mix(i as u32),
                        transform: Transform {
                            translation: sample.position,
                            rotation: sample.rotation,
                            scale: [s; 3],
                        },
                    });
                }
                Ok((
                    places,
                    checked(path.curve.footprint())?,
                    json!({"accepted":path.count,"length":arc.length()}),
                ))
            }
            (None, None, false) => {
                ensure!(self.transforms.len() <= 8192, "Use at most 8192 transforms");
                let positions = self
                    .transforms
                    .iter()
                    .map(|t| t.translation)
                    .collect::<Vec<_>>();
                let bounds = checked(Bounds::measure(&positions))?.xz();
                let places = self
                    .transforms
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(|(i, transform)| Placement {
                        slot: i as u32,
                        variation: world::mix(i as u32),
                        transform,
                    })
                    .collect();
                Ok((places, bounds, json!({"accepted":self.transforms.len()})))
            }
            _ => bail!("Choose one of scatter, path or transforms"),
        }
    }
}

fn entity(
    template: &Components,
    slot: &Placement,
    id: &str,
    tags: &[String],
    terrain: &Terrain,
) -> Result<Entity> {
    let mut c = template.clone();
    let t = &slot.transform;
    let scale = Vec3::from_array(t.scale);
    let q = Quat::from_array(t.rotation);
    ensure!(
        (0.999..=1.001).contains(&q.length_squared())
            && scale.min_element() > 0.
            && scale.max_element() <= 200.,
        "Invalid instance orientation or scale"
    );
    let q = q.normalize();
    let mut p =
        Vec3::from_array(t.translation) + q * (scale * Vec3::from_array(c.transform.translation));
    p.y -= terrain.height(p.x, p.z);
    c.transform = Transform {
        translation: p.to_array(),
        rotation: (q * Quat::from_array(c.transform.rotation))
            .normalize()
            .to_array(),
        scale: (scale * Vec3::from_array(c.transform.scale)).to_array(),
    };
    if let Some(prop) = &mut c.prop {
        prop.variant = slot.variation % 100
    }
    if let Some(body) = &mut c.body {
        ensure!(
            t.scale == [scale.x; 3],
            "Use uniform instance scale for a Body template"
        );
        let s = scale.x;
        match &mut body.shape {
            Shape::Sphere { radius } => *radius *= s,
            Shape::Box { half_extents } => *half_extents = half_extents.map(|v| v * s),
            Shape::Capsule {
                radius,
                half_height,
            } => {
                *radius *= s;
                *half_height *= s;
            }
            Shape::Cylinder {
                radius,
                half_height,
                center,
                ..
            }
            | Shape::Cone {
                radius,
                half_height,
                center,
                ..
            } => {
                *radius *= s;
                *half_height *= s;
                *center = center.map(|x| x * s);
            }
            Shape::Compound { parts } => {
                for part in parts {
                    match part {
                        Shape::Convex { vertices, .. } => {
                            for v in vertices {
                                *v = v.map(|x| x * s)
                            }
                        }
                        Shape::Cylinder {
                            radius,
                            half_height,
                            center,
                            ..
                        }
                        | Shape::Cone {
                            radius,
                            half_height,
                            center,
                            ..
                        } => {
                            *radius *= s;
                            *half_height *= s;
                            *center = center.map(|x| x * s);
                        }
                        _ => {}
                    }
                }
            }
            Shape::Convex { vertices, .. } | Shape::Mesh { vertices, .. } => {
                for v in vertices {
                    *v = v.map(|x| x * s)
                }
            }
        }
        checked(body.validate())?;
    }
    Ok(Entity {
        id: id.into(),
        name: id.into(),
        parent: None,
        tags: tags.to_vec(),
        components: c,
    })
}

fn originals(v: &Value) -> Result<BTreeMap<String, Value>> {
    decode(&v.get("originals").cloned().unwrap_or_else(|| json!({})))
}

fn compact_ids(ids: &[String]) -> Value {
    json!({"count":ids.len(),"ids":ids.iter().take(64).collect::<Vec<_>>(),"truncated":ids.len()>64})
}

pub(super) fn generate(p: &mut Project, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    ensure!(
        name.len() <= 80,
        "Instance recipe IDs may use 80 characters"
    );
    let key = recipes::key(name);
    let old = p.scene.recipes.get(&key).cloned().unwrap_or(Value::Null);
    ensure!(
        old.is_null() || (old["kind"] == "instances" && old["version"] == 1),
        "Geometry ID already used by a different recipe"
    );
    let spec = a.get("recipe").unwrap_or(&old["spec"]).clone();
    let source: Source = decode(&spec)?;
    let template = source.template(p)?;
    let prior = originals(&old)?;
    let (placements, mut bounds, mut info) = source.place(p, &prior)?;
    ensure!(
        serde_json::to_vec(&template)?
            .len()
            .saturating_mul(placements.len())
            <= 16 * 1024 * 1024,
        "Instances exceed the source revision budget. Use a shared model or reduce count"
    );
    info["sharedVisual"] = json!(template.visual.as_ref().map(world::fingerprint));
    let outputs = placements
        .iter()
        .map(|placement| {
            let stable = format!("{name}--{}", placement.slot);
            entity(
                &template,
                placement,
                &stable,
                &source.tags,
                p.game.terrain(),
            )
        })
        .collect::<Result<Vec<_>>>()?;
    for e in &outputs {
        let [x, _, z] = e.components.transform.translation;
        bounds = [
            bounds[0].min(x),
            bounds[1].min(z),
            bounds[2].max(x),
            bounds[3].max(z),
        ];
    }
    sync(
        p,
        a,
        Batch {
            kind: "instances",
            spec,
            info,
            bounds,
            outputs,
        },
    )
}

pub(super) struct Batch {
    pub kind: &'static str,
    pub spec: Value,
    pub info: Value,
    pub bounds: Footprint,
    pub outputs: Vec<Entity>,
}

/// Every numbered output shares the same three-way merge and removal rules.
pub(super) fn sync(p: &mut Project, a: &Value, batch: Batch) -> Result<Value> {
    let name = id(a.text("id")?)?;
    let key = recipes::key(name);
    let Batch {
        kind,
        spec,
        info,
        bounds,
        outputs,
    } = batch;
    let mut prior = if let Some(old) = p.scene.recipes.get(&key) {
        ensure!(
            old["kind"] == kind && old["version"] == 1,
            "Geometry ID already used by a different recipe"
        );
        originals(old)?
    } else {
        Default::default()
    };
    let mut next = BTreeMap::new();
    let mut orphans = vec![];
    let mut suppressed = vec![];
    let mut overrides = vec![];
    let mut changed = 0;
    let mut pending = vec![];
    let lookup = p
        .scene
        .entities
        .iter()
        .enumerate()
        .map(|(i, e)| (e.id.clone(), i))
        .collect::<BTreeMap<_, _>>();
    for output in outputs {
        let stable = output.id.clone();
        let signature = recipes::baseline(&output);
        let original = prior.remove(&stable);
        if let Some(&i) = lookup.get(&stable) {
            let old = original.context("An unrelated entity uses a generated slot ID")?;
            let current = &mut p.scene.entities[i];
            let mut merged = json!(output);
            let mut local = vec![];
            recipes::merge(
                &old,
                &recipes::baseline(current),
                &json!(current),
                &mut merged,
                "",
                &mut local,
            );
            if !local.is_empty() {
                overrides.push(stable.clone())
            }
            let value: Entity = serde_json::from_value(merged)?;
            if value != *current {
                changed += 1;
                *current = value;
            }
        } else if original.is_none() || a.flag("restoreRemoved") {
            pending.push(output);
            changed += 1;
        } else {
            suppressed.push(stable.clone());
        }
        next.insert(stable, signature);
    }
    let mut remove = BTreeSet::new();
    for (stable, original) in prior {
        if let Some(&i) = lookup.get(&stable) {
            if recipes::baseline(&p.scene.entities[i]) == original {
                remove.insert(stable);
                continue;
            }
            orphans.push(stable.clone());
        } else {
            suppressed.push(stable.clone());
        }
        next.insert(stable, original);
    }
    changed += remove.len();
    let wb = p.budgets().world;
    ensure!(
        p.scene.entities.len() + pending.len() <= wb.entities + remove.len(),
        "Entity capacity exceeded (limit {}; raise game.budgets.world.entities)",
        wb.entities
    );
    p.scene.entities.retain(|e| !remove.contains(&e.id));
    p.scene.entities.extend(pending);
    ensure!(
        p.scene
            .entities
            .iter()
            .filter(|e| e.components.body.is_some())
            .count()
            <= wb.bodies,
        "Body capacity exceeded (limit {}; raise game.budgets.world.bodies)",
        wb.bodies
    );
    let status = json!({
        "orphans": compact_ids(&orphans),
        "suppressed": compact_ids(&suppressed),
        "overrides": compact_ids(&overrides)
    });
    let record = json!({
        "kind": kind,
        "version": 1,
        "spec": spec,
        "info": info,
        "status": status,
        "bounds": bounds,
        "originals": next
    });
    p.scene.recipes.insert(key, record);
    Ok(json!({
        "id": name,
        "changed": changed,
        "info": info,
        "bounds": bounds,
        "orphans": status["orphans"],
        "suppressed": status["suppressed"],
        "overrides": status["overrides"]
    }))
}

pub(super) fn inspect(p: &Project, revision: &str, name: &str, a: &Value) -> Result<Value> {
    let source = p
        .scene
        .recipes
        .get(&recipes::key(name))
        .context("Missing instance recipe")?;
    let originals = originals(source)?;
    let lookup = p
        .scene
        .entities
        .iter()
        .map(|e| (&e.id, e))
        .collect::<BTreeMap<_, _>>();
    let mut suppressed = vec![];
    let mut overrides = vec![];
    for (id, baseline) in originals {
        if let Some(current) = lookup.get(&id) {
            if recipes::baseline(current) != baseline {
                overrides.push(id)
            }
        } else {
            suppressed.push(id)
        }
    }
    let mut report = json!({
        "id": name,
        "revision": revision,
        "kind": source["kind"],
        "version": 1,
        "bounds": source["bounds"],
        "info": source["info"],
        "overrides": overrides.iter().take(64).collect::<Vec<_>>(),
        "overrideCount": overrides.len(),
        "suppressed": compact_ids(&suppressed),
        "orphans": source["status"]["orphans"],
        "terrainLayers": layers::stack(p)?.reads(decode(&source["bounds"])?)
    });
    if source["kind"] == "collision" {
        report["stale"] = collision::stale(p, &source["info"]);
    }
    if a.flag("source") {
        report["recipe"] = source["spec"].clone()
    }
    Ok(report)
}

pub(super) fn remove(p: &mut Project, name: &str) -> Result<Value> {
    let k = recipes::key(name);
    let source = p.scene.recipes.get(&k).context("Unknown instance recipe")?;
    let entries = originals(source)?;
    let mut orphans = vec![];
    let before = p.scene.entities.len();
    p.scene.entities.retain(|e| {
        if let Some(base) = entries.get(&e.id) {
            if &recipes::baseline(e) == base {
                return false;
            }
            orphans.push(e.id.clone());
        }
        true
    });
    p.scene.recipes.remove(&k);
    Ok(json!({
        "id": name,
        "removed": before - p.scene.entities.len(),
        "orphans": compact_ids(&orphans)
    }))
}
