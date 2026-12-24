use super::*;

fn stride() -> Value {
    json!({
        "parameters":{"jump":{"type":"trigger"},"speed":{"type":"float","default":1.5}},
        "entry":"walk",
        "states":{
            "walk":{"clip":"walk"},
            "jump":{"clip":"jump","looping":false},
            "gait":{"blend":"gait"}
        },
        "blends":{"gait":{"kind":"1d","parameter":"speed","children":[
            {"clip":"walk","at":1},{"clip":"run","at":3}]}},
        "transitions":[
            {"from":"walk","to":"jump","when":[{"parameter":"jump"}],"blend":1}
        ],
        "events":{
            "walk":[{"name":"start","time":0},{"name":"mid","time":0.255}],
            "jump":[{"name":"takeoff","time":0}]
        }
    })
}
struct Player {
    graph: Compiled,
    clips: Motion,
    slot: Option<Box<Machine>>,
    tick: u32,
    rate: f32,
    /// Tick, name, clip, position in the tick and weight of everything fired.
    log: Vec<(u32, String, String, f32, f32)>,
}
impl Player {
    fn new(graph: Value) -> Self {
        let mut slot = None;
        send(&mut slot, json!({"id":"stride"})).unwrap();
        Self {
            graph: compiled(graph),
            clips: motion(),
            slot,
            tick: 0,
            rate: 1.,
            log: vec![],
        }
    }
    fn send(&mut self, v: Value) {
        send(&mut self.slot, v).unwrap()
    }
    fn run(&mut self, n: u32) -> &Machine {
        for _ in 0..n {
            self.tick += 1;
            let m = self.slot.as_mut().unwrap();
            m.step(&self.graph, &self.clips, self.tick, self.rate).unwrap();
            assert!(m.events.windows(2).all(|pair| pair[0].at <= pair[1].at));
            assert!(m.events.iter().all(|e| e.at > 0. && e.at <= 1.));
            for e in &m.events {
                self.log.push((self.tick, e.name.clone(), e.clip.clone(), e.at, e.weight));
            }
        }
        self.slot.as_deref().unwrap()
    }
    fn count(&self, name: &str) -> usize {
        self.log.iter().filter(|e| e.1 == name).count()
    }
    fn ticks(&self, name: &str) -> Vec<u32> {
        self.log.iter().filter(|e| e.1 == name).map(|e| e.0).collect()
    }
}

#[test]
fn a_marker_fires_once_on_the_tick_that_passes_it() {
    let mut p = Player::new(stride());
    // Entering at time zero meets the marker there.
    let m = p.run(1);
    assert_eq!(m.events.len(), 1);
    assert_eq!(
        (m.events[0].name.as_str(), m.events[0].state.as_str(), m.events[0].clip.as_str(), m.events[0].at),
        ("start", "walk", "walk", 1.)
    );
    // A marker on a tick boundary belongs to the tick that reaches it.
    assert!(p.run(14).events.is_empty());
    let m = p.run(1);
    assert_eq!((m.clock, m.events.len()), (0.25, 1));
    assert_eq!((m.events[0].name.as_str(), m.events[0].time, m.events[0].at), ("left", 0.25, 1.));
    // One inside a tick reports where: 0.255 s is 0.3 of the way from 0.25.
    let m = p.run(1);
    assert_eq!(m.events[0].name, "mid");
    assert!((m.events[0].at - 0.3).abs() < 1e-4, "{}", m.events[0].at);
    assert_eq!(m.events[0].weight, 1.);
    // Three more loops: every marker once per loop, the seam included.
    p.run(180 - 17 + 1);
    assert_eq!(p.ticks("left"), [16, 76, 136]);
    assert_eq!(p.ticks("mid"), [17, 77, 137]);
    assert_eq!(p.ticks("right"), [46, 106, 166]);
    assert_eq!(p.ticks("start"), [1, 61, 121, 181]);

    // A stopped clock fires nothing. A fractional rate still fires each
    // marker once per loop.
    p.log.clear();
    p.rate = 0.;
    p.run(30);
    assert!(p.log.is_empty());
    p.rate = 0.37;
    p.run(1622);
    let loops = p.slot.as_ref().unwrap().cycles as usize - 3;
    assert_eq!(loops, 10);
    for name in ["start", "left", "mid", "right"] {
        assert_eq!(p.count(name), loops, "{name}");
    }
    // Several loops inside one tick report every pass, earliest first and
    // within the per-tick budget.
    p.rate = 32.;
    p.send(json!({"enter":"walk"}));
    p.run(1);
    p.log.clear();
    let m = p.run(31);
    // 31 ticks at 32 times speed play 16.53 loops from the first frame.
    assert_eq!(m.cycles, 16);
    assert_eq!((p.count("left"), p.count("right"), p.count("start")), (17, 16, 16));
    let fast = compiled({
        let mut v = stride();
        v["states"]["walk"]["speed"] = json!(32);
        v
    });
    let mut m = Machine {
        id: "fast".into(),
        ..Default::default()
    };
    m.step(&fast, &motion(), 1, 32.).unwrap();
    m.step(&fast, &motion(), 2, 32.).unwrap();
    // 17.07 loops * 4 markers = 68 events fire cleanly (> old 64 cap) without truncation.
    assert!(m.events.len() > 64 && m.events.len() < MAX_FIRED, "got {}", m.events.len());
    assert!(m.events.windows(2).all(|pair| pair[0].at <= pair[1].at));

    // Extreme sub-tick wrap with dense markers still caps cleanly at MAX_FIRED (512).
    let dense_fast = compiled({
        let mut v = stride();
        v["states"]["walk"]["speed"] = json!(32);
        v["events"]["walk"] = json!((0..40)
            .map(|i| json!({"name": format!("m_{i}"), "time": (i as f32) * 0.02}))
            .collect::<Vec<_>>());
        v
    });
    let mut capped = Machine {
        id: "fast_cap".into(),
        ..Default::default()
    };
    capped.step(&dense_fast, &motion(), 1, 32.).unwrap();
    capped.step(&dense_fast, &motion(), 2, 32.).unwrap();
    assert_eq!(capped.events.len(), MAX_FIRED);
    assert!(capped.events.windows(2).all(|pair| pair[0].at <= pair[1].at));
}

