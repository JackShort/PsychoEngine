//! End-to-end Layer 2 multi-server world meshing integration tests combining:
//! - Live `world::Run` 60 Hz simulations + `world::network_view::{export_subtree, import_subtree, remove_exported_subtree}`
//! - `MeshShard` border ghosts, hysteresis crossing detection, atomic handoff & cross-shard intents
//! - `MeshProxy` multi-shard slab merging, zero-pop wire NetID stability & `0xB1` binary delta decoding
//! - `MeshCoordinator` dynamic 250-player hotspot splitting + SQLite `MeshStore` epoch-fenced crash recovery
//! - Real multi-thread loopback TCP `MeshListener`/`MeshConnection` S2S framing
use super::{
    coordinator::{MeshCoordinator, MeshStore, RebalancePolicy},
    protocol::*,
    proxy::MeshProxy,
    shard::{MeshShard, MeshShardConfig},
    snapshot_from_world_subtree,
    transport::{MeshConnection, MeshListener},
    world_subtree_from_snapshot,
};
use crate::network::{
    codec::decode_delta,
    slab::{TickSlab, quantize_pos},
    testing,
};
use serde_json::json;
use std::{collections::BTreeMap, thread, time::Duration};
use world::network_view::{
    RelevancyConfig, Visibility, export_subtree, import_subtree, remove_exported_subtree,
};

fn build_parent_child_world() -> (world::Project, Vec<u8>) {
    let mut p = crate::project::template("blank").unwrap();
    p.game.play.as_mut().unwrap().sdk = None;
    let src = r#"
function step(f) {
  const dx = (f.input.moveX || 0) * 18.0 * f.dt
  const hero = f.actors.hero
  if (!hero) return {}
  return {
    actors: {
      hero: {
        translation: [hero.translation[0] + dx, hero.translation[1], hero.translation[2]]
      }
    }
  }
}
return {step}
"#;
    p.scripts.insert(p.game.rules.clone(), src.into());
    let extra: Vec<world::Entity> = serde_json::from_value(json!([
        {
            "id": "hero",
            "name": "Hero",
            "components": {
                "Transform": {"translation": [-3.0, 1.0, 0.0]},
                "Body": {"kind": "kinematic", "shape": {"type": "box", "halfExtents": [0.4, 0.9, 0.4]}},
                "Visual": {"kind": "capsule"}
            }
        },
        {
            "id": "pack",
            "name": "Backpack",
            "parent": "hero",
            "components": {
                "Transform": {"translation": [0.0, 0.5, -0.35]},
                "Driver": {},
                "Visual": {"kind": "box"}
            }
        }
    ]))
    .unwrap();
    p.scene.entities.extend(extra);
    let code = world::cook_rules(src).unwrap();
    (p, code)
}

fn slab_to_mesh_entities(
    slab: &TickSlab,
    shard: &MeshShard,
    ids: &BTreeMap<String, GlobalNetId>,
    seat_owner: Option<u8>,
) -> Vec<MeshEntity> {
    let mut out = Vec::new();
    for q in slab.current.values() {
        let Some(&gid) = ids.get(&q.id) else {
            continue;
        };
        if !shard.ownership_of(gid).is_some_and(|o| o.is_owned()) {
            continue;
        }
        let parent_gid = q.parent_id.as_ref().and_then(|pid| ids.get(pid).copied());
        let epoch = shard.ownership_of(gid).map_or(1, |o| o.epoch());
        let mut ent = MeshEntity::from_quantized(q, gid, shard.shard_id(), epoch, true, parent_gid);
        ent.owner_seat = seat_owner;
        ent.visibility = Visibility::All;
        out.push(ent);
    }
    out
}

