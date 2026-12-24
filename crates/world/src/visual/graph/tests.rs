use super::*;
use crate::visual::evaluator::{Channel, Clip, Curve as Easing, Key, Node, Path, Playback, Pose, Rig};
use glam::Mat4;

#[path = "events_tests.rs"]
mod events;

pub(crate) fn clip(seconds: f32) -> MotionClip {
    MotionClip {
        seconds,
        ..Default::default()
    }
}
pub(crate) fn motion() -> Motion {
    let marks = |list: &[(&str, f32)]| {
        list.iter()
            .map(|(name, time)| Marker {
                name: name.to_string(),
                time: *time,
            })
            .collect()
    };
    let mut walk = clip(1.);
    walk.root = vec![[0.; 3], [1.2, 0., 0.]];
    walk.markers = marks(&[("left", 0.25), ("right", 0.75)]);
    let mut run = clip(0.5);
    run.root = vec![[0.; 3], [1.5, 0., 0.]];
    run.markers = marks(&[("left", 0.1), ("right", 0.35)]);
    let mut jump = clip(0.5);
    jump.markers = marks(&[("apex", 0.25), ("land", 0.5)]);
    [
        ("idle", clip(1.)),
        ("walk", walk),
        ("run", run),
        ("jump", jump),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v))
    .collect()
}
pub(crate) fn hero() -> Value {
    json!({
        "parameters":{
            "speed":{"type":"float"},
            "grounded":{"type":"bool","default":true},
            "jump":{"type":"trigger"}
        },
        "entry":"idle",
        "states":{
            "idle":{"clip":"idle"},
            "walk":{"clip":"walk"},
            "jump":{"clip":"jump","looping":false}
        },
        "transitions":[
            {"from":"*","to":"jump","when":[{"parameter":"jump"},{"parameter":"grounded"}],"blend":0.1},
            {"from":"jump","to":"idle","exit":1,"blend":0.2},
            {"from":"idle","to":"walk","when":[{"parameter":"speed","op":">","value":0.1}],"blend":0.2},
            {"from":"walk","to":"idle","when":[{"parameter":"speed","op":"<=","value":0.1}],"blend":0.2,"curve":"linear"}
        ]
    })
}
pub(super) fn compiled(v: Value) -> Compiled {
    Compiled::new(serde_json::from_value(v).unwrap()).unwrap()
}
pub(super) fn send(slot: &mut Option<Box<Machine>>, v: Value) -> Result<()> {
    serde_json::from_value::<Request>(v)
        .map_err(|e| e.to_string())?
        .apply(slot)
}
fn total(m: &Machine) -> f32 {
    m.samples.iter().map(|s| s.weight).sum()
}

#[test]
fn authoring_errors_name_the_state_or_transition() {
    let graph = |v: Value| serde_json::from_value::<Graph>(v).map_err(|e| e.to_string())?.validate();
    graph(hero()).unwrap();
    let edit = |path: &str, value: Value| {
        let mut v = hero();
        let (parent, key) = path.rsplit_once('/').unwrap();
        match v.pointer_mut(parent).unwrap() {
            Value::Array(list) => list[key.parse::<usize>().unwrap()] = value,
            other => other[key] = value,
        }
        graph(v).unwrap_err()
    };
    assert!(edit("/entry", json!("run")).contains("entry"));
    assert!(edit("/states/idle", json!({})).contains("states.idle"));
    assert!(edit("/states/idle/speed", json!(-1)).contains("states.idle"));
    assert!(edit("/states/idle/speedParameter", json!("grounded")).contains("float"));
    assert!(edit("/transitions/1", json!({"from":"jump","to":"idle"})).contains("transitions[1]"));
    assert!(edit("/transitions/2/to", json!("run")).contains("unknown state run"));
    assert!(edit("/transitions/2/when/0/parameter", json!("pace")).contains("unknown parameter"));
    assert!(edit("/transitions/2/when/0/value", json!(true)).contains("condition on speed"));
    assert!(edit("/transitions/0/when/0/op", json!(">")).contains("condition on jump"));
    assert!(edit("/transitions/2/blend", json!(61)).contains("blend"));
    assert!(edit("/parameters/speed/default", json!(1e9)).contains("parameters"));
    assert!(graph(json!({"entry":"a","states":{"a":{"clip":"x","pace":2}}})).is_err());
    let mut many = hero();
    many["states"] = (0..=MAX_STATES)
        .map(|i| (format!("s{i}"), json!({"clip":"idle"})))
        .collect::<serde_json::Map<_, _>>()
        .into();
    assert!(graph(many).unwrap_err().contains("states"));

    let library: Library = serde_json::from_value(json!({"graphs":{"bad id":hero()}})).unwrap();
    assert!(library.validate().unwrap_err().contains("stable ID"));
    let empty = Library::default();
    assert!(empty.is_empty() && serde_json::to_value(&empty).unwrap() == json!({}));
    // Defaults stay out of stored projects.
    let round: Graph = serde_json::from_value(hero()).unwrap();
    assert_eq!(serde_json::to_value(&round).unwrap()["states"]["idle"], json!({"clip":"idle"}));
}

