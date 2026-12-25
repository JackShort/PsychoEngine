//! Decals that stick to an actor, traced beside the real-time picture.
use super::super::*;
use crate::{Level, render::native::wait};
use art::{
    Mat4, Quat, Vec2, Vec3, vec3,
    visual::{ModelVertex, Piece, Skin, Stream},
};

const SIZE: [u32; 2] = [160, 120];
const CAMERA: &str = r#"{"eye":[2,21.1,4],"target":[2,21.1,0],"fov":40}"#;
/// A panel of one by two metres that is skinned to two bones and bent at half
/// its height. Red sticks to it in the space it had before that, blue hangs
/// on the upper bone, and green stands in the world.
fn bent_panel() -> (Game, Renderer) {
    let mut stream = Stream::default();
    for y in 0..=16u32 {
        for x in 0..=8u32 {
            let p = vec3(x as f32 / 8. - 0.5, y as f32 / 8., 0.);
            let mut v = ModelVertex::new(p, Vec3::Z, Vec2::ZERO);
            v.joints = [u16::from(y >= 8), 0, 0, 0];
            stream.vertices.push(v);
        }
    }
    for y in 0..16 {
        for x in 0..8 {
            let i = y * 9 + x;
            stream.indices.extend([i, i + 1, i + 10, i + 10, i + 9, i]);
        }
    }
    let mut piece = Piece::measure(&stream, 0).unwrap();
    piece.skin = Some(0);
    piece.material.color = [0.7, 0.7, 0.7, 1.];
    let mut model = art::visual::Model { source: "panel".into(), pieces: vec![piece], ..Default::default() };
    let turn = Quat::from_rotation_z(0.6).to_array();
    model.rig.nodes = serde_json::from_value(json!([
        {"name": "Lower", "parent": null, "rest": {"translation": [0, 0, 0], "rotation": [0, 0, 0, 1], "scale": [1, 1, 1]}},
        {"name": "Upper", "parent": 0, "rest": {"translation": [0, 1, 0], "rotation": turn, "scale": [1, 1, 1]}}
    ]))
    .unwrap();
    model.rig.skins = vec![Skin { joints: vec![0, 1], inverse: [Vec3::ZERO, Vec3::NEG_Y].map(|v| Mat4::from_translation(v).to_cols_array()).into() }];
    let (page, base) = art::scene::Geometry { visuals: stream, ..Default::default() }.encode(0, "base.bin", 0);
    let mut manifest = art::scene::Manifest { version: 1, ..Default::default() };
    manifest.pages.push(page);
    manifest.visuals.slots.push(0);
    manifest.visuals.models.push(model);
    manifest.labels.insert(2000, "camera".into());
    manifest.labels.insert(2001, "panel".into());
    let mut project = world::fixtures::example();
    project.game.requirements.clear();
    project.kits.clear();
    project.game.terrain = Some(world::Terrain::default());
    project.game.play = Some(world::Play::default());
    project.game.environment = serde_json::from_value(json!({"sun": [0.1, 0.4, 1], "clouds": 0, "fog": 0})).unwrap();
    let asset = json!({"format":"model","digest":"abc","source":"panel.glb","license":"fixture"});
    project.assets.insert("panel".into(), serde_json::from_value(asset).unwrap());
    project.scene = serde_json::from_value(json!({"schema":1,"scene":project.game.scene,"entities":[
        {"id":"camera","name":"Camera","components":{"Transform":{"translation":[2,21.1,4]},"Camera":{"target":[2,21.1,0],"fov":40}}},
        {"id":"panel","name":"Panel","components":{"Transform":{"translation":[2,20,0]},"Driver":{"data":{}},"Visual":{"kind":"model","asset":"panel"}}}
    ]}))
    .unwrap();
    let rules = r##"return {step(f){
        if(f.tick!==1)return {state:{t:f.tick}}
        return {state:{t:1},decals:{spawn:[
            {id:"own",translation:[-0.2,1.6,0],size:[0.3,0.3,0.3],color:"#ff0000",roughness:1,attach:"panel",targetOnly:true,localSpace:true,rotation:[0.7071068,0,0,0.7071068]},
            {id:"bone",translation:[0.25,0.45,0],size:[0.3,0.3,0.3],color:"#0000ff",roughness:1,attach:"panel",bone:"Upper",targetOnly:true,rotation:[0.7071068,0,0,0.7071068]},
            {id:"world",translation:[2.2,20.4,0],size:[0.3,0.3,0.3],color:"#00ff00",roughness:1,rotation:[0.7071068,0,0,0.7071068]}
        ]}}
    }}"##;
    project.scripts.insert(project.game.rules.clone(), rules.into());
    let mut game = Game::new(&serde_json::to_string(&project).unwrap(), &world::cook_rules(rules).unwrap()).unwrap();
    game.advance(1).unwrap();
    let level = Level { base, coarse: None };
    let manifest = serde_json::to_string(&manifest).unwrap();
    let r = Renderer::open_headless(&game, &manifest, false, SIZE[0], SIZE[1], 1., false, None, None, None, level).expect("open_headless");
    (game, r)
}

