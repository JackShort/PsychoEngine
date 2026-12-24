//! Stage and attribute provenance for an isolated, reproducible birth.
use super::*;

pub(super) fn describe(s: &mut System, i: usize, e: &Emitter, spawn: &Value) -> Check<()> {
    let calls = arr(spawn, "modules", 0, 16)?;
    if calls.is_empty() {
        return Ok(());
    }
    let mut steps = vec![];
    let mut writes_lifetime = false;
    let mut cost = 0;
    let mut slots = json!({});
    for call in calls {
        let id = string(call, "id")?;
        let module = string(call, "module")?;
        let report = &s.modules[s.programs[module] as usize];
        let units = report["unitsPerParticle"].as_u64().unwrap();
        cost += units;
        writes_lifetime |= report["outputTypes"].get("life").is_some();
        for (name, field) in obj(&report["attributes"], "attributes")? {
            slots[name] = field.clone();
        }
        steps.push(json!({"id":id,"module":module,"stage":report["stage"],"stream":key(id),
            "reads":report["reads"],"writes":report["writes"],"units":units}));
    }
    let charge = sim::spawn_charge(&s.plan, e);
    let budget_credits = sim::spawn_credits(&s.plan);
    if charge > budget_credits {
        return Err(format!(
            "spawn.modules: {charge} credits exceed the shared limit of {} even for a single birth",
            budget_credits
        ));
    }
    let limit = budget_credits / charge;
    if e.bursts[..e.burst_count as usize]
        .iter()
        .any(|b| b[1] > limit)
    {
        s.warnings.push(json!({"rule":"spawn.creditPressure","path":format!("emitters.{}.spawn.bursts",s.names[i]),
            "maximumIfAlone":limit,"basis":"Scheduled burst exceeds the shared spawn program budget."}));
    }
    s.info[i]["spawnPrograms"] = json!({
        "steps":steps,"slots":slots,"writesLifetime":writes_lifetime,"unitsPerBirth":cost,
        "unitsAtTickBirthLimit":cost*u64::from(limit),
        "creditsPerBirth":charge,"sharedCreditsPerTick":budget_credits,"maxBirthsIfAlone":limit,
        "limits":"8 credits per call plus 1 per instruction. Shared in admission order. See stats.birthLimited.",
        "basis":"VIR1 instruction weights. Excludes scheduling, shape sampling, stream setup and appearance.",
        "execution":"Once on each accepted birth, after attachment and event inheritance, before appearance.",
        "inspect":"previewBirth","random":"p.birthRandom is a read-only vec4 in [0,1) keyed by birth seed and local step ID.",
        "shader":"For standalone WGSL pass trace.birthRandom as the fifth argument of bound_<function>."
    });
    Ok(())
}

fn inspect(p: &ir::Particle, slots: &Value) -> Value {
    let mut attributes = json!({});
    for (k, v) in slots.as_object().into_iter().flatten() {
        let base = v["slot"].as_u64().unwrap() as usize;
        let value = p.attrs[base];
        attributes[k] = match v["type"].as_str().unwrap() {
            "number" => json!(value),
            "boolean" => json!(value != 0.),
            "vec2" => json!(&p.attrs[base..base + 2]),
            "vec3" => json!(&p.attrs[base..base + 3]),
            _ => json!(p.attrs),
        };
    }
    json!({"position":p.position,"previous":p.previous,"velocity":p.velocity,
        "age":p.age,"life":p.life,"tint":p.tint,"size":p.size,"rotation":p.rotation,
        "attributes":attributes,"lanes":p.attrs})
}

#[cfg(feature = "author")]
pub(super) fn sample(s: &System, args: &Value) -> Check<Value> {
    let label = string(args, "emitter")?;
    let i = s.emitter(label)? as usize;
    let config = &s.info[i]["spawnPrograms"];
    if config.is_null() {
        return Err(format!("emitters.{label}.spawn.modules: no birth program"));
    }
    let ordinal = uint(args, "ordinal", 0, 0, u32::MAX)?;
    let seed = uint(args, "seed", 0, 0, u32::MAX)?;
    let position = xyz(args, "position", [0.; 3])?;
    let delivery=response::sample(s,args,i)?;
    let mut params = s.plan.params.map(|p| p.default);
    let owner = s.plan.members[i];
    for (id, slot) in &s.params {
        let n = *slot as usize;
        if s.plan.param_members[n] == owner && s.plan.params[n].binding != 0 {
            return Err(format!(
                "params.{id}: previewBirth requires manual inputs. Use report for automatically bound values"
            ));
        }
    }
    if let Some(values) = args.get("params") {
        for (id, v) in obj(values, "params")? {
            let n = (s.lookup(id)? - 1) as usize;
            if s.plan.param_members[n] != owner {
                return Err(format!("params.{id}: belongs to another member"));
            }
            params[n] = sheet::control(s, id, v)?.1;
        }
    }
    let mut trace = vec![];
    let slots = &config["slots"];
    let result = sim::preview_birth(
        &s.plan,
        i,
        seed,
        ordinal,
        position,
        params,
        delivery.as_ref(),
        |stream, values, before, after| {
            let step = &config["steps"][trace.len()];
            trace.push(
                json!({"id":step["id"],"module":step["module"],"stream":stream,
            "birthRandom":values,"before":inspect(before,slots),"after":inspect(after,slots)}),
            );
        },
    );
    let Some(row) = result else {
        let step = &config["steps"][trace.len()]["id"];
        return Err(format!(
            "emitters.{label}.spawn.modules: invalid birth at {step} or appearance"
        ));
    };
    let mut result = json!({"emitter":label,"seed":seed,"ordinal":ordinal,"position":position,"dt":sim::DT,
        "source":"isolated fixed-tick CPU birth on a stationary anchor, without parent events, scheduling, quality or live inputs",
        "gpuMeasured":false,"trace":trace,"result":inspect(&row.body,slots),
        "appearance":{"size":row.width,"tint":row.tint,"stretch":row.stretch},
        "parameterSlots":&params[..s.plan.param_count as usize]});
    if let Some(delivery)=delivery {
        result["source"]=json!("isolated fixed-tick CPU birth from a supplied event snapshot, without scheduling, quality or live inputs");
        result["event"]=args["event"].clone();
        result["eventIndex"]=args["eventIndex"].clone();
        result["position"]=args["event"]["position"].clone();
        result["eventData"]=json!(delivery.inputs());
    }
    Ok(result)
}