#[test]
fn requests_persist_and_reject_bad_input_without_changes() {
    let mut slot = None;
    assert!(send(&mut slot, json!({"set":{"speed":1}})).unwrap_err().contains("needs an id"));
    send(&mut slot, json!({"id":"hero","set":{"speed":1.5},"fire":["jump"]})).unwrap();
    send(&mut slot, json!({"set":{"grounded":false}})).unwrap();
    let m = slot.as_deref().unwrap();
    assert_eq!(m.params["speed"], Param::Number(1.5));
    assert_eq!(m.params["jump"], Param::Bool(true));
    assert_eq!(m.params["grounded"], Param::Bool(false));
    for bad in [
        json!({"set":{"speed":1e9}}),
        json!({"set":{"no name":1}}),
        json!({"enter":{"state":"idle","blend":-1}}),
        json!({"id":"bad id"}),
    ] {
        let mut copy = slot.clone();
        assert!(send(&mut copy, bad).is_err());
    }
    assert!(send(&mut slot, json!({"unknown":1})).is_err());
    // The same name keeps the cursor. Another name or a reset starts over.
    send(&mut slot, json!({"id":"hero"})).unwrap();
    assert_eq!(slot.as_ref().unwrap().params.len(), 3);
    send(&mut slot, json!({"reset":true})).unwrap();
    assert!(slot.as_ref().unwrap().params.is_empty());
    send(&mut slot, json!({"enabled":false})).unwrap();
    assert!(slot.is_none());

    let graph = compiled(hero());
    let clips = motion();
    send(&mut slot, json!({"id":"hero","set":{"pace":1}})).unwrap();
    let error = slot.as_mut().unwrap().step(&graph, &clips, 1, 1.).unwrap_err();
    assert!(error.contains("no parameter pace"), "{error}");
    send(&mut slot, json!({"reset":true,"set":{"speed":true}})).unwrap();
    let error = slot.as_mut().unwrap().step(&graph, &clips, 1, 1.).unwrap_err();
    assert!(error.contains("finite number"), "{error}");
    send(&mut slot, json!({"reset":true,"enter":"swim"})).unwrap();
    assert!(slot.as_mut().unwrap().step(&graph, &clips, 1, 1.).unwrap_err().contains("no state swim"));
    let mut short = motion();
    short.remove("jump");
    send(&mut slot, json!({"reset":true})).unwrap();
    let error = slot.as_mut().unwrap().step(&graph, &short, 1, 1.).unwrap_err();
    assert!(error.contains("no clip jump"), "{error}");
}

#[test]
fn conditions_exit_times_and_triggers_pick_transitions_on_exact_ticks() {
    let graph = compiled(hero());
    let clips = motion();
    let mut slot = None;
    send(&mut slot, json!({"id":"hero"})).unwrap();
    let mut tick = 0;
    let mut run = |slot: &mut Option<Box<Machine>>, n: u32| {
        let mut lead = None;
        for _ in 0..n {
            tick += 1;
            lead = Some(slot.as_mut().unwrap().step(&graph, &clips, tick, 1.).unwrap());
        }
        (tick, lead.unwrap())
    };

    // Entry binds defaults and plays from the first frame.
    let (_, lead) = run(&mut slot, 1);
    let m = slot.as_deref().unwrap();
    assert_eq!((m.state.as_str(), m.serial, m.since, m.clock), ("idle", 1, 1, 0.));
    assert_eq!(m.params["grounded"], Param::Bool(true));
    assert_eq!((lead.clip.as_str(), lead.seconds), ("idle", 0.));
    assert_eq!(m.samples.len(), 1);
    assert_eq!(m.samples[0].key, [1, 0]);

    // A looping clock wraps on the exact tick and counts the play.
    run(&mut slot, 60);
    let m = slot.as_deref().unwrap();
    assert_eq!((m.clock, m.cycles), (0., 1));
    assert!((m.samples[0].step - 1. / 60.).abs() < 1e-6);

    // The condition holds on tick 62. The source keeps playing under a
    // smoothstep fade and leaves the blend after exactly 0.2 s.
    send(&mut slot, json!({"set":{"speed":1.2}})).unwrap();
    let (at, lead) = run(&mut slot, 1);
    let m = slot.as_deref().unwrap();
    assert_eq!((at, m.state.as_str(), m.since, m.serial), (62, "walk", 62, 2));
    assert_eq!(lead.clip, "walk");
    assert_eq!(m.fades.len(), 1);
    assert_eq!(m.samples.len(), 1, "the destination enters with no weight");
    assert_eq!(m.samples[0].clip, "idle");
    run(&mut slot, 6);
    let m = slot.as_deref().unwrap();
    assert_eq!(m.fades[0].elapsed, 0.1);
    assert_eq!(m.samples.iter().map(|s| (s.clip.as_str(), s.weight)).collect::<Vec<_>>(),
        [("idle", 0.5), ("walk", 0.5)]);
    assert_eq!(m.samples[1].seconds, 0.1);
    assert!((m.root[0] - 0.5 * 1.2 / 60.).abs() < 1e-7, "{:?}", m.root);
    run(&mut slot, 5);
    assert_eq!(slot.as_ref().unwrap().fades.len(), 1);
    run(&mut slot, 1);
    let m = slot.as_deref().unwrap();
    assert!(m.fades.is_empty());
    assert_eq!((m.samples.len(), m.samples[0].weight, m.clock), (1, 1., 0.2));

    // A trigger waits for its other conditions, then is consumed.
    send(&mut slot, json!({"fire":["jump"],"set":{"grounded":false}})).unwrap();
    run(&mut slot, 3);
    let m = slot.as_deref().unwrap();
    assert_eq!((m.state.as_str(), m.params["jump"]), ("walk", Param::Bool(true)));
    send(&mut slot, json!({"set":{"grounded":true}})).unwrap();
    let (at, _) = run(&mut slot, 1);
    let m = slot.as_deref().unwrap();
    assert_eq!((m.state.as_str(), m.params["jump"], m.since), ("jump", Param::Bool(false), at));

    // The any-state rule never re-enters its own destination. A finite
    // clip stops on its last frame and its exit time fires on that tick.
    send(&mut slot, json!({"fire":["jump"]})).unwrap();
    run(&mut slot, 29);
    let m = slot.as_deref().unwrap();
    assert_eq!((m.state.as_str(), m.ended, m.serial), ("jump", false, 3));
    assert!((m.clock - 29. / 60.).abs() < 1e-6);
    let (landed, lead) = run(&mut slot, 1);
    let m = slot.as_deref().unwrap();
    assert_eq!((m.state.as_str(), m.since, landed), ("idle", at + 30, at + 30));
    assert_eq!(m.fades[0].clock, 0.5);
    assert_eq!(lead.clip, "idle");
    // The pending trigger and speed carry on from the new state.
    run(&mut slot, 1);
    let m = slot.as_deref().unwrap();
    assert_eq!((m.state.as_str(), m.fades.len()), ("jump", 2));
    assert!((total(m) - 1.).abs() < 1e-6);
    // The held source stays on its final frame without contributing motion.
    assert_eq!(m.fades[0].clock, 0.5);
}