#[test]
fn end_to_end_two_shard_world_run_seam_crossing_with_zero_pop_and_input_continuity() {
    let (project, code) = build_parent_child_world();
    let mut run_a = world::Run::new(&project, &code, 7, 0).unwrap();
    let mut run_b = world::Run::new(&project, &code, 7, 0).unwrap();
    // Initially hero + pack live only on Shard A; clear them from Shard B's run.
    let initial_sub = export_subtree(&run_b.state, &project, "hero").unwrap();
    remove_exported_subtree(&mut run_b.state, &initial_sub);

    // Coordinator + SQLite MeshStore for 2 adjacent shards split at x = 0 m (cell_size = 32 m).
    let mut coord = MeshCoordinator::new(32.0, RebalancePolicy::default());
    let bounds_a = CellBounds::new([-4, -1, -4], [-1, 1, 4]);
    let bounds_b = CellBounds::new([0, -1, -4], [3, 1, 4]);
    coord.register_shard(ShardId(0), bounds_a, "127.0.0.1:7100").unwrap();
    coord.register_shard(ShardId(1), bounds_b, "127.0.0.1:7101").unwrap();
    let store = MeshStore::in_memory().unwrap();
    store.save_topology(coord.topology(), 0).unwrap();

    let mut shard_a = MeshShard::new(MeshShardConfig::new(ShardId(0), bounds_a, 32.0));
    let mut shard_b = MeshShard::new(MeshShardConfig::new(ShardId(1), bounds_b, 32.0));
    let hero_gid = GlobalNetId::new(0, 1);
    let pack_gid = GlobalNetId::new(0, 2);
    let id_map = BTreeMap::from([("hero".to_owned(), hero_gid), ("pack".to_owned(), pack_gid)]);
    shard_a.register_owned(hero_gid, 1, Some(0));
    shard_a.register_owned(pack_gid, 1, Some(0));

    let mut proxy = MeshProxy::new();
    proxy.register_seat(0, "alice".into(), ShardId(0), Some("blue".into()));

    let mut slab_a = TickSlab::new(&project);
    let mut slab_b = TickSlab::new(&project);
    let relevancy = RelevancyConfig::default();

    // Walk +X across the x = 0 seam from x = -3.0 m past the 2.5 m hysteresis threshold.
    let mut seq = 0u32;
    let mut initial_hero_wire_id = None;
    let mut initial_pack_wire_id = None;
    let mut handed_off = false;
    let mut last_hero_x = -3.0f32;

    for tick in 1..=35u32 {
        seq += 1;
        let input = ForwardedInput {
            seat: 0,
            sequence: seq,
            tick,
            payload: json!({"moveX": 1.0}),
        };
        let (owner, routed) = proxy.route_seat_input(input).unwrap();
        let cmd = world::Command {
            id: format!("mesh-input-{seq}"),
            tick,
            seat: 0,
            action: world::Action::Input,
            input: routed.payload.clone(),
            ..Default::default()
        };
        if owner == ShardId(0) {
            run_a.enqueue(cmd).unwrap();
            shard_a.record_input_seq(hero_gid, seq);
        } else {
            run_b.enqueue(cmd).unwrap();
            shard_b.record_input_seq(hero_gid, seq);
        }
        run_a.step().unwrap();
        run_b.step().unwrap();

        slab_a.capture(tick, &run_a.state, &project);
        slab_b.capture(tick, &run_b.state, &project);

        let ents_a = slab_to_mesh_entities(&slab_a, &shard_a, &id_map, Some(0));
        let ents_b = slab_to_mesh_entities(&slab_b, &shard_b, &id_map, Some(0));

        // Exchange 1-cell border ghosts between Shard A and Shard B.
        for batch in shard_a.extract_border_ghosts(&ents_a, &BTreeMap::new(), &BTreeMap::new(), coord.topology(), tick) {
            if batch.to_shard == ShardId(1) {
                shard_b.ingest_ghost_batch(batch);
            }
        }
        for batch in shard_b.extract_border_ghosts(&ents_b, &BTreeMap::new(), &BTreeMap::new(), coord.topology(), tick) {
            if batch.to_shard == ShardId(0) {
                shard_a.ingest_ghost_batch(batch);
            }
        }

        // Before crossing finishes, Shard B must observe hero as a border ghost near the seam.
        if !handed_off {
            assert!(
                shard_b.ownership_of(hero_gid).is_some_and(|o| o.is_ghost()),
                "tick {tick}: Shard B should mirror hero as a border ghost near x=0"
            );
        }

        // Check hysteresis crossing on Shard A.
        if !handed_off {
            let crossings = shard_a.detect_crossings(&ents_a, coord.topology());
            if let Some((gid, target)) = crossings.into_iter().next() {
                assert_eq!((gid, target), (hero_gid, ShardId(1)));
                let exported = export_subtree(&run_a.state, &project, "hero").unwrap();
                assert_eq!(exported.entities.len(), 2, "must export hero + mounted pack");
                let snap = snapshot_from_world_subtree(&exported, 1, Some(0), seq, |name| id_map[name]).unwrap();
                let offer = shard_a.begin_handoff(hero_gid, target, tick, snap).unwrap();

                // Simulate an in-flight input arriving at Shard A while handoff is in flight!
                seq += 1;
                let inflight = ForwardedInput {
                    seat: 0,
                    sequence: seq,
                    tick: tick + 1,
                    payload: json!({"moveX": 1.0}),
                };
                assert!(shard_a.buffer_input_if_migrating(0, inflight));

                let (ack, accepted_snap, _pre_inputs) =
                    shard_b.receive_handoff_offer(offer, tick).unwrap();
                let post_inputs = shard_a.complete_handoff(&ack).unwrap();
                assert_eq!(post_inputs.len(), 1, "post-offer buffered input must be forwarded to Shard B");
                assert_eq!(post_inputs[0].sequence, seq);

                // Ingest lossless WorldSubtree into Shard B's live Run and remove from Shard A.
                let restored = world_subtree_from_snapshot(&accepted_snap).unwrap();
                import_subtree(&mut run_b.state, &restored).unwrap();
                remove_exported_subtree(&mut run_a.state, &exported);

                // Checkpoint migrated entity in SQLite MeshStore (epoch 2).
                assert!(store.checkpoint_entity(ShardId(1), &accepted_snap, tick).unwrap());
                // Stale epoch 1 overwrite from old shard must be rejected!
                let mut stale = accepted_snap.clone();
                stale.authority_epoch = 1;
                assert!(!store.checkpoint_entity(ShardId(0), &stale, tick).unwrap());

                // Notify Edge Replication Proxy of seat migration.
                assert!(proxy.apply_seat_migration(0, ShardId(1), ack.new_epoch, tick));
                handed_off = true;

                // Simulate overlap tick where Shard A's last epoch-1 frame & Shard B's new epoch-2 frame both hit proxy.
                slab_b.capture(tick, &run_b.state, &project);
                let ents_b_new = slab_to_mesh_entities(&slab_b, &shard_b, &id_map, Some(0));
                proxy.ingest_slab(shard_a.build_slab_frame(tick, "a-pre".into(), ents_a.clone(), vec![], vec![]));
                proxy.ingest_slab(shard_b.build_slab_frame(tick, "b-new".into(), ents_b_new, vec![], vec![]));
            } else {
                proxy.ingest_slab(shard_a.build_slab_frame(tick, format!("a-{tick}"), ents_a, vec![], vec![]));
                proxy.ingest_slab(shard_b.build_slab_frame(tick, format!("b-{tick}"), ents_b, vec![], vec![]));
            }
        } else {
            // Post-handoff: Shard A drops hero/pack while Shard B streams authoritative updates.
            proxy.ingest_slab(shard_a.build_slab_frame(
                tick,
                format!("a-{tick}"),
                ents_a,
                vec![hero_gid, pack_gid],
                vec![],
            ));
            proxy.ingest_slab(shard_b.build_slab_frame(tick, format!("b-{tick}"), ents_b, vec![], vec![]));
        }

        // Project a single unified 0xB1 binary delta frame to the browser seat and decode it!
        let viewer_pos = proxy
            .merged_entity(hero_gid)
            .map_or([0.0; 3], |e| e.world_pos());
        proxy.update_seat_subscriptions(0, viewer_pos, relevancy.radius, coord.topology());
        let wire = proxy
            .project_seat_delta(0, viewer_pos, [1.0, 0.0, 0.0], &relevancy, tick)
            .unwrap();
        let decoded = decode_delta(&wire).unwrap();

        // Zero spurious removals across the entire seam crossing!
        assert!(
            decoded.removed.is_empty(),
            "tick {tick}: entity must NEVER despawn/pop across shard handoff, got removed={:?}",
            decoded.removed
        );

        let hero_wire = proxy.wire_id(hero_gid).unwrap();
        let pack_wire = proxy.wire_id(pack_gid).unwrap();
        if let Some(prev) = initial_hero_wire_id {
            assert_eq!(hero_wire, prev, "hero wire net_id must stay identical across handoff");
        } else {
            initial_hero_wire_id = Some(hero_wire);
        }
        if let Some(prev) = initial_pack_wire_id {
            assert_eq!(pack_wire, prev, "child wire net_id must stay identical across handoff");
        } else {
            initial_pack_wire_id = Some(pack_wire);
        }

        // Parent (hero) must precede child (pack) whenever both appear in the same frame.
        let hero_pos_idx = decoded.entities.iter().position(|e| e.net_id == hero_wire);
        let pack_pos_idx = decoded.entities.iter().position(|e| e.net_id == pack_wire);
        if let (Some(hi), Some(pi)) = (hero_pos_idx, pack_pos_idx) {
            assert!(hi < pi, "parent hero must precede child pack in 0xB1 delta");
        }

        // Hero continues progressing monotonically in +X across the handoff with zero backtrack!
        let x = proxy.merged_entity(hero_gid).unwrap().world_pos()[0];
        assert!(x >= last_hero_x - 1e-3, "hero backtracked at tick {tick}: {last_hero_x} -> {x}");
        last_hero_x = x;
    }

    assert!(handed_off, "hero should have crossed x=0 + 2.5m hysteresis into Shard 1");
    assert_eq!(proxy.seat_route(0).unwrap().owner_shard, ShardId(1));
    assert!(last_hero_x > 5.0, "hero should continue walking smoothly on Shard 1, got x={last_hero_x}");

    // Verify SQLite crash recovery loads hero + pack for Shard 1 cleanly.
    let recovered = store.load_entities_for_shard(ShardId(1)).unwrap();
    assert_eq!(recovered.len(), 1);
    assert_eq!(recovered[0].root_global_id, hero_gid);
    assert_eq!(recovered[0].entities.len(), 2);
}

