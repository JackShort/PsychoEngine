use super::*;
use std::collections::BTreeSet;
use crate::geometry::{Bounds, Junction, Polygon, Repeat};
use world::{Body, BodyKind, Components, Entity, Transform, Visual};

pub(super) const PREFIX: &str = "geometry.output.";

#[derive(Clone, Debug, Serialize, Deserialize, Default)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Recipe {
    sweep: Option<Sweep>,
    repeat: Option<Repeat>,
    junction: Option<Junction>,
    mesh: Option<Mesh>,
    polygon: Option<Polygon>,
    transform: Transform,
    lod: usize,
    collision: bool,
    collision_lod: Option<usize>,
    appearance: Visual,
    tags: Vec<String>,
}

pub(super) struct Product {
    pub levels: Vec<Mesh>,
    meta: Value,
}

impl Product {
    pub fn sweep(input: &Sweep, terrain: &Terrain) -> Result<Self> {
        let swept = checked(input.build(terrain))?;
        Ok(Self {
            levels: swept.levels,
            meta: json!({"length":swept.length,"start":swept.start,"end":swept.end,"mouths":swept.mouths}),
        })
    }
    pub fn single(mesh: Mesh) -> Self {
        Self {
            levels: vec![mesh],
            meta: json!({}),
        }
    }
    pub fn summary(&self) -> Result<Value> {
        let mut data = self.meta.clone();
        let mut levels = vec![];
        for mesh in &self.levels {
            let mut info = json!(checked(mesh.info())?);
            info["digest"] = json!(world::fingerprint(mesh));
            levels.push(info);
        }
        data["levels"] = Value::Array(levels);
        Ok(data)
    }
}

impl Recipe {
    pub fn build(&self, terrain: &Terrain) -> Result<Product> {
        let mut product = match (
            &self.sweep,
            &self.repeat,
            &self.junction,
            &self.mesh,
            &self.polygon,
        ) {
            (Some(s), None, None, None, None) => Product::sweep(s, terrain)?,
            (None, Some(r), None, None, None) => Product::single(checked(r.build(terrain))?),
            (None, None, Some(j), None, None) => Product::single(checked(j.build())?),
            (None, None, None, Some(m), None) => Product::single(checked(m.clone().build())?),
            (None, None, None, None, Some(poly)) => Product::single(
                checked(poly.build(terrain))?
                    .mesh
                    .context("Use triangulate in a polygon mesh recipe")?,
            ),
            _ => bail!("Choose exactly one of sweep, repeat, junction, polygon or mesh"),
        };
        ensure!(
            self.lod < product.levels.len()
                && self
                    .collision_lod
                    .is_none_or(|i| self.collision && i < product.levels.len()),
            "Select valid zero-based LOD indices. collisionLod requires collision"
        );
        if self.transform != Transform::default() {
            let conforms = self.sweep.as_ref().is_some_and(|s| s.curve.conform)
                || self.repeat.as_ref().is_some_and(|r| r.curve.conform)
                || matches!(
                    self.polygon,
                    Some(Polygon::Triangulate { conform: true, .. })
                );
            ensure!(
                !conforms,
                "Place a conforming curve with its world control points"
            );
            product.levels = product
                .levels
                .into_iter()
                .map(|m| checked(m.transformed(&self.transform)))
                .collect::<Result<Vec<_>>>()?;
            if let Some(s) = &self.sweep {
                let n = s.profile.len() + usize::from(s.closed_profile);
                let points = &product.levels[0].positions;
                product.meta["mouths"] =
                    json!([points[..n], points[n * s.segments..n * (s.segments + 1)]]);
            }
        }
        Ok(product)
    }

