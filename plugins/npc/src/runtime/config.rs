use super::*;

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

pub fn parse_policy_value(key: &str, raw: &Value) -> Result<policy::Policy> {
    world::parse_json_value(raw).map_err(|e| format!("npc.policies.{key}: {e}"))
}

pub fn parse_spot_spec_value(key: &str, raw: &Value) -> Result<claims::SpotSpec> {
    world::parse_json_value(raw).map_err(|e| format!("npc.spots.{key}: {e}"))
}

pub fn parse_policy_binding(
    entity_id: &str,
    raw: &world::npc::PolicyBinding,
) -> Result<policy::PolicyBinding> {
    world::parse_json_value(&raw.0).map_err(|e| format!("Policy.{entity_id}: {e}"))
}

pub fn parse_spot_component(entity_id: &str, raw: &world::npc::Spot) -> Result<claims::Spot> {
    world::parse_json_value(&raw.0).map_err(|e| format!("Spot.{entity_id}: {e}"))
}

pub fn validate_config(config: &Config) -> Result<()> {
    let needs_profile =
        !config.agents.is_empty() || (config.policies.is_empty() && config.spots.is_empty());
    if (needs_profile && config.profiles.is_empty()) || !(0.0..=100_000.).contains(&config.ambient) {
        return Err(
            "NPC config requires at least one profile when agents are present and ambient exposure 0–100000"
                .into(),
        );
    }
    if !config
        .profiles
        .keys()
        .chain(config.agents.keys())
        .chain(config.targets.keys())
        .chain(config.facts.keys())
        .chain(config.lights.keys())
        .chain(config.policies.keys())
        .chain(config.spots.keys())
        .all(|k| name(k))
    {
        return Err("Invalid NPC identifier".into());
    }
    for (k, raw) in &config.policies {
        let pol = parse_policy_value(k, raw)?;
        pol.validate()
            .map_err(|e| format!("npc.policies.{k}: {e}"))?;
    }
    for (k, raw) in &config.spots {
        let spot = parse_spot_spec_value(k, raw)?;
        spot.validate(k)?;
    }
    for (k, p) in &config.profiles {
        if ![p.range, p.hearing, p.proximity]
            .iter()
            .all(|x| (0.0..=100_000.).contains(x))
            || !(0.0..=360.).contains(&p.fov)
            || !unit(p.forward)
            || !offset(p.eye)
            || !(0.0..=100_000.).contains(&p.min_exposure)
            || !(0.0..=1.).contains(&p.obstruction)
            || !(0.0..=1_000_000.).contains(&p.threshold)
            || p.sense_every == 0
            || p.decide_every == 0
            || p.max_signals == 0
            || !valid_list(&p.targets)
            || !valid_list(&p.categories)
        {
            return Err(format!(
                "npc.profiles.{k}: check sense distances, directions, exposure, intervals and signal limits"
            ));
        }
    }
    for (k, a) in &config.agents {
        let _p = config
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
            && !config.policies.contains_key(pol)
        {
            return Err(format!("npc.agents.{k}: unknown policy {pol}"));
        }
    }
    for (k, t) in &config.targets {
        if !offset(t.offset) || !(0.0..=100_000.).contains(&t.exposure) {
            return Err(format!("npc.targets.{k}: invalid offset or exposure"));
        }
    }
    for (k, l) in &config.lights {
        if l.source.is_some() == l.origin.is_some()
            || l.source.as_ref().is_some_and(|v| !name(v))
            || l.origin.is_some_and(|v| !coordinate(v))
            || !offset(l.offset)
            || !(0.001..=100_000.).contains(&l.radius)
            || !(0.0..=100_000.).contains(&l.intensity)
        {
            return Err(format!(
                "npc.lights.{k}: supply one source or origin, positive radius and intensity 0–100000"
            ));
        }
    }
    if config.sun.as_ref().is_some_and(|l| {
        !unit(l.direction)
            || !(0.0..=100_000.).contains(&l.intensity)
            || !(0.001..=100_000.).contains(&l.distance)
    }) {
        return Err("npc.sun: invalid light direction, intensity or distance".into());
    }
    for (k, f) in &config.facts {
        if f.ttl.is_some_and(|v| !(1..=MAX_TICKS).contains(&v)) {
            return Err(format!("npc.facts.{k}: ttl must be 1–{MAX_TICKS} ticks"));
        }
    }
    Ok(())
}

pub(super) fn actor_ids(config: &Config) -> impl Iterator<Item = &String> {
    config
        .agents
        .keys()
        .chain(config.targets.keys())
        .chain(config.profiles.values().flat_map(|p| &p.targets))
        .chain(config.agents.values().flat_map(|a| &a.targets))
        .chain(config.lights.values().filter_map(|l| l.source.as_ref()))
}