#[test]
fn transitions_and_jumps_fire_only_what_actually_played() {
    let mut p = Player::new(stride());
    p.run(15);
    // The trigger lands on the tick that walks over `left`. That tick
    // played the walk, so its marker counts. The jump enters on its first
    // frame with no weight yet.
    p.send(json!({"fire":["jump"]}));
    let m = p.run(1);
    assert_eq!(m.state, "jump");
    let got: Vec<_> = m
        .events
        .iter()
        .map(|e| (e.name.as_str(), e.state.as_str(), e.weight))
        .collect();
    assert_eq!(got, [("left", "walk", 1.), ("takeoff", "jump", 0.)]);
    // The walk keeps playing under the one-second fade and passes `mid`
    // and `right`. A fading source never fires.
    p.log.clear();
    p.run(40);
    assert_eq!(p.log.iter().map(|e| (e.0, e.1.as_str())).collect::<Vec<_>>(), [(31, "apex"), (46, "land")]);
    assert!(p.log[0].4 > 0. && p.log[0].4 < 1.);
    // A finished clip holds its last frame without repeating the end marker.
    assert!(p.slot.as_ref().unwrap().ended);
    assert_eq!(p.count("land"), 1);

    // Jumping into a clip skips the markers before the entry point and
    // fires one that sits exactly on it.
    p.log.clear();
    p.send(json!({"enter":{"state":"walk","offset":0.5}}));
    p.run(1);
    assert!(p.log.is_empty());
    p.run(20);
    assert_eq!(p.log.iter().map(|e| e.1.as_str()).collect::<Vec<_>>(), ["right"]);
    p.log.clear();
    p.send(json!({"enter":{"state":"walk","offset":0.25}}));
    let m = p.run(1);
    assert_eq!((m.clock, p.ticks("left").len()), (0.25, 1));
    p.run(1);
    assert_eq!((p.count("left"), p.count("mid")), (1, 1));
    // Restarting the graph replays the entry marker and nothing else.
    p.log.clear();
    p.send(json!({"reset":true}));
    p.run(1);
    assert_eq!(p.log.iter().map(|e| e.1.as_str()).collect::<Vec<_>>(), ["start"]);
}

#[test]
fn a_blend_reports_markers_from_its_dominant_child_or_all_of_them() {
    let cycle = |mode: Option<&str>, speed: f32| {
        let mut v = stride();
        v["entry"] = json!("gait");
        if let Some(mode) = mode {
            v["blends"]["gait"]["events"] = json!(mode);
        }
        let mut p = Player::new(v);
        p.send(json!({"set":{"speed":speed}}));
        // One whole play of the mix.
        while p.run(1).cycles == 0 {}
        p
    };
    // Three quarters walk: only the walk's stride is reported, once each,
    // although the run passes its own markers in the same play.
    let p = cycle(None, 1.5);
    let got: Vec<_> = p.log.iter().map(|e| (e.1.as_str(), e.2.as_str(), e.4)).collect();
    assert_eq!(got, [
        ("start", "walk", 0.75), ("left", "walk", 0.75), ("mid", "walk", 0.75),
        ("right", "walk", 0.75), ("start", "walk", 0.75),
    ]);
    // Past the half way point the run takes over.
    let p = cycle(Some("dominant"), 2.5);
    assert_eq!(p.log.iter().map(|e| (e.1.as_str(), e.2.as_str())).collect::<Vec<_>>(),
        [("left", "run"), ("right", "run")]);
    // `all` reports both children with their shares for gameplay to filter.
    let p = cycle(Some("all"), 1.5);
    let of = |clip: &str| p.log.iter().filter(|e| e.2 == clip).map(|e| (e.1.as_str(), e.4)).collect::<Vec<_>>();
    assert_eq!(of("run"), [("left", 0.25), ("right", 0.25)]);
    assert_eq!(of("walk").len(), 5);
    // Both feet land in the same order in either clip.
    let order: Vec<_> = p.log.iter().filter(|e| e.1 == "left" || e.1 == "right").map(|e| e.1.as_str()).collect();
    assert_eq!(order, ["left", "left", "right", "right"]);
    assert!(cycle(Some("none"), 1.5).log.is_empty());
}

