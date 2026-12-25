//! What a build says about models that asked for clusters and did not get them.
use anyhow::Result;
use art::refinement::{Limits, refused};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Models named in the message. The rows list every one.
const NAMED: usize = 4;

/// One warning for every scene a build holds, the opening one and each level.
/// `None` when the cooker gave every model what it asked for.
pub(crate) fn warning(p: &world::Project, files: &BTreeMap<String, Vec<u8>>) -> Result<Option<Value>> {
    let mut found = BTreeMap::<(String, String), Vec<&str>>::new();
    for (name, bytes) in files {
        let Some(level) = name.strip_suffix("scenery.json").filter(|l| l.is_empty() || l.ends_with('/')) else { continue };
        let index: art::scene::Manifest = serde_json::from_slice(bytes)?;
        let models = index.visuals.conventional.iter().filter_map(|(&slot, why)| {
            let source = index.visuals.models.get(slot as usize)?.source.as_str();
            refused(&p.assets.get(source)?.settings, why).then_some((source, why.as_str()))
        });
        let prototypes = index.unclustered.iter().map(|(name, why)| (name.as_str(), why.as_str()));
        for (asset, why) in models.chain(prototypes) {
            let levels = found.entry((asset.into(), why.into())).or_default();
            let level = if level.is_empty() { "initial" } else { level.trim_end_matches('/') };
            if levels.last() != Some(&level) {
                levels.push(level);
            }
        }
    }
    if found.is_empty() {
        return Ok(None);
    }
    let named = found.keys().take(NAMED).map(|(asset, _)| asset.as_str()).collect::<Vec<_>>().join(", ");
    let more = found.len().saturating_sub(NAMED);
    let more = if more > 0 { format!(" and {more} more") } else { String::new() };
    let rows = found
        .iter()
        .map(|((asset, why), levels)| {
            let (reason, hint) = explain(p, why);
            json!({"asset": asset, "reason": why, "message": reason, "hint": hint, "scenes": levels})
        })
        .collect::<Vec<_>>();
    Ok(Some(json!({"severity": "warning", "kind": "models_not_clustered", "target": "assets",
        "message": format!("{named}{more} asked for clusters and kept conventional levels. They stay in graphics memory whole and draw more triangles."),
        "count": rows.len(), "models": rows})))
}

/// The cooker's reason in words, and what the author can do about it.
fn explain(p: &world::Project, why: &str) -> (String, String) {
    let budgets = p.budgets();
    let limits = Limits::for_project(p);
    // Two of the limits are those of a browser until the target says otherwise.
    let desktop = |rest: &str| {
        if budgets.is_unlimited() {
            return rest.to_owned();
        }
        format!("For a desktop game, set game.budgets.target to \"native\", which raises this limit. {rest}")
    };
    let off = || "Set clustered to false to accept this.".to_owned();
    match why {
        "page budget" => (
            format!("With its clusters the scene would need more than {} pages.", limits.detail_pages),
            desktop("Otherwise raise pageKiB in the clustered setting of the largest models."),
        ),
        "placed buffer budget" => (
            format!(
                "Its placements would pass the scene's limit of {} placed cluster nodes, {} placed parts or {} drawn indices.",
                limits.placed_nodes, limits.placed_groups, limits.cut_indices
            ),
            desktop("Otherwise place fewer copies, or raise leafTriangles in its clustered setting."),
        ),
        "stream budget" => (
            format!("With its clusters the scene would pass its {} vertices or {} indices.", budgets.geometry.vertices, budgets.geometry.indices),
            "Raise game.budgets.geometry, or leave it out in a project that is not for the browser.".into(),
        ),
        "animated" => ("A deformation moves its vertices.".into(), off()),
        "deformed" => ("It has blend shapes, which move its vertices.".into(), off()),
        "transparent" => ("It is transparent.".into(), "Make its material opaque or masked, or set clustered to false.".into()),
        "no reducible cluster" => ("No part of it can be simplified.".into(), off()),
        other => (format!("The cooker says: {other}."), off()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use art::visual::{Catalog, Model};

    fn scenery(reasons: &[(&str, &str)], prototypes: &[(&str, &str)]) -> Vec<u8> {
        let visuals = Catalog {
            models: reasons.iter().map(|(name, _)| Model { source: (*name).into(), ..Default::default() }).collect(),
            conventional: reasons.iter().enumerate().map(|(k, (_, why))| (k as u32, (*why).into())).collect(),
            ..Default::default()
        };
        let unclustered = prototypes.iter().map(|(name, why)| ((*name).into(), (*why).into())).collect();
        serde_json::to_vec(&art::scene::Manifest { visuals, unclustered, ..Default::default() }).unwrap()
    }

    #[test]
    fn a_build_names_every_model_that_did_not_get_its_clusters() {
        let mut p = world::fixtures::example();
        for (name, clustered) in [("wall", json!(true)), ("glass", json!({})), ("rock", json!("auto")), ("pane", json!("auto")), ("quiet", json!(true))] {
            let asset = serde_json::from_value(json!({"digest": "", "format": "model", "source": "", "license": "CC0-1.0",
                "bytes": 0, "settings": {"clustered": clustered}})).unwrap();
            p.assets.insert(name.into(), asset);
        }
        p.game.budgets = Some(serde_json::from_value(json!({"target": "web"})).unwrap());
        // A model that never asked, and one whose fate was left to the cooker.
        let quiet = [("shape", "not requested"), ("quiet", "disabled"), ("rock", "below cluster threshold"), ("pane", "transparent")];
        let mut files = BTreeMap::from([("scenery.json".to_owned(), scenery(&quiet, &[])), ("world.json".to_owned(), b"-".to_vec())]);
        assert!(warning(&p, &files).unwrap().is_none());

        files.insert("scenery.json".into(), scenery(&[("wall", "stream budget"), ("glass", "transparent")], &[("fern", "placed buffer budget")]));
        files.insert("levels/cave/scenery.json".into(), scenery(&[("wall", "stream budget"), ("rock", "page budget")], &[]));
        let found = warning(&p, &files).unwrap().unwrap();
        assert_eq!((&found["kind"], &found["count"]), (&json!("models_not_clustered"), &json!(4)));
        let row = |found: &Value, name: &str| found["models"].as_array().unwrap().iter().find(|r| r["asset"] == name).unwrap().clone();
        assert_eq!(row(&found, "wall")["scenes"], json!(["levels/cave", "initial"]));
        assert_eq!(row(&found, "fern")["scenes"], json!(["initial"]));
        assert!(row(&found, "wall")["message"].as_str().unwrap().contains("2400000"), "{found}");
        assert!(row(&found, "rock")["message"].as_str().unwrap().contains("1024 pages"), "{found}");
        for name in ["rock", "fern"] {
            assert!(row(&found, name)["hint"].as_str().unwrap().contains("game.budgets.target"), "{found}");
        }
        assert!(found["models"].as_array().unwrap().iter().all(|r| !r["message"].as_str().unwrap().contains("cooker says")));

        // The setting is no answer where it is already made.
        p.game.budgets = Some(serde_json::from_value(json!({"target": "native"})).unwrap());
        let found = warning(&p, &files).unwrap().unwrap();
        let pages = format!("{} pages", Limits::for_project(&p).detail_pages);
        assert!(row(&found, "rock")["message"].as_str().unwrap().contains(&pages), "{found}");
        assert!(!row(&found, "rock")["hint"].as_str().unwrap().contains("game.budgets.target"), "{found}");
    }
}
