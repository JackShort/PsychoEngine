use super::*;
use serde_json::json;

fn request() -> Lens {
    serde_json::from_value(json!({"eye":[0,2,9],"target":[0,2,0],"fov":48,"arm":{}})).unwrap()
}

fn solve(
    previous: &mut Option<Previous>,
    lens: &Lens,
    distance: Option<f32>,
    time: f64,
    cut: bool,
) -> Resolution {
    let hit = distance.map(|distance| Contact {
        distance,
        entity: "oak".into(),
        source: "prop",
    });
    resolve(
        previous,
        &Cast::new(lens).unwrap(),
        lens,
        hit,
        time,
        cut,
        2.,
        None,
    )
}

#[test]
fn close_immediately_and_release_with_the_same_half_life_at_different_cadences() {
    for steps in [1, 15, 30] {
        let mut history = None;
        let lens = request();
        assert_eq!(
            solve(&mut history, &lens, None, 0., false).resolved.eye,
            lens.eye
        );
        let short = solve(&mut history, &lens, Some(4.2), 0.25, false);
        assert!((short.length - 4.).abs() < 0.00001);
        let paused = solve(&mut history, &lens, None, 0.25, false);
        assert_eq!(paused.length, short.length);
        let mut released = paused;
        for k in 1..=steps {
            released = solve(
                &mut history,
                &lens,
                None,
                0.25 + 0.25 * k as f64 / steps as f64,
                false,
            );
        }
        assert!((released.length - 6.5).abs() < 0.0001);
        assert!(!released.reset);
        let next = solve(&mut history, &lens, Some(2.), 0.51, false);
        assert!(next.length < 2.);
    }
}

#[test]
fn clear_zooms_are_immediate_and_discontinuities_forget_the_obstacle() {
    let mut history = None;
    let mut lens = request();
    solve(&mut history, &lens, None, 0., false);
    lens.eye[2] = 20.;
    assert_eq!(
        solve(&mut history, &lens, None, 0.1, false).resolved.eye,
        lens.eye
    );
    for (time, cut) in [(0.22, true), (0.04, false), (2., false)] {
        solve(&mut history, &lens, Some(3.), 0.2, false);
        let reset = solve(&mut history, &lens, None, time, cut);
        assert!(reset.reset);
        assert_eq!(reset.resolved.eye, lens.eye);
    }
}

#[test]
fn padding_is_optional_but_a_minimum_never_overrides_contact() {
    let lens = request();
    let solve = |d| solve(&mut None, &lens, Some(d), 0., false);
    assert_eq!(solve(1.1).length, 1.);
    let limited = solve(0.6);
    assert!(limited.minimum_limited && limited.length < 0.6);
    let blocked = solve(0.);
    assert_eq!(blocked.status, "blockedOrigin");
    assert_eq!(blocked.resolved.eye, lens.eye);
}

#[test]
fn custom_live_planes_also_bound_the_framing_report() {
    let mut raw = json!(request());
    raw["clip"] = json!([2., 12.]);
    let Request { mut lens, clip } = world::parse_json(&raw.to_string()).unwrap();
    lens.arm.as_mut().unwrap().subjects = vec![[0., 2., 8., 0.25], [0., 2., 0., 1.], [0., 2., -5., 0.5]];
    let mut ray = Cast::new(&lens).unwrap();
    assert!(frame_subjects(&ray, &lens, 9., 2., 0.).1.clipped.is_empty());
    ray.planes = crate::lens::planes(clip, None, false, false).unwrap().unwrap();
    assert_eq!(frame_subjects(&ray, &lens, 9., 2., 0.).1.clipped, [0, 2]);
    raw["typo"] = json!(true);
    assert!(world::parse_json::<Request>(&raw.to_string()).is_err());
}

