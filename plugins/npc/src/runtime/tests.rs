use super::*;
use serde::de::DeserializeOwned;
use world::{Run, Stage, cook_rules, fixtures, sdk};

fn init_hosts() {
    crate::register_sim();
    pe_navigation::register_sim();
}

fn read<T: DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).unwrap()
}
fn base() -> Value {
    json!({
        "profiles":{"observer":{"range":12,"fov":120,"hearing":16,"obstruction":0.4,"proximity":2}},
        "agents":{"watcher":{"profile":"observer","targets":["player"],"team":"north"}},
        "facts":{
            "lastSeen":{"type":"position","ttl":3,"share":"team"},
            "suspect":{"type":"entity","share":"all"},
            "affinity":{"type":"number"},
            "goal":{"type":"string"},
            "alert":{"type":"boolean"},
            "count":{"type":"integer"}
        },
        "traceDepth":6
    })
}
fn project(script: &str, npc: Value) -> Project {
    let mut p = fixtures::example();
    p.kits.clear();
    p.game.requirements.clear();
    p.game.terrain = Some(Terrain::default());
    p.game.play = Some(read(json!({"npc":npc})));
    p.scene = read(json!({"schema":1,"scene":p.game.scene,"entities":[
        {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"watcher","name":"Observer","components":{"Transform":{"translation":[0,1,0]},"Driver":{},"Body":{"kind":"kinematic","shape":{"type":"sphere","radius":0.25}}}},
        {"id":"player","name":"Target","components":{"Transform":{"translation":[0,1,-4]},"Driver":{},"Body":{"kind":"kinematic","shape":{"type":"sphere","radius":0.25}}}},
        {"id":"stone","name":"Obstacle","components":{"Transform":{"translation":[2,1,-2]},"Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.25,1,0.25]}}}}
    ]}));
    p.scripts.insert(p.game.rules.clone(), script.into());
    p
}
fn run(p: &Project) -> Run {
    init_hosts();
    p.validate().unwrap();
    let code = cook_rules(&sdk::link(p, &p.scripts[&p.game.rules]).unwrap()).unwrap();
    Run::new(p, &code, 345, 0).unwrap()
}
fn state(r: &Run) -> &NpcStorage {
    npc_of(r.state.play.as_ref().unwrap())
}
fn npc_of(g: &Arcade) -> &NpcStorage {
    downcast_storage(g.npc.as_ref().unwrap()).unwrap()
}
fn game(p: &Project) -> (Stage, Arcade) {
    init_hosts();
    let stage = Stage::from_project(p);
    let game = Arcade::start(p, &stage, p.game.play.as_ref().unwrap()).unwrap();
    (stage, game)
}
fn tick(g: &mut Arcade, s: &Stage, n: u32, intents: Value) {
    g.sense_npc(s, n).unwrap();
    g.commit_npc(s, Some(RawChanges(intents))).unwrap();
}
const MONITOR: &str = r#"
function step(f){
  const a=f.npc.agents.watcher
  const seen=a.visible.length>0
  const heard=a.heard.length>0
  const memory=a.facts.lastSeen
  const selected=seen?"follow":heard?"investigate":memory?"recall":"rest"
  const npc={decisions:[{
    agent:"watcher",selected,
    conditions:[{name:"sight",passed:seen},{name:"noise",passed:heard}],
    inputs:{count:a.visible.length},
    rejected:seen?["rest"]:[{name:"follow",reason:"no sight"}]
  }]}
  if(seen)npc.write=[
    {agent:"watcher",key:"lastSeen",value:a.visible[0].position,confidence:0.9,subject:"player"},
    {agent:"watcher",key:"suspect",value:a.visible[0].id}
  ]
  const actors={}
  if(f.tick===1)actors.player={translation:[4,1,-4],visible:false}
  if(f.tick===2)npc.sounds=[{source:"player",category:"step",intensity:0.8}]
  if(f.tick===3)actors.player={visible:true}
  return {npc,actors,state:{selected,memory:!!memory,heard}}
}
return {step}
"#;
#[test]
fn see_hide_hear_expire_and_restore_replays_identical_evidence() {
    let p = project(MONITOR, base());
    let mut r = run(&p);
    r.advance(1).unwrap();
    let a = &state(&r).agents["watcher"];
    assert_eq!(a.view.visible[0].id, "player");
    assert_eq!(a.view.visible[0].distance, 4.);
    let fact = &a.view.facts["lastSeen"];
    assert_eq!(fact.tick, 1);
    assert_eq!(fact.expires, Some(4));
    assert_eq!(fact.subject.as_ref().unwrap().id, "player");
    assert_eq!(fact.value, json!([0., 1., -4.]));
    assert_eq!(
        a.view.facts["suspect"].reference.as_ref().unwrap().id,
        "player"
    );
    assert!(a.traces().next().unwrap().observed.facts.is_empty());
    r.advance(1).unwrap();
    let a = &state(&r).agents["watcher"];
    assert!(a.view.visible.is_empty());
    assert_eq!(a.probes[0].status, "hidden");
    assert!(a.view.heard.is_empty());
    assert_eq!(a.pending.len(), 1);
    assert_eq!(state(&r).stats.sound_rays, 1);
    let saved = r.recording();
    let archive = serde_json::to_vec(&r.state).unwrap();
    r.advance(1).unwrap();
    let heard = &state(&r).agents["watcher"].view.heard[0];
    assert_eq!(heard.category, "step");
    assert_eq!(heard.tick, 2);
    assert_eq!(heard.origin, [4., 1., -4.]);
    assert!(heard.obstructed);
    assert_eq!(heard.blocker.as_deref(), Some("stone"));
    assert!(heard.intensity > 0.12 && heard.intensity < 0.14);
    assert_eq!(
        r.state.play.as_ref().unwrap().state["selected"],
        "investigate"
    );
    let mid = r.state.digest();
    r.advance(1).unwrap();
    assert_eq!(state(&r).stats.expired, 1);
    let a = &state(&r).agents["watcher"];
    assert!(!a.view.facts.contains_key("lastSeen"));
    assert!(a.view.facts.contains_key("suspect"));
    assert!(a.view.heard.is_empty());
    assert!(a.view.visible.is_empty());
    assert_eq!(a.probes[0].status, "occluded");
    assert_eq!(a.probes[0].blocker.as_deref(), Some("stone"));
    let evidence = state(&r).inspect("watcher").unwrap();
    assert_eq!(
        a.traces().map(|v| v.selected.as_str()).collect::<Vec<_>>(),
        ["follow", "recall", "investigate", "rest"]
    );
    assert_eq!(
        evidence["traces"][2]["observed"]["heard"][0]["blocker"],
        "stone"
    );
    assert_eq!(evidence["traces"][3]["rejected"][0]["reason"], "no sight");
    assert_eq!(
        r.state.play.as_ref().unwrap().actor("watcher").unwrap()["npc"],
        evidence
    );
    assert!(!r.events.iter().any(|e| e.kind == "audio"));
    let digest = r.state.digest();
    r.seek(3).unwrap();
    assert_eq!(r.state.digest(), mid);
    r.advance(1).unwrap();
    assert_eq!(r.state.digest(), digest);
    r.restore(&saved).unwrap();
    r.advance(2).unwrap();
    assert_eq!(r.state.digest(), digest);
    assert_eq!(state(&r).inspect("watcher").unwrap(), evidence);
    let mut restored = run(&p);
    restored.state = serde_json::from_slice(&archive).unwrap();
    restored.advance(2).unwrap();
    assert_eq!(restored.state.digest(), digest);
}

fn add_observer(p: &mut Project, id: &str, team: &str, translation: [f32; 3]) {
    p.scene
        .entities
        .push(read(json!({"id":id,"name":id,"components":{
            "Transform":{"translation":translation},"Driver":{}
        }})));
    let npc = p.game.play.as_mut().unwrap().npc.as_mut().unwrap();
    npc.agents.insert(
        id.into(),
        read(json!({"profile":"observer","targets":["player"],"team":team})),
    );
}
#[test]
fn heading_range_proximity_and_hidden_targets_are_independent() {
    let p = project("", base());
    let (s, mut g) = game(&p);
    g.poses.get_mut("player").unwrap().translation = [0., 1., 1.];
    tick(&mut g, &s, 1, json!({}));
    let a = &npc_of(&g).agents["watcher"];
    assert_eq!(a.probes[0].status, "cone");
    assert_eq!(a.probes[0].angle, Some(180.));
    assert_eq!(a.view.proximity[0].distance, 1.);
    g.poses.get_mut("watcher").unwrap().rotation = [0., 1., 0., 0.];
    tick(&mut g, &s, 2, json!({}));
    let a = &npc_of(&g).agents["watcher"];
    assert_eq!(a.view.visible[0].angle, 0.);
    g.poses.get_mut("player").unwrap().visible = false;
    tick(&mut g, &s, 3, json!({}));
    let a = &npc_of(&g).agents["watcher"];
    assert!(a.view.visible.is_empty());
    assert_eq!(a.view.proximity[0].id, "player");
    g.poses.get_mut("player").unwrap().visible = true;
    g.poses.get_mut("player").unwrap().translation = [0., 1., 12.5];
    tick(&mut g, &s, 4, json!({}));
    let a = &npc_of(&g).agents["watcher"];
    assert!(a.view.visible.is_empty() && a.view.proximity.is_empty());
    assert_eq!(a.probes[0].status, "range");
}
#[test]
fn gameplay_exposure_uses_dynamic_lamps_and_occluding_geometry() {
    let mut cfg = base();
    cfg["ambient"] = json!(0.05);
    cfg["profiles"]["observer"]["minExposure"] = json!(0.3);
    cfg["lights"] = json!({"sconce":{"origin":[4,1,0],"radius":15,"intensity":2}});
    let p = project("", cfg.clone());
    let (s, mut g) = game(&p);
    tick(&mut g, &s, 1, json!({}));
    let a = &npc_of(&g).agents["watcher"];
    assert_eq!(a.probes[0].status, "dark");
    assert_eq!(a.probes[0].exposure, Some(0.05));
    assert!(a.view.visible.is_empty());
    g.physics
        .apply("stone", world::BodyAction::Enabled(false))
        .unwrap();
    tick(&mut g, &s, 2, json!({}));
    let a = &npc_of(&g).agents["watcher"];
    assert!(a.view.visible[0].exposure > 0.75);
    cfg["lights"] = json!({"torch":{"source":"watcher","offset":[0,0,-3],"radius":5}});
    let mut p = project("", cfg);
    add_observer(&mut p, "helper", "north", [-1., 1., 0.]);
    let (s, mut g) = game(&p);
    tick(&mut g, &s, 1, json!({}));
    let a = npc_of(&g);
    assert_eq!(a.stats.sight_rays, 2);
    assert_eq!(a.stats.light_rays, 1);
    for actor in a.agents.values() {
        assert!((actor.view.visible[0].exposure - 0.69).abs() < 1e-6)
    }
    g.poses.get_mut("watcher").unwrap().emission = 0.;
    tick(&mut g, &s, 2, json!({}));
    let a = npc_of(&g);
    for actor in a.agents.values() {
        assert_eq!(actor.probes[0].status, "dark")
    }
}
#[test]
fn sounds_are_buffered_across_nonmatching_sampling_and_decision_intervals() {
    let mut cfg = base();
    cfg["profiles"]["observer"] = json!({"senseEvery":3,"decideEvery":5,"categories":["step"],
        "hearing":16,"threshold":0.2,"maxSignals":2});
    let p = project("", cfg);
    let (s, mut g) = game(&p);
    tick(
        &mut g,
        &s,
        1,
        json!({"write":[{"agent":"watcher","key":"lastSeen","value":[1,2,3],"ttl":2}]}),
    );
    tick(
        &mut g,
        &s,
        2,
        json!({"sounds":[
            {"source":"player","category":"step","intensity":1},
            {"source":"player","category":"step","intensity":0.6},
            {"source":"player","category":"step","intensity":0.75},
            {"source":"player","category":"wind","intensity":3},
            {"origin":[0,1,-10],"category":"step","intensity":0.1},
            {"source":"watcher","category":"step","intensity":20}
        ]}),
    );
    for i in 3..=7 {
        tick(&mut g, &s, i, json!({}));
        let a = &npc_of(&g).agents["watcher"];
        assert!(a.view.facts.is_empty());
        assert_eq!(a.view.sense, i == 4 || i == 7);
        assert_eq!(a.view.decide, i == 6);
        assert_eq!(a.dropped_sounds, 1);
        if (4..=6).contains(&i) {
            assert_eq!(
                a.view.heard.iter().map(|h| h.sequence).collect::<Vec<_>>(),
                [0, 2]
            );
            assert_eq!(a.view.heard[0].intensity, 0.5625);
            assert_eq!(a.view.heard[0].tick, 2);
        } else {
            assert!(a.view.heard.is_empty())
        }
    }
}

#[test]
fn typed_facts_share_by_team_and_resolve_conflicts_without_order_bias() {
    let mut p = project("", base());
    add_observer(&mut p, "ally", "north", [-1., 1., 0.]);
    add_observer(&mut p, "guide", "north", [-2., 1., 0.]);
    let (s, mut g) = game(&p);
    let mut reverse = g.clone();
    let mut effects = json!({
        "write":[
            {"agent":"watcher","key":"lastSeen","confidence":0.45,"value":[0,1,-3]},
            {"agent":"guide","key":"lastSeen","confidence":0.9,"value":[0,1,-4]},
            {"agent":"ally","key":"affinity","subject":"player","value":-0.45},
            {"agent":"ally","key":"count","value":3},
            {"agent":"ally","key":"goal","value":"home"},
            {"agent":"ally","key":"alert","value":true}
        ],
        "share":[
            {"agent":"watcher","key":"lastSeen","to":"ally"},
            {"agent":"guide","key":"lastSeen","to":["watcher","ally"]}
        ]
    });
    tick(&mut g, &s, 1, effects.clone());
    for key in ["write", "share"] {
        effects[key].as_array_mut().unwrap().reverse()
    }
    tick(&mut reverse, &s, 1, effects);
    assert_eq!(g, reverse);
    let a = npc_of(&g);
    assert_eq!(a.stats.shared, 1);
    let f = &a.agents["ally"].view.facts;
    assert_eq!(f["affinity"].subject.as_ref().unwrap().id, "player");
    assert_eq!(f["lastSeen"].author.id, "guide");
    assert_eq!(f["lastSeen"].shared_by.as_ref().unwrap().id, "guide");
    assert_eq!(f["lastSeen"].confidence, 0.9);
    assert_eq!(a.agents["watcher"].view.facts["lastSeen"].confidence, 0.45);
    tick(
        &mut g,
        &s,
        2,
        json!({
            "forget":[{"agent":"ally","key":"count"}],
            "share":[{"agent":"ally","key":"lastSeen","to":"watcher"}]
        }),
    );
    let a = npc_of(&g);
    assert!(!a.agents["ally"].view.facts.contains_key("count"));
    let shared = &a.agents["watcher"].view.facts["lastSeen"];
    assert_eq!(shared.author.id, "guide");
    assert_eq!(shared.shared_by.as_ref().unwrap().id, "ally");
    assert_eq!(shared.received, 2);
    assert_eq!(shared.tick, 1);
    assert_eq!(shared.expires, Some(4));
    tick(&mut g, &s, 3, json!({}));
    tick(&mut g, &s, 4, json!({}));
    assert_eq!(npc_of(&g).stats.expired, 3);
}

#[test]
fn malformed_policy_writes_and_illegal_sharing_roll_back_the_entire_tick() {
    for (request, needle) in [
        (
            json!({"write":[{"agent":"watcher","key":"lastSeen","value":5}]}),
            "position",
        ),
        (
            json!({"write":[{"agent":"watcher","key":"goal","value":"home"}],
            "share":[{"agent":"watcher","key":"goal","to":"watcher"}]}),
            "private",
        ),
        (
            json!({"write":[{"agent":"watcher","key":"lastSeen","value":[1,2,3]}],
            "share":[{"agent":"watcher","key":"lastSeen","to":"other"}]}),
            "outside",
        ),
        (
            json!({"write":[{"agent":"watcher","key":"suspect","value":"nonexistent"}]}),
            "inactive",
        ),
        (
            json!({"write":[{"agent":"watcher","key":"alert","value":true}],"forget":[{"agent":"watcher","key":"alert"}]}),
            "conflicting",
        ),
        (
            json!({"write":[{"agent":"watcher","key":"count","value":2.5}]}),
            "integer",
        ),
        (
            json!({"write":[{"agent":"watcher","key":"count","value":1,"confidence":1.5}]}),
            "confidence",
        ),
        (
            json!({"sounds":[{"category":"step","intensity":1}]}),
            "source",
        ),
        (
            json!({"decisions":[{"agent":"watcher","selected":"bad","conditions":[{"name":"dup","passed":false},{"name":"dup","passed":true}]}]}),
            "invalid trace",
        ),
    ] {
        let script =
            format!("return {{step(f){{return {{state:{{changed:true}},npc:{request}}}}}}}");
        let mut p = project(&script, base());
        add_observer(&mut p, "other", "south", [-1., 1., 0.]);
        let mut r = run(&p);
        let before = r.state.clone();
        let failure = r.advance(1).unwrap_err();
        assert!(failure.contains(needle), "{failure}");
        assert_eq!(before, r.state);
    }
}

#[test]
fn generation_bound_references_cannot_bind_a_recycled_actor() {
    let mut p = project(
        r#"
    return {step(f){
      const state=f.state
      if(f.tick===1||f.tick===4)state.subject=f.spawn("reserve",{translation:[0,1,-4]})
      if(f.tick===2)return {npc:{write:[
          {agent:"watcher",key:"suspect",value:state.subject},
          {agent:"watcher",key:"lastSeen",value:[0,1,-4],subject:state.subject}
      ]}}
      if(f.tick===3)f.destroy(state.subject)
      return {}
    }}
    "#,
        base(),
    );
    let play = p.game.play.as_mut().unwrap();
    play.sdk = Some(read(json!({"version":1})));
    p.scene
        .entities
        .iter_mut()
        .find(|e| e.id == "player")
        .unwrap()
        .components
        .driver
        .as_mut()
        .unwrap()
        .pool = Some("reserve".into());
    let mut r = run(&p);
    r.advance(2).unwrap();
    let old = &state(&r).agents["watcher"].view.facts["suspect"];
    assert_eq!(old.reference.as_ref().unwrap().generation, 1);
    r.advance(1).unwrap();
    assert_eq!(state(&r).stats.invalidated, 2);
    r.advance(2).unwrap();
    let a = &state(&r).agents["watcher"];
    assert!(a.view.facts.is_empty());
    assert_eq!(a.view.visible[0].generation, 2);
}

fn sdk_project(batch: bool, behavior: &str) -> Project {
    let mut cfg = base();
    cfg["profiles"]["observer"]["decideEvery"] = json!(3);
    cfg["profiles"]["observer"]["senseEvery"] = json!(2);
    let mut p = project(
        r#"
      return {step(f){
        const heard=f.npc.agents.watcher.heard.length
        if(f.tick===2)return {npc:{sounds:[{source:"player",category:"step",intensity:1}]}}
        return {state:{heard,active:f.npc.decide.length}}
      }}
    "#,
        cfg,
    );
    for i in 0..15 {
        add_observer(
            &mut p,
            &format!("helper{i}"),
            "north",
            [-0.15 * (i + 1) as f32, 1., 0.],
        );
    }
    p.game.play.as_mut().unwrap().sdk = Some(read(json!({"version":1,"behaviors":{
        "think":{"script":"think","batch":batch,"interval":13,"budget":125000,
             "read":["Npc"],"write":["Npc"],"hooks":["onDecide","onDecideBatch"],
             "state":{"type":"object","properties":{"turns":{"type":"integer","default":0}}}}
    }})));
    for e in &mut p.scene.entities {
        if e.id == "watcher" || e.id.starts_with("helper") {
            e.components
                .driver
                .as_mut()
                .unwrap()
                .bindings
                .insert("mind".into(), read(json!({"module":"think"})));
        }
    }
    p.scripts.insert("think".into(), behavior.into());
    p
}
const POLICY: &str = r#"
function decide(c){
  const seen=c.npc.visible.length>0
  const loud=c.npc.heard.length>0
  c.state.turns+=1
  c.remember("count",c.state.turns)
  c.remember("alert",loud||seen)
  c.decide(loud?"listen":seen?"approach":"return",{
    conditions:[{name:"heard",passed:loud},{name:"visible",passed:seen}],
    inputs:{turn:c.state.turns}
  })
  if(c.id==="watcher"&&c.tick===1){
    c.remember("lastSeen",[0,1,-4])
    c.shareFact("lastSeen",["helper1","helper2"])
    c.emitSound("signal",0.75)
  }
  if(c.id==="helper1"&&c.tick===7)c.forget("lastSeen")
}
return {
  onDecide:decide,
  onDecideBatch(context,rows){for(const member of rows)decide(member)}
}
"#;
#[test]
fn batch_and_individual_behavior_dispatch_generate_identical_decisions() {
    let mut a = run(&sdk_project(false, POLICY));
    let mut b = run(&sdk_project(true, POLICY));
    for n in 1..=10 {
        a.advance(1).unwrap();
        b.advance(1).unwrap();
        assert_eq!(state(&a), state(&b), "tick {n}");
        let expected = if n % 3 == 1 { 16 } else { 0 };
        assert_eq!(state(&a).stats.scheduled, expected);
        assert_eq!(state(&a).stats.decisions, expected);
        assert_eq!(state(&a).stats.sensed, if n % 2 == 1 { 16 } else { 0 });
        if n == 1 {
            assert_eq!(state(&a).stats.shared, 2);
            assert_eq!(state(&a).stats.emitted, 1);
        }
        if n == 4 {
            let member = &state(&a).agents["helper1"];
            assert_eq!(member.view.heard.len(), 2);
            assert_eq!(member.traces().last().unwrap().selected, "listen");
            assert!(!member.view.facts.contains_key("lastSeen"));
        }
    }
    for agent in state(&a).agents.values() {
        assert_eq!(agent.view.facts["count"].value, 4)
    }
    assert_eq!(
        a.state.play.as_ref().unwrap().sdk,
        b.state.play.as_ref().unwrap().sdk
    );
    let saved = b.recording();
    b.advance(17).unwrap();
    b.restore(&saved).unwrap();
    assert_eq!(state(&b), state(&a));
}

#[test]
fn behavior_capabilities_guard_access_and_ownership() {
    let mut p = sdk_project(true, POLICY);
    p.game
        .play
        .as_mut()
        .unwrap()
        .sdk
        .as_mut()
        .unwrap()
        .behaviors
        .get_mut("think")
        .unwrap()
        .write
        .clear();
    let mut r = run(&p);
    let digest = r.state.digest();
    assert!(
        r.advance(1)
            .unwrap_err()
            .contains("write capability for Npc")
    );
    assert_eq!(digest, r.state.digest());
    let mut other = run(&sdk_project(
        true,
        r#"return {onDecide(c){
      if(c.id==="watcher")c.remember("alert",true,{agent:"helper1"})
    }}"#,
    ));
    assert!(other.advance(1).unwrap_err().contains("another actor"));
    let mut sealed = sdk_project(
        false,
        r#"return {onTick(c){
      if(c.npc)throw new Error("no private observation expected")
    }}"#,
    );
    let behavior = sealed
        .game
        .play
        .as_mut()
        .unwrap()
        .sdk
        .as_mut()
        .unwrap()
        .behaviors
        .get_mut("think")
        .unwrap();
    behavior.read.clear();
    behavior.hooks.clear();
    run(&sealed).advance(1).unwrap();
}

