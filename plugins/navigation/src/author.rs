//! Public authoring inspection, editing, and plugin registration for 3D navigation surfaces.
//! All planning, movement, validation and controller tests run in `world`.

use crate::NavigationPlugin;
use anyhow::{Context, Result, bail, ensure};
use engine::error::Args;
use engine::plugin::{AuthorCtx, AuthorPlugin, CommandDef, CommandRegistry};
use serde_json::{Value, json};
use std::sync::Arc;
use world::{
    Arcade, Physics, Project, Stage, Terrain,
    geometry::AuthoredSpace,
    navigation::walk::{Check, Config, Frame, MAX_EXPANSIONS, Mesh, Proof, Request},
    plugin::PluginId,
};

pub const GUIDE: &str = "navigation.path is the planar ground estimator. For 3D scripted games set navigation.configure {base,value:{bounds:[-8,-6,8,6],cell:0.5}}. Inspect polygons, portals and stacked cells with navigation.inspect {table:'polygons'}. navigation.route uses [x,y,z] foot coordinates. Choose from or actor and a destination to. Recheck a ticket with navigation.check. navigation.prove steps a private physics copy using the real controller. Hold actor change {navigate:{to:[3,0,1],speed:3}} to walk in game and inspect actor.navigation. Followers steer round each other unless avoidance.enabled is false. A profile with traversal distances generates jump, drop and climb links, listed by navigation.inspect {table:'traversals'}. A profile with medium fly or swim routes through a volume. A baked body that moves is repaired at rebakePerTick columns a tick. Add toLevel to a goal or route whose destination is in another level. The follower holds with status handoff and names the level to load. Use navigation.query {run,query:{type:'route',actor:'walker',to:[3,0,1]}} for committed poses. See docs/navigation.md.";

pub fn example(op: &str, a: &mut Value) {
    match op {
        "navigation.configure" => a["value"] = json!({"bounds":[-8,-6,8,6],"cell":0.5}),
        "navigation.inspect" => a["table"] = json!("polygons"),
        "navigation.path" => {
            a["from"] = json!([0, 0]);
            a["to"] = json!([3, 1]);
        }
        "navigation.route" => {
            a["from"] = json!([0, 0, 0]);
            a["to"] = json!([3, 0, 1]);
        }
        "navigation.check" => {
            a["ticket"] = json!({"meshRevision":"from-navigation-route","navigationRevision":"from-navigation-route","profile":"walk","cells":[0],"links":{},"to":[3,0,1]})
        }
        "navigation.prove" => {
            a["actor"] = json!("walker");
            a["goal"] = json!({"to":[3,0,1],"speed":3});
        }
        "navigation.query" => a["query"] = json!({"type":"inspect","table":"blockers"}),
        _ => {}
    }
}

pub fn edit(p: &mut Project, op: &str, a: &Value) -> Result<Value> {
    let nav = match op {
        "navigation.configure" => {
            let value: Config = serde_json::from_value(a["value"].clone())
                .context("invalid navigation configuration")?;
            value.validate().map_err(anyhow::Error::msg)?;
            Some(value)
        }
        "navigation.clear" => None,
        _ => bail!("unknown navigation edit {op}"),
    };
    let play = p
        .game
        .play
        .as_mut()
        .context("navigation meshes require game.play")?;
    let slot = if let Some(id) = a.opt("level") {
        &mut play
            .levels
            .as_mut()
            .context("no levels configured")?
            .scenes
            .get_mut(id)
            .context("unknown navigation level")?
            .navigation
    } else {
        &mut play.navigation
    };
    let old = std::mem::replace(slot, nav);
    Ok(
        json!({"op":op,"level":a["level"],"configured":slot.is_some(),
        "previous":old.as_ref().map(world::fingerprint),"configuration":slot.as_ref().map(world::fingerprint)}),
    )
}

struct View<'a> {
    frame: Frame<'a>,
    mesh: &'a Mesh,
    terrain: &'a Terrain,
    water_y: f32,
    physics: &'a Physics,
    tick: u32,
}

