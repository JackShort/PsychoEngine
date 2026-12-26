use super::super::tests::gpu;
use super::super::{HairSimParams, PendingDetailGroom, PresentationSim, SimPieceKey, STREAM_VERTEX_BYTES};
use super::*;
use art::visual::groom::{Spec, grow};
use wgpu::BufferUsages as Usage;

fn random() -> impl FnMut() -> f32 {
    let mut seed = 7u32;
    move || {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (seed >> 8) as f32 / (1 << 24) as f32
    }
}

/// The ties of a vertex by trying every piece of every guide.
fn plain(guides: &[Vec<Vec3>], p: Vec3) -> HairRenderBinding {
    let mut best: Vec<(f32, u32, f32)> = vec![];
    for (guide, points) in guides.iter().enumerate() {
        let (mut least, mut t) = (f32::MAX, 0.);
        for (piece, ends) in points.windows(2).enumerate() {
            let (a, way) = (ends[0], ends[1] - ends[0]);
            let length2 = way.length_squared();
            let along = if length2 > 1e-12 { ((p - a).dot(way) / length2).clamp(0., 1.) } else { 0. };
            let d2 = p.distance_squared(a + way * along);
            if d2 < least {
                (least, t) = (d2, (piece as f32 + along) / (points.len() - 1) as f32);
            }
        }
        best.push((least, guide as u32, t));
    }
    best.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut tie = HairRenderBinding { rest_local_offset: p, ..Default::default() };
    let mut sum = 0.;
    for (slot, &(d2, guide, t)) in best.iter().take(GUIDES).enumerate() {
        (tie.guides[slot], tie.t[slot], tie.weights[slot]) = (guide, t, 1. / (d2.sqrt() + 1e-3));
        sum += tie.weights[slot];
    }
    tie.weights.iter_mut().for_each(|w| *w /= sum);
    tie
}
fn found(guides: &[Vec<Vec3>], vertices: &[Vec3]) -> Vec<HairRenderBinding> {
    let mut out = vec![];
    Search::new(guides.iter().map(|g| &g[..])).bind(vertices, &mut out);
    out
}
fn compare(guides: &[Vec<Vec3>], vertices: &[Vec3], every: usize, what: &str) {
    let found = found(guides, vertices);
    assert_eq!(found.len(), vertices.len());
    for i in (0..vertices.len()).step_by(every) {
        assert_eq!(found[i], plain(guides, vertices[i]), "{what}, vertex {i}");
    }
}

#[test]
fn vertices_find_the_same_guides_as_a_search_of_them_all() {
    let mut random = random();
    // The last one is as many as a head can have.
    for (count, at, every) in [(1, Vec3::ZERO, 1), (3, Vec3::ZERO, 1), (4, Vec3::ZERO, 1), (64, Vec3::ZERO, 1), (64, vec3(40., -7., 900.), 1), (MAX_LIVE_GUIDES, Vec3::ZERO, 29)] {
        let mut guides: Vec<Vec<Vec3>> = (0..count)
            .map(|i| {
                let root = at + vec3(random() - 0.5, random() * 0.2, random() - 0.5) * 0.3;
                let lean = vec3(random() - 0.5, -1.5, random() - 0.5) * 0.05;
                // From one piece to 64, and mostly few.
                let pieces = if i % 7 == 0 { 1 + i / 7 % 64 } else { 6 + i % 5 };
                (0..=pieces).map(|k| root + lean * k as f32 + vec3(0., 0., random() * 0.004)).collect()
            })
            .collect();
        if count > 9 {
            // Two guides in one place are equally near, and a guide may stop on the way.
            guides[9] = guides[4].clone();
            let end = guides[5][2];
            guides[5].insert(2, end);
        }
        let vertices: Vec<Vec3> = (0..9000)
            .map(|v| {
                let guide = &guides[(v / 14 * 5) % count];
                let beside = vec3(random(), random(), random()) * if v % 97 == 0 { 2. } else { 0.02 };
                guide[v / 2 % guide.len()] + if v % 11 == 0 { Vec3::ZERO } else { beside }
            })
            .collect();
        compare(&guides, &vertices, every, &format!("{count} guides at {at}"));
    }
}

