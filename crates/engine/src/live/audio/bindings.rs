//! Preview one linked graph. Unchanged readers continue to use the running
//! build's manifest. Only explicitly pinned inputs travel with the graph.
use super::*;
use std::collections::BTreeMap;
use world::{Project, audio::Bank};

const MAX_PACKET: usize = 128 * 1024 * 1024;

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Replacement {
    asset: String,
    sha256: String,
}

pub(super) fn encode(
    db: &Db,
    live: &str,
    project: &Project,
    bank: &Value,
    requested: Option<&Value>,
    info: &mut Value,
) -> Result<Vec<u8>> {
    let mut candidate = Bank::compile(bank).map_err(anyhow::Error::msg)?;
    let files = candidate.sample_ids();
    let mut overrides = BTreeMap::<String, Replacement>::new();
    if let Some(value) = requested {
        ensure!(
            value
                .as_object()
                .is_some_and(|o| (1..=512).contains(&o.len())),
            "sampleBindings must map 1–512 logical file IDs to {{asset, sha256}}"
        );
        overrides = serde_json::from_value(value.clone()).context("invalid sampleBindings")?;
        for key in overrides.keys() {
            ensure!(files.contains(key), "graph does not read sample {key}");
        }
    }
    if files.is_empty() {
        return Ok(serde_json::to_vec(bank)?);
    }
    let sealed = store::read(&db.sql, live)?;
    let mut rows = Vec::new();
    let mut payload = Vec::new();
    for file in files {
        if let Some(binding) = overrides.get(&file) {
            let key = id(&binding.asset)?;
            let replacement = project
                .assets
                .get(key)
                .with_context(|| format!("missing WAV asset {key} for sample {file}"))?;
            ensure!(replacement.format == "wav", "sample {file} needs a WAV");
            ensure!(
                replacement.bytes <= MAX_PACKET - payload.len(),
                "audition exceeds 128 MiB"
            );
            let bytes = crate::assets::bytes(&db.root, replacement)?;
            ensure!(
                bytes.len() <= MAX_PACKET - payload.len(),
                "audition exceeds 128 MiB"
            );
            ensure!(
                pack::sha(&bytes) == binding.sha256,
                "sample {file} checksum mismatch"
            );
            candidate
                .bind_sample(&file, &bytes)
                .map_err(anyhow::Error::msg)?;
            let row =
                json!({"file":file, "asset":key, "sha256":binding.sha256, "bytes":bytes.len()});
            info["sampleBindings"][&file] = row.clone();
            rows.push(row);
            payload.extend_from_slice(&bytes);
        } else {
            let original = sealed.assets.get(&file).with_context(|| {
                format!("sample {file} is absent from live build, supply sampleBindings")
            })?;
            ensure!(
                project
                    .assets
                    .get(&file)
                    .is_some_and(|v| v.digest == original.digest),
                "sample {file} differs from live build, supply sampleBindings"
            );
            ensure!(original.format == "wav", "sample {file} needs a WAV");
            let bytes = crate::assets::bytes(&db.root, original)?;
            candidate
                .bind_sample(&file, &bytes)
                .map_err(anyhow::Error::msg)?;
        }
    }
    info["samples"] = candidate.inspect()["samples"].clone();
    if rows.is_empty() {
        // Retain the SHA-256 of the original graph-only preview representation.
        return Ok(serde_json::to_vec(bank)?);
    }
    let header = serde_json::to_vec(&json!({"version":1,"bank":bank,"files":rows}))?;
    let size = 4 + header.len() + payload.len();
    ensure!(size <= MAX_PACKET, "audition exceeds 128 MiB");
    let mut bytes = Vec::with_capacity(size);
    bytes.extend_from_slice(&(header.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&header);
    bytes.extend_from_slice(&payload);
    Ok(bytes)
}
