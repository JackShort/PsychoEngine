//! Declarative network visibility, spatial relevancy settings, parent-before-child
//! hierarchy helpers, and versioned per-seat compact input records.
//!
//! All new schema fields default to `None` / empty and are skipped on serialization,
//! preserving byte-identical digests, build fingerprints, and v1 recordings when unused.
pub mod wire;
pub mod datagram;
pub mod envelope;
pub mod patch;
pub mod predict;
pub mod replica;

use crate::{Project, Result, Run, State, valid_id};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Version tag carried inside compact multi-seat `Action::Input` records.
pub const INPUT_RECORD_V2: u8 = 2;
/// Classic v1 input record field cap (shared across all seats).
pub const MAX_V1_FIELDS: usize = 48;
/// Maximum seat count supported by compact v2 input records (`0..=253`, strictly below `PLAYER_NONE = 255`).
pub const MAX_COMPACT_SEATS: usize = 254;
/// Maximum axes owned by one seat in a compact v2 input record.
pub const MAX_SEAT_AXES: usize = 32;
/// Maximum total active axes across all seats in one tick.
pub const MAX_TOTAL_AXES: usize = 2048;
/// Maximum per-tick sub-tick action timestamps carried in one input record.
pub const MAX_SUBTICK_ACTIONS: usize = 32;

/// Declarative replication visibility for entities, components, or state keys.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Visibility {
    /// Visible to all relevant seats and spectators.
    #[default]
    All,
    /// Visible only to the owning seat (never other seats or spectators).
    Owner,
    /// Visible only to seats on the same team (or the owning seat).
    Team,
    /// Strictly server-side secret state; never replicated to any peer or spectator.
    ServerOnly,
}

/// Spatial relevancy, dormancy, and prioritizer settings under `play.network.relevancy`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct RelevancyConfig {
    /// Spatial hash grid cell edge in metres.
    pub cell_size: f32,
    /// Interest radius in metres around each seat's anchor.
    pub radius: f32,
    /// Whether to cast physics line-of-sight rays to cull occluded non-owned entities.
    pub occlusion: bool,
    /// Vertical offset in metres applied to observer/target positions for LOS checks.
    pub occlusion_eye_height: f32,
    /// Unchanged/sleeping entities enter dormancy after this many ticks (0 disables dormancy).
    pub dormancy_ticks: u32,
    /// View cone half-angle in degrees for priority boost.
    pub view_cone_degrees: f32,
    /// Priority multiplier for entities inside the viewer's forward view cone.
    pub view_cone_boost: f32,
    /// Priority multiplier for entities owned by the viewer's seat.
    pub owner_boost: f32,
    /// Per-seat wire byte budget per tick in Server-Projected mode.
    pub byte_budget: usize,
}

impl Default for RelevancyConfig {
    fn default() -> Self {
        Self {
            cell_size: 32.0,
            radius: 120.0,
            occlusion: false,
            occlusion_eye_height: 1.5,
            dormancy_ticks: 180,
            view_cone_degrees: 60.0,
            view_cone_boost: 2.0,
            owner_boost: 8.0,
            byte_budget: 1100,
        }
    }
}

impl RelevancyConfig {
    pub fn validate(&self) -> Result<()> {
        if !self.cell_size.is_finite() || !(1.0..=10_000.0).contains(&self.cell_size) {
            return Err("relevancy.cellSize must be 1 to 10000 metres".into());
        }
        if !self.radius.is_finite() || !(1.0..=100_000.0).contains(&self.radius) {
            return Err("relevancy.radius must be 1 to 100000 metres".into());
        }
        if !self.occlusion_eye_height.is_finite()
            || !(0.0..=100.0).contains(&self.occlusion_eye_height)
        {
            return Err("relevancy.occlusionEyeHeight must be 0 to 100 metres".into());
        }
        if self.dormancy_ticks > crate::MAX_TICKS {
            return Err("relevancy.dormancyTicks exceeds match limit".into());
        }
        if !self.view_cone_degrees.is_finite()
            || !(1.0..=180.0).contains(&self.view_cone_degrees)
        {
            return Err("relevancy.viewConeDegrees must be 1 to 180".into());
        }
        if !self.view_cone_boost.is_finite() || !(1.0..=16.0).contains(&self.view_cone_boost) {
            return Err("relevancy.viewConeBoost must be 1 to 16".into());
        }
        if !self.owner_boost.is_finite() || !(1.0..=64.0).contains(&self.owner_boost) {
            return Err("relevancy.ownerBoost must be 1 to 64".into());
        }
        if !(64..=65_536).contains(&self.byte_budget) {
            return Err("relevancy.byteBudget must be 64 to 65536 bytes".into());
        }
        Ok(())
    }
}

/// Maximum shard regions in a single spatial shard topology.
pub const MAX_SHARD_REGIONS: usize = 256;
/// Maximum absolute cell coordinate supported for shard region bounds.
pub const MAX_SHARD_CELL_COORD: i32 = 1_000_000;
/// Maximum hysteresis margin in cells beyond an authoritative shard core.
pub const MAX_SHARD_HYSTERESIS_CELLS: f32 = 16.0;
/// Maximum ghost border thickness in cells around a shard core.
pub const MAX_SHARD_GHOST_BORDER_CELLS: u32 = 16;

/// One authoritative spatial shard region bound to a disjoint cell box in `cells.stream` space.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ShardRegion {
    /// Unique shard identifier (e.g. `"shard-west"`, `"shard-east"`).
    pub id: String,
    /// Inclusive minimum cell coordinates `[cx, cy, cz]`.
    pub min: [i32; 3],
    /// Inclusive maximum cell coordinates `[cx, cy, cz]`.
    pub max: [i32; 3],
    /// Public HTTP(S) room base URL for this shard.
    pub url: String,
    /// Public WS(S) endpoint URL for this shard.
    pub ws_url: String,
    /// Optional WebTransport datagram endpoint metadata (`url`, `certificateHashes`, `maxFrameBytes`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub datagram: Option<Value>,
    /// Optional per-region hysteresis margin in cells beyond `[min, max]` before triggering handoff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hysteresis_cells: Option<f32>,
    /// Optional per-region border ghost thickness in cells replicated across adjacent shards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ghost_border_cells: Option<u32>,
}

impl ShardRegion {
    /// Returns true if integer cell `c` lies inside this region's inclusive authoritative core box.
    pub fn contains_cell(&self, c: [i32; 3]) -> bool {
        (0..3).all(|i| c[i] >= self.min[i] && c[i] <= self.max[i])
    }

    /// World-space AABB `[min_m, max_m]` of this region's authoritative core box (`[min * s, (max + 1) * s)`).
    pub fn world_bounds(&self, cell_size: f32) -> ([f32; 3], [f32; 3]) {
        let s = f64::from(cell_size);
        let lo = [
            (f64::from(self.min[0]) * s) as f32,
            (f64::from(self.min[1]) * s) as f32,
            (f64::from(self.min[2]) * s) as f32,
        ];
        let hi = [
            ((f64::from(self.max[0]) + 1.0) * s) as f32,
            ((f64::from(self.max[1]) + 1.0) * s) as f32,
            ((f64::from(self.max[2]) + 1.0) * s) as f32,
        ];
        (lo, hi)
    }

    /// Returns true if `pos` is still inside this shard's core box expanded by `hysteresis_cells` on every axis.
    pub fn within_hysteresis(&self, pos: [f32; 3], cell_size: f32, hysteresis_cells: f32) -> bool {
        if !pos.iter().all(|v| v.is_finite()) {
            return false;
        }
        let s = f64::from(cell_size);
        let margin = f64::from(hysteresis_cells.max(0.0)) * s;
        for i in 0..3 {
            let lo = f64::from(self.min[i]) * s - margin;
            let hi = (f64::from(self.max[i]) + 1.0) * s + margin;
            let p = f64::from(pos[i]);
            if p < lo || p > hi {
                return false;
            }
        }
        true
    }

    /// Returns true if integer cell `c` lies in this shard's read-only border ghost ring
    /// (outside its core box, within `ghost_border_cells` cells along every axis).
    pub fn in_ghost_ring(&self, c: [i32; 3], ghost_border_cells: u32) -> bool {
        if ghost_border_cells == 0 || self.contains_cell(c) {
            return false;
        }
        let g = ghost_border_cells as i64;
        (0..3).all(|i| {
            let v = i64::from(c[i]);
            v >= i64::from(self.min[i]) - g && v <= i64::from(self.max[i]) + g
        })
    }

    /// Returns true if two regions' inclusive authoritative cell boxes intersect.
    pub fn overlaps_core(&self, other: &Self) -> bool {
        (0..3).all(|i| self.min[i] <= other.max[i] && other.min[i] <= self.max[i])
    }

    fn validate_url(url: &str, schemes: &[&str], label: &str) -> Result<()> {
        if url.is_empty()
            || url.len() > 512
            || url.chars().any(|c| c.is_control() || c.is_whitespace())
            || !schemes.iter().any(|s| url.starts_with(s))
        {
            return Err(format!("invalid shard {label}: {url:?}"));
        }
        Ok(())
    }

    fn validate_datagram(val: &Value) -> Result<()> {
        let obj = val
            .as_object()
            .ok_or("shard datagram metadata must be a JSON object")?;
        let url = obj
            .get("url")
            .and_then(Value::as_str)
            .ok_or("shard datagram metadata requires url")?;
        Self::validate_url(url, &["https://"], "datagram.url")?;
        let hashes = obj
            .get("certificateHashes")
            .and_then(Value::as_array)
            .ok_or("shard datagram metadata requires certificateHashes")?;
        if hashes.is_empty() || hashes.len() > 4 {
            return Err("shard datagram certificateHashes must have 1 to 4 entries".into());
        }
        for h in hashes {
            let s = h
                .as_str()
                .ok_or("shard datagram certificateHash must be a string")?;
            if s.is_empty() || s.len() > 128 {
                return Err("invalid shard datagram certificateHash".into());
            }
        }
        if let Some(max_bytes) = obj.get("maxFrameBytes") {
            let n = max_bytes
                .as_u64()
                .ok_or("shard datagram maxFrameBytes must be an integer")?;
            if !(64..=65_536).contains(&n) {
                return Err("shard datagram maxFrameBytes out of range".into());
            }
        }
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        if !valid_id(&self.id) {
            return Err(format!("invalid shard region ID {:?}", self.id));
        }
        for i in 0..3 {
            if self.min[i] < -MAX_SHARD_CELL_COORD
                || self.min[i] > MAX_SHARD_CELL_COORD
                || self.max[i] < -MAX_SHARD_CELL_COORD
                || self.max[i] > MAX_SHARD_CELL_COORD
            {
                return Err(format!(
                    "shard {:?} cell bounds exceed +/-{MAX_SHARD_CELL_COORD}",
                    self.id
                ));
            }
            if self.min[i] > self.max[i] {
                return Err(format!(
                    "shard {:?} has inverted cell bounds on axis {i} ({} > {})",
                    self.id, self.min[i], self.max[i]
                ));
            }
        }
        Self::validate_url(&self.url, &["http://", "https://"], "url")?;
        Self::validate_url(&self.ws_url, &["ws://", "wss://"], "wsUrl")?;
        if let Some(dg) = &self.datagram {
            Self::validate_datagram(dg)?;
        }
        if let Some(h) = self.hysteresis_cells
            && (!h.is_finite() || !(0.0..=MAX_SHARD_HYSTERESIS_CELLS).contains(&h))
        {
            return Err(format!(
                "shard {:?} hysteresisCells must be finite and in 0..={MAX_SHARD_HYSTERESIS_CELLS}",
                self.id
            ));
        }
        if let Some(g) = self.ghost_border_cells
            && g > MAX_SHARD_GHOST_BORDER_CELLS
        {
            return Err(format!(
                "shard {:?} ghostBorderCells exceeds {MAX_SHARD_GHOST_BORDER_CELLS}",
                self.id
            ));
        }
        Ok(())
    }
}

/// Multi-host spatial cell sharding topology authored under `game.play.network.shards`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ShardTopology {
    /// Edge length of one streaming cell in metres (matches `cells.size`, default 64 m).
    pub cell_size: f32,
    /// Default hysteresis margin in cells beyond a shard core box before handoff triggers.
    pub hysteresis_cells: f32,
    /// Default read-only ghost border thickness in cells replicated across adjacent shards.
    pub ghost_border_cells: u32,
    /// Disjoint authoritative shard regions.
    pub regions: Vec<ShardRegion>,
}

impl Default for ShardTopology {
    fn default() -> Self {
        Self {
            cell_size: 64.0,
            hysteresis_cells: 0.25,
            ghost_border_cells: 1,
            regions: Vec::new(),
        }
    }
}

