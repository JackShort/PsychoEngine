//! What a tick spends on calling scripts, split by step. Run in release:
//! `cargo test --release -p world --lib measure_script_calls -- --ignored --nocapture`.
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

const KINDS: [(&str, &str); 6] = [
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
        .insert(p.game.rules.clone(), "return {step(f){return {}}}".into());
    p.scripts.insert("unit".into(), script.into());
    p
}

/// Every kind of call ends in the same state on any number of threads, one behavior a call or many.
/// `CALL_OUT` names a folder that gets the games and their digests, to run them in WebAssembly as well.
#[test]
fn calls_end_the_same_on_any_number_of_threads() {
    let out = std::env::var_os("CALL_OUT").map(std::path::PathBuf::from);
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
            if let Some(out) = &out {
                let name = format!("{kind}-{}", if batch { "batch" } else { "single" });
                std::fs::write(
                    out.join(format!("{name}.json")),
                    serde_json::to_vec(&p).unwrap(),
                )
                .unwrap();
                std::fs::write(out.join(format!("{name}.psbc")), &code).unwrap();
                std::fs::write(out.join(format!("{name}.digest")), digest).unwrap();
            }
        }
    }
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// Medians over `ticks` of the whole tick and of the scripts, then the steps of the scripts as means.
fn measure(
    p: &Project,
    code: &[u8],
    ticks: u32,
    split: bool,
) -> (f64, f64, BTreeMap<&'static str, f64>, String) {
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
    (median(whole), median(scripts), laps, run.state.digest())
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
        let ticks = if count >= 1000 { 20 } else { 200 };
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
                            "CALLS {count} {kind} {} threads {threads}: tick {whole:.3} scripts {scripts:.3} (timed {split_scripts:.3}) {laps} {}",
                            if batch { "batch" } else { "single" },
                            &end[..12]
                        );
                    });
                }
            }
        }
    }
}
