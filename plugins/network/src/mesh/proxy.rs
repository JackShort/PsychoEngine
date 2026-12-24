//! Edge Replication Proxy merging `SlabFrame` streams from multiple shards into
//! one unified `0xB1` client stream per connected seat.
//!
//! Clients never disconnect or observe entity despawn/respawn pops when entities
//! or seats migrate across shard seams:
//! - `ProxyNetIdTable` keeps wire `u32` NetIDs permanently bound to `GlobalNetId`s.
//! - `MeshProxy::ingest_slab` merges multi-shard slabs using deterministic
//!   `(authority_epoch DESC, authoritative DESC, owner_shard ASC)` conflict resolution
//!   and monotonic `global_epoch` guards against stale/lagging shards.
//! - `MeshProxy::project_seat_delta` projects a single visibility-redacted,
//!   spatially culled, dormancy-aware, starvation-fair, byte-budgeted `0xB1` binary
//!   delta stream with parent-before-child update ordering and child-before-parent
//!   removal ordering.

use crate::{
    codec::{
        BinaryDeltaFrame, BinaryEntityDelta, BinaryEvent, FLAG_BASELINE, FLAG_EVENTS,
        FLAG_PROJECTED, encode_delta,
    },
    mesh::protocol::{
        ForwardedInput, GlobalNetId, MeshEntity, MeshEvent, MeshMessage, MeshTopology, SeatRoute,
        ShardId, SlabFrame,
    },
    slab::QuantizedEntity,
};
use anyhow::{Result, bail};
use std::{
    cmp::Reverse,
    collections::{BTreeMap, BTreeSet, VecDeque},
};
use world::network_view::{RelevancyConfig, can_see, hierarchy_depths};

/// Maximum number of deduplicated recent `MeshEvent`s retained for seat delivery.
const MAX_RECENT_EVENTS: usize = 16_384;

/// Bijective table mapping globally unique mesh entity IDs (`GlobalNetId`) to
/// stable client-facing wire NetIDs (`1..`).
///
/// Because `GlobalNetId` never changes when an entity migrates between shards,
/// the assigned client-facing `u32` wire NetID remains invariant across handoffs.
#[derive(Clone, Debug)]
pub struct ProxyNetIdTable {
    global_to_wire: BTreeMap<GlobalNetId, u32>,
    wire_to_global: BTreeMap<u32, GlobalNetId>,
    wire_to_name: BTreeMap<u32, String>,
    next_wire_id: u32,
}

impl Default for ProxyNetIdTable {
    fn default() -> Self {
        Self::new()
    }
}

impl ProxyNetIdTable {
    pub fn new() -> Self {
        Self {
            global_to_wire: BTreeMap::new(),
            wire_to_global: BTreeMap::new(),
            wire_to_name: BTreeMap::new(),
            next_wire_id: 1,
        }
    }

    /// Return the existing wire NetID for `global_id`, or allocate a fresh `1..` ID.
    pub fn intern(&mut self, global_id: GlobalNetId, entity_id: &str) -> u32 {
        if let Some(&wire_id) = self.global_to_wire.get(&global_id) {
            if !entity_id.is_empty()
                && self
                    .wire_to_name
                    .get(&wire_id)
                    .is_none_or(|existing| existing != entity_id)
            {
                self.wire_to_name.insert(wire_id, entity_id.to_owned());
            }
            return wire_id;
        }
        let wire_id = self.next_wire_id;
        self.next_wire_id = self.next_wire_id.saturating_add(1);
        self.global_to_wire.insert(global_id, wire_id);
        self.wire_to_global.insert(wire_id, global_id);
        self.wire_to_name.insert(wire_id, entity_id.to_owned());
        wire_id
    }

    pub fn get_wire_id(&self, global_id: GlobalNetId) -> Option<u32> {
        self.global_to_wire.get(&global_id).copied()
    }

    pub fn get_global_id(&self, wire_id: u32) -> Option<GlobalNetId> {
        self.wire_to_global.get(&wire_id).copied()
    }

    pub fn get_name(&self, wire_id: u32) -> Option<&str> {
        self.wire_to_name.get(&wire_id).map(String::as_str)
    }

    /// Record `wire_id` in `introduced_names` and return `(wire_id, entity_id)` if
    /// this seat has not yet been introduced to it.
    pub fn introduce(
        &self,
        wire_id: u32,
        introduced_names: &mut BTreeSet<u32>,
    ) -> Option<(u32, String)> {
        if wire_id == 0 || introduced_names.contains(&wire_id) {
            return None;
        }
        let name = self.get_name(wire_id)?;
        introduced_names.insert(wire_id);
        Some((wire_id, name.to_owned()))
    }

    pub fn len(&self) -> usize {
        self.global_to_wire.len()
    }

    pub fn is_empty(&self) -> bool {
        self.global_to_wire.is_empty()
    }
}

/// Snapshot of per-seat replication telemetry for diagnostics and tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SeatProxyStats {
    pub ack: u32,
    pub next_seq: u32,
    pub generation: u32,
    pub baseline_entities: usize,
    pub introduced_names: usize,
    pub total_delivered: u64,
    pub total_deferred: u64,
    pub dormant_skipped: u64,
}

#[derive(Clone, Debug)]
struct SeatState {
    route: SeatRoute,
    team: Option<String>,
    generation: u32,
    ack: u32,
    next_seq: u32,
    last_handoff_tick: u32,
    has_baseline: bool,
    last_tick: u32,
    last_event_seq: u64,
    introduced_names: BTreeSet<u32>,
    sent_baselines: BTreeMap<u32, QuantizedEntity>,
    starvation: BTreeMap<u32, f32>,
    total_delivered: u64,
    total_deferred: u64,
    dormant_skipped: u64,
}

impl SeatState {
    fn new(
        seat: u8,
        client_id: String,
        initial_shard: ShardId,
        team: Option<String>,
        generation: u32,
    ) -> Self {
        Self {
            route: SeatRoute {
                seat,
                client_id,
                owner_shard: initial_shard,
                handoff_epoch: 0,
                visible_shards: vec![initial_shard],
            },
            team,
            generation,
            ack: 0,
            next_seq: 1,
            last_handoff_tick: 0,
            has_baseline: false,
            last_tick: 0,
            last_event_seq: 0,
            introduced_names: BTreeSet::new(),
            sent_baselines: BTreeMap::new(),
            starvation: BTreeMap::new(),
            total_delivered: 0,
            total_deferred: 0,
            dormant_skipped: 0,
        }
    }
}

/// Edge Replication Proxy aggregating `SlabFrame` streams from `N` backend shards
/// and projecting one seamless `0xB1` binary delta stream per connected client seat.
#[derive(Clone, Debug, Default)]
pub struct MeshProxy {
    net_ids: ProxyNetIdTable,
    shard_entities: BTreeMap<ShardId, BTreeMap<GlobalNetId, MeshEntity>>,
    shard_ticks: BTreeMap<ShardId, u32>,
    shard_digests: BTreeMap<ShardId, String>,
    shard_topology_versions: BTreeMap<ShardId, u64>,
    merged: BTreeMap<GlobalNetId, MeshEntity>,
    global_epoch: BTreeMap<GlobalNetId, u32>,
    seen_event_ids: BTreeSet<String>,
    recent_events: VecDeque<(u64, MeshEvent)>,
    next_event_seq: u64,
    seats: BTreeMap<u8, SeatState>,
    seat_generations: BTreeMap<u8, u32>,
}

impl MeshProxy {
    pub fn new() -> Self {
        Self::default()
    }

