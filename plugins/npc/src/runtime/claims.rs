//! Entity-owned claimable spots and dynamic anchor-relative 3D navmesh squad
//! formation slots. Spots can attach directly to any entity (inheriting its
//! live or static world transform hierarchy) or be declared under
//! `play.npc.spots`. Claims use generation-safe handles, bounded leases,
//! auto-release on actor retirement, and deterministic priority/ID tie-breaking.
use super::*;
use world::npc::Spot as RawSpot;

pub const MAX_SPOTS: usize = 65_536;
pub const MAX_SPOT_TAGS: usize = 128;
pub const MAX_SPOT_CAPACITY: u32 = 1024;
pub const DEFAULT_SNAP_RADIUS: f32 = 2.0;

fn yes() -> bool {
    true
}
fn is_true(v: &bool) -> bool {
    *v
}
fn is_false(v: &bool) -> bool {
    !*v
}
fn is_zero_i32(v: &i32) -> bool {
    *v == 0
}
fn default_facing() -> [f32; 3] {
    [0., 0., -1.]
}
fn is_default_facing(v: &[f32; 3]) -> bool {
    *v == [0., 0., -1.]
}
fn is_zero_vec3(v: &[f32; 3]) -> bool {
    *v == [0., 0., 0.]
}
fn one_u32() -> u32 {
    1
}
fn is_one_u32(v: &u32) -> bool {
    *v == 1
}

/// Entity-owned claimable spot component (`Components.spot` -> `"Spot"`).
/// Offset and facing are evaluated in the owning entity's local space so moving
/// squad leaders, vehicles, and nested cover-bunker prefabs carry their spots
/// automatically.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Spot {
    /// Optional explicit spot ID. Defaults to the owning entity's ID.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "is_zero_vec3")]
    pub offset: [f32; 3],
    #[serde(default = "default_facing", skip_serializing_if = "is_default_facing")]
    pub facing: [f32; 3],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default = "one_u32", skip_serializing_if = "is_one_u32")]
    pub capacity: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lease_ticks: Option<u32>,
    #[serde(skip_serializing_if = "is_false")]
    pub snap_to_nav: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nav_profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snap_radius: Option<f32>,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub enabled: bool,
}
impl Default for Spot {
    fn default() -> Self {
        Self {
            id: None,
            offset: [0.; 3],
            facing: default_facing(),
            tags: vec![],
            capacity: 1,
            lease_ticks: None,
            snap_to_nav: false,
            nav_profile: None,
            snap_radius: None,
            enabled: true,
        }
    }
}

/// Project-level claimable spot declaration under `play.npc.spots`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct SpotSpec {
    /// Optional owning entity ID; when set, `offset` and `facing` inherit that
    /// entity's world transform. When omitted, `position` (or `offset`) and
    /// `facing` are in world space.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<[f32; 3]>,
    #[serde(skip_serializing_if = "is_zero_vec3")]
    pub offset: [f32; 3],
    #[serde(default = "default_facing", skip_serializing_if = "is_default_facing")]
    pub facing: [f32; 3],
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default = "one_u32", skip_serializing_if = "is_one_u32")]
    pub capacity: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lease_ticks: Option<u32>,
    #[serde(skip_serializing_if = "is_false")]
    pub snap_to_nav: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nav_profile: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snap_radius: Option<f32>,
    #[serde(default = "yes", skip_serializing_if = "is_true")]
    pub enabled: bool,
}
impl Default for SpotSpec {
    fn default() -> Self {
        Self {
            owner: None,
            position: None,
            offset: [0.; 3],
            facing: default_facing(),
            tags: vec![],
            capacity: 1,
            lease_ticks: None,
            snap_to_nav: false,
            nav_profile: None,
            snap_radius: None,
            enabled: true,
        }
    }
}

