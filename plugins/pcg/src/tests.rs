use super::*;
use engine::author::patch;

/// Register `PcgPlugin` globally once core `engine::registry::COMMANDS` no longer
/// carries static `geometry.*` rows (safe both pre-wiring and post-wiring).
fn ensure_registered() {
    if !engine::registry::COMMANDS
        .iter()
        .any(|c| c.name == "geometry.pcg")
    {
        crate::register_all();
    }
}

fn deck() -> Value {
    json!({"sweep":{"curve":{"points":[[0,0.1,-2],[0,0.1,2]],"conform":true},"segments":8},"collision":true})
}
fn hill() -> Value {
    json!({"id":"rise","input":{"type":"brush","value":{"center":[0,0],"radius":3,"add":1}}})
}
#[test]
fn direct_terrain_actions_update_bound_outputs_and_preserve_manual_sources() -> Result<()> {
    ensure_registered();
    let mut p = engine::project::template("blank")?;
    patch(
        &mut p,
        "geometry.generate",
        &json!({"id":"deck","recipe":deck()}),
    )?;
    let raw = world::fingerprint(p.by_id("deck").unwrap());
    let report = patch(&mut p, "geometry.layer", &hill())?;
    assert_eq!(report["affectedOutputs"], 1);
    let raised = world::fingerprint(p.by_id("deck").unwrap());
    assert_ne!(raw, raised);
    patch(
        &mut p,
        "scene.patch",
        &json!({"ops":[{"op":"game.set","field":"terrain.brushes.0.add","value":2}]}),
    )?;
    let manual = inspect(&p, "test", "geometry.layers", &json!({"source":true}))?;
    assert_eq!(manual["rows"][0]["overridden"], true);
    assert_eq!(manual["rows"][0]["input"]["value"]["add"], 1.);
    assert_eq!(manual["rows"][0]["manual"]["value"]["add"], 2.);
    patch(
        &mut p,
        "geometry.layer",
        &json!({"id":"rise","action":"clearOverride"}),
    )?;
    assert_eq!(world::fingerprint(p.by_id("deck").unwrap()), raised);
    let report = patch(
        &mut p,
        "terrain.brush",
        &json!({"value":{"center":[18,0],"radius":3,"add":1}}),
    )?;
    assert_eq!(report["retainedOutputs"], 1);
    assert_eq!(world::fingerprint(p.by_id("deck").unwrap()), raised);
    let report = patch(
        &mut p,
        "terrain.brush",
        &json!({"value":{"center":[0,0],"radius":3,"add":1}}),
    )?;
    assert_eq!(report["affectedOutputs"], 1);
    assert_ne!(world::fingerprint(p.by_id("deck").unwrap()), raised);
    patch(
        &mut p,
        "terrain.configure",
        &json!({"value":{"form":"flat"}}),
    )?;
    assert_eq!(world::fingerprint(p.by_id("deck").unwrap()), raised);
    patch(
        &mut p,
        "geometry.layer",
        &json!({"id":"rise","action":"remove"}),
    )?;
    assert_eq!(world::fingerprint(p.by_id("deck").unwrap()), raw);
    checked(p.validate())?;
    Ok(())
}

#[test]
fn generated_entities_keep_tombstones_and_manual_orphans() -> Result<()> {
    ensure_registered();
    let mut p = engine::project::template("blank")?;
    patch(
        &mut p,
        "scene.patch",
        &json!({"ops":[
            {"op":"geometry.generate","id":"deck","recipe":deck()},
            {"op":"remove","entity":"deck"}
        ]}),
    )?;
    let data = patch(&mut p, "geometry.layer", &hill())?;
    assert_eq!(data["outputs"][0]["suppressed"], true);
    assert!(p.by_id("deck").is_none());
    patch(
        &mut p,
        "geometry.generate",
        &json!({"id":"deck","restoreRemoved":true}),
    )?;
    patch(
        &mut p,
        "scene.patch",
        &json!({"ops":[
            {"op":"rename","entity":"deck","name":"Raised deck"},
            {"op":"set","entity":"deck","component":"Visual","field":"color","value":"#987650"},
            {"op":"geometry.layer","id":"rise","enabled":false}
        ]}),
    )?;
    let data = inspect(&p, "test", "geometry.inspect", &json!({"id":"deck"}))?;
    assert_eq!(
        data["overrides"],
        json!(["components.Visual.color", "name"])
    );
    let data = patch(&mut p, "geometry.remove", &json!({"id":"deck"}))?;
    assert_eq!(data["orphans"], json!(["deck"]));
    assert_eq!(p.by_id("deck").unwrap().name, "Raised deck");
    checked(p.validate())?;
    Ok(())
}