impl ShardTopology {
    pub fn validate(&self) -> Result<()> {
        if !self.cell_size.is_finite() || !(1.0..=10_000.0).contains(&self.cell_size) {
            return Err("shards.cellSize must be finite and 1 to 10000 metres".into());
        }
        if !self.hysteresis_cells.is_finite()
            || !(0.0..=MAX_SHARD_HYSTERESIS_CELLS).contains(&self.hysteresis_cells)
        {
            return Err(format!(
                "shards.hysteresisCells must be finite and 0 to {MAX_SHARD_HYSTERESIS_CELLS}"
            ));
        }
        if self.ghost_border_cells > MAX_SHARD_GHOST_BORDER_CELLS {
            return Err(format!(
                "shards.ghostBorderCells must be 0 to {MAX_SHARD_GHOST_BORDER_CELLS}"
            ));
        }
        if self.regions.is_empty() || self.regions.len() > MAX_SHARD_REGIONS {
            return Err(format!(
                "shards.regions must contain 1 to {MAX_SHARD_REGIONS} regions"
            ));
        }
        let mut seen = BTreeSet::new();
        for region in &self.regions {
            region.validate()?;
            if !seen.insert(region.id.as_str()) {
                return Err(format!("duplicate shard region ID {:?}", region.id));
            }
        }
        for i in 0..self.regions.len() {
            for j in (i + 1)..self.regions.len() {
                if self.regions[i].overlaps_core(&self.regions[j]) {
                    return Err(format!(
                        "overlapping authoritative shard cores: {:?} and {:?}",
                        self.regions[i].id, self.regions[j].id
                    ));
                }
            }
        }
        Ok(())
    }

    /// Map a world-space position in metres to its integer cell `[cx, cy, cz]` and cell-local offset.
    pub fn cell_and_local(&self, pos: [f32; 3]) -> ([i32; 3], [f32; 3]) {
        let s = f64::from(self.cell_size.max(1.0));
        let mut cell = [0i32; 3];
        let mut local = [0.0f32; 3];
        for i in 0..3 {
            let v = if pos[i].is_finite() {
                f64::from(pos[i])
            } else {
                0.0
            };
            let c = (v / s).floor();
            let ci = c.clamp(f64::from(i32::MIN), f64::from(i32::MAX)) as i32;
            cell[i] = ci;
            local[i] = (v - f64::from(ci) * s) as f32;
        }
        (cell, local)
    }

    pub fn cell_of(&self, pos: [f32; 3]) -> [i32; 3] {
        self.cell_and_local(pos).0
    }

    pub fn effective_hysteresis(&self, region: &ShardRegion) -> f32 {
        region.hysteresis_cells.unwrap_or(self.hysteresis_cells)
    }

    pub fn effective_ghost_border(&self, region: &ShardRegion) -> u32 {
        region.ghost_border_cells.unwrap_or(self.ghost_border_cells)
    }

    pub fn region(&self, id: &str) -> Option<&ShardRegion> {
        self.regions.iter().find(|r| r.id == id)
    }

    pub fn owner_for_cell(&self, cell: [i32; 3]) -> Option<&ShardRegion> {
        self.regions.iter().find(|r| r.contains_cell(cell))
    }

    pub fn owner_for_pos(&self, pos: [f32; 3]) -> Option<&ShardRegion> {
        self.owner_for_cell(self.cell_of(pos))
    }

    /// Returns `Some(target_region)` when an actor currently owned by `current_shard_id`
    /// has moved strictly outside `current`'s hysteresis margin AND into another shard's core.
    pub fn handoff_target(&self, current_shard_id: &str, pos: [f32; 3]) -> Option<&ShardRegion> {
        let current = self.region(current_shard_id)?;
        let hyst = self.effective_hysteresis(current);
        if current.within_hysteresis(pos, self.cell_size, hyst) {
            return None;
        }
        let target = self.owner_for_pos(pos)?;
        (target.id != current_shard_id).then_some(target)
    }

    /// Returns every neighboring shard whose read-only ghost border ring contains `pos`
    /// (excluding `owner_shard_id`).
    pub fn ghost_targets_for_pos(&self, owner_shard_id: &str, pos: [f32; 3]) -> Vec<&ShardRegion> {
        let cell = self.cell_of(pos);
        self.regions
            .iter()
            .filter(|r| {
                r.id != owner_shard_id && r.in_ghost_ring(cell, self.effective_ghost_border(r))
            })
            .collect()
    }
}

/// Optional multiplayer replication configuration authored under `game.play.network`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct NetworkConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relevancy: Option<RelevancyConfig>,
    /// Optional multi-host spatial cell sharding topology (`cells.stream` cell boxes -> shards).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shards: Option<ShardTopology>,
    /// Entity-level visibility rules (`entityId -> Visibility`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entity_visibility: BTreeMap<String, Visibility>,
    /// Component-level visibility rules (`component` or `entity.component` -> `Visibility`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub component_visibility: BTreeMap<String, Visibility>,
    /// Top-level `play.state` key visibility rules (`key -> Visibility`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub state_visibility: BTreeMap<String, Visibility>,
    /// Owning seat index for `play.state` keys marked `owner`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub state_owners: BTreeMap<String, u8>,
    /// Owning team name for `play.state` keys marked `team`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub state_teams: BTreeMap<String, String>,
    /// Explicit team assignment for entities (`entityId -> team`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub entity_teams: BTreeMap<String, String>,
    /// Optional runtime parent hierarchy overrides (`childId -> parentId`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parents: BTreeMap<String, String>,
}

impl NetworkConfig {
    pub fn validate(&self) -> Result<()> {
        if let Some(rel) = &self.relevancy {
            rel.validate()?;
        }
        if let Some(shards) = &self.shards {
            shards.validate()?;
        }
        if self.entity_visibility.len() > 65_536
            || self.component_visibility.len() > 65_536
            || self.state_visibility.len() > 4096
            || self.state_owners.len() > 4096
            || self.state_teams.len() > 4096
            || self.entity_teams.len() > 65_536
            || self.parents.len() > 65_536
        {
            return Err("play.network rule tables exceed limits".into());
        }
        for id in self
            .entity_visibility
            .keys()
            .chain(self.entity_teams.keys())
            .chain(self.parents.keys())
            .chain(self.parents.values())
        {
            if !valid_id(id) {
                return Err(format!("invalid play.network entity ID {id:?}"));
            }
        }
        for key in self
            .component_visibility
            .keys()
            .chain(self.state_visibility.keys())
            .chain(self.state_owners.keys())
            .chain(self.state_teams.keys())
        {
            if !valid_id(key) {
                return Err(format!("invalid play.network key {key:?}"));
            }
        }
        for team in self.state_teams.values().chain(self.entity_teams.values()) {
            if !valid_id(team) {
                return Err(format!("invalid play.network team {team:?}"));
            }
        }
        for &seat in self.state_owners.values() {
            if usize::from(seat) >= MAX_COMPACT_SEATS {
                return Err(format!("play.network state owner seat {seat} out of range"));
            }
        }
        // Reject parent cycles in overrides.
        for child in self.parents.keys() {
            let mut seen = BTreeSet::new();
            let mut cur = Some(child.as_str());
            while let Some(node) = cur {
                if !seen.insert(node) {
                    return Err(format!("play.network parent cycle at {child:?}"));
                }
                cur = self.parents.get(node).map(String::as_str);
            }
        }
        Ok(())
    }
}

/// Resolve an entity's effective visibility from `play.network`, `Driver`, and `Entity`.
pub fn effective_entity_visibility(project: &Project, entity_id: &str) -> Visibility {
    if let Some(vis) = project
        .game
        .play
        .as_ref()
        .and_then(|p| p.network.as_ref())
        .and_then(|n| n.entity_visibility.get(entity_id))
    {
        return *vis;
    }
    if let Some(entity) = project.by_id(entity_id) {
        if let Some(vis) = entity.components.driver.as_ref().and_then(|d| d.visibility) {
            return vis;
        }
        if let Some(vis) = entity.components.visibility {
            return vis;
        }
    }
    Visibility::All
}

/// Resolve a component's effective visibility on an entity.
/// Order of precedence: `play.network.componentVisibility["entity.component"]`,
/// `Driver.componentVisibility[component]`, `play.network.componentVisibility[component]`,
/// falling back to the entity's effective visibility.
pub fn effective_component_visibility(
    project: &Project,
    entity_id: &str,
    component: &str,
) -> Visibility {
    if let Some(net) = project.game.play.as_ref().and_then(|p| p.network.as_ref()) {
        let qualified = format!("{entity_id}.{component}");
        if let Some(vis) = net.component_visibility.get(&qualified) {
            return *vis;
        }
    }
    if let Some(vis) = project
        .by_id(entity_id)
        .and_then(|e| e.components.driver.as_ref())
        .and_then(|d| d.component_visibility.get(component))
    {
        return *vis;
    }
    if let Some(vis) = project
        .game
        .play
        .as_ref()
        .and_then(|p| p.network.as_ref())
        .and_then(|n| n.component_visibility.get(component))
    {
        return *vis;
    }
    effective_entity_visibility(project, entity_id)
}

/// Resolve an entity's team, preferring explicit `play.network.entityTeams` over the owner seat's team.
pub fn entity_team<'a>(
    project: &'a Project,
    entity_id: &str,
    owner_team: Option<&'a str>,
) -> Option<&'a str> {
    project
        .game
        .play
        .as_ref()
        .and_then(|p| p.network.as_ref())
        .and_then(|n| n.entity_teams.get(entity_id))
        .map(String::as_str)
        .or(owner_team)
}

/// Core entity visibility gate. Spectators have `viewer_seat == None` and see only `Visibility::All`.
pub fn can_see(
    vis: Visibility,
    owner_seat: Option<usize>,
    target_team: Option<&str>,
    viewer_seat: Option<usize>,
    viewer_team: Option<&str>,
) -> bool {
    match vis {
        Visibility::All => true,
        Visibility::ServerOnly => false,
        Visibility::Owner => viewer_seat.is_some() && owner_seat == viewer_seat,
        Visibility::Team => {
            (viewer_seat.is_some() && owner_seat == viewer_seat)
                || (viewer_team.is_some() && target_team == viewer_team)
        }
    }
}

/// Merge scene entity parents (`Entity.parent`) with any `play.network.parents` overrides.
pub fn parent_map(project: &Project) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    for entity in &project.scene.entities {
        if let Some(parent) = &entity.parent {
            map.insert(entity.id.clone(), parent.clone());
        }
    }
    if let Some(net) = project.game.play.as_ref().and_then(|p| p.network.as_ref()) {
        for (child, parent) in &net.parents {
            map.insert(child.clone(), parent.clone());
        }
    }
    map
}

/// How many parents each of `ids` has above it, and each of their parents.
/// Every entity is looked at once, however deep the scene is, and a loop ends
/// where it closes.
pub fn hierarchy_depths<K: Ord + Copy>(
    ids: impl IntoIterator<Item = K>,
    parent: impl Fn(K) -> Option<K>,
) -> BTreeMap<K, usize> {
    let mut depths = BTreeMap::new();
    let mut path = Vec::new();
    for id in ids {
        let mut cur = Some(id);
        while let Some(k) = cur
            && !depths.contains_key(&k)
        {
            depths.insert(k, 0);
            path.push(k);
            cur = parent(k);
        }
        let mut depth = cur.map_or(0, |k| depths[&k] + 1);
        while let Some(k) = path.pop() {
            depths.insert(k, depth);
            depth += 1;
        }
    }
    depths
}

/// Deterministically order entity IDs so every parent strictly precedes its descendants.
pub fn order_parent_before_child(ids: &mut [String], parents: &BTreeMap<String, String>) {
    let depths = hierarchy_depths(ids.iter().map(String::as_str), |id| parents.get(id).map(String::as_str));
    let depths: Vec<usize> = ids.iter().map(|id| depths[id.as_str()]).collect();
    let mut rows: Vec<(usize, String)> = depths.into_iter().zip(ids.iter_mut().map(std::mem::take)).collect();
    rows.sort_unstable();
    for (slot, (_, id)) in ids.iter_mut().zip(rows) {
        *slot = id;
    }
}