#[test]
fn framing_is_roll_aware_and_never_widens_without_consent() {
    let mut lens = request();
    lens.arm.as_mut().unwrap().subjects = vec![[1.5, 2., 0., 0.25], [0., 2., 0., 1.]];
    let solve = |lens: &Lens| solve(&mut None, lens, Some(3.2), 0., false);
    let wide = solve(&lens);
    assert!(wide.framing.fit);
    assert_eq!(wide.resolved.fov, 48.);
    lens.roll = std::f32::consts::FRAC_PI_2;
    let cropped = solve(&lens);
    assert!(!cropped.framing.fit);
    assert_eq!(cropped.framing.violations, [0]);
    assert_eq!(cropped.resolved.fov, 48.);
    lens.arm.as_mut().unwrap().max_fov = Some(55.);
    assert_eq!(solve(&lens).resolved.fov, 55.);
    assert!(!solve(&lens).framing.fit);
    lens.arm.as_mut().unwrap().max_fov = Some(92.);
    let widened = solve(&lens);
    assert!(widened.framing.fit);
    assert_eq!(widened.resolved.target, lens.target);
    let t = (widened.resolved.fov.to_radians() / 2.).tan() * (1. - 2. * 0.08);
    assert!((t * widened.length - 1.5 - 0.25 * (1. + t * t).sqrt()).abs() < 0.00001);
}

#[test]
fn release_widening_and_report_a_clipped_subject() {
    let mut lens = request();
    let arm = lens.arm.as_mut().unwrap();
    arm.max_fov = Some(95.);
    arm.subjects.push([0., 2., 0., 1.6]);
    let mut history = None;
    let first = solve(&mut history, &lens, Some(3.2), 0., false);
    let later = solve(&mut history, &lens, None, 0.25, false);
    assert!(first.resolved.fov > later.resolved.fov && later.resolved.fov > lens.fov);
    assert!((later.resolved.fov - (first.resolved.fov + lens.fov) / 2.).abs() < 0.0001);
    lens.arm.as_mut().unwrap().max_fov = None;
    assert_eq!(
        solve(&mut history, &lens, None, 0.26, false).resolved.fov,
        lens.fov
    );
    let clipped = solve(&mut history, &lens, Some(1.3), 0.3, false);
    assert_eq!(clipped.status, "cropped");
    assert_eq!(clipped.framing.clipped, [0]);
    assert_eq!(clipped.framing.required_fov, None);
}

#[test]
fn physical_filter_excludes_sensors_and_only_the_named_actor_and_never_changes_the_world() {
    let mut lens = request();
    let mut physics = Physics::default();
    for (name, z, sensor) in [
        ("hero", 0., false),
        ("trigger", 1.5, true),
        ("wall", 3., false),
    ] {
        let body = world::Body {
            sensor,
            ..Default::default()
        };
        physics
            .insert(name, &body, [0., 2., z], [0., 0., 0., 1.])
            .unwrap();
    }
    let before = physics.clone();
    let cast = |lens: &Lens| {
        Cast::new(lens)
            .unwrap()
            .physical(&physics, &Terrain::default())
            .unwrap()
            .unwrap()
    };
    assert_eq!(cast(&lens).entity, "hero");
    lens.arm.as_mut().unwrap().ignore = Some("hero".into());
    let wall = cast(&lens);
    assert_eq!(wall.entity, "wall");
    assert!((wall.distance - 2.05).abs() < 0.001);
    lens.eye = [0., -2., 0.];
    let floor = cast(&lens);
    assert_eq!(floor.entity, GROUND_ID);
    assert!((floor.distance - 1.55).abs() < 0.001);
    assert_eq!(before, physics);
}

#[test]
fn custom_clip_planes_govern_subject_clipping() {
    let mut lens = request();
    lens.arm.as_mut().unwrap().subjects.push([0., 2., -600., 2.]);
    let mut history = None;
    let default_far = solve(&mut history, &lens, None, 0., false);
    assert_eq!(default_far.framing.clipped, [0]);
    lens.far_meters = Some(2000.);
    let extended_far = solve(&mut history, &lens, None, 0.1, true);
    assert!(extended_far.framing.clipped.is_empty());
    assert!(extended_far.framing.fit);
}
