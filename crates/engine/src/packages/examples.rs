//! Opt-in example checks. Only two host operations exist in this isolated VM.
//! There is no caller's session, project, registry, filesystem or network.
use super::*;
use psychoscript::{
    Data, DisabledClock, DisabledRandom, HostFunction, HostValue, Limits, ProgramOptions, Runtime,
};
use std::sync::{Arc, Mutex};

const PRELUDE: &str = r#"async function call(name, args = {}) {
    const answer = guestCall(name, args)
    if (!answer.ok) throw new Error(answer.message)
    return answer.data
}
"#;

#[derive(Default)]
struct Budget {
    calls: usize,
    ticks: u32,
    fuel: u64,
    bytes: usize,
    files: usize,
    rejected: Option<String>,
}
impl Budget {
    fn invoke(
        &mut self,
        project: &world::Project,
        allowed: &Set<String>,
        args: &[HostValue],
    ) -> Result<Value> {
        ensure!(
            self.rejected.is_none(),
            "a previous example operation failed"
        );
        self.calls += 1;
        ensure!(self.calls <= 128, "example host call budget exceeded");
        ensure!(args.len() == 2, "expected call(name, args)");
        let op = args[0].as_str().context("string operation name required")?;
        ensure!(
            matches!(op, "plugin.run" | "plugin.inspect"),
            "example operation unavailable"
        );
        let mut value = args[1].to_json().context("expected JSON arguments")?;
        crate::program::normalize(&mut value);
        ensure!(
            serde_json::to_vec(&value)?.len() <= 65536,
            "example input exceeds 64 KiB"
        );
        let id = value.text("id")?;
        ensure!(
            allowed.contains(id),
            "example referenced undeclared plugin {id}"
        );
        for key in value.as_object().unwrap().keys() {
            ensure!(
                key == "id"
                    || (op == "plugin.run"
                        && matches!(key.as_str(), "args" | "seed" | "tick" | "case")),
                "unsupported example argument {key}"
            );
        }
        if op == "plugin.run" {
            self.ticks = self
                .ticks
                .checked_add(value["case"].int("ticks", 1)?)
                .context("example tick overflow")?;
            ensure!(self.ticks <= 2048, "example tick budget exceeded");
        }
        let out = crate::plugins::inspect(project, "example", op, &value)?;
        if op == "plugin.run" {
            self.fuel += out["report"]["fuel"]
                .as_u64()
                .context("example host reported no fuel")?;
            ensure!(
                self.fuel <= 128_000_000,
                "example guest fuel budget exceeded"
            );
        }
        let count = serde_json::to_vec(&out)?.len();
        self.bytes += count;
        ensure!(
            count <= 512 * 1024 && self.bytes <= 4 * 1024 * 1024,
            "example results exceed budget"
        );
        Ok(out)
    }
}

fn run(
    project: Arc<world::Project>,
    allowed: Set<String>,
    budget: Arc<Mutex<Budget>>,
    id: &str,
    file: &str,
    text: &str,
) -> Result<Value> {
    ensure!(
        file.ends_with(".psy") && text.len() <= 64 * 1024,
        "expected a .psy example of at most 64 KiB"
    );
    let before = {
        let mut b = budget.lock().unwrap();
        b.files += 1;
        ensure!(b.files <= 64, "example file count exceeded");
        b.calls
    };
    let counter = budget.clone();
    let host = HostFunction::new(move |args, _| {
        let mut b = counter.lock().unwrap();
        let out = match b.invoke(&project, &allowed, &args) {
            Ok(data) => json!({"ok":true,"data":data}),
            Err(e) => {
                b.rejected.get_or_insert_with(|| e.to_string());
                json!({"ok":false,"message":"example call failed"})
            }
        };
        HostValue::from_json(&out)
    });
    let runtime = Runtime::make()
        .clock(DisabledClock::new("Use a fixed tick"))
        .random(DisabledRandom::new("Use a fixed seed"))
        .globals(move |_| [("guestCall", host.clone())])
        .limits(Limits {
            max_steps: Some(100_000),
            timeout_ms: Some(5_000),
            slice_ms: Some(3_000),
            max_heap_bytes: Some(12 * 1024 * 1024),
            max_objects: Some(60_000),
            max_source_bytes: Some(66 * 1024),
            max_output_bytes: Some(2048),
            max_result_bytes: Some(128 * 1024),
            max_value_depth: Some(48),
            ..Default::default()
        });
    let context = json!({"task":"example","input":{},"revision":"example"});
    let options = ProgramOptions::new()
        .bindings([("ctx", Data::from_json(&context))])
        .run_id("example");
    let code = format!("{PRELUDE}{text}");
    let result = runtime.execute_with(code.as_str(), &options);
    let b = budget.lock().unwrap();
    if let Some(message) = &b.rejected {
        bail!("example host call rejected: {message}")
    }
    let mut value = result
        .json()
        .map_err(|e| anyhow::anyhow!("example error: {}", e.message_lossy()))?;
    crate::program::normalize(&mut value);
    ensure!(
        b.calls > before,
        "example must exercise plugin.run or plugin.inspect"
    );
    Ok(json!({"id":id,"file":file,"calls":b.calls-before,"result":world::fingerprint(&value)}))
}

pub fn check(vault: &Vault, plan: &resolve::Plan, checked: &verify::Installation) -> Result<Value> {
    let mut project = project::template("blank")?;
    project
        .game
        .play
        .as_mut()
        .context("blank project requires game.play")?
        .plugins = checked.plugins.clone();
    project.game.host_or_insert().plugin_budgets = checked.budgets.clone();
    project.game.package_lock = checked.lock.clone();
    let project = Arc::new(project);
    let budget = Arc::new(Mutex::new(Budget::default()));
    let mut rows = vec![];
    for id in &plan.order {
        let allowed: Set<_> = resolve::closure(&checked.lock, id)?.into_keys().collect();
        let b = plan.picks[id].open(vault)?;
        for name in &b.meta.examples {
            let source = b.text(name)?;
            rows.push(
                run(
                    project.clone(),
                    allowed.clone(),
                    budget.clone(),
                    id,
                    name,
                    source,
                )
                .with_context(|| format!("{id}/{name}"))?,
            );
        }
    }
    let stats = budget.lock().unwrap();
    Ok(
        json!({"profile":"plugin-example-v1","passed":rows.len(),"calls":stats.calls,"fuel":stats.fuel,"files":rows}),
    )
}
