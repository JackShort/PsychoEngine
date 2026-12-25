//! Small exact solids, so these tests do not depend on other modules.
use super::Shape;
use crate::kernel::solid::{Solid, Surface, SurfaceKind, WELD};
use glam::DVec3;

pub fn cube(size: [f64; 3]) -> Shape {
    let mut s = Solid::default();
    let h = DVec3::from_array(size) * 0.5;
    for i in 0..8 {
        let sign = |bit: u32| if i & bit == 0 { -1. } else { 1. };
        s.point(h * DVec3::new(sign(1), sign(2), sign(4)));
    }
    for (name, ring) in [
        ("top", [2, 6, 7, 3]),
        ("bottom", [0, 1, 5, 4]),
        ("front", [0, 2, 3, 1]),
        ("back", [4, 5, 7, 6]),
        ("left", [0, 4, 6, 2]),
        ("right", [1, 3, 7, 5]),
    ] {
        let id = s.surface(Surface::new(name, SurfaceKind::Flat));
        s.fan(&ring, id);
    }
    checked(s)
}
/// Bands around Y between rings of `[radius, height]`. The outline goes up on
/// the outside. `closed` joins the last ring to the first, else both ends are
/// capped as `bottom` and `top`.
pub fn lathe(rings: &[[f64; 2]], names: &[&str], closed: bool, n: u32) -> Shape {
    let mut s = Solid::default();
    for r in rings {
        for k in 0..n {
            let a = f64::from(k) * std::f64::consts::TAU / f64::from(n);
            s.point(DVec3::new(r[0] * a.cos(), r[1], -r[0] * a.sin()));
        }
    }
    let count = rings.len() as u32;
    let mut last = "";
    let mut id = 0;
    for i in 0..if closed { count } else { count - 1 } {
        let j = (i + 1) % count;
        let level = (rings[i as usize][1] - rings[j as usize][1]).abs() < 1e-12;
        let name = names[i as usize];
        if name != last {
            id = s.surface(Surface::new(name, if level { SurfaceKind::Flat } else { SurfaceKind::Curved }));
            last = name;
        }
        for k in 0..n {
            let l = (k + 1) % n;
            s.fan(&[i * n + k, i * n + l, j * n + l, j * n + k], id);
        }
    }
    if !closed {
        let top = s.surface(Surface::new("top", SurfaceKind::Flat));
        let bottom = s.surface(Surface::new("bottom", SurfaceKind::Flat));
        s.fan(&(0..n).map(|k| (count - 1) * n + k).collect::<Vec<_>>(), top);
        s.fan(&(0..n).rev().collect::<Vec<_>>(), bottom);
    }
    s.weld(WELD);
    checked(s)
}
pub fn drum(radius: f64, height: f64, n: u32) -> Shape {
    lathe(&[[radius, -height / 2.], [radius, height / 2.]], &["side"], false, n)
}
/// A block of radius 1 and height 1 with a hole of radius 0.25 from the top
/// down to `floor`.
pub fn blind(floor: f64) -> Shape {
    lathe(
        &[[1e-9, -0.5], [1., -0.5], [1., 0.5], [0.25, 0.5], [0.25, floor], [1e-9, floor]],
        &["bottom", "side", "top", "bore.side", "bore.bottom", "x"],
        false,
        32,
    )
}
pub fn ball(radius: f64) -> Shape {
    let rings: Vec<[f64; 2]> = (0..=16)
        .map(|i| (f64::from(i) / 16. - 0.5) * std::f64::consts::PI)
        .map(|a| [(radius * a.cos()).max(1e-12), radius * a.sin()])
        .collect();
    lathe(&rings, &["side"; 16], false, 32)
}
fn checked(s: Solid) -> Shape {
    assert!(s.closure().is_closed() && s.volume() > 0., "{:?} {}", s.closure(), s.volume());
    s.into()
}
