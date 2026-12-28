//! `fluid.build` and `fluid.inspect`.
//!
//! A recipe lives in the project's documents, so it has revisions, merges and
//! never goes into a game. What it makes is worked out again when it is asked
//! for, and kept in `.engine/fluid` as long as there is room.
mod bake;
mod film;
mod guide;
mod lens;
mod models;
mod motion;
mod sheet;
mod tool;
mod views;

use crate::{
    doc::Doc,
    fault::Fault,
    order::{CHANNELS, Channel, Run},
    recipe,
};
use anyhow::{Result, ensure};
use engine::{
    error::{self, Args, fault, page, page_query},
    evidence,
    jobs::{self, JobKind, NewJob},
    plugin::{AuthorPlugin, CommandDef, CommandRegistry, register_global_author_plugin},
    project,
    store::{self, Db, Session},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::{io::Cursor, sync::Arc};
use world::{Project, plugin::PluginId};

const KIND: &str = "fluid-studio";
pub const QUALITIES: &[(&str, f32)] = &[("draft", 2.), ("standard", 1.), ("high", 0.5)];
pub const WHAT: &[&str] = &["pictures", "numbers", "recipe"];
/// Artifacts travel over MCP in one 256 KiB read.
const MAX_THUMBNAIL: usize = 262_144;
/// How long an answer waits for its simulation before it names the job.
const WAIT: u32 = 60_000;

/// A recipe in the project.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    kind: String,
    version: u32,
    source: String,
    /// Values that differ from the recipe's own.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    params: Map<String, Value>,
    quality: String,
}
impl Record {
    fn run(&self, db: &Db, p: &Project) -> Result<recipe::Run> {
        let Some((_, scale)) = QUALITIES.iter().find(|q| q.0 == self.quality) else {
            let known: Vec<&str> = QUALITIES.iter().map(|q| q.0).collect();
            return Err(explain(crate::fault::unknown("quality", &self.quality, &known)));
        };
        let mut made = recipe::scaled(&self.source, &self.params, *scale).map_err(explain)?;
        models::resolve(db, p, &mut made.doc)?;
        Ok(made)
    }
}
#[allow(clippy::boxed_local, reason = "faults travel boxed")]
fn explain(f: Box<Fault>) -> anyhow::Error {
    match serde_json::to_value(&*f) {
        Ok(v) => error::Fault(v).into(),
        Err(e) => e.into(),
    }
}
fn stored(p: &Project, id: &str) -> Result<Record> {
    let known = |v: &Value| v["kind"] == KIND;
    if let Some(v) = p.documents.get(id).filter(|v| known(v)) {
        return Ok(serde_json::from_value(v.clone())?);
    }
    let all: Vec<&str> = p.documents.iter().filter(|(_, v)| known(v)).map(|(k, _)| k.as_str()).collect();
    let fix = crate::fault::nearest(id, &all).map_or("Make it with fluid.build".to_owned(), |n| format!("id: \"{n}\""));
    fault("unknown_fluid", &format!("There is no fluid `{id}` in this revision."), json!({"fix":fix,"known":all}))
}

