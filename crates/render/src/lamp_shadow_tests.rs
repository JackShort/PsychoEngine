use crate::glass_tests::{Room, paint};
use art::{Vec3, vec3};
use serde_json::json;

const SIZE: [u32; 2] = [1280, 720];
/// Where the shadow of a wire falls on the floor, and how high the wire hangs above it.
/// The last lies where two faces of the lamp's map meet.
const WIRES: [(f32, f32); 3] = [(0.4, 0.012), (0.9, 0.1), (2.35, 0.012)];
/// Half the thickness of the wires in each row.
const HALVES: [f32; 2] = [0.002, 0.004];
/// The top of the floor, and the lamp above its middle.
const FLOOR: f32 = 0.05;
const LAMP: f32 = 2.4;

/// Pictures of the floor under a lamp with a source, with turning samples and with
/// still ones: soft shadows, hard ones.
fn floor(wires: bool) -> [[Vec<f32>; 2]; 2] {
    let mut room = Room::default();
    room.lamp = Some(json!({"Transform":{"translation":[0,LAMP,0]},"Light":{"color":"#ffffff","lumens":2500,"radius":14,"shadow":"map",
        "source":{"kind":"sphere","radius":0.05}}}));
    room.boxes(paint([0.4; 3], [0.; 3]), &[(vec3(0., 0., 0.), vec3(6., FLOOR, 6.))]);
    let above = LAMP - FLOOR;
    let hung = |(at, high): (f32, f32), k: usize| (vec3(at * (above - high) / above, FLOOR + high, k as f32 - 0.5), vec3(HALVES[k], HALVES[k], 0.45));
    if wires {
        let boxes: Vec<_> = WIRES.iter().flat_map(|&w| [0, 1].map(|k| hung(w, k))).collect();
        room.boxes(paint([0.3; 3], [0.; 3]), &boxes);
    }
    let (game, mut r) = room.open_in(SIZE, None);
    let mut picture = |turning: bool, soft: bool| {
        let options = json!({"eye":EYE.to_array(),"target":TARGET.to_array(),"fov":FOV,"strength":0,"exposure":1,"jitter":turning,
            "shading":{"localSoftShadows":soft}})
        .to_string();
        for _ in 0..48 {
            assert!(r.draw(&game, &options).unwrap());
        }
        r.request_capture();
        assert!(r.draw(&game, &options).unwrap());
        r.take_capture().unwrap().unwrap().rgba.chunks_exact(4).map(|p| p[1] as f32).collect()
    };
    [true, false].map(|turning| [true, false].map(|soft| picture(turning, soft)))
}
const EYE: Vec3 = vec3(1.4, 2.1, 3.1);
const TARGET: Vec3 = vec3(1.4, 0., 0.);
const FOV: f32 = 55.;
/// The row and the thickness of the wire whose shadow falls near this pixel.
fn wire(i: usize) -> Option<(usize, usize)> {
    let ahead = (TARGET - EYE).normalize();
    let right = ahead.cross(Vec3::Y).normalize();
    let [w, h] = SIZE.map(|v| v as f32);
    let half = (FOV.to_radians() / 2.).tan();
    let (x, y) = ((i as u32 % SIZE[0]) as f32 + 0.5, (i as u32 / SIZE[0]) as f32 + 0.5);
    let ray = ahead + right * ((2. * x / w - 1.) * half * w / h) + right.cross(ahead) * ((1. - 2. * y / h) * half);
    let p = EYE + ray * ((FLOOR - EYE.y) / ray.y);
    let k = (p.z + 1.).floor();
    if ray.y >= 0. || !(0. ..2.).contains(&k) || (p.z + 0.5 - k).abs() > 0.4 {
        return None;
    }
    WIRES.iter().position(|w| (p.x - w.0).abs() < 0.12).map(|row| (row, k as usize))
}
/// A wire is thinner than the gaps between the samples that search the map for
/// blockers. Its soft shadow must still take about as much light as its hard one.
/// Without the samples close to the point it takes between 4 and 53 %.
#[test]
fn a_wire_casts_a_soft_shadow_as_strong_as_a_hard_one() {
    let (bare, hung) = (floor(false), floor(true));
    for (turning, (bare, hung)) in bare.iter().zip(&hung).enumerate() {
        let mut lost = [[[0f32; 2]; 2]; 3];
        for i in 0..bare[0].len() {
            if let Some((row, k)) = wire(i) {
                for soft in 0..2 {
                    lost[row][k][soft] += bare[soft][i] - hung[soft][i];
                }
            }
        }
        for (row, wires) in lost.iter().enumerate() {
            for (k, [soft, hard]) in wires.iter().enumerate() {
                let share = soft / hard;
                let what = format!("{} samples, row {row}, {:.0} mm: {share:.3} of the hard shadow, which takes {hard:.0}", ["turning", "still"][turning], HALVES[k] * 2000.);
                println!("{what}");
                assert!(*hard > 2000., "{what}");
                // At the seam the thinnest wire is half as wide as a texel.
                let least = if (row, k) == (2, 0) { 0.4 } else { 0.85 };
                assert!((least..1.45).contains(&share), "{what}");
            }
        }
    }
}

