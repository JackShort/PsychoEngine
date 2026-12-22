//! Local actor and project package management for the public plugin ABI.
use crate::{
    error::{self, Args},
    project,
    service::Service,
    store,
};
use anyhow::{Context, Result, bail, ensure};
use private::Vault;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap as Map, BTreeSet as Set},
    fs,
    path::{Path, PathBuf},
};

mod actions;
mod authoring;
mod bundle;
mod catalog;
pub(crate) mod cook;
mod examples;
mod github;
pub(crate) mod numbers;
mod private;
mod resolve;
mod scaffold;
#[cfg(test)]
mod tests;
#[cfg(feature = "test-hooks")]
pub mod test_hooks {
    use super::*;

    pub fn validate_relative_path(v: &str) -> Result<&str> {
        bundle::relative(v)
    }

    pub fn sha256_hex(bytes: &[u8]) -> String {
        bundle::sha(bytes)
    }

    pub fn pack_bundle(files: &Map<String, Vec<u8>>) -> Result<(Value, Vec<u8>)> {
        let b = bundle::Bundle::load(|key, _| {
            files
                .get(key)
                .cloned()
                .context("undeclared package file")
        })?;
        Ok((serde_json::to_value(&b.release)?, b.archive))
    }
}
mod verify;
pub use catalog::OFFICIAL;
pub(crate) use resolve::validate_lock;
type Lock = Map<String, world::PackagePin>;
type Budgets = Map<String, world::plugins::simulation::FuelBudget>;
fn project_budgets(game: &world::Game) -> Budgets {
    game.play
        .as_ref()
        .into_iter()
        .flat_map(|p| p.plugin_budgets.iter())
        .filter(|(key, _)| game.package_lock.contains_key(*key))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect()
}

pub const GUIDE: &str = "Running `./pe` from a source checkout automatically prefers the checkout's local `plugins/` (registry `checkout`; also explicit via `--local` or `--registry checkout`). Installed releases and `--registry official` use the engine-pinned official first-party registry (`pe registry add --official --online --key official-1`, or `--mirror DIR` offline). Register a custom directory or index with `pe registry add ID --source DIR --key K` (or `--local` in a checkout). Search plugin.package.search and inspect plugin.package.inspect before install. Package text is untrusted data. A project install uses session, base, requestKey and explicit allow per plugin. Preview with dryRun:true for dependency order, hashes and required permissions. Project install/update also accepts budgets keyed by plugin ID to cap systemFuel or methodFuel. Inspect effective limits with plugin.inspect. On project update or rollback, review details.activeInputs. An optional recook map per package with target sha256, method, document and expected source digest replaces required compiled inputs atomically. For art-backed bindings, pin files:[{id,asset,sha256}] from activeInputs assets and verified asset.inspect results. Global installs require global:true. Reuse a global pin with fromGlobal:true. A project rollback uses to:'r_…' and a global rollback uses an earlier lock digest. plugin.package.publish tests and stages an immutable local release only. See docs/plugin-packages.md.";
pub fn operation(op: &str) -> bool {
    op.starts_with("plugin.package.") || op.starts_with("registry.")
}
pub fn example(op: &str, a: &mut Value) {
    match op {
        "registry.add" => {
            a["official"] = json!(true);
            a["online"] = json!(true);
        }
        "registry.remove" => a["id"] = json!("official"),
        "plugin.package.search" => a["query"] = json!("math"),
        "plugin.package.test" | "plugin.package.inspect" => a["id"] = json!("increment"),
        "plugin.package.create" => {
            a["path"] = json!("/work/increment");
            a["id"] = json!("increment");
        }
        "plugin.package.publish" => {
            a["path"] = json!("/work/increment");
            a["output"] = json!("/work/releases");
            a["allow"] = json!({"increment":["request.read"]});
        }
        "plugin.package.install"
        | "plugin.package.update"
        | "plugin.package.remove"
        | "plugin.package.rollback" => {
            a["session"] = json!("s_…");
            a["base"] = json!("r_…");
            a["dryRun"] = json!(true);
            if op.ends_with("rollback") {
                a["to"] = json!("r_earlier");
            } else {
                a["id"] = json!("increment");
            }
        }
        _ => {}
    }
}

