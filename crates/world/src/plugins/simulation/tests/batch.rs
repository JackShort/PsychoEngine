use super::*;

const OWNER: u32 = wire::key("sample");
const EMPTY: u32 = wire::key("empty");
const SLOT: u32 = wire::key("Table");
const HITS: u32 = wire::key("hits");
const COUNT: u32 = wire::key("count");
const FIRST: u32 = (wire::RANGE_VEC3 << 24) | 1;

fn probe(
    rows: &[[u32; 6]],
    args: [u32; 5],
    repeat: u32,
    expected: u32,
    checks: &str,
) -> Result<Value> {
    let [src, n, c, d, e] = args;
    let bytes = rows
        .iter()
        .flatten()
        .flat_map(|v| v.to_le_bytes())
        .map(|v| format!("\\{v:02x}"))
        .collect::<String>();
    let src = format!(
        r#"(module
      (import "psy_v2" "set" (func $set (param i32 i32 i32 i32 i32) (result i32)))
      (import "psy_v2" "get_batch" (func $read (param i32 i32 i32 i32 i32) (result i32)))
      (memory (export "memory") 1)
      (data (i32.const 0) "{bytes}")
      (func (export "step") (param i32) (result i32) (local $i i32)
        (i32.store (i32.const 1024) (i32.const 11))
        i32.const {OWNER} i32.const {SLOT} i32.const {COUNT} i32.const 1024 i32.const 1 call $set drop
        (i32.store (i32.const 1024) (i32.const 23))
        i32.const {OWNER} i32.const {SLOT} i32.const {COUNT} i32.const 1024 i32.const 1 call $set drop
        (i32.store (i32.const 2048) (i32.const 42))
        (loop $again
          i32.const {src} i32.const {n} i32.const {c} i32.const {d} i32.const {e} call $read
          i32.const {expected} i32.ne if unreachable end
          local.get $i i32.const 1 i32.add local.tee $i i32.const {repeat} i32.lt_u br_if $again)
        {checks}
        i32.const 0))"#
    );
    let plug = guest(
        &src,
        json!({"systems":["prePhysics"],"components":{"Table":{"fields":{
            "hits":{"type":"vec3","count":2},"count":{"type":"u32"},"log":{"type":"u32","count":1024}
        }}}}),
    );
    plug.test_simulation(
        "meter",
        &json!({"entities":[
          {"id":"sample","components":{"Table":{"hits":[[7,11,3],[8,12,4]]}}},
          {"id":"other","components":{"Table":{"count":13}}},
          {"id":"empty"}
        ]}),
    )
}

#[test]
fn mixed_reads_keep_order_presence_and_staged_visibility() {
    let rows = [
        [OWNER, SLOT, HITS, 1032, 3, FIRST | (1 << 12)],
        [EMPTY, SLOT, COUNT, 2048, 1, 0],
        [wire::key("other"), SLOT, COUNT, 1024, 1, 0],
        [
            OWNER,
            SLOT,
            HITS,
            u32::MAX,
            0,
            (wire::RANGE_VEC3 << 24) | (2 << 12),
        ],
        [OWNER, SLOT, COUNT, 1028, 1, 0],
        [OWNER, SLOT, HITS, 1044, 6, 0],
    ];
    let r = probe(
        &rows,
        [0, 6, 0, 0, 0],
        1,
        0b111101,
        r#"
        i32.const 2048 i32.load i32.const 42 i32.ne if unreachable end
        i32.const 1024 i32.load i32.const 13 i32.ne if unreachable end
        i32.const 1028 i32.load i32.const 23 i32.ne if unreachable end
        i32.const 1032 f32.load f32.const 8 f32.ne if unreachable end
        i32.const 1040 f32.load f32.const 4 f32.ne if unreachable end
        i32.const 1044 f32.load f32.const 7 f32.ne if unreachable end
        i32.const 1064 f32.load f32.const 4 f32.ne if unreachable end
    "#,
    )
    .unwrap();
    assert_eq!(r["entities"]["sample"]["components"]["Table"]["count"], 23);
    let cost = &r["hooks"][0]["prePhysics"];
    assert_eq!(cost["transferBytes"], 2 * 4 + 6 * 24 + (3 + 1 + 1 + 6) * 4);
    assert_eq!(cost["hostCalls"], 3);
}
#[test]
fn empty_and_full_width_masks() {
    probe(&[], [u32::MAX, 0, 0, 0, 0], 1, 0, "").unwrap();
    let rows: [[_; 6]; 32] =
        std::array::from_fn(|i| [OWNER, SLOT, COUNT, 4096 + 4 * i as u32, 1, 0]);
    probe(&rows, [0, 32, 0, 0, 0], 1, u32::MAX, "").unwrap();
}

