//! Public inspection of authored and live 3D navigation surfaces.
//! All planning, movement, validation and controller tests run in world.
use crate::error::Args;
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use world::{
    Arcade, Physics, Project, Stage, Terrain,
    geometry::AuthoredSpace,
    navigation::walk::{Check, Config, Frame, MAX_EXPANSIONS, Mesh, Proof, Request},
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
                    .unwrap_or_else(|| mesh.config.profiles.keys().next().unwrap().as_str());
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
    let p = crate::levels::scope(p, a)?;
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
    let xyz = json!({"type":"array","minItems":3,"maxItems":3,"items":{"type":"number","minimum":-10000,"maximum":10000},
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
            if fields.get("toLevel").is_some() {
                fields["toLevel"]["description"] = json!(
                    "Level that to belongs to. The result is the part of the route inside the queried level, with handoff naming the level that takes over"
                );
                fields["exit"] = json!({"type":"array","minItems":3,"maxItems":3,"items":{"type":"number","minimum":-10000,"maximum":10000},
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
