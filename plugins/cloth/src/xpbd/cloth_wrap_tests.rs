//! The fine cloth mesh against its coarse one, on the CPU and the GPU.
use super::tests::{read_buf, gpu};
use super::*;
use super::cloth_wrap::{Reserved, Wrap, scale};
use art::visual::{ModelVertex, Stream};

/// A panel of `n` by `n` quads, 1 m wide, that hangs from y = 0. `lift`
/// moves the vertices off the plane, like woven folds that only the fine mesh has.
fn panel(n: u32, lift: impl Fn(f32, f32) -> f32) -> (Vec<ModelVertex>, Vec<u32>) {
    let at = |u: f32, v: f32| vec3(u - 0.5, -v, lift(u, v));
    let mut vertices = vec![];
    for y in 0..=n {
        for x in 0..=n {
            let (u, v) = (x as f32 / n as f32, y as f32 / n as f32);
            let e = 1e-3;
            let normal = (at(u, v + e) - at(u, v - e)).cross(at(u + e, v) - at(u - e, v)).normalize();
            vertices.push(ModelVertex::new(at(u, v), normal, vec2(u, 1. - v)));
        }
    }
    let mut indices = vec![];
    for y in 0..n {
        for x in 0..n {
            let a = y * (n + 1) + x;
            let [b, c, d] = [a + 1, a + n + 1, a + n + 2];
            // Uneven fans, as a simplifier leaves them.
            indices.extend(if (x * 7 + y * 5) % 3 == 0 { [a, c, b, b, c, d] } else { [a, c, d, a, d, b] });
        }
    }
    (vertices, indices)
}
fn triangles(indices: &[u32]) -> Vec<[u32; 3]> {
    indices.chunks_exact(3).map(|t| [t[0], t[1], t[2]]).collect()
}
fn points(vertices: &[ModelVertex]) -> Vec<Vec3> {
    vertices.iter().map(|v| Vec3::from_array(v.pos)).collect()
}
fn stored(v: &ModelVertex) -> Vec3 {
    vec3(v.normal[0] as f32, v.normal[1] as f32, v.normal[2] as f32).normalize()
}
fn degrees(a: Vec3, b: Vec3) -> f32 {
    a.angle_between(b).to_degrees()
}
/// Where the fine vertices go, and their normals, for coarse nodes that moved.
fn follow(wrap: &Wrap, rest: Vec<Vec3>, now: Vec<Vec3>, root: Mat4) -> Vec<(Vec3, Vec3)> {
    let mut out = vec![];
    wrap.apply(&wrap.pose(now, |_| true), &wrap.pose(rest, |_| true), scale(root), &mut out);
    out.chunks_exact(2).map(|v| (Vec4::from(v[0]).truncate(), Vec4::from(v[1]).truncate())).collect()
}
fn ripple(u: f32, v: f32) -> f32 {
    0.004 * (u * 60.).sin() * (v * 45.).cos()
}

#[test]
fn a_fine_mesh_keeps_its_shape_under_rigid_motion() {
    let (coarse, faces) = panel(8, |_, _| 0.);
    let (fine, _) = panel(47, ripple);
    let rest = points(&coarse);
    let wrap = Wrap::bind(&rest, &triangles(&faces), &|_| false, &fine, &vec![true; fine.len()]).unwrap();
    for root in [
        Mat4::from_translation(vec3(40., 3., -7.)),
        Mat4::from_scale_rotation_translation(Vec3::splat(2.5), Quat::from_euler(glam::EulerRot::XYZ, 0.7, 2., -0.4), vec3(3., 1., 2.)),
        // Mirrored models turn the winding around.
        Mat4::from_scale(vec3(-1., 1., 1.)),
    ] {
        let placed: Vec<Vec3> = rest.iter().map(|p| root.transform_point3(*p)).collect();
        // At rest nothing moves, and the normals are those of the fine mesh.
        for ((offset, normal), v) in follow(&wrap, placed.clone(), placed.clone(), root).into_iter().zip(&fine) {
            assert_eq!(offset, Vec3::ZERO);
            let expected = Mat3::from_mat4(root).inverse().transpose() * stored(v);
            assert!(degrees(normal, expected) < 0.3, "{normal} {expected}");
        }
        let turn = Mat4::from_rotation_translation(Quat::from_rotation_x(1.1), vec3(0.3, 0.2, 0.9));
        let moved = placed.iter().map(|p| turn.transform_point3(*p)).collect();
        for ((offset, normal), v) in follow(&wrap, placed.clone(), moved, root).into_iter().zip(&fine) {
            let p = root.transform_point3(Vec3::from_array(v.pos));
            assert!((p + offset).distance(turn.transform_point3(p)) < 2e-3, "{}", (p + offset).distance(turn.transform_point3(p)));
            let expected = turn.transform_vector3(Mat3::from_mat4(root).inverse().transpose() * stored(v));
            assert!(degrees(normal, expected) < 0.3);
        }
    }
}