#[test]
fn placements_share_geometry_preserve_user_edits_and_scale_bodies() -> Result<()> {
    ensure_registered();
    let mut p = engine::project::template("blank")?;
    let scatter = json!({"state":{"seed":35,"stream":"forest"},"count":96,
        "bounds":[-20,-20,20,20],"spacing":1,"scale":[1.25,1.25],
        "alignNormal":true,"offset":0.5,"clearance":0.2});
    let recipe = json!({"visual":{"kind":"box"},"tags":["column"],
        "body":{"kind":"static","shape":{"type":"box","halfExtents":[0.5,0.5,0.5]}},
        "scatter":scatter});
    let preview = inspect(
        &p,
        "test",
        "geometry.scatter",
        &json!({"items":[scatter],"slice":{"offset":90,"limit":5}}),
    )?;
    assert_eq!(preview["rows"][0]["placements"][0]["slot"], 90);
    assert_eq!(preview["rows"][0]["nextOffset"], 95);
    let report = patch(
        &mut p,
        "geometry.instance",
        &json!({"id":"row","recipe":recipe}),
    )?;
    assert_eq!(report["changed"], 96);
    let placed = &p.by_id("row--90").unwrap().components;
    assert_eq!(placed.transform.scale, [1.25; 3]);
    assert_eq!(
        placed.body.as_ref().unwrap().shape,
        world::Shape::Box {
            half_extents: [0.625; 3]
        }
    );
    assert_eq!(
        json!(placed.transform.translation),
        preview["rows"][0]["placements"][0]["transform"]["translation"]
    );
    let mut catalog = art::visual::Catalog::default();
    let mut stream = art::visual::Stream::default();
    checked(art::visual::compile(
        &p,
        &Default::default(),
        Default::default(),
        &mut catalog,
        &mut stream,
    ))?;
    assert_eq!(catalog.models.len(), 1);
    assert_eq!(catalog.slots.len(), 96);
    checked(catalog.validate(&stream))?;
    let unchanged = patch(&mut p, "geometry.instance", &json!({"id":"row"}))?;
    assert_eq!(unchanged["changed"], 0);
    patch(
        &mut p,
        "scene.patch",
        &json!({"ops":[
            {"op":"remove","entity":"row--0"},
            {"op":"rename","entity":"row--1","name":"Marker"},
            {"op":"geometry.layer","id":"rise","input":{"type":"brush","value":{"center":[0,0],"radius":12,"add":1}}}
        ]}),
    )?;
    let report = inspect(
        &p,
        "test",
        "geometry.inspect",
        &json!({"id":"row","source":true}),
    )?;
    assert_eq!(report["suppressed"]["ids"], json!(["row--0"]));
    assert_eq!(report["overrides"], json!(["row--1"]));
    assert_eq!(report["terrainLayers"], json!(["rise"]));
    assert_eq!(report["recipe"], recipe);
    let remove = patch(&mut p, "geometry.remove", &json!({"id":"row"}))?;
    assert_eq!(remove["removed"], 94);
    assert_eq!(remove["orphans"]["ids"], json!(["row--1"]));
    assert_eq!(p.by_id("row--1").unwrap().name, "Marker");
    checked(p.validate())?;
    Ok(())
}
#[test]
fn path_copies_have_world_poses_and_can_change_recipe() -> Result<()> {
    ensure_registered();
    let mut p = engine::project::template("blank")?;
    let report = patch(
        &mut p,
        "scene.patch",
        &json!({"ops":[
            {"op":"geometry.layer","id":"rise","input":hill()["input"]},
            {"op":"geometry.instance","id":"poles","recipe":{"visual":{"kind":"box"},
                "path":{"count":3,"curve":{"points":[[-1,0.5,0],[1,0.5,0]],"conform":true}}}}
        ]}),
    )?;
    assert!(report.is_object());
    assert_eq!(
        art::scene::entity_matrix(&p, p.by_id("poles--1").unwrap())
            .transform_point3(glam::Vec3::ZERO)
            .to_array(),
        [0., 1.5, 0.]
    );
    patch(
        &mut p,
        "geometry.instance",
        &json!({"id":"poles","recipe":{"visual":{"kind":"box"},
        "transforms":[{"translation":[0,3,0]}]}}),
    )?;
    assert!(p.by_id("poles--1").is_none());
    assert_eq!(
        art::scene::entity_matrix(&p, p.by_id("poles--0").unwrap())
            .transform_point3(glam::Vec3::ZERO)
            .to_array(),
        [0., 3., 0.]
    );
    checked(p.validate())?;
    Ok(())
}

#[test]
fn every_published_authoring_example_has_executable_geometry() -> Result<()> {
    ensure_registered();
    let mut p = engine::project::template("blank")?;
    let mut operations = 0;
    for command in engine::registry::all_commands()
        .into_iter()
        .filter(|c| c.name.starts_with("geometry.") && c.name != "geometry.residency")
    {
        let args = &command.describe()["examples"][0];
        command.validate(args)?;
        match command.name {
            "geometry.fit" => {
                fit(std::path::Path::new("."), &mut p, args)?;
            }
            "geometry.remove" | "geometry.inspect" => continue,
            name if command.effect == "edit" => {
                edit(&mut p, name, args)?;
            }
            name => {
                inspect(&p, "test", name, args)?;
            }
        }
        operations += 1;
    }
    assert!(operations >= 13);
    checked(p.validate())?;
    Ok(())
}

