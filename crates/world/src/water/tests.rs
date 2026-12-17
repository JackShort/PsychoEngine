use super::*;
use crate::{
    Landform,
    physics::{Body as Rigid, BodyKind, PhysicsConfig, Shape as Collider},
};
use serde_json::{Value, json};

fn field(value: Value) -> Terrain {
    let t = Terrain {
        form: Landform::Void,
        hydrology: Some(serde_json::from_value(value).unwrap()),
        ..Default::default()
    };
    t.validate().unwrap();
    t
}
fn sea() -> Terrain {
    field(json!({"bodies":[{"id":"channel","kind":"ocean","height":0}]}))
}
fn waves() -> Terrain {
    field(
        json!({"bodies":[{"id":"wind","kind":"ocean","height":0,"flow":[2,1],
        "waves":[{"amplitude":0.2,"direction":[1,0],"wavelength":8,"speed":2}]}]}),
    )
}
fn vessel(shape: Collider) -> Rigid {
    Rigid {
        shape,
        buoyancy: 2.,
        linear_damping: 0.,
        angular_damping: 0.,
        ..Rigid::default()
    }
}
fn body(shape: Collider, rotation: Quat) -> Physics {
    let mut scene = Physics::new(Default::default()).unwrap();
    scene
        .insert("hull", &vessel(shape), [0.; 3], rotation.to_array())
        .unwrap();
    scene
}
fn close(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-5, "{a} != {b}")
}