#[test]
fn dense_staggered_schedule_is_invariant_to_input_order_and_thread_count() {
    let mut cfg = base();
    cfg["profiles"]["observer"] =
        json!({"targets":["player"],"senseEvery":5,"decideEvery":7,"stagger":true});
    let mut p = project("", cfg);
    for i in 0..255 {
        add_observer(
            &mut p,
            &format!("unit{i}"),
            "north",
            [(i % 16) as f32 - 8., 1., (i / 16) as f32 * 0.5],
        );
    }
    let (stage, mut a) = game(&p);
    p.scene.entities.reverse();
    let (other, mut b) = game(&p);
    let mut first = downcast_storage(a.npc.as_ref().unwrap()).unwrap().clone();
    let mut second = downcast_storage(b.npc.as_ref().unwrap()).unwrap().clone();
    let left = Scope {
        game: &a,
        plan: downcast_plan(stage.npc.as_ref().unwrap()).unwrap(),
        terrain: &stage.terrain,
        mesh: None,
        moved: [0.; 3],
    };
    let right = Scope {
        game: &b,
        plan: downcast_plan(other.npc.as_ref().unwrap()).unwrap(),
        terrain: &other.terrain,
        mesh: None,
        moved: [0.; 3],
    };
    let mut sensed = 0;
    let mut decisions = 0;
    for tick in 1..=35 {
        world::parallel::with_threads(1, || first.sense_all(&left, tick)).unwrap();
        world::parallel::with_threads(16, || second.sense_all(&right, tick)).unwrap();
        assert_eq!(first, second);
        assert!(first.stats.scheduled > 0 && first.stats.scheduled < 90);
        sensed += first.stats.sensed;
        decisions += first.stats.scheduled;
        let changes: NpcChanges = if tick == 5 {
            read(json!({"sounds":[{"source":"player","category":"step"}]}))
        } else {
            NpcChanges::default()
        };
        first
            .commit(left.plan, &a, left.terrain, None, changes.clone())
            .unwrap();
        second
            .commit(right.plan, &b, right.terrain, None, changes)
            .unwrap();
        assert_eq!(first, second);
    }
    assert_eq!(sensed, 7 * 256);
    assert_eq!(decisions, 5 * 256);
    let _ = (&mut a, &mut b);
}