#[test]
fn collision_cooking_follows_scale_parenting_and_reports_stale_sources() -> Result<()> {
    ensure_registered();
    let mut p = engine::project::template("blank")?;
    for value in [
        json!({"id":"base","name":"base","components":{"Transform":{"translation":[2,0,0]}}}),
        json!({"id":"shape","parent":"base","name":"shape","components":{"Transform":{"translation":[4,0,0],"scale":[2,1,1]},
            "Visual":{"kind":"group","parts":[{"kind":"box","size":[1,2,3],"translation":[0,1,0]}]}}}),
    ] {
        p.scene.entities.push(decode(&value)?)
    }
    checked(p.validate())?;
    let source = json!({"entity":"shape","settings":{"kind":"hull"}});
    let preview = inspect(
        &p,
        "test",
        "geometry.collision",
        &json!({"items":[source],"slice":{"shape":0}}),
    )?;
    assert_eq!(
        preview["rows"][0]["shapes"][0]["translation"],
        json!([6., 1., 0.])
    );
    assert_eq!(
        preview["rows"][0]["shapes"][0]["shape"]["vertices"]
            .as_array()
            .unwrap()
            .len(),
        8
    );
    let spatial = inspect(
        &p,
        "test",
        "geometry.query",
        &json!({"items":[{"type":"nearest","origin":[6,0,0]}]}),
    )?;
    assert_eq!(
        spatial["rows"][0]["hits"][0]["position"],
        json!([6., 0., 0.])
    );
    collision::generate(None, &mut p, &json!({"id":"solid","recipe":source}))?;
    assert_eq!(stale_fits(&p), json!([]));
    let report = patch(
        &mut p,
        "geometry.layer",
        &json!({"id":"lift","input":{"type":"brush","value":{"center":[2,0],"radius":1,"add":1}}}),
    )?;
    assert_eq!(report["affectedOutputs"], 1);
    let collider = p.by_id("solid--0").unwrap();
    assert_eq!(collider.components.transform.translation, [6., 2., 0.]);
    assert_eq!(stale_fits(&p), json!([]));
    patch(
        &mut p,
        "scene.patch",
        &json!({"ops":[
            {"op":"set","entity":"shape","component":"Transform","field":"translation","value":[6,0,0]}
        ]}),
    )?;
    assert_eq!(stale_fits(&p)[0]["id"], "solid");
    collision::generate(None, &mut p, &json!({"id":"solid"}))?;
    assert_eq!(
        p.by_id("solid--0")
            .unwrap()
            .components
            .transform
            .translation,
        [8., 2., 0.]
    );
    assert_eq!(stale_fits(&p), json!([]));
    checked(p.validate())?;
    Ok(())
}
#[test]
fn generated_collision_keeps_private_source_attribution() {
    let mut p = engine::project::template("blank").unwrap();
    p.scene.recipes.insert(recipes::key("sample"),json!({"kind":"collision","version":1,
        "info":{"shapeCount":1,"source":{"assets":[{"id":"private","digest":"old","license":"custom","author":"A","distribute":false}]}}}));
    assert_eq!(collision_users(&p, "private"), ["collision:sample"]);
    assert!(check_collision_rights(&p).is_err());
    assert_eq!(engine::assets::users(&p, "private"), ["collision:sample"]);
    assert!(engine::assets::check_rights(&p).is_err());
    assert_eq!(stale_fits(&p)[0]["id"], "sample");
    p.scene.recipes.clear();
    assert!(check_collision_rights(&p).is_ok());
    assert!(engine::assets::check_rights(&p).is_ok());
}
#[test]
fn ragdoll_rows_assemble_bodies_and_joints_from_bones() -> Result<()> {
    let p = engine::project::template("blank")?;
    let mut example = json!({});
    examples::apply("geometry.ragdoll", &mut example);
    let report = inspect(&p, "r", "geometry.ragdoll", &example)?;
    let row = &report["rows"][0];
    let parts = row["parts"].as_array().unwrap();
    assert_eq!(parts.len(), 6);
    assert_eq!(parts[0]["id"], "hero.Hips");
    assert_eq!(parts[4]["body"]["shape"]["type"], "capsule");
    let joints: Vec<world::physics::Joint> = serde_json::from_value(row["joints"].clone())?;
    assert_eq!(joints.len(), 5);
    assert!(matches!(
        joints[3].kind,
        world::physics::JointKind::Hinge {
            limits: Some(_),
            ..
        }
    ));
    world::PhysicsConfig {
        joints,
        ..Default::default()
    }
    .validate()
    .map_err(anyhow::Error::msg)?;
    // Parent-relative bones give the same ragdoll.
    let mut local = example.clone();
    local["items"][0]["local"] = json!(true);
    for (i, at) in [
        [0., 1., 0.],
        [0., 0.15, 0.],
        [0., 0.4, 0.],
        [0.09, -0.07, 0.],
        [0., -0.43, 0.],
        [0., -0.42, 0.],
    ]
    .iter()
    .enumerate()
    {
        local["items"][0]["bones"][i]["translation"] = json!(at);
    }
    let same = inspect(&p, "r", "geometry.ragdoll", &local)?;
    for (a, b) in same["rows"][0]["parts"].as_array().unwrap().iter().zip(parts) {
        assert_eq!(a["id"], b["id"]);
        for k in 0..3 {
            assert!(
                (a["translation"][k].as_f64().unwrap() - b["translation"][k].as_f64().unwrap())
                    .abs()
                    < 1e-5
            );
        }
    }
    assert!(row.get("link").is_none());
    // Naming the actor adds the link that lets its animation switch over.
    let mut linked = example.clone();
    linked["items"][0]["actor"] = json!("hero");
    let link: world::physics::ragdoll::Link =
        serde_json::from_value(inspect(&p, "r", "geometry.ragdoll", &linked)?["rows"][0]["link"].clone())?;
    assert_eq!(
        (
            link.actor.as_str(),
            link.parts.len(),
            link.parts[0].body.as_str(),
            link.parts[0].node.as_str()
        ),
        ("hero", 6, "hero.Hips", "Hips")
    );
    world::PhysicsConfig {
        joints: vec![],
        ragdolls: vec![link],
        ..Default::default()
    }
    .validate()
    .map_err(anyhow::Error::msg)?;
    // A skeleton with no recognisable bones is refused with a reason.
    let bad = json!({"items":[{"bones":[{"name":"a","translation":[0,0,0]}]}]});
    assert!(inspect(&p, "r", "geometry.ragdoll", &bad).is_err());
    Ok(())
}