#[test]
fn a_bent_cloth_is_smooth_between_coarse_triangles() {
    // The panel rolls into a quarter of a cylinder.
    let radius = 1. / std::f32::consts::FRAC_PI_2;
    let roll = |p: Vec3| {
        let angle = -p.y / radius;
        let r = radius - p.z;
        vec3(p.x, -r * angle.sin(), radius - r * angle.cos())
    };
    let (coarse, faces) = panel(8, |_, _| 0.);
    let (fine, fine_faces) = panel(64, |_, _| 0.);
    let rest = points(&coarse);
    let wrap = Wrap::bind(&rest, &triangles(&faces), &|_| false, &fine, &vec![true; fine.len()]).unwrap();
    let out = follow(&wrap, rest.clone(), rest.iter().map(|p| roll(*p)).collect(), Mat4::IDENTITY);
    let place: Vec<Vec3> = fine.iter().zip(&out).map(|(v, o)| Vec3::from_array(v.pos) + o.0).collect();
    // A flat coarse triangle misses the arc by up to this much.
    let sag = radius * (1. - (std::f32::consts::FRAC_PI_2 / 16.).cos());
    for ((v, p), (_, normal)) in fine.iter().zip(&place).zip(&out) {
        let ideal = roll(Vec3::from_array(v.pos));
        assert!(p.distance(ideal) < sag, "{} of {sag}", p.distance(ideal));
        let angle = -v.pos[1] / radius;
        let expected = Quat::from_rotation_x(-angle) * stored(v);
        assert!(degrees(*normal, expected) < 6., "{normal} {expected}");
    }
    // The normals agree with the surface that is drawn.
    for t in triangles(&fine_faces) {
        let [a, b, c] = t.map(|i| place[i as usize]);
        let face = (b - a).cross(c - a).normalize();
        // Without rounding, neighbours would meet at the 11 degrees of the coarse mesh.
        for i in t {
            let off = degrees(face, out[i as usize].1);
            assert!(off < 6.5, "{off}");
        }
    }
}

#[test]
fn seams_stay_closed_and_pins_hold() {
    let (coarse, faces) = panel(6, |_, _| 0.);
    let (mut fine, _) = panel(31, ripple);
    // The same point again, with the normal of a hard edge.
    let twins: Vec<ModelVertex> = fine.iter().map(|v| ModelVertex::new(Vec3::from_array(v.pos), Vec3::X, Vec2::ZERO)).collect();
    let half = fine.len();
    fine.extend(twins);
    let rest = points(&coarse);
    let mut used = vec![true; fine.len()];
    used[5] = false;
    let wrap = Wrap::bind(&rest, &triangles(&faces), &|i| i < 7, &fine, &used).unwrap();
    // The top row is held. The rest swings and stretches unevenly.
    let now = rest.iter().map(|p| *p + vec3(0.1 * p.y * p.x, 0.05 * p.y, 0.6 * p.y * p.y * (3. * p.x).cos())).collect();
    let out = follow(&wrap, rest.clone(), now, Mat4::IDENTITY);
    assert_eq!(out[5], (Vec3::ZERO, Vec3::ZERO));
    for i in (0..half).filter(|&i| i != 5) {
        assert_eq!(out[i].0, out[half + i].0, "seam {i}");
        if fine[i].pos[1] == 0. {
            assert!(out[i].0.length() < 2e-3, "pin {i} moved {}", out[i].0.length());
        }
    }
}

