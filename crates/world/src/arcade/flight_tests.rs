use super::{fixtures, *};

fn start(step: &str, parts: Value) -> Run {
    start_under(None, step, parts)
}
fn start_under(parent: Option<&str>, step: &str, parts: Value) -> Run {
    let mut p = fixtures::example();
    p.game.play = Some(Default::default());
    p.scripts.insert("rules".into(), format!("return {{step(f){{{step}}}}}"));
    let mut components = json!({"Driver": {"receive": false}, "Transform": {"translation": [1, 10, 2]}});
    components.as_object_mut().unwrap().extend(parts.as_object().unwrap().clone());
    let mut shell: crate::Entity = serde_json::from_value(json!({"id": "shell", "name": "Shell", "components": components})).unwrap();
    if let Some(id) = parent {
        p.scene.entities.push(serde_json::from_value(json!({"id": id, "name": "Mount", "components": {"Transform": {}}})).unwrap());
        shell.parent = Some(id.into());
        p.game.play = Some(serde_json::from_value(json!({"sdk": {"version": 1, "sceneGraph": true}})).unwrap());
    }
    p.scene.entities.push(shell);
    let code = match parent {
        None => cook_rules(&p.scripts["rules"]),
        Some(_) => crate::sdk::link(&p, &p.scripts["rules"]).and_then(|linked| cook_rules(&linked)),
    }
    .unwrap();
    Run::new(&p, &code, 1, 0).unwrap()
}
fn shell(run: &Run) -> &Presentation {
    &run.state.play.as_ref().unwrap().poses["shell"]
}
fn near(a: [f32; 3], b: [f32; 3]) {
    assert!((0..3).all(|i| (a[i] - b[i]).abs() < 2e-3), "{a:?} is not {b:?}");
}
fn axis(run: &Run, axis: Vec3) -> [f32; 3] {
    (Quat::from_array(shell(run).rotation) * axis).to_array()
}