    /// Ingest a per-tick `SlabFrame` emitted by a backend shard, resolving cross-shard
    /// overlap conflicts deterministically and guarding against stale/lagging shards.
    pub fn ingest_slab(&mut self, frame: SlabFrame) {
        if let Some(&prev_tick) = self.shard_ticks.get(&frame.shard)
            && frame.tick < prev_tick
        {
            return;
        }
        self.shard_ticks.insert(frame.shard, frame.tick);
        self.shard_digests.insert(frame.shard, frame.digest);
        self.shard_topology_versions
            .insert(frame.shard, frame.topology_version);

        // Deduplicate and record recent events across shards.
        for ev in frame.events {
            if self.seen_event_ids.insert(ev.id.clone()) {
                self.next_event_seq = self.next_event_seq.saturating_add(1);
                if self.recent_events.len() >= MAX_RECENT_EVENTS
                    && let Some((_, oldest)) = self.recent_events.pop_front()
                {
                    self.seen_event_ids.remove(&oldest.id);
                }
                self.recent_events.push_back((self.next_event_seq, ev));
            }
        }

        let mut dirty_gids: BTreeSet<GlobalNetId> = BTreeSet::new();

        // 1. Upsert incoming entities from `frame.shard`, ignoring stale epochs.
        for ent in frame.entities {
            let gid = ent.global_id;
            let current_min_epoch = self.global_epoch.get(&gid).copied();
            if let Some(min_epoch) = current_min_epoch
                && ent.authority_epoch < min_epoch
            {
                // Stale update from a lagging shard: never resurrect or overwrite.
                continue;
            }

            let advanced_epoch = current_min_epoch.is_none_or(|e| ent.authority_epoch > e);
            self.global_epoch.insert(gid, ent.authority_epoch);

            // If this entity advanced to a strictly higher epoch, prune obsolete
            // lower-epoch copies still sitting in lagging shards' tables so a later
            // delete on the new owner can never resurrect an old shard's copy.
            if advanced_epoch {
                for (&other_shard, table) in &mut self.shard_entities {
                    if other_shard != frame.shard
                        && let Some(old) = table.get(&gid)
                        && old.authority_epoch < ent.authority_epoch
                    {
                        table.remove(&gid);
                    }
                }
            }

            self.net_ids.intern(gid, &ent.id);
            self.shard_entities
                .entry(frame.shard)
                .or_default()
                .insert(gid, ent);
            dirty_gids.insert(gid);
        }

        // 2. Process removals scoped strictly to `frame.shard`.
        //    If another shard currently owns `gid` at a valid epoch, `gid` remains
        //    smoothly in `merged` with ZERO removal emitted to clients!
        for gid in frame.removed {
            let removed_ent = self
                .shard_entities
                .get_mut(&frame.shard)
                .and_then(|table| table.remove(&gid));

            if let Some(removed) = removed_ent {
                let min_epoch = self.global_epoch.get(&gid).copied().unwrap_or(0);
                // If the authoritative owner at the current epoch deleted `gid`,
                // purge any non-authoritative ghosts at `<= removed.authority_epoch`
                // so stale ghosts cannot keep a deleted entity alive.
                if removed.authoritative && removed.authority_epoch >= min_epoch {
                    let has_successor = self.shard_entities.values().any(|table| {
                        table.get(&gid).is_some_and(|other| {
                            other.authority_epoch > removed.authority_epoch
                                || (other.authority_epoch == removed.authority_epoch
                                    && other.authoritative)
                        })
                    });
                    if !has_successor {
                        for table in self.shard_entities.values_mut() {
                            if table
                                .get(&gid)
                                .is_some_and(|e| e.authority_epoch <= removed.authority_epoch)
                            {
                                table.remove(&gid);
                            }
                        }
                        // Bump `global_epoch` so lagging packets at `removed.authority_epoch`
                        // can never resurrect the deleted entity, while a higher-epoch
                        // handoff (`removed.authority_epoch + 1`) is still accepted.
                        let next_min = removed.authority_epoch.saturating_add(1);
                        let entry = self.global_epoch.entry(gid).or_insert(0);
                        if *entry < next_min {
                            *entry = next_min;
                        }
                    }
                } else {
                    // Check if no shard holds a valid entry anymore; if so bump epoch
                    // so the just-removed entry cannot be resurrected by a lagging packet.
                    let any_remaining = self.shard_entities.values().any(|table| {
                        table
                            .get(&gid)
                            .is_some_and(|e| e.authority_epoch >= min_epoch)
                    });
                    if !any_remaining {
                        let next_min = removed.authority_epoch.saturating_add(1);
                        let entry = self.global_epoch.entry(gid).or_insert(0);
                        if *entry < next_min {
                            *entry = next_min;
                        }
                    }
                }
            }
            dirty_gids.insert(gid);
        }

        // 3. Recompute merged winners for all touched entities.
        for gid in dirty_gids {
            self.recompute_merged(gid);
        }
    }

    fn recompute_merged(&mut self, gid: GlobalNetId) {
        let min_epoch = self.global_epoch.get(&gid).copied().unwrap_or(0);
        let mut winner: Option<&MeshEntity> = None;
        for table in self.shard_entities.values() {
            if let Some(candidate) = table.get(&gid) {
                if candidate.authority_epoch < min_epoch {
                    continue;
                }
                let better = match winner {
                    None => true,
                    Some(cur) => entity_priority_key(candidate) > entity_priority_key(cur),
                };
                if better {
                    winner = Some(candidate);
                }
            }
        }
        if let Some(ent) = winner.cloned() {
            self.net_ids.intern(gid, &ent.id);
            self.merged.insert(gid, ent);
        } else {
            self.merged.remove(&gid);
        }
    }

    /// Register (or re-register) a client seat routed initially to `initial_shard`.
    pub fn register_seat(
        &mut self,
        seat: u8,
        client_id: String,
        initial_shard: ShardId,
        team: Option<String>,
    ) {
        let generation = *self
            .seat_generations
            .entry(seat)
            .and_modify(|g| *g = g.saturating_add(1))
            .or_insert(1);
        self.seats.insert(
            seat,
            SeatState::new(seat, client_id, initial_shard, team, generation),
        );
    }

    /// Remove a disconnected client seat from the proxy.
    pub fn unregister_seat(&mut self, seat: u8) {
        self.seats.remove(&seat);
    }

    /// Atomically migrate `seat`'s authoritative owner shard without resetting its
    /// client baseline, wire NetID bindings, or connection state.
    ///
    /// Returns `true` when applied (`epoch >= route.handoff_epoch`), or `false` if the
    /// seat is unknown or the migration notification carries a stale epoch.
    pub fn apply_seat_migration(
        &mut self,
        seat: u8,
        new_owner: ShardId,
        epoch: u32,
        handoff_tick: u32,
    ) -> bool {
        let Some(state) = self.seats.get_mut(&seat) else {
            return false;
        };
        if epoch < state.route.handoff_epoch {
            return false;
        }
        state.route.owner_shard = new_owner;
        state.route.handoff_epoch = epoch;
        state.last_handoff_tick = handoff_tick;
        if !state.route.visible_shards.contains(&new_owner) {
            state.route.visible_shards.push(new_owner);
            state.route.visible_shards.sort();
            state.route.visible_shards.dedup();
        }
        true
    }

    /// Route an incoming client seat input to its current authoritative `owner_shard`
    /// and advance the seat's `ack` / `next_seq` counters.
    pub fn route_seat_input(&mut self, input: ForwardedInput) -> Result<(ShardId, ForwardedInput)> {
        let Some(state) = self.seats.get_mut(&input.seat) else {
            bail!("seat {} is not registered", input.seat);
        };
        if input.sequence > state.ack {
            state.ack = input.sequence;
        }
        state.next_seq = state.next_seq.max(input.sequence.saturating_add(1));
        Ok((state.route.owner_shard, input))
    }

    /// Compute the sorted list of shards intersecting the viewer's interest sphere,
    /// store it in `SeatRoute.visible_shards`, and return it.
    pub fn update_seat_subscriptions(
        &mut self,
        seat: u8,
        viewer_pos: [f32; 3],
        radius: f32,
        topology: &MeshTopology,
    ) -> Vec<ShardId> {
        let mut shards = topology.shards_intersecting_sphere(viewer_pos, radius);
        shards.sort();
        shards.dedup();
        if let Some(state) = self.seats.get_mut(&seat) {
            state.route.visible_shards = shards.clone();
        }
        shards
    }

    /// Convenience dispatcher for S2S `MeshMessage` variants consumed by an edge proxy.
    pub fn apply_message(&mut self, msg: MeshMessage) -> Result<Option<(ShardId, ForwardedInput)>> {
        match msg {
            MeshMessage::SlabFrame(frame) => {
                self.ingest_slab(frame);
                Ok(None)
            }
            MeshMessage::SeatOwnerChanged {
                seat,
                new_owner,
                epoch,
                handoff_tick,
            } => {
                self.apply_seat_migration(seat, new_owner, epoch, handoff_tick);
                Ok(None)
            }
            MeshMessage::SeatInput(input) => self.route_seat_input(input).map(Some),
            _ => Ok(None),
        }
    }

