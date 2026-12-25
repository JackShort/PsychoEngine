use super::*;
use crate::kernel::{
    check::fixtures::{block, rod},
    mesh::{Piece, Raw},
    solid::Solid,
};
use glam::DAffine3;
use serde_json::json;

fn raw(s: &Solid) -> Mesh {
    let flat: Vec<f64> = s.points.iter().flat_map(|p| p.to_array()).collect();
    Raw::read(&json!({"positions": flat, "triangles": s.triangles})).unwrap().mesh
}
fn set(parts: &[(&str, &Solid)]) -> Set {
    let piece = |(name, s): &(&str, &Solid)| Piece { name: (*name).into(), place: DAffine3::IDENTITY, mesh: raw(s) };
    Set { pieces: parts.iter().map(piece).collect(), materials: vec!["steel".into()], joints: vec![] }
}
fn close(x: f64, want: f64, by: f64) {
    assert!((x - want).abs() <= by, "{x} is not {want}");
}

#[test]
fn equal_meshes_are_good_at_any_size_and_numbers_repeat() {
    let a = set(&[("drum", &rod(0.5, 1., 24, [0.; 3]))]);
    let r = compare(&a, &a, &Ask::default()).unwrap();
    assert!(r.surface.hausdorff < 1e-6 && r.outline.least == 1. && r.outline.off == 0.);
    assert!(r.verdict.starts_with("Good at any size"), "{}", r.verdict);
    let b = set(&[("drum", &rod(0.5, 1., 7, [0.; 3]))]);
    assert_eq!(compare(&a, &b, &Ask::default()).unwrap(), compare(&a, &b, &Ask::default()).unwrap());
}

#[test]
fn a_block_that_is_ten_centimetres_longer_says_so_everywhere() {
    let (a, b) = (set(&[("b", &block([1., 1., 1.], [0.; 3]))]), set(&[("b", &block([1.1, 1., 1.], [0.05, 0., 0.]))]));
    let r = compare(&a, &b, &Ask { pixels: Some(300.), ..Ask::default() }).unwrap();
    close(r.surface.hausdorff, 0.1, 1e-3);
    // One of six faces is 10 cm away, less where a side is nearer: the
    // integral of min(0.1, distance to the rim) over the face, and its square.
    close(r.surface.high_to_low.mean, 0.08133 / 6., 2e-4);
    close(r.surface.high_to_low.rms, (0.007533f64 / 6.).sqrt(), 4e-4);
    assert_eq!(r.surface.worst.what, "added");
    assert!(r.surface.worst.at.x > 0.59, "{:?}", r.surface.worst);
    assert_eq!((r.drift.max.x, r.drift.min.x), (0.10000002384185791, 0.));
    let front = &r.outline.views[0];
    close(front.overlap, 1. / 1.1, 0.01);
    close(front.off, 0.1, 0.01);
    assert_eq!(r.good, Some(false));
    // Two pixels of outline over a diagonal of 1.73 m.
    close(f64::from(r.good_to), 17., 4.);
}

#[test]
fn a_lost_thin_part_is_found_by_name_and_shows_in_the_outline() {
    let (hull, mast) = (block([1., 0.4, 1.], [0.; 3]), rod(0.01, 1., 8, [0.3, 0.7, 0.3]));
    let r = compare(&set(&[("hull", &hull), ("mast", &mast)]), &set(&[("hull", &hull)]), &Ask::default()).unwrap();
    assert_eq!((r.surface.worst.part.as_str(), r.surface.worst.what), ("mast", "missing"));
    close(r.surface.hausdorff, 1., 0.01);
    close(r.outline.off, 1., 0.05);
    assert_eq!(r.drift.gone, ["mast"]);
    assert!(r.verdict.contains("`mast`") || r.verdict.contains("outline"), "{}", r.verdict);
}

#[test]
fn what_nobody_sees_does_not_decide() {
    let (shell, engine) = (block([2., 2., 2.], [0.; 3]), block([0.5, 0.5, 0.5], [0.; 3]));
    let r = compare(&set(&[("shell", &shell), ("engine", &engine)]), &set(&[("shell", &shell)]), &Ask::default()).unwrap();
    assert!(r.surface.hausdorff > 0.7 && r.surface.visible.max < 1e-6, "{:?}", r.surface);
    assert!(r.verdict.starts_with("Good at any size"), "{}", r.verdict);
}

#[test]
fn a_lost_colour_and_a_face_that_looks_inwards_count() {
    let (body, lamp) = (block([1., 1., 1.], [0.; 3]), block([0.2, 0.2, 0.01], [0., 0., -0.503]));
    let mut a = set(&[("body", &body), ("lamp", &lamp)]);
    a.materials.push("light".into());
    a.pieces[1].mesh.materials = vec![1; 12];
    // The shape is nearly the same without the lamp.
    let low = Set { pieces: a.pieces[..1].to_vec(), ..a.clone() };
    let r = compare(&a, &low, &Ask::default()).unwrap();
    assert_eq!((r.materials.lost.as_slice(), r.materials.inside_out), (&["light".to_owned()][..], 0.));
    assert!(r.verdict.contains("`light`"), "{}", r.verdict);
    // A material that only repeats its images on some faces stays the same.
    let mut wide = a.clone();
    wide.materials.push("light.wide".into());
    wide.pieces[1].mesh.materials = vec![2; 12];
    assert_eq!(compare(&a, &wide, &Ask::default()).unwrap().materials, Materials::default());

    let mut turned = a.clone();
    let hole = (0..12).filter(|&t| a.pieces[0].mesh.cross(t).x > 0.5).collect::<Vec<_>>();
    hole.iter().for_each(|&t| turned.pieces[0].mesh.triangles[t].swap(0, 1));
    let r = compare(&a, &turned, &Ask::default()).unwrap();
    assert!(r.surface.hausdorff < 1e-6 && r.materials.inside_out > 0.05, "{:?}", r.materials);
    assert!(r.good_to < 20 && r.verdict.contains("inside out"), "{}", r.verdict);
}