#[test]
fn both_sides_of_a_thick_cloth_follow_their_own_side() {
    let shell = |n: u32| {
        let (mut v, mut i) = panel(n, |_, _| 0.);
        let count = v.len() as u32;
        let back: Vec<ModelVertex> =
            v.iter().map(|v| ModelVertex::new(Vec3::from_array(v.pos) - stored(v) * 0.01, -stored(v), Vec2::ZERO)).collect();
        let flipped: Vec<u32> = i.chunks_exact(3).flat_map(|t| [t[0] + count, t[2] + count, t[1] + count]).collect();
        v.extend(back);
        i.extend(flipped);
        (v, i, count as usize)
    };
    let (coarse, faces, front) = shell(6);
    let (fine, _, fine_front) = shell(30);
    let rest = points(&coarse);
    let wrap = Wrap::bind(&rest, &triangles(&faces), &|_| false, &fine, &vec![true; fine.len()]).unwrap();
    // The two sides move apart, and only their own vertices go along.
    let now = rest.iter().enumerate().map(|(i, p)| *p + Vec3::X * if i < front { 0.2 } else { -0.2 }).collect();
    for (i, (offset, _)) in follow(&wrap, rest.clone(), now, Mat4::IDENTITY).into_iter().enumerate() {
        let expected = if i < fine_front { 0.2 } else { -0.2 };
        assert!((offset.x - expected).abs() < 1e-3, "{i}: {offset}");
    }
}

struct Stage {
    sim: PresentationSim,
    deltas: Buffer,
    fine: Vec<ModelVertex>,
    fine_faces: Vec<u32>,
    coarse: Vec<ModelVertex>,
}
const BASE: u32 = 1000;
/// Fine quads along one coarse quad.
const STEP: usize = 7;
const LOW: SimPieceKey = SimPieceKey { root_index: 0, part_index: 0, piece_index: 0, high_lod: false };
const HIGH: SimPieceKey = SimPieceKey { high_lod: true, ..LOW };
/// One panel whose fine mesh has just arrived.
fn stage(d: &Device, params: ClothParams, lift: fn(f32, f32) -> f32) -> Stage {
    let (coarse, faces) = panel(9, |_, _| 0.);
    let (fine, fine_faces) = panel(9 * STEP as u32, lift);
    let mut sim = PresentationSim::default();
    sim.register_cloth(LOW, &coarse, &faces, params, vec![], None, None).unwrap();
    sim.reserved_fine.push(Reserved { model: 3, piece: 0, cloth: 0, vertices: fine.len() as u32 + 8, offset: 0 });
    let mut rows = 4;
    sim.reserve_banks(&mut rows).unwrap();
    let deltas = gpu::empty(d, "deltas", Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC, rows * 16);
    let stream = Stream { vertices: fine.clone(), indices: fine_faces.clone(), ..Default::default() };
    sim.bind_fine(2, &[[0, fine_faces.len() as u32]], &stream, BASE);
    assert!(!sim.is_fitting(2) && !sim.is_fitting(3), "another model");
    sim.bind_fine(3, &[[0, fine_faces.len() as u32]], &stream, BASE);
    sim.attach_gpu(d, &deltas);
    // The work spreads over frames, and the coarse mesh stays until it is done.
    let mut frames = 0;
    while sim.is_fitting(3) {
        assert!(!sim.has_piece(HIGH));
        sim.fit_fine(d, &deltas, false);
        frames += 1;
    }
    assert!(frames >= fine.len() / FITTED_PER_FRAME, "{frames} frames");
    Stage { sim, deltas, fine, fine_faces, coarse }
}
impl Stage {
    /// One frame. Returns the current and the previous bank as offsets and normals.
    fn frame(&mut self, d: &Device, q: &Queue, key: SimPieceKey, root: Mat4, offline: bool) -> [Vec<(Vec3, Vec3)>; 2] {
        self.sim.begin_frame();
        let desc = self.sim.submit_piece(key, root, false, false, true).unwrap();
        self.sim.prepare_and_upload(q, &self.deltas, 0., 1. / 60., offline, &super::surroundings::nothing());
        let mut enc = d.create_command_encoder(&Default::default());
        self.sim.encode(&mut enc);
        q.submit([enc.finish()]);
        let words: Vec<f32> = read_buf(d, q, &self.deltas, self.deltas.size() as usize / 4);
        let count = if key.high_lod { self.fine.len() } else { self.coarse.len() };
        assert_eq!(desc.base_vertex, if key.high_lod { BASE } else { 0 });
        [desc.now_word, desc.old_word].map(|at| {
            words[at as usize..at as usize + count * 8]
                .chunks_exact(8)
                .map(|v| {
                    assert_eq!(v[3], 1.);
                    (Vec3::from_slice(v), Vec3::from_slice(&v[4..]))
                })
                .collect()
        })
    }
    /// How far the two meshes are apart at most, where they share a point.
    fn gap(&self, coarse: &[(Vec3, Vec3)], fine: &[(Vec3, Vec3)]) -> f32 {
        let row = 9 * STEP + 1;
        let shared = (0..coarse.len()).map(|i| (i / 10 * STEP) * row + i % 10 * STEP);
        shared.zip(coarse).map(|(i, c)| fine[i].0.distance(c.0)).fold(0., f32::max)
    }
    /// The angle between their normals there: mean and largest.
    fn shading_gap(&self, coarse: &[(Vec3, Vec3)], fine: &[(Vec3, Vec3)]) -> (f32, f32) {
        let row = 9 * STEP + 1;
        let off: Vec<f32> = (0..coarse.len()).map(|i| degrees(fine[(i / 10 * STEP) * row + i % 10 * STEP].1, coarse[i].1)).collect();
        (off.iter().sum::<f32>() / off.len() as f32, off.iter().copied().fold(0., f32::max))
    }
}

