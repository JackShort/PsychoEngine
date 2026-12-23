//! Authoring plugin (`CinemaPlugin: AuthorPlugin`) and background film job handler
//! (`CinemaJobHandler: FilmJobHandler`).
//!
//! Registers all 21 offline cinema commands (`sequence.*`, `film.*`, and `view.arm`)
//! verbatim from the core registry, along with schema and example enrichments.

use crate::CinemaPlugin;
use anyhow::Result;
use engine::jobs::FilmJobHandler;
use engine::plugin::{AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry};
use engine::store::{Db, Session};
use serde_json::{Value, json};
use std::sync::Arc;
use world::plugin::PluginId;

/// Background film-render job handler registered with `engine::jobs::register_film_handler`.
#[derive(Clone, Copy, Debug, Default)]
pub struct CinemaJobHandler;

impl FilmJobHandler for CinemaJobHandler {
    fn lookup(&self, db: &Db, s: &Session, id: &str) -> Result<Value> {
        crate::lookup(db, s, id)
    }

    fn run_detailed(
        &self,
        db: &Db,
        s: &Session,
        id: &str,
        delivery: &Value,
        report: &mut dyn FnMut(&Value) -> Result<()>,
    ) -> Result<Value> {
        crate::run_detailed(db, s, id, delivery, report)
    }
}

fn dispatch_handler(op: &'static str) -> engine::plugin::CommandHandler {
    Arc::new(move |ctx: &AuthorCtx<'_>, args: &Value| {
        crate::dispatch(ctx.db()?, ctx.session()?, op, args)
    })
}

fn job_handler(op: &'static str) -> engine::plugin::CommandHandler {
    Arc::new(move |ctx: &AuthorCtx<'_>, args: &Value| {
        engine::jobs::dispatch(ctx.db()?, ctx.session()?, op, args)
    })
}

fn camera_arm_handler() -> engine::plugin::CommandHandler {
    Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| crate::camera_arm(ctx.db()?, args))
}

