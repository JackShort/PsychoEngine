//! Pin a model's rig and animation keys for the fixed-step simulation, so
//! that hit regions, ragdolls and bone reads see the pose the player draws.
use crate::error::{Args, id, page};
use crate::importers::{decode_imported_mesh as decode, imported_mesh as imported};
use anyhow::{Context, Result, ensure};
use art::visual::{Imported, clips::Precision};
use serde_json::{Value, json};
use std::path::Path;
use world::plugin::entity_key as key;
use world::visual::bones::asset::{self, FIELD};
use world::visual::evaluator::Tracks;
use world::{Asset, Project, Visual};

fn summarize(name: &str, model: &Asset) -> Result<Value> {
    let mut row =
        json!({"asset":name,"assetKey":key(name),"sourceDigest":model.digest,"bound":false});
    if let Some(binding) = model.settings.get(FIELD) {
        let mesh = binding.text("meshId")?;
        row["bound"] = json!(true);
        row["meshId"] = json!(mesh);
        row["meshWords"] = json!(asset::words(mesh).map_err(anyhow::Error::msg)?);
        row["rigId"] = binding["rigId"].clone();
        // Without clips, or with packed ones alone, there are no keys.
        let size = |field: &str| binding[field].as_str().map_or(0, str::len);
        row["encodedBytes"] = json!(size("rig") + size("keys") + size("packed"));
        row["packed"] = json!(size("packed") > 0);
        row["stale"] = json!(binding["sourceDigest"] != model.digest);
    }
    Ok(row)
}

pub fn bind(root: &Path, p: &mut Project, a: &Value) -> Result<Value> {
    let name = id(a.text("asset")?)?;
    let model = p.assets.get_mut(name).context("unknown model asset")?;
    if a.flag("clear") {
        if let Some(expected) = a.opt("meshId") {
            ensure!(
                model.settings[FIELD]["meshId"] == expected,
                "binding meshId changed"
            );
        }
        if let Some(meta) = model.settings.as_object_mut() {
            meta.remove(FIELD);
        }
        return summarize(name, model);
    }
    let data = imported(root, model)?;
    if let Some(expected) = a.opt("meshId") {
        ensure!(
            expected == data.mesh_ids().0,
            "meshId changed. Inspect models.mesh again"
        );
    }
    pin(name, model, data)
}

/// Settle the pin of the asset `name`, which has just taken the place of `old`.
/// `rebind` pins the new model, and without it a lost pin is reported. Returns
/// the `binding` of the reply, or nothing if neither asset was pinned.
pub fn replaced(
    p: &mut Project,
    name: &str,
    old: Option<&Asset>,
    bytes: &[u8],
    rebind: bool,
) -> Result<Option<Value>> {
    let model = p.assets.get(name).context("unknown model asset")?;
    let rigged = matches!(model.format.as_str(), "model" | "glb" | "gltf");
    let old = old.and_then(|a| a.settings.get(FIELD));
    let mut row = if rebind {
        ensure!(
            rigged,
            "rebind pins the rig of a model. Leave it out for a {} asset",
            model.format
        );
        bind_import(p, name, bytes)?
    } else if model.settings.get(FIELD).is_some() {
        // A donor brings its own pin along.
        summarize(name, model)?
    } else if old.is_some() {
        let advice = if rigged {
            ". Repeat the command with rebind:true to keep hit regions, ragdolls and bone queries on the rig"
        } else {
            ""
        };
        return Ok(Some(json!({"asset":name,"bound":false,"dropped":true,
            "message":format!("The previous asset was pinned by plugin.animation.bind and this one is not{advice}")})));
    } else {
        return Ok(None);
    };
    if let Some(old) = old {
        row["lostNodes"] = json!(lost_nodes(old, &p.assets[name].settings[FIELD])?);
    }
    Ok(Some(row))
}

