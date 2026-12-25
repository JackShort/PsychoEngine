//! `pe-light-baker`: `scene.bake` follows the light of a level with the path
//! tracer and keeps what arrives at its fixed surfaces as an asset. A build
//! lays that into the level (`engine::baked_light`), and the renderer samples
//! it. `scene.bakes` says which bakes a project has and what made one old.
//!
//! For authoring only. The tracing runs in the authoring player.
mod bake;
mod folder;
mod worst;

use anyhow::Result;
use engine::{
    error::Args,
    jobs::JobKind,
    plugin::{AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry, register_global_author_plugin},
};
use serde_json::{Value, json};
use std::sync::Arc;
use world::plugin::PluginId;

pub struct LightBakerPlugin;

const GUIDE: &str = include_str!("guide.md");

fn commands() -> [CommandDef; 2] {
    [
        CommandDef {
            name: "scene.bake",
            domain: "scene",
            grant: "stage",
            effect: "edit",
            signature: "base level? id? texelsPerMeter?:number margin?:integer maxTriangles?:integer pageEdge?:integer samples?:integer bounces?:integer clamp?:number smooth?:integer shared?:boolean probeSpacing?:number reflectionEdge?:integer seed?:integer again?:boolean compare?:boolean background?:boolean distribute?:boolean requestKey",
            result: "asset level? state revision? parts?:integer texels?:integer probes?:object reflections?:object noise?:number dropped?:number seconds?:number bytes?:object atlas?:object left?:array notTraced?:array carried?:integer kept?:integer traced?:integer worst?:object previews?:array thumbnails?:array old?:array",
            summary: "Follow bounced light, skylight and glowing surfaces of a level with the path tracer, and keep what arrives at its fixed parts. The game samples it and traces nothing. Sun and lamps stay live. The answer brings the place that is farthest from the traced picture. Set background for a job with progress; job.cancel stops it and the same request carries on. See guide baked light.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, a: &Value| bake::bake(ctx.db()?, ctx.session()?, a)),
        },
        CommandDef {
            name: "scene.bakes",
            domain: "scene",
            grant: "read",
            effect: "read",
            signature: "revision?",
            result: "revision bakes:array",
            summary: "List the bakes of the project's levels: whether each still holds, and what in the scene changed since.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, a: &Value| {
                let (revision, p) = ctx.read_project(a.opt("revision"))?;
                bake::list(ctx.root()?, &p, &revision)
            }),
        },
    ]
}

impl AuthorPlugin for LightBakerPlugin {
    fn id(&self) -> PluginId {
        "light-baker"
    }
    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        commands().into_iter().try_for_each(|c| reg.register(c))
    }
    fn job(&self, operation: &str) -> Option<JobKind> {
        (operation == "scene.bake").then_some(JobKind {
            run: |db, s, args, watch| bake::job(db, s, &args["request"], watch),
            module: "light-baker",
            recovery: "Send the same request with a new requestKey. It carries on with the parts that were finished",
        })
    }
    fn enrich_input_schema(&self, name: &str, schema: &mut Value) {
        if name != "scene.bake" {
            return;
        }
        let p = &mut schema["properties"];
        let mut say = |key: &str, text: &str| p[key]["description"] = json!(text);
        say("level", "Which level of a project that has levels. The opening one by default.");
        say("id", "Name of the asset. baked-light by default, or baked-light-LEVEL.");
        say("texelsPerMeter", "How fine the light is stored, 12 by default. 4 keeps a large level small, 24 holds the shadow of a table leg. Later bakes keep the last value, as with the settings below.");
        say("margin", "Texels between two charts, 2 by default.");
        say("maxTriangles", "Parts with more keep the live light, 65536 by default.");
        say("pageEdge", "Longest side of an atlas page, 4096 by default.");
        say("samples", "Paths for each texel, 256 by default.");
        say("bounces", "Times a path may scatter, 8 by default.");
        say("clamp", "The brightest one path may be, against single bright specks. Off by default, as it takes away light.");
        say("smooth", "Rounds of the noise filter, 4 by default, 0 for none.");
        say("shared", "Keep one direction of light for all colors of a texel instead of one for each. Half the bytes.");
        say("probeSpacing", "Meters between the probes that light whatever moves through the level, 0.5 by default, 0 for none. Farther apart in a level that would need more than 32768.");
        say("reflectionEdge", "Texels along a face of the picture that each reflection volume of the environment gets: 16, 32, 64 (default), 128, 256 or 512. 0 keeps the live ones.");
        say("again", "Bake even though nothing has changed.");
        say("compare", "Look through the level afterward and answer with the place that is farthest from the traced picture: the game, the traced picture and a map of the difference side by side. True by default.");
        say("background", "Return a job at once: job.wait and job.status show how far it is, job.cancel stops it.");
        say("distribute", "Whether the light may ship with the game, true by default.");
        for (key, low, high) in bake::LIMITS {
            (p[key]["minimum"], p[key]["maximum"]) = (json!(low), json!(high));
        }
    }
    fn enrich_example(&self, name: &str, example: &mut Value) {
        if name == "scene.bake" {
            example["texelsPerMeter"] = json!(12);
            example["samples"] = json!(256);
            example["background"] = json!(true);
        }
    }
    fn topics(&self) -> &'static [&'static str] {
        &["baked light"]
    }
    fn guide(&self, topic: &str) -> Option<&'static str> {
        let name = topic.trim().to_ascii_lowercase().replace(['.', '/', '-', '_'], " ");
        (name == "baked light").then_some(GUIDE)
    }
    fn search_words(&self, _: &str, words: &[&str]) -> &'static [&'static str] {
        let own = ["bake", "baked", "lightmap", "lightmaps", "baking", "irradiance"];
        if words.iter().any(|w| own.contains(w)) { &["scene.bake", "scene.bakes", "baked light"] } else { &[] }
    }
}
/// Idempotent.
pub fn register_all() {
    register_global_author_plugin(LightBakerPlugin);
}
