//! What a shell shows from any side, checked with rays of its own and not with
//! the numbers that chose it.
use super::*;
use crate::kernel::{compare::Ask, finish::ray::Scene, mesh::{Mesh, Piece, tests::{built, example}}};
use glam::{Affine3A, Quat, Vec3};

/// Everything as one body but for the named materials.
fn cover(set: &Set, apart: &[&str]) -> Cover {
    let whole = set.whole();
    let mut areas = vec![0.; set.materials.len()];
    (0..whole.triangles.len()).for_each(|t| areas[whole.material(t) as usize] += whole.cross(t).length());
    let stays = |m: &String| apart.contains(&glb::plain_name(m));
    let wears = (0..areas.len()).filter(|&k| !stays(&set.materials[k]) && !glb::is_coat(&set.materials[k])).max_by(|&a, &b| areas[a].total_cmp(&areas[b])).unwrap();
    Cover {
        body: set.materials.iter().map(|m| (!stays(m)).then_some(0)).collect(),
        wears: vec![wears as u32],
        fill: set.materials.iter().map(|m| glb::is_coat(m)).collect(),
        glass: vec![false; set.materials.len()],
        hangs: vec![None; set.materials.len()],
    }
}
/// The corners and the sides of a cube, and the corners of a twenty-sided die.
fn ways() -> Vec<Vec3> {
    let mut out = vec![];
    for x in -1..=1 {
        for y in -1..=1 {
            for z in -1..=1 {
                if [x, y, z] != [0; 3] {
                    out.push(Vec3::new(x as f32, y as f32, z as f32).normalize());
                }
            }
        }
    }
    let g = (1. + 5f32.sqrt()) / 2.;
    for (a, b) in [(1., g), (-1., g), (1., -g), (-1., -g)] {
        out.extend([Vec3::new(0., a, b), Vec3::new(a, b, 0.), Vec3::new(b, 0., a)].map(Vec3::normalize));
    }
    out
}
struct Seen {
    /// Rays well within the outline of the detailed mesh, and how many of
    /// them see nothing in the cheap one, or its inner side.
    rays: usize,
    through: usize,
    /// The same next to a place where a near part ends before a far one.
    beside: usize,
    inside: usize,
}
/// `pixels` across the model from corner to corner.
fn look(high: &Mesh, low: &Mesh, closed: impl Fn(u32) -> bool, pixels: usize) -> Seen {
    let scene = |m: &Mesh| Scene::new(&m.triangles.iter().map(|t| t.map(|i| m.positions[i as usize])).collect::<Vec<_>>());
    let (a, b) = (scene(high), scene(low));
    let bounds = high.bounds().unwrap();
    let (middle, size) = (bounds.center().as_vec3(), bounds.size().length() as f32);
    let mut out = Seen { rays: 0, through: 0, beside: 0, inside: 0 };
    for way in ways() {
        let (u, v) = way.any_orthonormal_pair();
        let from = |x: usize, y: usize| middle - way * size + (u * ((x as f32 + 0.5) / pixels as f32 - 0.5) + v * ((y as f32 + 0.5) / pixels as f32 - 0.5)) * size;
        let hit = |s: &Scene, x: usize, y: usize| s.first(from(x, y), way, size * 2., |_, _| true);
        let on: Vec<Option<f32>> = (0..pixels * pixels).map(|i| hit(&a, i % pixels, i / pixels).map(|h| h.distance)).collect();
        let around = |x: usize, y: usize| (y - 2..=y + 2).flat_map(move |y| (x - 2..=x + 2).map(move |x| y * pixels + x));
        // The outline itself may move by two pixels.
        let deep = |x: usize, y: usize| x >= 2 && y >= 2 && x + 2 < pixels && y + 2 < pixels && around(x, y).all(|i| on[i].is_some());
        let even = |x: usize, y: usize| {
            let far = |i: usize| on[i].unwrap_or(f32::INFINITY);
            around(x, y).all(|i| (far(i) - far(y * pixels + x)).abs() < 4. * size / pixels as f32)
        };
        for (x, y) in (0..pixels * pixels).map(|i| (i % pixels, i / pixels)).filter(|&(x, y)| deep(x, y)) {
            out.rays += 1;
            // What keeps a mesh of its own may be open, and is seen from inside
            // only through what stands there. On an edge chance decides which
            // of its two sides a ray meets.
            let met = b.first(from(x, y), way, size * 2., |t, front| front || closed(low.material(t as usize)));
            let turned = met.is_some_and(|h| !h.front && b.first(from(x, y), way, h.distance + size * 1e-4, |_, front| front).is_none());
            match met {
                None if !even(x, y) => out.beside += 1,
                None => out.through += 1,
                Some(_) if turned => out.inside += 1,
                _ => {}
            }
        }
    }
    out
}
/// The shell of each number of triangles is whole from all sides where it
/// takes over, and nearer to the model than what is left of its parts.
fn check(name: &str, set: &Set, apart: &[&str], counts: &[usize]) -> Vec<Level> {
    let cover = cover(set, apart);
    let whole = set.whole();
    let high = compare::High::new(set, &whole).unwrap();
    let mut wrapped = Wrapped::new(set, &cover, counts[0]).unwrap();
    let mut bad = 0;
    let out = counts.iter().map(|&n| {
        let l = wrapped.level(&high, n).unwrap();
        let low = l.set.whole();
        assert!(low.triangles.len() <= n, "{name}: {} of {n}", low.triangles.len());
        low.check().unwrap();
        let seen = look(&whole, &low, |m| cover.body[m as usize].is_some(), (l.report.good_to as usize).clamp(48, 200));
        println!("{name} {n}: good to {}, {} rays, {} through, {} beside, {} inside. {}", l.report.good_to, seen.rays, seen.through, seen.beside, seen.inside, l.report.verdict);
        assert!(seen.rays > 5000);
        bad += seen.through + seen.inside;
        for (p, from) in l.set.pieces.iter().zip(&l.from) {
            assert_eq!(p.mesh.positions.len(), from.len());
        }
        l
    }).collect();
    assert_eq!(bad, 0, "{name}");
    out
}

