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
    let steps = stats["rows"][0]["instructions"].as_u64().unwrap();
    assert!(steps > 0 && steps <= stats["rows"][0]["instructionBudget"].as_u64().unwrap());
    let mut live = run(&p);
    live.observe(Some(clock));
    live.instrument(true);
    live.advance(3).unwrap();
    let sample = live.profiles().markers().next().unwrap();
    assert!(sample["costs"]["vm"]["invokeMs"].is_number());
    assert!(sample["costs"]["heapBeforeBytes"].is_null());
    let counted = live.profiles().markers().filter_map(|m| m["costs"]["instructions"].as_u64());
    assert_eq!(counted.sum::<u64>(), steps, "the count must not depend on what else is measured");
    assert_eq!(r.recording(), live.recording());
}
#[test]
fn root_can_read_one_pose_and_still_return_outputs_for_all() {
    for view in [
        json!({"ids":["a","future"],"fields":["translation"]}),
        json!({"ids":["future","a"],"fields":["translation","mass"],"components":["counter"]}),
    ] {
        let mut r = run(&projected(
            r#"return {step(f){
         if(Object.keys(f.actors).join()!=="a"||!f.valid("a")||f.valid("b")||f.valid("future"))throw Error("ids")
         if(f.query({tag:"blue"}).rows.length!==1||f.ref("a").id!=="a")throw Error("query")
         const x=f.actors.a.translation[0]+1
         return {actors:{a:{translation:[x,0,0]},b:{translation:[-x,0,0]}}}
        }}"#,
            view,
            None,
        ));
        r.advance(4).unwrap();
        let game = r.state.play.as_ref().unwrap();
        assert_eq!(game.poses["a"].translation[0], 4.);
        assert_eq!(game.poses["b"].translation[0], -4.);
    }
}

#[test]
fn filtered_root_respects_behaviors_and_inactive_slots() {
    let mut r = run(&projected(
        r#"return {step(f){
            if(f.valid("a")||!f.valid("b")||f.valid("c")!==(f.tick>1))throw Error("pool")
            if(f.read("b","counter").n!==f.tick-1)throw Error("component")
            if(f.query({tag:"blue",columns:["Transform"]}).rows.length!==1)throw Error("scope")
            if(f.tick===1)f.spawn("copy")
            return {}
        }}"#,
        json!({"ids":["c","b"],"components":["counter","Transform"]}),
        Some(
            r#"return {onTick(c){
            if(!c.valid("a")||!c.valid("b"))throw Error("behavior")
            c.write(c.me,"counter",{n:c.tick})
        }}"#,
        ),
    ));
    r.advance(4).unwrap();
    let sdk = r.state.play.as_ref().unwrap().sdk.as_ref().unwrap();
    for key in ["a", "b", "c"] {
        assert_eq!(sdk.members[key].components["counter"]["n"], 4);
    }
}

#[test]
fn actor_ids_validate_and_omission_preserves_old_project_shape() {
    let old = json!({"fields":["translation"],"components":[]});
    let view = serde_json::from_value::<sdk::ActorView>(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(view).unwrap(), old);
    for ids in [
        json!(null),
        json!("a"),
        json!(["bad id"]),
        json!(["a", "a"]),
        json!([1]),
        json!((0..513).map(|i| format!("e{i}")).collect::<Vec<_>>()),
    ] {
        assert!(serde_json::from_value::<sdk::ActorView>(json!({"ids":ids})).is_err());
    }
    let sorted = serde_json::from_value::<sdk::ActorView>(json!({"ids":["c","a"]})).unwrap();
    assert_eq!(
        serde_json::to_value(sorted).unwrap()["ids"],
        json!(["a", "c"])
    );
    let mut r = run(&projected(
        r#"return {step(f){
        if(Object.keys(f.actors).length!==0)throw Error("nonempty")
        return {actors:{b:{translation:[9,0,0]}}}
    }}"#,
        json!({"ids":[]}),
        None,
    ));
    r.advance(2).unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().poses["b"].translation[0], 9.);
}

/// The engine answers for the list of actors one by one, and a script must not be able to tell.
#[test]
fn the_list_of_actors_passes_for_a_plain_object() {
    let script = r#"return {step(f){
        const list=f.actors,ids=Object.keys(list),plain={}
        if(ids.join()!=="a,b,future"&&ids.join()!=="a,b")throw Error("names "+ids)
        const b=list.b
        if(Object.keys(list).join()!==ids.join()||list.b!==b)throw Error("a read changed the list")
        for(const id of ids)plain[id]=list[id]
        const told=o=>{
            const each=[]
            for(const id in o)each.push(id)
            return JSON.stringify([Object.keys(o),each,Object.entries(o),{...o},o.toString(),`${o}`,
                ["a","b","new","7","none","toString"].map(k=>[k in o,Object.hasOwn(o,k),o.hasOwnProperty(k),o.propertyIsEnumerable(k),typeof o[k]])])
        }
        const both=(what,change)=>{
            change(list)
            change(plain)
            if(told(list)!==told(plain))throw Error(what+": "+told(list)+" is not "+told(plain))
        }
        both("read",o=>o.a)
        both("add",o=>{o.new=1})
        both("write",o=>{o.b=2;o.new=[3]})
        both("remove",o=>{delete o.a;delete o.none})
        both("put back",o=>{o.a=4})
        both("number",o=>{o[7]=5})
        both("remove what came",o=>{delete o.new;delete o[7]})
        both("assign",o=>Object.assign(o,{none:6,b:undefined}))
        if(f.actors!==list)throw Error("another list")
        return {state:{tick:f.tick}}
    }}"#;
    let mut r = run(&projected(script, Value::Null, None));
    r.advance(2).unwrap();
    let mut p = projected(
        r#"return {step(f){
            const a=f.actors
            if(a.toString.handle.id!=="toString"||!("toString" in a)||!Object.keys(a).includes("toString"))throw Error("hidden by Object")
            return {state:{y:a.toString.translation[1]}}
        }}"#,
        Value::Null,
        None,
    );
    p.scene.entities.iter_mut().find(|e| e.id == "b").unwrap().id = "toString".into();
    run(&p).advance(2).unwrap();
}

#[test]
fn lazy_world_view_caches_per_tick_and_enforces_scope_in_rust() {
    let p = projected(
        r#"return {step(f){
            if(Object.keys(f.actors).join()!=="a")throw Error("keys")
            const first=f.actors.a, second=f.actors.a
            if(first!==second)throw Error("actor getter did not cache")
            if(f.actors.b!==undefined)throw Error("hidden actor visible")
            if(__engineWorld("actor","b")!==undefined)throw Error("bypassed hidden actor")
            if(__engineWorld("handle","b")!==null)throw Error("bypassed hidden handle")
            if(__engineWorld("read","a","Visual")!==null)throw Error("bypassed component scope")
            first.translation[0]=999
            return {state:{x:f.read("a","Transform").translation[0]}}
        }}"#,
        json!({"ids":["a"],"components":["Transform"]}),
        Some(
            r#"return {onTick(c){
                if(__engineWorld("actor","a")!==undefined)throw Error("behavior read root actor")
                if(__engineWorld("read","a","Visual")!==null)throw Error("behavior bypassed read set")
                c.write(c.me,"counter",{n:c.tick})
            }}"#,
        ),
    );
    let mut r = run(&p);
    r.advance(2).unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().state["x"], 0);
    assert_eq!(
        r.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members["a"].components["counter"]["n"],
        2
    );
}