#[test]
fn of_guides_at_the_same_distance_the_first_ones_win() {
    // Guides on the corners of a grid, numbered across it, and vertices in the
    // middle between four, eight or more of them. These numbers have no rounding.
    let side = 24;
    let place = |i: usize| (i * 7) % (side * side);
    let guides: Vec<Vec<Vec3>> = (0..side * side)
        .map(|i| {
            let root = vec3((place(i) % side) as f32, 0., (place(i) / side) as f32) * 0.25;
            (0..=2 + i % 3).map(|k| root - Vec3::Y * (k as f32 * 0.5)).collect()
        })
        .collect();
    let vertices: Vec<Vec3> = (0..2000).map(|i| vec3((i % 41) as f32, -((i % 9) as f32), (i / 41) as f32) * 0.125).collect();
    compare(&guides, &vertices, 1, "a grid");
    // All guides are the same one, more than a node or a leaf holds.
    let same = vec![vec![Vec3::ZERO, -Vec3::Y, -Vec3::Y * 2.]; 700];
    let ties = found(&same, &vertices);
    assert!(ties.iter().all(|t| t.guides == [0, 1, 2, 3]));
    compare(&same, &vertices, 13, "one place");
}

/// A cap of cards, grown to strands.
fn head(strands: u32) -> (Vec<ModelVertex>, Vec<u32>) {
    let (mut cards, mut faces) = (vec![], vec![]);
    for card in 0..24 {
        for j in 0..=8u32 {
            let along = j as f32 / 8.;
            for u in 0..2u32 {
                let around = (card as f32 + 1.3 * u as f32) * std::f32::consts::TAU / 24.;
                let down = (along * 2.4).min(1.5);
                let out = vec3(down.sin() * around.cos(), down.cos(), down.sin() * around.sin());
                let fall = (along * 2.4 - down) * 0.1;
                cards.push(ModelVertex::new(out * 0.1 - Vec3::Y * fall, out, vec2(u as f32, along)));
                if u == 0 && j < 8 {
                    let a = cards.len() as u32 - 1;
                    faces.extend([a, a + 2, a + 1, a + 1, a + 2, a + 3]);
                }
            }
        }
    }
    let grown = grow(&cards, &faces, &Spec { strands, ..Default::default() }, None);
    assert_eq!(grown.strands, strands as usize);
    (grown.vertices, grown.indices)
}

#[test]
fn hair_is_tied_the_same_at_once_and_in_parts() {
    // More strands than guides, and other vertices before those of the hair.
    let (hair, mut faces) = head(5000);
    let mut vertices = vec![ModelVertex::new(Vec3::ONE * 9., Vec3::Y, Vec2::ZERO); 5];
    vertices.extend(&hair);
    for (k, v) in vertices.iter_mut().enumerate() {
        (v.joints, v.weights) = ([3, 8, 0, 0], if k % 3 == 0 { [255, 0, 0, 0] } else { [55, 200, 0, 0] });
    }
    faces.iter_mut().for_each(|i| *i += 5);
    let vertices = Arc::new(vertices);
    let at_once = Tying::new(vertices.clone(), faces.clone(), None).unwrap().finish().unwrap();
    assert_eq!((at_once.guides.len(), at_once.base_vertex, at_once.bone), (MAX_LIVE_GUIDES, 5, Some(8)));
    assert_eq!((at_once.slots.len(), at_once.bindings.len(), at_once.vertex_span as usize), (hair.len(), hair.len(), hair.len()));
    let guides: Vec<_> = at_once.guides.iter().map(|g| g.rest_local_points.clone()).collect();
    for i in (0..hair.len()).step_by(401) {
        assert_eq!(at_once.bindings[i], plain(&guides, Vec3::from_array(hair[i].pos)), "vertex {i}");
    }
    let mut parts = Tying::new(vertices.clone(), faces.clone(), None).unwrap();
    let mut count = 0;
    while !parts.advance(TIED_PER_FRAME) {
        let before = parts.bindings.len();
        assert!(before <= (count + 1) * TIED_PER_FRAME, "a part does no more than its share");
        count += 1;
    }
    assert!(count > hair.len() / TIED_PER_FRAME);
    let parts = parts.finish().unwrap();
    assert!(parts.bindings == at_once.bindings && parts.slots == at_once.slots && parts.travel == at_once.travel);
    // The same without the vertices that are not hair.
    let copy = Tying::copy(&vertices, &faces, None).unwrap().finish().unwrap();
    assert!(copy.bindings == at_once.bindings && copy.base_vertex == 5);
}

