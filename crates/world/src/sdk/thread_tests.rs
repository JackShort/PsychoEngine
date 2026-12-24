//! The calls to behaviors run on several threads. Nothing in a game may show on how many.
use super::*;
use crate::{parallel::with_threads, sdk::dispatch::TRIES};

/// A game in which `count` actors run `script`, and with a pool of `pool` more.
fn crowd(count: usize, pool: usize, script: &str) -> Project {
    let mut p = build("return {step(f){return {}}}", script, false);
    let (actor, copy) = (p.by_id("a").unwrap().clone(), p.by_id("c").unwrap().clone());
    p.scene.entities.retain(|e| e.id == "camera");
    for (n, from, name) in [(count, actor, "unit"), (pool, copy, "copy")] {
        for i in 0..n {
            let mut e = from.clone();
            e.id = format!("{name}-{i:02}");
            e.components.transform.translation = [i as f32, 0., 0.];
            p.scene.entities.push(e);
        }
    }
    let sdk = p.game.play.as_mut().unwrap().sdk.as_mut().unwrap();
    let counter = json!({"type":"object","properties":{"n":{"type":"integer","default":0}}});
    sdk.components.insert("counter".into(), serde_json::from_value(counter).unwrap());
    let spec = sdk.behaviors.get_mut("motion").unwrap();
    spec.spawn.insert("copy".into());
    spec.publish.insert("ping".into());
    p
}
fn sdk(p: &mut Project) -> &mut crate::sdk::Config {
    p.game.play.as_mut().unwrap().sdk.as_mut().unwrap()
}
/// Play on 1, 3 and 16 threads. All must end the same, in a digest or in an error.
/// Also gives how many calls ran ahead of their turn on 16 threads, and how many of them again.
fn same(p: &Project, ticks: u32) -> (Result<String>, [usize; 2]) {
    let play = |threads| {
        with_threads(threads, || {
            TRIES.set([0; 2]);
            let mut r = run(p);
            let end = r.advance(ticks).map(|_| r.state.digest());
            (end, r.state.digest(), r.rules.invocations, TRIES.get())
        })
    };
    let one = play(1);
    assert_eq!(one.3, [0; 2], "one thread needs nobody ahead");
    let mut tries = [0; 2];
    for threads in [3, 16] {
        let more = play(threads);
        assert_eq!((&more.0, &more.1), (&one.0, &one.1), "{threads} threads");
        assert!(more.3[0] > 0, "no call ran ahead");
        if one.0.is_ok() && p.game.play.as_ref().unwrap().sdk.as_ref().unwrap().libraries.is_empty() {
            assert_eq!(more.2, one.2, "calls with {threads} threads");
        }
        tries = more.3;
    }
    (one.0, tries)
}

#[test]
fn births_from_one_pool_go_in_the_order_of_the_calls() {
    let script = r#"return {onTick(c){
        if(c.id.startsWith("copy")){if(c.tick%7===0)c.destroy();return}
        if((c.tick+Number(c.id.slice(5)))%3)return
        try{
            const child=c.spawn("copy",{translation:[c.tick,0,0]})
            c.send(child,"ping",c.tick,"move")
            c.state.n=Number(child.id.slice(5))
        }catch(e){c.state.n=-1}
    },onMessage(c,m){c.state.starts+=m.data}}"#;
    let p = crowd(12, 9, script);
    let (end, [calls, again]) = same(&p, 80);
    let end = end.unwrap();
    assert!(again > 0 && again < calls, "{again} of {calls} calls again");
    // The same after going back, with other VMs than before.
    with_threads(16, || {
        let mut r = run(&p);
        r.advance(80).unwrap();
        for tick in [70, 31, 1] {
            r.seek(tick).unwrap();
            r.seek(80).unwrap();
            assert_eq!(r.state.digest(), end, "back to {tick}");
        }
    });
    // Nobody catches it.
    let p = crowd(12, 5, r#"return {onTick(c){if(c.id.startsWith("unit"))c.spawn("copy",{})}}"#);
    let e = same(&p, 5).0.unwrap_err();
    assert!(e.contains("owner unit-05/move") && e.contains("pool_exhausted copy"), "{e}");
}