#[test]
fn declarations_and_unknown_actor_references_fail_before_play() {
    init_hosts();
    for cfg in [
        json!({"profiles":{"observer":{"senseEvery":0}},"agents":{}}),
        json!({"profiles":{"observer":{"fov":361}},"agents":{}}),
        json!({"profiles":{"observer":{}},"agents":{"a":{"profile":"missing"}}}),
        json!({"profiles":{"observer":{}},"agents":{},"facts":{"goal":{"type":"string","ttl":0}}}),
        json!({"profiles":{"observer":{}},"agents":{},"lights":{"a":{"radius":3}}}),
    ] {
        assert!(read::<Config>(cfg).validate().is_err())
    }
    let mut cfg = base();
    cfg["agents"]["watcher"]["targets"] = json!(["unknown"]);
    let p = project("", cfg);
    let stage = Stage::from_project(&p);
    let play = p.game.play.as_ref().unwrap();
    assert!(play.npc.as_ref().unwrap().validate_project(&p).is_err());
    assert!(
        Arcade::start(&p, &stage, play)
            .unwrap_err()
            .contains("unknown")
    );
}
#[test]
fn atmosphere_blocks_before_reentering_a_clear_sight_line() {
    let mut p = project("return {step(f){return {}}}", base());
    p.game.environment.atmosphere = Some(read(json!({
        "sight":true,"volumes":[{"id":"bank","kind":"mist","center":[0,1,-2],"radii":[1,3,2],
            "velocity":[6,0,0],"density":4,"erosion":0}]
    })));
    let (s, mut g) = game(&p);
    tick(&mut g, &s, 1, json!({}));
    let a = &npc_of(&g).agents["watcher"];
    assert!(a.view.visible.is_empty());
    assert_eq!(a.probes[0].status, "atmosphere");
    assert!(a.probes[0].transmittance.unwrap() < 0.02);
    for i in 2..=16 {
        tick(&mut g, &s, i, json!({}));
    }
    let a = &npc_of(&g).agents["watcher"];
    assert_eq!(a.view.visible.len(), 1);
    assert!(a.probes[0].transmittance.unwrap() > 0.98);
}

#[test]
fn atmosphere_transition_ends_on_exact_tick_and_replays() {
    let p = project(
        r#"
    function step(f){
        if(f.tick===1)return {weather:{durationTicks:60,wind:-4,snow:1,wetness:0.65,clouds:0.22}}
        if(f.tick===62)return {weather:{snow:1.2}}
        return {}
    }
    return {step}
    "#,
        base(),
    );
    let mut r = run(&p);
    r.advance(31).unwrap();
    let w = r.state.play.as_ref().unwrap().weather.as_ref().unwrap();
    assert_eq!(w.snow, 0.5);
    let mid = r.state.digest();
    r.advance(30).unwrap();
    let g = r.state.play.as_ref().unwrap();
    assert!(g.weather_blend.is_none());
    assert_eq!(g.weather.as_ref().unwrap().snow, 1.);
    let final_state = r.state.digest();
    assert!(r.advance(1).is_err());
    assert_eq!(r.state.digest(), final_state);
    r.seek(31).unwrap();
    assert_eq!(r.state.digest(), mid);
    r.advance(30).unwrap();
    assert_eq!(r.state.digest(), final_state);
}

#[test]
fn planar_senses_project_depth_but_keep_source_identity_and_position() {
    let mut config = base();
    config["profiles"]["observer"]["proximity"] = json!(5.);
    config["lights"] = json!({"lamp":{"origin":[4,1,61],"radius":1,"intensity":1}});
    config["ambient"] = json!(0.);
    let mut p = project(MONITOR, config);
    p.game.play.as_mut().unwrap().physics.plane = Some(world::physics::Plane::Xy);
    for e in &mut p.scene.entities {
        let at = &mut e.components.transform.translation;
        match e.id.as_str() {
            "watcher" => *at = [0., 1., 25.],
            "player" => *at = [4., 1., -41.],
            "stone" => *at = [2., 1., 17.],
            _ => {}
        }
    }
    let (stage, mut game) = game(&p);
    tick(
        &mut game,
        &stage,
        1,
        json!({"sounds":[{"category":"step","source":"player"}]}),
    );
    let observer = &npc_of(&game).agents["watcher"];
    assert_eq!(observer.view.proximity[0].distance, 4.);
    assert!(observer.view.visible.is_empty());
    assert_eq!(observer.probes[0].blocker.as_deref(), Some("stone"));
    game.physics
        .apply("stone", world::BodyAction::Enabled(false))
        .unwrap();
    tick(&mut game, &stage, 2, json!({}));
    let observer = &npc_of(&game).agents["watcher"];
    let sight = &observer.view.visible[0];
    assert_eq!(sight.distance, 4.);
    assert_eq!(sight.position, [4., 1., -41.]);
    assert_eq!(sight.sample, [4., 1., 0.]);
    assert_eq!(sight.exposure, 1.);
    let sound = &observer.view.heard[0];
    assert_eq!(sound.origin, [4., 1., -41.]);
    assert_eq!(sound.distance, 4.);
    assert_eq!(sound.blocker.as_deref(), Some("stone"));
}

#[test]
fn policy_transitions_min_ticks_timeout_cooldown_and_auto_trace() {
    let mut cfg = base();
    cfg["policies"] = json!({
        "sentry": {
            "entry": "patrol",
            "modes": {
                "patrol": {"data": {"speed": 1.5}},
                "chase": {"minTicks": 3, "cooldown": 2, "data": {"speed": 4.0}},
                "search": {"timeout": 2, "data": {"speed": 2.0}}
            },
            "transitions": [
                {"from": "patrol", "to": "chase", "when": [{"sensor": "hasVisible"}], "reason": "spotted"},
                {"from": "search", "to": "chase", "when": [{"sensor": "hasVisible"}], "reason": "reacquired"},
                {"from": "chase", "to": "search", "when": [{"sensor": "hasVisible", "value": false}], "reason": "lost_sight"},
                {"from": "search", "to": "patrol", "onTimeout": true}
            ]
        }
    });
    cfg["agents"]["watcher"]["policy"] = json!("sentry");
    let script = r#"
    function step(f) {
      const p = f.npc.agents.watcher.policy
      const actors = {}
      // Hide player on tick 1 so tick 2+ loses sight; unhide on tick 4 to test chase cooldown!
      if (f.tick === 1) actors.player = {visible: false}
      if (f.tick === 4) actors.player = {visible: true}
      const log = (f.state.log || []).concat([{
        tick: f.tick, mode: p.mode, since: p.since, ticksInMode: p.ticksInMode,
        reason: p.reason, cooldowns: p.cooldowns, speed: p.data?.speed
      }])
      return { actors, state: { log } }
    }
    return { step }
    "#;
    let p = project(script, cfg);
    let mut r = run(&p);
    r.advance(7).unwrap();

    let log = r.state.play.as_ref().unwrap().state["log"]
        .as_array()
        .unwrap();
    // Tick 1: player visible -> patrol -> chase (since=1, speed=4.0, reason="spotted")
    assert_eq!(log[0]["mode"], "chase");
    assert_eq!(log[0]["since"], 1);
    assert_eq!(log[0]["reason"], "spotted");
    assert_eq!(log[0]["speed"], 4.0);
    // Tick 2: player hidden, ticksInMode=1 < minTicks(3) -> stays in chase ("minTicks")
    assert_eq!(log[1]["mode"], "chase");
    assert_eq!(log[1]["ticksInMode"], 1);
    assert_eq!(log[1]["reason"], "minTicks");
    // Tick 3: player hidden, ticksInMode=2 < minTicks(3) -> stays in chase ("minTicks")
    assert_eq!(log[2]["mode"], "chase");
    assert_eq!(log[2]["ticksInMode"], 2);
    // Tick 4: ticksInMode=3 >= minTicks(3) -> chase -> search (chase cooldown=2 -> until tick 6!)
    assert_eq!(log[3]["mode"], "search");
    assert_eq!(log[3]["since"], 4);
    assert_eq!(log[3]["reason"], "lost_sight");
    assert_eq!(log[3]["cooldowns"]["chase"], 2);
    // Tick 5: player visible again, but chase is on cooldown (remaining=1), search ticksInMode=1 < timeout(2) -> stays search
    assert_eq!(log[4]["mode"], "search");
    assert_eq!(log[4]["cooldowns"]["chase"], 1);
    // Tick 6: chase cooldown expired (until=6 <= 6)! search -> chase ("reacquired") takes precedence over onTimeout (listed first!)
    assert_eq!(log[5]["mode"], "chase");
    assert_eq!(log[5]["since"], 6);
    assert_eq!(log[5]["reason"], "reacquired");
    assert!(log[5]["cooldowns"].as_object().unwrap().is_empty());

    // Automatic npc::Trace emitted every decide tick without Psychoscript calling npc.decisions!
    let watcher = &state(&r).agents["watcher"];
    assert_eq!(watcher.traces().len(), 6); // traceDepth = 6
    let traces: Vec<&Trace> = watcher.traces().collect();
    // Trace index 0 is tick 2 (tick 1 evicted by depth=6 at tick 7)
    assert_eq!(traces[0].tick, 2);
    assert_eq!(traces[0].selected, "chase");
    assert_eq!(traces[0].reason.as_deref(), Some("minTicks"));
    assert_eq!(
        traces[0].rejected,
        vec![Alternative::Detail {
            name: "search".into(),
            reason: "minTicks".into()
        }]
    );
    assert_eq!(traces[3].tick, 5);
    assert_eq!(traces[3].selected, "search");
    assert!(traces[3].rejected.iter().any(|alt| matches!(
        alt,
        Alternative::Detail { name, reason } if name == "chase" && reason == "cooldown"
    )));

    // Bit-exact seek & snapshot replay equivalence
    let saved = r.recording();
    let digest = r.state.digest();
    r.seek(3).unwrap();
    r.advance(4).unwrap();
    assert_eq!(r.state.digest(), digest);
    r.restore(&saved).unwrap();
    assert_eq!(r.state.digest(), digest);
}