#[test]
fn pcg_graph_scatters_nested_prefabs_with_filters_overrides_and_tombstones() -> Result<()> {
    ensure_registered();
    let mut p = engine::project::template("blank")?;
    patch(
        &mut p,
        "scene.patch",
        &json!({"ops":[
            {"op":"prefab.define","prefab":"streetLamp","tree":{
                "tags":["lamp_root"],
                "children":{
                    "pole":{"at":[0,1.5,0],"components":{
                        "Visual":{"kind":"box","size":[0.2,3.0,0.2],"color":"#444444"},
                        "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.1,1.5,0.1]}}
                    }},
                    "bulb":{"at":[0,3.1,0],"components":{
                        "Visual":{"kind":"sphere","size":[0.3,0.3,0.3],"color":"#ffffff"},
                        "Light":{"color":"#ffffff","lumens":120,"radius":7}
                    }}
                }
            }},
            {"op":"create","id":"monument","at":[0,0,0],"tags":["keepout"],
                "components":{"Visual":{"kind":"box","size":[2,2,2],"color":"#999999"}}}
        ]}),
    )?;
    let make_recipe = |bulb_color: &str| {
        json!({
            "seed": 77,
            "nodes": [
                {"type":"sample","id":"grid","mode":"grid","bounds":[-12,-12,12,12],"spacing":3.0},
                {"type":"filter","id":"clean","input":"grid",
                    "excludeRegions":[{"outer":[[-12,-12],[-4,-12],[-4,-4],[-12,-4]]}],
                    "excludeTags":["keepout"],"excludeRadius":3.5,"spacing":2.5},
                {"type":"transform","id":"orient","input":"clean",
                    "yawDegrees":[0,360],"snapTerrain":true,"addTags":["pcg_lamp"]},
                {"type":"spawnPrefab","id":"lamps","input":"orient","prefab":"streetLamp",
                    "overrides":{"bulb":{"Light":{"color":bulb_color}}},
                    "tags":["street"],"maxInstances":10}
            ]
        })
    };
    let out = patch(
        &mut p,
        "geometry.pcg",
        &json!({"id":"boulevard","recipe":make_recipe("#ffdd88")}),
    )?;
    let spawned = out["info"]["instances"].as_u64().unwrap() as usize;
    assert!((4..=10).contains(&spawned), "{out}");
    // Determinism: re-running the identical PCG graph produces exact same entities.
    let snap = p.scene.entities.clone();
    patch(&mut p, "geometry.pcg", &json!({"id":"boulevard"}))?;
    assert_eq!(p.scene.entities, snap);
    // Verify nested children, parent wiring, overrides, and spatial exclusions.
    let roots: Vec<String> = p
        .scene
        .entities
        .iter()
        .filter(|e| e.parent.is_none() && e.id.starts_with("boulevard--"))
        .map(|e| e.id.clone())
        .collect();
    assert_eq!(roots.len(), spawned);
    for root_id in &roots {
        let root = p.by_id(root_id).unwrap();
        let [x, _, z] = root.components.transform.translation;
        assert!(
            !((-12.0..=-4.0).contains(&x) && (-12.0..=-4.0).contains(&z)),
            "in excluded region: {x},{z}"
        );
        assert!(x.hypot(z) >= 3.49, "too close to keepout monument: {x},{z}");
        let bulb = p
            .by_id(&format!("{root_id}--bulb"))
            .expect("nested bulb child");
        assert_eq!(bulb.parent.as_deref(), Some(root_id.as_str()));
        assert_eq!(bulb.components.light.as_ref().unwrap().color, "#ffdd88");
        let pole = p
            .by_id(&format!("{root_id}--pole"))
            .expect("nested pole child");
        assert_eq!(pole.parent.as_deref(), Some(root_id.as_str()));
    }
    // Hand-edit one bulb's lumens and remove a second root (tombstone).
    let keep_root = roots[0].clone();
    let keep_bulb = format!("{keep_root}--bulb");
    let drop_root = roots[1].clone();
    patch(
        &mut p,
        "scene.patch",
        &json!({"ops":[
            {"op":"set","entity":keep_bulb,"component":"Light","field":"lumens","value":333},
            {"op":"remove","entity":drop_root,"recursive":true}
        ]}),
    )?;
    // Re-run PCG with a new bulb color: hand-edited lumens survive, tombstone stays suppressed, others update.
    let regen = patch(
        &mut p,
        "geometry.pcg",
        &json!({"id":"boulevard","recipe":make_recipe("#aaccff")}),
    )?;
    assert!(
        p.by_id(&drop_root).is_none(),
        "deleted PCG root should stay suppressed: {regen}"
    );
    let edited_light = p.by_id(&keep_bulb).unwrap().components.light.as_ref().unwrap();
    assert_eq!(edited_light.lumens, 333.0);
    assert_eq!(edited_light.color, "#aaccff");
    let other_bulb = p.by_id(&format!("{}--bulb", roots[2])).unwrap();
    assert_eq!(other_bulb.components.light.as_ref().unwrap().color, "#aaccff");
    // Inspect and restoreRemoved.
    let info = inspect(
        &p,
        "r1",
        "geometry.inspect",
        &json!({"id":"boulevard","source":true}),
    )?;
    assert_eq!(info["kind"], "pcg");
    patch(
        &mut p,
        "geometry.pcg",
        &json!({"id":"boulevard","restoreRemoved":true}),
    )?;
    assert!(p.by_id(&drop_root).is_some());
    // Removing the PCG recipe cleans unmodified outputs and retains the hand-edited bulb as orphan.
    let removed = patch(&mut p, "geometry.remove", &json!({"id":"boulevard"}))?;
    assert!(
        removed["orphans"]["ids"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == &keep_bulb),
        "{removed}"
    );
    assert!(p.by_id(&keep_bulb).is_some());
    assert!(p.by_id(&keep_bulb).unwrap().parent.is_none());
    checked(p.validate())?;
    Ok(())
}