pub fn validate_project(config: &Config, p: &Project) -> Result<()> {
    validate_config(config)?;
    let actors = p
        .scene
        .entities
        .iter()
        .filter(|e| e.components.driver.is_some() || e.components.body.is_some())
        .map(|e| e.id.as_str())
        .collect::<Set<_>>();
    for id in actor_ids(config) {
        if !actors.contains(id.as_str()) {
            return Err(format!(
                "npc: {id} needs a Driver or Body on the scene root"
            ));
        }
    }
    validate_project_entities(p)?;
    Ok(())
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
    let mut parsed_policies = Map::<String, policy::Policy>::new();
    let mut spot_ids = Set::<String>::new();
    if let Some(cfg) = config {
        for (id, raw) in &cfg.policies {
            let pol = parse_policy_value(id, raw)?;
            parsed_policies.insert(id.clone(), pol);
        }
        for (id, raw) in &cfg.spots {
            let spec = parse_spot_spec_value(id, raw)?;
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
        if let Some(raw_spot) = &e.components.spot {
            let spot = parse_spot_component(&e.id, raw_spot)?;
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
        if let Some(raw_binding) = &e.components.policy {
            let binding = parse_policy_binding(&e.id, raw_binding)?;
            if e.parent.is_some() || !actors.contains(e.id.as_str()) {
                return Err(format!(
                    "Policy.{}: requires a Driver or Body on a scene root",
                    e.id
                ));
            }
            binding.validate(&e.id, config, &parsed_policies)?;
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
    let _ = (total_agents, spot_ids);
    Ok(())
}

#[derive(Clone, Debug)]
pub(super) struct Assignment {
    pub id: String,
    /// Places in [`NpcPlan::watched`], ascending. Neighbours with the same list share it.
    pub targets: Arc<[u32]>,
    pub phase: u32,
}

#[derive(Clone, Debug)]
pub struct NpcPlan {
    pub(super) world: String,
    pub(super) sight: Option<world::climate::Atmosphere>,
    pub(super) weather: world::climate::Weather,
    pub(super) config: Config,
    pub(super) groups: Map<String, Vec<Assignment>>,
    /// Every actor that somebody looks for, in order.
    pub(super) watched: Vec<String>,
    pub(super) policies: Map<String, policy::BoundPolicy>,
    pub(super) spots: Map<String, claims::CompiledSpot>,
}

impl NpcPlan {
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
            .filter_map(|(k, raw)| {
                world::parse_json_value::<policy::Policy>(raw)
                    .ok()
                    .map(|pol| (k.clone(), Arc::new(pol)))
            })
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
            let Some(raw_binding) = &e.components.policy else {
                continue;
            };
            let Ok(binding) = world::parse_json_value::<policy::PolicyBinding>(&raw_binding.0)
            else {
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
        // An agent without a list of its own has that of its profile, and that one all targets.
        let everybody = config.targets.keys().cloned().collect::<Vec<_>>();
        let mut lists: Vec<&Vec<String>> = vec![];
        let mut assigned = vec![];
        for (id, a) in &config.agents {
            let Some(profile) = config.profiles.get(&a.profile) else {
                continue;
            };
            let list = [&a.targets, &profile.targets]
                .into_iter()
                .find(|v| !v.is_empty())
                .unwrap_or(&everybody);
            if lists.last() != Some(&list) {
                lists.push(list);
            }
            assigned.push((id, a, profile, lists.len() - 1));
        }
        let watched = lists.iter().copied().flatten().collect::<Set<_>>();
        let watched = watched.into_iter().cloned().collect::<Vec<_>>();
        let lists = lists
            .into_iter()
            .map(|list| {
                let mut places = list
                    .iter()
                    .map(|id| watched.binary_search(id).expect("collected above") as u32)
                    .collect::<Vec<_>>();
                places.sort_unstable();
                Arc::<[u32]>::from(places)
            })
            .collect::<Vec<_>>();
        let mut groups = Map::<String, Vec<Assignment>>::new();
        for (id, a, profile, list) in assigned {
            let phase = a.phase.unwrap_or_else(|| {
                if profile.stagger {
                    let b = blake3::hash(id.as_bytes());
                    u32::from_le_bytes(b.as_bytes()[..4].try_into().unwrap())
                } else {
                    0
                }
            });
            groups
                .entry(a.profile.clone())
                .or_default()
                .push(Assignment {
                    id: id.clone(),
                    targets: lists[list].clone(),
                    phase,
                });
        }
        Some(Self {
            world: p.game.id.clone(),
            sight: p.game.environment.atmosphere.clone().filter(|a| a.sight),
            weather: (&p.game.environment).into(),
            config,
            groups,
            watched,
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
            validate_config(&self.config)?;
        }
        for id in actor_ids(&self.config) {
            // A level catalog validates all targets before partitioning.
            // Scope::generation rejects unloaded actors during observation.
            if game.level.is_none() && !game.poses.contains_key(id) {
                return Err(format!("npc: {id} needs an actor with Driver or Body"));
            }
        }
        Ok(())
    }
}
