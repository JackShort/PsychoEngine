use super::*;
use crate::author::patch;
fn deck() -> Value {
    json!({"sweep":{"curve":{"points":[[0,0.1,-2],[0,0.1,2]],"conform":true},"segments":8},"collision":true})
}
fn hill() -> Value {
    json!({"id":"rise","input":{"type":"brush","value":{"center":[0,0],"radius":3,"add":1}}})
}
#[test]
fn direct_terrain_actions_update_bound_outputs_and_preserve_manual_sources() -> Result<()> {
    let mut p = crate::project::template("blank")?;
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
    let mut p = crate::project::template("blank")?;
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
    let mut p = crate::project::template("blank")?;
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
    let mut p = crate::project::template("blank")?;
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
    let mut p = crate::project::template("blank")?;
    let mut operations = 0;
    for command in crate::registry::COMMANDS
        .iter()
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
    let mut p = crate::project::template("blank")?;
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
    let mut p = crate::project::template("blank").unwrap();
    p.scene.recipes.insert(recipes::key("sample"),json!({"kind":"collision","version":1,
        "info":{"shapeCount":1,"source":{"assets":[{"id":"private","digest":"old","license":"custom","author":"A","distribute":false}]}}}));
    assert_eq!(crate::assets::users(&p, "private"), ["collision:sample"]);
    assert!(crate::assets::check_rights(&p).is_err());
    assert_eq!(stale_fits(&p)[0]["id"], "sample");
    p.scene.recipes.clear();
    assert!(crate::assets::check_rights(&p).is_ok());
}
#[test]
fn ragdoll_rows_assemble_bodies_and_joints_from_bones() -> Result<()> {
    let p = crate::project::template("blank")?;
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
    assert!(matches!(joints[3].kind, world::physics::JointKind::Hinge { limits: Some(_), .. }));
    world::PhysicsConfig { joints, ..Default::default() }.validate().map_err(anyhow::Error::msg)?;
    // Parent-relative bones give the same ragdoll.
    let mut local = example.clone();
    local["items"][0]["local"] = json!(true);
    for (i, at) in [[0., 1., 0.], [0., 0.15, 0.], [0., 0.4, 0.], [0.09, -0.07, 0.], [0., -0.43, 0.], [0., -0.42, 0.]].iter().enumerate() {
        local["items"][0]["bones"][i]["translation"] = json!(at);
    }
    let same = inspect(&p, "r", "geometry.ragdoll", &local)?;
    for (a, b) in same["rows"][0]["parts"].as_array().unwrap().iter().zip(parts) {
        assert_eq!(a["id"], b["id"]);
        for k in 0..3 {
            assert!((a["translation"][k].as_f64().unwrap() - b["translation"][k].as_f64().unwrap()).abs() < 1e-5);
        }
    }
    assert!(row.get("link").is_none());
    // Naming the actor adds the link that lets its animation switch over.
    let mut linked = example.clone();
    linked["items"][0]["actor"] = json!("hero");
    let link: world::physics::ragdoll::Link = serde_json::from_value(inspect(&p, "r", "geometry.ragdoll", &linked)?["rows"][0]["link"].clone())?;
    assert_eq!((link.actor.as_str(), link.parts.len(), link.parts[0].body.as_str(), link.parts[0].node.as_str()), ("hero", 6, "hero.Hips", "Hips"));
    world::PhysicsConfig { joints: vec![], ragdolls: vec![link], ..Default::default() }.validate().map_err(anyhow::Error::msg)?;
    // A skeleton with no recognisable bones is refused with a reason.
    let bad = json!({"items":[{"bones":[{"name":"a","translation":[0,0,0]}]}]});
    assert!(inspect(&p, "r", "geometry.ragdoll", &bad).is_err());
    Ok(())
}
