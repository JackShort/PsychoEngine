//! Candidate scripts and plugin inputs are compiled against a sealed build.
//! Nothing enters the project tree or the running game. Only temporary
//! orders.psbc and world.json bytes are replaced in the private worker.
use super::*;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
#[derive(Deserialize)]
#[serde(deny_unknown_fields, default)]
#[derive(Default)]
struct Candidate {
    scripts: BTreeMap<String, String>,
    bindings: Vec<Value>,
    state: Option<Value>,
    exposure: Option<f32>,
}
pub fn prepare(
    db: &Db,
    revision: &str,
    stage_dir: &Path,
    parent_id: &str,
    dir: &Path,
    a: &Value,
) -> Result<Value> {
    let Some(raw) = a.get("candidate") else {
        return Ok(Value::Null);
    };
    let c: Candidate = serde_json::from_value(raw.clone()).context("invalid preview candidate")?;
    ensure!(
        c.scripts.len() <= 16 && c.bindings.len() <= 16,
        "preview at most 16 script replacements and 16 package inputs"
    );
    ensure!(
        !c.scripts.is_empty()
            || !c.bindings.is_empty()
            || c.exposure.is_some()
            || c.state.is_some(),
        "specify a candidate change or omit candidate"
    );
    let mut author = store::read(&db.sql, revision)?;
    let (mut sealed, parent) = if stage::is_stage_id(parent_id) {
        let manifest_bytes = fs::read(project::local(stage_dir, "manifest.json")?)?;
        let manifest: Value = serde_json::from_slice(&manifest_bytes)?;
        ensure!(
            manifest["schema"] == 1
                && manifest["kind"] == "native-preview"
                && manifest["build"] == parent_id,
            "invalid preview stage manifest"
        );
        let world_bytes = fs::read(project::local(stage_dir, "world.json")?)?;
        ensure!(
            manifest["files"]["world.json"]["sha256"] == pack::sha(&world_bytes),
            "staged world.json differs from preview manifest"
        );
        let world: world::Project = project::cooked_world(stage_dir)?;
        (world, pack::sha(&manifest_bytes))
    } else {
        let (world, _, parent) = jobs::simulation(db, parent_id)?;
        (world, parent)
    };
    let mut names = BTreeSet::new();
    let mut records = vec![];
    for mut binding in c.bindings {
        ensure!(
            names.insert(binding.text("id")?.to_string()),
            "duplicate preview binding"
        );
        binding["base"] = json!(revision);
        records.push(crate::packages::cook::bind(db, &mut author, &binding)?);
    }
    for (id, code) in &c.scripts {
        ensure!(code.len() <= 65536, "script {id} exceeds 64 KiB");
        *author
            .scripts
            .get_mut(id)
            .with_context(|| format!("unknown script {id}"))? = code.clone();
    }
    if let Some(state) = c.state {
        author
            .game
            .play
            .as_mut()
            .context("a state override requires scripted gameplay")?
            .state = state;
    }
    if let Some(x) = c.exposure {
        author.game.environment.exposure = x;
        sealed.game.environment.exposure = x;
    }
    if let (Some(a), Some(p)) = (
        author.game.host(),
        sealed.game.play.as_mut().or(sealed.game.passive.as_mut()),
    ) {
        ensure!(
            a.plugins == p.plugins,
            "candidate requires the sealed plugin versions and permissions"
        );
        p.plugin_inputs = a.plugin_inputs.clone();
        p.state = a.state.clone();
    }
    let code = project::compile(&author)?;
    project::run(&sealed, &code, sealed.game.seed, world::PLAYER_NONE)?;
    let data = serde_json::to_vec(&sealed)?;
    project::atomic(dir.join("world.json"), &data)?;
    project::atomic(dir.join("orders.psbc"), &code)?;
    let sources = c
        .scripts
        .iter()
        .map(|(id, v)| (id, pack::sha(v.as_bytes())))
        .collect::<BTreeMap<_, _>>();
    Ok(
        json!({"id":world::fingerprint(&(&parent,raw)),"parent":parent,"bindings":records,
        "world":pack::sha(&data),"code":pack::sha(&code),"scripts":sources,
        "exposure":sealed.game.environment.exposure,"committed":false}),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Series {
    #[serde(default)]
    commands: Vec<Value>,
    samples: Vec<Sample>,
    state: Option<Value>,
    #[serde(default)]
    seat: u8,
    seed: Option<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    tick: u32,
    camera: Option<Value>,
    label: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Range {
    plugin: String,
    resource: String,
    offset: u32,
    bytes: u32,
}
pub fn validate(a: &Value, w: u32, h: u32) -> Result<()> {
    if let Some(draw) = a.get("measureDraw") {
        ensure!(draw.as_object().is_some_and(|v|v.len()==2)
            && ["plugin","pass"].iter().all(|key| draw[*key].as_str().is_some_and(world::valid_id)),
            "measureDraw expects exactly {{plugin,pass}} with the two installed identifiers");
    }
    if let Some(rows)=a.get("extensionQueries"){
        ensure!(rows.as_array().is_some_and(|r|(1..=32).contains(&r.len()))&&serde_json::to_vec(rows)?.len()<=65536,
            "extensionQueries expects a bounded array of {{plugin,method,args}}");
    }
    let series: Vec<Series> = serde_json::from_value(a["series"].clone())
        .context("expected series of {samples:[{tick,camera,label}],commands?,seed?,seat?}")?;
    ensure!(
        (1..=16).contains(&series.len()),
        "expected 1..16 independent preview sequences"
    );
    let mut total = 0;
    let mut steps = 0;
    for s in &series {
        if let Some(state) = &s.state {
            world::state_size::check("series state", state, 32).map_err(anyhow::Error::msg)?;
        }
        ensure!(
            !s.samples.is_empty() && s.commands.len() <= 256,
            "each series needs samples and at most 256 commands"
        );
        let mut tick = 0;
        for sample in &s.samples {
            ensure!(
                (tick..=36000).contains(&sample.tick),
                "use ascending sample ticks up to 36000"
            );
            ensure!(
                (1..=120).contains(&sample.label.len())
                    && !sample.label.chars().any(char::is_control),
                "short printable label required"
            );
            ensure!(
                sample
                    .camera
                    .as_ref()
                    .is_none_or(|v| v.is_object() || v.is_string()),
                "camera must be a name or a descriptor"
            );
            tick = sample.tick;
        }
        for cmd in &s.commands {
            ensure!(
                cmd["action"] == "input"
                    && cmd["input"].is_object()
                    && (1..=tick).contains(&cmd.int("tick", 0)?),
                "each preview command must be a game input inside the sampled range"
            );
            ensure!(
                cmd.int("seat", u32::from(s.seat))? == u32::from(s.seat),
                "command seat mismatch"
            );
        }
        if let Some(seed) = s.seed {
            ensure!(seed > 0, "choose a positive seed")
        }
        steps += tick;
        total += s.samples.len() as u32;
    }
    ensure!(
        (1..=36).contains(&total) && steps <= 72000,
        "at most 36 views and 72000 steps per sweep"
    );
    let cols = a.int("columns", 3)?;
    ensure!((1..=8).contains(&cols), "columns must be 1..8");
    let width = w * cols.min(total);
    let height = (h + 32) * total.div_ceil(cols);
    ensure!(
        width <= 8192 && height <= 8192 && width * height <= 16_777_216,
        "contact sheet exceeds 8192 px per axis or 16 megapixels"
    );
    let ranges: Vec<Range> =
        serde_json::from_value(a.get("gpuRanges").cloned().unwrap_or(json!([])))?;
    ensure!(ranges.len() <= 4, "at most four buffer ranges per view");
    let mut count = 0;
    for r in &ranges {
        ensure!(
            world::valid_id(&r.plugin)
                && world::valid_id(&r.resource)
                && r.offset % 4 == 0
                && r.bytes % 4 == 0
                && (4..=1024).contains(&r.bytes)
                && r.offset.checked_add(r.bytes).is_some(),
            "expected named, word-aligned buffer ranges up to 1024 bytes"
        );
        count += r.bytes;
    }
    ensure!(
        count <= 1024,
        "total counter readback exceeds 1024 bytes per sample"
    );
    Ok(())
}
