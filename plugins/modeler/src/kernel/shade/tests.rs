use super::*;
use crate::kernel::{
    preview::sample::{block, cylinder, sphere, turned},
    solid::Surface,
};
use std::collections::BTreeSet;

fn on<'a>(solid: &'a Solid, s: &'a Shaded, name: &'a str) -> impl Iterator<Item = (DVec3, DVec3)> + 'a {
    (0..s.positions.len())
        .filter(move |&i| solid.surfaces[s.surface[i] as usize].name == name)
        .map(|i| (s.positions[i], s.normals[i]))
}
fn normals_at(s: &Shaded, p: DVec3) -> usize {
    let all = (0..s.positions.len()).filter(|&i| s.positions[i].distance(p) < 1e-6);
    all.map(|i| (s.normals[i] * 1e6).round().to_array().map(|x| x as i64)).collect::<BTreeSet<_>>().len()
}

#[test]
fn a_plain_box_is_hard_and_a_bevelled_one_is_smooth_with_flat_faces() {
    let plain = shade(&block(DVec3::ONE, 0., 0));
    assert_eq!((plain.positions.len(), normals_at(&plain, DVec3::splat(0.5))), (24, 3));
    for steps in [1, 2, 5] {
        let solid = block(DVec3::new(1., 0.4, 0.7), 0.05, steps);
        let s = shade(&solid);
        assert!(on(&solid, &s, "top").all(|(_, n)| n == DVec3::Y));
        // Every point has one normal, so no crease is visible anywhere.
        assert!(s.positions.iter().all(|&p| normals_at(&s, p) == 1), "{steps} steps");
    }
}
#[test]
fn a_cylinder_is_round_with_a_hard_rim() {
    let solid = cylinder(1., 2., 24);
    let s = shade(&solid);
    for (p, n) in on(&solid, &s, "side") {
        assert!(n.distance(DVec3::new(p.x, 0., p.z).normalize()) < 1e-9);
    }
    assert!(on(&solid, &s, "top").all(|(_, n)| n == DVec3::Y));
    assert_eq!(s.positions.len(), 24 * 4 + 2);
}
#[test]
fn a_cylinder_cut_across_its_facets_keeps_the_round_normals() {
    // Each side quad is split at a height that has no point on its edges'
    // neighbours, with an extra point inside the facet.
    let mut solid = Solid::default();
    let side = solid.surface(Surface::new("side", SurfaceKind::Curved));
    let end = solid.surface(Surface::new("end", SurfaceKind::Flat));
    let at = |i: usize, y: f64| {
        let a = i as f64 / 12. * std::f64::consts::TAU;
        DVec3::new(a.cos(), y, -a.sin())
    };
    for i in 0..12 {
        let [a, b, c, d] = [at(i, 0.), at(i + 1, 0.), at(i + 1, 1.), at(i, 1.)];
        let m = a * 0.35 + b * 0.35 + c * 0.05 + d * 0.25;
        for t in [[a, b, m], [b, c, m], [c, d, m], [d, a, m]] {
            let t = t.map(|p| solid.point(p));
            solid.triangle(t, side);
        }
        for t in [[DVec3::Y, d, c], [DVec3::ZERO, b, a]] {
            let t = t.map(|p| solid.point(p));
            solid.triangle(t, end);
        }
    }
    solid.weld(crate::kernel::solid::WELD);
    assert!(solid.closure().is_closed());
    let s = shade(&solid);
    for (p, n) in on(&solid, &s, "side") {
        let round = DVec3::new(p.x, 0., p.z).normalize();
        assert!(n.distance(round) < 0.006, "{p} has {n}, expected {round}");
    }
}
#[test]
fn a_sphere_points_outward_everywhere() {
    let s = shade(&sphere(2., 48));
    for (p, n) in s.positions.iter().zip(&s.normals) {
        assert!(n.dot(p.normalize()) > 0.999);
        assert!((n.length() - 1.).abs() < 1e-9);
    }
    assert_eq!(s.positions.len(), 48 * 23 + 2);
}
#[test]
fn a_capsule_has_no_seam_and_a_cone_has_no_smeared_tip() {
    let mut outline: Vec<[f64; 2]> = vec![];
    let mut names = vec![];
    for i in 0..=8 {
        let a = f64::from(i) / 8. * std::f64::consts::FRAC_PI_2;
        outline.push([a.sin(), -1. - a.cos()]);
        names.push(("low", SurfaceKind::Curved));
    }
    for i in 0..=8 {
        let a = f64::from(i) / 8. * std::f64::consts::FRAC_PI_2;
        outline.push([a.cos(), 1. + a.sin()]);
        names.push(("high", SurfaceKind::Curved));
    }
    names[8] = ("side", SurfaceKind::Curved);
    let s = shade(&turned(&outline, &names[..17], 32));
    assert!(s.positions.iter().all(|&p| normals_at(&s, p) == 1));

    let cone =
        turned(&[[0., 0.], [1., 0.], [0., 2.]], &[("base", SurfaceKind::Flat), ("side", SurfaceKind::Curved)], 16);
    let s = shade(&cone);
    assert_eq!(normals_at(&s, DVec3::Y * 2.), 16);
    // A shoulder between two straight pieces stays visible.
    let shoulder = turned(
        &[[0., 0.], [1., 0.], [1., 1.], [0.5, 1.5], [0., 1.5]],
        &[
            ("base", SurfaceKind::Flat),
            ("side", SurfaceKind::Curved),
            ("neck", SurfaceKind::Curved),
            ("top", SurfaceKind::Flat),
        ],
        32,
    );
    assert_eq!(normals_at(&shade(&shoulder), DVec3::new(1., 1., 0.)), 2);
}
#[test]
fn a_free_surface_splits_only_where_it_is_sharp() {
    let mut solid = block(DVec3::ONE, 0., 0);
    solid.surfaces.iter_mut().for_each(|s| s.kind = SurfaceKind::Free);
    solid.owner.iter_mut().for_each(|o| *o = 0);
    assert_eq!(shade(&solid).positions.len(), 24);
    let mut round = sphere(1., 32);
    round.surfaces[0].kind = SurfaceKind::Free;
    let s = shade(&round);
    assert_eq!(s.positions.len(), round.points.len());
}
#[test]
fn triangles_keep_their_order_surface_and_points() {
    let solid = block(DVec3::ONE, 0.1, 3);
    let s = shade(&solid);
    for (t, corners) in s.triangles.iter().enumerate() {
        for (k, &v) in corners.iter().enumerate() {
            let v = v as usize;
            assert_eq!((s.point[v], s.surface[v]), (solid.triangles[t][k], solid.owner[t]));
            assert_eq!(s.positions[v], solid.points[s.point[v] as usize]);
        }
    }
    assert_eq!(s, shade(&solid));
}

