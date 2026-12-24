//! Build a total, single-owner mapping before creating any runtime objects.
//! A child always follows its root. An omitted root belongs to the opening level.
use super::*;

#[derive(Clone, Debug)]
pub struct Layout {
    /// None denotes an explicitly shared template.
    pub owners: Map<String, Option<String>>,
    pub(super) directory: Option<window::Directory>,
    /// Streamed roots assigned by position, with their cell address.
    pub(super) placed: Map<String, cells::Address>,
}
fn assign(
    roots: &Map<&str, &crate::Entity>,
    owners: &mut Map<String, Option<String>>,
    root: &str,
    owner: Option<&str>,
) -> Result<()> {
    if !roots.contains_key(root) {
        return Err(format!("{root} is not a scene root"));
    }
    let next = owner.map(str::to_owned);
    if let Some(first) = owners.insert(root.into(), next.clone())
        && first != next
    {
        return Err(format!(
            "{root} belongs to more than one scene. Declare shared roots only in shared"
        ));
    }
    Ok(())
}
impl Layout {
    pub fn new(p: &Project, c: &Config) -> Result<Self> {
        let stream = c.cells.as_ref().and_then(|g| g.stream.as_ref().map(|s| (g, s)));
        let limit = if stream.is_some() { super::stream::MAX_NAMED } else { MAX_SCENES };
        if c.version != 1
            || !(1..=limit).contains(&c.scenes.len())
            || !c.scenes.contains_key(&c.initial)
            || !c.scenes.keys().all(|k| label(k))
        {
            return Err(format!(
                "levels needs version 1, one to {limit} named scenes and an existing initial ID"
            ));
        }
        if c.references.len() > MAX_REFERENCES
            || !(1..=MAX_LEAD).contains(&c.lead_ticks)
            || c.cancel_input
                .as_deref()
                .is_some_and(|k| !label(k) || k == "uiEvents")
        {
            return Err(format!(
                "levels permits up to {MAX_REFERENCES} references, 1–{MAX_LEAD} leadTicks and an optional cancelInput action"
            ));
        }
        let entities = p
            .scene
            .entities
            .iter()
            .map(|e| (e.id.as_str(), e))
            .collect::<Map<_, _>>();
        let roots = entities
            .iter()
            .filter(|(_, e)| e.parent.is_none())
            .map(|(&k, &v)| (k, v))
            .collect::<Map<_, _>>();
        let mut owners = Map::new();
        for root in &c.shared {
            assign(&roots, &mut owners, root, None)?;
        }
        for (level, s) in &c.scenes {
            if s.tags.iter().any(|tag| !label(tag)) {
                return Err(format!("{level}: tags must be valid IDs"));
            }
            for root in &s.roots {
                assign(&roots, &mut owners, root, Some(level))?;
            }
            if !s.tags.is_empty() {
                let tags = s.tags.iter().collect::<Set<_>>();
                for (root, e) in &roots {
                    if e.tags.iter().any(|t| tags.contains(t)) {
                        assign(&roots, &mut owners, root, Some(level))?;
                    }
                }
            }
        }
        let mut placed = Map::new();
        let named = stream.map(|(g, _)| g.origins.iter().map(|(k, v)| (*v, k)).collect::<Map<_, _>>()).unwrap_or_default();
        for (root, e) in &roots {
            if owners.contains_key(*root) {
                continue;
            }
            let owner = match stream {
                Some((g, s)) if s.assign => {
                    let start = *g.origins.get(&c.initial).ok_or("cells.origins needs the opening level")?;
                    let at = cells::Address::new(start, e.components.transform.translation, g.size)?;
                    let name = named.get(&at.cell).map_or_else(|| super::stream::name(at.cell), |k| (*k).clone());
                    placed.insert((*root).to_owned(), at);
                    name
                }
                _ => c.initial.clone(),
            };
            owners.insert((*root).into(), Some(owner));
        }
        for (id, e) in &entities {
            if e.parent.is_none() {
                continue;
            }
            let mut owner = *e;
            let mut visited = Set::new();
            visited.insert(*id);
            while let Some(k) = owner.parent.as_deref() {
                if !visited.insert(k) {
                    return Err(format!("{id}: parent cycle detected at {k}"));
                }
                owner = entities
                    .get(k)
                    .ok_or_else(|| format!("{id}: missing parent {k}"))?;
            }
            owners.insert((*id).into(), owners[&owner.id].clone());
        }
        for id in &c.references {
            if !label(id) || !owners.contains_key(id) {
                return Err(format!("missing or invalid level reference {id}"));
            }
        }
        let directory = if let Some(grid) = &c.cells {
            grid.validate(p, c, &owners)?;
            Some(window::Directory::new(p, c, grid, &owners)?)
        } else {
            None
        };
        Ok(Self { owners, directory, placed })
    }
    pub fn includes(&self, id: &str, level: &str) -> bool {
        self.owners
            .get(id)
            .is_some_and(|owner| owner.as_ref().is_none_or(|s| s == level))
    }
    pub(super) fn context(&self, p: &Project, c: &Config, level: &str) -> Result<Context> {
        let references = c
            .references
            .iter()
            .map(|id| (id.clone(), self.owners[id].clone()))
            .collect();
        Ok(Context {
            members: self
                .owners
                .keys()
                .filter(|id| self.includes(id, level))
                .count(),
            cells: c
                .cells
                .as_ref()
                .map(|g| cells::Plan::new(g, &self.owners, level)),
            id: level.into(),
            world: p.game.id.clone(),
            names: c.scenes.keys().cloned().collect(),
            shared: c.shared.iter().cloned().collect(),
            references,
            inactive_animation: if p
                .assets
                .values()
                .any(|a| a.settings.get(crate::visual::bones::asset::FIELD).is_some())
            {
                self.owners
                    .keys()
                    .filter(|id| !self.includes(id, level))
                    .map(|id| crate::plugin::entity_key(id))
                    .collect()
            } else {
                Default::default()
            },
            lead_ticks: c.lead_ticks,
            cancel_input: c.cancel_input.clone(),
            stream: None,
        })
    }
    fn camera<'a>(&self, p: &'a Project, level: &str, d: &Definition) -> Result<&'a str> {
        let camera = p
            .scene
            .entities
            .iter()
            .filter(|e| e.components.camera.is_some() && self.includes(&e.id, level))
            .filter(|e| d.camera.as_ref().is_none_or(|id| *id == e.id))
            .min_by_key(|e| self.owners[&e.id].is_none());
        camera
            .map(|e| e.id.as_str())
            .ok_or_else(|| format!("{level}: missing opening Camera in the level or shared roots"))
    }
    pub fn project(&self, p: &Project, c: &Config, level: &str) -> Result<Project> {
        self.project_with_ground(p, c, level, None)
    }
    pub(crate) fn project_with_ground(
        &self,
        p: &Project,
        c: &Config,
        level: &str,
        prepared: Option<&Stage>,
    ) -> Result<Project> {
        let d = c
            .scenes
            .get(level)
            .ok_or_else(|| format!("unknown level {level}"))?;
        let camera = self.camera(p, level, d)?;
        let mut entities = p
            .scene
            .entities
            .iter()
            .filter(|e| self.includes(&e.id, level))
            .cloned()
            .collect::<Vec<_>>();
        if let Some(index) = entities.iter().position(|e| e.id == camera) {
            // Preserve ordering of all other entities, including lights.
            entities[..=index].rotate_right(1)
        }
        let mut game = p.game.clone();
        let play = game.play.as_mut().ok_or("levels require game.play")?;
        play.levels = None;
        play.state = opening_state_for_budgets(play, d, &p.budgets())?;
        if let Some(config) = &d.navigation {
            play.navigation = Some(config.clone())
        }
        play.physics
            .joints
            .retain(|j| self.includes(&j.a, level) && self.includes(&j.b, level));
        if let Some(t) = &d.terrain {
            game.terrain = Some(t.clone())
        }
        if let (Some(grid), Some(dir)) = (&c.cells, &self.directory)
            && let Some(tiles) = grid.terrain
        {
            // Reuse the checked lattice already prepared for this run. A
            // speculative miss takes exactly the same deterministic path.
            game.terrain = Some(
                match prepared.filter(|s| {
                    s.level.as_ref().is_some_and(|a| a.id == level)
                        && s.terrain
                            .cell_patch
                            .as_ref()
                            .is_some_and(|w| w.origin == grid.origins[level])
                }) {
                    Some(stage) => stage.terrain.clone(),
                    None => tiles.build(p, c, dir, grid, level)?,
                },
            );
        }
        if c.cells.as_ref().is_some_and(|g|g.collision.is_some()){
            let solids=self.project_solids(p,c,level,game.terrain());
            game.play.as_mut().unwrap().cell_solids=solids;
        }
        if let Some(e) = &d.environment {
            game.environment = e.clone()
        }
        game.scene = level.into();
        let scene = crate::Scene {
            schema: p.scene.schema,
            scene: level.into(),
            entities,
            instances: Map::new(),
            prefabs: Map::new(),
            prefab_trees: Map::new(),
            recipes: Map::new(),
            places: Default::default(),
        };
        Ok(Project {
            game,
            scene,
            documents: p.documents.clone(),
            assets: p.assets.clone(),
            material_functions: p.material_functions.clone(),
            materials: p.materials.clone(),
            material_instances: p.material_instances.clone(),
            kits: p.kits.clone(),
            scripts: p.scripts.clone(),
            routes: Map::new(),
            ui: Value::Null,
        })
    }
}
#[allow(dead_code)]
pub(super) fn opening_state(play: &crate::Play, d: &Definition) -> Result<Value> {
    opening_state_for_budgets(play, d, &crate::ResolvedBudgets::default())
}
pub(super) fn opening_state_for_budgets(
    play: &crate::Play,
    d: &Definition,
    budgets: &crate::ResolvedBudgets,
) -> Result<Value> {
    let mut v = if play.state.is_null() {
        json!({})
    } else {
        play.state.clone()
    };
    v.as_object_mut()
        .ok_or("game.play.state must be an object")?
        .extend(d.state.clone());
    crate::state_size::check_for_budgets(
        "level opening state (play.state with the level's state)",
        &v,
        32,
        budgets,
    )?;
    Ok(v)
}

