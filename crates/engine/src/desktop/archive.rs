//! One zip of an exported desktop game, for players to download.
//!
//! The same folder gives the same bytes on every computer: names sort by their
//! bytes, all times are the first a zip can hold, and permissions come from
//! what a file is and not from the disk. An author can sign the program before
//! this, so the zip is a step of its own. docs/native-player.md describes it.
use super::{NOT_CLEARED, SHADER_COMPILER, Target, identify, may_distribute, windows};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufReader, BufWriter, Read, Seek, Write},
    path::{Path, PathBuf},
};
use world::Release;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter, write::SimpleFileOptions};

/// From this size on a file gets the fields for sizes over 4 GB. A file that
/// does not get smaller takes a little more room than its size.
const LARGE: u64 = 0xf000_0000;
/// The deflate stream can depend on how its input is cut, so that is fixed.
const BLOCK: usize = 1 << 20;
/// Files that a system leaves in folders it shows.
fn litter(name: &str) -> bool {
    let name = name.rsplit('/').next().unwrap_or(name);
    matches!(name, ".DS_Store" | "Thumbs.db" | "desktop.ini") || name.starts_with("._")
}
/// Formats that deflate cannot make smaller.
fn packed(name: &str) -> bool {
    let kind = name.rsplit('.').next().unwrap_or_default();
    matches!(kind, "br" | "png" | "jpg" | "jpeg" | "ogg" | "opus" | "mp3" | "m4a")
}
struct Item {
    path: PathBuf,
    /// What the game's manifest says of a content file.
    listed: Option<(u64, String)>,
    program: bool,
}
struct Game {
    id: String,
    target: Target,
    version: Option<String>,
    signed: Option<bool>,
    files: BTreeMap<String, Item>,
    skipped: Vec<String>,
}
/// Every file below a folder, by its path in the zip.
fn files(folder: &Path) -> Result<BTreeMap<String, PathBuf>> {
    let mut out = BTreeMap::new();
    let mut left = vec![(folder.to_path_buf(), String::new())];
    while let Some((folder, inside)) = left.pop() {
        for entry in fs::read_dir(&folder).with_context(|| format!("cannot read {}", folder.display()))? {
            let entry = entry?;
            let name = entry.file_name();
            let name = name.to_str().with_context(|| format!("the name of {} is not Unicode", entry.path().display()))?;
            let name = format!("{inside}{name}");
            // Some programs take it for a separator when they unpack.
            ensure!(!name.contains('\\'), "a zip cannot hold {name:?}, whose name has a backslash");
            let kind = entry.file_type()?;
            if kind.is_dir() {
                left.push((entry.path(), format!("{name}/")));
            } else {
                ensure!(kind.is_file(), "{name} is a link. Put the file itself there");
                out.insert(name, entry.path());
            }
        }
    }
    Ok(out)
}
impl Game {
    fn open(folder: &Path) -> Result<Self> {
        let mut found = files(folder)?;
        let skipped: Vec<_> = found.keys().filter(|n| litter(n)).cloned().collect();
        found.retain(|n, _| !litter(n));
        // Beside the player, or inside an application bundle.
        const MANIFEST: &str = "content/manifest.json";
        let at = found.keys().find(|n| *n == MANIFEST || n.split_once(".app/Contents/Resources/").is_some_and(|(app, rest)| !app.contains('/') && rest == MANIFEST));
        let at = at.with_context(|| format!("{} holds no exported desktop game. Make one with pe export --target native", folder.display()))?;
        let content = at.trim_end_matches("manifest.json").to_string();
        let manifest: Value = serde_json::from_slice(&fs::read(&found[at])?).with_context(|| format!("{at} is damaged"))?;
        ensure!(manifest["kind"] == "local-native", "{} is not an exported desktop game", folder.display());
        let id = crate::error::id(manifest["project"].as_str().context("the game's manifest names no project")?)?.to_string();

        let mut listed = BTreeMap::new();
        for (name, item) in manifest["files"].as_object().context("the game's manifest lists no files")? {
            let (name, item) = if item["brotli"]["only"] == 1 { (format!("{content}{name}.br"), &item["brotli"]) } else { (format!("{content}{name}"), item) };
            ensure!(found.contains_key(&name), "{name} is missing. Export the game again");
            let (bytes, sha) = (item["bytes"].as_u64(), item["sha256"].as_str());
            listed.insert(name, bytes.zip(sha.map(str::to_string)).context("the game's manifest has a file without its size or digest")?);
        }
        if let Some(other) = found.keys().find(|n| n.starts_with(&content) && *n != at && !listed.contains_key(*n)) {
            bail!("{other} is not part of the game. Move it out of the folder");
        }

        let macos = content.strip_suffix("Resources/content/").map(|c| format!("{c}MacOS/{id}"));
        let names = [Some(windows_name(&id)), Some(id.clone()), macos];
        let program = names.into_iter().flatten().find(|n| found.contains_key(n)).with_context(|| format!("the program of {id} is missing. Export the game again"))?;
        let bytes = fs::read(&found[&program])?;
        let target = identify(&bytes).filter(|(_, library)| !library).with_context(|| format!("{program} is not a program"))?.0;
        if target.os == super::Os::Windows {
            windows::check_names(found.keys().map(String::as_str))?;
        }
        // The player reads the version from there too.
        #[derive(serde::Deserialize)]
        struct Header {
            game: Value,
        }
        let world = found.get(&format!("{content}world.json")).map(|p| -> Result<Header> { Ok(serde_json::from_reader(BufReader::new(File::open(p)?))?) });
        let release: Option<Release> = world.transpose().context("world.json is damaged")?.map(|w| serde_json::from_value(w.game["release"].clone())).transpose()?.flatten();
        let release = release.unwrap_or_default();
        // It becomes part of a file name.
        release.validate().map_err(|e| anyhow::anyhow!("game.release: {e}"))?;
        Ok(Self {
            signed: (target.os == super::Os::Windows).then(|| windows::signed(&bytes)),
            files: found.into_iter().map(|(name, path)| (name.clone(), Item { path, listed: listed.remove(&name), program: name == program })).collect(),
            version: release.version,
            id,
            target,
            skipped,
        })
    }
}
fn windows_name(id: &str) -> String {
    Target { os: super::Os::Windows, arm: false }.executable(id)
}
/// Zip an exported game. Without `to` the zip lies beside the folder and has
/// the game's name, version and platform. A zip that is there already stays
/// until the new one is complete and checked.
pub fn write(folder: &Path, to: Option<&Path>) -> Result<Value> {
    let folder = crate::project::canonical(folder).with_context(|| format!("cannot find {}", folder.display()))?;
    ensure!(folder.is_dir(), "{} is not a folder", folder.display());
    let game = Game::open(&folder)?;
    let to = match to {
        Some(to) => std::path::absolute(to)?,
        None => {
            let version = game.version.as_ref().map(|v| format!("-{v}")).unwrap_or_default();
            folder.parent().context("choose a folder below the root of the drive")?.join(format!("{}{version}-{}.zip", game.id, game.target))
        }
    };
    let name = to.file_name().and_then(|n| n.to_str()).filter(|n| n.to_ascii_lowercase().ends_with(".zip")).with_context(|| format!("{} does not end in .zip", to.display()))?;
    let place = to.parent().context("choose a file in a folder")?;
    fs::create_dir_all(place).with_context(|| format!("cannot make the folder {}", place.display()))?;
    let place = crate::project::canonical(place)?;
    ensure!(!place.starts_with(&folder), "the zip cannot lie in the folder that goes into it");
    let to = place.join(name);
    ensure!(!to.is_dir(), "{} is a folder", to.display());

    let part = Part(place.join(format!(".{name}.{}.part", std::process::id())));
    let made = File::create(&part.0).with_context(|| format!("cannot write in {}", place.display()))?;
    let (made, sums) = pack(BufWriter::new(made), &game, LARGE)?;
    made.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    check(File::open(&part.0)?, &game, &sums).context("the new zip does not read back")?;
    let (bytes, sha256) = digest(File::open(&part.0)?)?;
    fs::rename(&part.0, &to).with_context(|| format!("cannot replace {}. Close the programs that use it", to.display()))?;
    let mut out = json!({"path":to,"bytes":bytes,"sha256":sha256,"files":sums.len(),"target":game.target.to_string(),"project":game.id});
    if let Some(version) = game.version {
        out["version"] = json!(version);
    }
    if let Some(signed) = game.signed {
        out["signed"] = json!(signed);
    }
    // The export says so too, but this is the file that players get.
    let compiler = |name: &str| SHADER_COMPILER.iter().any(|c| name.eq_ignore_ascii_case(c));
    if game.files.keys().zip(&sums).any(|(name, (_, sha))| compiler(name) && !may_distribute(sha)) {
        out["warnings"] = json!([NOT_CLEARED]);
    }
    if !game.skipped.is_empty() {
        out["skipped"] = json!(game.skipped);
    }
    Ok(out)
}
/// The unfinished zip. It goes when anything fails.
struct Part(PathBuf);
impl Drop for Part {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}
/// Read in whole blocks until the end.
fn blocks(mut from: impl Read, mut each: impl FnMut(&[u8]) -> Result<()>) -> Result<(u64, String)> {
    let (mut block, mut sha, mut bytes) = (vec![0; BLOCK], Sha256::new(), 0);
    loop {
        let mut n = 0;
        while n < block.len() {
            match from.read(&mut block[n..]) {
                Ok(0) => break,
                Ok(more) => n += more,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        sha.update(&block[..n]);
        bytes += n as u64;
        each(&block[..n])?;
        if n < block.len() {
            return Ok((bytes, crate::pack::hex(&sha.finalize())));
        }
    }
}
fn digest(from: impl Read) -> Result<(u64, String)> {
    blocks(from, |_| Ok(()))
}
fn pack<W: Write + Seek>(out: W, game: &Game, large: u64) -> Result<(W, Vec<(u64, String)>)> {
    let mut zip = ZipWriter::new(out);
    let mut sums = vec![];
    for (name, item) in &game.files {
        let file = File::open(&item.path).with_context(|| format!("cannot read {name}"))?;
        let options = SimpleFileOptions::default()
            .last_modified_time(DateTime::default())
            .compression_method(if packed(name) { CompressionMethod::Stored } else { CompressionMethod::Deflated })
            .compression_level((!packed(name)).then_some(6))
            .unix_permissions(if item.program { 0o755 } else { 0o644 })
            .large_file(file.metadata()?.len() >= large);
        // All in one folder, so that unpacking does not scatter them.
        zip.start_file(format!("{}/{name}", game.id), options)?;
        let sum = blocks(file, |block| Ok(zip.write_all(block)?)).with_context(|| format!("cannot pack {name}"))?;
        ensure!(item.listed.as_ref().is_none_or(|listed| *listed == sum), "{name} differs from the exported game. Export it again");
        sums.push(sum);
    }
    Ok((zip.finish()?, sums))
}
/// Read a zip back and compare every name, permission and byte.
fn check(from: impl Read + Seek, game: &Game, sums: &[(u64, String)]) -> Result<()> {
    let mut zip = ZipArchive::new(BufReader::new(from))?;
    ensure!(zip.len() == game.files.len() && zip.len() == sums.len(), "it holds {} files instead of {}", zip.len(), game.files.len());
    for (i, ((name, item), sum)) in game.files.iter().zip(sums).enumerate() {
        let file = zip.by_index(i)?;
        ensure!(file.name() == format!("{}/{name}", game.id), "{:?} stands where {name:?} belongs", file.name());
        ensure!(file.unix_mode().is_some_and(|m| m & 0o111 == if item.program { 0o111 } else { 0 }), "{name} has other permissions");
        ensure!(digest(file).with_context(|| format!("cannot unpack {name}"))? == *sum, "{name} has other bytes");
    }
    Ok(())
}
#[cfg(test)]
#[path = "archive_tests.rs"]
mod tests;