/// Project `play.state` for a specific seat (or spectator when `viewer_seat == None`).
/// Strips `serverOnly` keys, other seats' `owner` keys, and other teams' `team` keys.
pub fn filter_play_state(
    project: &Project,
    state: &Value,
    viewer_seat: Option<usize>,
    viewer_team: Option<&str>,
) -> Value {
    let Some(obj) = state.as_object() else {
        return state.clone();
    };
    let net = project.game.play.as_ref().and_then(|p| p.network.as_ref());
    let mut out = Map::new();
    for (key, value) in obj {
        let vis = net
            .and_then(|n| n.state_visibility.get(key))
            .copied()
            .unwrap_or(Visibility::All);
        match vis {
            Visibility::All => {
                out.insert(key.clone(), value.clone());
            }
            Visibility::ServerOnly => {}
            Visibility::Owner => {
                if let Some(owner) = net.and_then(|n| n.state_owners.get(key)).copied() {
                    if viewer_seat == Some(usize::from(owner)) {
                        out.insert(key.clone(), value.clone());
                    }
                } else if let (Some(seat), Some(map)) = (viewer_seat, value.as_object()) {
                    // Seat-keyed private dictionary (e.g. `hands: { "0": [...], "1": [...] }`):
                    // project ONLY the viewing seat's own entry.
                    let seat_key = seat.to_string();
                    if let Some(own_val) = map.get(&seat_key) {
                        let mut sub = Map::new();
                        sub.insert(seat_key, own_val.clone());
                        out.insert(key.clone(), Value::Object(sub));
                    }
                }
            }
            Visibility::Team => {
                if let Some(team) = net.and_then(|n| n.state_teams.get(key)).map(String::as_str) {
                    if viewer_team == Some(team) {
                        out.insert(key.clone(), value.clone());
                    }
                } else if let (Some(team), Some(map)) = (viewer_team, value.as_object())
                    && let Some(team_val) = map.get(team)
                {
                    let mut sub = Map::new();
                    sub.insert(team.to_owned(), team_val.clone());
                    out.insert(key.clone(), Value::Object(sub));
                }
            }
        }
    }
    Value::Object(out)
}

/// Parsed input record supporting both v1 flat maps (<= 48 fields) and
/// v2 versioned per-seat compact input records (up to 254 seats / 2048 active axes).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedControls {
    pub flat: BTreeMap<String, i16>,
    pub by_seat: BTreeMap<u8, BTreeMap<String, i16>>,
    /// Deterministic fixed-point sub-tick offsets in `0..=1000` (`[0.0, 1.0]`)
    /// keyed by action ID for discrete inputs raised within this tick.
    pub subtick: BTreeMap<String, u16>,
    /// The seats taken by a person, see [`VOTERS`].
    pub voters: Option<Vec<u8>>,
    pub version: u8,
}

/// An input record whose `voters` is a list names the seats that count in a vote on skipping a
/// sequence. The host of a room or the player of a split screen adds it. A number is an axis.
pub const VOTERS: &str = "voters";
/// Whether a record names voters, which only the host of a room may.
pub fn names_voters(input: &Value) -> bool {
    input.get(VOTERS).is_some_and(Value::is_array)
}
fn parse_voters(v: Option<&Value>) -> Result<Option<Vec<u8>>> {
    let Some(list) = v.and_then(Value::as_array) else {
        return Ok(None);
    };
    let seat = |v: &Value| v.as_u64().filter(|&s| s < MAX_COMPACT_SEATS as u64).map(|s| s as u8);
    let seats: Option<std::collections::BTreeSet<u8>> = list.iter().map(seat).collect();
    let seats = seats.filter(|_| list.len() <= MAX_COMPACT_SEATS);
    let seats = seats.ok_or("voters must be a list of seats")?;
    Ok(Some(seats.into_iter().collect()))
}

fn parse_subtick_map(v: &Value) -> Result<BTreeMap<String, u16>> {
    let map = v
        .as_object()
        .ok_or("subtick must be an object mapping action IDs to 0..1")?;
    if map.len() > MAX_SUBTICK_ACTIONS {
        return Err(format!(
            "at most {MAX_SUBTICK_ACTIONS} subtick action timestamps per tick"
        ));
    }
    let mut out = BTreeMap::new();
    for (k, val) in map {
        let f = val
            .as_f64()
            .filter(|n| n.is_finite() && (0.0..=1.0).contains(n))
            .ok_or("subtick action fraction must be a finite number in 0..1")?;
        if !valid_id(k) {
            return Err(format!("invalid subtick action ID {k:?}"));
        }
        out.insert(k.clone(), (f * 1000.0).round() as u16);
    }
    Ok(out)
}

fn validate_reserved_fields(name: &str, v: &Value) -> Result<bool> {
    if name == "uiEvents" {
        let events = v.as_array().ok_or("uiEvents must be a list")?;
        if events.len() > crate::MAX_UI_EVENTS
            || events.iter().any(|v| !v.is_object())
            || v.to_string().len() > crate::MAX_UI_EVENTS_BYTES
        {
            return Err("invalid UI event list".into());
        }
        return Ok(true);
    }
    if name == "params" {
        let map = v.as_object().ok_or("params must be an object")?;
        if map.len() > crate::params::MAX_PARAMS || v.to_string().len() > 8192 {
            return Err("invalid params map".into());
        }
        return Ok(true);
    }
    if name == "triggers" {
        let list = v.as_array().ok_or("triggers must be a list")?;
        if list.len() > crate::params::MAX_TRIGGERS_PER_TICK || v.to_string().len() > 8192 {
            return Err("invalid triggers list".into());
        }
        for item in list {
            crate::params::parse_trigger_item(item)?;
        }
        return Ok(true);
    }
    if name == "xr" {
        crate::arcade::xr::parse_opt(v)?;
        return Ok(true);
    }
    if name == "subtick" {
        parse_subtick_map(v)?;
        return Ok(true);
    }
    if name == VOTERS && v.is_array() {
        parse_voters(Some(v))?;
        return Ok(true);
    }
    if name == crate::PROGRESS && v.is_object() {
        crate::check_progress(v)?;
        return Ok(true);
    }
    Ok(false)
}

/// Parse either a v1 flat axis map or a v2 versioned per-seat compact input record.
pub fn parse_controls(input: &Value) -> Result<ParsedControls> {
    let fields = input
        .as_object()
        .ok_or("input needs a record of normalized axes")?;
    if fields.get("v").and_then(Value::as_u64) == Some(u64::from(INPUT_RECORD_V2)) {
        for (name, v) in fields {
            if matches!(name.as_str(), "v" | "seats") {
                continue;
            }
            if !validate_reserved_fields(name, v)? {
                return Err(format!("unexpected v2 compact input field {name:?}"));
            }
        }
        let seats_obj = fields
            .get("seats")
            .and_then(Value::as_object)
            .ok_or("v2 input record requires a seats map")?;
        if seats_obj.len() > MAX_COMPACT_SEATS {
            return Err(format!(
                "at most {MAX_COMPACT_SEATS} seats in a compact input record"
            ));
        }
        let mut by_seat: BTreeMap<u8, BTreeMap<String, i16>> = BTreeMap::new();
        let mut flat: BTreeMap<String, i16> = BTreeMap::new();
        let mut total_axes = 0usize;
        for (seat_key, seat_val) in seats_obj {
            let seat: u8 = seat_key
                .parse()
                .ok()
                .filter(|&s: &u8| usize::from(s) < MAX_COMPACT_SEATS)
                .ok_or_else(|| format!("invalid compact input seat {seat_key:?}"))?;
            let axes_obj = seat_val
                .as_object()
                .ok_or("compact seat input must be an axis map")?;
            if axes_obj.len() > MAX_SEAT_AXES {
                return Err(format!(
                    "at most {MAX_SEAT_AXES} axes per seat in compact input record"
                ));
            }
            let mut seat_axes = BTreeMap::new();
            for (axis, val) in axes_obj {
                let value = val.as_f64().ok_or("input action must be a number")?;
                if !valid_id(axis)
                    || matches!(axis.as_str(), "uiEvents" | "params" | "triggers" | "xr" | "subtick" | "v" | "seats")
                    || !(-1.0..=1.0).contains(&value)
                {
                    return Err("invalid control or range, expected -1..1".into());
                }
                total_axes += 1;
                if total_axes > MAX_TOTAL_AXES {
                    return Err(format!(
                        "at most {MAX_TOTAL_AXES} total axes in a compact input record"
                    ));
                }
                let q = (value * 1000.0).round() as i16;
                if q != 0 {
                    seat_axes.insert(axis.clone(), q);
                }
            }
            by_seat.insert(seat, seat_axes);
        }
        // Populate canonical flat view in deterministic ascending seat order.
        for seat_axes in by_seat.values() {
            for (axis, &q) in seat_axes {
                flat.insert(axis.clone(), q);
            }
        }
        let subtick = match fields.get("subtick") {
            Some(v) => parse_subtick_map(v)?,
            None => BTreeMap::new(),
        };
        return Ok(ParsedControls {
            flat,
            by_seat,
            subtick,
            voters: parse_voters(fields.get(VOTERS))?,
            version: INPUT_RECORD_V2,
        });
    }

    // Classic v1 flat input path (100% backward compatible).
    if fields.len() > MAX_V1_FIELDS {
        return Err("at most 48 axes in an input record".into());
    }
    let mut axes = BTreeMap::new();
    for (name, v) in fields {
        if validate_reserved_fields(name, v)? {
            continue;
        }
        let value = v.as_f64().ok_or("input action must be a number")?;
        if !valid_id(name) || !(-1.0..=1.0).contains(&value) {
            return Err("invalid control or range, expected -1..1".into());
        }
        let n = (value * 1000.0).round() as i16;
        if n != 0 {
            axes.insert(name.clone(), n);
        }
    }
    let subtick = match fields.get("subtick") {
        Some(v) => parse_subtick_map(v)?,
        None => BTreeMap::new(),
    };
    Ok(ParsedControls {
        flat: axes,
        by_seat: BTreeMap::new(),
        subtick,
        voters: parse_voters(fields.get(VOTERS))?,
        version: 1,
    })
}

/// Convert fixed-point sub-tick action timestamps to the normalized JS view exposed as `frame.subtick`.
pub fn subtick_json(subtick: &BTreeMap<String, u16>) -> Value {
    let mut out = Map::new();
    for (k, &v) in subtick {
        out.insert(k.clone(), json!(f64::from(v) / 1000.0));
    }
    Value::Object(out)
}

/// Convert per-seat fixed-point controls to the normalized JS view exposed as `frame.seatInputs`.
pub fn seat_inputs_json(by_seat: &BTreeMap<u8, BTreeMap<String, i16>>) -> Value {
    let mut out = Map::new();
    for (&seat, axes) in by_seat {
        let mut seat_map = Map::new();
        for (axis, &v) in axes {
            seat_map.insert(axis.clone(), json!(f64::from(v) / 1000.0));
        }
        out.insert(seat.to_string(), Value::Object(seat_map));
    }
    Value::Object(out)
}

/// Restore a `Run` directly from a verified authoritative `State` checkpoint (used by
/// checkpointed ring journals). Always checks invariants and the authoritative digest.
pub fn restore_verified_state(run: &mut Run, state: State, expected_digest: &str) -> Result<()> {
    state.invariant()?;
    if state.digest() != expected_digest {
        return Err("checkpoint state digest mismatch".into());
    }
    run.horizon = state.tick;
    run.state = state;
    run.paused_error = None;
    Ok(())
}

fn default_true() -> bool {
    true
}

fn is_true(v: &bool) -> bool {
    *v
}

/// Authoritative snapshot of one entity inside a [`WorldSubtree`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorldSubtreeEntity {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub linear_velocity: [f32; 3],
    pub angular_velocity: [f32; 3],
    pub grounded: bool,
    pub presentation: crate::Presentation,
    /// Optional parent-relative Scene Graph local transform (`play.locals[id]`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_transform: Option<crate::Transform>,
    /// Optional physics body descriptor for lossless body recreation across shards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<crate::Body>,
    #[serde(default = "default_true", skip_serializing_if = "is_true")]
    pub body_enabled: bool,
    /// SDK entity data components (`play.sdk.members[id].components`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub components: BTreeMap<String, Value>,
    /// Optional SDK member handle for exact generation/handle preservation across handoff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sdk_handle: Option<crate::sdk::Handle>,
    /// Optional SDK behavior binding instances on this entity.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub sdk_bindings: BTreeMap<String, crate::sdk::Instance>,
}

/// Complete authoritative snapshot of a root entity and all its descendants in
/// strict parent-before-child order for cross-shard handoff or checkpointing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorldSubtree {
    pub root_id: String,
    pub tick: u32,
    /// Root and all descendants in strict parent-before-child order.
    pub entities: Vec<WorldSubtreeEntity>,
    /// Scoped `play.state` entries belonging to entities in this subtree.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub state_entries: BTreeMap<String, Value>,
    /// Active SDK timers (`slot -> Timer`) whose owner belongs to an entity in this subtree.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub timers: BTreeMap<String, crate::sdk::Timer>,
}

