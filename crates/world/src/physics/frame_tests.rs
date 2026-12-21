use super::*;
use crate::Terrain;

fn flat() -> Terrain {
    Terrain::default()
}

fn quat_arr(q: glam::DQuat) -> [f32; 4] {
    q.normalize().to_array().map(|x| x as f32)
}

fn to_local(frame_p: [f32; 3], frame_q: [f32; 4], p: [f32; 3]) -> glam::DVec3 {
    let fp = vec(frame_p);
    let fq = quat(frame_q);
    fq.conjugate() * (vec(p) - fp)
}

#[test]
fn character_walks_and_jumps_inside_translating_spinning_and_tilted_ship_without_drift() {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    let ship_body = Body {
        kind: BodyKind::Kinematic,
        shape: Shape::Box {
            half_extents: [6.0, 0.25, 6.0],
        },
        terrain: false,
        ..Default::default()
    };
    let tilt = glam::DQuat::from_rotation_x(0.45); // ~25.8 deg bank
    let start_pos = [5000.0_f32, 20.0, -3000.0];
    w.insert("ship", &ship_body, start_pos, quat_arr(tilt))
        .unwrap();

    // Place walker standing cleanly on the tilted ship's local deck (+Y = 0.25 + 0.75 = 1.0).
    let local_start = glam::DVec3::new(1.5, 1.0, 0.5);
    let world_start = arr(vec(start_pos) + tilt * local_start);
    let walker_body = Body {
        kind: BodyKind::Kinematic,
        shape: Shape::Capsule {
            radius: 0.25,
            half_height: 0.5,
        },
        terrain: false,
        frame: Some("ship".into()),
        ..Default::default()
    };
    w.insert("walker", &walker_body, world_start, quat_arr(tilt))
        .unwrap();

    // Advance 60 ticks: ship flies at 30 m/s, turns 1.2 rad/s in yaw while banked 25.8 deg.
    // First 20 ticks: stand still (must stay locked to exact local point & turn with ship).
    // Next 20 ticks: walk +X in ship-local space (must advance smoothly along deck).
    // Final 20 ticks: jump up +Y in ship-local space and fall back down under ship-local gravity.
    let mut cur_p = vec(start_pos);
    let mut cur_q = tilt;
    let mut vy_local = 0.0_f64;
    for tick in 1..=60u32 {
        let dt = 1.0 / f64::from(crate::HZ);
        cur_p += glam::DVec3::new(30.0 * dt, 0.0, -18.0 * dt);
        cur_q = (glam::DQuat::from_rotation_y(1.2 * dt) * cur_q).normalize();
        w.apply(
            "ship",
            BodyAction::KinematicTarget {
                translation: arr(cur_p),
                rotation: quat_arr(cur_q),
            },
        )
        .unwrap();

        let disp = if tick <= 20 {
            [0.0, -0.02, 0.0]
        } else if tick <= 40 {
            [0.05, -0.02, 0.0]
        } else {
            if tick == 41 {
                vy_local = 0.09; // ~5.4 m/s jump impulse per tick
            } else {
                vy_local -= 9.81 * dt * dt;
            }
            [0.0, vy_local as f32, 0.0]
        };

        w.apply(
            "walker",
            BodyAction::MoveAndSlide(CharacterMove {
                displacement: disp,
                local_space: true,
                carry: true,
                carry_rotation: true,
                ..Default::default()
            }),
        )
        .unwrap();
        w.step_at(&flat(), -100.0, tick).unwrap();

        let ship = w.pose("ship").unwrap();
        let walker = w.pose("walker").unwrap();
        let loc = to_local(ship.translation, ship.rotation, walker.translation);

        if tick == 20 {
            assert!(
                (loc - local_start).length() < 0.01,
                "stationary passenger drifted inside banked spinning ship: {loc:?} vs {local_start:?}"
            );
            assert!(walker.grounded && walker.support.as_deref() == Some("ship"));
            // Facing must have rotated with the ship's yaw (~0.4 rad over 20 ticks).
            let angle_err = quat(walker.rotation).angle_between(quat(ship.rotation));
            assert!(
                angle_err < 1e-3,
                "passenger orientation failed to rotate with ship: err={angle_err}"
            );
        } else if tick == 40 {
            let expected_x = local_start.x + 20.0 * 0.05;
            assert!(
                (loc.x - expected_x).abs() < 0.02 && (loc.z - local_start.z).abs() < 0.02,
                "local-space walk drifted off ship deck axes: {loc:?} expected x={expected_x}"
            );
            assert!(walker.grounded && walker.support.as_deref() == Some("ship"));
        } else if tick == 44 {
            assert!(
                loc.y > local_start.y + 0.15 && !walker.grounded,
                "mid-air jump inside ship should lift along local up: {loc:?}"
            );
            let expected_x = local_start.x + 20.0 * 0.05;
            assert!(
                (loc.x - expected_x).abs() < 0.03 && (loc.z - local_start.z).abs() < 0.03,
                "mid-air passenger slammed backward instead of riding moving frame: {loc:?}"
            );
        }
    }
}

