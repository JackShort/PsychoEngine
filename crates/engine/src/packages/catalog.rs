//! Registry snapshots materialize verified per-plugin releases. Installs and
//! builds read only the pinned local content store, including for private repos.
use super::*;
use bundle::{
    Bundle, MAX_ARCHIVE, MAX_INDEX, MAX_REGISTRY, MAX_RELEASES, Release, name, read, relative, sha,
};
use github::{Gh, Remote};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PinnedRegistry<'a> {
    pub id: &'a str,
    pub source: &'a str,
    pub commit: &'a str,
    pub sha256: &'a str,
    pub layout: &'a str,
    pub prefix: &'a str,
}

/// Pinned official first-party plugin registry snapshot.
/// Update `commit` and `sha256` together after publishing every indexed release
/// and verifying the canonical `index.json` SHA-256 at that commit.
pub const OFFICIAL: PinnedRegistry<'static> = PinnedRegistry {
    id: "official",
    source: "github:JackShort/PsychoEngine",
    commit: "a6cef3fc25a08fba38277e2e6f4d042e2c28e780",
    sha256: "b2359aa9af9d022a56311d3adf8b651c03d86ce3a6337ee95e2aaedf555d78ec",
    layout: "index",
    prefix: "",
};

pub const CHECKOUT_ID: &str = "checkout";

const OFFICIAL_CONFLICTS: &[&str] = &["source", "commit", "sha256", "prefix", "layout"];
const LOCAL_CONFLICTS: &[&str] = &[
    "source", "commit", "sha256", "prefix", "layout", "online", "mirror",
];

/// Detect a PsychoEngine source checkout (matching `pe doctor`'s checkout mode)
/// that contains at least one installable first-party plugin manifest under `plugins/`.
pub fn checkout_root_in(home: &Path, service: &Service) -> Option<PathBuf> {
    if home.join("distribution.json").is_file() || home.join("sdk.json").is_file() {
        return None;
    }
    if !home.join("Cargo.toml").is_file() || !home.join("plugins").is_dir() {
        return None;
    }
    let scoped = service.path(home).ok()?;
    let plugins_dir = scoped.join("plugins");
    let has_manifest = fs::read_dir(&plugins_dir).ok()?.flatten().any(|entry| {
        entry
            .file_type()
            .is_ok_and(|t| t.is_dir() && !t.is_symlink())
            && fs::symlink_metadata(entry.path().join("plugin.json")).is_ok_and(|m| m.is_file())
    });
    has_manifest.then_some(scoped)
}

pub fn checkout_root(service: &Service) -> Option<PathBuf> {
    checkout_root_in(&crate::pack::root(), service)
}