#[test]
fn decoded_fields_enforce_geometry_ranges_and_budgets() {
    for value in [
        json!({"bodies":[]}),
        json!({"bodies":[{"kind":"river","id":"water","points":[[0,3,1],[0,2,1]],"width":5}]}),
        json!({"bodies":[{"kind":"waterfall","id":"water","top":1,"bottom":2,"edge":[[0,1],[2,3]]}]}),
        json!({"bodies":[{"kind":"lake","id":"lake","radius":[1,0],"center":[2,-2]}]}),
        json!({"bodies":[{"kind":"ocean","id":"sea","waves":[{"amplitude":2,"wavelength":2,"direction":[0,1]}]}]}),
        json!({"bodies":[{"kind":"ocean","id":"a"},{"kind":"lake","id":"a","radius":[2,2],"center":[0,0]}]}),
        json!({"bodies":[{"kind":"ocean","id":"a","oops":1}]}),
        json!({"bodies":[{"kind":"ocean","id":"a"}],"dry":[{"center":[0,0,0],"size":[1,-1,1]}]}),
    ] {
        if let Ok(c) = serde_json::from_value::<Config>(value.clone()) {
            assert!(c.validate().is_err(), "accepted {value}")
        }
    }
    let t = waves();
    let round: Terrain = serde_json::from_value(json!(t)).unwrap();
    assert_eq!(round, t);
}
#[test]
fn traveling_wave_shares_derivatives_and_flow() {
    let t = waves();
    let water = Field::new(&t, -2., None);
    let top = water.sample([2., -0.25, 0.], 0.).unwrap();
    close(top.height, 0.2);
    close(top.depth, 0.45);
    assert!(top.submerged && top.water_depth.is_none());
    close(top.normal[0], 0.);
    close(top.normal[1], 1.);
    let first = water.sample([0., 1., 0.], 0.).unwrap();
    close(first.height, 0.);
    close(first.normal[0] / first.normal[1], -0.2 * TAU / 8.);
    // Current and phase speeds agree, so a drifting particle remains at
    // the same elevation on this traveling wave.
    assert_eq!(first.velocity, [2., 0., 1.]);
    close(water.sample([0., 0., 0.], 1.).unwrap().height, -0.2);
    close(water.rest_height(0., 0.).unwrap(), 0.);
    let gpu = pack(&t, -2., None, 0., [2., -0.25, 0.]);
    assert_eq!(GPU_BYTES, 4096);
    close(gpu[1][1], top.depth);
}
#[test]
fn rotated_lakes_sloped_channels_and_vertical_sheets() {
    let t = field(json!({"bodies":[
        {"kind":"lake","id":"pool","center":[0,0],"radius":[3,1],"yaw":1.5707964,"height":1.5},
        {"kind":"river","id":"run","points":[[8,5,0],[12,4,0],[12,4,4]],"width":2,"speed":2},
        {"kind":"waterfall","id":"spill","edge":[[-2,0],[2,0]],"top":4,"bottom":1.5,"speed":6}
    ],"dry":[{"center":[0,1.5,-2],"size":[1,1,1]}]}));
    let water = Field::new(&t, 0., None);
    assert_eq!(water.sample([0., 0., 2.], 0.).unwrap().kind, Kind::Lake);
    assert!(water.sample([2., 0., 0.], 0.).is_none());
    assert!(water.sample([0., 0., -2.], 0.).is_none());
    let chute = water.sample([10., 4., 0.], 2.).unwrap();
    assert_eq!(chute.id, "run");
    assert_eq!(chute.velocity, [2., -0.5, 0.]);
    close(chute.height, 4.5);
    close(chute.normal[0] / chute.normal[1], 0.25);
    let pour = water.sample([0., 3., 0.], 2.).unwrap();
    assert!(!pour.submerged);
    assert_eq!(pour.kind, Kind::Waterfall);
    assert_eq!(pour.velocity, [0., -6., 0.]);
    let mut world = Physics::new(PhysicsConfig {
        gravity: [0.; 3],
        ..Default::default()
    })
    .unwrap();
    world
        .insert(
            "spray",
            &vessel(Collider::Sphere { radius: 0.15 }),
            [0., 3., 0.],
            Quat::IDENTITY.to_array(),
        )
        .unwrap();
    world.step(&t, 0.).unwrap();
    assert!(world.pose("spray").unwrap().velocity[1] < -0.1);
}
#[test]
fn pressure_restores_a_tilted_hull_and_leaves_neutral_shapes_in_equilibrium() {
    let t = sea();
    for (shape, rotation) in [
        (Collider::Sphere { radius: 1. }, Quat::IDENTITY),
        (
            Collider::Capsule {
                radius: 0.5,
                half_height: 0.8,
            },
            Quat::IDENTITY,
        ),
        (
            Collider::Capsule {
                radius: 0.5,
                half_height: 0.8,
            },
            Quat::from_rotation_z(TAU * 0.25),
        ),
        (
            Collider::Box {
                half_extents: [2., 0.5, 1.],
            },
            Quat::IDENTITY,
        ),
    ] {
        let mut w = body(shape, rotation);
        for _ in 0..120 {
            w.step(&t, 0.).unwrap();
        }
        let p = w.pose("hull").unwrap();
        assert!(
            p.translation.iter().all(|v| v.abs() < 1e-4)
                && p.angular_velocity.iter().all(|v| v.abs() < 1e-4),
            "{p:?}"
        );
    }
    let mut w = body(
        Collider::Box {
            half_extents: [1.6, 0.35, 2.],
        },
        Quat::from_rotation_z(0.2),
    );
    w.step(&t, 0.).unwrap();
    assert!(w.pose("hull").unwrap().angular_velocity[2] < 0.);
    for _ in 0..500 {
        w.step(&t, 0.).unwrap();
    }
    let p = w.pose("hull").unwrap();
    assert!(
        p.rotation[2].abs() < 0.01 && p.translation[1].abs() < 0.01,
        "{p:?}"
    );
}
#[test]
fn following_cutout_excludes_water_without_lifting_the_passenger() {
    let t = field(
        json!({"bodies":[{"id":"sea","kind":"ocean","flow":[3,0],"height":0}],
        "dry":[{"center":[0,0,0],"size":[4,3,4],"follow":"boat"}]}),
    );
    let mut w = Physics::new(Default::default()).unwrap();
    let hull = Rigid {
        mask: 0,
        ..vessel(Collider::Box {
            half_extents: [1.5, 0.4, 1.],
        })
    };
    w.insert("boat", &hull, [0.; 3], Quat::IDENTITY.to_array())
        .unwrap();
    w.insert(
        "bag",
        &vessel(Collider::Sphere { radius: 0.15 }),
        [0.; 3],
        Quat::IDENTITY.to_array(),
    )
    .unwrap();
    for _ in 0..16 {
        w.step(&t, 0.).unwrap();
    }
    let boat = w.pose("boat").unwrap();
    let bag = w.pose("bag").unwrap();
    assert!(
        boat.velocity[0] > 0.55 && boat.translation[1].abs() < 0.01,
        "{boat:?}"
    );
    assert!(
        bag.velocity[0].abs() < 0.00001 && bag.translation[1] < -0.3,
        "{bag:?}"
    );
    let field = Field::new(&t, 0., Some(&w));
    assert!(field.sample(boat.translation, 0.).is_none());
    let mut w = w;
    w.apply(
        "boat",
        crate::BodyAction::Teleport {
            translation: [9., 0., 0.],
            rotation: Quat::IDENTITY.to_array(),
        },
    )
    .unwrap();
    let moved = Field::new(&t, 0., Some(&w));
    assert!(moved.sample([0.; 3], 0.).is_some());
    assert!(moved.sample([9., 0., 0.], 0.).is_none());
}
#[test]
fn wake_is_visual_and_clock_is_checkpointed() {
    let t = waves();
    let mut w = Physics::new(Default::default()).unwrap();
    let ship = Rigid {
        kind: BodyKind::Kinematic,
        velocity: [7., 0., 1.],
        ..vessel(Collider::Box {
            half_extents: [2., 0.5, 1.],
        })
    };
    w.insert("boat", &ship, [0.; 3], Quat::IDENTITY.to_array())
        .unwrap();
    let bare = Field::new(&t, 0., Some(&w));
    let wake = Field::new(&t, 0., Some(&w)).with_wakes(Some(&w), 0.);
    let p = bare.sample([-2., 0., 1.25], 0.).unwrap();
    let q = wake.sample([-2., 0., 1.25], 0.).unwrap();
    assert!(q.wake > 0.1);
    assert_eq!(p.height, q.height);
    assert_eq!(p.normal, q.normal);
    assert_eq!(p.velocity, q.velocity);
    assert_eq!(pack(&t, 0., Some(&w), 0., [0.; 3])[0][3], 1.);
    let mut floating = body(Collider::Sphere { radius: 1. }, Quat::IDENTITY);
    floating.step_at(&t, 0., 120).unwrap();
    let mut copy: Physics = serde_json::from_value(json!(floating)).unwrap();
    for i in 121..220 {
        floating.step_at(&t, 0., i).unwrap();
        copy.step(&t, 0.).unwrap();
        assert_eq!(floating, copy)
    }
}