#[test]
fn rejects_aliasing_malformed_and_oversized_rows() {
    let first = [OWNER, SLOT, COUNT, 4096, 1, 0];
    for (row, err) in [
        ([EMPTY, SLOT, COUNT, 4097, 1, 0], "overlaps"),
        ([OWNER, SLOT, HITS, 4088, 3, FIRST], "overlaps"),
        ([EMPTY, SLOT, COUNT, 47, 1, 0], "overlaps"),
        ([OWNER, SLOT, COUNT, 0, 1, 0], "overlaps"),
        (
            [OWNER, SLOT, HITS, 65528, 3, FIRST],
            "outside linear memory",
        ),
        ([EMPTY, SLOT, COUNT, 65534, 1, 0], "outside linear memory"),
        ([OWNER, SLOT, HITS, 4100, 2, FIRST], "expected 3 words"),
        ([EMPTY, SLOT, COUNT, 4100, 2, 0], "expected 1 words"),
        ([OWNER, SLOT, HITS, 4100, 3, FIRST | (2 << 12)], "outside 2"),
        (
            [OWNER, SLOT, HITS, 4100, 3, (wire::RANGE_F32 << 24) | 1],
            "element type",
        ),
        ([0, SLOT, HITS, 4100, 3, FIRST], "unknown entity"),
    ] {
        let msg = probe(&[first, row], [0, 2, 0, 0, 0], 1, 3, "").unwrap_err();
        assert!(msg.contains(err), "{msg}");
    }
    for args in [
        [0, 33, 0, 0, 0],
        [0, 0, 1, 0, 0],
        [0, 1, 0, 1, 0],
        [0, 1, 0, 0, 1],
    ] {
        assert!(
            probe(&[first], args, 1, 0, "")
                .unwrap_err()
                .contains("reserved")
        );
    }
    assert!(
        probe(&[], [65513, 1, 0, 0, 0], 1, 0, "")
            .unwrap_err()
            .contains("outside linear memory")
    );
}

#[test]
fn batch_cannot_bypass_the_aggregate_transfer_limit() {
    // Large batched transfers (> 4 MiB) are no longer artificially capped.
    let rows: [[_; 6]; 8] = std::array::from_fn(|i| {
        [
            OWNER,
            SLOT,
            wire::key("log"),
            4096 + 4096 * i as u32,
            1024,
            0,
        ]
    });
    let report = probe(&rows, [0, 8, 0, 0, 0], 128, 255, "").unwrap();
    assert!(report["hooks"][0]["prePhysics"]["transferBytes"].as_u64().unwrap() > 4 * 1024 * 1024);
}
#[test]
fn profiler_counts_batched_reads_as_component_exchange() {
    fn clock() -> f64 {
        use std::sync::atomic::{AtomicU32, Ordering};
        static TIME: AtomicU32 = AtomicU32::new(0);
        f64::from(TIME.fetch_add(1, Ordering::Relaxed))
    }
    let row = [OWNER, SLOT, COUNT, 512, 1, 0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .map(|v| format!("\\{v:02x}"))
        .collect::<String>();
    let code = format!(
        r#"(module
        (import "psy_v2" "get_batch" (func $read (param i32 i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (data (i32.const 0) "{row}")
        (func (export "step") (param i32) (result i32)
            i32.const 0 i32.const 1 i32.const 0 i32.const 0 i32.const 0 call $read
            i32.const 1 i32.ne if unreachable end
            i32.const 512 i32.load i32.const 17 i32.ne if unreachable end
            i32.const 0))"#
    );
    let plug = guest(
        &code,
        json!({"systems":["prePhysics"],"components":{"Table":{"fields":{"count":{"type":"u32"}}}}}),
    );
    let project = scenario(
        plug,
        json!({"meter":{"Table":{"count":17}}}),
        "return {step(f){return {state:{t:f.tick}}}}",
    );
    let mut plain = run(&project);
    let mut timed = run(&project);
    timed.capture_profiles(clock);
    plain.advance(2).unwrap();
    timed.advance(2).unwrap();
    assert_eq!(timed.recording(), plain.recording());
    let mut count = 0;
    for item in timed.profiles().markers().filter(|r| r["module"] == "meter") {
        assert_eq!(item["costs"]["hostCalls"], 1);
        let times = &item["costs"]["time"];
        assert_eq!(times["exchangeMs"].as_f64(), Some(1.));
        assert_eq!(times["hostMs"], times["exchangeMs"]);
        assert_eq!(times["otherHostMs"].as_f64(), Some(0.));
        count += 1;
    }
    assert_eq!(count, 2);
}