#[test]
fn a_thrown_actor_follows_the_law_and_is_put_away() {
    let mut run = start(
        "return f.tick===1?{actors:{shell:{snap:true,flight:{velocity:[6,3,0],acceleration:[0,-9.8,0],seconds:1,spin:[0,0,2],hide:true}}}}:{}",
        json!({"Light": {"color": "#ffffff", "lumens": 90, "radius": 5}}),
    );
    run.advance(1).unwrap();
    near(shell(&run).translation, [1., 10., 2.]);
    run.advance(30).unwrap();
    near(shell(&run).translation, [4., 10. + 1.5 - 4.9 * 0.25, 2.]);
    // Two radians a second about its own axis.
    near(axis(&run, Vec3::X), [1f32.cos(), 1f32.sin(), 0.]);
    assert!(shell(&run).visible);
    assert_eq!(run.state.play.as_ref().unwrap().flights.len(), 1);
    run.advance(30).unwrap();
    near(shell(&run).translation, [7., 10. + 3. - 4.9, 2.]);
    assert!(!shell(&run).visible);
    assert_eq!(shell(&run).light.as_ref().unwrap().lumens, 0.);
    assert!(run.state.play.as_ref().unwrap().flights.is_empty());
    // Nothing of it is left in the state.
    assert!(!serde_json::to_string(&run.state).unwrap().contains("flights"));
}
#[test]
fn a_flight_can_face_its_way_or_the_camera() {
    let curve = "curve:[[0,5,0],[0,5,4],[0,5,8],[0,5,12]],seconds:2";
    let mut run = start(&format!("return f.tick===1?{{actors:{{shell:{{flight:{{{curve},face:'way',offset:[0,0,-1],spin:[0,0,3]}}}}}}}}:{{}}"), json!({}));
    run.advance(61).unwrap();
    near(shell(&run).translation, [0., 5., 5.]);
    near(axis(&run, Vec3::Z), [0., 0., 1.]);
    let mut run = start(&format!("return f.tick===1?{{camera:{{eye:[9,5,6],target:[0,5,6],fov:45}},actors:{{shell:{{flight:{{{curve},face:'camera'}}}}}}}}:{{}}"), json!({}));
    run.advance(61).unwrap();
    near(shell(&run).translation, [0., 5., 6.]);
    near(axis(&run, Vec3::Y), [0., 0., -1.]);
    near(axis(&run, Vec3::Z), [1., 0., 0.]);
}
#[test]
fn a_flight_can_be_held_continued_and_given_up() {
    let mut run = start(
        "const way={velocity:[6,0,0],seconds:4}
         if(f.tick===1)return {actors:{shell:{flight:way}}}
         if(f.tick===31)return {actors:{shell:{translation:[1,10,2],flight:{...way,at:.5,hold:true}}}}
         if(f.tick===61)return {actors:{shell:{translation:[1,10,2],flight:{...way,at:.5}}}}
         if(f.tick===91)return {actors:{shell:{flight:null}}}
         if(f.tick===121)return {actors:{shell:{flight:way}}}
         if(f.tick===131)return {actors:{shell:{flight:{hold:true}}}}
         if(f.tick===141)return {actors:{shell:{flight:{hold:false}}}}
         return f.tick===151?{actors:{shell:{translation:[0,0,0]}}}:{}",
        json!({}),
    );
    let mut at = |ticks: u32| {
        run.advance(ticks).unwrap();
        shell(&run).translation[0]
    };
    for (ticks, x) in [(31, 4.), (29, 4.), (30, 6.9), (30, 6.9), (20, 7.9), (10, 8.8), (30, 0.)] {
        let got = at(ticks);
        assert!((got - x).abs() < 0.02, "{got} is not {x}");
    }
    assert!(run.state.play.as_ref().unwrap().flights.is_empty());
}
#[test]
fn a_flight_survives_a_save_and_carries_a_kinematic_body() {
    let body = json!({"Body": {"kind": "kinematic", "shape": {"type": "box", "halfExtents": [0.5, 0.5, 0.5]}, "terrain": false}});
    let step = "return f.tick===1?{actors:{shell:{flight:{velocity:[6,0,0],seconds:2}}}}:{}";
    let mut run = start(step, body);
    run.advance(31).unwrap();
    let saved: crate::State = serde_json::from_value(serde_json::to_value(&run.state).unwrap()).unwrap();
    assert_eq!(saved.play.as_ref().unwrap().flights, run.state.play.as_ref().unwrap().flights);
    let game = run.state.play.as_ref().unwrap();
    near(game.poses["shell"].translation, [4., 10., 2.]);
    near(game.physics.pose("shell").unwrap().translation, [4., 10., 2.]);
}
#[test]
fn a_body_may_fly_faster_than_anything_sweeps() {
    let body = json!({"Body": {"kind": "kinematic", "shape": {"type": "box", "halfExtents": [0.5, 0.5, 0.5]}, "terrain": false}});
    // 80 km in a tenth of a second, and one that starts far from where the actor stands.
    for (flight, places) in [
        ("{curve:[[0,5,0],[20000,5,0],[40000,5,0],[60000,5,0]],seconds:.1}", [0., 10_000., 60_000.]),
        ("{curve:[[900,5,0],[901,5,0],[902,5,0],[903,5,0]],seconds:.1,at:.05}", [901.5, 902., 903.]),
    ] {
        for parent in [None, Some("mount")] {
            let mut run = start_under(parent, &format!("return f.tick===1?{{actors:{{shell:{{flight:{flight}}}}}}}:{{}}"), body.clone());
            for (ticks, x) in [1, 1, 8].into_iter().zip(places) {
                run.advance(ticks).unwrap();
                let game = run.state.play.as_ref().unwrap();
                let (shown, body) = (game.poses["shell"].translation, game.physics.pose("shell").unwrap().translation);
                near(shown, body);
                assert!((shown[0] - x).abs() < 0.1, "{flight}: {shown:?} is not at {x}");
            }
        }
    }
}
#[test]
fn a_flight_that_makes_no_sense_is_refused() {
    let dynamic = json!({"Body": {"kind": "dynamic", "shape": {"type": "box", "halfExtents": [0.5, 0.5, 0.5]}, "terrain": false}});
    for (flight, parts, why) in [
        ("{seconds:1}", json!({}), "either a curve"),
        ("{velocity:[1,0,0]}", json!({}), "needs seconds"),
        ("{velocity:[1,0,0],seconds:0}", json!({}), "flight.seconds"),
        ("{velocity:[1,0,0],seconds:1,at:2}", json!({}), "flight.at"),
        ("{velocity:[1e6,0,0],seconds:1}", json!({}), "leaves the world"),
        ("{velocity:[1,0,0],seconds:1,way:1}", json!({}), "unknown field"),
        ("{velocity:[1,0,0],seconds:1}", dynamic, "dynamic Body"),
    ] {
        let error = start(&format!("return {{actors:{{shell:{{flight:{flight}}}}}}}"), parts).step().map(|_| ()).unwrap_err();
        assert!(error.contains(why), "{flight}: {error}");
    }
}