impl View<'_> {
    fn read(&self, op: &str, a: &Value) -> Result<Value> {
        let mesh = self.mesh;
        let p = self.physics;
        let t = self.terrain;
        let mut data = a.clone();
        for key in ["session", "level", "revision", "type"] {
            data.as_object_mut()
                .context("navigation expects an object")?
                .remove(key);
        }
        let mut response = match op {
            "navigation.inspect" => {
                let name = a
                    .opt("profile")
                    .unwrap_or_else(|| mesh.config().profiles.keys().next().unwrap().as_str());
                let actor = a.opt("actor");
                let table = a.opt("table");
                ensure!(
                    a.get("from").is_none() || table == Some("regions"),
                    "from applies only to the regions table"
                );
                if table == Some("regions") {
                    let from = a
                        .get("from")
                        .cloned()
                        .map(serde_json::from_value)
                        .transpose()
                        .context("expected from:[x,y,z]")?;
                    mesh.regions(
                        t,
                        p,
                        name,
                        actor,
                        from,
                        (a.int("offset", 0)? as usize, a.int("limit", 64)? as usize),
                    )
                } else if let Some(table) = table {
                    mesh.page(
                        t,
                        p,
                        name,
                        actor,
                        table,
                        (a.int("offset", 0)? as usize, a.int("limit", 64)? as usize),
                    )
                } else {
                    mesh.inspect(t, p, name, actor, a.flag("source")).map(|mut out| {
                        // The level a follower is handed to on each side.
                        if let Some(exits) = self.frame.exits() {
                            out["exits"] = exits
                        }
                        out
                    })
                }
            }
            "navigation.route" => {
                let request: Request =
                    serde_json::from_value(data).context("invalid navigation route")?;
                mesh.route_in(t, p, &request, MAX_EXPANSIONS, &self.frame)
            }
            "navigation.check" => {
                let check: Check =
                    serde_json::from_value(data).context("invalid navigation ticket")?;
                mesh.check(t, p, &check)
            }
            "navigation.prove" => {
                let proof: Proof =
                    serde_json::from_value(data).context("invalid controller proof")?;
                mesh.prove(t, self.water_y, p, self.tick, &proof)
            }
            _ => bail!("unknown navigation operation {op}"),
        }
        .map_err(anyhow::Error::msg)?;
        if let Some(expected) = a.opt("expectedRevision") {
            ensure!(
                response["navigationRevision"] == expected,
                "navigation revision changed, restart paging"
            )
        }
        response["tick"] = json!(self.tick);
        Ok(response)
    }
}

pub fn authored(p: &Project, revision: &str, op: &str, a: &Value) -> Result<Value> {
    let catalog = world::levels::config(p);
    let frame = Frame {
        level: catalog.map(|c| a.opt("level").unwrap_or(&c.initial)),
        grid: catalog.and_then(|c| c.cells.as_ref()),
    };
    let p = engine::levels::scope(p, a)?;
    let Some(cfg) = p.game.play.as_ref().and_then(|p| p.navigation.as_ref()) else {
        ensure!(
            op == "navigation.inspect",
            "set play.navigation or call navigation.configure first"
        );
        return Ok(json!({"configured":false,"revision":revision,"level":a["level"]}));
    };
    let physics = AuthoredSpace::new(&p).map_err(anyhow::Error::msg)?.physics;
    let terrain = p.game.terrain();
    let water_y = p.game.environment.water_y;
    let mesh = Mesh::bake(cfg, terrain, water_y, &physics).map_err(anyhow::Error::msg)?;
    let view = View {
        frame,
        mesh: &mesh,
        terrain,
        water_y,
        physics: &physics,
        tick: 0,
    };
    let mut out = view.read(op, a)?;
    out["revision"] = json!(revision);
    out["level"] = json!(p.game.scene);
    Ok(out)
}