#[test]
fn drifting_buoy_recovers_after_water_entry_and_stays_afloat() {
    let t = field(json!({"bodies":[{
        "id":"bay","kind":"lake","center":[0,0],"radius":[12,9],"height":0,
        "waves":[
            {"direction":[1,0.4],"amplitude":0.143,"wavelength":5.6,"speed":1.29},
            {"direction":[-0.41,1],"amplitude":0.056,"wavelength":2.57,"speed":1.75}
        ],
        "flow":[0.2,0.17]
    }]}));
    for drag in [2.5, 6.0, 9.0] {
        let mut t = t.clone();
        t.hydrology.as_mut().unwrap().bodies[0].drag = drag;
        let field = Field::new(&t, 0., None);
        let mut w = Physics::new(Default::default()).unwrap();
        let buoy = Rigid {
            buoyancy: 2.1,
            can_sleep: false,
            shape: Collider::Sphere { radius: 0.47 },
            ..Rigid::default()
        };
        w.insert("buoy", &buoy, [-2., 1., 2.4], Quat::IDENTITY.to_array())
            .unwrap();
        for tick in 1..=600 {
            w.step_at(&t, 0., tick).unwrap();
            let p = w.pose("buoy").unwrap();
            let q = field.sample(p.translation, tick as f32 / 60.).unwrap();
            if tick == 45 {
                assert_eq!(p.translation[1] + 0.47 < q.height, drag < 6.);
            }
            if tick == 91 {
                assert!(p.translation[1] > q.height);
            }
            if tick > 105 {
                assert!(
                    (p.translation[1] - q.height).abs() < 0.47,
                    "{tick} {p:?} {q:?}"
                );
            }
        }
        assert!(w.pose("buoy").unwrap().translation[0] > -0.5);
    }
}

