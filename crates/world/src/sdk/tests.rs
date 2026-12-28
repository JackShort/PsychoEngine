use crate::*;
#[path="thread_tests.rs"]
mod thread_tests;
#[path="lifecycle_tests.rs"]
mod lifecycle_tests;
#[path="projection_tests.rs"]
mod projection_tests;
#[path="actor_tests.rs"]
mod actor_tests;
#[path="scene_tests.rs"]
mod scene_tests;
#[path="qualification.rs"]
mod qualification;
#[path="instrumentation_tests.rs"]
mod instrumentation_tests;
#[path="measure_tests.rs"]
pub(super) mod measure_tests;
use serde_json::json;

fn build(root:&str,behavior:&str,batch:bool)->Project{
    let mut p=fixtures::example();
    p.game.terrain=Some(Terrain::default());
    p.kits.clear();p.game.requirements.clear();
    let config=json!({"version":1,"components":{"counter":{"type":"object","properties":{"n":{"type":"integer","default":0,"maximum":100}}}},
        "events":{"ping":{"type":"number"}},
        "behaviors":{"motion":{"script":"motion","batch":batch,"read":["Transform","counter"],"write":["counter","Transform"],"subscribe":["ping"],
            "state":{"type":"object","properties":{"starts":{"type":"integer","default":0},"n":{"type":"integer","default":0}}}}}});
    p.game.play=Some(serde_json::from_value(json!({"sdk":config})).unwrap());
    let driver=json!({"components":{"counter":{}},"bindings":{"move":{"module":"motion"}}});
    let mut pooled=driver.clone();pooled["pool"]=json!("copy");
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
        {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"a","name":"A","tags":["blue"],"components":{"Driver":driver}},
        {"id":"b","name":"B","tags":["blue"],"components":{"Driver":driver}},
        {"id":"c","name":"C","components":{"Driver":pooled}}
    ]})).unwrap();
    p.scripts.insert(p.game.rules.clone(),root.into());
    p.scripts.insert("motion".into(),behavior.into());
    p
}
fn run(p:&Project)->Run{
    let code=cook_rules(&sdk::link(p,&p.scripts[&p.game.rules]).unwrap()).unwrap();
    Run::new(p,&code,21,0).unwrap()
}
/// The handoff of a large collapsing building takes more than the 250,000 steps that suit the web.
#[test]fn world_step_grows_with_the_budgets(){
    let count="return {step(f){let n=0;for(let i=0;i<400000;i++)n+=i&1;return {state:{n}}}}";
    let mut p=build(count,"return {onTick(c){}}",false);
    let mut r=run(&p);
    r.advance(2).unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().state["n"],200_000);
    p.game.budgets=Some(serde_json::from_value(json!({"target":"web"})).unwrap());
    assert!(run(&p).step().unwrap_err().contains("StepExceeded"));
}
#[test]
fn world_state_accepts_replacements_and_keeps_timer_setters() {
    let p = build(
        r#"return {
            onTimer(ctx) {
                let state=ctx.state
                Object.defineProperty(ctx, "state", {
                    enumerable:true,
                    get(){return state},
                    set(value){state=value;state.writes++}
                })
            },
            step(f) {
                if(f.tick===1){f.schedule("remember",1);return {state:{writes:0,n:1}}}
                if(f.tick===3){f.state={...f.state,n:103};return {}}
                f.state.n++
                return {state:f.state}
            }
        }"#,
        "return {onTick(c){}}",
        false,
    );
    let mut r = run(&p);
    r.advance(2).unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().state, json!({"writes":1,"n":2}));
    let saved = r.recording();
    r.advance(2).unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().state, json!({"writes":1,"n":104}));
    let end = r.state.digest();
    r.restore(&saved).unwrap();
    r.advance(2).unwrap();
    assert_eq!(r.state.digest(), end);
}

