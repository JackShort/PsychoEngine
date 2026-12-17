use super::*;
use std::sync::atomic::{AtomicU32, Ordering};

fn increment() -> f64 {
    static CLOCK: AtomicU32 = AtomicU32::new(0);
    CLOCK.fetch_add(1, Ordering::Relaxed) as f64
}

#[test]
fn overflowing_an_identical_span_does_not_steal_an_ancestor() {
    let p = build(
        r#"return {step(c){
        function nested(depth){
            if(depth===0)return c.draw("roll")
            return c.span("same",()=>nested(depth-1))
        }
        c.state.draw=nested(14)
        c.gauge("distance",3,"m")
        c.gauge("distance",4,"ft")
        c.counter("distance",5,"m")
        return {}
    }}"#,
        "return {onBatch(c,rows){c.span('same',()=>rows[0].span('same',()=>{}))}}",
        true,
    );
    let mut observed = run(&p);
    let mut plain = run(&p);
    observed.capture_profiles(increment);
    observed.advance(1).unwrap();
    plain.advance(1).unwrap();
    assert_eq!(plain.recording(), observed.recording());
    let view = observed.profiles().metrics(0, 100);
    assert_eq!(view["dropped"], 6);
    let marks = view["rows"].as_array().unwrap();
    let world = marks
        .iter()
        .filter(|r| r["owner"] == "world")
        .collect::<Vec<_>>();
    assert_eq!(world.len(), 14);
    for i in 1..=12 {
        let span = world.iter().find(|r| r["id"] == i).unwrap();
        assert_eq!(span["parent"], i - 1);
        assert_eq!(span["depth"], i - 1);
        let child = world
            .iter()
            .find(|r| r["parent"] == i && r["kind"] == "span");
        let nested = child.map_or(0., |r| r["value"].as_f64().unwrap());
        assert_eq!(span["value"], span["selfMs"].as_f64().unwrap() + nested);
    }
    assert_eq!(world.last().unwrap()["value"], 3.);
    let actor = marks.iter().find(|r| r["owner"] == "a/move").unwrap();
    assert_eq!(actor["parent"], 1);
    assert_eq!(actor["shared"], false);
    observed.clear_profiles();
    assert_eq!(observed.profiles().ticks().len(), 0);
    observed.advance(2).unwrap();
    plain.advance(2).unwrap();
    assert_eq!(observed.profiles().markers().len(), 0);
    assert_eq!(plain.recording(), observed.recording());
}

#[test]
fn rings_expire_independently_and_keep_call_ids_after_drain() {
    let p = build(
        r#"return {step(c){
        for(let i=0;i<100;i++)c.counter("units")
        return {}
    }}"#,
        "return {onBatch(){}}",
        true,
    );
    let mut observed = run(&p);
    observed.capture_profiles(increment);
    observed.advance(45).unwrap();
    let view = observed.profiles().metrics(0, 1);
    assert_eq!(view["expired"], 45 * 102 - 4096);
    assert_eq!(view["stored"], 4096);
    assert_eq!(view["dropped"], 0);
    let before = observed.profiles().markers().last().unwrap()["call"]
        .as_u64()
        .unwrap();
    observed.drain_metrics();
    observed.advance(1).unwrap();
    assert_eq!(
        observed.profiles().markers().next().unwrap()["call"],
        before + 1
    );
    assert_eq!(observed.profiles().ticks().len(), 46);
    let mut profile = sdk::Profiler::default();
    for i in 1..=4100 {
        observed.state.tick = i;
        profile.finish_tick(&observed.state, 0., false, [0.; 7]);
    }
    assert_eq!(profile.ticks().len(), 4096);
    assert_eq!(profile.ticks().next().unwrap().0, 5);
}

#[test]
fn ordinary_and_live_marker_runs_do_not_walk_the_vm_heap() {
    use std::cell::Cell;
    struct CountReads<'a> {
        reads: Cell<usize>,
        rules: &'a mut Rules,
    }
    impl OrderPolicy for CountReads<'_> {
        fn decide(&mut self, items: &[Intent]) -> Result<Vec<Verdict>> {
            self.rules.decide(items)
        }
        fn retained(&self) -> usize {
            self.reads.set(self.reads.get() + 1);
            self.rules.retained()
        }
        fn bounded(&mut self, view: &serde_json::Value, budget: u32) -> Result<serde_json::Value> {
            self.rules.bounded(view, budget)
        }
    }
    let p = build(
        "return {step(c){c.counter('sample');return {}}}",
        "return {onBatch(){}}",
        true,
    );
    let mut live = run(&p);
    let mut policy = CountReads {
        reads: Cell::new(0),
        rules: &mut live.rules,
    };
    let mut scratch = Scratch::default();
    live.state
        .step(&[], &live.nav, &mut policy, &mut scratch)
        .unwrap();
    assert_eq!(policy.reads.get(), 0);
    scratch.clock = Some(increment);
    scratch.profile.metrics.enabled = true;
    live.state
        .step(&[], &live.nav, &mut policy, &mut scratch)
        .unwrap();
    assert_eq!(policy.reads.get(), 0);
    assert!(scratch.profile.markers().any(|r| r["kind"] == "counter"));
    scratch.profile.capture = true;
    live.state
        .step(&[], &live.nav, &mut policy, &mut scratch)
        .unwrap();
    assert_eq!(policy.reads.get(), 4); // Two dispatches, before and after each.
    let estimate = policy.rules.memory_estimate().unwrap();
    assert!(estimate["allocated"].as_u64().unwrap() > 0);
    assert_eq!(estimate["retained"], policy.rules.heap_bytes());
    let total: u64 = estimate["categories"]
        .as_object()
        .unwrap()
        .values()
        .map(|v| v.as_u64().unwrap())
        .sum();
    assert_eq!(estimate["allocated"], total);
}
