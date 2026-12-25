//! Cameras made up at random. What they see is rounded to whole pixels, and
//! the camera has to come back.
use super::*;

struct Dice(u64);
impl Dice {
    /// Evenly between two numbers.
    fn of(&mut self, lo: f64, hi: f64) -> f64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut x = self.0;
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        lo + (hi - lo) * ((x ^ (x >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }
    fn place(&mut self, reach: f64) -> DVec3 {
        DVec3::from_array(std::array::from_fn(|_| self.of(-reach, reach)))
    }
    /// A camera that has a ball around `middle` in its picture.
    fn camera(&mut self, middle: DVec3, radius: f64) -> Camera {
        let fov = self.of(30., 65.);
        let far = radius / libm::sin(f64::to_radians(fov * 0.5)) * self.of(1., 1.15);
        let (y, turn) = (self.of(-0.3, 0.9), self.of(0., std::f64::consts::TAU));
        let r = (1f64 - y * y).sqrt();
        let eye = middle + DVec3::new(r * libm::cos(turn), y, r * libm::sin(turn)) * far;
        Camera { eye, target: middle + self.place(radius * 0.1), fov, roll: self.of(-20., 20.) }
    }
}
const SIZE: DVec2 = DVec2::new(1024., 768.);
fn known(p: DVec3) -> Coords {
    p.to_array().map(Some)
}
fn spot(c: &Camera, at: DVec3) -> Spot {
    Spot { pixel: c.see(at, SIZE).unwrap().0.round(), at: known(at) }
}
fn rim(c: &Camera, center: DVec3, axis: DVec3, radius: f64, count: usize) -> Rim {
    let u = axis.any_orthonormal_vector();
    let v = axis.cross(u);
    let on = (0..count).map(|i| {
        let (sin, cos) = libm::sincos(i as f64 / count as f64 * std::f64::consts::TAU);
        c.see(center + (u * cos + v * sin) * radius, SIZE).unwrap().0.round()
    });
    Rim { center: known(center), axis, radius: Some(radius), on: on.collect() }
}
/// How far the eye is off as a share of the distance, and the lens in degrees.
fn off(a: &Camera, b: &Camera, middle: DVec3) -> [f64; 2] {
    [a.eye.distance(b.eye) / b.eye.distance(middle), (a.fov - b.fov).abs()]
}
/// Written so that a number that is none is not near.
fn near([eye, fov]: [f64; 2], limits: [f64; 2]) -> bool {
    eye < limits[0] && fov < limits[1]
}

#[test]
fn the_camera_comes_back_from_what_it_sees() {
    let mut dice = Dice(7);
    let size = 1.3;
    let mut bad = vec![];
    let (mut wide, mut close) = (0, 0);
    for i in 0..40 {
        let middle = dice.place(3.);
        let c = dice.camera(middle, size);
        // The corners of a crooked box, so that some are near and some far.
        let corners = [[-1., -1., -1.], [1., -1., -1.], [1., 1., -1.], [-1., 1., 1.], [-1., -1., 1.], [1., 1., 1.]];
        let six: Vec<Spot> = corners.iter().map(|k| spot(&c, middle + DVec3::from_array(*k) * 0.57 * size + dice.place(0.08))).collect();
        // A rim as one sees that of a cup, not from its edge.
        let toward = (c.eye - middle).normalize();
        let axis = loop {
            let a = dice.place(1.).normalize();
            if (0.4..0.9).contains(&a.dot(toward).abs()) {
                break a;
            }
        };
        let round = rim(&c, middle, axis, size * 0.8, 40);
        let aside = axis.cross(toward).normalize();
        let two = [axis * 0.9 + aside * 0.3, aside * 0.4 - axis * 0.9].map(|d| spot(&c, middle + d * size)).to_vec();
        for (what, p) in [
            ("six points", Problem { size: SIZE, spots: six, ..Problem::default() }),
            ("a circle and two points", Problem { size: SIZE, spots: two, rims: vec![round], ..Problem::default() }),
        ] {
            let s = solve(&p).unwrap();
            let far = off(&s.camera, &c, middle);
            println!("{i} {what}: {far:.4?}, play {:.4?}, mean {:.2} {:?}", s.play, s.mean, s.open);
            close += usize::from(near(far, [0.01, 0.5]));
            if !near(far, [0.025, 0.7]) || s.open.is_some() || !(s.mean < 0.5) {
                bad.push(format!("{i} {what}: {far:.4?}, play {:.4?}, mean {:.2}, {:?}", s.play, s.mean, s.open));
            }
            // It never claims more than it has: see the end.
            wide += usize::from(!near(far, s.play));
            // The answer draws what was given.
            let seen: Vec<DVec2> = p.spots.iter().map(|q| s.camera.see(DVec3::from_array(q.at.map(Option::unwrap)), SIZE).unwrap().0).collect();
            assert!(seen.iter().zip(&s.seen).all(|(a, b)| a.distance(*b) < 1e-6));
        }
    }
    assert!(bad.is_empty(), "{bad:#?}");
    assert_eq!(wide, 0);
    // Rounding to a pixel alone leaves more than that in the others. That is
    // sound, because each of them stays inside the error that its answer states.
    assert!(close >= 68, "{close} of 80 within a hundredth and half a degree");
}

/// The error of a camera is that of the points, and not of a search that gave
/// up too early.
#[test]
fn no_camera_fits_better_than_the_answer() {
    let mut dice = Dice(23);
    let mut bad = vec![];
    for i in 0..60 {
        let c = dice.camera(DVec3::ZERO, 1.);
        let axis = dice.place(1.).normalize();
        let p = Problem {
            size: SIZE,
            spots: (0..3).map(|_| spot(&c, dice.place(0.7))).collect(),
            rims: vec![rim(&c, DVec3::ZERO, axis, 0.7, 16)],
            ..Problem::default()
        };
        let s = solve(&p).unwrap();
        // What rounding does to the true camera: at most half a pixel each way.
        if !(s.mean < 0.4) {
            bad.push((i, s.mean));
        }
    }
    assert!(bad.is_empty(), "{bad:?}");
}

/// Circles at any slant, some nearly from their edge. Then a pixel says less,
/// and the answer has to know how much less.
#[test]
fn a_poor_view_says_how_poor_it_is() {
    let mut dice = Dice(11);
    let (mut bad, mut told) = (vec![], 0);
    for i in 0..40 {
        let middle = dice.place(3.);
        let c = dice.camera(middle, 1.);
        let axis = dice.place(1.).normalize();
        let round = rim(&c, middle, axis, 0.75, 12);
        let two = [axis * 0.7, dice.place(1.).normalize() * 0.9].map(|d| spot(&c, middle + d)).to_vec();
        let s = solve(&Problem { size: SIZE, spots: two, rims: vec![round], ..Problem::default() }).unwrap();
        let far = off(&s.camera, &c, middle);
        told += usize::from(s.open.is_some());
        if s.rival.is_none() && !near(far, s.play) {
            bad.push(format!("{i}: {far:.4?}, play {:.4?}, mean {:.2}, {:?}", s.play, s.mean, s.open));
        }
    }
    println!("{told} of 40 not settled");
    assert!(bad.is_empty() && told < 20, "{bad:#?}, {told}");
}

/// A wall seen from straight ahead fits any lens. Seen aslant it does not.
#[test]
fn what_does_not_settle_the_camera_is_said() {
    let wall = [[-1., 0., 0.], [1., 0., 0.], [1., 1.5, 0.], [-1., 1.5, 0.], [0.3, 0.8, 0.], [-0.4, 0.3, 0.]].map(DVec3::from_array);
    let ahead = Camera { eye: DVec3::new(0., 0.75, -4.), target: DVec3::new(0., 0.75, 0.), fov: 35., roll: 0. };
    let ask = |c: &Camera, fov| solve(&Problem { size: SIZE, spots: wall.map(|p| spot(c, p)).to_vec(), fov, ..Problem::default() }).unwrap();
    let s = ask(&ahead, None);
    let why = s.open.unwrap();
    assert!(why.contains("one plane") && why.contains("`fov`"), "{why}");
    assert!(!(s.play[1] < 3.), "{:?}", s.play);
    let s = ask(&ahead, Some(35.));
    assert!(near(off(&s.camera, &ahead, wall[0]), [0.02, 1e-9]), "{:?}", s.camera);
    let aslant = Camera { eye: DVec3::new(2.2, 1.9, -1.9), ..ahead };
    let s = ask(&aslant, None);
    assert!(s.open.is_none() && near(off(&s.camera, &aslant, wall[4]), [0.01, 0.5]), "{:?} {:?}", s.camera, s.open);

    // Three points and a lens leave more than one place to stand.
    let c = Camera { eye: DVec3::new(0.4, 1.2, -5.), ..ahead };
    let few = Problem { size: SIZE, spots: wall[..3].iter().map(|p| spot(&c, *p)).collect(), ..Problem::default() };
    let e = solve(&few).unwrap_err();
    assert!(e.code == "too_few_points" && e.fix.contains("fov"), "{e}");
    let s = solve(&Problem { fov: Some(35.), ..few }).unwrap();
    assert!(s.open.is_some(), "{s:?}");
}

/// A tub with nothing on it is the same from all sides, and its height is not
/// known. Both rims say how high it is, and the camera stands in front.
#[test]
fn a_height_that_is_not_known_is_found() {
    let c = Camera { eye: DVec3::new(0., 1.1, -1.7), target: DVec3::new(0., 0.2, 0.), fov: 35., roll: 2. };
    let half = |y: f64, free: bool| {
        let mut r = rim(&c, DVec3::new(0., y, 0.), DVec3::Y, 0.25, 40);
        r.on.retain(|q| free || q.y > 384.);
        r.center = [Some(0.), free.then_some(y), Some(0.)];
        r
    };
    let p = Problem { size: SIZE, rims: vec![half(0.4, true), half(0., false)], ..Problem::default() };
    let s = solve(&p).unwrap();
    assert!(s.turned && s.open.is_none(), "{s:?}");
    assert!(near(off(&s.camera, &c, DVec3::ZERO), [0.015, 0.5]) && (s.camera.roll - 2.).abs() < 0.3, "{:?}", s.camera);
    assert!(s.centers[1].0.y.abs() < 0.004, "{:?}", s.centers);

    // From lower or higher, with all heights known or not, it is never two.
    for (i, y) in [0.6, 1.3, 2.1, 3.].into_iter().enumerate() {
        let c = Camera { eye: DVec3::new(0., y, -1.8), ..c };
        let rims = [0.4, 0.32, 0.].map(|y| {
            let mut r = rim(&c, DVec3::new(0., y, 0.), DVec3::Y, 0.25, 12);
            r.center[1] = (i % 2 == 0 || y > 0.39).then_some(y);
            r
        });
        let s = solve(&Problem { size: SIZE, rims: rims.to_vec(), ..Problem::default() }).unwrap();
        assert!(s.turned && s.rival.is_none() && s.camera.eye.z < 0. && near(off(&s.camera, &c, DVec3::ZERO), s.play), "{y}: {s:?}");
    }

    // A point beside it says from where, and lengths say what no point does.
    let foot = DVec3::new(0.5, 0., -0.2);
    let (top, far) = (foot + DVec3::Y * 0.35, foot + DVec3::new(0.24, 0., 0.1));
    let mut spots = [foot, top, far].map(|x| spot(&c, x)).to_vec();
    (spots[1].at, spots[2].at) = ([Some(0.5), None, Some(-0.2)], [None, Some(0.), None]);
    let s = solve(&Problem { spots, lengths: vec![Length { between: [0, 2], metres: 0.26 }], ..p }).unwrap();
    assert!(!s.turned && s.open.is_none(), "{s:?}");
    assert!((s.places[1] - top).length() < 0.006 && (s.places[2] - far).length() < 0.008, "{:?}", s.places);
}

/// One point with the wrong name must not go unnoticed.
#[test]
fn a_wrong_point_is_named() {
    let mut dice = Dice(3);
    let c = dice.camera(DVec3::ZERO, 1.);
    let mut spots: Vec<Spot> = (0..9).map(|_| dice.place(0.55)).map(|x| spot(&c, x)).collect();
    spots[4].pixel += DVec2::new(60., -45.);
    let s = solve(&Problem { size: SIZE, spots: spots.clone(), ..Problem::default() }).unwrap();
    let (which, rest) = s.odd.unwrap();
    assert!(which == 4 && rest < 0.6, "{which} {rest}");
    spots.remove(4);
    assert!(solve(&Problem { size: SIZE, spots, ..Problem::default() }).unwrap().odd.is_none());
}

#[test]
fn nonsense_is_refused_with_what_would_do() {
    let c = Camera { eye: DVec3::new(0., 1., -4.), target: DVec3::ZERO, fov: 40., roll: 0. };
    let six = || Problem { size: SIZE, spots: [[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [0., 0., 1.], [1., 1., 0.], [1., 0., 1.]].map(|p| spot(&c, DVec3::from_array(p))).to_vec(), ..Problem::default() };
    let told = |change: &dyn Fn(&mut Problem)| {
        let mut p = six();
        change(&mut p);
        solve(&p).map(|s| panic!("{s:?}")).unwrap_err()
    };
    let nan = f64::NAN;
    for e in [
        told(&|p| p.size = DVec2::ZERO),
        told(&|p| p.fov = Some(nan)),
        told(&|p| p.fov = Some(180.)),
        told(&|p| p.spots[2].pixel.x = nan),
        told(&|p| p.spots[2].at[1] = Some(nan)),
        told(&|p| p.spots.iter_mut().for_each(|s| s.at = [Some(0.); 3])),
        told(&|p| p.rims.push(Rim { center: [Some(0.); 3], axis: DVec3::ZERO, radius: Some(1.), on: vec![DVec2::ZERO] })),
        told(&|p| p.rims.push(Rim { center: [Some(0.); 3], axis: DVec3::Y, radius: Some(-1.), on: vec![DVec2::ZERO] })),
        told(&|p| p.lengths.push(Length { between: [0, 9], metres: 1. })),
        told(&|p| p.spots.iter_mut().for_each(|s| s.at = [None; 3])),
    ] {
        assert!(!e.fix.is_empty(), "{e}");
    }
}