#[test]
fn policy_timeout_interrupt_aborts_and_uninterruptible_modes() {
    let mut cfg = base();
    cfg["policies"] = json!({
        "fighter": {
            "entry": "windup",
            "modes": {
                "windup": {"minTicks": 5, "timeout": 5, "interruptible": true, "priority": 1},
                "commit": {"minTicks": 4, "timeout": 4, "interruptible": false, "priority": 2},
                "flee": {"interrupt": true, "priority": 10},
                "recover": {"timeout": 2}
            },
            "transitions": [
                {"from": "*", "to": "flee", "when": [{"fact": "alert", "value": true}], "interrupt": true},
                {"from": "windup", "to": "commit", "onTimeout": true},
                {"from": "commit", "to": "recover", "onTimeout": true},
                {"from": "recover", "to": "windup", "onTimeout": true}
            ]
        }
    });
    cfg["agents"]["watcher"]["policy"] = json!("fighter");

    // Case 1: interruptible `windup` is aborted mid-minTicks when `alert` becomes true on tick 2.
    let p1 = project(
        r#"return { step(f) {
            const npc = f.tick === 1 ? { write: [{agent:"watcher", key:"alert", value:true}] } : {}
            return { npc, state: { mode: f.npc.agents.watcher.policy.mode, reason: f.npc.agents.watcher.policy.reason } }
        }}"#,
        cfg.clone(),
    );
    let mut r1 = run(&p1);
    r1.advance(1).unwrap();
    assert_eq!(r1.state.play.as_ref().unwrap().state["mode"], "windup");
    r1.advance(1).unwrap();
    assert_eq!(r1.state.play.as_ref().unwrap().state["mode"], "flee");
    assert_eq!(r1.state.play.as_ref().unwrap().state["reason"], "interrupt");

    // Case 2: uninterruptible `commit` resists `flee` during its minTicks, then times out into `recover`, then flees!
    let p2 = project(
        r#"return { step(f) {
            // Enter commit at tick 5 (since=5). Raise alert on tick 5 so tick 6 tests uninterruptible commit.
            const npc = f.tick === 5 ? { write: [{agent:"watcher", key:"alert", value:true}] } : {}
            const p = f.npc.agents.watcher.policy
            const modes = (f.state.modes || []).concat([p.mode])
            return { npc, state: { modes } }
        }}"#,
        cfg,
    );
    let mut r2 = run(&p2);
    r2.advance(10).unwrap();
    let modes = r2.state.play.as_ref().unwrap().state["modes"]
        .as_array()
        .unwrap();
    // Ticks 1..4: windup, Tick 5: timeout -> commit (since=5)
    assert_eq!(modes[4], "commit");
    // Ticks 6,7,8: ticksInMode = 1,2,3 < 4 and commit.interruptible = false -> resists flee!
    assert_eq!(modes[5], "commit");
    assert_eq!(modes[6], "commit");
    assert_eq!(modes[7], "commit");
    // Check automatic trace at tick 6 records "uninterruptible" rejection for flee!
    let trace6 = state(&r2)
        .agents["watcher"]
        .traces()
        .find(|t| t.tick == 6)
        .unwrap();
    assert!(trace6.rejected.iter().any(|alt| matches!(
        alt,
        Alternative::Detail { name, reason } if name == "flee" && reason == "uninterruptible"
    )));
    // Tick 9: ticksInMode = 4 >= timeout(4) -> unlocked, flee triggers first!
    assert_eq!(modes[8], "flee");
}

#[test]
fn policy_utility_scoring_hysteresis_and_deterministic_tie_breaking() {
    let mut cfg = base();
    cfg["policies"] = json!({
        "tactician": {
            "entry": "patrol",
            "modes": {
                "patrol": {
                    "baseScore": 0.3,
                    "stayBonus": 0.15,
                    "priority": 1
                },
                "engage": {
                    "priority": 5,
                    "score": [
                        {"sensor": "hasVisible", "weight": 0.6},
                        {"sensor": "nearestVisibleDistance", "range": [0, 10], "curve": "inverse", "weight": 0.5}
                    ]
                },
                "retreat": {
                    "priority": 8,
                    "score": [
                        {"fact": "affinity", "range": [0, 100], "curve": "inverse", "weight": 1.2}
                    ]
                }
            }
        }
    });
    cfg["agents"]["watcher"]["policy"] = json!("tactician");
    let script = r#"
    function step(f) {
      const p = f.npc.agents.watcher.policy
      const npc = {}
      // Start with high affinity (health=90 -> retreat score=0.12), player visible at d=4 (engage=0.6+0.3=0.9)
      if (f.tick === 1) npc.write = [{agent:"watcher", key:"affinity", value: 90}]
      // Tick 2: drop affinity to 10 -> retreat score = 0.9 * 1.2 = 1.08 > engage (0.9)
      if (f.tick === 2) npc.write = [{agent:"watcher", key:"affinity", value: 10}]
      const hist = (f.state.hist || []).concat([{tick: f.tick, mode: p.mode, score: p.score, scores: p.scores}])
      return { npc, state: { hist } }
    }
    return { step }
    "#;
    let p = project(script, cfg);
    let mut r = run(&p);
    r.advance(3).unwrap();
    let hist = r.state.play.as_ref().unwrap().state["hist"]
        .as_array()
        .unwrap();
    // Tick 1: affinity missing (0), engage = 0.6 + 0.5*(1 - 4/10) = 0.9 > patrol(0.45) > retreat(0.0)
    assert_eq!(hist[0]["mode"], "engage");
    assert!((hist[0]["score"].as_f64().unwrap() - 0.9).abs() < 1e-5);
    // Tick 2: affinity=90 -> retreat = 0.1 * 1.2 = 0.12 < engage(0.9) -> stays engage
    assert_eq!(hist[1]["mode"], "engage");
    // Tick 3: affinity=10 -> retreat = 0.9 * 1.2 = 1.08 > engage(0.9) -> switches to retreat!
    assert_eq!(hist[2]["mode"], "retreat");
    assert!((hist[2]["score"].as_f64().unwrap() - 1.08).abs() < 1e-4);

    // Check auto-trace records utility rejection reasons
    let last_trace = state(&r).agents["watcher"].traces().last().unwrap();
    assert_eq!(last_trace.selected, "retreat");
    assert_eq!(last_trace.reason.as_deref(), Some("utility"));
    assert!(last_trace.rejected.iter().any(|alt| matches!(
        alt,
        Alternative::Detail { name, reason } if name == "engage" && reason.contains("score")
    )));
}

#[test]
fn entity_owned_policy_component_prefab_and_sdk_exposure() {
    // Self-contained prefab entity: NO play.npc.agents entry at all!
    let mut p = fixtures::example();
    p.kits.clear();
    p.game.requirements.clear();
    p.game.terrain = Some(Terrain::default());
    p.game.play = Some(read(json!({
        "sdk": {
            "version": 1,
            "behaviors": {
                "exec": {
                    "script": "exec",
                    "read": ["Npc"],
                    "write": ["Npc"],
                    "hooks": ["onDecide"],
                    "state": {"type": "object", "properties": {"seenModes": {"type": "array", "items": {"type": "string"}, "default": []}}}
                }
            }
        }
    })));
    p.scene = read(json!({
        "schema": 1,
        "scene": p.game.scene,
        "entities": [
            {"id": "camera", "name": "Cam", "components": {"Transform": {"translation": [0,4,7]}, "Camera": {"target": [0,0,0], "fov": 45}}},
            {"id": "player", "name": "Player", "components": {"Transform": {"translation": [0,1,-4]}, "Driver": {}, "Body": {"kind": "kinematic", "shape": {"type": "sphere", "radius": 0.25}}}},
            {
                "id": "guard",
                "name": "Prefab Guard",
                "components": {
                    "Transform": {"translation": [0,1,0]},
                    "Driver": {"bindings": {"brain": {"module": "exec"}}},
                    "Body": {"kind": "kinematic", "shape": {"type": "sphere", "radius": 0.25}},
                    "Policy": {
                        "targets": ["player"],
                        "team": "defenders",
                        "inline": {
                            "entry": "idle",
                            "modes": {"idle": {}, "alert": {"data": {"stance": "ready"}}},
                            "transitions": [
                                {"from": "idle", "to": "alert", "when": [{"sensor": "hasVisible", "target": "player"}]}
                            ]
                        }
                    }
                }
            }
        ]
    }));
    p.scripts.insert(
        p.game.rules.clone(),
        "return { step(f) { return { state: { mode: f.npc.agents.guard.policy.mode } } } }".into(),
    );
    p.scripts.insert(
        "exec".into(),
        r#"return { onDecide(c) {
            c.state.seenModes = c.state.seenModes.concat([c.npc.policy.mode + ":" + (c.npc.policy.data?.stance || "none")])
        }}"#
        .into(),
    );
    let mut r = run(&p);
    r.advance(2).unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().state["mode"], "alert");
    let seen = &r.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members["guard"].bindings
        ["brain"]
        .state["seenModes"];
    assert_eq!(seen, &json!(["alert:ready", "alert:ready"]));
    assert_eq!(state(&r).agents["guard"].traces().len(), 2);
    assert_eq!(
        state(&r).agents["guard"].traces().next().unwrap().selected,
        "alert"
    );

    // Changing the entity Policy component changes simulation_id
    let mut p2 = p.clone();
    p2.scene.entities[2].components.policy.as_mut().unwrap().0["enabled"] = json!(false);
    assert_ne!(p.simulation_id(), p2.simulation_id());
}

#[test]
fn policy_validation_rejects_unknown_fields_and_invalid_specs() {
    init_hosts();
    // Unknown field rejected by deny_unknown_fields
    assert!(serde_json::from_value::<Policy>(json!({
        "entry": "a", "modes": {"a": {"bogus": 1}}
    })).is_err());
    // Invalid policies rejected by Policy::validate
    for bad in [
        json!({"entry": "missing", "modes": {"a": {}}}),
        json!({"entry": "a", "modes": {"a": {}}, "transitions": [{"from": "a", "to": "a", "when": [{"sensor": "hasVisible"}]}]}),
        json!({"entry": "a", "modes": {"a": {}, "b": {}}, "transitions": [{"from": "a", "to": "b"}]}),
        json!({"entry": "a", "modes": {"a": {}, "b": {}}, "transitions": [{"from": "a", "to": "b", "onTimeout": true}]}),
        json!({"entry": "a", "modes": {"a": {"score": [{"sensor": "visibleCount", "range": [5, 5]}]}}}),
        json!({"entry": "a", "modes": {"a": {}, "b": {}}, "transitions": [{"from": "a", "to": "b", "when": [{"sensor": "visibleCount", "value": 1}]}]}),
    ] {
        let parsed: Policy = serde_json::from_value(bad).unwrap();
        assert!(parsed.validate().is_err(), "expected validation failure for {parsed:?}");
    }
    // Policy component on non-actor entity rejected by Project::validate
    let mut p = project("return { step() { return {} } }", base());
    p.scene.entities.push(read(json!({
        "id": "prop_bad",
        "name": "Prop",
        "components": {
            "Transform": {"translation": [0, 0, 0]},
            "Policy": {"inline": {"entry": "idle", "modes": {"idle": {}}}}
        }
    })));
    assert!(p.validate().is_err());
}

