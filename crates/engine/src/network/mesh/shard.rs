//! Shard border ghosts, hysteresis crossing detection, atomic handoff & cross-shard intents.

use crate::network::{
    mesh::protocol::{
        BorderGhost, CellBounds, CellCoord, CrossShardIntent, EntitySubtreeSnapshot,
        ForwardedInput, GhostBatch, GlobalNetId, HandoffAck, HandoffOffer, HandoffReject,
        MeshEntity, MeshEvent, MeshTopology, ShardHealth, ShardId, SlabFrame, SubtreeEntityRecord,
    },
    slab::{pack_quat_smallest_three, quantize_pos, quantize_scale},
};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use world::network_view::Visibility;

/// Default spatial halo depth (in cells) mirrored across adjacent shard seams.
pub const DEFAULT_HALO_CELLS: i32 = 1;
/// Default border crossing hysteresis distance (metres) preventing seam ping-pong.
pub const DEFAULT_HYSTERESIS_M: f32 = 2.5;
/// Default tick TTL after which an unrefreshed border ghost expires.
pub const DEFAULT_GHOST_TTL_TICKS: u32 = 10;
/// Default bounded deduplication window for cross-shard intents.
pub const DEFAULT_MAX_INTENT_DEDUP: usize = 4096;
/// Fallback collision proxy radius (metres) when no explicit radius is supplied.
const DEFAULT_GHOST_RADIUS_M: f32 = 0.5;

/// Static and dynamic configuration for a single Layer 2 simulation shard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MeshShardConfig {
    pub shard: ShardId,
    pub bounds: CellBounds,
    pub cell_size: f32,
    pub halo_cells: i32,
    pub hysteresis_m: f32,
    pub ghost_ttl_ticks: u32,
    pub max_intent_dedup: usize,
}

impl Default for MeshShardConfig {
    fn default() -> Self {
        Self {
            shard: ShardId(0),
            bounds: CellBounds::default(),
            cell_size: 64.0,
            halo_cells: DEFAULT_HALO_CELLS,
            hysteresis_m: DEFAULT_HYSTERESIS_M,
            ghost_ttl_ticks: DEFAULT_GHOST_TTL_TICKS,
            max_intent_dedup: DEFAULT_MAX_INTENT_DEDUP,
        }
    }
}

impl MeshShardConfig {
    pub fn new(shard: ShardId, bounds: CellBounds, cell_size: f32) -> Self {
        Self {
            shard,
            bounds,
            cell_size,
            ..Self::default()
        }
    }
}

/// Authoritative ownership lifecycle of one entity on a `MeshShard`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum EntityOwnership {
    Owned {
        epoch: u32,
        seat: Option<u8>,
        last_input_seq: u32,
    },
    Migrating {
        handoff_id: u64,
        to_shard: ShardId,
        epoch: u32,
        seat: Option<u8>,
        buffered_inputs: Vec<ForwardedInput>,
        started_tick: u32,
    },
    Ghost {
        from_shard: ShardId,
        epoch: u32,
        last_seen_tick: u32,
        ghost: BorderGhost,
    },
}

impl EntityOwnership {
    pub fn epoch(&self) -> u32 {
        match self {
            Self::Owned { epoch, .. }
            | Self::Migrating { epoch, .. }
            | Self::Ghost { epoch, .. } => *epoch,
        }
    }

    pub fn is_owned(&self) -> bool {
        matches!(self, Self::Owned { .. })
    }

    pub fn is_migrating(&self) -> bool {
        matches!(self, Self::Migrating { .. })
    }

    pub fn is_ghost(&self) -> bool {
        matches!(self, Self::Ghost { .. })
    }
}

/// Internal rollback and post-ack ghost metadata for an in-flight outgoing handoff.
#[derive(Clone, Debug)]
struct ActiveHandoff {
    root_id: GlobalNetId,
    to_shard: ShardId,
    root_last_input_seq: u32,
    children: Vec<(GlobalNetId, u32, Option<u8>, u32)>,
    snapshot: EntitySubtreeSnapshot,
}

/// Authoritative per-shard Layer 2 state machine for cell-partitioned simulation.
#[derive(Clone, Debug)]
pub struct MeshShard {
    pub config: MeshShardConfig,
    pub topology_version: u64,
    pub ownership: BTreeMap<GlobalNetId, EntityOwnership>,
    sent_halo: BTreeMap<ShardId, BTreeSet<GlobalNetId>>,
    next_handoff_id: u64,
    next_intent_id: u64,
    seen_intents: VecDeque<(ShardId, u64)>,
    seen_intent_set: BTreeSet<(ShardId, u64)>,
    pending_intents: Vec<CrossShardIntent>,
    active_handoffs: BTreeMap<u64, ActiveHandoff>,
}

impl MeshShard {
    /// Construct a new shard state machine from its configuration.
    pub fn new(config: MeshShardConfig) -> Self {
        Self {
            config,
            topology_version: 0,
            ownership: BTreeMap::new(),
            sent_halo: BTreeMap::new(),
            next_handoff_id: 1,
            next_intent_id: 1,
            seen_intents: VecDeque::new(),
            seen_intent_set: BTreeSet::new(),
            pending_intents: Vec::new(),
            active_handoffs: BTreeMap::new(),
        }
    }

    pub fn shard_id(&self) -> ShardId {
        self.config.shard
    }

    pub fn bounds(&self) -> CellBounds {
        self.config.bounds
    }

    pub fn ownership_of(&self, id: GlobalNetId) -> Option<&EntityOwnership> {
        self.ownership.get(&id)
    }

    pub fn owned_count(&self) -> usize {
        self.ownership.values().filter(|o| o.is_owned()).count()
    }

    pub fn migrating_count(&self) -> usize {
        self.ownership.values().filter(|o| o.is_migrating()).count()
    }

    pub fn ghost_count(&self) -> usize {
        self.ownership.values().filter(|o| o.is_ghost()).count()
    }

    pub fn ghosts(&self) -> impl Iterator<Item = &BorderGhost> {
        self.ownership.values().filter_map(|o| match o {
            EntityOwnership::Ghost { ghost, .. } => Some(ghost),
            _ => None,
        })
    }

    /// Register an entity as locally owned on this shard.
    pub fn register_owned(&mut self, id: GlobalNetId, epoch: u32, seat: Option<u8>) {
        self.ownership.insert(
            id,
            EntityOwnership::Owned {
                epoch,
                seat,
                last_input_seq: 0,
            },
        );
    }

    /// Record the latest locally simulated input sequence for an owned entity.
    pub fn record_input_seq(&mut self, id: GlobalNetId, seq: u32) -> bool {
        if let Some(EntityOwnership::Owned { last_input_seq, .. }) = self.ownership.get_mut(&id) {
            if seq > *last_input_seq {
                *last_input_seq = seq;
            }
            true
        } else {
            false
        }
    }

    /// Remove an entity from ownership tracking (e.g. local despawn).
    pub fn unregister_entity(&mut self, id: GlobalNetId) -> Option<EntityOwnership> {
        self.ownership.remove(&id)
    }

    /// Update this shard's owned cell bounds after a coordinator split/merge.
    /// Stale topology versions strictly lower than `self.topology_version` are ignored.
    pub fn update_bounds(&mut self, bounds: CellBounds, topology_version: u64) {
        if topology_version < self.topology_version {
            return;
        }
        self.config.bounds = bounds;
        self.topology_version = topology_version;
    }