#[test]
fn interrupted_fades_keep_a_chronological_mix_within_the_budget() {
    let graph = compiled(json!({
        "parameters":{"go":{"type":"trigger"},"pace":{"type":"float","default":1}},
        "entry":"a",
        "states":{
            "a":{"clip":"idle"},
            "b":{"clip":"walk","speedParameter":"pace"},
            "c":{"clip":"jump","speed":0}
        },
        "transitions":[
            {"from":"a","to":"b","when":[{"parameter":"go"}],"blend":1,"curve":"linear"},
            {"from":"b","to":"c","when":[{"parameter":"go"}],"blend":1,"curve":"linear","offset":0.5},
            {"from":"c","to":"a","when":[{"parameter":"go"}],"blend":1,"curve":"linear"}
        ]
    }));
    let clips = motion();
    let mut slot = None;
    send(&mut slot, json!({"id":"mix"})).unwrap();
    let mut tick = 0;
    let mut run = |slot: &mut Option<Box<Machine>>, n: u32| {
        for _ in 0..n {
            tick += 1;
            slot.as_mut().unwrap().step(&graph, &clips, tick, 1.).unwrap();
        }
    };
    run(&mut slot, 1);
    send(&mut slot, json!({"fire":["go"],"set":{"pace":2}})).unwrap();
    run(&mut slot, 30);
    send(&mut slot, json!({"fire":["go"]})).unwrap();
    run(&mut slot, 16);
    // a -> b ran 45 ticks, b -> c ran 15: c covers a quarter of (a, b).
    let m = slot.as_deref().unwrap();
    let shares: Vec<_> = m.samples.iter().map(|s| (s.clip.as_str(), s.weight)).collect();
    assert_eq!(shares, [("idle", 0.25 * 0.75), ("walk", 0.75 * 0.75), ("jump", 0.25)]);
    // The offset starts half way in, a zero speed holds it there and the
    // parameter doubles the fading walk.
    assert_eq!((m.samples[2].seconds, m.samples[2].step), (0.25, 0.));
    assert!((m.samples[1].step - 2. / 60.).abs() < 1e-6);
    assert!((m.root[0] - 0.5625 * 2.4 / 60.).abs() < 1e-7);

    // Keep interrupting. Old sources fall off the front, shares still sum
    // to one and every key stays unique.
    for _ in 0..(MAX_FADES + 4) {
        send(&mut slot, json!({"fire":["go"]})).unwrap();
        run(&mut slot, 1);
        let m = slot.as_deref().unwrap();
        assert!(m.fades.len() <= MAX_FADES);
        assert!((total(m) - 1.).abs() < 1e-5, "{}", total(m));
        let mut keys: Vec<_> = m.samples.iter().map(|s| s.key).collect();
        keys.dedup();
        assert_eq!(keys.len(), m.samples.len());
    }
    assert_eq!(slot.as_ref().unwrap().fades.len(), MAX_FADES);
    run(&mut slot, 60);
    let m = slot.as_deref().unwrap();
    assert!(m.fades.is_empty() && m.samples.len() == 1);

    // An immediate entry discards every fade. A blended one keeps the source.
    send(&mut slot, json!({"enter":{"state":"b","blend":0.5}})).unwrap();
    run(&mut slot, 1);
    assert_eq!(slot.as_ref().unwrap().fades.len(), 1);
    send(&mut slot, json!({"enter":"c"})).unwrap();
    run(&mut slot, 1);
    let m = slot.as_deref().unwrap();
    assert_eq!((m.state.as_str(), m.fades.len(), m.clock), ("c", 0, 0.));
    assert!(m.enter.is_none());
}

