//! Mesh Coordinator: cell-to-shard topology ownership, dynamic hot-cell split/merge, and SQLite checkpointing.

use super::protocol::{
    CellBounds, EntitySubtreeSnapshot, GlobalNetId, MeshTopology, RebalancePlan, ShardAssignment,
    ShardHealth, ShardId,
};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::{cmp::Reverse, collections::BTreeMap, path::Path, time::Duration};

/// Thresholds and hysteresis policy driving dynamic hot-cell splits and cold-cell merges.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RebalancePolicy {
    pub split_seats: usize,
    pub split_entities: usize,
    pub split_tick_ms: f32,
    pub merge_seats: usize,
    pub merge_entities: usize,
    pub merge_tick_ms: f32,
    pub cooldown_ticks: u32,
}

impl Default for RebalancePolicy {
    fn default() -> Self {
        Self {
            split_seats: 160,
            split_entities: 2048,
            split_tick_ms: 10.0,
            merge_seats: 32,
            merge_entities: 256,
            merge_tick_ms: 3.0,
            cooldown_ticks: 600,
        }
    }
}

/// Authoritative cell-to-shard topology coordinator with dynamic load-balanced split/merge.
#[derive(Clone, Debug)]
pub struct MeshCoordinator {
    topology: MeshTopology,
    idle_shards: BTreeMap<ShardId, String>,
    health: BTreeMap<ShardId, ShardHealth>,
    policy: RebalancePolicy,
    last_rebalance_tick: Option<u32>,
}

impl MeshCoordinator {
    pub fn new(cell_size: f32, policy: RebalancePolicy) -> Self {
        let cell_size = if cell_size.is_finite() && cell_size > 0.0 {
            cell_size
        } else {
            1.0
        };
        Self {
            topology: MeshTopology {
                version: 0,
                cell_size,
                shards: BTreeMap::new(),
            },
            idle_shards: BTreeMap::new(),
            health: BTreeMap::new(),
            policy,
            last_rebalance_tick: None,
        }
    }

    pub fn topology(&self) -> &MeshTopology {
        &self.topology
    }

    pub fn idle_shards(&self) -> &BTreeMap<ShardId, String> {
        &self.idle_shards
    }

    pub fn health(&self) -> &BTreeMap<ShardId, ShardHealth> {
        &self.health
    }

    pub fn policy(&self) -> &RebalancePolicy {
        &self.policy
    }

    pub fn last_rebalance_tick(&self) -> Option<u32> {
        self.last_rebalance_tick
    }

    /// Register an active shard owning `bounds`, rejecting invalid or overlapping partitions.
    pub fn register_shard(
        &mut self,
        shard: ShardId,
        bounds: CellBounds,
        address: impl Into<String>,
    ) -> Result<()> {
        ensure!(
            bounds.valid(),
            "invalid cell bounds {:?} for shard {:?}",
            bounds,
            shard
        );
        ensure!(
            !self.topology.shards.contains_key(&shard),
            "shard {:?} is already active in topology",
            shard
        );
        for existing in self.topology.shards.values() {
            ensure!(
                !existing.bounds.intersects(&bounds),
                "shard {:?} bounds {:?} overlap active shard {:?} bounds {:?}",
                shard,
                bounds,
                existing.shard,
                existing.bounds
            );
        }

        let address = address.into();
        self.idle_shards.remove(&shard);
        self.topology.shards.insert(
            shard,
            ShardAssignment {
                shard,
                bounds,
                address,
                epoch: 1,
            },
        );
        self.topology.version = self.topology.version.saturating_add(1);
        self.validate_topology()
    }

    /// Add a standby shard to the idle pool; rejects shard IDs already active in `topology`.
    pub fn add_idle_shard(&mut self, shard: ShardId, address: impl Into<String>) -> Result<()> {
        ensure!(
            !self.topology.shards.contains_key(&shard),
            "cannot add shard {:?} as idle: already active in topology",
            shard
        );
        self.idle_shards.insert(shard, address.into());
        Ok(())
    }

    /// Verify every active shard has valid bounds, pairwise zero overlap, and disjoint idle pool.
    pub fn validate_topology(&self) -> Result<()> {
        validate_topology_parts(&self.topology, &self.idle_shards)
    }

    /// Record the latest health telemetry snapshot from a shard.
    pub fn record_health(&mut self, report: ShardHealth) {
        self.health.insert(report.shard, report);
    }

