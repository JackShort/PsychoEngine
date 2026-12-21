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
