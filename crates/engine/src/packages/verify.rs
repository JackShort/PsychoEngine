//! A grant is explicit per package, including transitive dependencies. Permission
//! review precedes any guest compilation or execution, even for package tests.
use super::*;
use bundle::Bundle;
use resolve::{Plan, Request};
use serde::Deserialize;
use world::plugins::Plugin;

pub struct Installation {
    pub lock: Lock,
    pub plugins: Map<String, Plugin>,
    pub budgets: Budgets,
    pub tests: Vec<Value>,
}
pub type Approval = Map<String, Set<String>>;

pub fn required(plan: &Plan, old: &Lock, a: &Value) -> Result<Approval> {
    let allow: Map<String, Vec<String>> = a
        .get("allow")
        .map(|v| serde_json::from_value(v.clone()))
        .transpose()?
        .unwrap_or_default();
    for (id, values) in &allow {
        let requested = &plan
            .picks
            .get(id)
            .with_context(|| format!("extra permission grant for {id}"))?
            .release
            .permissions;
        let set: Set<_> = values.iter().cloned().collect();
        ensure!(
            set.len() == values.len() && requested == &set,
            "grant for {id} must exactly match {requested:?}"
        );
    }
    let mut needed = Map::new();
    for (id, candidate) in &plan.picks {
        let r = &candidate.release;
        let prior = old.get(id).is_some_and(|p| {
            p.registry == candidate.registry
                && p.sha256 == r.sha256
                && p.permissions == r.permissions
        });
        if !prior && !r.permissions.is_empty() && !allow.contains_key(id) {
            needed.insert(id.clone(), r.permissions.clone());
        }
    }
    Ok(needed)
}
pub fn grant_check(plan: &Plan, old: &Lock, a: &Value) -> Result<()> {
    let needed = required(plan, old, a)?;
    if !needed.is_empty() {
        return crate::error::fault(
            "plugin_permissions",
            "Review the dependency plan and pass an exact allow map per plugin",
            json!({"required":needed,"plan":plan.summary()}),
        );
    }
    Ok(())
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Test {
    name: String,
    case: Value,
    expect: Value,
}
fn compare(expected: &Value, actual: &Value, path: &str) -> Result<()> {
    match expected {
        Value::Object(keys) => {
            ensure!(actual.is_object(), "expected an object at {path}");
            for (k, v) in keys {
                let next = actual
                    .get(k)
                    .with_context(|| format!("test result missing {path}/{k}"))?;
                compare(v, next, &format!("{path}/{k}"))?;
            }
        }
        Value::Array(values) => {
            let got = actual
                .as_array()
                .with_context(|| format!("expected an array at {path}"))?;
            ensure!(got.len() == values.len(), "array length mismatch at {path}");
            for (i, (a, b)) in values.iter().zip(got).enumerate() {
                compare(a, b, &format!("{path}/{i}"))?;
            }
        }
        _ => ensure!(
            expected == actual,
            "mismatch at {path}, expected {}, got {}",
            crate::error::small(expected),
            crate::error::small(actual)
        ),
    }
    Ok(())
}
struct Budget {
    cases: usize,
    ticks: u32,
    fuel: u64,
}
fn run(
    plugin: &Plugin,
    id: &str,
    input: &Value,
    budget: &mut Budget,
    policy: Option<&world::plugins::simulation::FuelBudget>,
) -> Result<Value> {
    ensure!(input.is_object(), "test case must be an object");
    let (value, spent) = if plugin.manifest.abi == 1 {
        ensure!(
            input
                .as_object()
                .unwrap()
                .keys()
                .all(|k| matches!(k.as_str(), "args" | "seed" | "tick")),
            "ABI 1 case accepts args, seed, tick"
        );
        let tick = input.int("tick", 0)?;
        ensure!(tick <= world::MAX_TICKS, "test tick out of range");
        let args: Vec<i32> = input
            .get("args")
            .cloned()
            .map(serde_json::from_value)
            .transpose()?
            .unwrap_or_default();
        let report = plugin
            .call(id, tick, input.int("seed", 1)?, &args)
            .map_err(anyhow::Error::msg)?;
        (json!(report.result), report.fuel)
    } else {
        budget.ticks = budget
            .ticks
            .checked_sub(input.int("ticks", 1)?)
            .context("aggregate test tick budget exceeded")?;
        let report = plugin
            .test_simulation_with_budget(id, input, policy)
            .map_err(anyhow::Error::msg)?;
        let fuel = report["fuel"]
            .as_u64()
            .context("simulation test did not report its budget")?;
        (report, fuel)
    };
    budget.fuel = budget
        .fuel
        .checked_sub(spent)
        .context("aggregate test fuel budget exceeded")?;
    Ok(value)
}
fn tests(
    b: &Bundle,
    plugin: &Plugin,
    budget: &mut Budget,
    policy: Option<&world::plugins::simulation::FuelBudget>,
) -> Result<Value> {
    let start = budget.fuel;
    let mut names = Set::new();
    let mut cases = Vec::new();
    for file in &b.meta.tests {
        let data = b.text(file)?;
        ensure!(data.len() <= 256 * 1024, "test source exceeds 256 KiB");
        let suite: Vec<Test> =
            serde_json::from_str(data).with_context(|| format!("invalid test file {file}"))?;
        ensure!(
            !suite.is_empty() && suite.len() <= budget.cases && suite.len() + names.len() <= 64,
            "test suite must contain 1..64 cases, up to 256 across the dependency graph"
        );
        budget.cases -= suite.len();
        for t in suite {
            ensure!(
                world::valid_id(&t.name) && names.insert(t.name.clone()),
                "invalid or duplicate test name"
            );
            ensure!(
                t.expect.as_object().is_some_and(|m| !m.is_empty()),
                "expected at least one assertion"
            );
            let actual = run(plugin, &b.meta.id, &t.case, budget, policy)
                .with_context(|| format!("{} test {}", b.meta.id, t.name))?;
            compare(&t.expect, &actual, "result")
                .with_context(|| format!("{} test {}", b.meta.id, t.name))?;
            ensure!(
                run(plugin, &b.meta.id, &t.case, budget, policy)? == actual,
                "non-reproducible test {}",
                t.name
            );
            cases.push(json!({"name":t.name,"result":world::fingerprint(&actual)}));
        }
    }
    let mut report = json!({"id":b.meta.id,"version":b.meta.version,"passed":cases.len(),"runsPerCase":2,"fuel":start-budget.fuel,"cases":cases});
    if let Some(graph) = &plugin.manifest.gpu {
        report["gpu"] = json!({"validation":"linked WGSL","deviceExecuted":false,
            "passes":graph.compile().map_err(anyhow::Error::msg)?,"budget":graph.budget});
    }
    Ok(report)
}
fn compile(bundle: &Bundle) -> Result<Plugin> {
    let host =
        serde_json::from_value(bundle.expanded()?).context("invalid expanded guest manifest")?;
    let grants = bundle.release.permissions.clone();
    let result = match &bundle.meta.wasm.entry {
        Some(path) if path.ends_with(".wat") => Plugin::from_wat(host, grants, bundle.text(path)?),
        Some(path) => Plugin::from_bytes(host, grants, &bundle.files[path]),
        None => Plugin::from_bytes(host, grants, &[]),
    };
    result
        .map_err(anyhow::Error::msg)
        .with_context(|| format!("package {} failed host validation", bundle.meta.id))
}

pub fn execute(
    vault: &Vault,
    plan: &Plan,
    req: &Request,
    old: &Lock,
    a: &Value,
    budgets: Budgets,
) -> Result<Installation> {
    grant_check(plan, old, a)?;
    let mut plugins = Map::new();
    let mut lock = Lock::new();
    let mut reports = Vec::new();
    let mut budget = Budget {
        cases: 256,
        ticks: 12000,
        fuel: 512_000_000,
    };
    for id in &plan.order {
        let candidate = &plan.picks[id];
        let b = candidate.open(vault)?;
        let r = &b.release;
        let plugin = compile(&b)?;
        let runtime = world::fingerprint(&plugin);
        if let Some(pin) = req.previous.get(id)
            && pin.sha256 == r.sha256
        {
            ensure!(
                pin.runtime == runtime,
                "pinned runtime digest mismatch for {id}"
            );
        }
        reports.push(tests(&b, &plugin, &mut budget, budgets.get(id))?);
        plugins.insert(id.clone(), plugin);
        lock.insert(
            id.clone(),
            world::PackagePin {
                source: candidate.source.clone(),
                version: r.version.clone(),
                registry: candidate.registry.clone(),
                sha256: r.sha256.clone(),
                runtime,
                permissions: r.permissions.clone(),
                dependencies: r.dependencies.clone(),
                request: req.roots.get(id).cloned(),
            },
        );
    }
    resolve::validate_lock(&lock)?;
    // Global installations and releases must also satisfy the combined budgets.
    let play = world::Play {
        plugins,
        plugin_budgets: budgets,
        ..Default::default()
    };
    world::plugins::Plan::compile(&play).map_err(anyhow::Error::msg)?;
    Ok(Installation {
        lock,
        plugins: play.plugins,
        budgets: play.plugin_budgets,
        tests: reports,
    })
}
