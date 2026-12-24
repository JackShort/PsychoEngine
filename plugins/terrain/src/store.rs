//! Persistence of authored `TerrainSpec` documents inside `Project.documents`
//! and `Project.game.plugin_configs["terrain"]`.

use crate::cache::{PrefixDigests, TerrainPlan};
use crate::material::remove_terrain_materials;
use crate::schema::TerrainSpec;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use world::Project;

pub const DOC_PREFIX: &str = "terrain.mesh.";
pub const PLUGIN_ID: &str = "terrain";

/// Persisted document wrapping an authored `TerrainSpec` plus its last build metadata.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredTerrain {
    pub version: u32,
    pub spec: TerrainSpec,
    pub digests: PrefixDigests,
    #[serde(default)]
    pub cooked: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partition_entities: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub partition_assets: Vec<String>,
}

pub fn doc_key(id: &str) -> String {
    format!("{DOC_PREFIX}{id}")
}

pub fn read(project: &Project, id: &str) -> Result<Option<StoredTerrain>> {
    let key = doc_key(id);
    let Some(raw) = project.documents.get(&key) else {
        return Ok(None);
    };
    let stored: StoredTerrain =
        serde_json::from_value(raw.clone()).with_context(|| format!("invalid terrain document {key}"))?;
    Ok(Some(stored))
}

/// Whether the terrain's partitions exist. Leaves its recipe unread, which can be long.
pub fn is_cooked(project: &Project, id: &str) -> bool {
    project.documents.get(&doc_key(id)).is_some_and(|doc| doc["cooked"] == true)
}

pub fn list(project: &Project) -> Vec<String> {
    project
        .documents
        .keys()
        .filter_map(|k| k.strip_prefix(DOC_PREFIX).map(str::to_string))
        .collect()
}

pub fn write_stored(project: &mut Project, stored: StoredTerrain) -> Result<()> {
    let key = doc_key(&stored.spec.id);
    project
        .documents
        .insert(key, serde_json::to_value(&stored)?);
    sync_plugin_config(project);
    Ok(())
}

pub fn write(project: &mut Project, spec: TerrainSpec) -> Result<(StoredTerrain, TerrainPlan)> {
    spec.validate()?;
    let prev = read(project, &spec.id)?;
    let plan = TerrainPlan::build(&spec, prev.as_ref().map(|s| &s.digests));
    let stored = StoredTerrain {
        version: 1,
        spec: spec.clone(),
        digests: plan.digests.clone(),
        cooked: prev.as_ref().is_some_and(|p| p.cooked),
        partition_entities: prev.as_ref().map_or_else(Vec::new, |p| p.partition_entities.clone()),
        partition_assets: prev.as_ref().map_or_else(Vec::new, |p| p.partition_assets.clone()),
    };
    write_stored(project, stored.clone())?;
    Ok((stored, plan))
}

pub fn remove(project: &mut Project, id: &str) -> Result<bool> {
    let key = doc_key(id);
    let removed = project.documents.remove(&key);
    if let Some(raw) = &removed
        && let Ok(stored) = serde_json::from_value::<StoredTerrain>(raw.clone())
    {
        project
            .scene
            .entities
            .retain(|e| !stored.partition_entities.contains(&e.id));
        for asset_id in &stored.partition_assets {
            project.assets.remove(asset_id);
        }
    }
    remove_terrain_materials(project, id);
    sync_plugin_config(project);
    Ok(removed.is_some())
}

fn sync_plugin_config(project: &mut Project) {
    let ids = list(project);
    if ids.is_empty() {
        project.game.plugin_configs.remove(PLUGIN_ID);
    } else {
        project.game.plugin_configs.insert(
            PLUGIN_ID.to_string(),
            json!({
                "enabled": true,
                "terrains": ids,
            }),
        );
    }
}

pub fn validate_all(project: &Project, issues: &mut Vec<Value>) {
    for (key, value) in &project.documents {
        let Some(id) = key.strip_prefix(DOC_PREFIX) else {
            continue;
        };
        match serde_json::from_value::<StoredTerrain>(value.clone()) {
            Ok(stored) => {
                if stored.spec.id != id {
                    issues.push(json!({
                        "plugin": PLUGIN_ID,
                        "code": "terrain_id_mismatch",
                        "document": key,
                        "message": format!("terrain document key {key:?} does not match spec.id {:?}", stored.spec.id),
                    }));
                }
                if let Err(err) = stored.spec.validate() {
                    issues.push(json!({
                        "plugin": PLUGIN_ID,
                        "code": "terrain_invalid_spec",
                        "document": key,
                        "message": err.to_string(),
                    }));
                }
            }
            Err(err) => {
                issues.push(json!({
                    "plugin": PLUGIN_ID,
                    "code": "terrain_corrupt_document",
                    "document": key,
                    "message": err.to_string(),
                }));
            }
        }
    }
}