#[test]
fn spot_component_world_transform_inheritance_and_3d_navmesh_squad_slots() {
    init_hosts();
    let mut p = fixtures::example();
    p.kits.clear();
    p.game.requirements.clear();
    p.game.terrain = Some(Terrain::default());
    p.game.play = Some(read(json!({
        "navigation": {"bounds": [-6, -6, 6, 6], "cell": 0.5},
        "npc": {
            "profiles": {"squad": {"range": 20}},
            "agents": {
                "leader": {"profile": "squad", "team": "blue"},
                "wingman": {"profile": "squad", "team": "blue"}
            },
            "spots": {
                "rally_world": {"position": [2, 0, -2], "facing": [0, 0, 1], "tags": ["rally"], "snapToNav": true}
            }
        }
    })));
    // 90 deg CCW around Y: [0, sin(pi/4), 0, cos(pi/4)] maps +X -> -Z and -Z -> -X.
    let rot90 = [0., std::f32::consts::FRAC_1_SQRT_2, 0., std::f32::consts::FRAC_1_SQRT_2];
    p.scene = read(json!({
        "schema": 1,
        "scene": p.game.scene,
        "entities": [
            {"id": "camera", "name": "Cam", "components": {"Transform": {"translation": [0,4,7]}, "Camera": {"target": [0,0,0], "fov": 45}}},
            {"id": "leader", "name": "Leader", "components": {"Transform": {"translation": [0,0,0]}, "Driver": {}}},
            {"id": "wingman", "name": "Wingman", "components": {"Transform": {"translation": [-2,0,2]}, "Driver": {}}},
            // Dynamic squad formation slots parented to moving `leader`!
            {"id": "slot_left", "name": "Left Slot", "parent": "leader", "components": {
                "Transform": {"translation": [-2, 0, 1]},
                "Spot": {"tags": ["formation", "left"], "snapToNav": true, "snapRadius": 1.0, "leaseTicks": 4}
            }},
            {"id": "slot_right", "name": "Right Slot", "parent": "leader", "components": {
                "Transform": {"translation": [2, 0, 1]},
                "Spot": {"tags": ["formation", "right"], "snapToNav": true, "snapRadius": 1.0}
            }},
            // Static rotated cover bunker carrying its own local-space cover spot (nested prefab pattern!)
            {"id": "bunker", "name": "Bunker", "components": {"Transform": {"translation": [3, 0, 0], "rotation": rot90}}},
            {"id": "bunker_cover", "name": "Bunker Cover", "parent": "bunker", "components": {
                "Transform": {"translation": [1, 0, 0]},
                "Spot": {"id": "cover_a", "offset": [0, 0, 0.5], "facing": [0, 0, -1], "tags": ["cover"]}
            }}
        ]
    }));
    let script = r#"
    function step(f) {
      const npc = {}
      const actors = {}
      const s = f.npc.spots
      // Tick 1: wingman claims slot_left; leader moves to [1,0,-1] and turns 90 deg CCW
      if (f.tick === 1) {
        npc.claims = [{agent: "wingman", spot: "slot_left"}]
        actors.leader = {translation: [1, 0, -1], rotation: [0, 0.70710678, 0, 0.70710678]}
      }
      // Tick 2: move leader near far edge [5.5, 0, 5.5] facing identity so slot_right [7.5, 0, 6.5] hangs off-mesh!
      if (f.tick === 2) {
        actors.leader = {translation: [5.5, 0, 5.5], rotation: [0, 0, 0, 1]}
      }
      const log = (f.state.log || []).concat([{
        tick: f.tick,
        leftPos: s.slot_left.position,
        leftFacing: s.slot_left.facing,
        leftSnapped: s.slot_left.snapped,
        rightNavValid: s.slot_right.navValid,
        coverPos: s.cover_a.position,
        coverFacing: s.cover_a.facing,
        wingmanClaims: f.npc.agents.wingman.claims
      }])
      return { npc, actors, state: { log } }
    }
    return { step }
    "#;
    p.scripts.insert(p.game.rules.clone(), script.into());
    let mut r = run(&p);
    r.advance(3).unwrap();
    let log = r.state.play.as_ref().unwrap().state["log"]
        .as_array()
        .unwrap();

    // Tick 1: leader at origin -> slot_left near [-2, 0, 1] snapped on navmesh
    let lp1: [f32; 3] = read(log[0]["leftPos"].clone());
    assert!((lp1[0] - (-2.)).abs() <= 0.5 && (lp1[2] - 1.).abs() <= 0.5, "{lp1:?}");
    assert_eq!(log[0]["leftSnapped"], true);
    assert_eq!(log[0]["rightNavValid"], true);

    // Static bunker at [3,0,0] rotated 90 deg CCW (+X -> -Z, +Z -> +X):
    // child translation [1,0,0] + spot offset [0,0,0.5] = [1,0,0.5] local -> rotated [0.5, 0, -1] -> world [3.5, 0, -1.0]
    let cp: [f32; 3] = read(log[0]["coverPos"].clone());
    assert!((cp[0] - 3.5).abs() < 1e-4 && (cp[2] - (-1.0)).abs() < 1e-4, "{cp:?}");
    // local facing [0,0,-1] rotated 90 deg CCW -> [-1, 0, 0]
    let cf: [f32; 3] = read(log[0]["coverFacing"].clone());
    assert!((cf[0] - (-1.0)).abs() < 1e-4 && cf[2].abs() < 1e-4, "{cf:?}");

    // Tick 2: leader moved to [1,0,-1] and rotated 90 deg CCW!
    // slot_left local [-2,0,1] rotated -> [1,0,2] -> world [2,0,1]!
    // And wingman's live `claims[0]` automatically carries the updated world-space position & facing!
    let lp2: [f32; 3] = read(log[1]["leftPos"].clone());
    assert!((lp2[0] - 2.).abs() <= 0.5 && (lp2[2] - 1.).abs() <= 0.5, "{lp2:?}");
    let lf2: [f32; 3] = read(log[1]["leftFacing"].clone());
    assert!((lf2[0] - (-1.)).abs() < 1e-3, "{lf2:?}");
    assert_eq!(log[1]["wingmanClaims"][0]["spot"], "slot_left");
    assert_eq!(log[1]["wingmanClaims"][0]["position"], log[1]["leftPos"]);
    assert_eq!(log[1]["wingmanClaims"][0]["expires"], 5); // claimed at tick 1 + leaseTicks 4

    // Tick 3: leader at [5.5, 0, 5.5] -> slot_right at [7.5, 0, 6.5] is outside [-6,6] navmesh + snapRadius 1.0 -> navValid = false!
    assert_eq!(log[2]["rightNavValid"], false);

    // Replay equivalence
    let digest = r.state.digest();
    let saved = r.recording();
    r.seek(1).unwrap();
    r.advance(2).unwrap();
    assert_eq!(r.state.digest(), digest);
    r.restore(&saved).unwrap();
    assert_eq!(r.state.digest(), digest);
}

#[test]
fn spot_claims_priority_tie_breaking_leases_preempt_and_sdk_retirement() {
    let mut p = fixtures::example();
    p.kits.clear();
    p.game.requirements.clear();
    p.game.terrain = Some(Terrain::default());
    p.game.play = Some(read(json!({
        "sdk": {
            "version": 1,
            "behaviors": {
                "claimer": {
                    "script": "claimer",
                    "read": ["Npc"],
                    "write": ["Npc"],
                    "hooks": ["onTick", "onDecide"],
                    "state": {"type": "object", "properties": {"modes": {"type": "array", "items": {"type": "string"}, "default": []}}}
                }
            }
        },
        "npc": {
            "profiles": {"guard": {"range": 10}},
            "policies": {
                "cover_user": {
                    "entry": "exposed",
                    "modes": {"exposed": {}, "in_cover": {}},
                    "transitions": [
                        {"from": "exposed", "to": "in_cover", "when": [{"sensor": "hasClaim", "tag": "cover"}]},
                        {"from": "in_cover", "to": "exposed", "when": [{"sensor": "hasClaim", "tag": "cover", "value": false}]}
                    ]
                }
            },
            "agents": {
                "alpha": {"profile": "guard", "policy": "cover_user"},
                "beta": {"profile": "guard", "policy": "cover_user"},
                "gamma": {"profile": "guard", "policy": "cover_user"},
                "temp0": {"profile": "guard", "policy": "cover_user"}
            },
            "spots": {
                "s1": {"position": [1, 0, 0], "tags": ["cover"], "capacity": 1, "leaseTicks": 3}
            }
        }
    })));
    p.scene = read(json!({
        "schema": 1,
        "scene": p.game.scene,
        "entities": [
            {"id": "camera", "name": "Cam", "components": {"Transform": {"translation": [0,4,7]}, "Camera": {"target": [0,0,0], "fov": 45}}},
            {"id": "alpha", "name": "Alpha", "components": {"Transform": {"translation": [0,0,0]}, "Driver": {"bindings": {"b": {"module": "claimer"}}}}},
            {"id": "beta", "name": "Beta", "components": {"Transform": {"translation": [0,0,1]}, "Driver": {"bindings": {"b": {"module": "claimer"}}}}},
            {"id": "gamma", "name": "Gamma", "components": {"Transform": {"translation": [0,0,2]}, "Driver": {"bindings": {"b": {"module": "claimer"}}}}},
            {"id": "temp0", "name": "Temp", "components": {"Transform": {"translation": [0,0,3]}, "Driver": {"pool": "scout", "bindings": {"b": {"module": "claimer"}}}}}
        ]
    }));
    let behavior = r#"
    return {
      onTick(c) {
        // Tick 1: alpha and beta contend at equal priority -> alpha wins (stable ID tie-break).
        if (c.tick === 1 && (c.id === "alpha" || c.id === "beta")) c.claimSpot("s1", {priority: 5})
        // Tick 2: gamma preempts with higher priority 10 (leaseTicks 2 -> expires at tick 4).
        if (c.tick === 2 && c.id === "gamma") c.claimSpot("s1", {priority: 10, leaseTicks: 2, preempt: true})
        // Tick 4: lease expired! temp0 (spawned on tick 3) claims s1 with no expiry override (uses spot leaseTicks=3).
        if (c.tick === 4 && c.id === "temp0") c.claimSpot("s1", {priority: 1})
      },
      onDecide(c) {
        c.state.modes = c.state.modes.concat([c.npc.policy.mode])
      }
    }
    "#;
    let world_script = r#"
    return {
      step(f) {
        if (f.tick === 3) f.spawn("scout", {translation: [0,0,3]})
        // Tick 5: destroy temp0 -> its claim must auto-release!
        if (f.tick === 5) f.destroy("temp0")
        // Tick 6: respawn temp0 at generation 2 -> must NOT inherit generation 1's claim!
        if (f.tick === 6) f.spawn("scout", {translation: [0,0,3]})
        const holder = f.npc.spots.s1.holders[0]?.holder?.id ?? null
        const gen = f.npc.spots.s1.holders[0]?.holder?.generation ?? null
        const hist = (f.state.hist || []).concat([{tick: f.tick, holder, gen, available: f.npc.spots.s1.available}])
        return { state: { hist } }
      }
    }
    "#;
    p.scripts.insert(p.game.rules.clone(), world_script.into());
    p.scripts.insert("claimer".into(), behavior.into());
    let mut r = run(&p);
    r.advance(7).unwrap();

    let hist = r.state.play.as_ref().unwrap().state["hist"]
        .as_array()
        .unwrap();
    // Tick 1 (before tick 1 commit): unclaimed
    assert_eq!(hist[0]["holder"], Value::Null);
    // Tick 2: alpha won equal-priority contention against beta!
    assert_eq!(hist[1]["holder"], "alpha");
    assert_eq!(hist[1]["available"], 0);
    // Tick 3: gamma preempted alpha on tick 2!
    assert_eq!(hist[2]["holder"], "gamma");
    // Tick 4: gamma's 2-tick lease expired at tick 4!
    assert_eq!(hist[3]["holder"], Value::Null);
    assert_eq!(hist[3]["available"], 1);
    // Tick 5: temp0 (gen 1) claimed s1 on tick 4!
    assert_eq!(hist[4]["holder"], "temp0");
    assert_eq!(hist[4]["gen"], 1);
    // Tick 6: temp0 destroyed on tick 5 -> claim auto-released!
    assert_eq!(hist[5]["holder"], Value::Null);
    // Tick 7: temp0 respawned at gen 2 -> still unclaimed!
    assert_eq!(hist[6]["holder"], Value::Null);

    // Declarative policy on alpha transitioned exposed -> in_cover on tick 2 (when holding cover claim) -> exposed on tick 3 (after preempt)!
    let alpha_modes = &r.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members["alpha"]
        .bindings["b"]
        .state["modes"];
    assert_eq!(alpha_modes[0], "exposed");
    assert_eq!(alpha_modes[1], "in_cover");
    assert_eq!(alpha_modes[2], "exposed");

    // Verify snapshot & seek replay equivalence
    let digest = r.state.digest();
    let saved = r.recording();
    r.seek(2).unwrap();
    r.advance(5).unwrap();
    assert_eq!(r.state.digest(), digest);
    r.restore(&saved).unwrap();
    assert_eq!(r.state.digest(), digest);
}

