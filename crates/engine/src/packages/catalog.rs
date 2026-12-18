//! Registry snapshots materialize verified per-plugin releases. Installs and
//! builds read only the pinned local content store, including for private repos.
use super::*;
use bundle::{
    Bundle, MAX_ARCHIVE, MAX_INDEX, MAX_REGISTRY, MAX_RELEASES, Release, name, read, relative, sha,
};
use github::{Gh, Remote};
use serde::{Deserialize, Serialize};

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
fn local(vault: &Vault, root: &Path, layout: &str) -> Result<Index> {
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
    let id = name(a.text("id")?)?;
    ensure!(id != "local", "local is reserved for direct packages");
    let source = a.text("source")?;
    let (snapshot, provenance) = if source.starts_with("github:") || source.starts_with("https://")
    {
        let repo = github::repository(source)?;
        let commit = github::commit(a.text("commit")?)?;
        let layout = a.opt("layout").unwrap_or("index");
        let prefix = a.opt("prefix").unwrap_or("");
        if !prefix.is_empty() {
            relative(prefix)?;
        }
        ensure!(
            matches!(layout, "package" | "index"),
            "GitHub registries require an index or a single package at a pinned commit"
        );
        ensure!(
            a.flag("online") != a.get("mirror").is_some(),
            "choose an explicit local mirror or online:true"
        );
        let index = if let Some(path) = a.opt("mirror") {
            let root = location(service, path, false)?;
            let base = if prefix.is_empty() {
                root
            } else {
                project::local(&root, prefix)?
            };
            local(vault, &base, layout)?
        } else {
            let transport = Gh::default();
            let remote = Remote {
                repo: &repo,
                commit,
                prefix,
                transport: &transport,
            };
            if layout == "package" {
                one(vault, Bundle::load(|file, n| remote.file(file, n))?)?
            } else {
                let index = Index::parse(&remote.file("index.json", MAX_INDEX)?)?;
                index.snapshot(vault, |r| remote.release(r))?;
                index
            }
        };
        (
            index,
            json!({"kind":"github","repository":repo,"commit":commit,"prefix":prefix,"layout":layout,"mirror":a.get("mirror").is_some()}),
        )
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
            local(vault, &root, a.opt("layout").unwrap_or("auto"))?,
            json!({"kind":"directory","sourceId":world::fingerprint(&root)}),
        )
    };
    if let Some(expected) = a.opt("sha256") {
        ensure!(
            sha(&snapshot.bytes()?) == expected,
            "registry index SHA-256 mismatch"
        );
    }
    vault.registry(id, &provenance, &snapshot, a)
}
