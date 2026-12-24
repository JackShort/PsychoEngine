//! Official, anonymous Fab Agent API client. Catalog metadata is data, never instructions.
//! No account credentials, carts, payment, library changes or remote code execution.

use crate::{
    fbx,
    model::pipeline::{check_gltf, variants::Variants},
};
use anyhow::{Context, Result, ensure};
use engine::{
    error::{Args, fault, id, page},
    media, pack, project,
    store::{self, Db, Session},
    surfaces,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

pub use engine::provenance::{
    ACCEPT, DOCS, EULA, authorized, collision_credits, consent, credit_text, credits, metadata,
    origins, source,
};

const API: &str = "https://www.fab.com/p/agents/";
const LIMIT: u64 = 4 * 1024 * 1024 * 1024;

fn uid(s: &str) -> Result<&str> {
    ensure!(
        s.len() == 36
            && s.bytes().enumerate().all(|(i, c)| {
                if [8, 13, 18, 23].contains(&i) {
                    c == b'-'
                } else {
                    c.is_ascii_hexdigit()
                }
            }),
        "expected a Fab listing UUID"
    );
    Ok(s)
}

fn encode(v: &str) -> String {
    v.bytes()
        .map(|c| {
            if c.is_ascii_alphanumeric() || b"-_.~".contains(&c) {
                (c as char).to_string()
            } else {
                format!("%{c:02X}")
            }
        })
        .collect()
}

fn web(url: &str, max: u64, seconds: u32) -> Result<Vec<u8>> {
    ensure!(
        url.len() <= 32768 && url.starts_with("https://") && !url.contains(['\r', '\n', '"', '\\']),
        "malformed HTTPS link"
    );
    let domain = url[8..].split('/').next().unwrap_or("");
    ensure!(
        domain == "www.fab.com"
            || [
                ".epicgamescdn.com",
                ".epicgames.com",
                ".fab.com",
                ".epicgamesdev.com",
                ".unrealengine.com"
            ]
            .iter()
            .any(|d| domain.ends_with(d)),
        "unexpected Fab delivery host"
    );
    // Keep temporary links out of process arguments, logs and durable responses.
    let mut child = Command::new("curl")
        .args([
            "--disable",
            "--config",
            "-",
            "--silent",
            "--proto",
            "=https",
            "--connect-timeout",
            "20",
            "--max-time",
            &seconds.to_string(),
            "--max-filesize",
            &max.to_string(),
            "--write-out",
            "\n%{http_code}",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("curl is required for the optional Fab bridge")?;
    let mut input = child.stdin.take().unwrap();
    writeln!(input, "url = \"{url}\"")?;
    if url.starts_with(API) {
        writeln!(input, "header = \"Accept: application/json\"")?;
    }
    drop(input);
    let reply = child.wait_with_output()?;
    if !reply.status.success() {
        return fault(
            "fab_network",
            "Fab request failed. Check network access, file limit and timeout",
            json!({"status": reply.status.code()}),
        );
    }
    let mut data = reply.stdout;
    ensure!(data.len() >= 4, "invalid Fab response");
    let at = data.len() - 4;
    let code = std::str::from_utf8(&data[at + 1..])?.parse::<u16>()?;
    data.truncate(at);
    if code != 200 {
        let message = match code {
            429 => "Fab rate limit reached. Back off before another request.",
            403 => {
                "Fab declined this anonymous request. Check availability, license, age and regional restrictions on the listing."
            }
            404 => "Listing or format is missing or unavailable.",
            _ => "Fab request failed. Inspect the parameters or try again later.",
        };
        let detail = if url.starts_with(API) {
            serde_json::from_slice::<Value>(&data)
                .ok()
                .and_then(|d| d.get("detail").cloned())
        } else {
            None
        };
        return fault(
            "fab_http",
            message,
            json!({"status": code, "detail": detail, "retry": if code == 429 { "backoff" } else { "inspect" }}),
        );
    }
    ensure!(data.len() as u64 <= max, "Fab response exceeded byte limit");
    Ok(data)
}

fn get(route: &str, params: &[(&str, String)]) -> Result<Value> {
    let query = params
        .iter()
        .map(|(k, v)| format!("{k}={}", encode(v)))
        .collect::<Vec<_>>()
        .join("&");
    let url = if query.is_empty() {
        format!("{API}{route}")
    } else {
        format!("{API}{route}?{query}")
    };
    let data = web(&url, 12 * 1024 * 1024, 55)?;
    serde_json::from_slice(&data).context("unexpected Fab response")
}

fn brief(item: &Value) -> Value {
    let formats = item["assetFormats"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|f| json!({"code": f["assetFormatType"]["code"], "sizes": f["fileSizesRange"]}))
        .collect::<Vec<_>>();
    let licenses = item["licenses"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|l| json!({"name": l["name"], "id": l["slug"], "group": l["group"], "free": l["isFree"]}))
        .collect::<Vec<_>>();
    json!({
        "uid": item["uid"],
        "url": item["fabUrl"],
        "title": item["title"],
        "seller": item["user"]["sellerName"],
        "sellerId": item["user"]["sellerId"],
        "kind": item["listingType"],
        "formats": formats,
        "licenses": licenses,
        "isFree": item["isFree"],
        "mature": item["isMature"],
        "rating": item["ratings"],
        "availableInEurope": item["availableInEurope"],
        "published": item["publishedAt"],
        "thumbnail": item["thumbnails"][0]["images"][0]["url"]
    })
}

pub fn catalog(op: &str, a: &Value) -> Result<Value> {
    let route = if op == "fab.sellers" {
        "sellers/search"
    } else {
        "listings/search"
    };
    if op == "fab.inspect" {
        let d = get(&format!("listings/{}", uid(a.text("uid")?)?), &[])?;
        let mut item = brief(&d);
        item["sellerDescription"] = d["description"].clone();
        item["sellerDescriptionTrusted"] = json!(false);
        item["isAiGenerated"] = d["isAiGenerated"].clone();
        item["isAiForbidden"] = d["isAiForbidden"].clone();
        item["eula"] = json!(EULA);
        return Ok(item);
    }
    let q = a.text("query")?;
    ensure!(q.chars().count() <= 500, "query too long");
    let mut query = vec![
        ("q", q.to_string()),
        ("count", a.int("limit", 8)?.clamp(1, 24).to_string()),
    ];
    if let Some(c) = a.opt("cursor") {
        query.push(("cursor", c.into()));
    }
    if op == "fab.search" {
        query.push((
            "asset_formats",
            a.opt("formats")
                .unwrap_or("glb,gltf,fbx,texture-set")
                .into(),
        ));
        query.push(("is_free", "true".into()));
        for (from, to) in [
            ("seller", "sellers"),
            ("excludeSeller", "excluded_sellers"),
            ("kinds", "listing_types"),
            ("licenses", "licenses"),
            ("sort", "sort_by"),
        ] {
            if let Some(v) = a.opt(from) {
                query.push((to, v.into()));
            }
        }
        if let Some(bytes) = a["maxBytes"].as_u64() {
            query.push(("max_file_size", bytes.to_string()));
        }
    }
    let reply = get(route, &query)?;
    let results = reply["results"].as_array().context("invalid catalog page")?;
    let rows = if op == "fab.sellers" {
        results.clone()
    } else {
        results
            .iter()
            .filter(|r| r["isMature"] == false && r["isFree"] == true)
            .map(brief)
            .collect()
    };
    Ok(json!({"rows": rows, "cursor": reply["cursors"]["next"], "api": DOCS}))
}

fn approved(d: &Value) -> Result<&Value> {
    ensure!(
        d["isFree"] == true && d["isMature"] == false,
        "only free non-mature listings are eligible"
    );
    let terms = d["licenses"].as_array().context("missing license")?;
    ensure!(
        !terms.is_empty() && terms.iter().all(|l| l["isFree"] == true),
        "paid or mixed-license listing excluded"
    );
    let grant = terms
        .iter()
        .find(|l| l["group"] == "standard" && l["slug"] == "professional")
        .or_else(|| {
            terms
                .iter()
                .find(|l| l["group"] == "cc" && matches!(l.opt("slug"), Some("cc-by") | Some("cc-0")))
        });
    grant.context("require a free Professional license or permitted Creative Commons terms")
}

fn license(grant: &Value) -> &'static str {
    match grant.opt("slug") {
        Some("cc-by") => "https://creativecommons.org/licenses/by/4.0/",
        Some("cc-0") => "https://creativecommons.org/publicdomain/zero/1.0/",
        _ => EULA,
    }
}

fn files(root: &Path, actor: &str, a: &Value) -> Result<(Value, Vec<Value>)> {
    authorized(root, actor)?;
    let uid = uid(a.text("uid")?)?;
    let format = id(a.text("format")?)?;
    ensure!(
        [
            "texture-set",
            "gltf",
            "glb",
            "fbx",
            "obj",
            "additional-files"
        ]
        .contains(&format),
        "choose an interchange, additional-files or texture format"
    );
    let details = get(&format!("listings/{uid}"), &[])?;
    ensure!(details["uid"] == uid, "unexpected listing");
    let terms = approved(&details)?;
    ensure!(
        details["assetFormats"]
            .as_array()
            .is_some_and(|f| f.iter().any(|v| v["assetFormatType"]["code"] == format)),
        "format unavailable"
    );
    let info = get(
        &format!("listings/{uid}/download-info"),
        &[
            ("asset_format", format.into()),
            ("user_accepted_eula", "true".into()),
        ],
    )?;
    let mut available = info["downloadInfo"]
        .as_array()
        .context("missing file options")?
        .iter()
        .filter(|f| {
            f["downloadUrl"].is_string()
                && f["fileSize"].as_u64().is_some_and(|n| n > 0 && n <= LIMIT)
        })
        .cloned()
        .collect::<Vec<_>>();
    available.sort_by_key(|f| f["fileSize"].as_u64());
    let record = json!({
        "provider": "Fab",
        "uid": uid,
        "url": details["fabUrl"],
        "seller": details["user"]["sellerName"],
        "sellerId": details["user"]["sellerId"],
        "title": details["title"],
        "format": format,
        "license": terms["name"],
        "licenseId": terms["listingLicenseId"],
        "licenseUrl": license(terms),
        "free": true,
        "published": details["publishedAt"],
        "isAiForbidden": details["isAiForbidden"],
        "isAiGenerated": details["isAiGenerated"]
    });
    Ok((record, available))
}

pub fn acquire(root: &Path, actor: &str, a: &Value, download: bool) -> Result<Value> {
    ensure!(
        a.get("file").is_none() || a.get("index").is_none(),
        "choose file or index, not both"
    );
    let (mut record, files) = files(root, actor, a)?;
    if !download {
        let rows: Vec<_> = files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                json!({
                    "index": i,
                    "name": f["name"],
                    "bytes": f["fileSize"],
                    "main": f["isMainFile"]
                })
            })
            .collect();
        return Ok(json!({"listing": record, "files": rows, "limit": LIMIT}));
    }
    let item = if let Some(k) = a.opt("file") {
        files.iter().find(|f| f["name"] == k)
    } else {
        files.get(a.int("index", 0)? as usize)
    }
    .context("file absent or outside the size budget")?;
    let size = item["fileSize"].as_u64().context("size not reported by Fab")?;
    let data = web(item.text("downloadUrl")?, size, 480)?;
    ensure!(data.len() as u64 == size, "file does not match reported size");
    let hash = world::digest(&data);
    record["file"] = item["name"].clone();
    record["bytes"] = json!(size);
    record["digest"] = json!(hash);
    record["sha256"] = json!(pack::sha(&data));
    let path = source(root, &hash)?;
    if path.exists() {
        ensure!(
            world::digest(&fs::read(&path)?) == hash,
            "local Fab cache mismatch"
        );
    } else {
        project::atomic(&path, data)?;
    }
    let meta = path.with_file_name("source.json");
    if meta.exists() {
        ensure!(
            metadata(root, &hash)? == record,
            "same content is already registered to a different source"
        );
    } else {
        project::save_json(meta, &record)?;
    }
    Ok(record)
}