    /// Evaluate whether the mesh should perform a hot-cell split or cold-cell merge at `current_tick`.
    pub fn evaluate_rebalance(&self, current_tick: u32) -> Option<RebalancePlan> {
        if let Some(last_tick) = self.last_rebalance_tick {
            if current_tick.saturating_sub(last_tick) < self.policy.cooldown_ticks {
                return None;
            }
        }

        // 1. Hot-cell split: choose the most overloaded splittable active shard when an idle shard exists.
        if let Some(&new_shard) = self.idle_shards.keys().next() {
            let mut best_hot: Option<(&ShardAssignment, &ShardHealth, f64)> = None;
            for assignment in self.topology.shards.values() {
                if !is_splittable(assignment.bounds) {
                    continue;
                }
                let Some(report) = self.health.get(&assignment.shard) else {
                    continue;
                };
                if !self.breaches_split(report) {
                    continue;
                }
                let score = self.overload_score(report);
                let replace = match best_hot {
                    None => true,
                    Some((_, _, best_score)) => score > best_score,
                };
                if replace {
                    best_hot = Some((assignment, report, score));
                }
            }

            if let Some((assignment, report, _)) = best_hot {
                if let Some((keep_bounds, transfer_bounds)) =
                    choose_balanced_split(assignment.bounds, &report.cell_load)
                {
                    return Some(RebalancePlan::Split {
                        from_shard: assignment.shard,
                        new_shard,
                        keep_bounds,
                        transfer_bounds,
                        new_topology_version: self.topology.version.saturating_add(1),
                    });
                }
            }
        }

        // 2. Cold-cell merge: find two adjacent face-matching active shards both below merge thresholds.
        let shards: Vec<&ShardAssignment> = self.topology.shards.values().collect();
        let mut best_merge: Option<((usize, usize, ShardId, ShardId), ShardId, ShardId, CellBounds)> =
            None;

        for i in 0..shards.len() {
            let a = shards[i];
            let Some(ha) = self.health.get(&a.shard) else {
                continue;
            };
            if !self.under_merge(ha) {
                continue;
            }
            for j in (i + 1)..shards.len() {
                let b = shards[j];
                let Some(hb) = self.health.get(&b.shard) else {
                    continue;
                };
                if !self.under_merge(hb) {
                    continue;
                }
                let Some(merged_bounds) = exact_merge_bounds(a.bounds, b.bounds) else {
                    continue;
                };

                // Keep the heavier shard (tie-breaking to lower ShardId) to minimize entity migration.
                let (into_shard, absorbed_shard) = if (ha.owned_entities, ha.seats, Reverse(a.shard))
                    >= (hb.owned_entities, hb.seats, Reverse(b.shard))
                {
                    (a.shard, b.shard)
                } else {
                    (b.shard, a.shard)
                };

                let rank = (
                    ha.seats.saturating_add(hb.seats),
                    ha.owned_entities.saturating_add(hb.owned_entities),
                    into_shard,
                    absorbed_shard,
                );
                let replace = match &best_merge {
                    None => true,
                    Some((best_rank, _, _, _)) => rank < *best_rank,
                };
                if replace {
                    best_merge = Some((rank, absorbed_shard, into_shard, merged_bounds));
                }
            }
        }

        best_merge.map(|(_, absorbed_shard, into_shard, merged_bounds)| RebalancePlan::Merge {
            absorbed_shard,
            into_shard,
            merged_bounds,
            new_topology_version: self.topology.version.saturating_add(1),
        })
    }

    /// Atomically apply a `RebalancePlan`, bump `topology.version`, validate zero overlap and
    /// exact cell-count conservation, update cooldown state, and return the resulting topology.
    pub fn apply_rebalance(
        &mut self,
        plan: &RebalancePlan,
        current_tick: u32,
    ) -> Result<MeshTopology> {
        self.validate_topology()?;
        let total_cells_before = total_cell_count(&self.topology)?;
        let expected_version = self.topology.version.saturating_add(1);

        let mut next_topology = self.topology.clone();
        let mut next_idle = self.idle_shards.clone();
        let mut absorbed_to_clear: Option<ShardId> = None;

        match plan {
            RebalancePlan::Split {
                from_shard,
                new_shard,
                keep_bounds,
                transfer_bounds,
                new_topology_version,
            } => {
                ensure!(
                    *new_topology_version == expected_version,
                    "rebalance plan version mismatch: expected {expected_version}, got {new_topology_version}"
                );
                ensure!(
                    from_shard != new_shard,
                    "cannot split shard {:?} into itself",
                    from_shard
                );
                ensure!(
                    keep_bounds.valid() && transfer_bounds.valid(),
                    "split bounds must both be valid: keep={:?}, transfer={:?}",
                    keep_bounds,
                    transfer_bounds
                );
                ensure!(
                    !keep_bounds.intersects(transfer_bounds),
                    "split bounds must be disjoint: keep={:?}, transfer={:?}",
                    keep_bounds,
                    transfer_bounds
                );
                ensure!(
                    !next_topology.shards.contains_key(new_shard),
                    "target split shard {:?} is already active",
                    new_shard
                );
                let new_address = next_idle.remove(new_shard).with_context(|| {
                    format!("target split shard {:?} is not in idle pool", new_shard)
                })?;

                let from = next_topology.shards.get_mut(from_shard).with_context(|| {
                    format!("source split shard {:?} is not active", from_shard)
                })?;
                ensure!(
                    exact_merge_bounds(*keep_bounds, *transfer_bounds) == Some(from.bounds),
                    "split bounds {:?} + {:?} do not exactly partition source bounds {:?}",
                    keep_bounds,
                    transfer_bounds,
                    from.bounds
                );

                from.bounds = *keep_bounds;
                from.epoch = from.epoch.saturating_add(1);

                next_topology.shards.insert(
                    *new_shard,
                    ShardAssignment {
                        shard: *new_shard,
                        bounds: *transfer_bounds,
                        address: new_address,
                        epoch: 1,
                    },
                );
                next_topology.version = *new_topology_version;
            }
            RebalancePlan::Merge {
                absorbed_shard,
                into_shard,
                merged_bounds,
                new_topology_version,
            } => {
                ensure!(
                    *new_topology_version == expected_version,
                    "rebalance plan version mismatch: expected {expected_version}, got {new_topology_version}"
                );
                ensure!(
                    absorbed_shard != into_shard,
                    "cannot merge shard {:?} into itself",
                    absorbed_shard
                );
                ensure!(
                    merged_bounds.valid(),
                    "merged bounds {:?} must be valid",
                    merged_bounds
                );

                let absorbed = next_topology
                    .shards
                    .remove(absorbed_shard)
                    .with_context(|| {
                        format!("absorbed shard {:?} is not active", absorbed_shard)
                    })?;
                let into = next_topology.shards.get_mut(into_shard).with_context(|| {
                    format!("destination merge shard {:?} is not active", into_shard)
                })?;
                ensure!(
                    exact_merge_bounds(absorbed.bounds, into.bounds) == Some(*merged_bounds),
                    "shards {:?} ({:?}) and {:?} ({:?}) do not form exact merged bounds {:?}",
                    absorbed_shard,
                    absorbed.bounds,
                    into_shard,
                    into.bounds,
                    merged_bounds
                );

                into.bounds = *merged_bounds;
                into.epoch = into.epoch.saturating_add(1);
                next_idle.insert(absorbed.shard, absorbed.address);
                next_topology.version = *new_topology_version;
                absorbed_to_clear = Some(*absorbed_shard);
            }
        }

        validate_topology_parts(&next_topology, &next_idle)?;
        let total_cells_after = total_cell_count(&next_topology)?;
        ensure!(
            total_cells_before == total_cells_after,
            "rebalance violated cell count conservation: before={total_cells_before}, after={total_cells_after}"
        );

        self.topology = next_topology;
        self.idle_shards = next_idle;
        if let Some(absorbed) = absorbed_to_clear {
            self.health.remove(&absorbed);
        }
        self.last_rebalance_tick = Some(current_tick);
        Ok(self.topology.clone())
    }