/// Generate inputs and expected outputs from independent analytic intersections.
/// Set WATER_PROBES to consume the very same fixtures in tests/water_gpu.mjs.
#[test]
fn gpu_agreement_fixture() {
    let moving = field(
        json!({"bodies":[{"id":"sound","kind":"ocean","height":0.2,"flow":[0.75,-0.4],"waves":[
        {"direction":[1,0.4],"amplitude":0.19,"wavelength":5.6,"speed":1.29},
        {"direction":[-0.41,1],"amplitude":0.056,"wavelength":2.57,"phase":1.25},
        {"direction":[0,1],"amplitude":0.43,"wavelength":31,"speed":3.8,"phase":-0.6}
    ]}],"dry":[{"center":[0,0,0],"size":[3.1,2.6,1.5],"follow":"boat"}]}),
    );
    let basin = field(json!({"bodies":[
        {"id":"lake","kind":"lake","center":[-2,1],"radius":[4.7,2.5],"yaw":0.35,"height":0.1,
        "waves":[{"direction":[-0.41,1],"amplitude":0.12,"wavelength":2.57,"speed":1.7}]},
        {"id":"river","kind":"river","points":[[5,3,-4],[6,2,2],[7,2,4]],"width":2.4,"speed":1.2},
        {"id":"falls","kind":"waterfall","edge":[[-4,-1],[-1,-1]],"top":4,"bottom":0.23,"speed":3.7}
    ],"dry":[{"center":[-1,0,1],"size":[1,1,1.6],"yaw":-0.5}]}));
    let legacy = Terrain::default();
    let mut w = Physics::new(Default::default()).unwrap();
    let ship = Rigid {
        kind: BodyKind::Kinematic,
        velocity: [7., 0., 2.],
        ..vessel(Collider::Box {
            half_extents: [1.55, 0.6, 0.75],
        })
    };
    let orientation = Quat::from_rotation_z(0.3) * Quat::from_rotation_y(-0.35);
    w.insert("boat", &ship, [1., 0.2, 0.5], orientation.to_array())
        .unwrap();
    let mut fixtures = vec![];
    for (t, seconds, eye, falls) in [
        (&moving, 0., [-2., -2., 1.], false),
        (&moving, 41.7, [2., 1., 3.], false),
        (&moving, 153.4, [1., 0.2, 0.5], false),
        (&basin, 1.2, [-2., -1., 0.], true),
        (&basin, 70., [-1., -0.1, 1.], true),
        (&legacy, 0., [5., 1., 0.], false),
    ] {
        let enabled = t.hydrology.is_some();
        let water = Field::new(t, 0., Some(&w)).with_wakes(Some(&w), seconds);
        let mut rays = vec![];
        let mut expected = vec![];
        let depth = water
            .sample(eye, seconds)
            .filter(|_| enabled)
            .map_or(0., |s| s.depth);
        let mut ray = |start: Vec3, dir: Vec3, limit: f32, hit: Option<(Surface, f32)>| {
            rays.push([start.x, start.y, start.z, limit, dir.x, dir.y, dir.z, 0.]);
            let mut e = [0.; 16];
            e[11] = limit;
            e[14] = depth;
            e[15] = u8::from(enabled) as f32;
            if let Some((s, d)) = hit.filter(|(_, d)| enabled && *d < limit) {
                let p = start + dir * d;
                e[..3].copy_from_slice(&p.to_array());
                e[3] = s.kind as u8 as f32;
                e[4..7].copy_from_slice(&s.normal.to_array());
                e[7] = s.edge;
                e[8..11].copy_from_slice(&s.velocity.to_array());
                e[11] = d;
                e[12] = s.foam;
                e[13] = s.wake;
            }
            expected.push(e);
        };
        let grid = if enabled { 8 } else { 1 };
        for i in -grid..=grid {
            for j in -grid..=grid {
                let (x, z) = (i as f32 + 0.143, j as f32 * 0.71 - 0.17);
                let s = water.surface([x, z], seconds);
                ray(
                    vec3(x, 15., z),
                    -Vec3::Y,
                    40.,
                    s.map(|p| (p, 15. - p.height)),
                );
                if !falls && let Some(p) = s {
                    for dir in [Vec3::Y, vec3(-0.47, -0.9, 0.31).normalize()] {
                        ray(vec3(x, p.height, z) - dir * 8., dir, 20., Some((p, 8.)));
                    }
                }
            }
        }
        if falls {
            for y in [0.48, 1., 2.8, 3.95] {
                for x in [-3.9, -2., -1.06] {
                    let p = vec3(x, y, -1.);
                    let s = water.fall(p, None).unwrap();
                    ray(p + Vec3::Z * 6., -Vec3::Z, 10., Some((s, 6.)));
                }
            }
        }
        ray(vec3(-2., 6., 1.), -Vec3::Y, 0.5, None);
        let packed = pack(t, 0., Some(&w), seconds, eye);
        assert_eq!(rays.len(), expected.len());
        assert_eq!(packed[1][1], depth);
        fixtures.push(json!({"frame":[eye[0],eye[1],eye[2],seconds],"packed":packed.as_slice(),"rays":rays,"expected":expected}));
    }
    if let Some(out) = std::env::var_os("WATER_PROBES") {
        std::fs::write(out, serde_json::to_vec(&fixtures).unwrap()).unwrap();
    }
}