fn validate_spot_fields(
    path: &str,
    offset: [f32; 3],
    position: Option<[f32; 3]>,
    facing: [f32; 3],
    tags: &[String],
    capacity: u32,
    lease_ticks: Option<u32>,
    nav_profile: Option<&str>,
    snap_radius: Option<f32>,
    is_local: bool,
) -> Result<()> {
    let valid_pos = if is_local {
        offset.iter().all(|x| x.is_finite() && x.abs() <= 1000.)
    } else {
        coordinate(position.unwrap_or(offset))
    };
    let valid_facing = facing.iter().all(|x| x.is_finite() && x.abs() <= 1000.)
        && vector(facing).length_squared() > 1e-12;
    let unique_tags = tags.len() <= MAX_SPOT_TAGS
        && tags.iter().all(|t| name(t))
        && tags.iter().collect::<Set<_>>().len() == tags.len();
    if !valid_pos
        || !valid_facing
        || !unique_tags
        || !(1..=MAX_SPOT_CAPACITY).contains(&capacity)
        || lease_ticks.is_some_and(|v| !(1..=MAX_TICKS).contains(&v))
        || nav_profile.is_some_and(|v| !name(v))
        || snap_radius.is_some_and(|r| !(0.05..=256.).contains(&r))
    {
        return Err(format!(
            "{path}: check position/offset, nonzero facing, up to {MAX_SPOT_TAGS} unique tags, capacity 1–{MAX_SPOT_CAPACITY}, leaseTicks 1–{MAX_TICKS} and snapRadius 0.05–256"
        ));
    }
    Ok(())
}

impl Spot {
    pub fn validate(&self, entity_id: &str) -> Result<()> {
        if let Some(id) = &self.id
            && !name(id)
        {
            return Err(format!("Spot.{entity_id}: invalid spot ID {id}"));
        }
        validate_spot_fields(
            &format!("Spot.{entity_id}"),
            self.offset,
            None,
            self.facing,
            &self.tags,
            self.capacity,
            self.lease_ticks,
            self.nav_profile.as_deref(),
            self.snap_radius,
            true,
        )
    }
    pub fn spot_id<'a>(&'a self, entity_id: &'a str) -> &'a str {
        self.id.as_deref().unwrap_or(entity_id)
    }
}

impl SpotSpec {
    pub fn validate(&self, id: &str) -> Result<()> {
        if !name(id) {
            return Err(format!("npc.spots.{id}: invalid spot ID"));
        }
        if let Some(owner) = &self.owner {
            if !name(owner) {
                return Err(format!("npc.spots.{id}: invalid owner ID {owner}"));
            }
            if self.position.is_some() {
                return Err(format!(
                    "npc.spots.{id}: use offset (local space) with owner, not world position"
                ));
            }
        }
        validate_spot_fields(
            &format!("npc.spots.{id}"),
            self.offset,
            self.position,
            self.facing,
            &self.tags,
            self.capacity,
            self.lease_ticks,
            self.nav_profile.as_deref(),
            self.snap_radius,
            self.owner.is_some(),
        )
    }
}

/// Active reservation held by a live actor generation.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Claim {
    pub spot: String,
    pub holder: Handle,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub priority: i32,
    pub claimed_at: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<u32>,
}

/// Resolved claim view exposed on `f.npc.agents.<id>.claims` and SDK `c.npc.claims`.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaimedSpot {
    pub spot: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub position: [f32; 3],
    pub facing: [f32; 3],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "is_zero_i32")]
    pub priority: i32,
    pub claimed_at: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<u32>,
    pub snapped: bool,
    pub nav_valid: bool,
}

