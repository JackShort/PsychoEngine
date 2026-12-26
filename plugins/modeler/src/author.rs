//! How the modeler plugs into the engine: its commands, its guides and
//! the rest of `AuthorPlugin`.
use super::{guide, inspect, levels, merge, shelf};
use anyhow::Result;
use engine::{
    jobs::JobKind,
    plugin::{AuthorPlugin, CommandDef, CommandRegistry, Joined, Merge, register_global_author_plugin},
    store::{Db, Session},
};
use serde_json::{Map, Value, json};
use std::{path::Path, sync::Arc};
use world::{Project, plugin::PluginId};

#[derive(Clone, Copy, Debug, Default)]
pub struct ModelerPlugin;

fn commands() -> [CommandDef; 10] {
    [
        CommandDef {
            name: "model.build",
            domain: "model",
            grant: "stage",
            effect: "edit",
            signature: "base id source? path? params?:object only?:array restore?:any update?:any views?:array poses?:array look? pass? passes?:any trace?:object background?:boolean reference?:object place?:object quality? strict?:boolean author? license? distribute?:boolean",
            result: "id revision digest size:array triangles:integer partCount:integer report:object texture?:object changes:object placed:object previews:array thumbnails:array passes?:object game?:object traced?:object job? ms:object",
            summary: "Make a 3D model from a recipe: named parts, real joints and materials. Returns preview pictures, checks and what changed by part. Builds again under the same ID as an ordinary revision. Omit source to rebuild the stored recipe with new params. Read guide model first.",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                super::build(db, s, args)
            }),
        },
        CommandDef {
            name: "model.inspect",
            domain: "model",
            grant: "read",
            effect: "read",
            signature: "id revision? what? part? to? at?:array from? section?:object pose?:object views?:array poses?:array look? pass? passes?:any trace?:object background?:boolean reference?:object place?:object layer? mask? limit?:integer cursor? requestKey?",
            result: "id revision what rows:array part:any thumbnails:array passes?:object game?:object traced?:object job? state?",
            summary: "Look at or measure a recipe-built model at any revision: parts, part, surfaces and edge names, distance, section, walls, recipe, compare with an earlier revision, pictures from any view or pose, or ready scene edits with colliders and joints.",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                super::inspect(db, s, args)
            }),
        },
        CommandDef {
            name: "model.camera",
            domain: "model",
            grant: "read",
            effect: "read",
            signature: "path? artifact? size?:array points?:array circles?:array lengths?:array fov?:number id? revision?",
            result: "camera:object settled:boolean why? off:number points:array circles?:array lengths?:array mayBeOff:object rival?:object hints?:array thumbnails:array",
            summary: "Find where a photograph was taken from: say which pixels show which places of the thing, and it returns the eye, the target, the lens and the tilt, how far each point is off, and whether that settles it. Give the camera to views to see the model from there, or to reference to lay the photograph over it.",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                super::camera(db, s, args)
            }),
        },
        CommandDef {
            name: "model.parts",
            domain: "model",
            grant: "read",
            effect: "read",
            signature: "query? library? entry? path? params?:object views?:array source?:boolean revision? limit?:integer cursor?",
            result: "libraries:array rows:array entry use thumbnails:array",
            summary: "Find ready-made parts for recipes, with a small picture of each: bolts, hinges, handles, wheels, pipes, doors, and what the project's own libraries hold. Name one entry for its parameters, pictures and the line that uses it.",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                super::parts(db, s, args)
            }),
        },
        CommandDef {
            name: "model.export",
            domain: "model",
            grant: "execute",
            effect: "export",
            signature: "id path budget?:object compress?:boolean tangents?:boolean level?:integer levels?:boolean revision? replace?:boolean requestKey",
            result: "path bytes:integer digest nodes:object contents:object rights?:object smaller?:array compressed?:object levels?:array issues:array notices?:array",
            summary: "Write a finished model as one GLB beneath dist, for other programs: textures, part names, clips and skeleton. A recipe's model also has sockets as empty nodes, and each part's joint, mass and centre in its extras. The file is checked against the glTF rules, and `contents` tells what is in it: triangles, bytes by kind, faults of the mesh, texels per metre. With a budget {triangles, vertices, bytes, materials, bones, maxTexture} nothing over it is written, and the answer says where to cut.",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                super::export(db, s, args)
            }),
        },
        CommandDef {
            name: "model.levels",
            domain: "model",
            grant: "stage",
            effect: "edit",
            signature: "base id levels:array hull?:any",
            result: "id revision digest bytes:integer levels:array hull?:object notices:array",
            summary: "Give an imported model cheaper versions for when it is small on the screen: a number of triangles or an allowed error in metres for each. Seams, material borders, hard edges, skin weights and textures stay. Tells how far each is off and up to what size it looks the same. Recipe models state theirs in finish({ levels }).",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                super::levels(db, s, args)
            }),
        },
        CommandDef {
            name: "model.bake",
            domain: "model",
            grant: "stage",
            effect: "edit",
            signature: "base id high:any low:any size?:integer maps?:array files?:array to? slots?:array uv? extrude?:number reach?:number far?:number rays?:integer match?:boolean views?:array look? trace?:object background?:boolean author? license? distribute?:boolean",
            result: "id revision digest bytes:integer triangles:integer maps?:object rays:object advice?:array goodTo:integer verdict worst:array files?:object thumbnails:array notices?:array",
            summary: "Make a cheap model look like detailed ones: rays from its surface meet theirs, and what they show goes into its normal, colour, roughness, metal and light maps, or its vertex colours. Models may come from recipes, imports or lists. The result is an ordinary model with the parts, rig and clips of the cheap one. Says how many rays missed, where, and what to change.",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                super::bake(db, s, args)
            }),
        },
        CommandDef {
            name: "model.compare",
            domain: "model",
            grant: "read",
            effect: "read",
            signature: "high:any low:any revision? pixels?:number samples?:integer seed?:integer views?:array heatTo?:number look? trace?:object background?:boolean requestKey?",
            result: "verdict good?:boolean goodTo:integer surface:object outline:object drift:object uvs:array high:object low:object saved:object thumbnails:array heat:object differences?:array job? state?",
            summary: "Measure how true a cheap model is to a detailed one, of any origin or level: distances both ways and where they are worst, outlines, bounds, normals, texture shift and stretch, skin, and what is saved. Says up to what size on the screen it is good enough, and shows both from the same places with a map of the distance, quickly or as the game or the path tracer draws them.",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                super::compare(db, s, args)
            }),
        },
        CommandDef {
            name: "model.mesh",
            domain: "model",
            grant: "stage",
            effect: "edit",
            signature: "base id mesh?:object pieces?:array materials?:array joints?:array levels?:array author? license? distribute?:boolean",
            result: "id revision digest bytes:integer triangles:integer vertices:integer materials:array levels:array notices:array",
            summary: "Make a model asset from lists of numbers that a script computed: positions, triangles, normals, UVs, colours, skin weights and a material for each triangle. Checked, with errors that say what to change. Shapes that a recipe can describe belong in model.build.",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                super::mesh_from_lists(db, s, args)
            }),
        },
        CommandDef {
            name: "scene.lint",
            domain: "scene",
            grant: "read",
            effect: "read",
            signature: "revision? level? run? ticks?:array kinds?:array allow?:array near?:number limit?:integer save? against? pictures?:any",
            result: "ok:boolean revision things:integer counts:object issues:array notes:array left?:array givenUp?:array against?:object saved?:object previews?:array thumbnails?:array",
            summary: "Find faults of a scene that its pictures hide, on the surfaces that are drawn: things that stand or move into each other and how deep in millimetres, things that float or are buried, faces that flicker, things nobody can see, lamps whose light goes nowhere. Looks at the scene at rest, or at the ticks of a run. A baseline tells only what is new. scene.audit does the same for colliders.",
            handler: Arc::new(|ctx, args| {
                let (db, s) = ctx.active_session()?;
                super::lint::lint(db, s, args)
            }),
        },
    ]
}
impl AuthorPlugin for ModelerPlugin {
    fn id(&self) -> PluginId {
        "modeler"
    }
    /// The importer makes the asset, and the scatter plugin the collision shapes.
    fn requires(&self) -> &'static [PluginId] {
        &["importers", "pcg"]
    }
    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        commands().into_iter().try_for_each(|c| reg.register(c))?;
        reg.with_pictures(&["model.build", "model.inspect", "model.camera", "model.parts", "model.compare", "model.bake", "scene.lint"])
    }
    fn enrich_input_schema(&self, name: &str, schema: &mut Value) {
        if name.starts_with("model.") || name == "scene.lint" {
            guide::schema(name, schema);
        }
    }
    fn enrich_example(&self, name: &str, example: &mut Value) {
        if name.starts_with("model.") {
            guide::example(name, example);
        }
    }
    /// A look at a few parts is never a whole model to save.
    fn complete_args(&self, name: &str, args: &mut Value) {
        if name == "model.build" && args.get("only").is_some() {
            args["dryRun"] = json!(true);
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
        let run: fn(&Db, &Session, &Value, &mut dyn FnMut(&Value) -> Result<()>) -> Result<Value> = match operation {
            "model.inspect" => |db, s, args, watch| inspect::look(db, s, &args["request"], watch),
            "model.compare" => |db, s, args, watch| levels::look(db, s, &args["request"], watch),
            _ => return None,
        };
        Some(JobKind {
            run,
            module: "modeler",
            recovery: "Ask for the pictures again with a new requestKey",
        })
    }
    fn merge<'a>(&self, m: Merge<'a>) -> Result<Option<Joined<'a>>> {
        let merge::Joined { ours, theirs, mut rest } = merge::models(m.db, m.session, m.args, &m.base, &m.ours, &m.theirs)?;
        let finish = move |p: &mut _| {
            rest.settle(m.db, m.session, p)?;
            let mut out = Map::new();
            if !rest.report.is_empty() {
                out.insert("models".into(), rest.report.into());
            }
            Ok(out)
        };
        Ok(Some(Joined { ours, theirs, finish: Box::new(finish) }))
    }
    /// A parts library is one file that says what it is.
    fn read_kit(&self, root: &Path, project: &Project, path: &str) -> Option<Result<Value>> {
        (path.ends_with(".psy") || path.ends_with(".js")).then(|| shelf::read(root, project, path))
    }
    fn verify_kit(&self, project: &Project, kit: &Value) -> Result<()> {
        shelf::verify(project, kit)
    }
    /// Build every entry once.
    fn try_kit(&self, project: &Project, kit: &Value) -> Result<Map<String, Value>> {
        let mut out = Map::new();
        if kit.get(shelf::FIELD).is_some() {
            out.insert("models".into(), json!(shelf::trial(project, kit)?));
        }
        Ok(out)
    }
    fn describe_kit(&self, id: &str, kit: &Value) -> Map<String, Value> {
        let way = kit[shelf::FIELD].is_object().then(|| format!("model.parts {{library: \"{id}\"}}"));
        Map::from_iter([("models".into(), json!(way))])
    }
}

/// Idempotent. The host registers `importers` and `pcg` before.
pub fn register_all() {
    register_global_author_plugin(ModelerPlugin);
}
