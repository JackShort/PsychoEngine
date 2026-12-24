//! Composable deterministic scored-point spatial queries (`type: "spots"`).
//! Runs synchronously in `c.scene`, asynchronously in `c.request`/`f.request`
//! and world `queries`, and offline/live through `npc.spots`.
use super::*;
use world::{
    Landform, Physics,
    navigation::walk::{Mesh, NavProbe},
    physics::QueryIndex,
};

pub const MAX_CANDIDATES: usize = 4096;
pub const MAX_RETURNED: usize = 1024;
pub const MAX_CRITERIA: usize = 128;
pub const MAX_NAV_BUDGET: usize = 262_144;
pub const MAX_RAYS: usize = 16_384;
pub const MAX_THREATS: usize = 256;

fn yes() -> bool {
    true
}
fn one() -> f32 {
    1.
}
fn full_mask() -> u32 {
    u32::MAX
}
fn default_limit() -> usize {
    8
}
fn default_max_candidates() -> usize {
    32
}
fn default_nav_profile() -> String {
    "walk".into()
}
fn default_nav_budget() -> usize {
    1024
}
fn default_eye_height() -> f32 {
    1.2
}
fn default_rings() -> usize {
    2
}
fn default_spokes() -> usize {
    8
}
fn default_spacing() -> f32 {
    1.5
}

/// Portable deterministic `(sin(2*pi*turn), cos(2*pi*turn))` using only IEEE-754
/// `+`, `-`, `*`, `/` so native x86_64/arm64 and wasm32 produce identical sample points.
fn sin_cos_turn(turn: f64) -> (f64, f64) {
    let t = turn - turn.floor();
    // Exact cardinal values avoid tiny epsilon drift on axes.
    if t == 0. {
        return (0., 1.);
    }
    if t == 0.25 {
        return (1., 0.);
    }
    if t == 0.5 {
        return (0., -1.);
    }
    if t == 0.75 {
        return (-1., 0.);
    }
    // Fold into [0, 1/8] (radians in [0, pi/4]).
    let octant = (t * 8.).floor() as i32;
    let u = t * 8. - f64::from(octant);
    let frac = if octant % 2 == 0 { u } else { 1. - u };
    let x = frac * std::f64::consts::FRAC_PI_4;
    let x2 = x * x;
    // Degree-15 sin and degree-16 cos Taylor polynomials on [0, pi/4] (< 1e-16 error).
    let s = x
        * (1.
            + x2 * (-1. / 6.
                + x2 * (1. / 120.
                    + x2 * (-1. / 5040.
                        + x2 * (1. / 362_880.
                            + x2 * (-1. / 39_916_800.
                                + x2 * (1. / 6_227_020_800. - x2 / 1_307_674_368_000.)))))));
    let c = 1.
        + x2 * (-0.5
            + x2 * (1. / 24.
                + x2 * (-1. / 720.
                    + x2 * (1. / 40_320.
                        + x2 * (-1. / 3_628_800.
                            + x2 * (1. / 479_001_600.
                                + x2 * (-1. / 87_178_291_200.
                                    + x2 / 20_922_789_888_000.)))))));
    match octant & 7 {
        0 => (s, c),
        1 => (c, s),
        2 => (c, -s),
        3 => (s, -c),
        4 => (-s, -c),
        5 => (-c, -s),
        6 => (-c, s),
        _ => (-s, c),
    }
}