    fn entity(&self, name: &str, product: &Product, p: &Project) -> Result<(Entity, [f32; 4])> {
        let mut mesh = product.levels[self.lod].clone();
        let mut bounds = checked(Bounds::measure(&mesh.positions))?;
        for level in &product.levels {
            let next = checked(Bounds::measure(&level.positions))?;
            for i in 0..3 {
                bounds.min[i] = bounds.min[i].min(next.min[i]);
                bounds.max[i] = bounds.max[i].max(next.max[i]);
            }
        }
        let anchor = bounds.center();
        let [x, y, z] = anchor;
        let transform = Transform::at(x, y - p.game.terrain().height(x, z), z);
        for v in &mut mesh.positions {
            for i in 0..3 {
                v[i] -= anchor[i];
            }
        }
        let style = &self.appearance;
        ensure!(
            style.kind == "group"
                && style.parts.is_empty()
                && style.asset.is_none()
                && style.size == [1.; 3]
                && style.scale == [1.; 3]
                && style.rotation == [0., 0., 0., 1.]
                && style.translation == [0.; 3]
                && style.positions.is_empty()
                && style.normals.is_empty()
                && style.uv.is_empty()
                && style.indices.is_empty(),
            "appearance accepts Visual surface properties only. Use transform for geometry placement"
        );
        let visual = Visual {
            kind: "mesh".into(),
            positions: mesh.positions,
            normals: mesh.normals,
            indices: mesh.indices,
            uv: mesh.uv,
            ..style.clone()
        };
        checked(visual.validate(p))?;
        let body = if self.collision {
            let source = &product.levels[self.collision_lod.unwrap_or(self.lod)];
            let uvs = if source.uv.len() == source.positions.len()
                && source.uv.iter().flatten().all(|v| v.abs() <= 10_000.)
            {
                source.uv.clone()
            } else {
                vec![]
            };
            Some(Body {
                kind: BodyKind::Static,
                shape: checked(source.collider(anchor))?,
                uvs,
                ..Default::default()
            })
        } else {
            None
        };
        let e = Entity {
            id: name.into(),
            name: name.into(),
            parent: None,
            tags: self.tags.clone(),
            components: Components {
                transform,
                visual: Some(visual),
                body,
                ..Default::default()
            },
        };
        let mut footprint = bounds.xz();
        if let Some(c) = self
            .sweep
            .as_ref()
            .map(|s| &s.curve)
            .or_else(|| self.repeat.as_ref().map(|s| &s.curve))
            .filter(|c| c.conform)
        {
            let [x, z, u, v] = checked(c.footprint())?;
            footprint = [
                footprint[0].min(x),
                footprint[1].min(z),
                footprint[2].max(u),
                footprint[3].max(v),
            ];
        }
        Ok((e, footprint))
    }
}

/// Keep only digests of large generated buffers in the three-way merge
/// baseline. An unchanged scene therefore stores the actual mesh just once.
fn compact(value: &mut Value) {
    if let Value::Object(map) = value {
        for (k, v) in map {
            if matches!(
                k.as_str(),
                "positions"
                    | "indices"
                    | "normals"
                    | "uv"
                    | "uvs"
                    | "vertices"
                    | "triangles"
                    | "triangleSurfaces"
                    | "triangleSections"
            ) && v.is_array()
            {
                *v = json!(world::fingerprint(v));
            } else {
                compact(v)
            }
        }
    }
}
pub(super) fn baseline(e: &Entity) -> Value {
    let mut v = json!(e);
    compact(&mut v);
    v
}

/// Compare the compact baseline and current signature while retaining full
/// user values. Missing keys are explicit deletions. Arrays are atomic.
pub(super) fn merge(
    old: &Value,
    sig: &Value,
    current: &Value,
    next: &mut Value,
    path: &str,
    changes: &mut Vec<String>,
) {
    if old == sig {
        return;
    }
    if let (Some(b), Some(s), Some(c), Some(n)) = (
        old.as_object(),
        sig.as_object(),
        current.as_object(),
        next.as_object_mut(),
    ) {
        for k in b.keys().chain(s.keys()).collect::<BTreeSet<_>>() {
            if b.get(k) == s.get(k) {
                continue;
            }
            let field = if path.is_empty() {
                k.clone()
            } else {
                format!("{path}.{k}")
            };
            match (b.get(k), s.get(k), c.get(k), n.get_mut(k)) {
                (Some(prev), Some(now), Some(value), Some(out)) => {
                    merge(prev, now, value, out, &field, changes)
                }
                (_, _, Some(value), _) => {
                    n.insert(k.clone(), value.clone());
                    changes.push(field);
                }
                _ => {
                    n.remove(k);
                    changes.push(field);
                }
            }
        }
    } else {
        *next = current.clone();
        changes.push(path.into());
    }
}

