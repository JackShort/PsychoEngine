//! Models as sources and obstacles. The first tests need no graphics card:
//! `cargo test -p pe-fluid-studio --features worker --test models -- --nocapture`.
use glam::{Quat, Vec3};
use pe_fluid_studio::mesh::{Field, Mesh, Solid, Stand};
use std::sync::Arc;

fn mesh(triangles: Vec<[u32; 3]>, corners: Vec<Vec3>) -> Mesh {
    Mesh { triangles, poses: vec![corners.iter().map(|c| c.to_array()).collect()], ..Mesh::default() }
}
fn ball(radius: f32, rows: u32) -> Mesh {
    let around = rows * 2;
    let mut corners = vec![Vec3::Y * radius, -Vec3::Y * radius];
    for r in 1..rows {
        for a in 0..around {
            let (up, turn) = (std::f32::consts::PI * r as f32 / rows as f32, std::f32::consts::TAU * a as f32 / around as f32);
            corners.push(Vec3::new(up.sin() * turn.cos(), up.cos(), up.sin() * turn.sin()) * radius);
        }
    }
    let at = |r: u32, a: u32| if r == 0 { 0 } else if r == rows { 1 } else { 2 + (r - 1) * around + a % around };
    let all = (0..rows).flat_map(|r| (0..around).flat_map(move |a| [[at(r, a), at(r, a + 1), at(r + 1, a)], [at(r, a + 1), at(r + 1, a + 1), at(r + 1, a)]]));
    mesh(all.filter(|t| t[0] != t[1] && t[1] != t[2] && t[2] != t[0]).collect(), corners)
}
/// Boxes, each closed by itself.
fn boxes(list: &[(Vec3, Vec3)]) -> Mesh {
    let (mut triangles, mut corners) = (vec![], vec![]);
    for (lo, hi) in list {
        let n = corners.len() as u32;
        corners.extend((0..8).map(|k| Vec3::new(if k & 1 > 0 { hi.x } else { lo.x }, if k & 2 > 0 { hi.y } else { lo.y }, if k & 4 > 0 { hi.z } else { lo.z })));
        for [a, b, c, d] in [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]] {
            triangles.extend([[a, b, c], [a, c, d]].map(|t: [u32; 3]| t.map(|i| i + n)));
        }
    }
    mesh(triangles, corners)
}
/// A room 1 m wide about the origin with walls of a thickness, and a window of
/// a width in its wall at +x.
fn room(thick: f32, window: f32) -> Mesh {
    let (r, w) = (0.5, window * 0.5);
    let v = Vec3::new;
    let i = r - thick;
    let mut all = vec![(v(-r, -r, -r), v(r, -i, r)), (v(-r, i, -r), v(r, r, r)), (v(-r, -i, -r), v(-i, i, r)), (v(-i, -i, -r), v(i, i, -i)), (v(-i, -i, i), v(i, i, r))];
    if window > 0. {
        all.extend([(v(i, -i, -r), v(r, i, -w)), (v(i, -i, w), v(r, i, r)), (v(i, -i, -w), v(r, -w, w)), (v(i, w, -w), v(r, i, w))]);
    } else {
        all.push((v(i, -i, -r), v(r, i, r)));
    }
    boxes(&all)
}
fn stand(solid: &Solid, cell: f32) -> Stand<'_> {
    Stand { solid, time: 0., pace: 1., scale: Vec3::ONE, turn: Quat::IDENTITY, at: Vec3::ZERO, speed: Vec3::ZERO, cell }
}

#[test]
fn a_file_holds_the_whole_mesh() {
    let mut m = ball(0.5, 6);
    m.poses.push(m.poses[0].iter().map(|p| p.map(|x| x * 2.)).collect());
    (m.seconds, m.once) = (1.5, true);
    let bytes = m.write();
    assert_eq!(Mesh::read(&bytes), Some(m));
    assert!(Mesh::read(&bytes[..bytes.len() - 1]).is_none());
    let mut broken = bytes;
    broken[24..28].copy_from_slice(&u32::MAX.to_le_bytes());
    assert!(Mesh::read(&broken).is_none());
}

