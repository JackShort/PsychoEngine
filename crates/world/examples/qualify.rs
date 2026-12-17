//! Generate a versioned cross-target reference with deterministic nontrivial orders.
//! cargo run --release -p world --features compiler,verification --example qualify
use serde_json::{Value, json};
use std::{fs, path::Path, time::Instant};
use world::{
    verification::{Reference, exercise, repetitions},
    *,
};

fn check(a: bool, why: &str) -> Result<()> {
    if a { Ok(()) } else { Err(why.into()) }
}
fn input() -> Vec<Command> {
    let mut cmds = vec![];
    let choices = [3, 0, 1, 2, 4, 5];
    for i in 0..40 {
        let t = if i == 0 { 3 } else { 100 + 228 * i };
        let k = mix(41 ^ i);
        let id = choices[i as usize % 6];
        let mut c = Command {
            id: format!("turn-{i}"),
            tick: t,
            groups: vec![id],
            ..Default::default()
        };
        c.action = match i % 7 {
            0 => {
                c.point = Some(if i == 0 {
                    Pos(-1000, 1700)
                } else {
                    Pos((k % 2700) as i32 - 1350, ((k >> 14) % 2700) as i32 - 1350)
                });
                Action::Move
            }
            1 | 2 => Action::Advance,
            3 => Action::Rally,
            4 => Action::Regroup,
            5 => Action::Hold,
            _ => {
                c.groups = vec![0, 3, 4];
                Action::Advance
            }
        };
        cmds.push(c)
    }
    cmds.push(Command {
        id: "foreign".into(),
        groups: vec![6],
        tick: 77,
        action: Action::Advance,
        ..Default::default()
    });
    cmds.push(Command {
        id: "held".into(),
        groups: vec![3],
        tick: 776,
        action: Action::Advance,
        ..Default::default()
    });
    cmds.sort_by_key(|c| c.tick);
    cmds
}
fn costs(policy: &mut impl OrderPolicy, label: &str, records: &mut Vec<Value>) -> Result<()> {
    let start = Instant::now();
    let now = || start.elapsed().as_secs_f64() * 1000.;
    for n in [1, 100, 200, 1000] {
        for batch in [false, true] {
            let warm = exercise(policy, n, batch, now)?;
            let mut measured = (0..21)
                .map(|_| exercise(policy, n, batch, now))
                .collect::<Result<Vec<_>>>()?;
            let raw = measured.clone();
            measured.sort_by(f64::total_cmp);
            let rounds = repetitions(n);
            records.push(json!({"repetitions":rounds,"callsPerSample":rounds*if batch{1}else{n},"decisionsPerSample":rounds*n,"runner":label,"actors":n,"batched":batch,"samplesMs":raw,"firstMs":warm,"p50":measured[10],"p95":measured[19]}));
        }
    }
    Ok(())
}
fn save(dir: &Path, name: &str, data: impl AsRef<[u8]>) -> Result<()> {
    fs::write(dir.join(name), data).map_err(|e| e.to_string())
}
const STOP: u32 = 776;
const LAST: u32 = 10_000;

fn percentile(values: &[f64], p: usize) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[(p * sorted.len()).div_ceil(100) - 1]
}

/// Rebuild a fresh hosted VM from a durable recording and resume the direct
/// oracle from the captured Rust state. Compare all suffixes, not just the end.
fn replay(
    p: &Project,
    code: &[u8],
    host: &Run,
    start: &State,
    save: &Recording,
    digests: &[String],
) -> Result<Value> {
    let mut direct = start.clone();
    let mut reference = Reference;
    let mut temp = Scratch::default();
    let mut fresh = Run::new(p, code, save.seed, save.seat)?;
    fresh.restore(save)?;
    let mut checked = 0;
    loop {
        let t = fresh.state.tick;
        if direct != fresh.state || direct.digest() != digests[t as usize] {
            return Err(format!("native suffix mismatch at {t} from {}", save.ticks));
        }
        checked += 1;
        if t == LAST {
            break;
        }
        let commands = host.inputs.get(&(t + 1)).map(Vec::as_slice).unwrap_or(&[]);
        let events = fresh.events.len();
        let receipts = fresh.receipts.len();
        let step = direct.step(commands, &host.nav, &mut reference, &mut temp)?;
        fresh.step()?;
        if step.receipts != fresh.receipts[receipts..]
            || fingerprint(&step.events) != fingerprint(&&fresh.events[events..])
        {
            return Err(format!(
                "native suffix effects mismatch at {} from {}",
                t + 1,
                save.ticks
            ));
        }
    }
    check(
        fresh.recording() == host.recording()
            && fresh.receipts == host.receipts
            && fingerprint(&fresh.events) == fingerprint(&host.events),
        "checkpoint terminal ledger mismatch",
    )?;
    Ok(
        json!({"from":save.ticks,"states":checked,"digest":fresh.state.digest(),"events":fresh.events.len(),"receipts":fresh.receipts.len()}),
    )
}