/// Pin a model that is being imported, from the bytes in memory: they reach
/// the blob store after the project validates, and never on a dry run.
fn bind_import(p: &mut Project, name: &str, bytes: &[u8]) -> Result<Value> {
    let model = p.assets.get_mut(name).context("unknown model asset")?;
    let data = decode(model, bytes)?;
    pin(name, model, data)
}

/// Rig nodes that `old` pinned and `new` no longer has. Scripts name bones and
/// sockets at run time, so nothing else notices when one disappears.
fn lost_nodes(old: &Value, new: &Value) -> Result<Vec<String>> {
    let kept = asset::node_names(new).map_err(anyhow::Error::msg)?;
    // An old pin that no longer decodes must not block its replacement.
    let mut lost = asset::node_names(old).unwrap_or_default();
    lost.retain(|name| !kept.contains(name));
    Ok(lost.into_iter().collect())
}

fn pin(name: &str, model: &mut Asset, mut data: Imported) -> Result<Value> {
    // The identities name the exact keys of the model file, and the pin holds
    // the clips as an export packs them.
    let (mesh_id, rig_id) = data.mesh_ids();
    let keys = data.stream.keys.len();
    let precision = Precision::read(&model.settings).map_err(anyhow::Error::msg)?;
    let report = data.pack_clips(&precision).map_err(anyhow::Error::msg)?;
    let tracks = Tracks { exact: data.stream.keys, packed: data.stream.packed };
    let binding = asset::encode_packed(
        model,
        &mesh_id,
        &rig_id,
        &data.model.rig,
        &tracks,
        data.model.correction,
    )
    .map_err(anyhow::Error::msg)?;
    ensure!(
        binding["rigId"] == rig_id,
        "animation binding rig identity mismatch"
    );
    ensure!(
        model.settings.is_null() || model.settings.is_object(),
        "model settings must be an object"
    );
    model.settings[FIELD] = binding;
    let mut info = summarize(name, model)?;
    info["nodes"] = json!(data.model.rig.nodes.len());
    info["clips"] = json!(data.model.rig.clips.len());
    info["keys"] = json!(keys);
    info["animation"] = json!(report);
    Ok(info)
}

fn visit(
    p: &Project,
    a: &Value,
    id: &str,
    v: &Visual,
    path: &str,
    rows: &mut Vec<Value>,
) -> Result<()> {
    if let Some(asset) = v.asset.as_deref()
        && a.opt("asset").is_none_or(|x| x == asset)
        && a.opt("part").is_none_or(|x| x == path)
    {
        let model = p.assets.get(asset).context("missing model asset")?;
        let mut row = summarize(asset, model)?;
        row["entity"] = json!(id);
        row["entityKey"] = json!(key(id));
        row["part"] = json!(path);
        row["partKey"] = json!(key(path));
        row["clip"] = json!(v.clip);
        rows.push(row);
    }
    for (i, child) in v.parts.iter().enumerate() {
        visit(p, a, id, child, &format!("{path}.parts.{i}"), rows)?;
    }
    Ok(())
}

pub fn inspect(p: &Project, rev: &str, a: &Value) -> Result<Value> {
    let p = crate::levels::scope(p, a)?;
    let mut rows = Vec::new();
    for e in &p.scene.entities {
        if a.opt("entity").is_some_and(|id| id != e.id) {
            continue;
        }
        if let Some(v) = &e.components.visual {
            visit(&p, a, &e.id, v, "Visual", &mut rows)?;
        }
    }
    let owner = world::fingerprint(&(
        "animation",
        rev,
        &a["level"],
        &a["entity"],
        &a["asset"],
        &a["part"],
    ));
    let mut result = page(rows, &owner, a)?;
    result["revision"] = json!(rev);
    if let Some(name) = a.opt("asset") {
        let model = p.assets.get(name).context("unknown model asset")?;
        result["binding"] = summarize(name, model)?;
    }
    Ok(result)
}
