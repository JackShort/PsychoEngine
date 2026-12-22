use super::*;
fn invocation(db: &Db, p: &Project, a: &Value) -> Result<(Value, String)> {
    let key = id(a.text("invocation")?)?;
    let desc = evidence::descriptor(db, key)?;
    ensure!(
        desc["metadata"]["type"] == "pluginInvocation" && desc["kind"] == JSON,
        "expected a private plugin invocation receipt"
    );
    let run: Value = serde_json::from_slice(&evidence::bytes(db, &desc)?)?;
    let name = bundle::name(a.text("id")?)?;
    let pin = p
        .game
        .package_lock
        .get(name)
        .context("package no longer installed")?;
    ensure!(
        run["plugin"] == name && run["release"] == pin.sha256,
        "package or release changed, recompile"
    );
    ensure!(
        a.text("base")? == run["revision"],
        "stale authoring result, recompile against this base"
    );
    Ok((run, key.into()))
}
fn file(
    db: &Db,
    key: &str,
    run: &Value,
    output: &str,
    mime: &str,
    expected: &str,
) -> Result<Vec<u8>> {
    let desc = evidence::descriptor(db, id(key)?)?;
    let meta = &desc["metadata"];
    ensure!(
        meta["invocation"] == expected
            && meta["product"] == output
            && desc["kind"] == mime
            && meta["type"] == "pluginProduct"
            && meta["sha256"] == run["outputs"][output]["sha256"],
        "expected {mime} product {output} from this invocation"
    );
    let bytes = evidence::bytes(db, &desc)?;
    ensure!(sha(&bytes) == meta["sha256"], "product checksum changed");
    Ok(bytes)
}

fn check_doc_sources(p: &Project, key: &str, doc: &Value) -> Result<()> {
    for (asset, digest) in doc["assets"]
        .as_object()
        .context("document assets must be an object")?
    {
        ensure!(
            p.assets
                .get(asset)
                .is_some_and(|entry| entry.digest == *digest && entry.distribute),
            "missing, changed or unlicensed asset {asset} for {key}"
        );
    }
    Ok(())
}

fn check_recipe(p: &Project, key: &str, origin: &Value) -> Result<()> {
    let doc = p.documents.get(key).context("missing source document")?;
    ensure!(
        doc["value"].is_object()
            && doc["digest"] == origin["digest"]
            && sha(&serde_json::to_vec(&doc["value"])?) == doc["digest"],
        "source document {key} changed, recompile"
    );
    check_doc_sources(p, key, doc)
}

fn add_dependency(assets: &mut Map<String, Value>, key: &str, digest: &Value) -> Result<()> {
    ensure!(
        digest.is_string() && assets.get(key).is_none_or(|prev| prev == digest),
        "conflicting source versions for asset {key}, refresh the parent document"
    );
    assets.insert(key.to_owned(), digest.clone());
    Ok(())
}

pub fn validate_documents(p: &Project) -> Result<()> {
    ensure!(
        p.documents.len() <= 256,
        "at most 256 editable plugin assets"
    );
    let mut size = 0usize;
    for (key, doc) in &p.documents {
        id(key)?;
        bundle::name(doc.text("plugin")?)?;
        bundle::checksum(doc.text("release")?)?;
        let value = serde_json::to_vec(&doc["value"])?;
        size += serde_json::to_vec(doc)?.len();
        ensure!(
            doc["schema"] == 1
                && doc["value"].is_object()
                && value.len() <= 512 * 1024
                && sha(&value) == doc["digest"],
            "document {key} has an invalid version, size or digest"
        );
    }
    ensure!(size <= 4 * 1024 * 1024, "document collection exceeds 4 MiB");
    if let Some(host) = p.game.play.as_ref() {
        for (name, input) in &host.plugin_inputs {
            let Some(key) = &input.source else { continue };
            let doc = p.documents.get(key).context("bound source not present")?;
            ensure!(
                doc["plugin"] == *name
                    && doc["compiled"] == input.digest
                    && p.game
                        .package_lock
                        .get(name)
                        .is_some_and(|pin| pin.sha256 == doc["release"]),
                "active document {key} changed, clear or recompile the input before changing the package"
            );
            check_doc_sources(p, key, doc)?;
        }
    }
    Ok(())
}
/// Both explicit artifact binding and a reviewed, in-memory recook must
/// enforce the same graph slots, size limits, digests and provenance.
pub(super) fn compile_input<'a>(
    guest: &world::plugins::Plugin,
    key: &str,
    doc: &mut Value,
    bytes: &[u8],
    requested: impl Iterator<Item = &'a String>,
    mut product: impl FnMut(&str, &str) -> Result<Option<Vec<u8>>>,
) -> Result<Input> {
    use world::extension_gpu::Resource;
    use world::plugins::simulation::config::{MAX_BUFFER, MAX_BUFFERS_TOTAL};
    let graph = guest.manifest.gpu.as_ref();
    for target in requested {
        ensure!(
            matches!(
                graph.and_then(|g| g.resources.get(target)),
                Some(Resource::Buffer {
                    product: Some(_),
                    ..
                })
            ),
            "unknown GPU product binding {target}"
        );
    }
    let mut buffers = Map::new();
    let mut records = Map::new();
    let mut total = 0;
    if let Some(graph) = graph {
        for (target, item) in &graph.resources {
            let Resource::Buffer {
                product: Some(label),
                ..
            } = item
            else {
                continue;
            };
            let Some(data) = product(target, label)? else {
                continue;
            };
            total += data.len();
            ensure!(
                data.len() <= MAX_BUFFER && total <= MAX_BUFFERS_TOTAL,
                "GPU bindings exceed project limits"
            );
            records.insert(
                target.clone(),
                json!({"product":label,"bytes":data.len(),"sha256":sha(&data)}),
            );
            buffers.insert(target.clone(), data);
        }
    }
    let cooked = Input::new(guest, bytes, Some(key.into()))
        .map_err(anyhow::Error::msg)?
        .with_buffers(guest, buffers)
        .map_err(anyhow::Error::msg)?;
    if !records.is_empty() {
        doc["buffers"] = json!(records)
    }
    doc["compiled"] = json!(cooked.digest);
    Ok(cooked)
}