/// Register all 21 cinema commands (`sequence.*`, `film.*`, `view.arm`).
pub fn register_cinema_commands(reg: &mut CommandRegistry) -> Result<()> {
    let defs = [
        CommandDef {
            name: "sequence.create",
            domain: "sequence",
            grant: "stage",
            effect: "edit",
            signature: "base sequence timeline:object",
            result: "revision details:object sequence?:integer",
            summary: "Create a revisioned timeline for the engine's offline renderer.",
            handler: dispatch_handler("sequence.create"),
        },
        CommandDef {
            name: "sequence.patch",
            domain: "sequence",
            grant: "stage",
            effect: "edit",
            signature: "base sequence timeline?:object shot?:any track?:any keys?:array interpolation?",
            result: "revision details:object sequence?:integer",
            summary: "Edit a sequence or replace keyframes in one shot or track.",
            handler: dispatch_handler("sequence.patch"),
        },
        CommandDef {
            name: "sequence.read",
            domain: "sequence",
            grant: "read",
            effect: "read",
            signature: "sequence revision?",
            result: "timeline:object revision",
            summary: "Inspect a stored film timeline.",
            handler: dispatch_handler("sequence.read"),
        },
        CommandDef {
            name: "sequence.validate",
            domain: "sequence",
            grant: "read",
            effect: "read",
            signature: "sequence:any revision? build? take? recording?:object recordingText? fps?:array width?:integer height?:integer",
            result: "valid:boolean",
            summary: "Check shots, camera tracks, cuts, ranges and world references.",
            handler: dispatch_handler("sequence.validate"),
        },
        CommandDef {
            name: "sequence.sample",
            domain: "sequence",
            grant: "execute",
            effect: "read",
            signature: "sequence:any revision? build? take? recording?:object recordingText? frame?:integer frames?:array range?:array stride?:integer shot? fps?:array width?:integer height?:integer subjects?:array measures?:array safe?:array radius?:number focusTolerancePx?:number",
            result: "frame?:integer rows?:array artifact? violations?:array",
            summary: "Evaluate ordered frame lists or a half-open range with stride, including eye trajectory, safe bounds, collision and shot continuity.",
            handler: dispatch_handler("sequence.sample"),
        },
        CommandDef {
            name: "film.direct",
            domain: "film",
            grant: "execute",
            effect: "job",
            signature: "requestKey action? camera?:any tick?:integer duration?:number stabilization?:object nearMeters?:number farMeters?:number shots?:array title? fps?:integer focus?:any aperture?:number shutter?:number sequence?:any revision? build? take? recording?:object recordingText? fromPreview? quality? resolution?:any format? audio?:boolean temporal?:integer spatial?:integer samplingSeed?:integer pluginHistory? warmup?:integer rays?:integer shadows?:integer passes?:array interface?:any frame?:integer frames?:array contactSheet?:object subjects?:array measures?:array safe?:array radius?:number focusTolerancePx?:number benchmark?:boolean waitMs?:integer",
            result: "plan build action job? state? videoPath? audioPath? imagePath? previews?:array thumbnails?:array estimate:object",
            summary: "Direct a still, preview, estimate or render. Automatically build, replay, verify and deliver. Pass fromPreview to promote a preview. See guide directing.",
            handler: dispatch_handler("film.direct"),
        },
        CommandDef {
            name: "film.plan",
            domain: "film",
            grant: "execute",
            effect: "job",
            signature: "build? sequence:any take? recording?:object recordingText? preset? fps?:array range?:array width?:integer height?:integer outputs?:array passes?:array interface?:any temporal?:integer spatial?:integer samplingSeed?:integer pluginHistory? warmup?:integer rays?:integer shadows?:integer tileSize?:integer graph?:any revision? frames?:array frame?:integer stride?:integer shot? contactSheet?:object subjects?:array measures?:array safe?:array radius?:number focusTolerancePx?:number requestKey",
            result: "plan build fingerprint manifest",
            summary: "Pin a build, deterministic replay, timeline, render graph and output settings for offline rendering.",
            handler: dispatch_handler("film.plan"),
        },
        CommandDef {
            name: "film.preview",
            domain: "film",
            grant: "execute",
            effect: "job",
            signature: "build? sequence:any take? recording?:object recordingText? preset? fps?:array range?:array width?:integer height?:integer outputs?:array passes?:array interface?:any temporal?:integer spatial?:integer samplingSeed?:integer pluginHistory? warmup?:integer rays?:integer shadows?:integer tileSize?:integer graph?:any revision? frames?:array frame?:integer stride?:integer shot? contactSheet?:object subjects?:array measures?:array safe?:array radius?:number focusTolerancePx?:number requestKey",
            result: "plan build fingerprint manifest artifact? errors?:array",
            summary: "Render selected frames or a low-resolution sequence and return a numbered sheet with composition and visibility measurements.",
            handler: dispatch_handler("film.preview"),
        },
        CommandDef {
            name: "film.preflight",
            domain: "film",
            grant: "execute",
            effect: "read",
            signature: "plan frames?:array frame?:integer range?:array stride?:integer shot? verify?:boolean probe?:boolean offset?:integer limit?:integer",
            result: "plan build compatible:boolean queueEligible:boolean queue:object blockers:array dependencies:object probe:object device?:any estimate:object audio:object images:object",
            summary: "Check the pinned build, replay, release rights and exact worker fingerprints. Count retained, interrupted and missing passes. Set verify for image hashes and sample schedules, or probe to attest the WebGPU device without emitting frames.",
            handler: dispatch_handler("film.preflight"),
        },
        CommandDef {
            name: "film.render",
            domain: "film",
            grant: "execute",
            effect: "job",
            signature: "plan requestKey",
            result: "id plan state",
            summary: "Queue a fixed-rate offline render. Use job.status or job.wait for live phase, frame, pass and sample progress.",
            handler: job_handler("film.render"),
        },
        CommandDef {
            name: "film.resume",
            domain: "film",
            grant: "execute",
            effect: "job",
            signature: "plan requestKey",
            result: "id plan state",
            summary: "Resume after rechecking committed frames and interrupted passes against the pinned schedule and file digests.",
            handler: job_handler("film.resume"),
        },
        CommandDef {
            name: "film.schedule",
            domain: "film",
            grant: "execute",
            effect: "read",
            signature: "plan frame:integer channel? offset?:integer limit?:integer",
            result: "plan build frame:integer channel schedule rows:array total:integer matchesReceipt?:any",
            summary: "Reconstruct the exact shutter, pupil, jitter, warm-up and GI reset samples for a planned frame. Compare the command digest to the committed frame receipt.",
            handler: dispatch_handler("film.schedule"),
        },
        CommandDef {
            name: "film.diff",
            domain: "film",
            grant: "execute",
            effect: "read",
            signature: "left right frames?:array frame?:integer range?:array stride?:integer shot?",
            result: "left right coverage checked:integer frames:object channels:object mix:object replaceMovie?:any",
            summary: "Identify the changed frame ranges and pass, mix, stem and movie dependencies of a target plan without submitting a render.",
            handler: dispatch_handler("film.diff"),
        },
        CommandDef {
            name: "film.compare",
            domain: "film",
            grant: "execute",
            effect: "read",
            signature: "left right mode? frames?:array frame?:integer range?:array stride?:integer shot? channels?:array decode?:boolean sheet?:boolean tileWidth?:integer",
            result: "left right match:boolean mode rows:array artifact? path? pairs?:array",
            summary: "Compare common frames for identical cameras and clocks in pose mode, or compare sample schedules and decoded PNG and OpenEXR channels with the plans' pinned tolerances in pixels mode.",
            handler: dispatch_handler("film.compare"),
        },
        CommandDef {
            name: "film.inspect",
            domain: "film",
            grant: "execute",
            effect: "read",
            signature: "plan frames?:array frame?:integer range?:array stride?:integer shot? channels?:array tileWidth?:integer",
            result: "plan build artifact path rows:array",
            summary: "Check committed frame receipts, decode PNG or OpenEXR channels and generate a labeled inspection sheet with channel statistics, camera and lighting measurements.",
            handler: dispatch_handler("film.inspect"),
        },
        CommandDef {
            name: "film.audio",
            domain: "film",
            grant: "execute",
            effect: "read",
            signature: "plan frames?:array frame?:integer range?:array stride?:integer shot? stem? cue? view? offset?:integer limit?:integer",
            result: "plan build stem view rate:integer samples:integer origin:integer selection:object rows:array total:integer next?:any",
            summary: "Check the committed WAV and cue ledger. Read stereo levels by frame or list scheduled cues with exact film, file and in-frame sample positions. Choose view frames or cues.",
            handler: dispatch_handler("film.audio"),
        },
        CommandDef {
            name: "film.metrics",
            domain: "film",
            grant: "execute",
            effect: "read",
            signature: "plan frames?:array frame?:integer range?:array stride?:integer shot? subject? viewShot? fields?:array test?:object offset?:integer limit?:integer",
            result: "plan build committed:integer summary:object uncommitted:object invalid:object rows:array next?:any",
            summary: "Measure numeric frame receipts during or after rendering. Summarize lighting, resource use or subject focus, framing and visibility by binding ID. With depthOfField request defocusPx, boundsDefocusPx or minimumFNumber. Filter values and locate intervals without decoding media.",
            handler: dispatch_handler("film.metrics"),
        },
        CommandDef {
            name: "film.replay",
            domain: "film",
            grant: "execute",
            effect: "read",
            signature: "plan offset?:integer limit?:integer",
            result: "plan build valid:boolean states:integer compared:integer matchesPlan:boolean matchesLedger?:any firstMismatch?:any levelVisits:integer matchesLevels?:any firstLevelMismatch?:any rows:array",
            summary: "Independently replay the sealed game without rendering. Compare state digests, event hashes and ordered level visits to the film ledger.",
            handler: dispatch_handler("film.replay"),
        },
        CommandDef {
            name: "film.verify",
            domain: "film",
            grant: "execute",
            effect: "read",
            signature: "plan",
            result: "plan",
            summary: "Validate frame and audio files for an offline render.",
            handler: dispatch_handler("film.verify"),
        },
        CommandDef {
            name: "film.encode",
            domain: "film",
            grant: "execute",
            effect: "job",
            signature: "plan format adapter? width?:integer height?:integer requestKey",
            result: "plan path videoPath? audioPath? width:integer height:integer decoded:integer verified:boolean",
            summary: "Encode and verify a local movie from the completed images and mix. Optionally set smaller dimensions of the same aspect for a separate viewing copy.",
            handler: dispatch_handler("film.encode"),
        },
        CommandDef {
            name: "view.arm",
            domain: "view",
            grant: "read",
            effect: "read",
            signature: "build level? samples:array radius?:number padding?:number minimum?:number rate?:number ignore?",
            result: "build manifestSha256 rows:array summary:object mesh:object",
            summary: "Plan a camera arm against sealed level geometry using static triangles, fallback bounds and collision sweeps. Supply timed eye and target samples in metres. Inspect unresolved and travel conflicts before use.",
            handler: camera_arm_handler(),
        },
    ];
    for def in defs {
        reg.register(def)?;
    }
    Ok(())
}