/// Point reference accepting either a world `[x, y, z]` vector, an actor ID, or a live SDK `Handle`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum TargetRef {
    Point([f32; 3]),
    Actor(Reference),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Generator {
    NavRing {
        #[serde(default)]
        center: Option<TargetRef>,
        #[serde(default)]
        min_radius: f32,
        max_radius: f32,
        #[serde(default = "default_rings")]
        rings: usize,
        #[serde(default = "default_spokes")]
        spokes: usize,
        #[serde(default = "yes")]
        snap_to_nav: bool,
        #[serde(default)]
        snap_radius: Option<f32>,
        #[serde(default)]
        start_angle_deg: f32,
    },
    NavGrid {
        #[serde(default)]
        center: Option<TargetRef>,
        half_extent: f32,
        #[serde(default = "default_spacing")]
        spacing: f32,
        #[serde(default = "yes")]
        snap_to_nav: bool,
        #[serde(default)]
        snap_radius: Option<f32>,
    },
    Spots {
        #[serde(default)]
        tags: Vec<String>,
        #[serde(default)]
        unclaimed: bool,
        #[serde(default = "yes")]
        include_owned: bool,
        #[serde(default)]
        owner: Option<String>,
        #[serde(default)]
        max_distance: Option<f32>,
        #[serde(default = "yes")]
        require_nav_valid: bool,
    },
    Actors {
        #[serde(default)]
        tag: Option<String>,
        #[serde(default)]
        team: Option<String>,
        #[serde(default = "yes")]
        exclude_self: bool,
        #[serde(default)]
        max_distance: Option<f32>,
        #[serde(default)]
        include_hidden: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum Criterion {
    Reachable {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        from: Option<TargetRef>,
        #[serde(default)]
        max_cost: Option<f32>,
        #[serde(default = "yes")]
        filter: bool,
        #[serde(default)]
        weight: f32,
    },
    PathCost {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        from: Option<TargetRef>,
        #[serde(default)]
        min: Option<f32>,
        #[serde(default)]
        max: Option<f32>,
        #[serde(default)]
        prefer: Option<f32>,
        #[serde(default)]
        filter: bool,
        #[serde(default = "one")]
        weight: f32,
    },
    CoverFrom {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        from: Option<TargetRef>,
        #[serde(default)]
        from_list: Vec<TargetRef>,
        #[serde(default)]
        any: bool,
        #[serde(default)]
        offset: Option<f32>,
        #[serde(default)]
        target_offset: Option<f32>,
        #[serde(default = "full_mask")]
        layer: u32,
        #[serde(default = "full_mask")]
        mask: u32,
        #[serde(default = "yes")]
        terrain: bool,
        #[serde(default)]
        filter: bool,
        #[serde(default = "one")]
        weight: f32,
    },
    LineOfSight {
        #[serde(default)]
        name: Option<String>,
        to: TargetRef,
        #[serde(default = "yes")]
        want: bool,
        #[serde(default)]
        offset: Option<f32>,
        #[serde(default)]
        target_offset: Option<f32>,
        #[serde(default = "full_mask")]
        layer: u32,
        #[serde(default = "full_mask")]
        mask: u32,
        #[serde(default = "yes")]
        terrain: bool,
        #[serde(default)]
        filter: bool,
        #[serde(default = "one")]
        weight: f32,
    },
    Exposure {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        min: Option<f32>,
        #[serde(default)]
        max: Option<f32>,
        #[serde(default)]
        prefer: Option<f32>,
        #[serde(default)]
        offset: Option<f32>,
        #[serde(default)]
        filter: bool,
        #[serde(default = "one")]
        weight: f32,
    },
    Distance {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        to: Option<TargetRef>,
        #[serde(default)]
        min: Option<f32>,
        #[serde(default)]
        max: Option<f32>,
        #[serde(default)]
        prefer: Option<f32>,
        #[serde(default)]
        planar: bool,
        #[serde(default)]
        filter: bool,
        #[serde(default = "one")]
        weight: f32,
    },
    #[serde(alias = "dot")]
    Facing {
        #[serde(default)]
        name: Option<String>,
        /// Target actor whose forward axis is dotted against `(candidate - of)` for flanking.
        #[serde(default)]
        of: Option<Reference>,
        /// Target point or actor to check candidate facing alignment toward.
        #[serde(default)]
        to: Option<TargetRef>,
        /// Explicit world direction vector to dot against `(candidate - origin)`.
        #[serde(default)]
        direction: Option<[f32; 3]>,
        #[serde(default)]
        min: Option<f32>,
        #[serde(default)]
        max: Option<f32>,
        #[serde(default)]
        prefer: Option<f32>,
        #[serde(default = "yes")]
        planar: bool,
        #[serde(default)]
        filter: bool,
        #[serde(default = "one")]
        weight: f32,
    },
    Spacing {
        #[serde(default)]
        name: Option<String>,
        #[serde(default)]
        team: Option<String>,
        #[serde(default)]
        tag: Option<String>,
        #[serde(default)]
        include_claimed_spots: bool,
        #[serde(default)]
        min: Option<f32>,
        #[serde(default)]
        max: Option<f32>,
        #[serde(default)]
        prefer: Option<f32>,
        #[serde(default = "yes")]
        planar: bool,
        #[serde(default)]
        filter: bool,
        #[serde(default = "one")]
        weight: f32,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SpotsQuery {
    #[serde(default, rename = "type")]
    pub kind: Option<String>,
    #[serde(default)]
    pub actor: Option<Reference>,
    #[serde(default)]
    pub origin: Option<[f32; 3]>,
    pub from: Generator,
    #[serde(default)]
    pub criteria: Vec<Criterion>,
    #[serde(default = "default_limit")]
    pub limit: usize,
    #[serde(default = "default_max_candidates")]
    pub max_candidates: usize,
    #[serde(default = "default_nav_profile")]
    pub nav_profile: String,
    #[serde(default = "default_nav_budget")]
    pub nav_budget: usize,
    #[serde(default = "default_eye_height")]
    pub eye_height: f32,
    #[serde(default)]
    pub include_rejected: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CriterionScore {
    pub name: String,
    pub kind: String,
    pub passed: bool,
    pub score: f32,
    pub weighted: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub raw: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocker: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nearest: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScoredCandidate {
    pub rank: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub position: [f32; 3],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub facing: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub claimed: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub available: Option<u32>,
    pub score: f32,
    pub breakdown: Vec<CriterionScore>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RejectedCandidate {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    pub position: [f32; 3],
    pub reason: String,
    pub breakdown: Vec<CriterionScore>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SpotsReport {
    #[serde(rename = "type")]
    pub kind: String,
    pub origin: [f32; 3],
    pub evaluated: usize,
    pub passed: usize,
    pub returned: usize,
    pub expansions: usize,
    pub rays: usize,
    pub budget_exhausted: bool,
    pub candidates: Vec<ScoredCandidate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rejected: Vec<RejectedCandidate>,
}

pub struct SpotsContext<'a> {
    pub world: &'a str,
    pub physics: &'a Physics,
    pub terrain: &'a Terrain,
    pub poses: &'a Map<String, Presentation>,
    pub tags: &'a Map<String, Vec<String>>,
    pub plan: Option<&'a NpcPlan>,
    pub storage: Option<&'a NpcStorage>,
    pub mesh: Option<&'a Mesh>,
    pub generation: &'a dyn Fn(&str) -> Option<u32>,
}

impl<'a> SpotsContext<'a> {
    pub fn from_world(ctx: &'a WorldSpotsContext<'a>) -> Result<Self> {
        let plan = ctx.plan.map(downcast_plan).transpose()?;
        let storage = match ctx.storage {
            Some(s) => Some(
                downcast_storage(s)
                    .ok_or_else(|| "npc: incompatible storage handle".to_string())?,
            ),
            None => None,
        };
        Ok(Self {
            world: ctx.world,
            physics: ctx.physics,
            terrain: ctx.terrain,
            poses: ctx.poses,
            tags: ctx.tags,
            plan,
            storage,
            mesh: ctx.mesh,
            generation: ctx.generation,
        })
    }
    fn resolve_ref(&self, r: &Reference) -> Result<String> {
        match r {
            Reference::Id(id) => {
                if (self.generation)(id).is_none() || !self.poses.contains_key(id) {
                    return Err(format!("spots: actor {id} does not exist or is inactive"));
                }
                Ok(id.clone())
            }
            Reference::Handle(h) => {
                if h.world != self.world || (self.generation)(&h.id) != Some(h.generation) {
                    return Err(format!("stale_reference {}#{}", h.id, h.generation));
                }
                Ok(h.id.clone())
            }
        }
    }
    fn pose(&self, id: &str) -> Option<&Presentation> {
        (self.generation)(id)?;
        if self.physics.pose(id).is_some_and(|p| !p.enabled) {
            return None;
        }
        self.poses.get(id)
    }
    fn actor_forward(&self, id: &str) -> DVec3 {
        let local_fwd = self
            .plan
            .and_then(|p| p.config.agents.get(id))
            .and_then(|a| self.plan?.config.profiles.get(&a.profile))
            .map_or([0., 0., -1.], |p| p.forward);
        let Some(pose) = self.poses.get(id) else {
            return DVec3::NEG_Z;
        };
        if let Some(plane) = self.physics.config().plane {
            let facing = project_plane(plane, vector(local_fwd))
                .try_normalize()
                .unwrap_or(DVec3::X);
            project_plane(plane, rotation(pose) * facing)
                .try_normalize()
                .unwrap_or(DVec3::X)
        } else {
            (rotation(pose) * vector(local_fwd).try_normalize().unwrap_or(DVec3::NEG_Z))
                .try_normalize()
                .unwrap_or(DVec3::NEG_Z)
        }
    }
    fn resolve_target_point(
        &self,
        target: &TargetRef,
        eye_offset: Option<f32>,
    ) -> Result<(DVec3, Option<String>)> {
        match target {
            TargetRef::Point(pt) => {
                if !coordinate(*pt) {
                    return Err("spots: point outside ±100 km".into());
                }
                let mut v = vector(*pt);
                if let Some(dy) = eye_offset {
                    v.y += f64::from(dy);
                }
                Ok((v, None))
            }
            TargetRef::Actor(r) => {
                let id = self.resolve_ref(r)?;
                let pose = self
                    .pose(&id)
                    .ok_or_else(|| format!("spots: actor {id} is inactive or disabled"))?;
                let mut v = if let Some(t) = self.plan.and_then(|p| p.config.targets.get(&id)) {
                    local(pose, t.offset)
                } else {
                    vector(pose.translation)
                };
                if let Some(dy) = eye_offset {
                    v.y += f64::from(dy);
                }
                Ok((v, Some(id)))
            }
        }
    }
}

fn check_weight(w: f32) -> Result<()> {
    if !w.is_finite() || w.abs() > 1000. {
        return Err("criterion weight must be finite within ±1000".into());
    }
    Ok(())
}
fn check_range(min: Option<f32>, max: Option<f32>, prefer: Option<f32>, lo: f32, hi: f32) -> Result<()> {
    for v in [min, max, prefer].into_iter().flatten() {
        if !v.is_finite() || v < lo || v > hi {
            return Err(format!("criterion bound outside {lo}..={hi}"));
        }
    }
    if let (Some(a), Some(b)) = (min, max)
        && a > b
    {
        return Err("criterion min exceeds max".into());
    }
    Ok(())
}

impl SpotsQuery {
    pub fn validate(&self) -> Result<()> {
        if self.kind.as_deref().is_some_and(|k| k != "spots") {
            return Err("spots query expects type 'spots'".into());
        }
        if !(1..=MAX_RETURNED).contains(&self.limit)
            || !(1..=MAX_CANDIDATES).contains(&self.max_candidates)
            || self.criteria.len() > MAX_CRITERIA
            || !(1..=MAX_NAV_BUDGET).contains(&self.nav_budget)
            || !name(&self.nav_profile)
            || !(0.0..=10.).contains(&self.eye_height)
            || self.origin.is_some_and(|p| !coordinate(p))
        {
            return Err(format!(
                "spots: check limit (1–{MAX_RETURNED}), maxCandidates (1–{MAX_CANDIDATES}), criteria (0–{MAX_CRITERIA}), navBudget (1–{MAX_NAV_BUDGET}), eyeHeight (0–10)"
            ));
        }
        match &self.from {
            Generator::NavRing {
                min_radius,
                max_radius,
                rings,
                spokes,
                snap_radius,
                start_angle_deg,
                ..
            } => {
                if !(0.0..=10_000.).contains(min_radius)
                    || !(0.05..=10_000.).contains(max_radius)
                    || *max_radius < *min_radius
                    || !(1..=64).contains(rings)
                    || !(3..=256).contains(spokes)
                    || snap_radius.is_some_and(|r| !(0.05..=256.).contains(&r))
                    || !start_angle_deg.is_finite()
                    || start_angle_deg.abs() > 3600.
                {
                    return Err("spots.from.navRing: invalid radius (0–10000), rings (1–64) or spokes (3–256)".into());
                }
            }
            Generator::NavGrid {
                half_extent,
                spacing,
                snap_radius,
                ..
            } => {
                if !(0.1..=10_000.).contains(half_extent)
                    || !(0.25..=1000.).contains(spacing)
                    || snap_radius.is_some_and(|r| !(0.05..=256.).contains(&r))
                {
                    return Err("spots.from.navGrid: invalid halfExtent (0.1–10000) or spacing (0.25–1000)".into());
                }
            }
            Generator::Spots {
                tags,
                owner,
                max_distance,
                ..
            } => {
                if tags.len() > claims::MAX_SPOT_TAGS
                    || tags.iter().any(|t| !name(t))
                    || owner.as_ref().is_some_and(|o| !name(o))
                    || max_distance.is_some_and(|d| !(0.0..=1_000_000.).contains(&d))
                {
                    return Err("spots.from.spots: invalid tags, owner or maxDistance".into());
                }
            }
            Generator::Actors {
                tag,
                team,
                max_distance,
                ..
            } => {
                if tag.as_ref().is_some_and(|t| !name(t))
                    || team.as_ref().is_some_and(|t| !name(t))
                    || max_distance.is_some_and(|d| !(0.0..=1_000_000.).contains(&d))
                {
                    return Err("spots.from.actors: invalid tag, team or maxDistance".into());
                }
            }
        }
        for (i, c) in self.criteria.iter().enumerate() {
            match c {
                Criterion::Reachable {
                    max_cost, weight, ..
                } => {
                    check_weight(*weight).map_err(|e| format!("criteria[{i}]: {e}"))?;
                    if max_cost.is_some_and(|m| !(0.0..=1_000_000.).contains(&m)) {
                        return Err(format!("criteria[{i}]: maxCost outside 0–1000000"));
                    }
                }
                Criterion::PathCost {
                    min,
                    max,
                    prefer,
                    weight,
                    ..
                } => {
                    check_weight(*weight).map_err(|e| format!("criteria[{i}]: {e}"))?;
                    check_range(*min, *max, *prefer, 0., 1_000_000.)
                        .map_err(|e| format!("criteria[{i}]: {e}"))?;
                }
                Criterion::CoverFrom {
                    from,
                    from_list,
                    offset,
                    target_offset,
                    weight,
                    ..
                } => {
                    check_weight(*weight).map_err(|e| format!("criteria[{i}]: {e}"))?;
                    let total = usize::from(from.is_some()) + from_list.len();
                    if total == 0 || total > MAX_THREATS {
                        return Err(format!(
                            "criteria[{i}]: coverFrom requires 1–{MAX_THREATS} threat targets"
                        ));
                    }
                    if offset.is_some_and(|v| !(-10.0..=20.).contains(&v))
                        || target_offset.is_some_and(|v| !(-10.0..=20.).contains(&v))
                    {
                        return Err(format!("criteria[{i}]: offset outside -10..20"));
                    }
                }
                Criterion::LineOfSight {
                    offset,
                    target_offset,
                    weight,
                    ..
                } => {
                    check_weight(*weight).map_err(|e| format!("criteria[{i}]: {e}"))?;
                    if offset.is_some_and(|v| !(-10.0..=20.).contains(&v))
                        || target_offset.is_some_and(|v| !(-10.0..=20.).contains(&v))
                    {
                        return Err(format!("criteria[{i}]: offset outside -10..20"));
                    }
                }
                Criterion::Exposure {
                    min,
                    max,
                    prefer,
                    offset,
                    weight,
                    ..
                } => {
                    check_weight(*weight).map_err(|e| format!("criteria[{i}]: {e}"))?;
                    check_range(*min, *max, *prefer, 0., 100_000.)
                        .map_err(|e| format!("criteria[{i}]: {e}"))?;
                    if offset.is_some_and(|v| !(-10.0..=20.).contains(&v)) {
                        return Err(format!("criteria[{i}]: offset outside -10..20"));
                    }
                }
                Criterion::Distance {
                    min,
                    max,
                    prefer,
                    weight,
                    ..
                } => {
                    check_weight(*weight).map_err(|e| format!("criteria[{i}]: {e}"))?;
                    check_range(*min, *max, *prefer, 0., 1_000_000.)
                        .map_err(|e| format!("criteria[{i}]: {e}"))?;
                }
                Criterion::Facing {
                    direction,
                    min,
                    max,
                    prefer,
                    weight,
                    ..
                } => {
                    check_weight(*weight).map_err(|e| format!("criteria[{i}]: {e}"))?;
                    check_range(*min, *max, *prefer, -1., 1.)
                        .map_err(|e| format!("criteria[{i}]: {e}"))?;
                    if let Some(dir) = direction
                        && (!dir.iter().all(|x| x.is_finite() && x.abs() <= 1000.)
                            || vector(*dir).length_squared() <= 1e-12)
                    {
                        return Err(format!("criteria[{i}]: facing direction must be nonzero"));
                    }
                }
                Criterion::Spacing {
                    team,
                    tag,
                    min,
                    max,
                    prefer,
                    weight,
                    ..
                } => {
                    check_weight(*weight).map_err(|e| format!("criteria[{i}]: {e}"))?;
                    check_range(*min, *max, *prefer, 0., 1_000_000.)
                        .map_err(|e| format!("criteria[{i}]: {e}"))?;
                    if team.as_ref().is_some_and(|t| !name(t))
                        || tag.as_ref().is_some_and(|t| !name(t))
                    {
                        return Err(format!("criteria[{i}]: invalid spacing team or tag"));
                    }
                }
            }
        }
        Ok(())
    }
}

struct RawCandidate {
    gen_index: usize,
    id: Option<String>,
    owner: Option<String>,
    position: [f32; 3],
    facing: Option<[f32; 3]>,
    tags: Vec<String>,
    claimed: Option<u32>,
    capacity: Option<u32>,
    available: Option<u32>,
}

fn quantize_mm(p: [f32; 3]) -> [i64; 3] {
    [
        (f64::from(p[0]) * 1000.).round() as i64,
        (f64::from(p[1]) * 1000.).round() as i64,
        (f64::from(p[2]) * 1000.).round() as i64,
    ]
}

fn metric_distance(physics: &Physics, a: DVec3, b: DVec3, planar: bool) -> f64 {
    let delta = if let Some(plane) = physics.config().plane {
        project_plane(plane, a - b)
    } else if planar {
        DVec3::new(a.x - b.x, 0., a.z - b.z)
    } else {
        a - b
    };
    delta.length()
}

fn score_range(value: f64, min: Option<f32>, max: Option<f32>, prefer: Option<f32>, scale_fallback: f64) -> f64 {
    if let Some(pref) = prefer {
        let p = f64::from(pref);
        let lo = min.map_or(0., f64::from);
        let hi = max.map_or((p.abs().max(1.)) * 2., f64::from);
        let span = (hi - lo).max(0.001);
        (1. - ((value - p).abs() / span)).clamp(0., 1.)
    } else if let Some(hi) = max {
        let lo = min.map_or(0., f64::from);
        let span = (f64::from(hi) - lo).max(0.001);
        (1. - ((value - lo).max(0.) / span)).clamp(0., 1.)
    } else if let Some(lo) = min {
        let span = f64::from(lo).max(0.001);
        (value / span).clamp(0., 1.)
    } else if scale_fallback > 0. {
        (value / scale_fallback).clamp(0., 1.)
    } else {
        1. / (1. + value.max(0.))
    }
}

pub fn evaluate(ctx: &SpotsContext<'_>, raw: &Value) -> Result<Value> {
    let query: SpotsQuery =
        world::parse_json_value(raw).map_err(|e| format!("spots query: {e}"))?;
    query.validate()?;
    let report = run_query(ctx, &query)?;
    serde_json::to_value(report).map_err(|e| e.to_string())
}

pub fn run_query(ctx: &SpotsContext<'_>, query: &SpotsQuery) -> Result<SpotsReport> {
    query.validate()?;
    let actor_id = query
        .actor
        .as_ref()
        .map(|r| ctx.resolve_ref(r))
        .transpose()?;
    let origin_vec = if let Some(o) = query.origin {
        vector(o)
    } else if let Some(id) = &actor_id {
        let pose = ctx
            .pose(id)
            .ok_or_else(|| format!("spots: actor {id} is inactive or disabled"))?;
        vector(pose.translation)
    } else {
        DVec3::ZERO
    };
    let origin = position(origin_vec);

    // Resolve claimable spots once if needed by generator or spacing criterion.
    let need_spots = matches!(query.from, Generator::Spots { .. })
        || query.criteria.iter().any(|c| {
            matches!(
                c,
                Criterion::Spacing {
                    include_claimed_spots: true,
                    ..
                }
            )
        });
    let resolved_spots = if need_spots {
        if let Some(plan) = ctx.plan {
            let live = |id: &str| ctx.pose(id).is_some();
            if let Some(storage) = ctx.storage {
                storage.resolve_spots(plan, ctx.poses, live, ctx.terrain, ctx.mesh)
            } else {
                let mut out = Map::new();
                for (id, spot) in &plan.spots {
                    out.insert(
                        id.clone(),
                        spot.resolve([0.; 3], ctx.poses, &live, ctx.terrain, ctx.mesh, &[]),
                    );
                }
                out
            }
        } else {
            Map::new()
        }
    } else {
        Map::new()
    };

    // 1. Generate candidates within max_candidates budget.
    let mut raw_candidates = Vec::new();
    match &query.from {
        Generator::NavRing {
            center,
            min_radius,
            max_radius,
            rings,
            spokes,
            snap_to_nav,
            snap_radius,
            start_angle_deg,
        } => {
            let center_vec = match center {
                Some(t) => ctx.resolve_target_point(t, None)?.0,
                None => origin_vec,
            };
            let snap_r = snap_radius.unwrap_or(1.5);
            let mut seen = Set::<[i64; 3]>::new();
            let base_turn = f64::from(*start_angle_deg) / 360.;
            'outer: for r_idx in 0..*rings {
                let radius = if *rings == 1 {
                    f64::from(*max_radius)
                } else {
                    f64::from(*min_radius)
                        + (f64::from(*max_radius) - f64::from(*min_radius))
                            * (r_idx as f64 / (*rings - 1) as f64)
                };
                for s_idx in 0..*spokes {
                    if raw_candidates.len() >= query.max_candidates {
                        break 'outer;
                    }
                    let turn = base_turn + (s_idx as f64 / *spokes as f64);
                    let (sin_a, cos_a) = sin_cos_turn(turn);
                    let mut pt = [
                        (center_vec.x + radius * cos_a) as f32,
                        center_vec.y as f32,
                        (center_vec.z + radius * sin_a) as f32,
                    ];
                    if *snap_to_nav {
                        if let Some(mesh) = ctx.mesh {
                            let Some(snapped) = mesh.snap(&query.nav_profile, pt, snap_r)? else {
                                continue;
                            };
                            pt = snapped;
                        } else if ctx.terrain.form != Landform::Void
                            && ctx.physics.config().plane.is_none()
                        {
                            pt[1] = ctx.terrain.height(pt[0], pt[2]);
                        }
                    }
                    pt = pt.map(zero);
                    if !coordinate(pt) || !seen.insert(quantize_mm(pt)) {
                        continue;
                    }
                    let idx = raw_candidates.len();
                    raw_candidates.push(RawCandidate {
                        gen_index: idx,
                        id: None,
                        owner: None,
                        position: pt,
                        facing: None,
                        tags: vec![],
                        claimed: None,
                        capacity: None,
                        available: None,
                    });
                }
            }
        }
        Generator::NavGrid {
            center,
            half_extent,
            spacing,
            snap_to_nav,
            snap_radius,
        } => {
            let center_vec = match center {
                Some(t) => ctx.resolve_target_point(t, None)?.0,
                None => origin_vec,
            };
            let snap_r = snap_radius.unwrap_or(1.5);
            let steps = (*half_extent / *spacing).floor() as i32;
            let max_probes = query.max_candidates.saturating_mul(16).max(65_536);
            let mut probes = 0usize;
            let mut seen = Set::<[i64; 3]>::new();
            'grid: for gz in -steps..=steps {
                for gx in -steps..=steps {
                    if raw_candidates.len() >= query.max_candidates || probes >= max_probes {
                        break 'grid;
                    }
                    probes += 1;
                    let mut pt = [
                        (center_vec.x + f64::from(gx) * f64::from(*spacing)) as f32,
                        center_vec.y as f32,
                        (center_vec.z + f64::from(gz) * f64::from(*spacing)) as f32,
                    ];
                    if *snap_to_nav {
                        if let Some(mesh) = ctx.mesh {
                            let Some(snapped) = mesh.snap(&query.nav_profile, pt, snap_r)? else {
                                continue;
                            };
                            pt = snapped;
                        } else if ctx.terrain.form != Landform::Void
                            && ctx.physics.config().plane.is_none()
                        {
                            pt[1] = ctx.terrain.height(pt[0], pt[2]);
                        }
                    }
                    pt = pt.map(zero);
                    if !coordinate(pt) || !seen.insert(quantize_mm(pt)) {
                        continue;
                    }
                    let idx = raw_candidates.len();
                    raw_candidates.push(RawCandidate {
                        gen_index: idx,
                        id: None,
                        owner: None,
                        position: pt,
                        facing: None,
                        tags: vec![],
                        claimed: None,
                        capacity: None,
                        available: None,
                    });
                }
            }
        }
        Generator::Spots {
            tags,
            unclaimed,
            include_owned,
            owner,
            max_distance,
            require_nav_valid,
        } => {
            for spot in resolved_spots.values() {
                if raw_candidates.len() >= query.max_candidates {
                    break;
                }
                if !spot.active {
                    continue;
                }
                if *require_nav_valid && !spot.nav_valid {
                    continue;
                }
                if let Some(want_owner) = owner
                    && spot.owner.as_deref() != Some(want_owner.as_str())
                {
                    continue;
                }
                if !tags.iter().all(|t| spot.tags.iter().any(|x| x == t)) {
                    continue;
                }
                if *unclaimed {
                    let owned_by_self = *include_owned
                        && actor_id
                            .as_deref()
                            .is_some_and(|me| spot.holders.iter().any(|c| c.holder.id == me));
                    if spot.available == 0 && !owned_by_self {
                        continue;
                    }
                }
                if let Some(max_d) = max_distance
                    && metric_distance(ctx.physics, vector(spot.position), origin_vec, false)
                        > f64::from(*max_d)
                {
                    continue;
                }
                let idx = raw_candidates.len();
                raw_candidates.push(RawCandidate {
                    gen_index: idx,
                    id: Some(spot.id.clone()),
                    owner: spot.owner.clone(),
                    position: spot.position,
                    facing: Some(spot.facing),
                    tags: spot.tags.clone(),
                    claimed: Some(spot.claimed),
                    capacity: Some(spot.capacity),
                    available: Some(spot.available),
                });
            }
        }
        Generator::Actors {
            tag,
            team,
            exclude_self,
            max_distance,
            include_hidden,
        } => {
            for id in ctx.poses.keys() {
                if raw_candidates.len() >= query.max_candidates {
                    break;
                }
                if *exclude_self && actor_id.as_deref() == Some(id.as_str()) {
                    continue;
                }
                let Some(pose) = ctx.pose(id) else {
                    continue;
                };
                if !*include_hidden && (!pose.visible || pose.opacity <= 0.) {
                    continue;
                }
                if let Some(want_tag) = tag
                    && !ctx
                        .tags
                        .get(id)
                        .is_some_and(|list| list.iter().any(|x| x == want_tag))
                {
                    continue;
                }
                if let Some(want_team) = team {
                    let actor_team = ctx
                        .plan
                        .and_then(|p| p.config.agents.get(id))
                        .and_then(|a| a.team.as_deref());
                    if actor_team != Some(want_team.as_str()) {
                        continue;
                    }
                }
                if let Some(max_d) = max_distance
                    && metric_distance(ctx.physics, vector(pose.translation), origin_vec, false)
                        > f64::from(*max_d)
                {
                    continue;
                }
                let idx = raw_candidates.len();
                let fwd = position(ctx.actor_forward(id));
                raw_candidates.push(RawCandidate {
                    gen_index: idx,
                    id: Some(id.clone()),
                    owner: None,
                    position: pose.translation,
                    facing: Some(fwd),
                    tags: ctx.tags.get(id).cloned().unwrap_or_default(),
                    claimed: None,
                    capacity: None,
                    available: None,
                });
            }
        }
    }

    // 2. Lazily build shared nav probe & physics QueryIndex across all candidates.
    let mut query_index: Option<QueryIndex<'_>> = None;
    let mut nav_probes: Map<String, NavProbe<'_>> = Map::new();
    let mut nav_expansions = 0usize;
    let mut rays_used = 0usize;
    let mut budget_exhausted = false;

    // Pre-resolve criterion targets once before iterating candidates.
    enum ResolvedCrit {
        Reachable {
            name: String,
            probe_key: String,
            max_cost: Option<f32>,
            filter: bool,
            weight: f32,
        },
        PathCost {
            name: String,
            probe_key: String,
            min: Option<f32>,
            max: Option<f32>,
            prefer: Option<f32>,
            filter: bool,
            weight: f32,
        },
        CoverFrom {
            name: String,
            threats: Vec<(DVec3, Option<String>)>,
            any: bool,
            offset: f32,
            layer: u32,
            mask: u32,
            terrain: bool,
            filter: bool,
            weight: f32,
        },
        LineOfSight {
            name: String,
            target: (DVec3, Option<String>),
            want: bool,
            offset: f32,
            layer: u32,
            mask: u32,
            terrain: bool,
            filter: bool,
            weight: f32,
        },
        Exposure {
            name: String,
            min: Option<f32>,
            max: Option<f32>,
            prefer: Option<f32>,
            offset: f32,
            filter: bool,
            weight: f32,
        },
        Distance {
            name: String,
            target: DVec3,
            min: Option<f32>,
            max: Option<f32>,
            prefer: Option<f32>,
            planar: bool,
            filter: bool,
            weight: f32,
        },
        Facing {
            name: String,
            mode: FacingMode,
            min: Option<f32>,
            max: Option<f32>,
            prefer: Option<f32>,
            planar: bool,
            filter: bool,
            weight: f32,
        },
        Spacing {
            name: String,
            peers: Vec<(String, DVec3)>,
            min: Option<f32>,
            max: Option<f32>,
            prefer: Option<f32>,
            planar: bool,
            filter: bool,
            weight: f32,
        },
    }
    enum FacingMode {
        FlankOf { pos: DVec3, forward: DVec3 },
        CandidateToward { target: DVec3 },
        Direction { dir: DVec3 },
    }

    let mut prepared = Vec::with_capacity(query.criteria.len());
    for (idx, crit) in query.criteria.iter().enumerate() {
        match crit {
            Criterion::Reachable {
                name,
                from,
                max_cost,
                filter,
                weight,
            } => {
                let mesh = ctx
                    .mesh
                    .ok_or("spots: reachable criterion requires play.navigation")?;
                let (probe_key, start_actor, start_pt) = match from {
                    Some(TargetRef::Actor(r)) => {
                        let id = ctx.resolve_ref(r)?;
                        (format!("actor:{id}"), Some(id), None)
                    }
                    Some(TargetRef::Point(pt)) => {
                        if !coordinate(*pt) {
                            return Err("spots: reachable.from outside ±100 km".into());
                        }
                        let q = quantize_mm(*pt);
                        (format!("pt:{},{},{}", q[0], q[1], q[2]), None, Some(*pt))
                    }
                    None => {
                        if let Some(id) = &actor_id {
                            (format!("actor:{id}"), Some(id.clone()), query.origin)
                        } else {
                            let q = quantize_mm(origin);
                            (format!("pt:{},{},{}", q[0], q[1], q[2]), None, Some(origin))
                        }
                    }
                };
                if !nav_probes.contains_key(&probe_key) {
                    let probe = NavProbe::new(
                        mesh,
                        ctx.terrain,
                        ctx.physics,
                        &query.nav_profile,
                        start_actor.as_deref(),
                        start_pt,
                    )?;
                    nav_probes.insert(probe_key.clone(), probe);
                }
                prepared.push(ResolvedCrit::Reachable {
                    name: name.clone().unwrap_or_else(|| "reachable".into()),
                    probe_key,
                    max_cost: *max_cost,
                    filter: *filter,
                    weight: *weight,
                });
            }
            Criterion::PathCost {
                name,
                from,
                min,
                max,
                prefer,
                filter,
                weight,
            } => {
                let mesh = ctx
                    .mesh
                    .ok_or("spots: pathCost criterion requires play.navigation")?;
                let (probe_key, start_actor, start_pt) = match from {
                    Some(TargetRef::Actor(r)) => {
                        let id = ctx.resolve_ref(r)?;
                        (format!("actor:{id}"), Some(id), None)
                    }
                    Some(TargetRef::Point(pt)) => {
                        if !coordinate(*pt) {
                            return Err("spots: pathCost.from outside ±100 km".into());
                        }
                        let q = quantize_mm(*pt);
                        (format!("pt:{},{},{}", q[0], q[1], q[2]), None, Some(*pt))
                    }
                    None => {
                        if let Some(id) = &actor_id {
                            (format!("actor:{id}"), Some(id.clone()), query.origin)
                        } else {
                            let q = quantize_mm(origin);
                            (format!("pt:{},{},{}", q[0], q[1], q[2]), None, Some(origin))
                        }
                    }
                };
                if !nav_probes.contains_key(&probe_key) {
                    let probe = NavProbe::new(
                        mesh,
                        ctx.terrain,
                        ctx.physics,
                        &query.nav_profile,
                        start_actor.as_deref(),
                        start_pt,
                    )?;
                    nav_probes.insert(probe_key.clone(), probe);
                }
                prepared.push(ResolvedCrit::PathCost {
                    name: name.clone().unwrap_or_else(|| "pathCost".into()),
                    probe_key,
                    min: *min,
                    max: *max,
                    prefer: *prefer,
                    filter: *filter,
                    weight: *weight,
                });
            }
            Criterion::CoverFrom {
                name,
                from,
                from_list,
                any,
                offset,
                target_offset,
                layer,
                mask,
                terrain,
                filter,
                weight,
            } => {
                let mut threats = Vec::new();
                if let Some(f) = from {
                    threats.push(ctx.resolve_target_point(f, *target_offset)?);
                }
                for f in from_list {
                    threats.push(ctx.resolve_target_point(f, *target_offset)?);
                }
                prepared.push(ResolvedCrit::CoverFrom {
                    name: name.clone().unwrap_or_else(|| "coverFrom".into()),
                    threats,
                    any: *any,
                    offset: offset.unwrap_or(query.eye_height),
                    layer: *layer,
                    mask: *mask,
                    terrain: *terrain,
                    filter: *filter,
                    weight: *weight,
                });
            }
            Criterion::LineOfSight {
                name,
                to,
                want,
                offset,
                target_offset,
                layer,
                mask,
                terrain,
                filter,
                weight,
            } => {
                let target = ctx.resolve_target_point(to, *target_offset)?;
                prepared.push(ResolvedCrit::LineOfSight {
                    name: name.clone().unwrap_or_else(|| "lineOfSight".into()),
                    target,
                    want: *want,
                    offset: offset.unwrap_or(query.eye_height),
                    layer: *layer,
                    mask: *mask,
                    terrain: *terrain,
                    filter: *filter,
                    weight: *weight,
                });
            }
            Criterion::Exposure {
                name,
                min,
                max,
                prefer,
                offset,
                filter,
                weight,
            } => {
                prepared.push(ResolvedCrit::Exposure {
                    name: name.clone().unwrap_or_else(|| "exposure".into()),
                    min: *min,
                    max: *max,
                    prefer: *prefer,
                    offset: offset.unwrap_or(query.eye_height),
                    filter: *filter,
                    weight: *weight,
                });
            }
            Criterion::Distance {
                name,
                to,
                min,
                max,
                prefer,
                planar,
                filter,
                weight,
            } => {
                let target = match to {
                    Some(t) => ctx.resolve_target_point(t, None)?.0,
                    None => origin_vec,
                };
                prepared.push(ResolvedCrit::Distance {
                    name: name.clone().unwrap_or_else(|| "distance".into()),
                    target,
                    min: *min,
                    max: *max,
                    prefer: *prefer,
                    planar: *planar,
                    filter: *filter,
                    weight: *weight,
                });
            }
            Criterion::Facing {
                name,
                of,
                to,
                direction,
                min,
                max,
                prefer,
                planar,
                filter,
                weight,
            } => {
                let mode = if let Some(r) = of {
                    let id = ctx.resolve_ref(r)?;
                    let pose = ctx
                        .pose(&id)
                        .ok_or_else(|| format!("criteria[{idx}]: actor {id} inactive"))?;
                    FacingMode::FlankOf {
                        pos: vector(pose.translation),
                        forward: ctx.actor_forward(&id),
                    }
                } else if let Some(t) = to {
                    FacingMode::CandidateToward {
                        target: ctx.resolve_target_point(t, None)?.0,
                    }
                } else if let Some(dir) = direction {
                    FacingMode::Direction {
                        dir: vector(*dir).normalize(),
                    }
                } else if let Some(id) = &actor_id {
                    FacingMode::Direction {
                        dir: ctx.actor_forward(id),
                    }
                } else {
                    FacingMode::Direction { dir: DVec3::NEG_Z }
                };
                prepared.push(ResolvedCrit::Facing {
                    name: name.clone().unwrap_or_else(|| "facing".into()),
                    mode,
                    min: *min,
                    max: *max,
                    prefer: *prefer,
                    planar: *planar,
                    filter: *filter,
                    weight: *weight,
                });
            }
            Criterion::Spacing {
                name,
                team,
                tag,
                include_claimed_spots,
                min,
                max,
                prefer,
                planar,
                filter,
                weight,
            } => {
                let effective_team = team.clone().or_else(|| {
                    if tag.is_some() {
                        None
                    } else {
                        actor_id
                            .as_deref()
                            .and_then(|id| ctx.plan?.config.agents.get(id))
                            .and_then(|a| a.team.clone())
                    }
                });
                let mut peers = Vec::new();
                for id in ctx.poses.keys() {
                    if actor_id.as_deref() == Some(id.as_str()) {
                        continue;
                    }
                    let Some(pose) = ctx.pose(id) else {
                        continue;
                    };
                    if let Some(want_team) = &effective_team {
                        let actor_team = ctx
                            .plan
                            .and_then(|p| p.config.agents.get(id))
                            .and_then(|a| a.team.as_deref());
                        if actor_team != Some(want_team.as_str()) {
                            continue;
                        }
                    }
                    if let Some(want_tag) = tag
                        && !ctx
                            .tags
                            .get(id)
                            .is_some_and(|list| list.iter().any(|x| x == want_tag))
                    {
                        continue;
                    }
                    peers.push((id.clone(), vector(pose.translation)));
                }
                if *include_claimed_spots {
                    for spot in resolved_spots.values() {
                        if !spot.active {
                            continue;
                        }
                        if spot
                            .holders
                            .iter()
                            .any(|c| actor_id.as_deref() != Some(c.holder.id.as_str()))
                        {
                            peers.push((format!("spot:{}", spot.id), vector(spot.position)));
                        }
                    }
                }
                prepared.push(ResolvedCrit::Spacing {
                    name: name.clone().unwrap_or_else(|| "spacing".into()),
                    peers,
                    min: *min,
                    max: *max,
                    prefer: *prefer,
                    planar: *planar,
                    filter: *filter,
                    weight: *weight,
                });
            }
        }
    }

    // 3. Score and filter each candidate deterministically.
    let evaluated = raw_candidates.len();
    let mut passing: Vec<(usize, ScoredCandidate)> = Vec::new();
    let mut rejected = Vec::new();
    let live_fn = |id: &str| ctx.pose(id).is_some();

    for cand in raw_candidates {
        let cand_vec = vector(cand.position);
        let mut total_score = 0.0f64;
        let mut breakdown = Vec::with_capacity(prepared.len());
        let mut failed_reason: Option<String> = None;
        // Cache navmesh path cost per probe key for this candidate.
        let mut nav_cache: Map<&str, Option<f32>> = Map::new();

        for crit in &prepared {
            match crit {
                ResolvedCrit::Reachable {
                    name,
                    probe_key,
                    max_cost,
                    filter,
                    weight,
                } => {
                    let cost = if let Some(&cached) = nav_cache.get(probe_key.as_str()) {
                        cached
                    } else {
                        let remaining = query.nav_budget.saturating_sub(nav_expansions);
                        let (c, exp, hit_limit) =
                            nav_probes[probe_key].path_cost(cand.position, remaining)?;
                        nav_expansions += exp;
                        if hit_limit {
                            budget_exhausted = true;
                        }
                        nav_cache.insert(probe_key.as_str(), c);
                        c
                    };
                    let passed = cost.is_some_and(|c| max_cost.is_none_or(|m| c <= m));
                    let score = if passed { 1.0 } else { 0.0 };
                    let weighted = score * f64::from(*weight);
                    total_score += weighted;
                    breakdown.push(CriterionScore {
                        name: name.clone(),
                        kind: "reachable".into(),
                        passed,
                        score: zero(score as f32),
                        weighted: zero(weighted as f32),
                        raw: cost.map(zero),
                        blocker: None,
                        nearest: None,
                    });
                    if *filter && !passed {
                        failed_reason = Some(format!("filter:{name}"));
                        break;
                    }
                }
                ResolvedCrit::PathCost {
                    name,
                    probe_key,
                    min,
                    max,
                    prefer,
                    filter,
                    weight,
                } => {
                    let cost = if let Some(&cached) = nav_cache.get(probe_key.as_str()) {
                        cached
                    } else {
                        let remaining = query.nav_budget.saturating_sub(nav_expansions);
                        let (c, exp, hit_limit) =
                            nav_probes[probe_key].path_cost(cand.position, remaining)?;
                        nav_expansions += exp;
                        if hit_limit {
                            budget_exhausted = true;
                        }
                        nav_cache.insert(probe_key.as_str(), c);
                        c
                    };
                    let (passed, score) = match cost {
                        None => (false, 0.0),
                        Some(c) => {
                            let ok = min.is_none_or(|lo| c >= lo) && max.is_none_or(|hi| c <= hi);
                            let s = score_range(f64::from(c), *min, *max, *prefer, 0.);
                            (ok, s)
                        }
                    };
                    let weighted = score * f64::from(*weight);
                    total_score += weighted;
                    breakdown.push(CriterionScore {
                        name: name.clone(),
                        kind: "pathCost".into(),
                        passed,
                        score: zero(score as f32),
                        weighted: zero(weighted as f32),
                        raw: cost.map(zero),
                        blocker: None,
                        nearest: None,
                    });
                    if *filter && !passed {
                        failed_reason = Some(format!("filter:{name}"));
                        break;
                    }
                }
                ResolvedCrit::CoverFrom {
                    name,
                    threats,
                    any,
                    offset,
                    layer,
                    mask,
                    terrain,
                    filter,
                    weight,
                } => {
                    let eye = DVec3::new(
                        cand_vec.x,
                        cand_vec.y + f64::from(*offset),
                        cand_vec.z,
                    );
                    let mut covered = 0usize;
                    let mut first_blocker = None;
                    for (threat_pt, threat_id) in threats {
                        if rays_used >= MAX_RAYS {
                            budget_exhausted = true;
                            break;
                        }
                        rays_used += 1;
                        let hit = perception::ray_blocker(
                            ctx.physics,
                            ctx.terrain,
                            &mut query_index,
                            eye,
                            *threat_pt,
                            actor_id.as_deref(),
                            threat_id.as_deref(),
                            *layer,
                            *mask,
                            *terrain,
                        )?;
                        if let Some(b) = hit {
                            covered += 1;
                            if first_blocker.is_none() {
                                first_blocker = Some(b);
                            }
                        }
                    }
                    let total = threats.len().max(1);
                    let passed = if *any { covered > 0 } else { covered == total };
                    let score = covered as f64 / total as f64;
                    let weighted = score * f64::from(*weight);
                    total_score += weighted;
                    breakdown.push(CriterionScore {
                        name: name.clone(),
                        kind: "coverFrom".into(),
                        passed,
                        score: zero(score as f32),
                        weighted: zero(weighted as f32),
                        raw: Some(zero(score as f32)),
                        blocker: first_blocker,
                        nearest: None,
                    });
                    if *filter && !passed {
                        failed_reason = Some(format!("filter:{name}"));
                        break;
                    }
                }
                ResolvedCrit::LineOfSight {
                    name,
                    target: (target_pt, target_id),
                    want,
                    offset,
                    layer,
                    mask,
                    terrain,
                    filter,
                    weight,
                } => {
                    let eye = DVec3::new(
                        cand_vec.x,
                        cand_vec.y + f64::from(*offset),
                        cand_vec.z,
                    );
                    let blocker = if rays_used >= MAX_RAYS {
                        budget_exhausted = true;
                        Some("rayBudget".into())
                    } else {
                        rays_used += 1;
                        perception::ray_blocker(
                            ctx.physics,
                            ctx.terrain,
                            &mut query_index,
                            eye,
                            *target_pt,
                            actor_id.as_deref(),
                            target_id.as_deref(),
                            *layer,
                            *mask,
                            *terrain,
                        )?
                    };
                    let clear = blocker.is_none();
                    let passed = clear == *want;
                    let score = if passed { 1.0 } else { 0.0 };
                    let weighted = score * f64::from(*weight);
                    total_score += weighted;
                    breakdown.push(CriterionScore {
                        name: name.clone(),
                        kind: "lineOfSight".into(),
                        passed,
                        score: zero(score as f32),
                        weighted: zero(weighted as f32),
                        raw: Some(if clear { 1. } else { 0. }),
                        blocker,
                        nearest: None,
                    });
                    if *filter && !passed {
                        failed_reason = Some(format!("filter:{name}"));
                        break;
                    }
                }
                ResolvedCrit::Exposure {
                    name,
                    min,
                    max,
                    prefer,
                    offset,
                    filter,
                    weight,
                } => {
                    let sample = DVec3::new(
                        cand_vec.x,
                        cand_vec.y + f64::from(*offset),
                        cand_vec.z,
                    );
                    let (exp, hit_limit) = perception::point_exposure(
                        ctx.plan.map(|p| &p.config),
                        ctx.storage.map_or([0.; 3], |s| s.moved),
                        ctx.poses,
                        &live_fn,
                        ctx.physics,
                        ctx.terrain,
                        &mut query_index,
                        actor_id.as_deref(),
                        sample,
                        &mut rays_used,
                        MAX_RAYS,
                    )?;
                    if hit_limit {
                        budget_exhausted = true;
                    }
                    let passed = min.is_none_or(|lo| exp >= lo) && max.is_none_or(|hi| exp <= hi);
                    let score = score_range(f64::from(exp), *min, *max, *prefer, 64.);
                    let weighted = score * f64::from(*weight);
                    total_score += weighted;
                    breakdown.push(CriterionScore {
                        name: name.clone(),
                        kind: "exposure".into(),
                        passed,
                        score: zero(score as f32),
                        weighted: zero(weighted as f32),
                        raw: Some(exp),
                        blocker: None,
                        nearest: None,
                    });
                    if *filter && !passed {
                        failed_reason = Some(format!("filter:{name}"));
                        break;
                    }
                }
                ResolvedCrit::Distance {
                    name,
                    target,
                    min,
                    max,
                    prefer,
                    planar,
                    filter,
                    weight,
                } => {
                    let d = metric_distance(ctx.physics, cand_vec, *target, *planar);
                    let d32 = zero(d as f32);
                    let passed = min.is_none_or(|lo| d32 >= lo) && max.is_none_or(|hi| d32 <= hi);
                    let score = score_range(d, *min, *max, *prefer, 0.);
                    let weighted = score * f64::from(*weight);
                    total_score += weighted;
                    breakdown.push(CriterionScore {
                        name: name.clone(),
                        kind: "distance".into(),
                        passed,
                        score: zero(score as f32),
                        weighted: zero(weighted as f32),
                        raw: Some(d32),
                        blocker: None,
                        nearest: None,
                    });
                    if *filter && !passed {
                        failed_reason = Some(format!("filter:{name}"));
                        break;
                    }
                }
                ResolvedCrit::Facing {
                    name,
                    mode,
                    min,
                    max,
                    prefer,
                    planar,
                    filter,
                    weight,
                } => {
                    let flatten = |v: DVec3| {
                        if let Some(plane) = ctx.physics.config().plane {
                            project_plane(plane, v)
                        } else if *planar {
                            DVec3::new(v.x, 0., v.z)
                        } else {
                            v
                        }
                    };
                    let dot = match mode {
                        FacingMode::FlankOf { pos, forward } => {
                            let a = flatten(*forward).try_normalize();
                            let b = flatten(cand_vec - *pos).try_normalize();
                            a.zip(b).map_or(0., |(u, v)| u.dot(v).clamp(-1., 1.))
                        }
                        FacingMode::CandidateToward { target } => {
                            let cand_fwd = cand
                                .facing
                                .map(vector)
                                .unwrap_or_else(|| cand_vec - origin_vec);
                            let a = flatten(cand_fwd).try_normalize();
                            let b = flatten(*target - cand_vec).try_normalize();
                            a.zip(b).map_or(0., |(u, v)| u.dot(v).clamp(-1., 1.))
                        }
                        FacingMode::Direction { dir } => {
                            let a = flatten(*dir).try_normalize();
                            let b = flatten(cand_vec - origin_vec).try_normalize();
                            a.zip(b).map_or(0., |(u, v)| u.dot(v).clamp(-1., 1.))
                        }
                    };
                    let dot32 = zero(dot as f32);
                    let passed =
                        min.is_none_or(|lo| dot32 >= lo) && max.is_none_or(|hi| dot32 <= hi);
                    let score = if let Some(pref) = prefer {
                        (1. - (dot - f64::from(*pref)).abs() * 0.5).clamp(0., 1.)
                    } else {
                        ((dot + 1.) * 0.5).clamp(0., 1.)
                    };
                    let weighted = score * f64::from(*weight);
                    total_score += weighted;
                    breakdown.push(CriterionScore {
                        name: name.clone(),
                        kind: "facing".into(),
                        passed,
                        score: zero(score as f32),
                        weighted: zero(weighted as f32),
                        raw: Some(dot32),
                        blocker: None,
                        nearest: None,
                    });
                    if *filter && !passed {
                        failed_reason = Some(format!("filter:{name}"));
                        break;
                    }
                }
                ResolvedCrit::Spacing {
                    name,
                    peers,
                    min,
                    max,
                    prefer,
                    planar,
                    filter,
                    weight,
                } => {
                    let mut best_peer: Option<(f64, &str)> = None;
                    for (peer_id, peer_pos) in peers {
                        if cand.id.as_deref() == Some(peer_id.as_str()) {
                            continue;
                        }
                        if cand
                            .id
                            .as_deref()
                            .is_some_and(|cid| peer_id.strip_prefix("spot:") == Some(cid))
                        {
                            continue;
                        }
                        let d = metric_distance(ctx.physics, cand_vec, *peer_pos, *planar);
                        if best_peer.is_none_or(|(bd, bn)| {
                            d < bd || (d == bd && peer_id.as_str() < bn)
                        }) {
                            best_peer = Some((d, peer_id.as_str()));
                        }
                    }
                    let (passed, score, raw, nearest) = match best_peer {
                        None => (true, 1.0, None, None),
                        Some((d, pid)) => {
                            let d32 = zero(d as f32);
                            let ok =
                                min.is_none_or(|lo| d32 >= lo) && max.is_none_or(|hi| d32 <= hi);
                            let s = if let Some(pref) = prefer {
                                let p = f64::from(*pref).max(0.001);
                                if let Some(hi) = max {
                                    let lo = min.map_or(0., f64::from);
                                    let span = (f64::from(*hi) - lo).max(0.001);
                                    (1. - ((d - p).abs() / span)).clamp(0., 1.)
                                } else {
                                    (d / p).clamp(0., 1.)
                                }
                            } else if let Some(lo) = min {
                                (d / f64::from(*lo).max(0.001)).clamp(0., 1.)
                            } else {
                                (d / 10.).clamp(0., 1.)
                            };
                            (ok, s, Some(d32), Some(pid.to_owned()))
                        }
                    };
                    let weighted = score * f64::from(*weight);
                    total_score += weighted;
                    breakdown.push(CriterionScore {
                        name: name.clone(),
                        kind: "spacing".into(),
                        passed,
                        score: zero(score as f32),
                        weighted: zero(weighted as f32),
                        raw,
                        blocker: None,
                        nearest,
                    });
                    if *filter && !passed {
                        failed_reason = Some(format!("filter:{name}"));
                        break;
                    }
                }
            }
        }

        if let Some(reason) = failed_reason {
            if query.include_rejected {
                rejected.push(RejectedCandidate {
                    id: cand.id,
                    position: cand.position,
                    reason,
                    breakdown,
                });
            }
        } else {
            passing.push((
                cand.gen_index,
                ScoredCandidate {
                    rank: 0,
                    id: cand.id,
                    owner: cand.owner,
                    position: cand.position,
                    facing: cand.facing,
                    tags: cand.tags,
                    claimed: cand.claimed,
                    capacity: cand.capacity,
                    available: cand.available,
                    score: zero(total_score as f32),
                    breakdown,
                },
            ));
        }
    }

    // 4. Deterministic total ordering:
    //    score desc -> stable ID asc (Some before None) -> quantized XYZ asc -> generator index asc.
    passing.sort_by(|(idx_a, a), (idx_b, b)| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| match (&a.id, &b.id) {
                (Some(x), Some(y)) => x.cmp(y),
                (Some(_), None) => std::cmp::Ordering::Less,
                (None, Some(_)) => std::cmp::Ordering::Greater,
                (None, None) => std::cmp::Ordering::Equal,
            })
            .then_with(|| quantize_mm(a.position).cmp(&quantize_mm(b.position)))
            .then_with(|| idx_a.cmp(idx_b))
    });

    let passed = passing.len();
    let candidates: Vec<ScoredCandidate> = passing
        .into_iter()
        .take(query.limit)
        .enumerate()
        .map(|(rank, (_, mut c))| {
            c.rank = rank;
            c
        })
        .collect();
    let returned = candidates.len();

    Ok(SpotsReport {
        kind: "spots".into(),
        origin,
        evaluated,
        passed,
        returned,
        expansions: nav_expansions,
        rays: rays_used,
        budget_exhausted,
        candidates,
        rejected,
    })
}

/// Evaluate a scored-point `spots` query offline against an authored `Project`
/// without advancing or starting a simulation run.
pub fn evaluate_project(p: &Project, query: &Value) -> Result<Value> {
    let terrain = p.game.terrain();
    let phys_cfg = p
        .game
        .play
        .as_ref()
        .map_or_else(world::PhysicsConfig::default, |h| h.physics.clone());
    let mut physics = Physics::with_body_limit(phys_cfg, p.budgets().world.bodies)?;
    let mut poses = Map::new();
    let mut tags = Map::new();
    for e in &p.scene.entities {
        let c = &e.components;
        if c.driver.is_none() && c.body.is_none() && c.plugin_data.is_empty() {
            continue;
        }
        let mut t = c.transform.translation;
        t[1] += terrain.height(t[0], t[2]);
        let rot = glam::Quat::from_array(c.transform.rotation)
            .normalize()
            .to_array();
        if let Some(b) = &c.body {
            physics.insert(&e.id, b, t, rot)?;
        }
        let hidden = c.driver.as_ref().is_some_and(|d| d.hidden);
        poses.insert(
            e.id.clone(),
            Presentation {
                translation: t,
                rotation: rot,
                scale: c.transform.scale,
                visible: !hidden && c.visual.as_ref().is_none_or(|v| v.visible),
                ..Default::default()
            },
        );
        tags.insert(e.id.clone(), e.tags.clone());
    }
    if let Some(host) = p.game.play.as_ref()
        && host.cell_solids != world::levels::window::Solids::default()
    {
        #[derive(Deserialize)]
        struct CellPlacement {
            at: [f32; 3],
            rotation: [f32; 4],
            body: world::Body,
        }
        #[derive(Deserialize)]
        struct CellSolidsView {
            nearby: Map<String, CellPlacement>,
        }
        let view: CellSolidsView = serde_json::from_value(
            serde_json::to_value(&host.cell_solids).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        for (id, item) in &view.nearby {
            physics.insert(id, &item.body, item.at, item.rotation)?;
        }
    }
    let mesh = match p.game.play.as_ref().and_then(|h| h.navigation.as_ref()) {
        Some(cfg) => Some(Mesh::bake(cfg, terrain, p.game.environment.water_y, &physics)?),
        None => None,
    };
    let plan = NpcPlan::from_project(p);
    let generation = |id: &str| poses.contains_key(id).then_some(1u32);
    let ctx = SpotsContext {
        world: &p.game.id,
        physics: &physics,
        terrain,
        poses: &poses,
        tags: &tags,
        plan: plan.as_ref(),
        storage: None,
        mesh: mesh.as_ref(),
        generation: &generation,
    };
    evaluate(&ctx, query)
}