    fn breaches_split(&self, h: &ShardHealth) -> bool {
        let tick_breach = h.tick_ms_p95.is_finite() && h.tick_ms_p95 >= self.policy.split_tick_ms;
        h.seats >= self.policy.split_seats
            || h.owned_entities >= self.policy.split_entities
            || tick_breach
    }

    fn under_merge(&self, h: &ShardHealth) -> bool {
        let tick_under = h.tick_ms_p95.is_finite() && h.tick_ms_p95 <= self.policy.merge_tick_ms;
        h.seats <= self.policy.merge_seats
            && h.owned_entities <= self.policy.merge_entities
            && tick_under
    }

    fn overload_score(&self, h: &ShardHealth) -> f64 {
        let seat_ratio = if self.policy.split_seats > 0 {
            h.seats as f64 / self.policy.split_seats as f64
        } else {
            0.0
        };
        let entity_ratio = if self.policy.split_entities > 0 {
            h.owned_entities as f64 / self.policy.split_entities as f64
        } else {
            0.0
        };
        let tick_ratio = if self.policy.split_tick_ms > 0.0 && h.tick_ms_p95.is_finite() {
            h.tick_ms_p95 as f64 / self.policy.split_tick_ms as f64
        } else {
            0.0
        };
        seat_ratio.max(entity_ratio).max(tick_ratio)
    }
}

fn validate_topology_parts(
    topology: &MeshTopology,
    idle_shards: &BTreeMap<ShardId, String>,
) -> Result<()> {
    let shards: Vec<(&ShardId, &ShardAssignment)> = topology.shards.iter().collect();
    for i in 0..shards.len() {
        let (id, a) = shards[i];
        ensure!(
            a.shard == *id,
            "topology key {:?} mismatches assignment shard {:?}",
            id,
            a.shard
        );
        ensure!(
            a.bounds.valid(),
            "shard {:?} has invalid cell bounds {:?}",
            a.shard,
            a.bounds
        );
        ensure!(
            !idle_shards.contains_key(id),
            "shard {:?} is simultaneously active and idle",
            id
        );
        for &(_, b) in &shards[(i + 1)..] {
            ensure!(
                !a.bounds.intersects(&b.bounds),
                "shards {:?} ({:?}) and {:?} ({:?}) have overlapping cell bounds",
                a.shard,
                a.bounds,
                b.shard,
                b.bounds
            );
        }
    }
    Ok(())
}

fn total_cell_count(topology: &MeshTopology) -> Result<u64> {
    let mut sum = 0u64;
    for a in topology.shards.values() {
        sum = sum
            .checked_add(a.bounds.cell_count())
            .context("topology total cell count overflowed u64")?;
    }
    Ok(sum)
}

fn is_splittable(bounds: CellBounds) -> bool {
    bounds.valid()
        && (bounds.max[0] > bounds.min[0]
            || bounds.max[1] > bounds.min[1]
            || bounds.max[2] > bounds.min[2])
}

fn axis_extent(bounds: CellBounds, axis: usize) -> u64 {
    (bounds.max[axis] as i64 - bounds.min[axis] as i64 + 1) as u64
}

fn geometric_midpoint(bounds: CellBounds, axis: usize) -> i32 {
    let lo = bounds.min[axis] as i64;
    let hi = bounds.max[axis] as i64;
    (lo + (hi - lo) / 2) as i32
}

fn split_along(bounds: CellBounds, axis: usize, split_at: i32) -> (CellBounds, CellBounds) {
    let mut keep = bounds;
    let mut transfer = bounds;
    keep.max[axis] = split_at;
    transfer.min[axis] = split_at + 1;
    (keep, transfer)
}

