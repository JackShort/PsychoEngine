//! Package reuse is a hint from one earlier, sealed build of the same project.
//! A miss, missing file or digest failure uses the ordinary encoder. No output
//! file depends on the continued existence or immutability of the source.
use super::{
    Context, Path, PathBuf, Result, Value, WIRE_FORMAT, ensure, fs, json, local, mime, sha,
};
use std::{collections::{BTreeMap, BTreeSet}, io::Read};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ReuseMode {
    /// Standalone/export reuse: full byte copy, re-hash verification and fsync.
    /// Guarantees exported folders are 100% isolated from any prior build.
    #[default]
    Isolated,
    /// Internal immutable `.engine/builds/<id>` staging for fast dev edit loops:
    /// hardlinks unchanged immutable assets (with copy fallback on EXDEV) without
    /// rewriting 30+ MB of unchanged payloads or re-fsyncing every iteration.
    DevImmutable,
}

pub(crate) struct Previous {
    pub root: PathBuf,
    pub manifest: Value,
    pub mode: ReuseMode,
}

#[derive(Default)]
pub(super) struct Reuse {
    pub previous: Option<Previous>,
    /// The new build has no compressed copies, see `ExportOptions::originals`.
    pub originals: bool,
    hits: u64,
    linked_files: u64,
    linked_bytes: u64,
    input_bytes: u64,
    output_bytes: u64,
    misses: u64,
}
impl Reuse {
    pub fn summary(&self) -> Value {
        json!({"source":self.previous.as_ref().map(|v|&v.manifest["build"]),
            "mode":self.previous.as_ref().map(|v|if v.mode==ReuseMode::DevImmutable{"devImmutable"}else{"isolated"}),
            "files":self.hits, "linkedFiles":self.linked_files, "linkedBytes":self.linked_bytes,
            "inputBytes":self.input_bytes,
            "outputBytes":self.output_bytes,"failedCopies":self.misses})
    }
    /// Whether an earlier build could hold this file. Very small files cost
    /// less to recreate than to reopen and hash. In DevImmutable mode we lower
    /// the threshold so unchanged JS/CSS/Wasm/assets are O(1) hardlinked with
    /// zero gzip/brotli re-compression.
    fn could_lend(&self, data: &[u8]) -> bool {
        self.previous.as_ref().is_some_and(|p| {
            data.len() >= if p.mode == ReuseMode::DevImmutable { 4_096 } else { 32_768 }
        })
    }
    /// The earlier build's entry for this file, if it holds the same.
    fn entry(&self, key: &str, data: &[u8], startup: bool) -> Option<&Value> {
        if !self.could_lend(data) {
            return None;
        }
        let m = &self.previous.as_ref()?.manifest;
        let item = &m["files"][key];
        (m["wire"] == WIRE_FORMAT
            && item["startup"] == startup
            && item["brotli"].get("only").is_none()
            && item.get("gzipSha256").is_none() == self.originals
            && item["type"] == mime(key)
            && item["bytes"] == data.len() as u64
            && m["build"].as_str().is_some_and(|id| item["path"] == format!("app-{id}/{key}"))
            && item["sha256"] == sha(data))
        .then_some(item)
    }
    pub fn lends(&self, key: &str, data: &[u8], startup: bool) -> bool {
        self.entry(key, data, startup).is_some()
    }
    fn count(&mut self, input: usize, output: u64, linked: bool) {
        self.input_bytes += input as u64;
        self.output_bytes += output;
        self.hits += 1;
        if linked {
            self.linked_files += 1;
            self.linked_bytes += output;
        }
    }
    pub fn emit(
        &mut self,
        dest: &Path,
        key: &str,
        name: &str,
        data: &[u8],
        startup: bool,
    ) -> Result<Value> {
        if let (Some(p), Some(item)) = (&self.previous, self.entry(key, data, startup)) {
            let res = match p.mode {
                ReuseMode::DevImmutable => link_item(&p.root, dest, name, item),
                ReuseMode::Isolated => copy_item(&p.root, dest, name, item).map(|b| (b, false)),
            };
            let mut info = item.clone();
            match res {
                Ok((bytes, linked)) => {
                    self.count(data.len(), bytes, linked);
                    info["path"] = json!(name);
                    return Ok(info);
                }
                Err(_) => self.misses += 1,
            }
        }
        super::emit_with_options(dest, name, data, startup, super::ExportOptions { originals: self.originals, ..Default::default() })
    }
    /// The entries that the earlier build lends, with the length of each original.
    fn lent(&self, files: &[(&String, &Vec<u8>)], startup: impl Fn(&str) -> bool + Sync) -> Result<BTreeMap<String, (usize, Value)>> {
        let same = super::each(files, |(key, data)| Ok(self.entry(key, data, startup(key)).cloned()))?;
        Ok(files.iter().zip(same).filter_map(|((key, data), item)| Some((key.to_string(), (data.len(), item?)))).collect())
    }
    /// Take what is the same from an immutable build by cloning its whole
    /// folder. A large scene has tens of thousands of files, and macOS takes
    /// longer to link one of them than to clone them all. Returns the entries
    /// of the files that `dest` now has. The rest goes through [`Self::emit`].
    #[cfg(target_os = "macos")]
    pub fn adopt(&mut self, dest: &Path, folder: &str, files: &[(&String, &Vec<u8>)], startup: impl Fn(&str) -> bool + Sync) -> Result<BTreeMap<String, Value>> {
        let Some(p) = self.previous.as_ref().filter(|p| p.mode == ReuseMode::DevImmutable && files.len() >= MANY) else {
            return Ok(BTreeMap::new());
        };
        let mut lent = self.lent(files, startup)?;
        let old = local(&p.root, &format!("app-{}", p.manifest["build"].as_str().context("missing build id")?))?;
        let new = local(dest, folder)?;
        if lent.len() < MANY || new.exists() || !super::super::preview::clone_folder(&old, &new)? {
            return Ok(BTreeMap::new());
        }
        // Keep the lent files alone, and those only if their copies are all here.
        let mut sizes = BTreeMap::new();
        for (key, (_, item)) in &lent {
            for (suffix, bytes) in encodings(item) {
                sizes.insert(format!("{key}{suffix}"), bytes.as_u64().context("missing size")?);
            }
        }
        let mut wrong = sizes.keys().cloned().collect::<BTreeSet<_>>();
        sweep(&new, "", &mut |name, bytes| {
            let right = sizes.get(name) == Some(&bytes);
            if right {
                wrong.remove(name);
            }
            right
        })?;
        for name in wrong {
            let key = [".gz", ".br"].iter().find_map(|s| name.strip_suffix(s)).filter(|k| lent.contains_key(*k)).unwrap_or(&name);
            if let Some((_, item)) = lent.remove(key) {
                self.misses += 1;
                for (suffix, _) in encodings(&item) {
                    let _ = fs::remove_file(new.join(format!("{key}{suffix}")));
                }
            }
        }
        let mut out = BTreeMap::new();
        for (key, (input, mut item)) in lent {
            self.count(input, encodings(&item).iter().filter_map(|e| e.1.as_u64()).sum(), true);
            item["path"] = json!(format!("{folder}/{key}"));
            out.insert(key, item);
        }
        Ok(out)
    }
    /// The same for other systems, which give each file a second name.
    #[cfg(not(target_os = "macos"))]
    pub fn adopt(&mut self, dest: &Path, folder: &str, files: &[(&String, &Vec<u8>)], startup: impl Fn(&str) -> bool + Sync) -> Result<BTreeMap<String, Value>> {
        let Some(p) = self.previous.as_ref().filter(|p| p.mode == ReuseMode::DevImmutable) else {
            return Ok(BTreeMap::new());
        };
        let old = local(&p.root, &format!("app-{}", p.manifest["build"].as_str().context("missing build id")?))?;
        let new = local(dest, folder)?;
        let lent = self.lent(files, startup)?.into_iter().collect::<Vec<_>>();
        for parent in lent.iter().filter_map(|(key, _)| Path::new(key).parent()).collect::<BTreeSet<_>>() {
            fs::create_dir_all(new.join(parent))?;
        }
        let took = super::each_of(&lent, super::NAMING, |(key, (_, item))| {
            let names = encodings(item).into_iter().map(|(suffix, bytes)| (format!("{key}{suffix}"), bytes.as_u64())).collect::<Vec<_>>();
            let linked = names.iter().all(|(name, bytes)| {
                let to = new.join(name);
                fs::hard_link(old.join(name), &to).is_ok() && fs::symlink_metadata(to).is_ok_and(|m| m.is_file() && Some(m.len()) == *bytes)
            });
            if !linked {
                for (name, _) in &names {
                    let _ = fs::remove_file(new.join(name));
                }
            }
            Ok(linked)
        })?;
        let mut out = BTreeMap::new();
        for ((key, (input, mut item)), linked) in lent.into_iter().zip(took) {
            if !linked {
                self.misses += 1;
                continue;
            }
            self.count(input, encodings(&item).iter().filter_map(|e| e.1.as_u64()).sum(), true);
            item["path"] = json!(format!("{folder}/{key}"));
            out.insert(key, item);
        }
        Ok(out)
    }
}