#[test]
fn interior_multi_storey_walkability_proven_with_navigation_prove() -> Result<()> {
    ensure_registered();
    pe_navigation::register_sim();
    let mut p = engine::project::template("blank")?;
    let blueprint = json!({
        "storeyHeight": 3.0,
        "wallThickness": 0.2,
        "slabThickness": 0.2,
        "roof": true,
        "floors": [
            {
                "level": 0,
                "rooms": [
                    {"id": "hall", "bounds": [-5, -4, 0, 4]},
                    {"id": "stairHall", "bounds": [0, -4, 8, 4]}
                ],
                "walls": [
                    {"id": "west", "from": [-5, -4], "to": [-5, 4],
                        "openings": [{"kind": "window", "at": 4.0, "width": 1.6, "height": 1.2, "sillHeight": 1.0}]},
                    {"id": "north", "from": [-5, -4], "to": [8, -4]},
                    {"id": "east", "from": [8, -4], "to": [8, 4]},
                    {"id": "south", "from": [-5, 4], "to": [8, 4],
                        "openings": [{"kind": "door", "at": 2.5, "width": 1.6, "height": 2.3}]},
                    {"id": "divider", "from": [0, -4], "to": [0, 4],
                        "openings": [{"kind": "door", "at": 4.0, "width": 2.0, "height": 2.4}]}
                ],
                "autoWalls": false
            },
            {
                "level": 1,
                "rooms": [
                    {"id": "upperWest", "bounds": [-5, -4, 0, 4]},
                    {"id": "upperEast", "bounds": [0, -4, 8, 4]}
                ],
                "walls": [
                    {"id": "west", "from": [-5, -4], "to": [-5, 4]},
                    {"id": "north", "from": [-5, -4], "to": [8, -4]},
                    {"id": "east", "from": [8, -4], "to": [8, 4]},
                    {"id": "south", "from": [-5, 4], "to": [8, 4]},
                    {"id": "divider", "from": [0, -4], "to": [0, 4],
                        "openings": [{"kind": "door", "at": 5.5, "width": 2.0, "height": 2.4}]}
                ],
                "autoWalls": false
            }
        ],
        "stairs": [
            {
                "id": "main",
                "fromFloor": 0,
                "toFloor": 1,
                "from": [1.0, -1.5],
                "to": [6.0, -1.5],
                "width": 1.8,
                "stepHeight": 0.2,
                "collider": "ramp",
                "railings": true
            }
        ],
        "fixtures": [
            {"id": "upperLamp", "floor": 1, "at": [-2.5, 2.5, 0.0], "kind": "light", "color": "#ffeecc", "lumens": 150, "radius": 8}
        ]
    });
    let report = patch(
        &mut p,
        "geometry.interior",
        &json!({
            "id": "manor",
            "prefab": "manorPrefab",
            "blueprint": blueprint,
            "instantiate": {
                "id": "manor_a",
                "at": [0, 0, 0],
                "overrides": {
                    "fixture_upperLamp": { "Light": { "color": "#ffaa00" } }
                }
            }
        }),
    )?;
    assert_eq!(report["stats"]["storeys"], 2);
    assert_eq!(report["stats"]["stairs"], 1);
    assert_eq!(report["stats"]["doorways"], 3);
    assert_eq!(report["stats"]["windows"], 1);
    assert!(p.scene.prefab_trees.contains_key("manorPrefab"));
    let lamp = p
        .by_id("manor_a--fixture_upperLamp")
        .expect("instantiated fixture");
    assert_eq!(lamp.components.light.as_ref().unwrap().color, "#ffaa00");
    assert_eq!(lamp.parent.as_deref(), Some("manor_a"));

    // Configure 3D navigation with terrain disabled to prove walkability 100% on generated slabs & stairs.
    let nav_cfg: world::navigation::walk::Config = decode(&json!({
        "bounds": [-7, -6, 10, 6],
        "cell": 0.35,
        "profiles": {
            "walk": {
                "radius": 0.35,
                "height": 1.7,
                "stepHeight": 0.4,
                "maxSlopeDegrees": 45,
                "terrain": false
            }
        }
    }))?;
    checked(nav_cfg.validate())?;
    p.game
        .play
        .as_mut()
        .context("navigation meshes require game.play")?
        .navigation = Some(nav_cfg);
    patch(
        &mut p,
        "scene.patch",
        &json!({"ops":[
            {"op":"create","id":"walker","at":[-3.0,0.9,0.0],"components":{
                "Body":{"kind":"kinematic","shape":{"type":"capsule","radius":0.35,"halfHeight":0.5},"terrain":false}
            }}
        ]}),
    )?;
    checked(p.validate())?;

    let cfg = p
        .game
        .play
        .as_ref()
        .and_then(|play| play.navigation.as_ref())
        .context("missing navigation config")?;
    let physics = checked(AuthoredSpace::new(&p))?.physics;
    let terrain = p.game.terrain();
    let water_y = p.game.environment.water_y;
    let nav_mesh = checked(world::navigation::walk::Mesh::bake(
        cfg, terrain, water_y, &physics,
    ))?;
    let proof_req: world::navigation::walk::Proof = decode(&json!({
        "actor": "walker",
        "goal": { "profile": "walk", "to": [-2.5, 3.0, 1.5], "speed": 4.0, "acceptance": 0.45 },
        "ticks": 600,
        "stride": 20
    }))?;
    let proof = checked(nav_mesh.prove(terrain, water_y, &physics, 0, &proof_req))?;
    assert_eq!(proof["controllerVerified"], true, "proof failed: {proof}");
    assert_eq!(proof["arrived"], true, "did not arrive on floor 2: {proof}");
    let start_y = proof["start"][1].as_f64().unwrap();
    let end_y = proof["end"][1].as_f64().unwrap();
    assert!(start_y < 0.25, "expected floor 0 start, got {start_y}");
    assert!(
        end_y >= 2.85,
        "expected floor 1 destination (~3.0 m), got {end_y}"
    );
    assert_eq!(proof["unsupportedTicks"], 0);
    assert!(
        proof["supports"]
            .as_array()
            .unwrap()
            .iter()
            .any(|s| s == "manor_a--stair_main_ramp"),
        "expected staircase support in proof: {}",
        proof["supports"]
    );

    // Inspect recipe and instantiate a second rotated copy from the reusable prefab.
    let info = inspect(
        &p,
        "r2",
        "geometry.inspect",
        &json!({"id":"manor","source":true}),
    )?;
    assert_eq!(info["kind"], "interior");
    assert_eq!(info["prefab"], "manorPrefab");
    patch(
        &mut p,
        "prefab.instantiate",
        &json!({
            "prefab": "manorPrefab",
            "id": "manor_b",
            "at": [20, 0, 0],
            "rotation": [0.0, std::f32::consts::FRAC_1_SQRT_2, 0.0, std::f32::consts::FRAC_1_SQRT_2]
        }),
    )?;
    checked(p.validate())?;
    Ok(())
}

