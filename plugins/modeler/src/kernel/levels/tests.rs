use super::*;
use crate::kernel::{
    check::fixtures::{block, rod},
    finish::ray::Scene,
    mesh::{Raw, tests::example},
    solid::Solid,
};
use glam::DAffine3;
use serde_json::{Value, json};

fn set(parts: Vec<(&str, Value)>, materials: &[&str]) -> Set {
    let piece = |(name, raw): (&str, Value)| Piece { name: name.into(), place: DAffine3::IDENTITY, mesh: Raw::read(&raw).unwrap().mesh };
    Set { pieces: parts.into_iter().map(piece).collect(), materials: materials.iter().map(|m| (*m).into()).collect(), joints: vec![] }
}
fn raw(s: &Solid) -> Value {
    json!({"positions": s.points.iter().map(|p| p.to_array()).collect::<Vec<_>>(), "triangles": s.triangles})
}
fn budget(n: usize) -> Want {
    Want { triangles: Some(n), error: None, maps: None, shell: None }
}
/// A sheet of 40 by 40 cells, two metres wide, that bulges by `height`. The
/// texture runs straight over it, and the material changes at x = 0.
fn sheet(height: f64) -> Value {
    let n = 40;
    let at = |i: usize| i as f64 / n as f64 * 2. - 1.;
    let (mut p, mut uv, mut colors, mut t, mut m) = (vec![], vec![], vec![], vec![], vec![]);
    for j in 0..=n {
        for i in 0..=n {
            let (x, z) = (at(i), at(j));
            p.push([x, height * (1. - x * x) * (1. - z * z), z]);
            uv.push([x * 0.5 + 0.5, z * 0.5 + 0.5]);
            colors.push([x * 0.5 + 0.5, 0.2, 0.7, 1.]);
            if i < n && j < n {
                let a = j * (n + 1) + i;
                t.extend([[a, a + n + 1, a + 1], [a + 1, a + n + 1, a + n + 2]]);
                m.extend([usize::from(x >= -1e-9); 2]);
            }
        }
    }
    json!({"positions": p, "uv": uv, "colors": colors, "triangles": t, "materials": m})
}

#[test]
fn a_flat_sheet_keeps_its_rim_its_border_and_its_values_with_few_triangles() {
    let high = set(vec![("sheet", sheet(0.))], &["grass", "sand"]);
    let low = &reduce(&high, &[budget(10)]).unwrap()[0];
    let mesh = &low.set.pieces[0].mesh;
    assert!(mesh.triangles.len() <= 10, "{}", mesh.triangles.len());
    assert!(low.report.surface.hausdorff < 1e-4, "{:?}", low.report.surface);
    for (t, c) in mesh.triangles.iter().zip(&mesh.materials) {
        for &v in t {
            let (p, v) = (mesh.positions[v as usize], v as usize);
            assert!(if *c == 0 { p.x < 1e-4 } else { p.x > -1e-4 }, "material {c} reaches {p}");
            let want = p.x * 0.5 + 0.5;
            assert!((mesh.uvs[0].at[v].x - want).abs() < 1e-3 && (mesh.colors[v][0] - want).abs() < 4e-3, "{p} has {:?} {:?}", mesh.uvs[0].at[v], mesh.colors[v]);
        }
    }
    for m in [0, 1] {
        let area: f64 = (0..mesh.triangles.len()).filter(|&t| mesh.materials[t] == m).map(|t| mesh.cross(t).length() / 2.).sum();
        assert!((area - 2.).abs() < 1e-3, "material {m} covers {area}");
    }
}

