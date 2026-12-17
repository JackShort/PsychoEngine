//! Equivalent single-row and grouped logic must allocate exactly the same live
//! identities, even when one owner has an earlier callback in the same tick.
use super::*;

fn spawner(root: &str, src: &str, batched: bool, capacity: usize) -> Project {
    let mut p = build(root, src, batched);
    let spec = p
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
    spec.spawn.insert("copy".into());
    spec.publish.insert("ping".into());
    for name in ["d", "e", "f"].iter().take(capacity - 1) {
        let mut e = p.by_id("c").unwrap().clone();
        e.id = name.to_string();
        p.scene.entities.push(e);
    }
    p
}

#[test]
fn mixed_hooks_keep_owner_order_in_serial_and_batched_spawns() {
    for hook in [
        "onSpawn",
        "onStart",
        "onEnable",
        "onTimer",
        "onMessage",
        "onDisable",
    ] {
        let target_tick = if matches!(hook, "onTimer" | "onMessage" | "onDisable") {
            2
        } else {
            1
        };
        let root = r#"
            return {step(f){
              if(f.tick===1){
                 f.send("b","ping",22,"move")
                 f.enable("b","move",false)
              }
              return {}
            }}"#;
        let root = if hook == "onDisable" {
            root.to_string()
        } else {
            root.replace("f.enable(\"b\",\"move\",false)", "")
        };
        let src = r#"
            function birth(c){
                const child=c.spawn("copy",{translation:[c.id==="a"?2:3,0,0]})
                c.send(child,"ping",c.id==="a"?12:13,"move")
            }
            function early(c){
                if(c.id==="b"&&c.tick===TICK)birth(c)
            }
            function step(c){
                if(c.tick===1&&c.id==="b")c.schedule("later",1)
                if(c.id==="a"&&c.tick===TICK)birth(c)
            }
            return {onTick:step,onBatch(f,rows){for(const c of rows)step(c)},
                HANDLER
            }
        "#
        .replace("TICK", &target_tick.to_string())
        .replace(
            "HANDLER",
            &if hook == "onMessage" {
                "onMessage(c,m){early(c);c.state.n=m.data}".into()
            } else {
                format!("{hook}:early,onMessage(c,m){{c.state.n=m.data}}")
            },
        );
        let mut serial = run(&spawner(&root, &src, false, 2));
        let mut grouped = run(&spawner(&root, &src, true, 2));
        for _ in 0..=target_tick {
            serial.step().unwrap();
            grouped.step().unwrap();
            assert_eq!(
                serial.state.digest(),
                grouped.state.digest(),
                "diverged at {hook} tick {}",
                serial.state.tick
            );
        }
        let world = grouped.state.play.as_ref().unwrap();
        let members = &world.sdk.as_ref().unwrap().members;
        assert_eq!(members["c"].bindings["move"].state["n"], 12);
        assert_eq!(members["d"].bindings["move"].state["n"], 13);
        assert_eq!(world.poses["c"].translation[0], 2.);
        assert_eq!(world.poses["d"].translation[0], 3.);
        let end = grouped.state.digest();
        grouped.seek(0).unwrap();
        grouped.advance(target_tick + 1).unwrap();
        assert_eq!(end, grouped.state.digest(), "{hook} replay");
    }
}