#[test]
fn a_ball_of_triangles_is_as_far_as_a_ball() {
    let solid = Solid::new(ball(0.5, 48), false);
    assert!(solid.closed.iter().all(|c| *c));
    let thick = solid.thick.unwrap();
    assert!((0.98..1.01).contains(&thick), "{thick}");
    let turn = Quat::from_euler(glam::EulerRot::XYZ, 0.3, 1.1, -0.4);
    let (at, scale) = (Vec3::new(0.313, 1.27, -0.71), Vec3::splat(1.2));
    let get = |wall| Field::new(&Stand { turn, at, scale, ..stand(&solid, 0.05) }, 4., wall).unwrap();
    let f = get(false);
    let (mut worst, mut inside) = (0f32, 0);
    for z in -40..40 {
        for y in -10..60 {
            for x in -30..40 {
                let true_ = ((Vec3::new(x as f32, y as f32, z as f32) + 0.5) * 0.05).distance(at) / 0.05 - 12.;
                let d = f.get([x, y, z]);
                assert!(!d.is_nan() && (true_.abs() < 0.05 || (d < 0.) == (true_ < 0.)), "{x} {y} {z}: {d} {true_}");
                inside += u32::from(d < 0.);
                if true_.abs() < 3.9 {
                    worst = worst.max((d - true_).abs());
                }
            }
        }
    }
    println!("at most {worst:.3} cells apart, {inside} cells inside");
    // Two cells of air may see each other through the edge of a ball. Hardly any
    // cell is taken for that.
    let thin = get(true).thin;
    assert!(thin * 100 < inside as usize, "{thin}");
    assert!(worst < 0.05 && (f64::from(inside) / (4. / 3. * std::f64::consts::PI * 1728.) - 1.).abs() < 0.01);
}

/// Air that a flood from the middle reaches, stepping to any cell that touches.
fn flood(f: &Field, from: [i32; 3], room: i32) -> Option<usize> {
    let mut seen = std::collections::HashSet::from([from]);
    let mut list = vec![from];
    while let Some(c) = list.pop() {
        if c.iter().zip(from).any(|(a, b)| (a - b).abs() > room) {
            return None;
        }
        for n in 0..27 {
            let o = [c[0] + n % 3 - 1, c[1] + n / 3 % 3 - 1, c[2] + n / 9 - 1];
            if f.get(o) >= 0. && seen.insert(o) {
                list.push(o);
            }
        }
    }
    Some(seen.len())
}
#[test]
fn walls_thinner_than_a_cell_have_no_holes() {
    let turns = [(0., 0., 0.), (0.4, 0.9, 0.2), (0.785_398_2, 0.615, 0.), (1.2, -0.3, 2.)].map(|(x, y, z)| Quat::from_euler(glam::EulerRot::XYZ, x, y, z));
    for thick in [0.2, 0.05, 0.012, 0.002] {
        // Also as a mere skin, without an inside.
        for hollow in [false, true] {
            for turn in turns {
                for shift in [0., 0.0213, 0.05] {
                    let get = |window: f32| {
                        let solid = Solid::new(room(thick, window), hollow);
                        Field::new(&Stand { turn, at: Vec3::splat(shift), ..stand(&solid, 0.05) }, 2., true).unwrap()
                    };
                    let shut = get(0.);
                    let air = flood(&shut, [0; 3], 30);
                    let wide = (1. - 2. * thick) / 0.05;
                    assert!(air.is_some_and(|n| (n as f32) < 1.15 * wide.powi(3) && n as f32 > 0.5 * (wide - 1.6).powi(3)), "{thick} {hollow} {turn} {shift}: {air:?} of {}", wide.powi(3));
                    // Thin walls would not hold without help.
                    if thick < 0.02 && !hollow {
                        let bare = Field::new(&Stand { turn, at: Vec3::splat(shift), ..stand(&Solid::new(room(thick, 0.), false), 0.05) }, 2., false).unwrap();
                        assert_eq!(flood(&bare, [0; 3], 30), None, "{thick} {turn} {shift}");
                    }
                    assert_eq!(flood(&get(0.35), [0; 3], 30), None, "{thick} {hollow} {turn} {shift}: the window is shut");
                }
            }
        }
    }
}
#[test]
fn a_surface_with_a_hole_is_a_skin() {
    let mut m = ball(0.5, 16);
    assert!(Solid::new(m.clone(), false).thick.is_some());
    m.triangles.pop();
    let open = Solid::new(m, false);
    assert!(open.thick.is_none() && open.closed.iter().all(|c| !c));
    let f = Field::new(&stand(&open, 0.05), 2., true).unwrap();
    assert!(f.get([0; 3]) >= 0. && f.get([9, 0, 0]).min(f.get([10, 0, 0])) < 0. && f.thin > 0);
    assert!((room(0.1, 0.4).closed()).iter().all(|c| *c), "parts that are closed by themselves are closed");
}
#[test]
fn a_moving_model_knows_how_fast_its_surface_is() {
    // A ball that grows by 0.5 m a second, and then starts over.
    let mut m = ball(0.5, 24);
    let grown = |by: f32| m.poses[0].iter().map(|p| (Vec3::from(*p) * by).to_array()).collect::<Vec<_>>();
    let poses = vec![grown(1.), grown(1.5), grown(2.)];
    (m.poses, m.seconds, m.once) = (poses, 1., true);
    let solid = Solid::new(m, false);
    let f = Field::new(&Stand { time: 0.5, pace: 2., speed: Vec3::X, ..stand(&solid, 0.05) }, 2., true).unwrap();
    // The surface is at 0.75 m, 15 cells from the middle.
    let of = |c: [i32; 3]| {
        let k: [i32; 3] = std::array::from_fn(|i| c[i].div_euclid(8) - f.low[i]);
        let code = f.table[(k[0] + f.size[0] * (k[1] + f.size[1] * k[2])) as usize] as usize - 2;
        f.cells[code * 512 + (c[0].rem_euclid(8) + 8 * (c[1].rem_euclid(8) + 8 * c[2].rem_euclid(8))) as usize]
    };
    let [x, y, z, d] = of([0, 15, 0]);
    println!("{x:.3} {y:.3} {z:.3} m/s at {d:.3} cells");
    assert!((x - 1.).abs() < 0.05 && (y - 1.).abs() < 0.03 && z.abs() < 0.05 && (d - 0.5).abs() < 0.1);
    assert!((f.fastest() - 2.).abs() < 0.03, "{}", f.fastest());
    // After its end it stands still.
    let f = Field::new(&Stand { time: 1.5, ..stand(&solid, 0.05) }, 2., true).unwrap();
    assert!(f.fastest() == 0. && f.get([0, 19, 0]) < 0. && f.get([0, 20, 0]) >= 0.);
}

