//! Authoring commands for animation graphs. Definitions, validation and the
//! fixed-tick runtime live in world::visual::graph.
use crate::error::{Args, id};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use world::{
    Project,
    visual::{
        Motion,
        graph::{Compiled, Graph},
    },
};

pub fn example(op: &str, a: &mut Value) {
    if op == "animation.set" || op == "animation.remove" {
        a["id"] = json!("hero")
    }
    if op == "animation.set" {
        a["value"] = json!({
            "parameters":{"speed":{"type":"float"},"jump":{"type":"trigger"}},
            "entry":"idle",
            "states":{"idle":{"clip":"idle"},"walk":{"clip":"walk"},"jump":{"clip":"jump","looping":false}},
            "transitions":[
                {"from":"*","to":"jump","when":[{"parameter":"jump"}],"blend":0.1},
                {"from":"jump","to":"idle","exit":1,"blend":0.2},
                {"from":"idle","to":"walk","when":[{"parameter":"speed","op":">","value":0.1}],"blend":0.2},
                {"from":"walk","to":"idle","when":[{"parameter":"speed","op":"<=","value":0.1}],"blend":0.2}
            ]})
    }
    if op == "animation.inspect" {
        a["id"] = json!("hero")
    }
}

fn parse(value: &Value) -> Result<Compiled> {
    ensure!(value.is_object(), "an animation graph is an object with entry, states and transitions");
    let graph: Graph = serde_json::from_value(value.clone()).context("invalid animation graph")?;
    Compiled::new(graph).map_err(anyhow::Error::msg)
}

pub fn edit(p: &mut Project, op: &str, a: &Value) -> Result<Value> {
    let name = id(a.text("id")?)?;
    let graphs = &mut p
        .game
        .play
        .as_mut()
        .or(p.game.passive.as_mut())
        .context("set game.play before adding an animation graph")?
        .animation
        .graphs;
    let (previous, summary) = match op {
        "animation.set" => {
            let compiled = parse(&a["value"])?;
            let summary = describe(name, &compiled, None);
            (graphs.insert(name.to_string(), compiled.graph), summary)
        }
        "animation.remove" => (
            Some(graphs.remove(name).context("missing animation graph")?),
            Value::Null,
        ),
        _ => bail!("unknown animation edit {op}"),
    };
    Ok(json!({"op":op,"id":name,"graphs":graphs.len(),"graph":summary,
        "previous":previous.as_ref().map(world::fingerprint)}))
}

fn describe(name: &str, compiled: &Compiled, clips: Option<&Motion>) -> Value {
    let graph = &compiled.graph;
    let states: Vec<Value> = graph
        .states
        .iter()
        .map(|(key, state)| {
            let leaving = graph
                .transitions
                .iter()
                .filter(|t| t.from == *key || t.from == "*" && t.to != *key)
                .map(|t| t.to.as_str())
                .collect::<Vec<_>>();
            let mut row = json!({"state":key,"clip":state.clip,"blend":state.blend,"speed":state.speed,
                "looping":state.looping,"entry":*key==graph.entry,"to":leaving});
            if let Some(clip) = state.clip.as_ref().and_then(|c| clips?.get(c)) {
                row["seconds"] = json!(clip.seconds);
            }
            row
        })
        .collect();
    let inertialize_transitions = graph
        .transitions
        .iter()
        .filter(|t| t.mode == world::visual::TransitionMode::Inertialize)
        .count();
    let mut row = json!({"id":name,"entry":graph.entry,"parameters":graph.parameters,
        "states":states,"blends":graph.blends,"events":graph.events,
        "transitions":graph.transitions.len(),"inertializeTransitions":inertialize_transitions,
        "clips":compiled.clips(),
        "digest":world::fingerprint(graph)});
    if let Some(clips) = clips {
        let missing: Vec<&str> = compiled
            .clips()
            .into_iter()
            .filter(|c| !clips.contains_key(*c))
            .collect();
        row["compatible"] = json!(missing.is_empty());
        row["missing"] = json!(missing);
    }
    row
}