pub fn live(game: &Arcade, stage: &Stage, tick: u32, query: &Value) -> Result<Value> {
    let op = match query.text("type")? {
        "inspect" => "navigation.inspect",
        "route" => "navigation.route",
        "routeCheck" => "navigation.check",
        "prove" => "navigation.prove",
        _ => bail!("navigation query type must be inspect, route, routeCheck or prove"),
    };
    let Some(mesh) = stage
        .walk
        .as_ref()
        .map_err(|e| anyhow::anyhow!("{e}"))?
        .as_ref()
    else {
        ensure!(
            op == "navigation.inspect",
            "no navigation mesh on this level"
        );
        return Ok(json!({"tick":tick,"configured":false}));
    };
    // A baked body that moved at runtime is repaired in the game's own copy.
    let mesh = game.walk_mesh(stage).unwrap_or(&**mesh);
    let view = View {
        frame: Frame::of(stage),
        mesh,
        terrain: &stage.terrain,
        water_y: stage.water_y,
        physics: &game.physics,
        tick,
    };
    let mut out = view.read(op, query)?;
    if op == "navigation.inspect"
        && query.get("table").is_none()
        && let Some(agents) = &game.navigation
    {
        out["runtime"] = agents.summary();
        out["follower"] = if let Some(id) = query.opt("actor") {
            agents
                .details(mesh, &stage.terrain, &game.physics, id)
                .map_err(anyhow::Error::msg)?
                .unwrap_or(Value::Null)
        } else {
            Value::Null
        }
    }
    out["level"] = json!(stage.level.as_ref().map(|v| &v.id));
    Ok(out)
}

