//! Cloth and hair that the simulation can't take: they stay still, the rest runs, and the
//! report names them.
use super::tests::gpu_within;
use super::*;
use art::visual::{Catalog, Model, ModelVertex, MorphSpan, Piece, Stream};

const MIB: usize = 1 << 20;

fn key(root_index: usize) -> SimPieceKey {
    SimPieceKey { root_index, part_index: 0, piece_index: 0, high_lod: false }
}
/// A hanging panel of `n` by `n` quads at the end of the stream.
pub(super) fn panel(stream: &mut Stream, n: u32) -> Piece {
    let (first, base) = (stream.indices.len(), stream.vertices.len() as u32);
    for y in 0..=n {
        for x in 0..=n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            stream.vertices.push(ModelVertex::new(vec3(u - 0.5, -v, 0.1 * (u * 3.).sin()), Vec3::NEG_Z, vec2(u, 1. - v)));
        }
    }
    for y in 0..n {
        for x in 0..n {
            let a = base + y * (n + 1) + x;
            stream.indices.extend([a, a + n + 1, a + 1, a + 1, a + n + 1, a + n + 2]);
        }
    }
    Piece::measure(stream, first).unwrap()
}
fn asset(settings: Value) -> world::Asset {
    serde_json::from_value(json!({"digest": "test", "format": "glb", "source": "a.glb", "license": "CC0-1.0", "distribute": true, "bytes": 0, "settings": settings})).unwrap()
}
fn stiff(sim: &PresentationSim) -> Vec<String> {
    let report = sim.report();
    let said = report["stiff"].as_array().unwrap().iter();
    said.map(|s| format!("{} {}, {}: {}", s["pieces"], s["model"].as_str().unwrap(), s["what"].as_str().unwrap(), s["why"].as_str().unwrap())).collect()
}

#[test]
fn cloth_without_room_leaves_and_the_rest_keeps_its_place() {
    let mut stream = Stream::default();
    let pieces = [8, 40, 8].map(|n| panel(&mut stream, n));
    let mut sim = PresentationSim::default();
    for (i, piece) in pieces.iter().enumerate() {
        let indices = &stream.indices[piece.first as usize..][..piece.count as usize];
        let ext = build_cloth_from_piece(&stream.vertices, indices, ClothParams::default(), &[], None).unwrap();
        let cloth = sim.push_cloth_entry(["cape", "sail", "flag"][i].into(), key(i), ext, Vec3::ZERO, vec![], None);
        sim.reserved_fine.push(cloth_wrap::Reserved { model: i, piece: 0, cloth, vertices: 10, offset: 0 });
    }
    // Room for the two small ones: 81 vertices of 64 bytes each, and the two rows of each before.
    let mut rows = 6;
    sim.reserve_banks_with_limit(&mut rows, 6 * 16 + 2 * 91 * 64).unwrap();
    assert_eq!(stiff(&sim), ["1 sail, cloth: memory"]);
    assert_eq!(sim.cloth_count(), 2);
    let ends = [0, 1, 2].map(|i| sim.entry_now_bank_range(key(i)));
    assert!(ends[0].is_some() && ends[1].is_none(), "{ends:?}");
    let EntryRef::Cloth(flag) = sim.lookup[&key(2)] else { panic!("the flag has no simulation") };
    assert_eq!((flag, &*sim.cloth[flag].model), (1, "flag"));
    // The fine meshes of those that move still belong to them.
    assert_eq!(sim.reserved_fine.iter().map(|r| (r.model, r.cloth)).collect::<Vec<_>>(), [(0, 0), (2, 1)]);
    assert_eq!(sim.report()["stiffFine"], 0);
    assert!(rows * 16 <= 6 * 16 + 2 * 91 * 64);
}

#[test]
fn one_cloth_too_large_for_everything_does_not_fail() {
    let mut stream = Stream::default();
    panel(&mut stream, 40);
    let mut sim = PresentationSim::default();
    sim.register_cloth(key(0), &stream.vertices, &stream.indices, ClothParams::default(), vec![], None, None).unwrap();
    let mut rows = 2;
    sim.reserve_banks_with_limit(&mut rows, 1024).unwrap();
    assert!(sim.is_empty());
    assert_eq!(rows, 2);
    assert_eq!(stiff(&sim).len(), 1);
}

