use super::*;

fn sample() -> Value {
    assets::preset("cooling-sparks").unwrap()
}

#[test]
fn named_event_scoped_to_starting_member() -> Check<()> {
    let doc = library::compose(
        &json!({"id":"pair","members":[
            {"id":"one","preset":"cooling-sparks"},
            {"id":"two","preset":"cooling-sparks"}
        ]}),
        &Files::new(),
    )?;
    let system = lower::compile(&doc)?;
    let p = &system.plan;
    let mut state = Box::new(sim::State::EMPTY);
    let handle = state.start(p, key("two"), 2, 3, [0.; 3], 0).handle;
    assert_ne!(handle, 0);
    for tick in 1..=17 {
        state.step(p, tick, &mut sim::Empty)
    }
    let row = state.event(p, 0).unwrap();
    assert_eq!((row.handle, row.name), (handle, key("cooled")));
    assert_eq!(
        (row.source, row.target),
        (key("two.embers"), key("two.sparks"))
    );
    state.step(p, 18, &mut sim::Empty);
    assert_eq!(state.stats(system.emitter("one.sparks")? as usize).live, 0);
    assert_eq!(state.stats(system.emitter("two.sparks")? as usize).live, 2);
    Ok(())
}

#[test]
fn profile_matches_event_tick() -> Check<()> {
    let system = lower::compile(&sample())?;
    let mut frame = json!({"observation":{"tick":17,"frame":1,"extensionQueries":{"tick":17,"rows":[
        {"plugin":"vfx","method":"queuedEvent","args":{"index":0},"tick":17,"cost":{"fuel":32},
            "value":{"tick":17,"version":1,"ordinal":11}}
    ]}}});
    let observed = profile::read(&system, &frame)?;
    assert_eq!(observed["observed"]["events"][0]["value"]["ordinal"], 11);
    assert!(observed["counters"]["unavailable"].is_string());
    frame["observation"]["extensionQueries"]["rows"][0]["value"]["tick"] = json!(16);
    assert!(profile::read(&system, &frame).is_err());
    Ok(())
}

fn missing(mut source: Value, field: &str, value: Value, expected: &str) {
    source["emitters"][0]["events"][0][field] = value;
    let reason = lower::compile(&source)
        .err()
        .expect("invalid module event accepted");
    assert!(reason.contains(expected), "{field}: {reason}");
}

#[test]
fn closed_versioned_named_edges() {
    let mut cycle = sample();
    cycle["emitters"][0]["events"][0]["copy"] = json!({});
    missing(cycle, "emit", json!("embers"), "cyclic child graph");
    for (field, value, why) in [
        ("version", json!(2), "version"),
        ("module", json!("cool"), "module"),
        ("attribute", json!("unknown"), "attribute"),
        ("attribute", json!("size"), "attribute"),
        ("threshold", json!(1.1), "threshold"),
        ("crossing", json!("plateau"), "crossing"),
        ("name", json!("3bad"), "identifier"),
        ("count", json!(257), "count"),
        ("copy", json!({"heat":"missing"}), "copy.missing"),
        ("copy", json!({"missing":"glow"}), "copy.missing"),
        ("on", json!("birth"), "unknown field"),
    ] {
        missing(sample(), field, value, why);
    }
    let mut source = sample();
    source["modules"][1]["attributes"]["glow"]["max"] = json!(0.9);
    assert!(
        lower::compile(&source)
            .err()
            .unwrap()
            .contains("exceed child bounds")
    );
    let mut source = sample();
    let duplicate = source["emitters"][0]["events"][0].clone();
    source["emitters"][0]["events"]
        .as_array_mut()
        .unwrap()
        .push(duplicate);
    assert!(lower::compile(&source).err().unwrap().contains("duplicate"));
    let mut source = sample();
    source["emitters"][0]["events"][0]
        .as_object_mut()
        .unwrap()
        .remove("version");
    assert!(lower::compile(&source).err().unwrap().contains("version"));
}

