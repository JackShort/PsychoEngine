use super::*;
use crate::physics::ContactPhase;

fn start(script: &str) -> Run {
    let project: Project = serde_json::from_value(json!({
        "game":{"schema":1,"scene":"stage","id":"lab","name":"Freeze","seed":81,
            "tickLimit":600,"armies":[],"rules":"logic","environment":{},
            "play":{"physics":{"gravity":[0,0,0]},"sdk":{"version":1,"behaviors":{
                "listen":{"script":"listen"}
            }}}},
        "scripts":{"logic":script,"listen":r#"return {
            onTrigger(c,hit){c.event("noticed",{phase:hit.phase})}
        }"#},
        "scene":{"schema":1,"scene":"stage","entities":[
            {"id":"opening","name":"Opening","components":{
                "Transform":{"translation":[0,3,6]},"Camera":{"target":[0,0,0],"fov":52}}},
            {"id":"gate","name":"Gate","components":{
                "Transform":{"translation":[0,2,0]},"Body":{"kind":"static","sensor":true}}},
            {"id":"ball","name":"Ball","components":{
                "Transform":{"translation":[0.5,2,0]},"Body":{"terrain":false},
                "Driver":{"bindings":{"listen":{"module":"listen"}}}}}
        ]}
    }))
    .unwrap();
    let code = cook_rules(&sdk::link(&project, script).unwrap()).unwrap();
    Run::new(&project, &code, 81, 0).unwrap()
}

fn game(r: &Run) -> &Arcade {
    r.state.play.as_ref().unwrap()
}

const CONTACTS: &str = r#"return {step(f){
    const phases = f.state.phases || []
    for(const hit of f.contacts) phases.push(hit.phase)
    return {state:{phases}}
}}"#;

fn expect_phases(r: &Run, expected: &[&str]) {
    assert_eq!(game(r).state["phases"], json!(expected));
    let callbacks: Vec<_> = r
        .events
        .iter()
        .filter(|e| e.kind == "game.noticed")
        .map(|e| serde_json::from_str::<Value>(&e.detail).unwrap()["phase"].clone())
        .collect();
    assert_eq!(json!(callbacks), json!(expected));
}

#[test]
fn normal_contact_recording_replays_unchanged() {
    let mut r = start(CONTACTS);
    r.advance(4).unwrap();
    expect_phases(&r, &["begin", "stay", "stay"]);
    let saved = r.recording();
    assert!(json!(game(&r).physics).get("callbacksConsumed").is_none());
    r.restore(&saved).unwrap();
    assert_eq!(r.state.digest(), saved.digest);
}

#[test]
fn frozen_contacts_deliver_once_then_continue_the_pair_after_thaw() {
    let mut r = start(CONTACTS);
    r.step().unwrap();
    assert_eq!(game(&r).physics.events()[0].phase, ContactPhase::Begin);
    r.intervene(json!({"freeze":{"systems":["physics","scripts"]}}))
        .unwrap();
    r.advance(2).unwrap();
    expect_phases(&r, &[]);
    r.intervene(json!({"freeze":{"systems":["physics"]}}))
        .unwrap();
    r.advance(3).unwrap();
    expect_phases(&r, &["begin"]);
    // Inspection retains the last solved contacts, even after callback delivery.
    assert_eq!(game(&r).physics.events()[0].phase, ContactPhase::Begin);
    let save = serde_json::to_vec(&r.state).unwrap();
    r.state = serde_json::from_slice(&save).unwrap();
    r.intervene(json!({"freeze":{}})).unwrap();
    r.step().unwrap();
    expect_phases(&r, &["begin"]);
    assert_eq!(game(&r).physics.events()[0].phase, ContactPhase::Stay);
    assert!(json!(game(&r).physics).get("callbacksConsumed").is_none());
    r.intervene(json!({"actors":{"ball":{"translation":[5,2,0]}}}))
        .unwrap();
    r.step().unwrap();
    expect_phases(&r, &["begin", "stay"]);
    assert_eq!(game(&r).physics.events()[0].phase, ContactPhase::End);
    r.intervene(json!({"freeze":{"systems":["physics"]}}))
        .unwrap();
    r.advance(3).unwrap();
    expect_phases(&r, &["begin", "stay", "end"]);
    let digest = r.state.digest();
    let tick = r.state.tick;
    r.seek(0).unwrap();
    r.advance(tick).unwrap();
    assert_eq!(r.state.digest(), digest);
    expect_phases(&r, &["begin", "stay", "end"]);
}

#[test]
fn frozen_weather_holds_transitions_and_ignores_scripted_replacements() {
    let mut r = start(
        r#"return {step(f){
        if(f.tick===2) return {weather:{rain:0.9}}
        if(f.tick===3) return {weather:{rain:0.6,durationTicks:20}}
        if(f.tick===7) return {weather:{rain:0.25}}
        return {}
    }}"#,
    );
    r.step().unwrap();
    r.intervene(json!({"freeze":{"systems":["weather"]},"weather":{"rain":0.5}}))
        .unwrap();
    let held = r.state.digest();
    assert!(r.intervene(json!({"weather":{"rain":2}})).is_err());
    assert_eq!(r.state.digest(), held);
    r.step().unwrap();
    assert_eq!(game(&r).weather.as_ref().unwrap().rain, 0.5);
    r.intervene(json!({"weather":{"rain":1,"durationTicks":2,"linear":true}}))
        .unwrap();
    r.advance(2).unwrap();
    let blend = game(&r).weather_blend.as_ref().unwrap();
    assert_eq!((blend.elapsed, blend.duration_ticks), (0, 2));
    r.intervene(json!({"freeze":{}})).unwrap();
    for rain in [0.75, 1., 0.25] {
        r.step().unwrap();
        assert_eq!(game(&r).weather.as_ref().unwrap().rain, rain);
    }
    assert!(game(&r).weather_blend.is_none());
}