pub fn bind(db: &Db, p: &mut Project, a: &Value) -> Result<Value> {
    let name = bundle::name(a.text("id")?)?;
    if a.flag("clear") {
        ensure!(
            ![
                "invocation",
                "document",
                "config",
                "source",
                "expected",
                "buffers"
            ]
            .iter()
            .any(|k| a.get(k).is_some()),
            "clear takes no input"
        );
        let previous = p
            .game
            .play
            .get_or_insert_with(Default::default)
            .plugin_inputs
            .remove(name)
            .context("no active input")?;
        return Ok(json!({"id":name,"cleared":previous.digest,"source":previous.source}));
    }
    let (run, inv) = invocation(db, p, a)?;
    let key = id(a.text("document")?)?;
    let prev = p.documents.get(key);
    ensure!(
        prev.is_none_or(|v| v["plugin"] == name)
            && prev.and_then(|v| v.opt("digest")) == a.opt("expected"),
        "supply the previous document digest to replace an existing source"
    );
    let src = file(db, a.text("source")?, &run, "source", JSON, &inv)?;
    let val: Value = serde_json::from_slice(&src)?;
    let mut assets = Map::new();
    for input in run["files"].as_array().context("missing input list")? {
        let origin = &input["origin"];
        if let Some(asset) = origin.opt("asset") {
            add_dependency(&mut assets, asset, &origin["digest"])?;
        }
        if let Some(parent) = origin.opt("document") {
            let doc = &p.documents[parent];
            for (k, v) in doc["assets"].as_object().context("invalid parent")? {
                add_dependency(&mut assets, k, v)?;
            }
        }
        ensure!(
            origin.get("artifact").is_none(),
            "materialize private input artifacts as licensed assets before binding"
        );
    }
    let digest = sha(&serde_json::to_vec(&val)?);
    let mut doc = json!({"schema":1,"plugin":name,"release":run["release"],"method":run["method"],
        "digest":digest,"value":val,"assets":assets});
    let host = p.game.play.get_or_insert_with(Default::default);
    let guest = host.plugins.get(name).context("plugin not installed")?;
    if let Some(product) = a.opt("config") {
        let bytes = file(db, product, &run, "config", DATA, &inv)?;
        let empty = serde_json::Map::new();
        let fields = match a.get("buffers") {
            None => &empty,
            Some(v) => v
                .as_object()
                .context("buffers needs resource IDs mapped to artifact IDs")?,
        };
        let cooked = compile_input(
            guest,
            key,
            &mut doc,
            &bytes,
            fields.keys(),
            |target, label| {
                let Some(artifact) = fields.get(target) else {
                    ensure!(
                        run["outputs"].get(label).is_none(),
                        "supply buffers.{target} for the emitted product {label}"
                    );
                    return Ok(None);
                };
                let product = file(
                    db,
                    artifact
                        .as_str()
                        .context("expected a product artifact ID")?,
                    &run,
                    label,
                    DATA,
                    &inv,
                )?;
                Ok(Some(product))
            },
        )?;
        host.plugin_inputs.insert(name.into(), cooked);
    } else {
        ensure!(
            a.get("buffers").is_none(),
            "GPU products require a config binding"
        );
        ensure!(
            !host
                .plugin_inputs
                .get(name)
                .is_some_and(|input| input.source.as_deref() == Some(key)),
            "bind compiled config when replacing the active document"
        )
    }
    let result = json!({"id":name,"document":key,"digest":digest,"active":doc["compiled"].is_string(),"compiled":doc["compiled"],"method":run["method"]});
    p.documents.insert(key.into(), doc);
    validate_documents(p)?;
    Ok(result)
}

