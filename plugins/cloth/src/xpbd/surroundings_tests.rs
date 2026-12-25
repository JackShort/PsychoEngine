//! Cloth that meets bodies and the ground.
use super::limits_tests::panel;
use super::surroundings::{Around, Gather, MAX_SOLIDS, Reach};
use super::tests::{gpu, read_buf};
use super::*;
use art::visual::Stream;
use world::physics::{Body, BodyAction, BodyKind, Shape};
use world::{State, Terrain};

const FRAME: f32 = 1. / 60.;
/// The top edge of a cloth of 1 m by 1 m that hangs from it.
fn rod(y: f32) -> Mat4 {
    Mat4::from_translation(vec3(0., y, 0.))
}
fn state() -> State {
    let mut project = world::fixtures::example();
    project.game.play = Some(world::Play::default());
    project.kits.clear();
    project.game.requirements.clear();
    let entities = json!([{"id": "camera", "name": "Camera", "components": {"Transform": {"translation": [0, 0, 6]}, "Camera": {"target": [0, 0, 0], "fov": 60}}}]);
    project.scene = serde_json::from_value(json!({"schema": 1, "scene": project.game.scene, "entities": entities})).unwrap();
    let state = State::start(&project, &world::Navigation::cook(&project), 1, 0).unwrap();
    assert!(state.play.as_ref().unwrap().physics.is_empty());
    state
}
fn body(shape: Shape) -> Body {
    Body { kind: BodyKind::Kinematic, shape, ..Default::default() }
}
fn put(state: &mut State, id: &str, body: &Body, at: Vec3, turn: Quat) {
    state.play.as_mut().unwrap().physics.insert(id, body, at.to_array(), turn.to_array()).unwrap();
}
fn block(x: f32, y: f32, z: f32) -> Shape {
    Shape::Box { half_extents: [x, y, z] }
}
/// The corners and outward faces of a box, by hand.
fn box_mesh(h: Vec3) -> (Vec<[f32; 3]>, Vec<[u16; 3]>) {
    let corners = (0..8).map(|k| (h * vec3([-1., 1.][k & 1], [-1., 1.][k >> 1 & 1], [-1., 1.][k >> 2])).to_array()).collect();
    let quads = [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
    (corners, quads.iter().flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]]).collect())
}

fn around<'a>(state: &'a State, terrain: Option<&'a Terrain>) -> Surroundings<'a> {
    Surroundings { state, alpha: 1., terrain, owners: &|_| [Some("cape"), Some("hero")], bones: &|_, _, _, _| None }
}

/// A cloth on the processor alone.
struct Hanging {
    sim: XpbdClothSim,
    reach: Reach,
}
impl Hanging {
    fn new(n: u32, params: ClothParams) -> Self {
        let mut stream = Stream::default();
        panel(&mut stream, n);
        let sim = build_cloth_from_piece(&stream.vertices, &stream.indices, params, &[], None).unwrap().sim;
        let reach = Reach::new(&sim.rest_positions, &sim.inv_masses);
        Self { sim, reach }
    }
    fn near(&self, world: &Surroundings, root: Mat4) -> Around {
        Gather::new(world).around(0, root, self.reach, &self.sim.around)
    }
    fn frame(&mut self, world: &Surroundings, root: Mat4, first: bool) {
        let near = self.near(world, root);
        self.sim.around.follow(near, first);
        if first {
            self.sim.reset(root);
        } else {
            self.sim.set_root_transform(root);
            self.sim.step(FRAME);
        }
    }
    fn free(&self) -> impl Iterator<Item = Vec3> {
        (0..self.sim.positions.len()).filter(|&i| self.sim.inv_masses[i] > 0.).map(|i| self.sim.positions[i])
    }
}