#[test]
fn dynamic_crate_rides_sleeps_and_bounces_in_local_moving_frame_then_exits_with_momentum() {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    let ship_body = Body {
        kind: BodyKind::Kinematic,
        shape: Shape::Box {
            half_extents: [8.0, 0.25, 8.0],
        },
        terrain: false,
        ..Default::default()
    };
    let tilt = glam::DQuat::from_rotation_z(0.5); // ~28.6 deg roll
    let start_pos = [1000.0_f32, 30.0, 0.0];
    w.insert("ship", &ship_body, start_pos, quat_arr(tilt))
        .unwrap();

    // Dynamic crate placed on the tilted ship deck, bound to the ship's local reference frame.
    let local_rest = glam::DVec3::new(2.0, 0.75, -1.0);
    let world_rest = arr(vec(start_pos) + tilt * local_rest);
    let crate_body = Body {
        kind: BodyKind::Dynamic,
        shape: Shape::Box {
            half_extents: [0.5, 0.5, 0.5],
        },
        mass: 5.0,
        friction: 0.8,
        terrain: false,
        frame: Some("ship".into()),
        ..Default::default()
    };
    w.insert("crate", &crate_body, world_rest, quat_arr(tilt))
        .unwrap();

    let dt = 1.0 / f64::from(crate::HZ);
    let mut cur_p = vec(start_pos);
    let mut cur_q = tilt;

    // 1. Run 80 ticks while ship accelerates, translates at 40 m/s, and spins at 0.9 rad/s.
    //    The crate must stay anchored to its deck spot (zero centrifugal slide) and go to sleep!
    for tick in 1..=80u32 {
        let speed = 20.0 + 0.25 * f64::from(tick); // accelerating!
        cur_p += glam::DVec3::new(speed * dt, 0.0, 0.0);
        cur_q = (glam::DQuat::from_rotation_y(0.9 * dt) * cur_q).normalize();
        w.apply(
            "ship",
            BodyAction::KinematicTarget {
                translation: arr(cur_p),
                rotation: quat_arr(cur_q),
            },
        )
        .unwrap();
        w.step_at(&flat(), -100.0, tick).unwrap();
    }
    let ship_80 = w.pose("ship").unwrap().clone();
    let crate_80 = w.pose("crate").unwrap().clone();
    let loc_80 = to_local(ship_80.translation, ship_80.rotation, crate_80.translation);
    assert!(
        (loc_80 - local_rest).length() < 0.03,
        "dynamic crate slipped or slid centrifugally in moving frame: {loc_80:?} vs {local_rest:?}"
    );
    assert!(
        crate_80.sleeping,
        "resting crate inside moving frame should sleep cleanly"
    );

    // 2. Keep moving the ship while the crate is sleeping (ticks 81..100): must stay asleep & exact!
    for tick in 81..=100u32 {
        cur_p += glam::DVec3::new(40.0 * dt, 0.0, 0.0);
        cur_q = (glam::DQuat::from_rotation_y(0.9 * dt) * cur_q).normalize();
        w.apply(
            "ship",
            BodyAction::KinematicTarget {
                translation: arr(cur_p),
                rotation: quat_arr(cur_q),
            },
        )
        .unwrap();
        w.step_at(&flat(), -100.0, tick).unwrap();
    }
    let ship_100 = w.pose("ship").unwrap().clone();
    let crate_100 = w.pose("crate").unwrap().clone();
    let loc_100 = to_local(ship_100.translation, ship_100.rotation, crate_100.translation);
    assert!(crate_100.sleeping, "sleeping crate should remain asleep while riding moving frame");
    assert!(
        (loc_100 - loc_80).length() < 1e-3,
        "sleeping crate drifted while riding moving frame: {loc_100:?} vs {loc_80:?}"
    );

    // 3. Toss the crate straight up along the tilted deck's local +Y (impulse = 5 kg * 4 m/s = 20 N·s):
    //    must rise along local +Y and land back on the same local (x, z) spot on the spinning deck!
    let up_100 = quat(ship_100.rotation) * glam::DVec3::Y;
    w.apply("crate", BodyAction::Impulse(arr(up_100 * 20.0)))
        .unwrap();
    let mut peak_y = loc_100.y;
    for tick in 101..=170u32 {
        cur_p += glam::DVec3::new(40.0 * dt, 0.0, 0.0);
        cur_q = (glam::DQuat::from_rotation_y(0.9 * dt) * cur_q).normalize();
        w.apply(
            "ship",
            BodyAction::KinematicTarget {
                translation: arr(cur_p),
                rotation: quat_arr(cur_q),
            },
        )
        .unwrap();
        w.step_at(&flat(), -100.0, tick).unwrap();
        let s = w.pose("ship").unwrap();
        let c = w.pose("crate").unwrap();
        let l = to_local(s.translation, s.rotation, c.translation);
        peak_y = peak_y.max(l.y);
    }
    assert!(peak_y > local_rest.y + 0.6, "tossed crate should lift in deck local space: peak={peak_y}");
    let ship_170 = w.pose("ship").unwrap().clone();
    let crate_170 = w.pose("crate").unwrap().clone();
    let loc_170 = to_local(ship_170.translation, ship_170.rotation, crate_170.translation);
    assert!(
        (loc_170 - local_rest).length() < 0.08,
        "tossed crate should land back on same local deck spot: {loc_170:?} vs {local_rest:?}"
    );

    // 4. Checkpoint round-trip parity: serialize/deserialize mid-flight inside the moving frame.
    let saved = serde_json::to_string(&w).unwrap();
    let restored: Physics = serde_json::from_str(&saved).unwrap();
    assert_eq!(w, restored);

    // 5. Release from frame (`Frame(None)`) transfers momentum cleanly into world space.
    w.apply("crate", BodyAction::Frame(None)).unwrap();
    assert_eq!(w.pose("crate").unwrap().frame, None);
    let v_before_exit = vec(w.pose("crate").unwrap().velocity);
    assert!(
        v_before_exit.x > 30.0,
        "released crate should carry the ship's world velocity out of the frame: {v_before_exit:?}"
    );
}