#[test]
fn bounded_event_plan_and_compatible_lamps() {
    let mut source = sample();
    source["emitters"][1]["render"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"light","transport":"native","radius":2,"lumens":30}));
    let system = lower::compile(&source).unwrap();
    let p = &system.plan;
    assert!(p.has_lights());
    assert_eq!((p.version(), p.encoded_len()), (4, 76320));
    assert_eq!(p.signals[0][0].copy, [0, 0, 1, 0]);
    assert_eq!(sim::STATE_BYTES, 403764);
    let mut state = Box::new(sim::State::EMPTY);
    state.play(p, 1, 3, [0.; 3], 0);
    for tick in 1..=17 {
        state.step(p, tick, &mut sim::Empty);
    }
    assert_eq!(state.lamps(p, |_, _, _, _| {}).submitted, 0);
    state.step(p, 18, &mut sim::Empty);
    assert_eq!(state.lamps(p, |_, _, _, _| {}).submitted, 2);
    let mut raw = system.plan;
    let valid = raw.signals[0][0];
    for bad in [
        Signal { key: 0, ..valid },
        Signal { step: 1, ..valid },
        Signal { lane: 1, ..valid },
        Signal {
            threshold: f32::NAN,
            ..valid
        },
        Signal {
            falling: 3,
            ..valid
        },
        Signal {
            copy: [0, 0, 2, 0],
            ..valid
        },
        Signal {
            copy: [5; 4],
            ..valid
        },
    ] {
        raw.signals[0][0] = bad;
        assert!(!sim::valid(&raw))
    }
    raw.signals[0][0] = valid;
    assert!(sim::valid(&raw));
    raw.emitters[0].events[0].on = 5;
    assert!(!sim::valid(&raw));
    let mut legacy = assets::preset("campfire").unwrap();
    let v2 = lower::compile(&legacy).unwrap();
    assert_eq!((v2.plan.version(), v2.data().len()), (2, 71456));
    legacy["emitters"][3]["render"][0] =
        json!({"type":"light","transport":"native","radius":2,"lumens":30});
    let v3 = lower::compile(&legacy).unwrap();
    assert_eq!((v3.plan.version(), v3.data().len()), (3, 71712));
}

#[test]
fn hold_on_equal_resume_and_inherit_once() {
    let mut source = sample();
    source["emitters"][0]["spawn"]["rate"] = json!(0);
    let s = lower::compile(&source).unwrap();
    let p = &s.plan;
    let mut state = Box::new(sim::State::EMPTY);
    let h = state.play(p, 1, 3, [0.; 3], 0).handle;
    for tick in 1..=16 {
        state.step(p, tick, &mut sim::Empty);
        assert_eq!(state.queued(), 0)
    }
    state.step(p, 17, &mut sim::Empty);
    let row = state.event(p, 0).unwrap();
    assert_eq!(
        (row.kind, row.name, row.emitted, row.count, row.ordinal),
        (4, key("cooled"), 17, 2, 1)
    );
    assert_eq!(row.attributes, [0.5, 0., 0., 0.]);
    assert_eq!(row.parent, state.particle(p, 0, 0).unwrap().id);
    assert_eq!(state.stats(1).live, 0);
    state.step(p, 17, &mut sim::Empty);
    assert_eq!(state.queued(), 1);
    assert_eq!(state.pause(h).status, sim::ACCEPTED);
    for tick in 18..=22 {
        state.step(p, tick, &mut sim::Empty);
        assert_eq!(state.event(p, 0).unwrap().ordinal, 1);
        assert_eq!(state.stats(1).live, 0)
    }
    state.resume(h);
    for tick in 23..=28 {
        state.step(p, tick, &mut sim::Empty);
        assert_eq!(state.stats(1).child_births, 2);
        assert_eq!(state.queued(), 0)
    }
    let child = state.particle(p, 1, 0).unwrap();
    assert_eq!(
        (child.parent, child.born, child.origin),
        (row.parent, 23, row.position)
    );
    assert_eq!(child.body.attrs, [0., 0., 0.5, 0.]);
}