#[test]
fn a_wire_thinner_than_a_pixel_does_not_move_the_outline() {
    // Pixels are 6 mm wide here. The wire is 3 mm wide and moves by half of it.
    let (post, wire) = (block([0.1, 2., 0.1], [0.; 3]), |z: f64| rod(0.0015, 1.8, 6, [1., 0., z]));
    let far = block([0.1, 2., 0.1], [2., 0., 0.]);
    let with = |z: f64| set(&[("post", &post), ("wire", &wire(z)), ("far", &far)]);
    for step in 0..8 {
        let z = f64::from(step) * 0.0011;
        let r = compare(&with(z), &with(z + 0.0015), &Ask::default()).unwrap();
        assert!(r.outline.off < 0.012, "{step}: {}", r.outline.off);
    }
}

#[test]
fn a_bar_that_became_a_wire_counts_by_its_width() {
    // Pixels are 6 mm wide here, and the bar three of them.
    let (post, bar) = (block([0.1, 2., 0.1], [0.; 3]), |r: f64| rod(r, 1.8, 6, [1., 0., 0.]));
    let far = block([0.1, 2., 0.1], [2., 0., 0.]);
    let with = |r: f64| set(&[("post", &post), ("bar", &bar(r)), ("far", &far)]);
    let lost = |high: f64, low: f64| compare(&with(high), &with(low), &Ask::default()).unwrap();
    let r = lost(0.01, 0.0005);
    assert!((0.012..0.03).contains(&r.outline.lost), "{:?}", r.outline);
    // A thinner one is still there, and so is a wide thing whose rim moved.
    assert_eq!([lost(0.01, 0.007).outline.lost, lost(0.12, 0.08).outline.lost], [0., 0.]);
}

#[test]
fn a_gap_counts_by_its_width_and_only_where_one_can_look_through() {
    // A board of planks, 2 m wide. One of them, 8 cm wide, is lost.
    let plank = |k: usize| block([0.08, 1., 0.01], [k as f64 * 0.08 - 0.96, 0., 0.]);
    let planks: Vec<Solid> = (0..25).map(plank).collect();
    let all: Vec<(&str, &Solid)> = planks.iter().map(|p| ("plank", p)).collect();
    let some: Vec<(&str, &Solid)> = all.iter().enumerate().filter(|(k, _)| *k != 12).map(|(_, p)| *p).collect();
    let r = compare(&set(&all), &set(&some), &Ask::default()).unwrap();
    close(r.outline.gap, 0.08, 0.01);
    // Two pixels of it, over a diagonal of 2.24 m.
    close(f64::from(r.good_to), 56., 8.);
    assert!(r.verdict.contains("gap"), "{}", r.verdict);
    // With a wall close behind, the same place is a groove.
    let wall = block([2., 1., 0.01], [0., 0., -0.01]);
    let with = |list: &[(&'static str, &Solid)]| set(&[list, &[("wall", &wall)]].concat());
    let (all, some) = (all.iter().map(|p| ("plank", p.1)).collect::<Vec<_>>(), some.iter().map(|p| ("plank", p.1)).collect::<Vec<_>>());
    let r = compare(&with(&all), &with(&some), &Ask::default()).unwrap();
    assert!(r.outline.gap < 0.01, "{}", r.outline.gap);
}

#[test]
fn a_hole_onto_what_nobody_saw_counts_with_maps_of_its_own() {
    // The same board with a wall 3 cm behind it.
    let plank = |k: usize| block([0.08, 1., 0.01], [k as f64 * 0.08 - 0.96, 0., 0.]);
    let planks: Vec<Solid> = (0..25).map(plank).collect();
    let wall = block([2., 1., 0.01], [0., 0., -0.03]);
    let with = |gone: &[usize]| set(&planks.iter().enumerate().filter(|(k, _)| !gone.contains(k)).map(|(_, p)| ("plank", p)).chain([("wall", &wall)]).collect::<Vec<_>>());
    let baked = Ask { baked: true, ..Ask::default() };
    let gap = |high: &[usize], low: &[usize]| compare(&with(high), &with(low), &baked).unwrap().outline.gap;
    // As wide as it is, or twice as deep.
    let found = gap(&[], &[12]);
    assert!((0.04..0.085).contains(&found), "{found}");
    assert_eq!(gap(&[12], &[12]), 0.);
}

#[test]
fn a_layout_tells_stretch_density_and_mirrors() {
    let quad = |uv: [f64; 8]| Raw::read(&json!({"positions": [0,0,0, 2,0,0, 2,1,0, 0,1,0], "triangles": [0,1,2,0,2,3], "uv": uv})).unwrap().mesh;
    // One side of the texture for two metres, upright.
    let even = quad([0., 0.5, 1., 0.5, 1., 0., 0., 0.]);
    let l = layout(&even, &even.uvs[0].at);
    close(l.density, 0.5, 1e-6);
    close(l.stretch, 1., 1e-6);
    assert_eq!((l.mirrored, l.collapsed), (0., 0.));
    let pulled = quad([1., 1., 0., 1., 0., 0., 1., 0.]);
    let l = layout(&pulled, &pulled.uvs[0].at);
    // Singular values 2 and 1 at a scale of the square root of 2.
    close(l.stretch, (5f64 / 2.).sqrt() / 2f64.sqrt(), 1e-6);
    assert_eq!(l.mirrored, 1.);
}
