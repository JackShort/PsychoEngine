//! `pe-cinema` — Tier-1 compiled PsychoEngine offline cinema plugin.
//!
//! First-class offline mode. Native code pins the exact build and verified
//! replay, evaluates the sequence, integrates the shared WebGPU renderer,
//! commits media receipts, and verifies output before optional compression.
use engine::{
    error::Args,
    jobs::{self, NewJob}, pack, project,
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

pub mod author;
mod acting;
mod audio;
mod audit;
mod clearance;
pub use clearance::camera_arm;
mod checkpoint;
mod clip;
mod clock;
mod delivery;
mod depth_of_field;
mod diagnostics;
mod direct;
mod framing;
mod inspection;
mod lead;
mod levels;
mod lights;
mod media;
mod metrics;
mod plan;
mod preflight;
mod progress;
mod records;
mod render;
mod sampling;
mod sheet;
pub mod stabilize;
#[cfg(test)]
mod tests;
mod timeline;
mod worker;
mod writer;

use clock::{Director, Take};
use plan::{Plan, Settings};
use timeline::Sequence;

/// Zero-sized plugin descriptor implementing `engine::plugin::AuthorPlugin`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CinemaPlugin;

/// Register `CinemaPlugin` globally as an `engine::plugin::AuthorPlugin`.
pub fn register_author() {
    engine::plugin::register_global_author_plugin(CinemaPlugin);
}

/// Register all `pe-cinema` facets (`CinemaPlugin`).
pub fn register_all() {
    register_author();
}

fn version() -> String {
    format!("{}-film-v1.5", engine::VERSION)
}

pub fn lookup(db: &Db, _s: &Session, id: &str) -> Result<Value> {
    let plan = plan::read(db, id)?;
    ensure!(
        !plan.settings.preview,
        "a preview cannot be queued or resumed as a master, make a new film.plan"
    );
    Ok(plan::summary(id, &plan))
}

/// Whether a job renders this plan or waits to.
fn busy(sql: &rusqlite::Connection, plan: &str) -> Result<bool> {
    Ok(sql.query_row(
        "select exists(select 1 from jobs where operation in ('film.render','film.resume') and state in ('queued','running') and json_extract(args,'$.plan')=?)",
        [plan],
        |r| r.get(0),
    )?)
}
/// Queue `film.render` or `film.resume`.
fn submit(db: &Db, s: &Session, op: &str, a: &Value) -> Result<Value> {
    // A repeated request keeps its answer, even if the plan is gone.
    if let Some(done) = jobs::queued(db, s, op, a)? {
        return Ok(done);
    }
    let id = a.text("plan")?;
    let plan = lookup(db, s, id)?;
    let args = json!({"plan":id,"revision":plan["revision"],"build":plan["build"],"fingerprint":plan["fingerprint"],"delivery":a["delivery"]});
    let free = |sql: &rusqlite::Connection| {
        ensure!(!busy(sql, id)?, "render already queued for this plan, use job.wait or job.cancel");
        Ok(())
    };
    let revision = plan.text("revision")?;
    jobs::submit(db, s, a, NewJob { operation: op, revision, args, answer: json!({"plan":id}), check: &free })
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
pub fn run_detailed(
    db: &Db,
    _s: &Session,
    id: &str,
    delivery: &Value,
    mut progress: impl FnMut(&Value) -> Result<()>,
) -> Result<Value> {
    let p = plan::read(db, id)?;
    let mut out = render::execute_detailed(db, id, &p, &mut progress)?;
    if delivery.is_object() {
        let frames = p.settings.frames.len();
        let progress = std::cell::RefCell::new(progress);
        let tell = |phase: &str| (progress.borrow_mut())(&json!({"phase":phase,"plan":id,"completed":frames,"total":frames}));
        tell("deliver")?;
        direct::attach(db, id, &p, &mut out)?;
        if delivery["format"] != "png" {
            // A cancelled job stops its encoder.
            let movie = delivery::encode_checked(db, id, &p, delivery, &mut || tell("deliver"), || tell("publish"))?;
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
