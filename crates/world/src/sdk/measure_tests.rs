//! What a tick spends on calling scripts, split by step. Run in release:
//! `cargo test --release -p world --lib measure_script_calls -- --ignored --nocapture`.
//! `CALL_WORLD` is a world script to call beside the behaviors, for `CALL_KINDS=idle` on its own.
use super::*;
use std::{cell::RefCell, collections::BTreeMap, sync::OnceLock, time::Instant};

type Laps = (f64, BTreeMap<&'static str, f64>);
thread_local! { static LAPS:RefCell<Option<Laps>>=const { RefCell::new(None) }; }

fn now() -> f64 {
    static ZERO: OnceLock<Instant> = OnceLock::new();
    ZERO.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.
}
/// Adds the time since the lap before to `name`. Does nothing outside a measurement.
pub(in crate::sdk) fn lap(name: &'static str) {
    LAPS.with(|cell| {
        if let Some((last, laps)) = cell.borrow_mut().as_mut() {
            let at = now();
            *laps.entry(name).or_default() += at - *last;
            *last = at;
        }
    })
}
pub(in crate::sdk) fn vm(t: Option<ScriptTiming>) {
    LAPS.with(|cell| {
        if let (Some((_, laps)), Some(t)) = (cell.borrow_mut().as_mut(), t) {
            *laps.entry("vm: values in").or_default() += t.marshal_ms;
            *laps.entry("vm: script").or_default() += t.invoke_ms;
            *laps.entry("vm: values out").or_default() += t.detach_ms;
            *laps.entry("vm: enter").or_default() += t.enter_ms;
            *laps.entry("vm: leave").or_default() += t.leave_ms;
        }
    })
}

const KINDS: [(&str, &str); 9] = [
    ("idle", "return {}"),
    (
        "empty",
        "function tick(c){} return {onTick:tick,onBatch(x,rows){rows.forEach(tick)}}",
    ),
    (
        "read",
        "function tick(c){const t=c.read(c.me,'Transform'),b=c.read(c.me,'Body'),n=c.read(c.me,'counter');c.state.n=Math.floor(t.translation[1]+b.velocity[1]+n.n)} return {onTick:tick,onBatch(x,rows){rows.forEach(tick)}}",
    ),
    (
        "move",
        "function tick(c){const a=c.tick*.05+c.params.phase;c.write(c.me,'Body',{velocity:[Math.sin(a),0,Math.cos(a)]})} return {onTick:tick,onBatch(x,rows){rows.forEach(tick)}}",
    ),
    (
        "send",
        "function tick(c){c.send(c.me,'ping',c.tick)} return {onTick:tick,onBatch(x,rows){rows.forEach(tick)},onMessage(c,e){c.state.n=e.data}}",
    ),
    (
        "timer",
        "function tick(c){c.schedule('next',2,{n:c.tick});for(const t of c.due)c.state.n+=t.data.n} return {onTick:tick,onBatch(x,rows){rows.forEach(tick)}}",
    ),
    (
        "count",
        "function tick(c){c.write(c.me,'counter',{n:c.read(c.me,'counter').n+c.tick})} return {onTick:tick,onBatch(x,rows){rows.forEach(tick)}}",
    ),
    // The mean velocity of up to eight neighbors, as a flock would want it.
    (
        "neighbors",
        "function tick(c){
            const at=c.read(c.me,'Transform').translation;
            const near=c.query({near:at,radius:9,limit:8,columns:['Body']}).rows;
            let x=0,z=0;for(const r of near){const v=r.Body.velocity;x+=v[0];z+=v[2]}
            c.state.n=near.length;
            c.write(c.me,'Body',{velocity:[x/9+Math.sin(c.params.phase),0,z/9]});
        } return {onTick:tick,onBatch(x,rows){rows.forEach(tick)}}",
    ),
    // Queries, births and ends, so the list of actors changes from tick to tick.
    (
        "mixed",
        "function tick(c){
            const near=c.query({near:c.read(c.me,'Transform').translation,limit:4}).rows;
            c.state.n=near.reduce((n,r)=>(n*31+r.id.charCodeAt(r.id.length-1))%9973,c.state.n);
            if(c.id.startsWith('copy')){if(c.state.n%5===0)c.destroy()}
            else if((c.tick+Math.round(c.params.phase*10))%11===0)c.spawn('copy',{translation:[c.draw()*9,5,c.draw()*9]});
        } return {onTick:tick,onBatch(x,rows){rows.forEach(tick)}}",
    ),
];