pub fn documents(p: &Project, revision: &str, a: &Value) -> Result<Value> {
    let mut rows = Vec::new();
    for (key, doc) in &p.documents {
        if a.opt("id").is_some_and(|n| n != doc["plugin"])
            || a.opt("document").is_some_and(|n| n != key)
        {
            continue;
        }
        let name = doc.text("plugin")?;
        let ready = p
            .game
            .package_lock
            .get(name)
            .is_some_and(|pin| pin.sha256 == doc["release"]);
        let active = ready
            && p.game
                .play
                .as_ref()
                .and_then(|h| h.plugin_inputs.get(name))
                .is_some_and(|i| i.source.as_ref() == Some(key));
        let mut item = doc.clone();
        if a.opt("document").is_none() {
            item.as_object_mut().unwrap().remove("value");
        }
        item["document"] = json!(key);
        item["active"] = json!(active);
        item["installed"] = json!(ready);
        rows.push(item);
    }
    ensure!(
        a.opt("document").is_none() || !rows.is_empty(),
        "no such plugin document"
    );
    Ok(json!({"revision":revision,"total":rows.len(),"rows":rows}))
}

// Explicitly promote an audited result. Every bake gets a new asset ID.
// The source and the immutable private proof remain untouched.
pub fn materialize(db: &Db, p: &mut Project, a: &Value) -> Result<Value> {
    let (run, inv) = invocation(db, p, a)?;
    let name = id(a.text("asset")?)?;
    ensure!(
        !p.assets.contains_key(name),
        "choose a new asset ID for each bake"
    );
    let output = id(a.text("product")?)?;
    let mime = run["outputs"][output].text("mime")?;
    let blob = file(db, a.text("artifact")?, &run, output, mime, &inv)?;
    let format = match mime {
        WAV => "wav",
        PNG => "png",
        _ => bail!("only WAV and PNG can be baked"),
    };
    let hash = world::digest(&blob);
    let origins = &run["files"];
    if a.flag("distribute") {
        for src in origins.as_array().context("invalid source list")? {
            let o = &src["origin"];
            if let Some(art) = o.opt("artifact") {
                let d = evidence::descriptor(db, art)?;
                ensure!(
                    d["kind"] == WAV && d["metadata"]["floatDigest"].is_string(),
                    "private or derived recording needs an explicit source import"
                );
            } else if let Some(key) = o.opt("document") {
                // A recipe inherits every direct and nested source grant.
                check_recipe(p, key, o)?;
            } else {
                ensure!(
                    o["distribute"] == true,
                    "source asset excludes distribution"
                )
            }
        }
    }
    let mut settings = json!({"derived":{"plugin":run["plugin"],"release":run["release"],"method":run["method"],
        "request":run["packet"],"inputs":origins,"output":output,"sha256":sha(&blob)}});
    if mime == WAV {
        settings["pcm"] = crate::audio::budget::pcm(&blob)?;
        settings["cue"] = json!(id(a.opt("cue").unwrap_or(name))?);
    }
    let asset = world::Asset {
        digest: hash.clone(),
        format: format.into(),
        source: crate::assets::source_name(&hash, format),
        author: a.text("author")?.to_owned(),
        license: a.text("license")?.to_owned(),
        distribute: a.flag("distribute"),
        bytes: blob.len(),
        settings,
    };
    crate::assets::persist(&db.root, &hash, &blob)?;
    p.assets.insert(name.to_owned(), asset.clone());
    Ok(json!({"asset":asset,"id":name,"invocation":inv}))
}
#[test]
fn recipe_products_check_parent_assets() -> Result<()> {
    let mut p = world::fixtures::example();
    let source: world::Asset = serde_json::from_value(json!({
        "digest":"aa", "format":"wav", "source":"clip.wav", "license":"project",
        "distribute":true
    }))?;
    p.assets.insert("clip".into(), source);
    let value = json!({"recipe":"circle"});
    let digest = sha(&serde_json::to_vec(&value)?);
    let origin = json!({"document":"loop","digest":digest});
    let mut assets = Map::new();
    add_dependency(&mut assets, "clip", &json!("aa"))?;
    add_dependency(&mut assets, "clip", &json!("aa"))?;
    assert!(add_dependency(&mut assets, "clip", &json!("bb")).is_err());
    p.documents.insert(
        "loop".into(),
        json!({
            "value":value,"digest":digest,"assets":assets
        }),
    );
    check_recipe(&p, "loop", &origin)?;
    assert!(check_recipe(&p, "loop", &json!({"digest":"old"})).is_err());
    p.documents.get_mut("loop").unwrap()["value"] = json!({"recipe":"other"});
    assert!(check_recipe(&p, "loop", &origin).is_err());
    p.documents.get_mut("loop").unwrap()["value"] = value;
    p.assets.get_mut("clip").unwrap().distribute = false;
    assert!(check_recipe(&p, "loop", &origin).is_err());
    p.assets.get_mut("clip").unwrap().distribute = true;
    p.assets.get_mut("clip").unwrap().digest = "bb".into();
    assert!(check_recipe(&p, "loop", &origin).is_err());
    p.assets.remove("clip");
    assert!(check_recipe(&p, "loop", &origin).is_err());
    Ok(())
}
