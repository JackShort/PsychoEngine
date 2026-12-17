//! Collision preparation works on local project sources. It does not acquire
//! assets or mutate render meshes. Generated bodies occupy their own roots.
use super::*;
use std::path::Path;
use world::geometry::{CollisionFit, FitSettings};
use world::{Body, BodyKind, Components, Entity, Shape, Transform, Visual};
mod source;
use source::Source;

fn cook(root: Option<&Path>, p: &Project, s: &Source) -> Result<(CollisionFit, Value)> {
    let (mesh, provenance) = s.build(root, p)?;
    let fit = checked(s.settings.fit(&mesh))?;
    let mut info = json!(fit.info);
    info["source"] = provenance;
    info["digest"] = json!(world::fingerprint(&fit.shapes));
    Ok((fit, info))
}

pub(super) fn preview(root: Option<&Path>, p: &Project, item: &Value, a: &Value) -> Result<Value> {
    let source: Source = decode(item)?;
    let (fit, mut info) = cook(root, p, &source)?;
    let index = a
        .get("slice")
        .map(|v| v.int("shape", 0))
        .transpose()?
        .map(|v| v as usize);
    ensure!(
        index.is_none_or(|i| i < fit.shapes.len()),
        "Collision shape index out of bounds"
    );
    let mut result = vec![];
    for (i, s) in fit.shapes.iter().enumerate() {
        let shape = match &s.shape {
            Shape::Compound{parts} if index != Some(i) && (!a.flag("buffers") || index.is_some()) => {
                let (nv,nt)=s.shape.indexed_counts();
                json!({"type":"compound","partCount":parts.len(),"vertexCount":nv,"triangleCount":nt})
            }
            Shape::Convex { vertices,triangles } | Shape::Mesh {
                vertices,
                triangles,
            } if index != Some(i) && (!a.flag("buffers") || index.is_some()) => {
                let tag = if matches!(s.shape,Shape::Convex{..}) { "convex" } else { "mesh" };
                json!({"type":tag,"vertexCount":vertices.len(),"triangleCount":triangles.len()})
            }
            shape => json!(shape),
        };
        result.push(json!({"translation":s.translation,"rotation":s.rotation,"volume":s.volume,"shape":shape}));
    }
    info["shapes"] = json!(result);
    Ok(info)
}

pub(super) fn generate(root: Option<&Path>, p: &mut Project, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    ensure!(
        name.len() <= 80,
        "Collision recipe IDs may use 80 characters"
    );
    let spec = a
        .get("recipe")
        .or_else(|| {
            p.scene
                .recipes
                .get(&recipes::key(name))
                .and_then(|v| v.get("spec"))
        })
        .context("Supply a new collision recipe")?
        .clone();
    let source: Source = decode(&spec)?;
    let (fit, mut info) = cook(root, p, &source)?;
    let template = source.body.unwrap_or_else(|| Body {
        kind: BodyKind::Static,
        ..Default::default()
    });
    ensure!(
        template.kind == BodyKind::Static || matches!(fit.info.kind,world::geometry::FitKind::Convex | world::geometry::FitKind::Compound),
        "Fitted roots are static unless settings.kind is convex or compound. A returned primitive can also be assigned to a moving Body"
    );
    let mut bounds = fit.info.bounds.xz();
    let t = p.game.terrain();
    let mut grade = 0.;
    if let Some(id) = &source.entity {
        let mut e = p.by_id(id).context("Missing collision source")?;
        for _ in 0..32 {
            let Some(parent) = e.parent.as_deref() else {
                break;
            };
            e = p.by_id(parent).context("Missing collision source parent")?;
        }
        let [x, _, z] = e.components.transform.translation;
        grade = t.height(x, z);
        info["terrainAnchor"] = json!([x, grade, z]);
        bounds = [
            bounds[0].min(x),
            bounds[1].min(z),
            bounds[2].max(x),
            bounds[3].max(z),
        ];
    }
    let mut offsets = vec![];
    let mut outputs = vec![];
    for (i, c) in fit.shapes.into_iter().enumerate() {
        let stable = format!("{name}--{i}");
        let body = Body {
            shape: c.shape,
            ..template.clone()
        };
        checked(body.validate())?;
        let [x, y, z] = c.translation;
        offsets.push([x, y - grade, z]);
        let transform = Transform {
            translation: [x, y - t.height(x, z), z],
            rotation: c.rotation,
            ..Default::default()
        };
        outputs.push(Entity {
            id: stable.clone(),
            name: stable,
            parent: None,
            tags: source.tags.clone(),
            components: Components {
                transform,
                body: Some(body),
                ..Default::default()
            },
        });
    }
    info["offsets"] = json!(offsets);
    instances::sync(
        p,
        a,
        instances::Batch {
            kind: "collision",
            spec,
            info,
            bounds,
            outputs,
        },
    )
}

