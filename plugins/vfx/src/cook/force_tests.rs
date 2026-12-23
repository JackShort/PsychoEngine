//! Analytic controls for framed updates. Expected values are built without
//! the guest's vector or pose functions.
use super::*;
use sim::{Anchor, DT, Environment, Socket, State};

fn doc(update: Value) -> Value {
    json!({"schema":1,"id":"orbitals","emitters":[{
        "id":"dust","capacity":8,"shape":{"type":"point","at":[1,0,0]},
        "spawn":{"bursts":[{"time":0,"count":1}]},"init":{"life":5},
        "update":update,"render":[{"type":"sprite"}]}]})
}

fn near(got: Vec3, want: Vec3) {
    for i in 0..3 {
        assert!((got[i] - want[i]).abs() < 0.00002, "{got:?} != {want:?}")
    }
}

fn turn() -> Anchor {
    // Positive quarter turn about Z followed by unequal basis lengths.
    Anchor {
        position: [5., 4., 3.],
        axes: [[0., 2., 0.], [-3., 0., 0.], [0., 0., 4.]],
    }
}

struct Poses(Option<Anchor>);
impl Environment for Poses {
    fn anchor(&mut self, owner: u32, socket: &Socket) -> Result<Anchor, u32> {
        assert_eq!(owner, 1);
        let mut a = self.0.ok_or(sim::UNAVAILABLE)?;
        if socket.part != 0 {
            // The second bone's center is four metres above the first.
            if socket.node == 2 {
                a.position[1] += 4.
            }
        }
        Ok(a)
    }
    fn pose_tick(&self) -> Option<u32> {
        Some(1)
    }
}

fn begin(p: &Plan, owner: u32, pos: Vec3) -> (Box<State>, u32) {
    let mut state = Box::new(State::EMPTY);
    let reply = state.play(p, 1, 3, pos, owner);
    assert_eq!(reply.status, sim::ACCEPTED);
    (state, reply.handle)
}

fn one_step(doc: &Value, frame: Anchor) -> Check<(Vec3, Vec3)> {
    let system = lower::compile(doc)?;
    let p = &system.plan;
    let (mut state, _) = begin(p, 1, [0.; 3]);
    let mut poses = Poses(Some(frame));
    for tick in 1..=2 {
        state.step(p, tick, &mut poses)
    }
    let row = state.particle(p, 0, 0).unwrap().body;
    Ok((row.position, row.velocity))
}

#[test]
fn default_and_explicit_world_have_identical_compiled_plans() -> Check<()> {
    let mut d = doc(json!([
        {"id":"g","type":"gravity","value":[0,-2,0]},
        {"id":"a","type":"attract"},{"id":"r","type":"repel"},
        {"id":"v","type":"vortex"},{"id":"o","type":"orbit"}]));
    let before = lower::compile(&d)?;
    let raw = before.data();
    let report = before.report(&d);
    for frame in report["emitters"][0]["forceFrames"].as_array().unwrap() {
        assert_eq!(frame["frame"], "world");
        assert_eq!(frame["explicit"], false);
    }
    for m in d["emitters"][0]["update"].as_array_mut().unwrap() {
        m["frame"] = json!("world")
    }
    let world = lower::compile(&d)?;
    assert_eq!(world.data(), raw);
    for m in d["emitters"][0]["update"].as_array_mut().unwrap() {
        m["frame"] = json!("instance")
    }
    let instance = lower::compile(&d)?;
    let plan = &instance.plan;
    assert_eq!(plan.encoded_len(), raw.len());
    assert_ne!(instance.data(), raw);
    for (i, step) in plan.emitters[0].modules[..5].iter().enumerate() {
        assert!(step.op > op::RESPONSE);
        let row = &instance.info[0]["forceFrames"][i];
        assert_eq!(row["frame"], "instance");
        assert_eq!(row["step"], i);
        assert_eq!(row["explicit"], true);
    }
    assert_eq!(instance.info[0]["lastWriter"]["position"], "o");
    Ok(())
}