fn rig() -> (Rig, Vec<Key>) {
    let slide = |name: &str, first| Clip {
        name: name.into(),
        length: 1.,
        channels: vec![Channel {
            node: 0,
            path: Path::Translation,
            curve: Easing::Linear,
            first,
            count: 2,
        }],
    };
    let key = |time, x| Key {
        time,
        value: [x, 0., 0., 0.],
    };
    (
        Rig {
            nodes: vec![Node::default()],
            clips: vec![slide("idle", 0), slide("walk", 2), slide("jump", 4)],
            ..Default::default()
        },
        vec![key(0., 0.), key(1., 1.), key(0., 0.), key(1., 10.), key(0., 100.), key(1., 100.)],
    )
}
pub(super) fn x(rig: &Rig, keys: &[Key], animation: &Animation) -> f32 {
    let mut pose = Pose::default();
    rig.controlled(
        keys,
        Playback {
            clip: Some(2),
            seconds: 0.,
            speed: 1.,
            looping: true,
            animation: Some(animation),
            model: Mat4::IDENTITY,
        },
        &mut pose,
    );
    pose.world[0].w_axis.x
}

#[test]
fn the_evaluator_blends_resolved_samples_and_recovers_subframes() {
    let (rig, keys) = rig();
    let sample = |clip: &str, seconds, weight, key| Sample {
        clip: clip.into(),
        seconds,
        step: 1. / 60.,
        looping: true,
        weight,
        key: [key, 0],
    };
    let machine = |samples| Machine {
        id: "hero".into(),
        state: "walk".into(),
        samples,
        ..Default::default()
    };
    let with = |m: &Machine| Animation {
        graph: Some(Box::new(m.clone())),
        ..Default::default()
    };
    // The graph replaces the actor's own clip, which would read 100 here.
    let one = machine(vec![sample("walk", 0.5, 1., 2)]);
    assert_eq!(x(&rig, &keys, &with(&one)), 5.);
    let two = machine(vec![sample("idle", 0.5, 0.75, 1), sample("walk", 0.5, 0.25, 2)]);
    assert!((x(&rig, &keys, &with(&two)) - 1.625).abs() < 1e-6);
    let three = machine(vec![
        sample("idle", 0.5, 0.25, 1),
        sample("walk", 0.5, 0.25, 2),
        sample("jump", 0., 0.5, 3),
    ]);
    assert!((x(&rig, &keys, &with(&three)) - (0.125 + 1.25 + 50.)).abs() < 1e-4);
    // A clip the rig lacks holds the rest pose for its share.
    let missing = machine(vec![sample("walk", 0.5, 0.5, 2), sample("swim", 0., 0.5, 3)]);
    assert!((x(&rig, &keys, &with(&missing)) - 2.5).abs() < 1e-6);
    // A machine that has not stepped leaves the actor's clip in charge.
    assert_eq!(x(&rig, &keys, &with(&machine(vec![]))), 100.);

    // Half way between two ticks the clock sits half a step back and a
    // share is half way from its previous value. A new sample grows from 0.
    let old = Presentation {
        animation: Some(with(&machine(vec![sample("idle", 0.5, 1., 1)]))),
        ..Default::default()
    };
    let new = Presentation {
        animation: Some(with(&two)),
        ..Default::default()
    };
    let mixed = interpolate(&new, &old, 0.5).unwrap().graph.unwrap();
    assert_eq!(mixed.samples[0].seconds, 0.5 - 0.5 / 60.);
    assert_eq!((mixed.samples[0].weight, mixed.samples[1].weight), (0.875, 0.125));
    assert_eq!(interpolate(&new, &old, 1.).unwrap().graph.unwrap().samples, two.samples);
    // A wrapped loop interpolates backwards across the seam.
    let wrapped = machine(vec![sample("walk", 0., 1., 2)]);
    let mut seam = wrapped.clone();
    seam.subframe(None, 0.5);
    assert!((x(&rig, &keys, &with(&seam)) - 10. * (1. - 0.5 / 60.)).abs() < 1e-4);
}

fn project() -> crate::Project {
    let mut p = crate::fixtures::example();
    p.game.terrain = Some(crate::Terrain::default());
    p.kits.clear();
    p.game.requirements.clear();
    p.game.play = Some(
        serde_json::from_value(json!({"animation":{"graphs":{"hero":hero()}}})).unwrap(),
    );
    p.scene = serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
        {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"actor","name":"Actor","components":{"Driver":{},"Visual":{"kind":"model","asset":"rig","clip":"idle"}}}
    ]}))
    .unwrap();
    p.assets.insert(
        "rig".into(),
        serde_json::from_value(json!({"format":"model","source":"rig.model","license":"Test","digest":"test",
            "settings":{"motion":motion()}}))
        .unwrap(),
    );
    p
}
pub(crate) fn scripted() -> crate::Project {
    project()
}
pub(crate) fn start(p: &mut crate::Project, src: &str, limit: u32) -> crate::Run {
    p.scripts.insert(p.game.rules.clone(), src.into());
    crate::Run::new(p, &crate::cook_rules(src).unwrap(), limit, 0).unwrap()
}