/// Partition `bounds` into two valid, disjoint, volume-conserving `CellBounds`.
///
/// Minimizes `|left_load - right_load|` across all splittable axes using `cell_load`,
/// breaking ties by widest axis and geometric midpoint (which also handles empty or
/// uniform load distributions cleanly).
fn choose_balanced_split(
    bounds: CellBounds,
    cell_load: &BTreeMap<[i32; 3], u32>,
) -> Option<(CellBounds, CellBounds)> {
    if !is_splittable(bounds) {
        return None;
    }

    let in_bounds: Vec<([i32; 3], u64)> = cell_load
        .iter()
        .filter(|&(&cell, &w)| w > 0 && bounds.contains_cell(cell))
        .map(|(&cell, &w)| (cell, w as u64))
        .collect();
    let total_load: u64 = in_bounds.iter().map(|(_, w)| *w).sum();

    // Empty or all-zero heatmap: fall back directly to geometric midpoint along the widest axis.
    if total_load == 0 {
        let best_axis = (0..3)
            .filter(|&a| bounds.max[a] > bounds.min[a])
            .max_by_key(|&a| (axis_extent(bounds, a), Reverse(a)))?;
        let mid = geometric_midpoint(bounds, best_axis);
        return Some(split_along(bounds, best_axis, mid));
    }

    // Check whether load is strictly uniform across every single cell in `bounds`.
    let is_uniform = (in_bounds.len() as u64) == bounds.cell_count()
        && in_bounds
            .first()
            .is_some_and(|(_, first_w)| in_bounds.iter().all(|(_, w)| w == first_w));
    if is_uniform {
        let best_axis = (0..3)
            .filter(|&a| bounds.max[a] > bounds.min[a])
            .max_by_key(|&a| (axis_extent(bounds, a), Reverse(a)))?;
        let mid = geometric_midpoint(bounds, best_axis);
        return Some(split_along(bounds, best_axis, mid));
    }

    let mut best: Option<((u64, Reverse<u64>, u64, usize, i32), usize, i32)> = None;

    for axis in 0..3 {
        if bounds.max[axis] <= bounds.min[axis] {
            continue;
        }
        let lo = bounds.min[axis];
        let hi = bounds.max[axis];
        let max_split = hi - 1;
        let extent = axis_extent(bounds, axis);
        let mid = geometric_midpoint(bounds, axis);

        let mut slice_loads: BTreeMap<i32, u64> = BTreeMap::new();
        for &(cell, w) in &in_bounds {
            *slice_loads.entry(cell[axis]).or_insert(0) += w;
        }
        let slices: Vec<(i32, u64)> = slice_loads.into_iter().collect();

        let mut consider_interval = |seg_lo: i32, seg_hi: i32, left_load: u64| {
            if seg_lo > seg_hi {
                return;
            }
            let split_at = mid.clamp(seg_lo, seg_hi);
            let right_load = total_load.saturating_sub(left_load);
            let load_diff = left_load.abs_diff(right_load);
            let keep_len = (split_at as i64 - lo as i64 + 1) as u64;
            let transfer_len = (hi as i64 - split_at as i64) as u64;
            let geom_diff = keep_len.abs_diff(transfer_len);
            let key = (load_diff, Reverse(extent), geom_diff, axis, split_at);
            let replace = match best {
                None => true,
                Some((best_key, _, _)) => key < best_key,
            };
            if replace {
                best = Some((key, axis, split_at));
            }
        };

        // Interval strictly before the first occupied coordinate along this axis.
        if let Some(&(first_coord, _)) = slices.first() {
            if lo < first_coord {
                consider_interval(lo, (first_coord - 1).min(max_split), 0);
            }
        }

        // Intervals between consecutive occupied coordinates (and trailing empty tail).
        let mut cumulative = 0u64;
        for idx in 0..slices.len() {
            let (coord, w) = slices[idx];
            cumulative = cumulative.saturating_add(w);
            let seg_lo = coord;
            let seg_hi = if idx + 1 < slices.len() {
                (slices[idx + 1].0 - 1).min(max_split)
            } else {
                max_split
            };
            consider_interval(seg_lo, seg_hi, cumulative);
        }
    }

    let (_, axis, split_at) = best?;
    let (keep, transfer) = split_along(bounds, axis, split_at);
    debug_assert!(keep.valid() && transfer.valid());
    debug_assert!(!keep.intersects(&transfer));
    debug_assert_eq!(keep.cell_count() + transfer.cell_count(), bounds.cell_count());
    Some((keep, transfer))
}

/// If `a` and `b` are disjoint, valid bounds sharing an exact matching face, returns their exact
/// axis-aligned union with `union.cell_count() == a.cell_count() + b.cell_count()`.
fn exact_merge_bounds(a: CellBounds, b: CellBounds) -> Option<CellBounds> {
    if !a.valid() || !b.valid() || a.intersects(&b) {
        return None;
    }

    for axis in 0..3 {
        let other_match = (0..3)
            .filter(|&o| o != axis)
            .all(|o| a.min[o] == b.min[o] && a.max[o] == b.max[o]);
        if !other_match {
            continue;
        }
        let contiguous = a.max[axis].checked_add(1) == Some(b.min[axis])
            || b.max[axis].checked_add(1) == Some(a.min[axis]);
        if contiguous {
            let merged = CellBounds::new(
                [
                    a.min[0].min(b.min[0]),
                    a.min[1].min(b.min[1]),
                    a.min[2].min(b.min[2]),
                ],
                [
                    a.max[0].max(b.max[0]),
                    a.max[1].max(b.max[1]),
                    a.max[2].max(b.max[2]),
                ],
            );
            if merged.valid() && Some(merged.cell_count()) == a.cell_count().checked_add(b.cell_count())
            {
                return Some(merged);
            }
        }
    }

    None
}

/// SQLite-backed durable checkpoint store for mesh topology, entity subtrees, and rebalance audit history.
#[derive(Debug)]
pub struct MeshStore {
    conn: Connection,
}

