//! The calls to behaviors run on several threads. Nothing in a game may show on how many.
use super::*;
use crate::{parallel::with_threads, sdk::dispatch::{BATCH, TRIES}};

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
        if one.0.is_ok() {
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

/// Play `one` for every actor, in single calls and in batches, on 1, 3 and 16 threads.
fn alone_and_together(pool: usize, ticks: u32, one: &str) -> Result<String> {
    let mut p = crowd(12, pool, &format!("const one=c=>{{{one}}};return {{onTick:one,onBatch(_,all){{for(const c of all)one(c)}}}}"));
    for (name, n) in [("even", 100), ("odd", 200)] {
        p.scripts.insert(name.into(), format!("return {{n:{n}}}"));
        sdk(&mut p).libraries.insert(name.into(), name.into());
    }
    let alone = same(&p, ticks).0;
    sdk(&mut p).behaviors.get_mut("motion").unwrap().batch = true;
    let play = |threads| {
        with_threads(threads, || {
            let mut r = run(&p);
            r.advance(ticks).map(|_| r.state.digest())
        })
    };
    let together = play(1);
    for threads in [3, 16] {
        assert_eq!(play(threads), together, "{threads} threads");
    }
    if let (Ok(a), Ok(b)) = (&alone, &together) {
        assert_eq!(a, b, "a batch differs from single calls");
    }
    // The errors name the hook, which is another one in a batch.
    assert_eq!(alone.is_ok(), together.is_ok(), "{alone:?} {together:?}");
    together.and(alone)
}
#[test]
fn a_batch_shares_its_free_actors() {
    let copies = "if(c.id.startsWith('copy')){if(c.tick%5===0)c.destroy();return}const i=Number(c.id.slice(5));";
    for (name, then) in [
        ("some fail after they spawned", "if((c.tick+i)%4<2)try{const h=c.spawn('copy',{translation:[i,c.tick,0]});c.state.n=Number(h.id.slice(5));if(i%3===0)throw new Error('half')}catch(e){c.state.starts+=e.message.length}"),
        // Loading a library starts the call again, and with it the count of what it spawned.
        ("libraries load in between", "if((c.tick+i)%4===0){const h=c.spawn('copy',{translation:[i,0,0]});c.state.n=useLibrary(i%2?'odd':'even').n+Number(h.id.slice(5))}"),
        ("some find none", "for(let k=0;k<2;k++)try{c.state.n=Number(c.spawn('copy',{translation:[i,k,0]}).id.slice(5))}catch(e){if(e.message!=='pool_exhausted copy')throw e;c.state.starts++}"),
        ("the list", "if(c.tick%2&&i%2)c.spawn('copy',{});c.state.n=input.free.copy.length;if(c.tick%4&&i%3===0)c.state.n+=Number(c.spawn('copy',{}).id.slice(5))"),
    ] {
        alone_and_together(60, 23, &format!("{copies}{then}")).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    for (pool, ask, says) in [(5, "copy", "pool_exhausted copy"), (5, "nothing", "pool_exhausted nothing")] {
        let e = alone_and_together(pool, 5, &format!("if(c.tick===3&&c.id.startsWith('unit'))c.spawn('{ask}',{{}})")).unwrap_err();
        assert!(e.contains("tick 3") && e.contains(says), "{e}");
    }
}
#[test]
fn a_script_that_reads_the_free_actors_sees_those_that_are_left() {
    let p = crowd(6, 9, "return {onTick(c){if(c.tick>1||c.id.startsWith('copy'))return;const i=Number(c.id.slice(5));\
        if(i%2)c.spawn('copy',{});const seen=input.free.copy.length;c.state.n=seen*10+input.free.copy.length-(c.spawn('copy',{}),input.free.copy.length)}}");
    let (end, [_, again]) = same(&p, 2);
    end.unwrap();
    assert!(again > 0, "what it sees depends on its turn");
    let mut r = run(&p);
    r.advance(1).unwrap();
    let store = r.state.play.as_ref().unwrap().sdk.as_ref().unwrap();
    let seen: Vec<_> = (0..6).map(|i| store.members[&format!("unit-{i:02}")].bindings["move"].state["n"].clone()).collect();
    assert_eq!(seen, [91, 71, 61, 41, 31, 11]);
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
fn the_last_call_that_asks_for_a_sequence_gets_it() {
    // Some calls are slow, so that they end in another order than they are made in. Fields of
    // actors are checked on the thread of the call, the sequence is not.
    let game = |ask: &str, batch: bool| {
        // A release build takes several threads from 4 calls on, others from 2.
        let batches = if cfg!(debug_assertions) { 2 } else { 4 };
        let count = if batch { (batches - 1) * BATCH + 5 } else { 11 };
        let work = 1400 / count;
        let mut p = crowd(count, 0, &format!(
            "function tick(c){{const i=Number(c.id.slice(5));let n=0;for(let k=0;k<({count}-i)*{work};k++)n+=k%3;
                c.change(c.me,{{translation:[i,n%5,c.tick]}});{ask};c.change(c.me,{{scale:[1,1,2]}})}}
            return {{onTick:tick,onBatch(x,rows){{rows.forEach(tick)}}}}"
        ));
        let spec = sdk(&mut p).behaviors.get_mut("motion").unwrap();
        (spec.batch, spec.budget) = (batch, 2_000_000);
        let shot = json!({"id":"a","range":[0,30],"tracks":{"eye":[0,1,4],"target":[0,1,0]}});
        for name in ["one", "two", "three"] {
            let sequence = json!({"version":1,"fps":[60,1],"shots":[shot]});
            p.game.play.as_mut().unwrap().sequences.insert(name.into(), sequence);
        }
        p
    };
    let name = |i: usize| ["one", "two", "three"][i % 3].to_string();
    let any = "c.playSequence(['one','two','three'][i%3],{skip:true})";
    // The calls go in the order of the names, so in the batches 99 is the last.
    for (batch, last) in [(false, 10), (true, 99)] {
        let playing = |ask: &str| {
            let p = game(ask, batch);
            let end = same(&p, 7).0.unwrap();
            let mut r = run(&p);
            r.advance(7).unwrap();
            assert_eq!(r.state.digest(), end);
            let cutscene = r.state.play.as_ref().unwrap().cutscene.clone();
            cutscene.and_then(|c| c.playing).map(|p| (p.name, p.began))
        };
        let refused = |ask: &str| same(&game(ask, batch), 5).0.unwrap_err();
        assert_eq!(playing(&format!("if(c.tick===4){any}")), Some((name(last), 5)));
        // Others ask in other ticks, and not the last one.
        assert_eq!(playing(&format!("if(c.tick%3===0&&i<8){any}")), Some((name(7), 7)));
        // Orders of other kinds take part in the same way.
        for (first, then, end) in [
            (any, "c.stopSequence()", None),
            (any, "c.skipSequence()", None),
            ("c.stopSequence()", any, Some((name(last), 5))),
        ] {
            let ask = format!("if(c.tick===2)c.playSequence('one',{{skip:true}});if(c.tick===4){{if(i!=={last}){first};else {then}}}");
            assert_eq!(playing(&ask), end, "{first} and {then}");
        }
        // One wrong order ends the tick, also if another would have taken its place.
        for (bad, text) in [("c.playSequence('none')", "has no none"), ("c.playSequence('one',{speed:9})", "sequence speed")] {
            let e = refused(&format!("if(c.tick===4){{if(i===6){bad};else {any}}}"));
            assert!(e.contains("unit-06/move") && e.contains(text), "{e}");
        }
        // Of several wrong ones the first is named.
        let e = refused("if(c.tick===4&&i>2)c.playSequence('none-'+i)");
        assert!(e.contains("unit-03/move") && e.contains("none-3"), "{e}");
    }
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

/// One actor needs the libraries one by one, then all actors need all in one call. What a VM has loaded
/// depends on the calls that it made.
fn tables(budget: u32, library: &str) -> Project {
    let mut p = crowd(9, 0, r#"return {onTick(c){
        const i=Number(c.id.slice(5)),lib=[()=>useLibrary("one"),()=>useLibrary("two"),()=>useLibrary("three")]
        if(c.tick<4&&i)return
        let n=0
        for(const k of c.tick<4?[c.tick%3]:[2,0,1])try{n+=lib[k]().rows.length}catch(e){n+=e.message.length}
        c.scene(Array.from({length:40},()=>({type:"terrain",point:[0,0]})))
        for(let k=0;k<c.tick*100;k++)n+=k%3
        c.state.n=n
    }}"#);
    for name in ["one", "two", "three"] {
        p.scripts.insert(name.into(), library.into());
        sdk(&mut p).libraries.insert(name.into(), name.into());
    }
    sdk(&mut p).behaviors.get_mut("motion").unwrap().budget = budget;
    p.game.budgets = serde_json::from_value(json!({"target": "web"})).unwrap();
    p
}
#[test]
fn what_a_vm_has_loaded_never_decides_whether_a_call_passes() {
    // With 100,000 rows a library takes about 215,000 steps to load. A game with these budgets
    // allows 300,000 more than the largest one.
    let rows = |n: u32| format!("const rows=Array.from({{length:{n}}},(_,i)=>i*2); return {{rows}}");
    let throws = "const rows=Array.from({length:3000},(_,i)=>i*2); const x=rows.none.length; return {rows}";
    let endless = "const rows=(()=>{while(true){}})(); return {rows}";
    let long = "library two did not load: StepExceeded: The program ran more than 550000 steps.";
    for (budget, library, stops) in [
        (250_000, rows(100_000), None),
        (50_000, rows(100_000), None),
        (400_000, rows(200_000), None),
        (50_000, throws.into(), None),
        (50_000, rows(300_000), Some(long)),
        (50_000, endless.into(), Some(long)),
    ] {
        let p = tables(budget, &library);
        let play = |threads: usize, seeks: &[u32]| {
            with_threads(threads, || {
                let mut r = run(&p);
                let mut end = r.advance(24).map(|_| ());
                for tick in seeks {
                    r.seek(*tick).unwrap();
                    end = r.seek(24).map(|_| ());
                }
                (end.map_err(|e| e.to_string()), r.state.digest())
            })
        };
        let one = play(1, &[]);
        match stops {
            None => assert_eq!(one.0, Ok(()), "budget {budget}, {library}"),
            Some(e) => assert!(one.0.as_ref().unwrap_err().ends_with(e), "{:?}", one.0),
        }
        for threads in [3, 16] {
            assert_eq!(play(threads, &[]), one, "budget {budget}, {library}, {threads} threads");
        }
        if stops.is_none() {
            measure_tests::keep(&format!("libraries-{budget}-{}", library.len()), &p);
            for threads in [1, 16] {
                assert_eq!(play(threads, &[21, 13, 2]), one, "budget {budget}, {library}, seek with {threads} threads");
            }
        }
    }
}
/// A library that uses another one while it loads. Each of the two is below its limit, together
/// they are above any. It must not matter whether a VM has the inner one already.
#[test]
fn a_library_inside_a_library_counts_for_nobody_else() {
    let inner = "const rows=Array.from({length:240000},(_,i)=>i*2); return {n:rows.length}";
    let work = "const rows=Array.from({length:60000},(_,i)=>i*2);";
    for outer in [
        format!("const b=useLibrary('inner'); {work} return {{n:rows.length+b.n}}"),
        // Runs a function that nobody calls.
        format!("const b={{valueOf:()=>useLibrary('inner').n}}; {work} const n=rows.length+b; return {{n}}"),
    ] {
        // The first actor may ask for the inner library before anybody needs both.
        let play = |first: bool, threads: usize, seek: bool| {
            let mut p = crowd(9, 0, &format!(r#"return {{onTick(c){{
                if({first}&&c.tick===1&&c.id==="unit-00")useLibrary("inner")
                if(c.tick>1)c.state.n=useLibrary("outer").n
            }}}}"#));
            sdk(&mut p).behaviors.get_mut("motion").unwrap().budget = 250_000;
            p.game.budgets = serde_json::from_value(json!({"target": "web"})).unwrap();
            for (name, script) in [("inner", inner), ("outer", &outer)] {
                p.scripts.insert(name.into(), script.into());
                sdk(&mut p).libraries.insert(name.into(), name.into());
            }
            with_threads(threads, || {
                let mut r = run(&p);
                r.advance(2).map_err(|e| e.to_string())?;
                if seek {
                    r.seek(1).unwrap();
                    r.seek(2).map_err(|e| e.to_string())?;
                }
                let store = r.state.play.as_ref().unwrap().sdk.as_ref().unwrap();
                Ok::<_, String>(store.members.values().flat_map(|m| m.bindings.values().map(|b| b.state["n"].clone())).collect::<Vec<_>>())
            })
        };
        let all = Ok(vec![json!(300_000); 9]);
        for (first, threads, seek) in [(false, 1, false), (true, 1, false), (false, 16, false), (true, 16, false), (true, 1, true), (true, 16, true)] {
            assert_eq!(play(first, threads, seek), all, "{outer}, inner first: {first}, {threads} threads, seek: {seek}");
        }
    }
}
/// The script engine counts the arrays, objects and functions in a VM, two million at most, and
/// clears none away during a call. How many a call may make must not depend on what its VM holds
/// of others.
#[test]
fn a_call_has_the_same_room_in_every_vm() {
    // All numbers are thousands. A library may make 20, the libraries of a call may hold a bit more
    // than 30, and a large VM takes 160.
    let make = |n: usize| format!("for(let i=0;i<{};i++)n+=[[],[],[],[],[],[],[],[],[]].length;", n * 100);
    let table = |n: usize| format!("const rows=Array.from({{length:{}}},()=>[[],[],[],[],[],[],[],[],[]]); return {{rows,n:rows.length}}", n * 100);
    // Strings have a limit of their own, twice as high. These make 100 with every array.
    let words = |n: usize| format!("for(let i=0;i<{};i++)n+=(i+'x,').repeat(100).split(',').length;", n * 10);
    let names = |n: usize| format!("const rows=Array.from({{length:{}}},(_,i)=>(i+'x,').repeat(100).split(',')); return {{rows,n:rows.length}}", n * 10);
    let mine = "n+=useLibrary(['one','two','three'][i%3]).n;";
    let one = "n+=useLibrary('one').n;";
    for (name, script, libraries, stops) in [
        ("leftovers", format!("if((c.tick+i)%2){{{}}}else{{{}}}", make(110), make(50)), [0; 3], None),
        ("libraries of others", mine.into(), [15; 3], None),
        ("libraries that load beside others", format!("if(c.tick<2){{{}}}else{{{mine}}}", make(140)), [18, 15, 12], None),
        ("a library and much else", format!("{one}if(c.tick>1){{{}}}", make(130)), [15, 0, 0], None),
        ("too much for any call", make(170), [0; 3], Some("handler onTick: ObjectLimitExceeded")),
        ("too much beside its library", format!("{one}if(c.tick>1){{{}}}", make(152)), [15, 0, 0], Some("handler onTick: ObjectLimitExceeded")),
        ("too large a library after much else", format!("if(c.tick<2){{{}}}else{{{mine}}}", make(140)), [1, 21, 1], Some("library two did not load: ObjectLimitExceeded")),
        ("too large a library", mine.into(), [1, 21, 1], Some("library two did not load: ObjectLimitExceeded")),
        ("too large libraries", format!("{one}n+=useLibrary('two').n;"), [18, 18, 0], Some("the libraries of this call hold more than 2 MB")),
        ("too large libraries one by one", format!("if(c.tick<3){{{mine}}}else{{{one}n+=useLibrary('two').n}}"), [18, 18, 1], Some("the libraries of this call hold more than 2 MB")),
        ("leftover strings", format!("if((c.tick+i)%2){{{}}}else{{{}}}", words(150), words(70)), [0; 3], None),
        ("strings of others", mine.into(), [35; 3], None),
        ("strings beside others", format!("if(c.tick<2){{{}}}else{{{mine}}}", words(180)), [37, 30, 25], None),
        ("too many strings for any call", words(230), [0; 3], Some("handler onTick: StringLimitExceeded")),
        ("too many strings beside its library", format!("{one}if(c.tick>1){{{}}}", words(200)), [35, 0, 0], Some("handler onTick: StringLimitExceeded")),
        ("too many strings in a library", mine.into(), [1, 45, 1], Some("library two did not load: StringLimitExceeded")),
    ] {
        let mut p = crowd(9, 0, &format!("return {{onTick(c){{let n=0;const i=Number(c.id.slice(5));{script}c.state.n=n}}}}"));
        sdk(&mut p).behaviors.get_mut("motion").unwrap().budget = 2_000_000;
        for (id, n) in ["one", "two", "three"].into_iter().zip(libraries) {
            p.scripts.insert(id.into(), if name.contains("strings") { names(n) } else { table(n) });
            sdk(&mut p).libraries.insert(id.into(), id.into());
        }
        let play = |threads: usize, seek: bool| {
            with_threads(threads, || {
                let mut r = run(&p);
                r.rules.set_room(20_000);
                let mut end = r.advance(3).map(|_| ());
                if seek {
                    r.seek(2).unwrap();
                    end = r.seek(3).map(|_| ());
                }
                (end.map_err(|e| e.to_string()), r.state.digest())
            })
        };
        let first = play(1, false);
        match stops {
            None => assert_eq!(first.0, Ok(()), "{name}"),
            Some(e) => {
                let got = first.0.as_ref().unwrap_err();
                assert!(got.contains(e), "{name}: {got}");
                // They name the limit of a call or a library, and no setting of the script engine.
                let limit = match (e.contains("Object"), e.contains("library ")) {
                    (true, false) => "too many arrays, objects and functions. It has room for 2 million",
                    (true, true) => "too many arrays, objects and functions. A library may make 2 million",
                    (false, false) if e.contains("String") => "too many strings. It has room for 4 million",
                    (false, true) => "too many strings. A library may make 4 million",
                    _ => "Use fewer or smaller ones",
                };
                assert!(got.contains(limit) && !got.contains("Limits::"), "{name}: {got}");
            }
        }
        for (threads, seek) in [(3, false), (16, false), (1, true), (16, true)] {
            if !seek || stops.is_none() {
                assert_eq!(play(threads, seek), first, "{name}, {threads} threads, seek: {seek}");
            }
        }
    }
}
/// Games of real size at the limits: three libraries that fit in a VM one by one or all together,
/// and calls that make many objects beside them.
#[test]
#[ignore = "a measurement"]
fn measure_full_vms() {
    for (name, thousands, more, ticks) in [("fit", 900, 0, 20), ("busy", 900, 1500, 20), ("apart", 1500, 0, 2)] {
        let mut p = crowd(9, 0, &format!(
            "return {{onTick(c){{const i=Number(c.id.slice(5));let n=useLibrary(['one','two','three'][i%3]).n;for(let i=0;i<{};i++)n+=[[],[],[],[],[],[],[],[],[]].length;c.state.n=n}}}}",
            more * 100
        ));
        sdk(&mut p).behaviors.get_mut("motion").unwrap().budget = 200_000;
        for id in ["one", "two", "three"] {
            p.scripts.insert(id.into(), format!("const rows=Array.from({{length:{}}},()=>[[],[],[],[],[],[],[],[],[]]); return {{rows,n:rows.length}}", thousands * 100));
            sdk(&mut p).libraries.insert(id.into(), id.into());
        }
        if ticks > 2 {
            measure_tests::keep(&format!("room-{name}"), &p);
        }
        for threads in [1, 16] {
            with_threads(threads, || {
                let mut r = run(&p);
                r.advance(ticks).unwrap();
                let start = std::time::Instant::now();
                r.advance(ticks).unwrap();
                println!("ROOM {name} threads {threads}: {:.1} ms a tick, {}", start.elapsed().as_secs_f64() * 1000. / f64::from(ticks), &r.state.digest()[..12]);
            });
        }
    }
}
/// The same for games that go beyond the limits, which must stop with the same words everywhere.
#[test]
#[ignore = "takes gigabytes of memory"]
fn full_vms_stop_with_the_same_error() {
    let arrays = |n: usize| format!("for(let i=0;i<{n};i++)n+=[[],[],[],[],[],[],[],[],[]].length;");
    let strings = |n: usize| format!("for(let i=0;i<{n};i++)n+=(i+'x,').repeat(100).split(',').length;");
    let one = |script: &str| format!("if(c.tick>1&&c.id==='unit-01'){{{script}}}");
    for (name, script, says) in [
        ("arrays", one(&arrays(620_000)), "handler onTick: ObjectLimitExceeded"),
        ("strings", one(&strings(125_000)), "handler onTick: StringLimitExceeded"),
        ("library", one("n=useLibrary('large').n"), "library large did not load: ObjectLimitExceeded"),
        ("libraries", one("n=useLibrary('one').n+useLibrary('two').n"), "the libraries of this call hold more than 256 MB"),
        ("many-libraries", one("n=useLibrary('one').n+useLibrary('two').n+useLibrary('three').n+useLibrary('four').n"), "the libraries of this call hold more than 256 MB"),
    ] {
        let mut p = crowd(3, 0, &format!("return {{onTick(c){{let n=0;{script};c.state.n=n}}}}"));
        sdk(&mut p).behaviors.get_mut("motion").unwrap().budget = 100_000_000;
        for (id, rows) in [("one", 190_000), ("two", 190_000), ("three", 190_000), ("four", 190_000), ("large", 210_000)] {
            p.scripts.insert(id.into(), format!("const rows=Array.from({{length:{rows}}},()=>[[],[],[],[],[],[],[],[],[]]); return {{rows,n:rows.length}}"));
            sdk(&mut p).libraries.insert(id.into(), id.into());
        }
        measure_tests::keep(&format!("stop-{name}"), &p);
        let [first, second] = [1, 16].map(|threads| with_threads(threads, || run(&p).advance(24).unwrap_err()));
        println!("STOP {name}: {first}");
        assert!(first.contains(says), "{name}: {first}");
        assert_eq!(first, second, "{name}");
    }
}
/// Two libraries that need each other end with an error, and with the same one everywhere.
#[test]
fn libraries_that_need_each_other_say_so() {
    for [one, two] in [
        ["const b=useLibrary('two'); return {n:1}", "const a=useLibrary('one'); return {n:2}"],
        ["const b={valueOf:()=>useLibrary('two').n}; const n=b+1; return {n}", "const a={valueOf:()=>useLibrary('one').n}; const n=a+1; return {n}"],
    ] {
        let play = |threads: usize| {
            let mut p = crowd(24, 0, r#"return {onTick(c){c.state.n=useLibrary(+c.id.slice(5)%2?"one":"two").n}}"#);
            for (name, script) in [("one", one), ("two", two)] {
                p.scripts.insert(name.into(), script.into());
                sdk(&mut p).libraries.insert(name.into(), name.into());
            }
            with_threads(threads, || run(&p).advance(2).map(|_| ()).unwrap_err().to_string())
        };
        let first = play(1);
        assert!(first.contains("Maximum call stack") || first.contains("ran more than 50000 steps"), "{first}");
        assert_eq!([play(3), play(16)], [first.clone(), first]);
    }
}
/// A script may catch what stops it and go on, but nothing of that call counts.
#[test]
fn a_call_that_waits_for_a_library_leaves_nothing_behind() {
    for wait in ["while(true){}", "c.counter('lost');c.spawn('copy');return"] {
        let mut p = crowd(6, 9, &format!(r#"return {{onTick(c){{
            let t; try{{t=useLibrary("one")}}catch(e){{{wait}}}
            c.counter("made"); if(c.tick===2)c.spawn("copy"); c.state.n=t.rows.length
        }}}}"#));
        p.scripts.insert("one".into(), "const rows=Array.from({length:3000},(_,i)=>i*2); return {rows}".into());
        sdk(&mut p).libraries.insert("one".into(), "one".into());
        let play = |threads| {
            with_threads(threads, || {
                let mut r = run(&p);
                r.advance(4).unwrap();
                r.state.digest()
            })
        };
        let one = play(1);
        assert_eq!([play(3), play(16)], [one.clone(), one], "{wait}");
    }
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
fn behaviors_know_when_in_the_tick_an_action_began() {
    let read = "c.state.n=c.subtick?Math.round(c.subtick.fire*1000):-1;if(c.subtick)c.subtick.fire=0;";
    let mut p = crowd(6, 0, &format!("return {{onTick(c){{{read}}}}}"));
    for batch in [false, true] {
        if batch {
            p = crowd(6, 0, &format!("return {{onBatch(call,rows){{for(const c of rows){{{read}}}}}}}"));
            sdk(&mut p).behaviors.get_mut("motion").unwrap().batch = true;
        }
        for threads in [1, 3, 16] {
            with_threads(threads, || {
                let mut r = run(&p);
                for (control, seen) in [(json!({"fire":1.0,"subtick":{"fire":0.375}}), 375), (json!({}), -1)] {
                    r.control(control).unwrap();
                    r.step().unwrap();
                    let members = &r.state.play.as_ref().unwrap().sdk.as_ref().unwrap().members;
                    assert!(members.values().all(|m| m.bindings["move"].state["n"] == seen), "batch {batch}, {threads} threads: {seen}");
                }
            });
        }
    }
}

