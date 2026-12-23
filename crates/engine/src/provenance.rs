//! Core asset provenance, attribution credits, and local Fab vault/consent helpers.
//!
//! Pure data helpers shared across `pack`, `library`, `dependencies`, `surfaces`,
//! `pe-pcg`, and `pe-importers` so core crates never depend on `pe-importers`.
use crate::{
    error::{Args, fault, id},
    project, store,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

pub const EULA: &str = "https://www.fab.com/eula";
pub const ACCEPT: &str =
    "I have read and agree to the [Fab End User License Agreement](https://www.fab.com/eula).";
pub const DOCS: &str = "https://www.fab.com/llms.txt";

pub fn consent_path(root: &Path, actor: &str) -> Result<PathBuf> {
    project::local(root, &format!(".engine/legal/fab-{}.json", id(actor)?))
}

/// CLI-only record of a human decision. Script and MCP tools cannot grant this.
pub fn consent(root: &Path, actor: &str, answer: &str) -> Result<Value> {
    let root = crate::project::canonical(root)?;
    let game: world::Game = project::json_file(project::local(&root, "game.json")?)?;
    ensure!(answer == ACCEPT, "acceptance required. {ACCEPT}");
    let mark = json!({
        "project": game.id,
        "location": world::fingerprint(&root),
        "actor": actor,
        "agreement": EULA,
        "accepted": true,
        "at": store::now()
    });
    store::private_dir(&project::local(&root, ".engine")?)?;
    project::save_json(consent_path(&root, actor)?, &mark)?;
    Ok(json!({"project": game.id, "agreement": EULA, "accepted": true}))
}

pub fn authorized(root: &Path, actor: &str) -> Result<()> {
    let game: world::Game = project::json_file(project::local(root, "game.json")?)?;
    if let Ok(mark) = project::json_file::<Value>(consent_path(root, actor)?) {
        if mark["project"] == game.id
            && mark["location"] == world::fingerprint(&root)
            && mark["actor"] == actor
            && mark["accepted"] == true
            && mark["agreement"] == EULA
        {
            return Ok(());
        }
    }
    fault(
        "fab_consent_required",
        ACCEPT,
        json!({"project": game.id, "agreement": EULA}),
    )
}

pub fn source(root: &Path, hash: &str) -> Result<PathBuf> {
    ensure!(
        hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit()),
        "expected a full source digest"
    );
    project::local(root, &format!(".engine/fab/{hash}/source"))
}

pub fn metadata(root: &Path, hash: &str) -> Result<Value> {
    let path = source(root, hash)?.with_file_name("source.json");
    let v = project::json_file::<Value>(path)?;
    ensure!(
        v["digest"] == hash && v["provider"] == "Fab" && v["free"] == true,
        "invalid local metadata"
    );
    Ok(v)
}

/// A derived model can contain a mesh, motion and surfaces from different
/// listings. Each keeps its own grant even after its parent record is removed.
pub fn origins(asset: &world::Asset) -> Vec<(&Value, &str)> {
    let mut seen = std::collections::BTreeSet::new();
    let mut rows = vec![];
    let inherited = asset.settings["origins"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|record| {
            (
                &record["provenance"],
                record.opt("license").unwrap_or(&asset.license),
            )
        });
    for (origin, license) in inherited.chain(std::iter::once((
        &asset.settings["provenance"],
        asset.license.as_str(),
    ))) {
        let Some(uid) = origin.opt("uid") else {
            continue;
        };
        if origin["provider"] == "Fab" && seen.insert((uid, origin.opt("digest"))) {
            rows.push((origin, license));
        }
    }
    rows
}

/// A fitted collider can outlive the visible mesh. Snapshot attribution
/// separately from its distributability and geometry in the fitting recipe.
pub fn collision_credits(asset: &world::Asset) -> Value {
    let records = origins(asset)
        .into_iter()
        .map(|(origin, license)| {
            let mut attribution = json!({});
            for key in [
                "uid",
                "provider",
                "digest",
                "sha256",
                "title",
                "seller",
                "url",
                "licenseUrl",
                "free",
                "isAiGenerated",
            ] {
                if let Some(v) = origin.get(key) {
                    attribution[key] = v.clone();
                }
            }
            json!({"license": license, "provenance": attribution})
        })
        .collect::<Vec<_>>();
    json!({"origins": records, "localCredits": asset.settings["localCredits"]})
}

