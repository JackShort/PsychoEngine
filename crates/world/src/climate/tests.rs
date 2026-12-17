use super::*;
use glam::{Vec3, vec3};
use light::{Lookup, Optics, Quality, Source, aerial, luma, optical_depth};

fn weather(y: f32) -> Weather {
    let mut w = Weather::from(&Environment::default());
    w.sun = [(1. - y * y).sqrt(), y, 0.];
    w
}
#[test]
fn solar_spectrum_twilight_and_lunar_baseline() {
    let o = Optics::default();
    let mut zenith = Vec::new();
    for (i, y) in [0.87, 0.08, -0.055, -0.68].into_iter().enumerate() {
        let w = weather(y);
        w.validate().unwrap();
        let s = Source::evaluate(&o, &w, 2., 0., 0.);
        let g = Lookup::integrate(&o, s, Quality::Standard);
        assert!(
            g.pixels
                .iter()
                .all(|v| v.is_finite() && v.min_element() >= 0. && v.w <= 1.0001)
        );
        let top = g.sample(Vec3::Y, s.primary);
        let east = g.sample(Vec3::X, s.primary);
        let west = g.sample(-Vec3::X, s.primary);
        eprintln!(
            "y {y}, direct {:?}, zenith {top:?}, +X {east:?}, -X {west:?}, avg {:?}, multiple {:?}",
            s.direct, g.ambient, g.indirect
        );
        assert!(top.w > east.w);
        zenith.push(top);
        if i == 0 {
            assert!(s.direct.min_element() > 1. && s.solar_visibility == 1.);
            assert!(top.z > top.x && g.indirect.min_element() > 0.);
            assert!(g.optical_depth.z > g.optical_depth.x);
        }
        if i == 1 {
            assert!(s.direct.x > s.direct.z * 2.);
        }
        if i == 2 {
            // At the geometric horizon the lowest ray is already in the
            // planet's shadow. Test the still illuminated upper atmosphere.
            let near = g.sample(vec3(1., 0.12, 0.), s.primary);
            let far = g.sample(vec3(-1., 0.12, 0.), s.primary);
            eprintln!("twilight solar {near:?}, antisolar {far:?}");
            assert!(near.x > far.x && near.x > near.z);
        }
        if i == 3 {
            assert!(s.is_moon && s.primary == s.moon && s.solar_visibility == 0.);
            assert!(s.direct.z > s.direct.x && s.direct.z > 0.);
        }
    }
    assert!(luma(zenith[0].truncate()) > 3. * luma(zenith[3].truncate()));
}

#[test]
fn deliberate_height_and_optical_depth_changes() {
    let o = Optics::default();
    let w = weather(0.32);
    let high = Source::evaluate(&o, &w, 3500., 0., 0.);
    let low = Source::evaluate(&o, &w, 0., 0., 0.);
    assert!(high.solar_tau.cmplt(low.solar_tau).all());
    let mut haze = o;
    haze.aerosol_depth *= 2.;
    let thick = Source::evaluate(&haze, &w, 0., 0., 0.);
    assert!(thick.direct.cmplt(low.direct).all());
    let a = aerial(&o, &w, 0.);
    let mut previous = 1.;
    for i in 1..101 {
        let t = (-optical_depth(Vec3::Y, vec3(4. * i as f32, 1., 0.), a)).exp();
        assert!(t > 0. && t < previous);
        previous = t;
    }
    let tau = |h: f32| optical_depth(vec3(0., h, 0.), vec3(50., h, 0.), a);
    assert!(tau(0.) > tau(2.) && tau(2.) > tau(10.));
    let mut cycle = o;
    cycle.orbit_period_s = 120.;
    let night = Source::evaluate(&cycle, &w, 0., 60., 0.);
    assert!(night.is_moon && night.sun.dot(low.sun) < -0.999);
    for t in 0..=60 {
        let mut other = w.clone();
        other.sun = w.sun.map(|x| -x);
        w.mix(&other, t as f32 / 60.).validate().unwrap();
    }
}
#[test]
fn field_grid_and_fade_are_bounded() {
    use crate::plugins::simulation::{FieldCell, FieldHeader};
    let h = FieldHeader {
        version: 1,
        size: [2, 2, 2],
        min: [-2.; 3],
        max: [2.; 3],
        mask: 1 | 8 | 16,
        fade: 1.,
    };
    let mut bytes = bytemuck::bytes_of(&h).to_vec();
    for i in 0..8 {
        let c = FieldCell {
            density: 2.,
            rain: 1.,
            clouds: i as f32 / 7.,
            ..Default::default()
        };
        bytes.extend(bytemuck::bytes_of(&c));
    }
    let w = weather(0.8);
    let f = field::Field::decode(&bytes).unwrap().unwrap();
    let v = f.sample(Vec3::ZERO, &w);
    assert!((v.clouds - 0.5).abs() < 1e-6);
    assert_eq!((v.density, v.wind, v.rain), (2., w.wind, 1.));
    assert_eq!(f.sample(Vec3::X * 1.5, &w).rain, 0.5);
    assert_eq!(f.sample(Vec3::X * 2.5, &w), field::Sample::scripted(&w));
    assert!(field::Field::decode(&[]).unwrap().is_none());
    bytes[52..56].copy_from_slice(&f32::NAN.to_le_bytes());
    assert!(
        field::Field::decode(&bytes)
            .unwrap_err()
            .contains("extinction")
    );
    bytes.truncate(65);
    assert!(field::Field::decode(&bytes).is_err());
}

#[test]
fn exposure_dusk_and_explicit_control() {
    let o = Optics::default();
    let mut prior = 1.;
    for i in 0..=400 {
        let w = weather(0.2 - i as f32 * 0.001);
        let source = Source::evaluate(&o, &w, 2., 0., 0.);
        let factor = light::dark_exposure(&o, &source);
        assert!((prior..=7.).contains(&factor));
        assert!(factor <= prior * 1.04);
        prior = factor;
        let locked = Optics {
            dark_exposure_stops: 0.,
            ..o
        };
        assert_eq!(light::dark_exposure(&locked, &source), 1.);
        assert_eq!(Source::evaluate(&locked, &w, 2., 0., 0.), source);
    }
    assert!(prior > 5.);
}

#[test]
fn offline_reference_keeps_the_same_spectrum() {
    let o = Optics::default();
    for elevation in [0.86, 0.21, 0.07, -0.02, -0.41] {
        let w = weather(elevation);
        let s = Source::evaluate(&o, &w, 8., 0., 0.);
        let reference = Lookup::integrate(&o, s, Quality::Offline);
        for profile in [Quality::Standard, Quality::Compact] {
            let map = Lookup::integrate(&o, s, profile);
            let energy = luma(map.ambient);
            let full = luma(reference.ambient);
            assert!(
                (energy - full).abs() < 0.19 * full,
                "{profile:?} y {elevation}: {energy} vs {full}"
            );
            assert_eq!(map.optical_depth, reference.optical_depth);
            assert!(map.pixels.iter().all(|c| c.is_finite()));
        }
    }
}
