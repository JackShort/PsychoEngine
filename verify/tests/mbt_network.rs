//! M-NET-1..4: stateful model-based test over real `network::Room` covering exclusive seat
//! ownership, reconnect generation fencing, packet loss/reordering/jitter impairment, and
//! deterministic rollback convergence to the authoritative server digest.
#![deny(clippy::all)]

use engine::network::test_hooks::ScriptedRoom;
use proptest::prelude::*;
use psychoengine_verify::{fault_code, planted_bug};
use serde_json::json;
use std::collections::BTreeMap;

#[derive(Clone, Debug)]
enum NetOp {
    Join {
        client: usize,
        seat: usize,
    },
    Disconnect {
        client: usize,
    },
    Reconnect {
        client: usize,
    },
    Input {
        client: usize,
        axis_val: i8,
        use_stale_gen: bool,
    },
    SetLink {
        client: usize,
        latency: u32,
        jitter: u32,
        loss_pct: u8,
        retry: u32,
    },
    Advance {
        ticks: u32,
    },
}

fn net_op_strategy() -> impl Strategy<Value = NetOp> {
    prop_oneof![
        3 => (0usize..3, 0usize..2).prop_map(|(client, seat)| NetOp::Join { client, seat }),
        2 => (0usize..3).prop_map(|client| NetOp::Disconnect { client }),
        2 => (0usize..3).prop_map(|client| NetOp::Reconnect { client }),
        5 => (0usize..3, -1i8..=1, prop::bool::weighted(0.25))
            .prop_map(|(client, axis_val, use_stale_gen)| NetOp::Input {
                client,
                axis_val,
                use_stale_gen,
            }),
        2 => (0usize..3, 0u32..=3, 0u32..=2, 0u8..=25, 1u32..=6)
            .prop_map(|(client, latency, jitter, loss_pct, retry)| NetOp::SetLink {
                client,
                latency,
                jitter,
                loss_pct,
                retry,
            }),
        4 => (1u32..=4).prop_map(|ticks| NetOp::Advance { ticks }),
    ]
}

#[derive(Clone, Debug)]
struct PeerModel {
    seat: usize,
    generation: u32,
    next_seq: u32,
    last_input_tick: u32,
    disconnected_until: Option<u32>,
}

const CLIENTS: [&str; 3] = ["c0", "c1", "c2"];

fn seat_owner(peers: &BTreeMap<usize, PeerModel>, seat: usize, tick: u32) -> Option<usize> {
    peers
        .iter()
        .find(|(_, p)| p.seat == seat && p.disconnected_until.is_none_or(|until| until > tick))
        .map(|(&idx, _)| idx)
}