#[test]
fn spots_query_cover_exposure_nav_reachability_and_tie_breaking() {
    init_hosts();
    let mut p = fixtures::example();
    p.kits.clear();
    p.game.requirements.clear();
    p.game.terrain = Some(Terrain::default());
    p.game.play = Some(read(json!({
        "navigation": {"bounds": [-8, -8, 8, 8], "cell": 0.5},
        "npc": {
            "profiles": {"tact": {"range": 25}},
            "agents": {
                "scout": {"profile": "tact", "team": "blue"},
                "ally": {"profile": "tact", "team": "blue"},
                "enemy": {"profile": "tact", "team": "red"}
            },
            "ambient": 0.1,
            "lights": {
                "floodlight": {"origin": [-4, 2, -2], "radius": 5.0, "intensity": 4.0, "shadows": false}
            },
            "spots": {
                "dark_cover": {"position": [-4, 0, 2], "tags": ["cover"], "snapToNav": true},
                "lit_cover": {"position": [-4, 0, -2], "tags": ["cover"], "snapToNav": true},
                "exposed_spot": {"position": [4, 0, 0], "tags": ["cover"], "snapToNav": true},
                "offmesh_spot": {"position": [20, 0, 0], "tags": ["cover"], "snapToNav": false},
                "tie_b": {"position": [0, 0, 4], "tags": ["symmetry"], "snapToNav": true},
                "tie_a": {"position": [0, 0, 4], "tags": ["symmetry"], "snapToNav": true}
            }
        }
    })));
    p.scene = read(json!({
        "schema": 1,
        "scene": p.game.scene,
        "entities": [
            {"id": "camera", "name": "Cam", "components": {"Transform": {"translation": [0,6,10]}, "Camera": {"target": [0,0,0], "fov": 45}}},
            {"id": "scout", "name": "Scout", "tags": ["ally"], "components": {
                "Transform": {"translation": [-2, 0.9, 0]},
                "Driver": {},
                "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
            }},
            {"id": "ally", "name": "Ally", "tags": ["ally"], "components": {
                "Transform": {"translation": [-2, 0.9, 3]},
                "Driver": {},
                "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
            }},
            {"id": "enemy", "name": "Enemy", "tags": ["hostile"], "components": {
                "Transform": {"translation": [0, 0.9, 0]},
                "Driver": {},
                "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
            }},
            // Cover wall at x = -2.5 blocking sight from enemy (0, 0.9, 0) to dark_cover (-4, 0, 2) and lit_cover (-4, 0, -2)
            {"id": "cover_wall", "name": "Wall", "components": {
                "Transform": {"translation": [-2.5, 1.5, 0]},
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.3, 1.5, 3.0]}}
            }}
        ]
    }));
    p.scripts.insert(
        p.game.rules.clone(),
        "return { step() { return {} } }".into(),
    );

    // 1. Offline evaluation: coverFrom + reachable + pathCost + exposure (prefer dark!)
    let q = json!({
        "type": "spots",
        "actor": "scout",
        "from": {"kind": "spots", "tags": ["cover"], "unclaimed": true},
        "criteria": [
            {"kind": "reachable", "filter": true},
            {"kind": "coverFrom", "from": "enemy", "filter": true, "weight": 2.0},
            {"kind": "exposure", "max": 4.0, "weight": 1.5},
            {"kind": "pathCost", "max": 20.0, "weight": 0.5}
        ],
        "includeRejected": true
    });
    let report = spots::evaluate_project(&p, &q).unwrap();
    // offmesh_spot fails `reachable`, exposed_spot fails `coverFrom` -> only dark_cover and lit_cover pass!
    assert_eq!(report["evaluated"], 4);
    assert_eq!(report["passed"], 2);
    let cands = report["candidates"].as_array().unwrap();
    // dark_cover has exposure ~0.1 (score ~0.975) vs lit_cover under floodlight (exposure ~2.9+, lower score)
    assert_eq!(cands[0]["id"], "dark_cover");
    assert_eq!(cands[1]["id"], "lit_cover");
    assert_eq!(cands[0]["breakdown"][1]["blocker"], "cover_wall");
    assert!(
        cands[0]["breakdown"][2]["raw"].as_f64().unwrap()
            < cands[1]["breakdown"][2]["raw"].as_f64().unwrap()
    );
    let rej = report["rejected"].as_array().unwrap();
    assert!(rej.iter().any(|r| r["id"] == "offmesh_spot" && r["reason"] == "filter:reachable"));
    assert!(rej.iter().any(|r| r["id"] == "exposed_spot" && r["reason"] == "filter:coverFrom"));

    // 2. Deterministic tie-breaking: identical positions & scores break strictly by ascending ID ("tie_a" < "tie_b")
    let tie_q = json!({
        "type": "spots",
        "actor": "scout",
        "from": {"kind": "spots", "tags": ["symmetry"]},
        "criteria": [{"kind": "distance", "to": "enemy", "weight": 1.0}]
    });
    let tie = spots::evaluate_project(&p, &tie_q).unwrap();
    assert_eq!(tie["candidates"][0]["id"], "tie_a");
    assert_eq!(tie["candidates"][1]["id"], "tie_b");
    assert_eq!(tie["candidates"][0]["score"], tie["candidates"][1]["score"]);

    // 3. Unclaimed filter in live run excludes spots claimed by another actor
    let (stage, mut g) = game(&p);
    tick(
        &mut g,
        &stage,
        1,
        json!({"claims": [{"agent": "ally", "spot": "dark_cover"}]}),
    );
    let live = g.evaluate_spots(&stage, &q).unwrap();
    assert_eq!(live["passed"], 1);
    assert_eq!(live["candidates"][0]["id"], "lit_cover");
}

#[test]
fn spots_query_nav_ring_nav_grid_actors_flanking_los_and_spacing() {
    init_hosts();
    let mut p = fixtures::example();
    p.kits.clear();
    p.game.requirements.clear();
    p.game.terrain = Some(Terrain::default());
    p.game.play = Some(read(json!({
        "navigation": {"bounds": [-8, -8, 8, 8], "cell": 0.5},
        "npc": {
            "profiles": {"unit": {"range": 20, "forward": [0, 0, -1]}},
            "agents": {
                "flanker": {"profile": "unit", "team": "blue"},
                "buddy": {"profile": "unit", "team": "blue"},
                "boss": {"profile": "unit", "team": "red"}
            }
        }
    })));
    p.scene = read(json!({
        "schema": 1,
        "scene": p.game.scene,
        "entities": [
            {"id": "camera", "name": "Cam", "components": {"Transform": {"translation": [0,6,10]}, "Camera": {"target": [0,0,0], "fov": 45}}},
            // boss at origin facing -Z ([0,0,-1]) -> behind boss is +Z ([0,0,+3])!
            {"id": "boss", "name": "Boss", "tags": ["hostile"], "components": {
                "Transform": {"translation": [0, 0.9, 0]},
                "Driver": {},
                "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
            }},
            {"id": "flanker", "name": "Flanker", "tags": ["squad"], "components": {
                "Transform": {"translation": [3, 0.9, 0]},
                "Driver": {},
                "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
            }},
            // buddy sits near [0, 0, +3] so spacing pushes flanker away if spacing weight is high!
            {"id": "buddy", "name": "Buddy", "tags": ["squad"], "components": {
                "Transform": {"translation": [-3, 0.9, 0]},
                "Driver": {},
                "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
            }}
        ]
    }));
    p.scripts.insert(p.game.rules.clone(), "return { step() { return {} } }".into());

    // 1. navRing around boss + dot/facing flanking (prefer -1 = directly behind boss at +Z) + lineOfSight + spacing from buddy
    let ring_q = json!({
        "type": "spots",
        "actor": "flanker",
        "from": {"kind": "navRing", "center": "boss", "minRadius": 3.0, "maxRadius": 3.0, "rings": 1, "spokes": 8},
        "criteria": [
            {"kind": "dot", "of": "boss", "prefer": -1.0, "weight": 2.0},
            {"kind": "lineOfSight", "to": "boss", "want": true, "filter": true, "weight": 1.0},
            {"kind": "spacing", "team": "blue", "min": 2.0, "filter": true, "weight": 0.5}
        ],
        "limit": 3
    });
    let ring = spots::evaluate_project(&p, &ring_q).unwrap();
    let best_pos: [f32; 3] = read(ring["candidates"][0]["position"].clone());
    // Directly behind boss (facing -Z) is +Z (~[0, 0, +3])!
    assert!(best_pos[2] > 2.2 && best_pos[0].abs() < 1.0, "expected behind boss (+Z), got {best_pos:?}");

    // 2. navGrid generator + reachable + pathCost
    let grid_q = json!({
        "type": "spots",
        "actor": "flanker",
        "from": {"kind": "navGrid", "center": [0, 0, 0], "halfExtent": 3.0, "spacing": 1.5},
        "criteria": [
            {"kind": "reachable", "filter": true},
            {"kind": "pathCost", "max": 10.0, "weight": 1.0}
        ],
        "limit": 4
    });
    let grid = spots::evaluate_project(&p, &grid_q).unwrap();
    assert_eq!(grid["returned"], 4);
    assert!(grid["expansions"].as_u64().unwrap() > 0);
    // Closest grid point to flanker [3, 0, 0] is [3, 0, 0] (smallest path cost -> highest score)
    let closest: [f32; 3] = read(grid["candidates"][0]["position"].clone());
    assert!(closest[0] >= 2.5 && closest[2].abs() <= 0.6, "{closest:?}");

    // 3. actors generator filtered by team and tag
    let actors_q = json!({
        "type": "spots",
        "actor": "flanker",
        "from": {"kind": "actors", "team": "red", "tag": "hostile"},
        "criteria": [{"kind": "distance", "to": "flanker", "weight": 1.0}]
    });
    let actors = spots::evaluate_project(&p, &actors_q).unwrap();
    assert_eq!(actors["returned"], 1);
    assert_eq!(actors["candidates"][0]["id"], "boss");
}

#[test]
fn spots_query_via_sdk_scene_request_and_world_queries_replay_identical() {
    init_hosts();
    let mut p = fixtures::example();
    p.kits.clear();
    p.game.requirements.clear();
    p.game.terrain = Some(Terrain::default());
    p.game.play = Some(read(json!({
        "sdk": {
            "version": 1,
            "behaviors": {
                "planner": {
                    "script": "planner",
                    "read": ["Transform", "Body", "Npc"],
                    "write": ["Npc"],
                    "hooks": ["onTick"],
                    "state": {"type": "object", "properties": {
                        "syncPick": {"type": "string", "default": ""},
                        "asyncPick": {"type": "string", "default": ""}
                    }}
                }
            }
        },
        "npc": {
            "profiles": {"guard": {"range": 15}},
            "agents": {"agent": {"profile": "guard", "team": "blue"}},
            "spots": {
                "near_cover": {"position": [1, 0, 0], "tags": ["cover"]},
                "far_cover": {"position": [6, 0, 0], "tags": ["cover"]}
            }
        }
    })));
    p.scene = read(json!({
        "schema": 1,
        "scene": p.game.scene,
        "entities": [
            {"id": "camera", "name": "Cam", "components": {"Transform": {"translation": [0,4,7]}, "Camera": {"target": [0,0,0], "fov": 45}}},
            {"id": "agent", "name": "Agent", "components": {
                "Transform": {"translation": [0, 0.9, 0]},
                "Driver": {"bindings": {"p": {"module": "planner"}}},
                "Body": {"kind": "kinematic", "shape": {"type": "capsule", "radius": 0.3, "halfHeight": 0.6}}
            }}
        ]
    }));
    let q_js = r#"{type:"spots", actor:c.me, from:{kind:"spots", tags:["cover"], unclaimed:true}, criteria:[{kind:"distance", weight:1}]}"#;
    let behavior = format!(
        r#"return {{ onTick(c) {{
            const sync = c.scene({q_js})
            c.state.syncPick = sync.candidates[0]?.id || ""
            if (c.tick === 1) c.request("deferred", {q_js})
            if (c.tick === 2) {{
                c.state.asyncPick = c.results.deferred.candidates[0]?.id || ""
                c.claimSpot(c.state.asyncPick)
            }}
        }} }}"#
    );
    let world_script = r#"
    return {
      step(f) {
        if (f.tick === 1) {
          f.request("worldSpots", {type:"spots", actor:"agent", from:{kind:"spots", tags:["cover"]}, criteria:[{kind:"distance", weight:1}]})
        }
        return { state: { worldPick: f.results.worldSpots?.candidates?.[0]?.id ?? f.state.worldPick ?? null } }
      }
    }
    "#;
    p.scripts.insert(p.game.rules.clone(), world_script.into());
    p.scripts.insert("planner".into(), behavior);

    let mut r = run(&p);
    r.advance(3).unwrap();
    let member_state = &r.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members["agent"]
        .bindings["p"]
        .state;
    assert_eq!(member_state["syncPick"], "near_cover");
    assert_eq!(member_state["asyncPick"], "near_cover");
    assert_eq!(
        r.state.play.as_ref().unwrap().state["worldPick"],
        "near_cover"
    );
    // Also verify non-SDK world `return { queries: { ... } }` works identically!
    let mut non_sdk = p.clone();
    non_sdk.game.play.as_mut().unwrap().sdk = None;
    non_sdk.scene.entities[1]
        .components
        .driver
        .as_mut()
        .unwrap()
        .bindings
        .clear();
    non_sdk.scripts.insert(
        non_sdk.game.rules.clone(),
        r#"return { step(f) {
            return {
                queries: { cover: { type:"spots", actor:"agent", from:{kind:"spots", tags:["cover"]}, criteria:[{kind:"distance", weight:1}] } },
                state: { hit: f.hits.cover?.candidates?.[0]?.id ?? null }
            }
        }}"#
        .into(),
    );
    let mut r2 = run(&non_sdk);
    r2.advance(2).unwrap();
    assert_eq!(r2.state.play.as_ref().unwrap().state["hit"], "near_cover");

    // Replay & snapshot equivalence for SDK run
    let digest = r.state.digest();
    let saved = r.recording();
    r.seek(1).unwrap();
    r.advance(2).unwrap();
    assert_eq!(r.state.digest(), digest);
    r.restore(&saved).unwrap();
    assert_eq!(r.state.digest(), digest);
}

