//! P-WIRE / P-DIFF: Native tear-pbt properties for transport protocol framing/validation,
//! canonical request hashing, and 3-way scene diff/merge algebra.

use engine::{change, project, store, transport::protocol};
use serde_json::{Map, Value, json};
use std::io::Cursor;
use tear_pbt::prelude::*;

#[tear_pbt::test(runs = 200)]
fn p_wire_1_pipe_name_and_sddl_fail_closed() {
    let raw = gens::string().max_len(40);
    property(raw, |cx, s| {
        let valid_pipe = format!(r"\\.\pipe\{s}");
        let res = protocol::pipe_name(&valid_pipe);
        if s.is_empty()
            || s.chars().any(|c| matches!(c, '\\' | '/') || c.is_control())
            || valid_pipe.chars().count() > 256
        {
            cx.collect("rejected");
            prop_assert!(res.is_err(), "P-WIRE-1: bad pipe accepted: {valid_pipe:?}");
        } else {
            cx.collect("accepted");
            prop_assert_eq!(res.unwrap(), valid_pipe.as_str());
        }
        // Arbitrary non-pipe string must never panic in pipe_sddl or pipe_name.
        let _ = protocol::pipe_name(&s);
        let sddl = protocol::pipe_sddl(&s);
        if let Ok(desc) = sddl {
            prop_assert!(
                desc.starts_with("O:S-1-") && desc.contains("D:P(A;;GA;;;S-1-"),
                "P-WIRE-1: malformed SDDL output {desc}"
            );
        }
    })
    .cover("rejected", 5.0)
    .cover("accepted", 5.0)
    .check();
}

#[tear_pbt::test(runs = 200)]
fn p_wire_2_canonical_request_ignores_object_key_order() {
    let entries = gens::vec(
        gens::tuple((
            gens::string().max_len(8),
            gens::i32_range(-10..=10),
        )),
        1..=6,
    );
    property(entries, |cx, pairs| {
        let mut fwd = Map::new();
        let mut rev = Map::new();
        for (k, v) in &pairs {
            fwd.insert(k.clone(), json!(v));
        }
        for (k, v) in pairs.iter().rev() {
            rev.insert(k.clone(), json!(v));
        }
        // Only compare when keys are unique (duplicate keys have last-wins order dependence).
        let unique = fwd.len() == pairs.len();
        assume!(unique);
        cx.collect("unique-map");
        let a = Value::Object(fwd);
        let b = Value::Object(rev);
        prop_assert_eq!(
            store::request_hash(&a),
            store::request_hash(&b),
            "P-WIRE-2: request_hash depended on JSON key insertion order"
        );
    })
    .check();
}

#[tear_pbt::test(runs = 200)]
fn p_wire_3_frame_roundtrip_and_arbitrary_bytes_no_panic() {
    let raw = gens::vec(gens::u8_range(0..=255), 0..=128);
    property(raw, |cx, bytes| {
        // Arbitrary byte stream must never panic in transport::protocol::frame.
        let mut cur = Cursor::new(bytes.clone());
        let _ = protocol::frame(&mut cur);

        // Valid JSON object framed with LF round-trips identically.
        let payload = json!({"k": bytes.len(), "arr": bytes.iter().take(8).copied().collect::<Vec<_>>()});
        let mut wire = serde_json::to_vec(&payload).unwrap();
        wire.push(b'\n');
        let mut cur2 = Cursor::new(wire);
        let decoded = protocol::frame(&mut cur2).expect("P-WIRE-3: valid frame failed");
        prop_assert_eq!(decoded, Some(payload));
        let eof = protocol::frame(&mut cur2).expect("P-WIRE-3: clean eof failed");
        prop_assert_eq!(eof, None);
        cx.collect("roundtrip");
    })
    .check();
}

#[tear_pbt::test(runs = 150)]
fn p_diff_1_three_way_merge_disjoint_commutativity() {
    let params = gens::tuple((
        gens::u8_range(1..=20),
        gens::u8_range(0..=4),
        gens::i32_range(-10..=10),
    ));
    property(params, |cx, (fog_a, slot_b, x_b)| {
        let base = project::template("blank").expect("blank template");
        let mut ours = base.clone();
        ours.game.environment.fog = f32::from(fog_a) / 10.0;

        let mut theirs = base.clone();
        let eid = format!("pbt_ent_{slot_b}");
        let mut ent = world::Entity {
            id: eid.clone(),
            name: eid,
            parent: None,
            tags: vec![],
            components: world::Components::default(),
        };
        ent.components.transform.translation = [x_b as f32, 0.0, 0.0];
        theirs.scene.entities.push(ent);

        let m_ab = change::merge(&base, &ours, &theirs).expect("P-DIFF-1: disjoint merge(o,t) failed");
        let m_ba = change::merge(&base, &theirs, &ours).expect("P-DIFF-1: disjoint merge(t,o) failed");
        prop_assert_eq!(
            world::fingerprint(&m_ab),
            world::fingerprint(&m_ba),
            "P-DIFF-1: disjoint 3-way merge was not commutative"
        );
        // Self-merge is identity.
        let m_id = change::merge(&base, &ours, &ours).expect("P-DIFF-1: idempotent merge failed");
        prop_assert_eq!(
            world::fingerprint(&m_id),
            world::fingerprint(&ours),
            "P-DIFF-1: merge(base, ours, ours) != ours"
        );
        cx.collect("disjoint-merge");
    })
    .check();
}