#[test]
fn same_tick_death_preserves_named_payload() {
    let mut src = sample();
    let parent = &mut src["emitters"][0];
    parent["spawn"]["rate"] = json!(0);
    parent["init"]["life"] = json!(1. / 60.);
    parent["events"][0]["threshold"] = json!(0.96875);
    parent["events"]
        .as_array_mut()
        .unwrap()
        .insert(0, json!({"on":"death","emit":"sparks","count":1}));
    let s = lower::compile(&src).unwrap();
    let mut state = Box::new(sim::State::EMPTY);
    let p = &s.plan;
    state.play(p, 1, 0, [0.; 3], 0);
    for tick in 1..=2 {
        state.step(p, tick, &mut sim::Empty)
    }
    assert_eq!(state.stats(0).live, 0);
    assert_eq!(state.queued(), 2);
    let a = state.event(p, 0).unwrap();
    let b = state.event(p, 1).unwrap();
    assert_eq!(
        (a.kind, a.name, a.emitted, a.count),
        (4, key("cooled"), 2, 2)
    );
    assert_eq!((b.kind, b.name, b.emitted, b.count), (2, 0, 2, 1));
    assert_eq!(a.parent, b.parent);
    state.step(p, 3, &mut sim::Empty);
    assert_eq!(state.stats(1).live, 3);
    for (index, glow) in [0.96875, 0.96875, 0.].into_iter().enumerate() {
        let child = state.particle(p, 1, index).unwrap();
        assert_eq!((child.parent, child.body.attrs[2]), (a.parent, glow));
    }
}

#[test]
fn capture_named_step_before_later_writer() {
    // Each tick a later update deliberately resets heat. Both subscriptions
    // must keep their own snapshots, even in a different declaration order.
    let mut src = sample();
    src["emitters"][0]["spawn"]["rate"] = json!(0);
    src["modules"][0]["source"] =
        json!("function cool(p,inputs,dt){return {heat:0.5,size:p.size}}");
    src["modules"][0]["inputs"] = json!({});
    let second = src["modules"][0].clone();
    src["modules"].as_array_mut().unwrap().push(second);
    src["modules"][2]["id"] = json!("warm");
    src["modules"][2]["source"] = json!("function warm(p,inputs,dt){return {heat:1,size:p.size}}");
    src["emitters"][0]["update"]
        .as_array_mut()
        .unwrap()
        .push(json!({"id":"reheat","type":"custom","module":"warm"}));
    let mut warm = src["emitters"][0]["events"][0].clone();
    warm["module"] = json!("reheat");
    warm["name"] = json!("warmed");
    warm["crossing"] = json!("rising");
    warm["threshold"] = json!(1);
    src["emitters"][0]["events"]
        .as_array_mut()
        .unwrap()
        .insert(0, warm);
    let s = lower::compile(&src).unwrap();
    let mut state = Box::new(sim::State::EMPTY);
    let p = &s.plan;
    state.play(p, 1, 0, [0.; 3], 0);
    for tick in 1..=3 {
        state.step(p, tick, &mut sim::Empty)
    }
    let a = state.event(p, 0).unwrap();
    let b = state.event(p, 1).unwrap();
    assert_eq!((a.name, a.ordinal, a.attributes[0]), (key("warmed"), 3, 1.));
    assert_eq!(
        (b.name, b.ordinal, b.attributes[0]),
        (key("cooled"), 4, 0.5)
    );
    assert_eq!(state.particle(p, 1, 0).unwrap().body.attrs[2], 1.);
    assert_eq!(state.particle(p, 1, 2).unwrap().body.attrs[2], 0.5);
}

#[test]
fn bounded_sampling_and_fan_out() {
    let mut src = sample();
    src["emitters"][0]["capacity"] = json!(257);
    src["emitters"][0]["spawn"] = json!({"bursts":[{"time":0,"count":257}]});
    src["emitters"][0]["events"][0]["threshold"] = json!(0.96875);
    let system = lower::compile(&src).unwrap();
    let data = observe::measure(&system, &json!({"seconds":0.05})).unwrap();
    let stream = &data["moduleEvents"];
    assert_eq!(stream["admittedGroups"], 256);
    assert_eq!(stream["samples"].as_array().unwrap().len(), 16);
    assert_eq!(stream["truncated"], true);
    let s = &data["emitters"]["sparks"];
    assert_eq!(s["queueDropped"], 2);
    assert_eq!(s["delivered"], 512);
    assert_eq!(s["admitted"], 48);
    assert_eq!(s["dropped"], 464);
}
