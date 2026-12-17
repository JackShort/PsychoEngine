//! Host for pinned, sandboxed project authoring tools. Files travel by
//! value. No WASI, network, device, filesystem or engine callbacks.
use super::*;
use crate::{
    error::id,
    evidence,
    store::{Db, Session},
};
use bundle::sha;
use serde::{Deserialize, Serialize};
use world::{
    Project,
    plugins::{cook as vm, simulation::config::Input},
};
mod apply;
pub(super) mod recook;
mod wire;
pub use apply::{bind, documents, materialize, validate_documents};
pub const DATA: &str = "application/octet-stream";
pub const JSON: &str = "application/json";
pub const WAV: &str = "audio/wav";
pub const PNG: &str = "image/png";
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    version: u32,
    tools: Map<String, Tool>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    entry: String,
    description: String,
    inputs: Vec<String>,
    outputs: Vec<String>,
    limits: Limits,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    example: Option<Value>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Limits {
    fuel: u64,
    memory_pages: u32,
}
impl Catalog {
    pub fn validate(&self, files: &[String]) -> Result<()> {
        ensure!(
            self.version == 1 && (1..=32).contains(&self.tools.len()),
            "authoring version 1 requires 1–32 tools"
        );
        for (key, t) in &self.tools {
            id(key)?;
            ensure!(
                files.contains(&t.entry) && t.entry.ends_with(".wasm"),
                "authoring.{key} needs a declared .wasm entry"
            );
            ensure!(
                (1..=vm::MAX_FUEL).contains(&t.limits.fuel)
                    && (1..=4096).contains(&t.limits.memory_pages),
                "authoring.{key} exceeds fuel or memory limits"
            );
            ensure!(
                (1..=2048).contains(&t.description.trim().len())
                    && t.inputs.len() <= 4
                    && t.outputs.len() <= 4
                    && t.inputs
                        .iter()
                        .chain(&t.outputs)
                        .all(|s| matches!(s.as_str(), DATA | JSON | PNG | WAV)),
                "authoring.{key} has invalid description or media types"
            );
            if let Some(ex) = &t.example {
                ensure!(
                    ex.is_object() && serde_json::to_vec(ex)?.len() <= 8192,
                    "authoring.{key} example exceeds 8 KiB or is not an object"
                )
            }
        }
        Ok(())
    }
}

struct Invocation<'a> {
    tool: &'a Tool,
    code: String,
    input: wire::Request,
    result: vm::Product,
}

fn execute<'a>(
    db: &Db,
    p: &Project,
    b: &'a bundle::Bundle,
    method: &str,
    a: &Value,
    fuel: u64,
) -> Result<Invocation<'a>> {
    let name = &b.release.id;
    let tool = b
        .meta
        .authoring
        .as_ref()
        .and_then(|catalog| catalog.tools.get(method))
        .context("undeclared authoring method")?;
    let module = b
        .files
        .get(&tool.entry)
        .context("missing authoring module")?;
    let input = wire::packet(db, p, tool, method, a)?;
    let result = vm::run(
        module,
        &input.packet,
        tool.limits.memory_pages,
        tool.limits.fuel.min(fuel),
    )
    .map_err(anyhow::Error::msg)
    .with_context(|| format!("{name}.{method} failed in the private authoring VM"))?;
    Ok(Invocation {
        tool,
        code: sha(module),
        input,
        result,
    })
}