#[test]
fn authored_events_are_checked_against_the_graph_and_the_model() {
    let graph = |edit: &dyn Fn(&mut Value)| {
        let mut v = stride();
        edit(&mut v);
        serde_json::from_value::<Graph>(v).map_err(|e| e.to_string()).and_then(|g| g.validate())
    };
    graph(&|_| ()).unwrap();
    assert!(graph(&|v| v["events"]["swim"] = json!([])).unwrap_err().contains("events.swim: no state plays"));
    assert!(graph(&|v| v["events"]["walk"][0]["name"] = json!("two words")).unwrap_err().contains("events.walk"));
    assert!(graph(&|v| v["events"]["walk"][0]["time"] = json!(-1)).unwrap_err().contains("events.walk"));
    assert!(graph(&|v| v["events"]["walk"][0]["frame"] = json!(3)).is_err());
    assert!(graph(&|v| v["blends"]["gait"]["events"] = json!("loudest")).is_err());
    // A time past the end of the clip is only known once a model is bound.
    let late = compiled({
        let mut v = stride();
        v["events"]["jump"][0]["time"] = json!(0.75);
        v
    });
    let error = late.check(&motion()).unwrap_err();
    assert!(error.contains("takeoff") && error.contains("past the end of clip jump"), "{error}");
    // Authored defaults stay out of the stored graph.
    let stored = serde_json::to_value(&compiled(stride()).graph).unwrap();
    assert_eq!(stored["blends"]["gait"].get("events"), None);
}

#[test]
fn events_reach_gameplay_once_through_seek_restore_and_freeze() {
    let mut p = scripted();
    p.game.play.as_mut().unwrap().animation.graphs.insert("stride".into(), serde_json::from_value(stride()).unwrap());
    // Count through both views: the marker names every actor already has,
    // and the detailed rows on the graph.
    let src = r#"function step(f){
        const a=f.actors.actor
        const g=a.animation?a.animation.graph:null
        const events=g&&g.events?g.events:[]
        const left=(f.state.left||0)+a.markers.filter(n=>n==="left").length
        const all=(f.state.all||0)+a.markers.length
        const rows=(f.state.rows||0)+events.length
        const last=events.length?events[events.length-1]:f.state.last||null
        const fire=f.tick===100?["jump"]:[]
        return {state:{left,all,rows,last},actors:{actor:{animation:{graph:{id:"stride",fire}}}}}
    } return {step}"#;
    let mut run = start(&mut p, src, 3);
    run.advance(50).unwrap();
    let saved = run.recording();
    run.advance(110).unwrap();
    let frame = run.state.play.as_ref().unwrap();
    // The walk is entered on tick 1 and left on tick 100, 1.65 s in:
    // `start`, `left` and `mid` twice each and `right` once. Then takeoff,
    // apex and land.
    assert_eq!(frame.state["left"], 2);
    assert_eq!(frame.state["all"], frame.state["rows"]);
    assert_eq!(frame.state["all"], 2 + 2 + 2 + 1 + 3);
    assert_eq!(frame.state["last"]["name"], "land");
    assert_eq!(frame.state["last"]["state"], "jump");
    let digest = run.state.digest();
    let expected = frame.state.clone();
    run.seek(15).unwrap();
    run.advance(145).unwrap();
    assert_eq!(run.state.digest(), digest);
    assert_eq!(run.state.play.as_ref().unwrap().state, expected);
    run.restore(&saved).unwrap();
    run.advance(110).unwrap();
    assert_eq!(run.state.digest(), digest);

    // Stop on the tick that fired `left`, then freeze. The frozen cursor
    // still holds the event, and gameplay must not count it again.
    let mut run = start(&mut p, src, 3);
    run.advance(16).unwrap();
    let pose = &run.state.play.as_ref().unwrap().poses["actor"];
    assert_eq!(pose.animation.as_ref().unwrap().graph.as_ref().unwrap().events[0].name, "left");
    run.intervene(json!({"freeze":{"systems":["animation"]}})).unwrap();
    run.advance(10).unwrap();
    let frame = run.state.play.as_ref().unwrap();
    assert_eq!(frame.poses["actor"].animation.as_ref().unwrap().graph.as_ref().unwrap().events.len(), 1);
    assert_eq!(frame.state["left"], 1);
    assert_eq!(frame.state["rows"], frame.state["all"]);
}