#[test]
fn provisional_retirement_consumes_the_generation_without_activating_a_binding() {
    for owner in ["world", "a"] {
        let mut sim = run(&spawner(
            &format!(
                r#"
            return {{step(f){{
                if(f.tick===1&&"{owner}"==="world"){{
                    const temp=f.spawn("copy")
                    f.send(temp,"ping",7,"move")
                    f.destroy(temp)
                    f.state.old=temp
                }}
                if(f.tick===2)f.state.fresh=f.spawn("copy")
                return {{}}
            }}}}"#
            ),
            &format!(
                r#"
            return {{
                onSpawn(c){{if(c.id==="c")c.event("appeared")}},
                onDestroy(c){{if(c.id==="c")c.event("disappeared")}},
                onTick(c){{
                   if(c.tick===1&&c.id==="{owner}"){{
                        const temp=c.spawn("copy")
                        c.send(temp,"ping",7,"move")
                        c.destroy(temp)
                   }}
                }}
            }}"#
            ),
            false,
            1,
        ));
        sim.step().unwrap();
        let store = sim.state.play.as_ref().unwrap().sdk.as_ref().unwrap();
        assert!(store.queue.is_empty() && !store.members.contains_key("c"));
        assert_eq!(store.generations["c"], 1);
        assert_eq!(
            sim.events
                .iter()
                .filter(|e| e.kind == "entity.destroy")
                .count(),
            1
        );
        sim.advance(2).unwrap();
        assert_eq!(
            sim.state.play.as_ref().unwrap().state["fresh"]["generation"],
            2
        );
        assert_eq!(
            sim.events
                .iter()
                .filter(|e| e.kind == "game.appeared")
                .count(),
            1
        );
        assert!(sim.events.iter().all(|e| e.kind != "game.disappeared"));
    }
}
#[test]
fn duplicate_provisional_retirement_rolls_back() {
    let mut sim = run(&spawner(
        "return {step(f){const temp=f.spawn('copy');f.destroy(temp);f.destroy(temp);return {}}}",
        "return {}",
        false,
        1,
    ));
    let start = sim.state.digest();
    let error = sim.step().unwrap_err();
    assert!(error.contains("duplicate retirement"), "{error}");
    assert_eq!(start, sim.state.digest());
}
#[test]
fn activation_and_retirement_bracket_participation_exactly_once() {
    for batch in [false, true] {
        let mut sim = run(&build(
            r#"
            return {step(f){
                if(f.tick===1){f.destroy("b");f.enable("a","move",false)}
                if(f.tick===2)f.destroy("a")
                return {}
            }}"#,
            r#"
            return {
                onEnable(c){c.event("awoke")},
                onDisable(c){c.event("slept")},
                onDestroy(c){c.event("gone")}
            }"#,
            batch,
        ));
        for tick in 1..=2 {
            sim.step().unwrap();
            let count = |event: &str| sim.events.iter().filter(|e| e.kind == event).count();
            assert_eq!(count("game.awoke"), 2);
            assert_eq!(count("game.slept"), tick);
            assert_eq!(count("game.gone"), tick);
        }
    }
}
#[test]
fn tick_only_batch_preserves_copied_provisional_handles_and_snapshots_targets() {
    let src = r#"
        return {onBatch(f,rows){
            if(f.tick!==1)return
            if(rows.length!==2)throw Error("split a tick-only batch")
            for(const c of rows){
                const h=c.spawn("copy")
                if(c.valid(h)||c.read({...h},"counter")!==null)throw Error("birth visible before commit")
                const dest=c.ref({...h})
                c.write(dest,"counter",{n:c.id==="a"?41:42})
                c.send({...dest},"ping",1,"move")
                // Neither the reservation nor an enqueued command may alias
                // a script's scratch object.
                h.generation=99
                dest.id="a"
                if(c.valid(h))throw Error("mutated handle unexpectedly valid")
            }
        }}"#;
    let mut sim = run(&spawner("return {step(f){return {}}}", src, true, 2));
    sim.step().unwrap();
    let store = sim.state.play.as_ref().unwrap().sdk.as_ref().unwrap();
    assert_eq!(store.members["c"].components["counter"]["n"], 41);
    assert_eq!(store.members["d"].components["counter"]["n"], 42);
    assert_eq!(store.queue.len(), 2);
}

#[test]
fn uncommitted_birth_is_visible_only_to_the_creating_context() {
    for call in [
        "rows[1].send(h,'ping',1,'move')",
        "rows[1].write({...h},'counter',{n:5})",
        "h.generation+=1;rows[0].send(h,'ping',1,'move')",
        "h.world='elsewhere';rows[0].ref(h)",
        "rows[0].ref({...h,id:'d'})",
    ] {
        let src = format!("return {{onBatch(f,rows){{const h=rows[0].spawn('copy');{call}}}}}");
        let mut sim = run(&spawner("return {step(f){return {}}}", &src, true, 1));
        let start = sim.state.digest();
        let ledger = serde_json::to_value((&sim.events, &sim.receipts)).unwrap();
        let error = sim.step().unwrap_err();
        assert!(error.contains("stale_reference"), "{call}: {error}");
        assert_eq!(start, sim.state.digest());
        assert_eq!(
            ledger,
            serde_json::to_value((&sim.events, &sim.receipts)).unwrap()
        );
    }
}

#[test]
fn creation_control_expires_at_first_commit_and_never_bypasses_write_grants() {
    let src = r#"return {onTick(c){
       if(c.id!=="a")return
       if(c.tick===1)c.write(c.spawn("copy"),"counter",{n:7})
       else c.write("c","counter",{n:9})
    }}"#;
    let mut project = spawner("return {step(f){return {}}}", src, false, 1);
    let mut sim = run(&project);
    sim.step().unwrap();
    let committed = sim.state.digest();
    let error = sim.step().unwrap_err();
    assert!(error.contains("no control over c"), "{error}");
    assert_eq!(committed, sim.state.digest());
    project
        .game
        .play
        .as_mut()
        .unwrap()
        .sdk
        .as_mut()
        .unwrap()
        .behaviors
        .get_mut("motion")
        .unwrap()
        .write
        .remove("counter");
    let mut limited = run(&project);
    let empty = limited.state.digest();
    let error = limited.step().unwrap_err();
    assert!(
        error.contains("missing write capability for counter"),
        "{error}"
    );
    assert_eq!(empty, limited.state.digest());
}