#[test]
fn cloth_rests_against_every_shape_of_body() {
    let (vertices, triangles) = box_mesh(vec3(0.3, 0.2, 0.2));
    let upright = |radius, half_height| Shape::Cylinder { radius, half_height, center: [0.; 3], axis: [0., 1., 0.] };
    let shapes = [
        ("box", block(0.3, 0.2, 0.2)),
        ("ball", Shape::Sphere { radius: 0.25 }),
        ("capsule", Shape::Capsule { radius: 0.2, half_height: 0.15 }),
        ("cylinder", upright(0.2, 0.25)),
        ("cone", Shape::Cone { radius: 0.3, half_height: 0.25, center: [0.; 3], axis: [0., 1., 0.] }),
        ("convex", Shape::Convex { vertices, triangles }),
        ("chair", Shape::Compound { parts: vec![upright(0.2, 0.1), Shape::Cylinder { radius: 0.15, half_height: 0.1, center: [0., 0.3, 0.], axis: [0., 1., 0.] }] }),
    ];
    for (name, shape) in shapes {
        let mut state = state();
        let at = vec3(0.05, 0.4, -0.45);
        put(&mut state, name, &body(shape.clone()), at, Quat::from_rotation_y(0.3));
        // The wind blows it against the body.
        let params = ClothParams { wind: vec3(0., 0., -5.), ..Default::default() };
        let mut cloth = Hanging::new(16, params);
        let world = around(&state, None);
        for i in 0..90 {
            cloth.frame(&world, rod(1.), i == 0);
        }
        let physics = &state.play.as_ref().unwrap().physics;
        let hits = |cloth: &Hanging, radius: f32| {
            let touches = |p: &Vec3| {
                let ball = world::physics::PhysicsQuery::Overlap { shape: Shape::Sphere { radius }, translation: p.to_array(), rotation: [0., 0., 0., 1.], filter: Default::default() };
                !physics.query(&Terrain { form: world::terrain::Landform::Void, ..Default::default() }, &ball).unwrap().is_empty()
            };
            cloth.free().filter(touches).count()
        };
        // A round one has flat sides here, which lie up to a hundredth of its radius inside it.
        assert_eq!(hits(&cloth, 0.001), 0, "{name}: points inside");
        assert!(hits(&cloth, 0.02) >= 4, "{name}: only {} points touch", hits(&cloth, 0.02));
        let mut alone = Hanging::new(16, params);
        let mut passed = 0;
        for i in 0..90 {
            alone.frame(&surroundings::nothing(), rod(1.), i == 0);
            passed = passed.max(hits(&alone, 0.001));
        }
        assert!(passed > 0, "{name}: the cloth would not have met it anyway");
        // The most at a sharp edge, which runs between the points.
        assert!(cloth.sim.max_edge_strain() < 0.4, "{name}: stretched by {}", cloth.sim.max_edge_strain());
    }
}

#[test]
fn cloth_lies_on_flat_and_sloping_ground_and_on_a_floor_of_triangles() {
    let state = state();
    let flat = Terrain { elevation: 0.4, ..Default::default() };
    let hills = Terrain { form: world::terrain::Landform::Hills, elevation: 0.3, relief: 2., wavelength: 5., ..Default::default() };
    for (name, terrain) in [("flat", &flat), ("hills", &hills)] {
        let world = around(&state, Some(terrain));
        let mut cloth = Hanging::new(16, ClothParams::default());
        for i in 0..150 {
            // The wearer walks on.
            let x = i as f32 * 0.01;
            cloth.frame(&world, rod(terrain.height(x, 0.) + 0.6) * Mat4::from_translation(vec3(x, 0., 0.)), i == 0);
        }
        let over = |p: Vec3| p.y - terrain.height(p.x, p.z);
        let (low, near) = (cloth.free().map(over).fold(f32::MAX, f32::min), cloth.free().filter(|p| over(*p) < 0.03).count());
        assert!(low > -0.02 && near > 20, "{name}: lowest {low}, {near} points on it");
    }

    // A table top 0.4 m up beside a wall that rises above the cloth, over ground at 0.
    let mut state = self::state();
    let (vertices, triangles) = box_mesh(vec3(3., 0.4, 3.));
    put(&mut state, "floor", &Body { kind: BodyKind::Static, shape: Shape::Mesh { vertices, triangles }, ..Default::default() }, Vec3::ZERO, Quat::IDENTITY);
    let (vertices, triangles) = box_mesh(vec3(3., 0.1, 3.));
    put(&mut state, "ceiling", &Body { kind: BodyKind::Static, shape: Shape::Mesh { vertices, triangles }, ..Default::default() }, vec3(0., 2.4, 0.), Quat::IDENTITY);
    let ground = Terrain::default();
    for terrain in [None, Some(&ground)] {
        let world = around(&state, terrain);
        let mut cloth = Hanging::new(16, ClothParams::default());
        for i in 0..90 {
            cloth.frame(&world, rod(1.), i == 0);
        }
        let low = cloth.free().map(|p| p.y).fold(f32::MAX, f32::min);
        assert!(low > 0.399 && low < 0.42, "{low}");
        assert!(cloth.free().all(|p| p.y < 1.05), "the ceiling is no floor");
    }
}