#[test]
fn a_script_with_too_many_commands_uses_up_its_actors_in_order() {
    // The slot is gone although the command found no room, so the reply does not show it.
    let p = crowd(6, 3, r#"return {onTick(c){
        if(c.id.startsWith("copy")||c.tick>1)return
        if(c.id==="unit-00"){c.spawn("copy",{});c.spawn("copy",{});return}
        for(let i=0;i<256;i++)c.send(c.me,"ping",1)
        const seen=[]
        for(let i=0;i<3;i++)try{c.spawn("copy",{})}catch(e){seen.push(e.message)}
        c.state.n=seen.filter(m=>m.startsWith("pool")).length
    }}"#);
    let (end, _) = same(&p, 3);
    end.unwrap();
    let mut r = run(&p);
    r.advance(1).unwrap();
    let play = r.state.play.as_ref().unwrap();
    assert_eq!(play.sdk.as_ref().unwrap().members["unit-01"].bindings["move"].state["n"], 2);
}

#[test]
fn the_first_error_in_the_order_of_the_calls_counts() {
    for (bad, text) in [
        ("throw new Error('from '+c.id)", "from unit-03"),
        ("while(true){}", "ran more than"),
        ("c.state.n='many'", "unit-03"),
        ("try{c.scene({type:'nothing'})}catch(e){}", "unit-03"),
        ("c.write('nobody','counter',{n:1})", "unit-03"),
    ] {
        let script = format!(
            "return {{onTick(c){{c.state.n++;if(c.tick===4&&Number(c.id.slice(5))%4===3){{{bad}}}}}}}"
        );
        let (end, _) = same(&crowd(11, 0, &script), 10);
        let e = end.expect_err(bad);
        assert!(e.contains(text), "{bad}: {e}");
    }
    // What a script catches stays between the script and its call.
    let caught = "return {onTick(c){try{if(c.tick%2)throw new Error('x')}catch(e){c.state.n++}}}";
    let (end, [_, again]) = same(&crowd(11, 0, caught), 10);
    end.unwrap();
    assert_eq!(again, 0);
}

#[test]
fn a_call_needs_the_same_steps_on_every_thread() {
    // Every actor works a bit more than the one before it.
    let work = "let n=c.query({limit:5}).rows.length;for(let i=0;i<200+Number(c.id.slice(5))*7;i++)n+=i%3;c.state.n=n";
    for table in [false, true] {
        let game = |budget: u32| {
            let load = if table { "const t=useLibrary('table').rows;if(t.length!==900)throw new Error('table');" } else { "" };
            let mut p = crowd(9, 0, &format!("return {{onTick(c){{{load}{work}}}}}"));
            if table {
                p.scripts.insert("table".into(), "const rows=Array.from({length:900},(_,i)=>i*2); return {rows}".into());
                sdk(&mut p).libraries.insert("table".into(), "table".into());
            }
            sdk(&mut p).behaviors.get_mut("motion").unwrap().budget = budget;
            p
        };
        let passes = |budget| with_threads(1, || run(&game(budget)).advance(3).is_ok());
        let (mut low, mut high) = (64, 50_000);
        assert!(!passes(low) && passes(high));
        while high - low > 1 {
            let mid = (low + high) / 2;
            if passes(mid) { high = mid } else { low = mid }
        }
        same(&game(high), 3).0.unwrap();
        let e = same(&game(low), 3).0.unwrap_err();
        assert!(e.contains(&format!("ran more than {low} steps")), "{e}");
    }
}

#[test]
fn a_large_budget_that_a_library_uses_up_ends_the_same() {
    // The first call loads the table and has too few steps left. It is not made again.
    let mut p = crowd(9, 0, "return {onTick(c){if(c.tick<2&&c.id!=='unit-00')return;const t=useLibrary('table').rows;let n=t.length;for(let i=0;i<c.tick*8000;i++)n+=i%3;c.state.n=n}}");
    p.scripts.insert("table".into(), "const rows=Array.from({length:30000},(_,i)=>i*2); return {rows}".into());
    sdk(&mut p).libraries.insert("table".into(), "table".into());
    sdk(&mut p).behaviors.get_mut("motion").unwrap().budget = 310_000;
    let play = |threads, ticks| {
        with_threads(threads, || {
            let mut r = run(&p);
            (r.advance(ticks), r.state.digest())
        })
    };
    let one = play(1, 40);
    let e = one.0.as_ref().unwrap_err();
    assert!(e.contains("ran more than 310000 steps") && !e.contains("tick 1 "), "{e}");
    assert_eq!(play(16, 40), one);
}