#[test]
fn scripted_session_survives_the_default_horizon() {
    let mut p = project("return {step(f){return {state:{t:f.tick}}}}", base());
    let end = MAX_TICKS + 1026;
    p.game.tick_limit = end;
    let mut r = run(&p);
    for i in 0..end - 1 {
        // A changed axis per tick must fit the recording as well as live play.
        r.control(json!({"moveX": if i % 2 == 0 { 1 } else { -1 }})).unwrap();
        r.advance(1).unwrap();
    }
    assert_eq!(state(&r).tick, end - 1);
    assert!(r.state.result.is_none());
    let recording = r.recording();
    assert_eq!(recording.inputs.len(), (end - 1) as usize);
    r.restore(&recording).unwrap();
    assert_eq!(state(&r).tick, end - 1);
    r.advance(1).unwrap();
    assert_eq!(r.state.result.as_ref().unwrap().reason, "time_limit");
    p.game.tick_limit = MAX_PLAY_TICKS;
    p.validate().unwrap();
    p.game.tick_limit += 1;
    assert!(p.validate().is_err());
    let mut sample = fixtures::example();
    sample.game.tick_limit = MAX_PLAY_TICKS;
    sample.validate().unwrap();
    sample.game.tick_limit += 1;
    assert!(sample.validate().is_err());
}

fn level_fixture(src: &str) -> Project {
    serde_json::from_value(json!({
        "game":{"schema":1,"id":"travel","name":"Travel","scene":"catalog","seed":1,"tickLimit":520,
            "rules":"main","terrain":{},"environment":{},
            "play":{"state":{"base":5},"physics":{"gravity":[0,0,0]},
                "levels":{"version":1,"initial":"dock","shared":["camera","hero"],
                    "leadTicks":2,"cancelInput":"back",
                    "references":["hero","beacon","inside","door","marker"],
                    "scenes":{"dock":{"state":{"location":"outside"}},"hall":{
                        "tags":["indoors"],"camera":"alt","state":{"location":"inside"},
                        "terrain":{"elevation":2},"environment":{"fog":1.2,"waterY":-2}
                    }}
                }
            }},
        "scene":{"schema":1,"scene":"catalog","entities":[
            {"id":"camera","name":"Default","components":{"Transform":{"translation":[0,4,8]},"Camera":{"target":[0,0,0],"fov":50}}},
            {"id":"hero","name":"Shared actor","components":{"Transform":{"translation":[1,4,0]},"Body":{"velocity":[3,0,0],"linearDamping":0},"Driver":{}}},
            {"id":"beacon","name":"Outdoor","components":{"Transform":{"translation":[-5,2,0]},"Driver":{},"Collider":{"radius":1}}},
            {"id":"marker","name":"Beacon child","parent":"beacon","components":{}},
            {"id":"door","name":"Indoor body","tags":["indoors"],"components":{"Transform":{"translation":[5,2,0]},"Body":{"kind":"static"},"Collider":{"radius":1}}},
            {"id":"inside","name":"Indoor actor","tags":["indoors"],"components":{"Driver":{}}},
            {"id":"alt","name":"Interior","tags":["indoors"],"components":{"Transform":{"translation":[0,7,10]},"Camera":{"target":[0,2,0],"fov":62}}}
        ]},
        "scripts":{"main":src},
    }))
    .unwrap()
}

#[test]
fn npc_memories_follow_the_actor_but_unloaded_subjects_expire() {
    crate::register_sim();
    let mut p = level_fixture(
        r#"return {step(f){
        if(f.tick===1)return {npc:{write:[
          {agent:"hero",key:"route",value:"pier"},
          {agent:"hero",key:"watch",value:"beacon"}]},level:{to:"hall",carry:{entities:["hero"]}}}
        return {}
    }}"#,
    );
    p.game.play.as_mut().unwrap().npc = Some(
        serde_json::from_value(json!({
            "profiles":{"lookout":{"range":12,"fov":120}},
            "agents":{"hero":{"profile":"lookout","targets":["beacon","inside"]},
                      "beacon":{"profile":"lookout"},"inside":{"profile":"lookout"}},
            "facts":{"route":{"type":"string","ttl":5},"watch":{"type":"entity"}}
        }))
        .unwrap(),
    );
    let code = cook_rules(&sdk::link(&p, &p.scripts["main"]).unwrap()).unwrap();
    let mut r = Run::new(&p, &code, 17, 0).unwrap();
    r.advance(3).unwrap();
    let npc = state(&r);
    assert_eq!(npc.tick, 3);
    assert_eq!(npc.agents.len(), 2);
    assert!(npc.agents.contains_key("inside"));
    assert!(!npc.agents.contains_key("beacon"));
    let facts = &npc.agents["hero"].view.facts;
    assert!(facts.contains_key("route"));
    assert!(!facts.contains_key("watch"));
    r.advance(3).unwrap();
    assert!(state(&r).agents["hero"].view.facts.is_empty());
}

#[test]
fn npc_parallel_perception_digests_match_across_thread_counts() {
    crate::register_sim();
    // Heavy NPC perception: 48 agents × 16 targets × 12 occluders + sun + 4 shadow lights + 8 sounds
    let agent_count = 48usize;
    let target_count = 16usize;
    let mut p = fixtures::example();
    p.kits.clear();
    p.game.requirements.clear();
    p.game.terrain = Some(Terrain::default());
    let mut entities = vec![json!({
        "id": "camera",
        "name": "Opening",
        "components": {
            "Transform": {"translation": [0, 10, 20]},
            "Camera": {"target": [0, 0, 0], "fov": 45}
        }
    })];
    let mut targets = Vec::new();
    for t in 0..target_count {
        let id = format!("target_{t:02}");
        let a = (t as f32) * std::f32::consts::TAU / (target_count as f32);
        let r = 3.0 + (t % 4) as f32 * 1.4;
        entities.push(json!({
            "id": id,
            "name": format!("Target {t}"),
            "components": {
                "Transform": {"translation": [a.cos() * r, 1.0, a.sin() * r]},
                "Driver": {},
                "Body": {"kind": "kinematic", "shape": {"type": "sphere", "radius": 0.3}}
            }
        }));
        targets.push(id);
    }
    for w in 0..12 {
        let a = (w as f32) * std::f32::consts::TAU / 12.0 + 0.12;
        entities.push(json!({
            "id": format!("wall_{w:02}"),
            "name": format!("Wall {w}"),
            "components": {
                "Transform": {"translation": [a.cos() * 6.0, 1.0, a.sin() * 6.0]},
                "Body": {"kind": "static", "shape": {"type": "box", "halfExtents": [0.4, 1.5, 1.2]}}
            }
        }));
    }
    let mut agents = serde_json::Map::new();
    for a in 0..agent_count {
        let id = format!("npc_{a:03}");
        let ang = (a as f32) * std::f32::consts::TAU / (agent_count as f32);
        let r = 9.0 + (a % 5) as f32 * 1.2;
        let yaw = (-ang.cos()).atan2(-ang.sin());
        let q = glam::Quat::from_rotation_y(yaw).to_array();
        entities.push(json!({
            "id": id,
            "name": format!("Npc {a}"),
            "components": {
                "Transform": {"translation": [ang.cos() * r, 1.0, ang.sin() * r], "rotation": q},
                "Driver": {},
                "Body": {"kind": "kinematic", "shape": {"type": "sphere", "radius": 0.25}}
            }
        }));
        agents.insert(
            id,
            json!({
                "profile": "guard",
                "targets": targets,
                "team": if a % 2 == 0 { "north" } else { "south" }
            }),
        );
    }
    let npc_cfg = json!({
        "ambient": 0.15,
        "sun": {"direction": [0.4, 1.0, 0.3], "intensity": 0.9, "distance": 30.0},
        "lights": {
            "l0": {"origin": [3.0, 3.0, 3.0], "intensity": 1.2, "radius": 14.0, "shadows": true},
            "l1": {"origin": [-3.0, 3.0, -3.0], "intensity": 1.2, "radius": 14.0, "shadows": true},
            "l2": {"origin": [3.0, 3.0, -3.0], "intensity": 1.0, "radius": 14.0, "shadows": true},
            "l3": {"origin": [-3.0, 3.0, 3.0], "intensity": 1.0, "radius": 14.0, "shadows": true}
        },
        "profiles": {
            "guard": {
                "forward": [0.0, 0.0, 1.0],
                "range": 25.0,
                "fov": 160.0,
                "hearing": 26.0,
                "obstruction": 0.35,
                "proximity": 4.0,
                "occlusion": true,
                "minExposure": 0.05
            }
        },
        "agents": agents
    });
    p.game.play = Some(serde_json::from_value(json!({"npc": npc_cfg})).unwrap());
    p.scene = serde_json::from_value(json!({
        "schema": 1,
        "scene": p.game.scene,
        "entities": entities
    }))
    .unwrap();
    p.validate().unwrap();
    let npc_stage = Stage::from_project(&p);
    let npc_template = Arcade::start(&p, &npc_stage, p.game.play.as_ref().unwrap()).unwrap();
    let npc_ticks = 12u32;

    let run_threads = |threads: usize| {
        world::parallel::with_threads(threads, || {
            let mut g = npc_template.clone();
            for tick in 1..=npc_ticks {
                g.sense_npc(&npc_stage, tick).unwrap();
                let sounds: Vec<Sound> = (0..8)
                    .map(|s| Sound {
                        category: "step".into(),
                        source: Some(format!("target_{:02}", (tick as usize + s) % target_count)),
                        origin: None,
                        intensity: 0.95,
                        range: Some(22.0),
                    })
                    .collect();
                let raw = RawChanges(
                    serde_json::to_value(NpcChanges {
                        sounds,
                        ..Default::default()
                    })
                    .unwrap(),
                );
                g.commit_npc(&npc_stage, Some(raw)).unwrap();
            }
            let world_storage = g.npc.as_ref().unwrap();
            let direct_storage = downcast_storage(world_storage).unwrap();
            let d1 = world::fingerprint(world_storage);
            let d2 = world::fingerprint(direct_storage);
            assert_eq!(d1, d2, "TypedJson fingerprint must match direct NpcStorage");
            d1
        })
    };

    let base_digest = run_threads(1);
    for threads in [2usize, 4] {
        assert_eq!(
            run_threads(threads),
            base_digest,
            "NPC parallel perception digest diverged at {threads} threads"
        );
    }
}