#[test]
fn end_to_end_hotspot_split_cross_shard_intents_and_proxy_budget_merging() {
    let mut coord = MeshCoordinator::new(32.0, RebalancePolicy::default());
    coord
        .register_shard(ShardId(0), CellBounds::new([0, 0, 0], [7, 0, 3]), "127.0.0.1:7200")
        .unwrap();
    coord
        .register_shard(ShardId(1), CellBounds::new([8, 0, 0], [15, 0, 3]), "127.0.0.1:7201")
        .unwrap();
    coord.add_idle_shard(ShardId(2), "127.0.0.1:7202").unwrap();

    // 200-player hotspot in Shard 0 triggers a dynamic split into Shard 2!
    let mut cell_load = BTreeMap::new();
    for cx in 0..8 {
        cell_load.insert([cx, 0, 0], if cx < 4 { 30 } else { 20 });
    }
    coord.record_health(ShardHealth {
        shard: ShardId(0),
        tick: 700,
        seats: 200,
        owned_entities: 400,
        ghost_entities: 12,
        tick_ms_p95: 13.5,
        cell_load,
    });
    let plan = coord.evaluate_rebalance(700).expect("hotspot must trigger split");
    let topo = coord.apply_rebalance(&plan, 700).unwrap();
    assert_eq!(topo.shards.len(), 3);

    let store = MeshStore::in_memory().unwrap();
    store.save_topology(&topo, 700).unwrap();
    store.record_rebalance(&plan, 700).unwrap();
    assert_eq!(store.load_latest_topology().unwrap().unwrap().version, topo.version);

    let mut s0 = MeshShard::new(MeshShardConfig::new(ShardId(0), topo.shards[&ShardId(0)].bounds, 32.0));
    let mut s2 = MeshShard::new(MeshShardConfig::new(ShardId(2), topo.shards[&ShardId(2)].bounds, 32.0));
    let target = GlobalNetId::new(2, 42);
    s2.register_owned(target, 2, Some(1));

    // Cross-shard combat intent from Shard 0 to entity owned by newly split Shard 2 (with duplicate delivery).
    let intent = s0.create_intent(ShardId(2), target, 701, "damage", json!({"hp": -25}));
    assert!(s2.ingest_intent(intent.clone()));
    assert!(!s2.ingest_intent(intent), "duplicate cross-shard intent must be ignored");
    let drained = s2.drain_intents_for_tick();
    assert_eq!(drained.len(), 1);
    assert_eq!(drained[0].kind, "damage");

    // Proxy merges 30 entities across all 3 shards within a tight 450-byte per-seat budget.
    let mut proxy = MeshProxy::new();
    proxy.register_seat(0, "watcher".into(), ShardId(0), None);
    for (shard_idx, &sid) in [ShardId(0), ShardId(1), ShardId(2)].iter().enumerate() {
        let mut ents = Vec::new();
        for i in 0..10u32 {
            let gid = GlobalNetId::new(sid.0, i + 1);
            let q = crate::network::slab::QuantizedEntity {
                net_id: i + 1,
                id: format!("e-{}-{}", sid.0, i),
                pos: quantize_pos([shard_idx as f32 * 5.0 + i as f32, 0.0, 0.0]),
                rot: crate::network::slab::pack_quat_smallest_three([0., 0., 0., 1.]),
                scale: [1000, 1000, 1000],
                visible: true,
                clip: String::new(),
                seconds_ms: 0,
                tint: [255, 255, 255],
                emission: 256,
                opacity: 255,
                parent_net_id: 0,
                parent_id: None,
                components: BTreeMap::new(),
                state_hash: i as u64 + 1,
                last_changed_tick: 701,
                sleeping: false,
                slab_offset: 0,
                slab_len: 0,
            };
            ents.push(MeshEntity::from_quantized(&q, gid, sid, 1, true, None));
        }
        proxy.ingest_slab(SlabFrame {
            shard: sid,
            tick: 701,
            topology_version: topo.version,
            digest: format!("d-{}", sid.0),
            entities: ents,
            removed: vec![],
            events: vec![],
        });
    }
    let budget_cfg = RelevancyConfig {
        radius: 200.0,
        byte_budget: 450,
        ..Default::default()
    };
    let mut seen_ids = std::collections::BTreeSet::new();
    for tick in 701..=706 {
        let frame = proxy
            .project_seat_delta(0, [0., 0., 0.], [1., 0., 0.], &budget_cfg, tick)
            .unwrap();
        let dec = decode_delta(&frame).unwrap();
        for e in dec.entities {
            seen_ids.insert(e.net_id);
        }
    }
    assert_eq!(seen_ids.len(), 30, "starvation pacing must eventually deliver all 30 entities across 3 shards");
}