#[test]
fn no_place_is_further_off_than_a_level_allows() {
    let high = set(vec![("sheet", sheet(0.5))], &["grass", "sand"]);
    let wants = [0.002, 0.02].map(|e| Want { triangles: None, error: Some(e), maps: None, shell: None });
    let levels = reduce(&high, &wants).unwrap();
    for (l, w) in levels.iter().zip(&wants) {
        let other = compare::compare(&high, &l.set, &Ask { samples: 60_000, seed: 77, ..Ask::default() }).unwrap();
        assert!(other.surface.hausdorff <= w.error.unwrap() * 1.05, "{:?} for {w:?}", other.surface);
    }
    let count: Vec<usize> = levels.iter().map(|l| l.set.triangles()).collect();
    assert!(count[0] < 1600 && count[1] < 160 && count[1] > 8, "{count:?}");
    // Whichever is met first.
    let both = reduce(&high, &[Want { triangles: Some(1000), error: Some(0.02), maps: None, shell: None }]).unwrap();
    assert!((990..=1000).contains(&both[0].set.triangles()), "{}", both[0].set.triangles());
}

#[test]
fn a_skinned_model_stays_closed_and_keeps_its_skin() {
    // Without its feathers, which are open sheets.
    let (mut duck, _) = example("duck");
    duck.parts.iter_mut().for_each(|p| p.pelts.clear());
    let high = Set::of(&duck, &crate::kernel::glb::dressing(&duck, "duck")).unwrap();
    let n = high.triangles();
    let levels = reduce(&high, &[budget(n / 4), budget(n / 20)]).unwrap();
    for (l, (most, shrink)) in levels.iter().zip([(n / 4, 0.01), (n / 20, 0.035)]) {
        assert!(l.set.triangles() <= most && !l.least);
        assert_eq!(l.report.low.open_edges, 0);
        let volume = |s: &Set| s.pieces.iter().map(|p| p.mesh.volume()).sum::<f64>();
        assert!((volume(&l.set) / volume(&high) - 1.).abs() < shrink, "{}", volume(&l.set) / volume(&high));
        for ((p, old), from) in l.set.pieces.iter().zip(&high.pieces).zip(&l.from) {
            p.mesh.check().unwrap();
            assert_eq!(from.len(), p.mesh.positions.len());
            assert!(from.iter().all(|&v| (v as usize) < old.mesh.positions.len()));
            for w in &p.mesh.weights {
                assert!((w.iter().sum::<f32>() - 1.).abs() < 1e-4 && w.is_sorted_by(|a, b| a >= b), "{w:?}");
            }
        }
        assert!(l.report.skin.unwrap() < 0.1, "{:?}", l.report.skin);
    }
    assert!(levels[0].report.good_to > levels[1].report.good_to);
}

#[test]
fn hard_edges_stay_hard_and_thin_parts_stay() {
    // A drum with 48 sides has two hard rims, and the mast is 2 cm thick.
    let (drum, mast) = (rod(0.5, 1., 48, [0.; 3]), rod(0.01, 2., 48, [0., 1.5, 0.]));
    let high = set(vec![("drum", raw(&drum)), ("mast", raw(&mast))], &["steel"]);
    let low = &reduce(&high, &[budget(80)]).unwrap()[0];
    assert!(low.report.surface.hausdorff < 0.03, "{:?}", low.report.surface.worst);
    assert!(low.report.outline.off < 0.03, "{:?}", low.report.outline);
    let top = low.set.pieces[0].mesh.normals.iter().filter(|n| n.y > 0.99).count();
    assert!(top >= 6, "the lid of the drum lost its flat normals");
}

#[test]
fn every_piece_and_material_keeps_a_triangle() {
    let parts = (0..12).map(|i| ("block", raw(&block([0.1; 3], [f64::from(i) * 0.3, 0., 0.])))).collect();
    let low = &reduce(&set(parts, &["steel"]), &[budget(4)]).unwrap()[0];
    assert!(low.least);
    assert!(low.set.pieces.iter().all(|p| !p.mesh.is_empty()));
}

#[test]
fn two_runs_give_the_same_level() {
    let (_, high) = example("crate");
    let run = || reduce(&high, &[budget(1000)]).unwrap().remove(0).set.pieces.into_iter().map(|p| p.mesh).collect::<Vec<_>>();
    assert_eq!(run(), run());
}