#[test]
fn a_thin_board_carries_the_cloth_along_and_none_slips_through() {
    let mut state = state();
    let board = body(block(0.6, 0.3, 0.01));
    let place = |i: usize| vec3(0., 0.4, 0.3 - i as f32 * 6. * FRAME);
    let mut cloth = Hanging::new(16, ClothParams::default());
    for i in 0..12 {
        let play = state.play.as_mut().unwrap();
        play.physics = world::Physics::new(Default::default()).unwrap();
        put(&mut state, "board", &board, place(i), Quat::IDENTITY);
        cloth.frame(&around(&state, None), rod(1.), i == 0);
    }
    // At 6 m/s it is 0.8 m behind the rod. What it has caught lies in front of it.
    let behind = |p: &Vec3| p.z > place(11).z && p.y < 0.65 && p.y > 0.1;
    assert_eq!(cloth.free().filter(behind).count(), 0);
}

#[test]
fn the_list_is_nearest_first_in_a_fixed_order_and_leaves_out_the_wearer() {
    let ball = body(Shape::Sphere { radius: 0.1 });
    let mut places: Vec<(String, Vec3)> = (0..30).map(|i| (format!("ball-{i:02}"), vec3((i / 2) as f32 * 0.08, 1., 0.3))).collect();
    places.push(("hero".into(), vec3(0., 0.9, 0.1)));
    let cloth = Hanging::new(8, ClothParams::default());
    let listed = |places: &[(String, Vec3)]| {
        let mut state = state();
        for (id, at) in places {
            put(&mut state, id, &ball, *at, Quat::IDENTITY);
        }
        put(&mut state, "hall", &body(block(5., 5., 5.)), Vec3::ZERO, Quat::IDENTITY);
        let sensor = Body { sensor: true, ..ball.clone() };
        put(&mut state, "zone", &sensor, vec3(0., 0.8, 0.), Quat::IDENTITY);
        cloth.near(&around(&state, None), rod(1.)).ids()
    };
    let ids = listed(&places);
    // Two at each distance: by ID. The wearer, a zone and the hall that they are in are not among them.
    let expected: Vec<String> = (0..MAX_SOLIDS).map(|i| format!("ball-{i:02}")).collect();
    assert_eq!(ids, expected);
    places.reverse();
    assert_eq!(listed(&places), ids);
}

#[test]
fn nothing_is_looked_up_in_a_flat_game_or_an_empty_one() {
    let cloth = Hanging::new(8, ClothParams::default());
    assert!(cloth.near(&surroundings::nothing(), rod(1.)).is_empty());
    let mut state = state();
    assert!(cloth.near(&around(&state, None), rod(1.)).is_empty());
    let void = Terrain { form: world::terrain::Landform::Void, ..Default::default() };
    assert!(cloth.near(&around(&state, Some(&void)), rod(1.)).is_empty());
    put(&mut state, "far", &body(block(1., 1., 1.)), vec3(0., 0., 8.), Quat::IDENTITY);
    assert!(cloth.near(&around(&state, None), rod(1.)).is_empty());
}