#[test]
fn gameplay_drives_a_graph_that_survives_seek_and_restore() {
    let mut p = project();
    let src = r#"function step(f){
        const a=f.actors.actor
        const g=a.animation?a.animation.graph:null
        const state=g?g.state:""
        const changes=(f.state.changes||0)+(state!==(f.state.last||"")?1:0)
        const x=(f.state.x||0)+a.rootDelta[0]
        const speed=f.tick>=10&&f.tick<70?1.2:0
        const graph={id:"hero",set:{speed},fire:f.tick===80?["jump"]:[]}
        return {state:{changes,last:state,x,clip:a.clip||"",ended:a.clipEnded},
            actors:{actor:{translation:[x,0,0],animation:{graph}}}}
    } return {step}"#;
    let mut run = start(&mut p, src, 200);
    run.advance(40).unwrap();
    let saved = run.recording();
    let frame = run.state.play.as_ref().unwrap();
    let pose = &frame.poses["actor"];
    let machine = pose.animation.as_ref().unwrap().graph.as_ref().unwrap();
    assert_eq!((machine.state.as_str(), machine.since), ("walk", 10));
    assert_eq!(pose.clip.as_deref(), Some("walk"));
    assert_eq!(pose.seconds, 0.5);
    assert_eq!(frame.state["clip"], "walk");
    run.advance(80).unwrap();
    let frame = run.state.play.as_ref().unwrap();
    // idle, walk, idle, jump, idle.
    assert_eq!(frame.state["changes"], 5);
    assert_eq!(frame.state["last"], "idle");
    let machine = frame.poses["actor"].animation.as_ref().unwrap().graph.as_ref().unwrap();
    assert_eq!((machine.since, machine.serial), (110, 5));
    // Sixty ticks of walking, less the shares lost to both crossfades.
    let x = frame.poses["actor"].translation[0];
    assert!((1.15..1.25).contains(&x), "{x}");
    let digest = run.state.digest();
    run.seek(25).unwrap();
    run.advance(95).unwrap();
    assert_eq!(run.state.digest(), digest);
    run.restore(&saved).unwrap();
    run.advance(80).unwrap();
    assert_eq!(run.state.digest(), digest);

    // Freezing animation holds the cursor and reports no further motion.
    let mut p = project();
    let mut run = start(&mut p, src, 200);
    run.advance(30).unwrap();
    let before = run.state.play.as_ref().unwrap().poses["actor"].clone();
    run.intervene(json!({"freeze":{"systems":["animation"]}})).unwrap();
    run.advance(5).unwrap();
    let frame = run.state.play.as_ref().unwrap();
    assert_eq!(frame.poses["actor"].animation, before.animation);
    let held = frame.state["x"].as_f64().unwrap();
    run.advance(5).unwrap();
    assert_eq!(run.state.play.as_ref().unwrap().state["x"].as_f64().unwrap(), held);
}

#[test]
fn a_run_rejects_graphs_it_cannot_bind() {
    let src = |graph: &str| {
        format!(
            "function step(f){{return {{actors:{{actor:{{animation:{{graph:{graph}}}}}}}}}}} return {{step}}"
        )
    };
    let mut p = project();
    let mut run = start(&mut p, &src("{id:'villain'}"), 10);
    let error = run.advance(1).unwrap_err();
    assert!(error.contains("actors.actor") && error.contains("unknown animation graph villain"), "{error}");
    let mut run = start(&mut p, &src("{id:'hero',set:{mood:1}}"), 10);
    assert!(run.advance(1).unwrap_err().contains("no parameter mood"));
    let mut pose = Presentation::default();
    let both = serde_json::from_value(json!({"graph":{"id":"hero"},"locomotion":{}})).unwrap();
    assert!(pose.animate(None, None, Some(both)).unwrap_err().contains("both own the base pose"));
    assert!(pose.animation.is_none());
    p.game.play.as_mut().unwrap().animation.graphs.get_mut("hero").unwrap().entry = "none".into();
    p.scripts.insert(p.game.rules.clone(), src("{id:'hero'}"));
    let error = crate::Run::new(&p, &crate::cook_rules(&src("{id:'hero'}")).unwrap(), 10, 0)
        .err()
        .unwrap();
    assert!(error.contains("play.animation.graphs.hero"), "{error}");
}

fn gait() -> Value {
    json!({
        "parameters":{"speed":{"type":"float","default":2},"x":{"type":"float"},"z":{"type":"float"}},
        "entry":"move",
        "states":{"move":{"blend":"gait"},"rest":{"clip":"idle"},"strafe":{"blend":"plane"}},
        "blends":{
            "gait":{"kind":"1d","parameter":"speed","children":[
                {"clip":"idle","at":0},{"clip":"walk","at":1},{"clip":"run","at":3}]},
            "plane":{"kind":"2d","parameters":["x","z"],"children":[
                {"clip":"idle","at":[0,0]},{"clip":"walk","at":[0,1]},{"clip":"jump","at":[0,-1]},
                {"clip":"run","at":[1,0]},{"clip":"walk","at":[-1,0]}]}
        },
        "transitions":[
            {"from":"move","to":"rest","when":[{"parameter":"speed","op":"<","value":0.1}],"blend":0.2,"curve":"linear"},
            {"from":"rest","to":"move","when":[{"parameter":"speed","op":">=","value":0.1}],"blend":0.2}
        ]
    })
}
fn shares(tree: &BlendTree, values: &[(&str, f32)]) -> Vec<f32> {
    let params = values
        .iter()
        .map(|(k, v)| (k.to_string(), Param::Number(*v)))
        .collect();
    let mut out = vec![9.];
    tree.weights(&params, &mut out);
    out
}