pub fn dispatch(service: &Service, db: &Db, s: &Session, a: &Value) -> Result<Value> {
    const OP: &str = "plugin.cook";
    s.require("read")?;
    let key = store::request(a)?;
    if let Some(prior) = store::receipt(&db.sql, &s.actor, OP, key, a)? {
        return Ok(prior);
    }
    let rev = a.opt("revision").unwrap_or(&s.head);
    let p = store::read(&db.sql, rev)?;
    let name = bundle::name(a.text("id")?)?;
    let pin = p
        .game
        .package_lock
        .get(name)
        .context("install this package in the selected project first")?;
    ensure!(
        pin.sha256 == a.text("sha256")?,
        "review the exact release SHA-256 before execution"
    );
    let b = Vault::open(service)?.load(&pin.sha256)?;
    ensure!(
        b.release.id == name && b.release.sha256 == pin.sha256,
        "package identity mismatch"
    );
    let method = id(a.text("method")?)?;
    let Invocation {
        tool,
        code,
        input,
        result,
    } = execute(db, &p, &b, method, a, vm::MAX_FUEL)?;
    let (report, products) = wire::decode(&result.packet, tool)?;
    let run = sha(&input.packet);
    let recipe = json!({"schema":1,"plugin":name,"version":pin.version,"revision":rev,"release":pin.sha256,"code":code,
        "method":method,"packet":run,"args":input.args,"files":input.sources,"outputs":products.iter()
        .map(|(k,(t,v))| (k,json!({"mime":t,"bytes":v.len(),"sha256":sha(v)}))).collect::<Map<_,_>>()});
    store::once(&db.sql, &s.actor, OP, a, |_| {
        let log = evidence::retain(
            db,
            rev,
            JSON,
            &serde_json::to_vec(&recipe)?,
            json!({"type":"pluginInvocation","plugin":name,"method":method,"packet":run,"revision":rev}),
        )?;
        let mut files = Map::new();
        for (key, (mime, data)) in products {
            let desc = evidence::retain(
                db,
                rev,
                mime,
                data,
                json!({"type":"pluginProduct","plugin":name,"method":method,
                "release":pin.sha256,"product":key,"invocation":log["id"],"sha256":sha(data)}),
            )?;
            files.insert(key, desc);
        }
        Ok(
            json!({"id":name,"method":method,"revision":rev,"sha256":pin.sha256,"report":report,
             "files":files,"invocation":log,"cost":{"fuel":result.fuel_used,"fuelLimit":tool.limits.fuel,
             "memoryBytes":result.memory_bytes,"inputBytes":input.packet.len(),"outputBytes":result.packet.len()}}),
        )
    })
}
/// List installed authoring contracts without compiling or running any of
/// their guest code. Compact mode omits potentially large examples.
pub fn discover(service: &Service, db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let rev = a.opt("revision").unwrap_or(&s.head);
    let p = store::read(&db.sql, rev)?;
    let mut rows = vec![];
    let mut known = Set::new();
    let mut missing = vec![];
    let mut remaining = 512 * 1024;
    let compact = a.flag("compact");
    let mut unavailable = vec![];
    for (name, pin) in &p.game.package_lock {
        if a.opt("id").is_some_and(|filter| filter != name) {
            continue;
        }
        let Ok(b) = Vault::open(service)?.load(&pin.sha256) else {
            unavailable.push(json!({"id":name,"sha256":pin.sha256,"reason":"pinned archive not present or invalid for this actor"}));
            continue;
        };
        if b.release.id != *name || b.release.sha256 != pin.sha256 {
            bail!("release identity mismatch for {name}")
        }
        let Some(tools) = b.meta.authoring else {
            continue;
        };
        for (method, t) in tools.tools {
            if a.opt("method").is_some_and(|filter| filter != method) {
                continue;
            }
            let public = format!("pkg_{name}__{}", method.replace('.', "_"));
            let alias = if public.len() <= 64
                && !name.contains("__")
                && !method.contains("__")
                && !method.contains('.')
            {
                public
            } else {
                format!(
                    "pkg_{}__{}",
                    &name[..name.len().min(24)],
                    &sha(public.as_bytes())[..24]
                )
            };
            ensure!(
                known.insert(alias.clone()),
                "duplicate authoring tool alias"
            );
            let mut entry = json!({"package":name,"sha256":pin.sha256,"version":pin.version,"method":method,
                "mcp":alias,"operation":"plugin.cook","description":t.description.chars().take(if compact{180}else{2048}).collect::<String>(),
                "inputs":t.inputs,"outputs":t.outputs,"limits":t.limits});
            if !compact {
                entry["example"] = json!(t.example)
            }
            let n = serde_json::to_vec(&entry)?.len();
            if n > remaining {
                missing.push(json!(format!("{name}.{method}")));
                continue;
            }
            remaining -= n;
            rows.push(entry);
        }
    }
    Ok(
        json!({"revision":rev,"rows":rows,"total":rows.len(),"omitted":missing,
        "unavailable":unavailable,"executable":s.require("execute").is_ok()}),
    )
}