    /// Project a unified, visibility-redacted, byte-budgeted `0xB1` binary delta
    /// frame for `seat` across all ingested backend shards.
    pub fn project_seat_delta(
        &mut self,
        seat: u8,
        viewer_pos: [f32; 3],
        viewer_forward: [f32; 3],
        relevancy: &RelevancyConfig,
        tick: u32,
    ) -> Result<Vec<u8>> {
        if !self.seats.contains_key(&seat) {
            bail!("seat {seat} is not registered");
        }

        let seat_team = self.seats[&seat].team.clone();
        let viewer_seat = Some(usize::from(seat));

        // 1. Visibility redaction across all merged entities.
        let mut allowed: BTreeSet<GlobalNetId> = BTreeSet::new();
        for (&gid, ent) in &self.merged {
            if can_see(
                ent.visibility,
                ent.owner_seat.map(usize::from),
                ent.team.as_deref(),
                viewer_seat,
                seat_team.as_deref(),
            ) {
                allowed.insert(gid);
            }
        }

        // 2. Spatial radius culling (`distance <= relevancy.radius` or owned by `seat`).
        let radius = relevancy.radius.max(0.0);
        let radius_sq = radius * radius;
        let mut relevant: BTreeSet<GlobalNetId> = BTreeSet::new();
        for &gid in &allowed {
            let ent = &self.merged[&gid];
            if ent.owner_seat == Some(seat) {
                relevant.insert(gid);
                continue;
            }
            let p = ent.world_pos();
            let dx = p[0] - viewer_pos[0];
            let dy = p[1] - viewer_pos[1];
            let dz = p[2] - viewer_pos[2];
            if dx * dx + dy * dy + dz * dz <= radius_sq {
                relevant.insert(gid);
            }
        }

        // 3. Parent promotion & hierarchy integrity:
        //    - Promote visible ancestor chains into `relevant` so children never arrive
        //      without their parent.
        //    - Omit children whose ancestor is missing or forbidden by visibility rules.
        let mut promoted: BTreeSet<GlobalNetId> = BTreeSet::new();
        let mut blocked_children: BTreeSet<GlobalNetId> = BTreeSet::new();
        for &gid in &relevant {
            let mut cur = self.merged[&gid].parent_global_id;
            let mut chain = Vec::new();
            let mut visited = BTreeSet::new();
            visited.insert(gid);
            let mut blocked = false;
            while let Some(parent_gid) = cur {
                // What lies above a promoted entity is promoted with it.
                if promoted.contains(&parent_gid) || !visited.insert(parent_gid) {
                    break;
                }
                if !allowed.contains(&parent_gid) {
                    blocked = true;
                    break;
                }
                chain.push(parent_gid);
                cur = self
                    .merged
                    .get(&parent_gid)
                    .and_then(|e| e.parent_global_id);
            }
            if blocked {
                blocked_children.insert(gid);
            } else {
                promoted.extend(chain);
            }
        }
        for gid in blocked_children {
            relevant.remove(&gid);
        }
        relevant.extend(promoted);

        // Map relevant entities to their stable wire NetIDs.
        let mut relevant_wires: BTreeMap<u32, GlobalNetId> = BTreeMap::new();
        for &gid in &relevant {
            let wire_id = self.net_ids.intern(gid, &self.merged[&gid].id);
            relevant_wires.insert(wire_id, gid);
        }

        // Snapshot metadata and prepare per-seat state.
        let server_tick = self.max_shard_tick().max(tick);
        let seat_state = self.seats.get_mut(&seat).unwrap();
        let is_baseline = !seat_state.has_baseline;
        let from_tick = if is_baseline { 0 } else { seat_state.last_tick };

        // 4. Compute removals (previously sent wire IDs no longer in `relevant`),
        //    ordered child-before-parent (hierarchy depth DESC, wire_id ASC).
        let mut removed_net_ids: Vec<u32> = seat_state
            .sent_baselines
            .keys()
            .copied()
            .filter(|wire_id| !relevant_wires.contains_key(wire_id))
            .collect();
        let depths = hierarchy_depths(removed_net_ids.iter().copied(), |wire_id| {
            let parent = seat_state.sent_baselines.get(&wire_id)?.parent_net_id;
            (parent != 0).then_some(parent)
        });
        removed_net_ids.sort_by(|a, b| depths[b].cmp(&depths[a]).then_with(|| a.cmp(b)));
        for &wire_id in &removed_net_ids {
            seat_state.sent_baselines.remove(&wire_id);
            seat_state.starvation.remove(&wire_id);
        }

        // 5. Gather undelivered deduplicated events for this seat.
        let mut pending_events: Vec<MeshEvent> = Vec::new();
        let mut newest_event_seq = seat_state.last_event_seq;
        for (seq, ev) in &self.recent_events {
            if *seq > seat_state.last_event_seq {
                pending_events.push(ev.clone());
                newest_event_seq = newest_event_seq.max(*seq);
            }
        }
        pending_events.sort_by(|a, b| a.tick.cmp(&b.tick).then_with(|| a.id.cmp(&b.id)));
        let events: Vec<BinaryEvent> = pending_events.iter().map(BinaryEvent::from).collect();

        // 6. Build candidate deltas, dormancy filtering, and deterministic priority scores.
        let cos_cone = relevancy.view_cone_degrees.to_radians().cos();
        let fwd_vec = glam::Vec3::from_array(viewer_forward).normalize_or_zero();
        let cell_size = relevancy.cell_size.max(1.0);

        struct Candidate {
            gid: GlobalNetId,
            quantized: QuantizedEntity,
            delta: BinaryEntityDelta,
            score: f32,
        }

        let mut candidates: BTreeMap<u32, Candidate> = BTreeMap::new();
        for (&wire_id, &gid) in &relevant_wires {
            let ent = &self.merged[&gid];
            let parent_wire_id = ent
                .parent_global_id
                .and_then(|pgid| self.net_ids.get_wire_id(pgid))
                .unwrap_or(0);
            let prev = seat_state.sent_baselines.get(&wire_id);

            if let Some(prev_ent) = prev
                && matches_baseline(ent, parent_wire_id, prev_ent)
            {
                if relevancy.dormancy_ticks > 0
                    && ent.sleeping
                    && tick.saturating_sub(ent.last_changed_tick) >= relevancy.dormancy_ticks
                {
                    seat_state.dormant_skipped = seat_state.dormant_skipped.saturating_add(1);
                }
                seat_state.starvation.remove(&wire_id);
                continue;
            }

            let quantized = ent.to_quantized(wire_id, parent_wire_id);
            let Some(delta) = BinaryEntityDelta::from_quantized(
                &quantized,
                prev,
                Some(&quantized.components),
                prev.map(|p| &p.components),
            ) else {
                seat_state.starvation.remove(&wire_id);
                continue;
            };

            let p = ent.world_pos();
            let diff = glam::Vec3::from_array(p) - glam::Vec3::from_array(viewer_pos);
            let dist = diff.length();
            let dist_score = 1.0 / (1.0 + dist / cell_size);
            let in_cone = if dist > 0.01 && fwd_vec.length_squared() > 0.5 {
                (diff / dist).dot(fwd_vec) >= cos_cone
            } else {
                true
            };
            let cone_mult = if in_cone {
                relevancy.view_cone_boost
            } else {
                1.0
            };
            let owner_mult = if ent.owner_seat == Some(seat) {
                relevancy.owner_boost
            } else {
                1.0
            };
            let creation_bonus = if prev.is_none() { 2.0 } else { 0.0 };
            let base_priority = dist_score * cone_mult * owner_mult + creation_bonus;
            let accumulated = seat_state
                .starvation
                .get(&wire_id)
                .copied()
                .unwrap_or(0.0)
                + base_priority;
            seat_state.starvation.insert(wire_id, accumulated);

            candidates.insert(
                wire_id,
                Candidate {
                    gid,
                    quantized,
                    delta,
                    score: accumulated,
                },
            );
        }

        // 7. Sort candidates descending by deterministic quantized accumulated priority.
        let mut ranked: Vec<(u32, u64)> = candidates
            .iter()
            .map(|(&wire_id, c)| (wire_id, (c.score.max(0.0) * 1000.0).round() as u64))
            .collect();
        ranked.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

        let mut priority_rank: BTreeMap<u32, usize> = BTreeMap::new();
        for (idx, &(wire_id, _)) in ranked.iter().enumerate() {
            priority_rank.insert(wire_id, idx);
        }

        // 8. Pack under `relevancy.byte_budget` with exact 0xB1 byte accounting,
        //    ensuring any selected child atomically packs its pending ancestor chain.
        let base_fixed_bytes = exact_frame_overhead(
            from_tick,
            tick,
            server_tick,
            seat_state.ack,
            seat_state.next_seq,
            seat_state.generation,
            &removed_net_ids,
            &events,
        );
        let budget = relevancy.byte_budget;

        let mut selected_set: BTreeSet<u32> = BTreeSet::new();
        let mut staged_names: BTreeSet<u32> = BTreeSet::new();
        let mut staged_name_bytes = 0usize;
        let mut staged_entity_bytes = 0usize;
        let mut deferred_count = 0u64;

        for &(wire_id, _) in &ranked {
            if selected_set.contains(&wire_id) {
                continue;
            }

            // Gather `wire_id` plus any unsent/pending ancestors in `candidates`.
            let mut bundle = Vec::new();
            let mut visited = BTreeSet::new();
            let mut cur = wire_id;
            while cur != 0 && visited.insert(cur) {
                if !selected_set.contains(&cur) && candidates.contains_key(&cur) {
                    bundle.push(cur);
                }
                cur = candidates
                    .get(&cur)
                    .map(|c| c.quantized.parent_net_id)
                    .or_else(|| {
                        seat_state
                            .sent_baselines
                            .get(&cur)
                            .map(|b| b.parent_net_id)
                    })
                    .unwrap_or(0);
            }

            // Compute exact incremental wire cost for `bundle` + any new name bindings.
            let mut add_entity_bytes = 0usize;
            let mut new_names: Vec<u32> = Vec::new();
            let mut add_name_bytes = 0usize;

            let mut consider_name = |nid: u32| {
                if nid == 0
                    || seat_state.introduced_names.contains(&nid)
                    || staged_names.contains(&nid)
                    || new_names.contains(&nid)
                {
                    return;
                }
                if let Some(name) = self.net_ids.get_name(nid) {
                    new_names.push(nid);
                    add_name_bytes +=
                        uvarint_len(u64::from(nid)) + uvarint_len(name.len() as u64) + name.len();
                }
            };

            for &id in &bundle {
                let cand = &candidates[&id];
                add_entity_bytes += cand.delta.estimated_bytes();
                consider_name(id);
                consider_name(cand.quantized.parent_net_id);
            }

            let next_name_count = staged_names.len() + new_names.len();
            let next_entity_count = selected_set.len() + bundle.len();
            let next_total_bytes = base_fixed_bytes
                + uvarint_len(next_name_count as u64)
                + staged_name_bytes
                + add_name_bytes
                + uvarint_len(next_entity_count as u64)
                + staged_entity_bytes
                + add_entity_bytes;

            if next_total_bytes <= budget {
                staged_name_bytes += add_name_bytes;
                staged_entity_bytes += add_entity_bytes;
                for nid in new_names {
                    staged_names.insert(nid);
                }
                for id in bundle {
                    selected_set.insert(id);
                }
            } else {
                deferred_count = deferred_count.saturating_add(1);
            }
        }

        // 9. Topological parent-before-child ordering of selected updates.
        let mut selected_net_ids: Vec<u32> = selected_set.into_iter().collect();
        let depths = hierarchy_depths(selected_net_ids.iter().map(|id| candidates[id].gid), |gid| {
            self.merged.get(&gid)?.parent_global_id.filter(|parent| self.merged.contains_key(parent))
        });
        selected_net_ids.sort_by(|a, b| {
            depths[&candidates[a].gid]
                .cmp(&depths[&candidates[b].gid])
                .then_with(|| priority_rank.get(a).cmp(&priority_rank.get(b)))
                .then_with(|| a.cmp(b))
        });

        // 10. Commit selected entities to seat baseline, introduce names once,
        //     and clear starvation for delivered entities.
        let mut names: Vec<(u32, String)> = Vec::with_capacity(staged_names.len());
        let mut entities: Vec<BinaryEntityDelta> = Vec::with_capacity(selected_net_ids.len());
        for wire_id in selected_net_ids {
            let cand = candidates.remove(&wire_id).unwrap();
            if let Some(binding) = self
                .net_ids
                .introduce(wire_id, &mut seat_state.introduced_names)
            {
                names.push(binding);
            }
            if cand.quantized.parent_net_id != 0
                && let Some(binding) = self
                    .net_ids
                    .introduce(cand.quantized.parent_net_id, &mut seat_state.introduced_names)
            {
                names.push(binding);
            }
            seat_state.sent_baselines.insert(wire_id, cand.quantized);
            seat_state.starvation.remove(&wire_id);
            seat_state.total_delivered = seat_state.total_delivered.saturating_add(1);
            entities.push(cand.delta);
        }

        seat_state.total_deferred = seat_state.total_deferred.saturating_add(deferred_count);
        seat_state.has_baseline = true;
        seat_state.last_tick = tick;
        seat_state.last_event_seq = newest_event_seq;

        // 11. Compute per-seat projected view digest (strictly over visible baseline).
        let digest = projected_view_digest(tick, seat, &seat_state.sent_baselines);

        let mut flags = FLAG_PROJECTED;
        if is_baseline {
            flags |= FLAG_BASELINE;
        }
        if !events.is_empty() {
            flags |= FLAG_EVENTS;
        }

        let frame = BinaryDeltaFrame {
            flags,
            from_tick,
            to_tick: tick,
            server_tick,
            ack: seat_state.ack,
            next_seq: seat_state.next_seq,
            seat,
            generation: seat_state.generation,
            digest,
            names,
            entities,
            removed: removed_net_ids,
            state_json: None,
            events,
            clock_json: None,
            commits: Vec::new(),
            ack_seq: None,
            ack_tick: None,
        };

        encode_delta(&frame)
    }