/// The same frames in play and in a still: on the card and on the processor.
#[test]
fn the_card_and_the_processor_meet_the_same_world() {
    let Some((d, q)) = gpu() else { return };
    let ground = Terrain { form: world::terrain::Landform::Hills, elevation: 0.25, relief: 0.6, wavelength: 4., ..Default::default() };
    // One that shares a dispatch and one with its own passes, and once the origin of a streamed
    // world moves on the way.
    for (n, jump) in [(16u32, Vec3::ZERO), (44, Vec3::ZERO), (16, vec3(-64., 0., 32.))] {
        assert_eq!(2 * n * n > SMALL_CLOTH_TRIANGLES as u32, n == 44);
        let mut stream = Stream::default();
        panel(&mut stream, n);
        let params = ClothParams { wind: vec3(0., 0., -5.), ..Default::default() };
        let key = SimPieceKey { root_index: 0, part_index: 0, piece_index: 0, high_lod: false };
        let make = || {
            let mut sim = PresentationSim::default();
            sim.register_cloth(key, &stream.vertices, &stream.indices, params, vec![], None, None).unwrap();
            let mut rows = 4;
            sim.reserve_banks(&mut rows).unwrap();
            let deltas = gpu::empty(&d, "deltas", Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC, rows * 16);
            sim.attach_gpu(&d, &deltas);
            (sim, deltas)
        };
        let (mut card, mut still) = (make(), make());
        assert_eq!(card.0.cloth[0].gpu.as_ref().unwrap().seat.is_some(), n == 16);
        let mut touched = 0;
        for i in 0..40 {
            let mut state = state();
            let by = if i < 20 { Vec3::ZERO } else { jump };
            let turn = Quat::from_rotation_y(i as f32 * 0.02);
            put(&mut state, "crate", &body(block(0.25, 0.2, 0.2)), by + vec3(-0.25, 0.5, -0.6 + i as f32 * 0.006), turn);
            put(&mut state, "ball", &body(Shape::Sphere { radius: 0.2 }), by + vec3(0.3, 0.5, -0.4), Quat::IDENTITY);
            let world = Surroundings { state: &state, alpha: 1., terrain: (jump == Vec3::ZERO).then_some(&ground), owners: &|_| [None; 2], bones: &|_, _, _, _| None };
            for ((sim, deltas), offline) in [(&mut card, false), (&mut still, true)] {
                sim.begin_frame();
                sim.set_origin(by);
                sim.submit_piece(key, Mat4::from_translation(by) * rod(1.), i == 0, false, true).unwrap();
                sim.prepare_and_upload(&q, deltas, 0., FRAME, offline, &world);
                let mut enc = d.create_command_encoder(&Default::default());
                sim.encode(&mut enc);
                q.submit([enc.finish()]);
            }
            let sim = &still.0.cloth[0].sim;
            touched = sim.positions.iter().filter(|p| p.distance(by + vec3(0.3, 0.5, -0.4)) < 0.22).count();
        }
        let cloth = &card.0.cloth[0];
        assert_eq!(cloth.sim.around.ids(), ["crate", "ball"]);
        let nodes: Vec<SimNodeGpu> = read_buf(&d, &q, &cloth.gpu.as_ref().unwrap().bufs.nodes, cloth.sim.positions.len());
        let gaps = nodes.iter().zip(&still.0.cloth[0].sim.positions).map(|(n, p)| Vec3::from_slice(&n.pos_inv_mass[..3]).distance(*p));
        let worst = gaps.fold(0., f32::max);
        assert!(touched > 5, "{n} {jump}: only {touched} points on the ball");
        assert!(worst < 2e-3, "{n} {jump}: {worst} m apart");
    }
}

