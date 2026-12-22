//! Generators receive data only. Their only output is an inspectable proposed
//! scene.patch. The caller still needs an independent grant to commit it.
use super::*;
use serde::Deserialize;
use world::{OrderPolicy, Rules, sdk::Schema};
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Generator {
    params: Schema,
    source: String,
    #[serde(default)]
    examples: Vec<Value>,
    #[serde(default)]
    description: String,
    #[serde(default = "budget")]
    budget: u32,
}
fn budget() -> u32 {
    100_000
}
impl Generator {
    fn compile(&self) -> Result<Vec<u8>> {
        ensure!(
            (64..=500_000).contains(&self.budget)
                && self.examples.len() <= 16
                && self.description.len() <= 1024,
            "kit generator needs a budget of 64–500000, at most 16 examples and description at most 1024 bytes"
        );
        ensure!(
            self.params.kind == "object",
            "generator params must be an SDK object schema"
        );
        self.params
            .definition("params", 0)
            .map_err(anyhow::Error::msg)?;
        for example in &self.examples {
            self.params
                .value("example", example)
                .map_err(anyhow::Error::msg)?;
        }
        world::cook_rules(&self.source).map_err(anyhow::Error::msg)
    }
}
pub(super) fn validate(v: &Value) -> Result<()> {
    if let Some(entries) = v.get("generators") {
        ensure!(
            strings(v, "permissions")?.contains(&"scene.stage"),
            "kit generators must request scene.stage"
        );
        let entries = entries.as_object().context("expected generator map")?;
        ensure!(entries.len() <= 32, "a kit supports up to 32 generators");
        for (key, data) in entries {
            id(key)?;
            let g: Generator = serde_json::from_value(data.clone())?;
            g.compile().with_context(|| format!("generator {key}"))?;
        }
    }
    Ok(())
}
pub(super) fn propose(p: &Project, kit: &Value, args: &Value) -> Result<Value> {
    let name = args.text("generator")?;
    let spec = kit["generators"]
        .get(name)
        .context("unknown kit generator")?;
    let generator: Generator = serde_json::from_value(spec.clone())?;
    let bytes = generator.compile()?;
    let mut vm = Rules::new(&bytes).map_err(anyhow::Error::msg)?;
    let params = generator
        .params
        .value("params", args.get("params").unwrap_or(&json!({})))
        .map_err(anyhow::Error::msg)?;
    let mut rows = vec![];
    for id in strings(args, "entities")? {
        ensure!(
            strings(kit, "permissions")?.contains(&"scene.read"),
            "kit has no scene.read capability"
        );
        ensure!(rows.len() < 256, "select at most 256 input entities");
        let entity = p
            .by_id(id)
            .with_context(|| format!("missing generator input {id}"))?;
        rows.push(json!(entity))
    }
    let input = json!({"params":params,"entities":rows,"seed":args.int("seed",p.game.seed)?});
    ensure!(
        input.to_string().len() <= 256 * 1024,
        "generator inputs exceed 256 KiB"
    );
    let output = vm
        .bounded(&input, generator.budget)
        .map_err(anyhow::Error::msg)?;
    let ops = output["ops"]
        .as_array()
        .context("generator must return {ops:[...]}")?;
    ensure!(
        !ops.is_empty() && ops.len() <= 512,
        "kit generator must return 1–512 operations"
    );
    // A preview cannot smuggle changes to acquisition, scripts, or the host
    // into a component generator. Active SDK declarations install separately.
    for op in ops {
        ensure!(
            matches!(
                op.text("op")?,
                "create"
                    | "set"
                    | "component.set"
                    | "tags"
                    | "reparent"
                    | "prefab.instantiate"
                    | "prefab.pool"
                    | "geometry.generate"
                    | "geometry.instance"
                    | "scatter"
            ),
            "unsupported generator operation {}",
            op["op"]
        );
    }
    let mut preview = p.clone();
    let changes = crate::author::patch(&mut preview, "scene.patch", &json!({"ops":ops}))?;
    project::validate(&preview)?;
    Ok(
        json!({"id":kit["id"],"version":kit["version"],"generator":name,"kitDigest":world::fingerprint(kit),
        "inputDigest":world::fingerprint(&input),"digest":world::fingerprint(&ops),"budget":generator.budget,
        "ops":ops,"summary":changes,"result":{"entities":preview.scene.entities.len()},"committed":false}),
    )
}