    /// Inspect the current merged entity for `id`, if present on any shard.
    pub fn merged_entity(&self, id: GlobalNetId) -> Option<&MeshEntity> {
        self.merged.get(&id)
    }

    /// Look up the stable client-facing wire NetID (`1..`) assigned to `id`.
    pub fn wire_id(&self, id: GlobalNetId) -> Option<u32> {
        self.net_ids.get_wire_id(id)
    }

    /// Reverse-lookup the `GlobalNetId` for a client-facing wire NetID.
    pub fn global_id(&self, wire_id: u32) -> Option<GlobalNetId> {
        self.net_ids.get_global_id(wire_id)
    }

    /// Inspect the current routing record for `seat`.
    pub fn seat_route(&self, seat: u8) -> Option<&SeatRoute> {
        self.seats.get(&seat).map(|s| &s.route)
    }

    /// Inspect per-seat delivery, deferral, dormancy, and sequence telemetry.
    pub fn seat_stats(&self, seat: u8) -> Option<SeatProxyStats> {
        self.seats.get(&seat).map(|s| SeatProxyStats {
            ack: s.ack,
            next_seq: s.next_seq,
            generation: s.generation,
            baseline_entities: s.sent_baselines.len(),
            introduced_names: s.introduced_names.len(),
            total_delivered: s.total_delivered,
            total_deferred: s.total_deferred,
            dormant_skipped: s.dormant_skipped,
        })
    }

    pub fn net_id_table(&self) -> &ProxyNetIdTable {
        &self.net_ids
    }

    pub fn merged_len(&self) -> usize {
        self.merged.len()
    }

    pub fn shard_tick(&self, shard: ShardId) -> Option<u32> {
        self.shard_ticks.get(&shard).copied()
    }

    pub fn shard_digest(&self, shard: ShardId) -> Option<&str> {
        self.shard_digests.get(&shard).map(String::as_str)
    }

    pub fn global_epoch(&self, id: GlobalNetId) -> Option<u32> {
        self.global_epoch.get(&id).copied()
    }

    pub fn recent_events(&self) -> impl Iterator<Item = &MeshEvent> {
        self.recent_events.iter().map(|(_, ev)| ev)
    }

    fn max_shard_tick(&self) -> u32 {
        self.shard_ticks.values().copied().max().unwrap_or(0)
    }
}

/// Deterministic conflict resolution key: `(authority_epoch DESC, authoritative DESC, owner_shard ASC)`.
#[inline]
fn entity_priority_key(e: &MeshEntity) -> (u32, bool, Reverse<ShardId>) {
    (e.authority_epoch, e.authoritative, Reverse(e.owner_shard))
}

/// Zero-allocation check whether `ent` matches a seat's already-delivered baseline.
#[inline]
fn matches_baseline(ent: &MeshEntity, parent_wire_id: u32, prev: &QuantizedEntity) -> bool {
    ent.pos == prev.pos
        && ent.rot == prev.rot
        && ent.scale == prev.scale
        && ent.visible == prev.visible
        && ent.clip == prev.clip
        && ent.seconds_ms == prev.seconds_ms
        && ent.tint == prev.tint
        && ent.emission == prev.emission
        && ent.opacity == prev.opacity
        && parent_wire_id == prev.parent_net_id
        && ent.components == prev.components
}

#[inline]
fn uvarint_len(mut v: u64) -> usize {
    let mut n = 1usize;
    while v >= 0x80 {
        v >>= 7;
        n += 1;
    }
    n
}