pub fn build(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let mut out = db.edit(s, "fluid.build", a, |p| apply(db, p, a))?;
    let mut lean = out["details"].take();
    for key in ["revision", "stageId", "unchanged", "dryRun"] {
        if let Some(v) = out.get(key) {
            lean[key] = v.clone();
        }
    }
    let Some(revision) = out.opt("revision").filter(|_| !a.flag("dryRun") && !a.flag("stage")) else { return Ok(lean) };
    let mut ask = json!({"id":a["id"],"revision":revision});
    for key in ["views", "moments", "channels", "waitMs", "background"] {
        if let Some(v) = a.get(key) {
            ask[key] = v.clone();
        }
    }
    // The recipe is saved by now, so a simulation that fails is no error of
    // the edit. It says itself what to change.
    let shown = inspect(db, s, &ask).unwrap_or_else(|e| json!({"failed":error::message("fluid.inspect", &e)}));
    if let (Some(to), Value::Object(from)) = (lean.as_object_mut(), shown) {
        to.extend(from);
    }
    Ok(lean)
}
fn apply(db: &Db, p: &mut Project, a: &Value) -> Result<Value> {
    let id = error::id(a.text("id")?)?;
    ensure!(a.opt("source").is_none() || a.opt("path").is_none(), "give source or path, not both");
    let given = match a.opt("path") {
        Some(path) => Some(std::fs::read_to_string(project::local(&db.root, path)?).map_err(|e| anyhow::anyhow!("cannot read {path}: {e}"))?),
        None => a.opt("source").map(str::to_owned),
    };
    let taken = p.documents.get(id).is_some_and(|v| v["kind"] != KIND);
    if taken {
        return fault("id_taken", &format!("`{id}` is another document of this project."), json!({"fix":format!("id: \"{id}-smoke\"")}));
    }
    let before = p.documents.contains_key(id).then(|| stored(p, id)).transpose()?;
    let mut record = match (given, before) {
        (Some(source), old) => Record { source, ..old.unwrap_or_else(|| Record { kind: KIND.into(), version: 1, source: String::new(), params: Map::new(), quality: "standard".into() }) },
        (None, Some(old)) => old,
        (None, None) => return fault("source_required", &format!("`{id}` is new, so it needs a recipe."), json!({"fix":"source: \"source(\\\"smoke\\\", sphere(0.1).at(0, 0.1, 0), { smoke: 1, heat: 200 })\". See guide \"fluid\""})),
    };
    if let Some(more) = a.get("params").and_then(Value::as_object) {
        for (k, v) in more {
            if v.is_null() { record.params.remove(k) } else { record.params.insert(k.clone(), v.clone()) };
        }
    }
    if let Some(q) = a.opt("quality") {
        record.quality = q.to_owned();
    }
    let made = record.run(db, p)?;
    // A wish for pictures that cannot be is refused before anything is saved.
    views::sheets(&made.doc, a).map_err(explain)?;
    p.documents.insert(id.to_owned(), serde_json::to_value(&record)?);
    let mut out = json!({"id":id,"quality":record.quality,"cell":made.doc.cell,"seconds":f64::from(made.doc.frames()) / f64::from(made.doc.fps),"params":values(&made, &record)});
    if !made.logs.is_empty() {
        out["logs"] = json!(made.logs);
    }
    Ok(out)
}
fn values(made: &recipe::Run, record: &Record) -> Value {
    let mut all = made.params.clone();
    all.extend(record.params.clone());
    Value::Object(all)
}

pub fn inspect(db: &Db, s: &Session, a: &Value) -> Result<Value> {
    let rev = a.opt("revision").unwrap_or(&s.head).to_owned();
    let id = error::id(a.text("id")?)?;
    let p = store::read(&db.sql, &rev)?;
    let record = stored(&p, id)?;
    let made = record.run(db, &p)?;
    let what = a.opt("what").unwrap_or("pictures");
    match what {
        "recipe" => return Ok(json!({"id":id,"revision":rev,"what":what,"source":record.source,"params":values(&made, &record),"quality":record.quality})),
        "pictures" | "numbers" => {}
        _ => return Err(explain(crate::fault::unknown("what", what, WHAT))),
    }
    let mut ask = a.clone();
    ask["revision"] = json!(rev);
    let place = tool::place(db, &made.doc)?;
    let sheets = views::sheets(&made.doc, &ask).map_err(explain)?;
    let frames: Vec<u32> = sheets.iter().flat_map(|s| s.shots.iter().map(|s| s.frame)).collect();
    if place.has(&frames) || s.require("execute").is_err() {
        return look(db, s, &ask, &mut |_| Ok(()));
    }
    let mut request = ask.clone();
    if store::request(&request).is_err() {
        // Nobody retries a look. The same one a second time finds the result.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
        request["requestKey"] = json!(format!("fluid/{id}/{now}"));
    }
    let job = jobs::submit(db, s, &request, NewJob { operation: "fluid.inspect", revision: &rev, args: json!({"request":ask}), answer: json!({}), check: &|_| Ok(()) })?;
    wait_for(db, s, a, &job, json!({"revision":rev,"what":what}))
}
/// The answer of a job if it comes soon, else where to ask for it. `about`
/// says what the job is for.
fn wait_for(db: &Db, s: &Session, a: &Value, job: &Value, about: Value) -> Result<Value> {
    let wait = if a.flag("background") { 0 } else { a.int("waitMs", WAIT)? };
    let state = jobs::wait(db, s, &json!({"job":job["id"],"timeoutMs":wait}))?;
    match state.opt("state") {
        Some("succeeded") => Ok(state["result"].clone()),
        Some("failed") => Err(error::Fault(state["error"].clone()).into()),
        Some("cancelled") => fault("cancelled", "The simulation was stopped.", json!({})),
        _ => {
            let mut out = json!({
                "id": a["id"], "job": job["id"], "state": "running", "progress": state["progress"],
                "next": "job.wait returns the answer when it is done. job.cancel stops the simulation.",
            });
            if let (Some(out), Value::Object(about)) = (out.as_object_mut(), about) {
                out.extend(about);
            }
            Ok(out)
        }
    }
}