#[test]
fn a_detail_switch_keeps_the_motion_on_the_gpu_and_the_cpu() {
    let Some((d, q)) = gpu() else { return };
    for (offline, folds) in [(false, false), (true, false), (false, true), (true, true)] {
        let lift = if folds { ripple } else { |_, _| 0. };
        let mut s = stage(&d, ClothParams { wind: vec3(0., 0., -7.), ..Default::default() }, lift);
        assert!(s.sim.has_piece(HIGH));
        let root = |i: i32| Mat4::from_translation(vec3(0.004 * i as f32, 2., 0.)) * Mat4::from_rotation_y(0.4);
        let mut coarse = vec![];
        for i in 0..40 {
            coarse = s.frame(&d, &q, LOW, root(i), offline)[0].clone();
        }
        let hem = coarse.iter().map(|v| v.0.length()).fold(0., f32::max);
        assert!(hem > 0.1, "the wind moves the cloth: {hem}");
        // The first fine frame already knows where it was in the frame before.
        let [now, old] = s.frame(&d, &q, HIGH, root(40), offline);
        let gap = s.gap(&coarse, &old);
        assert!(gap < 0.008, "offline {offline}: the fine mesh is {gap} m off the coarse one");
        if !folds {
            assert!(gap < 1e-5, "offline {offline}: the switch moves the cloth by {gap} m");
            let (mean, worst) = s.shading_gap(&coarse, &old);
            assert!(mean < 0.5 && worst < 3., "offline {offline}: the switch turns normals by {mean}, at most {worst} degrees");
        }
        let speed = now.iter().zip(&old).map(|(a, b)| a.0.distance(b.0)).fold(0., f32::max);
        assert!(speed > 1e-5 && speed < 0.03, "offline {offline}: {speed} m in one frame");
        // Then the previous bank is what the last frame drew.
        let [next, last] = s.frame(&d, &q, HIGH, root(41), offline);
        assert_eq!(last, now);
        let place: Vec<Vec3> = s.fine.iter().zip(&next).map(|(v, o)| root(41).transform_point3(Vec3::from_array(v.pos)) + o.0).collect();
        let mut smooth = vec![Vec3::ZERO; place.len()];
        for t in triangles(&s.fine_faces) {
            let [a, b, c] = t.map(|i| place[i as usize]);
            t.iter().for_each(|&i| smooth[i as usize] += (b - a).cross(c - a));
        }
        let worst = smooth.iter().zip(&next).map(|(n, v)| degrees(*n, v.1)).fold(0., f32::max);
        assert!(worst < 15., "offline {offline}: normals are {worst} degrees off the drawn surface");
        // Back to the coarse mesh: its bank was kept up to date all along.
        let [back, before] = s.frame(&d, &q, LOW, root(42), offline);
        assert!(s.gap(&before, &next) < 0.008);
        let speed = back.iter().zip(&before).map(|(a, b)| a.0.distance(b.0)).fold(0., f32::max);
        assert!(speed < 0.03, "offline {offline}: the switch back moved {speed} m");
    }
}

