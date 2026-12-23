//! Preserve a replacement's immutable input graph without changing the donor.
//! Only the branch containing the overwritten ID needs private source aliases.
use super::*;

#[derive(Default)]
pub(super) struct Archive {
    pub sources: BTreeMap<String, Asset>,
    pub mapping: BTreeMap<String, String>,
    pub inactive: Vec<String>,
}

fn archive_id(key: &str, record: &Asset) -> String {
    // Keep distinct source IDs distinct, even if their cooked bytes and
    // grants are identical. The full record digest is independently verifiable.
    format!(
        "archive.{}.{}",
        &world::digest(key.as_bytes())[..16],
        world::fingerprint(record)
    )
}

fn archive_hash(name: &str) -> Option<&str> {
    let (source, hash) = name.strip_prefix("archive.")?.split_once('.')?;
    (source.len() == 16
        && hash.len() == 64
        && source
            .bytes()
            .chain(hash.bytes())
            .all(|c| c.is_ascii_hexdigit()))
    .then_some(hash)
}

fn check_pin(name: &str, parent: &str, pin: &Value, upstream: &Asset) -> Result<()> {
    ensure!(
        pin["digest"] == upstream.digest
            && pin["author"] == upstream.author
            && pin["license"] == upstream.license
            && pin["distribute"] == upstream.distribute,
        "{name} has a stale source pin or grant for {parent}"
    );
    Ok(())
}

// A source ID can also be an automatically chosen display title. Retain
// that title on the derivative while checking all underlying credit grants.
fn local_grants(settings: &Value) -> Result<BTreeSet<(&str, &str, &str)>> {
    let Some(rows) = settings.get("localCredits") else {
        return Ok(BTreeSet::new());
    };
    rows.as_array()
        .context("invalid local credits")?
        .iter()
        .map(|credit| {
            Ok((
                credit.text("digest")?,
                credit.text("author")?,
                credit.text("license")?,
            ))
        })
        .collect()
}

fn pins<'a>(p: &Project, name: &str, record: &'a Asset) -> Result<Vec<&'a str>> {
    let mut inputs = Inputs::default();
    let mut parents = vec![];
    let Some(list) = record.settings.get("inputs") else {
        ensure!(
            record.settings.get("origins").is_none(),
            "{name} is missing its source pins"
        );
        return Ok(parents);
    };
    let list = list
        .as_array()
        .filter(|a| !a.is_empty())
        .context("invalid model source pins")?;
    for pin in list {
        if pin["kind"] == "inline" {
            ensure!(
                inputs.inline.is_none()
                    && pin.get("id").is_none()
                    && pin.text("digest")?.len() == 64
                    && pin.text("digest")?.bytes().all(|b| b.is_ascii_hexdigit()),
                "{name} has an invalid inline pin"
            );
            inputs.inline = Some((
                pin.text("author")?.into(),
                pin.text("license")?.into(),
                pin["distribute"]
                    .as_bool()
                    .context("invalid inline grant")?,
                pin.text("digest")?.into(),
            ));
        } else {
            ensure!(
                pin.get("kind").is_none(),
                "{name} has an unknown source kind"
            );
            let parent = pin.text("id")?;
            ensure!(
                !inputs.ids.contains(parent),
                "{name} repeats its source {parent}"
            );
            let upstream = inputs.read(p, parent)?;
            check_pin(name, parent, pin, upstream)?;
            parents.push(parent);
        }
    }
    // Inherited origins and permissions must agree with the pinned inputs.
    let mut inherited = json!({});
    let (author, license, distribute) = inputs.record(p, &mut inherited)?;
    ensure!(
        record.author == author
            && record.license == license
            && (!record.distribute || distribute)
            && local_grants(&inherited)? == local_grants(&record.settings)?
            && inherited["origins"] == record.settings["origins"]
            && inherited["provenance"] == record.settings["provenance"],
        "{name} has inconsistent attribution or a widened distribution grant"
    );
    Ok(parents)
}

/// Iterative post-order. Shared ancestors are legal. No recursive stack growth
/// even at the project limit, and only one visit per actual source.
fn ancestry<'a>(p: &'a Project, roots: Vec<&'a str>) -> Result<Vec<&'a str>> {
    let mut pending: Vec<_> = roots.into_iter().map(|s| (s, false)).collect();
    let (mut visiting, mut done, mut ordered) = (BTreeSet::new(), BTreeSet::new(), vec![]);
    while let Some((name, exit)) = pending.pop() {
        if exit {
            visiting.remove(name);
            done.insert(name);
            ordered.push(name);
        } else if !done.contains(name) {
            ensure!(visiting.insert(name), "cyclic source graph at {name}");
            pending.push((name, true));
            let record = p
                .assets
                .get(name)
                .with_context(|| format!("missing model source {name}"))?;
            pending.extend(pins(p, name, record)?.into_iter().map(|s| (s, false)));
        }
    }
    Ok(ordered)
}