/// Simulate if nothing is kept, draw, and say how it went.
fn look(db: &Db, s: &Session, a: &Value, watch: tool::Watch) -> Result<Value> {
    let (id, rev) = (a.text("id")?, a.text("revision")?);
    let what = a.opt("what").unwrap_or("pictures");
    let p = store::read(&db.sql, rev)?;
    let made = stored(&p, id)?.run(db, &p)?;
    let doc = &made.doc;
    let place = tool::place(db, doc)?;
    let sheets = if what == "numbers" { vec![] } else { views::sheets(doc, a).map_err(explain)? };
    // Moments that somebody will most likely ask for next.
    let keep = views::sheets(doc, &json!({})).map_err(explain)?.iter().flat_map(|s| s.shots.iter().map(|s| s.frame)).collect();
    let shots = sheets.iter().flat_map(|s| s.shots.iter().cloned()).collect();
    let mut drawn = tool::work(db, &place, doc, keep, shots, watch)?;
    let mut out = report(doc, &drawn.run);
    for (k, v) in [("id", id), ("revision", rev), ("what", what)] {
        out[k] = json!(v);
    }
    if what == "numbers" {
        let rows = drawn.run.moments.iter().map(|m| {
            let mut row = json!(m);
            row["seconds"] = json!(f64::from(m.frame) / f64::from(doc.fps));
            row
        });
        let bind = format!("{}/{}", drawn.run.digest, world::fingerprint(&page_query(a, &["limit", "waitMs", "background", "requestKey"])));
        let paged = page(rows.collect(), &bind, a)?;
        for key in ["rows", "total", "truncated", "cursor"] {
            out[key] = paged[key].clone();
        }
        return Ok(out);
    }
    for sheet in &sheets {
        let mine = drawn.pictures.drain(..sheet.shots.len()).collect();
        if let Some(image) = sheet.compose(mine) {
            keep_picture(db, s, image, json!({"fluid":id,"revision":rev,"what":sheet.what}), &mut out)?;
        }
    }
    Ok(out)
}
fn round(x: f64) -> f64 {
    let scale = 10f64.powi(3 - x.abs().max(1e-12).log10().floor() as i32);
    (x * scale).round() / scale
}
/// The numbers that tell whether a simulation can be trusted, and what it cost.
fn report(doc: &Doc, run: &Run) -> Value {
    let t = &run.tally;
    let most = |f: fn(&crate::order::Moment) -> f32| run.moments.iter().map(f).fold(0f32, f32::max);
    let mut out = json!({
        "digest": run.digest,
        "frames": run.moments.len(),
        "bricks": t.bricks_most,
        "cells": t.cells_most,
        "memoryMiB": t.bytes >> 20,
        "smoke": round(run.moments.last().map_or(0., |m| m.smoke)),
        "hottest": most(|m| m.hottest).round(),
        "fastest": round(most(|m| m.fastest).into()),
        "size": run.range.map(|(a, b)| [0, 1, 2].map(|k| round(f64::from(b[k] - a[k])))),
        "divergence": {"mean": round(t.swelling_mean.into()), "worst": round(t.swelling.into()), "share": round(t.swelling_share.into())},
        "steps": t.steps,
        "took": round(t.seconds),
        "card": run.card,
    });
    let mut told = models::notices(doc);
    if let Some(l) = &run.limited {
        let at = f64::from(l.frame) / f64::from(doc.fps);
        out["limited"] = json!({"at":round(at),"bricks":l.bricks,"room":l.room,"needsMiB":l.needs});
        told.push(format!(
            "The memory was full at {:.2} s, so the simulation ends there. This moment needs {} bricks and there is room for {}. Set fluid({{ memory: {} }}) in MiB or more, use larger cells, or let smoke fade.",
            at,
            l.bricks,
            l.room,
            (l.needs * 3 / 2).next_multiple_of(256)
        ));
    }
    if t.hurried > 0 {
        told.push(format!("{} frames moved too fast for their steps and are less exact. Use larger cells, a higher fps, or less speed or pressure.", t.hurried));
    }
    if t.corrected > 0.03 {
        told.push(format!("A step changed the amount of smoke by {:.1} % before it was corrected. A finer cell keeps thin smoke better.", t.corrected * 100.));
    }
    if t.swelling_mean > 0.2 {
        told.push("Gas is pressed into a place that it cannot leave, so it is squeezed. Give a closed room an opening, or its source no pressure and less heat.".into());
    }
    if let Some(seam) = &run.seam {
        out["seam"] = json!({"difference":round(seam.seam.into()),"betweenFrames":round(seam.step.into())});
        if seam.seam > seam.step {
            told.push("The end of the loop differs from its beginning by more than two frames that follow each other. Use a longer blend.".into());
        }
    }
    if let Some(r) = &doc.repeat {
        let smoke = run.moments.iter().map(|m| m.smoke);
        let (least, most) = (smoke.clone().fold(f64::MAX, f64::min), smoke.fold(0., f64::max));
        let enough = (r.seconds + r.blend).max(2.);
        if doc.warm < enough && most > 1.4 * least {
            told.push(format!("The loop begins while the gas still grows, so it rises and starts over: {:.0} % more smoke at its height. Leave `warm` out of fluid(…), or give at least {enough:.1} s.", (most / least.max(1e-9) - 1.) * 100.));
        } else if let Some((begins, reaches)) = climbs(run) {
            let warm = (doc.warm * 1.5 + r.seconds).min(120.).ceil();
            told.push(format!("The gas still climbs while the loop plays: it is {begins:.1} m tall at the start and {reaches:.1} m later, so it sinks back each time. fluid({{ warm: {warm} }}) lets it come to rest first, and gas({{ fade: … }}) keeps it lower."));
        }
    }
    if run.range.is_none() {
        told.push("Nothing is thick enough to be seen. Give the source more smoke, or look({ density: … }) a higher value.".into());
    }
    if !told.is_empty() {
        out["notices"] = json!(told);
    }
    out
}