#[test]
fn meshes_that_are_no_hair_are_left_alone() {
    let (hair, faces) = head(20);
    let tied = |faces: &[u32]| Tying::copy(&hair, faces, None).and_then(Tying::finish).is_some();
    assert!(tied(&faces));
    // What stands for strands in the coarse mesh, a missing corner, and vertices that are not there.
    assert!(!tied(&[]) && !tied(&[0, 0, 0]) && !tied(&[0; 9]) && !tied(&faces[..7]) && !tied(&[0, 1, 2, 1, 2, hair.len() as u32]));
    // Lone triangles are no strands. The cards that they could be give the guides.
    let lone: Vec<u32> = faces.chunks_exact(3).step_by(4).take(9).flatten().copied().collect();
    assert!(Tying::copy(&hair, &lone, None).unwrap().finish().is_none_or(|t| !t.guides.is_empty()));
}

#[test]
fn a_game_goes_on_while_hair_arrives() {
    let Some((d, _)) = gpu() else { return };
    let (hair, faces) = head(600);
    for offline in [false, true] {
        let mut sim = PresentationSim::default();
        let key = |root_index| SimPieceKey { root_index, part_index: 0, piece_index: 1, high_lod: true };
        // Two heads with the same hair and one with another.
        for (root, model_slot) in [(0, 3), (1, 3), (2, 4)] {
            sim.pending_detail_grooms.push(PendingDetailGroom {
                model: "hair".into(),
                key: key(root),
                model_slot,
                skin: None,
                params: HairSimParams::default(),
                local_colliders: vec![],
                reserved_vertex_span: hair.len() as u32,
                bank_offset_bytes: 0,
                bank_bytes: hair.len() as u32 * STREAM_VERTEX_BYTES,
            });
        }
        let mut rows = 4;
        sim.reserve_banks(&mut rows).unwrap();
        let deltas = ::render::gpu::empty(&d, "deltas", Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC, rows * 16);
        // The pipelines are there before the hair is.
        sim.attach_gpu(&d, &deltas);
        let runner = sim.runner.clone().unwrap();
        let offsets: Vec<_> = sim.pending_detail_grooms.iter().map(|g| g.bank_offset_bytes).collect();
        let mut stream = art::visual::Stream { vertices: hair.clone(), indices: faces.clone(), ..Default::default() };
        sim.bind_hair(3, &[[0, 0], [0, faces.len() as u32]], &mut stream, 1000);
        // Nothing has been tied yet, and nothing stands in for it.
        assert!(sim.is_tying(3) && !sim.is_tying(4) && sim.grooms.is_empty() && !sim.has_piece(key(0)));
        let mut frames = 0;
        while sim.is_tying(3) {
            assert!(!sim.has_piece(key(0)));
            sim.fit_fine(&d, &deltas, offline);
            frames += 1;
            assert!(frames < 100_000);
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
        assert!(!offline || frames == 1, "a film waits: {frames} frames");
        assert!(sim.has_piece(key(0)) && sim.has_piece(key(1)) && !sim.has_piece(key(2)));
        let [a, b] = &sim.grooms[..] else { panic!("{} heads", sim.grooms.len()) };
        assert!(Arc::ptr_eq(&a.ties, &b.ties), "the two heads share their ties");
        assert_eq!([a.base_vertex, b.base_vertex], [1000; 2]);
        assert_eq!([a.bank_offset_bytes, b.bank_offset_bytes], offsets[..2]);
        // The ties are on the card once.
        let bytes: usize = [a, b].iter().map(|e| e.gpu.as_ref().unwrap().bytes).sum();
        let rows = a.ties.rows.get().unwrap().size() as usize;
        assert!(rows == hair.len() * 64 && bytes == sim.gpu_buffer_bytes && a.gpu.as_ref().unwrap().bytes - rows == b.gpu.as_ref().unwrap().bytes);
        assert!(Arc::ptr_eq(&runner, sim.runner.as_ref().unwrap()));
        assert_eq!(sim.pending_detail_grooms.len(), 1, "the other model still waits for its page");
    }
}
