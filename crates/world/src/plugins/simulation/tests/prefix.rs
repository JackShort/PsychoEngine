use super::*;

const OWNER: u32 = key("sample");
const TABLE: u32 = key("Table");
const FIELD: u32 = key("points");
const TAG: u32 = wire::RANGE_VEC3 << 24;

fn code(args: [u32; 5], check: &str) -> String {
    let [owner, table, field, ptr, packed] = args;
    format!(
        r#"(module
     (import "psy_v2" "set_prefix" (func $replace (param i32 i32 i32 i32 i32)(result i32)))
     (import "psy_v2" "get_range" (func $read (param i32 i32 i32 i32 i32)(result i32)))
     (memory (export "memory") 1)
     (func (export "step") (param i32)(result i32)
       (f32.store (i32.const 16) (f32.const 7))
       (f32.store (i32.const 20) (f32.const 11))
       (f32.store (i32.const 24) (f32.const -4))
       i32.const {owner} i32.const {table} i32.const {field} i32.const {ptr} i32.const {packed}
       call $replace i32.const 1 i32.ne if unreachable end
       {check}
       i32.const 0))"#
    )
}
fn declaration() -> Value {
    json!({"systems":["prePhysics"],"components":{"Table":{"fields":{
        "points":{"type":"vec3","count":3,"default":[[1,2,3],[4,5,6],[7,8,9]]},
        "value":{"type":"vec3"}
    }}}})
}
fn test(guest: &Plugin) -> Result<Value> {
    guest.test_simulation(
        "meter",
        &json!({"entities":[{"id":"sample","components":{"Table":{}}},{"id":"other"}]}),
    )
}