#[test]
fn reference_frame_validation_rejects_cycles_static_bodies_and_missing_targets() {
    let mut w = Physics::new(PhysicsConfig::default()).unwrap();
    let kin = Body {
        kind: BodyKind::Kinematic,
        shape: Shape::Box { half_extents: [2.0; 3] },
        ..Default::default()
    };
    let stat = Body {
        kind: BodyKind::Static,
        shape: Shape::Box { half_extents: [2.0; 3] },
        ..Default::default()
    };
    let dyn_b = Body {
        kind: BodyKind::Dynamic,
        shape: Shape::Sphere { radius: 0.5 },
        ..Default::default()
    };
    w.insert("ship", &kin, [0.; 3], IDENTITY).unwrap();
    w.insert("wall", &stat, [5., 0., 0.], IDENTITY).unwrap();
    w.insert("box", &dyn_b, [0., 3., 0.], IDENTITY).unwrap();
    w.insert("ball", &dyn_b, [1., 3., 0.], IDENTITY).unwrap();

    // Self-frame, unknown target, and static body in frame must fail.
    assert!(w.apply("ship", BodyAction::Frame(Some("ship".into()))).is_err());
    assert!(w.apply("box", BodyAction::Frame(Some("ghost".into()))).is_err());
    assert!(w.apply("wall", BodyAction::Frame(Some("ship".into()))).is_err());

    // Valid attachment works, and chaining a third body onto an already-framed body fails.
    w.apply("box", BodyAction::Frame(Some("ship".into()))).unwrap();
    assert!(w.apply("ball", BodyAction::Frame(Some("box".into()))).is_err());
    assert_eq!(w.pose("box").unwrap().frame.as_deref(), Some("ship"));

    // Removing the frame body cleanly clears pose.frame on passengers.
    w.remove("ship").unwrap();
    assert_eq!(w.pose("box").unwrap().frame, None);
}