#[test]fn lifecycle_and_runtime_birth(){
    let p=build(r#"
    return {step(f){
        const s=f.state
        if(f.tick===1){
            s.probe=f.query({tag:"blue",near:[0,0,0],limit:1}).rows[0].id
            s.h=f.spawn("copy",{translation:[2,0,0]},{counter:{n:3}})
            f.send(s.h,"ping",8,"move")
            f.schedule("discard",2)
            f.cancel("discard")
            f.request("ground",{type:"terrain",point:[0,0]})
        }
        if(f.tick===2)s.height=f.results.ground.height
        if(f.tick===4)f.destroy(s.h)
        if(f.tick===5){
            s.stale=!f.valid(s.h)
            s.fresh=f.spawn("copy")
        }
        return {}
    }}"#,r#"
    return {
      onStart(c){c.state.starts++;c.schedule("remind",1,null,2)},
      onMessage(c,e){c.state.n+=e.data},
      onTimer(c,t){c.state.n++},
      onTick(c){c.write(c.me,"counter",{n:c.state.n})},
      onDestroy(c){c.event("retired",{id:c.id})}
    }"#,false);
    let mut r=run(&p);
    r.advance(3).unwrap();
    let state=r.state.play.as_ref().unwrap();
    assert_eq!(state.state["probe"],"a");
    assert_eq!(state.state["height"],0);
    let before=state.sdk.as_ref().unwrap();
    assert_eq!(before.members["c"].components["counter"]["n"],9);
    assert_eq!(before.members["a"].components["counter"]["n"],1);
    let saved=r.recording();
    r.advance(5).unwrap();let end=r.state.digest();
    assert_eq!(r.events.iter().filter(|e|e.kind=="game.retired").count(),1);
    let after=r.state.play.as_ref().unwrap();
    assert_eq!(after.state["stale"],true);
    assert_eq!(after.state["fresh"]["generation"],2);
    assert_eq!(after.sdk.as_ref().unwrap().members["c"].bindings["move"].state,json!({"starts":1,"n":1}));
    r.seek(2).unwrap();r.advance(6).unwrap();assert_eq!(end,r.state.digest());
    r.restore(&saved).unwrap();r.advance(5).unwrap();assert_eq!(end,r.state.digest());
}
#[test]fn a_save_of_another_version_opens_if_the_same_inputs_lead_to_the_same_state(){
    let game=|step:&str|run(&build("return {step(f){STEP return {}}}".replace("STEP",step).as_str(),"return {onStart(c){c.state.starts++},onTick(c){c.state.n++}}",false));
    let late="const s=f.state;s.coins=(s.coins||0)+1;if(f.tick>40)s.coins+=9;";
    let mut old=game("f.state.coins=(f.state.coins||0)+1;");
    old.advance(30).unwrap();
    let save=old.recording();
    // Another script and another identity, but nothing that this run met.
    let mut new=game(late);
    assert_ne!(new.simulation,save.simulation);
    assert_eq!(new.restore(&save),Err("incompatible_recording".into()));
    new.restore_across(&save).unwrap();
    assert_eq!(new.state.digest(),old.state.digest());
    // It is a run of this version from here on.
    new.advance(20).unwrap();
    let mut whole=game(late);whole.advance(50).unwrap();
    assert_eq!(new.recording(),whole.recording());
    new.restore(&whole.recording()).unwrap();
    // One that this version would have played in another way is left alone, and so is the run.
    old.advance(20).unwrap();
    let error=new.restore_across(&old.recording()).unwrap_err();
    assert!(error.starts_with(crate::OTHER_VERSION),"{error}");
    assert_eq!(new.recording(),whole.recording());
    // The same reason if only the engine changed and the identity did not.
    let seal=|r:&mut crate::Recording|{r.integrity.clear();r.integrity=crate::fingerprint(r)};
    let mut moved=whole.recording();
    moved.digest=save.digest.clone();moved.seen=save.seen.clone();seal(&mut moved);
    assert!(new.restore_across(&moved).unwrap_err().starts_with(crate::OTHER_VERSION));
    // An engine that only keeps something else in its state leaves the player where they were.
    moved.seen=whole.recording().seen;seal(&mut moved);
    new.reset(1,0).unwrap();
    new.restore_across(&moved).unwrap();
    assert_eq!(new.recording(),whole.recording());
    // Within one version the whole state must be the same.
    assert_eq!(new.restore(&moved),Err("recording_mismatch".into()));
    // A recording from before the second digest.
    let mut old=whole.recording();
    old.seen.clear();seal(&mut old);
    assert!(!serde_json::to_string(&old).unwrap().contains("seen"));
    for open in [crate::Run::restore,crate::Run::restore_across]{open(&mut new,&old).unwrap();}
    moved.seed+=1;
    assert_eq!(new.restore_across(&moved),Err("damaged_recording".into()));
}
#[test]fn transactional_errors_are_located(){
    for (s,why) in [
       ("c.write(c.me,'counter',{n:200})","counter.n"),
       ("c.write(c.me,'Driver',{})","write capability"),
       ("c.write(c.ref('b'),'counter',{n:3})","no control"),
       ("c.write(c.me,'counter',{n:2});c.write(c.me,'counter',{n:3})","conflicting_write"),
       ("while(true){}","budget")
    ]{
        let p=build("return {step(f){f.state.value=f.draw('choice');f.schedule('reset',2);return {}}}",
            &format!("return {{onTick(c){{if(c.tick===2){{ {s} }}}}}}"),false);
        let mut r=run(&p);r.step().unwrap();
        let prior=r.state.digest();let count=r.events.len();
        let failure=r.step().unwrap_err();
        assert!(failure.contains("tick 2")&&failure.contains(why),"{failure}");
        assert_eq!(prior,r.state.digest());assert_eq!(r.events.len(),count);
        r.seek(1).unwrap();assert_eq!(r.step().unwrap_err(),failure)
    }
}
#[test]fn batch_and_serial_updates_agree(){
    let src=r#"
    function update(c){
      c.state.n=Math.floor(c.draw("turn")*80)
      c.write(c.me,"counter",{n:c.state.n})
    }
    return {onTick:update,onBatch(ctx,rows){for(const row of rows)update(row)}}"#;
    let root="return {step(f){return {}}}";
    let mut serial=run(&build(root,src,false));let mut batch=run(&build(root,src,true));
    batch.capture_profiles(||1.);
    serial.advance(20).unwrap();batch.advance(20).unwrap();
    assert_eq!(serial.state.digest(),batch.state.digest());
    let profile=batch.profiles().snapshot();
    let m=profile["rows"].as_array().unwrap().iter().find(|r|r["module"]=="motion").unwrap();
    assert_eq!(m["invocations"],20);assert_eq!(m["rows"],40);
}
#[test]fn every_call_reads_the_actors_from_before_the_tick(){
    // "probe" sees what each call gets. A call that changes its answers must not change the next one's.
    let root=r#"return {step(f){
        const ids=Object.keys(f.actors),rows=f.query().rows
        f.state.log=[...(f.state.log||[]),ids.join()+"|"+rows.map(r=>r.id).join()]
        delete f.actors.a; f.actors.zz={}; ids.length=0
        rows.reverse(); rows[0].id="changed"; rows[0].ref.id="changed"; rows.length=1
        if(f.tick===2)f.state.h=f.spawn("copy")
        if(f.tick===4)f.destroy(f.state.h)
        return {}
    }}"#;
    let probe=r#"
    function look(c){
        const rows=c.query().rows
        c.state.seen=rows.map(r=>r.id).join()+(c.valid("c")?"+":"-")
        rows.reverse(); rows[0].id="changed"; rows[0].ref.id="changed"; rows.length=0
    }
    return {onTick:look,onBatch(x,rows){rows.forEach(look)}}"#;
    for batch in [false,true]{
        let mut p=build(root,probe,batch);
        let spec=p.game.play.as_mut().unwrap().sdk.as_mut().unwrap().behaviors.get_mut("motion").unwrap();
        spec.state=serde_json::from_value(json!({"type":"object","properties":{"seen":{"type":"string","default":""}}})).unwrap();
        let mut r=run(&p);
        for tick in 1..=6{
            r.step().unwrap();
            // Nothing of the tick's list is left once the tick is over.
            assert!(sdk::scene::with_current(|_|Ok(())).is_err());
            // Born in tick 2 and ended in tick 4, each seen from the next tick on.
            let there=matches!(tick,3|4);
            let (ids,mark)=if there{("a,b,c","+")}else{("a,b","-")};
            let play=r.state.play.as_ref().unwrap();
            assert_eq!(play.state["log"][tick-1],format!("{ids}|{ids}"),"world, tick {tick}");
            for id in ["a","b"]{
                assert_eq!(play.sdk.as_ref().unwrap().members[id].bindings["move"].state["seen"],format!("{ids}{mark}"),"{id}, tick {tick}");
            }
        }
    }
}
#[test]fn stale_references_do_not_resurrect(){
    let p=build(r#"
    return {step(f){
       if(f.tick===1)f.state.old=f.spawn("copy")
       if(f.tick===2)f.destroy(f.state.old)
       if(f.tick===3)f.spawn("copy")
       if(f.tick===4)f.change(f.state.old,{visible:false})
       return {}
    }}"#,"return {}",false);
    let mut r=run(&p);r.advance(3).unwrap();
    let prior=r.state.digest();
    let why=r.step().unwrap_err();
    assert!(why.contains("stale_reference"),"{why}");
    assert_eq!(prior,r.state.digest())
}
#[test]fn versioned_migration_and_replay(){
    let init=build("return {step(f){f.state.bells=(f.state.bells||0)+1;return {}}}",
        "return {onStart(c){c.state.starts++},onTick(c){c.state.n++}}",false);
    let mut live=run(&init);live.advance(10).unwrap();
    let mut next=init.clone();
    let config=next.game.play.as_mut().unwrap().sdk.as_mut().unwrap();
    config.version=2;
    let spec=config.behaviors.get_mut("motion").unwrap();
    spec.version=2;
    spec.state.properties.insert("step".into(),serde_json::from_value(json!({"type":"integer","default":1})).unwrap());
    next.scripts.insert("motion".into(),"return {migrate(s,from,to){s.n+=100;return s},onReload(c){c.state.step=3},onStart(c){c.state.starts++},onTick(c){c.state.n+=c.state.step}}".into());
    next.scripts.insert(next.game.rules.clone(),"return {onReload(c){c.state.bells+=10},step(f){f.state.bells+=2;return {}}}".into());
    let other=run(&next);
    let epoch=live.reload(&other,"r1","r2").unwrap();
    live.advance(10).unwrap();
    let game=live.state.play.as_ref().unwrap();
    assert_eq!(game.state["bells"],40);
    let member=&game.sdk.as_ref().unwrap().members["a"];
    assert_eq!(member.bindings["move"].state,json!({"starts":1,"step":3,"n":140}));
    let saved=live.recording();
    let mut restored=run(&init);
    assert!(restored.restore(&saved).is_err());
    restored.trust_epoch(epoch,&other).unwrap();
    restored.restore(&saved).unwrap();
    assert_eq!(restored.state.digest(),live.state.digest());
    restored.seek(8).unwrap();
    assert_eq!(restored.state.play.as_ref().unwrap().state["bells"],8);
    assert_eq!(restored.branch(6).unwrap().epochs().len(),0);
    restored.seek(20).unwrap();
    assert_eq!(restored.recording(),saved);
    let mut breaking=next.clone();
    breaking.scripts.insert("motion".into(),"return {migrate(s){s.n='wrong';return s}}".into());
    let bad=restored.reload(&run(&breaking),"r2","r3").unwrap_err();
    assert!(bad.contains("a/move.state.n"),"{bad}");
    assert_eq!(restored.recording(),saved);
}
#[test]fn markers_are_one_way_bounded_and_deterministic(){
    let p=build(r#"return {step(c){
        const pick=c.span("estimate",()=>c.span("roll",()=>c.draw("die")))
        c.state.n=pick
        if(c.gauge("result",pick,"m/s")!==undefined)throw new Error("clock leaked")
        c.counter("dice")
        c.track("description","choice")
        for(let i=0;i<290;i++)c.gauge("crowd."+i,i,"items")
        return {}
    }}"#,"return {onBatch(c,rows){c.gauge('active',rows.length,'entities')}}",true);
    let mut ordinary=run(&p);let mut watched=run(&p);
    watched.capture_profiles(||1.);
    ordinary.advance(4).unwrap();watched.advance(4).unwrap();
    assert_eq!(ordinary.recording(),watched.recording());
    assert_eq!(ordinary.profiles().metrics(0,1)["stored"],0);
    let view=watched.profiles().metrics(0,100);
    assert_eq!(view["keys"],128);assert!(view["dropped"].as_u64().unwrap()>0);
    let rows=view["rows"].as_array().unwrap();
    assert!(rows.iter().any(|r|r["name"]=="roll"&&r["depth"]==1));
    assert!(rows.iter().any(|r|r["name"]=="result"&&r["unit"]=="m/s"));
    assert_eq!(view["next"],100);
    let drained=watched.drain_metrics();assert!(drained["stored"].as_u64().unwrap()>100);
    assert_eq!(watched.drain_metrics()["stored"],0);
}
#[test]
fn gameplay_libraries_are_fresh_and_share_the_dispatch_budget(){
    let mut p=build(r#"
    return {step(f){
        const service=useLibrary("cart")
        f.state.first=service.next()
        f.state.second=service.next()
        f.state.last=useLibrary("cart").next()
        return {}
    }}"#,r#"
    return {onTick(c){c.state.n=useLibrary("cart").next()}}"#,false);
    let declare=|p:&mut Project|p.game.play.as_mut().unwrap().sdk.as_mut().unwrap().libraries.insert("cart".into(),"helpers".into());
    declare(&mut p);
    assert!(sdk::link(&p,&p.scripts[&p.game.rules]).unwrap_err().contains("missing script"));
    p.scripts.insert("helpers".into(),"let n=40;return {next(){return ++n}}".into());
    let mut r=run(&p);
    r.advance(2).unwrap();
    let v=r.state.play.as_ref().unwrap();
    assert_eq!(v.state,json!({"first":41,"second":42,"last":41}));
    assert_eq!(v.sdk.as_ref().unwrap().members["b"].bindings["move"].state["n"],41);
    p.scripts.insert("helpers".into(),"return {next(){while(true){}}}".into());
    let mut bad=run(&p);
    let prior=bad.state.digest();
    assert!(bad.advance(1).is_err());
    assert_eq!(bad.state.digest(),prior);
}
#[test]
fn a_seek_never_changes_what_a_call_may_do(){
    // The table takes a good 6,000 of the 50,000 steps. After a seek the new VM loads it
    // in a tick that ran without loading it before.
    let game=|rounds:u32,from:u32|{
        let mut p=build("return {step(f){return {}}}",&format!(r#"
        return {{onTick(c){{
            if(c.tick<{from})return
            const t=useLibrary("table").rows
            const seen=c.scene(Array.from({{length:40}},()=>({{type:"terrain",point:[0,0]}})))
            let n=0
            if(c.tick>5)for(let i=0;i<{rounds};i++)n+=i
            c.state.n=t[1]+seen.length+n%7
        }}}}"#),false);
        let sdk=p.game.play.as_mut().unwrap().sdk.as_mut().unwrap();
        sdk.libraries.insert("table".into(),"table".into());
        sdk.behaviors.get_mut("motion").unwrap().budget=50_000;
        p.scene.entities.iter_mut().filter(|e|e.id=="b").for_each(|e|e.components.driver.as_mut().unwrap().bindings.clear());
        p.scripts.insert("table".into(),"const rows=Object.freeze(Array.from({length:3000},(_,i)=>i*2)); return {rows}".into());
        run(&p)
    };
    for from in [1,130]{
        let mut r=game(46_000,from);
        r.advance(200).unwrap();
        let digest=r.state.digest();
        for tick in [190,125,40]{
            r.seek(tick).unwrap();
            r.seek(200).unwrap();
            assert_eq!(r.state.digest(),digest,"library from tick {from}, back to {tick}");
        }
    }
    // The script's own work still counts.
    let e=game(50_000,1).advance(10).unwrap_err();
    assert!(e.contains("tick 6 stopped")&&e.contains("ran more than 50000 steps"),"{e}");
    // So does a library that takes more than its allowance.
    let table=|rows:u32|{
        let mut p=build("return {step(f){return {}}}","return {onTick(c){c.state.n=useLibrary('table').rows.length}}",false);
        p.game.play.as_mut().unwrap().sdk.as_mut().unwrap().libraries.insert("table".into(),"table".into());
        p.scripts.insert("table".into(),format!("const rows=Array.from({{length:{rows}}},(_,i)=>i*2); return {{rows}}"));
        p.game.budgets=serde_json::from_value(json!({"target":"web"})).unwrap();
        run(&p).advance(2)
    };
    table(240_000).unwrap();
    assert!(table(300_000).unwrap_err().contains("StepExceeded"));
}
/// The SDK keeps the functions of a context between calls. A script must not notice.
#[test]
fn the_functions_of_a_context_carry_nothing_over(){
    let idle="return {step(f){return {}}}";
    // Writing to the context lasts for the call, and rows of one call stay apart.
    let write="c.extra=(c.extra||0)+1;c.draw=()=>5;c.state.n=c.extra+c.draw()";
    for (batch,script) in [(false,format!("return {{onTick(c){{{write}}}}}")),(true,format!("return {{onBatch(call,rows){{for(const c of rows){{{write}}}}}}}"))]{
        let mut r=run(&build(idle,&script,batch));
        r.advance(3).unwrap();
        for id in ["a","b"]{assert_eq!(r.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members[id].bindings["move"].state["n"],6);}
    }
    // Functions of several rows side by side, taken off their contexts and in any order.
    let mut p=build(idle,r#"return {onBatch(call,rows){
        const adds=rows.map(({write,me})=>v=>write(me,"counter",{n:v}))
        for(let i=adds.length-1;i>=0;i--)adds[i](i+1)
        rows.forEach((c,i)=>{const {draw}=c;c.state.n=c.emit===rows[0].emit?1:0;c.state.starts=Math.floor(draw()*1000)})
    }}"#,true);
    let sdk=p.game.play.as_mut().unwrap().sdk.as_mut().unwrap();
    assert!(sdk.behaviors["motion"].batch);
    let mut r=run(&p);
    r.advance(1).unwrap();
    let store=r.state.play.as_ref().unwrap().sdk.as_ref().unwrap();
    let of=|id:&str|(store.members[id].components["counter"]["n"].clone(),store.members[id].bindings["move"].state.clone());
    let (a,b)=(of("a"),of("b"));
    assert_eq!((&a.0,&b.0),(&json!(1),&json!(2)));
    assert_eq!((&a.1["n"],&b.1["n"]),(&json!(1),&json!(0)));
    assert_ne!(a.1["starts"],b.1["starts"]);
    // What a script tries to leave on one is refused, and it hears of it.
    for (set,name) in [("c.change.x=1","x"),("Object.defineProperty(c.draw,'x',{value:1})","x"),("Object.assign(c.span,{note:1})","note"),("delete c.read.name","name"),
        ("c.query.seen=1","seen"),("c.scene.seen=1","seen")]{
        let e=run(&build(idle,&format!("return {{onTick(c){{{set}}}}}"),false)).advance(1).unwrap_err();
        eprintln!("{set}: {e}");
        assert!(e.contains("TypeError")&&e.contains(name)&&e.contains("onTick"),"{set}: {e}");
    }
    // Nobody but the linker writes the name of the place where they are kept.
    let p=build(idle,"return {onTick(c){__engineKit.reserve(9)}}",false);
    let e=cook_rules(&sdk::link(&p,&p.scripts[&p.game.rules]).unwrap()).unwrap_err();
    assert!(e.contains("unsupported gameplay identifier __engineKit"),"{e}");
}
#[test]
fn a_call_takes_the_same_steps_in_a_new_vm(){
    let game=|rounds:u32|{
        let mut p=build("return {step(f){return {}}}",&format!("return {{onBatch(call,rows){{let n=0;for(let i=0;i<{rounds};i++)n+=i;for(const c of rows)c.state.n=n%7}}}}"),true);
        p.game.play.as_mut().unwrap().sdk.as_mut().unwrap().behaviors.get_mut("motion").unwrap().budget=50_000;
        run(&p)
    };
    // The most that a call may do, to the round.
    let (mut good,mut bad)=(1,50_000);
    while bad-good>1{let mid=(good+bad)/2;if game(mid).advance(8).is_ok(){good=mid}else{bad=mid}}
    let mut r=game(good);
    r.advance(200).unwrap();
    let digest=r.state.digest();
    for tick in [190,125,40]{
        r.seek(tick).unwrap();
        r.seek(200).unwrap();
        assert_eq!(r.state.digest(),digest,"back to {tick}");
    }
}
#[test]
fn world_and_behavior_reservations_are_unique_and_batch_independent(){
    let src = r#"function birth(c) {
        if(c.tick===1) {
            const child=c.spawn("copy",{translation:[c.id==="a"?2:3,0,0]})
            c.send(child,"ping",c.id==="a"?12:13,"move")
        }
    }
    return {onTick:birth,onBatch(f,list){for(const c of list)birth(c)},onMessage(c,m){c.state.n=m.data}}"#;
    let build_pool = |batch|{
        let mut p=build("return {step(f){if(f.tick===1)f.spawn('copy',{translation:[1,0,0]});return {}}}",src,batch);
        let spec=p.game.play.as_mut().unwrap().sdk.as_mut().unwrap().behaviors.get_mut("motion").unwrap();
        spec.spawn.insert("copy".into());
        spec.publish.insert("ping".into());
        for name in ["e","d"]{
            let mut e=p.by_id("c").unwrap().clone();
            e.id=name.into();
            p.scene.entities.push(e);
        }
        p
    };
    let mut serial=run(&build_pool(false));
    let mut batch=run(&build_pool(true));
    serial.advance(2).unwrap();
    batch.advance(2).unwrap();
    assert_eq!(serial.state.digest(),batch.state.digest());
    let world=serial.state.play.as_ref().unwrap();
    let members=&world.sdk.as_ref().unwrap().members;
    assert_eq!(members.len(),5);
    assert_eq!(members["d"].bindings["move"].state["n"],12);
    assert_eq!(members["e"].bindings["move"].state["n"],13);
    assert_eq!(world.poses["c"].translation[0],1.);
    assert_eq!(world.poses["d"].translation[0],2.);
    assert_eq!(world.poses["e"].translation[0],3.);
    let mut short=build_pool(false);
    short.scene.entities.retain(|e|e.id!="e");
    let mut r=run(&short);
    let before=r.state.digest();
    assert!(r.step().unwrap_err().contains("pool_exhausted"));
    assert_eq!(r.state.digest(),before);
    assert_eq!(r.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members.len(),2);
}
#[test]
fn component_reads_and_queries_are_detached(){
    let mut r=run(&build("return {step(f){return {}}}",r#"
    return {onBatch(frame,rows){
        const x=rows[0]
        const ref=x.ref("b")
        const v=x.read(ref,"counter")
        v.n=18
        const list=x.query({columns:["counter","Transform"]}).rows
        list[1].counter.n=33
        list[1].Transform.translation[0]=60
        list[1].ref.generation=55
        x.input.moveX=8
        const y=rows[1]
        if(!y.valid(y.me)||y.read("b","counter").n!==0||y.readMany(["b"],"Transform")[0].translation[0]!==0||y.input.moveX)
          throw new Error("uncommitted actor mutation leaked")
    }}"#,true));
    r.step().unwrap();
}
#[test]
fn numeric_aggregates_include_far_rows_and_classify_absence(){
    let p=build(r#"return {step(f){
      const all=f.query({near:[1,0,0],tag:"blue",limit:1,aggregate:{
         count:["counter","n"],height:["Transform","translation",1],speed:["Body","velocity",0]
      }})
      f.state={all,empty:f.query({tag:"absent",aggregate:{n:["counter","n"]}})}
      return {}
    }}"#,"return {onTick(c){c.write(c.me,'counter',{n:c.id==='a'?4:8})}}",false);
    let mut r=run(&p);
    r.advance(2).unwrap();
    let s=&r.state.play.as_ref().unwrap().state;
    assert_eq!(s["all"]["count"],2);
    assert_eq!(s["all"]["truncated"],true);
    assert_eq!(s["all"]["rows"].as_array().unwrap().len(),1);
    assert_eq!(s["all"]["rows"][0]["id"],"a");
    let a=&s["all"]["aggregate"];
    assert_eq!(a["count"],json!({"samples":2,"missing":0,"sum":12,"min":4,"max":8,"mean":6}));
    assert_eq!(a["height"]["min"],0);
    assert_eq!(a["speed"]["samples"],0);
    assert_eq!(a["speed"]["missing"],2);
    assert!(a["speed"]["mean"].is_null());
    assert_eq!(s["empty"]["count"],0);
    assert_eq!(s["empty"]["aggregate"]["n"]["missing"],0);
    assert!(s["empty"]["aggregate"]["n"]["sum"].is_null());
}
#[test]
fn invalid_filters_are_transactional(){
    for filter in ["{columns:['Body']}","{has:['unbound']}","{radius:3}",
        "{near:[0,0]}","{limit:65537}","{min:[1,0,0],max:[0,1,1]}",
        "{aggregate:{value:['Transform','translation']}}","{radii:2}"]{
        let src=format!("return {{onTick(c){{c.state.n++;c.query({filter})}}}}");
        let mut r=run(&build("return {step(f){return {}}}",&src,false));
        let before=r.state.digest();
        let error=r.step().unwrap_err();
        assert!(error.contains("invalid_query"),"{error}");
        assert_eq!(r.state.digest(),before);
    }
}
#[test]
fn local_shadow_policy_does_not_change_driven_state() {
    let mut p = build(
        r#"return {step(f){return {actors:{a:{light:{lumens:f.tick+20}}}}}}"#,
        "return {onTick(c){}}", false,
    );
    let l = &mut p.scene.entities.iter_mut().find(|v|v.id=="a").unwrap().components.light;
    *l = Some(serde_json::from_value(json!({"color":"#ffffff","lumens":50,"radius":7})).unwrap());
    let mut a = run(&p);
    let l = p.scene.entities.iter_mut().find(|v|v.id=="a").unwrap().components.light.as_mut().unwrap();
    l.shadow = Some(illumination::Shadow::Map);
    let mut b = run(&p);
    assert_eq!(a.state.digest(), b.state.digest());
    a.advance(4).unwrap();
    b.advance(4).unwrap();
    assert_eq!(a.state.presentation("a",1.).unwrap().light.unwrap().lumens,24.);
    assert_eq!(a.state.digest(), b.state.digest());
}
#[test]
fn link_budget_excludes_engine_prelude_and_reports_breakdown() {
    let mut p = build("return {step(f){return {}}}", "return {onTick(c){}}", false);
    p.game
        .play
        .as_mut()
        .unwrap()
        .sdk
        .as_mut()
        .unwrap()
        .libraries
        .insert("helpers".into(), "lib_helpers".into());
    // Fill game + library + behavior to exactly MAX_USER_GAMEPLAY_BYTES (256 KiB).
    // Even with the ~14 KiB engine prelude added on top, linking and cooking succeed.
    let game_base = "return {step(f){return {state:{ok:useLibrary('helpers').ok()}}}}";
    let lib_base = "return {ok(){return 1}}";
    let beh_base = "return {onTick(c){}}";
    let pad = crate::MAX_USER_GAMEPLAY_BYTES - game_base.len() - lib_base.len() - beh_base.len();
    let game_full = format!("{game_base}{}", " ".repeat(pad));
    p.scripts.insert(p.game.rules.clone(), game_full.clone());
    p.scripts.insert("lib_helpers".into(), lib_base.into());
    p.scripts.insert("beh".into(), beh_base.into());
    let linked = sdk::link(&p, &game_full).unwrap();
    assert!(linked.len() > crate::MAX_USER_GAMEPLAY_BYTES);
    let code = cook_rules(&linked).unwrap();
    let mut r = Run::new(&p, &code, 41, 0).unwrap();
    r.step().unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().state["ok"], 1);
    // Scripts larger than the legacy 256 KiB ceiling link, cook and run cleanly.
    let large_game = format!("{game_full}{}", " ".repeat(64 * 1024));
    let linked_large = sdk::link(&p, &large_game).unwrap();
    let code_large = cook_rules(&linked_large).unwrap();
    let mut r2 = Run::new(&p, &code_large, 41, 0).unwrap();
    r2.step().unwrap();
    assert_eq!(r2.state.play.as_ref().unwrap().state["ok"], 1);
}
#[test]fn components_read_and_tune_named_joints(){
    let mut p=build(r#"return {step(f){return {}}}"#,r#"
    return {
      onTick(c){
        const hinge=c.joint("door.hinge")
        c.state.n=Math.round(hinge.angle*1000)
        if(c.tick===1)c.tuneJoint("door.hinge",{motorSpeed:2,maxTorque:5})
        if(c.tick===130&&c.joint("missing")===null)c.tuneJoint("door.hinge",{limits:[0,0.5],maxTorque:0})
      }
    }"#,false);
    let mut play=serde_json::to_value(p.game.play.as_ref().unwrap()).unwrap();
    play["sdk"]["behaviors"]["motion"]["write"]=json!(["counter","Transform","Body"]);
    play["sdk"]["behaviors"]["motion"]["state"]=json!({"type":"object","properties":{"n":{"type":"integer","default":0}}});
    play["physics"]=json!({"gravity":[0,0,0],"joints":[{"id":"door.hinge","a":"door","b":"frame","anchorA":[-0.5,0,0],
        "kind":{"type":"hinge","axisA":[0,1,0],"axisB":[0,1,0],"limits":[0,1.5]}}]});
    p.game.play=Some(serde_json::from_value(play.clone()).unwrap());
    let body=|kind:&str|json!({"kind":kind,"shape":{"type":"box","halfExtents":[0.5,0.05,0.05]},"terrain":false});
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
        {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"door","name":"Door","components":{"Transform":{"translation":[0.5,5,0]},"Body":body("dynamic"),
            "Driver":{"components":{"counter":{}},"bindings":{"move":{"module":"motion"}}}}},
        {"id":"frame","name":"Frame","components":{"Transform":{"translation":[0,5,0]},"Body":body("static")}}
    ]})).unwrap();
    let mut r=run(&p);
    r.advance(120).unwrap();
    let angle=|r:&Run|r.state.play.as_ref().unwrap().physics.named_joints()["door.hinge"].angle.unwrap();
    assert!((angle(&r)-1.5).abs()<0.002,"{}",angle(&r));
    r.advance(140).unwrap();
    assert!((angle(&r)-0.5).abs()<0.002,"{}",angle(&r));
    let end=r.state.digest();
    r.seek(60).unwrap();r.advance(200).unwrap();assert_eq!(end,r.state.digest());
    // Without the Body capability the change is refused.
    play["sdk"]["behaviors"]["motion"]["write"]=json!(["counter","Transform"]);
    p.game.play=Some(serde_json::from_value(play).unwrap());
    let error=run(&p).advance(1).unwrap_err();
    assert!(error.contains("missing write capability for Body"),"{error}");
}