#[test]
fn reject_unknown_fields_malformed_directions_and_unusable_records() -> Check<()> {
    let bad = [
        json!({"id":"bad","type":"orbit","frame":"local"}),
        json!({"id":"bad","type":"vortex","frame":null}),
        json!({"id":"bad","type":"repel","frame":1}),
        json!({"id":"bad","type":"attract","frame":"World"}),
        json!({"id":"bad","type":"gravity","value":[1,0,0],"frame":["instance"]}),
        json!({"id":"bad","type":"collide","frame":"instance"}),
        json!({"id":"bad","type":"drag","value":1,"frame":"world"}),
        json!({"id":"bad","type":"curlNoise","frame":"world"}),
        json!({"id":"bad","type":"wind","frame":"instance"}),
        json!({"id":"bad","type":"opacityOverLife","keys":[[0,1],[1,0]],"frame":"instance"}),
        json!({"id":"bad","type":"speedLimit","value":2,"frame":"world"}),
    ];
    for input in bad {
        let err = lower::compile(&doc(json!([input]))).err().unwrap();
        assert!(
            err.contains("dust") && err.contains("update.bad.frame"),
            "{err}"
        );
    }
    for axis in [0., 1e-10] {
        let err = lower::compile(&doc(
            json!([{"id":"bad","type":"orbit","axis":[axis,0,0],"frame":"instance"}]),
        ))
        .err()
        .unwrap();
        assert!(err.contains("axis"), "{err}");
    }
    let mut sys = lower::compile(&doc(
        json!([{"id":"test","type":"orbit","frame":"instance"}]),
    ))?;
    let p = &mut sys.plan;
    p.emitters[0].modules[0].mode = 1;
    assert!(!sim::valid(p));
    p.emitters[0].modules[0].mode = 0;
    p.emitters[0].modules[0].b = [0.; 4];
    assert!(!sim::valid(p));
    p.emitters[0].modules[0].op = op::INSTANCE_ORBIT + 1;
    assert!(!sim::valid(p));
    Ok(())
}

#[test]
fn point_axis_and_magnitude_under_nonuniform_scale() -> Check<()> {
    let d = doc(json!([{"id":"spin","type":"orbit","frame":"instance",
        "origin":[0.25,0,0],"axis":[0,1,0],"strength":94.24777960769}]));
    // World axis is -X and center is [5,4.5,3]. Rotate [0,1.5,0] to [0,0,-1.5].
    let (p, v) = one_step(&d, turn())?;
    near(p, [5., 4.5, 1.5]);
    near(v, [0.; 3]);
    let d = doc(json!([{"id":"rise","type":"gravity","value":[3,4,0],"frame":"instance"}]));
    // Transformed acceleration direction is [-12,6,0] with magnitude 5.
    let (_, v) = one_step(&d, turn())?;
    near(v, [-10. * DT / 5f32.sqrt(), 5. * DT / 5f32.sqrt(), 0.]);
    let d = doc(json!([{"id":"spin","type":"vortex","frame":"instance",
        "axis":[0,1,0],"strength":60}]));
    let (_, v) = one_step(&d, turn())?;
    near(v, [0., 0., -1.]);
    for (op, sign) in [("repel", 1.), ("attract", -1.)] {
        let d = doc(json!([{"id":"pull","type":op,"frame":"instance",
           "origin":[1,1,0],"strength":60}]));
        let (_, v) = one_step(&d, turn())?;
        near(v, [sign, 0., 0.]);
    }
    Ok(())
}

#[test]
fn world_gravity_and_local_gravity_in_one_emitter_and_veil() -> Check<()> {
    let mut d = doc(json!([
        {"id":"down","type":"gravity","frame":"world","value":[0,-6,0]},
        {"id":"thrust","type":"gravity","frame":"instance","value":[0,8,0],"param":"power"}]));
    d["params"] = json!({"power":{"type":"number","min":0,"max":1,"default":0.5}});
    let (_, v) = one_step(&d, turn())?;
    near(v, [-4. * DT, -6. * DT, 0.]);
    d["emitters"][0]["shape"] = json!({"type":"line","from":[0,0,0],"to":[1,0,0]});
    d["emitters"][0]["spawn"] = json!({"rate":60});
    d["emitters"][0]["render"] = json!([{"type":"sprite","align":"velocity","appearance":"water"}]);
    let s = lower::compile(&d)?;
    let p = &s.plan;
    let (mut state, h) = begin(p, 1, [0.; 3]);
    let mut poses = Poses(Some(turn()));
    state.step(p, 1, &mut poses);
    assert_eq!(
        state.set(p, h, key("power"), [1., 0., 0., 0.]).status,
        sim::ACCEPTED
    );
    state.step(p, 2, &mut poses);
    near(
        state.particle(p, 0, 0).unwrap().body.velocity,
        [-8. * DT, -6. * DT, 0.],
    );
    let mut veils = [[0.; 24]; 256];
    assert_eq!(state.veils(p, &mut veils), 1);
    near(veils[0][12..15].try_into().unwrap(), [-8., -6., 0.]);
    Ok(())
}

#[test]
fn local_transport_is_independent_of_a_moving_force() -> Check<()> {
    for space in ["world", "local"] {
        let mut d = doc(json!([{"id":"pull","type":"attract","strength":60,"frame":"instance"}]));
        d["emitters"][0]["space"] = json!(space);
        let sys = lower::compile(&d)?;
        let p = &sys.plan;
        let (mut s, h) = begin(p, 0, [6., 0., 0.]);
        s.step(p, 1, &mut sim::Empty);
        assert_eq!(s.place(h, [9., 0., 0.]).status, sim::ACCEPTED);
        s.step(p, 2, &mut sim::Empty);
        let body = s.particle(p, 0, 0).unwrap().body;
        if space == "world" {
            near(body.velocity, [1., 0., 0.]);
            near(body.position, [7. + DT, 0., 0.]);
        } else {
            near(body.velocity, [-1., 0., 0.]);
            near(body.position, [10. - DT, 0., 0.]);
        }
    }
    Ok(())
}

