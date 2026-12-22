//! Verify placement-to-buffer addressing against pinned, pre-catalog mesh data.
//! An unused plugin declaration may outlive the package that used to own it.
use super::*;
use crate::{error::page, model::pipeline::prep::mesh::imported};
use std::{collections::BTreeMap, path::Path};
use world::{Visual, extension_gpu::deformation::Binding};

type Visitor<'a> = dyn FnMut(&str, &str, &str, &Binding) -> Result<()> + 'a;
fn visit(entity: &str, part: &str, v: &Visual, f: &mut Visitor<'_>) -> Result<()> {
    if let Some(binding) = &v.deformation {
        f(
            entity,
            part,
            v.asset.as_deref().context("model missing")?,
            binding,
        )?;
    }
    for (n, child) in v.parts.iter().enumerate() {
        visit(entity, &format!("{part}.parts.{n}"), child, f)?;
    }
    Ok(())
}

struct Mesh {
    id: String,
    coarse: u32,
    fine: u32,
}
fn measure(root: &Path, p: &Project, asset: &str) -> Result<Mesh> {
    let record = p.assets.get(asset).context("unknown deformation asset")?;
    let data = imported(root, record)?;
    Ok(Mesh {
        id: data.mesh_id(),
        coarse: data.stream.vertices.len() as u32,
        fine: data.detail.vertices.len() as u32,
    })
}

// Reuse a verified layout for repeated placements of the same model. Cyclic
// edits and stale span counts are rejected before publishing the new revision.
pub fn validate(root: &Path, p: &Project, prior: Option<&Project>) -> Result<()> {
    if !p.game.play.as_ref().is_some_and(|g| {
        g.plugins.values().any(|v| {
            v.manifest
                .gpu
                .as_ref()
                .is_some_and(|gpu| !gpu.deformations.is_empty())
        })
    }) {
        return Ok(());
    }
    let mut models = BTreeMap::new();
    let previous = prior.filter(|v| {
        v.assets == p.assets
            && v.game.play.as_ref().map(|g| &g.plugins) == p.game.play.as_ref().map(|g| &g.plugins)
    });
    for (i, e) in p.scene.entities.iter().enumerate() {
        let Some(v) = &e.components.visual else {
            continue;
        };
        if previous
            .and_then(|v| v.scene.entities.get(i))
            .and_then(|e| e.components.visual.as_ref())
            == Some(v)
        {
            continue;
        }
        visit(&e.id, "Visual", v, &mut |entity, part, asset, b| {
            if b.resolve(p).map_err(anyhow::Error::msg)?.is_none() {
                return Ok(());
            }
            if !models.contains_key(asset) {
                models.insert(asset.to_owned(), measure(root, p, asset)?);
            }
            let m = &models[asset];
            b.check_mesh(&m.id, m.coarse, m.fine)
                .map_err(anyhow::Error::msg)
                .with_context(|| format!("{entity}.{part} ({asset})"))
        })?;
    }
    Ok(())
}
pub fn inspect(root: &Path, p: &Project, rev: &str, a: &Value) -> Result<Value> {
    let p = crate::levels::scope(p, a)?;
    let mut rows = Vec::new();
    let mut models = BTreeMap::new();
    let mut active = 0usize;
    for e in &p.scene.entities {
        if a.opt("entity").is_some_and(|x| x != e.id) {
            continue;
        }
        let Some(v) = &e.components.visual else {
            continue;
        };
        visit(&e.id, "Visual", v, &mut |entity, part, asset, b| {
            if a.opt("part").is_some_and(|x| x != part)
                || a.opt("asset").is_some_and(|x| x != asset)
                || a.opt("plugin").is_some_and(|x| x != b.plugin)
            {
                return Ok(());
            }
            if !models.contains_key(asset) {
                models.insert(asset.to_owned(), measure(root, &p, asset)?);
            }
            let m = &models[asset];
            let resolved = b.resolve(&p).map_err(anyhow::Error::msg)?;
            let issue = b.check_mesh(&m.id, m.coarse, m.fine).err();
            let status = if resolved.is_none() {
                "dormant"
            } else if issue.is_some() {
                "stale"
            } else {
                active += 1;
                "bound"
            };
            let source =
                resolved.map(|(s, size)| json!({"stream":s,"bytes":size,"stride":s.stride()}));
            rows.push(
                json!({"entity":entity,"part":part,"partKey":simulation::key(part),"asset":asset,
                "binding":b,"status":status,"issue":issue,"source":source,"meshId":m.id,
                "vertices":{"coarse":m.coarse,"fine":m.fine}}),
            );
            Ok(())
        })?;
    }
    let owner = world::fingerprint(&(
        "deformation",
        rev,
        &a["level"],
        &a["entity"],
        &a["asset"],
        &a["part"],
        &a["plugin"],
    ));
    let mut result = page(rows, &owner, a)?;
    result["revision"] = json!(rev);
    result["bound"] = json!(active);
    Ok(result)
}