#[test]
fn queries_between_two_ticks_see_the_same_poses() {
    // Every body moves, and every actor looks where the next one was at four moments of the tick.
    let mut p = crowd(12, 0, r#"return {onTick(c){
        const i=Number(c.id.slice(5))
        const seen=[0,.25,.6,1].map(subtick=>c.scene({type:"ray",origin:[i+1.5,0,-20],direction:[0,0,1],distance:60,filter:{ignore:c.id,subtick}}))
        c.state.n=Math.round(seen.reduce((n,hits)=>n*3+hits.reduce((m,h)=>m+h.distance,0),0)*1000)
        c.write(c.me,"Body",{velocity:[Math.sin(c.tick+i)*9,0,Math.cos(c.tick*i)*9]})
    }}"#);
    p.game.play.as_mut().unwrap().physics = serde_json::from_value(json!({"gravity":[0,0,0]})).unwrap();
    let spec = sdk(&mut p).behaviors.get_mut("motion").unwrap();
    spec.read.insert("Body".into());
    spec.write.insert("Body".into());
    for e in p.scene.entities.iter_mut().filter(|e| e.id.starts_with("unit")) {
        let body = json!({"kind":"dynamic","sensor":false,"terrain":false,"shape":{"type":"sphere","radius":0.45}});
        e.components.body = Some(serde_json::from_value(body).unwrap());
    }
    let (end, [_, again]) = same(&p, 60);
    end.unwrap();
    assert_eq!(again, 0);
    let mut r = run(&p);
    r.advance(30).unwrap();
    let members = &r.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members;
    let seen = members.values().filter(|m| m.bindings["move"].state["n"] != 0).count();
    assert!(seen > 3, "only {seen} actors saw a body");
}

#[test]
fn measurements_list_the_calls_in_their_order() {
    let p = crowd(10, 0, "return {onTick(c){const done=c.profile?.span?.('work');c.state.n=c.query({limit:3}).rows.length}}");
    let play = |threads| {
        with_threads(threads, || {
            let mut r = run(&p);
            r.observe(Some(|| 1.));
            r.instrument(true);
            TRIES.set([0; 2]);
            r.advance(3).unwrap();
            let rows = r.drain_metrics()["rows"].as_array().unwrap().iter()
                .map(|row| (row["module"].clone(), row["owner"].clone(), row["tick"].clone(), row["call"].clone(), row["costs"]["inputBytes"].clone()))
                .collect::<Vec<_>>();
            (r.state.digest(), rows, TRIES.get()[0])
        })
    };
    let (one, more) = (play(1), play(16));
    assert!(one.1.len() >= 30 && more.2 > 0);
    assert_eq!((one.0, one.1), (more.0, more.1));
}

#[test]
fn games_at_the_same_time_keep_to_their_own_scripts() {
    let games = ["n+=1", "n+=2", "n=c.query({limit:3}).rows.length"].map(|work| {
        crowd(10, 0, &format!("return {{onTick(c){{let n=c.state.n;{work};c.state.n=n}}}}"))
    });
    let alone = games.each_ref().map(|p| same(p, 30).0.unwrap());
    // In turns on one thread.
    with_threads(8, || {
        let mut runs = games.each_ref().map(run);
        for _ in 0..30 {
            for r in &mut runs {
                r.advance(1).unwrap();
            }
        }
        for (r, digest) in runs.iter().zip(&alone) {
            assert_eq!(&r.state.digest(), digest);
        }
    });
    // And each on a thread of its own, two of every game.
    std::thread::scope(|s| {
        for _ in 0..2 {
            for (p, digest) in games.iter().zip(&alone) {
                s.spawn(move || {
                    with_threads(8, || {
                        let mut r = run(p);
                        r.advance(30).unwrap();
                        assert_eq!(&r.state.digest(), digest);
                    })
                });
            }
        }
    });
}

#[test]
fn a_game_that_is_warm_plays_the_same() {
    let p = crowd(10, 0, "return {onTick(c){c.state.n+=c.query({limit:3}).rows.length}}");
    let end = same(&p, 5).0.unwrap();
    with_threads(16, || {
        let mut r = run(&p);
        r.warm().unwrap();
        r.advance(5).unwrap();
        assert_eq!(r.state.digest(), end);
    });
}