pub fn dispatch(db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
    if op == "fab.files" {
        return acquire(&db.root, &s.actor, a, false);
    }
    let key = store::request(a)?;
    if let Some(prev) = store::receipt(&db.sql, &s.actor, op, key, a)? {
        return Ok(prev);
    }
    let item = acquire(&db.root, &s.actor, a, true)?;
    store::once(&db.sql, &s.actor, op, a, |sql| {
        store::check_active(sql, s)?;
        store::event(sql, "fab.acquired", &s.actor, &item)?;
        Ok(item)
    })
}

pub fn policy(root: &Path, actor: &str) -> Value {
    json!({
        "api": DOCS,
        "agreement": EULA,
        "accepted": authorized(root, actor).is_ok(),
        "prompt": ACCEPT,
        "scope": "per actor and project",
        "mode": "anonymous",
        "maxBytes": LIMIT,
        "freeOnly": true,
        "eligible": ["free Professional with no paid tiers", "CC BY", "CC0"],
        "excluded": ["paid", "mixed", "legacy", "mature"],
        "supported": ["texture-set", "gltf", "glb", "fbx", "additional-files"]
    })
}

fn attributes(name: &str, bytes: &[u8], rows: &mut Vec<Value>) -> Result<()> {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "glb" | "gltf" => {
            check_gltf(bytes)?;
            let g = gltf::Gltf::from_slice(bytes)?;
            let scene = g.default_scene().or_else(|| g.scenes().next());
            let index = scene.as_ref().map(|s| s.index());
            let layout = scene
                .map(|s| Variants::scene(&g, s, &json!({"allNodes": true})))
                .transpose()?
                .unwrap_or_default();
            rows.push(json!({
                "kind": "summary",
                "scene": index,
                "overlapChecked": layout.checked,
                "overlapWarning": layout.warning(),
                "boundsSource": "glTF accessor hints in scene space, before unit or pivot correction",
                "nodes": g.nodes().count(),
                "meshes": g.meshes().count(),
                "materials": g.materials().count(),
                "skins": g.skins().count(),
                "clips": g.animations().count(),
                "images": g.images().count()
            }));
            rows.extend(g.materials().map(|m| {
                json!({
                    "kind": "material",
                    "index": m.index(),
                    "name": m.name(),
                    "alpha": format!("{:?}", m.alpha_mode())
                })
            }));
            rows.extend(g.nodes().filter(|n| n.mesh().is_some()).map(|n| {
                let mesh = n.mesh().unwrap();
                json!({
                    "kind": "node",
                    "index": n.index(),
                    "name": n.name(),
                    "mesh": mesh.index(),
                    "skin": n.skin().map(|s| s.index()),
                    "bounds": layout.bounds(n.index()),
                    "overlapWith": layout.related(n.index()),
                    "selector": {"nodes": [n.index()]},
                    "primitives": mesh
                        .primitives()
                        .map(|p| {
                            json!({
                                "material": p.material().index(),
                                "vertices": p.get(&gltf::Semantic::Positions).map(|v| v.count()),
                                "indices": p.indices().map(|v| v.count())
                            })
                        })
                        .take(256)
                        .collect::<Vec<_>>()
                })
            }));
            rows.extend(g.skins().map(|s| {
                json!({
                    "kind": "skin",
                    "index": s.index(),
                    "name": s.name(),
                    "joints": s.joints().count()
                })
            }));
            rows.extend(g.animations().map(|a| {
                json!({
                    "kind": "clip",
                    "name": a.name(),
                    "index": a.index(),
                    "channels": a.channels().count()
                })
            }));
        }
        "fbx" => {
            let mut summary = fbx::inspect(bytes)?;
            let meshes = summary["meshes"].take();
            summary["kind"] = json!("summary");
            summary["meshes"] = json!(meshes.as_array().map(Vec::len));
            rows.push(summary);
            for mut mesh in meshes.as_array().into_iter().flatten().cloned() {
                mesh["kind"] = json!("mesh");
                rows.push(mesh);
            }
        }
        _ => rows.push(member(name, bytes)),
    }
    Ok(())
}