impl MeshStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).with_context(|| {
                    format!("create parent directories for mesh store {}", path.display())
                })?;
            }
        }
        let conn = Connection::open(engine::project::for_library(path.into()))
            .with_context(|| format!("open SQLite mesh store at {}", path.display()))?;
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")?;
        Self::init(conn)
    }

    pub fn in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory().context("open in-memory SQLite mesh store")?;
        Self::init(conn)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS mesh_topology (
                version INTEGER PRIMARY KEY,
                cell_size REAL NOT NULL,
                payload BLOB NOT NULL,
                updated_tick INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS mesh_entities (
                global_id INTEGER PRIMARY KEY,
                shard_id INTEGER NOT NULL,
                authority_epoch INTEGER NOT NULL,
                root_id TEXT NOT NULL,
                payload BLOB NOT NULL,
                updated_tick INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_mesh_entities_shard
                ON mesh_entities(shard_id);
            CREATE TABLE IF NOT EXISTS mesh_rebalance_log (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                topology_version INTEGER NOT NULL,
                tick INTEGER NOT NULL,
                payload BLOB NOT NULL
            );",
        )
        .context("initialize mesh SQLite schema")?;
        Ok(Self { conn })
    }

    pub fn save_topology(&self, topology: &MeshTopology, tick: u32) -> Result<()> {
        let version = i64::try_from(topology.version).context("topology version exceeds i64")?;
        let payload = serde_json::to_vec(topology)?;
        self.conn.execute(
            "INSERT INTO mesh_topology (version, cell_size, payload, updated_tick)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(version) DO UPDATE SET
                 cell_size = excluded.cell_size,
                 payload = excluded.payload,
                 updated_tick = excluded.updated_tick",
            params![version, topology.cell_size as f64, payload, tick as i64],
        )?;
        Ok(())
    }

    pub fn load_latest_topology(&self) -> Result<Option<MeshTopology>> {
        let payload: Option<Vec<u8>> = self
            .conn
            .query_row(
                "SELECT payload FROM mesh_topology ORDER BY version DESC LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        match payload {
            Some(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
            None => Ok(None),
        }
    }

    /// Persist an authoritative entity subtree snapshot with a monotonic epoch guard.
    ///
    /// Returns `Ok(true)` when inserted or updated (`snapshot.authority_epoch >= stored.authority_epoch`),
    /// and `Ok(false)` if a stale lower epoch attempted to overwrite a newer authority.
    pub fn checkpoint_entity(
        &self,
        shard: ShardId,
        snapshot: &EntitySubtreeSnapshot,
        tick: u32,
    ) -> Result<bool> {
        let global_id = snapshot.root_global_id.pack() as i64;
        let payload = serde_json::to_vec(snapshot)?;
        let changed = self.conn.execute(
            "INSERT INTO mesh_entities (global_id, shard_id, authority_epoch, root_id, payload, updated_tick)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(global_id) DO UPDATE SET
                 shard_id = excluded.shard_id,
                 authority_epoch = excluded.authority_epoch,
                 root_id = excluded.root_id,
                 payload = excluded.payload,
                 updated_tick = excluded.updated_tick
             WHERE excluded.authority_epoch >= mesh_entities.authority_epoch",
            params![
                global_id,
                shard.0 as i64,
                snapshot.authority_epoch as i64,
                &snapshot.root_id,
                payload,
                tick as i64,
            ],
        )?;
        Ok(changed > 0)
    }

    /// Delete an entity checkpoint only when the caller's epoch `min_epoch` is at least the stored
    /// `authority_epoch` (fencing stale deletes from previous shard owners).
    pub fn delete_entity(&self, global_id: GlobalNetId, min_epoch: u32) -> Result<bool> {
        let changed = self.conn.execute(
            "DELETE FROM mesh_entities WHERE global_id = ?1 AND authority_epoch <= ?2",
            params![global_id.pack() as i64, min_epoch as i64],
        )?;
        Ok(changed > 0)
    }

    /// Load all checkpointed entity subtrees currently owned by `shard` (e.g. for shard crash recovery).
    pub fn load_entities_for_shard(&self, shard: ShardId) -> Result<Vec<EntitySubtreeSnapshot>> {
        let mut stmt = self.conn.prepare(
            "SELECT payload FROM mesh_entities WHERE shard_id = ?1 ORDER BY global_id ASC",
        )?;
        let rows = stmt.query_map(params![shard.0 as i64], |row| row.get::<_, Vec<u8>>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let bytes = row?;
            out.push(serde_json::from_slice(&bytes)?);
        }
        Ok(out)
    }

    pub fn record_rebalance(&self, plan: &RebalancePlan, tick: u32) -> Result<()> {
        let topology_version = match plan {
            RebalancePlan::Split {
                new_topology_version,
                ..
            }
            | RebalancePlan::Merge {
                new_topology_version,
                ..
            } => i64::try_from(*new_topology_version)
                .context("rebalance topology version exceeds i64")?,
        };
        let payload = serde_json::to_vec(plan)?;
        self.conn.execute(
            "INSERT INTO mesh_rebalance_log (topology_version, tick, payload) VALUES (?1, ?2, ?3)",
            params![topology_version, tick as i64, payload],
        )?;
        Ok(())
    }

    pub fn rebalance_history(&self) -> Result<Vec<RebalancePlan>> {
        let mut stmt = self
            .conn
            .prepare("SELECT payload FROM mesh_rebalance_log ORDER BY id ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, Vec<u8>>(0))?;
        let mut out = Vec::new();
        for row in rows {
            let bytes = row?;
            out.push(serde_json::from_slice(&bytes)?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::protocol::SubtreeEntityRecord;
    use serde_json::json;

    fn sample_snapshot(
        origin_shard: u16,
        local_id: u32,
        root_id: &str,
        epoch: u32,
        pos: [f32; 3],
    ) -> EntitySubtreeSnapshot {
        let gid = GlobalNetId::new(origin_shard, local_id);
        let mut components = BTreeMap::new();
        components.insert("hp".into(), json!(100));
        let mut actor_state = BTreeMap::new();
        actor_state.insert("stamina".into(), json!(87.5));

        EntitySubtreeSnapshot {
            root_global_id: gid,
            root_id: root_id.to_string(),
            authority_epoch: epoch,
            owner_seat: Some(3),
            last_input_seq: 42,
            entities: vec![SubtreeEntityRecord {
                global_id: gid,
                id: root_id.to_string(),
                parent_id: None,
                translation: pos,
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
                linear_velocity: [1.5, 0.0, -0.5],
                angular_velocity: [0.0, 0.2, 0.0],
                grounded: true,
                visible: true,
                components,
                presentation: Some(json!({"clip": "run"})),
            }],
            actor_state,
            timers: vec![json!({"id": "cooldown", "remaining": 1.25})],
        }
    }

    #[test]
    fn rejects_invalid_and_overlapping_bounds() {
        let mut coord = MeshCoordinator::new(64.0, RebalancePolicy::default());

        // Invalid inverted bounds (min > max on X)
        assert!(coord
            .register_shard(
                ShardId(1),
                CellBounds::new([4, 0, 0], [2, 0, 0]),
                "127.0.0.1:7101"
            )
            .is_err());

        // Register valid shard 1
        coord
            .register_shard(
                ShardId(1),
                CellBounds::new([0, 0, 0], [3, 1, 3]),
                "127.0.0.1:7101",
            )
            .unwrap();

        // Reject overlapping shard 2 (shares x=3 face)
        assert!(coord
            .register_shard(
                ShardId(2),
                CellBounds::new([3, 0, 0], [6, 1, 3]),
                "127.0.0.1:7102"
            )
            .is_err());

        // Reject duplicate shard ID
        assert!(coord
            .register_shard(
                ShardId(1),
                CellBounds::new([4, 0, 0], [7, 1, 3]),
                "127.0.0.1:7101"
            )
            .is_err());

        // Reject adding active shard to idle pool
        assert!(coord.add_idle_shard(ShardId(1), "127.0.0.1:7101").is_err());

        // Register adjacent disjoint shard 2 succeeds
        coord
            .register_shard(
                ShardId(2),
                CellBounds::new([4, 0, 0], [7, 1, 3]),
                "127.0.0.1:7102",
            )
            .unwrap();
        coord.validate_topology().unwrap();
    }

    #[test]
    fn hotspot_250_player_split_balances_heatmap_conserves_cells_and_enforces_cooldown() {
        let policy = RebalancePolicy::default();
        let mut coord = MeshCoordinator::new(64.0, policy);

        // 8x1x4 = 32 cells owned by shard 1
        let initial_bounds = CellBounds::new([0, 0, 0], [7, 0, 3]);
        coord
            .register_shard(ShardId(1), initial_bounds, "127.0.0.1:7101")
            .unwrap();
        coord
            .add_idle_shard(ShardId(2), "127.0.0.1:7102")
            .unwrap();
        coord
            .add_idle_shard(ShardId(3), "127.0.0.1:7103")
            .unwrap();

        let prev_version = coord.topology().version;
        let total_cells_before = initial_bounds.cell_count();
        assert_eq!(total_cells_before, 32);

        // 250 players heavily skewed to the right end (x=5..=7, spread across z=0..=3):
        // x=5: 40, x=6: 85, x=7: 125 (total = 250).
        // Optimal X split is at x=6: left(x<=6) = 125, right(x>=7) = 125 => exact |125 - 125| = 0!
        // Along Z: each row gets unequal shares so X=6 strictly wins with 0 load diff.
        let mut cell_load = BTreeMap::new();
        cell_load.insert([5, 0, 0], 40);
        cell_load.insert([6, 0, 0], 85);
        cell_load.insert([7, 0, 0], 70);
        cell_load.insert([7, 0, 1], 55);

        coord.record_health(ShardHealth {
            shard: ShardId(1),
            tick: 100,
            seats: 250,
            owned_entities: 1400,
            ghost_entities: 0,
            tick_ms_p95: 12.4,
            cell_load,
        });

        let plan = coord
            .evaluate_rebalance(100)
            .expect("250-player hotspot should trigger split");

        match &plan {
            RebalancePlan::Split {
                from_shard,
                new_shard,
                keep_bounds,
                transfer_bounds,
                new_topology_version,
            } => {
                assert_eq!(*from_shard, ShardId(1));
                assert_eq!(*new_shard, ShardId(2));
                assert_eq!(*keep_bounds, CellBounds::new([0, 0, 0], [6, 0, 3]));
                assert_eq!(*transfer_bounds, CellBounds::new([7, 0, 0], [7, 0, 3]));
                assert_eq!(*new_topology_version, prev_version + 1);
                assert!(!keep_bounds.intersects(transfer_bounds));
                assert_eq!(
                    keep_bounds.cell_count() + transfer_bounds.cell_count(),
                    total_cells_before
                );
            }
            other => panic!("expected Split plan, got {other:?}"),
        }

        let new_topo = coord.apply_rebalance(&plan, 100).unwrap();
        assert_eq!(new_topo.version, prev_version + 1);
        assert_eq!(new_topo.shards.len(), 2);
        assert!(!coord.idle_shards().contains_key(&ShardId(2)));
        assert!(coord.idle_shards().contains_key(&ShardId(3)));
        coord.validate_topology().unwrap();

        let total_cells_after: u64 = new_topo
            .shards
            .values()
            .map(|a| a.bounds.cell_count())
            .sum();
        assert_eq!(total_cells_after, total_cells_before);

        // Cooldown prevents immediate re-split even if shard 1 is still overloaded
        assert!(coord.evaluate_rebalance(100 + policy.cooldown_ticks - 1).is_none());

        // Once cooldown elapses, split is allowed again
        assert!(matches!(
            coord.evaluate_rebalance(100 + policy.cooldown_ticks),
            Some(RebalancePlan::Split { .. })
        ));
    }

    #[test]
    fn uniform_or_empty_heatmap_falls_back_to_widest_axis_midpoint() {
        let mut coord = MeshCoordinator::new(32.0, RebalancePolicy::default());
        coord
            .register_shard(
                ShardId(1),
                CellBounds::new([0, 0, 0], [1, 0, 5]),
                "127.0.0.1:7201",
            )
            .unwrap();
        coord
            .add_idle_shard(ShardId(2), "127.0.0.1:7202")
            .unwrap();

        // Empty cell_load: Z is widest (extent 6 vs X extent 2) -> midpoint z=2
        coord.record_health(ShardHealth {
            shard: ShardId(1),
            tick: 10,
            seats: 200,
            owned_entities: 500,
            ghost_entities: 0,
            tick_ms_p95: 5.0,
            cell_load: BTreeMap::new(),
        });
        let plan = coord.evaluate_rebalance(10).unwrap();
        match plan {
            RebalancePlan::Split {
                keep_bounds,
                transfer_bounds,
                ..
            } => {
                assert_eq!(keep_bounds, CellBounds::new([0, 0, 0], [1, 0, 2]));
                assert_eq!(transfer_bounds, CellBounds::new([0, 0, 3], [1, 0, 5]));
            }
            other => panic!("expected Split, got {other:?}"),
        }

        // Uniform cell_load across every cell -> also splits widest axis Z at midpoint z=2
        let mut uniform = BTreeMap::new();
        for x in 0..=1 {
            for z in 0..=5 {
                uniform.insert([x, 0, z], 15);
            }
        }
        coord.record_health(ShardHealth {
            shard: ShardId(1),
            tick: 11,
            seats: 200,
            owned_entities: 500,
            ghost_entities: 0,
            tick_ms_p95: 5.0,
            cell_load: uniform,
        });
        let plan_uniform = coord.evaluate_rebalance(11).unwrap();
        match plan_uniform {
            RebalancePlan::Split {
                keep_bounds,
                transfer_bounds,
                ..
            } => {
                assert_eq!(keep_bounds, CellBounds::new([0, 0, 0], [1, 0, 2]));
                assert_eq!(transfer_bounds, CellBounds::new([0, 0, 3], [1, 0, 5]));
            }
            other => panic!("expected Split, got {other:?}"),
        }
    }

    #[test]
    fn cold_cell_merge_coalesces_adjacent_shards_and_returns_absorbed_to_idle() {
        let mut coord = MeshCoordinator::new(64.0, RebalancePolicy::default());
        coord
            .register_shard(
                ShardId(1),
                CellBounds::new([0, 0, 0], [3, 0, 3]),
                "127.0.0.1:7301",
            )
            .unwrap();
        coord
            .register_shard(
                ShardId(2),
                CellBounds::new([4, 0, 0], [7, 0, 3]),
                "127.0.0.1:7302",
            )
            .unwrap();
        // Shard 3 only shares a corner/mismatched face with shard 2 (z=4..=5, x=4..=5)
        coord
            .register_shard(
                ShardId(3),
                CellBounds::new([4, 0, 4], [5, 0, 5]),
                "127.0.0.1:7303",
            )
            .unwrap();

        let cells_before: u64 = coord
            .topology()
            .shards
            .values()
            .map(|a| a.bounds.cell_count())
            .sum();
        let version_before = coord.topology().version;

        for (id, seats, entities) in [(1, 12, 80), (2, 5, 40), (3, 4, 20)] {
            coord.record_health(ShardHealth {
                shard: ShardId(id),
                tick: 50,
                seats,
                owned_entities: entities,
                ghost_entities: 2,
                tick_ms_p95: 1.2,
                cell_load: BTreeMap::new(),
            });
        }

        let plan = coord
            .evaluate_rebalance(50)
            .expect("adjacent cold shards should merge");

        match &plan {
            RebalancePlan::Merge {
                absorbed_shard,
                into_shard,
                merged_bounds,
                new_topology_version,
            } => {
                assert_eq!(*into_shard, ShardId(1));
                assert_eq!(*absorbed_shard, ShardId(2));
                assert_eq!(*merged_bounds, CellBounds::new([0, 0, 0], [7, 0, 3]));
                assert_eq!(*new_topology_version, version_before + 1);
            }
            other => panic!("expected Merge plan, got {other:?}"),
        }

        let topo = coord.apply_rebalance(&plan, 50).unwrap();
        assert_eq!(topo.version, version_before + 1);
        assert_eq!(topo.shards.len(), 2);
        assert_eq!(
            topo.shards.get(&ShardId(1)).unwrap().bounds,
            CellBounds::new([0, 0, 0], [7, 0, 3])
        );
        assert!(!topo.shards.contains_key(&ShardId(2)));
        assert_eq!(
            coord.idle_shards().get(&ShardId(2)).map(String::as_str),
            Some("127.0.0.1:7302")
        );
        let cells_after: u64 = topo.shards.values().map(|a| a.bounds.cell_count()).sum();
        assert_eq!(cells_after, cells_before);
        coord.validate_topology().unwrap();
    }

    #[test]
    fn sqlite_mesh_store_roundtrip_epoch_fencing_recovery_and_audit_log() {
        let store = MeshStore::in_memory().unwrap();
        assert!(store.load_latest_topology().unwrap().is_none());

        // Persist evolving topologies and ensure load_latest_topology returns highest version
        let mut coord = MeshCoordinator::new(64.0, RebalancePolicy::default());
        coord
            .register_shard(
                ShardId(1),
                CellBounds::new([0, 0, 0], [3, 0, 3]),
                "127.0.0.1:7401",
            )
            .unwrap();
        store.save_topology(coord.topology(), 10).unwrap();

        coord
            .add_idle_shard(ShardId(2), "127.0.0.1:7402")
            .unwrap();
        let split_plan = RebalancePlan::Split {
            from_shard: ShardId(1),
            new_shard: ShardId(2),
            keep_bounds: CellBounds::new([0, 0, 0], [1, 0, 3]),
            transfer_bounds: CellBounds::new([2, 0, 0], [3, 0, 3]),
            new_topology_version: coord.topology().version + 1,
        };
        let topo_v2 = coord.apply_rebalance(&split_plan, 20).unwrap();
        store.save_topology(&topo_v2, 20).unwrap();
        store.record_rebalance(&split_plan, 20).unwrap();

        let loaded_topo = store.load_latest_topology().unwrap().unwrap();
        assert_eq!(loaded_topo, topo_v2);

        // Checkpoint entities on shard 1 (including high shard ID bit to exercise u64->i64 packing)
        let hero_v1 = sample_snapshot(1, 101, "hero", 1, [10.0, 0.0, 5.0]);
        let npc_v1 = sample_snapshot(40000, 7, "npc_guard", 1, [12.0, 0.0, 6.0]);
        assert!(store.checkpoint_entity(ShardId(1), &hero_v1, 21).unwrap());
        assert!(store.checkpoint_entity(ShardId(1), &npc_v1, 21).unwrap());
        assert_eq!(store.load_entities_for_shard(ShardId(1)).unwrap().len(), 2);

        // Handoff hero from shard 1 (epoch 1) to shard 2 (epoch 2)
        let hero_v2 = sample_snapshot(1, 101, "hero", 2, [140.0, 0.0, 5.0]);
        assert!(store.checkpoint_entity(ShardId(2), &hero_v2, 25).unwrap());

        // Stale epoch 1 write from shard 1 MUST be rejected
        let stale_hero = sample_snapshot(1, 101, "hero", 1, [9.0, 0.0, 5.0]);
        assert!(!store.checkpoint_entity(ShardId(1), &stale_hero, 26).unwrap());

        // Stale delete with epoch 1 MUST NOT delete epoch 2 entity
        assert!(!store.delete_entity(hero_v2.root_global_id, 1).unwrap());

        // Crash recovery: shard 1 only sees npc_guard, shard 2 sees hero at epoch 2
        let shard1_recovered = store.load_entities_for_shard(ShardId(1)).unwrap();
        assert_eq!(shard1_recovered, vec![npc_v1.clone()]);
        let shard2_recovered = store.load_entities_for_shard(ShardId(2)).unwrap();
        assert_eq!(shard2_recovered, vec![hero_v2.clone()]);

        // Same-epoch update on shard 2 succeeds (epoch >= stored)
        let hero_v2_moved = sample_snapshot(1, 101, "hero", 2, [145.0, 0.0, 5.0]);
        assert!(store
            .checkpoint_entity(ShardId(2), &hero_v2_moved, 27)
            .unwrap());
        assert_eq!(
            store.load_entities_for_shard(ShardId(2)).unwrap(),
            vec![hero_v2_moved.clone()]
        );

        // Authoritative delete at epoch 2 succeeds
        assert!(store.delete_entity(hero_v2.root_global_id, 2).unwrap());
        assert!(store.load_entities_for_shard(ShardId(2)).unwrap().is_empty());

        // Audit history round-trip
        let merge_plan = RebalancePlan::Merge {
            absorbed_shard: ShardId(2),
            into_shard: ShardId(1),
            merged_bounds: CellBounds::new([0, 0, 0], [3, 0, 3]),
            new_topology_version: topo_v2.version + 1,
        };
        store.record_rebalance(&merge_plan, 700).unwrap();
        assert_eq!(
            store.rebalance_history().unwrap(),
            vec![split_plan, merge_plan]
        );
    }

    #[test]
    fn apply_rebalance_is_atomic_on_invalid_plan_and_file_store_persists_across_reopen() {
        let mut coord = MeshCoordinator::new(64.0, RebalancePolicy::default());
        coord
            .register_shard(
                ShardId(1),
                CellBounds::new([0, 0, 0], [3, 0, 3]),
                "127.0.0.1:7601",
            )
            .unwrap();
        coord
            .add_idle_shard(ShardId(2), "127.0.0.1:7602")
            .unwrap();

        let before_topo = coord.topology().clone();
        let before_idle = coord.idle_shards().clone();

        // Invalid split (leaves gap at x=2 -> violates exact partition and cell conservation)
        let bad_split = RebalancePlan::Split {
            from_shard: ShardId(1),
            new_shard: ShardId(2),
            keep_bounds: CellBounds::new([0, 0, 0], [1, 0, 3]),
            transfer_bounds: CellBounds::new([3, 0, 0], [3, 0, 3]),
            new_topology_version: before_topo.version + 1,
        };
        assert!(coord.apply_rebalance(&bad_split, 10).is_err());
        assert_eq!(coord.topology(), &before_topo);
        assert_eq!(coord.idle_shards(), &before_idle);
        assert_eq!(coord.last_rebalance_tick(), None);

        // File-backed SQLite persistence across reopen
        let unique = format!(
            "psycho_mesh_store_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        );
        // Deeper than Windows opens a file by its ordinary path.
        let top = std::env::temp_dir().join(unique);
        let db_path = (0..5).fold(top.clone(), |at, i| at.join(format!("{i}{}", "x".repeat(50)))).join("mesh.sqlite");
        {
            let store = MeshStore::open(&db_path).unwrap();
            store.save_topology(&before_topo, 1).unwrap();
            let snap = sample_snapshot(1, 55, "boss", 4, [20.0, 0.0, 20.0]);
            assert!(store.checkpoint_entity(ShardId(1), &snap, 2).unwrap());
        }
        {
            let reopened = MeshStore::open(&db_path).unwrap();
            assert_eq!(reopened.load_latest_topology().unwrap(), Some(before_topo));
            let recovered = reopened.load_entities_for_shard(ShardId(1)).unwrap();
            assert_eq!(recovered.len(), 1);
            assert_eq!(recovered[0].root_id, "boss");
            assert_eq!(recovered[0].authority_epoch, 4);
        }
        std::fs::remove_dir_all(top).unwrap();
    }
}
