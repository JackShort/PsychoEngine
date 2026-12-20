//! Declarative network visibility, spatial relevancy settings, parent-before-child
//! hierarchy helpers, and versioned per-seat compact input records.
//!
//! All new schema fields default to `None` / empty and are skipped on serialization,
//! preserving byte-identical digests, build fingerprints, and v1 recordings when unused.
use crate::{Project, Result, Run, State, valid_id};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Version tag carried inside compact multi-seat `Action::Input` records.
pub const INPUT_RECORD_V2: u8 = 2;
/// Classic v1 input record field cap (shared across all seats).
pub const MAX_V1_FIELDS: usize = 48;
/// Maximum seat count supported by compact v2 input records.
pub const MAX_COMPACT_SEATS: usize = 64;
/// Maximum axes owned by one seat in a compact v2 input record.
pub const MAX_SEAT_AXES: usize = 32;
/// Maximum total active axes across all seats in one tick.
pub const MAX_TOTAL_AXES: usize = 512;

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

/// Optional multiplayer replication configuration authored under `game.play.network`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct NetworkConfig {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relevancy: Option<RelevancyConfig>,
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
        if self.entity_visibility.len() > 4096
            || self.component_visibility.len() > 4096
            || self.state_visibility.len() > 512
            || self.state_owners.len() > 512
            || self.state_teams.len() > 512
            || self.entity_teams.len() > 4096
            || self.parents.len() > 4096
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
                if !seen.insert(node) || seen.len() > 32 {
                    return Err(format!(
                        "play.network parent cycle or depth > 32 at {child:?}"
                    ));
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

/// Compute hierarchy depth (0 for roots, 1 for children of roots, etc.), guarded against cycles.
pub fn hierarchy_depth(id: &str, parents: &BTreeMap<String, String>) -> usize {
    let mut depth = 0usize;
    let mut cur = id;
    let mut seen = BTreeSet::new();
    seen.insert(cur);
    while let Some(parent) = parents.get(cur) {
        if !seen.insert(parent.as_str()) || depth >= 32 {
            break;
        }
        depth += 1;
        cur = parent.as_str();
    }
    depth
}

/// Deterministically order entity IDs so every parent strictly precedes its descendants.
pub fn order_parent_before_child(ids: &mut [String], parents: &BTreeMap<String, String>) {
    ids.sort_by(|a, b| {
        hierarchy_depth(a, parents)
            .cmp(&hierarchy_depth(b, parents))
            .then_with(|| a.cmp(b))
    });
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
/// v2 versioned per-seat compact input records (up to 64 seats / 512 active axes).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ParsedControls {
    pub flat: BTreeMap<String, i16>,
    pub by_seat: BTreeMap<u8, BTreeMap<String, i16>>,
    pub version: u8,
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
                    || matches!(axis.as_str(), "uiEvents" | "params" | "triggers" | "xr" | "v" | "seats")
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
        return Ok(ParsedControls {
            flat,
            by_seat,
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
    Ok(ParsedControls {
        flat: axes,
        by_seat: BTreeMap::new(),
        version: 1,
    })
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
        p.game.armies.clear();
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
}