    /// Extract read-only border ghosts for every neighbor shard within `halo_cells`,
    /// along with exact `removed` IDs for any entity that left a neighbor's halo or disappeared.
    pub fn extract_border_ghosts(
        &mut self,
        entities: &[MeshEntity],
        velocities: &BTreeMap<GlobalNetId, [f32; 3]>,
        radii: &BTreeMap<GlobalNetId, f32>,
        topology: &MeshTopology,
        tick: u32,
    ) -> Vec<GhostBatch> {
        let halo = self.config.halo_cells.max(0);
        let topo_version = topology.version.max(self.topology_version);
        let neighbors = self.resolve_neighbors(topology, halo);
        let active_neighbor_set: BTreeSet<ShardId> = neighbors.iter().copied().collect();

        let mut batches = Vec::new();

        for neighbor_id in neighbors {
            let Some(neighbor_assignment) = topology.shards.get(&neighbor_id) else {
                continue;
            };
            let neighbor_halo = neighbor_assignment.bounds.expanded(halo);
            let mut current_set = BTreeSet::new();
            let mut ghosts = Vec::new();

            for entity in entities {
                let Some(EntityOwnership::Owned { epoch, .. }) =
                    self.ownership.get(&entity.global_id)
                else {
                    continue;
                };
                let cell = CellBounds::cell_of_pos(entity.world_pos(), self.config.cell_size);
                if !neighbor_halo.contains_cell(cell) {
                    continue;
                }
                if !current_set.insert(entity.global_id) {
                    continue;
                }
                let mut ghost_entity = entity.clone();
                ghost_entity.owner_shard = self.config.shard;
                ghost_entity.authority_epoch = *epoch;
                ghost_entity.authoritative = false;

                let linear_velocity = velocities
                    .get(&entity.global_id)
                    .copied()
                    .unwrap_or([0.0, 0.0, 0.0]);
                let radius_m = radii
                    .get(&entity.global_id)
                    .copied()
                    .unwrap_or(DEFAULT_GHOST_RADIUS_M)
                    .max(0.0);

                ghosts.push(BorderGhost {
                    entity: ghost_entity,
                    linear_velocity,
                    radius_m,
                });
            }

            ghosts.sort_by_key(|g| g.entity.global_id);

            let removed: Vec<GlobalNetId> = self
                .sent_halo
                .get(&neighbor_id)
                .map(|prev| prev.difference(&current_set).copied().collect())
                .unwrap_or_default();

            if current_set.is_empty() {
                self.sent_halo.remove(&neighbor_id);
            } else {
                self.sent_halo.insert(neighbor_id, current_set);
            }

            if !ghosts.is_empty() || !removed.is_empty() {
                batches.push(GhostBatch {
                    from_shard: self.config.shard,
                    to_shard: neighbor_id,
                    tick,
                    topology_version: topo_version,
                    ghosts,
                    removed,
                });
            }
        }

        // Flush removals for any shard that was previously adjacent before a topology change.
        let stale_neighbors: Vec<ShardId> = self
            .sent_halo
            .keys()
            .copied()
            .filter(|id| !active_neighbor_set.contains(id))
            .collect();
        for old_neighbor in stale_neighbors {
            if let Some(prev_ids) = self.sent_halo.remove(&old_neighbor)
                && !prev_ids.is_empty()
                && topology.shards.contains_key(&old_neighbor)
            {
                batches.push(GhostBatch {
                    from_shard: self.config.shard,
                    to_shard: old_neighbor,
                    tick,
                    topology_version: topo_version,
                    ghosts: Vec::new(),
                    removed: prev_ids.into_iter().collect(),
                });
            }
        }

        batches.sort_by_key(|b| b.to_shard);
        batches
    }

    /// Apply an incoming `GhostBatch` from a neighbor shard.
    ///
    /// Never overwrites `Owned` or `Migrating` entities, rejects strictly lower
    /// `authority_epoch` updates (and older ticks from the same shard/epoch), and
    /// only removes ghosts currently owned by `batch.from_shard`.
    /// Returns the number of border ghosts inserted or updated.
    pub fn ingest_ghost_batch(&mut self, batch: GhostBatch) -> usize {
        if batch.to_shard != self.config.shard || batch.from_shard == self.config.shard {
            return 0;
        }

        let mut applied = 0usize;

        for mut ghost in batch.ghosts {
            let id = ghost.entity.global_id;
            let incoming_epoch = ghost.entity.authority_epoch;
            ghost.entity.owner_shard = batch.from_shard;
            ghost.entity.authoritative = false;

            match self.ownership.get(&id) {
                Some(EntityOwnership::Owned { .. } | EntityOwnership::Migrating { .. }) => {
                    continue;
                }
                Some(EntityOwnership::Ghost {
                    from_shard,
                    epoch,
                    last_seen_tick,
                    ..
                }) => {
                    if incoming_epoch < *epoch {
                        continue;
                    }
                    if incoming_epoch == *epoch
                        && *from_shard == batch.from_shard
                        && batch.tick < *last_seen_tick
                    {
                        continue;
                    }
                }
                None => {}
            }

            self.ownership.insert(
                id,
                EntityOwnership::Ghost {
                    from_shard: batch.from_shard,
                    epoch: incoming_epoch,
                    last_seen_tick: batch.tick,
                    ghost,
                },
            );
            applied += 1;
        }

        for id in batch.removed {
            let removable = matches!(
                self.ownership.get(&id),
                Some(EntityOwnership::Ghost { from_shard, .. }) if *from_shard == batch.from_shard
            );
            if removable {
                self.ownership.remove(&id);
            }
        }

        applied
    }

    /// Drop border ghosts whose age exceeds `ghost_ttl_ticks` and return their IDs.
    pub fn expire_stale_ghosts(&mut self, current_tick: u32) -> Vec<GlobalNetId> {
        let ttl = self.config.ghost_ttl_ticks;
        let expired: Vec<GlobalNetId> = self
            .ownership
            .iter()
            .filter_map(|(&id, state)| match state {
                EntityOwnership::Ghost { last_seen_tick, .. }
                    if current_tick.saturating_sub(*last_seen_tick) > ttl =>
                {
                    Some(id)
                }
                _ => None,
            })
            .collect();

        for &id in &expired {
            self.ownership.remove(&id);
        }
        expired
    }

    /// Detect `Owned` root entities that have moved at least `hysteresis_m` metres beyond
    /// this shard's AABB into a different shard owned in `topology`.
    pub fn detect_crossings(
        &self,
        entities: &[MeshEntity],
        topology: &MeshTopology,
    ) -> Vec<(GlobalNetId, ShardId)> {
        let (min_m, max_m) = self.config.bounds.world_aabb(self.config.cell_size);
        let hysteresis = self.config.hysteresis_m.max(0.0);
        let mut crossings = BTreeMap::new();

        for entity in entities {
            if entity.parent_global_id.is_some() {
                continue;
            }
            if !matches!(
                self.ownership.get(&entity.global_id),
                Some(EntityOwnership::Owned { .. })
            ) {
                continue;
            }

            let pos = entity.world_pos();
            let mut max_axis_excess = 0.0f32;
            for axis in 0..3 {
                let excess = if pos[axis] < min_m[axis] {
                    min_m[axis] - pos[axis]
                } else if pos[axis] > max_m[axis] {
                    pos[axis] - max_m[axis]
                } else {
                    0.0
                };
                if excess > max_axis_excess {
                    max_axis_excess = excess;
                }
            }

            if max_axis_excess < hysteresis {
                continue;
            }

            if let Some(target_shard) = topology.owner_of_pos(pos)
                && target_shard != self.config.shard
            {
                crossings.insert(entity.global_id, target_shard);
            }
        }

        crossings.into_iter().collect()
    }

    /// Step 1 of the atomic handoff protocol (source shard): transition `root_id`
    /// (and any locally owned children in `snapshot.entities`) from `Owned -> Migrating`
    /// and return a `HandoffOffer` for `to_shard`.
    pub fn begin_handoff(
        &mut self,
        root_id: GlobalNetId,
        to_shard: ShardId,
        tick: u32,
        mut snapshot: EntitySubtreeSnapshot,
    ) -> Result<HandoffOffer> {
        ensure!(
            to_shard != self.config.shard,
            "cannot hand off entity {root_id:?} to the same shard {to_shard:?}"
        );
        ensure!(
            snapshot.root_global_id == root_id,
            "snapshot root {:?} does not match requested root {:?}",
            snapshot.root_global_id,
            root_id
        );

        let (epoch, seat, last_input_seq) = match self.ownership.get(&root_id) {
            Some(EntityOwnership::Owned {
                epoch,
                seat,
                last_input_seq,
            }) => (*epoch, *seat, *last_input_seq),
            Some(EntityOwnership::Migrating { .. }) => {
                bail!("entity {root_id:?} is already migrating")
            }
            Some(EntityOwnership::Ghost { .. }) => {
                bail!("cannot hand off non-owned ghost entity {root_id:?}")
            }
            None => bail!(
                "entity {root_id:?} is not owned by shard {:?}",
                self.config.shard
            ),
        };

        // Gather locally owned children belonging to the subtree and verify none are already migrating.
        let mut seen_children = BTreeSet::new();
        let mut owned_children = Vec::new();
        for rec in &snapshot.entities {
            if rec.global_id == root_id || !seen_children.insert(rec.global_id) {
                continue;
            }
            match self.ownership.get(&rec.global_id) {
                Some(EntityOwnership::Owned {
                    epoch: c_epoch,
                    seat: c_seat,
                    last_input_seq: c_seq,
                }) => {
                    owned_children.push((rec.global_id, *c_epoch, *c_seat, *c_seq));
                }
                Some(EntityOwnership::Migrating { .. }) => {
                    bail!("child entity {:?} is already migrating", rec.global_id);
                }
                _ => {}
            }
        }

        let effective_seat = seat.or(snapshot.owner_seat);
        snapshot.authority_epoch = epoch;
        snapshot.owner_seat = effective_seat;
        snapshot.last_input_seq = snapshot.last_input_seq.max(last_input_seq);

        let handoff_id = self.alloc_handoff_id();

        self.ownership.insert(
            root_id,
            EntityOwnership::Migrating {
                handoff_id,
                to_shard,
                epoch,
                seat: effective_seat,
                buffered_inputs: Vec::new(),
                started_tick: tick,
            },
        );
        for &(child_id, c_epoch, c_seat, _) in &owned_children {
            self.ownership.insert(
                child_id,
                EntityOwnership::Migrating {
                    handoff_id,
                    to_shard,
                    epoch: c_epoch,
                    seat: c_seat,
                    buffered_inputs: Vec::new(),
                    started_tick: tick,
                },
            );
        }

        self.active_handoffs.insert(
            handoff_id,
            ActiveHandoff {
                root_id,
                to_shard,
                root_last_input_seq: last_input_seq,
                children: owned_children,
                snapshot: snapshot.clone(),
            },
        );

        Ok(HandoffOffer {
            handoff_id,
            from_shard: self.config.shard,
            to_shard,
            tick,
            snapshot,
            buffered_inputs: Vec::new(),
        })
    }

