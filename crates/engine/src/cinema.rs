//! First-class offline mode. Native code pins the exact build and verified
//! replay, evaluates the sequence, integrates the shared WebGPU renderer,
//! commits media receipts, and verifies output before optional compression.
use crate::{
    error::Args,
    jobs, pack, project,
    store::{self, Db, Session},
};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};
use world::{Project, Recording};

mod acting;
mod audio;
mod audit;
mod clearance;
pub(crate) use clearance::camera_arm;
mod clip;
mod clock;
mod delivery;
pub(crate) use delivery::{ClipSpec, encode_clip};
mod depth_of_field;
mod diagnostics;
mod direct;
mod history;
mod framing;
mod inspection;
mod levels;
mod lights;
mod media;
pub(crate) use media::{resample_stereo_wav, validate_wav};
mod metrics;
mod plan;
mod preflight;
mod progress;
mod records;
mod render;
mod sampling;
mod sheet;
pub(crate) mod stabilize;
#[cfg(test)]
mod tests;
mod timeline;
mod worker;
use clock::{Director, Take};
use plan::{Plan, Settings};
use timeline::Sequence;

fn version() -> String {
    format!("{}-film-v1.5", env!("CARGO_PKG_VERSION"))
}

pub fn lookup(db: &Db, _s: &Session, id: &str) -> Result<Value> {
    let plan = plan::read(db, id)?;
    ensure!(
        !plan.settings.preview,
        "a preview cannot be queued or resumed as a master, make a new film.plan"
    );
    Ok(plan::summary(id, &plan))
}
pub fn run(
    db: &Db,
    _s: &Session,
    id: &str,
    progress: impl FnMut(u32, u32) -> Result<()>,
) -> Result<Value> {
    render::execute(db, id, &plan::read(db, id)?, progress)
}
/// Publish bounded frame and pass telemetry through the same lease heartbeat
/// as job cancellation. The original two-count callback remains available.
pub(crate) fn run_detailed(
    db: &Db,
    _s: &Session,
    id: &str,
    delivery: &Value,
    mut progress: impl FnMut(&Value) -> Result<()>,
) -> Result<Value> {
    let p = plan::read(db, id)?;
    let mut out = render::execute_detailed(db, id, &p, &mut progress)?;
    if delivery.is_object() {
        progress(&json!({"phase":"deliver","plan":id,"completed":p.settings.frames.len(),"total":p.settings.frames.len()}))?;
        direct::attach(db, id, &p, &mut out)?;
        if delivery["format"] != "png" {
            let movie = delivery::encode_checked(db, id, &p, delivery, || {
                progress(&json!({"phase":"publish","plan":id,"completed":p.settings.frames.len(),"total":p.settings.frames.len()}))
            })?;
            out["videoPath"] = json!(project::local(&db.root, movie.text("path")?)?);
            if p.settings.has("wav") {
                out["audioPath"] = json!(project::local(&db.root, &format!("{}/mix.wav", plan::root(id)))?);
            }
            out["encoding"] = movie;
        } else if p.settings.has("wav") {
            out["audioPath"] = json!(project::local(&db.root, &format!("{}/mix.wav", plan::root(id)))?);
        }
    }
    Ok(out)
}
pub fn dispatch(db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
    match op {
        "sequence.create" | "sequence.patch" | "sequence.read" => timeline::edit(db, s, op, a),
        "sequence.validate" | "sequence.sample" => plan::inspect(db, s, op, a),
        "film.direct" => direct::direct(db, s, a),
        "film.preflight" => preflight::read(db, s, a),
        "film.replay" => audit::replay(db, s, a),
        "film.diff" => audit::diff(db, s, a),
        "film.schedule" => audit::schedule(db, a),
        "film.compare" => diagnostics::compare(db, a),
        "film.inspect" => diagnostics::inspect(db, s, a),
        "film.metrics" => metrics::read(db, s, a),
        "film.audio" => audio::inspect(db, s, a),
        "film.verify" => {
            let id = a.text("plan")?;
            records::verify(db, id, &plan::read(db, id)?)
        }
        "film.preview" | "film.plan" | "film.encode" => {
            if let Some(old) = store::receipt(&db.sql, &s.actor, op, store::request(a)?, a)? {
                return Ok(old);
            }
            let response = if op == "film.encode" {
                let id = a.text("plan")?;
                let plan = plan::read(db, id)?;
                ensure!(
                    records::verify(db, id, &plan)?["valid"] == true,
                    "complete and verify the master before encoding"
                );
                delivery::encode(db, id, &plan, a)?
            } else {
                let (id, plan) = plan::create(db, s, a, op == "film.preview")?;
                if op == "film.preview" {
                    let mut proof = render::execute(db, &id, &plan, |_, _| store::check_active(&db.sql, s))?;
                    direct::attach(db, &id, &plan, &mut proof)?;
                    proof
                } else {
                    plan::summary(&id, &plan)
                }
            };
            store::once(&db.sql, &s.actor, op, a, |sql| {
                store::check_active(sql, s)?;
                store::event(
                    sql,
                    op,
                    &s.actor,
                    &json!({"plan":response["plan"],"build":response["build"]}),
                )?;
                Ok(response)
            })
        }
        _ => bail!("unknown film command"),
    }
}