/// Check stored graphs or an inline value, optionally against the clips of
/// one prepared model. Nothing here advances or changes a run.
pub fn inspect(p: &Project, rev: &str, a: &Value) -> Result<Value> {
    let clips = match a.opt("model") {
        Some(model) => {
            let asset = p
                .assets
                .get(model)
                .with_context(|| format!("unknown model asset {model}"))?;
            let motion = asset
                .settings
                .get("motion")
                .with_context(|| format!("{model} has no clip timing. Prepare or import it as a model"))?;
            Some(serde_json::from_value::<Motion>(motion.clone()).context("invalid motion metadata")?)
        }
        None => None,
    };
    let named = a.opt("id");
    let mut rows = vec![];
    if let Some(value) = a.get("value") {
        rows.push(describe(named.unwrap_or("preview"), &parse(value)?, clips.as_ref()));
    } else {
        let stored = p.game.host().map(|play| &play.animation.graphs);
        if let Some(key) = named {
            ensure!(
                stored.is_some_and(|m| m.contains_key(key)),
                "unknown animation graph {key}"
            );
        }
        for (key, graph) in stored.into_iter().flatten() {
            if named.is_none_or(|want| want == key) {
                let compiled = Compiled::new(graph.clone()).map_err(anyhow::Error::msg)?;
                rows.push(describe(key, &compiled, clips.as_ref()));
            }
        }
    }
    let verdict = if rows.iter().any(|r| r["compatible"] == false) {
        "missing_clips"
    } else {
        "ok"
    };
    Ok(json!({"revision":rev,"graphs":rows,"verdict":verdict,
        "preview":a.get("value").is_some(),"model":a.opt("model")}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> Project {
        let mut p = world::fixtures::example();
        p.game.play = Some(world::Play::default());
        p.assets.insert(
            "rig".into(),
            serde_json::from_value(json!({"format":"model","source":"rig.model","license":"Test","digest":"test",
                "settings":{"motion":{"idle":{"seconds":1.0},"walk":{"seconds":0.8}}}}))
            .unwrap(),
        );
        p
    }

    #[test]
    fn graphs_are_set_checked_against_a_model_and_removed() {
        let mut p = project();
        let mut request = json!({});
        example("animation.set", &mut request);
        let result = edit(&mut p, "animation.set", &request).unwrap();
        assert_eq!(result["graphs"], 1);
        assert_eq!(result["previous"], Value::Null);
        assert_eq!(result["graph"]["clips"], json!(["idle", "jump", "walk"]));
        p.game.play.as_ref().unwrap().validate().unwrap();
        // The stored form round-trips through the project file format.
        let text = serde_json::to_string(&p.game).unwrap();
        let game: world::Game = serde_json::from_str(&text).unwrap();
        assert_eq!(game.play, p.game.play);

        let report = inspect(&p, "r1", &json!({"id":"hero","model":"rig"})).unwrap();
        assert_eq!(report["verdict"], "missing_clips");
        assert_eq!(report["graphs"][0]["missing"], json!(["jump"]));
        let walk = &report["graphs"][0]["states"][2];
        assert_eq!((walk["state"].as_str(), walk["seconds"].as_f64()), (Some("walk"), Some(0.800000011920929)));
        assert_eq!(walk["to"], json!(["jump", "idle"]));
        assert_eq!(inspect(&p, "r1", &json!({})).unwrap()["verdict"], "ok");
        assert!(inspect(&p, "r1", &json!({"id":"villain"})).is_err());
        assert!(inspect(&p, "r1", &json!({"model":"none"})).is_err());

        // A rejected replacement leaves the stored graph alone.
        let mut bad = request.clone();
        bad["value"]["entry"] = json!("run");
        let error = edit(&mut p, "animation.set", &bad).unwrap_err();
        assert!(format!("{error:#}").contains("entry"), "{error:#}");
        bad["value"] = json!({"entry":"idle","states":{"idle":{"clip":"idle","pace":2}}});
        assert!(edit(&mut p, "animation.set", &bad).is_err());
        let preview = inspect(&p, "r1", &json!({"value":request["value"],"model":"rig"})).unwrap();
        assert_eq!((preview["preview"].as_bool(), preview["graphs"][0]["id"].as_str()), (Some(true), Some("preview")));

        // A blend tree counts every child clip against the model.
        let mut blended = request.clone();
        blended["value"]["states"]["walk"] = json!({"blend":"gait"});
        blended["value"]["blends"] = json!({"gait":{"kind":"1d","parameter":"speed","children":[
            {"clip":"walk","at":1.2},{"clip":"run","at":3.1}]}});
        let preview = inspect(&p, "r1", &json!({"value":blended["value"],"model":"rig"})).unwrap();
        assert_eq!(preview["graphs"][0]["missing"], json!(["jump", "run"]));
        assert_eq!(preview["graphs"][0]["states"][2]["blend"], "gait");
        assert_eq!(preview["graphs"][0]["blends"]["gait"]["kind"], "1d");
        blended["value"]["blends"]["gait"]["children"][0]["at"] = json!(4);
        let error = edit(&mut p, "animation.set", &blended).unwrap_err();
        assert!(format!("{error:#}").contains("blends.gait"), "{error:#}");

        let again = edit(&mut p, "animation.set", &request).unwrap();
        assert!(again["previous"].is_string());
        // Inertialization transition mode validates and is reported in describe.
        let mut inert = request.clone();
        inert["value"]["transitions"][0]["mode"] = json!("inertialize");
        let res = edit(&mut p, "animation.set", &inert).unwrap();
        assert_eq!(res["graph"]["inertializeTransitions"], 1);
        inert["value"]["transitions"][0]["mode"] = json!("snap");
        assert!(edit(&mut p, "animation.set", &inert).is_err());

        let removed = edit(&mut p, "animation.remove", &json!({"id":"hero"})).unwrap();
        assert_eq!(removed["graphs"], 0);
        assert!(edit(&mut p, "animation.remove", &json!({"id":"hero"})).is_err());
        assert_eq!(serde_json::to_value(&p.game.play).unwrap().get("animation"), None);
    }
}