/// How tall the gas is when a loop begins and at its tallest, if that differs
/// by more than flames and puffs do.
fn climbs(run: &Run) -> Option<(f32, f32)> {
    let mut tall = run.moments.iter().map(|m| m.visible.map_or(0., |(low, high)| high[1] - low[1]));
    let begins = tall.next()?;
    let reaches = tall.fold(begins, f32::max);
    (reaches > 1.3 * begins).then_some((begins, reaches))
}

fn jpeg(image: &image::RgbaImage) -> Result<Vec<u8>> {
    let mut image = image::DynamicImage::ImageRgba8(image.clone()).to_rgb8();
    loop {
        for quality in [90, 80, 68] {
            let mut out = vec![];
            image::codecs::jpeg::JpegEncoder::new_with_quality(Cursor::new(&mut out), quality).encode_image(&image)?;
            if out.len() <= MAX_THUMBNAIL {
                return Ok(out);
            }
        }
        let (w, h) = (image.width() * 3 / 4, image.height() * 3 / 4);
        ensure!(w > 64 && h > 64, "the preview cannot be made small enough to send");
        image = image::imageops::resize(&image, w, h, image::imageops::FilterType::Triangle);
    }
}
/// A file for people at a terminal, and a thumbnail that is sent as an image.
fn keep_picture(db: &Db, s: &Session, image: image::RgbaImage, about: Value, out: &mut Value) -> Result<()> {
    let mut png = vec![];
    image.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)?;
    let item = evidence::retain(db, &s.head, "image/png", &png, about)?;
    let file = project::local(&db.root, &format!(".engine/previews/{}.png", item.text("id")?))?;
    project::atomic(&file, &png)?;
    let small = evidence::retain(db, &s.head, "image/jpeg", &jpeg(&image)?, json!({"previewOf":item["id"]}))?;
    for (key, value) in [("previews", json!(file)), ("thumbnails", small["id"].clone())] {
        match &mut out[key] {
            Value::Array(list) => list.push(value),
            slot => *slot = json!([value]),
        }
    }
    Ok(())
}

type Work = fn(&Db, &Session, &Value, tool::Watch) -> Result<Value>;

#[derive(Clone, Copy, Debug, Default)]
pub struct FluidStudioPlugin;