fn scene(count: usize, kind: &str, batch: bool) -> Project {
    let script = KINDS.iter().find(|k| k.0 == kind).unwrap().1;
    let mut p = fixtures::example();
    p.game.terrain = Some(Terrain::default());
    let interval = if kind == "idle" { 1_000_000 } else { 1 };
    let spawn: &[&str] = if kind == "mixed" { &["copy"] } else { &[] };
    p.game.play = Some(serde_json::from_value(json!({"physics":{"gravity":[0,0,0]},"sdk":{"version":1,
        "components":{"counter":{"type":"object","properties":{"n":{"type":"integer","default":0}}}},
        "events":{"ping":{"type":"number"}},
        "behaviors":{"unit":{"script":"unit","batch":batch,"budget":2_000_000,"interval":interval,"read":["Transform","Body","counter"],"write":["counter","Body"],"subscribe":["ping"],"publish":["ping"],"spawn":spawn,
            "params":{"type":"object","properties":{"phase":{"type":"number","default":0},"speed":{"type":"number","default":2}}},
            "state":{"type":"object","properties":{"n":{"type":"integer","default":0},"mode":{"type":"string","default":"walk"}}}}}}})).unwrap());
    let mut entities = vec![
        json!({"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}}),
    ];
    let side = (count as f64).sqrt().ceil() as usize;
    for i in 0..count {
        entities.push(json!({"id":format!("unit-{i:04}"),"name":format!("Unit {i}"),"components":{
            "Transform":{"translation":[(i%side) as f64*4.,5.,(i/side) as f64*4.]},
            "Body":{"kind":"dynamic","shape":{"type":"sphere","radius":0.4},"terrain":false},
            "Driver":{"components":{"counter":{}},"bindings":{"main":{"module":"unit","params":{"phase":i as f64*0.1}}}}}}));
    }
    for i in 0..if kind == "mixed" { count } else { 0 } {
        entities.push(json!({"id":format!("copy-{i:04}"),"name":format!("Copy {i}"),"components":{
            "Driver":{"pool":"copy","components":{"counter":{}},"bindings":{"main":{"module":"unit"}}}}}));
    }
    p.scene = serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":entities}))
        .unwrap();
    p.scripts
        .insert(p.game.rules.clone(), std::env::var("CALL_WORLD").unwrap_or("return {step(f){return {}}}".into()));
    p.scripts.insert("unit".into(), script.into());
    p
}

/// `CALL_OUT` names a folder that gets a game and its digest after 24 ticks on 16 threads, or the
/// error that stops it, to run it in WebAssembly as well.
pub(super) fn keep(name: &str, p: &Project) {
    let Some(out) = std::env::var_os("CALL_OUT").map(std::path::PathBuf::from) else { return };
    let code = cook_rules(&crate::sdk::link(p, &p.scripts[&p.game.rules]).unwrap()).unwrap();
    let digest = crate::parallel::with_threads(16, || {
        let mut run = Run::new(p, &code, 21, 0).unwrap();
        run.advance(24).map_or_else(|e| e, |_| run.state.digest())
    });
    for (kind, bytes) in [("json", serde_json::to_vec(p).unwrap()), ("psbc", code), ("digest", digest.into_bytes())] {
        std::fs::write(out.join(format!("{name}.{kind}")), bytes).unwrap();
    }
}
/// Every kind of call ends in the same state on any number of threads, one behavior a call or many.
#[test]
fn calls_end_the_same_on_any_number_of_threads() {
    for (kind, _) in KINDS {
        for batch in [false, true] {
            let p = scene(40, kind, batch);
            let code =
                cook_rules(&crate::sdk::link(&p, &p.scripts[&p.game.rules]).unwrap()).unwrap();
            let end = |threads| {
                crate::parallel::with_threads(threads, || {
                    let mut run = Run::new(&p, &code, 21, 0).unwrap();
                    run.advance(24).unwrap();
                    let digest = run.state.digest();
                    if threads == 1 {
                        let saved = run.recording();
                        run.restore(&saved).unwrap();
                        assert_eq!(run.state.digest(), digest, "{kind} restored");
                    }
                    digest
                })
            };
            let digest = end(1);
            for threads in [3, 16] {
                assert_eq!(
                    end(threads),
                    digest,
                    "{kind} batch {batch} on {threads} threads"
                );
            }
            keep(&format!("{kind}-{}", if batch { "batch" } else { "single" }), &p);
        }
    }
}

/// The first query of a tick goes through all actors, the ones after it use an index.
#[test]
fn queries_answer_the_same_with_an_index() {
    let mut p = scene(150, "idle", false);
    p.scripts.insert(
        p.game.rules.clone(),
        "const at=[[0,5,0],[20.5,5,17],[-3,5,400],[22,5,22]],sizes=[0,4,Math.hypot(4,4),13.7,1e-12,5000];
        const more=[{},{limit:3},{limit:0},{layer:2},{has:['counter'],columns:['Transform','counter']},{min:[8,0,-1]},{max:[30,5,8]},{min:[8,5,8],max:[8,5,8]},
            {aggregate:{x:['Transform','translation',0]}}];
        return {step(c){
            const n=c.tick-1,near=at[n%4],radius=sizes[(n>>2)%6],rest=more[Math.floor(n/24)%9];
            const f=n<216?{near,radius,...rest}:n%2?{near,...rest}:rest;
            const [all,some]=[c.query(f),c.query(f)].map(r=>JSON.stringify(r));
            if(all!==some)throw new Error(JSON.stringify(f)+all+some);
            return {state:{found:(c.state?.found||0)+JSON.parse(all).count,most:Math.max(c.state?.most||0,JSON.parse(all).rows.length)}}
        }}"
            .into(),
    );
    let code = cook_rules(&crate::sdk::link(&p, &p.scripts[&p.game.rules]).unwrap()).unwrap();
    let mut run = Run::new(&p, &code, 21, 0).unwrap();
    run.capture_profiles(now);
    run.advance(270).unwrap();
    let calls = run.profiles().snapshot();
    let world = calls["rows"].as_array().unwrap().iter().find(|r| r["module"] == "world").unwrap();
    assert_eq!(world["queryVisits"], 270 * 2 * 150);
    let state = &run.state.play.as_ref().unwrap().state;
    assert!(state["found"].as_u64() > Some(1000) && state["most"] == 64, "{state}");
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}
/// What a busy PC disturbs least.
fn fastest(v: &[f64]) -> f64 {
    v.iter().copied().fold(f64::INFINITY, f64::min)
}

/// The whole tick and the scripts, as medians over `ticks` and of the fastest one, then the steps
/// of the scripts as medians.
fn measure(
    p: &Project,
    code: &[u8],
    ticks: u32,
    split: bool,
) -> ([f64; 2], [f64; 2], BTreeMap<&'static str, f64>, String) {
    let mut run = Run::new(p, code, 21, 0).unwrap();
    run.advance(20).unwrap();
    run.observe(Some(now));
    run.instrument(split);
    let (mut whole, mut scripts, mut laps) = (vec![], vec![], BTreeMap::<_, Vec<f64>>::new());
    for _ in 0..ticks {
        if split {
            LAPS.with(|c| *c.borrow_mut() = Some((now(), BTreeMap::new())));
        }
        run.step().unwrap();
        let t = run.timing_boundaries();
        whole.push(t[6] - t[0]);
        scripts.push(t[2] - t[1]);
        if let Some((_, all)) = LAPS.with(RefCell::take) {
            for (k, v) in all {
                laps.entry(k).or_default().push(v);
            }
        }
        if split {
            run.drain_metrics();
        }
    }
    run.observe(None);
    let laps = laps.into_iter().map(|(k, v)| (k, median(v))).collect();
    let both = |v: Vec<f64>| [fastest(&v), median(v)];
    (both(whole), both(scripts), laps, run.state.digest())
}

#[test]
#[ignore = "wall-clock measurement"]
fn measure_script_calls() {
    let list = |name: &str, all: &str| -> Vec<String> {
        std::env::var(name)
            .unwrap_or(all.into())
            .split(',')
            .map(str::to_owned)
            .collect()
    };
    for count in list("CALL_COUNTS", "10,100,1000") {
        let count: usize = count.parse().unwrap();
        let ticks = if count >= 1000 { 60 } else { 200 };
        for kind in list("CALL_KINDS", "idle,empty,read,move,send") {
            for batch in [false, true] {
                let p = scene(count, &kind, batch);
                let code =
                    cook_rules(&crate::sdk::link(&p, &p.scripts[&p.game.rules]).unwrap()).unwrap();
                let mut digest = None;
                for threads in list("CALL_THREADS", "1,16") {
                    crate::parallel::with_threads(threads.parse().unwrap(), || {
                        let (whole, scripts, _, end) = measure(&p, &code, ticks, false);
                        let (_, split_scripts, laps, split_end) = measure(&p, &code, ticks, true);
                        assert_eq!(end, split_end);
                        assert_eq!(digest.get_or_insert(end.clone()), &end);
                        let laps = laps
                            .iter()
                            .map(|(k, v)| format!("{k} {v:.3}"))
                            .collect::<Vec<_>>()
                            .join(" | ");
                        println!(
                            "CALLS {count} {kind} {} threads {threads}: tick {:.3} scripts {:.3}, fastest {:.3} and {:.3} (timed {:.3}) {laps} {}",
                            if batch { "batch" } else { "single" },
                            whole[1],
                            scripts[1],
                            whole[0],
                            scripts[0],
                            split_scripts[1],
                            &end[..12]
                        );
                    });
                }
            }
        }
    }
}

/// What another VM for the same script costs: `VM_PLAIN` is a unit that reads its neighbors, the
/// other one also uses a library with a table of 2,000 rows.
#[test]
#[ignore = "wall-clock measurement"]
fn measure_vms() {
    for table in [false, true] {
        let mut p = scene(200, "neighbors", false);
        if table {
            p.scripts.insert("rows".into(), "const rows=Array.from({length:2000},(_,i)=>({id:'row-'+i,at:[i,i*2,i*3],tags:['a','b']})); return {rows}".into());
            p.game.play.as_mut().unwrap().sdk.as_mut().unwrap().libraries.insert("rows".into(), "rows".into());
            let s = p.scripts.get_mut("unit").unwrap();
            *s = s.replace("const at=", "if(useLibrary('rows').rows.length!==2000)throw 1;const at=");
        }
        let code = cook_rules(&crate::sdk::link(&p, &p.scripts[&p.game.rules]).unwrap()).unwrap();
        let mut starts = vec![];
        for _ in 0..20 {
            let at = now();
            let mut rules = Rules::new(&code).unwrap();
            let made = now();
            rules.preflight().unwrap();
            starts.push([made - at, now() - made]);
        }
        let starts = [0, 1].map(|i| median(starts.iter().map(|s| s[i]).collect()));
        println!("VMS table {table}: code {} bytes, start {:.2} ms, first call {:.2} ms", code.len(), starts[0], starts[1]);
        for threads in [1, 16] {
            crate::parallel::with_threads(threads, || {
                let mut run = Run::new(&p, &code, 21, 0).unwrap();
                let mut ticks = vec![];
                for _ in 0..60 {
                    let at = now();
                    run.step().unwrap();
                    ticks.push(now() - at);
                }
                println!("  threads {threads}: tick 1 {:.2}, 2 {:.2}, median {:.2} ms, VM {}", ticks[0], ticks[1], median(ticks.clone()),
                    run.rules.memory_estimate().unwrap()["allocated"]);
            });
        }
    }
}

/// The memory of all VMs of a game, and what an endless loop does to the tick that has it.
#[test]
#[ignore = "wall-clock measurement"]
fn measure_crews() {
    for (count, batch) in [(10, false), (10, true), (1000, false), (1000, true)] {
        let p = scene(count, "neighbors", batch);
        let code = cook_rules(&crate::sdk::link(&p, &p.scripts[&p.game.rules]).unwrap()).unwrap();
        for threads in [1, 16] {
            crate::parallel::with_threads(threads, || {
                let mut run = Run::new(&p, &code, 21, 0).unwrap();
                let at = now();
                run.warm().unwrap();
                let warm = now() - at;
                let mut ticks = vec![];
                for _ in 0..60 {
                    let at = now();
                    run.step().unwrap();
                    ticks.push(now() - at);
                }
                let [vms, bytes] = run.rules.crew_memory();
                println!("CREW {count} batch {batch} threads {threads}: {vms} VMs, {:.1} MB, warm {warm:.1} ms, tick 1 {:.1}, median {:.1}", bytes as f64 / 1e6, ticks[0], median(ticks.clone()));
            });
        }
    }
    for budget in [50_000, 300_000, 2_000_000] {
        for library in [false, true] {
            for all in [false, true] {
                let mut p = scene(1000, "empty", false);
                let who = if all { "true" } else { "c.id==='unit-0500'" };
                p.scripts.insert("unit".into(), format!("return {{onTick(c){{if(c.tick>5&&{who})while(true){{}}}}}}"));
                let sdk = p.game.play.as_mut().unwrap().sdk.as_mut().unwrap();
                sdk.behaviors.get_mut("unit").unwrap().budget = budget;
                if library {
                    sdk.libraries.insert("rows".into(), "rows".into());
                    p.scripts.insert("rows".into(), "return {n:1}".into());
                }
                let code = cook_rules(&crate::sdk::link(&p, &p.scripts[&p.game.rules]).unwrap()).unwrap();
                let ends = [1, 16].map(|threads| {
                    crate::parallel::with_threads(threads, || {
                        let mut run = Run::new(&p, &code, 21, 0).unwrap();
                        run.advance(5).unwrap();
                        let at = now();
                        let e = run.step().unwrap_err();
                        (now() - at, e, run.state.digest())
                    })
                });
                assert_eq!((&ends[0].1, &ends[0].2), (&ends[1].1, &ends[1].2));
                println!("LOOP budget {budget} library {library} all {all}: 1 thread {:.1} ms, 16 threads {:.1} ms: {}", ends[0].0, ends[1].0, ends[0].1);
            }
        }
    }
}