/// How many pixels each paint covers and the middle of them.
fn spots(rgba: &[u8]) -> [(f32, Vec2); 3] {
    [0, 1, 2].map(|k| {
        let mut sum = Vec2::ZERO;
        let mut count = 0.;
        for (i, p) in rgba.chunks_exact(4).enumerate() {
            let (own, rest) = (f32::from(p[k]), f32::from(p[(k + 1) % 3].max(p[(k + 2) % 3])));
            if own > 40. && own > rest * 2. {
                sum += art::vec2((i % SIZE[0] as usize) as f32, (i / SIZE[0] as usize) as f32);
                count += 1.;
            }
        }
        (count, sum / f32::max(count, 1.))
    })
}

#[test]
fn a_decal_on_a_bent_actor_sits_where_the_real_time_picture_has_it() {
    let (game, mut r) = bent_panel();
    let mut picture = |traced: bool| {
        if traced {
            r.path_arm();
            assert!(r.draw(&game, CAMERA).unwrap());
            let device = r.device.clone();
            let mut report: Value = serde_json::from_str(&wait(Some(&device), r.path_start(&game, r#"{"samples":64,"bounces":2}"#)).unwrap()).unwrap();
            while report["done"].is_null() {
                report = serde_json::from_str(&wait(Some(&device), r.path_step(400.)).unwrap()).unwrap();
            }
            r.path_show().unwrap();
        }
        for _ in 0..if traced { 2 } else { 16 } {
            assert!(r.draw(&game, CAMERA).unwrap());
        }
        r.request_capture();
        assert!(r.draw(&game, CAMERA).unwrap());
        r.path_stop();
        let rgba = r.take_capture().unwrap().unwrap().rgba;
        // Set this to a folder to look at what the test sees.
        if let Ok(dir) = std::env::var("DECAL_PICTURES") {
            let mut out = format!("P6 {} {} 255\n", SIZE[0], SIZE[1]).into_bytes();
            out.extend(rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]));
            std::fs::write(format!("{dir}/decals-{}.ppm", if traced { "traced" } else { "live" }), out).unwrap();
        }
        spots(&rgba)
    };
    let (live, traced) = (picture(false), picture(true));
    println!("live {live:?}\ntraced {traced:?}");
    for (name, (a, b)) in ["in its own space", "in the world", "on a bone"].iter().zip(live.iter().zip(&traced)) {
        assert!(a.0 > 60., "{name}: the real-time picture shows {} pixels", a.0);
        assert!((b.0 / a.0 - 1.).abs() < 0.15 && a.1.distance(b.1) < 1., "{name}: live {a:?}, traced {b:?}");
    }
}
