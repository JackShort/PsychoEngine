//! Exercise configuration transactions with real Wasm guest memory, both
//! kinds of private state and an unrelated component on a second guest.
use super::*;
use crate::{InputChange, Project, Run};
use config::Input;

fn meter(migrate: bool) -> Plugin {
    let mut spec = json!({"stateBytes":4,"systems":["prePhysics"],
        "channels":{"sum":{"maxBytes":4}},
        "components":{"Trace":{"fields":{"ticks":{"type":"u32"}}}}});
    let (imports, command) = if migrate {
        spec["onInputChange"] = json!("configure");
        spec["methods"] =
            json!({"configure":{"mode":"command","results":{"status":{"type":"u32"}}}});
        (
            r#"(import "psy_v2" "previous_config" (func $previous (param i32 i32 i32 i32 i32)(result i32)))
        (import "psy_v2" "result" (func $out (param i32 i32 i32 i32 i32)(result i32)))"#,
            format!(
                r#"
        local.get 0 i32.const {} i32.eq if
          i32.const 36 i32.const 1 i32.const 0 i32.const 0 i32.const 0 call $previous
          i32.const 1 i32.ne if unreachable end
          (i32.store (i32.const 128) (i32.add (i32.load (i32.const 128))
            (i32.mul (i32.const 10) (i32.load8_u (i32.const 36)))))
          (i32.store (i32.const 48) (i32.ne (i32.load8_u (i32.const 32)) (i32.const 8)))
          i32.const {} i32.const 48 i32.const 1 i32.const 0 i32.const 0 call $out drop
          i32.const 0 return
        end
        i32.const 36 i32.const 1 i32.const 0 i32.const 0 i32.const 0 call $previous
        if unreachable end"#,
                wire::key("configure"),
                wire::key("status")
            ),
        )
    } else {
        ("", String::new())
    };
    guest(
        &format!(
            r#"(module
    (import "psy_v2" "config" (func $read (param i32 i32 i32 i32 i32)(result i32)))
    (import "psy_v2" "publish" (func $pub (param i32 i32 i32 i32 i32)(result i32)))
    {imports}
    (memory (export "memory") 1)
    (func (export "state_ptr")(result i32)i32.const 128)
    (func (export "step")(param i32)(result i32)
      i32.const 32 i32.const 1 i32.const 0 i32.const 0 i32.const 0 call $read drop
      {command}
      i32.const 32 i32.load8_u i32.const 9 i32.eq if unreachable end
      (i32.store (i32.const 128) (i32.add (i32.load (i32.const 128)) (i32.load8_u (i32.const 32))))
      i32.const {} i32.const 128 i32.const 4 i32.const 0 i32.const 0 call $pub drop
      i32.const 0))"#,
            wire::key("sum")
        ),
        spec,
    )
}

