//! Compiler-side isolated tests use the same hooks, grants and physics solver
//! as a live run. They never substitute a host implementation of a guest.
use super::*;
use crate::{Arcade, Project, Stage};
/// Full-run maxima are independent of the bounded detail trace. Keep
/// the first occurrence on ties and one cost record per stage.
struct Peak<T> {
    samples: u32,
    total: u64,
    largest: Option<(u32, u64, T)>,
}
impl<T: Copy + serde::Serialize> Peak<T> {
    fn new() -> Self {
        Self { samples: 0, total: 0, largest: None }
    }
    fn record(&mut self, tick: u32, fuel: u64, cost: T) {
        self.samples += 1;
        self.total += fuel;
        if self.largest.as_ref().is_none_or(|(_, max, _)| fuel > *max) {
            self.largest = Some((tick, fuel, cost));
        }
    }
    fn summary(&self) -> Value {
        match self.largest {
            Some((tick, fuel, cost)) => json!({
                "tick":tick, "fuel":fuel, "cost":cost,
                "samples":self.samples, "totalFuel":self.total
            }),
            None => Value::Null,
        }
    }
}

#[derive(Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
struct Case {
    ticks: u32,
    seed: u32,
    gravity: [f32; 3],
    environment: Value,
    terrain: Value,
    entities: Vec<Entity>,
    calls: Vec<MethodCall>,
}
impl Default for Case {
    fn default() -> Self {
        Self {
            ticks: 1,
            seed: 17,
            gravity: [0., -9.81, 0.],
            environment: json!({}),
            terrain: json!({"form":"flat","water":"dry"}),
            entities: vec![],
            calls: vec![],
        }
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entity {
    id: String,
    #[serde(default)]
    at: [f32; 3],
    rotation: Option<[f32; 4]>,
    scale: Option<[f32; 3]>,
    body: Option<crate::Body>,
    #[serde(default)]
    components: Map<String, Value>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct MethodCall {
    tick: u32,
    method: String,
    args: Option<Value>,
}

impl Plugin {
    pub fn test_simulation(&self, id: &str, case: &Value) -> Result<Value> {
        self.test_simulation_with_budget(id, case, None)
    }
    pub fn test_simulation_with_budget(
        &self,
        id: &str,
        case: &Value,
        policy: Option<&FuelBudget>,
    ) -> Result<Value> {
        self.test_simulation_with_input(id, case, policy, None)
    }
    pub fn test_simulation_with_input(
        &self, id:&str, case:&Value, policy:Option<&FuelBudget>, input:Option<&config::Input>,
    )->Result<Value>{
        if self.manifest.abi != ABI {
            return Err("use call for an integer-v1 plugin".into());
        }
        let case: Case = serde_json::from_value(case.clone()).map_err(|e| format!("case: {e}"))?;
        if !(1..=600).contains(&case.ticks)
            || case.entities.len() > 256
            || case.calls.len() > 128
            || case
                .calls
                .iter()
                .any(|call| !(1..=case.ticks).contains(&call.tick))
        {
            return Err("case needs 1–600 ticks, at most 256 entities and 128 calls with a tick inside the case".into());
        }
        let mut scene = vec![json!({"id":"opening","name":"Opening",
            "components":{"Transform":{"translation":[0,3,8]},"Camera":{"target":[0,0,0],"fov":50}}})];
        for row in &case.entities {
            let mut components = json!({"Transform":{"translation":row.at,"rotation":row.rotation.unwrap_or([0.,0.,0.,1.]),"scale":row.scale.unwrap_or([1.;3])}});
            if let Some(body) = &row.body {
                components["Body"] = json!(body)
            }
            if !row.components.is_empty() {
                components["Extensions"] = json!({(id):row.components})
            }
            scene.push(json!({"id":row.id,"name":row.id,"components":components}));
        }
        let mut project:Project=serde_json::from_value(json!({
            "game":{"schema":1,"id":"probe","name":"Plugin probe","scene":"main","seed":case.seed,"tickLimit":600,
                "rules":"script","terrain":case.terrain,"environment":case.environment,
                "play":{"physics":{"gravity":case.gravity},"plugins":{(id):self}}},
            "scene":{"schema":1,"scene":"main","entities":scene},
            "scripts":{"script":"return {step(){return {}}}"}
        })).map_err(|e|format!("case: {e}"))?;
        if let Some(input) = input {
            project.game.play.as_mut().unwrap().plugin_inputs.insert(id.to_owned(),input.clone());
        }
        if let Some(policy) = policy {
            project
                .game
                .play
                .as_mut()
                .unwrap()
                .set_plugin_budget(id, policy.clone())?;
        }
        if let Some(graph) = project
            .game
            .play
            .as_mut()
            .and_then(|play| play.plugins.get_mut(id))
            .and_then(|guest| guest.manifest.gpu.as_mut())
        {
            crate::extension_gpu::order::isolate_probe(id, graph)?;
        }
        project.validate()?;
        let stage = Stage::from_project(&project);
        let mut game = Arcade::start(&project, &stage, project.game.play.as_ref().unwrap())?;
        let mut methods = vec![];
        let mut traces = vec![];
        let mut peaks = [Peak::<Cost>::new(), Peak::new(), Peak::new()];
        let mut queries = Peak::new();
        let mut fuel = 0u64;
        let mut bytes = 0usize;
        for tick in 1..=case.ticks {
            let mut budget = Budget::default();
            for call in case.calls.iter().filter(|c| c.tick == tick) {
                let (result, cost) = game.run_method(
                    &stage,
                    tick,
                    case.seed,
                    &mut budget,
                    id,
                    &call.method,
                    call.args.as_ref().unwrap_or(&json!({})),
                )?;
                fuel += cost.fuel;
                bytes += result.to_string().len();
                if bytes > 1_048_576 {
                    return Err("case method results exceed 1 MiB".into());
                }
                methods.push(json!({"tick":tick,"method":call.method,"result":result,"cost":cost}));
            }
            game.previous.clone_from(&game.poses);
            game.joint_layers.advance(&crate::Locks::default());
            let pre = game.systems(&stage, tick, case.seed, Phase::PrePhysics)?;
            let providers = providers::Budget::default();
            game.step_bodies(
                &stage,
                tick,
                case.seed,
                &crate::Locks::default(),
                &providers,
            )?;
            let usage = providers.usage();
            fuel += usage.fuel;
            if usage.queries > 0 {
                queries.record(tick, usage.fuel, usage);
            }
            for (name, pose) in game.physics.poses() {
                if let Some(actor) = game.poses.get_mut(name) {
                    actor.translation = pose.translation;
                    actor.rotation = pose.rotation;
                }
            }
            let animation = game.systems(&stage, tick, case.seed, Phase::Animation)?;
            let post = game.systems(&stage, tick, case.seed, Phase::PostPhysics)?;
            for (peak, stage) in peaks.iter_mut().zip([&pre, &animation, &post]) {
                for (_, cost) in stage {
                    fuel += cost.fuel;
                    peak.record(tick, cost.fuel, *cost);
                }
            }
            if fuel > 128_000_000 {
                return Err("case consumed over 128 million Wasm fuel".into());
            }
            if tick <= 4 || tick == case.ticks {
                traces.push(json!({"tick":tick,"providers":providers.usage(),"prePhysics":pre.first().map(|c|c.1),"animation":animation.first().map(|c|c.1),"postPhysics":post.first().map(|c|c.1)}));
            }
        }
        let data = &game.extensions.0[id];
        let mut entities = json!({});
        for row in &case.entities {
            let record = data.components.get(&row.id).cloned().unwrap_or_default();
            entities[&row.id] = json!({"body":game.physics.pose(&row.id),"components":record});
            if let Some(body) = game.physics.body(&row.id) {
                entities[&row.id]["massProperties"] = json!({
                    "mass":body.mass,"inertia":game.physics.principal_inertia(&row.id),
                    "inertiaOrientation":body.principal_orientation(),
                    "centerOfMass":body.center_of_mass,"worldCenterOfMass":game.physics.center_of_mass(&row.id),
                    "autoInertia":body.inertia.is_none()
                });
            }
        }
        let mut out = game.extensions.describe()[id].take();
        for (channel, p) in &data.channels {
            let buffer = &p.data;
            out["channels"][channel]["bytes"] = json!(buffer.0.len());
            out["channels"][channel]["digest"] = json!(digest(&buffer.0));
            out["channels"][channel]["preview"] = json!(&buffer.0[..buffer.0.len().min(64)]);
        }
        out["tick"] = json!(case.ticks);
        out["methods"] = json!(methods);
        out["entities"] = entities;
        out["fuel"] = json!(fuel);
        out["hooks"] = json!(traces);
        out["hookPeaks"] = json!({
            "prePhysics":peaks[0].summary(), "animation":peaks[1].summary(),
            "postPhysics":peaks[2].summary(), "providers":queries.summary(),
        });
        out["digest"] = json!(crate::fingerprint(&(
            case.ticks,
            case.seed,
            &game.physics,
            &game.extensions
        )));
        Ok(out)
    }
}