fn owner_matches_entity(owner: &str, entity_id: &str) -> bool {
    owner == entity_id
        || owner
            .strip_prefix(entity_id)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn is_prefab_descendant(id: &str, root_id: &str) -> bool {
    id.strip_prefix(root_id).is_some_and(|rest| {
        rest.starts_with("--") || rest.starts_with('/') || rest.starts_with('.')
    })
}

fn state_key_matches_entity(key: &str, entity_id: &str) -> bool {
    key == entity_id
        || key.strip_prefix(entity_id).is_some_and(|rest| {
            rest.starts_with('.') || rest.starts_with(':') || rest.starts_with('/')
        })
}

fn inferred_parent_id(id: &str, candidates: &BTreeSet<String>) -> Option<String> {
    // Check canonical prefab separator `--`, then `/` and `.`, longest prefix first.
    for sep in ["--", "/", "."] {
        let mut search = id;
        while let Some((prefix, _)) = search.rsplit_once(sep) {
            if candidates.contains(prefix) {
                return Some(prefix.to_owned());
            }
            search = prefix;
        }
    }
    None
}

fn collect_live_entity_ids(play: &crate::Arcade) -> BTreeSet<String> {
    let mut live = BTreeSet::new();
    live.extend(play.poses.keys().cloned());
    live.extend(play.physics.poses().map(|(id, _)| id.to_owned()));
    if let Some(sdk) = &play.sdk {
        live.extend(sdk.members.keys().cloned());
    }
    live
}

fn validate_vec3(v: [f32; 3], limit: f32, label: &str) -> Result<()> {
    if v.iter().all(|x| x.is_finite() && x.abs() <= limit) {
        Ok(())
    } else {
        Err(format!("{label} must be finite within ±{limit}"))
    }
}

fn validate_quat(q: [f32; 4], label: &str) -> Result<()> {
    let len_sq: f32 = q.iter().map(|x| x * x).sum();
    if q.iter().all(|x| x.is_finite()) && (0.999..=1.001).contains(&len_sq) {
        Ok(())
    } else {
        Err(format!("{label} must be a finite unit XYZW quaternion"))
    }
}

fn validate_presentation(p: &crate::Presentation) -> Result<()> {
    validate_vec3(p.translation, 100_000.0, "presentation.translation")?;
    validate_quat(p.rotation, "presentation.rotation")?;
    if !p.scale.iter().all(|x| x.is_finite() && (0.0001..=1000.0).contains(x)) {
        return Err("presentation.scale must be 0.0001 to 1000".into());
    }
    if !p.tint.iter().all(|x| x.is_finite() && (0.0..=64.0).contains(x))
        || !p.emission.is_finite()
        || !(0.0..=1e4).contains(&p.emission)
        || !p.opacity.is_finite()
        || !(0.0..=1.0).contains(&p.opacity)
        || !p.seconds.is_finite()
        || !(0.0..=1e6).contains(&p.seconds)
        || p.clip.as_ref().is_some_and(|s| s.len() > crate::visual::MAX_CLIP_NAME)
    {
        return Err("invalid presentation style or animation field".into());
    }
    Ok(())
}

/// Export an authoritative snapshot of `root_id` and all its live descendants in
/// strict parent-before-child order, capturing actor/body poses, velocities,
/// `Presentation`, local transforms, SDK entity components/bindings, scoped
/// `play.state` entries, and active SDK timers referencing entities in the subtree.
pub fn export_subtree(state: &State, project: &Project, root_id: &str) -> Result<WorldSubtree> {
    if !valid_id(root_id) {
        return Err(format!("invalid subtree root ID {root_id:?}"));
    }
    let play = state
        .play
        .as_ref()
        .ok_or("export_subtree requires scripted play state")?;
    let live = collect_live_entity_ids(play);
    if !live.contains(root_id) {
        return Err(format!("unknown subtree root entity {root_id:?}"));
    }

    let mut parents = parent_map(project);
    // Infer parent links for runtime-imported prefab descendants not listed in `project`.
    for id in &live {
        if id != root_id && !parents.contains_key(id) && is_prefab_descendant(id, root_id) {
            if let Some(inferred) = inferred_parent_id(id, &live) {
                parents.insert(id.clone(), inferred);
            }
        }
    }

    // Build parent -> children adjacency list.
    let mut children: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (child, parent) in &parents {
        children
            .entry(parent.as_str())
            .or_default()
            .push(child.as_str());
    }
    for kids in children.values_mut() {
        kids.sort_unstable();
    }

    // Collect root + all reachable descendants. An entity is queued once, so a loop ends.
    let mut subtree_set: BTreeSet<String> = BTreeSet::new();
    let mut queue = std::collections::VecDeque::new();
    subtree_set.insert(root_id.to_owned());
    queue.push_back(root_id);
    while let Some(cur) = queue.pop_front() {
        if let Some(kids) = children.get(cur) {
            for &kid in kids {
                if live.contains(kid) && subtree_set.insert(kid.to_owned()) {
                    queue.push_back(kid);
                }
            }
        }
    }

    let mut ordered_ids: Vec<String> = subtree_set.iter().cloned().collect();
    order_parent_before_child(&mut ordered_ids, &parents);

    let mut entities = Vec::with_capacity(ordered_ids.len());
    for id in &ordered_ids {
        let presentation = play.poses.get(id).cloned().unwrap_or_default();
        let physics_pose = play.physics.pose(id);
        let body = play.physics.body(id).cloned();
        let translation = physics_pose.map_or(presentation.translation, |p| p.translation);
        let rotation = physics_pose.map_or(presentation.rotation, |p| p.rotation);
        let scale = presentation.scale;
        let linear_velocity = physics_pose.map_or([0.0; 3], |p| p.velocity);
        let angular_velocity = physics_pose.map_or([0.0; 3], |p| p.angular_velocity);
        let grounded = physics_pose.is_some_and(|p| p.grounded);
        let body_enabled = physics_pose.map_or(true, |p| p.enabled);
        let local_transform = play.locals.get(id).cloned();

        let (components, sdk_handle, sdk_bindings) = if let Some(member) =
            play.sdk.as_ref().and_then(|sdk| sdk.members.get(id))
        {
            (
                member.components.clone(),
                Some(member.handle.clone()),
                member.bindings.clone(),
            )
        } else {
            (BTreeMap::new(), None, BTreeMap::new())
        };

        let parent_id = parents.get(id).cloned();
        entities.push(WorldSubtreeEntity {
            id: id.clone(),
            parent_id,
            translation,
            rotation,
            scale,
            linear_velocity,
            angular_velocity,
            grounded,
            presentation,
            local_transform,
            body,
            body_enabled,
            components,
            sdk_handle,
            sdk_bindings,
        });
    }

    // Capture scoped `play.state` entries referencing any entity in the subtree.
    let mut state_entries = BTreeMap::new();
    if let Some(obj) = play.state.as_object() {
        for (key, value) in obj {
            if ordered_ids
                .iter()
                .any(|eid| state_key_matches_entity(key, eid))
            {
                state_entries.insert(key.clone(), value.clone());
            }
        }
    }

    // Capture active SDK timers whose owner belongs to any entity in the subtree.
    let mut timers = BTreeMap::new();
    if let Some(sdk) = &play.sdk {
        for (slot, timer) in &sdk.timers {
            if ordered_ids
                .iter()
                .any(|eid| owner_matches_entity(&timer.owner, eid))
            {
                timers.insert(slot.clone(), timer.clone());
            }
        }
    }

    Ok(WorldSubtree {
        root_id: root_id.to_owned(),
        tick: state.tick,
        entities,
        state_entries,
        timers,
    })
}

/// Atomically import a [`WorldSubtree`] into `state`, restoring parent-before-child
/// presentations, local transforms, physics bodies/velocities, SDK components/bindings,
/// scoped `play.state` entries, and active SDK timers.
pub fn import_subtree(state: &mut State, subtree: &WorldSubtree) -> Result<()> {
    if !valid_id(&subtree.root_id) {
        return Err(format!("invalid subtree root ID {:?}", subtree.root_id));
    }
    if subtree.entities.is_empty() {
        return Err("cannot import an empty WorldSubtree".into());
    }
    let play = state
        .play
        .as_mut()
        .ok_or("import_subtree requires scripted play state")?;

    // Validate all IDs, transforms, velocities, and parent-before-child ordering before mutation.
    let all_ids: BTreeSet<&str> = subtree.entities.iter().map(|e| e.id.as_str()).collect();
    if all_ids.len() != subtree.entities.len() {
        return Err("duplicate entity ID inside WorldSubtree".into());
    }
    if !all_ids.contains(subtree.root_id.as_str()) {
        return Err(format!(
            "WorldSubtree root {:?} missing from entities list",
            subtree.root_id
        ));
    }
    let mut seen_so_far: BTreeSet<&str> = BTreeSet::new();
    for ent in &subtree.entities {
        if !valid_id(&ent.id) {
            return Err(format!("invalid subtree entity ID {:?}", ent.id));
        }
        if let Some(pid) = &ent.parent_id {
            if !valid_id(pid) {
                return Err(format!("invalid subtree parent ID {pid:?}"));
            }
            if all_ids.contains(pid.as_str()) && !seen_so_far.contains(pid.as_str()) {
                return Err(format!(
                    "WorldSubtree violates parent-before-child order: {:?} precedes parent {:?}",
                    ent.id, pid
                ));
            }
        }
        validate_vec3(ent.translation, 100_000.0, "entity.translation")?;
        validate_quat(ent.rotation, "entity.rotation")?;
        if !ent
            .scale
            .iter()
            .all(|x| x.is_finite() && (0.0001..=1000.0).contains(x))
        {
            return Err("entity.scale must be 0.0001 to 1000".into());
        }
        validate_vec3(ent.linear_velocity, 10_000.0, "entity.linearVelocity")?;
        validate_vec3(ent.angular_velocity, 1000.0, "entity.angularVelocity")?;
        validate_presentation(&ent.presentation)?;
        if let Some(local) = &ent.local_transform {
            validate_vec3(local.translation, 10_000.0, "localTransform.translation")?;
            validate_quat(local.rotation, "localTransform.rotation")?;
            if !local
                .scale
                .iter()
                .all(|x| x.is_finite() && (0.0001..=1000.0).contains(x))
            {
                return Err("localTransform.scale must be 0.0001 to 1000".into());
            }
        }
        seen_so_far.insert(ent.id.as_str());
    }

    // Stage all mutations onto a clone so any validation failure leaves `state` untouched.
    let mut next_play = play.clone();
    let default_world = next_play
        .sdk
        .as_ref()
        .and_then(|s| s.members.values().next().map(|m| m.handle.world.clone()))
        .unwrap_or_else(|| "world".into());

    for ent in &subtree.entities {
        let mut pres = ent.presentation.clone();
        pres.translation = ent.translation;
        pres.rotation = ent.rotation;
        pres.scale = ent.scale;
        next_play.poses.insert(ent.id.clone(), pres.clone());
        next_play.previous.insert(ent.id.clone(), pres);

        if let Some(local) = &ent.local_transform {
            next_play.locals.insert(ent.id.clone(), local.clone());
        } else {
            next_play.locals.remove(&ent.id);
        }

        let target_pose = crate::physics::Pose {
            translation: ent.translation,
            rotation: ent.rotation,
            velocity: ent.linear_velocity,
            angular_velocity: ent.angular_velocity,
            enabled: ent.body_enabled,
            sleeping: false,
            grounded: false,
            support: None,
            frame: None,
            movement: None,
            wheels: Vec::new(),
        };
        if let Some(existing_body) = next_play.physics.body(&ent.id).cloned() {
            next_play
                .physics
                .apply(&ent.id, crate::BodyAction::Enabled(ent.body_enabled))?;
            next_play.physics.apply(
                &ent.id,
                crate::BodyAction::Teleport {
                    translation: ent.translation,
                    rotation: ent.rotation,
                },
            )?;
            let stop = existing_body.kind == crate::BodyKind::Static;
            next_play.physics.inherit_motion(
                &ent.id,
                &target_pose,
                ent.translation,
                ent.rotation,
                stop,
            )?;
            if !stop && existing_body.lock_rotation {
                next_play
                    .physics
                    .apply(&ent.id, crate::BodyAction::AngularVelocity([0.0; 3]))?;
            }
        } else if let Some(body_desc) = &ent.body {
            let mut body = body_desc.clone();
            body.enabled = ent.body_enabled;
            let stop = body.kind == crate::BodyKind::Static;
            if !stop {
                body.velocity = ent.linear_velocity;
                body.angular_velocity = if body.lock_rotation {
                    [0.0; 3]
                } else {
                    ent.angular_velocity
                };
            } else {
                body.velocity = [0.0; 3];
                body.angular_velocity = [0.0; 3];
            }
            next_play
                .physics
                .insert(&ent.id, &body, ent.translation, ent.rotation)?;
            // Preserve exact quaternion/velocity bits without extra 1-ULP re-normalization drift.
            let exact_pose = crate::physics::Pose {
                velocity: body.velocity,
                angular_velocity: body.angular_velocity,
                ..target_pose
            };
            next_play.physics.inherit_motion(
                &ent.id,
                &exact_pose,
                ent.translation,
                ent.rotation,
                stop,
            )?;
        }

        let has_sdk_data = ent.sdk_handle.is_some()
            || !ent.components.is_empty()
            || !ent.sdk_bindings.is_empty();
        if has_sdk_data {
            let sdk = next_play.sdk.get_or_insert_with(|| crate::sdk::Storage {
                version: 1,
                members: Default::default(),
                generations: Default::default(),
                timers: BTreeMap::new(),
                queue: Vec::new(),
                streams: BTreeMap::new(),
                results: BTreeMap::new(),
                serial: 0,
                reload: None,
            });
            let handle = ent.sdk_handle.clone().unwrap_or_else(|| {
                let generation = sdk.generations.get(&ent.id).copied().unwrap_or(0).max(1);
                crate::sdk::Handle {
                    world: default_world.clone(),
                    id: ent.id.clone(),
                    generation,
                }
            });
            let gen_slot = sdk.generations.entry(ent.id.clone()).or_insert(0);
            *gen_slot = (*gen_slot).max(handle.generation);
            sdk.members.insert(
                ent.id.clone(),
                crate::sdk::Member {
                    handle,
                    components: ent.components.clone(),
                    bindings: ent.sdk_bindings.clone(),
                },
            );
        }
    }

    if !subtree.timers.is_empty() {
        let sdk = next_play.sdk.get_or_insert_with(|| crate::sdk::Storage {
            version: 1,
            members: Default::default(),
            generations: Default::default(),
            timers: BTreeMap::new(),
            queue: Vec::new(),
            streams: BTreeMap::new(),
            results: BTreeMap::new(),
            serial: 0,
            reload: None,
        });
        for (slot, timer) in &subtree.timers {
            if timer.interval > crate::MAX_PLAY_TICKS || timer.data.to_string().len() > 65_536 {
                return Err(format!("timer {slot:?} outside allowed limits"));
            }
            sdk.timers.insert(slot.clone(), timer.clone());
        }
        if sdk.timers.len() > 65_536 {
            return Err("too many live timers after subtree import".into());
        }
    }

    if !subtree.state_entries.is_empty() {
        if next_play.state.is_null() {
            next_play.state = Value::Object(Map::new()).into();
        }
        let obj = next_play
            .state
            .as_object_mut()
            .ok_or("play.state must be an object to import scoped state entries")?;
        for (key, value) in &subtree.state_entries {
            obj.insert(key.clone(), value.clone());
        }
    }

    next_play.physics.validate()?;
    *play = next_play;
    Ok(())
}

fn remove_entity_ids(play: &mut crate::Arcade, ids: Vec<String>) -> Vec<String> {
    if ids.is_empty() {
        return Vec::new();
    }
    for id in &ids {
        play.poses.remove(id);
        play.previous.remove(id);
        play.locals.remove(id);
        play.emitter_trails.remove(id);
        play.flights.remove(id);
        play.emission.remove(id);
        if play.physics.body(id).is_some() && play.physics.remove(id).is_err() {
            let _ = play.physics.apply(id, crate::BodyAction::Enabled(false));
        }
        if let Some(sdk) = &mut play.sdk {
            sdk.members.remove(id);
            sdk.timers.retain(|_, t| !owner_matches_entity(&t.owner, id));
            sdk.queue
                .retain(|msg| !owner_matches_entity(&msg.target, id));
            sdk.results.retain(|owner, _| !owner_matches_entity(owner, id));
        }
    }
    if let Some(obj) = play.state.as_object_mut() {
        let keys: Vec<String> = obj
            .keys()
            .filter(|k| ids.iter().any(|eid| state_key_matches_entity(k, eid)))
            .cloned()
            .collect();
        for k in keys {
            obj.remove(&k);
        }
    }
    ids
}

/// Remove an exported root entity and its identifiable descendants cleanly from `state`
/// after migration (poses, locals, physics bodies, SDK members, timers, and scoped state).
/// Returns the removed entity IDs in deterministic parent-before-child order.
pub fn remove_subtree(state: &mut State, root_id: &str) -> Vec<String> {
    let Some(play) = state.play.as_mut() else {
        return Vec::new();
    };
    let live = collect_live_entity_ids(play);
    let mut matched: BTreeSet<String> = BTreeSet::new();
    if live.contains(root_id) {
        matched.insert(root_id.to_owned());
    }
    for id in &live {
        if id != root_id && is_prefab_descendant(id, root_id) {
            matched.insert(id.clone());
        }
    }
    // Also clean up orphan timers/locals/previous if only present there for `root_id`.
    if matched.is_empty()
        && (play.previous.contains_key(root_id)
            || play.locals.contains_key(root_id)
            || play
                .sdk
                .as_ref()
                .is_some_and(|s| s.timers.values().any(|t| owner_matches_entity(&t.owner, root_id))))
    {
        matched.insert(root_id.to_owned());
    }
    let mut parents = BTreeMap::new();
    for id in &matched {
        if id != root_id
            && let Some(parent) = inferred_parent_id(id, &matched)
        {
            parents.insert(id.clone(), parent);
        }
    }
    let mut ordered: Vec<String> = matched.into_iter().collect();
    order_parent_before_child(&mut ordered, &parents);
    remove_entity_ids(play, ordered)
}

/// Remove `root_id` and all its scene-graph descendants (including non-prefixed child IDs
/// resolved from `project`) cleanly from `state` after migration.
pub fn remove_subtree_with_project(
    state: &mut State,
    project: &Project,
    root_id: &str,
) -> Vec<String> {
    let Some(play) = state.play.as_mut() else {
        return Vec::new();
    };
    let live = collect_live_entity_ids(play);
    let mut parents = parent_map(project);
    for id in &live {
        if id != root_id && !parents.contains_key(id) && is_prefab_descendant(id, root_id) {
            if let Some(inferred) = inferred_parent_id(id, &live) {
                parents.insert(id.clone(), inferred);
            }
        }
    }
    let mut children: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for (child, parent) in &parents {
        children
            .entry(parent.as_str())
            .or_default()
            .push(child.as_str());
    }
    let mut matched = BTreeSet::new();
    let mut queue = std::collections::VecDeque::new();
    if live.contains(root_id) {
        matched.insert(root_id.to_owned());
    }
    queue.push_back(root_id);
    while let Some(cur) = queue.pop_front() {
        if let Some(kids) = children.get(cur) {
            for &kid in kids {
                if live.contains(kid) && matched.insert(kid.to_owned()) {
                    queue.push_back(kid);
                }
            }
        }
    }
    let mut ordered: Vec<String> = matched.into_iter().collect();
    order_parent_before_child(&mut ordered, &parents);
    remove_entity_ids(play, ordered)
}

/// Remove every entity belonging to a previously exported [`WorldSubtree`] cleanly from `state`.
pub fn remove_exported_subtree(state: &mut State, subtree: &WorldSubtree) -> Vec<String> {
    let Some(play) = state.play.as_mut() else {
        return Vec::new();
    };
    let ids: Vec<String> = subtree.entities.iter().map(|e| e.id.clone()).collect();
    remove_entity_ids(play, ids)
}

/// Read-only remote entity pose replicated across a shard border halo so local
/// physics raycasts, spatial queries, and collision bumps interact with entities
/// simulated on an adjacent shard.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BorderGhostPose {
    pub id: String,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
    pub linear_velocity: [f32; 3],
    pub radius_m: f32,
    pub visible: bool,
}