#[test]
fn sdk_and_frame_read_the_same_pre_step_wave_and_reject_bad_points() {
    use crate::{Run, cook_rules, fixtures, sdk};
    let mut p = fixtures::example();
    p.game.armies.clear();
    p.game.terrain = Some(waves());
    p.game.play = Some(serde_json::from_value(json!({"sdk":{"version":1}})).unwrap());
    p.kits.clear();
    p.game.requirements.clear();
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,
     "entities":[{"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"raft","name":"Raft","components":{"Driver":{}}}]})).unwrap();
    let src = r#"
    return {step(f){
        const q = { type:"water", point:[2,-1,0] }
        f.request("sensor",q)
        f.request("land",{type:"terrain",point:[2,0]})
        if(f.tick===2){
            f.state.probe=f.results.sensor
            f.state.level=f.results.land.water
            f.state.direct=f.hits.sensor
        }
        return {queries:{sensor:q}}
    }}"#;
    let build = |source: &str| {
        let mut p = p.clone();
        p.scripts.insert(p.game.rules.clone(), source.into());
        let code = cook_rules(&sdk::link(&p, source).unwrap()).unwrap();
        Run::new(&p, &code, 7, 0).unwrap()
    };
    let mut r = build(src);
    r.advance(2).unwrap();
    let state = &r.state.play.as_ref().unwrap().state;
    assert_eq!(state["probe"], state["direct"]);
    assert_eq!(state["probe"]["id"], "wind");
    assert_eq!(state["probe"]["height"], state["level"]);
    assert_eq!(state["probe"]["submerged"], true);
    close(state["level"].as_f64().unwrap() as f32, 0.2);
    for request in [
        "f.request('bad',{type:'water',point:[1,0]});return {}",
        "return {queries:{bad:{type:'water',point:[1,0,10001]}}}",
        "return {queries:{bad:{type:'water',point:[1,0,0],tick:100}}}",
    ] {
        let mut r = build(&format!("return {{step(f){{f.state.foo=1;{request} }} }}"));
        let before = r.state.digest();
        let err = r.step().unwrap_err();
        assert!(err.contains("water"), "{err}");
        assert_eq!(before, r.state.digest());
    }
}

#[test]
fn shoreline_static_navigation_and_authored_samples_agree() {
    let t = field(
        json!({"bodies":[{"kind":"lake","id":"water","height":1,"center":[0,0],"radius":[4,4],
        "waves":[{"direction":[1,0],"amplitude":0.2,"wavelength":8,"speed":2}]}],
        "dry":[{"center":[0,1,0],"size":[2,2,2]}]}),
    );
    let mut t = t;
    t.form = Landform::Flat;
    let water = Field::new(&t, -2., None);
    assert!(water.bank(2., 0.) < 0.);
    assert!(water.bank(4.5, 0.) > 0.);
    assert!(water.sand_fraction(4.5, 0., 0., 0.5) > 0.2);
    assert!(water.sample([2., -1., 0.], 0.).is_none());
    assert!(water.sample([0., 0., 0.], 0.).is_none());
    let top = water.sample([2., 0.1, 0.], 0.).unwrap();
    close(top.depth, 1.1);
    close(top.water_depth.unwrap(), 1.2);
    #[cfg(feature = "compiler")]
    {
        let mut p = crate::fixtures::example();
        p.game.terrain = Some(t);
        p.scene.entities.clear();
        let nav = crate::Navigation::cook(&p);
        let space = crate::geometry::AuthoredSpace::new(&p).unwrap();
        let request =
            serde_json::from_value(json!({"points":[[0,0],[2,0],[4.5,0],[6,0]],"tick":120})).unwrap();
        let v = space.sample(&nav, &request).unwrap();
        assert!(v[0].water_level.is_none());
        assert_eq!(v[0].walkable, Some(true));
        assert_eq!(v[1].walkable, Some(false));
        close(v[1].water_depth.unwrap(), 0.8);
        close(v[1].water_level.unwrap(), 0.8);
        assert!(v[2].sand.unwrap() > 0.2);
        assert_eq!(v[3].walkable, Some(true));
        assert!(v[3].water_level.is_none());
        close(v[3].sand.unwrap(), 0.);
    }
}
