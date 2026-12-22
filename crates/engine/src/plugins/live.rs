//! Development publication of one precompiled input. The browser sees
//! validated products only. No authoring code runs on the live channel.
use crate::{
    error::{Args, fault},
    live::{Snapshot, intervene},
    project,
    store::{self, Db, Session},
};
use anyhow::{Context, Result};
use serde_json::{Value, json};
use world::{InputChange, InputReview};

fn review(id: &str, old: &Snapshot, new: &Snapshot) -> Result<InputReview, String> {
    for filename in ["orders.psbc", "player.js", "player_bg.wasm", "runtime.mjs"] {
        let a = old.manifest["files"][filename]["sha256"].as_str();
        let b = new.manifest["files"][filename]["sha256"].as_str();
        if a.is_none() || a != b {
            return Err(format!("program changed or missing: {filename}"));
        }
    }
    let prior = old
        .project
        .game
        .play
        .as_ref()
        .and_then(|h| h.plugin_inputs.get(id))
        .ok_or("expected an existing bound input")?;
    InputReview::between(
        &old.project,
        &new.project,
        &InputChange {
            id: id.into(),
            expected: prior.digest.clone(),
        },
    )
}

pub(crate) fn dispatch(db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
    let applying = op == "plugin.swap";
    if applying {
        if let Some(answer) = store::receipt(
            &db.sql,
            &s.actor,
            "runtime.pluginSwap",
            store::request(a)?,
            a,
        )? {
            return Ok(answer);
        }
    }
    let from = a.text("fromBuild")?;
    let build = a.text("build")?;
    let id = a.text("id")?;
    let old = Snapshot::read(db, from, false)?;
    let new = Snapshot::read(db, build, true)?;
    let mut result = json!({"id":id,"fromBuild":from,"inputBuild":build,"fromRevision":old.revision,
        "inputRevision":new.revision,"issues":[],"compatible":true,
        "scope":"Sealed inputs, program and grants. The running guest, next tick and GPU allocations are checked at commit."});
    let review = match review(id, &old, &new) {
        Ok(v) => v,
        Err(why) => {
            result["compatible"] = json!(false);
            result["issues"] = json!([{"id":id,"message":why}]);
            return if applying {
                fault(
                    "incompatible_input",
                    "Plugin input preflight failed",
                    result,
                )
            } else {
                Ok(result)
            };
        }
    };
    result["review"] = json!(review);
    if !applying {
        return Ok(result);
    }
    let expected = a
        .get("expectedTick")
        .map(|_| a.int("expectedTick", 0))
        .transpose()?;
    let source = project::local(&new.path, &format!("app-{build}/world.json"))?;
    let digest = new.manifest["files"]["world.json"]["sha256"]
        .as_str()
        .context("missing world seal")?;
    let payload = json!({"id":id,"fromBuild":from,"inputBuild":build,"fromRevision":old.revision,
        "inputRevision":new.revision,"expectedTick":expected,"review":review,"world":source,"sha256":digest});
    intervene(db, s, "pluginSwap", a, &payload)
}