/// Called by the shared project validator. Check the final tree, not the
/// sequence of edits, so a clean revert or removing an unused archive works.
pub(crate) fn validate_preserved(p: &Project) -> Result<()> {
    validate_graph(p, None)
}

fn validate_graph<'a>(p: &'a Project, replacement: Option<&'a str>) -> Result<()> {
    let mut roots: Vec<_> = replacement.into_iter().collect();
    for (name, asset) in &p.assets {
        if let Some(expected) = archive_hash(name) {
            ensure!(
                model(asset) && world::fingerprint(asset) == expected,
                "Preserved source {name} changed"
            );
            roots.push(name);
        }
        for pin in asset.settings["inputs"].as_array().into_iter().flatten() {
            if let Some(parent) = pin.opt("id").filter(|id| archive_hash(id).is_some()) {
                let original = p
                    .assets
                    .get(parent)
                    .with_context(|| format!("Missing preserved source {parent} for {name}"))?;
                check_pin(name, parent, pin, original)?;
            }
        }
    }
    if !roots.is_empty() {
        for (name, asset) in &p.assets {
            if model(asset)
                && asset.settings.get("inputs").is_some()
                && !assets::users(p, name).is_empty()
            {
                roots.push(name);
            }
        }
        ancestry(p, roots)?;
    }
    Ok(())
}

fn redirect(record: &mut Asset, ids: &BTreeMap<String, String>) -> bool {
    let mut changed = false;
    for pin in record
        .settings
        .get_mut("inputs")
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
    {
        let Some(next) = pin["id"].as_str().and_then(|name| ids.get(name)) else {
            continue;
        };
        pin["id"] = json!(next);
        changed = true;
    }
    if let Some(recipe) = record.settings.get_mut("character") {
        let rewrite = |field: &mut Value| {
            if let Some(next) = field.as_str().and_then(|name| ids.get(name)) {
                *field = json!(next);
            }
        };
        if let Some(body) = recipe.get_mut("body") {
            rewrite(body);
        }
        if let Some(parts) = recipe.get_mut("parts").and_then(Value::as_object_mut) {
            for part in parts.values_mut() {
                if let Some(asset) = part.pointer_mut("/choice/asset") {
                    rewrite(asset);
                }
            }
        }
    }
    changed
}

impl Archive {
    pub(super) fn stage(
        &mut self,
        root: &DiskPath,
        p: &Project,
        preview: &mut Project,
        a: &Value,
        record: &mut Asset,
    ) -> Result<()> {
        let key = a.text("id")?;
        let donor = a.text("replacement")?;
        let current = &p.assets[key];
        ensure!(
            archive_hash(key).is_none(),
            "Preserved source {key} cannot be replaced"
        );
        let signature =
            world::fingerprint(&(key, donor, a.opt("mode").unwrap_or("all"), &p.assets[donor]));
        // Repeating an identical replacement must not create a history chain.
        // Its original donor may now pin the previous live generation.
        if current.settings["replacementBinding"] == signature
            && current.digest == record.digest
            && (!current.distribute || record.distribute)
        {
            *record = current.clone();
        }
        for name in ancestry(p, pins(p, "replacement", record)?)? {
            // The proposal already checked both endpoint models. An
            // inactive upstream asset can still have missing cooked data.
            if name != key && name != donor {
                assets::bytes(root, &p.assets[name])
                    .with_context(|| format!("Could not verify model source {name}"))?;
            }
            let mut source = p.assets[name].clone();
            let renamed = redirect(&mut source, &self.mapping);
            if name != key && !renamed {
                continue;
            }
            ensure!(model(&source), "Cannot preserve a non-model source {name}");
            let alias = archive_id(name, &source);
            if let Some(previous) = preview.assets.get(&alias) {
                ensure!(previous == &source, "Conflicting preserved source {alias}");
            } else {
                preview.assets.insert(alias.clone(), source.clone());
                self.sources.insert(alias.clone(), source);
            }
            self.mapping.insert(name.into(), alias);
        }
        if redirect(record, &self.mapping) {
            record.settings["replacementBinding"] = json!(signature);
        }
        preview.assets.insert(key.into(), record.clone());
        // The donor, other records and scene bindings stay untouched. A staged
        // donor may now refer to an older generation. Never let that happen to
        // an active asset, including its transitive inactive parents.
        validate_graph(preview, Some(key))?;
        let mut users: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (name, asset) in &p.assets {
            if name == key || !model(asset) {
                continue;
            }
            for parent in asset.settings["inputs"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|pin| pin.opt("id"))
            {
                users.entry(parent).or_default().push(name);
            }
        }
        let mut queue: Vec<_> = users
            .get(key)
            .into_iter()
            .flatten()
            .copied()
            .filter(|name| pins(preview, name, &p.assets[*name]).is_err())
            .collect();
        let mut stale = BTreeSet::new();
        while let Some(name) = queue.pop() {
            if stale.insert(name) {
                queue.extend(users.get(name).into_iter().flatten().copied());
            }
        }
        self.inactive = stale.into_iter().map(String::from).collect();
        Ok(())
    }
}