#[test]
fn end_to_end_loopback_tcp_mesh_handoff_and_proxy_stream() {
    let mut coord = MeshCoordinator::new(32.0, RebalancePolicy::default());
    coord
        .register_shard(ShardId(0), CellBounds::new([-2, 0, -2], [-1, 0, 2]), "127.0.0.1:0")
        .unwrap();
    coord
        .register_shard(ShardId(1), CellBounds::new([0, 0, -2], [1, 0, 2]), "127.0.0.1:0")
        .unwrap();
    let topo = coord.topology().clone();
    let token = "mesh-secret-token";
    let listener = match MeshListener::bind("127.0.0.1:0", token, topo.clone()) {
        Ok(l) => l,
        Err(e) if e.to_string().contains("Operation not permitted") => return,
        Err(e) => panic!("bind failed: {e}"),
    };
    let addr = listener.local_addr().unwrap().to_string();

    let server_handle = thread::spawn(move || -> anyhow::Result<HandoffOffer> {
        let (mut conn, sender, shard) = listener.accept_handshake(Duration::from_secs(3))?;
        assert_eq!(sender, "shard-0");
        assert_eq!(shard, Some(ShardId(0)));
        let msg = conn
            .recv_timeout(Duration::from_secs(3))?
            .expect("expected HandoffOffer over TCP");
        let MeshMessage::HandoffOffer(offer) = msg else {
            panic!("unexpected message: {msg:?}");
        };
        let ack = HandoffAck {
            handoff_id: offer.handoff_id,
            root_global_id: offer.snapshot.root_global_id,
            new_owner: ShardId(1),
            new_epoch: offer.snapshot.authority_epoch + 1,
            accepted_tick: offer.tick,
            seat: offer.snapshot.owner_seat,
        };
        conn.send(&MeshMessage::HandoffAck(ack))?;
        Ok(offer)
    });

    let client = match MeshConnection::connect(
        &addr,
        "shard-0",
        Some(ShardId(0)),
        token,
        Duration::from_secs(3),
    ) {
        Ok(pair) => pair,
        Err(e)
            if e.chain()
                .any(|c| c.to_string().contains("Operation not permitted") || c.to_string().contains("PermissionDenied")) =>
        {
            return;
        }
        Err(e) => panic!("connect failed: {e}"),
    };
    let (mut conn, welcome_topo) = client;
    assert_eq!(welcome_topo.shards.len(), 2);

    let root_gid = GlobalNetId::new(0, 7);
    let offer = HandoffOffer {
        handoff_id: 1,
        from_shard: ShardId(0),
        to_shard: ShardId(1),
        tick: 42,
        snapshot: EntitySubtreeSnapshot {
            root_global_id: root_gid,
            root_id: "ship".into(),
            authority_epoch: 1,
            owner_seat: Some(0),
            last_input_seq: 9,
            entities: vec![],
            actor_state: BTreeMap::new(),
            timers: vec![],
        },
        buffered_inputs: vec![ForwardedInput {
            seat: 0,
            sequence: 10,
            tick: 43,
            payload: json!({"moveX": 1.0}),
        }],
    };
    conn.send(&MeshMessage::HandoffOffer(offer.clone())).unwrap();
    let reply = conn
        .recv_timeout(Duration::from_secs(3))
        .unwrap()
        .expect("expected HandoffAck");
    match reply {
        MeshMessage::HandoffAck(ack) => {
            assert_eq!(ack.handoff_id, 1);
            assert_eq!(ack.new_owner, ShardId(1));
            assert_eq!(ack.new_epoch, 2);
        }
        other => panic!("unexpected reply: {other:?}"),
    }
    let received = server_handle.join().unwrap().unwrap();
    assert_eq!(received.buffered_inputs.len(), 1);
    assert_eq!(received.buffered_inputs[0].sequence, 10);
    let _ = testing::AXIS_SCRIPT;
}

