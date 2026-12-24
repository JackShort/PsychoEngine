//! Project-local engine builds. Only an explicit invocation of the operator's
//! CLI may compile local source. Project data and registry metadata never
//! select an executable, build script or compiler.
use anyhow::{Context, Result, bail, ensure};
use engine::{
    error::Args,
    pack,
    project::{self, json_file, save_json},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap as Map,
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
mod build;
mod qualify;
mod remap;
mod source;
#[cfg(test)]
mod tests;
use source::{Files, sha, sha_file, tree};
const SCHEMA: u32 = 1;

fn now() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}
fn path(root: &Path, s: &str) -> Result<PathBuf> {
    project::local(root, s)
}
/// Characters of a fork's path on Windows. The files of its build add about a hundred.
const LONGEST: usize = 150;
fn fits_windows(dir: &Path) -> bool {
    dir.to_string_lossy().encode_utf16().count() <= LONGEST
}
fn check_cache(root: &Path) -> Result<()> {
    let dir = path(root, "cache")?;
    ensure!(!dir.try_exists()? || dir.is_dir(), "invalid fork cache");
    Ok(())
}
fn read(root: &Path, s: &str) -> Result<Value> {
    json_file(path(root, s)?)
}
fn seal(v: &impl Serialize) -> Result<String> {
    Ok(sha(&serde_json::to_vec(v)?))
}
fn token(id: &str) -> Result<&str> {
    ensure!(
        id.len() == 64 && id.bytes().all(|c| c.is_ascii_hexdigit()),
        "use a full SHA-256 revision from fork status"
    );
    Ok(id)
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Baseline {
    schema: u32,
    source: String,
    project: String,
    project_name: String,
    lock: String,
    engine: String,
    host_api: u32,
    save_schema: u32,
    plugin_lock: String,
    routes: Vec<String>,
    created_ms: u128,
}
struct Workspace {
    dir: PathBuf,
    base: Baseline,
}
impl Workspace {
    fn init(args: &Value) -> Result<Value> {
        let home = crate::project::canonical(pack::root())?;
        let project = crate::project::canonical(args.text("project")?)?;
        let dir = PathBuf::from(args.text("path")?);
        ensure!(
            dir.is_absolute() && !dir.exists(),
            "choose a new absolute fork path"
        );
        ensure!(
            !cfg!(windows) || fits_windows(&dir),
            "the fork path has more than {LONGEST} characters, and the linker of Windows opens no file whose whole path reaches 260; choose a shorter one"
        );
        let parent = crate::project::canonical(dir.parent().context("expected parent folder")?)?;
        ensure!(
            !parent.starts_with(&project)
                && (!parent.starts_with(&home) || parent.starts_with(home.join("target"))),
            "fork outside the project, and outside the core tree or under its target folder"
        );
        let game = project::read(&project)?;
        project::compile(&game)?;
        let code = source::engine(&home)?;
        let inputs = source::game(&project, &game)?;
        fs::create_dir(&dir)?;
        let base = Baseline {
            schema: SCHEMA,
            source: seal(&code)?,
            project: seal(&inputs)?,
            project_name: game.game.id.clone(),
            lock: code["Cargo.lock"].clone(),
            engine: engine::VERSION.to_string(),
            host_api: world::ENGINE_API,
            save_schema: game.game.schema,
            plugin_lock: seal(&game.game.plugin_configs)?,
            routes: game.routes.keys().cloned().collect(),
            created_ms: now(),
        };
        source::copy(&home, &dir.join("upstream"), &code)?;
        source::copy(&dir.join("upstream"), &dir.join("edit"), &code)?;
        source::copy(&project, &dir.join("project"), &inputs)?;
        save_json(dir.join("baseline.json"), &base)?;
        // Leave the build cache to Cargo, which marks directories it creates
        // with CACHEDIR.TAG and can safely reclaim them after verification.
        for field in ["revisions", "comparisons", "sessions", "logs"] {
            fs::create_dir(dir.join(field))?;
        }
        let work = Self { dir, base };
        work.verify_base()?;
        work.status()
    }
    fn open(args: &Value) -> Result<Self> {
        let dir = crate::project::canonical(args.text("path")?)?;
        let base: Baseline = json_file(path(&dir, "baseline.json")?)?;
        ensure!(base.schema == SCHEMA, "unsupported fork workspace");
        for k in [
            "upstream",
            "edit",
            "project",
            "revisions",
            "logs",
            "comparisons",
            "sessions",
        ] {
            ensure!(path(&dir, k)?.is_dir(), "missing fork directory {k}");
        }
        check_cache(&dir)?;
        Ok(Self { dir, base })
    }
    fn verify_base(&self) -> Result<()> {
        ensure!(
            seal(&tree(&self.dir.join("upstream"))?)? == self.base.source,
            "pinned upstream snapshot changed"
        );
        ensure!(
            seal(&tree(&self.dir.join("project"))?)? == self.base.project,
            "pinned game, asset or lock changed"
        );
        Ok(())
    }
    fn status(&self) -> Result<Value> {
        self.verify_base()?;
        let a = tree(&self.dir.join("upstream"))?;
        let b = tree(&self.dir.join("edit"))?;
        let mut revisions = vec![];
        for entry in fs::read_dir(self.dir.join("revisions"))? {
            let name = entry?.file_name().to_string_lossy().to_string();
            if token(&name).is_ok() {
                revisions.push(name);
            }
        }
        revisions.sort();
        let pin = self.pin_state()?;
        let active = pin.opt("active").map(|id| self.location(id)).transpose()?;
        Ok(
            json!({"path":self.dir,"baseline":self.base,"candidate":seal(&b)?,
            "patch":source::changes(&a,&b),"source":self.dir.join("edit"),"revisions":revisions,
            "pin":pin,"active":active,"isolation":"project-copy","native":"operator-trusted"}),
        )
    }
    fn revision(&self, id: &str) -> Result<PathBuf> {
        path(&self.dir, &format!("revisions/{}", token(id)?))
    }
    fn location(&self, id: &str) -> Result<Value> {
        let rev = self.revision(id)?;
        let manifest = self.verify(id)?;
        Ok(
            json!({"id":id,"source":manifest["source"],"projectHash":self.base.project,"pluginLock":self.base.plugin_lock,
            "executable":rev.join("home").join(build::HOST),"home":rev.join("home"),
            "project":rev.join("game"),"export":rev.join("game/dist/web"),
            "state":self.dir.join("sessions").join(id),"build":manifest["build"],
            "saveSchema":manifest["saveSchema"],"runtime":manifest["runtime"]}),
        )
    }
    fn pin_state(&self) -> Result<Value> {
        let pin = path(&self.dir, "engine.lock")?;
        if !pin.exists() {
            return Ok(json!({"schema":SCHEMA,"generation":0,"active":null,"history":[]}));
        }
        let v: Value = json_file(pin)?;
        ensure!(
            v["schema"] == SCHEMA && v["history"].is_array() && v["generation"].is_u64(),
            "invalid engine.lock"
        );
        Ok(v)
    }
    /// A single atomic file commits the engine, immutable game snapshot,
    /// save schema, plugin lock and validated export as one selection.
    fn select(&self, args: &Value, rollback: bool) -> Result<Value> {
        self.verify_base()?;
        let mut state = self.pin_state()?;
        let generation = state["generation"]
            .as_u64()
            .context("pin generation required")?;
        let expected: u64 = if let Some(text) = args.opt("generation") {
            text.parse()?
        } else {
            args["generation"]
                .as_u64()
                .context("expected current generation")?
        };
        ensure!(
            generation == expected,
            "stale pin generation, inspect fork status"
        );
        let current = state.opt("active").map(str::to_string);
        let target = if rollback {
            state["history"]
                .as_array_mut()
                .unwrap()
                .pop()
                .and_then(|s| s.as_str().map(str::to_string))
                .context("no earlier selection")?
        } else {
            let id = token(args.text("id")?)?;
            let report = self.qualification(args.text("proof")?)?;
            ensure!(
                report["eligible"] == true && report["candidate"] == id,
                "comparison has not qualified this revision"
            );
            if let Some(ref prev) = current {
                ensure!(
                    prev != id && report["reference"] == *prev,
                    "compare against active revision"
                );
                state["history"].as_array_mut().unwrap().push(json!(prev));
            } else {
                ensure!(
                    report["reference"] == id && self.verify(id)?["source"] == self.base.source,
                    "qualify and pin the unchanged upstream first"
                );
            }
            id.to_string()
        };
        let active = self.location(&target)?;
        state["generation"] = json!(generation.checked_add(1).context("pin overflow")?);
        state["active"] = json!(target);
        state["previous"] = json!(current);
        state["project"] = json!(self.base.project);
        state["pluginLock"] = json!(self.base.plugin_lock);
        state["saveSchema"] = active["saveSchema"].clone();
        state["build"] = active["build"].clone();
        state["selectedMs"] = json!(now());
        state["reason"] = json!(if rollback { "rollback" } else { "pin" });
        state["proof"] = json!(args.opt("proof"));
        save_json(path(&self.dir, "engine.lock")?, &state)?;
        Ok(json!({"pin":state,"active":active}))
    }
}

pub fn execute(op: &str, args: &Value) -> Result<Value> {
    if op == "fork.init" {
        return Workspace::init(args);
    }
    let ws = Workspace::open(args)?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path(&ws.dir, ".writer")?)?;
    if !matches!(op, "fork.status" | "fork.verify") {
        file.try_lock()
            .context("another operation holds the fork, retry after it completes")?;
    }
    match op {
        "fork.status" => ws.status(),
        "fork.build" => ws.compile(args),
        "fork.verify" => ws.verify(args.text("id")?),
        "fork.compare" => ws.compare(args),
        "fork.pin" => ws.select(args, false),
        "fork.rollback" => ws.select(args, true),
        "fork.run" => ws.run(args),
        _ => bail!("choose fork init, status, build, verify, compare, pin, rollback or run"),
    }
}