pub(crate) fn checkout_snapshot_from(vault: &Vault, root: &Path) -> Result<(Value, String, Index)> {
    let index = local(vault, root, "sources", None)?;
    let digest = sha(&index.bytes()?);
    let provenance = json!({"kind":"directory","sourceId":world::fingerprint(&root.to_path_buf())});
    Ok((provenance, digest, index))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Index {
    pub schema: u32,
    pub packages: Vec<Release>,
}
impl Default for Index {
    fn default() -> Self {
        Self {
            schema: 1,
            packages: Vec::new(),
        }
    }
}
impl Index {
    pub fn parse(data: &[u8]) -> Result<Self> {
        ensure!(data.len() <= MAX_INDEX, "registry index exceeds 2 MiB");
        let i: Self = serde_json::from_slice(data).context("invalid registry index")?;
        i.check()?;
        Ok(i)
    }
    fn check(&self) -> Result<()> {
        ensure!(
            self.schema == 1 && (1..=MAX_RELEASES).contains(&self.packages.len()),
            "expected 1..{MAX_RELEASES} schema 1 releases"
        );
        let mut seen = Set::new();
        for r in &self.packages {
            r.check_coordinates()?;
            ensure!(seen.insert((&r.id, &r.version)), "duplicate release entry");
        }
        ensure!(
            self.packages.iter().map(|v| v.bytes).sum::<usize>() <= MAX_REGISTRY,
            "registry exceeds 64 MiB. Split into independent indexes"
        );
        Ok(())
    }
    pub fn bytes(&self) -> Result<Vec<u8>> {
        self.check()?;
        let mut value = serde_json::to_value(self)?;
        value.sort_all_objects();
        let mut data = serde_json::to_vec_pretty(&value)?;
        data.push(b'\n');
        ensure!(data.len() <= MAX_INDEX, "registry index exceeds 2 MiB");
        Ok(data)
    }
    pub fn add(&mut self, r: &Release) -> Result<()> {
        if let Some(old) = self
            .packages
            .iter()
            .find(|v| v.id == r.id && v.version == r.version)
        {
            ensure!(
                old == r,
                "immutable release {}@{} changed. Increment version",
                r.id,
                r.version
            );
        } else {
            self.packages.push(r.clone());
            self.packages
                .sort_by(|a, b| (&a.id, &a.version).cmp(&(&b.id, &b.version)));
        }
        self.check()
    }
    fn snapshot(
        &self,
        vault: &Vault,
        mut get: impl FnMut(&Release) -> Result<Vec<u8>>,
    ) -> Result<()> {
        for r in &self.packages {
            let bytes = get(r)?;
            ensure!(
                bytes.len() == r.bytes && sha(&bytes) == r.sha256,
                "release integrity mismatch for {}@{}",
                r.id,
                r.version
            );
            let b = Bundle::open(bytes)?;
            ensure!(
                &b.release == r,
                "index metadata mismatch for {}@{}",
                r.id,
                r.version
            );
            vault.save(&b)?;
        }
        Ok(())
    }
}
fn one(vault: &Vault, b: Bundle) -> Result<Index> {
    vault.save(&b)?;
    Ok(Index {
        schema: 1,
        packages: vec![b.release],
    })
}
pub fn from_path(path: &Path) -> Result<Bundle> {
    if path.is_dir() {
        Bundle::directory(path)
    } else {
        Bundle::open(read(path, MAX_ARCHIVE)?)
    }
}
fn local(vault: &Vault, root: &Path, layout: &str, expected_sha: Option<&str>) -> Result<Index> {
    let layout = if layout == "auto" {
        if root.is_file() || root.join("plugin.json").is_file() {
            "package"
        } else if root.join("plugins").is_dir() {
            "sources"
        } else {
            "index"
        }
    } else {
        layout
    };
    match layout {
        "package" => one(vault, from_path(root)?),
        "index" => {
            let i = Index::parse(&read(&project::local(root, "index.json")?, MAX_INDEX)?)?;
            if let Some(expected) = expected_sha {
                ensure!(
                    sha(&i.bytes()?) == expected,
                    "registry index SHA-256 mismatch"
                );
            }
            i.snapshot(vault, |r| {
                read(&project::local(root, &r.archive)?, MAX_ARCHIVE)
            })?;
            Ok(i)
        }
        "sources" => {
            let folder = project::local(root, "plugins")?;
            let mut i = Index::default();
            for e in fs::read_dir(&folder)? {
                let e = e?;
                let kind = e.file_type()?;
                ensure!(
                    !kind.is_symlink(),
                    "symbolic links are not package directories"
                );
                if !kind.is_dir() {
                    continue;
                }
                // In a monorepo, some source projects generate their manifest
                // only when packaged. Skip only truly absent manifests. A
                // dangling symlink or unreadable file must fail the snapshot.
                match fs::symlink_metadata(e.path().join("plugin.json")) {
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                    Err(error) => return Err(error.into()),
                    Ok(m) => ensure!(m.is_file(), "expected a regular plugin.json file"),
                }
                let id = e
                    .file_name()
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("invalid package directory name"))?;
                let b = Bundle::directory(&project::local(&folder, name(&id)?)?)?;
                ensure!(b.release.id == id, "plugins/{id} has the wrong package ID");
                i.add(&b.release)?;
                vault.save(&b)?;
            }
            i.check()?;
            Ok(i)
        }
        _ => bail!("choose layout package, index or sources"),
    }
}
pub fn add(vault: &Vault, service: &Service, a: &Value) -> Result<Value> {
    add_with(vault, service, a, &Gh::default(), OFFICIAL)
}
pub(crate) fn add_with(
    vault: &Vault,
    service: &Service,
    a: &Value,
    transport: &dyn github::Transport,
    official: PinnedRegistry<'_>,
) -> Result<Value> {
    let official_mode = a.flag("official");
    let local_mode = a.flag("local");
    ensure!(
        !(official_mode && local_mode),
        "choose either official:true or local:true, not both"
    );
    if local_mode {
        for field in LOCAL_CONFLICTS {
            ensure!(
                a.get(field).is_none(),
                "local:true registers the active source checkout; omit {field}"
            );
        }
        let id = if a.get("id").is_none() {
            CHECKOUT_ID
        } else {
            name(a.text("id")?)?
        };
        ensure!(id != "local", "local is reserved for direct packages");
        let root = checkout_root(service)
            .context("local:true requires running from a PsychoEngine source checkout")?;
        let (provenance, _digest, snapshot) = checkout_snapshot_from(vault, &root)?;
        return vault.registry(id, &provenance, &snapshot, a);
    }
    if official_mode {
        for field in OFFICIAL_CONFLICTS {
            ensure!(
                a.get(field).is_none(),
                "official:true pins source, commit, sha256, prefix and layout; omit {field}"
            );
        }
    }
    let id = if official_mode && a.get("id").is_none() {
        name(official.id)?
    } else {
        name(a.text("id").context("provide id or official:true")?)?
    };
    ensure!(id != "local", "local is reserved for direct packages");
    let source = if official_mode {
        official.source
    } else {
        a.text("source").context("provide source or official:true")?
    };
    let expected_sha = if official_mode {
        Some(official.sha256)
    } else {
        a.opt("sha256")
    };
    let (snapshot, provenance) = if source.starts_with("github:") || source.starts_with("https://")
    {
        let repo = github::repository(source)?;
        let commit = github::commit(if official_mode {
            official.commit
        } else {
            a.text("commit")?
        })?;
        let layout = if official_mode {
            official.layout
        } else {
            a.opt("layout").unwrap_or("index")
        };
        let prefix = if official_mode {
            official.prefix
        } else {
            a.opt("prefix").unwrap_or("")
        };
        if !prefix.is_empty() {
            relative(prefix)?;
        }
        ensure!(
            matches!(layout, "package" | "index"),
            "GitHub registries require an index or a single package at a pinned commit"
        );
        let mirror = a.get("mirror").map(|_| a.text("mirror")).transpose()?;
        ensure!(
            a.flag("online") != mirror.is_some(),
            "choose an explicit local mirror or online:true"
        );
        let provenance = json!({"kind":"github","repository":repo,"commit":commit,"prefix":prefix,"layout":layout,"mirror":mirror.is_some()});
        let index = if let Some(path) = mirror {
            let root = location(service, path, false)?;
            let base = if prefix.is_empty() {
                root
            } else {
                project::local(&root, prefix)?
            };
            local(vault, &base, layout, expected_sha)?
        } else if layout == "index"
            && let Some(expected) = expected_sha
            && let Ok(Some((old_source, old_digest, old_index))) = vault.read_registry(id)
            && old_source == provenance
            && old_digest == expected
            && old_index
                .packages
                .iter()
                .all(|r| vault.load(&r.sha256).is_ok_and(|b| b.release == *r))
        {
            old_index
        } else {
            let remote = Remote {
                repo: &repo,
                commit,
                prefix,
                transport,
            };
            if layout == "package" {
                one(vault, Bundle::load(|file, n| remote.file(file, n))?)?
            } else {
                let index = Index::parse(&remote.file("index.json", MAX_INDEX)?)?;
                if let Some(expected) = expected_sha {
                    ensure!(
                        sha(&index.bytes()?) == expected,
                        "registry index SHA-256 mismatch"
                    );
                }
                index.snapshot(vault, |r| remote.release(r))?;
                index
            }
        };
        (index, provenance)
    } else {
        ensure!(
            !a.flag("online")
                && ["commit", "prefix", "mirror"]
                    .iter()
                    .all(|k| a.get(k).is_none()),
            "GitHub options require a GitHub source"
        );
        let root = location(service, source, false)?;
        (
            local(
                vault,
                &root,
                a.opt("layout").unwrap_or("auto"),
                expected_sha,
            )?,
            json!({"kind":"directory","sourceId":world::fingerprint(&root)}),
        )
    };
    if let Some(expected) = expected_sha {
        ensure!(
            sha(&snapshot.bytes()?) == expected,
            "registry index SHA-256 mismatch"
        );
    }
    vault.registry(id, &provenance, &snapshot, a)
}