fn made(recipe: &str) -> Solid {
    let doc = crate::kernel::recipe::run(recipe, &serde_json::Map::new()).unwrap();
    crate::kernel::eval::evaluate(&doc, &mut crate::kernel::eval::Cache::default()).unwrap().0.parts[0].solid.as_ref().clone()
}
/// The normal a surface shows at `p`, as a renderer blends it over the
/// nearest triangle of that surface.
fn shown(solid: &Solid, s: &Shaded, name: &str, p: DVec3) -> Option<DVec3> {
    let mut best = (f64::MAX, DVec3::ZERO);
    for (t, v) in s.triangles.iter().enumerate() {
        if solid.surfaces[solid.owner[t] as usize].name != name {
            continue;
        }
        let [a, b, c] = solid.corners(t);
        let n = (b - a).cross(c - a);
        let area = n.length_squared();
        if area < 1e-24 {
            continue;
        }
        let w = [(c - b).cross(p - b), (a - c).cross(p - c), (b - a).cross(p - a)].map(|x| x.dot(n) / area);
        let far = (p - a).dot(n).abs() / area.sqrt();
        let outside = w.iter().fold(0f64, |m, w| m.max(-w));
        if outside < 1e-3 && far + outside * 0.01 < best.0 {
            best = (far + outside * 0.01, (0..3).map(|k| s.normals[v[k] as usize] * w[k]).sum::<DVec3>().normalize());
        }
    }
    (best.0 < 1e-4).then_some(best.1)
}
/// A cut or a boss through the round must not change how the rest of it
/// shades: compare with the same shape left whole.
#[test]
fn a_cut_does_not_change_the_shade_around_it() {
    let round = "cylinder({ radius: 0.05, height: 0.2, segments: 64 })";
    let block = |steps: u32| format!("box(0.14, 0.08, 0.2).bevel(\"all\", 0.015, {{ segments: {steps} }})");
    let lens = "cylinder({ radius: 0.026, height: 0.03, axis: \"z\" })";
    let mut cases = vec![];
    for steps in [1, 2, 4] {
        let b = block(steps);
        cases.push((
            format!("lens on a bevel of {steps}"),
            b.clone(),
            format!("union({b}, {lens}.move([0, 0, -0.1]))"),
            "bevel",
        ));
        cases.push((
            format!("hole in a bevel of {steps}"),
            b.clone(),
            format!("{b}.cut({lens}.move([0, 0, -0.1]), \"hole\")"),
            "bevel",
        ));
        cases.push((
            format!("bar through a bevel of {steps}"),
            b.clone(),
            format!("union({b}, box(0.04, 0.02, 0.05).move([0, 0.035, -0.1]))"),
            "bevel",
        ));
        let c = format!("{round}.bevel(\"top\", 0.012, {{ segments: {steps} }})");
        let peg = "cylinder({ radius: 0.012, height: 0.05, axis: \"x\" }).move([0.045, 0.09, 0])";
        cases.push((format!("peg in a rim of {steps}"), c.clone(), format!("union({c}, {peg})"), "bevel"));
        let bar = "box(0.05, 0.02, 0.023).move([0.045, 0.086, 0.003])";
        cases.push((format!("bar in a rim of {steps}"), c.clone(), format!("union({c}, {bar})"), "bevel"));
        cases.push((format!("slot in a rim of {steps}"), c.clone(), format!("{c}.cut({bar}, \"slot\")"), "bevel"));
    }
    let peg = "cylinder({ radius: 0.012, height: 0.05, axis: \"x\" }).move([0.045, 0.02, 0])";
    cases.push(("peg in a side".into(), round.into(), format!("union({round}, {peg})"), "side"));
    cases.push(("hole in a side".into(), round.into(), format!("{round}.cut({peg}, \"hole\")"), "side"));
    let mut failed = false;
    for (what, whole, cut, name) in cases {
        let [whole, cut] = [whole, cut].map(|r| made(&format!("return [part(\"a\", {r})]")));
        let (before, after) = (shade(&whole), shade(&cut));
        let (mut worst, mut at, mut count) = (0f64, DVec3::ZERO, 0);
        for t in (0..cut.triangles.len()).filter(|&t| cut.surfaces[cut.owner[t] as usize].name == name) {
            let v = after.triangles[t];
            if (0..3).any(|k| after.normals[v[k] as usize] == DVec3::ZERO) || cut.cross(t).length() < 1e-9 {
                continue;
            }
            for w in [[0.98, 0.01, 0.01], [0.01, 0.98, 0.01], [0.01, 0.01, 0.98], [0.34, 0.33, 0.33]] {
                let c = cut.corners(t);
                let p = (0..3).map(|k| c[k] * w[k]).sum::<DVec3>();
                let n = (0..3).map(|k| after.normals[v[k] as usize] * w[k]).sum::<DVec3>().normalize();
                // The peg has a side too.
                let Some(expected) = shown(&whole, &before, name, p) else { continue };
                let off = between(n, expected).to_degrees();
                count += 1;
                if off > worst {
                    (worst, at) = (off, p);
                }
            }
        }
        println!("SHADE {what}: {worst:.2} degrees at {at:.4}, {count} places");
        // One step turns 45 degrees over a facet, so there the way it
        // is split into triangles shows a little.
        failed |= worst > if what.ends_with("of 1") { 5. } else { 3. } || count < 100;
    }
    assert!(!failed);
}
/// Faces that meet at a hard edge stay apart where a bevel that blends into
/// both of them ends on that edge.
#[test]
fn no_corner_takes_the_normal_of_a_face_round_the_corner() {
    let barrel = "extrude(outline([[-0.25, 0], [0.25, 0], arc([0, 0.18], [-0.25, 0])]), 0.9, { axis: \"x\" })";
    let ends = |steps: u32| format!("{barrel}.bevel([\"top\", \"bottom\"], 0.001, {{ segments: {steps} }})");
    let shapes = [
        ends(1),
        ends(3),
        "extrude(rect(0.3, 0.2), 0.4).bevel(\"top\", 0.01, { segments: 1 })".into(),
        "box(0.3, 0.2, 0.4).bevel(\"top\", 0.02, { segments: 3 })".into(),
    ];
    for shape in shapes {
        let solid = made(&format!("return [part(\"a\", {shape})]"));
        let s = shade(&solid);
        for (t, v) in s.triangles.iter().enumerate().filter(|&(t, _)| solid.cross(t).length() > 1e-9) {
            for &v in v {
                let off = between(solid.normal(t), s.normals[v as usize]).to_degrees();
                let Surface { name, kind, .. } = &solid.surfaces[solid.owner[t] as usize];
                // Two strips share the normals along their mitre.
                let most = if *kind == SurfaceKind::Bevel { 80. } else { 70. };
                assert!(off < most, "{shape}: {name} is {off:.0} degrees off at {}", s.positions[v as usize]);
            }
        }
    }
}
/// Scoops meet at corners more steeply than any round. A facet lit from behind
/// shows as a dark blotch.
#[test]
fn no_facet_of_a_scoop_is_lit_from_behind() {
    let hull = |low: &str, high: &str, by: &str| format!("hull(box({low}), box({high}).move([{by}]))");
    let shapes = [
        "box(0.6, 0.2, 0.4).bevel(\"all\", 0.04).bevel({ between: [\"top\", \"bevel\"] }, 0.01, { segments: 3, curve: -1 })".into(),
        hull("0.8, 0.1, 0.6", "0.3, 0.1, 0.5", "0.15, 0.4, 0.2") + ".bevel(\"all\", 0.004, { segments: 3, curve: -1 })",
        hull("0.75, 0.1, 0.45", "0.1, 0.1, 0.8", "0, 0.4, 0.05") + ".bevel(\"all\", 0.01, { segments: 3, curve: -1 })",
    ];
    for shape in shapes {
        let solid = made(&format!("return [part(\"a\", {shape})]"));
        let s = shade(&solid);
        for (t, v) in s.triangles.iter().enumerate().filter(|&(t, _)| solid.cross(t).length() > 1e-9) {
            for &v in v {
                let off = between(solid.normal(t), s.normals[v as usize]).to_degrees();
                assert!(off <= 90., "{shape}: {off:.0} degrees off at {}", s.positions[v as usize]);
            }
        }
    }
}