pub(super) fn stale(p: &Project, info: &Value) -> Value {
    let s = &info["source"];
    let mut issues = vec![];
    if let Some(id) = s.opt("entity") {
        if let Some(e) = p.by_id(id) {
            if e.components
                .visual
                .as_ref()
                .map(world::fingerprint)
                .as_deref()
                != s.opt("visual")
            {
                issues.push(format!("{id}: Visual changed"))
            }
            let prior: Option<[f32; 16]> = decode(&s["matrix"]).ok();
            let m = art::scene::entity_matrix(p, e).to_cols_array();
            if prior.is_none_or(|a| a.iter().zip(m).any(|(x, y)| (x - y).abs() > 1e-5)) {
                issues.push(format!("{id}: placement changed"))
            }
        } else {
            issues.push(format!("{id}: source removed"))
        }
    }
    for v in s["assets"].as_array().into_iter().flatten() {
        let Some(id) = v.opt("id") else { continue };
        if p.assets.get(id).is_none_or(|a| {
            v["digest"] != a.digest
                || v["distribute"] != a.distribute
                || v["author"] != a.author
                || v["license"] != a.license
        }) {
            issues.push(format!("{id}: source asset changed or removed"));
        }
    }
    json!(issues)
}

/// Rebase imported roots on terrain edits without requiring source-file I/O.
/// A local mesh can be rebuilt in full, including any changed swept vertices.
pub(super) fn refresh(p: &mut Project, name: &str) -> Result<Value> {
    let key = recipes::key(name);
    let previous = &p.scene.recipes[&key];
    if previous["info"]["source"]["assets"]
        .as_array()
        .is_some_and(Vec::is_empty)
    {
        let missing = previous["spec"]
            .opt("entity")
            .is_some_and(|id| p.by_id(id).is_none_or(|e| e.components.visual.is_none()));
        if !missing {
            return generate(None, p, &json!({"id":name}));
        }
    }
    let mut record = previous.clone();
    let mut grade = 0.;
    if let Some(anchor) = record["info"].get("terrainAnchor") {
        let [x, old, z]: [f32; 3] = decode(anchor)?;
        grade = p.game.terrain().height(x, z);
        record["info"]["terrainAnchor"] = json!([x, grade, z]);
        let mut matrix: [f32; 16] = decode(&record["info"]["source"]["matrix"])?;
        matrix[13] += grade - old;
        record["info"]["source"]["matrix"] = json!(matrix);
    }
    let mut changed = 0;
    let mut overrides = vec![];
    let mut suppressed = vec![];
    let offsets: Vec<[f32; 3]> = decode(&record["info"]["offsets"])?;
    for (i, [x, y, z]) in offsets.into_iter().enumerate() {
        let id = format!("{name}--{i}");
        let prior = &mut record["originals"][&id]["components"]["Transform"]["translation"];
        let next = [x, (y + grade) - p.game.terrain().height(x, z), z];
        if let Some(current) = p.scene.entities.iter_mut().find(|e| e.id == id) {
            if json!(current.components.transform.translation) != *prior {
                overrides.push(id);
            } else if current.components.transform.translation != next {
                current.components.transform.translation = next;
                changed += 1;
            }
        } else {
            suppressed.push(id)
        }
        *prior = json!(next);
    }
    let report = json!({"id":name,"bounds":record["bounds"],"changed":changed,"overrides":overrides,"suppressed":suppressed});
    p.scene.recipes.insert(key, record);
    Ok(report)
}
