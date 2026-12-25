//! Serve a collection of sealed web players without mounting their project
//! directories. Only checked presentation files and player manifests are public.
use crate::{
    pack,
    project::{json_file, local},
};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::Path,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Collection {
    schema: u32,
    kind: String,
    index_sha256: String,
    games: Vec<Game>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Game {
    id: String,
    build: String,
    manifest_sha256: String,
    cover_sha256: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Encoding {
    Plain,
    Gzip,
    Brotli,
}
pub(crate) type Entries = BTreeMap<String, Encoding>;
fn mount(entries: &mut Entries, root: &Path, prefix: &str) -> Result<Value> {
    let verified = pack::verify(root)?;
    for file in pack::release_files(root)? {
        let filename = file["path"].as_str().context("missing delivery path")?;
        // An explicitly listed fallback copy is ordinary binary data. Never
        // content-encode it again or expose arbitrary archive sidecars.
        if file["brotli"]["direct"] == 1 {
            ensure!(
                entries.insert(format!("{prefix}{filename}.br"), Encoding::Plain).is_none(),
                "duplicate delivery path"
            );
        }
        if file["brotli"]["only"] == 1 {
            continue;
        }
        let encoding = if file.get("brotli").is_some() {
            Encoding::Brotli
        } else if file.get("gzipSha256").is_none() && file["transfer"] == file["bytes"] {
            // A build for the desktop has no compressed copies.
            Encoding::Plain
        } else {
            Encoding::Gzip
        };
        ensure!(
            entries
                .insert(format!("{prefix}{filename}"), encoding)
                .is_none(),
            "duplicate delivery path"
        );
    }
    Ok(verified)
}
fn read_plain(root: &Path, path: &str, sha: &str, max: u64) -> Result<()> {
    let file = local(root, path)?;
    let meta = file.metadata()?;
    ensure!(
        meta.is_file() && meta.len() <= max,
        "invalid collection file {path}"
    );
    ensure!(
        pack::sha(&fs::read(file)?) == sha,
        "digest mismatch: {path}"
    );
    Ok(())
}
pub(crate) fn inspect(root: &Path) -> Result<(Value, Entries)> {
    let mut entries = Entries::new();
    let path = local(root, "collection.json")?;
    if !path.exists() {
        return Ok((mount(&mut entries, root, "")?, entries));
    }
    let index: Collection = json_file(&path)?;
    ensure!(
        index.schema == 1 && index.kind == "webgpu-collection",
        "unrecognized collection"
    );
    ensure!(
        (1..=64).contains(&index.games.len()),
        "a collection holds 1 to 64 games"
    );
    read_plain(root, "index.html", &index.index_sha256, 2 * 1024 * 1024)?;
    entries.insert("index.html".into(), Encoding::Plain);
    let mut ids = BTreeSet::new();
    let mut games = vec![];
    for item in index.games {
        ensure!(
            world::valid_id(&item.id) && ids.insert(item.id.to_ascii_lowercase()),
            "invalid or duplicate collection id"
        );
        let prefix = format!("games/{}/", item.id);
        let dir = local(root, &prefix)?;
        let report = mount(&mut entries, &dir, &prefix)?;
        let manifest: Value = json_file(local(&dir, "manifest.json")?)?;
        ensure!(
            manifest["project"] == item.id,
            "collection ID differs from project {}",
            item.id
        );
        ensure!(
            report["build"] == item.build && report["manifestSha256"] == item.manifest_sha256,
            "collection does not match game {}",
            item.id
        );
        let cover = format!("covers/{}.png", item.id);
        read_plain(root, &cover, &item.cover_sha256, 32 * 1024 * 1024)?;
        entries.insert(cover, Encoding::Plain);
        games.push(json!({"id":item.id,"url":prefix,"player":report}));
    }
    Ok((
        json!({"kind":"webgpu-collection","games":games,"verified":entries.len(),
                "collectionSha256":pack::sha(&fs::read(path)?)}),
        entries,
    ))
}
pub fn verify(root: &Path) -> Result<Value> {
    Ok(inspect(root)?.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collection_seals_cover_and_rejects_mixed_versions() {
        let t = std::env::temp_dir().join(format!(
            "engine-index-{}-{}",
            std::process::id(),
            crate::store::now()
        ));
        fs::create_dir_all(&t).unwrap();
        fs::write(t.join("index.html"), b"hello").unwrap();
        read_plain(&t, "index.html", &pack::sha(b"hello"), 512).unwrap();
        assert!(read_plain(&t, "index.html", &pack::sha(b"world"), 512).is_err());
        assert!(read_plain(&t, "index.html", &pack::sha(b"hello"), 3).is_err());
        let body = json!({"kind":"webgpu-collection","schema":2,"games":[],"indexSha256":pack::sha(b"hello")});
        fs::write(t.join("collection.json"), body.to_string()).unwrap();
        assert!(verify(&t).unwrap_err().to_string().contains("unrecognized"));
        fs::remove_dir_all(t).unwrap()
    }
}