#[test]
fn psychoscript_boards_walks_in_local_space_and_disembarks_moving_frame() {
    use crate::{Components, Entity, Play, Transform, Visual};
    let mut p = crate::fixtures::example();
    p.scene.entities.retain(|e| e.components.camera.is_some());
    p.game.armies.clear();
    p.kits.clear();
    p.game.requirements.clear();
    p.game.terrain = Some(Terrain {
        form: crate::Landform::Void,
        ..Default::default()
    });
    p.game.play = Some(Play {
        physics: PhysicsConfig {
            gravity: [0., -9.81, 0.],
            ..Default::default()
        },
        ..Default::default()
    });
    let mk = |id: &str, at: [f32; 3], body: Body| Entity {
        id: id.into(),
        name: id.into(),
        parent: None,
        tags: vec![],
        components: Components {
            transform: Transform {
                translation: at,
                ..Default::default()
            },
            visual: Some(Visual {
                kind: "box".into(),
                ..Default::default()
            }),
            body: Some(body),
            ..Default::default()
        },
    };
    p.scene.entities.push(mk(
        "ship",
        [0., 10., 0.],
        Body {
            kind: BodyKind::Kinematic,
            shape: Shape::Box { half_extents: [6., 0.25, 6.] },
            terrain: false,
            ..Default::default()
        },
    ));
    p.scene.entities.push(mk(
        "walker",
        [0., 11.15, 0.],
        Body {
            kind: BodyKind::Kinematic,
            shape: Shape::Capsule { radius: 0.3, half_height: 0.6 },
            terrain: false,
            ..Default::default()
        },
    ));
    p.scripts.insert(
        "game".into(),
        r#"return {
            step(f) {
                const dt = f.dt;
                const x = f.tick * 0.4;
                const yaw = f.tick * 0.02;
                const q = [0, Math.sin(yaw * 0.5), 0, Math.cos(yaw * 0.5)];
                const walker = {
                    actions: [{
                        type: "moveAndSlide",
                        value: { displacement: [0, -0.02, -0.05], localSpace: true, carryRotation: true }
                    }]
                };
                if (f.tick === 1) walker.frame = "ship";
                if (f.tick === 30) walker.frame = null;
                return {
                    state: { seenFrame: f.actors.walker.frame || null },
                    actors: {
                        ship: { translation: [x, 10, 0], rotation: q },
                        walker
                    }
                };
            }
        }"#.into(),
    );
    let code = crate::cook_rules(&p.scripts["game"]).unwrap();
    let mut run = crate::Run::new(&p, &code, 1, 0).unwrap();
    for _ in 0..20 {
        run.step().unwrap();
    }
    let game = run.state.play.as_ref().unwrap();
    assert_eq!(game.state["seenFrame"], serde_json::json!("ship"));
    let ship_p = game.physics.pose("ship").unwrap();
    let walk_p = game.physics.pose("walker").unwrap();
    assert_eq!(walk_p.frame.as_deref(), Some("ship"));
    let loc = to_local(ship_p.translation, ship_p.rotation, walk_p.translation);
    assert!(
        loc.x.abs() < 0.05 && loc.z < -0.8 && (loc.y - 1.15).abs() < 0.05,
        "scripted walker should advance cleanly along ship -Z: {loc:?}"
    );
    for _ in 0..10 {
        run.step().unwrap();
    }
    assert_eq!(run.state.play.as_ref().unwrap().physics.pose("walker").unwrap().frame, None);
}