#[test]
fn blend_weights_are_exact_at_children_and_continuous_between() {
    let graph = compiled(gait()).graph;
    let line = &graph.blends["gait"];
    for (speed, want) in [
        (-5., [1., 0., 0.]),
        (0., [1., 0., 0.]),
        (0.5, [0.5, 0.5, 0.]),
        (1., [0., 1., 0.]),
        (2., [0., 0.5, 0.5]),
        (2.5, [0., 0.25, 0.75]),
        (3., [0., 0., 1.]),
        (99., [0., 0., 1.]),
    ] {
        let got = shares(line, &[("speed", speed)]);
        assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6), "{speed}: {got:?}");
    }
    let single: BlendTree =
        serde_json::from_value(json!({"kind":"1d","parameter":"speed","children":[{"clip":"idle","at":4}]})).unwrap();
    assert_eq!(shares(&single, &[("speed", -1.)]), [1.]);

    let plane = &graph.blends["plane"];
    let at = |x: f32, z: f32| shares(plane, &[("x", x), ("z", z)]);
    for (i, p) in [[0., 0.], [0., 1.], [0., -1.], [1., 0.], [-1., 0.]].into_iter().enumerate() {
        let got = at(p[0], p[1]);
        assert!(got.iter().enumerate().all(|(j, w)| *w == if i == j { 1. } else { 0. }), "{p:?}: {got:?}");
    }
    assert_eq!(at(0., 0.5), [0.5, 0.5, 0., 0., 0.]);
    assert_eq!(at(0.5, 0.), [0.5, 0., 0., 0.5, 0.]);
    // Far outside the authored positions the nearest direction wins.
    assert_eq!(at(0., 40.), [0., 1., 0., 0., 0.]);
    // A diagonal mixes its two neighbours equally and never the far side.
    let diagonal = at(0.5, 0.5);
    assert!((diagonal[1] - diagonal[3]).abs() < 1e-6 && diagonal[2] == 0. && diagonal[4] == 0.);
    // Sweep the plane: shares stay in range, sum to one and move gradually.
    let mut last: Option<Vec<f32>> = None;
    for i in -30..=30 {
        for j in -30..=30 {
            let got = at(i as f32 * 0.05, j as f32 * 0.05);
            assert!(got.iter().all(|w| (0.0..=1.).contains(w)));
            assert!((got.iter().sum::<f32>() - 1.).abs() < 1e-5);
            if let Some(before) = last.as_ref().filter(|_| j > -30) {
                let change = got.iter().zip(before).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
                assert!(change < 0.12, "{i},{j}: {change}");
            }
            last = Some(got);
        }
    }

    let graph = |edit: &dyn Fn(&mut Value)| {
        let mut v = gait();
        edit(&mut v);
        serde_json::from_value::<Graph>(v).map_err(|e| e.to_string()).and_then(|g| g.validate())
    };
    assert!(graph(&|v| v["states"]["move"]["blend"] = json!("none")).unwrap_err().contains("unknown blend none"));
    assert!(graph(&|v| v["states"]["move"]["clip"] = json!("walk")).unwrap_err().contains("either a clip or a blend"));
    assert!(graph(&|v| v["blends"]["gait"]["children"][0]["at"] = json!(2)).unwrap_err().contains("ascending"));
    assert!(graph(&|v| v["blends"]["gait"]["children"] = json!([])).unwrap_err().contains("blends.gait"));
    assert!(graph(&|v| v["blends"]["plane"]["children"][1]["at"] = json!([0, 0])).unwrap_err().contains("distinct"));
    assert!(graph(&|v| v["blends"]["gait"]["parameter"] = json!("pace")).unwrap_err().contains("float parameter"));
    assert!(graph(&|v| v["blends"]["gait"]["kind"] = json!("3d")).is_err());
    assert!(graph(&|v| v["blends"]["gait"]["children"] = json!((0..=MAX_CHILDREN).map(|i| json!({"clip":"idle","at":i})).collect::<Vec<_>>())).is_err());
    let mut short = motion();
    short.remove("run");
    assert!(compiled(gait()).check(&short).unwrap_err().contains("no clip run"));
}