/// It sleeps with what it watches. Messages still come.
#[test]
fn a_binding_that_watches_others_runs_when_one_of_them_moves() {
    let motion="return {onTick(c){c.state.n++;c.change(c.me,{translation:[0,c.state.n,0]})},onMessage(c){c.state.starts++}}";
    let mut p=build(r#"return {step(f){
        if(f.tick===20)f.send("a","ping",1,"move")
        return {state:f.state,actors:f.tick>=5&&f.tick<8?{b:{translation:[f.tick,0,0]}}:{}}
    }}"#,motion,false);
    let watch=|p:&mut Project,id:&str|p.scene.entities.iter_mut().find(|e|e.id=="a").unwrap().components.driver.as_mut().unwrap().bindings.get_mut("move").unwrap().watch=[id.to_owned()].into();
    // The other binding would move what is watched.
    p.scene.entities.iter_mut().find(|e|e.id=="b").unwrap().components.driver.as_mut().unwrap().bindings.clear();
    watch(&mut p,"nobody");
    assert!(sdk::link(&p,&p.scripts[&p.game.rules]).and_then(|_|Run::new(&p,&cook_rules(&sdk::link(&p,&p.scripts[&p.game.rules])?).unwrap(),21,0)).err().unwrap().contains("missing watched actor nobody"));
    watch(&mut p,"b");
    let state=|r:&Run|{let s=&r.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members["a"].bindings["move"].state;(s["n"].as_i64().unwrap(),s["starts"].as_i64().unwrap())};
    let mut r=run(&p);
    let mut seen=vec![];
    for _ in 0..12{r.advance(1).unwrap();seen.push(state(&r).0);}
    assert_eq!(seen,[0,0,0,0,0,1,2,3,3,3,3,3]);
    r.advance(20).unwrap();
    assert_eq!(state(&r),(3,1));

    // A body that falls and comes to rest.
    p.game.play.as_mut().unwrap().physics=serde_json::from_value(json!({"gravity":[0,-9.81,0]})).unwrap();
    for (id,kind,y) in [("ball","dynamic",1.),("floor","static",0.)]{
        p.scene.entities.push(serde_json::from_value(json!({"id":id,"name":id,"components":{"Transform":{"translation":[30,50.+y,0]},
            "Body":{"kind":kind,"shape":{"type":"box","halfExtents":[0.3,0.3,0.3]},"terrain":false}}})).unwrap());
    }
    watch(&mut p,"ball");
    let mut r=run(&p);
    r.advance(200).unwrap();
    let n=state(&r).0;
    assert!((10..150).contains(&n),"{n}");
    r.advance(200).unwrap();
    assert_eq!(state(&r).0,n);
}
#[test]
fn a_step_reads_joints_by_name_from_the_first_tick() {
    let mut p=build(r#"return {step(f){
        const first=f.joints["door.hinge"].angle
        f.joints["door.hinge"].angle=9
        const same=f.joint("door.hinge").angle===first
        return {state:{first:f.state.first??first,angle:first,same,names:Object.keys(f.joints)},
            joints:{"door.hinge":{motorSpeed:2,maxTorque:5}}}
    }}"#,"return {}",false);
    let play=p.game.play.as_mut().unwrap();
    play.physics=serde_json::from_value(json!({"gravity":[0,0,0],"joints":[{"id":"door.hinge","a":"door","b":"frame","anchorA":[-0.5,0,0],
        "kind":{"type":"hinge","axisA":[0,1,0],"axisB":[0,1,0],"limits":[0,1.5]}}]})).unwrap();
    let body=|kind:&str|json!({"kind":kind,"shape":{"type":"box","halfExtents":[0.5,0.05,0.05]},"terrain":false});
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
        {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"door","name":"Door","components":{"Transform":{"translation":[0.5,5,0]},"Body":body("dynamic")}},
        {"id":"frame","name":"Frame","components":{"Transform":{"translation":[0,5,0]},"Body":body("static")}}
    ]})).unwrap();
    let mut r=run(&p);
    r.advance(1).unwrap();
    let state=|r:&Run|r.state.play.as_ref().unwrap().state.clone();
    assert_eq!(state(&r),json!({"first":0,"angle":0,"same":true,"names":["door.hinge"]}));
    r.advance(120).unwrap();
    assert!((state(&r)["angle"].as_f64().unwrap()-1.5).abs()<0.002,"{}",state(&r));

    // A script that says it reads none is not handed any, and can still tune them.
    p.scripts.insert(p.game.rules.clone(),r#"return {step(f){
        return {state:{names:Object.keys(f.joints),one:f.joint("door.hinge")},joints:{"door.hinge":{motorSpeed:2,maxTorque:5}}}
    }}"#.into());
    p.game.play.as_mut().unwrap().sdk.as_mut().unwrap().actor_view=serde_json::from_value(json!({"joints":false})).unwrap();
    let mut r=run(&p);
    r.advance(120).unwrap();
    assert_eq!(state(&r),json!({"names":[],"one":null}));
    let angle=r.state.play.as_ref().unwrap().physics.named_joints()["door.hinge"].angle.unwrap();
    assert!((angle-1.5).abs()<0.002,"{angle}");
}

