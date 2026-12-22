//! An explicit package update can recompile a bound document in the same
//! project transaction. The JSON document is implicit. The caller can also
//! pin a subset of its existing licensed assets. The guest cannot select a
//! source, change provenance or request a project path.
use super::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(crate) struct Request {
    sha256: String,
    method: String,
    document: String,
    expected: String,
    #[serde(default = "default_input")]
    input: String,
    #[serde(default = "empty_args")]
    args: Value,
    expected_compiled: Option<String>,
    files: Option<Vec<AssetFile>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct AssetFile {
    id: String,
    asset: String,
    sha256: String,
}

fn default_input() -> String {
    "source".into()
}
fn empty_args() -> Value {
    json!({})
}
pub(crate) type Requests = Map<String, Request>;

/// An ordinary authoring call can explicitly supply files from more places.
/// A release transition has narrower authority. The reviewed document
/// already names every eligible asset and its immutable project digest.
fn review_files(p: &Project, doc: &Value, r: &Request, total: &mut usize) -> Result<()> {
    let Some(files) = &r.files else {
        return Ok(());
    };
    ensure!(
        (1..=7).contains(&files.len()),
        "recook files needs 1 to 7 pinned assets"
    );
    let mut labels = Set::from([r.input.as_str()]);
    for f in files {
        ensure!(labels.insert(id(&f.id)?), "duplicate recook input {}", f.id);
        bundle::checksum(&f.sha256)?;
        let key = id(&f.asset)?;
        let source = p
            .assets
            .get(key)
            .with_context(|| format!("missing recook asset {key}"))?;
        ensure!(
            doc["assets"].get(key).and_then(Value::as_str) == Some(source.digest.as_str()),
            "recook asset {key} does not match a current document dependency"
        );
        ensure!(source.distribute, "unlicensed recook asset {key}");
        *total = total
            .checked_add(source.bytes)
            .context("recook asset size overflow")?;
        ensure!(
            *total <= vm::MAX_PACKET,
            "recook assets exceed 32 MiB across the transaction"
        );
    }
    Ok(())
}

/// This only examines project metadata and the resolver's choice. In
/// particular a review preview never executes an unapproved package.
pub(crate) fn prepare(
    p: &Project,
    plan: &resolve::Plan,
    a: &Value,
    result: &mut Value,
) -> Result<Requests> {
    let requests: Requests = if let Some(raw) = a.get("recook") {
        let map: Requests = serde_json::from_value(raw.clone()).context("invalid recook map")?;
        ensure!(
            !map.is_empty(),
            "recook needs a nonempty map keyed by package ID"
        );
        map
    } else {
        Map::new()
    };
    let mut active = Map::new();
    if let Some(play) = p.game.play.as_ref() {
        for (name, input) in &play.plugin_inputs {
            let Some(next) = plan.picks.get(name) else {
                continue;
            };
            let Some(previous) = p.game.package_lock.get(name) else {
                continue;
            };
            if next.release.sha256 == previous.sha256 {
                continue;
            }
            let Some(key) = &input.source else { continue };
            let doc = p.documents.get(key).context("missing active document")?;
            let mut entry = json!({
                    "document":key, "expected":doc["digest"], "compiled":input.digest,
                    "previous":previous.sha256, "sha256":next.release.sha256,
                    "required":play.extension_requirements.get(name).is_some_and(|r|r.input),
                    "requested":requests.contains_key(name)
            });
            if doc["assets"].as_object().is_some_and(|v| !v.is_empty()) {
                entry["assets"] = doc["assets"].clone();
            }
            active.insert(name.clone(), entry);
        }
    }
    let mut total = 0;
    for (name, r) in &requests {
        let info = active.get_mut(name).with_context(|| {
            format!("{name} needs a changed package and an active source document for recook")
        })?;
        ensure!(
            info["sha256"] == r.sha256,
            "{name} recook target release changed"
        );
        ensure!(
            info["document"] == r.document && info["expected"] == r.expected,
            "{name} recook document or digest changed"
        );
        id(&r.method)?;
        id(&r.input)?;
        ensure!(r.args.is_object(), "{name} recook args must be an object");
        review_files(p, &p.documents[&r.document], r, &mut total)
            .with_context(|| format!("{name} recook files"))?;
        if let Some(files) = &r.files {
            info["files"] = json!(files);
        }
        if let Some(expected) = &r.expected_compiled {
            bundle::checksum(expected)?;
        }
    }
    if !active.is_empty() {
        result["activeInputs"] = json!(active);
    }
    Ok(requests)
}

pub(crate) fn apply_all(
    db: &Db,
    vault: &Vault,
    p: &mut Project,
    requests: Requests,
) -> Result<Value> {
    let mut receipts = Map::new();
    let mut fuel = vm::MAX_FUEL;
    for (name, r) in requests {
        let receipt = apply_one(db, vault, p, &name, r, &mut fuel)
            .map_err(|e| anyhow::anyhow!("cannot recook {name} while changing package. {e:#}"))?;
        receipts.insert(name, receipt);
    }
    validate_documents(p)?;
    Ok(json!(receipts))
}

fn apply_one(
    db: &Db,
    vault: &Vault,
    p: &mut Project,
    name: &str,
    r: Request,
    fuel: &mut u64,
) -> Result<Value> {
    let pin = p
        .game
        .package_lock
        .get(name)
        .context("missing recook target")?;
    ensure!(pin.sha256 == r.sha256, "recook target changed");
    let bundle = vault.load(&pin.sha256)?;
    ensure!(
        bundle.release.id == name && bundle.release.sha256 == pin.sha256,
        "recook package identity mismatch"
    );
    let mut doc = p
        .documents
        .get(&r.document)
        .context("missing recook source")?
        .clone();
    let mut files = vec![json!({"id":r.input,"document":r.document,"sha256":r.expected})];
    if let Some(assets) = &r.files {
        // Reuse ordinary byte loading, content SHA-256, MIME, size and
        // aggregate packet checks. The plugin receives file labels and bytes,
        // never project paths, author details or license metadata.
        files.extend(assets.iter().map(|f| json!(f)));
    }
    let a = json!({"args":r.args,"files":files});
    ensure!(*fuel > 0, "recook transaction exhausted its authoring fuel");
    let Invocation {
        tool,
        code,
        input,
        result,
    } = execute(db, p, &bundle, &r.method, &a, *fuel)?;
    *fuel -= result.fuel_used;
    let (_, outputs) = wire::decode(&result.packet, tool)?;
    let product = |key: &str, mime: &str| -> Result<&[u8]> {
        let (ty, bytes) = outputs
            .get(key)
            .with_context(|| format!("missing recook product {key}"))?;
        ensure!(*ty == mime, "recook product {key} requires {mime}");
        Ok(*bytes)
    };
    let source: Value = serde_json::from_slice(product("source", JSON)?)?;
    ensure!(
        sha(&serde_json::to_vec(&source)?) == r.expected,
        "recook must preserve the source document, use a private branch for source migrations"
    );
    let config = product("config", DATA)?;
    let host = p.game.play.get_or_insert_with(Default::default);
    let guest = host.plugins.get(name).context("missing recook runtime")?;
    doc["release"] = json!(r.sha256);
    doc["method"] = json!(r.method);
    doc.as_object_mut()
        .context("malformed recook document")?
        .remove("buffers");
    let cooked = apply::compile_input(
        guest,
        &r.document,
        &mut doc,
        config,
        std::iter::empty(),
        |_, label| {
            if !outputs.contains_key(label) {
                return Ok(None);
            }
            let data = product(label, DATA)?;
            ensure!(
                data.len() <= world::plugins::simulation::config::MAX_BUFFER,
                "recook GPU product {label} too large"
            );
            Ok(Some(data.to_vec()))
        },
    )?;
    ensure!(
        r.expected_compiled
            .as_ref()
            .is_none_or(|expected| expected == &cooked.digest),
        "recook compiled digest differs from preview"
    );
    let mut receipt = json!({"document":r.document,"digest":r.expected,"sha256":r.sha256,"method":r.method,
        "code":code,"packet":sha(&input.packet),"compiled":cooked.digest,
        "config":{"bytes":config.len(),"sha256":sha(config)},"buffers":doc.get("buffers"),
        "cost":{"fuel":result.fuel_used,"memoryBytes":result.memory_bytes,"inputBytes":input.packet.len(),"outputBytes":result.packet.len()}});
    if r.files.is_some() {
        let files = input
            .sources
            .iter()
            .skip(1)
            .map(|row| {
                let mut manifest = row["file"].clone();
                manifest["asset"] = row["origin"]["asset"].clone();
                manifest["digest"] = row["origin"]["digest"].clone();
                manifest
            })
            .collect();
        receipt["files"] = Value::Array(files);
    }
    host.plugin_inputs.insert(name.into(), cooked);
    p.documents.insert(r.document, doc);
    Ok(receipt)
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recook_asset_selection_is_bounded_and_limited_to_document_dependencies() -> Result<()> {
        let mut p = world::fixtures::example();
        let digest = "a".repeat(64);
        let doc = json!({"assets":{"sprite":digest}});
        let asset = world::Asset {
            source: "original.png".into(),
            digest: digest.clone(),
            bytes: 128,
            format: "png".into(),
            distribute: true,
            author: "Author".into(),
            license: "Original".into(),
            settings: json!({}),
        };
        p.assets.insert("other".into(), asset.clone());
        p.assets.insert("sprite".into(), asset);
        let spec = |files: Value| {
            serde_json::from_value::<Request>(json!({
                "sha256":"d".repeat(64),"expected":"b".repeat(64),
                "method":"build","document":"fx","files":files
            }))
        };
        let file = json!({"id":"mask","asset":"sprite","sha256":"c".repeat(64)});
        let good = spec(json!([file]))?;
        let mut total = vm::MAX_PACKET - 128;
        review_files(&p, &doc, &good, &mut total)?;
        assert_eq!(total, vm::MAX_PACKET);
        assert!(review_files(&p, &doc, &good, &mut total).is_err());
        for files in [
            json!([]),
            json!([file, file]),
            json!([{"id":"source","asset":"sprite","sha256":digest}]),
            json!([{"id":"mask","asset":"other","sha256":digest}]),
            json!([{"id":"mask","asset":"missing","sha256":digest}]),
            json!([{"id":"mask","asset":"sprite","sha256":"BAD"}]),
            json!(
                (0..8)
                    .map(|n| json!({"id":format!("label{n}"),"asset":"sprite","sha256":digest}))
                    .collect::<Vec<_>>()
            ),
        ] {
            assert!(review_files(&p, &doc, &spec(files)?, &mut 0).is_err());
        }
        assert!(spec(json!([{"id":"mask","asset":"sprite"}])).is_err());
        assert!(
            spec(json!([{"id":"mask","asset":"sprite","path":"private","sha256":digest}])).is_err()
        );
        assert!(review_files(&p, &json!({"assets":{"sprite":"old"}}), &good, &mut 0).is_err());
        p.assets.get_mut("sprite").unwrap().distribute = false;
        assert!(review_files(&p, &doc, &good, &mut 0).is_err());
        Ok(())
    }
}
