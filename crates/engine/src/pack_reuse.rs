//! Package reuse is a hint from one earlier, sealed build of the same project.
//! A miss, missing file or digest failure uses the ordinary encoder. No output
//! file depends on the continued existence or immutability of the source.
use super::{
    Context, Path, PathBuf, Result, Value, WIRE_FORMAT, ensure, fs, json, local, mime, sha,
};
use std::io::Read;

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
    pub fn could_lend(&self, data: &[u8]) -> bool {
        self.previous.as_ref().is_some_and(|p| {
            data.len() >= if p.mode == ReuseMode::DevImmutable { 4_096 } else { 32_768 }
        })
    }
    pub fn emit(
        &mut self,
        dest: &Path,
        key: &str,
        name: &str,
        data: &[u8],
        startup: bool,
    ) -> Result<Value> {
        if self.could_lend(data) {
            if let Some(p) = &self.previous {
                let m = &p.manifest;
                let item = &m["files"][key];
                if m["wire"] == WIRE_FORMAT
                    && item["startup"] == startup
                    && item["brotli"].get("only").is_none()
                    && item["type"] == mime(name)
                    && item["bytes"] == data.len() as u64
                    && item["sha256"] == sha(data)
                    && m["build"]
                        .as_str()
                        .is_some_and(|id| item["path"] == format!("app-{id}/{key}"))
                {
                    let res = match p.mode {
                        ReuseMode::DevImmutable => link_item(&p.root, dest, name, item),
                        ReuseMode::Isolated => copy_item(&p.root, dest, name, item).map(|b| (b, false)),
                    };
                    match res {
                        Ok((bytes, linked)) => {
                            self.input_bytes += data.len() as u64;
                            self.output_bytes += bytes;
                            self.hits += 1;
                            if linked {
                                self.linked_files += 1;
                                self.linked_bytes += bytes;
                            }
                            let mut info = item.clone();
                            info["path"] = json!(name);
                            return Ok(info);
                        }
                        Err(_) => self.misses += 1,
                    }
                }
            }
        }
        super::emit(dest, name, data, startup)
    }
}

/// Fast internal dev-build reuse: hardlink immutable sealed payloads (raw + .gz + .br)
/// from the previous immutable build directory, falling back to verified copy if
/// hardlinking is unavailable across filesystems. Never used for standalone exports.
fn link_item(root: &Path, dest: &Path, name: &str, item: &Value) -> Result<(u64, bool)> {
    let old = item["path"].as_str().context("missing asset path")?;
    let mut encodings = vec![
        ("", &item["bytes"]),
        (".gz", &item["transfer"]),
    ];
    if let Some(br) = item.get("brotli") {
        encodings.push((".br", &br["bytes"]));
    }
    let tmp = local(dest, ".reusing")?;
    fs::create_dir(&tmp)?;
    let scratch = super::Staging(tmp);
    let mut bytes = 0u64;
    let mut all_linked = true;
    let mut pending = Vec::new();
    for (suffix, len) in encodings {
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
    let mut encodings = vec![
        ("", &item["bytes"], &item["sha256"]),
        (".gz", &item["transfer"], &item["gzipSha256"]),
    ];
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
        let edited = scratch()?;
        let mut modified = data;
        modified[100] ^= 1;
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
}