    /// Buffer an incoming seat input in sequence order if that seat's entity is currently `Migrating`.
    /// Returns `true` if the input was captured for handoff forwarding.
    pub fn buffer_input_if_migrating(&mut self, seat: u8, input: ForwardedInput) -> bool {
        // Prefer buffering on the handoff root entity first.
        let target_id = self
            .active_handoffs
            .values()
            .map(|h| h.root_id)
            .find(|root_id| {
                matches!(
                    self.ownership.get(root_id),
                    Some(EntityOwnership::Migrating { seat: Some(s), .. }) if *s == seat
                )
            })
            .or_else(|| {
                self.ownership.iter().find_map(|(&id, state)| match state {
                    EntityOwnership::Migrating { seat: Some(s), .. } if *s == seat => Some(id),
                    _ => None,
                })
            });

        let Some(entity_id) = target_id else {
            return false;
        };

        if let Some(EntityOwnership::Migrating {
            buffered_inputs, ..
        }) = self.ownership.get_mut(&entity_id)
        {
            insert_ordered_dedup_input(buffered_inputs, input);
            true
        } else {
            false
        }
    }

    /// Step 2 of the atomic handoff protocol (destination shard): validate target shard
    /// and epoch, bump `authority_epoch + 1`, register root and subtree children as `Owned`,
    /// filter/sort/deduplicate `offer.buffered_inputs` with `sequence > snapshot.last_input_seq`,
    /// and return `(HandoffAck, updated_snapshot, inputs_to_replay)`.
    pub fn receive_handoff_offer(
        &mut self,
        offer: HandoffOffer,
        current_tick: u32,
    ) -> std::result::Result<(HandoffAck, EntitySubtreeSnapshot, Vec<ForwardedInput>), HandoffReject>
    {
        let root_id = offer.snapshot.root_global_id;
        let handoff_id = offer.handoff_id;
        let reject = |reason: String| HandoffReject {
            handoff_id,
            root_global_id: root_id,
            reason,
        };

        if offer.to_shard != self.config.shard {
            return Err(reject(format!(
                "handoff target {:?} does not match shard {:?}",
                offer.to_shard, self.config.shard
            )));
        }
        if offer.from_shard == self.config.shard {
            return Err(reject("cannot accept handoff originating from self".into()));
        }

        let offer_epoch = offer.snapshot.authority_epoch;
        if let Some(existing) = self.ownership.get(&root_id) {
            match existing {
                EntityOwnership::Owned { epoch, .. } if *epoch >= offer_epoch => {
                    return Err(reject(format!(
                        "entity {root_id:?} already owned at epoch {epoch} >= offer epoch {offer_epoch}"
                    )));
                }
                EntityOwnership::Migrating { epoch, .. } => {
                    return Err(reject(format!(
                        "entity {root_id:?} is currently migrating out at epoch {epoch}"
                    )));
                }
                EntityOwnership::Ghost { epoch, .. } if offer_epoch < *epoch => {
                    return Err(reject(format!(
                        "stale handoff offer epoch {offer_epoch} < existing ghost epoch {epoch}"
                    )));
                }
                _ => {}
            }
        }

        for rec in &offer.snapshot.entities {
            if rec.global_id == root_id {
                continue;
            }
            if let Some(existing) = self.ownership.get(&rec.global_id) {
                match existing {
                    EntityOwnership::Owned { epoch, .. } if *epoch >= offer_epoch => {
                        return Err(reject(format!(
                            "child entity {:?} already owned at epoch {epoch} >= offer epoch {offer_epoch}",
                            rec.global_id
                        )));
                    }
                    EntityOwnership::Migrating { epoch, .. } => {
                        return Err(reject(format!(
                            "child entity {:?} is currently migrating out at epoch {epoch}",
                            rec.global_id
                        )));
                    }
                    EntityOwnership::Ghost { epoch, .. } if offer_epoch < *epoch => {
                        return Err(reject(format!(
                            "stale child {:?} epoch {offer_epoch} < existing ghost epoch {epoch}",
                            rec.global_id
                        )));
                    }
                    _ => {}
                }
            }
        }

        let Some(new_epoch) = offer_epoch.checked_add(1) else {
            return Err(reject("authority_epoch overflow".into()));
        };

        let mut inputs_to_replay: Vec<ForwardedInput> = offer
            .buffered_inputs
            .into_iter()
            .filter(|inp| inp.sequence > offer.snapshot.last_input_seq)
            .collect();
        inputs_to_replay.sort_by_key(|inp| (inp.sequence, inp.tick));
        inputs_to_replay.dedup_by_key(|inp| inp.sequence);

        let latest_seq = inputs_to_replay
            .last()
            .map(|inp| inp.sequence)
            .unwrap_or(offer.snapshot.last_input_seq);

        let mut updated_snapshot = offer.snapshot;
        updated_snapshot.authority_epoch = new_epoch;

        self.ownership.insert(
            root_id,
            EntityOwnership::Owned {
                epoch: new_epoch,
                seat: updated_snapshot.owner_seat,
                last_input_seq: latest_seq,
            },
        );
        for rec in &updated_snapshot.entities {
            if rec.global_id != root_id {
                self.ownership.insert(
                    rec.global_id,
                    EntityOwnership::Owned {
                        epoch: new_epoch,
                        seat: None,
                        last_input_seq: 0,
                    },
                );
            }
        }

        let ack = HandoffAck {
            handoff_id,
            root_global_id: root_id,
            new_owner: self.config.shard,
            new_epoch,
            accepted_tick: current_tick,
            seat: updated_snapshot.owner_seat,
        };

        Ok((ack, updated_snapshot, inputs_to_replay))
    }

    /// Complete an outgoing handoff after receiving `HandoffAck` from the new owner:
    /// transitions `Migrating -> Ghost` (or removes if outside this shard's halo) at
    /// `ack.new_epoch`, and returns any additional inputs buffered after the offer was sent.
    pub fn complete_handoff(&mut self, ack: &HandoffAck) -> Result<Vec<ForwardedInput>> {
        match self.ownership.get(&ack.root_global_id) {
            Some(EntityOwnership::Migrating {
                handoff_id,
                to_shard,
                epoch,
                ..
            }) => {
                ensure!(
                    *handoff_id == ack.handoff_id,
                    "handoff_id mismatch: expected {handoff_id}, got {}",
                    ack.handoff_id
                );
                ensure!(
                    *to_shard == ack.new_owner,
                    "handoff destination mismatch: expected {to_shard:?}, got {:?}",
                    ack.new_owner
                );
                ensure!(
                    ack.new_epoch > *epoch,
                    "handoff ack epoch {} must exceed prior epoch {epoch}",
                    ack.new_epoch
                );
            }
            Some(_) => bail!(
                "entity {:?} is not in Migrating state",
                ack.root_global_id
            ),
            None => bail!(
                "entity {:?} is not tracked on shard {:?}",
                ack.root_global_id,
                self.config.shard
            ),
        }

        let mut forwarded = Vec::new();
        if let Some(EntityOwnership::Migrating {
            buffered_inputs, ..
        }) = self.ownership.remove(&ack.root_global_id)
        {
            forwarded.extend(buffered_inputs);
        }

        let active = self.active_handoffs.remove(&ack.handoff_id);
        if let Some(active) = active {
            ensure!(
                active.to_shard == ack.new_owner,
                "active handoff destination {:?} mismatched ack owner {:?}",
                active.to_shard,
                ack.new_owner
            );
            for &(child_id, _, _, _) in &active.children {
                if let Some(EntityOwnership::Migrating {
                    handoff_id,
                    buffered_inputs,
                    ..
                }) = self.ownership.get(&child_id)
                    && *handoff_id == ack.handoff_id
                {
                    forwarded.extend(buffered_inputs.iter().cloned());
                    self.ownership.remove(&child_id);
                }
            }

            let halo = self.config.bounds.expanded(self.config.halo_cells.max(0));
            let name_to_global: BTreeMap<&str, GlobalNetId> = active
                .snapshot
                .entities
                .iter()
                .map(|r| (r.id.as_str(), r.global_id))
                .collect();

            let root_rec = active
                .snapshot
                .entities
                .iter()
                .find(|r| r.global_id == ack.root_global_id);
            let root_in_halo = root_rec.is_some_and(|r| {
                let cell = CellBounds::cell_of_pos(r.translation, self.config.cell_size);
                halo.contains_cell(cell)
            });

            if root_in_halo {
                for rec in &active.snapshot.entities {
                    let parent_global_id = rec
                        .parent_id
                        .as_deref()
                        .and_then(|pid| name_to_global.get(pid).copied());
                    let ghost = border_ghost_from_record(
                        rec,
                        ack.new_owner,
                        ack.new_epoch,
                        if rec.global_id == ack.root_global_id {
                            ack.seat
                        } else {
                            None
                        },
                        parent_global_id,
                        ack.accepted_tick,
                    );
                    self.ownership.insert(
                        rec.global_id,
                        EntityOwnership::Ghost {
                            from_shard: ack.new_owner,
                            epoch: ack.new_epoch,
                            last_seen_tick: ack.accepted_tick,
                            ghost,
                        },
                    );
                }
            }
        }

        forwarded.sort_by_key(|inp| (inp.sequence, inp.tick));
        forwarded.dedup_by_key(|inp| inp.sequence);
        Ok(forwarded)
    }