#[test]
fn a_screw_sunk_to_its_bevel_leaves_no_lines_on_a_bent_panel() {
    // The panel bends by a few degrees, and its corners are 60 degrees sharp.
    let row = |w: f64| format!("polygon([[-{w}, -0.05], [{w}, -0.05], [{}, 0.05], [-{}, 0.05]])", w + 0.02, w + 0.02);
    let form = format!("loft([[{}, -0.2], [{}, 0], [{}, 0.2]], {{ axis: \"z\" }})", row(0.1), row(0.12), row(0.125));
    let build = |source: &str| {
        let doc = crate::kernel::recipe::run(&format!("part(\"a\", {source})"), &Default::default()).unwrap();
        crate::kernel::eval::evaluate(&doc, &mut crate::kernel::eval::Cache::default()).unwrap().0.parts[0].solid.clone()
    };
    // Its rounded end stands just out of the panel, its rest is inside.
    let screw = "cylinder({ radius: 0.006, height: 0.01, axis: \"x\" }).bevel(\"top\", 0.0015, { segments: 1 }).move([0.1287, 0, 0.09])";
    let solid = build(&format!("union({form}, {screw})"));
    let s = shade(&solid);
    let plain = shade(&build(&form));
    let widest = |s: &Shaded, solid: &Solid| {
        let mut most = 0f64;
        for (t, v) in s.triangles.iter().enumerate() {
            let c = solid.corners(t);
            let near = c.iter().any(|p| p.distance(DVec3::new(0.13, 0., 0.09)) < 0.012);
            // The panel's own triangles that reach away from the screw.
            if near && c.iter().any(|p| p.distance(DVec3::new(0.13, 0., 0.09)) > 0.03) {
                most = v.iter().map(|&i| between(s.normals[i as usize], solid.normal(t))).fold(most, f64::max);
            }
        }
        most
    };
    let lean = widest(&s, &solid);
    println!("normals lean {lean} from the panel, {} points without the screw", plain.positions.len());
    assert!(lean > 0. && lean < 0.12, "{lean}");
}