#[test]
fn a_roof_of_single_tiles_stays_a_roof() {
    let (_, set) = example("cottage");
    let levels = check("cottage", &set, &["glass"], &[8000, 2000]);
    // Panes keep a mesh of their own.
    let glass = set.materials.iter().position(|m| glb::plain_name(m) == "glass").unwrap() as u32;
    for (l, w) in levels.iter().zip(reduce(&set, &[8000, 2000].map(|n| Want { triangles: Some(n), maps: Some(Maps::Fit(true)), ..Want::default() })).unwrap()) {
        assert!(l.set.whole().materials.contains(&glass));
        // The same rays do find the holes of a roof that lost tiles.
        let seen = look(&set.whole(), &w.set.whole(), |_| true, w.report.good_to as usize);
        println!("the parts themselves at {}: good to {}, {} rays, {} through, {} inside", w.report.low.triangles, w.report.good_to, seen.rays, seen.through, seen.inside);
        assert!(seen.through + seen.inside > 100);
    }
    assert!(levels[1].report.good_to > 120);
}
#[test]
fn a_hut_under_straw_is_closed() {
    // The straw is a coat of cards, which only makes the roof thicker.
    let (_, set) = built("hut", r##"
const straw = material("straw", { color: "#b79a55" }), daub = material("daub", { color: "#c9b48a" }), oak = material("oak", { color: "#6b4a2c" })
const walls = part("walls", box(2.4, 1.4, 3).on([0, 0, 0]).cut(box(2.2, 1.6, 2.8).on([0, 0.1, 0])).cut(box(0.8, 1.15, 0.5).on([0, 0, 1.45])), { material: daub })
part("roof", extrude([[-1.6, 0], [1.6, 0], [0, 1.3]], 3.5, { axis: "z" }).move([0, 1.38, 0]), { parent: walls, material: straw, coat: { kind: "straw", length: 0.34 } })
part("bench", box(0.5, 0.4, 1.6).on([-0.8, 0.1, 0]), { parent: walls, material: oak })
"##);
    assert!(set.materials.iter().any(|m| glb::is_coat(m)));
    check("hut", &set, &[], &[2500, 700]);
}
#[test]
fn a_figure_is_closed_and_keeps_its_joints() {
    for name in ["guard", "guinea_pig"] {
        let (_, set) = example(name);
        for l in check(name, &set, &[], &[2500, 800]) {
            let (low, whole) = (l.set.whole(), set.whole());
            assert_eq!(low.weights.len(), low.positions.len());
            assert!(low.weights.iter().all(|w| (w.iter().sum::<f32>() - 1.).abs() < 1e-4));
            // Each place moves with the joints of what it stands for.
            let scene = Scene::new(&whole.triangles.iter().map(|t| t.map(|i| whole.positions[i as usize])).collect::<Vec<_>>());
            for (p, j) in low.positions.iter().zip(&low.joints) {
                let (_, t, _) = scene.closest(*p, f32::INFINITY, |_| true).unwrap();
                assert!(whole.triangles[t as usize].iter().any(|&v| whole.joints[v as usize].contains(&j[0])));
            }
        }
    }
}
/// The set with these joints turned about their heads by degrees around an axis.
fn posed(set: &Set, turns: &[(&str, Vec3, f32)]) -> Set {
    let mut places: Vec<Affine3A> = vec![];
    for j in &set.joints {
        let turn = turns.iter().find(|t| t.0 == j.name).map_or(Quat::IDENTITY, |t| Quat::from_axis_angle(t.1, t.2.to_radians()));
        let head = j.head.as_vec3();
        let own = Affine3A::from_translation(head) * Affine3A::from_quat(turn) * Affine3A::from_translation(-head);
        places.push(j.parent.map_or(Affine3A::IDENTITY, |p| places[p]) * own);
    }
    let mut mesh = set.whole();
    for v in 0..mesh.positions.len() {
        let at = mesh.positions[v];
        mesh.positions[v] = (0..4).map(|k| places[mesh.joints[v][k] as usize].transform_point3(at) * mesh.weights[v][k]).sum();
    }
    (mesh.joints, mesh.weights) = (vec![], vec![]);
    Set { pieces: vec![Piece { mesh, ..Piece::default() }], materials: set.materials.clone(), joints: vec![] }
}
#[test]
fn a_shell_bends_with_the_figure() {
    let (_, set) = example("guard");
    let cover = cover(&set, &[]);
    let whole = set.whole();
    let l = Wrapped::new(&set, &cover, 1500).unwrap().level(&compare::High::new(&set, &whole).unwrap(), 1500).unwrap();
    let turns = [("thigh_left", Vec3::X, -50.), ("shin_left", Vec3::X, 60.), ("arm_right", Vec3::Z, -60.), ("forearm_right", Vec3::X, -70.), ("head", Vec3::Y, 40.)];
    assert!(turns.iter().all(|t| set.joints.iter().any(|j| j.name == t.0)));
    let (high, low) = (posed(&set, &turns), posed(&l.set, &turns));
    let all = high.whole();
    let report = compare::High::new(&high, &all).unwrap().compare(&low, &Ask { baked: true, ..Ask::default() }).unwrap();
    println!("at rest {} posed {}", l.report.verdict, report.verdict);
    let seen = look(&all, &low.whole(), |_| true, l.report.good_to as usize);
    println!("{} rays, {} through, {} beside, {} inside", seen.rays, seen.through, seen.beside, seen.inside);
    // Where a limb bends, the skin may fold over a little.
    assert!(seen.through == 0 && seen.inside * 100 < seen.rays);
    // The arm does not hang on the side of the chest.
    assert!(f64::from(report.good_to) > 0.7 * f64::from(l.report.good_to));
}
#[test]
fn the_same_model_gives_the_same_shell() {
    let (_, set) = example("duck");
    let cover = cover(&set, &[]);
    let whole = set.whole();
    let high = compare::High::new(&set, &whole).unwrap();
    let one = || Wrapped::new(&set, &cover, 1000).unwrap().level(&high, 1000).unwrap();
    let (a, b) = (one(), one());
    assert_eq!((a.set.whole(), a.from, a.report), (b.set.whole(), b.from, b.report));
}