    /// Cleanly roll back a rejected handoff (`Migrating -> Owned`) and return buffered
    /// inputs in sequence order for local replay.
    pub fn abort_handoff(&mut self, reject: &HandoffReject) -> Result<Vec<ForwardedInput>> {
        let (epoch, seat) = match self.ownership.get(&reject.root_global_id) {
            Some(EntityOwnership::Migrating {
                handoff_id,
                epoch,
                seat,
                ..
            }) => {
                ensure!(
                    *handoff_id == reject.handoff_id,
                    "handoff_id mismatch on abort: expected {handoff_id}, got {}",
                    reject.handoff_id
                );
                (*epoch, *seat)
            }
            Some(_) => bail!(
                "entity {:?} is not in Migrating state",
                reject.root_global_id
            ),
            None => bail!(
                "entity {:?} is not tracked on shard {:?}",
                reject.root_global_id,
                self.config.shard
            ),
        };

        let mut replay_inputs = Vec::new();
        if let Some(EntityOwnership::Migrating {
            buffered_inputs, ..
        }) = self.ownership.remove(&reject.root_global_id)
        {
            replay_inputs.extend(buffered_inputs);
        }

        let active = self.active_handoffs.remove(&reject.handoff_id);
        let restored_last_seq = active.as_ref().map_or(0, |h| h.root_last_input_seq);

        self.ownership.insert(
            reject.root_global_id,
            EntityOwnership::Owned {
                epoch,
                seat,
                last_input_seq: restored_last_seq,
            },
        );

        if let Some(active) = active {
            for (child_id, c_epoch, c_seat, c_last_seq) in active.children {
                if let Some(EntityOwnership::Migrating {
                    handoff_id,
                    buffered_inputs,
                    ..
                }) = self.ownership.get(&child_id)
                    && *handoff_id == reject.handoff_id
                {
                    replay_inputs.extend(buffered_inputs.iter().cloned());
                    self.ownership.insert(
                        child_id,
                        EntityOwnership::Owned {
                            epoch: c_epoch,
                            seat: c_seat,
                            last_input_seq: c_last_seq,
                        },
                    );
                }
            }
        }

        replay_inputs.sort_by_key(|inp| (inp.sequence, inp.tick));
        replay_inputs.dedup_by_key(|inp| inp.sequence);
        Ok(replay_inputs)
    }

    /// Construct a new monotonically numbered cross-shard interaction intent originating on this shard.
    pub fn create_intent(
        &mut self,
        target_shard: ShardId,
        target_entity: GlobalNetId,
        source_tick: u32,
        kind: impl Into<String>,
        payload: Value,
    ) -> CrossShardIntent {
        let intent_id = self.alloc_intent_id();
        CrossShardIntent {
            origin_shard: self.config.shard,
            intent_id,
            target_shard,
            target_entity,
            source_tick,
            kind: kind.into(),
            payload,
        }
    }

    /// Ingest an incoming cross-shard intent addressed to this shard.
    /// Returns `false` if addressed to another shard or already seen within the dedup window.
    pub fn ingest_intent(&mut self, intent: CrossShardIntent) -> bool {
        if intent.target_shard != self.config.shard {
            return false;
        }
        let key = (intent.origin_shard, intent.intent_id);
        if self.seen_intent_set.contains(&key) {
            return false;
        }

        if self.config.max_intent_dedup > 0 {
            while self.seen_intents.len() >= self.config.max_intent_dedup {
                if let Some(oldest) = self.seen_intents.pop_front() {
                    self.seen_intent_set.remove(&oldest);
                }
            }
            self.seen_intents.push_back(key);
            self.seen_intent_set.insert(key);
        }

        self.pending_intents.push(intent);
        true
    }

    /// Drain all pending cross-shard intents in deterministic `(source_tick, origin_shard, intent_id)` order.
    pub fn drain_intents_for_tick(&mut self) -> Vec<CrossShardIntent> {
        let mut out = std::mem::take(&mut self.pending_intents);
        out.sort_by_key(|i| (i.source_tick, i.origin_shard, i.intent_id));
        out
    }

    /// Build this shard's authoritative output `SlabFrame`, marking owned entities
    /// `authoritative = true` with their current `authority_epoch` and dropping
    /// non-owned / ghost entities from the slab.
    pub fn build_slab_frame(
        &self,
        tick: u32,
        digest: String,
        entities: Vec<MeshEntity>,
        removed: Vec<GlobalNetId>,
        events: Vec<MeshEvent>,
    ) -> SlabFrame {
        let mut out_entities = Vec::with_capacity(entities.len());
        for mut entity in entities {
            if let Some(EntityOwnership::Owned { epoch, seat, .. }) =
                self.ownership.get(&entity.global_id)
            {
                entity.owner_shard = self.config.shard;
                entity.authority_epoch = *epoch;
                entity.authoritative = true;
                if seat.is_some() {
                    entity.owner_seat = *seat;
                }
                out_entities.push(entity);
            }
        }

        let out_removed = removed
            .into_iter()
            .filter(|id| {
                !matches!(
                    self.ownership.get(id),
                    Some(EntityOwnership::Ghost { .. } | EntityOwnership::Migrating { .. })
                )
            })
            .collect();

        SlabFrame {
            shard: self.config.shard,
            tick,
            topology_version: self.topology_version,
            digest,
            entities: out_entities,
            removed: out_removed,
            events,
        }
    }

    /// Build periodic shard health telemetry (including per-cell load heatmap) for `MeshCoordinator`.
    pub fn build_health(
        &self,
        tick: u32,
        tick_ms_p95: f32,
        entities: &[MeshEntity],
    ) -> ShardHealth {
        let mut seats = 0usize;
        let mut owned_entities = 0usize;
        let mut ghost_entities = 0usize;
        for state in self.ownership.values() {
            match state {
                EntityOwnership::Owned { seat, .. } => {
                    owned_entities += 1;
                    if seat.is_some() {
                        seats += 1;
                    }
                }
                EntityOwnership::Ghost { .. } => {
                    ghost_entities += 1;
                }
                EntityOwnership::Migrating { .. } => {}
            }
        }

        let mut cell_load: BTreeMap<CellCoord, u32> = BTreeMap::new();
        for entity in entities {
            if let Some(EntityOwnership::Owned { .. }) = self.ownership.get(&entity.global_id) {
                let cell = CellBounds::cell_of_pos(entity.world_pos(), self.config.cell_size);
                *cell_load.entry(cell).or_insert(0) += 1;
            }
        }

        ShardHealth {
            shard: self.config.shard,
            tick,
            seats,
            owned_entities,
            ghost_entities,
            tick_ms_p95,
            cell_load,
        }
    }

    fn resolve_neighbors(&self, topology: &MeshTopology, halo: i32) -> Vec<ShardId> {
        if topology.shards.contains_key(&self.config.shard) {
            topology.neighbors_of(self.config.shard, halo)
        } else {
            topology
                .shards
                .values()
                .filter(|other| {
                    other.shard != self.config.shard
                        && self.config.bounds.adjacent_to(&other.bounds, halo)
                })
                .map(|other| other.shard)
                .collect()
        }
    }