pub fn schema(op: &str, input: &mut Value) {
    let fields = &mut input["properties"];
    let xyz = json!({"type":"array","minItems":3,"maxItems":3,"items":{"type":"number","minimum":-100000,"maximum":100000},
        "description":"World-space foot position in metres [x,y,z]"});
    let profile = json!({"type":"string","description":"Agent profile declared in play.navigation.profiles, usually walk"});
    if fields.get("profile").is_some() {
        fields["profile"] = profile.clone();
    }
    if fields.get("actor").is_some() {
        fields["actor"]["description"] =
            json!("Enabled upright kinematic capsule or sphere matching the profile");
    }
    match op {
        "navigation.configure" => {
            let c = &mut fields["value"];
            c["required"] = json!(["bounds"]);
            c["additionalProperties"] = json!(false);
            c["properties"] = json!({
                "bounds":{"type":"array","minItems":4,"maxItems":4,"items":{"type":"number"},"description":"[minX,minZ,maxX,maxZ] in metres"},
                "cell":{"type":"number","minimum":0.05,"maximum":64},
                "expansionsPerTick":{"type":"integer","minimum":1},
                "rebakePerTick":{"type":"integer","minimum":0,
                    "description":"Grid columns repaired each tick after a baked body moves. 0 reports the change as an error instead"},
                "avoidance":{"type":"object","additionalProperties":false,"properties":{
                    "enabled":{"type":"boolean"},"horizon":{"type":"number"},"range":{"type":"number"},"neighbors":{"type":"integer"}},
                    "description":"Local steering among followers. horizon in seconds, range in metres"},
                "profiles":{"type":"object","minProperties":1,
                    "description":"Agent settings by name. Use radius, height, stepHeight, maxSlopeDegrees, padding, supportRadius, wadeDepth, terrain, layer and mask. traversal {jumpDistance,jumpHeight,dropHeight,climbHeight} generates links. medium fly or swim with volume {cell,floor,ceiling,clearance} routes through air or water."},
                "blockers":{"type":"array","items":{"type":"string"},
                    "description":"Additional static Body IDs that may move or toggle at runtime"},
                "links":{"type":"array","items":{
                    "type":"object","required":["id","from","to"],
                    "properties":{"id":{"type":"string"},"kind":{"enum":["passage","door","platform","jump","drop","climb","ladder"]},
                        "from":xyz,"to":xyz,"body":{"type":"string"},"width":{"type":"number"},"extraCost":{"type":"number"},
                        "bidirectional":{"type":"boolean"},
                        "ride":{"type":"object","required":["board","exit"],"properties":{"board":xyz,"exit":xyz,"tolerance":{"type":"number"}}}
                    }}}
            });
        }
        "navigation.inspect" => {
            fields["table"]["enum"] =
                json!(["polygons", "cells", "portals", "blockers", "traversals", "regions"]);
            fields["from"] = xyz;
            fields["limit"] = json!({"type":"integer","minimum":1,"maximum":256});
            fields["expectedRevision"]["description"] =
                json!("navigationRevision for the same profile and actor, used to guard paging");
        }
        "navigation.route" => {
            fields["from"] = xyz.clone();
            fields["to"] = xyz;
            fields["budget"] = json!({"type":"integer","minimum":1,"maximum":MAX_EXPANSIONS});
            fields["polygons"] = json!({"type":"boolean","description":"Also list the polygons on the way, by their number in navigation.inspect"});
            if fields.get("toLevel").is_some() {
                fields["toLevel"]["description"] = json!(
                    "Level that to belongs to. The result is the part of the route inside the queried level, with handoff naming the level that takes over"
                );
                fields["exit"] = json!({"type":"array","minItems":3,"maxItems":3,"items":{"type":"number","minimum":-100000,"maximum":100000},
                    "description":"Foot position in the queried level where the route leaves it. Required where levels share no cell grid"});
            }
            input["oneOf"] = json!([{"required":["actor"]},{"required":["from"]}]);
        }
        "navigation.check" => {
            fields["ticket"]["description"] =
                json!("Complete ticket returned by a ready navigation.route result");
            fields["fromIndex"]["description"] = json!("First remaining ticket cell, zero-based");
        }
        "navigation.prove" => {
            fields["goal"] = json!({"type":"object","required":["to"],"additionalProperties":false,
                "properties":{"profile":profile,"to":xyz,"speed":{"type":"number","minimum":0.02,"maximum":18},
                    "acceptance":{"type":"number","minimum":0.002,"maximum":1},
                    "avoid":{"type":"boolean"},"priority":{"type":"number","minimum":0.01,"maximum":100},
                    "lookAhead":{"type":"number","minimum":0,"maximum":100,"description":"Metres of route to aim ahead. Cuts corners where the body has room"},
                    "partial":{"type":"boolean","description":"Go as near as possible when the goal can't be reached"},
                    "budget":{"type":"integer","minimum":1,"description":"Most expansions spent looking for one route"}}});
            for key in ["ticks", "stride"] {
                fields[key] = json!({"type":"integer","minimum":1,"maximum":1200});
            }
            fields["changes"] = json!({"type":"array","maxItems":512,
                "items":{"type":"object","required":["tick","id","action"],"properties":{
                    "tick":{"type":"integer","minimum":1,"maximum":1200},"id":{"type":"string"},"action":{"type":"object"}}},
                "description":"Actions on other live bodies at relative simulation ticks"});
        }
        "navigation.query" => {
            fields["query"]["properties"] =
                json!({"type":{"enum":["inspect","route","routeCheck","prove"]}});
            fields["query"]["required"] = json!(["type"]);
            fields["query"]["description"] = json!(
                "Use the matching authored navigation command fields on this run's committed poses"
            );
        }
        _ => {}
    }
}

// ============================================================================
// AuthorPlugin Command Definitions & Implementation
// ============================================================================