#[test]
fn registry_and_sdk_types_expose_scene_graph_pcg_and_interior() -> Result<()> {
    ensure_registered();
    for name in [
        "geometry.pcg",
        "geometry.interior",
        "prefab.define",
        "prefab.instantiate",
        "prefab.pool",
    ] {
        let cmd = engine::registry::get(name)
            .with_context(|| format!("missing command {name}"))?;
        let desc = cmd.describe();
        assert_eq!(desc["name"], name);
    }
    let found_pcg = engine::registry::search(&json!({"query": "pcg"}))?;
    assert!(
        found_pcg["matches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["name"] == "geometry.pcg")
    );
    let found_interior = engine::registry::search(&json!({"query": "staircase"}))?;
    assert!(
        found_interior["matches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["name"] == "geometry.interior")
    );
    let dts = engine::registry::types();
    for symbol in [
        "parent(",
        "children(",
        "ancestors(",
        "descendants(",
        "findChild(",
        "sendUp(",
        "sendDown(",
    ] {
        assert!(dts.contains(symbol), "sdk.types missing {symbol}");
    }
    Ok(())
}

#[test]
fn mesh_collision_fit_preserves_sections_surfaces_and_uvs_for_queries() -> Result<()> {
    let mut p = engine::project::template("blank")?;
    let entity = json!({
        "id": "bench",
        "name": "bench",
        "components": {
            "Transform": {"translation": [0, 0, 0]},
            "Visual": {
                "kind": "group",
                "parts": [
                    {"kind": "box", "size": [1, 1, 1], "translation": [-1, 0.5, 0]},
                    {"kind": "box", "size": [1, 1, 1], "translation": [1, 0.5, 0]}
                ]
            }
        }
    });
    p.scene.entities.push(decode(&entity)?);
    checked(p.validate())?;

    let recipe = json!({
        "entity": "bench",
        "settings": {"kind": "mesh"},
        "sectionSurfaces": {"0": "wood", "1": "metal"}
    });
    let preview = inspect(
        &p,
        "test",
        "geometry.collision",
        &json!({"items": [recipe]}),
    )?;
    let row = &preview["rows"][0]["shapes"][0];
    assert_eq!(row["sectionCount"], 2);
    assert_eq!(row["surfaces"], json!(["wood", "metal"]));
    assert!(row["uvCount"].as_u64().unwrap() > 0);

    // Invalid sectionSurfaces on non-mesh fit or bad surface name is rejected.
    let bad_kind = json!({
        "entity": "bench",
        "settings": {"kind": "hull"},
        "sectionSurfaces": {"0": "wood"}
    });
    assert!(inspect(&p, "test", "geometry.collision", &json!({"items": [bad_kind]})).is_err());
    let bad_name = json!({
        "entity": "bench",
        "settings": {"kind": "mesh"},
        "sectionSurfaces": {"0": "invalid surface!"}
    });
    assert!(inspect(&p, "test", "geometry.collision", &json!({"items": [bad_name]})).is_err());

    // Generate the fitted collider entity and raycast against both sections.
    collision::generate(None, &mut p, &json!({"id": "benchCol", "recipe": recipe}))?;
    checked(p.validate())?;
    let col = p.by_id("benchCol--0").context("generated collider")?;
    let body = col.components.body.as_ref().context("collider body")?;
    assert_eq!(body.surfaces, vec!["wood", "metal"]);
    assert!(!body.triangle_sections.is_empty());
    assert!(!body.triangle_surfaces.is_empty());
    assert!(!body.uvs.is_empty());

    let mut physics = world::Physics::default();
    physics
        .insert(
            "bench",
            body,
            col.components.transform.translation,
            col.components.transform.rotation,
        )
        .map_err(anyhow::Error::msg)?;
    let void = world::Terrain {
        form: world::Landform::Void,
        ..Default::default()
    };
    let left = physics
        .query(
            &void,
            &world::physics::PhysicsQuery::Ray {
                origin: [-1., 4., 0.],
                direction: [0., -1., 0.],
                distance: 10.,
                filter: Default::default(),
            },
        )
        .map_err(anyhow::Error::msg)?;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].surface.as_deref(), Some("wood"));
    assert_eq!(left[0].section, Some(0));
    assert!(left[0].triangle.is_some());
    assert!(left[0].uv.is_some());

    let right = physics
        .query(
            &void,
            &world::physics::PhysicsQuery::Ray {
                origin: [1., 4., 0.],
                direction: [0., -1., 0.],
                distance: 10.,
                filter: Default::default(),
            },
        )
        .map_err(anyhow::Error::msg)?;
    assert_eq!(right.len(), 1);
    assert_eq!(right[0].surface.as_deref(), Some("metal"));
    assert_eq!(right[0].section, Some(1));
    assert!(right[0].triangle.is_some());
    assert!(right[0].uv.is_some());
    Ok(())
}

