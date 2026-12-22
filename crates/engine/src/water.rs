//! Public authoring and queries for bounded water fields.
use crate::error::Args;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use world::{
    Physics, Project, Terrain,
    geometry::AuthoredSpace,
    water::{Config, Field},
};

pub const GUIDE: &str = "Use water.configure with value {bodies:[{id:'bay',kind:'lake',center:[0,0],radius:[8,6],height:1,flow:[0.7,0],waves:[{direction:[1,0],amplitude:0.1,wavelength:6}]}]}. Choose ocean, lake, river or waterfall. A dry box with follow uses local Body coordinates. Body.buoyancy of 2 floats half-submerged. Use water.sample with world XYZ points at an authored tick, water.query for live run data, or return {queries:{bay:{type:'water',point:[0,0,0]}}} and read f.hits.bay next tick. SDK c.request('bay',query) returns c.results.bay next tick. water.query evaluates a registered water.surface query against committed state. water.sample evaluates authored data. See docs/water.md and docs/providers.md.";

pub fn example(op: &str, a: &mut Value) {
    match op {
        "water.configure" => {
            a["value"] = json!({"bodies":[{"id":"bay","kind":"lake","center":[0,0],"radius":[8,6],"height":1,"flow":[0.7,0],"waves":[{"direction":[1,0],"amplitude":0.1,"wavelength":6}]}]})
        }
        "water.sample" | "water.query" => a["points"] = json!([[0, 0.5, 0], [4, 1, 0]]),
        _ => {}
    }
}

pub fn edit(p: &mut Project, op: &str, a: &Value) -> Result<Value> {
    let mut copied = false;
    let next = match op {
        "water.configure" => {
            let value: Config =
                serde_json::from_value(a["value"].clone()).context("invalid hydrology")?;
            value.validate().map_err(anyhow::Error::msg)?;
            Some(value)
        }
        "water.clear" => None,
        _ => bail!("unknown water edit {op}"),
    };
    let terrain = if let Some(id) = a.opt("level") {
        let game = &mut p.game;
        let scene = game
            .play
            .as_mut()
            .and_then(|p| p.levels.as_mut())
            .context("set level.configure first")?
            .scenes
            .get_mut(id)
            .with_context(|| format!("unknown level {id}"))?;
        scene.terrain.get_or_insert_with(|| {
            copied = true;
            game.terrain.clone().unwrap_or_else(Terrain::valley)
        })
    } else {
        p.game.terrain.get_or_insert_with(Terrain::valley)
    };
    ensure!(
        next.is_some() || terrain.hydrology.is_some(),
        "no configured water to clear"
    );
    terrain.hydrology = next;
    let field = terrain.hydrology.as_ref();
    Ok(
        json!({"op":op,"level":a["level"],"copiedTerrain":copied,"bodies":field.map_or(0,|h|h.bodies.len()),"dry":field.map_or(0,|h|h.dry.len())}),
    )
}

pub fn tick(a: &Value) -> Result<u32> {
    let tick = a.int("tick", 0)?;
    ensure!(
        tick <= world::MAX_TICKS,
        "tick must be within 0..={}",
        world::MAX_TICKS
    );
    Ok(tick)
}
pub fn authored(p: &Project, rev: &str, op: &str, a: &Value) -> Result<Value> {
    let p = crate::levels::scope(p, a)?;
    let level = p.game.environment.water_y;
    let t = p.game.terrain();
    if op == "water.inspect" {
        return Ok(
            json!({"revision":rev,"configured":t.hydrology.is_some(),"fallback":t.water,"waterY":level,"hydrology":t.hydrology,
            "limits":{"patches":world::water::MAX_TILES,"waves":world::water::MAX_WAVES,"perBody":4,"dry":world::water::MAX_DRY,"wakes":world::water::MAX_WAKES,
                "storageBytes":world::water::GPU_BYTES},
            "providers":world::plugins::simulation::providers::inspect(p.game.play.as_ref()),"clockHz":world::HZ,"cosmetic":["foam","wake","microRipples"]}),
        );
    }
    let space = AuthoredSpace::new(&p).map_err(anyhow::Error::msg)?;
    let mut result = sample(t, level, &space.physics, tick(a)?, a, None)?;
    result["revision"] = json!(rev);
    result["poses"] = json!("authored");
    Ok(result)
}

pub fn live(run: &world::Run, a: &Value) -> Result<Value> {
    let stage = run.nav.stage.as_deref().context("missing game stage")?;
    let game = run.state.play.as_ref().context("missing game")?;
    let tick = run.state.tick;
    let budget = world::plugins::simulation::providers::Budget::default();
    let provider = game.water_provider(stage, tick, run.state.seed, &budget);
    let mut out = sample(
        &stage.terrain,
        stage.water_y,
        &game.physics,
        tick,
        a,
        provider,
    )?;
    out["providers"] = run.providers();
    out["providerCost"] = json!(budget.usage());
    Ok(out)
}
fn sample(
    t: &Terrain,
    level: f32,
    physics: &Physics,
    tick: u32,
    a: &Value,
    provider: Option<world::plugins::simulation::providers::Water<'_>>,
) -> Result<Value> {
    let points = a["points"]
        .as_array()
        .context("points must be a list of [x,y,z]")?;
    ensure!(
        (1..=256).contains(&points.len()),
        "expected 1–256 XYZ points"
    );
    let seconds = tick as f32 / world::HZ as f32;
    let field = Field::new(t, level, Some(physics)).with_wakes(Some(physics), seconds);
    let mut samples = Vec::with_capacity(points.len());
    for (i, p) in points.iter().enumerate() {
        let point: [f32; 3] = serde_json::from_value(p.clone())
            .with_context(|| format!("points[{i}] must be [x,y,z]"))?;
        world::water::validate_point(point).map_err(anyhow::Error::msg)?;
        samples.push(
            field
                .sample_with(point, seconds, provider)
                .map_err(anyhow::Error::msg)?,
        );
    }
    Ok(
        json!({"tick":tick,"seconds":seconds,"units":"m","poses":"committed","configured":t.hydrology.is_some(),"samples":samples}),
    )
}