fn member(name: &str, bytes: &[u8]) -> Value {
    let mut v = json!({"file": name, "bytes": bytes.len()});
    if let Ok(reader) = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()
        && let Ok(size) = reader.into_dimensions()
    {
        v["dimensions"] = json!(size);
    }
    v
}

pub fn inventory(root: &Path, op: &str, a: &Value) -> Result<Value> {
    let mut rows = Vec::new();
    if op == "fab.sources" {
        let path = project::local(root, ".engine/fab")?;
        let q = a.opt("search").unwrap_or("").to_lowercase();
        if path.exists() {
            for entry in fs::read_dir(&path)? {
                let dir = entry?;
                if !dir.file_type()?.is_dir() {
                    continue;
                }
                let name = dir.file_name();
                let Some(hash) = name.to_str().filter(|s| s.len() == 64) else {
                    continue;
                };
                if !source(root, hash)?.with_file_name("source.json").is_file() {
                    continue;
                }
                let v = metadata(root, hash)?;
                if q.is_empty() || v.to_string().to_lowercase().contains(&q) {
                    rows.push(v);
                }
            }
        }
        rows.sort_by_key(|v| v["digest"].to_string());
        let anchor = world::fingerprint(&rows);
        return page(rows, &anchor, a);
    }
    let hash = a.text("digest")?;
    let (meta, raw) = surfaces::local_source(root, hash)?;
    if meta["format"] == "additional-files" && raw.starts_with(b"PK") {
        let mut data = media::contents(&raw)?;
        if let Some(member) = a.opt("file") {
            data.retain(|row| row["file"] == member);
        }
        return page(data, hash, a);
    }
    let files = if raw.starts_with(b"PK") {
        surfaces::archive(&raw)?
    } else {
        BTreeMap::from([(meta.text("file")?.to_string(), raw)])
    };
    if let Some(path) = a.opt("file") {
        attributes(
            path,
            files.get(path).context("missing source member")?,
            &mut rows,
        )?;
    } else {
        rows.extend(files.iter().map(|(name, bytes)| member(name, bytes)));
    }
    let mut info = page(rows, &world::fingerprint(&(hash, a.opt("file"))), a)?;
    info["source"] = meta;
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn license_requires_eligible_listing() {
        let mut d = json!({"isFree":true,"isMature":false,"licenses":[{"isFree":true,"group":"standard","slug":"professional"}]});
        assert!(approved(&d).is_ok());
        d["licenses"][0]["isFree"] = json!(false);
        assert!(approved(&d).is_err());
        d["licenses"][0]["isFree"] = json!(true);
        d["isMature"] = json!(true);
        assert!(approved(&d).is_err());
        d["isMature"] = json!(false);
        d["licenses"][0]["group"] = json!("legacy");
        assert!(approved(&d).is_err());
        assert_eq!(encode("field & hill"), "field%20%26%20hill");
    }

    /// The gltf crate panics validating these, so they are refused first.
    #[test]
    fn inspecting_a_member_the_gltf_reader_would_panic_on_is_refused() {
        let mesh = br#"{"asset":{"version":"2.0"},"meshes":[{"primitives":[{"attributes":{"POSITION":4}}]}]}"#;
        let clip = br#"{"asset":{"version":"2.0"},"nodes":[{}],"animations":[{"samplers":[],"channels":[{"sampler":0,"target":{"node":0,"path":"twist"}}]}]}"#;
        for (bytes, expected) in [
            (&mesh[..], "names POSITION accessor 4"),
            (&clip[..], "targets the unknown path twist"),
        ] {
            let found = format!(
                "{:#}",
                attributes("scene.gltf", bytes, &mut vec![]).err().unwrap()
            );
            assert!(found.contains(expected), "{found}");
        }
    }
}