#[test]
fn blended_clips_share_one_phase_through_parameter_changes_and_fades() {
    let graph = compiled(gait());
    let clips = motion();
    let mut slot = None;
    send(&mut slot, json!({"id":"gait"})).unwrap();
    let mut tick = 0;
    let mut run = |slot: &mut Option<Box<Machine>>, n: u32| {
        let mut lead = None;
        for _ in 0..n {
            tick += 1;
            lead = Some(slot.as_mut().unwrap().step(&graph, &clips, tick, 1.).unwrap());
        }
        lead.unwrap()
    };
    // Half walk (1 s), half run (0.5 s): one play of the mix lasts 0.75 s.
    let lead = run(&mut slot, 2);
    let m = slot.as_deref().unwrap();
    let phase = 1. / 60. / 0.75;
    assert!((m.clock - phase).abs() < 1e-7);
    assert_eq!(
        m.samples.iter().map(|s| (s.clip.as_str(), s.weight, s.key)).collect::<Vec<_>>(),
        [("walk", 0.5, [1, 1]), ("run", 0.5, [1, 2])]
    );
    assert!((m.samples[0].seconds - phase).abs() < 1e-7);
    assert!((m.samples[1].seconds - phase * 0.5).abs() < 1e-7);
    assert!((m.samples[1].step - phase * 0.5).abs() < 1e-7);
    // Each clip moves the root by its own stride over the shared phase.
    assert!((m.root[0] - (0.5 * 1.2 + 0.5 * 1.5) * phase).abs() < 1e-7);
    // Equal shares report the first child as the actor's clip.
    assert_eq!(lead.clip, "walk");

    // Both children pass the end of their loop on the same tick.
    run(&mut slot, 43);
    let m = slot.as_deref().unwrap();
    assert_eq!(m.cycles, 0);
    assert!(m.clock > 0.97);
    run(&mut slot, 2);
    let m = slot.as_deref().unwrap();
    assert_eq!(m.cycles, 1);
    assert!(m.samples.iter().all(|s| s.seconds < 0.05 && s.step > 0.), "{:?}", m.samples);
    assert!((m.samples[0].seconds - 2. * m.samples[1].seconds).abs() < 1e-6);

    // Speeding up changes the shares and the rate but never the phase.
    let before = m.clock;
    send(&mut slot, json!({"set":{"speed":3}})).unwrap();
    let lead = run(&mut slot, 1);
    let m = slot.as_deref().unwrap();
    assert!((m.clock - before - 1. / 60. / 0.5).abs() < 1e-6);
    assert_eq!((m.samples.len(), m.samples[0].clip.as_str(), m.samples[0].weight), (1, "run", 1.));
    assert_eq!(lead.clip, "run");
    assert!((lead.seconds - m.clock * 0.5).abs() < 1e-7);

    // A fading blend keeps following its parameters under the fade weight.
    send(&mut slot, json!({"set":{"speed":0}})).unwrap();
    run(&mut slot, 1);
    send(&mut slot, json!({"enter":{"state":"move","blend":0.2},"set":{"speed":0.5}})).unwrap();
    run(&mut slot, 4);
    let m = slot.as_deref().unwrap();
    assert_eq!(m.state, "move");
    assert_eq!(m.fades.iter().map(|f| f.state.as_str()).collect::<Vec<_>>(), ["move", "rest"]);
    assert!((total(m) - 1.).abs() < 1e-6);
    // The first play of `move` and the new one hold the same clips under
    // different keys and clocks.
    let idle: Vec<_> = m.samples.iter().filter(|s| s.clip == "idle").collect();
    assert_eq!(idle.len(), 3);
    assert_ne!(idle[0].key, idle[2].key);
    assert_ne!(idle[0].seconds, idle[2].seconds);

    // A finite blend stops at the end of its play and can exit there.
    let finite = compiled(json!({
        "parameters":{"speed":{"type":"float","default":2.1}},
        "entry":"vault",
        "states":{"vault":{"blend":"gait","looping":false},"rest":{"clip":"idle"}},
        "blends":{"gait":{"kind":"1d","parameter":"speed","children":[{"clip":"walk","at":1.2},{"clip":"run","at":3}]}},
        "transitions":[{"from":"vault","to":"rest","exit":1}]
    }));
    let mut slot = None;
    send(&mut slot, json!({"id":"finite"})).unwrap();
    let mut ticks = 0;
    while slot.as_ref().unwrap().state != "rest" {
        ticks += 1;
        slot.as_mut().unwrap().step(&finite, &clips, ticks, 1.).unwrap();
        assert!(ticks < 60);
    }
    assert!((46..=47).contains(&ticks), "{ticks}");
}

#[test]
fn a_scripted_blend_replays_identically_after_seek() {
    let mut p = project();
    p.game.play.as_mut().unwrap().animation.graphs.insert("gait".into(), serde_json::from_value(gait()).unwrap());
    let src = r#"function step(f){
        const a=f.actors.actor
        const x=(f.state.x||0)+a.rootDelta[0]
        const speed=f.tick<20?0.6:(f.tick<90?0.6+(f.tick-20)*0.03:0)
        return {state:{x,clip:a.clip||""},
            actors:{actor:{translation:[x,0,0],animation:{graph:{id:"gait",set:{speed}}}}}}
    } return {step}"#;
    let mut run = start(&mut p, src, 7);
    run.advance(60).unwrap();
    let frame = run.state.play.as_ref().unwrap();
    let machine = frame.poses["actor"].animation.as_ref().unwrap().graph.as_ref().unwrap();
    let Param::Number(speed) = machine.params["speed"] else { panic!() };
    assert!((speed - 1.8).abs() < 1e-6);
    assert_eq!(machine.samples.iter().map(|s| s.clip.as_str()).collect::<Vec<_>>(), ["walk", "run"]);
    assert_eq!(frame.state["clip"], "walk");
    run.advance(60).unwrap();
    let frame = run.state.play.as_ref().unwrap();
    assert_eq!(frame.poses["actor"].clip.as_deref(), Some("idle"));
    assert!(frame.poses["actor"].translation[0] > 1.);
    let digest = run.state.digest();
    run.seek(47).unwrap();
    run.advance(73).unwrap();
    assert_eq!(run.state.digest(), digest);
}