/// What a character sees, hears, remembers and claims stays where it is when the origin of a
/// streamed world moves, and so does the ground it can walk on.
#[test]
fn knowledge_keeps_its_place_when_the_frame_origin_moves() {
    let source = r#"function step(f) {
        const a = f.npc.agents.watcher, o = f.level.stream.origin.map(c => c * 64), fixed = p => [p[0] + o[0], p[1], p[2] + o[2]]
        const npc = {}
        if (f.tick === 1) npc.claims = [{ agent: "watcher", spot: "rally" }]
        if (f.tick % 2) npc.sounds = [{ source: "player", category: "step", intensity: 0.8 }]
        if ([2, 48].includes(f.tick)) npc.write = [{ agent: "watcher", key: "post", value: a.visible[0].position }]
        return { npc, state: {
            seen: a.visible.map(v => [v.id, fixed(v.position), v.distance]), heard: a.heard.map(h => [h.category, h.tick, h.intensity, fixed(h.origin)]),
            claims: a.claims.map(c => [c.spot, fixed(c.position)]), post: a.facts.post ? fixed(a.facts.post.value) : [],
        } }
    }
    return { step }"#;
    init_hosts();
    let mut rules = base();
    rules["facts"]["post"] = json!({"type": "position"});
    rules["spots"] = json!({"rally": {"position": [2, 0, 2], "facing": [0, 0, 1], "tags": ["rally"]}});
    // A lamp and a bank of mist that the settings place stay there as well.
    rules["ambient"] = json!(0.1);
    rules["lights"] = json!({"lamp": {"origin": [0, 3, -4], "radius": 6, "intensity": 1}});
    let mut p = project(source, rules);
    p.game.environment.atmosphere = Some(read(json!({"sight": true, "volumes": [
        {"id": "bank", "kind": "mist", "center": [0, 1, -2], "radii": [1, 3, 1], "density": 0.3, "erosion": 0}]})));
    p.game.terrain.as_mut().unwrap().form = world::Landform::Flat;
    p.game.plugin_configs.insert("navigation".into(), json!({"bounds": [-6, -6, 6, 6]}));
    p.game.plugin_configs.insert("npc".into(), json!({}));
    let mut registry = world::plugin::PluginRegistry::new();
    registry.register(crate::NpcPlugin).unwrap();
    registry.register(pe_navigation::NavigationPlugin).unwrap();
    fixtures::streamed(p, source, registry, 180, |run| {
        let watcher = &state(run).agents["watcher"];
        let native = |id: &str| run.plugin_state(id).unwrap();
        let hint = native("npc").as_any().downcast_ref::<crate::sim::NpcPluginState>().unwrap().hint("watcher").unwrap();
        let mut places = vec![hint.probe_position];
        places.extend(watcher.pending.iter().map(|sound| sound.origin).chain(watcher.view.visible.iter().map(|v| v.sample)));
        // The height tells whether one can walk there.
        let shift = run.frame_shift();
        let ground = world::plugin::SimPlugin::nav_provider(&pe_navigation::NavigationPlugin, native("navigation")).unwrap();
        for [x, z] in [[0., 0.], [2., -2.], [5., 5.], [7., 0.]] {
            let at = glam::Vec3::new(x + shift[0], 0., z + shift[2]);
            places.push([at.x, f32::from(u8::from(ground.is_walkable(at))), at.z]);
        }
        // The heights tell how clear the air is and how bright the player.
        for probe in watcher.probes.iter().filter(|probe| probe.id == "player") {
            let (air, light) = (probe.transmittance.unwrap(), probe.exposure.unwrap());
            assert!(air > 0.02 && air < 0.95 && light > 0.11, "{air} {light}");
            places.extend([air, light].map(|v| [shift[0], v, shift[2]]));
        }
        places
    });
}

#[test]
fn trace_depth_above_sixteen_roundtrips_through_snapshot() {
    let mut cfg = base();
    cfg["traceDepth"] = json!(32);
    let p = project(MONITOR, cfg);
    let mut r = run(&p);
    r.advance(24).unwrap();
    let storage = state(&r);
    assert_eq!(storage.agents["watcher"].traces().len(), 24);

    // Direct NpcStorage snapshot roundtrip (previously failed at History::deserialize len > 16).
    let raw = serde_json::to_vec(storage).unwrap();
    let restored: NpcStorage = serde_json::from_slice(&raw).unwrap();
    assert_eq!(restored, *storage);
    assert_eq!(restored.agents["watcher"].traces().len(), 24);

    // Full Run state roundtrip preserves all 24 traces.
    let state_json = serde_json::to_vec(&r.state).unwrap();
    let restored_state: world::State = serde_json::from_slice(&state_json).unwrap();
    assert_eq!(
        npc_of(restored_state.play.as_ref().unwrap()).agents["watcher"]
            .traces()
            .len(),
        24
    );
}

#[test]
fn spots_eqs_evaluates_more_than_64_candidates_and_returns_more_than_32() {
    init_hosts();
    let p = project("return { step() { return {} } }", base());
    let query = json!({
        "type": "spots",
        "actor": "watcher",
        "from": {
            "kind": "navRing",
            "minRadius": 10.0,
            "maxRadius": 500.0,
            "rings": 10,
            "spokes": 16,
            "snapToNav": false
        },
        "criteria": [
            {"kind": "distance", "to": "player", "max": 50_000.0, "weight": 1.0}
        ],
        "maxCandidates": 160,
        "limit": 64,
        "navBudget": 16_384
    });
    let report = spots::evaluate_project(&p, &query).unwrap();
    assert_eq!(report["evaluated"], 160);
    assert_eq!(report["passed"], 160);
    assert_eq!(report["returned"], 64);
    assert_eq!(report["candidates"].as_array().unwrap().len(), 64);
}

#[test]
fn lifted_npc_policy_claims_facts_and_sense_ranges_validate() {
    init_hosts();
    // Policy with >64 modes, >256 transitions, >8 conditions, >8 score terms, >1024-byte data, >256-byte reason.
    let mut modes = Map::new();
    let big_data = json!({"notes": "x".repeat(4096)});
    let score_terms: Vec<ScoreTerm> = (0..12)
        .map(|i| {
            read(json!({
                "name": format!("term_{i}"),
                "sensor": "visibleCount",
                "range": [0, 10]
            }))
        })
        .collect();
    for i in 0..80 {
        modes.insert(
            format!("mode_{i}"),
            Mode {
                score: if i == 0 { score_terms.clone() } else { vec![] },
                data: if i == 0 { Some(big_data.clone()) } else { None },
                ..Default::default()
            },
        );
    }
    let long_reason = "r".repeat(1024);
    let many_conds: Vec<PolicyCondition> = (0..12)
        .map(|i| {
            read(json!({
                "name": format!("cond_{i}"),
                "sensor": "hasVisible",
                "value": true
            }))
        })
        .collect();
    let mut transitions = Vec::new();
    for i in 0..300 {
        let from = format!("mode_{}", i % 79);
        let to = format!("mode_{}", (i % 79) + 1);
        transitions.push(Transition {
            from,
            to,
            when: if i == 0 {
                many_conds.clone()
            } else {
                vec![read(json!({"sensor": "hasVisible"}))]
            },
            on_timeout: false,
            interrupt: false,
            priority: 0,
            reason: if i == 0 { Some(long_reason.clone()) } else { None },
        });
    }
    let pol = Policy {
        entry: "mode_0".into(),
        modes,
        transitions,
    };
    pol.validate().unwrap();

    // Spot with >16 tags, >32 capacity, >32 snap_radius, and >32-deep parent hierarchy.
    let mut spot = Spot::default();
    spot.tags = (0..24).map(|i| format!("tag_{i}")).collect();
    spot.capacity = 256;
    spot.snap_radius = Some(128.0);
    spot.validate("deep_spot").unwrap();

    let mut p = project("return { step() { return {} } }", base());
    let mut prev = "watcher".to_string();
    for depth in 0..40 {
        let id = format!("chain_{depth}");
        p.scene.entities.push(read(json!({
            "id": id,
            "name": format!("Chain {depth}"),
            "parent": prev,
            "components": {"Transform": {"translation": [0, 0, 0]}}
        })));
        prev = format!("chain_{depth}");
    }
    p.scene.entities.push(read(json!({
        "id": "deep_leaf_spot",
        "name": "Deep Spot",
        "parent": prev,
        "components": {
            "Transform": {"translation": [1, 0, 0]},
            "Spot": {"capacity": 64, "snapRadius": 128}
        }
    })));
    let cfg: Config = read(json!({
        "ambient": 5000.0,
        "profiles": {"far": {"range": 50_000.0, "hearing": 50_000.0, "proximity": 50_000.0, "minExposure": 100.0}},
        "agents": {"watcher": {"profile": "far"}},
        "lights": {"beacon": {"origin": [0, 10, 0], "radius": 50_000.0, "intensity": 50_000.0}},
        "facts": {"note": {"type": "string"}}
    }));
    validate_config(&cfg).unwrap();
    let compiled = claims::compile_spots(&p, &cfg);
    let deep = &compiled["deep_leaf_spot"];
    assert_eq!(deep.chain.len(), 42);
    assert!(deep.root_actor);

    // String fact > 512 bytes (up to 65,536 bytes).
    let p_fact = project("return { step() { return {} } }", base());
    let (s, mut g) = game(&p_fact);
    let long_fact = "a".repeat(4096);
    tick(
        &mut g,
        &s,
        1,
        json!({"write": [{"agent": "watcher", "key": "goal", "value": long_fact}]}),
    );
    assert_eq!(
        npc_of(&g).agents["watcher"].view.facts["goal"].value.as_str().unwrap().len(),
        4096
    );
}

#[test]
fn a_spot_follows_an_actor_any_number_of_levels_above() {
    init_hosts();
    for n in [40, 4096] {
        let mut p = project("return {step(f){return {}}}", base());
        for i in 0..n {
            let parent = if i == 0 { "watcher".into() } else { format!("n{}", i - 1) };
            p.scene.entities.push(read(json!({"id":format!("n{i}"),"name":"Link","parent":parent,
                "components":{"Transform":{"translation":[0.25,0,0]}}})));
        }
        let mut npc = base();
        npc["spots"] = json!({"seat":{"owner":format!("n{}", n - 1)}});
        let config = read(npc);
        let spots = claims::compile_spots(&p, &config);
        let spot = &spots["seat"];
        assert!(spot.root_actor && spot.chain.len() == n + 1 && spot.chain[0].id == "watcher");
    }
}

/// Route searches share a budget, and the first one after a wall moved repairs the mesh. So they and
/// what reads the mesh after them depend on the order of the calls, which run on several threads.
#[test]
fn route_searches_and_spots_match_across_thread_counts() {
    init_hosts();
    let mut p = fixtures::example();
    p.kits.clear();
    p.game.requirements.clear();
    p.game.terrain = Some(Terrain::default());
    let shown = json!({"type":"object","properties":{"seen":{"type":"string","default":""},"n":{"type":"integer","default":0}}});
    p.game.play = Some(read(json!({
        "navigation": {"bounds":[-6,-4,6,4],"expansionsPerTick":400,"rebakePerTick":9},
        "sdk": {"version":1,"behaviors":{
            "find":{"script":"find","read":["Transform","Body"],"write":["Body"],"state":shown},
            "look":{"script":"look","read":["Transform","Body"],"state":shown}
        }}
    })));
    let mut entities = vec![
        json!({"id":"camera","name":"Cam","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}}),
        json!({"id":"wall","name":"Wall","components":{"Transform":{"translation":[0,1,0.6]},
            "Body":{"kind":"static","shape":{"type":"box","halfExtents":[0.2,1,3.4]}}}}),
    ];
    for i in 0..10 {
        entities.push(json!({"id":format!("walker{i}"),"name":"Walker","components":{
            "Transform":{"translation":[-5.25+i as f64*0.75,0.9,-3.75]},
            "Driver":{"bindings":{"find":{"module":"find"},"look":{"module":"look"}}},
            "Body":{"kind":"kinematic","sensor":true,"shape":{"type":"capsule","radius":0.3,"halfHeight":0.6}}}}));
    }
    p.scene = read(json!({"schema":1,"scene":p.game.scene,"entities":entities}));
    p.scripts.insert(
        p.game.rules.clone(),
        "return {step(f){if(f.tick%8===0)f.change('wall',{enabled:f.tick%16===0});return {}}}".into(),
    );
    // Some of them ask each tick, and they catch it if it fails.
    p.scripts.insert(
        "find".into(),
        r#"return {onTick(c){
            if((c.tick+Number(c.id.slice(6)))%3)return
            try{
                const r=c.scene({type:"route",from:[-4.25,0,3.25],to:[4.25,0,3.25]})
                c.state.n+=r.expansions
                c.state.seen=JSON.stringify(r).slice(0,300)
            }catch(e){c.state.n+=1;c.state.seen=e.message}
        }}"#
        .into(),
    );
    p.scripts.insert(
        "look".into(),
        r#"return {onTick(c){
            const s=c.scene({type:"spots",actor:c.me,from:{kind:"navGrid",center:[0,0,0],halfExtent:3,spacing:1},criteria:[{kind:"distance",weight:1}]})
            c.state.n+=s.candidates.length
            c.state.seen=JSON.stringify(s.candidates.map(x=>x.position)).slice(0,300)
        }}"#
        .into(),
    );
    let play = |threads: usize| {
        world::parallel::with_threads(threads, || {
            let mut r = run(&p);
            (0..40)
                .map(|_| {
                    r.advance(1).unwrap();
                    let members = &r.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members;
                    let shown = members.iter().map(|(id, m)| (id, m.bindings.values().map(|b| &b.state).collect::<Vec<_>>())).collect::<Vec<_>>();
                    (serde_json::to_string(&shown).unwrap(), r.state.digest())
                })
                .collect::<Vec<_>>()
        })
    };
    let one = play(1);
    assert!(one[39].0.contains("expansions") && !one[39].0.contains("turn"), "{}", one[39].0);
    assert_ne!(one[5].0, one[39].0);
    for threads in [3, 16] {
        for (tick, (more, one)) in play(threads).iter().zip(&one).enumerate() {
            assert_eq!(more, one, "tick {} with {threads} threads", tick + 1);
        }
    }
}