/// Full live 4-process-equivalent loopback cluster test:
/// real `CoordinatorServer` (SQLite) + 2 live `ShardServer`s (`world::Run` + border ghosts +
/// hysteresis TCP handoff) + live `ProxyServer` (RFC 6455 WebSocket + `0xB1` binary streaming)
/// driven by a single persistent WebSocket client crossing the shard seam with zero disconnect
/// and zero wire NetID pop.
#[test]
fn end_to_end_live_ws_proxy_coordinator_two_shards_seam_crossing() {
    use super::{
        coordinator_server::{CoordinatorServerConfig, start_coordinator_server},
        proxy_server::{ProxyServerConfig, start_proxy_server},
        shard_server::{ShardServerConfig, start_shard_server},
    };
    use crate::network::{
        rfc6455::{FrameParser, Opcode, connect_ws, write_frame},
        slab::{BIT_POS, BIT_POS_DELTA, dequantize_pos},
    };
    use serde_json::Value;
    use std::time::Instant;

    let token = "live-cluster-secret";
    let mut initial_shards = BTreeMap::new();
    initial_shards.insert(
        ShardId(0),
        ShardAssignment {
            shard: ShardId(0),
            bounds: CellBounds::new([-1, 0, -1], [-1, 0, 1]),
            address: String::new(),
            epoch: 1,
        },
    );
    initial_shards.insert(
        ShardId(1),
        ShardAssignment {
            shard: ShardId(1),
            bounds: CellBounds::new([0, 0, -1], [0, 0, 1]),
            address: String::new(),
            epoch: 1,
        },
    );
    let initial_topology = MeshTopology {
        version: 1,
        cell_size: 64.0,
        shards: initial_shards,
    };

    // 1. Start live CoordinatorServer with in-memory SQLite MeshStore.
    let mut coord_cfg = CoordinatorServerConfig::default();
    coord_cfg.bind_addr = "127.0.0.1:0".into();
    coord_cfg.token = token.into();
    coord_cfg.initial_topology = initial_topology.clone();
    coord_cfg.rebalance_policy.merge_seats = 0;
    coord_cfg.rebalance_policy.merge_entities = 0;
    coord_cfg.rebalance_policy.merge_tick_ms = 0.0;
    coord_cfg.heartbeat_timeout = Duration::from_secs(15);
    coord_cfg.poll_interval = Duration::from_millis(2);
    let coordinator = start_coordinator_server(coord_cfg).expect("start coordinator");
    let coord_addr = coordinator.addr().to_string();

    // 2. Start Shard 0 ([-64..0)) and Shard 1 ([0..64)) wired to the coordinator.
    let (project, compiled_rules) = build_parent_child_world();
    let mut s0_cfg = ShardServerConfig::new(
        ShardId(0),
        "127.0.0.1:0",
        token,
        initial_topology.clone(),
        project.clone(),
    );
    s0_cfg.compiled_rules = Some(compiled_rules.clone());
    s0_cfg.coordinator_addr = Some(coord_addr.clone());
    s0_cfg.tick_interval = Duration::from_millis(12);
    s0_cfg.health_interval_ticks = 5;
    s0_cfg.checkpoint_interval_ticks = 10;
    s0_cfg.initial_actor_seats.insert("hero".into(), 0);
    let shard0 = start_shard_server(s0_cfg).expect("start shard 0");

    let mut s1_cfg = ShardServerConfig::new(
        ShardId(1),
        "127.0.0.1:0",
        token,
        initial_topology.clone(),
        project,
    );
    s1_cfg.compiled_rules = Some(compiled_rules);
    s1_cfg.coordinator_addr = Some(coord_addr.clone());
    s1_cfg.tick_interval = Duration::from_millis(12);
    s1_cfg.health_interval_ticks = 5;
    s1_cfg.checkpoint_interval_ticks = 10;
    let shard1 = start_shard_server(s1_cfg).expect("start shard 1");

    // Wait until coordinator learns both bound shard addresses.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let topo = coordinator.topology();
        let s0_ready = topo
            .shards
            .get(&ShardId(0))
            .is_some_and(|a| !a.address.is_empty());
        let s1_ready = topo
            .shards
            .get(&ShardId(1))
            .is_some_and(|a| !a.address.is_empty());
        if s0_ready && s1_ready {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for shard addresses in coordinator topology: {topo:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // 3. Start live Edge Replication ProxyServer connected to the coordinator & both shards.
    let mut proxy_cfg = ProxyServerConfig::default();
    proxy_cfg.bind_addr = "127.0.0.1:0".into();
    proxy_cfg.coordinator_addr = Some(coord_addr);
    proxy_cfg.token = token.into();
    proxy_cfg.initial_topology = coordinator.topology();
    proxy_cfg.relevancy.radius = 256.0;
    proxy_cfg.relevancy.byte_budget = 16_384;
    let proxy = start_proxy_server(proxy_cfg).expect("start proxy");

    // Wait until proxy connects to both shards.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let st = proxy.status();
        if st.connected_shards.contains(&ShardId(0)) && st.connected_shards.contains(&ShardId(1)) {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for proxy to connect to both shards: {st:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // 4. Connect one persistent RFC 6455 WebSocket client to the Edge Proxy.
    let ws_url = format!("ws://{}/ws", proxy.ws_addr());
    let (mut ws_stream, leftover) =
        connect_ws(&ws_url, &[], Duration::from_secs(3)).expect("ws connect");
    ws_stream
        .set_read_timeout(Some(Duration::from_millis(200)))
        .unwrap();
    let mut parser = FrameParser::new(1024 * 1024, false);
    if !leftover.is_empty() {
        parser.push(&leftover);
    }

    let join = json!({
        "op": "join",
        "client": "ws-hero",
        "seat": 0,
        "pos": [-1.5, 1.0, 0.0],
        "radius": 256.0,
        "binary": true
    })
    .to_string();
    write_frame(&mut ws_stream, Opcode::Text, join.as_bytes(), true).expect("send join");

    let mut welcomed = false;
    let welcome_deadline = Instant::now() + Duration::from_secs(5);
    while !welcomed && Instant::now() < welcome_deadline {
        if let Ok(Some(frame)) = parser.read_next(&mut ws_stream) {
            if frame.opcode == Opcode::Text {
                let msg: Value = serde_json::from_slice(&frame.payload).unwrap();
                if msg["op"] == "welcome" {
                    assert_eq!(msg["seat"], 0);
                    assert_eq!(msg["ownerShard"], 0);
                    welcomed = true;
                }
            }
        }
    }
    assert!(welcomed, "expected welcome JSON from ProxyServer");

    // 5. Drive `hero` across the seam (x = -3.0 -> x > +3.5, past the 2.5 m hysteresis threshold)
    //    using WebSocket `input` frames and verify zero disconnect + invariant 0xB1 wire NetID.
    let mut tracked_pos_mm: BTreeMap<u32, [i32; 3]> = BTreeMap::new();
    let mut hero_wire_id: Option<u32> = None;
    let mut hero_x_before_seam: Option<f32> = None;
    let mut hero_x_after_handoff: Option<f32> = None;
    let mut binary_frames_seen = 0usize;
    let mut seq = 1u32;

    let drive_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < drive_deadline {
        let input = json!({
            "op": "input",
            "seq": seq,
            "tick": seq,
            "payload": { "moveX": 1.0 }
        })
        .to_string();
        write_frame(&mut ws_stream, Opcode::Text, input.as_bytes(), true).expect("send ws input");
        seq += 1;

        // Drain any ready 0xB1 binary deltas from the persistent WebSocket stream.
        for _ in 0..8 {
            match parser.read_next(&mut ws_stream) {
                Ok(Some(frame)) if frame.opcode == Opcode::Binary => {
                    let decoded = decode_delta(&frame.payload).expect("decode 0xB1 delta");
                    binary_frames_seen += 1;
                    for ent in &decoded.entities {
                        if ent.field_mask & BIT_POS != 0 {
                            let new_pos = if ent.field_mask & BIT_POS_DELTA != 0 {
                                let prev = tracked_pos_mm.get(&ent.net_id).copied().unwrap_or([0; 3]);
                                [
                                    prev[0].saturating_add(ent.pos[0]),
                                    prev[1].saturating_add(ent.pos[1]),
                                    prev[2].saturating_add(ent.pos[2]),
                                ]
                            } else {
                                ent.pos
                            };
                            tracked_pos_mm.insert(ent.net_id, new_pos);
                            let world_pos = dequantize_pos(new_pos);
                            // Root moving hero starts on Shard 0 (x < 0) with parent_net_id == 0.
                            if hero_wire_id.is_none()
                                && ent.parent_net_id == 0
                                && world_pos[0] < 0.0
                            {
                                hero_wire_id = Some(ent.net_id);
                                hero_x_before_seam = Some(world_pos[0]);
                            }
                            if hero_wire_id == Some(ent.net_id)
                                && shard1.status().handoffs_received >= 1
                                && world_pos[0] > 3.5
                            {
                                hero_x_after_handoff = Some(world_pos[0]);
                            }
                        }
                    }
                    if let Some(hid) = hero_wire_id {
                        assert!(
                            !decoded.removed.contains(&hid),
                            "hero wire NetID must NEVER be emitted in removed across seamless handoff"
                        );
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => panic!("WebSocket unexpectedly closed during live shard handoff"),
                Err(_) => break,
            }
        }

        if shard0.status().handoffs_completed >= 1
            && shard1.status().handoffs_received >= 1
            && hero_x_after_handoff.is_some()
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }

    assert!(
        binary_frames_seen >= 2,
        "expected continuous 0xB1 binary frames over WebSocket, got {binary_frames_seen}"
    );
    assert!(
        hero_wire_id.is_some() && hero_x_before_seam.is_some_and(|x| x < 0.0),
        "expected hero to appear on Shard 0 in 0xB1 WebSocket deltas (wire_id={hero_wire_id:?}, before={hero_x_before_seam:?})"
    );
    assert!(
        shard0.status().handoffs_completed >= 1 && shard1.status().handoffs_received >= 1,
        "expected live TCP handoff Shard 0 -> Shard 1 (s0={:?}, s1={:?})",
        shard0.status(),
        shard1.status()
    );
    assert!(
        hero_x_after_handoff.is_some_and(|x| x > 3.5),
        "expected post-handoff WebSocket inputs routed to Shard 1 to advance hero past 3.5m (got {hero_x_after_handoff:?})"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while coordinator.status().checkpoints_stored < 1 {
        assert!(
            Instant::now() < deadline,
            "expected SQLite checkpoints stored on CoordinatorServer: {:?}",
            coordinator.status()
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    drop(ws_stream);
    proxy.shutdown();
    shard0.shutdown();
    shard1.shutdown();
    coordinator.shutdown();
}
