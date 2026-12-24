//! What the tracer reads of packed vertices and triangles is what went in.
use super::super::*;
use super::{scene::POINT_WORDS, volumes::Volumes};
use crate::{Level, render::native::wait};
use art::{
    Vec2, Vec3,
    refinement::{Group, Node},
    vec3,
    visual::{ModelVertex, Piece, Stream},
};

/// A plate of 40 by 40 fields, no two vertices of them shared, so that it
/// takes 3,200 triangles and 6,400 vertices.
fn plate(at: Vec3) -> Stream {
    let mut stream = Stream::default();
    for i in 0..1600 {
        let first = stream.vertices.len() as u32;
        for (x, y) in [(0, 0), (1, 0), (1, 1), (0, 1)] {
            let (x, y) = ((i % 40 + x) as f32 / 16., (i / 40 + y) as f32 / 16.);
            stream.vertices.push(ModelVertex::new(at + vec3(x, y, (x * y * 4.).floor() / 32.), Vec3::Z, Vec2::new(x, y)));
        }
        stream.indices.extend([0, 1, 2, 2, 3, 0].map(|k| first + k));
    }
    stream
}
fn corners(stream: &Stream, moved: Vec3) -> Vec<Vec3> {
    stream.indices.iter().map(|&i| Vec3::from_array(stream.vertices[i as usize].pos) + moved).collect()
}

/// One plate stands on the page that is always there, the other is drawn as
/// clusters from a page of the hierarchy. Both must reach the tracer corner by
/// corner as they were, though they lie on the card in different forms.
#[test]
fn every_corner_of_a_packed_model_reaches_the_tracer() {
    let mut base = Stream::default();
    let mut models = vec![];
    let mut put = |stream: &Stream| {
        let (first, start) = (base.indices.len(), base.vertices.len() as u32);
        base.vertices.extend(&stream.vertices);
        base.indices.extend(stream.indices.iter().map(|i| i + start));
        let piece = Piece::measure(&base, first).unwrap();
        let range = [piece.first, piece.count];
        models.push(art::visual::Model { source: "plate".into(), pieces: vec![piece], ..Default::default() });
        range
    };
    let fine = plate(Vec3::ZERO);
    put(&fine);
    let mut root = Stream::default();
    root.vertices = [(0., 0.), (2.5, 0.), (2.5, 2.5)].map(|(x, y)| ModelVertex::new(vec3(x, y, 0.), Vec3::Z, Vec2::ZERO)).into();
    root.indices = vec![0, 1, 2];
    let root = put(&root);
    let half = fine.indices.len() as u32 / 2;
    let mut manifest = art::scene::Manifest { version: 1, ..Default::default() };
    let (page, base) = art::scene::Geometry { visuals: base, ..Default::default() }.encode(0, "base.bin", 0);
    manifest.pages.push(page);
    let (page, detail) = art::scene::Geometry { visuals: plate(Vec3::ZERO), ..Default::default() }.encode(32, "fine.bin", 0);
    manifest.pages.push(page);
    let bounds = Piece::measure(&fine, 0).unwrap();
    let node = |error, geometry, children| Node { min: bounds.min, max: bounds.max, error, geometry, children };
    manifest.visuals.hierarchy.push(Group {
        slot: 1,
        piece: 0,
        roots: 1,
        pixels: 1.25,
        nodes: vec![node(0.6, [0, root[0], root[1]], [1, 2]), node(0., [32, 0, half], [0, 0]), node(0., [32, half, half], [0, 0])],
        ..Default::default()
    });
    manifest.visuals.models = models;
    manifest.visuals.slots = vec![0, 1];
    for (i, name) in ["camera", "whole", "clusters"].iter().enumerate() {
        manifest.labels.insert(2000 + i as u32, (*name).into());
    }
    let mut project = world::fixtures::example();
    project.game.requirements.clear();
    project.kits.clear();
    project.game.terrain = serde_json::from_value(json!({"form": "void", "water": "dry"})).unwrap();
    project.game.play = Some(world::Play::default());
    project.assets.insert("plate".into(), serde_json::from_value(json!({"format":"model","digest":"abc","source":"plate.glb","license":"fixture"})).unwrap());
    let model = |name: &str, x: f32| json!({"id":name,"name":name,"components":{"Transform":{"translation":[x,2,0]},"Visual":{"kind":"model","asset":"plate"}}});
    project.scene = serde_json::from_value(json!({"schema":1,"scene":project.game.scene,"entities":[
        {"id":"camera","name":"Camera","components":{"Transform":{"translation":[2,2,8]},"Camera":{"target":[2,2,0],"fov":50}}},
        model("whole", -3.), model("clusters", 1.)
    ]}))
    .unwrap();
    let rules = "return {step(f){return {state:{t:f.tick}}}}";
    project.scripts.insert(project.game.rules.clone(), rules.into());
    let game = Game::new(&serde_json::to_string(&project).unwrap(), &world::cook_rules(rules).unwrap()).unwrap();
    let mut r = Renderer::open_headless(&game, &serde_json::to_string(&manifest).unwrap(), false, 64, 64, 1., false, None, None, None, Level { base, coarse: None }).expect("open_headless");
    let camera = r#"{"eye":[0,2,8],"target":[0,2,0],"fov":50}"#;
    assert!(r.draw(&game, camera).unwrap());
    r.page(32, &detail).unwrap();
    r.path_arm();
    assert!(r.draw(&game, camera).unwrap());

    let device = r.device.clone();
    let volumes = Volumes::gather(&r.native_plugins, &crate::plugin::TraceCtx { device: &r.device, queue: &r.queue }).unwrap();
    let kernels = r.path_kernels(&game.project, &volumes.code).unwrap();
    let scene = wait(Some(&device), r.path_world(&kernels, &volumes, &game.project, true)).unwrap();
    assert_eq!(scene.report["notTraced"], json!([]));
    let visuals = r.steady.world.visuals.as_ref().unwrap();
    let mut found = [false; 2];
    for (i, g) in visuals.gathered().iter().enumerate() {
        let clustered = g.job.is_some();
        let chunks: Vec<_> = scene.models.values().flat_map(|l| &l.chunks).filter(|c| c.placement as usize == i).collect();
        assert!(chunks.iter().all(|c| (c.page > 0) == clustered));
        let read: Vec<Vec3> = chunks
            .iter()
            .flat_map(|c| (c.out..c.out + c.triangles).flat_map(|t| [0, 3, 6].map(|k| t as usize * POINT_WORDS + k)))
            .map(|at| Vec3::from_slice(&scene.corners[at..]))
            .collect();
        let want = corners(&fine, g.matrix.w_axis.truncate());
        assert_eq!(read.len(), want.len(), "clustered {clustered}");
        // A corner that was never read is not a number, and that is nowhere near.
        let astray = read.iter().zip(&want).position(|(a, b)| !(a.distance(*b) < 1e-4));
        assert!(astray.is_none(), "clustered {clustered}: corner {astray:?} lies at {:?} and not at {:?}", read[astray.unwrap()], want[astray.unwrap()]);
        found[usize::from(clustered)] = true;
    }
    assert_eq!(found, [true; 2]);
}
