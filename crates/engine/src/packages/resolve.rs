//! Deterministic, bounded backtracking over SemVer constraints. A project has
//! one slot per plugin ID. Existing slots stay pinned unless explicitly updated.
use super::*;
use bundle::{Bundle, Release, checksum, name, requirement};
use semver::{Version, VersionReq};
use world::PackageSource;

pub fn origin(release: &Release, snapshot: Option<(&Value, &str)>) -> Result<PackageSource> {
    let mut out = PackageSource {
        kind: "archive".into(),
        identity: release.sha256.clone(),
        index: None,
        commit: None,
        engine: release.engine.clone(),
        abi: release.abi,
        targets: release.targets.iter().cloned().collect(),
    };
    if let Some((meta, digest)) = snapshot {
        out.index = Some(checksum(digest)?.into());
        match meta.text("kind")? {
            "directory" => {
                // A mirror in a different directory represents the same snapshot.
                out.kind = "snapshot".into();
                out.identity = digest.into();
            }
            "github" => {
                out.kind = if meta.flag("mirror") {
                    "githubMirror"
                } else {
                    "github"
                }
                .into();
                out.commit = Some(github::commit(meta.text("commit")?)?.into());
                // Bind to a repository and prefix without publishing private names.
                let parts = (
                    "github.com",
                    meta.text("repository")?.to_ascii_lowercase(),
                    meta.opt("prefix").unwrap_or(""),
                    meta.text("layout")?,
                );
                out.identity = bundle::sha(&serde_json::to_vec(&parts)?);
            }
            _ => bail!("unknown registry source"),
        }
    }
    ensure!(out.valid(&release.sha256), "invalid package source");
    Ok(out)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub registry: String,
    pub release: Release,
    pub source: Option<PackageSource>,
}
impl Candidate {
    pub fn open(&self, vault: &Vault) -> Result<Bundle> {
        let bundle = vault.load(&self.release.sha256)?;
        ensure!(
            bundle.release == self.release,
            "registry and archive disagree for {}",
            self.release.id
        );
        Ok(bundle)
    }
    pub fn summary(&self) -> Value {
        let mut out = json!(self.release);
        out["registry"] = json!(self.registry);
        out["source"] = json!(self.source);
        out["compatible"] = json!(self.release.compatible());
        out
    }
}
#[derive(Default)]
pub struct Pool {
    items: Map<String, Vec<Candidate>>,
}
pub type Picks = Map<String, Candidate>;
#[derive(Default)]
pub struct Request {
    pub roots: Map<String, String>,
    pub change: Set<String>,
    pub exact: Map<String, String>,
    pub origins: Map<String, String>,
    pub previous: Lock,
}
impl Request {
    pub fn installed(lock: Lock) -> Self {
        let roots = lock
            .iter()
            .filter_map(|(id, pin)| pin.request.as_ref().map(|v| (id.clone(), v.clone())))
            .collect();
        Self {
            roots,
            previous: lock,
            ..Default::default()
        }
    }
    pub fn pinned(lock: &Lock) -> Self {
        let mut req = Self::installed(lock.clone());
        for (id, pin) in lock {
            req.force(id, &pin.sha256, &pin.registry)
                .expect("unique lock entry");
        }
        req
    }
    pub fn force(&mut self, id: &str, sha: &str, registry: &str) -> Result<()> {
        if let Some(previous) = self.exact.insert(id.to_owned(), sha.to_owned()) {
            ensure!(previous == sha, "conflicting pin for {id}");
        }
        if let Some(previous) = self.origins.insert(id.to_owned(), registry.to_owned()) {
            ensure!(previous == registry, "conflicting source for {id}");
        }
        Ok(())
    }
    pub fn permit_updates(&mut self, id: &str) {
        if self.change.insert(id.to_owned())
            && let Some(pin) = self.previous.get(id)
        {
            for key in pin.dependencies.keys().cloned().collect::<Vec<_>>() {
                self.permit_updates(&key)
            }
        }
    }
}
pub struct Plan {
    pub picks: Picks,
    pub order: Vec<String>,
}
impl Plan {
    pub fn summary(&self) -> Value {
        json!({"order":self.order,"releases":self.order.iter().map(|id|self.picks[id].summary()).collect::<Vec<_>>()})
    }
}
pub fn matching(v: &str, req: &str) -> Result<bool> {
    Ok(requirement(req)?.matches(&Version::parse(v)?))
}
pub fn validate_lock(lock: &Lock) -> Result<()> {
    ensure!(
        lock.len() <= world::plugins::MAX_PLUGINS,
        "plugin count limit exceeded"
    );
    for (id, pin) in lock {
        name(id)?;
        name(&pin.registry)?;
        checksum(&pin.sha256)?;
        if let Some(source) = &pin.source {
            ensure!(
                source.valid(&pin.sha256) && matching(crate::VERSION, &source.engine)?,
                "incompatible engine {} or invalid source for {id} ({})",
                crate::VERSION,
                source.engine
            );
        }
        if let Some(range) = &pin.request {
            ensure!(
                matching(&pin.version, range)?,
                "pinned {id} does not satisfy {range}"
            );
        }
        for (dep, range) in &pin.dependencies {
            let version = &lock
                .get(dep)
                .with_context(|| format!("missing pinned dependency {dep}"))?
                .version;
            ensure!(
                matching(version, range)?,
                "{id} requires {dep}@{range}, pinned {version}"
            );
        }
    }
    Ok(())
}
pub fn closure(lock: &Lock, id: &str) -> Result<Lock> {
    validate_lock(lock)?;
    let mut out = Lock::new();
    let mut pending = vec![id.to_owned()];
    while let Some(id) = pending.pop() {
        if out.contains_key(&id) {
            continue;
        }
        let pin = lock
            .get(&id)
            .with_context(|| format!("{id} is not installed"))?;
        pending.extend(pin.dependencies.keys().cloned());
        out.insert(id, pin.clone());
    }
    Ok(out)
}
impl Pool {
    pub fn for_request(
        vault: &Vault,
        service: &Service,
        a: &Value,
        carry: Option<&Lock>,
    ) -> Result<Self> {
        let checkout = catalog::checkout_root(service);
        Self::for_request_in(vault, a, carry, checkout.as_deref())
    }
    pub(crate) fn for_request_in(
        vault: &Vault,
        a: &Value,
        carry: Option<&Lock>,
        checkout: Option<&Path>,
    ) -> Result<Self> {
        let mut p = Self::default();
        if let Some(lock) = carry {
            p.carry(vault, lock)?;
        }
        let want_local = a.flag("local");
        let explicit = a.opt("registry");
        if want_local {
            ensure!(
                explicit.is_none_or(|r| r == catalog::CHECKOUT_ID),
                "omit registry or specify registry:'checkout' with local:true"
            );
            let root = checkout
                .context("local:true requires running from a PsychoEngine source checkout")?;
            let (meta, digest, index) = catalog::checkout_snapshot_from(vault, root)?;
            p.insert_checkout(&meta, &digest, index)?;
            return Ok(p);
        }
        if explicit == Some(catalog::CHECKOUT_ID) {
            if let Some(root) = checkout {
                let (meta, digest, index) = catalog::checkout_snapshot_from(vault, root)?;
                p.insert_checkout(&meta, &digest, index)?;
                return Ok(p);
            }
            if let Some((meta, digest, index)) = vault.read_registry(catalog::CHECKOUT_ID)? {
                p.insert_registry(catalog::CHECKOUT_ID, &meta, &digest, index)?;
                return Ok(p);
            }
            bail!("checkout registry requires running from a PsychoEngine source checkout");
        }
        if let Some(only) = explicit {
            let key = name(only)?;
            let (meta, digest, index) = vault
                .read_registry(key)?
                .with_context(|| format!("unknown registry {key}"))?;
            p.insert_registry(key, &meta, &digest, index)?;
            return Ok(p);
        }
        // In a source checkout without custom user registries (only empty / official / checkout),
        // auto-prefer local checkout plugins so `./pe plugin install <id>` and `update` pick
        // local checkout versions without manual paths or hitting an older GitHub commit.
        // Passing `--registry official` still selects the exact pinned GitHub snapshot.
        let names = vault.names()?;
        let only_default_registries = names
            .iter()
            .all(|n| n == catalog::OFFICIAL.id || n == catalog::CHECKOUT_ID);
        if only_default_registries && let Some(root) = checkout {
            let (meta, digest, index) = catalog::checkout_snapshot_from(vault, root)?;
            let checkout_ids: Set<String> =
                index.packages.iter().map(|r| r.id.clone()).collect();
            p.insert_checkout(&meta, &digest, index)?;
            if names.iter().any(|n| n == catalog::OFFICIAL.id)
                && let Some((ometa, odigest, oindex)) = vault.read_registry(catalog::OFFICIAL.id)?
            {
                for r in oindex.packages {
                    let pinned_to_official = carry.is_some_and(|lock| {
                        lock.get(&r.id)
                            .is_some_and(|pin| pin.registry == catalog::OFFICIAL.id)
                    });
                    if !checkout_ids.contains(&r.id) || pinned_to_official {
                        let source = origin(&r, Some((&ometa, &odigest)))?;
                        p.insert(catalog::OFFICIAL.id, r, Some(source), false)?;
                    }
                }
            }
            return Ok(p);
        }
        for id in names {
            let (meta, digest, index) = vault
                .read_registry(&id)?
                .with_context(|| format!("unknown registry {id}"))?;
            p.insert_registry(&id, &meta, &digest, index)?;
        }
        Ok(p)
    }
    fn insert_registry(
        &mut self,
        id: &str,
        meta: &Value,
        digest: &str,
        index: catalog::Index,
    ) -> Result<()> {
        for r in index.packages {
            let source = origin(&r, Some((meta, digest)))?;
            self.insert(id, r, Some(source), false)?;
        }
        Ok(())
    }
    fn insert_checkout(
        &mut self,
        meta: &Value,
        digest: &str,
        index: catalog::Index,
    ) -> Result<()> {
        for r in index.packages {
            let source = origin(&r, Some((meta, digest)))?;
            let pinned_diff = self.items.get(&r.id).is_some_and(|list| {
                list.iter().any(|v| {
                    v.registry == catalog::CHECKOUT_ID
                        && v.release.version == r.version
                        && v.release != r
                })
            });
            if pinned_diff {
                continue;
            }
            self.insert(catalog::CHECKOUT_ID, r, Some(source), false)?;
        }
        Ok(())
    }
    pub fn add(&mut self, registry: &str, r: Release) -> Result<()> {
        let source = origin(&r, None)?;
        self.insert(registry, r, Some(source), false)
    }
    fn insert(
        &mut self,
        registry: &str,
        r: Release,
        source: Option<PackageSource>,
        pinned: bool,
    ) -> Result<()> {
        let versions = self.items.entry(r.id.clone()).or_default();
        if let Some(old) = versions
            .iter_mut()
            .find(|v| v.registry == registry && v.release.version == r.version)
        {
            ensure!(
                old.release == r,
                "immutable release {}@{} changed in {registry}",
                r.id,
                r.version
            );
            // Preserve the original source across index refreshes and detached rollback.
            if pinned {
                old.source = source;
            }
            return Ok(());
        }
        versions.push(Candidate {
            registry: registry.to_string(),
            release: r,
            source,
        });
        versions.sort_by(|a, b| {
            Version::parse(&b.release.version)
                .unwrap()
                .cmp(&Version::parse(&a.release.version).unwrap())
                .then(a.registry.cmp(&b.registry))
        });
        Ok(())
    }
    pub fn carry(&mut self, vault: &Vault, lock: &Lock) -> Result<()> {
        validate_lock(lock)?;
        for (id, pin) in lock {
            let b = vault.load(&pin.sha256)?;
            ensure!(
                &b.release.id == id
                    && b.release.version == pin.version
                    && b.release.dependencies == pin.dependencies
                    && b.release.permissions == pin.permissions,
                "package lock drift for {id}"
            );
            if let Some(src) = &pin.source {
                ensure!(
                    src.engine == b.release.engine
                        && src.abi == b.release.abi
                        && src.targets == b.release.targets.iter().cloned().collect(),
                    "source constraint drift for {id}"
                );
            }
            self.insert(&pin.registry, b.release, pin.source.clone(), true)?;
        }
        Ok(())
    }
    pub fn search(&self, a: &Value) -> Result<Value> {
        let query = a.opt("query").unwrap_or("").to_lowercase();
        let terms = query.split_whitespace().collect::<Vec<_>>();
        let mut items = Vec::new();
        for entry in self.items.values().flatten() {
            let r = &entry.release;
            if a.get("compatible").is_some() && a.flag("compatible") != r.compatible() {
                continue;
            }
            let data = entry.summary();
            let haystack = data.to_string().to_lowercase();
            if terms.iter().all(|t| haystack.contains(t)) {
                items.push(data)
            }
        }
        let key = world::fingerprint(&items);
        crate::error::page(items, &key, a)
    }
    pub fn find(&self, id: &str, range: &str, sha: Option<&str>) -> Result<&Candidate> {
        let range = requirement(range)?;
        let mut it = self.items.get(id).into_iter().flatten().filter(|p| {
            range.matches(&Version::parse(&p.release.version).unwrap())
                && sha.is_none_or(|s| p.release.sha256 == s)
        });
        let best = it
            .next()
            .with_context(|| format!("missing release for {id}@{range}"))?;
        ensure!(
            !it.any(|x| x.registry != best.registry),
            "multiple sources for {id}. Specify registry"
        );
        Ok(best)
    }