#[test]
fn mistakes_in_the_levels_are_explained() {
    let one = set(vec![("block", raw(&block([1.; 3], [0.; 3])))], &["steel"]);
    let e = |x: f64| Want { triangles: None, error: Some(x), maps: None, shell: None };
    for (wants, code) in [
        (vec![], "levels_count"),
        (vec![Want::default()], "levels_open"),
        (vec![budget(2)], "levels_triangles"),
        (vec![budget(500)], "levels_order"),
        (vec![e(-1.)], "levels_error"),
        (vec![e(0.1), e(0.01)], "levels_order"),
    ] {
        let fault = reduce(&one, &wants).unwrap_err();
        assert_eq!(fault.code, code, "{fault:?}");
        assert!(!fault.fix.is_empty(), "{code}");
    }
}

#[test]
fn a_colour_goes_later_than_a_bump_of_the_same_shape() {
    // Four plates, 5 mm proud of a block. Two of them are lamps.
    let plate = |x: f64| raw(&block([0.2, 0.2, 0.02], [x, 0., -0.495]));
    let mut high = set(vec![("lamp", plate(-0.6)), ("lamp", plate(-0.2)), ("plate", plate(0.2)), ("plate", plate(0.6)), ("body", raw(&block([2., 1., 1.], [0.; 3])))], &["steel", "light"]);
    high.pieces[..2].iter_mut().for_each(|p| p.mesh.materials = vec![1; 12]);
    let whole = Set { pieces: vec![Piece { name: "van".into(), place: DAffine3::IDENTITY, mesh: high.whole() }], ..high.clone() };
    let low = &reduce(&whole, &[budget(36)]).unwrap()[0];
    let mesh = &low.set.pieces[0].mesh;
    let light: f64 = (0..mesh.triangles.len()).filter(|&t| mesh.material(t) == 1).map(|t| mesh.cross(t).z.min(0.) / -2.).sum();
    assert!((light - 0.08).abs() < 0.004 && low.report.materials.off < 0.01, "{light} {}", low.report.verdict);
}

#[test]
fn a_seam_that_rounding_left_open_does_not_tear() {
    // A ball the way many files have it: the last column is the first one
    // again, and both it and the poles are off by a rounding error.
    let (rows, columns) = (16u32, 32u32);
    let (mut points, mut uv, mut triangles) = (vec![], vec![], vec![]);
    for r in 0..=rows {
        for c in 0..=columns {
            let (v, u) = (f64::from(r) / f64::from(rows), f64::from(c) / f64::from(columns));
            let (a, b) = ((v * std::f64::consts::PI) as f32, (u * std::f64::consts::TAU) as f32);
            points.push([0.5 * a.sin() * b.cos(), 0.5 * a.cos(), -0.5 * a.sin() * b.sin()]);
            uv.push([u, v]);
            if r < rows && c < columns {
                let i = r * (columns + 1) + c;
                if r + 1 < rows {
                    triangles.push([i, i + columns + 1, i + columns + 2]);
                }
                if r > 0 {
                    triangles.push([i, i + columns + 2, i + 1]);
                }
            }
        }
    }
    let ball = set(vec![("ball", json!({"positions": points, "uv": uv, "triangles": triangles, "crease": 60}))], &["skin"]);
    assert!(ball.pieces[0].mesh.topology().open() > 0);
    let r = &reduce(&ball, &[budget(100)]).unwrap()[0].report;
    assert_eq!((r.high.open_edges, r.low.open_edges, r.materials.inside_out), (0, 0, 0.));
    // Flat triangles this large are 2 to 3 cm off a ball of a metre.
    assert!(r.low.triangles <= 100 && r.surface.hausdorff < 0.04, "{}", r.verdict);
}