/// Whoever writes a solid out face by face says which of its edges are hard.
#[test]
fn a_listed_mesh_is_as_hard_as_its_crease_says() {
    // A column of eight sides, whose edges turn by 45 and by 90 degrees.
    let ring = |y: f64| (0..8).map(move |i| {
        let (s, c) = (f64::from(i) * std::f64::consts::FRAC_PI_4).sin_cos();
        format!("[{c}, {y}, {s}]")
    });
    let points: Vec<String> = ring(0.).chain(ring(2.)).collect();
    let mut faces: Vec<String> = (0..8).map(|i| format!("[{i}, {}, {}, {}]", i + 8, (i + 1) % 8 + 8, (i + 1) % 8)).collect();
    faces.extend(["[0, 1, 2, 3, 4, 5, 6, 7]".into(), "[15, 14, 13, 12, 11, 10, 9, 8]".into()]);
    // How many normals meet at each corner.
    let normals = |more: &str| {
        let source = format!("part(\"a\", mesh([{}], [{}]{more}))", points.join(", "), faces.join(", "));
        let doc = crate::kernel::recipe::run(&source, &Default::default()).unwrap();
        let model = crate::kernel::eval::evaluate(&doc, &mut Default::default()).unwrap().0;
        let s = shade(&model.parts[0].solid);
        let all: BTreeSet<usize> = s.positions.iter().map(|&p| normals_at(&s, p)).collect();
        assert_eq!(all.len(), 1, "{more}");
        *all.first().unwrap()
    };
    assert_eq!(["", ", { crease: 0 }", ", { crease: 40 }", ", { crease: 46 }", ", { crease: 90 }", ", { crease: 180 }"].map(normals), [2, 3, 3, 2, 1, 1]);
    // Also between faces with names of their own.
    let names: Vec<String> = (0..10).map(|i| format!("\"f{i}\"")).collect();
    assert_eq!([0, 46, 180].map(|c| normals(&format!(", {{ names: [{}], crease: {c} }}", names.join(", ")))), [3, 2, 1]);
    let e = crate::kernel::recipe::run("part(\"a\", mesh([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1]], [[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]], { crease: 200 }))", &Default::default());
    assert!(e.unwrap_err().to_string().contains("crease"));
}