/// Prints what full lists cost 30 capes in ms a frame, on the card and on the processor.
#[test]
#[ignore = "a measurement"]
fn what_the_world_costs() {
    const CAPES: usize = 30;
    const TIMES: u32 = 200;
    let Some((d, q)) = gpu() else { return };
    let mut stream = Stream::default();
    panel(&mut stream, 16);
    let key = |root_index| SimPieceKey { root_index, part_index: 0, piece_index: 0, high_lod: false };
    let ground = Terrain { form: world::terrain::Landform::Hills, ..Default::default() };
    let mut state = state();
    for i in 0..CAPES * 8 {
        put(&mut state, &format!("crate-{i:03}"), &body(block(0.15, 0.15, 0.15)), vec3((i / 8) as f32 * 2. - 0.3 + (i % 4) as f32 * 0.2, (i % 8 / 4) as f32 * 0.4 + 0.2, -0.3), Quat::IDENTITY);
    }
    let make = || {
        let mut sim = PresentationSim::default();
        for i in 0..CAPES {
            sim.register_cloth(key(i), &stream.vertices, &stream.indices, ClothParams::default(), vec![], None, None).unwrap();
        }
        let mut rows = 4;
        sim.reserve_banks(&mut rows).unwrap();
        let deltas = gpu::empty(&d, "deltas", Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC, rows * 16);
        sim.attach_gpu(&d, &deltas);
        (sim, deltas)
    };
    let mut variants = [make(), make()];
    let mut cost = [[f64::MAX; 2]; 2];
    for round in 0..12 {
        for (v, (sim, deltas)) in variants.iter_mut().enumerate() {
            let world = Surroundings { state: &state, alpha: 1., terrain: Some(&ground), owners: &|_| [None; 2], bones: &|_, _, _, _| None };
            let world = if v == 0 { surroundings::nothing() } else { world };
            sim.begin_frame();
            for i in 0..CAPES {
                // They walk, so the ground is looked up anew.
                let at = vec3(i as f32 * 2. + round as f32 * 0.05, 1., 0.);
                sim.submit_piece(key(i), Mat4::from_translation(at), round == 0, false, true).unwrap();
            }
            let begin = std::time::Instant::now();
            sim.prepare_and_upload(&q, deltas, 0., FRAME, false, &world);
            let prepared = begin.elapsed().as_secs_f64() * 1e3;
            let mut enc = d.create_command_encoder(&Default::default());
            (0..TIMES).for_each(|_| sim.encode(&mut enc));
            let commands = enc.finish();
            q.submit([]);
            d.poll(w::PollType::wait_indefinitely()).unwrap();
            let begin = std::time::Instant::now();
            q.submit([commands]);
            d.poll(w::PollType::wait_indefinitely()).unwrap();
            let ran = begin.elapsed().as_secs_f64() * 1e3 / f64::from(TIMES);
            if round > 1 {
                cost[v] = [cost[v][0].min(prepared), cost[v][1].min(ran)];
            }
        }
    }
    let lists: usize = variants[1].0.cloth.iter().map(|c| c.sim.around.ids().len()).sum();
    println!("{CAPES} capes, {lists} solids in their lists: alone {:.3} ms processor, {:.3} ms card; with the world {:.3} and {:.3}", cost[0][0], cost[0][1], cost[1][0], cost[1][1]);
}

/// Prints what one cape's look at its surroundings costs in ms a frame, by the bodies in the level.
#[test]
#[ignore = "a measurement"]
fn what_a_large_level_costs() {
    let reach = Hanging::new(8, ClothParams::default()).reach;
    let flat = Terrain::default();
    for n in [1_000usize, 10_000] {
        for (name, moving, ticks) in [("not one tick yet", 1, 0), ("scenery", 0, 90), ("one in ten can move, all rest", 10, 90), ("all can move, all rest", 1, 90), ("all fall", 1, 3)] {
            let mut state = state();
            let physics = &mut state.play.as_mut().unwrap().physics;
            for i in 0..n {
                let mut crate_ = body(block(0.4, 0.4, 0.4));
                crate_.kind = if moving > 0 && i % moving == 0 { BodyKind::Dynamic } else { BodyKind::Static };
                let at = [(i % 100) as f32 * 2., 0.4 + if name == "all fall" { 5. } else { 0. }, (i / 100) as f32 * 2.];
                physics.insert(&format!("crate-{i:05}"), &crate_, at, [0., 0., 0., 1.]).unwrap();
            }
            let begin = std::time::Instant::now();
            (0..ticks).for_each(|_| physics.step(&flat, -100.).unwrap());
            let tick = begin.elapsed().as_secs_f64() * 1e3 / f64::from(ticks.max(1));
            let y = physics.pose("crate-00010").unwrap().translation[1] + 1.1;
            let world = Surroundings { state: &state, alpha: 1., terrain: None, owners: &|_| [None; 2], bones: &|_, _, _, _| None };
            for capes in [1, 30] {
                let mut times: Vec<f64> = (0..60)
                    .map(|_| {
                        let begin = std::time::Instant::now();
                        let gather = Gather::new(&world);
                        for _ in 0..capes {
                            let around = gather.around(0, Mat4::from_translation(vec3(20., y, 0.)), reach, &Default::default());
                            assert!(!around.ids().is_empty(), "{name}");
                        }
                        drop(gather);
                        begin.elapsed().as_secs_f64() * 1e3
                    })
                    .collect();
                times.sort_by(f64::total_cmp);
                println!("{n} bodies, {name}, capes {capes}: {:.3} ms, best {:.3} (a tick took {tick:.2} on average)", times[30], times[0]);
            }
        }
    }
}