/// The shadow edge of a fin under a spot with a 12 cm source, 1.2 m behind the fin.
/// Rays from the floor to the source make it 11.9 cm wide from 10 to 90 % of the light.
/// It was 10.5 cm when blockers just outside the cone to the source counted for nothing.
#[test]
fn a_soft_edge_is_as_wide_as_its_lamp_makes_it() {
    const TOP: f32 = 0.04;
    let (w, h) = (960, 540);
    let at = vec3(1.2, TOP, -1.6);
    let eye = at + vec3(0., 1.2, 0.6);
    let options = json!({"eye":eye.to_array(),"target":at.to_array(),"fov":45,"debug":1,"jitter":false,"effects":false}).to_string();
    let floor = |shadow: &str, lumens: f32| {
        let mut room = Room::default();
        room.boxes(paint([0.45; 3], [0.; 3]), &[(vec3(1.5, 0.02, 0.), vec3(4.5, 0.02, 3.))]);
        room.boxes(paint([0.3; 3], [0.; 3]), &[(vec3(0., 1.25, 0.), vec3(0.05, 1.25, 1.))]);
        room.lamp = Some(json!({"Transform":{"translation":[-2,4,0]},"Light":{"color":"#ffffff","lumens":lumens,"radius":9,"shadow":shadow,
            "source":{"kind":"sphere","radius":0.12},"spot":{"direction":[3,-4,0],"inner":40,"outer":52}}}));
        let (game, mut r) = room.open_in([w, h], None);
        for _ in 0..40 {
            assert!(r.draw(&game, &options).unwrap());
        }
        crate::render::native::wait(Some(&r.device), r.linear_pixels(0, 0, w, h)).unwrap()
    };
    // The lamp shines brighter at one end of the line, which would narrow the edge.
    let (shaded, bare, dark) = (floor("map", 9000.), floor("none", 9000.), floor("none", 0.01));
    let ahead = (at - eye).normalize();
    let right = ahead.cross(Vec3::Y).normalize();
    let up = right.cross(ahead);
    let half = 22.5f32.to_radians().tan();
    let seen = |p: Vec3| {
        let ray = p - eye;
        let metre = h as f32 / 2. / (ray.dot(ahead) * half);
        let (x, y) = (w as f32 / 2. + ray.dot(right) * metre, h as f32 / 2. - ray.dot(up) * metre);
        let i = ((y as u32 * w + x as u32) * 3) as usize;
        [shaded[i] - dark[i], bare[i] - dark[i]]
    };
    // Across the edge, as the mean of lines side by side along it.
    let step = 0.0025;
    let across: Vec<f32> = (0..241)
        .map(|k| {
            let line = |l: i32| {
                let along = (l - 20) as f32 * 0.0025;
                seen(at + vec3(along, 0., (k - 120) as f32 * step - along / 2.))
            };
            let [lit, all] = (0..41).map(line).fold([0.; 2], |sum, v| [sum[0] + v[0], sum[1] + v[1]]);
            lit / all
        })
        .collect();
    let (first, last) = (across[0], across[240]);
    assert!(first > 0.99 && last < 0.01, "the line must run from the light into the shadow: {first} to {last}");
    let under = |share: f32| across.iter().position(|v| *v <= share).unwrap() as f32;
    let width = (under(0.1) - under(0.9)) * step * 100.;
    println!("{width:.2} cm");
    assert!((11. ..13.).contains(&width), "{width:.2} cm");
}