/// Build all 8 `navigation.*` authoring command definitions verbatim from the core registry.
pub fn navigation_commands() -> Vec<CommandDef> {
    vec![
        CommandDef {
            name: "navigation.configure",
            domain: "navigation",
            grant: "stage",
            effect: "edit",
            signature: "base level? value:object",
            result: "revision details:object",
            summary: "Bake agent-specific walkable polygons, clearance, doors, kinematic platform links, jump, drop, climb and ladder links and volumes for flying or swimming profiles. Supply bounds [minX,minZ,maxX,maxZ], cell, profiles, links and optional blockers, avoidance and rebakePerTick. A level can override the default.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                ctx.edit("navigation.configure", args, |p| {
                    edit(p, "navigation.configure", args)
                })
            }),
        },
        CommandDef {
            name: "navigation.clear",
            domain: "navigation",
            grant: "stage",
            effect: "edit",
            signature: "base level?",
            result: "revision details:object",
            summary: "Remove the default navigation bake or clear a level override to inherit the default.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                ctx.edit("navigation.clear", args, |p| {
                    edit(p, "navigation.clear", args)
                })
            }),
        },
        CommandDef {
            name: "navigation.inspect",
            domain: "navigation",
            grant: "read",
            effect: "read",
            signature: "revision? level? actor? profile? from?:array source?:boolean table? offset?:integer limit?:integer expectedRevision?",
            result: "revision configured?:boolean navigationRevision? polygons?:integer rows?:array",
            summary: "Inspect bake costs, links, blocker counts, avoidance, runtime rebake state and limits. Page polygons, cells, portals, blockers, generated traversals or strongly connected regions. Use actor or from for reachability and expectedRevision to guard paging.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                let (rev, p) = ctx.read_project(args.opt("revision"))?;
                authored(&p, &rev, "navigation.inspect", args)
            }),
        },
        CommandDef {
            name: "navigation.route",
            domain: "navigation",
            grant: "read",
            effect: "read",
            signature: "revision? level? actor? profile? from?:array to:array budget?:integer toLevel? exit?:array polygons?:boolean",
            result: "revision navigationRevision status reachable:any path?:array polygons?:array ticket?:object handoff?:object",
            summary: "Plan a bounded path in world metres on baked 3D surfaces or through a volume. Start from an actor or [x,y,z] foot position and pass to:[x,y,z]. With toLevel the path ends where it leaves the queried level and handoff names the next one. A path candidate still needs a controller test.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                let (rev, p) = ctx.read_project(args.opt("revision"))?;
                authored(&p, &rev, "navigation.route", args)
            }),
        },
        CommandDef {
            name: "navigation.check",
            domain: "navigation",
            grant: "read",
            effect: "read",
            signature: "revision? level? ticket:object fromIndex?:integer",
            result: "revision valid:boolean changed:boolean",
            summary: "Check a navigation.route ticket against the current mesh and remaining live corridor. Identify the first broken edge, gate or blocker.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                let (rev, p) = ctx.read_project(args.opt("revision"))?;
                authored(&p, &rev, "navigation.check", args)
            }),
        },
        CommandDef {
            name: "navigation.prove",
            domain: "navigation",
            grant: "execute",
            effect: "read",
            signature: "revision? level? actor goal:object ticks?:integer stride?:integer changes?:array",
            result: "revision controllerVerified:boolean arrived:boolean agent:object trace:array",
            summary: "Drive a private copy of the physical world with the gameplay controller. Inspect steps, support, penetration, timed blocker actions and replanning. No scripts execute.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                let (rev, p) = ctx.read_project(args.opt("revision"))?;
                authored(&p, &rev, "navigation.prove", args)
            }),
        },
        CommandDef {
            name: "navigation.query",
            domain: "navigation",
            grant: "execute",
            effect: "read",
            signature: "run query:object",
            result: "tick:integer revision run",
            summary: "Use inspect, route, routeCheck or prove against the committed level, dynamic obstacles and controller state in this run. Never advances the run.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                let run_id = args.text("run")?;
                let (rev, build, run) =
                    engine::runner::read_only_live(ctx.db()?, ctx.session()?, run_id)?;
                let game = run
                    .state
                    .play
                    .as_ref()
                    .context("requires a scripted game")?;
                let tick = run.state.tick;
                let stage = run.nav.stage.as_ref().context("missing stage")?;
                let mut view = live(game, stage, tick, &args["query"])?;
                view["revision"] = json!(rev);
                view["run"] = json!(run_id);
                view["build"] = json!(build);
                Ok(view)
            }),
        },
        CommandDef {
            name: "navigation.path",
            domain: "navigation",
            grant: "read",
            effect: "read",
            signature: "revision? level? from:array to:array radius?:number",
            result: "reachable:boolean path:any",
            summary: "Estimate a collision-free ground path between metre coordinates.",
            handler: Arc::new(|ctx: &AuthorCtx<'_>, args: &Value| {
                let (_rev, p) = ctx.read_project(args.opt("revision"))?;
                let scoped = engine::levels::scope(&p, args)?;
                engine::runner::path(scoped.as_ref(), args)
            }),
        },
    ]
}