fn run_network_trace(seed: u32, ops: &[NetOp]) {
    let mut room = ScriptedRoom::new(2, seed).expect("create ScriptedRoom");
    let handshake = room.handshake();
    let mut peers: BTreeMap<usize, PeerModel> = BTreeMap::new();
    let skip_stale_gen = planted_bug("net-stale-gen");

    for op in ops {
        let tick = room.tick();
        match op {
            NetOp::Join { client, seat } => {
                let cid = CLIENTS[*client];
                let exists = peers.contains_key(client);
                let owner = seat_owner(&peers, *seat, tick);
                let res = room.apply(
                    "network.join",
                    &json!({"client": cid, "seat": *seat, "handshake": handshake}),
                );
                if exists {
                    let err = res.expect_err("M-NET-1: duplicate client join succeeded");
                    let _ = fault_code("network.join", &err);
                } else if owner.is_some() {
                    let err = res.expect_err("M-NET-1: joining occupied seat succeeded");
                    assert_eq!(fault_code("network.join", &err), "seat_occupied");
                } else {
                    let out = res.expect("M-NET-1: valid join failed");
                    assert_eq!(out["seat"].as_u64(), Some(*seat as u64));
                    peers.insert(
                        *client,
                        PeerModel {
                            seat: *seat,
                            generation: 1,
                            next_seq: 1,
                            last_input_tick: 0,
                            disconnected_until: None,
                        },
                    );
                }
            }
            NetOp::Disconnect { client } => {
                let cid = CLIENTS[*client];
                let active = peers
                    .get(client)
                    .is_some_and(|p| p.disconnected_until.is_none());
                let res = room.apply("network.disconnect", &json!({"client": cid}));
                if active {
                    let out = res.expect("M-NET-1: valid disconnect failed");
                    let until = out["graceUntil"].as_u64().unwrap() as u32;
                    peers.get_mut(client).unwrap().disconnected_until = Some(until);
                } else {
                    let err = res.expect_err("M-NET-1: invalid disconnect succeeded");
                    let _ = fault_code("network.disconnect", &err);
                }
            }
            NetOp::Reconnect { client } => {
                let cid = CLIENTS[*client];
                let can_reconnect = peers
                    .get(client)
                    .and_then(|p| p.disconnected_until)
                    .is_some_and(|until| until > tick);
                let res = room.apply(
                    "network.reconnect",
                    &json!({"client": cid, "handshake": handshake}),
                );
                if can_reconnect {
                    let out = res.expect("M-NET-2: valid reconnect within grace failed");
                    let model = peers.get_mut(client).unwrap();
                    model.generation += 1;
                    model.disconnected_until = None;
                    assert_eq!(
                        out["generation"].as_u64(),
                        Some(u64::from(model.generation)),
                        "M-NET-2: reconnect generation did not increment"
                    );
                } else {
                    let err = res.expect_err("M-NET-2: invalid reconnect succeeded");
                    let _ = fault_code("network.reconnect", &err);
                }
            }
            NetOp::Input {
                client,
                axis_val,
                use_stale_gen,
            } => {
                let cid = CLIENTS[*client];
                if let Some(model) = peers.get_mut(client) {
                    let stale = *use_stale_gen && model.generation > 1;
                    let generation = if stale && !skip_stale_gen {
                        model.generation - 1
                    } else {
                        model.generation
                    };
                    let axis = format!("p{}", model.seat);
                    let target_tick = (tick + 1).max(model.last_input_tick + 1);
                    if target_tick > tick + 7 {
                        // Stay within the room's max_prediction window (8 ticks).
                        continue;
                    }
                    let res = room.apply(
                        "network.input",
                        &json!({
                            "client": cid,
                            "generation": generation,
                            "sequence": model.next_seq,
                            "tick": target_tick,
                            "input": { axis: f64::from(*axis_val) / 2.0 }
                        }),
                    );
                    if model.disconnected_until.is_some() || stale {
                        let err = res.expect_err("M-NET-2: disconnected/stale input succeeded");
                        let _ = fault_code("network.input", &err);
                    } else {
                        res.expect("M-NET-3: valid input failed");
                        model.next_seq += 1;
                        model.last_input_tick = target_tick;
                    }
                }
            }
            NetOp::SetLink {
                client,
                latency,
                jitter,
                loss_pct,
                retry,
            } => {
                let cid = CLIENTS[*client];
                if peers
                    .get(client)
                    .is_some_and(|p| p.disconnected_until.is_none())
                {
                    let res = room.apply(
                        "network.link",
                        &json!({
                            "client": cid,
                            "link": {
                                "latency": *latency,
                                "jitter": *jitter,
                                "loss": f64::from(*loss_pct) / 100.0,
                                "retry": *retry,
                                "seed": seed.max(1)
                            }
                        }),
                    );
                    res.expect("M-NET-3: valid network.link failed");
                }
            }
            NetOp::Advance { ticks } => {
                room.apply(
                    "network.advance",
                    &json!({"ticks": *ticks, "settle": false}),
                )
                .expect("M-NET-3: network.advance failed");
            }
        }

        // Universal per-step invariants: seat ownership and generations match the model.
        let now = room.tick();
        for seat in 0..2 {
            let expected = seat_owner(&peers, seat, now).map(|idx| CLIENTS[idx].to_string());
            assert_eq!(
                room.seat_owner(seat),
                expected,
                "M-NET-1: seat {seat} owner mismatch at tick {now}"
            );
        }
        for (&idx, model) in &peers {
            let cid = CLIENTS[idx];
            assert_eq!(
                room.peer_generation(cid),
                Some(model.generation),
                "M-NET-2: generation mismatch for {cid}"
            );
            assert_eq!(
                room.peer_disconnected(cid),
                model.disconnected_until.is_some(),
                "M-NET-1: disconnect state mismatch for {cid}"
            );
        }
    }

    // M-NET-3: settling the room must converge every connected peer to the authoritative digest.
    room.apply("network.advance", &json!({"ticks": 1, "settle": true}))
        .expect("M-NET-3: settle advance failed");
    let cmp = room.compare().expect("M-NET-3: network.compare failed");
    assert_eq!(
        cmp["mismatches"].as_u64(),
        Some(0),
        "M-NET-3: committed mismatch after settle: {cmp}"
    );
    let any_active = peers.values().any(|p| p.disconnected_until.is_none());
    if any_active {
        assert_eq!(
            cmp["converged"],
            json!(true),
            "M-NET-3: active peers failed to converge after settle: {cmp}"
        );
    }
    assert!(!room.server_digest().is_empty());
    let _ = room.overview();
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    /// M-NET-1..3: randomized seat contention, reconnects, link impairment, and rollback convergence.
    #[test]
    fn m_net_room_state_machine(
        seed in 1u32..1000,
        ops in proptest::collection::vec(net_op_strategy(), 4..18),
    ) {
        run_network_trace(seed, &ops);
    }
}

#[test]
fn m_net_deterministic_reconnect_and_fencing_trace() {
    run_network_trace(
        7,
        &[
            NetOp::Join { client: 0, seat: 0 },
            NetOp::Join { client: 1, seat: 0 }, // seat_occupied
            NetOp::Join { client: 1, seat: 1 },
            NetOp::SetLink {
                client: 0,
                latency: 2,
                jitter: 1,
                loss_pct: 20,
                retry: 3,
            },
            NetOp::Input {
                client: 0,
                axis_val: 1,
                use_stale_gen: false,
            },
            NetOp::Advance { ticks: 2 },
            NetOp::Disconnect { client: 0 },
            NetOp::Reconnect { client: 0 },
            NetOp::Input {
                client: 0,
                axis_val: -1,
                use_stale_gen: true, // fenced stale generation
            },
            NetOp::Input {
                client: 0,
                axis_val: -1,
                use_stale_gen: false,
            },
            NetOp::Advance { ticks: 4 },
        ],
    );
}
