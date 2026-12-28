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

/// The files of a foundation, one after the other as the renderer takes them. Each large model has one
/// of its own.
pub fn foundation(scenery: &Value, prefix: &str, read: impl Fn(&str) -> Res<Vec<u8>>) -> Res<Vec<u8>> {
    let mut out = read(&format!("{prefix}scenery/foundation.mesh"))?;
    let parts = scenery["pages"][0]["parts"].as_array().map_or(&[][..], |parts| parts);
    out.reserve_exact(parts.iter().filter_map(|part| part["bytes"].as_u64()).sum::<u64>().min(1 << 32) as usize);
    for part in parts {
        let name = part["name"].as_str().ok_or("Invalid list of geometry")?;
        let file = read(&format!("{prefix}scenery/{name}.mesh"));
        out.append(&mut file.map_err(|e| format!("Geometry of {} • {e}", part["models"][0].as_str().unwrap_or("a model")))?);
    }
    Ok(out)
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
    /// A preview has it in the folder that it shares with the others of its project.
    shared: bool,
}
#[derive(Clone)]
pub struct Bundle {
    root: PathBuf,
    pages: Option<PathBuf>,
    pub manifest: Value,
    files: BTreeMap<String, Pin>,
}

pub fn hex(bytes: &[u8]) -> String {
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
        // The second kind is that of previews. It names the folder of the pages that they share,
        // which lies beside the folder that holds this one.
        let pages = match manifest["schema"].as_u64() {
            Some(1) => None,
            Some(2) => {
                let name = manifest["pages"].as_str().filter(|name| plain(name) && !name.contains('/'));
                Some(folder.parent().and_then(Path::parent).zip(name).map(|(all, name)| all.join(name)).ok_or("Invalid game manifest: pages")?)
            }
            _ => return Err("Unsupported game manifest".into()),
        };
        if !manifest["build"].is_string() {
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
                // A malformed only-sidecar entry must never authorize an ordinary file.
                _ if b["only"] == 1 => return Err(format!("Unsupported compressed file • {name}")),
                _ => None,
            };
            files.insert(
                name.clone(),
                Pin {
                    bytes,
                    sha256: sha256.into(),
                    packed,
                    shared: pages.is_some() && f["shared"] == true,
                },
            );
        }
        Ok(Self {
            root: folder.to_path_buf(),
            pages,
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
            pages: self.pages.clone(),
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
    pages: Option<PathBuf>,
}
impl Reader {
    pub fn read(&self, name: &str, pin: &Pin) -> Res<Vec<u8>> {
        if !plain(name) {
            return Err("Invalid content reference".into());
        }
        let path = match &self.pages {
            Some(pages) if pin.shared => pages.join(name.rsplit('/').next().unwrap_or(name)),
            _ => self.root.join(name),
        };
        let only = pin.packed.as_ref().is_some_and(|p| p.only);
        let direct = pin.packed.as_ref().is_some_and(|p| p.direct);
        let ordinary = !only && path.is_file();
        use art::transfer::{source, Source};
        let packed = match source(only, direct, !ordinary, true) {
            Source::File if ordinary => {
                let data = fs::read(&path).map_err(|e| format!("Could not load {name} ({e})"))?;
                checked(name, &data, pin.bytes, &pin.sha256)?;
                return Ok(data);
            }
            Source::File => return Err(format!("Could not load {name}")),
            Source::Required | Source::Preferred => pin.packed.as_ref()
                .ok_or_else(|| format!("Unsupported compressed file • {name}"))?,
            Source::Unsupported | Source::NoDecoder =>
                return Err(format!("Unsupported compressed file • {name}")),
        };
        // Desktop builds can carry much larger meshes and textures than the
        // browser's transfer ceiling; bound local decompression at 4 GiB.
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
    fn a_foundation_is_read_from_all_its_files() {
        let scenery = serde_json::json!({"pages": [{"name": "foundation", "parts": [
            {"name": "foundation-aa", "bytes": 2, "models": ["office"]}, {"name": "foundation-bb", "bytes": 1, "models": ["tower"]}]}]});
        let read = |name: &str| match name {
            "cave/scenery/foundation.mesh" => Ok(b"base".to_vec()),
            "cave/scenery/foundation-aa.mesh" => Ok(b"aa".to_vec()),
            "cave/scenery/foundation-bb.mesh" => Ok(b"b".to_vec()),
            _ => Err(format!("Missing file in this build • {name}")),
        };
        assert_eq!(super::foundation(&scenery, "cave/", read).unwrap(), b"baseaab");
        assert_eq!(super::foundation(&serde_json::json!({}), "cave/", read).unwrap(), b"base");
        let error = super::foundation(&scenery, "cave/", |name| if name.contains("-bb") { Err("changed".into()) } else { read(name) });
        assert_eq!(error.unwrap_err(), "Geometry of tower • changed");
    }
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

    #[test]
    fn desktop_verifies_both_pins_of_signed_brotli_pages_before_use() {
        use std::fs;
        let root = std::env::temp_dir().join(format!("pe-packed-page-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let wire = [91,255,255,15,64,60,96,108,94,58,126,11,135,236,253,3,40,167,59];
        let data = b"01234567".repeat(131072);
        let raw = super::hex(&data);
        let br = super::hex(&wire);
        let n = data.len();
        let read = |sha: &str, compressed: &str, bytes: usize, direct: bool, only: bool| {
            let metadata = serde_json::json!({"schema":1,"build":"b","files":{"p.mesh":{
                "bytes":bytes,"sha256":sha,
                "brotli":{"bytes":19,"sha256":compressed,"direct":u8::from(direct),"only":u8::from(only)}
            }}});
            fs::write(root.join("manifest.json"), metadata.to_string()).unwrap();
            super::Bundle::open(&root)?.read("p.mesh")
        };
        fs::write(root.join("p.mesh.br"), wire).unwrap();
        assert_eq!(read(&raw, &br, n, true, true).unwrap(), data);
        assert_eq!(read(&raw, &raw, n, true, true).unwrap_err(), "Content has changed • p.mesh.br");
        assert_eq!(read(&br, &br, n, true, true).unwrap_err(), "Content has changed • p.mesh");
        assert!(read(&raw, &br, n - 1, true, true).is_err());
        assert!(read(&raw, &br, n + 1, true, true).is_err());
        assert_eq!(read(&raw, &br, n, true, false).unwrap(), data);
        fs::write(root.join("p.mesh"), b"unrelated").unwrap();
        assert_eq!(read(&raw, &br, n, true, false).unwrap_err(), "Incomplete file • p.mesh");
        assert_eq!(read(&raw, &br, n, true, true).unwrap(), data);
        assert_eq!(read(&raw, &br, n, false, true).unwrap_err(), "Unsupported compressed file • p.mesh");
        fs::write(root.join("p.mesh.br"), b"too short").unwrap();
        assert_eq!(read(&raw, &br, n, true, true).unwrap_err(), "Incomplete file • p.mesh.br");
        let malformed = serde_json::json!({"schema":1,"build":"b","files":{"p.mesh":{
            "bytes":n,"sha256":raw,"brotli":{"direct":1,"only":1}
        }}});
        fs::write(root.join("manifest.json"), malformed.to_string()).unwrap();
        fs::write(root.join("p.mesh"), data).unwrap();
        assert!(super::Bundle::open(&root).is_err_and(|e| e.contains("Unsupported compressed file")));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_preview_reads_its_pages_from_the_folder_it_shares() {
        use std::fs;
        let all = std::env::temp_dir().join(format!("pe-shared-pages-{}", std::process::id()));
        let stage = all.join("preview-stages/stage-1");
        fs::create_dir_all(stage.join("scenery")).unwrap();
        fs::create_dir_all(all.join("preview-pages")).unwrap();
        fs::write(all.join("preview-pages/aa.mesh"), b"page").unwrap();
        fs::write(stage.join("scenery/foundation.mesh"), b"base").unwrap();
        let entry = |data: &[u8], shared: bool| serde_json::json!({"bytes": data.len(), "sha256": super::hex(data), "shared": shared});
        let open = |schema: u32, pages: serde_json::Value| {
            let files = serde_json::json!({"scenery/foundation.mesh": entry(b"base", false), "scenery/aa.mesh": entry(b"page", true)});
            let manifest = serde_json::json!({"schema": schema, "build": "b", "pages": pages, "files": files});
            fs::write(stage.join("manifest.json"), manifest.to_string()).unwrap();
            super::Bundle::open(&stage)
        };
        let preview = open(2, "preview-pages".into()).unwrap();
        assert_eq!(preview.read("scenery/aa.mesh").unwrap(), b"page");
        assert_eq!(preview.read("scenery/foundation.mesh").unwrap(), b"base");
        // A page with other contents is no page of this preview.
        fs::write(all.join("preview-pages/aa.mesh"), b"pagf").unwrap();
        assert!(preview.read("scenery/aa.mesh").unwrap_err().contains("changed"));
        // A build has all its files itself, whatever its manifest says.
        assert!(open(1, "preview-pages".into()).unwrap().read("scenery/aa.mesh").is_err());
        for elsewhere in [serde_json::Value::Null, "..".into(), "../..".into(), "a/b".into(), r"C:\x".into(), "".into()] {
            assert!(open(2, elsewhere.clone()).is_err(), "{elsewhere}");
        }
        assert!(open(3, "preview-pages".into()).is_err_and(|e| e == "Unsupported game manifest"));
        fs::remove_dir_all(all).unwrap();
    }
}
