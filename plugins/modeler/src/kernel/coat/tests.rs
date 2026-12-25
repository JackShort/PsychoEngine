//! What a coat promises, measured on whole models.
use super::*;
use crate::kernel::{check::body::Body, eval, glb, levels, mesh::Set, model::Model, organic::skin::pose, recipe};
use glam::DQuat;
use std::collections::BTreeMap;

const ALL: [&str; 7] = ["feathers", "down", "fur", "scales", "shingles", "leaves", "straw"];
const EGG: &str = "const m = material(\"m\", { color: \"#a9793f\" })\nconst egg = ellipsoid(0.22, 0.34, 0.2).at([0, 0.2, 0]).paint(m)\n";

fn built(text: &str) -> Model {
    eval::evaluate(&recipe::run(text, &Default::default()).unwrap(), &mut Default::default()).unwrap().0
}
fn egg(coat: &str) -> Model {
    built(&format!("{EGG}part(\"egg\", egg, {{ coat: {coat} }})"))
}
fn fault(coat: &str) -> Box<Fault> {
    let text = format!("{EGG}part(\"egg\", egg, {{ coat: {coat} }})");
    match recipe::run(&text, &Default::default()) {
        Err(e) => e,
        Ok(doc) => match eval::evaluate(&doc, &mut Default::default()) {
            Err(e) => e,
            Ok(_) => panic!("{coat} builds"),
        },
    }
}
fn pelt(m: &Model) -> &Pelt {
    &m.parts[0].pelts[0]
}

/// Every kind sits on the skin with its outside out.
#[test]
fn no_piece_floats_or_stands_inside_out() {
    for kind in ALL {
        let m = egg(&format!("\"{kind}\""));
        let (p, solid) = (pelt(&m), &m.parts[0].solid);
        let body = Body::new(solid);
        assert!(p.pieces() > 100, "{kind}: {}", p.pieces());
        let n = p.blade.points.len();
        let (mut far, mut wrong, mut deep) = (0f64, 0, 0);
        for (i, r) in p.roots.iter().enumerate() {
            let place = r.mix(solid.corners(r.triangle as usize));
            let ends = p.blade.points.iter().zip(&p.points[i * n..]).filter(|(b, _)| b.along <= 0.);
            far = ends.map(|(_, q)| q.distance(place)).fold(far, |a, d| a.max(d - p.size[1] * 0.75));
            // The first triangle of a blade is part of its upper side.
            let [a, b, c] = p.blade.triangles[0].map(|v| p.points[i * n + v as usize]);
            wrong += usize::from((b - a).cross(c - a).dot(solid.normal(r.triangle as usize)) <= 0.);
        }
        // The outer half of a piece never dives under the skin.
        for (v, q) in p.points.iter().enumerate().filter(|(v, _)| p.blade.points[v % n].along >= 0.5 && p.blade.points[v % n].up >= -0.03) {
            let signed = body.nearest(*q, 1.).unwrap().signed;
            deep += usize::from(signed < -0.02 * p.size[0]);
            assert!(signed < 1.1 * p.size[0], "{kind}: point {v} is {signed} m away");
        }
        assert!(far < 0.1 * p.size[0], "{kind}: a root is {far} m off");
        assert_eq!(wrong, 0, "{kind}");
        assert!(deep * 100 < p.points.len(), "{kind}: {deep} of {} points are in the body", p.points.len());
    }
}

#[test]
fn a_coat_is_the_same_every_time_and_colours_move_nothing() {
    for kind in ["feathers", "scales"] {
        let coat = format!("{{ kind: \"{kind}\", length: 0.03 }}");
        let bytes = |m: &Model| glb::write(m).unwrap();
        let (a, b) = (egg(&coat), egg(&coat));
        assert_eq!(blake3::hash(&bytes(&a)), blake3::hash(&bytes(&b)), "{kind}");
        let red = egg(&format!("{{ kind: \"{kind}\", length: 0.03, color: \"#ff0000\", tip: \"#ffffff\" }}"));
        assert!(pelt(&a).points == pelt(&red).points && pelt(&a).under == pelt(&red).under);
        assert_ne!(a.parts[0].digest, red.parts[0].digest);
        assert_ne!(pelt(&a).points, pelt(&egg(&format!("{{ kind: \"{kind}\", length: 0.03, seed: 2 }}"))).points);
    }
    // The same session, with only the colour changed.
    let mut cache = Default::default();
    let mut run = |c: &str| {
        let doc = recipe::run(&format!("{EGG}part(\"egg\", egg, {{ coat: {{ kind: \"fur\", color: \"{c}\" }} }})"), &Default::default()).unwrap();
        eval::evaluate(&doc, &mut cache).unwrap().0
    };
    let (a, b) = (run("#ff0000"), run("#00ff00"));
    assert_eq!(pelt(&b).coat.color.as_deref(), Some("#00ff00"));
    assert_eq!(pelt(&a).points, pelt(&b).points);
}