#[test]
fn a_refused_command_or_state_says_what_is_wrong() {
    let other = "c.query({tag:'other',limit:1}).rows[0].ref";
    let cases = [
        ("c.change(c.me,{tint:[1,0,0]});c.change(c.me,{opacity:1,tint:[0,1,0]})", r#"1 "change": conflicting_write unit-01.tint"#),
        ("c.change(c.me,{light:{intensity:1}});c.write(c.me,'Light',{intensity:2})", r#"1 "write": conflicting_write unit-01.light"#),
        ("c.write(c.me,'counter',{n:1});c.write(c.me,'counter',{n:2})", r#"1 "write": conflicting_write unit-01.data:counter"#),
        ("c.change(c.me,{velocity:[1,0,0]})", r#"0 "change": missing write capability for Body"#),
        ("c.change(c.me,{colour:1})", r#"0 "change": unknown property colour"#),
        ("c.change(c.me,3)", r#"0 "change": change expects an object"#),
        ("c.write(c.me,'Visual',{translation:[0,0,0]})", r#"0 "write": Transform.translation cannot be set via Some("Visual")"#),
        ("c.write(c.me,'Light',3)", r#"0 "write": Light patch must be an object"#),
        ("c.write(c.me,'none',{n:1})", r#"0 "write": missing write capability for none"#),
        ("c.write(c.me,'counter',{n:1.5})", r#"0 "write": unit-01.counter.n: expected integer within declared bounds"#),
        ("c.write(c.me,'counter',{m:{k:1}})", r#"0 "write": unit-01.counter.m: undeclared property"#),
        ("c.write(c.me,'counter',4)", r#"0 "write": object patch required"#),
        ("c.add(c.me,'counter',{n:1})", r#"0 "add": unit-01.counter cannot add in its current state"#),
        ("c.remove(c.me,'Visual')", r#"0 "remove": runtime add/remove is limited to declared data components"#),
        ("c.remove(c.me,'counter');c.enable(c.me,'counter')", r#"1 "enable": no such binding"#),
        ("c.enable(c.me,'move','no')", r#"0 "enable": invalid type: string "no", expected a boolean"#),
        ("c.enable(c.me,'nothing')", r#"0 "enable": no such binding"#),
        (&format!("c.change({other},{{tint:[1,1,1]}})"), r#"0 "change": no control over unit-02"#),
        (&format!("c.destroy({other});c.destroy({other})"), "duplicate retirement"),
        ("c.write(c.me,'counter',{n:1});c.remove(c.me,'counter')", r#"1 "remove": conflicting_write unit-01.data:counter"#),
        ("c.remove(c.me,'gone')", r#"0 "remove": unit-01.gone cannot remove in its current state"#),
        ("c.write(c.me,'gone',{n:1})", r#"0 "write": unit-01.gone cannot write in its current state"#),
        ("c.send(c.me,'none')", r#"0 "send": unknown event none"#),
        ("c.send(c.me,'hidden')", r#"0 "send": publish hidden not declared"#),
        ("c.emit('ping','x')", r#"0 "emit": ping: expected number within declared bounds"#),
        ("c.send(c.me,'text','x'.repeat(4096))", r#"0 "send": message payload exceeds 4096 bytes"#),
        ("c.send(c.me,'text','x')", r#"0 "send": missing_subscriber unit-01 for text"#),
        ("c.send(c.me,'ping',1,'other')", r#"0 "send": missing_subscriber unit-01 for ping"#),
        ("c.send({...c.me,generation:7},'ping',1)", "stale_reference unit-01"),
        ("c.enable(c.me,'move',false);c.send(c.me,'ping',1)", r#"1 "send": missing_subscriber unit-01 for ping"#),
        ("c.sendDown('ping',1)", r#"scene_graph_disabled: enable play.sdk.sceneGraph or sdk.version >= 2"#),
        ("for(let i=0;i<200;i++)c.emit('ping',i)", r#"102 "emit": message delivery budget exceeded"#),
        ("c.schedule('a b',1)", r#"0 "schedule": expected a stable key"#),
        ("c.schedule('a',-1)", r#"0 "schedule": invalid value: integer `-1`, expected u32"#),
        ("c.schedule('a',4e9)", r#"0 "schedule": timer outside allowed duration or data size"#),
        ("c.schedule('a',1,'x'.repeat(2047))", r#"0 "schedule": timer outside allowed duration or data size"#),
        ("c.schedule('a',1,'x'.repeat(2046))", "fine"),
        ("c.state.none=1", "unit-01/move.state.none: undeclared property"),
        ("c.state.n='x'", "unit-01/move.state.n: expected integer within declared bounds"),
        ("c.state.list=[1,[2]]", "unit-01/move.state.list[1]: expected number within declared bounds"),
        ("c.state.long='\\n'.repeat(8200)", "binding state exceeds 16 KiB"),
        ("c.state=null", "fine"),
        ("c.state=4", "unit-01/move.state: expected object"),
    ];
    for (script, says) in cases {
        // A release build takes several threads from 4 calls on.
        let mut p = crowd(4, 0, &format!("return {{onTick(c){{if(c.id==='unit-01'&&c.tick>1){{{script}}}}}}}"));
        let id = p.scene.entities.iter().position(|e| e.id == "unit-02").unwrap();
        p.scene.entities[id].tags = vec!["other".into()];
        p.game.budgets = serde_json::from_value(json!({"target": "web"})).unwrap();
        let spec = sdk(&mut p).behaviors.get_mut("motion").unwrap();
        spec.write.extend(["Visual", "Light", "counter", "gone"].map(String::from));
        spec.publish.insert("text".into());
        for (name, kind) in [("hidden", json!({"type":"null"})), ("text", json!({"type":"string","maxLength":100000}))] {
            sdk(&mut p).events.insert(name.into(), serde_json::from_value(kind).unwrap());
        }
        let gone = sdk(&mut p).components["counter"].clone();
        sdk(&mut p).components.insert("gone".into(), gone);
        let spec = sdk(&mut p).behaviors.get_mut("motion").unwrap();
        let more = json!({"type":"object","properties":{"list":{"type":"array","items":{"type":"number"}},"long":{"type":"string","maxLength":100000}}});
        spec.state.properties.extend(serde_json::from_value::<crate::sdk::Schema>(more).unwrap().properties);
        let end = same(&p, 3).0.err().unwrap_or("fine".into());
        assert!(end.ends_with(says), "{script}: {end}");
        // The tools look at every command as the script made it, so there all checks wait their turn.
        let mut r = run(&p);
        r.capture_profiles(|| 1.);
        assert_eq!(r.advance(3).err().unwrap_or("fine".into()), end, "{script}");
    }
}

/// Behaviors come, go on and off in the same tick in which others write to them.
#[test]
fn commands_checked_ahead_do_the_same_as_in_their_turn() {
    let mut p = crowd(6, 3, r#"return {onTick(c){
        const t=c.tick,i=Number(c.id.slice(5)),to=k=>c.ref("unit-0"+k)
        if(c.id.startsWith("copy")){c.emit("ping",t);if(t%7===0)c.destroy();return}
        c.schedule(t%3?"soon":"later",2+t%3,{t,list:[i]},t%5)
        if(t%4===2)c.cancel("later")
        if(t%6===4)c.remove(c.me,"counter")
        else if(t%6===5)c.add(c.me,"counter",{n:t})
        else if(t>6||t<4)c.write(c.me,"counter",{n:c.read(c.me,"counter").n+i})
        if(i===0&&t%4===1)c.send(to(1),"ping",t)
        if(i===1&&t%4===1)c.enable(c.me,"move",false)
        if(i===2){c.emit("ping",t);if(t%4===3)c.send(to(1),"ping",t,"move")}
        if(i===3&&t%5===0)try{const child=c.spawn("copy",{});c.send(child,"ping",t)}catch(e){c.state.starts++}
        if(i===0&&t%6===2)c.enable(c.me,"move",false)
        if(i===4){c.sendUp("ping",t);c.send("world","ping",t)}
        if(i===5)c.sendDown("ping",t,{maxDepth:1,tags:t%2?["blue"]:[]})
    },onMessage(c,m){c.state.n=(c.state.n*31+m.data+m.sequence)%9973},onTimer(c,t){c.state.n=(c.state.n*31+t.data.t+t.data.list[0])%9973}}"#);
    p.scripts.insert(p.game.rules.clone(), r#"return {step(f){
        if(f.tick%4===3)f.enable(f.ref("unit-01"),"move",true)
        if(f.tick%6===5)f.enable(f.ref("unit-00"),"move",true)
        return {}
    }}"#.into());
    sdk(&mut p).scene_graph = true;
    for e in &mut p.scene.entities {
        if ["unit-00", "unit-04"].contains(&e.id.as_str()) {
            e.parent = Some("unit-05".into());
        }
    }
    let play = |threads, tools: bool| {
        with_threads(threads, || {
            let mut r = run(&p);
            if tools {
                r.capture_profiles(|| 1.);
            }
            r.advance(60).unwrap();
            (r.state.digest(), serde_json::to_value(&r.events).unwrap())
        })
    };
    let in_turn = play(1, true);
    let count = |kind| in_turn.1.as_array().unwrap().iter().filter(|e| e["kind"] == kind).count();
    assert!(count("message.sent") > 300 && count("entity.spawn") > 5 && count("timer.cancelled") > 50);
    for threads in [1, 3, 16] {
        assert_eq!(play(threads, false), in_turn, "{threads} threads");
    }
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