#[test]
fn graph_inertialize_transitions_avoid_double_clip_evaluation_and_replay_exact() {
    let mut g = hero();
    for t in g["transitions"].as_array_mut().unwrap() {
        t["mode"] = json!("inertialize");
    }
    let compiled = Compiled::new(serde_json::from_value(g).unwrap()).unwrap();
    let clips = motion();
    let (rig, keys) = rig();
    let mut m = Machine { id: "hero".into(), ..Default::default() };

    // Play idle for 20 ticks, then trigger speed > 0.1 -> inertialize into walk (0.2 s).
    for tick in 1..=20 {
        m.step(&compiled, &clips, tick, 1.).unwrap();
    }
    let pose_before = x(&rig, &keys, &Animation { graph: Some(Box::new(m.clone())), ..Default::default() });
    m.params.insert("speed".into(), Param::Number(1.));
    m.step(&compiled, &clips, 21, 1.).unwrap();

    // Only the destination clip is in `samples` and `fades` is empty (no double clip evaluation!).
    assert_eq!(m.state, "walk");
    assert!(m.fades.is_empty());
    assert_eq!(m.samples.len(), 1);
    assert_eq!(m.samples[0].clip, "walk");
    assert!(m.inertialize.is_some());

    let anim_at_cut = Animation { graph: Some(Box::new(m.clone())), ..Default::default() };
    let mut eval_pose = Pose::default();
    let stats = rig.controlled(
        &keys,
        Playback {
            clip: None,
            seconds: 0.,
            speed: 1.,
            looping: true,
            animation: Some(&anim_at_cut),
            model: glam::Mat4::IDENTITY,
        },
        &mut eval_pose,
    );
    // Exact C0 continuity at the cut instant with zero fades!
    assert_eq!((stats.fades, stats.inertialized), (0, 1));
    assert!((eval_pose.world[0].w_axis.x - pose_before).abs() < 0.05, "before {pose_before} vs cut {}", eval_pose.world[0].w_axis.x);

    // Interrupt mid-decay into jump (chaining inertialization) and verify replay from snapshot!
    let snapshot = serde_json::to_string(&m).unwrap();
    for tick in 22..=26 {
        m.step(&compiled, &clips, tick, 1.).unwrap();
    }
    m.params.insert("jump".into(), Param::Bool(true));
    m.step(&compiled, &clips, 27, 1.).unwrap();
    assert_eq!(m.state, "jump");
    assert!(m.fades.is_empty());
    assert!(m.inertialize.as_ref().unwrap().prior.is_some());

    for tick in 28..=60 {
        m.step(&compiled, &clips, tick, 1.).unwrap();
    }
    let end_hash = crate::fingerprint(&m);
    let mut restored: Machine = serde_json::from_str(&snapshot).unwrap();
    for tick in 22..=60 {
        if tick == 27 {
            restored.params.insert("jump".into(), Param::Bool(true));
        }
        restored.step(&compiled, &clips, tick, 1.).unwrap();
    }
    assert_eq!(crate::fingerprint(&restored), end_hash);
}

#[test]
fn large_animation_graph_above_old_caps_validates_and_steps() {
    let mut parameters = serde_json::Map::new();
    for i in 0..80 {
        parameters.insert(format!("p_{i}"), json!({"type": "float", "default": 0.0}));
    }
    let children: Vec<_> = (0..24)
        .map(|i| json!({"clip": format!("blend_clip_{i}"), "at": i as f32}))
        .collect();
    let mut states = serde_json::Map::new();
    states.insert("s_0".into(), json!({"blend": "loco"}));
    for i in 1..128 {
        states.insert(format!("s_{i}"), json!({"clip": format!("clip_{i}")}));
    }
    let mut transitions = Vec::new();
    for i in 0..127 {
        transitions.push(json!({
            "from": format!("s_{i}"),
            "to": format!("s_{}", i + 1),
            "when": [{"parameter": "p_0", "op": ">", "value": (i + 1) as f32}]
        }));
    }
    // Add a multi-condition (> old 8 cap) transition plus > 256 total transitions.
    let conds: Vec<_> = (0..16)
        .map(|i| json!({"parameter": format!("p_{i}"), "op": ">=", "value": 0.0}))
        .collect();
    transitions.push(json!({
        "from": "s_0",
        "to": "s_1",
        "when": conds
    }));
    for i in 0..200 {
        transitions.push(json!({
            "from": format!("s_{}", (i % 120) + 1),
            "to": "s_0",
            "when": [{"parameter": "p_1", "op": ">", "value": (i + 1) as f32}]
        }));
    }
    assert!(transitions.len() > 256);
    let mut events = serde_json::Map::new();
    for i in 1..80 {
        let clip_ev: Vec<_> = (0..8)
            .map(|k| json!({"name": format!("ev_{k}"), "time": 0.1 * k as f32}))
            .collect();
        events.insert(format!("clip_{i}"), Value::Array(clip_ev));
    }
    let spec: Graph = serde_json::from_value(json!({
        "entry": "s_0",
        "parameters": parameters,
        "blends": {
            "loco": {
                "kind": "1d",
                "parameter": "p_0",
                "children": children
            }
        },
        "states": states,
        "transitions": transitions,
        "events": events
    }))
    .unwrap();
    spec.validate().unwrap();
    let compiled = Compiled::new(spec).unwrap();
    let mut clips = Motion::new();
    for i in 0..24 {
        clips.insert(format!("blend_clip_{i}"), MotionClip { seconds: 1.0, ..Default::default() });
    }
    for i in 1..128 {
        clips.insert(format!("clip_{i}"), MotionClip { seconds: 1.0, ..Default::default() });
    }
    let mut m = Machine { id: "large".into(), ..Default::default() };
    m.step(&compiled, &clips, 1, 1.0).unwrap();
    assert_eq!(m.state, "s_0");
    m.step(&compiled, &clips, 2, 1.0).unwrap();
    assert_eq!(m.state, "s_1");
}