pub(super) fn key(name: &str) -> String {
    format!("{PREFIX}{name}")
}

pub(super) fn generate(p: &mut Project, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    let k = key(name);
    let old = p.scene.recipes.get(&k);
    ensure!(
        old.is_none_or(|r| r["kind"] == "geometry" && r["version"] == 1),
        "Recipe ID already in use"
    );
    let spec = a
        .get("recipe")
        .or_else(|| old.map(|r| &r["spec"]))
        .context("Supply recipe to create a generated mesh")?
        .clone();
    let recipe: Recipe = decode(&spec)?;
    let product = recipe.build(p.game.terrain())?;
    let (generated, bounds) = recipe.entity(name, &product, p)?;
    let original = baseline(&generated);
    let mut overrides = vec![];
    let mut suppressed = false;
    let mut changed = false;
    if let Some(current) = p.scene.entities.iter_mut().find(|e| e.id == name) {
        let before = old.context("An unrelated entity already owns this ID")?;
        let mut next = json!(generated);
        merge(
            &before["original"],
            &baseline(current),
            &json!(current),
            &mut next,
            "",
            &mut overrides,
        );
        let merged: Entity = serde_json::from_value(next)?;
        changed = *current != merged;
        *current = merged;
    } else if old.is_none() || a.flag("restoreRemoved") {
        let wb = p.budgets().world;
        ensure!(
            p.scene.entities.len() < wb.entities,
            "Entity capacity exceeded (limit {}; raise game.budgets.world.entities)",
            wb.entities
        );
        if generated.components.body.is_some() {
            ensure!(
                p.scene
                    .entities
                    .iter()
                    .filter(|e| e.components.body.is_some())
                    .count()
                    < wb.bodies,
                "Body capacity exceeded (limit {}; raise game.budgets.world.bodies)",
                wb.bodies
            );
        }
        p.scene.entities.push(generated);
        changed = true;
    } else {
        suppressed = true;
    }
    let mut info = product.summary()?;
    let mouths = info.as_object_mut().and_then(|map| map.remove("mouths"));
    info["lod"] = json!(recipe.lod);
    info["collisionLod"] = json!(
        recipe
            .collision
            .then_some(recipe.collision_lod.unwrap_or(recipe.lod))
    );
    let record = json!({
        "kind": "geometry",
        "version": 1,
        "spec": spec,
        "bounds": bounds,
        "original": original,
        "info": info
    });
    p.scene.recipes.insert(k, record);
    let mut report = json!({
        "id": name,
        "changed": changed,
        "overrides": overrides,
        "suppressed": suppressed,
        "bounds": bounds,
        "info": info
    });
    if let Some(v) = mouths {
        report["mouths"] = v
    }
    Ok(report)
}

pub(super) fn inspect(p: &Project, revision: &str, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    let record = p
        .scene
        .recipes
        .get(&key(name))
        .filter(|r| r["kind"] == "geometry")
        .context("Unknown geometry recipe")?;
    let mut changes = vec![];
    let current = p.by_id(name);
    if let Some(e) = current {
        let mut signature = record["original"].clone();
        merge(
            &record["original"],
            &baseline(e),
            &json!(e),
            &mut signature,
            "",
            &mut changes,
        );
    }
    let mut report = json!({
        "id": name,
        "revision": revision,
        "bounds": record["bounds"],
        "info": record["info"],
        "suppressed": current.is_none(),
        "overrides": changes,
        "version": record["version"]
    });
    report["terrainLayers"] = json!(layers::stack(p)?.reads(decode(&record["bounds"])?));
    if a.flag("source") {
        report["recipe"] = record["spec"].clone()
    }
    Ok(report)
}

pub(super) fn remove(p: &mut Project, name: &str) -> Result<Value> {
    let k = key(name);
    let record = p
        .scene
        .recipes
        .get(&k)
        .filter(|r| r["kind"] == "geometry")
        .context("Unknown geometry recipe")?;
    let mut orphans = vec![];
    if let Some(e) = p.by_id(name) {
        if baseline(e) == record["original"] {
            p.scene.entities.retain(|e| e.id != name);
        } else {
            orphans.push(name)
        }
    }
    p.scene.recipes.remove(&k);
    Ok(json!({"removed":name,"orphans":orphans}))
}