fn example(migrate: bool) -> Project {
    let mut p = scenario(
        meter(migrate),
        json!({"meter":{"Trace":{"ticks":15}}}),
        "return {step(f){return {state:{last:f.tick}}}}",
    );
    let host = p.game.play.get_or_insert_with(crate::Play::default);
    host.plugins.insert("other".into(), accumulator());
    host.plugin_inputs.insert(
        "meter".into(),
        Input::new(&host.plugins["meter"], &[2], None).unwrap(),
    );
    p
}
fn update(p: &Project, amount: u8) -> Input {
    Input::new(&p.game.play.as_ref().unwrap().plugins["meter"], &[amount], None).unwrap()
}
fn request(r: &Run) -> InputChange {
    InputChange {
        id: "meter".into(),
        expected: r.plugin_input("meter").unwrap().digest.clone(),
    }
}
fn count(r: &Run) -> u32 {
    let data = &r.state.play.as_ref().unwrap().extensions.0["meter"].state.0;
    if data.is_empty() {
        0
    } else {
        u32::from_le_bytes(data.as_slice().try_into().unwrap())
    }
}
#[test]
fn input_transition_resets_or_migrates_just_one_guest_and_replays() {
    for migrate in [false, true] {
        let p = example(migrate);
        let mut r = run(&p);
        r.advance(120).unwrap();
        let before = r.recording();
        let other = r.state.play.as_ref().unwrap().extensions.0["other"].clone();
        let start = request(&r);
        let product = update(&p, 5);
        let applied = r
            .prepare_product("prior", "next", &start, product.clone())
            .unwrap();
        assert_eq!(r.recording(), before);
        assert_eq!(count(&r), 240);
        assert_eq!(applied.input(), &product);
        let step = r.commit_input(applied).unwrap();
        assert_eq!(step.tick, 120);
        let guest = &r.state.play.as_ref().unwrap().extensions;
        assert_eq!(guest.0["other"], other);
        assert_eq!(
            guest.component("meter", "sample", "Trace").unwrap()["ticks"],
            15
        );
        assert!(guest.0["meter"].channels.is_empty());
        let initial = if migrate { 260 } else { 0 };
        assert_eq!(count(&r), initial);
        r.advance(3).unwrap();
        assert_eq!(count(&r), initial + 15);
        let record = r.recording();
        assert_eq!(r.seek(119).unwrap(), 119);
        assert_eq!(count(&r), 238);
        assert_eq!(request(&r), start);
        assert_eq!(r.seek(123).unwrap(), 123);
        assert_eq!(r.recording(), record);
        r.restore(&record).unwrap();
        let mut restored = r.navigation_copy().unwrap();
        let mut invalid = before.clone();
        invalid.digest.clear();
        assert!(restored.restore_known(&invalid).is_err());
        assert_eq!(restored.recording(), record);
        restored.restore_known(&before).unwrap();
        assert_eq!(restored.recording(), before);
        let mut restarted = r.navigation_copy().unwrap();
        restarted
            .restart(r.state.seed.wrapping_add(1), r.initial.player)
            .unwrap();
        assert!(restarted.epochs().is_empty());
        assert_eq!(restarted.state.tick, 0);
        assert_eq!(request(&restarted), request(&r));
        restarted.advance(124).unwrap();
        assert_eq!(count(&restarted), 620);
        let mut next = p.clone();
        next.game
            .play
            .get_or_insert_with(crate::Play::default)
            .plugin_inputs
            .insert("meter".into(), product);
        let mut rebuilt = run(&p);
        rebuilt.trust_epoch(step, &run(&next)).unwrap();
        rebuilt.restore(&record).unwrap();
        assert_eq!(rebuilt.recording(), record);
        let back = r
            .prepare_product("next", "prior", &request(&r), update(&p, 2))
            .unwrap();
        r.commit_input(back).unwrap();
        r.advance(1).unwrap();
        assert_eq!(count(&r), if migrate { initial + 15 + 50 + 2 } else { 2 });
        assert_eq!(request(&r), start);
        r.restore(&r.recording()).unwrap();
    }
}
#[test]
fn input_transition_is_atomic_and_requires_an_explicit_fresh_digest() {
    let p = example(true);
    let mut r = run(&p);
    r.advance(4).unwrap();
    let baseline = r.recording();
    let expected = request(&r);
    for (candidate, why) in [
        (8, "rejected input"),
        (9, "preflight failed"),
        (2, "unchanged"),
    ] {
        let failure = r
            .prepare_product("a", "b", &expected, update(&p, candidate))
            .err()
            .unwrap();
        assert!(failure.contains(why), "{failure}");
        assert_eq!(r.recording(), baseline);
    }
    let mut stale = expected.clone();
    stale.expected = String::new();
    assert!(r.prepare_product("a", "b", &stale, update(&p, 3)).is_err());
    let mut bad = update(&p, 3);
    bad.data = "YQ==".into();
    assert!(r.prepare_product("a", "b", &expected, bad).is_err());
    let mut q = p.clone();
    q.game
        .play
        .get_or_insert_with(crate::Play::default)
        .plugin_inputs
        .insert("meter".into(), update(&p, 3));
    assert!(
        r.reload(&run(&q), "a", "b")
            .unwrap_err()
            .contains("compiled plugin input")
    );
    q.game.seed += 1;
    assert!(r.prepare_input(&run(&q), "a", "b", &expected).is_err());
    assert_eq!(r.recording(), baseline);
    let prepared = r
        .prepare_product("a", "b", &expected, update(&p, 3))
        .unwrap();
    r.advance(1).unwrap();
    let five = r.recording();
    assert!(r.commit_input(prepared).unwrap_err().contains("stale"));
    assert_eq!(r.recording(), five);
}
