use super::*;
use serde_json::Value;
fn projected(source: &str, view: Value, behavior: Option<&str>) -> Project {
    let mut p = build(source, behavior.unwrap_or("return {}"), false);
    let cfg = p.game.play.as_mut().unwrap().sdk.as_mut().unwrap();
    cfg.actor_view = serde_json::from_value(view).unwrap();
    if behavior.is_none() {
        cfg.behaviors.clear();
        for e in &mut p.scene.entities {
            if let Some(driver) = &mut e.components.driver {
                driver.bindings.clear();
            }
        }
    }
    p
}
#[test]
fn snapshot_does_not_restrict_other_modules() {
    let body = r#"return {step(f){
  if(Object.keys(f.actors).length||f.valid("a"))throw Error("unexpected actor")
  return {state:{tick:f.tick}}
 }}"#;
    let behavior = r#"return {onTick(c){
  if(!c.read(c.me,"Transform").translation)throw Error("missing transform")
  c.write(c.me,"counter",{n:c.tick})
 }}"#;
    let mut r = run(&projected(body, json!("none"), Some(behavior)));
    r.advance(4).unwrap();
    let game = r.state.play.as_ref().unwrap();
    assert_eq!(
        game.sdk.as_ref().unwrap().members["a"].components["counter"]["n"],
        4
    );
    assert_eq!(game.state["tick"], 4);
}
#[test]
fn short_pose_and_handle_paths() {
    let mut r = run(&projected(
        r#"return {step(f){
   const v=f.actors.a
   if(!f.valid(v.handle)||v.tags[0]!=="blue"||v.rotation||v.data||v.seconds!==0&&f.tick===1)throw Error("fields")
   if(f.read("a","Transform")!==null||!f.valid(f.ref("a")))throw Error("omitted components")
   return {actors:{a:{translation:[v.translation[0]+1,0,0]}}}
 }}"#,
        json!({"fields":["translation","seconds"]}),
        None,
    ));
    r.advance(3).unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().poses["a"].translation[0], 3.);
    let mut r = run(&projected(
        r#"return {step(f){
   if(!f.valid(f.ref("a"))||f.actors.a.translation||f.actors.a.seconds)throw Error("wrong projection")
   return {state:{alive:f.query({tag:"blue"}).rows.length}}
 }}"#,
        json!("handles"),
        None,
    ));
    r.advance(2).unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().state["alive"], 2);
}

#[test]
fn typed_read_sets_and_validation() {
    let p = projected(
        r#"return {step(f){
   if(f.actors.a.visible||!f.actors.a.translation||f.read("a","Visual")!==null)throw Error("extra fields")
   const q=f.query({near:[0,0,0],columns:["Transform","counter"]})
   return {state:{n:q.rows.length}}
 }}"#,
        json!({"components":["Transform","counter"]}),
        None,
    );
    let mut r = run(&p);
    r.advance(2).unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().state["n"], 2);
    for view in [
        json!({"fields":["unknown"]}),
        json!({"components":["bogus"]}),
    ] {
        let p = projected("return {step(f){}}", view, None);
        let error = p.game.play.unwrap().sdk.unwrap().validate().unwrap_err();
        assert!(error.contains("actorView"));
    }
    for view in [json!("partial"), json!({"translation":true}), json!([])] {
        assert!(serde_json::from_value::<sdk::ActorView>(view).is_err());
    }
}
#[test]
fn vm_costs_are_measurements_only() {
    use std::sync::atomic::{AtomicU32, Ordering};
    fn clock() -> f64 {
        static CLOCK: AtomicU32 = AtomicU32::new(0);
        CLOCK.fetch_add(1, Ordering::Relaxed) as f64
    }
    let p = projected(
        "return {step(f){return {state:{tick:f.tick}}}}",
        json!("none"),
        None,
    );
    let mut r = run(&p);
    let mut plain = run(&p);
    r.capture_profiles(clock);
    r.advance(3).unwrap();
    plain.advance(3).unwrap();
    assert_eq!(plain.recording(), r.recording());
    let stats = r.profiles().snapshot();
    let timings = &stats["rows"][0]["vmTotals"];
    for key in ["enterMs", "marshalMs", "invokeMs", "detachMs", "leaveMs"] {
        assert!(timings[key].as_f64().unwrap() >= 3.);
    }
    let mut live = run(&p);
    live.observe(Some(clock));
    live.instrument(true);
    live.advance(3).unwrap();
    let sample = live.profiles().markers().next().unwrap();
    assert!(sample["costs"]["vm"]["invokeMs"].is_number());
    assert!(sample["costs"]["heapBeforeBytes"].is_null());
    assert_eq!(r.recording(), live.recording());
}