    fn alloc_handoff_id(&mut self) -> u64 {
        let id = self.next_handoff_id;
        self.next_handoff_id = self.next_handoff_id.wrapping_add(1).max(1);
        id
    }

    fn alloc_intent_id(&mut self) -> u64 {
        let id = self.next_intent_id;
        self.next_intent_id = self.next_intent_id.wrapping_add(1).max(1);
        id
    }
}

fn insert_ordered_dedup_input(buf: &mut Vec<ForwardedInput>, input: ForwardedInput) {
    if buf.iter().any(|existing| existing.sequence == input.sequence) {
        return;
    }
    if buf.last().is_none_or(|last| last.sequence < input.sequence) {
        buf.push(input);
    } else {
        let idx = buf.partition_point(|existing| existing.sequence < input.sequence);
        buf.insert(idx, input);
    }
}

fn border_ghost_from_record(
    rec: &SubtreeEntityRecord,
    owner_shard: ShardId,
    authority_epoch: u32,
    owner_seat: Option<u8>,
    parent_global_id: Option<GlobalNetId>,
    tick: u32,
) -> BorderGhost {
    let entity = MeshEntity {
        global_id: rec.global_id,
        id: rec.id.clone(),
        owner_shard,
        authority_epoch,
        authoritative: false,
        pos: quantize_pos(rec.translation),
        rot: pack_quat_smallest_three(rec.rotation),
        scale: quantize_scale(rec.scale),
        visible: rec.visible,
        clip: String::new(),
        seconds_ms: 0,
        tint: [255, 255, 255],
        emission: 256,
        opacity: 255,
        parent_global_id,
        parent_id: rec.parent_id.clone(),
        components: rec.components.clone(),
        state_hash: 0,
        last_changed_tick: tick,
        sleeping: false,
        owner_seat,
        team: None,
        visibility: Visibility::All,
    };
    BorderGhost {
        entity,
        linear_velocity: rec.linear_velocity,
        radius_m: DEFAULT_GHOST_RADIUS_M,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::mesh::protocol::ShardAssignment;
    use serde_json::json;

    const CELL_SIZE: f32 = 64.0;

    fn make_topology_two_shards() -> MeshTopology {
        let mut shards = BTreeMap::new();
        shards.insert(
            ShardId(0),
            ShardAssignment {
                shard: ShardId(0),
                bounds: CellBounds::new([0, 0, 0], [1, 0, 0]),
                address: "127.0.0.1:7100".into(),
                epoch: 1,
            },
        );
        shards.insert(
            ShardId(1),
            ShardAssignment {
                shard: ShardId(1),
                bounds: CellBounds::new([2, 0, 0], [3, 0, 0]),
                address: "127.0.0.1:7101".into(),
                epoch: 1,
            },
        );
        MeshTopology {
            version: 1,
            cell_size: CELL_SIZE,
            shards,
        }
    }

    fn make_entity(
        global_id: GlobalNetId,
        name: &str,
        owner_shard: ShardId,
        epoch: u32,
        pos: [f32; 3],
        parent_global_id: Option<GlobalNetId>,
    ) -> MeshEntity {
        MeshEntity {
            global_id,
            id: name.into(),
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
            parent_global_id,
            parent_id: parent_global_id.map(|_| "parent".into()),
            components: BTreeMap::new(),
            state_hash: 0,
            last_changed_tick: 1,
            sleeping: false,
            owner_seat: None,
            team: None,
            visibility: Visibility::All,
        }
    }

    fn make_record(
        global_id: GlobalNetId,
        id: &str,
        parent_id: Option<&str>,
        translation: [f32; 3],
        linear_velocity: [f32; 3],
    ) -> SubtreeEntityRecord {
        SubtreeEntityRecord {
            global_id,
            id: id.into(),
            parent_id: parent_id.map(str::to_owned),
            translation,
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            linear_velocity,
            angular_velocity: [0.0, 0.0, 0.0],
            grounded: true,
            visible: true,
            components: BTreeMap::new(),
            presentation: None,
        }
    }

    fn make_input(seat: u8, sequence: u32, tick: u32) -> ForwardedInput {
        ForwardedInput {
            seat,
            sequence,
            tick,
            payload: json!({ "moveX": 1.0, "seq": sequence }),
        }
    }

    #[test]
    fn border_ghost_extraction_ingestion_halo_exit_and_expiry() {
        let topo = make_topology_two_shards();
        let mut shard_a = MeshShard::new(MeshShardConfig::new(
            ShardId(0),
            topo.shards[&ShardId(0)].bounds,
            CELL_SIZE,
        ));
        let mut shard_b = MeshShard::new(MeshShardConfig::new(
            ShardId(1),
            topo.shards[&ShardId(1)].bounds,
            CELL_SIZE,
        ));

        let far_id = GlobalNetId::new(0, 1);
        let border_id = GlobalNetId::new(0, 2);
        let b_owned_id = GlobalNetId::new(1, 1);

        shard_a.register_owned(far_id, 1, None);
        shard_a.register_owned(border_id, 2, Some(0));
        shard_b.register_owned(b_owned_id, 1, Some(1));

        // Shard A bounds: cells [0..=1], world x in [0, 128).
        // Shard B bounds: cells [2..=3], halo(1) spans cells [1..=4] (x in [64, 320)).
        let far_ent = make_entity(far_id, "far", ShardId(0), 1, [10.0, 0.0, 0.0], None);
        let border_ent = make_entity(border_id, "border", ShardId(0), 2, [120.0, 0.0, 0.0], None);

        let mut velocities = BTreeMap::new();
        velocities.insert(border_id, [4.5, 0.0, -1.0]);
        let mut radii = BTreeMap::new();
        radii.insert(border_id, 1.25);

        // Tick 5: only `border_ent` is in Shard B's halo.
        let batches = shard_a.extract_border_ghosts(
            &[far_ent.clone(), border_ent.clone()],
            &velocities,
            &radii,
            &topo,
            5,
        );
        assert_eq!(batches.len(), 1);
        assert_eq!(batches[0].from_shard, ShardId(0));
        assert_eq!(batches[0].to_shard, ShardId(1));
        assert_eq!(batches[0].ghosts.len(), 1);
        assert!(batches[0].removed.is_empty());
        assert_eq!(batches[0].ghosts[0].entity.global_id, border_id);
        assert!(!batches[0].ghosts[0].entity.authoritative);
        assert_eq!(batches[0].ghosts[0].entity.authority_epoch, 2);
        assert_eq!(batches[0].ghosts[0].linear_velocity, [4.5, 0.0, -1.0]);
        assert!((batches[0].ghosts[0].radius_m - 1.25).abs() < 1e-6);

        // Shard B ingests the batch.
        let applied = shard_b.ingest_ghost_batch(batches[0].clone());
        assert_eq!(applied, 1);
        assert_eq!(shard_b.ghost_count(), 1);
        assert!(matches!(
            shard_b.ownership_of(border_id),
            Some(EntityOwnership::Ghost {
                from_shard: ShardId(0),
                epoch: 2,
                last_seen_tick: 5,
                ..
            })
        ));

        // Stale-epoch rejection: out-of-order batch with lower epoch (1 < 2) MUST be rejected.
        let mut stale_batch = batches[0].clone();
        stale_batch.tick = 6;
        stale_batch.ghosts[0].entity.authority_epoch = 1;
        stale_batch.ghosts[0].entity.pos = quantize_pos([99.0, 0.0, 0.0]);
        assert_eq!(shard_b.ingest_ghost_batch(stale_batch), 0);
        match shard_b.ownership_of(border_id) {
            Some(EntityOwnership::Ghost {
                epoch,
                last_seen_tick,
                ghost,
                ..
            }) => {
                assert_eq!(*epoch, 2);
                assert_eq!(*last_seen_tick, 5);
                assert_eq!(ghost.entity.pos, quantize_pos([120.0, 0.0, 0.0]));
            }
            other => panic!("expected preserved ghost, got {other:?}"),
        }

        // Owned entity on Shard B cannot be overwritten or removed by a neighbor's GhostBatch.
        let hijack_ent = make_entity(b_owned_id, "hijack", ShardId(0), 99, [150.0, 0.0, 0.0], None);
        let hijack_batch = GhostBatch {
            from_shard: ShardId(0),
            to_shard: ShardId(1),
            tick: 7,
            topology_version: 1,
            ghosts: vec![BorderGhost {
                entity: hijack_ent,
                linear_velocity: [0.0; 3],
                radius_m: 1.0,
            }],
            removed: vec![b_owned_id],
        };
        assert_eq!(shard_b.ingest_ghost_batch(hijack_batch), 0);
        assert!(matches!(
            shard_b.ownership_of(b_owned_id),
            Some(EntityOwnership::Owned { epoch: 1, .. })
        ));

        // Removal from a different shard MUST NOT remove Shard A's ghost.
        let wrong_remover = GhostBatch {
            from_shard: ShardId(2),
            to_shard: ShardId(1),
            tick: 8,
            topology_version: 1,
            ghosts: Vec::new(),
            removed: vec![border_id],
        };
        shard_b.ingest_ghost_batch(wrong_remover);
        assert!(shard_b.ownership_of(border_id).is_some());

        // Stale ghost TTL expiry: last_seen_tick = 5, ttl = 10 -> alive at tick 15, expired at tick 16.
        assert!(shard_b.expire_stale_ghosts(15).is_empty());
        assert_eq!(shard_b.ghost_count(), 1);
        let expired = shard_b.expire_stale_ghosts(16);
        assert_eq!(expired, vec![border_id]);
        assert_eq!(shard_b.ghost_count(), 0);
        assert!(shard_b.ownership_of(b_owned_id).unwrap().is_owned());

        // Re-ingest at tick 17, then move `border_ent` out of Shard B's halo on tick 18.
        let mut refresh = batches[0].clone();
        refresh.tick = 17;
        assert_eq!(shard_b.ingest_ghost_batch(refresh), 1);

        let retreated = make_entity(border_id, "border", ShardId(0), 2, [20.0, 0.0, 0.0], None);
        let exit_batches = shard_a.extract_border_ghosts(
            &[far_ent.clone(), retreated.clone()],
            &velocities,
            &radii,
            &topo,
            18,
        );
        assert_eq!(exit_batches.len(), 1);
        assert!(exit_batches[0].ghosts.is_empty());
        assert_eq!(exit_batches[0].removed, vec![border_id]);

        shard_b.ingest_ghost_batch(exit_batches[0].clone());
        assert!(shard_b.ownership_of(border_id).is_none());

        // Subsequent tick with no entities in halo emits zero batches.
        let idle_batches =
            shard_a.extract_border_ghosts(&[far_ent, retreated], &velocities, &radii, &topo, 19);
        assert!(idle_batches.is_empty());
    }

    #[test]
    fn hysteresis_prevents_border_ping_pong_and_triggers_once_past_threshold() {
        let mut shards = BTreeMap::new();
        shards.insert(
            ShardId(0),
            ShardAssignment {
                shard: ShardId(0),
                bounds: CellBounds::new([0, 0, 0], [0, 0, 0]), // x in [0, 64)
                address: "127.0.0.1:7100".into(),
                epoch: 1,
            },
        );
        shards.insert(
            ShardId(1),
            ShardAssignment {
                shard: ShardId(1),
                bounds: CellBounds::new([1, 0, 0], [1, 0, 0]), // x in [64, 128)
                address: "127.0.0.1:7101".into(),
                epoch: 1,
            },
        );
        shards.insert(
            ShardId(2),
            ShardAssignment {
                shard: ShardId(2),
                bounds: CellBounds::new([-1, 0, 0], [-1, 0, 0]), // x in [-64, 0)
                address: "127.0.0.1:7102".into(),
                epoch: 1,
            },
        );
        let topo = MeshTopology {
            version: 1,
            cell_size: CELL_SIZE,
            shards,
        };

        let mut cfg = MeshShardConfig::new(ShardId(0), CellBounds::new([0, 0, 0], [0, 0, 0]), CELL_SIZE);
        cfg.hysteresis_m = 2.5;
        let mut shard_a = MeshShard::new(cfg);

        let root_id = GlobalNetId::new(0, 10);
        let child_id = GlobalNetId::new(0, 11);
        shard_a.register_owned(root_id, 1, Some(0));
        shard_a.register_owned(child_id, 1, None);

        // Child entity far past the border must never trigger an independent crossing.
        let child_ent = make_entity(
            child_id,
            "child",
            ShardId(0),
            1,
            [80.0, 0.0, 0.0],
            Some(root_id),
        );

        // Oscillate back and forth within +/- 2.0 m of the x = 64.0 seam (and up to 2.49 m):
        // ZERO crossings must fire!
        for x in [62.0, 63.5, 64.0, 65.0, 66.0, 64.5, 62.0, 65.8, 66.0, 66.49, 63.0] {
            let root_ent = make_entity(root_id, "player", ShardId(0), 1, [x, 1.0, 1.0], None);
            let crossings = shard_a.detect_crossings(&[root_ent, child_ent.clone()], &topo);
            assert!(
                crossings.is_empty(),
                "expected zero crossings at x={x}, got {crossings:?}"
            );
        }

        // Crossing > 2.5 m past the border triggers exactly one crossing to Shard 1.
        let crossed_pos = make_entity(root_id, "player", ShardId(0), 1, [66.6, 1.0, 1.0], None);
        let crossings = shard_a.detect_crossings(&[crossed_pos, child_ent.clone()], &topo);
        assert_eq!(crossings, vec![(root_id, ShardId(1))]);

        // Crossing > 2.5 m past the negative border (x = 0.0) triggers Shard 2.
        let neg_crossed = make_entity(root_id, "player", ShardId(0), 1, [-2.6, 1.0, 1.0], None);
        assert_eq!(
            shard_a.detect_crossings(&[neg_crossed], &topo),
            vec![(root_id, ShardId(2))]
        );

        // Moving outside the entire meshed world (no shard owns y = 500) triggers zero crossings.
        let out_of_world = make_entity(root_id, "player", ShardId(0), 1, [70.0, 500.0, 1.0], None);
        assert!(shard_a.detect_crossings(&[out_of_world], &topo).is_empty());
    }

    #[test]
    fn two_shard_atomic_handoff_roundtrip_subtree_and_inflight_inputs() {
        let topo = make_topology_two_shards();
        let mut shard_a = MeshShard::new(MeshShardConfig::new(
            ShardId(0),
            topo.shards[&ShardId(0)].bounds,
            CELL_SIZE,
        ));
        let mut shard_b = MeshShard::new(MeshShardConfig::new(
            ShardId(1),
            topo.shards[&ShardId(1)].bounds,
            CELL_SIZE,
        ));

        let root_id = GlobalNetId::new(0, 100);
        let child_id = GlobalNetId::new(0, 101);
        let seat = 3u8;

        shard_a.register_owned(root_id, 1, Some(seat));
        shard_a.record_input_seq(root_id, 10);
        shard_a.register_owned(child_id, 1, None);

        // Pre-seed Shard B with border ghosts of the subtree at epoch 1 (normal pre-handoff state).
        let ghost_root = make_entity(root_id, "hero", ShardId(0), 1, [127.0, 0.0, 0.0], None);
        let ghost_child = make_entity(
            child_id,
            "sword",
            ShardId(0),
            1,
            [127.5, 1.0, 0.0],
            Some(root_id),
        );
        let pre_batches = shard_a.extract_border_ghosts(
            &[ghost_root, ghost_child],
            &BTreeMap::new(),
            &BTreeMap::new(),
            &topo,
            49,
        );
        assert_eq!(shard_b.ingest_ghost_batch(pre_batches[0].clone()), 2);

        // Hero crossed 3.0 m past x = 128.0 into Shard B (cell [2,0,0], still in Shard A's halo).
        let snapshot = EntitySubtreeSnapshot {
            root_global_id: root_id,
            root_id: "hero".into(),
            authority_epoch: 1,
            owner_seat: Some(seat),
            last_input_seq: 10,
            entities: vec![
                make_record(root_id, "hero", None, [131.0, 0.0, 0.0], [5.0, 0.0, 0.0]),
                make_record(
                    child_id,
                    "sword",
                    Some("hero"),
                    [131.4, 1.2, 0.0],
                    [5.0, 0.0, 0.0],
                ),
            ],
            actor_state: BTreeMap::from([("hero".into(), json!({ "hp": 100 }))]),
            timers: vec![json!({ "id": "cooldown", "remaining": 1.5 })],
        };

        // Cannot hand off to self.
        assert!(
            shard_a
                .begin_handoff(root_id, ShardId(0), 50, snapshot.clone())
                .is_err()
        );

        let mut offer = shard_a
            .begin_handoff(root_id, ShardId(1), 50, snapshot)
            .unwrap();
        assert!(shard_a.ownership_of(root_id).unwrap().is_migrating());
        assert!(shard_a.ownership_of(child_id).unwrap().is_migrating());

        // While migrating, crossing detection does not re-trigger and slab omits migrating entities.
        let moving_root = make_entity(root_id, "hero", ShardId(0), 1, [132.0, 0.0, 0.0], None);
        assert!(shard_a.detect_crossings(&[moving_root.clone()], &topo).is_empty());
        let slab_during_migration =
            shard_a.build_slab_frame(50, "d50".into(), vec![moving_root], vec![root_id], vec![]);
        assert!(slab_during_migration.entities.is_empty());
        assert!(slab_during_migration.removed.is_empty());

        // Attach pre-offer in-flight inputs (including stale seq 10, out-of-order 12/11, and dup 11).
        offer.buffered_inputs = vec![
            make_input(seat, 10, 49),
            make_input(seat, 12, 50),
            make_input(seat, 11, 50),
            make_input(seat, 11, 50),
        ];

        // Inputs arriving at Shard A AFTER the offer was sent get buffered while Migrating.
        assert!(shard_a.buffer_input_if_migrating(seat, make_input(seat, 14, 51)));
        assert!(shard_a.buffer_input_if_migrating(seat, make_input(seat, 13, 51)));
        assert!(shard_a.buffer_input_if_migrating(seat, make_input(seat, 13, 51))); // dup ignored
        assert!(!shard_a.buffer_input_if_migrating(9, make_input(9, 1, 51))); // unrelated seat

        // Shard B accepts the offer and bumps epoch 1 -> 2.
        let (ack, updated_snapshot, offer_replay) =
            shard_b.receive_handoff_offer(offer.clone(), 51).unwrap();
        assert_eq!(ack.handoff_id, offer.handoff_id);
        assert_eq!(ack.root_global_id, root_id);
        assert_eq!(ack.new_owner, ShardId(1));
        assert_eq!(ack.new_epoch, 2);
        assert_eq!(ack.accepted_tick, 51);
        assert_eq!(ack.seat, Some(seat));
        assert_eq!(updated_snapshot.authority_epoch, 2);

        // Offer replay contains strictly seq 11 then 12 (no stale 10, no duplicate 11).
        let offer_seqs: Vec<u32> = offer_replay.iter().map(|i| i.sequence).collect();
        assert_eq!(offer_seqs, vec![11, 12]);

        // Both parent and child are now Owned on Shard B at epoch 2.
        assert!(matches!(
            shard_b.ownership_of(root_id),
            Some(EntityOwnership::Owned {
                epoch: 2,
                seat: Some(3),
                last_input_seq: 12,
            })
        ));
        assert!(matches!(
            shard_b.ownership_of(child_id),
            Some(EntityOwnership::Owned {
                epoch: 2,
                seat: None,
                ..
            })
        ));

        // Duplicate delivery of the same offer to Shard B is rejected (already Owned at epoch 2 >= 1).
        assert!(shard_b.receive_handoff_offer(offer, 52).is_err());

        // Shard A completes the handoff on receiving Ack.
        let post_offer_inputs = shard_a.complete_handoff(&ack).unwrap();
        let post_seqs: Vec<u32> = post_offer_inputs.iter().map(|i| i.sequence).collect();
        assert_eq!(post_seqs, vec![13, 14]);

        // Combined stream after snapshot seq 10 is exact contiguous [11, 12, 13, 14].
        let mut all_replayed = offer_seqs;
        all_replayed.extend(post_seqs);
        assert_eq!(all_replayed, vec![11, 12, 13, 14]);

        // Source Shard A transitioned root & child to Ghost at epoch 2 (still inside A's halo).
        assert!(matches!(
            shard_a.ownership_of(root_id),
            Some(EntityOwnership::Ghost {
                from_shard: ShardId(1),
                epoch: 2,
                last_seen_tick: 51,
                ..
            })
        ));
        assert!(matches!(
            shard_a.ownership_of(child_id),
            Some(EntityOwnership::Ghost {
                from_shard: ShardId(1),
                epoch: 2,
                ..
            })
        ));

        // Stale handoff offer with epoch 1 (< existing ghost epoch 2) is rejected by Shard A.
        let stale_offer = HandoffOffer {
            handoff_id: 999,
            from_shard: ShardId(1),
            to_shard: ShardId(0),
            tick: 55,
            snapshot: EntitySubtreeSnapshot {
                root_global_id: root_id,
                root_id: "hero".into(),
                authority_epoch: 1,
                owner_seat: Some(seat),
                last_input_seq: 10,
                entities: vec![make_record(root_id, "hero", None, [125.0, 0.0, 0.0], [0.0; 3])],
                actor_state: BTreeMap::new(),
                timers: Vec::new(),
            },
            buffered_inputs: Vec::new(),
        };
        assert!(shard_a.receive_handoff_offer(stale_offer, 55).is_err());

        // Return handoff Shard B -> Shard A cleanly bumps epoch 2 -> 3.
        let return_snapshot = EntitySubtreeSnapshot {
            root_global_id: root_id,
            root_id: "hero".into(),
            authority_epoch: 2,
            owner_seat: Some(seat),
            last_input_seq: 14,
            entities: vec![
                make_record(root_id, "hero", None, [124.0, 0.0, 0.0], [-4.0, 0.0, 0.0]),
                make_record(
                    child_id,
                    "sword",
                    Some("hero"),
                    [124.4, 1.2, 0.0],
                    [-4.0, 0.0, 0.0],
                ),
            ],
            actor_state: BTreeMap::new(),
            timers: Vec::new(),
        };
        let return_offer = shard_b
            .begin_handoff(root_id, ShardId(0), 60, return_snapshot)
            .unwrap();
        let (return_ack, return_snap, _) = shard_a
            .receive_handoff_offer(return_offer, 60)
            .unwrap();
        assert_eq!(return_ack.new_epoch, 3);
        assert_eq!(return_snap.authority_epoch, 3);
        shard_b.complete_handoff(&return_ack).unwrap();
        assert!(matches!(
            shard_a.ownership_of(root_id),
            Some(EntityOwnership::Owned { epoch: 3, .. })
        ));
        assert!(matches!(
            shard_b.ownership_of(root_id),
            Some(EntityOwnership::Ghost {
                from_shard: ShardId(0),
                epoch: 3,
                ..
            })
        ));
    }

    #[test]
    fn complete_handoff_removes_entity_when_outside_source_halo() {
        let topo = make_topology_two_shards();
        let mut shard_a = MeshShard::new(MeshShardConfig::new(
            ShardId(0),
            topo.shards[&ShardId(0)].bounds,
            CELL_SIZE,
        ));
        let mut shard_b = MeshShard::new(MeshShardConfig::new(
            ShardId(1),
            topo.shards[&ShardId(1)].bounds,
            CELL_SIZE,
        ));

        let root_id = GlobalNetId::new(0, 200);
        shard_a.register_owned(root_id, 1, None);

        // x = 220.0 -> cell [3,0,0], outside Shard A's halo ([-1..=2]).
        let snapshot = EntitySubtreeSnapshot {
            root_global_id: root_id,
            root_id: "teleporter".into(),
            authority_epoch: 1,
            owner_seat: None,
            last_input_seq: 0,
            entities: vec![make_record(
                root_id,
                "teleporter",
                None,
                [220.0, 0.0, 0.0],
                [0.0; 3],
            )],
            actor_state: BTreeMap::new(),
            timers: Vec::new(),
        };

        let offer = shard_a
            .begin_handoff(root_id, ShardId(1), 10, snapshot)
            .unwrap();
        let (ack, _, _) = shard_b.receive_handoff_offer(offer, 10).unwrap();
        shard_a.complete_handoff(&ack).unwrap();

        assert!(shard_a.ownership_of(root_id).is_none());
        assert!(shard_b.ownership_of(root_id).unwrap().is_owned());
    }

    #[test]
    fn handoff_reject_and_abort_rollback_restores_owned_state_and_inputs() {
        let topo = make_topology_two_shards();
        let mut shard_a = MeshShard::new(MeshShardConfig::new(
            ShardId(0),
            topo.shards[&ShardId(0)].bounds,
            CELL_SIZE,
        ));
        let mut shard_c = MeshShard::new(MeshShardConfig::new(
            ShardId(2),
            CellBounds::new([4, 0, 0], [5, 0, 0]),
            CELL_SIZE,
        ));

        let root_id = GlobalNetId::new(0, 300);
        let child_id = GlobalNetId::new(0, 301);
        let seat = 1u8;

        shard_a.register_owned(root_id, 3, Some(seat));
        shard_a.record_input_seq(root_id, 42);
        shard_a.register_owned(child_id, 3, None);

        let snapshot = EntitySubtreeSnapshot {
            root_global_id: root_id,
            root_id: "runner".into(),
            authority_epoch: 3,
            owner_seat: Some(seat),
            last_input_seq: 42,
            entities: vec![
                make_record(root_id, "runner", None, [131.0, 0.0, 0.0], [1.0, 0.0, 0.0]),
                make_record(
                    child_id,
                    "pack",
                    Some("runner"),
                    [131.0, 1.0, 0.0],
                    [1.0, 0.0, 0.0],
                ),
            ],
            actor_state: BTreeMap::new(),
            timers: Vec::new(),
        };

        let offer = shard_a
            .begin_handoff(root_id, ShardId(1), 100, snapshot)
            .unwrap();
        assert!(shard_a.buffer_input_if_migrating(seat, make_input(seat, 44, 101)));
        assert!(shard_a.buffer_input_if_migrating(seat, make_input(seat, 43, 100)));

        // Misrouted offer to Shard C is rejected cleanly.
        let reject = shard_c.receive_handoff_offer(offer.clone(), 101).unwrap_err();
        assert_eq!(reject.handoff_id, offer.handoff_id);
        assert_eq!(reject.root_global_id, root_id);

        // Stale reject with wrong handoff_id is ignored with Err and does not abort active migration.
        let wrong_reject = HandoffReject {
            handoff_id: offer.handoff_id + 99,
            root_global_id: root_id,
            reason: "stale".into(),
        };
        assert!(shard_a.abort_handoff(&wrong_reject).is_err());
        assert!(shard_a.ownership_of(root_id).unwrap().is_migrating());

        // Valid reject cleanly rolls back both root and child to Owned and returns buffered inputs.
        let local_replay = shard_a.abort_handoff(&reject).unwrap();
        let seqs: Vec<u32> = local_replay.iter().map(|i| i.sequence).collect();
        assert_eq!(seqs, vec![43, 44]);

        assert!(matches!(
            shard_a.ownership_of(root_id),
            Some(EntityOwnership::Owned {
                epoch: 3,
                seat: Some(1),
                last_input_seq: 42,
            })
        ));
        assert!(matches!(
            shard_a.ownership_of(child_id),
            Some(EntityOwnership::Owned {
                epoch: 3,
                seat: None,
                last_input_seq: 0,
            })
        ));
        assert!(!shard_a.buffer_input_if_migrating(seat, make_input(seat, 45, 102)));
    }

    #[test]
    fn cross_shard_intent_dedup_bounded_window_and_deterministic_order() {
        let mut cfg_a = MeshShardConfig::new(
            ShardId(0),
            CellBounds::new([0, 0, 0], [1, 0, 0]),
            CELL_SIZE,
        );
        cfg_a.max_intent_dedup = 4;
        let mut shard_a = MeshShard::new(cfg_a);
        let mut shard_b = MeshShard::new(MeshShardConfig::new(
            ShardId(1),
            CellBounds::new([2, 0, 0], [3, 0, 0]),
            CELL_SIZE,
        ));
        let mut shard_c = MeshShard::new(MeshShardConfig::new(
            ShardId(2),
            CellBounds::new([4, 0, 0], [5, 0, 0]),
            CELL_SIZE,
        ));

        let target = GlobalNetId::new(0, 77);
        let i_c_t10 = shard_c.create_intent(ShardId(0), target, 10, "damage", json!({ "amt": 5 }));
        let i_b_t12 = shard_b.create_intent(ShardId(0), target, 12, "impulse", json!({ "dx": 2 }));
        let i_b_t10_a = shard_b.create_intent(ShardId(0), target, 10, "damage", json!({ "amt": 3 }));
        let i_b_t10_b = shard_b.create_intent(ShardId(0), target, 10, "damage", json!({ "amt": 7 }));
        let wrong_target =
            shard_b.create_intent(ShardId(2), target, 9, "damage", json!({ "amt": 99 }));

        // Wrong target rejected.
        assert!(!shard_a.ingest_intent(wrong_target));

        // Ingest in scrambled order with duplicates.
        assert!(shard_a.ingest_intent(i_b_t12.clone()));
        assert!(shard_a.ingest_intent(i_c_t10.clone()));
        assert!(shard_a.ingest_intent(i_b_t10_b.clone()));
        assert!(!shard_a.ingest_intent(i_c_t10.clone())); // duplicate rejected!
        assert!(shard_a.ingest_intent(i_b_t10_a.clone()));
        assert!(!shard_a.ingest_intent(i_b_t12.clone())); // duplicate rejected!

        // Deterministic sort: (source_tick, origin_shard, intent_id).
        let drained = shard_a.drain_intents_for_tick();
        let keys: Vec<(u32, ShardId, u64)> = drained
            .iter()
            .map(|i| (i.source_tick, i.origin_shard, i.intent_id))
            .collect();
        assert_eq!(
            keys,
            vec![
                (10, ShardId(1), i_b_t10_a.intent_id),
                (10, ShardId(1), i_b_t10_b.intent_id),
                (10, ShardId(2), i_c_t10.intent_id),
                (12, ShardId(1), i_b_t12.intent_id),
            ]
        );
        assert!(shard_a.drain_intents_for_tick().is_empty());

        // Still deduplicated after drain while inside max_intent_dedup window.
        assert!(!shard_a.ingest_intent(i_b_t10_a.clone()));

        // Pushing a 5th distinct intent evicts the oldest entry (`i_b_t12`) to respect max_intent_dedup = 4.
        let i_c_t15 = shard_c.create_intent(ShardId(0), target, 15, "heal", json!({ "amt": 4 }));
        assert!(shard_a.ingest_intent(i_c_t15));
        assert_eq!(shard_a.seen_intents.len(), 4);
        assert_eq!(shard_a.seen_intent_set.len(), 4);
        // Recent intent is still blocked; evicted oldest can be accepted again if re-sent.
        assert!(!shard_a.ingest_intent(i_b_t10_a));
        assert!(shard_a.ingest_intent(i_b_t12));
    }

    #[test]
    fn update_bounds_and_build_slab_frame_and_health() {
        let mut shard = MeshShard::new(MeshShardConfig::new(
            ShardId(0),
            CellBounds::new([0, 0, 0], [1, 0, 0]),
            CELL_SIZE,
        ));
        shard.update_bounds(CellBounds::new([0, 0, 0], [0, 0, 0]), 4);
        assert_eq!(shard.bounds(), CellBounds::new([0, 0, 0], [0, 0, 0]));
        assert_eq!(shard.topology_version, 4);
        // Stale topology update is ignored.
        shard.update_bounds(CellBounds::new([0, 0, 0], [9, 0, 0]), 2);
        assert_eq!(shard.topology_version, 4);
        assert_eq!(shard.bounds(), CellBounds::new([0, 0, 0], [0, 0, 0]));

        let owned_id = GlobalNetId::new(0, 1);
        let ghost_id = GlobalNetId::new(1, 2);
        let despawned_id = GlobalNetId::new(0, 3);
        shard.register_owned(owned_id, 5, Some(0));

        let ghost_ent = make_entity(ghost_id, "neighbor", ShardId(1), 2, [70.0, 0.0, 0.0], None);
        shard.ingest_ghost_batch(GhostBatch {
            from_shard: ShardId(1),
            to_shard: ShardId(0),
            tick: 10,
            topology_version: 4,
            ghosts: vec![BorderGhost {
                entity: ghost_ent.clone(),
                linear_velocity: [0.0; 3],
                radius_m: 0.5,
            }],
            removed: Vec::new(),
        });

        // Input entity has stale epoch/authoritative=false; build_slab_frame fixes it and drops ghosts.
        let mut owned_ent = make_entity(owned_id, "hero", ShardId(0), 1, [10.0, 0.0, 0.0], None);
        owned_ent.authoritative = false;

        let frame = shard.build_slab_frame(
            10,
            "digest10".into(),
            vec![owned_ent.clone(), ghost_ent.clone()],
            vec![despawned_id, ghost_id],
            vec![MeshEvent {
                id: "ev1".into(),
                tick: 10,
                kind: "hit".into(),
                detail: "ok".into(),
            }],
        );
        assert_eq!(frame.shard, ShardId(0));
        assert_eq!(frame.topology_version, 4);
        assert_eq!(frame.entities.len(), 1);
        assert_eq!(frame.entities[0].global_id, owned_id);
        assert!(frame.entities[0].authoritative);
        assert_eq!(frame.entities[0].authority_epoch, 5);
        assert_eq!(frame.entities[0].owner_seat, Some(0));
        // Ghost ID is stripped from authoritative removals while despawned owned ID is preserved.
        assert_eq!(frame.removed, vec![despawned_id]);
        assert_eq!(frame.events.len(), 1);

        let health = shard.build_health(10, 4.2, &[owned_ent, ghost_ent]);
        assert_eq!(health.seats, 1);
        assert_eq!(health.owned_entities, 1);
        assert_eq!(health.ghost_entities, 1);
        assert_eq!(health.cell_load.get(&[0, 0, 0]), Some(&1));
        assert_eq!(health.cell_load.len(), 1);
    }
}