#[test]
fn transfer_omits_only_synthesized_bytes_and_staged_read_observes_zeros() {
    let read = format!(
        r#"
        i32.const {OWNER} i32.const {TABLE} i32.const {FIELD} i32.const 64 i32.const {all}
        call $read i32.const 1 i32.ne if unreachable end
        i32.const 72 f32.load f32.const -4 f32.ne if unreachable end
        i32.const 76 i32.load i32.const 96 i32.load i32.or if unreachable end"#,
        all = TAG | 3
    );
    let plugin = guest(
        &code([OWNER, TABLE, FIELD, 16, TAG | 1], &read),
        declaration(),
    );
    let r = test(&plugin).unwrap();
    let cost = &r["hooks"][0]["prePhysics"];
    assert_eq!(cost["transferBytes"], 12 + 36);
    assert_eq!(cost["zeroFillBytes"], 24);
    assert_eq!(cost["hostCalls"], 2);
    assert_eq!(cost["outputs"], 1);
    assert_eq!(
        r["entities"]["sample"]["components"]["Table"]["points"],
        json!([[7., 11., -4.], [0., 0., 0.], [0., 0., 0.]])
    );
    let clear = guest(
        &code([OWNER, TABLE, FIELD, u32::MAX, TAG], ""),
        declaration(),
    );
    let r = test(&clear).unwrap();
    let cost = &r["hooks"][0]["prePhysics"];
    assert_eq!(cost["transferBytes"], 0);
    assert_eq!(cost["zeroFillBytes"], 36);
    assert_eq!(
        r["entities"]["sample"]["components"]["Table"]["points"],
        json!([[0., 0., 0.], [0., 0., 0.], [0., 0., 0.]])
    );
    let full = guest(&code([OWNER, TABLE, FIELD, 16, TAG | 3], ""), declaration());
    let r = test(&full).unwrap();
    let cost = &r["hooks"][0]["prePhysics"];
    assert_eq!(cost["transferBytes"], 36);
    assert!(cost.get("zeroFillBytes").is_none());
}
#[test]
fn wrong_fields_addresses_and_missing_ownership_are_rejected() {
    for (args, message) in [
        ([OWNER, TABLE, FIELD, 16, TAG | 4], "outside 3"),
        ([OWNER, TABLE, FIELD, 16, TAG | (1 << 12)], "zero start"),
        (
            [OWNER, TABLE, FIELD, 16, wire::RANGE_VEC2 << 24],
            "element type",
        ),
        ([OWNER, TABLE, key("value"), 16, TAG | 1], "array field"),
        (
            [OWNER, TABLE, FIELD, 65528, TAG | 1],
            "outside linear memory",
        ),
        ([key("other"), TABLE, FIELD, 16, TAG], "missing Table"),
        ([key("absent"), TABLE, FIELD, 16, TAG], "unknown entity"),
    ] {
        let err = test(&guest(&code(args, ""), declaration())).unwrap_err();
        assert!(err.contains(message), "{err}");
    }
    let src = code([OWNER, TABLE, FIELD, 16, TAG | 1], "");
    let m = manifest(&src, declaration());
    let mut denied = m.capabilities.clone();
    denied.remove("components.write");
    assert!(
        Plugin::from_wat(m, denied, &src)
            .unwrap_err()
            .contains("denied")
    );
}
#[test]
fn prefix_matches_explicit_zero_words_across_types() {
    let ids = schema::Symbols::from([(OWNER, "sample".to_string())]);
    for (kind, element) in [
        ("f32", json!(-4.5)),
        ("i32", json!(-3)),
        ("u32", json!(u32::MAX)),
        ("entity", json!("sample")),
        ("bool", json!(true)),
        ("vec2", json!([1, 2])),
        ("vec3", json!([3, 4, 5])),
        ("vec4", json!([1, -2, 4, 1])),
    ] {
        let field: Field = serde_json::from_value(json!({"type":kind,"count":3})).unwrap();
        let all = field
            .encode(&json!([element, element, element]), Some(&ids))
            .unwrap();
        for n in 0..=3 {
            let prefix = &all[..n * field.kind.width()];
            let mut padded = prefix.to_vec();
            padded.resize(field.words(), 0);
            assert_eq!(
                field.decode_prefix(prefix, &ids).unwrap(),
                field.decode(&padded, &ids).unwrap()
            );
            if n != 3 {
                assert!(field.decode(prefix, &ids).is_err());
            }
        }
    }
    for (spec, element) in [
        (json!({"type":"quat","count":2}), json!([0, 0, 0, 1])),
        (json!({"type":"i32","count":2,"min":1}), json!(1)),
        (
            json!({"type":"vec3","count":2,"max":-1}),
            json!([-1, -1, -1]),
        ),
    ] {
        let field: Field = serde_json::from_value(spec).unwrap();
        let all = field
            .encode(&json!([element, element]), Some(&ids))
            .unwrap();
        assert_eq!(
            field.decode_prefix(&all, &ids).unwrap(),
            field.decode(&all, &ids).unwrap()
        );
        for prefix in [&[][..], &all[..field.kind.width()]] {
            assert!(
                field
                    .decode_prefix(prefix, &ids)
                    .unwrap_err()
                    .contains("cannot zero the tail")
            );
        }
    }
    for (kind, invalid) in [("f32", f32::NAN.to_bits()), ("entity", 123), ("bool", 2)] {
        let field: Field = serde_json::from_value(json!({"type":kind,"count":2})).unwrap();
        assert!(field.decode_prefix(&[invalid], &ids).is_err());
    }
}
#[test]
fn bad_post_hook_discards_the_whole_tick() {
    let mut spec = declaration();
    spec["systems"] = json!(["prePhysics", "postPhysics"]);
    let reject = format!(
        r#"local.get 0 i32.const 2 i32.eq if
        i32.const {OWNER} i32.const {TABLE} i32.const {FIELD} i32.const 16 i32.const {bad}
        call $replace drop end"#,
        bad = TAG | 4
    );
    let plugin = guest(&code([OWNER, TABLE, FIELD, 16, TAG | 1], &reject), spec);
    let mut r = run(&scenario(
        plugin,
        json!({"meter":{"Table":{}}}),
        "return {step(f){f.state.attempt=true}}",
    ));
    let before = r.recording();
    let message = r.step().unwrap_err();
    assert!(
        message.contains("PostPhysics") && message.contains("outside 3"),
        "{message}"
    );
    assert_eq!(r.recording(), before);
}
#[test]
fn repeated_clears_cannot_bypass_expansion_limit() {
    let probe = |n| {
        let code = format!(
            r#"(module
            (import "psy_v2" "set_prefix" (func $p (param i32 i32 i32 i32 i32)(result i32)))
            (memory (export "memory") 1)
            (func (export "step") (param i32)(result i32)(local $i i32)
              loop $again
                i32.const {OWNER} i32.const {TABLE} i32.const {FIELD} i32.const -1 i32.const {tag}
                call $p drop local.get $i i32.const 1 i32.add local.tee $i i32.const {n} i32.lt_u br_if $again
              end i32.const 0))"#,
            tag = wire::RANGE_BOOL << 24
        );
        let mut m = manifest(
            &code,
            json!({"systems":["prePhysics"],"components":{"Table":{"fields":{"points":{"type":"bool","count":1024}}}}}),
        );
        m.limits.host_calls = 1025;
        m.limits.outputs = 1025;
        test(&Plugin::from_wat(m.clone(), m.capabilities, &code).unwrap())
    };
    let r = probe(1024).unwrap();
    assert_eq!(
        r["hooks"][0]["prePhysics"]["zeroFillBytes"],
        4 * 1024 * 1024
    );
    // Repeated clears beyond 4 MiB succeed and report exact zeroFillBytes.
    let r2 = probe(1025).unwrap();
    assert_eq!(
        r2["hooks"][0]["prePhysics"]["zeroFillBytes"],
        1025 * 4096
    );
}
#[test]
fn query_cannot_clear_a_field_and_cost_is_component_exchange() {
    let src = code([OWNER, TABLE, FIELD, 16, TAG | 1], "");
    let mut spec = declaration();
    spec["methods"] = json!({"peek":{}});
    let plugin = guest(&src, spec);
    let err = plugin
        .test_simulation(
            "meter",
            &json!({
                "entities":[{"id":"sample","components":{"Table":{}}}],
                "calls":[{"tick":1,"method":"peek"}]
            }),
        )
        .unwrap_err();
    assert!(err.contains("read-only query"), "{err}");
    fn now() -> f64 {
        use std::sync::atomic::{AtomicU32, Ordering};
        static T: AtomicU32 = AtomicU32::new(0);
        T.fetch_add(1, Ordering::Relaxed) as f64
    }
    let project = scenario(plugin, json!({"meter":{"Table":{}}}), "return {step(){}}");
    let mut plain = run(&project);
    let mut timed = run(&project);
    timed.capture_profiles(now);
    plain.advance(3).unwrap();
    timed.advance(3).unwrap();
    assert_eq!(plain.recording(), timed.recording());
    let mut count = 0;
    for row in timed
        .profiles()
        .markers()
        .filter(|r| r["module"] == "meter")
    {
        let c = &row["costs"];
        assert_eq!(c["zeroFillBytes"], 24);
        assert_eq!(c["transferBytes"], 12);
        assert_eq!(c["time"]["exchangeMs"], 1.);
        assert_eq!(c["time"]["otherHostMs"], 0.);
        count += 1;
    }
    assert_eq!(count, 3);
}