#[allow(clippy::too_many_arguments)]
fn exact_frame_overhead(
    from_tick: u32,
    to_tick: u32,
    server_tick: u32,
    ack: u32,
    next_seq: u32,
    generation: u32,
    removed: &[u32],
    events: &[BinaryEvent],
) -> usize {
    // 3 (magic, ver, flags) + 1 (seat) + 33 (1-byte length + 32-byte raw blake3 digest)
    let mut bytes = 37
        + uvarint_len(u64::from(from_tick))
        + uvarint_len(u64::from(to_tick))
        + uvarint_len(u64::from(server_tick))
        + uvarint_len(u64::from(ack))
        + uvarint_len(u64::from(next_seq))
        + uvarint_len(u64::from(generation))
        + uvarint_len(removed.len() as u64);

    for &nid in removed {
        bytes += uvarint_len(u64::from(nid));
    }

    if !events.is_empty() {
        bytes += uvarint_len(events.len() as u64);
        for ev in events {
            bytes += uvarint_len(u64::from(ev.tick))
                + uvarint_len(ev.id.len() as u64)
                + ev.id.len()
                + uvarint_len(ev.kind.len() as u64)
                + ev.kind.len()
                + uvarint_len(ev.detail.len() as u64)
                + ev.detail.len();
        }
    }

    bytes
}