#[test]
fn the_shader_and_the_cpu_agree() {
    let Some((d, q)) = gpu() else { return };
    let mut s = stage(&d, ClothParams { wind: vec3(1., 0., -6.), ..Default::default() }, ripple);
    let root = Mat4::from_scale_rotation_translation(Vec3::splat(1.4), Quat::from_rotation_y(2.), vec3(5., 3., -8.));
    let mut shown = vec![];
    for _ in 0..25 {
        shown = s.frame(&d, &q, HIGH, root, false)[0].clone();
    }
    let nodes: Vec<SimNodeGpu> = {
        let att = s.sim.cloth[0].gpu.as_ref().unwrap();
        read_buf(&d, &q, &att.bufs.nodes, att.bufs.node_count as usize)
    };
    let sim = &s.sim.cloth[0].sim;
    let wrap = Wrap::bind(&sim.rest_positions, &sim.triangles, &|i| sim.inv_masses[i] == 0., &s.fine, &vec![true; s.fine.len()]).unwrap();
    let now = nodes.iter().map(|n| Vec3::from_slice(&n.pos_inv_mass)).collect();
    let rest = nodes.iter().map(|n| Vec3::from_slice(&n.pin_rest)).collect();
    for (a, b) in follow(&wrap, rest, now, root).iter().zip(&shown) {
        assert!(a.0.distance(b.0) < 2e-5, "{a:?} {b:?}");
        assert!(degrees(a.1, b.1) < 0.1, "{a:?} {b:?}");
    }
}

#[test]
fn a_fine_mesh_without_room_stays_stiff_instead_of_failing() {
    let (coarse, faces) = panel(4, |_, _| 0.);
    let mut sim = PresentationSim::default();
    sim.register_cloth(LOW, &coarse, &faces, ClothParams::default(), vec![], None, None).unwrap();
    // 5_000_000 vertices = 320 MiB ping-pong bank, exceeding the lifted 256 MiB budget.
    for vertices in [1000, 5_000_000, 2000] {
        sim.reserved_fine.push(Reserved { model: 0, piece: 0, cloth: 0, vertices, offset: 0 });
    }
    let mut rows = 4;
    sim.reserve_banks(&mut rows).unwrap();
    assert_eq!(sim.reserved_fine.iter().map(|r| r.vertices).collect::<Vec<_>>(), [1000, 2000]);
    assert_eq!(sim.report()["stiffFine"], 1);
    // Every bank pair is behind the last one.
    let coarse_end = 64 + 2 * 25 * 32;
    assert_eq!(sim.reserved_fine[0].offset, coarse_end);
    assert_eq!(sim.reserved_fine[1].offset, coarse_end + 2 * 1000 * 32);
    assert_eq!(rows * 16, (coarse_end + 2 * 3000 * 32) as usize);

    // 900_000 vertices (57.6 MiB) exceeds the legacy 32 MiB cap, fits under 256 MiB,
    // and stays stiff cleanly when clamped to a smaller runtime device storage limit.
    let mut lifted = PresentationSim::default();
    lifted.register_cloth(LOW, &coarse, &faces, ClothParams::default(), vec![], None, None).unwrap();
    lifted.reserved_fine.push(Reserved { model: 0, piece: 0, cloth: 0, vertices: 900_000, offset: 0 });
    let mut lifted_rows = 4;
    lifted.reserve_banks(&mut lifted_rows).unwrap();
    assert_eq!(lifted.reserved_fine.len(), 1);
    assert_eq!(lifted.report()["stiffFine"], 0);

    let mut clamped = PresentationSim::default();
    clamped.register_cloth(LOW, &coarse, &faces, ClothParams::default(), vec![], None, None).unwrap();
    clamped.reserved_fine.push(Reserved { model: 0, piece: 0, cloth: 0, vertices: 900_000, offset: 0 });
    let mut clamped_rows = 4;
    clamped.reserve_banks_with_limit(&mut clamped_rows, 32 * 1024 * 1024).unwrap();
    assert!(clamped.reserved_fine.is_empty());
    assert_eq!(clamped.report()["stiffFine"], 1);
}

