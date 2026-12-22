//! Bind a small, explicit subset of cooked motion data to a project's
//! fixed-step simulation. Pins are independent of any individual plugin.
use super::*;
use crate::error::page;
use crate::model::pipeline::prep::mesh::imported;
use simulation::{bones, key};
use std::path::Path;
use world::{Asset, Visual};

use bones::asset::{self, FIELD};

pub fn capabilities() -> Value {
    json!({
        "version":1,"permission":"animation.read","import":"psy_v2.bone",
        "authoring":["models.mesh","plugin.animation.bind","plugin.animation.inspect"],
        "part":"Visual or Visual.parts.0.parts.2 (zero-based), Cast for fixed actor placements",
        "actors":{"format":"actor","source":"ACT1","part":"Cast","nodes":"binding.poseKeys",
            "pin":"meshId is the authenticated actor digest","owner":"game.passive.bindings[entity]"},
        "meshId":"32 raw BLAKE3 bytes in first eight input words",
        "pose":"two column-major 4x4 world matrices, fixed ticks, flags, node",
        "bytes":176,"status":{"missing":0,"ready":1,"unauthored":2,"unloaded":3,
            "unbound":4,"stale":5,"noPart":6,"noNode":7},
        "limits":{"sampledNodes":bones::MAX_SAMPLED_NODES,"sampleWork":bones::MAX_SAMPLE_WORK,
           "rigBytes":asset::MAX_RIG_BYTES,"keyBytes":asset::MAX_KEYS_BYTES,
           "encodedBytes":asset::MAX_TOTAL_BYTES},
        "joints":{
            "version":1,"read":"psy_v2.joint_read","readBytes":280,"readGrant":"animation.read",
            "write":"psy_v2.joint_write","writeBytes":92,"writeGrant":"animation.write",
            "key":["entity","part","asset","poseKey"],"pin":"meshWords at byte 8",
            "hook":"animation","token":3,"order":["prePhysics","physics","locomotion","animation","postPhysics"],
            "readStages":{"base":1,"core":2,"solved":3},
            "writeStages":{"beforeIK":1,"afterIK":2},
            "weights":["translation","rotation","scale"],"space":"local","rotation":"unit XYZW",
            "scope":"entity with this extension's component and a pinned TRS node",
            "maxWritersPerJointStage":1,"maxWritesPerTick":simulation::MAX_OUTPUTS,
            "failure":"whole tick rollback","release":"omit next tick"
        },
        "guide":"docs/animation-bindings.md"
    })
}

fn summarize(name: &str, model: &Asset) -> Result<Value> {
    let mut row =
        json!({"asset":name,"assetKey":key(name),"sourceDigest":model.digest,"bound":false});
    if let Some(binding) = model.settings.get(FIELD) {
        let mesh = binding.text("meshId")?;
        row["bound"] = json!(true);
        row["meshId"] = json!(mesh);
        row["meshWords"] = json!(asset::words(mesh).map_err(anyhow::Error::msg)?);
        row["rigId"] = binding["rigId"].clone();
        row["encodedBytes"] = json!(binding.text("rig")?.len() + binding.text("keys")?.len());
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
    if model.format == "actor" {
        if let Some(expected) = a.opt("meshId") {
            ensure!(
                expected == model.digest,
                "actor meshId changed. Inspect the actor digest again"
            );
        }
        let bytes = crate::assets::bytes(root, model)?;
        let outfit = art::ensemble::Outfit::decode(&bytes).map_err(anyhow::Error::msg)?;
        let binding = bones::actors::encode(model, &outfit.body).map_err(anyhow::Error::msg)?;
        model.settings[FIELD] = binding;
        let mut info = summarize(name, model)?;
        info["nodes"] = json!(outfit.body.info.names.len());
        info["clips"] = json!(outfit.body.clips.len());
        info["keys"] = json!(outfit.body.clips.iter().map(Vec::len).sum::<usize>());
        info["poseKeys"] =
            json!(bones::actors::inspect(&model.settings[FIELD]).map_err(anyhow::Error::msg)?);
        info["active"] = json!(bones::required(p));
        return Ok(info);
    }
    let data = imported(root, model)?;
    let (mesh_id, rig_id) = data.mesh_ids();
    if let Some(expected) = a.opt("meshId") {
        ensure!(
            expected == mesh_id,
            "meshId changed. Inspect models.mesh again"
        );
    }
    let binding = asset::encode(
        model,
        &mesh_id,
        &data.model.rig,
        &data.stream.keys,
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
    info["keys"] = json!(data.stream.keys.len());
    info["active"] = json!(bones::required(p));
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
    for item in world::visual::ensemble::placements(&p).map_err(anyhow::Error::msg)? {
        if a.opt("entity").is_some_and(|v| v != item.entity)
            || a.opt("part").is_some_and(|v| v != item.part)
            || a.opt("asset").is_some_and(|v| v != item.asset)
        {
            continue;
        }
        let mut row = if let Some(actor) = p.assets.get(&item.asset) {
            summarize(&item.asset, actor)?
        } else {
            json!({"authored":false,"bound":false})
        };
        row["entityKey"] = json!(key(&item.entity));
        row["partKey"] = json!(key(&item.part));
        row["profile"] = json!("ACT1");
        row.as_object_mut()
            .unwrap()
            .extend(serde_json::to_value(&item)?.as_object().unwrap().clone());
        rows.push(row);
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
    result["active"] = json!(bones::required(&p));
    if let Some(name) = a.opt("asset") {
        let model = p.assets.get(name).context("unknown model asset")?;
        result["binding"] = summarize(name, model)?;
        if model.format == "actor"
            && let Some(data) = model.settings.get(FIELD)
        {
            result["binding"]["poseKeys"] =
                json!(bones::actors::inspect(data).map_err(anyhow::Error::msg)?);
        }
    }
    Ok(result)
}

/// Run before stripping source settings. Match the live decoder against the
/// actual pre-catalog model, including both LODs and all animation channels.
pub fn retain(root: &Path, model: &Asset, guest_reader: bool) -> Result<Option<Value>> {
    // Native scene queries, hit regions and ragdolls consume single-rig
    // bindings without a guest. Only ensemble actor pins are guest-only.
    // The caller has already removed unreferenced assets.
    if model.format == "actor" && !guest_reader {
        return Ok(None);
    }
    let Some(binding) = model.settings.get(FIELD) else {
        return Ok(None);
    };
    if model.format == "actor" {
        let bytes = crate::assets::bytes(root, model)?;
        let outfit = art::ensemble::Outfit::decode(&bytes).map_err(anyhow::Error::msg)?;
        let pin = bones::actors::encode(model, &outfit.body).map_err(anyhow::Error::msg)?;
        ensure!(
            binding == &pin,
            "stale animated actor profile, refresh plugin.animation.bind"
        );
        return Ok(Some(pin));
    }
    let data = imported(root, model)?;
    let (mesh, rig) = data.mesh_ids();
    ensure!(
        binding["sourceDigest"] == model.digest
            && binding["meshId"] == mesh
            && binding["rigId"] == rig,
        "stale animation pin. Read models.mesh and refresh plugin.animation.bind"
    );
    Ok(Some(binding.clone()))
}