/// What the coat adds is its own triangles, and nothing else hears of it.
#[test]
fn colliders_weight_and_size_come_from_the_body_alone() {
    let (bare, worn) = (built(&format!("{EGG}part(\"egg\", egg)")), egg("{ kind: \"feathers\", length: 0.02, triangles: 26000 }"));
    let p = pelt(&worn);
    assert!(p.pieces() >= 3000, "{}", p.pieces());
    assert_eq!(p.triangles(), p.pieces() * 8);
    assert_eq!(worn.triangles(), bare.triangles() + p.triangles());
    assert_eq!(bare.parts[0].solid, worn.parts[0].solid);
    assert_eq!(bare.bounds(), worn.bounds());
    let info = |m: &Model| glb::metadata(m)["parts"][0]["colliders"].clone();
    assert_eq!(info(&bare), info(&worn));
    assert_eq!(crate::kernel::weight::shares(&bare, 0), crate::kernel::weight::shares(&worn, 0));
    // The file has the same count.
    let set = Set::of(&worn, &glb::dressing(&worn, "")).unwrap();
    assert_eq!(set.triangles(), worn.triangles());
    let wrong: Vec<_> = glb::validate(&glb::write(&worn).unwrap()).into_iter().filter(|i| i.severity == glb::Severity::Error).collect();
    assert!(wrong.is_empty(), "{:?}", &wrong[..wrong.len().min(3)]);
}

#[test]
fn bare_places_stay_bare_and_on_keeps_to_its_place() {
    let eye = DVec3::new(0., 0.25, -0.1);
    let hole = egg("{ kind: \"fur\", bare: sphere(0.03).at([0, 0.25, -0.1]) }");
    let near = |m: &Model| {
        let s = &m.parts[0].solid;
        pelt(m).roots.iter().filter(|r| r.mix(s.corners(r.triangle as usize)).distance(eye) < 0.0295).count()
    };
    assert_eq!(near(&hole), 0);
    let patch = egg("{ kind: \"fur\", on: [sphere(0.03).at([0, 0.25, -0.1])] }");
    assert!(near(&patch) as f64 > 0.95 * pelt(&patch).pieces() as f64, "{} of {}", near(&patch), pelt(&patch).pieces());
    let top = built("part(\"b\", box(1, 0.2, 1), { coat: { kind: \"straw\", on: \"top\", flow: \"back\" } })");
    let s = &top.parts[0].solid;
    assert!(pelt(&top).roots.iter().all(|r| s.normal(r.triangle as usize).y > 0.99));
}

#[test]
fn pieces_point_where_the_recipe_says() {
    let along = |shape: &str, coat: &str, way: DVec3| {
        let m = built(&format!("{EGG}part(\"egg\", {shape}, {{ coat: {coat} }})"));
        let p = pelt(&m);
        let n = p.blade.points.len();
        let s = &m.parts[0].solid;
        // Where the direction lies in the surface it is followed.
        let list: Vec<f64> = (0..p.pieces()).filter_map(|i| {
            let r = &p.roots[i];
            let normal = s.normal(r.triangle as usize);
            let flat = way - normal * way.dot(normal);
            (flat.length() > 0.8).then(|| {
                let end = |e: f64| p.points[i * n..(i + 1) * n].iter().zip(&p.blade.points).filter(|(_, b)| (b.along - e).abs() < 1e-9).map(|(q, _)| *q).sum::<DVec3>();
                let d = end(1.) - end(0.);
                (d - normal * d.dot(normal)).normalize().dot(flat.normalize())
            })
        }).collect();
        list.iter().sum::<f64>() / list.len() as f64
    };
    assert!(along("egg", "{ kind: \"fur\", flow: \"down\" }", DVec3::NEG_Y) > 0.95);
    assert!(along("egg", "{ kind: \"fur\", flow: [1, 0, 0] }", DVec3::X) > 0.95);
    assert!(along("egg", "{ kind: \"fur\", flow: [{ along: [[0, 0.1, -0.1], [0, 0.3, -0.1]] }] }", DVec3::Y) > 0.95);
    // An arm that hangs at a slant.
    let hangs = along("limb([[0, 0.6, 0], [0.3, 0.2, 0]], [0.04, 0.03]).paint(m)", "{ kind: \"fur\", length: 0.02, flow: \"along\" }", DVec3::new(0.6, -0.8, 0.));
    assert!(hangs > 0.95, "{hangs}");
}