#[test]
fn missing_skips_only_bound_forces_and_collapsed_axis_is_a_noop() -> Check<()> {
    let d = doc(json!([
        {"id":"turn","type":"orbit","axis":[0,1,0],"frame":"instance","strength":90},
        {"id":"move","type":"gravity","value":[0,4,0],"frame":"instance"},
        {"id":"g","type":"gravity","value":[0,-1,0]}]));
    let sys = lower::compile(&d)?;
    let p = &sys.plan;
    let (mut s, h) = begin(p, 1, [0.; 3]);
    let mut pose = turn();
    pose.axes[1] = [0.; 3];
    s.step(p, 1, &mut Poses(Some(pose)));
    s.step(p, 2, &mut Poses(Some(pose)));
    near(
        s.particle(p, 0, 0).unwrap().body.position,
        [5., 6. - DT * DT, 3.],
    );
    s.step(p, 3, &mut Poses(None));
    assert_eq!(s.stats(0).missing_attachments, 1);
    assert_eq!(s.inspect(h).unwrap().attachment_status, sim::UNAVAILABLE);
    near(
        s.particle(p, 0, 0).unwrap().body.velocity,
        [0., -2. * DT, 0.],
    );
    s.step(p, 4, &mut Poses(Some(turn())));
    assert_eq!(s.inspect(h).unwrap().attachment_status, 0);
    assert!(s.particle(p, 0, 0).unwrap().body.velocity[0] < -3.9 * DT);
    Ok(())
}

#[test]
fn weighted_skin_and_socket_centers_include_the_attachment_offset() -> Check<()> {
    let d = doc(
        json!([{"id":"w","type":"orbit","strength":94.24777960769,"axis":[0,0,1],"frame":"instance"}]),
    );
    let sys = lower::compile(&d)?;
    let p = &sys.plan;
    let socket = Socket {
        part: 1,
        node: 2,
        ..Default::default()
    };
    for weighted in [false, true] {
        let (mut s, h) = begin(p, 0, [0.; 3]);
        let offset = [0.5, 0., 0.];
        let reply = if weighted {
            let mut bind = [0.; 16];
            for j in [0, 5, 10, 15] {
                bind[j] = 1.
            }
            bind[12] = 0.5;
            let skin = sim::Skin {
                weights: [0.25, 0.75, 0., 0.],
                nodes: [1, 2, 0, 0],
                inverse_bind: [bind; 4],
            };
            s.skin(h, 1, socket, skin, offset)
        } else {
            s.socket(h, 1, socket, offset)
        };
        assert_eq!(reply.status, sim::ACCEPTED);
        for tick in 1..=2 {
            s.step(p, tick, &mut Poses(Some(turn())))
        }
        // Bone center Y is 8 for the socket, 7+1 from the inverse bind for skin.
        near(s.inspect(h).unwrap().current.position, [5., 9., 3.]);
        near(s.particle(p, 0, 0).unwrap().body.position, [3., 9., 3.]);
        assert_eq!(s.detach(h).status, sim::ACCEPTED);
        s.step(p, 3, &mut sim::Empty);
        near(s.particle(p, 0, 0).unwrap().body.position, [5., 7., 3.]);
    }
    Ok(())
}

#[test]
fn bound_acceleration_requires_history_and_round_trips_through_a_library() -> Check<()> {
    let d = doc(json!([{"id":"push","type":"gravity","value":[0,1,0],"frame":"instance"}]));
    let diagnostic = execute(
        "sample",
        &json!({"effect":d,"ages":[1],"emitter":"dust"}),
        &Files::new(),
    )
    .err()
    .unwrap();
    assert!(
        diagnostic.contains("update[0].frame") && diagnostic.contains("particle"),
        "{diagnostic}"
    );
    let p = lower::compile(&d)?;
    let (export, files) = execute("publish", &json!({"effect":d}), &Files::new())?;
    let library: Value = serde_json::from_slice(&files.last().unwrap().data).unwrap();
    let (readback, restored) = execute("read", &json!({"effect":library}), &Files::new())?;
    assert_eq!(export["digest"], readback["digest"]);
    assert_eq!(restored[1].data, p.data());
    let mut world = d.clone();
    world["emitters"][0]["update"][0]["frame"] = json!("world");
    let mix = library::compose(
        &json!({"id":"pair","members":[
        {"id":"swirl","effect":d},{"id":"drop","effect":world}]}),
        &Files::new(),
    )?;
    let both = lower::compile(&mix)?;
    assert_eq!(both.info[0]["forceFrames"][0]["frame"], "instance");
    assert_eq!(both.info[1]["forceFrames"][0]["frame"], "world");
    Ok(())
}