/// A wall in front of a cape breaks at tick 10 into 160 pieces that fall on it, and they are gone
/// a second later. Calls `each` with the state before every step of the cloth.
fn wall_falls(mut each: impl FnMut(u32, &State)) {
    let floor = Terrain::default();
    let mut state = state();
    put(&mut state, "wall", &Body { kind: BodyKind::Static, ..body(block(0.8, 0.5, 0.1)) }, vec3(0., 2., -0.35), Quat::IDENTITY);
    let piece = |i: usize| {
        let (corners, triangles) = box_mesh(vec3(0.045, 0.045, 0.1));
        let lean = 0.1 * (i % 5) as f32;
        let vertices = corners.iter().map(|c| [c[0] + lean * c[1], c[1], c[2]]).collect();
        Body { kind: BodyKind::Dynamic, shape: Shape::Convex { vertices, triangles }, ..Default::default() }
    };
    let ids: Vec<String> = (0..160).map(|i| format!("wall-{i:03}")).collect();
    for tick in 0..90 {
        let physics = &mut state.play.as_mut().unwrap().physics;
        if tick == 10 {
            physics.apply("wall", BodyAction::Enabled(false)).unwrap();
            for (i, id) in ids.iter().enumerate() {
                let at = [(i % 16) as f32 * 0.1 - 0.75, (i / 16) as f32 * 0.1 + 1.55, -0.35];
                physics.insert(id, &piece(i), at, [0., 0., 0., 1.]).unwrap();
                physics.apply(id, BodyAction::Velocity([0., 0., 1.5])).unwrap();
            }
        }
        if tick == 70 {
            ids.iter().for_each(|id| physics.apply(id, BodyAction::Enabled(false)).unwrap());
        }
        physics.step(&floor, -100.).unwrap();
        state.tick = tick + 1;
        each(tick, &state);
    }
}

#[test]
fn a_wall_that_breaks_falls_on_a_cape() {
    let [mut cape, mut alone] = [0; 2].map(|_| Hanging::new(16, ClothParams::default()));
    let root = rod(2.);
    let (mut most, mut pushed) = (0, 0f32);
    let mut near: Vec<String> = vec![];
    wall_falls(|tick, state| {
        cape.frame(&around(state, None), root, tick == 0);
        near = cape.sim.around.ids().iter().map(|id| id.to_string()).collect();
        most = most.max(near.len());
        alone.frame(&surroundings::nothing(), root, tick == 0);
        pushed = cape.sim.positions.iter().zip(&alone.sim.positions).map(|(p, q)| p.distance(*q)).fold(pushed, f32::max);
        assert!(cape.sim.positions.iter().all(|p| p.is_finite() && p.distance(vec3(0., 2., 0.)) < 1.6), "tick {tick}");
    });
    assert_eq!(most, MAX_SOLIDS);
    assert!(near.is_empty(), "{near:?}");
    assert!(pushed > 0.1, "{pushed}");
}