impl Config {
    pub fn validate_project(&self, p: &Project) -> Result<()> {
        let layout = Layout::new(p, self)?;
        if let Some(grid) = &self.cells
            && let Some(tiles) = grid.terrain
        {
            tiles.validate_seams(p, self, grid)?;
        }
        let play = p.game.play.as_ref().ok_or("levels require game.play")?;
        if let Some(npc) = &play.npc {
            npc.validate_project(p)?;
        }
        let budgets = p.budgets();
        for (name, d) in &self.scenes {
            layout.camera(p, name, d)?;
            if let Some(t) = &d.terrain {
                t.validate().map_err(|e| format!("{name}.terrain: {e}"))?;
                t.check_assets(p)
                    .map_err(|e| format!("{name}.terrain: {e}"))?;
            }
            if let Some(dry) = p
                .game
                .plugin_configs
                .get("ocean")
                .and_then(|v| v.get("dry"))
                .and_then(Value::as_array)
            {
                for deck in dry {
                    if let Some(id) = deck.get("follow").and_then(Value::as_str) {
                        if !p.by_id(id).is_some_and(|e| e.components.body.is_some()) {
                            return Err(format!("hydrology deck requires Body {id}"));
                        }
                        if !layout.includes(id, name) {
                            return Err(format!("{name}: dry deck body {id} is unloaded"));
                        }
                    }
                }
            }
            if let Some(e) = &d.environment {
                e.validate_level(p)
                    .map_err(|e| format!("{name}.environment: {e}"))?
            }
            let mut opening = opening_state_for_budgets(play, d, &budgets).map_err(|e| format!("{name}: {e}"))?;
            if let Some(schema) = play.sdk.as_ref().and_then(|s| s.state_schema.as_ref()) {
                schema.check(&format!("{name}.state"), &mut opening)?;
            }
        }
        let bodies = p
            .scene
            .entities
            .iter()
            .filter(|e| e.components.body.is_some())
            .map(|e| &e.id)
            .collect::<Set<_>>();
        for j in &play.physics.joints {
            if !bodies.contains(&j.a)
                || !bodies.contains(&j.b)
                || !self
                    .scenes
                    .keys()
                    .any(|s| layout.includes(&j.a, s) && layout.includes(&j.b, s))
            {
                return Err(format!(
                    "joint {} ↔ {} needs two bodies in the same level",
                    j.a, j.b
                ));
            }
        }
        let sg = p.uses_scene_graph();
        for e in &p.scene.entities {
            if !sg
                && e.parent.is_some()
                && (e.components.driver.is_some()
                    || e.components
                        .body
                        .as_ref()
                        .is_some_and(|b| b.kind != crate::BodyKind::Static))
            {
                return Err(format!("{}: Driver and Body require a scene root", e.id));
            }
            if let Some(light) = &e.components.light {
                for target in light.emissive.iter() {
                    if self
                        .scenes
                        .keys()
                        .any(|s| layout.includes(&e.id, s) && !layout.includes(target, s))
                    {
                        return Err(format!("{}: light target {target} may be unloaded", e.id));
                    }
                }
            }
        }
        Ok(())
    }
}