/// Synchronize read-only remote border-ghost proxy bodies and presentations into `state`.
///
/// Safety and determinism guarantees:
/// - Never overwrites an entity that already exists in `state` and is not in `tracked`,
///   preventing a border ghost from clobbering a locally owned authoritative entity.
/// - Maintains a kinematic proxy collider sized from `radius_m.clamp(0.1, 16.0)` so
///   spatial queries, raycasts, and collision bumps across a shard seam hit remote ghosts.
/// - Removes every previously `tracked` ID absent from `ghosts` from physics, `poses`,
///   and `previous`, without touching non-ghost entities.
/// - Stages mutations on a clone so validation failures leave `state` and `tracked` untouched.
pub fn sync_border_ghosts(
    state: &mut State,
    tracked: &mut BTreeSet<String>,
    ghosts: &[BorderGhostPose],
) -> Result<()> {
    let play = state
        .play
        .as_mut()
        .ok_or("sync_border_ghosts requires scripted play state")?;

    for ghost in ghosts {
        if !valid_id(&ghost.id) {
            return Err(format!("invalid border ghost ID {:?}", ghost.id));
        }
        validate_vec3(ghost.translation, 100_000.0, "borderGhost.translation")?;
        validate_quat(ghost.rotation, "borderGhost.rotation")?;
        if !ghost
            .scale
            .iter()
            .all(|x| x.is_finite() && (0.0001..=1000.0).contains(x))
        {
            return Err("borderGhost.scale must be 0.0001 to 1000".into());
        }
        validate_vec3(
            ghost.linear_velocity,
            10_000.0,
            "borderGhost.linearVelocity",
        )?;
        if !ghost.radius_m.is_finite() {
            return Err("borderGhost.radiusM must be finite".into());
        }
    }

    let mut existing_live = collect_live_entity_ids(play);
    existing_live.extend(play.locals.keys().cloned());

    let mut next_play = play.clone();
    let mut next_tracked = tracked.clone();
    let mut incoming_ids: BTreeSet<String> = BTreeSet::new();

    for ghost in ghosts {
        // Safety guard: never overwrite an entity that ALREADY exists in `state`
        // and is NOT in `tracked`.
        if !tracked.contains(&ghost.id) && existing_live.contains(&ghost.id) {
            continue;
        }

        let radius = ghost.radius_m.clamp(0.1, 16.0);
        let shape = crate::Shape::Sphere { radius };
        let needs_recreate = match next_play.physics.body(&ghost.id) {
            Some(existing) => existing.kind != crate::BodyKind::Kinematic || existing.shape != shape,
            None => true,
        };
        if needs_recreate {
            let can_insert = if next_play.physics.body(&ghost.id).is_some() {
                next_play.physics.remove(&ghost.id).is_ok()
            } else {
                true
            };
            if can_insert {
                let mut body = crate::Body::default();
                body.kind = crate::BodyKind::Kinematic;
                body.shape = shape;
                body.enabled = ghost.visible;
                body.velocity = ghost.linear_velocity;
                body.angular_velocity = [0.0; 3];
                body.gravity_scale = 0.0;
                body.can_sleep = false;
                body.terrain = false;
                next_play
                    .physics
                    .insert(&ghost.id, &body, ghost.translation, ghost.rotation)?;
            } else {
                next_play
                    .physics
                    .apply(&ghost.id, crate::BodyAction::Enabled(ghost.visible))?;
                next_play.physics.apply(
                    &ghost.id,
                    crate::BodyAction::Teleport {
                        translation: ghost.translation,
                        rotation: ghost.rotation,
                    },
                )?;
                next_play
                    .physics
                    .apply(&ghost.id, crate::BodyAction::Velocity(ghost.linear_velocity))?;
            }
        } else {
            next_play
                .physics
                .apply(&ghost.id, crate::BodyAction::Enabled(ghost.visible))?;
            next_play.physics.apply(
                &ghost.id,
                crate::BodyAction::Teleport {
                    translation: ghost.translation,
                    rotation: ghost.rotation,
                },
            )?;
            next_play
                .physics
                .apply(&ghost.id, crate::BodyAction::Velocity(ghost.linear_velocity))?;
        }

        let prev_pres = play.poses.get(&ghost.id).cloned();
        let mut pres = prev_pres.clone().unwrap_or_default();
        pres.translation = ghost.translation;
        pres.rotation = ghost.rotation;
        pres.scale = ghost.scale;
        pres.visible = ghost.visible;
        next_play
            .previous
            .insert(ghost.id.clone(), prev_pres.unwrap_or_else(|| pres.clone()));
        next_play.poses.insert(ghost.id.clone(), pres);

        incoming_ids.insert(ghost.id.clone());
        next_tracked.insert(ghost.id.clone());
    }

    let expired: Vec<String> = tracked
        .iter()
        .filter(|id| !incoming_ids.contains(*id))
        .cloned()
        .collect();
    for id in &expired {
        next_play.poses.remove(id);
        next_play.previous.remove(id);
        next_play.locals.remove(id);
        if next_play.physics.body(id).is_some() && next_play.physics.remove(id).is_err() {
            let _ = next_play
                .physics
                .apply(id, crate::BodyAction::Enabled(false));
        }
        next_tracked.remove(id);
    }

    next_play.physics.validate()?;
    *play = next_play;
    *tracked = next_tracked;
    Ok(())
}