/// Two small cloths share a dispatch, and the third is too large for that. The panels are curved,
/// because the bending of a flat one turns the last bit of a number into millimetres.
#[test]
fn one_pass_solves_like_a_submit_for_every_step() {
    let Some((d, q)) = gpu() else { return };
    let mut sim = PresentationSim::default();
    let keys = [0, 1, 2].map(|root_index| SimPieceKey { root_index, ..LOW });
    for ((key, n), substeps) in keys.into_iter().zip([5, 9, 41]).zip([4, 3, 4]) {
        let (vertices, faces) = panel(n, |u, v| 0.1 * (u * 4.).sin() + 0.05 * v * v);
        let params = ClothParams { wind: vec3(1., 0., -6.), substeps, ..Default::default() };
        let ball = ClothCollider::Sphere { center: vec3(0., -0.6, -0.1), radius: 0.1 };
        sim.register_cloth(key, &vertices, &faces, params, vec![ball], None, None).unwrap();
    }
    let mut rows = 4;
    sim.reserve_banks(&mut rows).unwrap();
    let deltas = gpu::empty(&d, "deltas", Usage::STORAGE | Usage::COPY_DST | Usage::COPY_SRC, rows * 16);
    sim.attach_gpu(&d, &deltas);
    let frame = |sim: &mut PresentationSim| {
        sim.begin_frame();
        for key in keys {
            sim.submit_piece(key, Mat4::IDENTITY, false, false, true).unwrap();
        }
        sim.prepare_and_upload(&q, &deltas, 0., 1. / 60., false, &super::surroundings::nothing());
        let mut enc = d.create_command_encoder(&Default::default());
        sim.encode(&mut enc);
        q.submit([enc.finish()]);
    };
    let nodes = |b: &GpuXpbdBuffers| -> Vec<SimNodeGpu> {
        let first = b.nodes_at as usize / size_of::<SimNodeGpu>();
        read_buf(&d, &q, &b.nodes, first + b.node_count as usize)[first..].to_vec()
    };
    let live = |sim: &PresentationSim| [0, 1, 2].map(|i| nodes(&sim.cloth[i].gpu.as_ref().unwrap().bufs));
    frame(&mut sim);
    let seats = [0, 1, 2].map(|i| sim.cloth[i].gpu.as_ref().unwrap().seat.map(|s| (s.crew, s.slot)));
    assert_eq!(seats, [Some((0, 0)), Some((0, 1)), None]);
    let alone = [0, 1, 2].map(|i| sim.runner.as_ref().unwrap().upload_cloth(&d, &sim.cloth[i].sim));
    for (alone, start) in alone.iter().zip(live(&sim)) {
        q.write_buffer(&alone.nodes, 0, bytemuck::cast_slice(&start));
    }
    for _ in 0..20 {
        let times = [0, 1, 2].map(|i| sim.cloth[i].sim.time);
        frame(&mut sim);
        for (i, alone) in alone.iter().enumerate() {
            sim.runner.as_ref().unwrap().step_cloth(&d, &q, alone, &sim.cloth[i].sim.params, 1. / 60., times[i]);
        }
    }
    for (live, alone) in live(&sim).iter().zip(&alone) {
        let moved = |n: &SimNodeGpu| Vec3::from_slice(&n.pos_inv_mass).distance(Vec3::from_slice(&n.pin_rest));
        assert!(live.iter().map(moved).fold(0., f32::max) > 0.1);
        for (a, b) in live.iter().zip(nodes(alone)) {
            let gap = Vec3::from_slice(&a.pos_inv_mass).distance(Vec3::from_slice(&b.pos_inv_mass));
            assert!(gap < 1e-5, "{gap} of {} nodes", live.len());
        }
    }
}