struct Reject;
impl OrderPolicy for Reject {
    fn decide(&mut self, _: &[Intent]) -> Result<Vec<Verdict>> {
        Err("controlled native rejection".into())
    }
}

/// Compare state and all externally observable effects, including pending
/// input suffixes. A paused retry cannot run the VM a second time.
fn guarded_fault(
    out: &Path,
    p: &Project,
    host: &Run,
    digests: &[String],
    name: &str,
    effect: &str,
    reason: &str,
) -> Result<Value> {
    let original = include_str!("../../../examples/four-banners/scripts/orders.psy");
    let source = format!(
        r#"const policy=(()=>{{
{original}
}})()
return {{orders(items){{
  const proposed=policy.orders(items)
  if(items[0].tick==={STOP}){{
    items[0].morale=1
    proposed[0].result="inactive"
    {effect}
  }}
  return proposed
}}}}"#
    );
    let code = cook_rules(&source)?;
    save(out, &format!("{name}.psbc"), &code)?;
    save(out, &format!("{name}.psy"), &source)?;
    let mut broken = Run::new(p, &code, host.initial.seed, host.initial.player)?;
    for cmd in host.inputs.values().flatten() {
        broken.enqueue(cmd.clone())?;
    }
    broken.advance(STOP - 1)?;
    let prior = broken.recording();
    let previous = broken.state.clone();
    let effects = fingerprint(&(&broken.receipts, &broken.events));
    check(
        prior.digest == digests[(STOP - 1) as usize],
        "fault precondition differs from reference",
    )?;
    let message = broken
        .step()
        .expect_err("injected failure did not stop the tick");
    check(
        message.contains(reason) && message.contains("776"),
        &format!("wrong {name} diagnostic: {message}"),
    )?;
    check(
        broken.paused_error.as_ref() == Some(&message) && broken.step().unwrap_err() == message,
        "paused retry changed diagnostic",
    )?;
    let verify = |run: &Run| {
        check(
            run.state == previous
                && run.horizon == STOP - 1
                && run.recording() == prior
                && fingerprint(&(&run.receipts, &run.events)) == effects,
            "incomplete tick escaped the state or effects barrier",
        )
    };
    verify(&broken)?;
    broken.seek(STOP - 1)?;
    verify(&broken)?;
    check(
        broken.step().unwrap_err() == message,
        "recreated VM failed differently",
    )?;
    verify(&broken)?;
    broken.restore(&prior)?;
    verify(&broken)?;
    check(
        broken.step().unwrap_err() == message,
        "restored VM failed differently",
    )?;
    verify(&broken)?;
    Ok(
        json!({"kind":name,"expected":reason,"error":message,"failedAt":STOP,"lastValid":prior.ticks,
      "digest":prior.digest,"effects":effects,"checkpoint":prior,"orders":previous.orders,
      "morale":previous.groups.iter().map(|g|g.morale).collect::<Vec<_>>(),
      "events":broken.events.len(),"receipts":broken.receipts.len(),"sameAfter":["pause","seek","restore"]}),
    )
}
fn main() -> Result<()> {
    let root = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "target/demo".into());
    let root = Path::new(&root);
    let dir =
        std::env::var_os("QUALIFICATION_DIR").unwrap_or_else(|| "target/qualification".into());
    let out = Path::new(&dir);
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    let load = |name: &str| fs::read(root.join(name)).map_err(|e| e.to_string());
    let code = load("orders.psbc")?;
    let mut p: Project = serde_json::from_slice(&load("world.json")?).map_err(|e| e.to_string())?;
    // Keep combatants active for a full ten thousand ticks in one fixture. The real release
    // seed plays to the last banner in a separate test, with the original scoring data.
    let battle = BattleSettings {
        point_cost: 120,
        contact_stress_interval: 1200,
        ..p.battle_settings()?
    };
    p.kits
        .insert("battle.companies".into(), json!({"parameters":battle}));
    p.game.tick_limit = 10000;
    let seed = p.game.seed;
    let mut oracle = Reference;
    let mut host = Run::new(&p, &code, seed, 0)?;
    let mut state = host.initial.clone();
    let mut temp = Scratch::default();
    let controls = input();
    for c in &controls {
        host.enqueue(c.clone())?;
    }
    let mut digests = vec![host.state.digest()];
    let checkpoints = [241, 3003, 7465];
    let mut saves = vec![];
    let mut starts = vec![(host.initial.clone(), host.recording())];
    let mut oracle_samples = vec![];
    let mut host_samples = vec![];
    for t in 1..=10000 {
        let commands = host.inputs.get(&t).map(Vec::as_slice).unwrap_or(&[]);
        let events = host.events.len();
        let receipts = host.receipts.len();
        let start = Instant::now();
        let step = state.step(commands, &host.nav, &mut oracle, &mut temp)?;
        oracle_samples.push(start.elapsed().as_secs_f64() * 1000.);
        let start = Instant::now();
        host.step()?;
        host_samples.push(start.elapsed().as_secs_f64() * 1000.);
        if state != host.state
            || step.receipts != host.receipts[receipts..]
            || fingerprint(&step.events) != fingerprint(&&host.events[events..])
        {
            return Err(format!("native policy mismatch at tick {t}"));
        }
        state.invariant()?;
        let counts = state.counts();
        check(
            counts.len() == 4
                && counts
                    .iter()
                    .all(|v| v["total"] == 50 && v["riders"] == 10 && v["crew"] == 4),
            "roster invariant",
        )?;
        digests.push(state.digest());
        if checkpoints.contains(&t) {
            saves.push(host.recording());
            starts.push((state.clone(), host.recording()))
        }
    }
    let end = host.recording();
    check(
        host.events
            .iter()
            .filter(|e| e.kind == "match.ended")
            .count()
            == 1,
        "match end count",
    )?;
    check(
        host.state.groups.iter().any(|g| g.morale < 100),
        "morale never changed",
    )?;
    check(
        host.receipts
            .iter()
            .any(|r| r.id == "foreign" && r.reason == "foreign"),
        "foreign order accepted",
    )?;
    let mut suffixes = vec![];
    for (state, save) in starts {
        suffixes.push(replay(&p, &code, &host, &state, &save, &digests)?)
    }
    let mut fork = host.branch(775)?;
    let held = controls.iter().find(|c| c.id == "held").unwrap();
    check(
        fork.state.digest() == digests[775],
        "branch changed before new action",
    )?;
    let mut direct = fork.state.clone();
    let mut alt_direct = direct.clone();
    let stop = direct
        .step(
            std::slice::from_ref(held),
            &host.nav,
            &mut Reject,
            &mut temp,
        )
        .err();
    check(
        stop.as_deref() == Some("controlled native rejection") && fork.state == direct,
        "native policy changed staged state",
    )?;
    direct.step(
        std::slice::from_ref(held),
        &host.nav,
        &mut oracle,
        &mut temp,
    )?;
    fork.enqueue(held.clone())?;
    fork.step()?;
    check(fork.state == direct, "native held replay mismatch")?;
    check(
        fork.state.digest() == digests[776],
        "held action did not replay",
    )?;
    let mut alt = host.branch(775)?;
    let changed = Command {
        id: "alternate".into(),
        action: Action::Regroup,
        ..held.clone()
    };
    alt_direct.step(
        std::slice::from_ref(&changed),
        &host.nav,
        &mut oracle,
        &mut temp,
    )?;
    alt.enqueue(changed)?;
    alt.step()?;
    check(alt.state == alt_direct, "native changed replay mismatch")?;
    check(
        alt.state.digest() != digests[776],
        "changed action did not branch",
    )?;
    let failures = [
        guarded_fault(
            out,
            &p,
            &host,
            &digests,
            "fault",
            "throw Error('controlled')",
            "controlled",
        )?,
        guarded_fault(
            out,
            &p,
            &host,
            &digests,
            "budget",
            "let n=0;for(let i=0;i<1000000;i++)n=(n+i)%104729;items[0].morale=n",
            "StepExceeded",
        )?,
    ];
    let mut bench = vec![];
    costs(&mut oracle, "rust", &mut bench)?;
    costs(&mut Rules::new(&code)?, "psychoscript-native", &mut bench)?;
    let summary = json!({"ticks":state.tick,"digest":end.digest,"outcome":state.result,"actions":host.receipts.len(),
        "members":state.units.len(),"events":host.events.len(),"checkpoints":checkpoints,"failureTick":776,
        "module":digest(&code),"referenceMs":oracle_samples.iter().sum::<f64>(),"scriptedMs":host_samples.iter().sum::<f64>(),"seed":seed,
        "referenceP95":percentile(&oracle_samples,95),"scriptedP95":percentile(&host_samples,95),
        "inputDigest":fingerprint(&controls),"effects":fingerprint(&(&host.receipts,&host.events)),
        "source":root.file_name().and_then(|v|v.to_str()),"suffixes":suffixes,"nativeAbort":stop,
        "fixtureOverrides":{"tickLimit":10000,"pointCost":battle.point_cost,"contactStressInterval":battle.contact_stress_interval}});
    let result = json!({"samples":{"rust":oracle_samples,"psychoscriptNative":host_samples},"failures":failures,"summary":summary,"digests":digests,"recording":end,"checkpoints":saves,"changedAt776":alt.state.digest(),
        "ledger":state,"receipts":host.receipts,"events":host.events,"benchmark":bench});
    save(out, "fixture.json", serde_json::to_vec(&p).unwrap())?;
    save(out, "orders.psbc", code)?;
    save(out, "native.json", serde_json::to_vec(&result).unwrap())?;
    println!("{summary}");
    Ok(())
}