#[test]
fn landscape_operations_paint_cut_and_report_what_they_need() -> Result<()> {
    ensure_registered();
    let mut p = engine::project::template("blank")?;
    let error = |r: Result<Value>| r.unwrap_err().to_string();
    patch(
        &mut p,
        "terrain.configure",
        &json!({"value":{"form":"flat","water":"dry"}}),
    )?;
    let hole = json!({"value":{"center":[8,0],"size":[4,4]}});
    assert!(error(patch(&mut p.clone(), "terrain.hole", &hole)).contains("terrain.landscape"));
    patch(
        &mut p,
        "terrain.landscape",
        &json!({"value":{"spacing":1,"cells":64}}),
    )?;
    // Sampled between the edits, as a preview does: nothing old may remain.
    assert!(!p.game.terrain().hole(8., 0.));
    patch(&mut p, "terrain.hole", &hole)?;
    assert!(p.game.terrain().hole(8., 0.) && !p.game.terrain().hole(12., 0.));
    // No way of placing points puts one over the hole.
    let mut placed = p.clone();
    patch(
        &mut placed,
        "scene.patch",
        &json!({"ops":[{"op":"prefab.define","prefab":"post","tree":{"children":{
            "pole":{"at":[0,0.5,0],"components":{
                "Visual":{"kind":"box","size":[0.2,1,0.2],"color":"#444444"}}}}}}]}),
    )?;
    let area = json!([2.5, -5.5, 13.5, 5.5]);
    let line = json!({"kind":"linear","points":[[2,0,0],[14,0,0]]});
    for (id, sample, snap) in [
        ("grid", json!({"mode":"grid","bounds":area,"spacing":1}), false),
        ("random", json!({"mode":"random","bounds":area,"count":80}), false),
        ("spline", json!({"mode":"spline","spline":line,"count":25}), false),
        ("snapped", json!({"mode":"grid","bounds":area,"spacing":1,"conformTerrain":false}), true),
    ] {
        let mut sample = sample;
        sample["type"] = json!("sample");
        sample["id"] = json!("s");
        let recipe = json!({"seed":7,"nodes":[sample,
            {"type":"transform","id":"t","input":"s","snapTerrain":snap},
            {"type":"spawnPrefab","id":"o","input":"t","prefab":"post"}]});
        let out = patch(&mut placed, "geometry.pcg", &json!({"id":id,"recipe":recipe}))?;
        let own = format!("{id}--");
        let posts = placed.scene.entities.iter();
        let posts: Vec<_> = posts.filter(|e| e.parent.is_none() && e.id.starts_with(&own)).collect();
        assert!(posts.len() > 10, "{id} {out}");
        for e in posts {
            let [x, _, z] = e.components.transform.translation;
            assert!(!p.game.terrain().hole(x, z), "{id} {x} {z}");
        }
    }
    patch(
        &mut p,
        "terrain.brush",
        &json!({"value":{"center":[-8,0],"radius":4,"core":0.5,"add":3}}),
    )?;
    assert!(p.game.terrain().height(-8., 0.) > 2.9);
    checked(p.validate())?;
    let layers =
        json!({"value":{"spacing":1,"cells":64,"layers":[{"id":"rock","material":"rock","meters":4}]}});
    assert!(error(patch(&mut p.clone(), "terrain.landscape", &layers)).contains("terrain.surfaces"));
    assert!(
        error(patch(&mut p.clone(), "terrain.landscape", &json!({"value":{"cells":48}})))
            .contains("cells per side")
    );
    p.game.terrain.as_mut().unwrap().surfaces =
        Some(serde_json::from_value(json!({"ground":{"material":"soil","meters":2}}))?);
    patch(&mut p, "terrain.landscape", &layers)?;
    let stroke = |layer: &str| {
        json!({"value":{"layer":layer,"points":[[0,0],[10,0]],"radius":3,"core":0.5}})
    };
    assert!(error(patch(&mut p.clone(), "terrain.paint", &stroke("ice"))).contains("missing layer ice"));
    patch(&mut p, "terrain.paint", &stroke("rock"))?;
    assert_eq!(
        p.game.terrain().landscape.as_ref().unwrap().weights(5., 1.)[0],
        1.
    );
    // The named surfaces have to exist before the project can be used.
    assert!(
        checked(p.validate())
            .unwrap_err()
            .to_string()
            .contains("terrain surface")
    );
    patch(&mut p, "terrain.landscape", &json!({"value":null}))?;
    assert!(p.game.terrain().landscape.is_none());
    Ok(())
}