/// Files from which on a folder is cloned whole.
#[cfg(target_os = "macos")]
const MANY: usize = 64;
/// Remove the files of a folder that `keep` refuses by name and size, and what is then empty.
#[cfg(target_os = "macos")]
fn sweep(folder: &Path, prefix: &str, keep: &mut impl FnMut(&str, u64) -> bool) -> Result<()> {
    for item in fs::read_dir(folder)? {
        let item = item?;
        let name = format!("{prefix}{}", item.file_name().to_str().context("invalid file name")?);
        let info = item.metadata()?;
        if info.is_dir() {
            sweep(&item.path(), &format!("{name}/"), keep)?;
            let _ = fs::remove_dir(item.path());
        } else if !info.is_file() || !keep(&name, info.len()) {
            fs::remove_file(item.path())?;
        }
    }
    Ok(())
}
/// The copies of a file in a build, and their sizes.
fn encodings(item: &Value) -> Vec<(&'static str, &Value)> {
    let mut list = vec![("", &item["bytes"])];
    if item.get("gzipSha256").is_some() {
        list.push((".gz", &item["transfer"]));
    }
    if let Some(br) = item.get("brotli") {
        list.push((".br", &br["bytes"]));
    }
    list
}

/// Fast internal dev-build reuse: hardlink immutable sealed payloads (raw + .gz + .br)
/// from the previous immutable build directory, falling back to verified copy if
/// hardlinking is unavailable across filesystems. Never used for standalone exports.
fn link_item(root: &Path, dest: &Path, name: &str, item: &Value) -> Result<(u64, bool)> {
    let old = item["path"].as_str().context("missing asset path")?;
    let tmp = local(dest, ".reusing")?;
    fs::create_dir(&tmp)?;
    let scratch = super::Staging(tmp);
    let mut bytes = 0u64;
    let mut all_linked = true;
    let mut pending = Vec::new();
    for (suffix, len) in encodings(item) {
        let src = local(root, &format!("{old}{suffix}"))?;
        let target = local(dest, &format!("{name}{suffix}"))?;
        let file = scratch.0.join(format!("link{suffix}"));
        let expected = len.as_u64().context("missing size")?;
        let info = src.metadata()?;
        ensure!(info.is_file() && info.len() == expected, "source changed");
        if fs::hard_link(&src, &file).is_err() {
            all_linked = false;
            ensure!(fs::copy(&src, &file)? == expected, "short copy");
        }
        bytes += expected;
        pending.push((file, target));
    }
    for (file, target) in pending {
        fs::create_dir_all(target.parent().context("no parent")?)?;
        fs::rename(file, target)?;
    }
    Ok((bytes, all_linked))
}
fn copy_item(root: &Path, dest: &Path, name: &str, item: &Value) -> Result<u64> {
    let old = item["path"].as_str().context("missing asset path")?;
    let mut encodings = vec![("", &item["bytes"], &item["sha256"])];
    if let Some(digest) = item.get("gzipSha256") {
        encodings.push((".gz", &item["transfer"], digest));
    }
    if let Some(br) = item.get("brotli") {
        encodings.push((".br", &br["bytes"], &br["sha256"]));
    }
    // This is a private new staging directory. An entire set is installed
    // only after checking the actual copies, including the compressed bytes.
    let tmp = local(dest, ".reusing")?;
    fs::create_dir(&tmp)?;
    let scratch = super::Staging(tmp);
    let mut bytes = 0;
    let mut pending = Vec::new();
    for (suffix, len, hash) in encodings {
        let src = local(root, &format!("{old}{suffix}"))?;
        let target = local(dest, &format!("{name}{suffix}"))?;
        let file = scratch.0.join(format!("copy{suffix}"));
        let expected = len.as_u64().context("missing size")?;
        let info = src.metadata()?;
        ensure!(info.is_file() && info.len() == expected, "source changed");
        // std::fs::copy can take advantage of a filesystem clone when available.
        // Never hardlink exports. A subsequent edit must be isolated.
        ensure!(fs::copy(&src, &file)? == expected, "short copy");
        let mut data = vec![];
        // Windows only flushes a handle that was opened for writing.
        let f = fs::File::options().read(true).write(true).open(&file)?;
        (&f).take(expected + 1).read_to_end(&mut data)?;
        ensure!(
            data.len() as u64 == expected && hash == &sha(&data),
            "copied content changed"
        );
        f.sync_all()?;
        bytes += expected;
        pending.push((file, target));
    }
    for (file, target) in pending {
        fs::create_dir_all(target.parent().context("no parent")?)?;
        fs::rename(file, target)?;
    }
    Ok(bytes)
}
#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> Result<super::super::Staging> {
        let token = crate::store::token(&rusqlite::Connection::open_in_memory()?, "encode")?;
        let dir = std::env::temp_dir().join(token);
        fs::create_dir(&dir)?;
        Ok(super::super::Staging(dir))
    }
    #[test]
    fn sealed_payload_reuse_is_byte_exact_and_independent() -> Result<()> {
        let src = scratch()?;
        let dst = scratch()?;
        let data = (0..106000)
            .map(|i| ((i * 17 + i / 31) % 93) as u8)
            .collect::<Vec<_>>();
        let key = "mesh/tile.dat";
        let path = format!("app-prev/{key}");
        let item = super::super::emit(&src.0, &path, &data, true)?;
        assert!(item.get("brotli").is_some());
        let manifest = json!({"wire":WIRE_FORMAT,"build":"prev","files":{(key):item}});
        let mut reuse = Reuse {
            previous: Some(Previous {
                root: src.0.clone(),
                manifest,
                mode: ReuseMode::Isolated,
            }),
            ..Default::default()
        };
        let next = format!("app-next/{key}");
        let mut old = item;
        old["path"] = json!(next);
        let new = reuse.emit(&dst.0, key, &next, &data, true)?;
        assert_eq!(old, new);
        assert_eq!(reuse.hits, 1);
        let fixture = |src: &Path, name: &str| fs::read(src.join(name));
        for suffix in ["", ".gz", ".br"] {
            let source = format!("{path}{suffix}");
            let target = format!("{next}{suffix}");
            assert_eq!(fixture(&src.0, &source)?, fixture(&dst.0, &target)?);
            let mut corrupt = fixture(&src.0, &source)?;
            corrupt[2] ^= 1;
            fs::write(src.0.join(&source), &corrupt)?;
            assert_ne!(fixture(&dst.0, &target)?, corrupt);
            // A corrupt source of the correct length is rebuilt from original bytes.
            let out = scratch()?;
            assert_eq!(reuse.emit(&out.0, key, &next, &data, true)?, new);
            assert_eq!(fixture(&out.0, &target)?, fixture(&dst.0, &target)?);
            assert!(!out.0.join(".reusing").exists());
            fs::copy(dst.0.join(target), src.0.join(source))?;
        }
        assert_eq!(reuse.misses, 3);
        let policy = scratch()?;
        let deferred = reuse.emit(&policy.0, key, &next, &data, false)?;
        assert_eq!(deferred["startup"], false);
        assert!(deferred.get("brotli").is_none());
        assert_eq!(reuse.hits, 1);
        assert!(reuse.lends(key, &data, true) && !reuse.lends(key, &data, false));
        let edited = scratch()?;
        let mut modified = data;
        modified[100] ^= 1;
        assert!(!reuse.lends(key, &modified, true));
        let changed = reuse.emit(&edited.0, key, &next, &modified, true)?;
        assert_ne!(changed["sha256"], new["sha256"]);
        assert_eq!(reuse.hits, 1);
        Ok(())
    }

    #[test]
    fn dev_immutable_reuse_hardlinks_unchanged_assets_without_copying() -> Result<()> {
        let src = scratch()?;
        let dst = scratch()?;
        let data = (0..120_000)
            .map(|i| ((i * 29 + i / 17) % 101) as u8)
            .collect::<Vec<_>>();
        let key = "materials/coarse.mat";
        let path = format!("app-prev/{key}");
        let item = super::super::emit(&src.0, &path, &data, true)?;
        let manifest = json!({"wire":WIRE_FORMAT,"build":"prev","files":{(key):item}});
        let mut reuse = Reuse {
            previous: Some(Previous {
                root: src.0.clone(),
                manifest,
                mode: ReuseMode::DevImmutable,
            }),
            ..Default::default()
        };
        let next = format!("app-next/{key}");
        let out = reuse.emit(&dst.0, key, &next, &data, true)?;
        assert_eq!(out["sha256"], item["sha256"]);
        assert_eq!(reuse.hits, 1);
        assert_eq!(reuse.linked_files, 1);
        assert!(reuse.linked_bytes > 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let s_ino = fs::metadata(src.0.join(&path))?.ino();
            let d_ino = fs::metadata(dst.0.join(&next))?.ino();
            assert_eq!(s_ino, d_ino, "DevImmutable should hardlink unchanged immutable assets");
        }
        // Missing source falls back cleanly to rebuilding from data bytes.
        fs::remove_file(src.0.join(&path))?;
        let dst2 = scratch()?;
        let rebuilt = reuse.emit(&dst2.0, key, &next, &data, true)?;
        assert_eq!(rebuilt["sha256"], item["sha256"]);
        assert_eq!(reuse.misses, 1);
        assert_eq!(fs::read(dst2.0.join(&next))?, data);
        Ok(())
    }

    /// A build for the desktop has the originals alone, and lends and borrows nothing else.
    #[test]
    fn a_build_without_compressed_copies_shares_only_with_its_kind() -> Result<()> {
        let data = |k: usize| (0..9_000).map(|i| ((i * 29 + i / 17 + k) % 101) as u8).collect::<Vec<_>>();
        let files: BTreeMap<_, _> = (0..90).map(|k| (format!("scenery/{k}.mesh"), data(k))).collect();
        let list = files.iter().collect::<Vec<_>>();
        for originals in [true, false] {
            let options = super::super::ExportOptions { originals, ..Default::default() };
            let src = scratch()?;
            let mut items = serde_json::Map::new();
            for (key, bytes) in &files {
                items.insert(key.clone(), super::super::emit_with_options(&src.0, &format!("app-prev/{key}"), bytes, false, options)?);
            }
            assert_eq!(fs::read_dir(src.0.join("app-prev/scenery"))?.count(), if originals { 90 } else { 180 });
            for next in [true, false] {
                for mode in [ReuseMode::DevImmutable, ReuseMode::Isolated] {
                    let dst = scratch()?;
                    let mut reuse = Reuse {
                        previous: Some(Previous { root: src.0.clone(), manifest: json!({"wire":WIRE_FORMAT,"build":"prev","files":items}), mode }),
                        originals: next,
                        ..Default::default()
                    };
                    let adopted = reuse.adopt(&dst.0, "app-next", &list, |_| false)?;
                    let whole = mode == ReuseMode::DevImmutable && next == originals;
                    assert_eq!(adopted.len(), if whole { 90 } else { 0 });
                    for (key, bytes) in &files {
                        let name = format!("app-next/{key}");
                        let lent = mode == ReuseMode::DevImmutable && next == originals;
                        assert_eq!(reuse.lends(key, bytes, false), lent);
                        let item = match adopted.get(key) {
                            Some(item) => item.clone(),
                            None => reuse.emit(&dst.0, key, &name, bytes, false)?,
                        };
                        let there = ["", ".gz", ".br"].map(|s| dst.0.join(format!("{name}{s}")).exists());
                        assert_eq!(there, [true, !next, false], "{name}");
                        assert_eq!(item["transfer"] == item["bytes"], next);
                    }
                }
            }
        }
        Ok(())
    }

    /// What `adopt` leaves out goes through `emit`, so the folder is whole afterwards.
    #[test]
    fn a_folder_of_many_files_lends_only_what_is_the_same() -> Result<()> {
        let (src, dst) = (scratch()?, scratch()?);
        let data = |k: usize| (0..9_000).map(|i| ((i * 29 + i / 17 + k) % 101) as u8).collect::<Vec<_>>();
        let mut files: BTreeMap<_, _> = (0..90).map(|k| (format!("scenery/{k}.mesh"), data(k))).collect();
        files.insert("small.txt".into(), b"small".to_vec());
        let mut items = serde_json::Map::new();
        for (key, bytes) in files.iter().chain([(&"scenery/old.mesh".into(), &data(7)), (&"gone/x.mesh".into(), &data(8))]) {
            items.insert(key.clone(), super::super::emit(&src.0, &format!("app-prev/{key}"), bytes, false)?);
        }
        fs::remove_file(src.0.join("app-prev/scenery/3.mesh.gz"))?;
        fs::write(src.0.join("app-prev/scenery/4.mesh"), b"cut short")?;
        files.insert("scenery/5.mesh".into(), data(1000));
        let mut reuse = Reuse {
            previous: Some(Previous { root: src.0.clone(), manifest: json!({"wire":WIRE_FORMAT,"build":"prev","files":items}), mode: ReuseMode::DevImmutable }),
            ..Default::default()
        };
        let adopted = reuse.adopt(&dst.0, "app-next", &files.iter().collect::<Vec<_>>(), |_| false)?;
        assert_eq!((adopted.len(), reuse.linked_files, reuse.misses), (87, 87, 2));
        let mut left = 0;
        for (key, bytes) in &files {
            let there = ["", ".gz"].map(|s| dst.0.join(format!("app-next/{key}{s}")).exists());
            assert_eq!(there, [adopted.contains_key(key); 2], "{key}");
            left += usize::from(there[0]);
            if there[0] {
                assert_eq!(&fs::read(dst.0.join(format!("app-next/{key}")))?, bytes);
            }
        }
        assert_eq!(fs::read_dir(dst.0.join("app-next/scenery"))?.count(), left * 2);
        assert!(!dst.0.join("app-next/gone").exists());
        for (key, bytes) in &files {
            let name = format!("app-next/{key}");
            let item = match adopted.get(key) {
                Some(item) => item.clone(),
                None => reuse.emit(&dst.0, key, &name, bytes, false)?,
            };
            assert_eq!(item, super::super::emit(&scratch()?.0, &name, bytes, false)?);
            assert_eq!(&fs::read(dst.0.join(name))?, bytes);
        }
        Ok(())
    }
}
