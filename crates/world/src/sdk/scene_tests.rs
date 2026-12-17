use super::*;

const RAY: &str =
    r#"{type:"ray",origin:[0,.9,.25],direction:[1,0,0],distance:5,filter:{ignore:"a"}}"#;
fn world(script: &str, behavior: &str, batch: bool) -> Project {
    let mut p = build(
        &script.replace("RAY", RAY),
        &behavior.replace("RAY", RAY),
        batch,
    );
    let play = p.game.play.as_mut().unwrap();
    let motion = play
        .sdk
        .as_mut()
        .unwrap()
        .behaviors
        .get_mut("motion")
        .unwrap();
    motion.read.insert("Body".into());
    motion.write.insert("Body".into());
    play.navigation =
        Some(serde_json::from_value(json!({"bounds":[-3,-1,6,1],"cell":0.5})).unwrap());
    for (id, x, shape) in [
        (
            "a",
            0.,
            json!({"type":"capsule","radius":0.3,"halfHeight":0.6}),
        ),
        ("b", 2., json!({"type":"box","halfExtents":[0.2,0.9,1]})),
    ] {
        let actor = p.scene.entities.iter_mut().find(|e| e.id == id).unwrap();
        actor.components.transform.translation = [x, 0.9, 0.25];
        actor.components.body =
            Some(serde_json::from_value(json!({"kind":"kinematic","shape":shape})).unwrap());
    }
    for i in 0..40 {
        p.scene.entities.push(serde_json::from_value(json!({
            "id":format!("pad{i}"),"name":"sensor",
            "components":{"Driver":{"receive":false},"Transform":{"translation":[1.,0.9,0.25+i as f32*4.]},
                "Body":{"kind":"static","sensor":true,"layer":4,"shape":{"type":"box","halfExtents":[0.1,0.35,0.1]}}}
        })).unwrap());
    }
    p
}

