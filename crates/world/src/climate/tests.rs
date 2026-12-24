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
    use super::field::{FieldCell, FieldHeader};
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
            // The rows are shared out, and one thread makes the same table.
            let alone = crate::parallel::with_threads(1, || Lookup::integrate(&o, s, profile));
            let shared = crate::parallel::with_threads(4, || Lookup::integrate(&o, s, profile));
            assert_eq!((&alone.pixels, alone.ambient), (&shared.pixels, shared.ambient));
        }
    }
}

#[test]
fn declarative_clouds_schema_validation_and_backward_compat() {
    // 1. Default environment keeps scalar clouds = 0.45 and zero atmosphere block.
    let def = Environment::default();
    assert_eq!(def.clouds, 0.45);
    assert!(def.atmosphere.is_none());
    let encoded = serde_json::to_value(&def).unwrap();
    assert!(encoded["clouds"].is_number());
    assert!(encoded.get("atmosphere").is_none());

    // 2. Clear-sky scene with clouds=0 resolves to zero-cost inactive clouds.
    let mut clear_env = Environment::default();
    clear_env.clouds = 0.0;
    let clear_w = Weather::from(&clear_env);
    let resolved_clear = ResolvedClouds::resolve(&clear_env, &clear_w);
    assert!(!resolved_clear.active);
    assert!(!resolved_clear.shadow_active);
    assert!(!resolved_clear.cirrus_active);
    assert!(!resolved_clear.sky_coupled);
    assert_eq!(resolved_clear.overcast_factor(), 0.0);
    assert_eq!(resolved_clear.mean_transmittance(0.6), 1.0);

    // 3. Object form on environment.clouds deserializes cleanly into atmosphere.clouds.
    let obj_env: Environment = serde_json::from_value(serde_json::json!({
        "clouds": {
            "baseAltitude": 1800.0,
            "thickness": 3400.0,
            "planetRadius": 250000.0,
            "coverage": 0.68,
            "cloudType": 0.75,
            "density": 1.35,
            "detail": 0.5,
            "erosion": 0.4,
            "curl": 0.6,
            "anvil": 0.55,
            "cirrus": 0.3,
            "cirrusAltitude": 11000.0,
            "multiScatter": 1.2,
            "silverLining": 1.1,
            "wind": [18.0, -9.0],
            "evolution": 0.5,
            "seed": 77,
            "shadows": { "strength": 0.85, "reach": 4000.0 }
        }
    }))
    .unwrap();
    assert_eq!(obj_env.clouds, 0.68);
    let cfg = obj_env.atmosphere.as_ref().unwrap().clouds.unwrap();
    cfg.validate().unwrap();
    assert_eq!(cfg.base_altitude, 1800.0);
    assert_eq!(cfg.planet_radius, Some(250_000.0));
    assert_eq!(cfg.shadows.reach, 4000.0);
    let w = Weather::from(&obj_env);
    assert_eq!(w.clouds, 0.68);
    let res = ResolvedClouds::resolve(&obj_env, &w);
    assert!(res.active && res.shadow_active && res.cirrus_active && res.sky_coupled);
    assert_eq!(res.planet_radius, 250_000.0);
    assert!(res.overcast_factor() > 0.5);
    let cover = |coverage| ResolvedClouds { coverage, erosion: 0.35, ..res }.drawn_cover();
    assert!(cover(0.45) == 0.0 && (0.02..0.1).contains(&cover(0.75)) && cover(1.0) > 0.9);
    assert!(res.mean_transmittance(0.5) < 0.8);

    // 4. Dual object specification on both environment.clouds and atmosphere.clouds is rejected.
    let dup = serde_json::from_value::<Environment>(serde_json::json!({
        "clouds": { "coverage": 0.4 },
        "atmosphere": { "clouds": { "coverage": 0.6 } }
    }));
    assert!(dup.is_err());

    // 5. Authored panorama/constant sky keeps procedural clouds off unless explicitly enabled.
    let mut pano_env = Environment::default();
    pano_env.sky = Some(Sky::default());
    pano_env.clouds = 0.8;
    let pano_w = Weather::from(&pano_env);
    assert!(!ResolvedClouds::resolve(&pano_env, &pano_w).active);
    pano_env.atmosphere = Some(Atmosphere {
        clouds: Some(Clouds {
            enabled: Some(true),
            ..Default::default()
        }),
        ..Default::default()
    });
    let forced = ResolvedClouds::resolve(&pano_env, &pano_w);
    assert!(forced.active && !forced.sky_coupled);

    // 6. Cirrus-only sky (coverage = 0, cirrus > 0) activates without cumulus shadows.
    let cirrus_env: Environment = serde_json::from_value(serde_json::json!({
        "clouds": 0.0,
        "atmosphere": { "clouds": { "cirrus": 0.45, "cirrusAltitude": 10500.0 } }
    }))
    .unwrap();
    let cirrus_res = ResolvedClouds::resolve(&cirrus_env, &Weather::from(&cirrus_env));
    assert!(cirrus_res.active && cirrus_res.cirrus_active && !cirrus_res.shadow_active);

    // 7. Validation catches out-of-range fields cleanly.
    for bad in [
        Clouds { base_altitude: 10.0, ..Default::default() },
        Clouds { thickness: 50.0, ..Default::default() },
        Clouds { planet_radius: Some(1000.0), ..Default::default() },
        Clouds { coverage: Some(1.5), ..Default::default() },
        Clouds { density: 5.0, ..Default::default() },
        Clouds { cirrus_altitude: 500.0, ..Default::default() },
        Clouds { wind: [200.0, 0.0], ..Default::default() },
        Clouds { shadows: CloudShadows { strength: 1.5, reach: 2400.0 }, ..Default::default() },
        Clouds { shadows: CloudShadows { strength: 0.5, reach: 64.0 }, ..Default::default() },
    ] {
        assert!(bad.validate().is_err(), "{bad:?}");
    }

    // 8. Weather interpolation preserves optional cloudType / cloudDensity / cirrus edits.
    let mut wa = Weather::from(&obj_env);
    let mut wb = wa.clone();
    wb.clouds = 0.2;
    wb.cloud_type = Some(0.9);
    wb.cloud_density = Some(2.0);
    wb.cirrus = Some(0.8);
    let mid = wa.mix(&wb, 0.5);
    mid.validate().unwrap();
    assert!((mid.clouds - 0.44).abs() < 1e-5);
    assert!((mid.cloud_type.unwrap() - 0.7).abs() < 1e-5);
    assert!((mid.cloud_density.unwrap() - 1.5).abs() < 1e-5);
    assert!((mid.cirrus.unwrap() - 0.4).abs() < 1e-5);
    // And atmosphere.field clouds lane overrides coverage cleanly.
    wa.clouds = 0.92;
    let field_res = ResolvedClouds::resolve(&obj_env, &wa);
    assert!((field_res.coverage - 0.92).abs() < 1e-5);
}

#[test]
fn atmosphere_allows_up_to_4096_scene_volumes() {
    assert_eq!(MAX_VOLUMES, 64);
    assert_eq!(MAX_SCENE_VOLUMES, 4096);
    let make = |n: usize| Atmosphere {
        volumes: (0..n)
            .map(|i| Volume {
                id: format!("mist_{i}"),
                kind: Medium::Mist,
                center: [i as f32 * 10., 4., 0.],
                ..Default::default()
            })
            .collect(),
        ..Default::default()
    };
    assert!(make(MAX_VOLUMES + 64).validate().is_ok());
    assert!(make(MAX_SCENE_VOLUMES).validate().is_ok());
    let err = make(MAX_SCENE_VOLUMES + 1).validate().unwrap_err();
    assert!(err.contains(&format!("at most {MAX_SCENE_VOLUMES} atmosphere volumes")), "{err}");
}
