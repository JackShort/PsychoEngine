use super::*;

fn one() -> f32 {
    1.
}
fn depth() -> usize {
    4
}
fn enabled() -> bool {
    true
}
fn mask() -> u32 {
    u32::MAX
}
fn sun_distance() -> f32 {
    256.
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Profile {
    pub range: f32,
    pub fov: f32,
    pub eye: [f32; 3],
    pub forward: [f32; 3],
    pub min_exposure: f32,
    pub proximity: f32,
    pub hearing: f32,
    pub threshold: f32,
    pub obstruction: f32,
    pub categories: Vec<String>,
    pub occlusion: bool,
    pub terrain: bool,
    pub layer: u32,
    pub mask: u32,
    pub sense_every: u32,
    pub decide_every: u32,
    pub stagger: bool,
    pub max_signals: usize,
    pub targets: Vec<String>,
}
impl Default for Profile {
    fn default() -> Self {
        Self {
            range: 20.,
            fov: 120.,
            eye: [0.; 3],
            forward: [0., 0., -1.],
            min_exposure: 0.,
            proximity: 0.,
            hearing: 20.,
            threshold: 0.001,
            obstruction: 0.35,
            categories: vec![],
            occlusion: true,
            terrain: true,
            layer: u32::MAX,
            mask: u32::MAX,
            sense_every: 1,
            decide_every: 1,
            stagger: false,
            max_signals: 12,
            targets: vec![],
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Agent {
    pub profile: String,
    #[serde(default)]
    pub targets: Vec<String>,
    #[serde(default)]
    pub team: Option<String>,
    #[serde(default)]
    pub phase: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub policy: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Target {
    #[serde(default)]
    pub offset: [f32; 3],
    #[serde(default = "one")]
    pub exposure: f32,
}
impl Default for Target {
    fn default() -> Self {
        Self {
            offset: [0.; 3],
            exposure: 1.,
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Light {
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub origin: Option<[f32; 3]>,
    #[serde(default)]
    pub offset: [f32; 3],
    pub radius: f32,
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default = "enabled")]
    pub shadows: bool,
    #[serde(default = "mask")]
    pub mask: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Sun {
    pub direction: [f32; 3],
    #[serde(default = "one")]
    pub intensity: f32,
    #[serde(default = "sun_distance")]
    pub distance: f32,
    #[serde(default = "mask")]
    pub mask: u32,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum FactKind {
    Number,
    Integer,
    Boolean,
    String,
    Position,
    Entity,
}
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Sharing {
    #[default]
    Private,
    Team,
    All,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct FactSpec {
    #[serde(rename = "type")]
    pub kind: FactKind,
    #[serde(default)]
    pub ttl: Option<u32>,
    #[serde(default)]
    pub share: Sharing,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Config {
    pub profiles: Map<String, Profile>,
    pub agents: Map<String, Agent>,
    pub targets: Map<String, Target>,
    pub facts: Map<String, FactSpec>,
    #[serde(default = "one")]
    pub ambient: f32,
    pub lights: Map<String, Light>,
    pub sun: Option<Sun>,
    #[serde(default = "depth")]
    pub trace_depth: usize,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub policies: Map<String, policy::Policy>,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub spots: Map<String, claims::SpotSpec>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            profiles: Map::new(),
            agents: Map::new(),
            targets: Map::new(),
            facts: Map::new(),
            ambient: 1.,
            lights: Map::new(),
            sun: None,
            trace_depth: depth(),
            policies: Map::new(),
            spots: Map::new(),
        }
    }
}

pub(super) fn valid_list(keys: &[String]) -> bool {
    keys.len() <= MAX_AGENTS
        && keys.iter().all(|k| name(k))
        && keys.iter().collect::<Set<_>>().len() == keys.len()
}
fn offset(v: [f32; 3]) -> bool {
    v.iter().all(|x| x.abs() <= 1000.)
}
fn unit(v: [f32; 3]) -> bool {
    offset(v) && vector(v).length_squared() > 1e-12
}

impl Config {
    pub fn validate(&self) -> Result<()> {
        let needs_profile =
            !self.agents.is_empty() || (self.policies.is_empty() && self.spots.is_empty());
        if (needs_profile && self.profiles.is_empty())
            || self.profiles.len() > 64
            || self.agents.len() > MAX_AGENTS
            || self.targets.len() > MAX_AGENTS
            || self.facts.len() > 64
            || self.lights.len() > 32
            || self.policies.len() > policy::MAX_POLICIES
            || self.spots.len() > claims::MAX_SPOTS
            || self.trace_depth > 16
            || !(0.0..=64.).contains(&self.ambient)
        {
            return Err("NPC capacity is 1–64 profiles, 512 agents, 512 targets, 64 fact keys, 64 policies, 512 spots, 32 lamps and 16 traces per actor. Ambient exposure must be 0–64".into());
        }
        if !self
            .profiles
            .keys()
            .chain(self.agents.keys())
            .chain(self.targets.keys())
            .chain(self.facts.keys())
            .chain(self.lights.keys())
            .chain(self.policies.keys())
            .chain(self.spots.keys())
            .all(|k| name(k))
        {
            return Err("Invalid NPC identifier".into());
        }
        for (k, pol) in &self.policies {
            pol.validate()
                .map_err(|e| format!("npc.policies.{k}: {e}"))?;
        }
        for (k, spot) in &self.spots {
            spot.validate(k)?;
        }
        for (k, p) in &self.profiles {
            if ![p.range, p.hearing, p.proximity]
                .iter()
                .all(|x| (0.0..=10_000.).contains(x))
                || !(0.0..=360.).contains(&p.fov)
                || !unit(p.forward)
                || !offset(p.eye)
                || !(0.0..=64.).contains(&p.min_exposure)
                || !(0.0..=1.).contains(&p.obstruction)
                || !(0.0..=1_000_000.).contains(&p.threshold)
                || !(1..=MAX_TICKS).contains(&p.sense_every)
                || !(1..=MAX_TICKS).contains(&p.decide_every)
                || !(1..=MAX_SIGNALS).contains(&p.max_signals)
                || !valid_list(&p.targets)
                || !valid_list(&p.categories)
                || p.categories.len() > 64
            {
                return Err(format!(
                    "npc.profiles.{k}: check sense distances, directions, exposure, intervals and signal limits"
                ));
            }
        }
        let mut pairs = 0;
        for (k, a) in &self.agents {
            let p = self
                .profiles
                .get(&a.profile)
                .ok_or_else(|| format!("npc.agents.{k}: unknown profile {}", a.profile))?;
            if !valid_list(&a.targets)
                || a.team.as_ref().is_some_and(|v| !name(v))
                || a.phase.is_some_and(|v| v >= MAX_TICKS)
            {
                return Err(format!("npc.agents.{k}: invalid targets, team or phase"));
            }
            if let Some(pol) = &a.policy
                && !self.policies.contains_key(pol)
            {
                return Err(format!("npc.agents.{k}: unknown policy {pol}"));
            }
            pairs += if !a.targets.is_empty() {
                a.targets.len()
            } else if !p.targets.is_empty() {
                p.targets.len()
            } else {
                self.targets.len()
            };
        }
        if pairs > 65_536 {
            return Err("NPC plan exceeds 65,536 directed target pairs. Use shared profiles with explicit target lists".into());
        }
        for (k, t) in &self.targets {
            if !offset(t.offset) || !(0.0..=64.).contains(&t.exposure) {
                return Err(format!("npc.targets.{k}: invalid offset or exposure"));
            }
        }
        for (k, l) in &self.lights {
            if l.source.is_some() == l.origin.is_some()
                || l.source.as_ref().is_some_and(|v| !name(v))
                || l.origin.is_some_and(|v| !coordinate(v))
                || !offset(l.offset)
                || !(0.001..=10_000.).contains(&l.radius)
                || !(0.0..=64.).contains(&l.intensity)
            {
                return Err(format!(
                    "npc.lights.{k}: supply one source or origin, positive radius and intensity 0–64"
                ));
            }
        }
        if self.sun.as_ref().is_some_and(|l| {
            !unit(l.direction)
                || !(0.0..=64.).contains(&l.intensity)
                || !(0.001..=10_000.).contains(&l.distance)
        }) {
            return Err("npc.sun: invalid light direction, intensity or distance".into());
        }
        for (k, f) in &self.facts {
            if f.ttl.is_some_and(|v| !(1..=MAX_TICKS).contains(&v)) {
                return Err(format!("npc.facts.{k}: ttl must be 1–{MAX_TICKS} ticks"));
            }
        }
        Ok(())
    }
    fn actor_ids(&self) -> impl Iterator<Item = &String> {
        self.agents
            .keys()
            .chain(self.targets.keys())
            .chain(self.profiles.values().flat_map(|p| &p.targets))
            .chain(self.agents.values().flat_map(|a| &a.targets))
            .chain(self.lights.values().filter_map(|l| l.source.as_ref()))
    }
    pub fn validate_project(&self, p: &Project) -> Result<()> {
        self.validate()?;
        let actors = p
            .scene
            .entities
            .iter()
            .filter(|e| e.components.driver.is_some() || e.components.body.is_some())
            .map(|e| e.id.as_str())
            .collect::<Set<_>>();
        for id in self.actor_ids() {
            if !actors.contains(id.as_str()) {
                return Err(format!(
                    "npc: {id} needs a Driver or Body on the scene root"
                ));
            }
        }
        validate_project_entities(p)?;
        Ok(())
    }
}

/// Validate entity-owned NPC `Policy` and `Spot` components (plus `play.npc.spots`
/// owner references) against the scene and `play.npc`.
pub fn validate_project_entities(p: &Project) -> Result<()> {
    let config = p.game.play.as_ref().and_then(|v| v.npc.as_ref());
    let has_levels = p.game.play.as_ref().is_some_and(|v| v.levels.is_some());
    let nav = p.game.play.as_ref().and_then(|v| v.navigation.as_ref());
    let actors = p
        .scene
        .entities
        .iter()
        .filter(|e| e.components.driver.is_some() || e.components.body.is_some())
        .map(|e| e.id.as_str())
        .collect::<Set<_>>();
    let entities = p
        .scene
        .entities
        .iter()
        .map(|e| e.id.as_str())
        .collect::<Set<_>>();
    let mut spot_ids = Set::<String>::new();
    if let Some(cfg) = config {
        for (id, spec) in &cfg.spots {
            spot_ids.insert(id.clone());
            if let Some(owner) = &spec.owner
                && !has_levels
                && !entities.contains(owner.as_str())
            {
                return Err(format!("npc.spots.{id}: unknown owner entity {owner}"));
            }
            if let Some(prof) = &spec.nav_profile
                && let Some(nav_cfg) = nav
                && !nav_cfg.profiles.contains_key(prof)
            {
                return Err(format!(
                    "npc.spots.{id}: unknown navigation profile {prof}"
                ));
            }
        }
    }
    let mut total_agents = config.map_or(0, |c| c.agents.len());
    for e in &p.scene.entities {
        if let Some(spot) = &e.components.spot {
            spot.validate(&e.id)?;
            let sid = spot.spot_id(&e.id).to_owned();
            if !spot_ids.insert(sid.clone()) {
                return Err(format!("Spot.{}: duplicate spot ID {sid}", e.id));
            }
            if let Some(prof) = &spot.nav_profile
                && let Some(nav_cfg) = nav
                && !nav_cfg.profiles.contains_key(prof)
            {
                return Err(format!(
                    "Spot.{}: unknown navigation profile {prof}",
                    e.id
                ));
            }
        }
        if let Some(binding) = &e.components.policy {
            if e.parent.is_some() || !actors.contains(e.id.as_str()) {
                return Err(format!(
                    "Policy.{}: requires a Driver or Body on a scene root",
                    e.id
                ));
            }
            binding.validate(&e.id, config)?;
            if let Some(cfg) = config
                && let Some(agent) = cfg.agents.get(&e.id)
            {
                if let Some(prof) = &binding.profile
                    && prof != &agent.profile
                {
                    return Err(format!(
                        "Policy.{}: profile {prof} conflicts with play.npc.agents.{}.profile ({})",
                        e.id, e.id, agent.profile
                    ));
                }
                if let Some(pol) = &binding.policy
                    && agent.policy.as_ref().is_some_and(|ap| ap != pol)
                {
                    return Err(format!(
                        "Policy.{}: policy {pol} conflicts with play.npc.agents.{}.policy",
                        e.id, e.id
                    ));
                }
            } else {
                total_agents += 1;
            }
            if !has_levels {
                for target in &binding.targets {
                    if !actors.contains(target.as_str()) {
                        return Err(format!(
                            "Policy.{}: target {target} needs a Driver or Body on the scene root",
                            e.id
                        ));
                    }
                }
            }
        }
    }
    if total_agents > MAX_AGENTS {
        return Err(format!("NPC agent count exceeds {MAX_AGENTS}"));
    }
    if spot_ids.len() > claims::MAX_SPOTS {
        return Err(format!("NPC spot count exceeds {}", claims::MAX_SPOTS));
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub(super) struct Assignment {
    pub id: String,
    pub targets: Arc<[String]>,
    pub phase: u32,
}
#[derive(Clone, Debug)]
pub struct Plan {
    pub(super) world: String,
    pub(super) sight: Option<crate::climate::Atmosphere>,
    pub(super) weather: crate::climate::Weather,
    pub(super) config: Config,
    pub(super) groups: Map<String, Vec<Assignment>>,
    pub(super) policies: Map<String, policy::BoundPolicy>,
    pub(super) spots: Map<String, claims::CompiledSpot>,
}
fn sorted(keys: &[String]) -> Arc<[String]> {
    let mut list = keys.to_vec();
    list.sort();
    list.into()
}
impl Plan {
    pub fn from_project(p: &Project) -> Option<Self> {
        let authored = p.game.play.as_ref().and_then(|v| v.npc.as_ref());
        let has_entity_npc = p
            .scene
            .entities
            .iter()
            .any(|e| e.components.policy.is_some() || e.components.spot.is_some());
        if authored.is_none() && !has_entity_npc {
            return None;
        }
        let mut config = authored.cloned().unwrap_or_default();
        let spots = claims::compile_spots(p, &config);
        let mut compiled_policies: Map<String, Arc<policy::Policy>> = config
            .policies
            .iter()
            .map(|(k, v)| (k.clone(), Arc::new(v.clone())))
            .collect();
        let mut bound_policies = Map::<String, policy::BoundPolicy>::new();
        for (id, agent) in &config.agents {
            if let Some(pol_name) = &agent.policy
                && let Some(pol) = compiled_policies.get(pol_name)
            {
                bound_policies.insert(
                    id.clone(),
                    policy::BoundPolicy {
                        name: pol_name.clone(),
                        entry: pol.entry.clone(),
                        policy: pol.clone(),
                        enabled: true,
                    },
                );
            }
        }
        for e in &p.scene.entities {
            let Some(binding) = &e.components.policy else {
                continue;
            };
            let resolved = if let Some(inline) = &binding.inline {
                Some(("<inline>".to_owned(), Arc::new(inline.clone())))
            } else if let Some(pol_name) = &binding.policy {
                compiled_policies
                    .get(pol_name)
                    .map(|pol| (pol_name.clone(), pol.clone()))
            } else {
                config
                    .agents
                    .get(&e.id)
                    .and_then(|a| a.policy.as_ref())
                    .and_then(|pol_name| {
                        compiled_policies
                            .get(pol_name)
                            .map(|pol| (pol_name.clone(), pol.clone()))
                    })
            };
            if let Some(agent) = config.agents.get_mut(&e.id) {
                if agent.targets.is_empty() && !binding.targets.is_empty() {
                    agent.targets = binding.targets.clone();
                }
                if agent.team.is_none() && binding.team.is_some() {
                    agent.team = binding.team.clone();
                }
                if agent.phase.is_none() && binding.phase.is_some() {
                    agent.phase = binding.phase;
                }
                if agent.policy.is_none() && binding.policy.is_some() {
                    agent.policy = binding.policy.clone();
                }
            } else {
                let profile = if let Some(prof) = &binding.profile {
                    prof.clone()
                } else {
                    config
                        .profiles
                        .entry("default".into())
                        .or_insert_with(Profile::default);
                    "default".into()
                };
                config.agents.insert(
                    e.id.clone(),
                    Agent {
                        profile,
                        targets: binding.targets.clone(),
                        team: binding.team.clone(),
                        phase: binding.phase,
                        policy: binding.policy.clone(),
                    },
                );
            }
            if let Some((pol_name, pol)) = resolved {
                let entry = binding
                    .entry
                    .clone()
                    .filter(|m| pol.modes.contains_key(m))
                    .unwrap_or_else(|| pol.entry.clone());
                bound_policies.insert(
                    e.id.clone(),
                    policy::BoundPolicy {
                        name: pol_name,
                        entry,
                        policy: pol,
                        enabled: binding.enabled,
                    },
                );
            }
        }
        let _ = &mut compiled_policies;
        let targets: Arc<[String]> = config.targets.keys().cloned().collect::<Vec<_>>().into();
        let shared = config
            .profiles
            .iter()
            .map(|(k, v)| {
                (
                    k,
                    if v.targets.is_empty() {
                        targets.clone()
                    } else {
                        sorted(&v.targets)
                    },
                )
            })
            .collect::<Map<_, _>>();
        let mut groups = Map::<String, Vec<Assignment>>::new();
        for (id, a) in &config.agents {
            let Some(profile) = config.profiles.get(&a.profile) else {
                continue;
            };
            let phase = a.phase.unwrap_or_else(|| {
                if profile.stagger {
                    let b = blake3::hash(id.as_bytes());
                    u32::from_le_bytes(b.as_bytes()[..4].try_into().unwrap())
                } else {
                    0
                }
            });
            let list = if a.targets.is_empty() {
                shared[&a.profile].clone()
            } else {
                sorted(&a.targets)
            };
            groups
                .entry(a.profile.clone())
                .or_default()
                .push(Assignment {
                    id: id.clone(),
                    targets: list,
                    phase,
                });
        }
        Some(Self {
            world: p.game.id.clone(),
            sight: p.game.environment.atmosphere.clone().filter(|a| a.sight),
            weather: (&p.game.environment).into(),
            config,
            groups,
            policies: bound_policies,
            spots,
        })
    }
    pub(super) fn check_actors(&self, game: &Arcade) -> Result<()> {
        if !(self.config.profiles.is_empty()
            && self.config.agents.is_empty()
            && self.config.policies.is_empty()
            && self.config.spots.is_empty()
            && !self.spots.is_empty())
        {
            self.config.validate()?;
        }
        for id in self.config.actor_ids() {
            // A level catalog validates all targets before partitioning.
            // Scope::generation rejects unloaded actors during observation.
            if game.level.is_none() && !game.poses.contains_key(id) {
                return Err(format!("npc: {id} needs an actor with Driver or Body"));
            }
        }
        Ok(())
    }
}
