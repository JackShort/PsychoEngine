use super::*;
use rects::{rects, squarish};

/// A box of the given size with one surface a side.
fn block(size: DVec3) -> (Vec<DVec3>, Vec<[u32; 3]>, Vec<u32>) {
    let points = (0..8).map(|i| DVec3::new(f64::from(i & 1), f64::from(i >> 1 & 1), f64::from(i >> 2)) * size).collect();
    let sides = [[0, 2, 3, 1], [4, 5, 7, 6], [0, 1, 5, 4], [2, 6, 7, 3], [0, 4, 6, 2], [1, 3, 7, 5]];
    let triangles = sides.iter().flat_map(|&[a, b, c, d]| [[a, b, c], [a, c, d]]).collect();
    (points, triangles, (0..12).map(|t| t / 2).collect())
}

#[test]
fn every_triangle_of_a_box_keeps_its_size_and_has_one_place() {
    let (points, triangles, owner) = block(DVec3::new(1., 2., 3.));
    let kinds = [SurfaceKind::Flat; 6];
    let shape = Shape { points: &points, triangles: &triangles, owner: &owner, kinds: &kinds };
    let mut all = charts(shape, &|_| true, f64::INFINITY);
    assert_eq!(all.len(), 6);
    all.iter_mut().for_each(|c| c.settle(1.));
    let mut seen: Vec<u32> = all.iter().flat_map(|c| c.triangles.clone()).collect();
    seen.sort_unstable();
    assert_eq!(seen, (0..12).collect::<Vec<_>>());
    let area: f64 = all.iter().map(|c| pack::Piece::of(c).area).sum();
    assert!((area - 22.).abs() < 1e-9, "{area}");
}

#[test]
fn boxes_lie_apart_and_come_out_the_same_every_time() {
    let mut x = 7u32;
    let mut next = |most: u32| {
        x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        1 + (x >> 8) % most
    };
    let sizes: Vec<[u32; 2]> = (0..600).map(|i| if i % 50 == 0 { [0, 0] } else { [next(40), next(24)] }).collect();
    let (size, at) = squarish(&sizes, 4, 4096).unwrap();
    assert_eq!((size, at.clone()), squarish(&sizes, 4, 4096).unwrap());
    let mut used = vec![false; (size[0] * size[1]) as usize];
    for (s, p) in sizes.iter().zip(&at) {
        for y in p[1]..p[1] + s[1] {
            for x in p[0]..p[0] + s[0] {
                let texel = &mut used[(y * size[0] + x) as usize];
                assert!(!std::mem::replace(texel, true), "two boxes at {x} {y}");
            }
        }
    }
    let full = used.iter().filter(|u| **u).count() as f64 / used.len() as f64;
    assert!(full > 0.85, "only {full} is used");
    assert!(rects(&[[5, 1]], 4).is_none());
}