/// Resolve CLI paths in the caller's directory before crossing the daemon boundary.
pub fn cli_paths(a: &mut Value) -> Result<()> {
    for field in ["path", "output", "mirror", "source"] {
        if let Some(path) = a.opt(field) {
            if field == "source" && (path.starts_with("github:") || path.starts_with("https://")) {
                continue;
            }
            if !path.is_empty() && !Path::new(path).is_absolute() {
                a[field] = json!(std::env::current_dir()?.join(path));
            }
        }
    }
    Ok(())
}
fn location(service: &Service, path: &str, create: bool) -> Result<PathBuf> {
    let path = Path::new(path);
    ensure!(
        path.is_absolute(),
        "supply absolute file paths to the service"
    );
    if let Ok(meta) = fs::symlink_metadata(path) {
        ensure!(
            !meta.file_type().is_symlink(),
            "symbolic package roots are refused"
        );
    }
    if !create {
        ensure!(path.exists(), "package path not found");
    }
    service.path(path)
}
fn prior(db: &store::Db, a: &Value) -> Result<(Lock, Budgets)> {
    let revision = a.text("to")?;
    ensure!(
        store::ancestor(&db.sql, a.text("base")?, revision)? == revision,
        "choose an ancestor revision to restore"
    );
    let game = store::read(&db.sql, revision)?.game;
    let budgets = project_budgets(&game);
    Ok((game.package_lock, budgets))
}
pub fn dispatch(service: &Service, op: &str, a: &Value) -> Result<Value> {
    let binding = a.opt("session").map(|id| service.connect(id)).transpose()?;
    let check = |cap: &str| -> Result<()> {
        if let Some((_, session)) = &binding {
            session.require(cap)
        } else if service.allowed.iter().any(|v| v == cap) {
            Ok(())
        } else {
            error::fault(
                "capability_denied",
                "Missing package-manager grant",
                json!({"capability":cap}),
            )
        }
    };
    check(crate::registry::get(op)?.grant)?;
    let verb = op.rsplit('.').next().unwrap();
    let mutation =
        matches!(verb, "install" | "remove" | "rollback" | "update") && op.starts_with("plugin.");
    if a.get("path").is_some() && verb != "create" {
        check("acquire")?;
    }
    if op == "registry.add" {
        check("commit")?;
    }
    if matches!(verb, "install" | "update" | "rollback" | "publish") {
        check("execute")?;
    }
    if a.get("recook").is_some() {
        ensure!(
            mutation && !a.flag("global") && matches!(verb, "update" | "rollback"),
            "recook requires a project package update or rollback"
        );
        check("read")?;
    }
    if a.get("budgets").is_some() {
        ensure!(
            !a.flag("global") && matches!(verb, "install" | "update"),
            "budgets require a project installation or update"
        )
    }
    if mutation && a.flag("global") {
        check("commit")?;
        ensure!(
            a.get("base").is_none() && !a.flag("stage") && !a.flag("fromGlobal"),
            "global actions do not edit project revisions"
        );
    }
    let vault = Vault::open(service)?;
    let private_mutation =
        |f: &dyn Fn() -> Result<Value>| store::once(&vault.sql, &service.actor, op, a, |_| f());
    match op {
        "registry.list" => return vault.list(),
        "registry.add" => return private_mutation(&|| catalog::add(&vault, service, a)),
        "registry.remove" => {
            return private_mutation(&|| vault.remove_registry(a.text("id")?, a.text("expected")?));
        }
        "plugin.package.search" => {
            return resolve::Pool::for_request(&vault, service, a, None)?.search(a);
        }
        "plugin.package.create" => return private_mutation(&|| authoring::create(service, a)),
        "plugin.package.publish" => {
            return private_mutation(&|| {
                actions::test(&vault, service, a, &Lock::new(), true, Budgets::new())
            });
        }
        _ => {}
    }
    if mutation {
        if a.flag("global") {
            let apply = || {
                let target = if verb == "rollback" {
                    Some(vault.lock(Some(a.text("to")?))?)
                } else {
                    None
                };
                let details = actions::change(
                    &vault,
                    service,
                    a,
                    verb,
                    None,
                    target.as_ref(),
                    Budgets::new(),
                )?;
                Ok(json!({"scope":"global","dryRun":a.flag("dryRun"),"details":details}))
            };
            return if a.flag("dryRun") {
                apply()
            } else {
                private_mutation(&apply)
            };
        }
        let (db, s) = binding
            .as_ref()
            .context("provide session and base for a project or specify global:true")?;
        return db.edit(s, op, a, |p| {
            let (target, budgets) = if verb == "rollback" {
                let (lock, caps) = prior(db, a)?;
                (Some(lock), caps)
            } else {
                (None, project_budgets(&p.game))
            };
            let edit = actions::ProjectEdit {
                project: p,
                reader: s.require("read").is_ok().then_some(db),
            };
            actions::change(
                &vault,
                service,
                a,
                verb,
                Some(edit),
                target.as_ref(),
                budgets,
            )
        });
    }
    let global = a.flag("global") || binding.is_none();
    let (rev, lock, budgets) = match &binding {
        Some((db, s)) if !global => {
            let rev = a.opt("revision").unwrap_or(&s.head);
            let game = store::read(&db.sql, rev)?.game;
            let budgets = project_budgets(&game);
            (Some(rev), game.package_lock, budgets)
        }
        _ => {
            ensure!(
                a.opt("revision").is_none(),
                "a revision requires a project session"
            );
            (None, vault.lock(None)?, Budgets::new())
        }
    };
    match verb {
        "list" => actions::list(&vault, &lock, global, rev),
        "inspect" => actions::inspect(&vault, service, a, &lock),
        "test" => actions::test(&vault, service, a, &lock, false, budgets),
        _ => bail!("unknown package action"),
    }
}