#[test]
fn a_world_script_can_leave_out_the_contacts(){
    let mut p=build("return {step(f){return {state:{seen:(f.state.seen||0)+f.contacts.length}}}}",
        "return {defaults:{n:0},onContact(c){c.state.n++}}",false);
    let body=|kind:&str|json!({"kind":kind,"shape":{"type":"box","halfExtents":[0.5,0.5,0.5]},"terrain":false});
    p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
        {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
        {"id":"box","name":"Box","components":{"Transform":{"translation":[0,1.2,0]},"Body":body("dynamic")}},
        {"id":"floor","name":"Floor","components":{"Transform":{"translation":[0,0,0]},"Body":body("static")}}
    ]})).unwrap();
    let seen=|p:&Project|{
        let mut r=run(p);
        r.advance(60).unwrap();
        let play=r.state.play.as_ref().unwrap();
        (play.state["seen"].as_u64().unwrap(),play.physics.pending_contacts().len())
    };
    let (all,there)=seen(&p);
    assert!(all>0&&there>0,"{all} {there}");
    p.game.play.as_mut().unwrap().sdk.as_mut().unwrap().actor_view=serde_json::from_value(json!({"contacts":false})).unwrap();
    assert_eq!(seen(&p),(0,there));
}

#[test]
fn scene_graph_sliding_door_end_to_end_and_replay() {
    let mut p = fixtures::example();
    p.game.terrain = Some(Terrain::default());
    p.kits.clear();
    p.game.requirements.clear();
    let config = json!({
        "version": 1,
        "sceneGraph": true,
        "events": {
            "proximity": { "type": "object", "properties": { "open": { "type": "boolean" } } },
            "slide": { "type": "object", "properties": { "offsetX": { "type": "number" } } }
        },
        "behaviors": {
            "sensorMod": {
                "script": "sensorMod",
                "read": ["Transform"],
                "publish": ["proximity"],
                "state": { "type": "object", "properties": { "parentId": { "type": "string", "default": "" }, "ancestors": { "type": "integer", "default": 0 } } }
            },
            "doorCtrl": {
                "script": "doorCtrl",
                "read": ["Transform", "Light"],
                "write": ["Light"],
                "subscribe": ["proximity"],
                "publish": ["slide"],
                "state": { "type": "object", "properties": {
                    "open": { "type": "boolean", "default": false },
                    "lampId": { "type": "string", "default": "" },
                    "children": { "type": "integer", "default": 0 },
                    "descendants": { "type": "integer", "default": 0 }
                }}
            },
            "panelMod": {
                "script": "panelMod",
                "read": ["Transform", "Body"],
                "write": ["Transform"],
                "subscribe": ["slide"],
                "params": { "type": "object", "properties": { "sign": { "type": "number", "default": 1 } } },
                "state": { "type": "object", "properties": { "offsetX": { "type": "number", "default": 0 }, "sawLocal": { "type": "boolean", "default": false } } }
            }
        }
    });
    p.game.play = Some(serde_json::from_value(json!({
        "physics": { "gravity": [0, 0, 0] },
        "sdk": config
    })).unwrap());
    let rot90 = [0.0f32, std::f32::consts::FRAC_1_SQRT_2, 0.0, std::f32::consts::FRAC_1_SQRT_2];
    let panel_body = json!({"kind":"kinematic","shape":{"type":"box","halfExtents":[0.5,1.0,0.1]},"terrain":false});
    let sensor_body = json!({"kind":"static","sensor":true,"shape":{"type":"box","halfExtents":[0.6,1.0,0.4]},"terrain":false});
    p.scene = serde_json::from_value(json!({
        "schema": 1, "scene": p.game.scene,
        "entities": [
            {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,5,10]},"Camera":{"target":[4,1,2],"fov":50}}},
            {"id":"vaultDoor","name":"slidingDoor","tags":["door"],"components":{
                "Transform":{"translation":[4,0,2],"rotation":rot90},
                "Driver":{"bindings":{"ctrl":{"module":"doorCtrl"}}}
            }},
            {"id":"vaultDoor--leftPanel","name":"leftPanel","parent":"vaultDoor","tags":["panel","left"],"components":{
                "Transform":{"translation":[-0.5,1,0]},
                "Body":panel_body,
                "Driver":{"bindings":{"slide":{"module":"panelMod","params":{"sign":-1}}}}
            }},
            {"id":"vaultDoor--rightPanel","name":"rightPanel","parent":"vaultDoor","tags":["panel","right"],"components":{
                "Transform":{"translation":[0.5,1,0]},
                "Body":panel_body,
                "Driver":{"bindings":{"slide":{"module":"panelMod","params":{"sign":1}}}}
            }},
            {"id":"vaultDoor--lamp","name":"lamp","parent":"vaultDoor","tags":["lamp"],"components":{
                "Transform":{"translation":[0,2.3,0.2]},
                "Light":{"color":"#ff4400","lumens":60,"radius":5}
            }},
            {"id":"vaultDoor--sensor","name":"sensor","parent":"vaultDoor","tags":["sensor"],"components":{
                "Transform":{"translation":[0,1,1.0]},
                "Body":sensor_body,
                "Driver":{"bindings":{"watch":{"module":"sensorMod"}}}
            }}
        ]
    })).unwrap();
    p.scripts.insert(p.game.rules.clone(), "return {step(f){return {}}}".into());
    p.scripts.insert("sensorMod".into(), r#"
        return {
            onTick(c) {
                const par = c.parent()
                c.state.parentId = par ? par.id : ""
                c.state.ancestors = c.ancestors().length
                if (c.tick === 1) c.sendUp("proximity", { open: true })
                if (c.tick === 5) c.sendUp("proximity", { open: false })
            }
        }
    "#.into());
    p.scripts.insert("doorCtrl".into(), r##"
        return {
            onMessage(c, e) {
                if (e.name !== "proximity") return
                c.state.open = !!e.data.open
                c.state.children = c.children().length
                c.state.descendants = c.descendants().length
                const lamp = c.findChild("lamp")
                c.state.lampId = lamp ? lamp.id : ""
                if (lamp) {
                    c.write(lamp, "Light", {
                        color: e.data.open ? "#00ff88" : "#ff4400",
                        lumens: e.data.open ? 240 : 60,
                        radius: 5
                    })
                }
                c.sendDown("slide", { offsetX: e.data.open ? 1.5 : 0 }, { tags: ["panel"], maxDepth: 1 })
            }
        }
    "##.into());
    p.scripts.insert("panelMod".into(), r#"
        return {
            onMessage(c, e) {
                if (e.name === "slide") c.state.offsetX = e.data.offsetX
            },
            onTick(c) {
                const tr = c.read(c.me, "Transform")
                if (tr && tr.local && Array.isArray(tr.local.translation)) c.state.sawLocal = true
                const x = c.params.sign * (0.5 + c.state.offsetX)
                c.write(c.me, "Transform", { translation: [x, 1, 0] })
            }
        }
    "#.into());
    assert!(p.validate().is_ok(), "{:?}", p.issues());
    let mut r = run(&p);
    let ray_door = |r: &Run| -> Option<String> {
        let g = r.state.play.as_ref().unwrap();
        let q = physics::PhysicsQuery::Ray {
            origin: [1.0, 1.0, 2.0],
            direction: [1.0, 0.0, 0.0],
            distance: 6.0,
            filter: physics::QueryFilter::default(),
        };
        let res = g.physics.query(&Terrain::default(), &q).unwrap();
        res.into_iter().next().map(|h| h.id)
    };
    // Tick 0: door is closed, rotated 90 deg around Y -> ray along +X through [4,1,2] hits a closed panel.
    let closed_hit = ray_door(&r).expect("closed door blocks ray");
    assert!(closed_hit == "vaultDoor--leftPanel" || closed_hit == "vaultDoor--rightPanel", "{closed_hit}");
    r.advance(3).unwrap();
    let saved = r.recording();
    // Tick 4: door panels have slid along rotated local X -> world Z (+/- 2.0 m from z=2 -> z=4.0 and z=0.0).
    r.advance(1).unwrap();
    assert_eq!(ray_door(&r), None, "open door gap should let ray pass cleanly");
    let g = r.state.play.as_ref().unwrap();
    let left_pos = g.poses["vaultDoor--leftPanel"].translation;
    let right_pos = g.poses["vaultDoor--rightPanel"].translation;
    assert!((left_pos[0] - 4.0).abs() < 1e-3 && (left_pos[2] - 4.0).abs() < 1e-3, "{left_pos:?}");
    assert!((right_pos[0] - 4.0).abs() < 1e-3 && (right_pos[2] - 0.0).abs() < 1e-3, "{right_pos:?}");
    let lamp_light = r.state.presentation("vaultDoor--lamp", 1.0).unwrap().light.unwrap();
    assert_eq!(lamp_light.color, "#00ff88");
    assert_eq!(lamp_light.lumens, 240.0);
    let ctrl_state = &g.sdk.as_ref().unwrap().members["vaultDoor"].bindings["ctrl"].state;
    assert_eq!(ctrl_state["lampId"], "vaultDoor--lamp");
    assert_eq!(ctrl_state["children"], 4);
    assert_eq!(ctrl_state["descendants"], 4);
    assert_eq!(g.sdk.as_ref().unwrap().members["vaultDoor--sensor"].bindings["watch"].state["parentId"], "vaultDoor");
    assert_eq!(g.sdk.as_ref().unwrap().members["vaultDoor--leftPanel"].bindings["slide"].state["sawLocal"], true);
    // Advance to tick 9: sensor closed the door at tick 5 -> panels back to closed, ray hits again, lamp orange.
    r.advance(5).unwrap();
    let closed_again = ray_door(&r).expect("re-closed door blocks ray again");
    assert!(closed_again == "vaultDoor--leftPanel" || closed_again == "vaultDoor--rightPanel", "{closed_again}");
    let lamp_closed = r.state.presentation("vaultDoor--lamp", 1.0).unwrap().light.unwrap();
    assert_eq!(lamp_closed.color, "#ff4400");
    assert_eq!(lamp_closed.lumens, 60.0);
    // Snapshot, seek and replay determinism.
    let end = r.state.digest();
    r.seek(2).unwrap();
    r.advance(7).unwrap();
    assert_eq!(r.state.digest(), end);
    r.restore(&saved).unwrap();
    r.advance(6).unwrap();
    assert_eq!(r.state.digest(), end);

    // A script may move a child without a Driver or Body, but its model stays with the door, and a notice says so.
    let notices = |r: &Run| r.state.play.as_ref().unwrap().notices(r.nav.stage.as_ref().unwrap());
    assert!(notices(&r).is_empty());
    let mut play = serde_json::to_value(p.game.play.as_ref().unwrap()).unwrap();
    play["sdk"]["behaviors"]["doorCtrl"]["write"] = json!(["Light", "Transform"]);
    p.game.play = Some(serde_json::from_value(play).unwrap());
    let ctrl = p.scripts["doorCtrl"].replace("if (lamp) {", "c.write(c.findChild(\"handle\"), \"Transform\", { translation: [0, 1.2, 0.3] })\n if (lamp) {");
    p.scripts.insert("doorCtrl".into(), ctrl);
    p.scene.entities.push(serde_json::from_value(json!({"id":"vaultDoor--handle","name":"handle","parent":"vaultDoor","components":{
        "Transform":{"translation":[0,1,0.3]},
        "Visual":{"kind":"box","size":[0.1,0.1,0.1]}
    }})).unwrap());
    let mut r = run(&p);
    assert!(notices(&r).is_empty());
    r.advance(4).unwrap();
    let said = notices(&r);
    assert!(said.len() == 1 && said[0].starts_with("vaultDoor--handle: a script changed its place"), "{said:?}");
    p.scene.entities.last_mut().unwrap().components.driver = Some(Default::default());
    let mut r = run(&p);
    r.advance(4).unwrap();
    assert!(notices(&r).is_empty());
}

/// Whatever a script asks of its own object reaches its last part.
#[test]
fn scripts_reach_every_level_of_their_object() {
    for n in [40, 512] {
        let mut p = fixtures::example();
        p.game.terrain = Some(Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        p.game.play = Some(serde_json::from_value(json!({"sdk":{"version":1,"sceneGraph":true,
            "events":{"wave":{"type":"object","properties":{}}},
            "behaviors":{"top":{"script":"top","read":["Transform"],"write":["Light"],"publish":["wave"],"state":{"type":"object","properties":{"count":{"type":"integer"},"near":{"type":"integer"},"last":{"type":"string"}}}},
                "end":{"script":"end","read":["Transform"],"subscribe":["wave"],"state":{"type":"object","properties":{"up":{"type":"integer"},"heard":{"type":"string"}}}}}}})).unwrap());
        let mut entities = vec![json!({"id":"camera","name":"Opening","components":{
            "Transform":{"translation":[0,5,10]},"Camera":{"target":[0,1,0],"fov":50}}})];
        for i in 0..n {
            let mut e = json!({"id":format!("n{i}"),"name":"Link","components":{"Transform":{},"Driver":{}}});
            if i > 0 {
                e["parent"] = json!(format!("n{}", i - 1));
            }
            entities.push(e);
        }
        entities[1]["components"]["Driver"] = json!({"bindings":{"top":{"module":"top"}}});
        entities[n]["components"]["Driver"] = json!({"bindings":{"end":{"module":"end"}}});
        entities[n]["components"]["Light"] = json!({"color":"#ff4400","lumens":60,"radius":5});
        p.scene = serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":entities})).unwrap();
        p.scripts.insert(p.game.rules.clone(), "return {step(f){return {}}}".into());
        p.scripts.insert("top".into(), r##"return {onTick(c){
            const all=c.descendants()
            c.state.count=all.length
            c.state.near=c.descendants({maxDepth:32}).length
            if(all.length)c.state.last=all[all.length-1].id
            if(c.tick===1){
                c.write(all[all.length-1],"Light",{color:"#00ff88",lumens:240,radius:5})
                c.sendDown("wave",{})
            }
            if(c.tick===3)c.destroy(c.children()[0])
        }}"##.into());
        p.scripts.insert("end".into(), r#"return {
            onTick(c){c.state.up=c.ancestors().length},
            onMessage(c,e){c.state.heard=e.name}
        }"#.into());
        assert!(p.validate().is_ok(), "{:?}", p.issues());
        let mut r = run(&p);
        r.advance(2).unwrap();
        let last = format!("n{}", n - 1);
        let play = r.state.play.as_ref().unwrap();
        let members = &play.sdk.as_ref().unwrap().members;
        let top = &members["n0"].bindings["top"].state;
        assert_eq!((&top["count"], &top["near"], &top["last"]), (&json!(n - 1), &json!(32), &json!(last)));
        let end = &members[&last].bindings["end"].state;
        assert_eq!((&end["up"], &end["heard"]), (&json!(n - 1), &json!("wave")));
        assert_eq!(r.state.presentation(&last, 1.).unwrap().light.unwrap().lumens, 240.);
        // Nothing below a destroyed part stays behind.
        r.advance(2).unwrap();
        let left = &r.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members;
        assert_eq!(left.keys().filter(|k| k.starts_with('n')).count(), 1);
    }
}

#[test]
fn scene_graph_atomic_subtree_spawn_destroy_and_cooked_parity() {
    let mut p = fixtures::example();
    p.game.terrain = Some(Terrain::default());
    p.kits.clear();
    p.game.requirements.clear();
    let config = json!({
        "version": 1,
        "sceneGraph": true,
        "behaviors": {
            "rootMod": { "script": "rootMod", "read": ["Transform"] },
            "panelMod": { "script": "panelMod", "read": ["Transform"] }
        }
    });
    p.game.play = Some(serde_json::from_value(json!({
        "physics": { "gravity": [0, 0, 0] },
        "sdk": config
    })).unwrap());
    let panel_body = json!({"kind":"kinematic","shape":{"type":"box","halfExtents":[0.5,1.0,0.15]},"terrain":false});
    p.scene = serde_json::from_value(json!({
        "schema": 1, "scene": p.game.scene,
        "entities": [
            {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,5,10]},"Camera":{"target":[0,1,0],"fov":50}}},
            {"id":"doorPool--000","name":"slidingDoor","tags":["door"],"components":{
                "Driver":{"pool":"slidingDoor","bindings":{"ctrl":{"module":"rootMod"}}}
            }},
            {"id":"doorPool--000--panel","name":"panel","parent":"doorPool--000","tags":["panel"],"components":{
                "Transform":{"translation":[-0.5,1,0]},
                "Body":panel_body,
                "Driver":{"bindings":{"watch":{"module":"panelMod"}}}
            }},
            {"id":"doorPool--000--lamp","name":"lamp","parent":"doorPool--000","tags":["lamp"],"components":{
                "Transform":{"translation":[0,2.2,0]},
                "Light":{"color":"#ff4400","lumens":50,"radius":4}
            }}
        ]
    })).unwrap();
    let rot90 = [0.0f32, std::f32::consts::FRAC_1_SQRT_2, 0.0, std::f32::consts::FRAC_1_SQRT_2];
    p.scripts.insert(p.game.rules.clone(), format!(r##"
        return {{
            step(f) {{
                const s = f.state
                if (f.tick === 1) {{
                    s.door = f.spawn("slidingDoor",
                        {{ translation: [6, 0, 2], rotation: {rot90:?} }},
                        {{ lamp: {{ Light: {{ color: "#00ff88", lumens: 180, radius: 6 }} }} }})
                }}
                if (f.tick === 2) {{
                    const kids = f.children(s.door)
                    const lamp = f.findChild("lamp", s.door)
                    const panel = f.findChild("panel", s.door)
                    s.childCount = kids.length
                    s.lampId = lamp ? lamp.id : ""
                    s.lampColor = lamp ? f.read(lamp, "Light").color : ""
                    s.panelWorld = panel ? f.read(panel, "Transform").translation : null
                }}
                if (f.tick === 4) {{
                    f.destroy(s.door)
                }}
                if (f.tick === 5) {{
                    s.validAfterDestroy = f.valid(s.door)
                    s.panelValidAfterDestroy = f.valid("doorPool--000--panel")
                }}
                if (f.tick === 6) {{
                    s.respawn = f.spawn("slidingDoor", {{ translation: [0, 0, 0] }})
                }}
                return {{}}
            }}
        }}
    "##));
    p.scripts.insert("rootMod".into(), "return {onDestroy(c){c.event('rootRetired',{id:c.id})}}".into());
    p.scripts.insert("panelMod".into(), "return {onDestroy(c){c.event('childRetired',{id:c.id})}}".into());
    assert!(p.validate().is_ok(), "{:?}", p.issues());
    let mut r = run(&p);
    let ray_spawned = |r: &Run| -> Option<String> {
        let g = r.state.play.as_ref().unwrap();
        let q = physics::PhysicsQuery::Ray {
            origin: [3.0, 1.0, 2.5],
            direction: [1.0, 0.0, 0.0],
            distance: 6.0,
            filter: physics::QueryFilter::default(),
        };
        let res = g.physics.query(&Terrain::default(), &q).unwrap();
        res.into_iter().next().map(|h| h.id)
    };
    // Tick 0: pooled subtree starts inactive.
    assert_eq!(ray_spawned(&r), None);
    assert!(!r.state.play.as_ref().unwrap().poses["doorPool--000--panel"].visible);
    // Tick 2: subtree is active with rotated child collider and overridden lamp light.
    r.advance(2).unwrap();
    let saved = r.recording();
    assert_eq!(ray_spawned(&r).as_deref(), Some("doorPool--000--panel"));
    let st = &r.state.play.as_ref().unwrap().state;
    assert_eq!(st["childCount"], 2);
    assert_eq!(st["lampId"], "doorPool--000--lamp");
    assert_eq!(st["lampColor"], "#00ff88");
    let pw = st["panelWorld"].as_array().unwrap();
    assert!((pw[0].as_f64().unwrap() - 6.0).abs() < 1e-3 && (pw[2].as_f64().unwrap() - 2.5).abs() < 1e-3, "{pw:?}");
    // Tick 5: destroy retired whole subtree and fired both root and child onDestroy hooks.
    r.advance(3).unwrap();
    assert_eq!(ray_spawned(&r), None);
    assert_eq!(r.state.play.as_ref().unwrap().state["validAfterDestroy"], false);
    assert_eq!(r.state.play.as_ref().unwrap().state["panelValidAfterDestroy"], false);
    assert_eq!(r.events.iter().filter(|e| e.kind == "game.rootRetired").count(), 1);
    assert_eq!(r.events.iter().filter(|e| e.kind == "game.childRetired").count(), 1);
    // Tick 6: re-spawn increments generation and resets lamp back to prefab defaults.
    r.advance(1).unwrap();
    assert_eq!(r.state.play.as_ref().unwrap().state["respawn"]["generation"], 2);
    let lamp_reset = r.state.presentation("doorPool--000--lamp", 1.0).unwrap().light.unwrap();
    assert_eq!(lamp_reset.color, "#ff4400");
    assert_eq!(lamp_reset.lumens, 50.0);
    // Seek & restore determinism + cooked build parity (instances & prefabs stripped).
    let end = r.state.digest();
    r.seek(2).unwrap();
    r.advance(4).unwrap();
    assert_eq!(r.state.digest(), end);
    r.restore(&saved).unwrap();
    r.advance(4).unwrap();
    assert_eq!(r.state.digest(), end);
    let mut cooked = p.clone();
    cooked.scene.instances.clear();
    cooked.scene.prefabs.clear();
    cooked.scene.prefab_trees.clear();
    let mut r_cooked = run(&cooked);
    r_cooked.advance(6).unwrap();
    assert_eq!(r_cooked.state.digest(), end);
}

#[test]
fn v1_games_keep_exact_fingerprint_and_reject_scene_graph_calls() {
    let p = build("return {step(f){return {}}}", "return {onTick(c){}}", false);
    assert!(!p.uses_scene_graph());
    let sdk_json = serde_json::to_value(p.game.play.as_ref().unwrap().sdk.as_ref().unwrap()).unwrap();
    assert!(sdk_json.get("sceneGraph").is_none());
    let mut r = run(&p);
    r.advance(3).unwrap();
    let play_json = serde_json::to_value(r.state.play.as_ref().unwrap()).unwrap();
    assert!(play_json.get("locals").is_none());
    // Every Scene Graph call on a v1 project fails transactionally with scene_graph_disabled.
    for call in [
        "c.parent()",
        "c.children()",
        "c.ancestors()",
        "c.descendants()",
        "c.findChild('b')",
        "c.sendUp('ping', 1)",
        "c.sendDown('ping', 1)",
    ] {
        let proj = build(
            "return {step(f){return {}}}",
            &format!("return {{onTick(c){{c.state.n++; {call}}}}}"),
            false,
        );
        let mut run_v1 = run(&proj);
        let before = run_v1.state.digest();
        let err = run_v1.step().unwrap_err();
        assert!(err.contains("scene_graph_disabled"), "{call}: {err}");
        assert_eq!(run_v1.state.digest(), before);
    }
}

#[test]
fn sdk_world_step_and_query_visits_scale_with_budgets() {
    let make = |root: &str, budgets: Option<Budgets>| {
        let mut p = fixtures::example();
        p.game.budgets = budgets;
        p.game.terrain = Some(Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        p.game.play = Some(serde_json::from_value(json!({"sdk": {"version": 1}})).unwrap());
        let mut entities = vec![json!({
            "id": "camera", "name": "Opening",
            "components": {"Transform": {"translation": [0, 4, 7]}, "Camera": {"target": [0, 0, 0], "fov": 45}}
        })];
        for i in 0..100 {
            entities.push(json!({
                "id": format!("e{i}"), "name": format!("E{i}"), "tags": ["blue"],
                "components": {"Driver": {}}
            }));
        }
        p.scene = serde_json::from_value(json!({"schema": 1, "scene": p.game.scene, "entities": entities})).unwrap();
        p.scripts.insert(p.game.rules.clone(), root.into());
        p
    };
    // Loop exceeds legacy 250k root world step cap AND 180 x 100 entities = 18,000 visits (> legacy 16,384).
    let heavy_root = r#"return {step(f){
        let acc = 0
        for (let i = 0; i < 300000; i++) acc = (acc + i) % 997
        let hits = 0
        for (let i = 0; i < 180; i++) hits += f.query({tag: "blue", limit: 1}).rows.length
        f.state.acc = acc
        f.state.hits = hits
        return {}
    }}"#;
    let mut unconstrained = run(&make(heavy_root, None));
    unconstrained.step().unwrap();
    let st = &unconstrained.state.play.as_ref().unwrap().state;
    assert_eq!(st["hits"], 180);
    assert!(st["acc"].as_i64().is_some());

    // Opt-in web profile keeps the 250k root step guardrail.
    let web = Some(Budgets { profile: Some("web".into()), ..Default::default() });
    let loop_only = r#"return {step(f){let a=0;for(let i=0;i<300000;i++)a=(a+i)%997;f.state.a=a;return {}}}"#;
    let err = run(&make(loop_only, web)).step().unwrap_err();
    assert!(err.contains("budget 250000") || err.contains("StepExceeded"), "{err}");
}