/// Live resolved world-space view of a claimable spot (exposed on `f.npc.spots` and
/// consumed by `type: "spots"` spatial queries).
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResolvedSpot {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    pub position: [f32; 3],
    pub facing: [f32; 3],
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    pub capacity: u32,
    pub claimed: u32,
    pub available: u32,
    pub holders: Vec<Claim>,
    pub enabled: bool,
    pub active: bool,
    pub snapped: bool,
    pub nav_valid: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaimRequest {
    pub agent: String,
    pub spot: String,
    #[serde(default)]
    pub priority: i32,
    #[serde(default)]
    pub lease_ticks: Option<u32>,
    #[serde(default)]
    pub preempt: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReleaseRequest {
    pub agent: String,
    #[serde(default)]
    pub spot: Option<String>,
}

/// Static hierarchy transform step cached at stage compile time (root -> owner entity).
#[derive(Clone, Debug)]
pub(super) struct HierarchyNode {
    pub id: String,
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}

#[derive(Clone, Debug)]
pub(super) struct CompiledSpot {
    pub id: String,
    pub owner: Option<String>,
    /// Empty for world-space `play.npc.spots` with no owner; otherwise `[root, ..., owner]`.
    pub chain: Vec<HierarchyNode>,
    /// True if `chain[0]` is a runtime actor (`Driver`, `Body`, or `Extensions`).
    pub root_actor: bool,
    pub offset: [f32; 3],
    pub facing: [f32; 3],
    pub tags: Vec<String>,
    pub capacity: u32,
    pub lease_ticks: Option<u32>,
    pub snap_to_nav: bool,
    pub nav_profile: String,
    pub snap_radius: f32,
    pub enabled: bool,
}

fn entity_chain(p: &Project, id: &str) -> Option<(Vec<HierarchyNode>, bool)> {
    let mut chain = Vec::new();
    let mut visited = Set::new();
    let mut current = p.by_id(id)?;
    while visited.insert(current.id.as_str()) {
        chain.push(HierarchyNode {
            id: current.id.clone(),
            translation: current.components.transform.translation,
            rotation: current.components.transform.rotation,
            scale: current.components.transform.scale,
        });
        let Some(parent_id) = &current.parent else {
            chain.reverse();
            let root_actor = current.components.driver.is_some()
                || current.components.body.is_some()
                || !current.components.plugin_data.is_empty();
            return Some((chain, root_actor));
        };
        current = p.by_id(parent_id)?;
    }
    None
}

pub(super) fn compile_spots(p: &Project, config: &Config) -> Map<String, CompiledSpot> {
    let mut out = Map::new();
    for (id, raw) in &config.spots {
        let Ok(spec) = world::parse_json_value::<SpotSpec>(raw) else {
            continue;
        };
        let (chain, root_actor) = match &spec.owner {
            Some(owner) => entity_chain(p, owner).unwrap_or_else(|| (vec![], false)),
            None => (vec![], false),
        };
        let offset = if spec.owner.is_some() {
            spec.offset
        } else {
            spec.position.unwrap_or(spec.offset)
        };
        out.insert(
            id.clone(),
            CompiledSpot {
                id: id.clone(),
                owner: spec.owner.clone(),
                chain,
                root_actor,
                offset,
                facing: spec.facing,
                tags: spec.tags.clone(),
                capacity: spec.capacity,
                lease_ticks: spec.lease_ticks,
                snap_to_nav: spec.snap_to_nav,
                nav_profile: spec
                    .nav_profile
                    .clone()
                    .unwrap_or_else(|| "walk".to_owned()),
                snap_radius: spec.snap_radius.unwrap_or(DEFAULT_SNAP_RADIUS),
                enabled: spec.enabled,
            },
        );
    }
    for e in &p.scene.entities {
        let Some(RawSpot(raw)) = &e.components.spot else {
            continue;
        };
        let Ok(spot) = world::parse_json_value::<Spot>(raw) else {
            continue;
        };
        let id = spot.spot_id(&e.id).to_owned();
        let (chain, root_actor) = entity_chain(p, &e.id).unwrap_or_else(|| (vec![], false));
        out.insert(
            id.clone(),
            CompiledSpot {
                id,
                owner: Some(e.id.clone()),
                chain,
                root_actor,
                offset: spot.offset,
                facing: spot.facing,
                tags: spot.tags.clone(),
                capacity: spot.capacity,
                lease_ticks: spot.lease_ticks,
                snap_to_nav: spot.snap_to_nav,
                nav_profile: spot
                    .nav_profile
                    .clone()
                    .unwrap_or_else(|| "walk".to_owned()),
                snap_radius: spot.snap_radius.unwrap_or(DEFAULT_SNAP_RADIUS),
                enabled: spot.enabled,
            },
        );
    }
    out
}

impl CompiledSpot {
    /// `moved` is how far the origin has moved since the level opened.
    pub(super) fn resolve(
        &self,
        moved: [f32; 3],
        poses: &Map<String, Presentation>,
        live_actor: impl Fn(&str) -> bool,
        terrain: &Terrain,
        mesh: Option<&world::navigation::walk::Mesh>,
        holders: &[Claim],
    ) -> ResolvedSpot {
        let mut active = self.enabled;
        let (mut world_pos, world_facing) = if self.chain.is_empty() {
            (
                vector(self.offset) + vector(moved),
                vector(self.facing).try_normalize().unwrap_or(DVec3::NEG_Z),
            )
        } else {
            let root = &self.chain[0];
            let (mut pos, mut rot, mut scale) = if self.root_actor {
                if let Some(pose) = poses.get(&root.id).filter(|_| live_actor(&root.id)) {
                    (vector(pose.translation), rotation(pose), vector(pose.scale))
                } else {
                    active = false;
                    let mut t = root.translation;
                    t[1] += terrain.height(t[0], t[2]);
                    (
                        vector(t),
                        DQuat::from_array(root.rotation.map(f64::from)).normalize(),
                        vector(root.scale),
                    )
                }
            } else {
                let mut t = root.translation;
                t[1] += terrain.height(t[0], t[2]);
                (
                    vector(t),
                    DQuat::from_array(root.rotation.map(f64::from)).normalize(),
                    vector(root.scale),
                )
            };
            for child in &self.chain[1..] {
                pos += rot * (scale * vector(child.translation));
                rot = (rot * DQuat::from_array(child.rotation.map(f64::from)).normalize())
                    .normalize();
                scale *= vector(child.scale);
            }
            let local_facing = vector(self.facing).try_normalize().unwrap_or(DVec3::NEG_Z);
            let wp = pos + rot * (scale * vector(self.offset));
            let wf = (rot * local_facing)
                .try_normalize()
                .unwrap_or(DVec3::NEG_Z);
            (wp, wf)
        };

        let mut snapped = false;
        let mut nav_valid = true;
        if self.snap_to_nav
            && let Some(mesh) = mesh
        {
            match mesh.snap(&self.nav_profile, position(world_pos), self.snap_radius) {
                Ok(Some(at)) => {
                    world_pos = vector(at);
                    snapped = true;
                    nav_valid = true;
                }
                Ok(None) | Err(_) => {
                    snapped = false;
                    nav_valid = false;
                }
            }
        }

        let claimed = holders.len() as u32;
        let available = if active {
            self.capacity.saturating_sub(claimed)
        } else {
            0
        };
        ResolvedSpot {
            id: self.id.clone(),
            owner: self.owner.clone(),
            position: position(world_pos),
            facing: position(world_facing),
            tags: self.tags.clone(),
            capacity: self.capacity,
            claimed,
            available,
            holders: holders.to_vec(),
            enabled: self.enabled,
            active,
            snapped,
            nav_valid,
        }
    }
}

impl NpcStorage {
    pub(crate) fn resolve_spots(
        &self,
        plan: &NpcPlan,
        poses: &Map<String, Presentation>,
        live_actor: impl Fn(&str) -> bool,
        terrain: &Terrain,
        mesh: Option<&world::navigation::walk::Mesh>,
    ) -> Map<String, ResolvedSpot> {
        let mut out = Map::new();
        for (id, spot) in &plan.spots {
            let holders = self.claims.get(id).map_or(&[][..], Vec::as_slice);
            out.insert(
                id.clone(),
                spot.resolve(self.moved, poses, &live_actor, terrain, mesh, holders),
            );
        }
        out
    }

    pub(super) fn prune_claims(&mut self, s: &Scope<'_>, tick: u32) {
        self.claims.retain(|spot_id, holders| {
            let Some(spot) = s.plan.spots.get(spot_id) else {
                return false;
            };
            if !spot.enabled {
                return false;
            }
            if spot.root_actor && s.pose(&spot.chain[0].id).is_none() {
                return false;
            }
            holders.retain(|c| {
                if c.expires.is_some_and(|t| t <= tick) {
                    return false;
                }
                s.live(&c.holder) && s.pose(&c.holder.id).is_some()
            });
            !holders.is_empty()
        });
    }

    pub(super) fn refresh_agent_claims(&mut self, s: &Scope<'_>) {
        if s.plan.spots.is_empty() {
            for a in self.agents.values_mut() {
                a.view.claims.clear();
            }
            return;
        }
        let resolved = self.resolve_spots(
            s.plan,
            &s.game.poses,
            |id| s.pose(id).is_some(),
            s.terrain,
            s.mesh,
        );
        let mut by_agent: Map<String, Vec<ClaimedSpot>> = Map::new();
        for (spot_id, holders) in &self.claims {
            let Some(spot) = resolved.get(spot_id) else {
                continue;
            };
            for c in holders {
                by_agent
                    .entry(c.holder.id.clone())
                    .or_default()
                    .push(ClaimedSpot {
                        spot: spot.id.clone(),
                        owner: spot.owner.clone(),
                        position: spot.position,
                        facing: spot.facing,
                        tags: spot.tags.clone(),
                        priority: c.priority,
                        claimed_at: c.claimed_at,
                        expires: c.expires,
                        snapped: spot.snapped,
                        nav_valid: spot.nav_valid,
                    });
            }
        }
        for (id, agent) in &mut self.agents {
            agent.view.claims = by_agent.remove(id).unwrap_or_default();
        }
    }

    pub(super) fn apply_claims(
        &mut self,
        s: &Scope<'_>,
        claims: Vec<ClaimRequest>,
        releases: Vec<ReleaseRequest>,
    ) -> Result<()> {
        if claims.is_empty() && releases.is_empty() {
            return Ok(());
        }
        let mut claimed_pairs = Set::<(String, String)>::new();
        let mut released_all = Set::<String>::new();
        let mut released_pairs = Set::<(String, String)>::new();

        // Validate every release and claim before mutating state.
        for r in &releases {
            if !name(&r.agent) {
                return Err(format!("npc.releases: invalid agent {}", r.agent));
            }
            let _ = s.handle(&r.agent)?;
            if let Some(spot) = &r.spot {
                if !s.plan.spots.contains_key(spot) {
                    return Err(format!("npc.releases.{}: unknown spot {spot}", r.agent));
                }
                released_pairs.insert((r.agent.clone(), spot.clone()));
            } else {
                released_all.insert(r.agent.clone());
            }
        }
        let mut validated_claims = Vec::with_capacity(claims.len());
        for req in claims {
            if !name(&req.agent) {
                return Err(format!("npc.claims: invalid agent {}", req.agent));
            }
            let spot = s
                .plan
                .spots
                .get(&req.spot)
                .ok_or_else(|| format!("npc.claims.{}: unknown spot {}", req.agent, req.spot))?;
            if !(-1_000_000..=1_000_000).contains(&req.priority) {
                return Err(format!(
                    "npc.claims.{}.{}: priority outside ±1,000,000",
                    req.agent, req.spot
                ));
            }
            if req.lease_ticks.is_some_and(|v| !(1..=MAX_TICKS).contains(&v)) {
                return Err(format!(
                    "npc.claims.{}.{}: leaseTicks must be 1–{MAX_TICKS}",
                    req.agent, req.spot
                ));
            }
            let handle = s.handle(&req.agent)?;
            if s.pose(&req.agent).is_none() {
                return Err(format!(
                    "npc.claims.{}: actor is inactive or disabled",
                    req.agent
                ));
            }
            let key = (req.agent.clone(), req.spot.clone());
            if !claimed_pairs.insert(key.clone())
                || released_pairs.contains(&key)
                || released_all.contains(&req.agent)
            {
                return Err(format!(
                    "conflicting_write npc.claims.{}.{}",
                    req.agent, req.spot
                ));
            }
            let lease = req.lease_ticks.or(spot.lease_ticks);
            let expires = lease.map(|n| self.tick.saturating_add(n));
            validated_claims.push((req, handle, expires));
        }

        // 1. Apply releases first so freed slots can be claimed cleanly in the same tick.
        for r in releases {
            if let Some(spot_id) = r.spot {
                if let Some(holders) = self.claims.get_mut(&spot_id) {
                    holders.retain(|c| c.holder.id != r.agent);
                    if holders.is_empty() {
                        self.claims.remove(&spot_id);
                    }
                }
            } else {
                self.claims.retain(|_, holders| {
                    holders.retain(|c| c.holder.id != r.agent);
                    !holders.is_empty()
                });
            }
        }

        // 2. Group claims by spot and resolve deterministically by (priority desc, agent ID asc).
        let mut by_spot: Map<String, Vec<(ClaimRequest, Handle, Option<u32>)>> = Map::new();
        for item in validated_claims {
            by_spot.entry(item.0.spot.clone()).or_default().push(item);
        }
        for (spot_id, mut contenders) in by_spot {
            let spot = &s.plan.spots[&spot_id];
            if !spot.enabled || (spot.root_actor && s.pose(&spot.chain[0].id).is_none()) {
                continue;
            }
            contenders.sort_by(|a, b| {
                b.0.priority
                    .cmp(&a.0.priority)
                    .then_with(|| a.0.agent.cmp(&b.0.agent))
            });
            let holders = self.claims.entry(spot_id.clone()).or_default();
            let mut renewed = Set::new();
            let mut newcomers = Vec::new();
            for (req, handle, expires) in contenders {
                if let Some(existing) = holders.iter_mut().find(|c| c.holder == handle) {
                    existing.priority = req.priority;
                    existing.claimed_at = self.tick;
                    existing.expires = expires;
                    renewed.insert(handle.id);
                } else {
                    newcomers.push((req, handle, expires));
                }
            }
            for (req, handle, expires) in newcomers {
                if (holders.len() as u32) < spot.capacity {
                    holders.push(Claim {
                        spot: spot_id.clone(),
                        holder: handle,
                        priority: req.priority,
                        claimed_at: self.tick,
                        expires,
                    });
                } else if req.preempt {
                    // Displace the lowest-priority non-renewed holder (ties break by highest ID).
                    if let Some((idx, _)) = holders
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| !renewed.contains(&c.holder.id) && c.priority < req.priority)
                        .min_by(|(_, a), (_, b)| {
                            a.priority
                                .cmp(&b.priority)
                                .then_with(|| b.holder.id.cmp(&a.holder.id))
                        })
                    {
                        holders.remove(idx);
                        holders.push(Claim {
                            spot: spot_id.clone(),
                            holder: handle,
                            priority: req.priority,
                            claimed_at: self.tick,
                            expires,
                        });
                    }
                }
            }
            holders.sort_by(|a, b| a.holder.id.cmp(&b.holder.id));
            if holders.is_empty() {
                self.claims.remove(&spot_id);
            }
        }
        Ok(())
    }
}