impl AuthorPlugin for CinemaPlugin {
    fn id(&self) -> PluginId {
        "cinema"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        register_cinema_commands(reg)
    }

    fn enrich_input_schema(&self, name: &str, schema: &mut Value) {
        if matches!(name, "film.plan" | "film.preview" | "film.direct") {
            schema["properties"]["pluginHistory"] = json!({
                "type": "string",
                "enum": ["ticks"],
                "description": "For older players only, set through ENGINE_CINEMA_CLIENT. Replays plugin GPU history at committed ticks before each exposure. Current players refuse it. Their cloth, hair, ribbons and droplets need no option."
            });
            let seed = &mut schema["properties"]["samplingSeed"];
            seed["maximum"] = json!(u32::MAX);
            seed["description"] = json!("Lock camera jitter across takes for the same shot ID and absolute frame. Omit to derive it from recording integrity.");
        }
        if name.starts_with("film.") || name.starts_with("sequence.") {
            crate::stabilize::schema(name, schema);
        }
    }

    fn enrich_example(&self, name: &str, example: &mut Value) {
        if name == "film.direct" {
            example["action"] = json!("still");
            example["camera"] = json!("camera");
            example["tick"] = json!(160);
            example["quality"] = json!("review");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enrich_input_schema_and_example_match_registry_contract() {
        let plugin = CinemaPlugin;
        assert_eq!(plugin.id(), "cinema");

        let mut plan_schema = json!({
            "type": "object",
            "properties": {
                "sequence": {},
                "pluginHistory": {"type": "string"},
                "samplingSeed": {"type": "integer", "minimum": 0},
                "focusTolerancePx": {"type": "number"},
                "measures": {"type": "array"}
            }
        });
        plugin.enrich_input_schema("film.plan", &mut plan_schema);
        assert_eq!(plan_schema["properties"]["pluginHistory"]["enum"], json!(["ticks"]));
        assert_eq!(plan_schema["properties"]["samplingSeed"]["maximum"], json!(u32::MAX));
        assert!(plan_schema["properties"]["sequence"]["properties"]["shots"].is_object());
        assert_eq!(plan_schema["properties"]["focusTolerancePx"]["minimum"], json!(0.01));

        let mut direct_schema = json!({
            "type": "object",
            "properties": {
                "sequence": {},
                "shots": {"type": "array"},
                "stabilization": {"type": "object"},
                "pluginHistory": {"type": "string"},
                "samplingSeed": {"type": "integer", "minimum": 0},
                "focusTolerancePx": {"type": "number"},
                "measures": {"type": "array"}
            }
        });
        plugin.enrich_input_schema("film.direct", &mut direct_schema);
        assert_eq!(direct_schema["properties"]["stabilization"]["required"], json!(["version", "mode"]));
        assert!(direct_schema["properties"]["shots"]["items"]["properties"]["stabilization"].is_object());

        let mut example = json!({"requestKey": "light-review-01"});
        plugin.enrich_example("film.direct", &mut example);
        assert_eq!(example["action"], json!("still"));
        assert_eq!(example["camera"], json!("camera"));
        assert_eq!(example["tick"], json!(160));
        assert_eq!(example["quality"], json!("review"));

        let mut other = json!({});
        plugin.enrich_example("film.plan", &mut other);
        assert_eq!(other, json!({}));
    }
}