#[test]
fn immediate_queries_use_one_committed_image_for_world_hooks_and_batches() {
    let source = r#"return {step(f){
       const q=RAY
       if(f.tick===1)f.change("b",{enabled:false})
       const [ray,overlap,sweep,floor,move,route,water]=f.scene([
         q,
         {type:"overlap",translation:[1,.9,.25],shape:{type:"sphere",radius:.05},filter:{sensors:true,mask:4}},
         {type:"sweep",translation:[0,.9,.25],shape:{type:"sphere",radius:.15},displacement:[4,0,0],filter:{ignore:"a"}},
         {type:"terrain",point:[1.25,.3]},
         {type:"previewMove",actor:f.ref("a"),value:{displacement:[3,0,0]}},
         {type:"route",actor:f.ref("a"),to:[4.25,0,.25]},
         {type:"water",point:[0,0,0]}
       ])
       const shut=f.tick===1
       if(move.blocked!==shut||route.reachable===shut||ray.length!==(shut?1:0)||sweep.length!==ray.length)throw new Error("bad barrier")
       if(overlap.length!==1||overlap[0].id!=="pad0"||!overlap[0].sensor)throw new Error("missing sensor")
       if(floor.height!==0||!floor.ground||floor.normal[1]!==1||water!==null)throw new Error("bad terrain")
       if(shut){
         if(ray[0].id!=="b"||sweep[0].id!=="b"||!move.hits.some(h=>h.id==="b"))throw new Error("missing blocker")
         ray[0].id="wrong"
         f.request("delayed",q)
       }
       if(f.tick===2&&f.results.delayed[0].id!=="b")throw new Error("deferred request drift")
       f.state={block:move.blocked,route:route.reachable}
       return {}
    }}"#;
    let behavior = r#"function act(c){
       const hits=c.scene(RAY)
       if(c.tick===1&&hits[0].id!=="b")throw new Error("detached hits required")
       c.state.n=hits.length
    }
    return {onTick:act,onBatch(frame,rows){
       if(frame.scene(RAY).length!==(frame.tick===1?1:0))throw new Error("batch access")
       for(const row of rows)act(row)
    }}"#;
    for batch in [false, true] {
        let p = world(source, behavior, batch);
        p.validate().unwrap();
        let mut r = run(&p);
        r.capture_profiles(|| 12.5);
        r.step().unwrap();
        let game = r.state.play.as_ref().unwrap();
        assert_eq!(game.state, json!({"block":true,"route":false}));
        assert!(!game.physics.pose("b").unwrap().enabled);
        assert_eq!(game.physics.pose("a").unwrap().translation[0], 0.);
        assert_eq!(
            game.sdk.as_ref().unwrap().members["a"].bindings["move"].state["n"],
            1
        );
        let stats = r.profiles().snapshot();
        let rows = stats["rows"].as_array().unwrap();
        let w = &rows.iter().find(|v| v["module"] == "world").unwrap()["scene"];
        assert_eq!(w["calls"], 1);
        assert_eq!(w["items"], 7);
        assert_eq!(w["previews"], 1);
        assert_eq!(w["builds"], 1);
        assert!(w["candidates"].as_u64().unwrap() * 4 < w["fullScan"].as_u64().unwrap());
        assert_eq!(
            rows.iter().find(|v| v["module"] == "motion").unwrap()["scene"]["builds"],
            0
        );
        r.step().unwrap();
        let game = r.state.play.as_ref().unwrap();
        assert_eq!(game.state, json!({"block":false,"route":true}));
        assert_eq!(
            game.sdk.as_ref().unwrap().members["a"].bindings["move"].state["n"],
            0
        );
        let digest = r.state.digest();
        let mut other = run(&p);
        other.advance(2).unwrap();
        assert_eq!(digest, other.state.digest());
        r.seek(0).unwrap();
        r.advance(2).unwrap();
        assert_eq!(digest, r.state.digest());
    }
}
#[test]
fn denied_and_over_budget_scene_reads_never_partially_commit() {
    for (expr, permission, reason) in [
        ("c.scene(RAY)", "Body", "Body read"),
        ("__engineScene(RAY)", "Transform", "Transform read"),
        ("c.scene([])", "", "nonempty"),
        (
            "c.scene({type:'previewMove',actor:'missing',value:{}})",
            "",
            "Unknown body",
        ),
        ("c.scene({type:'ray',origin:[1,2,3]})", "", "missing field"),
        (
            "for(let i=0;i<9;i++)c.scene({type:'previewMove',actor:'a',value:{}})",
            "",
            "8 controller",
        ),
        ("for(let i=0;i<65;i++)c.scene(RAY)", "", "64 SDK"),
        (
            "c.scene({type:'terrain',point:[0,0],waste:'x'.repeat(65536)})",
            "",
            "64 KiB",
        ),
        (
            "for(let i=0;i<13;i++)c.scene({type:'overlap',shape:{type:'sphere',radius:90},translation:[1,.9,78],filter:{mask:4,sensors:true}})",
            "",
            "512 hits",
        ),
        (
            "const q={type:'route',actor:'a',to:[.25,0,.25],budget:1};for(let i=0;i<16;i++)c.scene(q);c.request('next',q)",
            "",
            "16 navigation",
        ),
        (
            "for(let i=0;i<64;i++)c.scene(RAY);c.request('also',RAY)",
            "",
            "64 SDK",
        ),
    ] {
        let b = format!(
            "return {{onTick(c){{if(c.id==='a'){{c.change(c.me,{{enabled:false}});try{{{expr}}}catch(e){{}}}}}}}}"
        );
        let mut p = world(
            "return {step(f){f.state.changed=true;return {}}}",
            &b,
            false,
        );
        p.game
            .play
            .as_mut()
            .unwrap()
            .sdk
            .as_mut()
            .unwrap()
            .behaviors
            .get_mut("motion")
            .unwrap()
            .read
            .remove(permission);
        let mut r = run(&p);
        let old = r.state.digest();
        let failure = r.step().unwrap_err();
        assert!(failure.contains(reason), "{reason} expected in {failure}");
        assert_eq!(old, r.state.digest());
        assert_eq!(r.state.tick, 0);
    }
    let mut clean = run(&world(
        "return {step(f){return {state:{gate:f.scene(RAY)[0].id}}}}",
        "return {}",
        false,
    ));
    clean.step().unwrap();
    assert_eq!(clean.state.play.unwrap().state["gate"], "b");
}
#[test]
fn speculative_controller_does_not_commit_and_handles_check_generation() {
    let script = r#"return {step(f){
        const stale={...f.ref("a"),generation:9}
        try{f.scene({type:"previewMove",actor:stale,value:{}})}
        catch(e){f.state.bad=true}
        const q=RAY
        q.filter.ignore=stale
        try{f.scene(q)}catch(e){f.state.staleIgnore=true}
        q.filter.ignore=f.ref("a")
        if(f.scene(q)[0].id!=="b"||q.filter.ignore.id!=="a")throw new Error("handle filter")
        const m=f.scene({type:"previewMove",actor:f.ref("a"),value:{displacement:[1,0,0]}})
        f.state.predicted=m.translation[0]
        return {}
    }}"#;
    let mut r = run(&world(script, "return {}", true));
    r.step().unwrap();
    let g = r.state.play.unwrap();
    assert_eq!(
        g.state,
        json!({"bad":true,"staleIgnore":true,"predicted":1})
    );
    assert_eq!(g.physics.pose("a").unwrap().translation[0], 0.);
}

#[test]
fn scene_permissions_do_not_widen_body_reads_or_actor_aggregates() {
    let root = "return {step(f){return {actors:{a:{navigate:{to:[1,0,.25]}}}}}}";
    let behavior = r#"return {onTick(c){
      const q=c.query({has:["Body"],columns:["Body"],aggregate:{speed:["Body","velocity",0]}})
      if(q.aggregate.speed.samples!==2||q.rows.some(x=>x.Body.navigation))throw new Error("aggregate changed")
      if(c.read("a","Body").navigation)throw new Error("hidden route")
    }}"#;
    let mut p = world(root, behavior, false);
    p.game
        .play
        .as_mut()
        .unwrap()
        .sdk
        .as_mut()
        .unwrap()
        .behaviors
        .get_mut("motion")
        .unwrap()
        .read
        .remove("Transform");
    let mut live = run(&p);
    live.advance(3).unwrap();
    assert_eq!(
        live.state.play.unwrap().actor("a").unwrap()["navigation"]["status"],
        "moving"
    );

    let mut p = world(
        "return {step(f){return {}}}",
        r#"return {onTick(c){
      if(!c.scene({type:"terrain",point:[0,0]}).ground)throw new Error("terrain read")
    }}"#,
        false,
    );
    p.game
        .play
        .as_mut()
        .unwrap()
        .sdk
        .as_mut()
        .unwrap()
        .behaviors
        .get_mut("motion")
        .unwrap()
        .read
        .remove("Body");
    run(&p).advance(2).unwrap();
}
