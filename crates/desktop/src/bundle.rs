//! The sealed build on disk. The manifest is the same one `export.web` writes:
//! every file is pinned by length and SHA-256 and checked before it is used,
//! exactly as the browser worker does in `web/runtime.mjs`.
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Path, PathBuf},
};

pub type Res<T> = Result<T, String>;

/// Where a build keeps a mesh page. The list is in ID order, which the renderer
/// checks when it opens the scene, and it can hold thousands.
pub fn page_file(scenery: &Value, prefix: &str, id: u32) -> Option<String> {
    let pages = scenery["pages"].as_array()?;
    let i = pages.binary_search_by_key(&u64::from(id), |p| p["id"].as_u64().unwrap_or(0)).ok()?;
    Some(format!("{prefix}scenery/{}.mesh", pages[i]["name"].as_str()?))
}

#[derive(Clone)]
struct Packed {
    bytes: u64,
    sha256: String,
    only: bool,
    direct: bool,
}
#[derive(Clone)]
pub struct Pin {
    pub bytes: u64,
    sha256: String,
    packed: Option<Packed>,
}
#[derive(Clone)]
pub struct Bundle {
    root: PathBuf,
    pub manifest: Value,
    files: BTreeMap<String, Pin>,
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            let _ = write!(s, "{b:02x}");
            s
        })
}
fn checked(name: &str, data: &[u8], bytes: u64, sha256: &str) -> Res<()> {
    if data.len() as u64 != bytes {
        return Err(format!("Incomplete file • {name}"));
    }
    if hex(data) != sha256 {
        return Err(format!("Content has changed • {name}"));
    }
    Ok(())
}
/// A relative name made only of plain path segments.
fn plain(name: &str) -> bool {
    !name.is_empty()
        && name.len() < 512
        && name.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part.contains(['\\', ':', '\0'])
        })
}

impl Bundle {
    /// `folder` holds `manifest.json` beside the cooked files. This is the
    /// `content` folder of a native export or an `app-<build>` folder of a
    /// web export.
    pub fn open(folder: &Path) -> Res<Self> {
        let path = folder.join("manifest.json");
        let text = fs::read_to_string(&path)
            .map_err(|e| format!("The game manifest is missing • {} ({e})", path.display()))?;
        let manifest: Value =
            serde_json::from_str(&text).map_err(|e| format!("Invalid game manifest: {e}"))?;
        if manifest["schema"] != 1 || !manifest["build"].is_string() {
            return Err("Unsupported game manifest".into());
        }
        let mut files = BTreeMap::new();
        for (name, f) in manifest["files"]
            .as_object()
            .ok_or("Invalid game manifest: files")?
        {
            let (Some(bytes), Some(sha256)) = (f["bytes"].as_u64(), f["sha256"].as_str()) else {
                return Err(format!("Invalid manifest entry • {name}"));
            };
            if !plain(name) || sha256.len() != 64 {
                return Err(format!("Invalid manifest entry • {name}"));
            }
            let b = &f["brotli"];
            let packed = match (b["bytes"].as_u64(), b["sha256"].as_str()) {
                (Some(bytes), Some(sha256)) => Some(Packed {
                    bytes,
                    sha256: sha256.into(),
                    only: b["only"] == 1,
                    direct: b["direct"] == 1,
                }),
                _ => None,
            };
            files.insert(
                name.clone(),
                Pin {
                    bytes,
                    sha256: sha256.into(),
                    packed,
                },
            );
        }
        Ok(Self {
            root: folder.to_path_buf(),
            manifest,
            files,
        })
    }
    pub fn build(&self) -> &str {
        self.manifest["build"].as_str().unwrap_or_default()
    }
    pub fn files(&self) -> &BTreeMap<String, Pin> {
        &self.files
    }
    pub fn sha256(&self, name: &str) -> Option<&str> {
        self.files.get(name).map(|p| p.sha256.as_str())
    }
    pub fn has(&self, name: &str) -> bool {
        self.files.contains_key(name)
    }
    pub fn pin(&self, name: &str) -> Option<&Pin> {
        self.files.get(name)
    }
    /// A loader that can be moved to another thread.
    pub fn reader(&self) -> Reader {
        Reader {
            root: self.root.clone(),
        }
    }
    pub fn read(&self, name: &str) -> Res<Vec<u8>> {
        let pin = self
            .files
            .get(name)
            .ok_or_else(|| format!("Missing file in this build • {name}"))?;
        self.reader().read(name, pin)
    }
    pub fn text(&self, name: &str) -> Res<String> {
        String::from_utf8(self.read(name)?).map_err(|_| format!("Invalid text • {name}"))
    }
    pub fn job(&self, name: &str) -> Res<(Reader, String, Pin)> {
        let pin = self
            .files
            .get(name)
            .ok_or_else(|| format!("Missing file in this build • {name}"))?;
        Ok((self.reader(), name.to_string(), pin.clone()))
    }
}