/// Reserved `play.state` key carrying incoming cross-shard intents from adjacent shards.
pub const MESH_INBOX_KEY: &str = "__meshInbox";
/// Reserved `play.state` key carrying outgoing cross-shard intents emitted by gameplay rules.
pub const MESH_OUTBOX_KEY: &str = "__meshOutbox";
const MAX_MESH_INTENTS: usize = 256;

fn push_mesh_intent(state: &mut State, key: &str, intent: Value) -> Result<()> {
    let play = state
        .play
        .as_mut()
        .ok_or("mesh intent bridge requires scripted play state")?;
    if play.state.is_null() {
        play.state = Value::Object(Map::new()).into();
    }
    let obj = play
        .state
        .as_object_mut()
        .ok_or("play.state must be an object to store mesh intents")?;
    let entry = obj
        .entry(key.to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    if entry.is_null() {
        *entry = Value::Array(Vec::new());
    }
    let arr = entry
        .as_array_mut()
        .ok_or_else(|| format!("play.state.{key} must be a JSON array"))?;
    if arr.len() >= MAX_MESH_INTENTS {
        return Err(format!(
            "play.state.{key} exceeds maximum of {MAX_MESH_INTENTS} intents"
        ));
    }
    arr.push(intent);
    Ok(())
}

fn drain_mesh_intents(state: &mut State, key: &str) -> Vec<Value> {
    let Some(play) = state.play.as_mut() else {
        return Vec::new();
    };
    let Some(obj) = play.state.as_object_mut() else {
        return Vec::new();
    };
    match obj.remove(key) {
        Some(Value::Array(items)) => items,
        _ => Vec::new(),
    }
}

/// Append a cross-shard intent to `play.state.__meshInbox` (creating the array if absent,
/// bounded to 256 entries).
pub fn push_mesh_inbox_intent(state: &mut State, intent: serde_json::Value) -> Result<()> {
    push_mesh_intent(state, MESH_INBOX_KEY, intent)
}

/// Take and clear all queued incoming cross-shard intents from `play.state.__meshInbox`.
pub fn drain_mesh_inbox_intents(state: &mut State) -> Vec<serde_json::Value> {
    drain_mesh_intents(state, MESH_INBOX_KEY)
}

/// Append a cross-shard intent to `play.state.__meshOutbox` (creating the array if absent,
/// bounded to 256 entries).
pub fn push_mesh_outbox_intent(state: &mut State, intent: serde_json::Value) -> Result<()> {
    push_mesh_intent(state, MESH_OUTBOX_KEY, intent)
}

/// Take and clear all queued outgoing cross-shard intents from `play.state.__meshOutbox`.
pub fn drain_mesh_outbox_intents(state: &mut State) -> Vec<serde_json::Value> {
    drain_mesh_intents(state, MESH_OUTBOX_KEY)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    #[test]
    fn compact_v2_inputs_support_64_seats_while_preserving_v1_limit() {
        // v1 still rejects 49 flat axes.
        let mut big_v1 = Map::new();
        for i in 0..49 {
            big_v1.insert(format!("p{i}"), json!(0.5));
        }
        assert!(parse_controls(&Value::Object(big_v1)).is_err());

        // v2 cleanly parses 64 seats with unique AND shared axis names.
        let mut seats = Map::new();
        for seat in 0..64u8 {
            seats.insert(
                seat.to_string(),
                json!({ format!("p{seat}"): (f64::from(seat) + 1.0) / 100.0, "moveX": 0.25 }),
            );
        }
        let v2 = json!({"v": 2, "seats": seats});
        let parsed = parse_controls(&v2).unwrap();
        assert_eq!(parsed.version, 2);
        assert_eq!(parsed.by_seat.len(), 64);
        assert_eq!(parsed.flat["p0"], 10);
        assert_eq!(parsed.flat["p63"], 640);
        assert_eq!(parsed.by_seat[&63]["moveX"], 250);
    }

    #[test]
    fn visibility_rules_and_parent_before_child_ordering() {
        let mut p = fixtures::example();
        p.game.play = Some(serde_json::from_value(json!({
            "network": {
                "relevancy": { "cellSize": 16, "radius": 80, "dormancyTicks": 60, "byteBudget": 900 },
                "entityVisibility": { "secret": "serverOnly", "hand0": "owner", "flagBlue": "team" },
                "componentVisibility": { "secretComp": "serverOnly", "hand0.cards": "owner" },
                "stateVisibility": { "rngSecret": "serverOnly", "private": "owner", "intel": "team", "score": "all" },
                "stateOwners": { "private": 0 },
                "stateTeams": { "intel": "blue" },
                "entityTeams": { "flagBlue": "blue" },
                "parents": { "grandchild": "child", "child": "root" }
            }
        })).unwrap());
        p.game.play.as_ref().unwrap().validate().unwrap();

        assert_eq!(effective_entity_visibility(&p, "secret"), Visibility::ServerOnly);
        assert_eq!(effective_entity_visibility(&p, "hand0"), Visibility::Owner);
        assert_eq!(effective_component_visibility(&p, "hand0", "cards"), Visibility::Owner);
        assert_eq!(effective_component_visibility(&p, "any", "secretComp"), Visibility::ServerOnly);

        let full_state = json!({
            "rngSecret": 999,
            "private": "ace-of-spades",
            "intel": "attack-north",
            "score": 42
        });
        // Seat 0 on team blue sees score, private, intel, NEVER rngSecret.
        let s0 = filter_play_state(&p, &full_state, Some(0), Some("blue"));
        assert_eq!(s0, json!({"private": "ace-of-spades", "intel": "attack-north", "score": 42}));
        // Seat 1 on team red sees ONLY score.
        let s1 = filter_play_state(&p, &full_state, Some(1), Some("red"));
        assert_eq!(s1, json!({"score": 42}));
        // Spectator sees ONLY score.
        let spec = filter_play_state(&p, &full_state, None, None);
        assert_eq!(spec, json!({"score": 42}));

        // Parent-before-child ordering puts root < child < grandchild regardless of input order.
        let parents = parent_map(&p);
        let mut ids = vec!["grandchild".into(), "root".into(), "child".into()];
        order_parent_before_child(&mut ids, &parents);
        assert_eq!(ids, vec!["root", "child", "grandchild"]);
    }

    #[test]
    fn a_deep_chain_is_ordered_and_removed_whole() {
        for n in [40, 512, 4096] {
            // Names run against the depth.
            let name = |i: usize| format!("n{:04}", n - i);
            let chain: Vec<String> = (0..n).map(name).collect();
            let mut project = fixtures::example();
            project.game.play = Some(serde_json::from_value(json!({})).unwrap());
            project.scene.entities.truncate(1);
            for (i, id) in chain.iter().enumerate() {
                let mut e = json!({"id":id,"name":"Link","components":{"Transform":{},"Driver":{}}});
                if i > 0 {
                    e["parent"] = json!(chain[i - 1]);
                }
                project.scene.entities.push(serde_json::from_value(e).unwrap());
            }
            let mut ids = chain.clone();
            ids.sort();
            order_parent_before_child(&mut ids, &parent_map(&project));
            assert_eq!(ids, chain);
            if n > 512 {
                // Cooking a scene this deep takes most of a minute.
                continue;
            }
            let nav = crate::Navigation::cook(&project);
            let mut state = State::start(&project, &nav, 9, 0).unwrap();
            let subtree = export_subtree(&state, &project, &chain[0]).unwrap();
            assert!(subtree.entities.iter().map(|e| &e.id).eq(&chain));
            assert_eq!(remove_subtree_with_project(&mut state, &project, &chain[0]), chain);
        }
        // A loop ends, and what hangs below it still comes after it.
        let up = BTreeMap::from([(1, 2), (2, 3), (3, 1), (4, 3), (5, 4)]);
        let depths = hierarchy_depths(1..=6, |id| up.get(&id).copied());
        assert!(depths[&5] > depths[&4] && depths[&4] > depths[&3] && depths[&6] == 0);
    }

    #[test]
    fn compact_v2_inputs_support_254_seats_and_2048_axes_below_player_none() {
        assert_eq!(MAX_COMPACT_SEATS, 254);
        assert!(MAX_COMPACT_SEATS < usize::from(crate::PLAYER_NONE));
        assert_eq!(MAX_TOTAL_AXES, 2048);

        // v1 flat record still rejects 49 axes.
        let mut big_v1 = Map::new();
        for i in 0..49 {
            big_v1.insert(format!("a{i}"), json!(0.25));
        }
        assert!(parse_controls(&Value::Object(big_v1)).is_err());

        // 254 seats (`0..=253`) with 8 axes each = 2032 axes (<= 2048) parse cleanly.
        let mut seats = Map::new();
        for seat in 0..254u8 {
            let mut axes = Map::new();
            axes.insert("moveX".into(), json!(0.5));
            axes.insert("moveY".into(), json!(-0.25));
            axes.insert(format!("p{seat}"), json!(((u32::from(seat) % 99) + 1) as f64 / 100.0));
            for extra in 0..5 {
                axes.insert(format!("ax{extra}"), json!(0.1));
            }
            seats.insert(seat.to_string(), Value::Object(axes));
        }
        let parsed = parse_controls(&json!({"v": 2, "seats": seats})).unwrap();
        assert_eq!(parsed.version, INPUT_RECORD_V2);
        assert_eq!(parsed.by_seat.len(), 254);
        assert_eq!(parsed.by_seat[&0]["moveX"], 500);
        assert_eq!(parsed.by_seat[&253]["moveY"], -250);
        assert_eq!(parsed.flat["p253"], (((253 % 99) + 1) * 10) as i16);

        // Seat 254 and PLAYER_NONE (255) are rejected.
        for bad_seat in ["254", "255"] {
            let err = parse_controls(&json!({"v": 2, "seats": { bad_seat: {"moveX": 1.0} }}));
            assert!(err.is_err(), "seat {bad_seat} must be rejected");
        }

        // Exceeding 2048 total axes is rejected (254 seats * 9 axes = 2286 > 2048).
        let mut too_many_axes = Map::new();
        for seat in 0..254u8 {
            let mut axes = Map::new();
            for a in 0..9 {
                axes.insert(format!("k{a}"), json!(0.1));
            }
            too_many_axes.insert(seat.to_string(), Value::Object(axes));
        }
        assert!(parse_controls(&json!({"v": 2, "seats": too_many_axes})).is_err());

        // NetworkConfig::validate accepts seat 253 and rejects seat 254 and 255.
        let ok_cfg: NetworkConfig = serde_json::from_value(json!({
            "stateOwners": {"hand253": 253}
        }))
        .unwrap();
        ok_cfg.validate().unwrap();
        for bad in [254u8, crate::PLAYER_NONE] {
            let bad_cfg: NetworkConfig = serde_json::from_value(json!({
                "stateOwners": {"hand": bad}
            }))
            .unwrap();
            assert!(bad_cfg.validate().is_err(), "stateOwners seat {bad} must fail");
        }
    }

    #[test]
    fn world_subtree_export_remove_import_round_trip() {
        let mut project = fixtures::example();
        project.game.play = Some(
            serde_json::from_value(json!({
                "state": {
                    "score": 99,
                    "ship": {"fuel": 85},
                    "ship.boost": 1.5,
                    "ship--turret:heat": 12
                },
                "sdk": {
                    "version": 2,
                    "sceneGraph": true,
                    "components": {
                        "Health": {"type": "object", "properties": {"hp": {"type": "number"}, "max": {"type": "number"}}},
                        "Ammo": {"type": "object", "properties": {"rounds": {"type": "integer"}}}
                    },
                    "events": {},
                    "behaviors": {},
                    "queries": {}
                }
            }))
            .unwrap(),
        );
        project.scene.entities = serde_json::from_value(json!([
            {"id": "cam", "name": "Cam", "components": {"Transform": {"translation": [0, 8, 12]}, "Camera": {"target": [0, 0, 0], "fov": 60}}},
            {
                "id": "ship", "name": "Ship",
                "components": {
                    "Transform": {"translation": [10, 0.5, -4]},
                    "Body": {"kind": "dynamic", "shape": {"type": "sphere", "radius": 0.5}, "mass": 4.0},
                    "Driver": {"components": {"Health": {"hp": 100, "max": 100}}}
                }
            },
            {
                "id": "ship--turret", "name": "Turret", "parent": "ship",
                "components": {
                    "Transform": {"translation": [0, 1.2, 0.4]},
                    "Body": {"kind": "kinematic", "shape": {"type": "box", "halfExtents": [0.3, 0.3, 0.3]}},
                    "Driver": {"components": {"Ammo": {"rounds": 24}}}
                }
            },
            {
                "id": "ship--turret--barrel", "name": "Barrel", "parent": "ship--turret",
                "components": {
                    "Transform": {"translation": [0, 0.1, -0.8]},
                    "Driver": {}
                }
            },
            {
                "id": "beacon", "name": "Beacon",
                "components": {
                    "Transform": {"translation": [-20, 1, 5]},
                    "Body": {"kind": "dynamic", "shape": {"type": "sphere", "radius": 0.5}},
                    "Driver": {"components": {"Health": {"hp": 50, "max": 50}}}
                }
            }
        ]))
        .unwrap();

        let nav = crate::Navigation::cook(&project);
        let mut state = State::start(&project, &nav, 42, 0).unwrap();
        state.tick = 17;

        // Populate rich runtime state: grounded physics + linear/angular velocities, presentation,
        // SDK components, SDK bindings, and active timers on both parent and child + unrelated beacon.
        {
            let terrain = &nav.stage.as_ref().unwrap().terrain;
            let play = state.play.as_mut().unwrap();
            // Step physics briefly so `ship` rests on terrain (`grounded == true`), then apply velocities.
            for t in 1..=6u32 {
                play.physics.step_at(terrain, -10.0, t).unwrap();
            }
            let ship_rot = glam::Quat::from_rotation_y(0.6).normalize().to_array();
            play.physics
                .apply("ship", crate::BodyAction::Velocity([3.5, 0.0, -1.25]))
                .unwrap();
            play.physics
                .apply("ship", crate::BodyAction::AngularVelocity([0.0, 0.75, 0.0]))
                .unwrap();
            let ship_pos = play.physics.pose("ship").unwrap().translation;
            let ship_pres = play.poses.get_mut("ship").unwrap();
            ship_pres.translation = ship_pos;
            ship_pres.rotation = ship_rot;
            ship_pres.scale = [1.0, 1.0, 1.0];
            ship_pres.clip = Some("cruise".into());
            ship_pres.seconds = 2.25;
            ship_pres.tint = [0.2, 0.6, 1.0];
            ship_pres.emission = 2.5;
            ship_pres.opacity = 0.9;
            play.physics
                .apply(
                    "ship",
                    crate::BodyAction::Rotation(ship_rot),
                )
                .unwrap();
            // Step once more so `ship` stays grounded while keeping horizontal velocity.
            play.physics.step_at(terrain, -10.0, 7).unwrap();
            let ship_pose_now = play.physics.pose("ship").unwrap().clone();
            assert!(ship_pose_now.grounded, "expected ship to be grounded on terrain");
            assert!(ship_pose_now.velocity[0].abs() > 0.1);
            play.poses.get_mut("ship").unwrap().translation = ship_pose_now.translation;
            play.poses.get_mut("ship").unwrap().rotation = ship_pose_now.rotation;

            // Update kinematic child velocity + presentation + local transform.
            play.physics
                .apply("ship--turret", crate::BodyAction::Velocity([1.0, 0.0, -0.5]))
                .unwrap();
            play.physics
                .apply(
                    "ship--turret",
                    crate::BodyAction::AngularVelocity([0.0, 1.5, 0.0]),
                )
                .unwrap();
            let turret_pose = play.physics.pose("ship--turret").unwrap().clone();
            let turret_pres = play.poses.get_mut("ship--turret").unwrap();
            turret_pres.translation = turret_pose.translation;
            turret_pres.rotation = turret_pose.rotation;
            turret_pres.clip = Some("aim".into());
            turret_pres.seconds = 0.75;
            turret_pres.tint = [0.9, 0.3, 0.1];

            play.poses.get_mut("ship--turret--barrel").unwrap().emission = 4.0;

            let sdk = play.sdk.as_mut().unwrap();
            sdk.members
                .get_mut("ship")
                .unwrap()
                .components
                .insert("Health".into(), json!({"hp": 73, "max": 100}));
            sdk.members
                .get_mut("ship--turret")
                .unwrap()
                .components
                .insert("Ammo".into(), json!({"rounds": 9}));
            sdk.timers.insert(
                "ship/ai/cooldown".into(),
                crate::sdk::Timer {
                    owner: "ship/ai".into(),
                    key: "cooldown".into(),
                    due: 45,
                    interval: 0,
                    data: json!({"ability": "boost"}),
                },
            );
            sdk.timers.insert(
                "ship--turret/gun/reload".into(),
                crate::sdk::Timer {
                    owner: "ship--turret/gun".into(),
                    key: "reload".into(),
                    due: 60,
                    interval: 15,
                    data: json!({"mag": 2}),
                },
            );
            sdk.timers.insert(
                "beacon/ping/tick".into(),
                crate::sdk::Timer {
                    owner: "beacon/ping".into(),
                    key: "tick".into(),
                    due: 30,
                    interval: 30,
                    data: json!({"keep": true}),
                },
            );
        }

        // 1. Export subtree and verify strict parent-before-child ordering + wire round-trip.
        let subtree = export_subtree(&state, &project, "ship").unwrap();
        let exported_ids: Vec<&str> = subtree.entities.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(
            exported_ids,
            vec!["ship", "ship--turret", "ship--turret--barrel"]
        );
        assert_eq!(subtree.root_id, "ship");
        assert_eq!(subtree.tick, 17);
        assert!(subtree.entities[0].grounded);
        assert_eq!(subtree.entities[0].parent_id, None);
        assert_eq!(subtree.entities[1].parent_id.as_deref(), Some("ship"));
        assert_eq!(
            subtree.entities[2].parent_id.as_deref(),
            Some("ship--turret")
        );
        assert_eq!(subtree.timers.len(), 2);
        assert!(subtree.timers.contains_key("ship/ai/cooldown"));
        assert!(subtree.timers.contains_key("ship--turret/gun/reload"));
        assert!(!subtree.timers.contains_key("beacon/ping/tick"));
        assert_eq!(subtree.state_entries.len(), 3);
        assert_eq!(subtree.state_entries["ship"], json!({"fuel": 85}));
        assert_eq!(subtree.state_entries["ship.boost"], json!(1.5));
        assert_eq!(subtree.state_entries["ship--turret:heat"], json!(12));

        let wire_bytes = serde_json::to_vec(&subtree).unwrap();
        let decoded: WorldSubtree = serde_json::from_slice(&wire_bytes).unwrap();
        assert_eq!(decoded, subtree);

        // Capture expected values before removal.
        let orig_ship_pres = state.play.as_ref().unwrap().poses["ship"].clone();
        let orig_turret_pres = state.play.as_ref().unwrap().poses["ship--turret"].clone();
        let orig_barrel_pres = state.play.as_ref().unwrap().poses["ship--turret--barrel"].clone();
        let orig_turret_local = state.play.as_ref().unwrap().locals["ship--turret"].clone();
        let orig_ship_vel = state.play.as_ref().unwrap().physics.pose("ship").unwrap().velocity;
        let orig_ship_ang = state.play.as_ref().unwrap().physics.pose("ship").unwrap().angular_velocity;
        let orig_turret_vel = state.play.as_ref().unwrap().physics.pose("ship--turret").unwrap().velocity;
        let orig_turret_ang = state.play.as_ref().unwrap().physics.pose("ship--turret").unwrap().angular_velocity;

        // 2. Remove exported subtree cleanly and confirm unrelated entities/state/timers survive.
        let removed = remove_subtree(&mut state, "ship");
        assert_eq!(
            removed,
            vec![
                "ship".to_string(),
                "ship--turret".to_string(),
                "ship--turret--barrel".to_string()
            ]
        );
        state.invariant().unwrap();
        {
            let play = state.play.as_ref().unwrap();
            assert!(!play.poses.contains_key("ship"));
            assert!(!play.poses.contains_key("ship--turret"));
            assert!(!play.poses.contains_key("ship--turret--barrel"));
            assert!(play.physics.body("ship").is_none());
            assert!(play.physics.body("ship--turret").is_none());
            assert!(play.poses.contains_key("beacon"));
            assert!(play.physics.body("beacon").is_some());
            assert_eq!(play.state["score"], json!(99));
            assert!(play.state.get("ship").is_none());
            assert!(play.state.get("ship.boost").is_none());
            assert!(play.state.get("ship--turret:heat").is_none());
            let sdk = play.sdk.as_ref().unwrap();
            assert!(!sdk.members.contains_key("ship"));
            assert!(!sdk.members.contains_key("ship--turret"));
            assert!(sdk.members.contains_key("beacon"));
            assert_eq!(sdk.timers.len(), 1);
            assert!(sdk.timers.contains_key("beacon/ping/tick"));
        }

        // 3. Import decoded subtree and assert exact preservation across every field.
        import_subtree(&mut state, &decoded).unwrap();
        state.invariant().unwrap();
        {
            let play = state.play.as_ref().unwrap();
            assert_eq!(play.poses["ship"], orig_ship_pres);
            assert_eq!(play.poses["ship--turret"], orig_turret_pres);
            assert_eq!(play.poses["ship--turret--barrel"], orig_barrel_pres);
            assert_eq!(play.locals["ship--turret"], orig_turret_local);

            let ship_p = play.physics.pose("ship").unwrap();
            assert_eq!(ship_p.translation, orig_ship_pres.translation);
            assert_eq!(ship_p.rotation, orig_ship_pres.rotation);
            assert_eq!(ship_p.velocity, orig_ship_vel);
            assert_eq!(ship_p.angular_velocity, orig_ship_ang);

            let turret_p = play.physics.pose("ship--turret").unwrap();
            assert_eq!(turret_p.translation, orig_turret_pres.translation);
            assert_eq!(turret_p.rotation, orig_turret_pres.rotation);
            assert_eq!(turret_p.velocity, orig_turret_vel);
            assert_eq!(turret_p.angular_velocity, orig_turret_ang);

            assert_eq!(play.state["score"], json!(99));
            assert_eq!(play.state["ship"], json!({"fuel": 85}));
            assert_eq!(play.state["ship.boost"], json!(1.5));
            assert_eq!(play.state["ship--turret:heat"], json!(12));

            let sdk = play.sdk.as_ref().unwrap();
            assert_eq!(
                sdk.members["ship"].components["Health"],
                json!({"hp": 73, "max": 100})
            );
            assert_eq!(
                sdk.members["ship--turret"].components["Ammo"],
                json!({"rounds": 9})
            );
            assert_eq!(sdk.timers.len(), 3);
            assert_eq!(sdk.timers["ship/ai/cooldown"].due, 45);
            assert_eq!(
                sdk.timers["ship--turret/gun/reload"].data,
                json!({"mag": 2})
            );
            assert!(sdk.timers.contains_key("beacon/ping/tick"));
        }

        // 4. Reject out-of-order parent/child and unknown roots cleanly without partial mutation.
        assert!(export_subtree(&state, &project, "missing_entity").is_err());
        let mut bad_order = decoded.clone();
        bad_order.entities.swap(0, 1);
        assert!(import_subtree(&mut state, &bad_order).is_err());
    }

    #[test]
    fn border_ghost_sync_inserts_updates_guards_owned_and_removes_expired() {
        let mut project = fixtures::example();
        project.game.play = Some(
            serde_json::from_value(json!({
                "state": {"score": 1}
            }))
            .unwrap(),
        );
        project.scene.entities = serde_json::from_value(json!([
            {"id": "cam", "name": "Cam", "components": {"Transform": {"translation": [0, 8, 12]}, "Camera": {"target": [0, 0, 0], "fov": 60}}},
            {
                "id": "hero", "name": "Hero",
                "components": {
                    "Transform": {"translation": [0, 1, 0]},
                    "Body": {"kind": "dynamic", "shape": {"type": "sphere", "radius": 0.5}, "mass": 2.0},
                    "Driver": {}
                }
            }
        ]))
        .unwrap();

        let nav = crate::Navigation::cook(&project);
        let terrain = &nav.stage.as_ref().unwrap().terrain;
        let mut state = State::start(&project, &nav, 9, 0).unwrap();
        let orig_hero_pos = state.play.as_ref().unwrap().physics.pose("hero").unwrap().translation;
        let mut tracked = BTreeSet::new();

        // 1. Insert remote border ghost + attempt to spoof locally owned `hero`.
        let ghost_a = BorderGhostPose {
            id: "remote_a".into(),
            translation: [10.0, 2.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            linear_velocity: [3.0, 0.0, -1.0],
            radius_m: 1.0,
            visible: true,
        };
        let spoof_hero = BorderGhostPose {
            id: "hero".into(),
            translation: [99.0, 99.0, 99.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [2.0, 2.0, 2.0],
            linear_velocity: [5.0, 0.0, 0.0],
            radius_m: 2.0,
            visible: true,
        };
        sync_border_ghosts(&mut state, &mut tracked, &[ghost_a.clone(), spoof_hero]).unwrap();
        state.invariant().unwrap();

        assert!(tracked.contains("remote_a"));
        assert!(!tracked.contains("hero"), "owned entity must never be added to tracked ghosts");
        {
            let play = state.play.as_ref().unwrap();
            // Owned entity is completely untouched.
            assert_eq!(play.physics.body("hero").unwrap().kind, crate::BodyKind::Dynamic);
            assert_eq!(play.physics.pose("hero").unwrap().translation, orig_hero_pos);
            assert_eq!(play.poses["hero"].translation, orig_hero_pos);

            // Remote ghost exists as kinematic sphere collider and is hit by physics raycast.
            let body = play.physics.body("remote_a").unwrap();
            assert_eq!(body.kind, crate::BodyKind::Kinematic);
            assert_eq!(body.shape, crate::Shape::Sphere { radius: 1.0 });
            let pose = play.physics.pose("remote_a").unwrap();
            assert_eq!(pose.translation, [10.0, 2.0, 0.0]);
            assert_eq!(pose.velocity, [3.0, 0.0, -1.0]);
            assert!(pose.enabled);
            assert_eq!(play.poses["remote_a"].translation, [10.0, 2.0, 0.0]);
            assert_eq!(play.previous["remote_a"].translation, [10.0, 2.0, 0.0]);

            let ray = crate::physics::PhysicsQuery::Ray {
                origin: [5.0, 2.0, 0.0],
                direction: [1.0, 0.0, 0.0],
                distance: 20.0,
                filter: crate::physics::QueryFilter {
                    terrain: false,
                    ..Default::default()
                },
            };
            let hits = play.physics.query(terrain, &ray).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].id, "remote_a");
            assert!((hits[0].distance - 4.0).abs() < 1e-3, "hit distance={}", hits[0].distance);
        }

        // 2. Update remote_a position & radius, plus add hidden ghost with out-of-range radius (clamped).
        let ghost_a_moved = BorderGhostPose {
            id: "remote_a".into(),
            translation: [14.0, 2.0, 0.0],
            rotation: glam::Quat::from_rotation_y(0.5).normalize().to_array(),
            scale: [1.0, 1.0, 1.0],
            linear_velocity: [1.5, 0.0, 0.0],
            radius_m: 1.5,
            visible: true,
        };
        let ghost_b_hidden = BorderGhostPose {
            id: "remote_b".into(),
            translation: [8.0, 2.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            linear_velocity: [0.0, 0.0, 0.0],
            radius_m: 50.0,
            visible: false,
        };
        sync_border_ghosts(&mut state, &mut tracked, &[ghost_a_moved, ghost_b_hidden]).unwrap();
        state.invariant().unwrap();
        {
            let play = state.play.as_ref().unwrap();
            assert_eq!(play.previous["remote_a"].translation, [10.0, 2.0, 0.0]);
            assert_eq!(play.poses["remote_a"].translation, [14.0, 2.0, 0.0]);
            assert_eq!(
                play.physics.body("remote_a").unwrap().shape,
                crate::Shape::Sphere { radius: 1.5 }
            );
            assert_eq!(
                play.physics.body("remote_b").unwrap().shape,
                crate::Shape::Sphere { radius: 16.0 }
            );
            assert!(!play.physics.pose("remote_b").unwrap().enabled);

            // Raycast skips disabled remote_b and hits moved remote_a at x = 14 - 1.5 = 12.5 (dist 7.5).
            let ray = crate::physics::PhysicsQuery::Ray {
                origin: [5.0, 2.0, 0.0],
                direction: [1.0, 0.0, 0.0],
                distance: 20.0,
                filter: crate::physics::QueryFilter {
                    terrain: false,
                    ..Default::default()
                },
            };
            let hits = play.physics.query(terrain, &ray).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].id, "remote_a");
            assert!((hits[0].distance - 7.5).abs() < 1e-3, "hit distance={}", hits[0].distance);
        }

        // 3. Invalid ghost fails atomically without mutating state or tracked set.
        let invalid_ghost = BorderGhostPose {
            id: "remote_bad".into(),
            translation: [f32::NAN, 0.0, 0.0],
            rotation: [0.0, 0.0, 0.0, 1.0],
            scale: [1.0, 1.0, 1.0],
            linear_velocity: [0.0, 0.0, 0.0],
            radius_m: 1.0,
            visible: true,
        };
        assert!(sync_border_ghosts(&mut state, &mut tracked, &[invalid_ghost]).is_err());
        assert_eq!(tracked.len(), 2);

        // 4. Empty incoming slice removes all expired ghosts cleanly while preserving owned entities.
        sync_border_ghosts(&mut state, &mut tracked, &[]).unwrap();
        state.invariant().unwrap();
        assert!(tracked.is_empty());
        {
            let play = state.play.as_ref().unwrap();
            assert!(!play.poses.contains_key("remote_a"));
            assert!(!play.previous.contains_key("remote_a"));
            assert!(play.physics.body("remote_a").is_none());
            assert!(!play.poses.contains_key("remote_b"));
            assert!(play.physics.body("remote_b").is_none());
            assert!(play.poses.contains_key("hero"));
            assert!(play.physics.body("hero").is_some());

            let ray = crate::physics::PhysicsQuery::Ray {
                origin: [5.0, 2.0, 0.0],
                direction: [1.0, 0.0, 0.0],
                distance: 20.0,
                filter: crate::physics::QueryFilter {
                    terrain: false,
                    ..Default::default()
                },
            };
            assert!(play.physics.query(terrain, &ray).unwrap().is_empty());
        }
    }

    #[test]
    fn mesh_intent_bridge_inbox_and_outbox_roundtrip_and_bound() {
        let mut project = fixtures::example();
        project.game.play = Some(
            serde_json::from_value(json!({
                "state": {"score": 42}
            }))
            .unwrap(),
        );
        project.scene.entities = serde_json::from_value(json!([
            {"id": "cam", "name": "Cam", "components": {"Transform": {"translation": [0, 8, 12]}, "Camera": {"target": [0, 0, 0], "fov": 60}}}
        ]))
        .unwrap();
        let nav = crate::Navigation::cook(&project);
        let mut state = State::start(&project, &nav, 7, 0).unwrap();

        assert!(drain_mesh_inbox_intents(&mut state).is_empty());
        assert!(drain_mesh_outbox_intents(&mut state).is_empty());

        push_mesh_inbox_intent(&mut state, json!({"kind": "damage", "target": "p1", "hp": 15}))
            .unwrap();
        push_mesh_inbox_intent(&mut state, json!({"kind": "ping", "seq": 2})).unwrap();
        push_mesh_outbox_intent(&mut state, json!({"kind": "spawnProjectile", "id": "bolt_7"}))
            .unwrap();

        // Both queues coexist under reserved keys without clobbering user play.state keys.
        {
            let play = state.play.as_ref().unwrap();
            assert_eq!(play.state["score"], json!(42));
            assert_eq!(play.state[MESH_INBOX_KEY].as_array().unwrap().len(), 2);
            assert_eq!(play.state[MESH_OUTBOX_KEY].as_array().unwrap().len(), 1);
        }

        let inbox = drain_mesh_inbox_intents(&mut state);
        assert_eq!(
            inbox,
            vec![
                json!({"kind": "damage", "target": "p1", "hp": 15}),
                json!({"kind": "ping", "seq": 2})
            ]
        );
        assert!(drain_mesh_inbox_intents(&mut state).is_empty());
        assert!(state.play.as_ref().unwrap().state.get(MESH_INBOX_KEY).is_none());
        assert_eq!(
            state.play.as_ref().unwrap().state[MESH_OUTBOX_KEY]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let outbox = drain_mesh_outbox_intents(&mut state);
        assert_eq!(
            outbox,
            vec![json!({"kind": "spawnProjectile", "id": "bolt_7"})]
        );
        assert!(drain_mesh_outbox_intents(&mut state).is_empty());
        assert!(state.play.as_ref().unwrap().state.get(MESH_OUTBOX_KEY).is_none());
        assert_eq!(state.play.as_ref().unwrap().state["score"], json!(42));

        // Verify 256-entry deterministic bound on both inbox and outbox.
        for i in 0..256u32 {
            push_mesh_inbox_intent(&mut state, json!({"idx": i})).unwrap();
            push_mesh_outbox_intent(&mut state, json!({"out": i})).unwrap();
        }
        assert!(push_mesh_inbox_intent(&mut state, json!({"overflow": true})).is_err());
        assert!(push_mesh_outbox_intent(&mut state, json!({"overflow": true})).is_err());

        let drained_in = drain_mesh_inbox_intents(&mut state);
        let drained_out = drain_mesh_outbox_intents(&mut state);
        assert_eq!(drained_in.len(), 256);
        assert_eq!(drained_out.len(), 256);
        assert_eq!(drained_in[0], json!({"idx": 0}));
        assert_eq!(drained_in[255], json!({"idx": 255}));
        assert_eq!(drained_out[0], json!({"out": 0}));
        assert_eq!(drained_out[255], json!({"out": 255}));
    }

    #[test]
    fn shard_topology_validation_hysteresis_and_ghost_borders() {
        let valid: ShardTopology = serde_json::from_value(json!({
            "cellSize": 64.0,
            "hysteresisCells": 0.25,
            "ghostBorderCells": 1,
            "regions": [
                {
                    "id": "shard-west",
                    "min": [-2, -1, -2],
                    "max": [0, 1, 2],
                    "url": "https://west.example/room/",
                    "wsUrl": "wss://west.example/room/ws",
                    "datagram": {
                        "url": "https://west.example:7777/room/wt",
                        "certificateHashes": ["AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="],
                        "maxFrameBytes": 8800
                    }
                },
                {
                    "id": "shard-east",
                    "min": [1, -1, -2],
                    "max": [3, 1, 2],
                    "url": "https://east.example/room/",
                    "wsUrl": "wss://east.example/room/ws",
                    "hysteresisCells": 0.5,
                    "ghostBorderCells": 2
                }
            ]
        }))
        .unwrap();
        valid.validate().unwrap();

        // Core boundary between west (max x=0 -> [.., 64)) and east (min x=1 -> [64, ..)).
        assert_eq!(valid.owner_for_pos([63.9, 0.0, 0.0]).unwrap().id, "shard-west");
        assert_eq!(valid.owner_for_pos([64.0, 0.0, 0.0]).unwrap().id, "shard-east");

        // Hysteresis prevents ping-pong: west hysteresis is 0.25 * 64 = 16m -> stays on west until x > 80m.
        assert!(valid.handoff_target("shard-west", [65.0, 0.0, 0.0]).is_none());
        assert!(valid.handoff_target("shard-west", [79.9, 0.0, 0.0]).is_none());
        assert_eq!(
            valid.handoff_target("shard-west", [80.1, 0.0, 0.0]).unwrap().id,
            "shard-east"
        );

        // Return hysteresis for east is overridden to 0.5 * 64 = 32m -> stays on east until x < 32m.
        assert!(valid.handoff_target("shard-east", [63.0, 0.0, 0.0]).is_none());
        assert!(valid.handoff_target("shard-east", [32.1, 0.0, 0.0]).is_none());
        assert_eq!(
            valid.handoff_target("shard-east", [31.9, 0.0, 0.0]).unwrap().id,
            "shard-west"
        );

        // Border ghost detection: entity in cell [0,0,0] on west is within east's ghostBorderCells=2.
        let targets = valid.ghost_targets_for_pos("shard-west", [10.0, 0.0, 0.0]);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].id, "shard-east");
        // Entity deep in east at cell [2,0,0] is outside west's ghostBorderCells=1 (only cell [1,*,*] is).
        assert!(valid.ghost_targets_for_pos("shard-east", [130.0, 0.0, 0.0]).is_empty());
        assert_eq!(
            valid.ghost_targets_for_pos("shard-east", [70.0, 0.0, 0.0])[0].id,
            "shard-west"
        );

        // Overlapping authoritative cores MUST be rejected.
        let overlap: ShardTopology = serde_json::from_value(json!({
            "cellSize": 64.0,
            "regions": [
                {"id": "a", "min": [0, 0, 0], "max": [2, 0, 2], "url": "http://127.0.0.1:7001/a/", "wsUrl": "ws://127.0.0.1:7001/a/ws"},
                {"id": "b", "min": [2, 0, 0], "max": [4, 0, 2], "url": "http://127.0.0.1:7002/b/", "wsUrl": "ws://127.0.0.1:7002/b/ws"}
            ]
        }))
        .unwrap();
        assert!(overlap.validate().unwrap_err().contains("overlapping"));

        // Inverted bounds and bad IDs / URLs rejected.
        let inverted: ShardTopology = serde_json::from_value(json!({
            "regions": [
                {"id": "bad", "min": [3, 0, 0], "max": [1, 0, 0], "url": "http://127.0.0.1:7001/a/", "wsUrl": "ws://127.0.0.1:7001/a/ws"}
            ]
        }))
        .unwrap();
        assert!(inverted.validate().is_err());

        // Serialization skip check: default NetworkConfig omits `shards` so digests never change!
        let default_net = NetworkConfig::default();
        assert_eq!(serde_json::to_value(&default_net).unwrap(), json!({}));
    }
}