#[test]
fn settings_that_ask_in_vain_are_reported() {
    let mut stream = Stream::default();
    let mut cloth = || panel(&mut stream, 4);
    let shaped = |piece: Piece| Piece { morph: Some(MorphSpan { vertex: 0, vertices: 25, first: 0, scales: vec![1.], blocks: vec![], ends: vec![] }), ..piece };
    let speck = |piece: Piece| Piece { count: 6, ..piece };
    let model = |name: &str, pieces: Vec<Piece>| Model { source: name.into(), pieces, ..Default::default() };
    let models = vec![
        model("cape", vec![cloth(), shaped(cloth()), speck(cloth())]), // It moves, and its buckles needn't.
        model("sail", vec![shaped(cloth())]),
        model("patch", vec![speck(cloth())]),
        model("tent", vec![cloth()]),
        model("sleeve", vec![cloth()]),
        model("rock", vec![shaped(cloth())]), // Nobody asked.
    ];
    let mut project = world::fixtures::example();
    for name in ["cape", "sail", "patch", "tent", "sleeve"] {
        project.assets.insert(name.into(), asset(json!({"liveCloth": true})));
    }
    let hierarchy = vec![art::refinement::Group { slot: 3, piece: 0, ..Default::default() }];
    let parts: Vec<_> = (0..models.len())
        .map(|slot| PartDiscovery { root_index: slot, part_index: 0, model_slot: slot, viewmodel: slot == 4, part_shading: None })
        .collect();
    let catalog = Catalog { models, hierarchy, ..Default::default() };
    let sim = PresentationSim::discover(&project, &catalog, &[], &parts, &stream);
    assert_eq!(sim.cloth_count(), 1);
    assert_eq!(stiff(&sim), [
        "1 patch, cloth: too few triangles",
        "1 sail, cloth: blend shapes",
        "1 sleeve, cloth: first-person view",
        "1 tent, cloth: clusters",
    ]);
}

#[test]
fn crews_keep_their_buffers_and_workgroups_within_the_card() {
    assert!(crew_sizes(&[], 100, 9).is_empty());
    assert_eq!(crew_sizes(&[[10, 40, 20]; 5], 100, 9), [2, 2, 1]);
    assert_eq!(crew_sizes(&[[1, 1, 1]; 5], 100, 3), [3, 2]);
    // One that is too large by itself goes alone. `reserve_banks` has left those out.
    assert_eq!(crew_sizes(&[[1, 1, 1], [1, 300, 1], [1, 1, 1]], 100, 9), [1, 1, 1]);
}