fn retained_fits(p: &world::Project) -> impl Iterator<Item = (&str, &Value)> {
    p.scene
        .recipes
        .iter()
        .filter_map(|(key, r)| {
            let fit = key.strip_prefix("geometry.output.")?;
            (r["kind"] == "collision").then_some((fit, &r["info"]["source"]["assets"]))
        })
        .flat_map(|(fit, assets)| {
            assets
                .as_array()
                .into_iter()
                .flatten()
                .map(move |a| (fit, a))
        })
        .filter(move |(_, a)| {
            a.opt("id").is_some_and(|id| {
                p.assets.get(id).is_none_or(|v| {
                    v.digest != a["digest"] || v.author != a["author"] || v.license != a["license"]
                })
            })
        })
}

pub fn credits(p: &world::Project) -> Vec<Value> {
    let mut groups = std::collections::BTreeMap::new();
    let mut record = |origin: &Value, license: &str, id: &str, format: &str, digest: &str| {
        let Some(uid) = origin.opt("uid") else {
            return;
        };
        if origin["provider"] != "Fab" {
            return;
        }
        let item = groups.entry(uid.to_owned()).or_insert_with(|| {
            json!({
                "uid": uid,
                "title": origin["title"],
                "seller": origin["seller"],
                "url": origin["url"],
                "license": license,
                "licenseUrl": origin["licenseUrl"],
                "free": origin["free"],
                "aiGenerated": origin["isAiGenerated"],
                "assets": []
            })
        });
        item["assets"].as_array_mut().unwrap().push(json!({
            "id": id,
            "format": format,
            "source": origin["digest"],
            "sha256": origin["sha256"],
            "cooked": digest
        }));
    };
    for (id, asset) in &p.assets {
        if crate::assets::users(p, id).is_empty() {
            continue;
        }
        for (origin, license) in origins(asset) {
            record(origin, license, id, &asset.format, &asset.digest);
        }
    }
    for (fit, asset) in retained_fits(p) {
        for v in asset["credits"]["origins"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let id = format!("collision:{fit}/{}", asset.opt("id").unwrap_or("source"));
            record(
                &v["provenance"],
                v.opt("license").unwrap_or(""),
                &id,
                "collision",
                asset.opt("digest").unwrap_or(""),
            );
        }
    }
    groups.into_values().collect()
}

pub fn credit_text(p: &world::Project) -> String {
    let mut out = String::new();
    let mut local = std::collections::BTreeSet::new();
    for (name, asset) in &p.assets {
        if crate::assets::users(p, name).is_empty() {
            continue;
        }
        if let Some(records) = asset.settings["localCredits"].as_array() {
            for credit in records {
                local.insert((
                    credit.opt("title").unwrap_or(name),
                    credit.opt("author").unwrap_or(&asset.author),
                    credit.opt("license").unwrap_or(&asset.license),
                ));
            }
        } else if origins(asset).is_empty() {
            local.insert((name.as_str(), asset.author.as_str(), asset.license.as_str()));
        }
    }
    for (_, asset) in retained_fits(p) {
        let id = asset.opt("id").unwrap_or("Collision geometry");
        let author = asset.opt("author").unwrap_or("");
        let license = asset.opt("license").unwrap_or("");
        if let Some(records) = asset["credits"]["localCredits"].as_array() {
            for credit in records {
                local.insert((
                    credit.opt("title").unwrap_or(id),
                    credit.opt("author").unwrap_or(author),
                    credit.opt("license").unwrap_or(license),
                ));
            }
        } else if asset["credits"]["origins"]
            .as_array()
            .is_none_or(|list| list.is_empty())
        {
            local.insert((id, author, license));
        }
    }
    for (title, author, license) in local {
        out.push_str(&format!(
            "{title} · {author} · {license}\nAdapted and optimized for this game.\n\n"
        ));
    }
    for item in credits(p) {
        let title = item
            .opt("title")
            .or_else(|| item.opt("uid"))
            .unwrap_or("Fab asset");
        let seller = item.opt("seller").unwrap_or("Fab seller");
        let license = item.opt("license").unwrap_or("");
        let url = item.opt("url").unwrap_or("");
        let terms = item.opt("licenseUrl").unwrap_or("");
        out.push_str(&format!(
            "{title} · {seller} · {license}\n{url}\n{terms}\nAdapted and optimized for this game.\n\n"
        ));
    }
    out
}