#[derive(Clone)]
pub struct Reader {
    root: PathBuf,
}
impl Reader {
    pub fn read(&self, name: &str, pin: &Pin) -> Res<Vec<u8>> {
        if !plain(name) {
            return Err("Invalid content reference".into());
        }
        let path = self.root.join(name);
        let only = pin.packed.as_ref().is_some_and(|p| p.only);
        // A static-host export can keep just the standalone Brotli payload.
        if !only && path.is_file() {
            let data = fs::read(&path).map_err(|e| format!("Could not load {name} ({e})"))?;
            checked(name, &data, pin.bytes, &pin.sha256)?;
            return Ok(data);
        }
        let Some(packed) = pin.packed.as_ref().filter(|p| p.direct) else {
            return Err(if only {
                format!("Unsupported compressed file • {name}")
            } else {
                format!("Could not load {name}")
            });
        };
        // Desktop builds can carry much larger meshes and textures than the
        // browser's 64 MiB transfer ceiling; bound local decompression at 4 GiB.
        const MAX_DIRECT_DECOMPRESS_BYTES: u64 = 4 * 1024 * 1024 * 1024;
        if pin.bytes == 0 || pin.bytes > MAX_DIRECT_DECOMPRESS_BYTES {
            return Err(format!("Invalid transfer • {name}"));
        }
        let capacity = usize::try_from(pin.bytes)
            .map_err(|_| format!("Invalid transfer • {name}"))?;
        let mut sidecar = path.into_os_string();
        sidecar.push(".br");
        let raw = fs::read(&sidecar).map_err(|e| format!("Could not load {name} ({e})"))?;
        checked(&format!("{name}.br"), &raw, packed.bytes, &packed.sha256)?;
        let mut data = Vec::with_capacity(capacity);
        brotli_decompressor::Decompressor::new(&raw[..], 4096)
            .take(pin.bytes + 1)
            .read_to_end(&mut data)
            .map_err(|e| format!("Invalid transfer • {name} ({e})"))?;
        checked(name, &data, pin.bytes, &pin.sha256)?;
        Ok(data)
    }
}

/// Find the content beside the executable, inside a macOS application bundle,
/// or in a folder named on the command line.
pub fn locate(explicit: Option<&Path>) -> Res<PathBuf> {
    let mut tried = vec![];
    let mut probe = |folder: PathBuf| {
        let found = folder.join("manifest.json").is_file();
        tried.push(folder.clone());
        found.then_some(folder)
    };
    if let Some(path) = explicit {
        if let Some(found) = probe(path.join("content")) {
            return Ok(found);
        }
        // A web export keeps its files one level down, named by build. Its
        // top-level manifest lists the same files by that longer path.
        let app = fs::read_dir(path).ok().and_then(|entries| {
            entries.flatten().map(|e| e.path()).find(|p| {
                p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("app-"))
                    && p.join("manifest.json").is_file()
            })
        });
        if let Some(found) = app.or_else(|| probe(path.to_path_buf())) {
            return Ok(found);
        }
    } else if let Some(folder) = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.canonicalize().ok())
        .and_then(|exe| exe.parent().map(Path::to_path_buf))
    {
        for candidate in [folder.join("content"), folder.join("../Resources/content")] {
            if let Some(found) = probe(candidate) {
                return Ok(found);
            }
        }
    }
    Err(format!(
        "No game content found. Looked in {}",
        tried
            .iter()
            .map(|p| shown(p))
            .collect::<Vec<_>>()
            .join(", ")
    ))
}
/// A path as a person writes it. Windows gives a resolved path a prefix that
/// lifts its length limit.
fn shown(path: &Path) -> String {
    let text = path.display().to_string();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if cfg!(windows) => rest.strip_prefix(r"UNC\").map_or_else(|| rest.to_string(), |share| format!(r"\\{share}")),
        _ => text,
    }
}

#[cfg(test)]
mod page_tests {
    #[test]
    fn a_page_is_found_by_its_id() {
        let scenery = serde_json::json!({"pages": [{"id": 0, "name": "foundation"}, {"id": 6, "name": "imports"},
            {"id": 32, "name": "models-32"}, {"id": 16383, "name": "models-16383"}]});
        let file = |id| super::page_file(&scenery, "cave/", id);
        assert_eq!(file(16383).as_deref(), Some("cave/scenery/models-16383.mesh"));
        assert_eq!(file(0).as_deref(), Some("cave/scenery/foundation.mesh"));
        assert_eq!(file(33), None);
        assert_eq!(super::page_file(&serde_json::Value::Null, "", 1), None);
    }
}