/// A level of capes that hang at `places`, through the renderer.
struct Level {
    visuals: ::render::visual::Visuals,
    catalog: Catalog,
    state: world::State,
}
impl Level {
    fn new(d: &Device, q: &Queue, quads: u32, settings: Value, places: &[Vec3]) -> Self {
        crate::register_render();
        let mut stream = Stream::default();
        let cape = panel(&mut stream, quads);
        let mut manifest = art::scene::Manifest::default();
        manifest.pages.push(art::scene::Page {
            visual_vertices: stream.vertices.len() as u32,
            visual_indices: stream.indices.len() as u32,
            ..Default::default()
        });
        manifest.visuals.models.push(Model { source: "cape".into(), pieces: vec![cape], ..Default::default() });
        manifest.visuals.slots = vec![0; places.len()];
        let mut project = world::fixtures::example();
        project.game.play = Some(world::Play::default());
        project.kits.clear();
        project.game.requirements.clear();
        project.assets.insert("cape".into(), asset(json!({"liveCloth": settings})));
        let mut entities = vec![json!({"id": "camera", "name": "Camera", "components": {"Transform": {"translation": [0, 0, 6]}, "Camera": {"target": [0, 0, 0], "fov": 60}}})];
        entities.extend(places.iter().enumerate().map(|(i, at)| json!({"id": format!("cape-{i}"), "name": "Cape",
            "components": {"Transform": {"translation": at.to_array()}, "Visual": {"kind": "model", "asset": "cape"}}})));
        project.scene = serde_json::from_value(json!({"schema": 1, "scene": project.game.scene, "entities": entities})).unwrap();
        let tier = ::render::tier::Tier::Standard.resolve(&project, 8192);
        let visuals = ::render::visual::Visuals::new(d, q, &project, &manifest, stream, 0, &tier, None).unwrap().expect("a level with visuals");
        let state = world::State::start(&project, &world::Navigation::cook(&project), 1, 0).unwrap();
        Self { visuals, catalog: manifest.visuals, state }
    }
    fn run(&mut self, d: &Device, q: &Queue, ticks: u32, wind: f32) {
        let view = super::tests::test_sight(Vec3::ZERO);
        let sight = ::render::rig::Sight::new(std::slice::from_ref(&view));
        for tick in 0..ticks {
            self.state.tick = tick;
            self.visuals.set_wind(wind, tick as f32 / 60.);
            self.visuals.set_presentation_sim(if tick == 0 { 0. } else { 1. / 60. }, false, tick == 0);
            self.visuals.update_scene(q, &self.catalog, &self.state, sight, 1., tick == 0, false, 64);
            let mut enc = d.create_command_encoder(&Default::default());
            self.visuals.encode_presentation_sim(&mut enc);
            q.submit([enc.finish()]);
        }
    }
    /// How far a cape has moved from its rest at most.
    fn moved(&self, d: &Device, q: &Queue, cape: usize) -> f32 {
        let (at, bytes) = self.visuals.presentation_sim_bank_range(key(cape)).expect("a cape that moves");
        let all: Vec<f32> = super::tests::read_buf(d, q, &self.visuals.deltas, self.visuals.deltas.size() as usize / 4);
        all[at as usize / 4..][..bytes as usize / 4].chunks_exact(8).map(|v| Vec3::from_slice(v).length()).fold(0., f32::max)
    }
}

/// More capes than the card can hold. The level used to end its setup with an error here.
#[test]
fn a_level_with_too_much_cloth_opens_and_runs() {
    let limit = MIB as u64;
    let limits = w::Limits { max_storage_buffer_binding_size: limit, ..Default::default() };
    let Some((d, q)) = gpu_within(limits) else { return };
    const CAPES: usize = 20;
    let places: Vec<Vec3> = (0..CAPES).map(|i| vec3((i % 5) as f32 * 0.3 - 0.6, 0.5, (i / 5) as f32 * -0.5)).collect();
    let mut level = Level::new(&d, &q, 32, json!({"wind": [0, 0, -6]}), &places);
    assert!(level.visuals.deltas.size() <= limit);
    level.run(&d, &q, 12, 2.);
    let report = level.visuals.presentation_sim_report();
    let still = &report["stiff"][0];
    assert_eq!((&still["model"], &still["what"], &still["why"]), (&json!("cape"), &json!("cloth"), &json!("memory")));
    let (still, moving) = (still["pieces"].as_u64().unwrap(), report["activeCloth"].as_u64().unwrap());
    assert!(still > 0 && moving > 4, "{report}");
    assert_eq!(still + moving, CAPES as u64);
    // The last one that found room hangs in the wind.
    let far = level.moved(&d, &q, moving as usize - 1);
    assert!(far > 0.005 && far < 1., "{far}");
}

/// The same ball in the same place: once it is the body of the cape's own actor.
#[test]
fn a_cape_in_a_level_meets_every_body_but_its_own() {
    let Some((d, q)) = gpu_within(w::Limits::default()) else { return };
    let places = [vec3(-0.8, 0.5, 0.), vec3(0.8, 0.5, 0.)];
    let mut level = Level::new(&d, &q, 12, json!({}), &places);
    let ball = world::Body { kind: world::BodyKind::Kinematic, shape: world::Shape::Sphere { radius: 0.2 }, ..Default::default() };
    for (id, place) in ["cape-0", "ball"].iter().zip(places) {
        let at = place + vec3(0., -0.5, 0.15);
        level.state.play.as_mut().unwrap().physics.insert(id, &ball, at.to_array(), [0., 0., 0., 1.]).unwrap();
    }
    level.run(&d, &q, 30, 0.);
    let [own, other] = [0, 1].map(|i| level.moved(&d, &q, i));
    assert!(own < 0.03 && other > 0.05, "{own} {other}");
}