/// A crown has as much cover as any other place.
#[test]
fn a_parting_shows_no_skin() {
    for kind in ["feathers", "fur", "scales", "leaves"] {
        let m = egg(&format!("{{ kind: \"{kind}\", flow: \"down\" }}"));
        let p = pelt(&m);
        let rows: Vec<[DVec3; 3]> = p.corners().map(|t| t.map(|v| p.points[v as usize])).collect();
        // Straight down onto the top.
        let covered = |x: f64, z: f64| rows.iter().any(|[a, b, c]| {
            let side = |p: DVec3, q: DVec3| (q.x - p.x) * (z - p.z) - (q.z - p.z) * (x - p.x);
            let s = [side(*a, *b), side(*b, *c), side(*c, *a)];
            a.y > 0.3 && (s.iter().all(|s| *s >= 0.) || s.iter().all(|s| *s <= 0.))
        });
        let open = (0..400).filter(|i| !covered((i % 20) as f64 * 0.003 - 0.0285, (i / 20) as f64 * 0.003 - 0.0285)).count();
        assert!(open <= 8, "{kind}: {open} of 400 places on the crown are bald");
    }
}

const NECK: &str = "const m = material(\"m\", { color: \"#caa060\" })
const bird = blend([ellipsoid(0.2, 0.2, 0.3).at([0, 0.2, 0]), limb([[0, 0.24, -0.08], [0, 0.4, -0.12]], [0.05, 0.04]), sphere(0.06).at([0, 0.43, -0.13])], 0.05).paint(m)
rig([{ name: \"body\", head: [0, 0.2, 0.1], tail: [0, 0.25, -0.08] }, { name: \"neck\", parent: \"body\", tail: [0, 0.38, -0.12] }, { name: \"head\", parent: \"neck\", tail: [0, 0.46, -0.13] }])
part(\"bird\", bird, { coat: \"feathers\" })";

/// Bent at the neck, each piece stays where it grew.
#[test]
fn pieces_go_with_the_skin() {
    let rest = built(NECK);
    let bent = pose(&rest, &BTreeMap::from([("neck".to_owned(), DQuat::from_rotation_x(60f64.to_radians()))]));
    let (a, b) = (pelt(&rest), pelt(&bent));
    let n = a.blade.points.len();
    let (old, new) = (Body::new(&rest.parts[0].solid), Body::new(&bent.parts[0].solid));
    let (mut root, mut tip, mut moved) = (0f64, 0f64, 0f64);
    for i in 0..a.pieces() {
        let place = b.roots[i].mix(bent.parts[0].solid.corners(b.roots[i].triangle as usize));
        let was = a.roots[i].mix(rest.parts[0].solid.corners(a.roots[i].triangle as usize));
        moved = moved.max(place.distance(was));
        for v in (0..n).filter(|&v| a.blade.points[v].along <= 0.) {
            root = root.max(b.points[i * n + v].distance(place) - a.points[i * n + v].distance(was));
        }
        for v in i * n..(i + 1) * n {
            let off = |body: &Body, p: DVec3| body.nearest(p, 1.).unwrap().signed;
            tip = tip.max(off(&new, b.points[v]) - off(&old, a.points[v]));
        }
    }
    println!("roots off by {root} m, tips further out by {tip} m, moved by {moved} m, pieces {} long", a.size[0]);
    assert!(moved > 0.1);
    assert!(root < 0.002, "{root}");
    assert!(tip < 0.35 * a.size[0], "{tip} of {}", a.size[0]);
    // The file has the same weights at every corner of a piece.
    let set = Set::of(&rest, &glb::dressing(&rest, "")).unwrap();
    let mesh = &set.pieces[0].mesh;
    let coat = set.materials.iter().position(|m| glb::is_coat(m)).unwrap() as u32;
    let whole = (0..mesh.triangles.len()).filter(|&t| mesh.material(t) == coat).all(|t| {
        let [x, y, z] = mesh.triangles[t].map(|v| (mesh.joints[v as usize], mesh.weights[v as usize]));
        x == y && y == z
    });
    assert!(whole);
}

/// Fewer and wider pieces, some of those before, and in the end none.
#[test]
fn levels_thin_a_coat_out_and_then_drop_it() {
    let m = egg("\"fur\"");
    let set = Set::of(&m, &glb::dressing(&m, "")).unwrap();
    let whole = set.triangles();
    let want = |n: usize| levels::Want { triangles: Some(n), ..Default::default() };
    let made = levels::reduce(&set, &[want(whole / 2), want(whole / 3), want(300)]).unwrap();
    let coat = set.materials.iter().position(|m| glb::is_coat(m)).unwrap() as u32;
    let count = |s: &Set| s.pieces[0].mesh.materials.iter().filter(|&&m| m == coat).count();
    let counts: Vec<usize> = made.iter().map(|l| count(&l.set)).collect();
    println!("{whole} triangles, coats {counts:?}, good to {:?}", made.iter().map(|l| l.report.good_to).collect::<Vec<_>>());
    assert!(counts[0] > counts[1] && counts[1] > 0 && counts[2] == 0, "{counts:?}");
    for (l, most) in made.iter().zip([whole / 2, whole / 3, 300]) {
        assert!(l.set.triangles() <= most, "{} of {most}", l.set.triangles());
        assert_eq!(l.from[0].len(), l.set.pieces[0].mesh.positions.len());
        l.set.pieces[0].mesh.check().unwrap();
        // Whole pieces of four triangles.
        assert_eq!(count(&l.set) % 4, 0);
    }
    let area = |s: &Set| {
        let m = &s.pieces[0].mesh;
        (0..m.triangles.len()).filter(|&t| m.material(t) == coat).map(|t| { let [a, b, c] = m.corners(t); (b - a).cross(c - a).length() / 2. }).sum::<f64>()
    };
    assert!(area(&made[1].set) > 0.45 * area(&set), "{} of {}", area(&made[1].set), area(&set));
}

/// Without its coat a model has the same colour from afar.
#[test]
fn a_coat_has_the_colour_of_the_paint_below() {
    for kind in ["feathers", "down", "fur", "scales"] {
        let m = egg(&format!("\"{kind}\""));
        let t = tints(&m, 0, pelt(&m), Reader::Exact);
        let p = pelt(&m);
        let mean = p.blade.picture.map_or(1., |k| Picture::of(k).mean(Reader::Exact));
        // The outer half is what shows.
        let n = p.blade.points.len();
        let shown: Vec<glam::Vec3> = t.colors.iter().enumerate().filter(|(v, _)| p.blade.points[v % n].along >= 0.5).map(|(_, c)| *c * mean).collect();
        let sum = shown.iter().sum::<glam::Vec3>() / shown.len() as f32;
        let paint = crate::kernel::preview::material::Look::of(&m.materials[0]).color;
        assert!((sum / paint - 1.).abs().max_element() < 0.12, "{kind}: {sum} on {paint}");
    }
}

/// In the baked image the paint of another part may lie right beside.
#[test]
fn no_piece_takes_the_colour_of_another_part() {
    let text = "const w = material(\"w\", { color: \"#3f8f5a\", wear: 0, dirt: 0 })
const r = material(\"r\", { color: \"#e06010\", wear: 0, dirt: 0 })
part(\"egg\", ellipsoid(0.22, 0.34, 0.2).at([0, 0.2, 0]).paint(w), { coat: { kind: \"feathers\", vary: 0 } })
range(12).forEach((i) => part(`foot_${i}`, ellipsoid(0.03, 0.01, 0.06).at([i * 0.04, 0.005, 0.2]).paint(r)))";
    let doc = recipe::run(text, &Default::default()).unwrap();
    let mut m = eval::evaluate(&doc, &mut Default::default()).unwrap().0;
    crate::kernel::finish::finish(&mut m, &doc.finish, &Default::default(), &mut Default::default()).unwrap();
    let shares: Vec<f32> = tints(&m, 0, pelt(&m), Reader::Exact).colors.iter().map(|c| c.x / c.y).collect();
    let (least, most) = shares.iter().fold((f32::MAX, 0f32), |a, &x| (a.0.min(x), a.1.max(x)));
    // The other paint has 7 times as much red as green.
    assert!(most < 0.25, "red against green runs from {least} to {most}");
}

#[test]
fn a_shape_of_the_recipe_makes_a_coat() {
    let m = built(&format!("{EGG}const stud = material(\"stud\", \"brass\")\npart(\"egg\", egg, {{ coat: {{ piece: box(0.01, 0.004, 0.02).paint(stud), cover: 1 }} }})"));
    let p = pelt(&m);
    assert_eq!(p.triangles(), p.pieces() * 12);
    assert!((p.size[0] - 0.02).abs() < 1e-9 && (p.size[1] - 0.01).abs() < 1e-9);
    let t = tints(&m, 0, p, Reader::Exact);
    assert!(t.metal > 0.5);
}

#[test]
fn mistakes_are_explained() {
    for (coat, code) in [
        ("\"feather\"", "unknown_value"),
        ("{ length: 0.02 }", "missing_argument"),
        ("{ kind: \"fur\", lenght: 0.02 }", "unknown_option"),
        ("{ kind: \"fur\", length: 0.002 }", "coat_budget"),
        ("{ kind: \"fur\", bare: \"nose\" }", "unknown_surface"),
        ("{ kind: \"fur\", on: sphere(0.01).at([5, 0, 0]) }", "coat_nowhere"),
        ("{ kind: \"fur\", flow: \"backwards\" }", "unknown_value"),
    ] {
        let e = fault(coat);
        assert_eq!(e.code, code, "{coat}: {e:?}");
        assert!(!e.fix.is_empty(), "{coat} has no fix");
    }
}

/// A gable roof: the ridge has a row of its own, the edges are clean and no
/// strip stays bare.
#[test]
fn a_roof_ends_at_its_edges_and_has_a_ridge() {
    use glam::DVec3;
    for (kind, length, width, limits) in [("shingles", 0.34, 0.17, [0.2, 0.1, 0.15]), ("straw", 0.45, 0.14, [0.25, 0.2, 0.3])] {
        let roof = "extrude([[-1.25, 0], [1.25, 0], [0, 1]], 2.8, { axis: \"z\" }).at([0, 0.5, 0]).paint(m)";
        let m = built(&format!("const m = material(\"m\", {{ color: \"#8a6a4c\" }})\npart(\"egg\", {roof}, {{ coat: {{ kind: \"{kind}\", length: {length}, width: {width} }} }})"));
        let (p, b) = (pelt(&m), m.parts[0].solid.bounds().unwrap());
        let out = DVec3::new(1., 1.25, 0.).normalize();
        let top = DVec3::new(0., b.max.y, 0.);
        let mut over = [0f64; 3];
        for q in &p.points {
            let above = (DVec3::new(q.x.abs(), q.y, q.z) - top).dot(out);
            for (w, o) in over.iter_mut().zip([above, q.z.abs() - b.max.z, b.min.y - q.y]) { *w = w.max(o / length); }
        }
        println!("{kind}: {} pieces, {:.3} lengths above, {:.3} beside and {:.3} below", p.pieces(), over[0], over[1], over[2]);
        assert!(over.iter().zip(limits).all(|(o, l)| *o < l), "{kind}: {over:?}");
        // From above and from either side something always lies in the way.
        let lies = |from: DVec3, way: DVec3| p.corners().any(|t| {
            let [a, b, c] = t.map(|v| p.points[v as usize] - from);
            let s = [a.cross(b), b.cross(c), c.cross(a)].map(|x| x.dot(way));
            let n = (b - a).cross(c - a);
            (s.iter().all(|x| *x >= 0.) || s.iter().all(|x| *x <= 0.)) && n.dot(way) != 0. && a.dot(n) / n.dot(way) > -0.01 * length
        });
        let mut bare = 0;
        for i in 0..40 {
            let z = -1.39 + 2.78 * f64::from(i) / 39.;
            assert!(lies(top + DVec3::Z * z, DVec3::Y), "{kind}: the ridge is open at {z}");
            for k in 0..25 {
                let down = (f64::from(k) + 0.5) / 25.;
                bare += usize::from(!lies(DVec3::new(1.25 * down, b.max.y - down, z), out));
            }
        }
        assert!(bare < 10, "{kind}: {bare} of 1000 places are bare");
        // Nothing hangs below, where nobody named it.
        assert!(p.roots.iter().all(|r| m.parts[0].solid.normal(r.triangle as usize).y > -0.9));
    }
}
