//! A tick shares with the state before it what it does not write to. Nobody may see that in an
//! earlier state, so these tests compare what was written down, not the states themselves.
use super::*;
use crate::physics::Physics;

pub(super) const FAILS: u32 = 151;
/// Boxes that come to rest, a paddle that always moves, and a ball thrown at the boxes at times.
pub(super) fn game(fails: bool) -> (Project, Vec<u8>) {
    let body = |id: &str, at: [f32; 3], body: Value| {
        let mut c = json!({"Transform":{"translation":at},"Body":body});
        if body["kind"] != "static" {
            c["Driver"] = json!({});
        }
        json!({"id":id,"name":id,"components":c})
    };
    let cube = |half: f32| json!({"type":"box","halfExtents":[half,half,half]});
    let mut entities = vec![
        json!({"id":"camera","name":"Camera","components":{"Transform":{"translation":[0,4,12]},"Camera":{"target":[0,0,0],"fov":45}}}),
        body("floor", [0., -1., 0.], json!({"kind":"static","shape":{"type":"box","halfExtents":[30,1,30]}})),
        body("paddle", [8., 1., 0.], json!({"kind":"kinematic","shape":cube(0.5)})),
        body("ball", [0., 0.4, 6.], json!({"kind":"dynamic","mass":3,"shape":{"type":"sphere","radius":0.4}})),
    ];
    for i in 0..12 {
        let at = [(i % 4) as f32 * 1.2, 0.5 + (i / 4) as f32, 0.];
        entities.push(body(&format!("box{i:02}"), at, json!({"kind":"dynamic","mass":1,"shape":cube(0.5)})));
    }
    let mut p: Project = serde_json::from_value(json!({
        "game":{"schema":1,"id":"sharing","name":"sharing","scene":"main","seed":1,"tickLimit":1000,"rules":"game","terrain":{},
            "environment":{"vegetation":0.0},"play":{"controls":{}}},
        "scene":{"schema":1,"scene":"main","entities":entities}}))
    .unwrap();
    // A blank reason is found only after the bodies have moved.
    let script = "return {step(f){const actors={}
        if(f.tick<120||f.tick>200)actors.paddle={translation:[8,1,Math.sin(f.tick/20)]}
        if(f.tick%150===0)actors.ball={translation:[1,1.5,5],velocity:[0,1,-14]}
        return f.tick===FAILS?{actors:{...actors,ball:{velocity:[9,9,9]}},finish:{win:true,reason:' '}}:{actors,state:{tick:f.tick}}}}"
        .replace("FAILS", &(if fails { FAILS } else { 0 }).to_string());
    p.scripts.insert("game".into(), script);
    let code = cook_rules(&p.scripts["game"]).unwrap();
    (p, code)
}
fn written(state: &State) -> String {
    serde_json::to_string(state).unwrap()
}
fn physics(state: &State) -> &Physics {
    &state.play.as_ref().unwrap().physics
}

#[test]
fn a_failed_tick_leaves_the_state_as_it_was() {
    let (p, code) = game(true);
    let mut run = Run::new(&p, &code, 9, 0).unwrap();
    run.advance(FAILS - 1).unwrap();
    let before = written(&run.state);
    assert!(run.step().unwrap_err().contains("finish needs a reason"));
    assert_eq!(written(&run.state), before);
}

#[test]
fn later_ticks_never_show_in_an_earlier_state() {
    let (p, code) = game(false);
    let mut run = Run::new(&p, &code, 9, 0).unwrap();
    let mut seen = vec![];
    for tick in 0..=400 {
        if tick > 0 {
            run.step().unwrap();
        }
        seen.push((run.state.clone(), written(&run.state)));
    }
    for (state, text) in &seen {
        assert_eq!(written(state), *text, "tick {}", state.tick);
    }
    for tick in [130, 7, 249, 400, 119, 240] {
        run.seek(tick).unwrap();
        assert_eq!(written(&run.state), seen[tick as usize].1, "seek to {tick}");
    }
    // A branch and a run that was opened from a kept state go their own ways.
    run.seek(140).unwrap();
    let kept = run.saved().unwrap();
    let mut branch = run.branch(140).unwrap();
    let mut opened = Run::new(&p, &code, 9, 0).unwrap();
    opened.resume(&kept).unwrap();
    for other in [&mut branch, &mut opened] {
        other.state.play.as_mut().unwrap().physics.apply("box03", BodyAction::Impulse([0., 4., 1.])).unwrap();
        other.advance(20).unwrap();
        assert_ne!(written(&other.state), seen[160].1);
    }
    assert_eq!(written(&run.state), seen[140].1);
    assert_eq!(run.saved().unwrap(), kept);
    run.advance(60).unwrap();
    assert_eq!(written(&run.state), seen[200].1);
}

#[test]
fn a_world_at_rest_shares_its_bodies_and_contacts() {
    let (p, code) = game(false);
    let mut run = Run::new(&p, &code, 9, 0).unwrap();
    run.advance(145).unwrap();
    let before = run.state.clone();
    run.advance(1).unwrap();
    assert!(physics(&run.state).shares(physics(&before)));
    // The ball flies.
    run.advance(5).unwrap();
    assert!(!physics(&run.state).shares(physics(&before)));
}