#[test]
fn sdk_commit_caps_lift_when_unconstrained_and_hold_on_web_profile() {
    let web = || Some(Budgets { profile: Some("web".into()), ..Default::default() });

    // 1. Binding state > 16 KiB (24 KiB string).
    let state_proj = |budgets: Option<Budgets>| {
        let mut p = build(
            "return {step(){return {}}}",
            "return {onTick(c){c.state.blob='x'.repeat(24000)}}",
            false,
        );
        p.game.budgets = budgets;
        let beh = p.game.play.as_mut().unwrap().sdk.as_mut().unwrap().behaviors.get_mut("motion").unwrap();
        beh.state = serde_json::from_value(json!({
            "type": "object",
            "properties": {"blob": {"type": "string", "default": "", "maxLength": 32768}}
        })).unwrap();
        p
    };
    let mut rs = run(&state_proj(None));
    rs.step().unwrap();
    let blob = rs.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members["a"].bindings["move"].state["blob"].as_str().unwrap();
    assert_eq!(blob.len(), 24000);
    let err = run(&state_proj(web())).step().unwrap_err();
    assert!(err.contains("binding state exceeds 16 KiB"), "{err}");

    // 2. > 64 SDK queries per tick (70 terrain requests).
    let query_proj = |budgets: Option<Budgets>| {
        let mut p = build(
            r#"return {step(f){
                if (f.tick === 1) {
                    for (let i = 0; i < 70; i++) f.request("q" + i, {type: "terrain", point: [0, 0]})
                } else {
                    f.state.got = Object.keys(f.results).length
                }
                return {}
            }}"#,
            "return {}",
            false,
        );
        p.game.budgets = budgets;
        p
    };
    let mut rq = run(&query_proj(None));
    rq.advance(2).unwrap();
    assert_eq!(rq.state.play.as_ref().unwrap().state["got"], 70);
    let qerr = run(&query_proj(web())).step().unwrap_err();
    assert!(qerr.contains("at most 64 SDK queries per tick"), "{qerr}");

    // 3. > 2048 commands, > 512 events, > 512 messages, and > 1024 timers across 12 owners.
    let crowd = |behavior: &str, budgets: Option<Budgets>| {
        let mut p = fixtures::example();
        p.game.budgets = budgets;
        p.game.terrain = Some(Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        let config = json!({
            "version": 1,
            "events": {"ping": {"type": "number"}},
            "behaviors": {
                "motion": {
                    "script": "motion",
                    "budget": 200000,
                    "publish": ["ping"],
                    "subscribe": ["ping"]
                }
            }
        });
        p.game.play = Some(serde_json::from_value(json!({"sdk": config})).unwrap());
        let mut entities = vec![json!({
            "id": "camera", "name": "Opening",
            "components": {"Transform": {"translation": [0, 4, 7]}, "Camera": {"target": [0, 0, 0], "fov": 45}}
        })];
        for i in 0..12 {
            entities.push(json!({
                "id": format!("u{i}"), "name": format!("U{i}"),
                "components": {"Driver": {"bindings": {"move": {"module": "motion"}}}}
            }));
        }
        p.scene = serde_json::from_value(json!({"schema": 1, "scene": p.game.scene, "entities": entities})).unwrap();
        p.scripts.insert(p.game.rules.clone(), "return {step(){return {}}}".into());
        p.scripts.insert("motion".into(), behavior.into());
        p
    };
    let combined = r#"return {onTick(c){
        for (let i = 0; i < 60; i++) c.send("u0", "ping", i, "move")
        for (let i = 0; i < 100; i++) c.schedule("t" + i, 5)
        for (let i = 0; i < 20; i++) c.event("ok", i)
    }}"#;
    let mut rc = run(&crowd(combined, None));
    rc.step().unwrap();
    let store = rc.state.play.as_ref().unwrap().sdk.as_ref().unwrap();
    assert_eq!(store.queue.len(), 720);
    assert_eq!(store.timers.len(), 1200);
    assert!(rc.events.len() >= 720);

    // Web profile enforces each individual guardrail.
    let err_msgs = run(&crowd(r#"return {onTick(c){for(let i=0;i<60;i++)c.send("u0","ping",i,"move")}}"#, web()))
        .step()
        .unwrap_err();
    assert!(
        err_msgs.contains("message delivery budget exceeded") || err_msgs.contains("SDK event budget exceeded"),
        "{err_msgs}"
    );
    let err_timers = run(&crowd(r#"return {onTick(c){for(let i=0;i<100;i++)c.schedule("t"+i,5)}}"#, web()))
        .step()
        .unwrap_err();
    assert!(err_timers.contains("too many live timers"), "{err_timers}");
    let err_cmds = run(&crowd(r#"return {onTick(c){for(let i=0;i<180;i++)c.event("ok",i)}}"#, web()))
        .step()
        .unwrap_err();
    assert!(err_cmds.contains("too many SDK commands"), "{err_cmds}");
}