/// Prints the time for the look around one cape while a wall falls on it, frame by frame.
#[test]
#[ignore = "a measurement"]
fn what_a_falling_wall_costs() {
    let reach = Hanging::new(16, ClothParams::default()).reach;
    let mut best = [f64::MAX; 90];
    for _ in 0..8 {
        let mut last = Around::default();
        wall_falls(|tick, state| {
            let world = around(state, None);
            let begin = std::time::Instant::now();
            last = Gather::new(&world).around(0, rod(2.), reach, &last);
            best[tick as usize] = best[tick as usize].min(begin.elapsed().as_secs_f64() * 1e3);
        });
    }
    let most = |r: std::ops::Range<usize>| best[r].iter().copied().fold(0., f64::max);
    println!("whole wall {:.4} ms, it breaks {:.4}, falls {:.4} at most, gone {:.4}", most(1..10), best[10], most(11..70), most(71..90));
}

/// A cape of `n` by `n` quads that hangs from `top` at `z`.
fn cape([width, length]: [f32; 2], top: f32, z: f32, n: u32, params: ClothParams) -> XpbdClothSim {
    let at = |x: u32, y: u32| vec3((x as f32 / n as f32 - 0.5) * width, top - length * y as f32 / n as f32, z);
    let positions: Vec<Vec3> = (0..=n).flat_map(|y| (0..=n).map(move |x| at(x, y))).collect();
    let quads = (0..n).flat_map(|y| (0..n).map(move |x| y * (n + 1) + x));
    let triangles = quads.flat_map(|a| [[a, a + n + 1, a + 1], [a + 1, a + n + 1, a + n + 2]]).collect();
    let pinned: Vec<bool> = (0..positions.len()).map(|i| i <= n as usize).collect();
    XpbdClothSim::new(art::cloth::ClothTopology::from_mesh(positions, triangles, &pinned, &params), params)
}

/// The torso and the legs of a walker whose hips are at 0.9 m, a second per two steps.
fn stride(seconds: f32) -> Vec<ClothCollider> {
    let turn = 0.65 * (seconds * std::f32::consts::TAU).sin();
    let leg = |x: f32, turn: f32| {
        let down = Quat::from_rotation_x(turn) * Vec3::NEG_Y;
        let hip = vec3(x, 0.9, 0.);
        ClothCollider::Capsule { a: hip + down * 0.074, b: hip + down * 0.776, radius: 0.074 }
    };
    vec![ClothCollider::Capsule { a: vec3(0., 0.98, 0.), b: vec3(0., 1.42, 0.), radius: 0.13 }, leg(-0.11, turn), leg(0.11, -turn)]
}

/// How deep a cloth lies in a capsule at most, between its points as well. A leg that is through
/// has the cloth at its middle.
fn sunk(sim: &XpbdClothSim, c: &ClothCollider) -> f32 {
    const STEPS: usize = 5;
    let deep = |t: &[u32; 3]| {
        let [p, q, r] = t.map(|i| sim.positions[i as usize]);
        let at = (0..=STEPS).flat_map(|i| (0..=STEPS - i).map(move |j| [i, j].map(|k| k as f32 / STEPS as f32)));
        let depth = |at: Vec3| {
            let (middle, radius) = c.closest_spine_point(at);
            radius - middle.distance(at)
        };
        at.map(|[u, v]| depth(p + (q - p) * u + (r - p) * v)).fold(0., f32::max)
    };
    sim.triangles.iter().map(deep).fold(0., f32::max)
}

#[test]
fn legs_do_not_walk_through_a_cape() {
    // The second wind blows the cape against the legs and to the side.
    for wind in [Vec3::ZERO, vec3(3.7, 0., 1.4)] {
        let mut sim = cape([0.6, 1.25], 1.45, -0.19, 22, ClothParams { wind, ..Default::default() });
        let mut back = 0f32;
        for tick in 0..=120 {
            sim.set_colliders(stride(tick as f32 / 60.), tick == 0);
            if tick > 0 {
                sim.step(FRAME);
            }
            let deep = sim.colliders.iter().map(|c| sunk(&sim, c)).fold(0., f32::max);
            assert!(deep < 0.005, "wind {wind}, tick {tick}: {deep}");
            back = sim.positions.iter().map(|p| p.z).fold(back, f32::min);
        }
        assert!(back < -0.5, "wind {wind}: the legs pushed the cape no further than {back}");
    }
}