#[cfg(feature = "worker")]
mod card {
    use super::*;
    use pe_fluid_studio::{
        doc::Doc,
        gpu::{Gpu, solver::{Solver, Take}},
        recipe,
        volume::Volume,
    };
    use std::sync::{Mutex, MutexGuard, OnceLock};

    fn card() -> Option<(&'static Gpu, MutexGuard<'static, ()>)> {
        static GPU: OnceLock<Option<Gpu>> = OnceLock::new();
        static TURN: Mutex<()> = Mutex::new(());
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        card_turn::take();
        let gpu = GPU.get_or_init(|| Gpu::open().map_err(|e| eprintln!("skipped, no graphics card: {e}")).ok()).as_ref()?;
        Some((gpu, turn))
    }
    /// A recipe whose models are these.
    fn doc(source: &str, models: &[(&str, Mesh)]) -> Doc {
        let mut doc = recipe::run(source, &Default::default()).unwrap_or_else(|e| panic!("{e}")).doc;
        for (_, m) in doc.models_mut() {
            let mesh = models.iter().find(|x| x.0 == m.name).unwrap().1.clone();
            let all = || mesh.poses.iter().flatten().copied().map(Vec3::from);
            (m.low, m.high) = (all().fold(Vec3::MAX, Vec3::min).to_array(), all().fold(Vec3::MIN, Vec3::max).to_array());
            m.solid = Some(Arc::new(Solid::new(mesh, m.hollow)));
        }
        doc
    }
    fn play<'a>(gpu: &'a Gpu, doc: &Doc, mut see: impl FnMut(&Solver, i64)) -> Take<'a> {
        let mut take = Take::new(gpu, doc).unwrap();
        while take.frame < i64::from(doc.frames()) {
            take.advance().unwrap_or_else(|e| panic!("{e:?}"));
            see(&take.solver, take.frame);
        }
        take
    }
    /// The middle of every cell with its smoke.
    fn cells(v: &Volume) -> impl Iterator<Item = (Vec3, f32)> {
        v.places.iter().enumerate().flat_map(move |(b, p)| {
            (0..512).map(move |i| {
                let c = Vec3::new((p[0] * 8 + i % 8) as f32, (p[1] * 8 + i / 8 % 8) as f32, (p[2] * 8 + i / 64) as f32) + 0.5;
                (Vec3::from(v.origin) + c * v.cell, v.gas[b * 512 + i as usize][0].to_f32())
            })
        })
    }

    #[test]
    fn smoke_flows_around_a_model_as_around_the_same_shape() {
        let Some((gpu, _turn)) = card() else { return };
        let run = |shape: &str| {
            let source = format!("fluid({{ cell: 0.04, seconds: 2 }})\nground()\ncollider(\"ball\", {shape}.at(0, 1, 0))\nsource(\"smoke\", sphere(0.2).at(0, 0.3, 0), {{ smoke: 1, heat: 250 }})");
            let take = play(gpu, &doc(&source, &[("ball", ball(0.2, 32))]), |_, _| {});
            let v = take.solver.volume().unwrap();
            let sum = |f: &dyn Fn(Vec3) -> bool| cells(&v).filter(|c| f(c.0)).map(|c| c.1).sum::<f32>();
            let (inside, above, all) = (sum(&|p| p.distance(Vec3::Y) < 0.16), sum(&|p| p.y > 1.3), sum(&|_| true));
            // Where the smoke is, in rows of 4 cells.
            let mut rows = std::collections::BTreeMap::new();
            cells(&v).for_each(|(p, s)| *rows.entry(((p / 0.16).floor().as_ivec3()).to_array()).or_insert(0f32) += s);
            println!("{shape}: inside {inside}, above {above:.1} of {all:.1}, divergence {:.2} %", take.solver.tally.swelling_share * 100.);
            assert!(inside == 0. && above > 10. && take.solver.tally.swelling_share < 0.03);
            (rows, all)
        };
        let (a, b, c) = (run("sphere(0.2)"), run("model(\"ball\")"), run("sphere(0.24)"));
        let apart = |a: &(std::collections::BTreeMap<[i32; 3], f32>, f32), b: &(std::collections::BTreeMap<[i32; 3], f32>, f32)| a.0.keys().chain(b.0.keys()).collect::<std::collections::BTreeSet<_>>().iter().map(|k| (a.0.get(*k).unwrap_or(&0.) - b.0.get(*k).unwrap_or(&0.)).abs()).sum::<f32>() / a.1;
        let (same, other) = (apart(&a, &b), apart(&a, &c));
        println!("a model {:.2} % apart from the shape, a ball one cell larger {:.2} %", same * 100., other * 100.);
        assert!(same < 0.05 && same < other * 0.5);
    }

    #[test]
    fn smoke_leaves_a_room_only_by_its_window() {
        let Some((gpu, _turn)) = card() else { return };
        // Walls thinner than a cell, and turned against the cells.
        let source = "fluid({ cell: 0.04, seconds: 2 })\ncollider(\"room\", model(\"room\").at(0, 0.6, 0).turn(0, 20, 0))\nsource(\"smoke\", sphere(0.15).at(0, 0.45, 0), { smoke: 1, heat: 250, pressure: SWELL })";
        let turn = Quat::from_rotation_y(20f32.to_radians());
        let of = |p: Vec3| turn.inverse() * (p - Vec3::Y * 0.6);
        let outside = |p: Vec3| of(p).abs().max_element() > 0.5 + 0.06;
        for (name, thick, window) in [("shut", 0.012, 0.), ("with a window", 0.012, 0.3), ("with thick walls", 0.1, 0.3)] {
            let mut first: Option<(i64, f32)> = None;
            // Gas that swells has to go somewhere. In a shut room it cannot.
            let doc = doc(&source.replace("SWELL", if window > 0. { "15" } else { "0" }), &[("room", room(thick, window))]);
            let take = play(gpu, &doc, |s, frame| {
                if first.is_none() {
                    let v = s.volume().unwrap();
                    let out: Vec<Vec3> = cells(&v).filter(|c| outside(c.0) && c.1 > 1e-3).map(|c| of(c.0)).collect();
                    if !out.is_empty() {
                        // How far from the window the first smoke comes out.
                        let far = out.iter().map(|p| (*p - p.clamp(Vec3::new(0.5, -0.15, -0.15), Vec3::new(0.6, 0.15, 0.15))).length()).fold(0., f32::max);
                        first = Some((frame, far));
                    }
                }
            });
            let v = take.solver.volume().unwrap();
            let (out, all) = cells(&v).fold((0., 0.), |(o, a), (p, s)| (o + if outside(p) { s } else { 0. }, a + s));
            let t = &take.solver.tally;
            println!("{name}: {:.1} % of {all:.0} outside, first {first:?}, divergence {:.2} % at worst, {:.3} 1/s at worst, {:.4} on average", out / all * 100., t.swelling_share * 100., t.swelling, t.swelling_mean);
            // The pressure in a room with a window takes many steps to build up.
            // What is left then lets no gas through a wall.
            assert!(t.swelling_mean < if window > 0. { 0.025 } else { 0.005 }, "too much is left");
            assert!(all > 100.);
            if window == 0. {
                assert_eq!((out, first), (0., None), "smoke goes through a wall");
            } else {
                assert!(out / all > 0.05 && first.unwrap().1 < 0.2);
            }
        }
    }

    #[test]
    fn a_closed_model_stays_empty_and_a_burning_one_burns_all_around() {
        let Some((gpu, _turn)) = card() else { return };
        let source = "fluid({ cell: 0.03, seconds: 1 })\nground()\ncollider(\"log\", model(\"log\").at(0, 0.4, 0))\nsource(\"fire\", model(\"log\").at(0, 0.4, 0), { fuel: 1, rough: 0 })";
        let log = boxes(&[(Vec3::new(-0.5, -0.1, -0.1), Vec3::new(0.5, 0.1, 0.1))]);
        let mut early = None;
        let d = doc(source, &[("log", log)]);
        let run = || play(gpu, &d, |_, _| {}).solver.volume().unwrap().digest();
        play(gpu, &d, |s, f| if f == 1 { early = Some(s.volume().unwrap()) });
        let v = early.unwrap();
        let (mut inside, mut sides) = (0f32, [0f32; 6]);
        for (b, p) in v.places.iter().enumerate() {
            for i in 0..512i32 {
                let c = Vec3::new((p[0] * 8 + i % 8) as f32, (p[1] * 8 + i / 8 % 8) as f32, (p[2] * 8 + i / 64) as f32) + 0.5;
                let at = Vec3::from(v.origin) + c * v.cell - Vec3::Y * 0.4;
                let held: f32 = v.gas[b * 512 + i as usize].iter().map(|x| x.to_f32().abs()).sum();
                let over = at.abs() - Vec3::new(0.5, 0.1, 0.1);
                if over.max_element() < -0.02 {
                    inside = inside.max(held);
                }
                for k in 0..3 {
                    // Straight off the middle of a side.
                    if (0.0..0.03).contains(&over[k]) && (0..3).all(|j| j == k || at[j].abs() < 0.04) {
                        let side = &mut sides[2 * k + usize::from(at[k] > 0.)];
                        *side = side.max(v.gas[b * 512 + i as usize][1].to_f32());
                    }
                }
            }
        }
        println!("inside {inside}, kelvin off each side {sides:?}");
        assert!(inside == 0. && sides.iter().all(|h| *h > 800.));
        assert_eq!(run(), run(), "another simulation the second time");
    }

    #[test]
    fn a_moving_model_pushes_the_gas_before_it() {
        let Some((gpu, _turn)) = card() else { return };
        let run = |shape: &str, mesh: Mesh| {
            let source = format!("fluid({{ cell: 0.04, seconds: 1 }})\ncollider(\"ball\", {shape})\nsource(\"smoke\", box(1.6, 0.8, 0.8).at(0, 1, 0), {{ smoke: 1, heat: 0, stop: 0.05 }})");
            let mut fastest = 0f32;
            let doc = doc(&source, &[("ball", mesh)]);
            let take = play(gpu, &doc, |s, _| fastest = fastest.max(s.moment().fastest));
            let t = take.solver.tally.clone();
            println!("{shape}: fastest {fastest:.2} m/s, divergence {:.2} % at worst, {:.4} 1/s on average, {} steps", t.swelling_share * 100., t.swelling_mean, t.steps);
            ([t.swelling_share, t.swelling_mean], fastest, take.solver.volume().unwrap().digest())
        };
        let path = ".at(-0.5, 1, 0).path([[0, [0, 0, 0]], [1, [1, 0, 0]]])";
        let still = ball(0.2, 32);
        let shape = run(&format!("sphere(0.2){path}"), still.clone());
        let model = run(&format!("model(\"ball\"){path}"), still.clone());
        // The same way as a clip of the model.
        let mut clip = still;
        clip.poses = (0..31).map(|k| { let t = k as f32 / 30.; clip.poses[0].iter().map(|p| [p[0] + t, p[1], p[2]]).collect() }).collect();
        (clip.seconds, clip.once) = (1., true);
        let moved = "model(\"ball\", { once: true, clip: \"go\" }).at(-0.5, 1, 0)";
        let again = run(moved, clip.clone());
        assert_eq!(again.2, run(moved, clip).2);
        for ([share, mean], fastest, _) in [&shape, &model, &again] {
            assert!(*share < 0.055 && *mean <= shape.0[1] * 1.02 && *fastest > 1. && *fastest < 4., "{share} {mean} {fastest}");
        }
    }
}