fn commands() -> [CommandDef; 4] {
    [
        CommandDef {
            name: "fluid.build",
            domain: "fluid",
            grant: "stage",
            effect: "edit",
            signature: "base id source? path? params?:object quality? views?:array moments? channels?:array waitMs?:integer background?:boolean",
            result: "id revision digest frames:integer bricks:integer cells:integer memoryMiB:integer smoke:number hottest:number fastest:number size:array divergence:object took:number seam?:object limited?:object notices:array previews:array thumbnails:array job? state? failed?:object",
            summary: "Simulate smoke, fire or an explosion from a recipe and see it: sources, burning, forces, wind and loops on sparse bricks. Returns a strip of moments, views from several sides and measured errors. Omit source to run the stored recipe with new params. Read guide fluid first.",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                build(db, s, args)
            }),
        },
        CommandDef {
            name: "fluid.inspect",
            domain: "fluid",
            grant: "read",
            effect: "read",
            signature: "id revision? what? views?:array moments? channels?:array waitMs?:integer background?:boolean limit?:integer cursor? requestKey?",
            result: "id revision what digest rows:array source params:object notices:array previews:array thumbnails:array job? state?",
            summary: "Look at a simulated fluid at any revision: any views, moments and channels (beauty, density, temperature, fuel, velocity, vorticity, slice, gas) on one sheet, numbers for every frame, or its recipe.",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                inspect(db, s, args)
            }),
        },
        CommandDef {
            name: bake::OP,
            domain: "fluid",
            grant: "stage",
            effect: "edit",
            signature: "base id as? license? author? entity? position?:array light?:boolean view? hide?:boolean frames?:integer ease?:number size?:integer volumeEdge?:integer heatRange?:array holdFrom?:integer maxBytes?:integer waitMs?:integer background?:boolean requestKey",
            result: "asset id revision sheet?:object emitter?:object volume?:object gas?:object light?:object place?:array size?:array bytes:integer graphicsBytes?:integer voxelBytes?:integer sharpFrom?:number notices?:array previews?:array thumbnails?:array job? state?",
            summary: "Bake a simulation into a film and Emitter, or use volumeEdge (24, 32, 48) for an animated 3D volume and Gas component the camera can enter. Give an entity to place it. See guide fluid games.",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                bake::bake(db, s, args)
            }),
        },
        CommandDef {
            name: "fluid.export",
            domain: "fluid",
            grant: "execute",
            effect: "export",
            signature: "asset path revision? replace?:boolean requestKey",
            result: "asset revision files:array",
            summary: "Write a film that fluid.bake made beneath dist, for other programs: one PNG with a JSON description beside it.",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                bake::export(db, s, args)
            }),
        },
    ]
}
impl AuthorPlugin for FluidStudioPlugin {
    fn id(&self) -> PluginId {
        "fluid-studio"
    }
    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        commands().into_iter().try_for_each(|c| reg.register(c))?;
        reg.with_pictures(&["fluid.build", "fluid.inspect", bake::OP])
    }
    fn enrich_input_schema(&self, name: &str, schema: &mut Value) {
        if name.starts_with("fluid.") {
            guide::schema(name, schema);
        }
    }
    fn enrich_example(&self, name: &str, example: &mut Value) {
        if name.starts_with("fluid.") {
            guide::example(name, example);
        }
    }
    fn topics(&self) -> &'static [&'static str] {
        guide::TOPICS
    }
    fn guide(&self, topic: &str) -> Option<&'static str> {
        guide::read(topic)
    }
    fn search_words(&self, phrase: &str, words: &[&str]) -> &'static [&'static str] {
        guide::search_words(phrase, words)
    }
    fn job(&self, operation: &str) -> Option<JobKind> {
        let (run, recovery): (Work, _) = match operation {
            "fluid.inspect" => (|db, s, args, watch| look(db, s, &args["request"], watch), "Follow the fix if there is one, then ask again with fluid.build or fluid.inspect"),
            bake::OP => (|db, s, args, watch| bake::job(db, s, &args["request"], watch), "Follow the fix if there is one, then send the request again with a new requestKey"),
            _ => return None,
        };
        Some(JobKind { run, module: "fluid-studio", recovery })
    }
}
/// Idempotent.
pub fn register_all() {
    register_global_author_plugin(FluidStudioPlugin);
}

/// Names for the schema.
fn channel_names() -> Vec<&'static str> {
    debug_assert!(CHANNELS[0].1 == Channel::Beauty);
    CHANNELS.iter().map(|c| c.0).collect()
}