impl AuthorPlugin for NavigationPlugin {
    fn id(&self) -> PluginId {
        "navigation"
    }

    fn register_commands(&self, reg: &mut CommandRegistry) -> Result<()> {
        for def in navigation_commands() {
            reg.register(def)?;
        }
        reg.in_patch(&["navigation.configure", "navigation.clear"])
    }

    fn patch_op_value(
        &self,
        op: &str,
        step: &Value,
        project: &mut Project,
    ) -> Option<Result<Value>> {
        match op {
            "navigation.configure" | "navigation.clear" => Some(edit(project, op, step)),
            _ => None,
        }
    }

    fn enrich_input_schema(&self, name: &str, schema_val: &mut Value) {
        if name.starts_with("navigation.") {
            schema(name, schema_val);
        }
    }

    fn enrich_example(&self, name: &str, example_val: &mut Value) {
        if name.starts_with("navigation.") {
            example(name, example_val);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use engine::plugin::AuthorPluginRegistry;
    use std::collections::BTreeSet;
    use world::{Body, BodyKind, Components, Entity, Shape, Transform};

    const EXPECTED_COMMANDS: [&str; 8] = [
        "navigation.configure",
        "navigation.clear",
        "navigation.inspect",
        "navigation.route",
        "navigation.check",
        "navigation.prove",
        "navigation.query",
        "navigation.path",
    ];

    #[test]
    fn all_eight_commands_metadata_uniqueness_and_registry_parity() {
        let defs = navigation_commands();
        assert_eq!(defs.len(), EXPECTED_COMMANDS.len());

        let mut names = BTreeSet::new();
        let mut mcp_names = BTreeSet::new();
        for (def, expected) in defs.iter().zip(EXPECTED_COMMANDS) {
            assert_eq!(def.name, expected);
            assert_eq!(def.domain, "navigation");
            assert!(!def.grant.is_empty());
            assert!(!def.effect.is_empty());
            assert!(!def.summary.trim().is_empty());
            assert!(names.insert(def.name), "duplicate command {}", def.name);
            assert!(
                mcp_names.insert(def.name.replace('.', "_")),
                "duplicate MCP name for {}",
                def.name
            );
        }

        let has_static = engine::registry::COMMANDS
            .iter()
            .any(|c| c.name.starts_with("navigation."));
        if has_static {
            // Pre-wiring: verify field-for-field parity against the static core registry rows.
            for def in &defs {
                let builtin = engine::registry::COMMANDS
                    .iter()
                    .find(|c| c.name == def.name)
                    .unwrap_or_else(|| panic!("missing static registry row for {}", def.name));
                assert_eq!(def.domain, builtin.domain());
                assert_eq!(def.grant, builtin.grant);
                assert_eq!(def.effect, builtin.effect);
                assert_eq!(def.signature, builtin.signature);
                assert_eq!(def.result, builtin.result);
                assert_eq!(def.summary, builtin.summary);
            }
            let mut reg = CommandRegistry::new();
            let err = NavigationPlugin.register_commands(&mut reg).unwrap_err();
            assert!(
                err.to_string().contains("collides with built-in command"),
                "expected pre-wiring collision error, got: {err}"
            );
        } else {
            // Post-wiring: full registration into AuthorPluginRegistry succeeds with all 8 commands.
            let mut reg = AuthorPluginRegistry::new();
            reg.register(NavigationPlugin).unwrap();
            assert_eq!(reg.commands().len(), 8);
            for name in EXPECTED_COMMANDS {
                assert!(
                    reg.command(name).is_some(),
                    "post-wiring registry missing {name}"
                );
            }
        }
    }

    #[test]
    fn schema_and_example_enrichment_match_all_navigation_ops() {
        let mut cfg_schema = json!({
            "type": "object",
            "properties": {
                "value": { "type": "object" },
                "profile": { "type": "string" }
            }
        });
        NavigationPlugin.enrich_input_schema("navigation.configure", &mut cfg_schema);
        assert_eq!(cfg_schema["properties"]["value"]["required"], json!(["bounds"]));
        assert_eq!(
            cfg_schema["properties"]["value"]["additionalProperties"],
            json!(false)
        );
        assert!(cfg_schema["properties"]["value"]["properties"]["profiles"].is_object());

        let mut inspect_schema = json!({
            "type": "object",
            "properties": {
                "table": { "type": "string" },
                "from": { "type": "array" },
                "limit": { "type": "integer" },
                "expectedRevision": { "type": "string" },
                "actor": { "type": "string" }
            }
        });
        NavigationPlugin.enrich_input_schema("navigation.inspect", &mut inspect_schema);
        assert_eq!(
            inspect_schema["properties"]["table"]["enum"],
            json!(["polygons", "cells", "portals", "blockers", "traversals", "regions"])
        );
        assert_eq!(inspect_schema["properties"]["limit"]["maximum"], json!(256));

        let mut route_schema = json!({
            "type": "object",
            "properties": {
                "from": { "type": "array" },
                "to": { "type": "array" },
                "budget": { "type": "integer" },
                "toLevel": { "type": "string" }
            }
        });
        NavigationPlugin.enrich_input_schema("navigation.route", &mut route_schema);
        assert_eq!(
            route_schema["oneOf"],
            json!([{"required": ["actor"]}, {"required": ["from"]}])
        );
        assert!(route_schema["properties"]["exit"].is_object());

        let mut query_schema = json!({
            "type": "object",
            "properties": { "query": { "type": "object" } }
        });
        NavigationPlugin.enrich_input_schema("navigation.query", &mut query_schema);
        assert_eq!(
            query_schema["properties"]["query"]["required"],
            json!(["type"])
        );

        // Non-navigation commands remain untouched.
        let mut other = json!({ "type": "object", "properties": {} });
        NavigationPlugin.enrich_input_schema("scene.query", &mut other);
        assert_eq!(other, json!({ "type": "object", "properties": {} }));

        // Example enrichment checks.
        let mut ex_cfg = json!({});
        NavigationPlugin.enrich_example("navigation.configure", &mut ex_cfg);
        assert_eq!(
            ex_cfg["value"],
            json!({"bounds": [-8, -6, 8, 6], "cell": 0.5})
        );

        let mut ex_route = json!({});
        NavigationPlugin.enrich_example("navigation.route", &mut ex_route);
        assert_eq!(ex_route["from"], json!([0, 0, 0]));
        assert_eq!(ex_route["to"], json!([3, 0, 1]));

        let mut ex_prove = json!({});
        NavigationPlugin.enrich_example("navigation.prove", &mut ex_prove);
        assert_eq!(ex_prove["actor"], json!("walker"));
        assert_eq!(ex_prove["goal"]["speed"], json!(3));

        let mut ex_query = json!({});
        NavigationPlugin.enrich_example("navigation.query", &mut ex_query);
        assert_eq!(
            ex_query["query"],
            json!({"type": "inspect", "table": "blockers"})
        );
    }

    #[test]
    fn patch_op_value_configure_clear_and_authored_inspect_route_prove() {
        crate::register_sim();
        let mut project = engine::project::template("blank").expect("blank project");
        project.scene.entities.push(Entity {
            id: "walker".into(),
            name: "Walker".into(),
            parent: None,
            tags: Vec::new(),
            components: Components {
                transform: Transform {
                    translation: [0.0, 0.9, 0.0],
                    ..Default::default()
                },
                body: Some(Body {
                    kind: BodyKind::Kinematic,
                    shape: Shape::Capsule {
                        radius: 0.3,
                        half_height: 0.6,
                    },
                    ..Default::default()
                }),
                ..Default::default()
            },
        });

        // Unowned patch op returns None.
        assert!(
            NavigationPlugin
                .patch_op_value("scene.query", &json!({}), &mut project)
                .is_none()
        );

        // Unconfigured inspect returns configured: false.
        let unconfigured =
            authored(&project, "r_0", "navigation.inspect", &json!({})).unwrap();
        assert_eq!(unconfigured["configured"], json!(false));

        // Configure via patch_op_value.
        let cfg_receipt = NavigationPlugin
            .patch_op_value(
                "navigation.configure",
                &json!({ "value": { "bounds": [-6, -6, 6, 6], "cell": 0.5 } }),
                &mut project,
            )
            .expect("owned op")
            .expect("configure succeeds");
        assert_eq!(cfg_receipt["configured"], json!(true));
        assert!(project.game.play.as_ref().unwrap().navigation.is_some());

        // Inspect baked mesh and paged tables (polygons & regions).
        let inspected = authored(
            &project,
            "r_1",
            "navigation.inspect",
            &json!({ "source": true }),
        )
        .expect("authored inspect");
        assert_eq!(inspected["configured"], json!(true));
        assert_eq!(inspected["revision"], json!("r_1"));
        assert!(inspected["polygons"].as_u64().unwrap_or(0) > 0);
        assert!(inspected["source"].is_object());

        let polygons = authored(
            &project,
            "r_1",
            "navigation.inspect",
            &json!({ "table": "polygons", "limit": 16 }),
        )
        .expect("polygons page");
        assert!(!polygons["rows"].as_array().unwrap().is_empty());

        let regions = authored(
            &project,
            "r_1",
            "navigation.inspect",
            &json!({ "table": "regions", "actor": "walker" }),
        )
        .expect("regions page");
        assert!(!regions["rows"].as_array().unwrap().is_empty());

        // Route from actor "walker" to [3,0,1] and verify ticket with navigation.check.
        let routed = authored(
            &project,
            "r_1",
            "navigation.route",
            &json!({ "actor": "walker", "to": [3, 0, 1] }),
        )
        .expect("authored route");
        assert_eq!(routed["status"], json!("ready"));
        assert_eq!(routed["reachable"], json!(true));
        let ticket = routed["ticket"].clone();
        assert!(ticket.is_object());

        let checked = authored(
            &project,
            "r_1",
            "navigation.check",
            &json!({ "ticket": ticket }),
        )
        .expect("authored check");
        assert_eq!(checked["valid"], json!(true));
        assert_eq!(checked["changed"], json!(false));

        // Planar ground path estimator parity.
        let planar = engine::runner::path(
            &project,
            &json!({ "from": [0, 0], "to": [3, 1], "radius": 0.35 }),
        )
        .expect("planar path");
        assert_eq!(planar["reachable"], json!(true));

        // Prove controller locomotion for the kinematic walker actor.
        let proved = authored(
            &project,
            "r_1",
            "navigation.prove",
            &json!({
                "actor": "walker",
                "goal": { "to": [2, 0, 0], "speed": 3 },
                "ticks": 120
            }),
        )
        .expect("authored prove");
        assert_eq!(proved["controllerVerified"], json!(true));
        assert_eq!(proved["arrived"], json!(true));

        // Clear via patch_op_value.
        let clear_receipt = NavigationPlugin
            .patch_op_value("navigation.clear", &json!({}), &mut project)
            .expect("owned op")
            .expect("clear succeeds");
        assert_eq!(clear_receipt["configured"], json!(false));
        assert!(project.game.play.as_ref().unwrap().navigation.is_none());
    }
}