/// A long triangle may cut across a bay of its island in the texture, and then
/// shows a spot in the colours of another one.
#[test]
fn a_coarse_level_shows_no_colours_from_elsewhere() {
    let mut worst = 0f64;
    for name in ["duck", "guinea_pig"] {
        let (mut model, _) = example(name);
        model.parts.iter_mut().for_each(|p| p.pelts.clear());
        let high = Set::of(&model, &crate::kernel::glb::dressing(&model, name)).unwrap();
        let whole = high.whole();
        let charts = charts::Charts::new(&whole).unwrap();
        let mut first = vec![0; whole.positions.len()];
        whole.triangles.iter().zip(0..).for_each(|(t, i)| t.iter().for_each(|&v| first[v as usize] = i));
        for l in reduce(&high, &[budget(4000), budget(1000)]).unwrap() {
            let (mut all, mut off, mut start) = (0., 0., 0);
            for ((low, from), own) in l.set.pieces.iter().zip(&l.from).zip(&high.pieces) {
                for (t, c) in low.mesh.triangles.iter().enumerate() {
                    let area = low.mesh.cross(t).length() / 2.;
                    all += area;
                    off += area * charts.stray(first[start + from[c[0] as usize] as usize], c.map(|v| low.mesh.uvs[0].at[v as usize].as_dvec2()));
                }
                start += own.mesh.positions.len();
            }
            println!("{name} with {} triangles: {:.4}% shows another place, good to {} px, off by {:.4} m", l.set.triangles(), 100. * off / all, l.report.good_to, l.report.surface.hausdorff);
            worst = worst.max(off / all);
        }
    }
    assert!(worst < 0.001, "{worst}");
}

/// Thin parts fold and lose their thickness when little is left of them.
#[test]
fn light_falls_on_the_side_that_shows() {
    // Triangles with a corner whose normal points to their back, and those
    // with another at the same place that faces the other way, where chance
    // decides which of the two shows.
    let faults = |s: &Set| {
        let m = s.whole();
        let corners: Vec<_> = m.triangles.iter().map(|t| t.map(|i| m.positions[i as usize])).collect();
        let faces: Vec<_> = (0..corners.len()).map(|t| m.cross(t).normalize_or_zero()).collect();
        let scene = Scene::new(&corners);
        let wrong = |&t: &usize| m.triangles[t].iter().any(|&i| m.normals[i as usize].as_dvec3().dot(faces[t]) < 0.);
        let double = |&t: &usize| scene.closest(corners[t].iter().sum::<glam::Vec3>() / 3., 2e-5, |o| faces[t].dot(faces[o as usize]) < -0.9).is_some();
        [(0..corners.len()).filter(wrong).count(), (0..corners.len()).filter(double).count()]
    };
    for (name, part) in [("pickup", 12), ("duck", 40)] {
        // Without its feathers, which are open sheets.
        let (mut model, _) = example(name);
        model.parts.iter_mut().for_each(|p| p.pelts.clear());
        let high = Set::of(&model, &crate::kernel::glb::dressing(&model, name)).unwrap();
        assert_eq!(faults(&high), [0, 0]);
        let low = &reduce(&high, &[budget(high.triangles() / part)]).unwrap()[0].set;
        let [wrong, double] = faults(low);
        assert!(wrong == 0 && double <= 2, "{name}: {wrong} and {double} of {}", low.triangles());
    }
}

#[test]
fn a_chain_does_not_go_link_by_link() {
    // Every link is small, and all of them together are as long as the rail.
    let source = "const link = union(box(0.02, 0.0145, 0.009), box(0.012, 0.0145, 0.013).move({ y: 0.013 }))\n\
        part(\"mast\", [box(0.06, 1.8, 0.06).at([0.2, 0.9, 0]), link.row(67, [0, 0.026, 0])])";
    let doc = crate::kernel::recipe::program(source, &Default::default()).unwrap().doc;
    let model = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap().0;
    let high = Set::of(&model, &glb::dressing(&model, "")).unwrap();
    let count = |error: f64| {
        let level = &reduce(&high, &[Want { triangles: None, error: Some(error), maps: None, shell: None }]).unwrap()[0];
        assert!(level.report.surface.hausdorff <= error);
        level.set.triangles()
    };
    // With links that go unseen, a loose level is far off, and what is made
    // instead has more triangles than a strict one.
    let counts = [0.01, 0.02, 0.05].map(count);
    assert!(counts[0] < high.triangles() / 8 && counts.is_sorted_by(|a, b| a >= b), "{counts:?} of {}", high.triangles());
}
