//! A package is a bounded, declared file set. Neither validation nor install extracts
//! an archive, evaluates scripts or starts a package-provided build command.
use super::*;
use semver::{Version, VersionReq};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{Cursor, Read, Write};

pub const MAX_ARCHIVE: usize = 5 * 1024 * 1024;
pub const MAX_FILE: usize = 2 * 1024 * 1024;
// Includes the release manifest. Source payloads use one fewer entry.
pub const MAX_FILES: usize = 256;
pub const MAX_SOURCE: usize = 4 * 1024 * 1024;
pub const MAX_INDEX: usize = 2 * 1024 * 1024;
pub const MAX_REGISTRY: usize = 64 * 1024 * 1024;
pub const MAX_RELEASES: usize = 256;

pub fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
pub fn checksum(v: &str) -> Result<&str> {
    ensure!(
        v.len() == 64
            && v.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()),
        "expected lowercase SHA-256"
    );
    Ok(v)
}
pub fn name(v: &str) -> Result<&str> {
    ensure!(
        !matches!(v, "constructor" | "prototype")
            && (1..=63).contains(&v.len())
            && v.as_bytes()[0].is_ascii_lowercase()
            && v.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_')),
        "package and registry names use [a-z][a-z0-9_-]{{0,62}}"
    );
    Ok(v)
}
pub fn requirement(v: &str) -> Result<VersionReq> {
    ensure!(
        !v.is_empty() && v.len() <= 96,
        "version requirement must be 1..96 bytes"
    );
    // A complete unadorned version denotes one release. Operators opt into ranges.
    if Version::parse(v).is_ok() {
        return Ok(VersionReq::parse(&format!("={v}"))?);
    }
    VersionReq::parse(v).with_context(|| format!("invalid SemVer range {v}"))
}
pub fn relative(v: &str) -> Result<&str> {
    ensure!(
        !v.is_empty() && v.len() <= 180 && v.split('/').count() <= 10,
        "invalid package path length"
    );
    for part in v.split('/') {
        let stem = part.split('.').next().unwrap().to_ascii_uppercase();
        ensure!(
            !part.is_empty()
                && !part.starts_with('.')
                && !part.ends_with('.')
                && part.len() <= 96
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
                && !matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
                && !(stem.len() == 4
                    && (stem.starts_with("COM") || stem.starts_with("LPT"))
                    && stem.as_bytes()[3].is_ascii_digit()),
            "invalid package path {v:?}"
        );
    }
    Ok(v)
}
pub fn read(path: &Path, max: usize) -> Result<Vec<u8>> {
    let meta = fs::symlink_metadata(path)
        .with_context(|| format!("missing package file {}", path.display()))?;
    ensure!(
        meta.is_file() && meta.len() <= max as u64,
        "expected an ordinary file of at most {max} bytes"
    );
    let mut b = Vec::new();
    fs::File::open(path)?
        .take(max as u64 + 1)
        .read_to_end(&mut b)?;
    ensure!(b.len() <= max, "package file grew beyond limit");
    Ok(b)
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Guest {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    pub manifest: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    pub schema: u32,
    pub id: String,
    pub version: String,
    pub title: String,
    pub description: String,
    pub license: String,
    pub engine: String,
    pub targets: Vec<String>,
    pub capabilities: Vec<String>,
    pub permissions: Vec<String>,
    pub resources: Value,
    pub dependencies: Map<String, String>,
    pub docs: String,
    pub examples: Vec<String>,
    pub tests: Vec<String>,
    pub files: Vec<String>,
    pub wasm: Guest,
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub authoring: Option<cook::Catalog>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Release {
    pub id: String,
    pub version: String,
    pub title: String,
    pub description: String,
    pub engine: String,
    pub license: String,
    pub targets: Vec<String>,
    pub capabilities: Vec<String>,
    pub permissions: Set<String>,
    pub resources: Value,
    pub dependencies: Map<String, String>,
    pub abi: u32,
    pub profile: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extension: Option<Value>,
    pub archive: String,
    pub tag: String,
    pub sha256: String,
    pub bytes: usize,
}
impl Release {
    pub fn asset(&self) -> String {
        format!("{}-{}.zip", self.id, self.version)
    }
    pub fn check_coordinates(&self) -> Result<()> {
        name(&self.id)?;
        let parsed = Version::parse(&self.version)?;
        ensure!(
            parsed.build.is_empty() && parsed.pre.is_empty() && self.version.len() <= 32,
            "release numbers are major.minor.patch"
        );
        checksum(&self.sha256)?;
        ensure!(
            self.archive == format!("archives/{}", self.asset())
                && self.tag == format!("{}-v{}", self.id, self.version)
                && (1..=MAX_ARCHIVE).contains(&self.bytes),
            "invalid release coordinates"
        );
        Ok(())
    }
    pub fn compatible_with(&self, engine_version: &str) -> bool {
        Version::parse(engine_version)
            .ok()
            .and_then(|v| requirement(&self.engine).ok().map(|req| req.matches(&v)))
            .unwrap_or(false)
    }
    pub fn compatible(&self) -> bool {
        self.compatible_with(crate::VERSION)
    }
}

#[derive(Clone, Debug)]
pub struct Bundle {
    pub meta: Metadata,
    pub files: Map<String, Vec<u8>>,
    pub archive: Vec<u8>,
    pub release: Release,
}

fn strings(list: &[String], limit: usize, chars: usize) -> Result<Set<String>> {
    let values: Set<_> = list.iter().cloned().collect();
    ensure!(
        list.len() <= limit
            && values.len() == list.len()
            && list.iter().all(|s| !s.trim().is_empty()
                && s.len() <= chars
                && !s.chars().any(char::is_control)),
        "invalid, duplicate or excessive metadata strings"
    );
    Ok(values)
}
impl Metadata {
    fn extension(&self) -> Result<Option<Value>> {
        let host = &self.wasm.manifest;
        if host["abi"] != 2 {
            return Ok(None);
        }
        let simulation = &host["simulation"];
        let mut out = json!({"stateBytes":simulation.int("stateBytes",0)?});
        for key in ["components", "methods"] {
            let names: Set<_> = simulation[key]
                .as_object()
                .into_iter()
                .flat_map(|v| v.keys())
                .collect();
            ensure!(names.len() <= 64, "too many extension declarations");
            if !names.is_empty() {
                out[key] = json!(names);
            }
        }
        if let Some(phases) = simulation.get("systems") {
            out["systems"] = phases.clone();
        }
        let channels: Map<_, _> = simulation["channels"]
            .as_object()
            .into_iter()
            .flat_map(|v| v.iter())
            .map(|(k, v)| (k, &v["maxBytes"]))
            .collect();
        ensure!(channels.len() <= 32, "too many extension channels");
        if !channels.is_empty() {
            out["channelBytes"] = json!(channels);
        }
        if let Some(gpu) = host.get("gpu") {
            out["gpuBudget"] = gpu["budget"].clone();
            out["gpuPasses"] = json!(
                gpu["passes"]
                    .as_array()
                    .context("expected GPU passes")?
                    .len()
            );
        }
        ensure!(
            serde_json::to_vec(&out)?.len() <= 16384,
            "extension metadata exceeds 16 KiB"
        );
        Ok(Some(out))
    }
    fn validate(&self) -> Result<()> {
        ensure!(self.schema == 1, "unsupported package schema");
        name(&self.id)?;
        let v = Version::parse(&self.version)?;
        ensure!(
            v.build.is_empty() && v.pre.is_empty() && self.version.len() <= 32,
            "use a stable major.minor.patch release"
        );
        requirement(&self.engine)?;
        for (s, n) in [
            (&self.title, 100),
            (&self.description, 1024),
            (&self.license, 128),
        ] {
            ensure!(
                !s.trim().is_empty() && s.len() <= n && !s.chars().any(char::is_control),
                "invalid title, description or license"
            );
        }
        let permissions = strings(&self.permissions, 128, 96)?;
        ensure!(
            !strings(&self.capabilities, 64, 96)?.is_empty(),
            "describe at least one capability"
        );
        let targets = strings(&self.targets, 8, 32)?;
        ensure!(
            targets == Set::from(["headless".into(), "web".into()]),
            "current portable profile requires headless and web targets"
        );
        ensure!(
            self.dependencies.len() < world::plugins::MAX_PLUGINS,
            "too many direct dependencies"
        );
        for (id, range) in &self.dependencies {
            name(id)?;
            ensure!(id != &self.id, "package cannot depend on itself");
            requirement(range)?;
        }
        let files = strings(&self.files, MAX_FILES - 1, 180)?;
        let mut folded = Set::from(["plugin.json".to_owned()]);
        for file in &files {
            relative(file)?;
            ensure!(
                folded.insert(file.to_ascii_lowercase()),
                "conflicting package filenames"
            );
        }
        ensure!(
            !strings(&self.examples, 32, 180)?.is_empty()
                && !strings(&self.tests, 32, 180)?.is_empty(),
            "include examples and tests"
        );
        for file in std::iter::once(&self.docs)
            .chain(&self.examples)
            .chain(&self.tests)
            .chain(&self.wasm.entry)
        {
            ensure!(files.contains(file), "declare {file} in files");
        }
        if let Some(catalog) = &self.authoring {
            catalog.validate(&self.files)?;
        }
        if let Some(file) = &self.wasm.entry {
            ensure!(
                file.ends_with(".wat") || file.ends_with(".wasm"),
                "expected a .wat or .wasm module"
            )
        }
        let host = &self.wasm.manifest;
        ensure!(
            host["version"] == self.version,
            "manifest and release versions disagree"
        );
        let declared: Vec<String> = serde_json::from_value(host["capabilities"].clone())?;
        let platforms: Vec<String> = serde_json::from_value(host["targets"].clone())?;
        ensure!(
            permissions == strings(&declared, 128, 96)?,
            "permissions must match all guest capabilities"
        );
        ensure!(
            targets == strings(&platforms, 8, 32)?,
            "target declarations disagree"
        );
        ensure!(
            self.resources.is_object()
                && self.resources == host["limits"]
                && serde_json::to_vec(&self.resources)?.len() <= 4096,
            "resources must match manifest limits"
        );
        ensure!(
            matches!(host["abi"].as_u64(), Some(1 | 2))
                && matches!(host.opt("profile"), Some("integer-v1" | "simulation-v2")),
            "unsupported guest ABI"
        );
        Ok(())
    }
}

impl Bundle {
    pub fn directory(root: &Path) -> Result<Self> {
        Self::load(|f, bound| read(&project::local(root, relative(f)?)?, bound))
    }
    pub fn load(mut input: impl FnMut(&str, usize) -> Result<Vec<u8>>) -> Result<Self> {
        let source = input("plugin.json", MAX_FILE)?;
        let meta: Metadata = serde_json::from_slice(&source).context("malformed plugin.json")?;
        meta.validate()?;
        let mut total = source.len();
        let mut files = Map::from([("plugin.json".into(), source)]);
        for path in &meta.files {
            let file = input(path, MAX_FILE.min(MAX_SOURCE - total))?;
            total += file.len();
            ensure!(total <= MAX_SOURCE, "package source too large");
            files.insert(path.clone(), file);
        }
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        // A stable path order, timestamp, mode and uncompressed bytes make a release reproducible.
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(0o644);
        for (path, data) in &files {
            writer.start_file(path, options)?;
            writer.write_all(data)?;
        }
        let archive = writer.finish()?.into_inner();
        Self::finish(meta, files, archive)
    }
    pub fn open(archive: Vec<u8>) -> Result<Self> {
        ensure!(archive.len() <= MAX_ARCHIVE, "archive too large");
        let mut zip = zip::ZipArchive::new(Cursor::new(&archive))?;
        ensure!(zip.len() <= MAX_FILES, "too many package entries");
        let mut files = Map::new();
        let mut total = 0usize;
        for n in 0..zip.len() {
            let mut f = zip.by_index(n)?;
            let k = relative(f.name())?.to_string();
            ensure!(
                f.is_file() && !f.is_symlink() && f.size() <= MAX_FILE as u64 && !f.encrypted(),
                "invalid package entry {k}"
            );
            let mut bytes = Vec::new();
            (&mut f)
                .take(MAX_FILE.min(MAX_SOURCE - total) as u64 + 1)
                .read_to_end(&mut bytes)?;
            total += bytes.len();
            ensure!(
                total <= MAX_SOURCE && bytes.len() <= MAX_FILE && bytes.len() as u64 == f.size(),
                "unexpected entry length for {k}"
            );
            ensure!(files.insert(k, bytes).is_none(), "duplicate archive entry");
        }
        drop(zip);
        let meta: Metadata =
            serde_json::from_slice(files.get("plugin.json").context("missing plugin.json")?)?;
        meta.validate()?;
        ensure!(
            files.len() == meta.files.len() + 1 && meta.files.iter().all(|f| files.contains_key(f)),
            "archive must contain exactly the declared files"
        );
        Self::finish(meta, files, archive)
    }
    fn finish(meta: Metadata, files: Map<String, Vec<u8>>, archive: Vec<u8>) -> Result<Self> {
        let m = &meta;
        let release = Release {
            id: m.id.clone(),
            version: m.version.clone(),
            title: m.title.clone(),
            description: m.description.clone(),
            engine: m.engine.clone(),
            license: m.license.clone(),
            targets: m.targets.clone(),
            capabilities: m.capabilities.clone(),
            permissions: m.permissions.iter().cloned().collect(),
            resources: m.resources.clone(),
            dependencies: m.dependencies.clone(),
            abi: m.wasm.manifest.int("abi", 0)?,
            profile: m.wasm.manifest.text("profile")?.into(),
            extension: m.extension()?,
            archive: format!("archives/{}-{}.zip", m.id, m.version),
            tag: format!("{}-v{}", m.id, m.version),
            sha256: sha(&archive),
            bytes: archive.len(),
        };
        release.check_coordinates()?;
        let b = Self {
            meta,
            files,
            archive,
            release,
        };
        for file in std::iter::once(&b.meta.docs)
            .chain(&b.meta.examples)
            .chain(&b.meta.tests)
        {
            ensure!(!b.text(file)?.trim().is_empty(), "empty {file}");
        }
        b.expanded()?;
        Ok(b)
    }
    pub fn text(&self, path: &str) -> Result<&str> {
        std::str::from_utf8(
            self.files
                .get(path)
                .with_context(|| format!("missing declared file {path}"))?,
        )
        .with_context(|| format!("expected UTF-8 text in {path}"))
    }
    pub fn digests(&self) -> Map<&str, String> {
        self.files
            .iter()
            .map(|(k, v)| (k.as_str(), sha(v)))
            .collect()
    }
    pub fn expanded(&self) -> Result<Value> {
        let mut host = self.meta.wasm.manifest.clone();
        let mut bytes = 0;
        if let Some(gpu) = host.get_mut("gpu").and_then(Value::as_object_mut)
            && let Some(files) = gpu.remove("shaderFiles")
        {
            let files = files
                .as_object()
                .context("shaderFiles must map aliases to .wgsl paths")?;
            let shaders = gpu
                .entry("shaders")
                .or_insert_with(|| json!({}))
                .as_object_mut()
                .context("expected shaders map")?;
            for (key, path) in files {
                let path = path.as_str().context("expected shaderFile path")?;
                ensure!(
                    path.ends_with(".wgsl") && !shaders.contains_key(key),
                    "shaderFiles must name unique .wgsl sources"
                );
                let source = self.text(path)?;
                bytes += source.len();
                ensure!(bytes <= MAX_FILE, "expanded shaders exceed 2 MiB");
                shaders.insert(key.clone(), json!(source));
            }
        }
        if let Some(passes) = host
            .get_mut("gpu")
            .and_then(|g| g.get_mut("passes"))
            .and_then(Value::as_array_mut)
        {
            for pass in passes {
                if let Some(file) = pass.as_object_mut().and_then(|p| p.remove("sourceFile")) {
                    let file = file.as_str().context("sourceFile must be a .wgsl path")?;
                    ensure!(
                        file.ends_with(".wgsl") && pass.get("source").is_none(),
                        "use either source or sourceFile ending in .wgsl"
                    );
                    let source = self.text(file)?;
                    bytes += source.len();
                    ensure!(bytes <= MAX_FILE, "expanded shaders exceed 2 MiB");
                    pass["source"] = json!(source);
                }
            }
        }
        Ok(host)
    }
}