fn projected_view_digest(
    tick: u32,
    seat: u8,
    baselines: &BTreeMap<u32, QuantizedEntity>,
) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&tick.to_le_bytes());
    hasher.update(&[seat]);
    for (&nid, ent) in baselines {
        hasher.update(&nid.to_le_bytes());
        hasher.update(&ent.state_hash.to_le_bytes());
        for c in ent.pos {
            hasher.update(&c.to_le_bytes());
        }
        hasher.update(&ent.rot.to_le_bytes());
        for s in ent.scale {
            hasher.update(&s.to_le_bytes());
        }
        hasher.update(&[u8::from(ent.visible)]);
        hasher.update(ent.clip.as_bytes());
        hasher.update(&ent.seconds_ms.to_le_bytes());
        hasher.update(&ent.tint);
        hasher.update(&ent.emission.to_le_bytes());
        hasher.update(&[ent.opacity]);
        hasher.update(&ent.parent_net_id.to_le_bytes());
        if !ent.components.is_empty()
            && let Ok(bytes) = serde_json::to_vec(&ent.components)
        {
            hasher.update(&bytes);
        }
    }
    hasher.finalize().to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        codec::decode_delta,
        mesh::protocol::{CellBounds, ShardAssignment},
        slab::{BIT_POS, BIT_POS_DELTA, pack_quat_smallest_three, quantize_pos},
    };
    use serde_json::json;
    use world::network_view::Visibility;

    fn make_entity(
        gid: GlobalNetId,
        id: &str,
        owner_shard: ShardId,
        epoch: u32,
        pos: [f32; 3],
        tick: u32,
    ) -> MeshEntity {
        MeshEntity {
            global_id: gid,
            id: id.to_owned(),
            owner_shard,
            authority_epoch: epoch,
            authoritative: true,
            pos: quantize_pos(pos),
            rot: pack_quat_smallest_three([0.0, 0.0, 0.0, 1.0]),
            scale: [1000, 1000, 1000],
            visible: true,
            clip: String::new(),
            seconds_ms: 0,
            tint: [255, 255, 255],
            emission: 256,
            opacity: 255,
            parent_global_id: None,
            parent_id: None,
            components: BTreeMap::new(),
            state_hash: 0,
            last_changed_tick: tick,
            sleeping: false,
            owner_seat: None,
            team: None,
            visibility: Visibility::All,
        }
    }

    fn make_slab(
        shard: ShardId,
        tick: u32,
        entities: Vec<MeshEntity>,
        removed: Vec<GlobalNetId>,
        events: Vec<MeshEvent>,
    ) -> SlabFrame {
        SlabFrame {
            shard,
            tick,
            topology_version: 1,
            digest: format!("shard-{}-tick-{tick}", shard.0),
            entities,
            removed,
            events,
        }
    }

    fn grid_2x2_topology(cell_size: f32) -> MeshTopology {
        let mut shards = BTreeMap::new();
        let specs = [
            (ShardId(0), [0, 0, 0], [0, 0, 0]),
            (ShardId(1), [1, 0, 0], [1, 0, 0]),
            (ShardId(2), [0, 0, 1], [0, 0, 1]),
            (ShardId(3), [1, 0, 1], [1, 0, 1]),
        ];
        for (shard, min, max) in specs {
            shards.insert(
                shard,
                ShardAssignment {
                    shard,
                    bounds: CellBounds::new(min, max),
                    address: format!("127.0.0.1:{}", 7000 + shard.0),
                    epoch: 1,
                },
            );
        }
        MeshTopology {
            version: 1,
            cell_size,
            shards,
        }
    }

    #[test]
    fn merges_two_and_four_shards_and_decodes_cleanly() {
        let mut proxy = MeshProxy::new();
        proxy.register_seat(0, "alice".into(), ShardId(0), None);

        // 2-shard merge with a duplicated event across shards.
        let shared_ev = MeshEvent {
            id: "ev-explosion-1".into(),
            tick: 1,
            kind: "fx".into(),
            detail: "boom".into(),
        };
        let e0 = make_entity(GlobalNetId::new(0, 1), "s0_a", ShardId(0), 1, [2.0, 0.0, 0.0], 1);
        let e1 = make_entity(GlobalNetId::new(1, 1), "s1_a", ShardId(1), 1, [8.0, 0.0, 0.0], 1);
        proxy.ingest_slab(make_slab(
            ShardId(0),
            1,
            vec![e0],
            vec![],
            vec![shared_ev.clone()],
        ));
        proxy.ingest_slab(make_slab(
            ShardId(1),
            1,
            vec![e1],
            vec![],
            vec![shared_ev],
        ));

        let rel = RelevancyConfig::default();
        let bin1 = proxy
            .project_seat_delta(0, [5.0, 0.0, 0.0], [0.0, 0.0, -1.0], &rel, 1)
            .unwrap();
        let frame1 = decode_delta(&bin1).unwrap();
        assert_ne!(frame1.flags & FLAG_PROJECTED, 0);
        assert_ne!(frame1.flags & FLAG_BASELINE, 0);
        assert_ne!(frame1.flags & FLAG_EVENTS, 0);
        assert_eq!(frame1.names.len(), 2);
        assert_eq!(frame1.entities.len(), 2);
        assert_eq!(frame1.events.len(), 1, "duplicate event across shards must dedupe");
        assert_eq!(frame1.events[0].id, "ev-explosion-1");

        // Expand to 4 shards on tick 2 (add shards 2 and 3 + move s0_a).
        let e0_t2 = make_entity(GlobalNetId::new(0, 1), "s0_a", ShardId(0), 1, [2.5, 0.0, 0.0], 2);
        let e2 = make_entity(GlobalNetId::new(2, 1), "s2_a", ShardId(2), 1, [2.0, 0.0, 8.0], 2);
        let e3 = make_entity(GlobalNetId::new(3, 1), "s3_a", ShardId(3), 1, [8.0, 0.0, 8.0], 2);
        proxy.ingest_slab(make_slab(ShardId(0), 2, vec![e0_t2], vec![], vec![]));
        proxy.ingest_slab(make_slab(ShardId(2), 2, vec![e2], vec![], vec![]));
        proxy.ingest_slab(make_slab(ShardId(3), 2, vec![e3], vec![], vec![]));

        let bin2 = proxy
            .project_seat_delta(0, [5.0, 0.0, 5.0], [0.0, 0.0, -1.0], &rel, 2)
            .unwrap();
        let frame2 = decode_delta(&bin2).unwrap();
        assert_eq!(frame2.flags & FLAG_BASELINE, 0, "second tick must not re-set baseline flag");
        assert_eq!(frame2.flags & FLAG_EVENTS, 0, "previously sent event must not repeat");
        assert!(frame2.events.is_empty());
        // Only the 2 newly arrived entities get name table entries; s0_a and s1_a are already known.
        assert_eq!(frame2.names.len(), 2);
        let new_names: BTreeSet<String> = frame2.names.iter().map(|(_, n)| n.clone()).collect();
        assert!(new_names.contains("s2_a") && new_names.contains("s3_a"));
        // s0_a moved + s2_a + s3_a created = 3 entity deltas (unchanged s1_a skipped!).
        assert_eq!(frame2.entities.len(), 3);
        assert_eq!(proxy.merged_len(), 4);
    }

    #[test]
    fn zero_pop_seamless_handoff_preserves_wire_id_without_removals() {
        let mut proxy = MeshProxy::new();
        proxy.register_seat(0, "pilot".into(), ShardId(0), None);
        let rel = RelevancyConfig::default();
        let gid = GlobalNetId::new(0, 42);

        // Tick 1: Shard 0 owns entity at x=10.0, epoch 1.
        let t1 = make_entity(gid, "rover", ShardId(0), 1, [10.0, 0.0, 0.0], 1);
        proxy.ingest_slab(make_slab(ShardId(0), 1, vec![t1], vec![], vec![]));
        let f1 = decode_delta(
            &proxy
                .project_seat_delta(0, [10.0, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 1)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(f1.entities.len(), 1);
        assert!(f1.removed.is_empty());
        let wire_id = f1.entities[0].net_id;
        assert_eq!(proxy.wire_id(gid), Some(wire_id));
        assert_eq!(f1.names, vec![(wire_id, "rover".to_owned())]);

        // Tick 2 (overlap tick): Shard 0 reports epoch 1 while Shard 1 takes over at epoch 2.
        let s0_overlap = make_entity(gid, "rover", ShardId(0), 1, [11.0, 0.0, 0.0], 2);
        let s1_takeover = make_entity(gid, "rover", ShardId(1), 2, [12.0, 0.0, 0.0], 2);
        proxy.ingest_slab(make_slab(ShardId(0), 2, vec![s0_overlap], vec![], vec![]));
        proxy.ingest_slab(make_slab(ShardId(1), 2, vec![s1_takeover], vec![], vec![]));

        let merged = proxy.merged_entity(gid).unwrap();
        assert_eq!(merged.owner_shard, ShardId(1));
        assert_eq!(merged.authority_epoch, 2);
        assert_eq!(merged.pos, quantize_pos([12.0, 0.0, 0.0]));

        let f2 = decode_delta(
            &proxy
                .project_seat_delta(0, [12.0, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 2)
                .unwrap(),
        )
        .unwrap();
        assert!(f2.removed.is_empty(), "overlap tick must emit ZERO removals");
        assert!(f2.names.is_empty(), "wire_id already introduced; must not re-announce");
        assert_eq!(f2.entities.len(), 1, "entity must never be duplicated on overlap tick");
        assert_eq!(f2.entities[0].net_id, wire_id, "wire net_id MUST remain identical across shards");
        assert_ne!(f2.entities[0].field_mask & (BIT_POS | BIT_POS_DELTA), 0);
        assert_eq!(f2.entities[0].pos, [2000, 0, 0]);

        // Tick 3: Shard 0 removes entity after handoff; Shard 1 updates position smoothly.
        let s1_t3 = make_entity(gid, "rover", ShardId(1), 2, [13.5, 0.0, 0.0], 3);
        proxy.ingest_slab(make_slab(ShardId(0), 3, vec![], vec![gid], vec![]));
        proxy.ingest_slab(make_slab(ShardId(1), 3, vec![s1_t3], vec![], vec![]));

        let f3 = decode_delta(
            &proxy
                .project_seat_delta(0, [13.5, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 3)
                .unwrap(),
        )
        .unwrap();
        assert!(
            f3.removed.is_empty(),
            "source shard cleanup must emit ZERO removals while destination owns entity"
        );
        assert!(f3.names.is_empty());
        assert_eq!(f3.entities.len(), 1);
        assert_eq!(f3.entities[0].net_id, wire_id);
        assert_eq!(f3.entities[0].pos, [1500, 0, 0]);

        // Tick 4: Stale lagging packet from Shard 0 carrying epoch 1 must be ignored.
        let stale_s0 = make_entity(gid, "rover", ShardId(0), 1, [1.0, 0.0, 0.0], 4);
        proxy.ingest_slab(make_slab(ShardId(0), 4, vec![stale_s0], vec![], vec![]));
        assert_eq!(proxy.merged_entity(gid).unwrap().owner_shard, ShardId(1));
        assert_eq!(
            proxy.merged_entity(gid).unwrap().pos,
            quantize_pos([13.5, 0.0, 0.0])
        );

        // Tick 5: Authoritative delete on Shard 1 followed by lagging shard packet must NOT resurrect.
        proxy.ingest_slab(make_slab(ShardId(1), 5, vec![], vec![gid], vec![]));
        assert!(proxy.merged_entity(gid).is_none());
        let stale_resurrect = make_entity(gid, "rover", ShardId(2), 2, [9.0, 0.0, 0.0], 5);
        proxy.ingest_slab(make_slab(
            ShardId(2),
            5,
            vec![stale_resurrect],
            vec![],
            vec![],
        ));
        assert!(
            proxy.merged_entity(gid).is_none(),
            "lagging shard at deleted epoch must never resurrect deleted entity"
        );

        let f5 = decode_delta(
            &proxy
                .project_seat_delta(0, [13.5, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 5)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(f5.removed, vec![wire_id]);
        assert!(f5.entities.is_empty());
    }

    #[test]
    fn conflict_resolution_prefers_epoch_then_authoritative_then_lower_shard() {
        let mut proxy = MeshProxy::new();
        let gid = GlobalNetId::new(0, 7);

        // Non-authoritative ghost on Shard 0 (epoch 2) vs authoritative entity on Shard 2 (epoch 2).
        let mut ghost_s0 = make_entity(gid, "crate", ShardId(0), 2, [1.0, 0.0, 0.0], 1);
        ghost_s0.authoritative = false;
        let auth_s2 = make_entity(gid, "crate", ShardId(2), 2, [2.0, 0.0, 0.0], 1);

        proxy.ingest_slab(make_slab(ShardId(0), 1, vec![ghost_s0], vec![], vec![]));
        proxy.ingest_slab(make_slab(ShardId(2), 1, vec![auth_s2], vec![], vec![]));
        assert_eq!(proxy.merged_entity(gid).unwrap().owner_shard, ShardId(2));

        // Same epoch & both authoritative -> lower `owner_shard` wins deterministically.
        let auth_s1 = make_entity(gid, "crate", ShardId(1), 2, [3.0, 0.0, 0.0], 1);
        proxy.ingest_slab(make_slab(ShardId(1), 1, vec![auth_s1], vec![], vec![]));
        assert_eq!(proxy.merged_entity(gid).unwrap().owner_shard, ShardId(1));

        // Higher epoch on Shard 3 beats all lower epochs regardless of shard ID.
        let auth_s3 = make_entity(gid, "crate", ShardId(3), 3, [4.0, 0.0, 0.0], 2);
        proxy.ingest_slab(make_slab(ShardId(3), 2, vec![auth_s3], vec![], vec![]));
        assert_eq!(proxy.merged_entity(gid).unwrap().owner_shard, ShardId(3));
        assert_eq!(proxy.merged_entity(gid).unwrap().authority_epoch, 3);
    }

    #[test]
    fn cross_shard_visibility_redaction_enforces_server_only_owner_and_team() {
        let mut proxy = MeshProxy::new();
        proxy.register_seat(0, "alice".into(), ShardId(0), Some("blue".into()));
        proxy.register_seat(1, "bob".into(), ShardId(1), Some("red".into()));
        proxy.register_seat(2, "neutral".into(), ShardId(0), None);

        let public_s0 = make_entity(GlobalNetId::new(0, 1), "public_flag", ShardId(0), 1, [2.0, 0.0, 0.0], 1);

        let mut server_secret = make_entity(GlobalNetId::new(1, 2), "vault_pin", ShardId(1), 1, [1.0, 0.0, 0.0], 1);
        server_secret.visibility = Visibility::ServerOnly;
        server_secret.owner_seat = Some(0);

        let mut seat0_hand = make_entity(GlobalNetId::new(1, 3), "s0_cards", ShardId(1), 1, [3.0, 0.0, 0.0], 1);
        seat0_hand.visibility = Visibility::Owner;
        seat0_hand.owner_seat = Some(0);

        let mut seat1_hand = make_entity(GlobalNetId::new(0, 4), "s1_cards", ShardId(0), 1, [3.0, 0.0, 0.0], 1);
        seat1_hand.visibility = Visibility::Owner;
        seat1_hand.owner_seat = Some(1);

        let mut blue_beacon = make_entity(GlobalNetId::new(2, 5), "blue_beacon", ShardId(2), 1, [4.0, 0.0, 0.0], 1);
        blue_beacon.visibility = Visibility::Team;
        blue_beacon.team = Some("blue".into());

        let mut red_beacon = make_entity(GlobalNetId::new(3, 6), "red_beacon", ShardId(3), 1, [4.0, 0.0, 0.0], 1);
        red_beacon.visibility = Visibility::Team;
        red_beacon.team = Some("red".into());

        let mut teamless_secret = make_entity(GlobalNetId::new(2, 7), "unassigned_team", ShardId(2), 1, [4.0, 0.0, 0.0], 1);
        teamless_secret.visibility = Visibility::Team;
        teamless_secret.team = None;

        let mut far_owned_s0 = make_entity(GlobalNetId::new(3, 8), "s0_far_drone", ShardId(3), 1, [500.0, 0.0, 0.0], 1);
        far_owned_s0.owner_seat = Some(0);

        let far_public = make_entity(GlobalNetId::new(3, 9), "far_public", ShardId(3), 1, [500.0, 0.0, 0.0], 1);

        proxy.ingest_slab(make_slab(ShardId(0), 1, vec![public_s0, seat1_hand], vec![], vec![]));
        proxy.ingest_slab(make_slab(ShardId(1), 1, vec![server_secret, seat0_hand], vec![], vec![]));
        proxy.ingest_slab(make_slab(ShardId(2), 1, vec![blue_beacon, teamless_secret], vec![], vec![]));
        proxy.ingest_slab(make_slab(ShardId(3), 1, vec![red_beacon, far_owned_s0, far_public], vec![], vec![]));

        let rel = RelevancyConfig {
            radius: 50.0,
            ..RelevancyConfig::default()
        };

        let visible_names = |proxy: &mut MeshProxy, seat: u8| -> BTreeSet<String> {
            let bytes = proxy
                .project_seat_delta(seat, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 1)
                .unwrap();
            let frame = decode_delta(&bytes).unwrap();
            frame.names.into_iter().map(|(_, n)| n).collect()
        };

        let s0 = visible_names(&mut proxy, 0);
        assert!(s0.contains("public_flag"));
        assert!(s0.contains("s0_cards"));
        assert!(s0.contains("blue_beacon"));
        assert!(s0.contains("s0_far_drone"), "owned entity must bypass spatial radius cull");
        assert!(!s0.contains("vault_pin"), "ServerOnly leaked to seat 0");
        assert!(!s0.contains("s1_cards"), "seat 1 Owner leaked to seat 0");
        assert!(!s0.contains("red_beacon"), "red Team leaked to blue seat 0");
        assert!(!s0.contains("unassigned_team"), "team=None Team entity leaked to seat 0");
        assert!(!s0.contains("far_public"), "out-of-radius public entity leaked");

        let s1 = visible_names(&mut proxy, 1);
        assert!(s1.contains("public_flag"));
        assert!(s1.contains("s1_cards"));
        assert!(s1.contains("red_beacon"));
        assert!(!s1.contains("vault_pin"));
        assert!(!s1.contains("s0_cards"));
        assert!(!s1.contains("blue_beacon"));
        assert!(!s1.contains("s0_far_drone"));

        let s2 = visible_names(&mut proxy, 2);
        assert_eq!(s2, BTreeSet::from(["public_flag".to_owned()]));
    }

    #[test]
    fn a_deep_chain_arrives_whole_with_every_parent_first_and_leaves_in_reverse() {
        for n in [40u32, 1024] {
            let mut proxy = MeshProxy::new();
            proxy.register_seat(0, "viewer".into(), ShardId(0), None);
            // Only the end is near, and the IDs run against the depth.
            let gid = |i: u32| GlobalNetId::new(0, n - i);
            let chain = (0..n)
                .map(|i| {
                    let x = if i + 1 == n { 1. } else { 80. };
                    let mut e = make_entity(gid(i), &format!("n{i}"), ShardId(0), 1, [x, 0., 0.], 1);
                    if i > 0 {
                        e.parent_global_id = Some(gid(i - 1));
                        e.parent_id = Some(format!("n{}", i - 1));
                    }
                    e
                })
                .collect();
            proxy.ingest_slab(make_slab(ShardId(0), 1, chain, vec![], vec![]));
            let rel = RelevancyConfig { radius: 25., byte_budget: 1 << 20, ..RelevancyConfig::default() };
            let mut seen = |x: f32, tick| {
                decode_delta(&proxy.project_seat_delta(0, [x, 0., 0.], [1., 0., 0.], &rel, tick).unwrap()).unwrap()
            };
            let came: Vec<u32> = seen(0., 1).entities.iter().map(|e| e.net_id).collect();
            let gone = seen(-500., 2).removed;
            let expected: Vec<u32> = (0..n).map(|i| proxy.wire_id(gid(i)).unwrap()).collect();
            assert_eq!(came, expected);
            assert!(gone.iter().rev().eq(&expected), "{gone:?}");
        }
    }

    #[test]
    fn cross_shard_parent_before_child_ordering_and_child_before_parent_removal() {
        let mut proxy = MeshProxy::new();
        proxy.register_seat(0, "viewer".into(), ShardId(0), None);

        let root_gid = GlobalNetId::new(0, 10);
        let mid_gid = GlobalNetId::new(1, 20);
        let leaf_gid = GlobalNetId::new(2, 30);

        // Place root BEYOND relevancy radius to verify parent promotion pulls it in!
        let root = make_entity(root_gid, "turret_base", ShardId(0), 1, [80.0, 0.0, 0.0], 1);

        let mut mid = make_entity(mid_gid, "turret_barrel", ShardId(1), 1, [40.0, 1.0, 0.0], 1);
        mid.parent_global_id = Some(root_gid);
        mid.parent_id = Some("turret_base".into());

        let mut leaf = make_entity(leaf_gid, "turret_tip", ShardId(2), 1, [5.0, 2.0, 0.0], 1);
        leaf.parent_global_id = Some(mid_gid);
        leaf.parent_id = Some("turret_barrel".into());

        // Also add a child of a ServerOnly parent to verify it is omitted (never orphaned).
        let secret_root_gid = GlobalNetId::new(0, 90);
        let mut secret_root = make_entity(secret_root_gid, "secret_root", ShardId(0), 1, [1.0, 0.0, 0.0], 1);
        secret_root.visibility = Visibility::ServerOnly;
        let mut orphan_child = make_entity(GlobalNetId::new(1, 91), "secret_child", ShardId(1), 1, [1.0, 1.0, 0.0], 1);
        orphan_child.parent_global_id = Some(secret_root_gid);
        orphan_child.parent_id = Some("secret_root".into());

        // Ingest leaf BEFORE mid BEFORE root to prove ordering is topological, not ingestion order.
        proxy.ingest_slab(make_slab(ShardId(2), 1, vec![leaf], vec![], vec![]));
        proxy.ingest_slab(make_slab(ShardId(1), 1, vec![mid, orphan_child], vec![], vec![]));
        proxy.ingest_slab(make_slab(ShardId(0), 1, vec![root, secret_root], vec![], vec![]));

        let rel = RelevancyConfig {
            radius: 25.0,
            ..RelevancyConfig::default()
        };
        let f1 = decode_delta(
            &proxy
                .project_seat_delta(0, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 1)
                .unwrap(),
        )
        .unwrap();

        let root_w = proxy.wire_id(root_gid).unwrap();
        let mid_w = proxy.wire_id(mid_gid).unwrap();
        let leaf_w = proxy.wire_id(leaf_gid).unwrap();
        let order: Vec<u32> = f1.entities.iter().map(|e| e.net_id).collect();
        assert_eq!(
            order,
            vec![root_w, mid_w, leaf_w],
            "parent must ALWAYS precede child across shards (and secret_child must be omitted)"
        );

        // Migrate root to Shard 1 and move all three -> parent-before-child still holds.
        let root_t2 = make_entity(root_gid, "turret_base", ShardId(1), 2, [81.0, 0.0, 0.0], 2);
        let mut mid_t2 = make_entity(mid_gid, "turret_barrel", ShardId(1), 1, [41.0, 1.0, 0.0], 2);
        mid_t2.parent_global_id = Some(root_gid);
        mid_t2.parent_id = Some("turret_base".into());
        let mut leaf_t2 = make_entity(leaf_gid, "turret_tip", ShardId(2), 1, [6.0, 2.0, 0.0], 2);
        leaf_t2.parent_global_id = Some(mid_gid);
        leaf_t2.parent_id = Some("turret_barrel".into());

        proxy.ingest_slab(make_slab(ShardId(0), 2, vec![], vec![root_gid], vec![]));
        proxy.ingest_slab(make_slab(ShardId(1), 2, vec![root_t2, mid_t2], vec![], vec![]));
        proxy.ingest_slab(make_slab(ShardId(2), 2, vec![leaf_t2], vec![], vec![]));

        let f2 = decode_delta(
            &proxy
                .project_seat_delta(0, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 2)
                .unwrap(),
        )
        .unwrap();
        assert!(f2.removed.is_empty());
        let order2: Vec<u32> = f2.entities.iter().map(|e| e.net_id).collect();
        assert_eq!(order2, vec![root_w, mid_w, leaf_w]);

        // Delete all 3 across their respective shards -> removals MUST be child-before-parent!
        proxy.ingest_slab(make_slab(ShardId(1), 3, vec![], vec![root_gid, mid_gid], vec![]));
        proxy.ingest_slab(make_slab(ShardId(2), 3, vec![], vec![leaf_gid], vec![]));

        let f3 = decode_delta(
            &proxy
                .project_seat_delta(0, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 3)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(
            f3.removed,
            vec![leaf_w, mid_w, root_w],
            "removals must ALWAYS be ordered child-before-parent"
        );
    }

    #[test]
    fn per_seat_byte_budget_and_starvation_fairness_across_four_shards() {
        let mut proxy = MeshProxy::new();
        proxy.register_seat(0, "commander".into(), ShardId(0), None);

        let budget = 360usize;
        let rel = RelevancyConfig {
            cell_size: 16.0,
            radius: 300.0,
            dormancy_ticks: 0,
            byte_budget: budget,
            ..RelevancyConfig::default()
        };

        let mut introduced_once: BTreeSet<u32> = BTreeSet::new();
        let mut delivered_ids: BTreeSet<u32> = BTreeSet::new();
        let mut total_entities = 0usize;

        for tick in 1..=45u32 {
            // 100 entities split evenly across 4 shards (25 per shard), all moving every tick.
            for shard_idx in 0..4u16 {
                let mut ents = Vec::with_capacity(25);
                for local in 0..25u32 {
                    let global_idx = usize::from(shard_idx) * 25 + local as usize;
                    let dist = (global_idx + 1) as f32 * 1.5;
                    let sign = if global_idx % 2 == 0 { -1.0 } else { 1.0 };
                    let pos = [
                        dist + tick as f32 * 0.05,
                        0.0,
                        sign * (local as f32 * 0.75),
                    ];
                    ents.push(make_entity(
                        GlobalNetId::new(shard_idx, local + 1),
                        &format!("u_{global_idx:03}"),
                        ShardId(shard_idx),
                        1,
                        pos,
                        tick,
                    ));
                }
                proxy.ingest_slab(make_slab(ShardId(shard_idx), tick, ents, vec![], vec![]));
            }
            total_entities = proxy.merged_len();

            let bytes = proxy
                .project_seat_delta(0, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, tick)
                .unwrap();
            assert!(
                bytes.len() <= budget,
                "tick {tick}: frame size {}B exceeded byte_budget {}B",
                bytes.len(),
                budget
            );

            let frame = decode_delta(&bytes).unwrap();
            for (nid, _) in &frame.names {
                assert!(
                    introduced_once.insert(*nid),
                    "wire_id {nid} was introduced more than once!"
                );
            }
            for ent in &frame.entities {
                delivered_ids.insert(ent.net_id);
            }
        }

        assert_eq!(total_entities, 100);
        let stats = proxy.seat_stats(0).unwrap();
        assert!(
            stats.total_deferred > 0,
            "tight 360B budget across 100 moving entities must trigger priority deferral"
        );
        assert_eq!(
            delivered_ids.len(),
            100,
            "starvation accumulation must guarantee all 100 entities across 4 shards get delivered"
        );
        assert_eq!(introduced_once.len(), 100);
    }

    #[test]
    fn transparent_seat_input_routing_migration_and_subscriptions() {
        let mut proxy = MeshProxy::new();
        proxy.register_seat(0, "runner".into(), ShardId(0), Some("blue".into()));

        let rel = RelevancyConfig::default();
        let ent = make_entity(GlobalNetId::new(0, 1), "runner", ShardId(0), 1, [5.0, 0.0, 0.0], 1);
        proxy.ingest_slab(make_slab(ShardId(0), 1, vec![ent], vec![], vec![]));

        // Initial baseline.
        let b1 = decode_delta(
            &proxy
                .project_seat_delta(0, [5.0, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 1)
                .unwrap(),
        )
        .unwrap();
        assert_ne!(b1.flags & FLAG_BASELINE, 0);
        assert_eq!(b1.generation, 1);

        // Route inputs before migration -> Shard 0.
        let (dst1, _) = proxy
            .route_seat_input(ForwardedInput {
                seat: 0,
                sequence: 1,
                tick: 1,
                payload: json!({"moveX": 1.0}),
            })
            .unwrap();
        let (dst2, _) = proxy
            .route_seat_input(ForwardedInput {
                seat: 0,
                sequence: 2,
                tick: 2,
                payload: json!({"moveX": 1.0}),
            })
            .unwrap();
        assert_eq!(dst1, ShardId(0));
        assert_eq!(dst2, ShardId(0));

        // Migrate seat 0 to Shard 1 at epoch 2.
        assert!(proxy.apply_seat_migration(0, ShardId(1), 2, 10));
        assert_eq!(proxy.seat_route(0).unwrap().owner_shard, ShardId(1));
        assert_eq!(proxy.seat_route(0).unwrap().handoff_epoch, 2);

        // Stale epoch 1 migration MUST be ignored.
        assert!(!proxy.apply_seat_migration(0, ShardId(0), 1, 11));
        assert_eq!(proxy.seat_route(0).unwrap().owner_shard, ShardId(1));

        // Same-or-higher epoch migration succeeds.
        assert!(proxy.apply_seat_migration(0, ShardId(2), 2, 12));
        assert_eq!(proxy.seat_route(0).unwrap().owner_shard, ShardId(2));

        // Inputs now transparently route to Shard 2 and update ack / next_seq.
        let (dst3, _) = proxy
            .route_seat_input(ForwardedInput {
                seat: 0,
                sequence: 3,
                tick: 3,
                payload: json!({"moveX": 0.5}),
            })
            .unwrap();
        assert_eq!(dst3, ShardId(2));

        // Migration did NOT reset baseline or generation.
        let b2 = decode_delta(
            &proxy
                .project_seat_delta(0, [5.0, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 3)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(b2.flags & FLAG_BASELINE, 0);
        assert_eq!(b2.generation, 1);
        assert_eq!(b2.ack, 3);
        assert_eq!(b2.next_seq, 4);

        // Interest sphere subscriptions against a 2x2 topology (cell_size = 64m).
        let topo = grid_2x2_topology(64.0);
        let near_center = proxy.update_seat_subscriptions(0, [32.0, 32.0, 32.0], 10.0, &topo);
        assert_eq!(near_center, vec![ShardId(0)]);
        assert_eq!(proxy.seat_route(0).unwrap().visible_shards, vec![ShardId(0)]);

        let near_corner = proxy.update_seat_subscriptions(0, [62.0, 32.0, 62.0], 10.0, &topo);
        assert_eq!(
            near_corner,
            vec![ShardId(0), ShardId(1), ShardId(2), ShardId(3)]
        );
        assert_eq!(proxy.seat_route(0).unwrap().visible_shards, near_corner);

        // Unregister removes seat and re-registering starts a fresh baseline & bumps generation.
        proxy.unregister_seat(0);
        assert!(proxy.seat_route(0).is_none());
        assert!(
            proxy
                .route_seat_input(ForwardedInput {
                    seat: 0,
                    sequence: 4,
                    tick: 4,
                    payload: json!({}),
                })
                .is_err()
        );
        proxy.register_seat(0, "runner-rejoined".into(), ShardId(1), None);
        let b3 = decode_delta(
            &proxy
                .project_seat_delta(0, [5.0, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 4)
                .unwrap(),
        )
        .unwrap();
        assert_ne!(b3.flags & FLAG_BASELINE, 0);
        assert_eq!(b3.generation, 2);
    }

    #[test]
    fn dormancy_skips_sleeping_unchanged_entities_until_dirty_again() {
        let mut proxy = MeshProxy::new();
        proxy.register_seat(0, "obs".into(), ShardId(0), None);
        let rel = RelevancyConfig {
            dormancy_ticks: 3,
            ..RelevancyConfig::default()
        };

        let gid = GlobalNetId::new(0, 5);
        let mut statue = make_entity(gid, "statue", ShardId(0), 1, [4.0, 0.0, 0.0], 1);
        statue.sleeping = true;
        proxy.ingest_slab(make_slab(ShardId(0), 1, vec![statue.clone()], vec![], vec![]));

        let f1 = decode_delta(
            &proxy
                .project_seat_delta(0, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 1)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(f1.entities.len(), 1);

        // Tick 5: sleeping & unchanged for 4 >= 3 ticks -> dormant skip.
        proxy.ingest_slab(make_slab(ShardId(0), 5, vec![statue], vec![], vec![]));
        let f5 = decode_delta(
            &proxy
                .project_seat_delta(0, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 5)
                .unwrap(),
        )
        .unwrap();
        assert!(f5.entities.is_empty());
        assert_eq!(proxy.seat_stats(0).unwrap().dormant_skipped, 1);

        // Tick 6: statue wakes up and moves -> delivered immediately!
        let awake = make_entity(gid, "statue", ShardId(0), 1, [4.5, 0.0, 0.0], 6);
        proxy.ingest_slab(make_slab(ShardId(0), 6, vec![awake], vec![], vec![]));
        let f6 = decode_delta(
            &proxy
                .project_seat_delta(0, [0.0, 0.0, 0.0], [1.0, 0.0, 0.0], &rel, 6)
                .unwrap(),
        )
        .unwrap();
        assert_eq!(f6.entities.len(), 1);
        assert_eq!(f6.entities[0].net_id, proxy.wire_id(gid).unwrap());
    }
}