    pub fn solve(&self, request: &Request) -> Result<Plan> {
        let mut budget = 4096;
        let mut last = String::from("no compatible package set");
        let mut picks = Map::new();
        let order = self
            .visit(request, &mut picks, &mut budget, &mut last)?
            .with_context(|| format!("dependency resolution failed: {last}"))?;
        for (id, sha) in &request.exact {
            ensure!(
                picks.get(id).is_some_and(|p| p.release.sha256 == *sha),
                "unresolved integrity pin for {id}"
            );
        }
        Ok(Plan { picks, order })
    }
    fn visit(
        &self,
        req: &Request,
        picks: &mut Picks,
        budget: &mut usize,
        last: &mut String,
    ) -> Result<Option<Vec<String>>> {
        ensure!(
            *budget > 0,
            "dependency solver budget exceeded. Narrow the version ranges"
        );
        *budget -= 1;
        let mut needed = Map::<String, Vec<VersionReq>>::new();
        for (id, range) in req
            .roots
            .iter()
            .chain(picks.values().flat_map(|v| v.release.dependencies.iter()))
        {
            needed
                .entry(id.clone())
                .or_default()
                .push(requirement(range)?);
        }
        if needed.len() > world::plugins::MAX_PLUGINS {
            *last = "too many packages for one runtime".into();
            return Ok(None);
        }
        for (id, selected) in picks.iter() {
            let version = Version::parse(&selected.release.version)?;
            if !needed[id].iter().all(|r| r.matches(&version)) {
                *last = format!("inconsistent requirements for {id} at {version}");
                return Ok(None);
            }
        }
        let Some((id, ranges)) = needed.iter().find(|(id, _)| !picks.contains_key(*id)) else {
            let mut order = Vec::new();
            while order.len() < picks.len() {
                let next = picks.iter().find(|(id, p)| {
                    !order.contains(id) && p.release.dependencies.keys().all(|d| order.contains(&d))
                });
                if let Some((id, _)) = next {
                    order.push(id)
                } else {
                    *last = "dependency cycle".into();
                    return Ok(None);
                }
            }
            return Ok(Some(order.into_iter().cloned().collect()));
        };
        let old = req.previous.get(id);
        let origin = req.origins.get(id).or_else(|| old.map(|p| &p.registry));
        let mut choices = Vec::new();
        for pick in self.items.get(id).into_iter().flatten() {
            let r = &pick.release;
            if !r.compatible()
                || origin.is_some_and(|s| *s != pick.registry)
                || req.exact.get(id).is_some_and(|d| *d != r.sha256)
            {
                continue;
            }
            let v = Version::parse(&r.version)?;
            if let Some(pin) = old {
                if let (Some(before), Some(after)) = (&pin.source, &pick.source)
                    && (before.kind.starts_with("github") || after.kind.starts_with("github"))
                    && before.identity != after.identity
                {
                    *last = format!("repository identity changed for {id}");
                    continue;
                }
                if !req.change.contains(id) && pin.sha256 != r.sha256 {
                    continue;
                }
                if v < Version::parse(&pin.version)? {
                    continue;
                }
            }
            if ranges.iter().all(|c| c.matches(&v)) {
                choices.push(pick)
            }
        }
        if choices.is_empty() {
            *last = format!(
                "no compatible {id} matching {}. Check engine {}, source, SHA-256 and version locks",
                ranges
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" AND "),
                crate::VERSION
            );
            return Ok(None);
        }
        if choices.iter().any(|p| p.registry != choices[0].registry) {
            *last = format!("multiple sources for {id}. Specify registry");
            return Ok(None);
        }
        for selected in choices {
            picks.insert(id.clone(), selected.clone());
            if let Some(order) = self.visit(req, picks, budget, last)? {
                return Ok(Some(order));
            }
            picks.remove(id);
        }
        Ok(None)
    }
}
