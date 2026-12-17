//! A real step budget is exhausted after another handler already returned
//! effects. Compare all persistent state, including owner-scoped RNG cursors.
use super::*;

const ROOT: &str = r#"
    return {step(f){
        f.state.roll=f.draw("salt")
        if(f.tick===8)f.schedule("root",1)
        if(f.due.length)f.state.fired=f.tick
        f.event("stamp",{roll:f.state.roll})
        return {}
    }}
"#;
const MOTION: &str = r#"
    function onTimer(c){c.state.starts++}
    function onTick(c){
        const n=Math.floor(c.draw("step")*90)
        c.state.n=n
        c.change(c.me,{translation:[n/10,0,0]})
        c.write(c.me,"counter",{n})
        c.event("motion",{id:c.id,n})
        if(c.tick===8)c.schedule("sample",1)
        if(c.id==="a")c.send("b","ping",n)
        if(c.id==="b"&&c.input.fail){
            if(c.input.fail<0)throw Error("controlled failure")
            let total=n
            for(let i=0;i<500000;i++)total=(total+i)%1000003
            c.state.n=total
        }
    }
    return {onTick,onTimer}
"#;
fn project() -> Project {
    let mut project = build(ROOT, MOTION, false);
    let motion = project
        .game
        .play
        .as_mut()
        .unwrap()
        .sdk
        .as_mut()
        .unwrap()
        .behaviors
        .get_mut("motion")
        .unwrap();
    motion.budget = 12000;
    motion.publish.insert("ping".into());
    project
}

#[test]
fn stateful_fault_retires_vm_and_drops_all_uncommitted_work() {
    for (mode, reason) in [(-1, "controlled failure"), (1, "StepExceeded")] {
        let project = project();
        let mut r = run(&project);
        r.advance(8).unwrap();
        let clean = r.recording();
        let prior = r.state.clone();
        let effects = fingerprint(&(&r.events, &r.receipts));
        let store = prior.play.as_ref().unwrap().sdk.as_ref().unwrap();
        assert!(store.streams.contains_key("salt"));
        assert!(
            store.members["b"].bindings["move"]
                .streams
                .contains_key("step")
        );
        assert_eq!(store.queue.len(), 1);
        assert_eq!(store.timers.len(), 3);
        r.control(json!({"fail":mode})).unwrap();
        let held = r.recording();
        let stop = r.step().unwrap_err();
        for expected in [
            "tick 9",
            "module motion",
            "script motion",
            "handler onTick",
            "owner b/move",
            "budget 12000",
            "axes-9",
            reason,
        ] {
            assert!(stop.contains(expected), "missing {expected} in {stop}");
        }
        let inspect = |r: &Run| {
            assert_eq!(r.state, prior);
            assert_eq!(r.horizon, 8);
            assert_eq!(r.recording(), held);
            assert_eq!(fingerprint(&(&r.events, &r.receipts)), effects);
            assert_eq!(r.rules.heap_bytes(), 0);
            assert_eq!(r.paused_error.as_deref(), Some(stop.as_str()));
        };
        inspect(&r);
        assert!(
            r.rules
                .frame(&json!({}))
                .unwrap_err()
                .contains("invalidated")
        );
        assert_eq!(r.step().unwrap_err(), stop);
        inspect(&r);
        r.seek(8).unwrap();
        assert_eq!(r.step().unwrap_err(), stop);
        inspect(&r);
        r.restore(&held).unwrap();
        assert_eq!(r.step().unwrap_err(), stop);
        inspect(&r);
        r.restore(&clean).unwrap();
        r.advance(8).unwrap();
        let mut control = run(&project);
        control.advance(16).unwrap();
        assert_eq!(control.state, r.state);
        assert_eq!(control.recording(), r.recording());
        assert_eq!(fingerprint(&control.events), fingerprint(&r.events));
        let recovered = r.state.play.as_ref().unwrap();
        assert_eq!(recovered.state["fired"], 9);
        assert_eq!(
            recovered.sdk.as_ref().unwrap().members["b"].bindings["move"].state["starts"],
            1
        );
    }
}

#[test]
fn a_batch_fault_identifies_the_active_binding_and_preserves_the_queue() {
    let project = build(
        ROOT,
        r#"
        return {
          onSpawn(c){c.schedule("ping",1)},
          onTimer(c){
            if(c.id==="b")throw Error("second owner")
            c.state.starts++
          },
          onBatch(f,rows){for(const c of rows)c.state.n++}
        }
    "#,
        true,
    );
    let mut r = run(&project);
    r.step().unwrap();
    let before = r.state.clone();
    let stop = r.step().unwrap_err();
    assert!(stop.contains("handler onTimer, binding b/move"), "{stop}");
    assert_eq!(r.state, before);
}

#[test]
fn gameplay_refuses_ambient_time_random_and_async_interfaces() {
    for (expression, identifier) in [
        ("Date.now()", "Date"),
        ("Math.random()", "random"),
        ("globalThis", "globalThis"),
        ("new Promise()", "Promise"),
        ("setTimeout(()=>{},0)", "setTimeout"),
        ("eval('1')", "eval"),
    ] {
        let source = format!("return {{step(){{return {expression}}}}}");
        let error = cook_rules(&source).unwrap_err();
        assert!(
            error.contains("unsupported gameplay identifier") && error.contains(identifier),
            "{error}"
        );
    }
    let source = "return {step(){return {state:{roll:1}}}}";
    assert!(cook_rules(&format!("{source}{}", " ".repeat(70 * 1024))).is_ok());
    let overflow = cook_rules(&format!("{source}{}", " ".repeat(crate::MAX_COOKED_GAMEPLAY_BYTES)))
        .unwrap_err();
    assert!(
        overflow.contains("288 KiB") && overflow.contains(&crate::MAX_COOKED_GAMEPLAY_BYTES.to_string()),
        "{overflow}"
    );
}