#[test]
fn interior_surface_style_wires_shading_opacity_and_emission() {
    // Interior SurfaceStyle wires shading, opacity, and emission into styled_box().
    let blueprint: crate::geometry::InteriorBlueprint = serde_json::from_value(json!({
        "materials": {
            "floor": {
                "material": "opaque_mat",
                "opacity": 0.9,
                "emission": 1.25,
                "shading": { "family": "clearcoat", "weight": 0.6, "roughness": 0.15 }
            }
        },
        "floors": [{
            "rooms": [{ "id": "main", "bounds": [-4.0, -4.0, 4.0, 4.0] }]
        }]
    }))
    .unwrap();
    let built = blueprint.build("test_hall").unwrap();
    let floor_node = built
        .tree
        .children
        .get("f0_floor_main_0")
        .expect("floor node");
    let floor_vis = floor_node
        .components
        .as_ref()
        .unwrap()
        .visual
        .as_ref()
        .unwrap();
    assert_eq!(floor_vis.material.as_deref(), Some("opaque_mat"));
    assert_eq!(floor_vis.opacity, 0.9);
    assert_eq!(floor_vis.emission, 1.25);
    assert_eq!(
        floor_vis.shading.unwrap().family,
        world::shading::Family::Clearcoat
    );
}

#[test]
fn generated_mesh_recipe_respects_world_entity_and_body_budgets() -> Result<()> {
    let mut p = engine::project::template("blank")?;
    let initial = p.scene.entities.len();
    for i in initial..16_384 {
        p.scene.entities.push(world::Entity {
            id: format!("pad_{i}"),
            name: format!("pad_{i}"),
            parent: None,
            tags: vec![],
            components: world::Components::default(),
        });
    }
    assert_eq!(p.scene.entities.len(), 16_384);

    // Unconstrained default allows generating past the legacy 16,384 entity ceiling.
    recipes::generate(&mut p, &json!({"id":"deck_unconstrained","recipe":deck()}))?;
    assert_eq!(p.scene.entities.len(), 16_385);

    // Explicit web guardrail enforces 16,384 entities.
    p.game.budgets = Some(world::Budgets {
        profile: Some("web".into()),
        ..Default::default()
    });
    let err = recipes::generate(&mut p, &json!({"id":"deck_web_blocked","recipe":deck()}))
        .unwrap_err()
        .to_string();
    assert!(err.contains("Entity capacity exceeded"), "{err}");

    // Raising game.budgets.world.entities lifts the explicit ceiling cleanly.
    p.game.budgets = Some(world::Budgets {
        world: Some(world::WorldBudgets {
            entities: Some(16_386),
            bodies: Some(1),
        }),
        ..Default::default()
    });
    // One collision body already exists from deck_unconstrained; another colliding mesh hits wb.bodies.
    let body_err = recipes::generate(&mut p, &json!({"id":"deck_body_blocked","recipe":deck()}))
        .unwrap_err()
        .to_string();
    assert!(body_err.contains("Body capacity exceeded"), "{body_err}");

    // Non-colliding recipe succeeds within the raised entity budget.
    let mut no_collision = deck();
    no_collision["collision"] = json!(false);
    recipes::generate(&mut p, &json!({"id":"deck_raised","recipe":no_collision}))?;
    assert_eq!(p.scene.entities.len(), 16_386);
    Ok(())
}
