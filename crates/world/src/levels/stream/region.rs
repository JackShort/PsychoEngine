//! The authoritative projection of a live set: shared roots plus every live
//! cell in one frame, one ground patch and one stage. The stage is a pure
//! function of the stream record, so a background build and an on-demand
//! build produce the same simulation.
use super::*;
use crate::Navigation;

#[derive(Debug)]
pub struct Region {
    pub world: Arc<World>,
    pub origin: Cell,
    pub cells: Vec<Cell>,
    pub key: String,
    /// Cells per edge of the ground patch.
    pub span: u32,
    pub stats: Value,
}

/// Cells per edge of a patch centred on `origin` that covers `cells`.
fn span(origin: Cell, cells: &[Cell]) -> u32 {
    let r = cells
        .iter()
        .filter(|c| c[1] == origin[1])
        .map(|c| c[0].abs_diff(origin[0]).max(c[2].abs_diff(origin[2])))
        .max()
        .unwrap_or(0);
    2 * r + 1
}

impl Region {
    /// Projected project and stage for a stream record.
    pub fn build(w: &Arc<World>, live: &Live, initial: Option<&str>) -> Result<(Project, Navigation)> {
        let started = now_ms();
        let p = &w.project;
        let size = w.size();
        let cells = live.cells();
        let skip = live.absent.iter().cloned().collect::<Set<_>>();
        let mut entities = w.shared.iter().map(|&i| p.scene.entities[i].clone()).collect::<Vec<_>>();
        if let Some(index) = entities.iter().position(|e| e.components.camera.is_some()) {
            entities[..=index].rotate_right(1)
        }
        let mut members = entities.len();
        let mut contents = vec![];
        for &c in &cells {
            let content = w.content(c)?;
            entities.extend(content.placed(live.origin, size, &skip));
            contents.push(content);
        }
        for id in &live.visitors {
            let home = w.home(id).ok_or_else(|| format!("visitor {id} has no home cell"))?;
            let content = w.content(home)?;
            let &(i, end) = content.trees.iter().find(|&&(i, _)| content.entities[i].id == *id).ok_or("visitor missing from its cell")?;
            for (k, e) in content.entities[i..end].iter().enumerate() {
                let mut e = e.clone();
                if k == 0 {
                    e.components.transform.translation = [0., e.components.transform.translation[1], 0.];
                }
                entities.push(e)
            }
        }
        members = entities.len().max(members);
        let span = span(live.origin, &cells);
        let n = w.tiles.segments;
        if span * n + 3 > 513 {
            return Err(format!("a live region of {span} cells per edge exceeds the 513-sample ground patch. Lower cells.stream release or cells.terrain.segments"));
        }
        let mut game = p.game.clone();
        let play = game.play.as_mut().ok_or("levels require game.play")?;
        play.levels = None;
        let navigation = play.navigation.take();
        if let Some(name) = initial {
            let d = w.levels.scenes.get(name).cloned().unwrap_or_default();
            play.state = layout::opening_state(play, &d)?;
        }
        let shared_ids = entities.iter().map(|e| e.id.as_str()).collect::<Set<_>>();
        play.physics.joints.retain(|j| shared_ids.contains(j.a.as_str()) && shared_ids.contains(j.b.as_str()));
        game.terrain = Some(w.ground(live.origin, span)?);
        game.scene = w.levels.initial.clone();
        let project = Project {
            game,
            scene: crate::Scene {
                schema: p.scene.schema,
                scene: w.levels.initial.clone(),
                entities,
                instances: Map::new(),
                prefabs: Map::new(),
                prefab_trees: Map::new(),
                recipes: Map::new(),
            },
            documents: p.documents.clone(),
            assets: p.assets.clone(),
            kits: p.kits.clone(),
            scripts: p.scripts.clone(),
            routes: Map::new(),
            ui: Value::Null,
        };
        let mut nav = Navigation::cook(&project);
        let walk = match &navigation {
            Some(config) => content::assemble(w, live, config)?,
            None => None,
        };
        let stage = nav.stage.as_mut().ok_or("streaming requires a gameplay stage")?;
        let stage = Arc::make_mut(stage);
        stage.walk = Ok(walk);
        let key = live.key();
        let stats = json!({"cells":cells.len(),"entities":project.scene.entities.len(),"actors":stage.actors.len(),
            "span":span,"groundSamples":(span*n+3).pow(2),"buildMs":now_ms()-started});
        let region = Arc::new(Region { world: w.clone(), origin: live.origin, cells, key, span, stats });
        stage.level = Some(region.context(members)?);
        Ok((project, nav))
    }
    fn context(self: &Arc<Self>, members: usize) -> Result<Context> {
        let w = &self.world;
        let p = &w.project;
        let c = &w.levels;
        let tracks = w.grid.tracks.iter().map(|(id, t)| (id.clone(), w.owners[&t.entity].clone().unwrap_or_default())).collect();
        Ok(Context {
            cells: Some(cells::Plan { grid: w.grid.clone(), origin: self.origin, neighbors: vec![], owners: tracks }),
            members,
            id: w.name(self.origin),
            world: p.game.id.clone(),
            names: c.scenes.keys().cloned().collect(),
            shared: c.shared.iter().cloned().collect(),
            references: c.references.iter().map(|id| (id.clone(), w.owners.get(id).cloned().flatten())).collect(),
            inactive_animation: Default::default(),
            lead_ticks: c.lead_ticks,
            cancel_input: c.cancel_input.clone(),
            stream: Some(self.clone()),
        })
    }
    /// The level a transition or a script names, as a cell.
    pub fn resolve(&self, name: &str) -> Option<Cell> {
        self.world.cell(name)
    }
}

/// Open a streamed world centred on a named cell.
pub(crate) fn open(p: &Project, at: &str) -> Result<(Project, Navigation, Live)> {
    let world = Arc::new(World::new(Arc::new(p.clone()))?);
    open_in(&world, at)
}
pub(crate) fn open_in(world: &Arc<World>, at: &str) -> Result<(Project, Navigation, Live)> {
    let origin = world.cell(at).ok_or_else(|| format!("unknown level {at}"))?;
    let size = world.size();
    let focus = match &world.grid.focus {
        Some(id) => world.project.by_id(id).map(|e| e.components.transform.translation).ok_or("missing stream focus")?,
        None => world
            .project
            .scene
            .entities
            .iter()
            .find(|e| e.components.camera.is_some())
            .map(|e| e.components.transform.translation)
            .unwrap_or([0.; 3]),
    };
    let live = Live::open(world, origin, &[Address::new(origin, focus, size)?]);
    let (project, nav) = Region::build(world, &live, Some(&world.levels.initial))?;
    Ok((project, nav, live))
}

/// A fresh runtime for an opened region, used by scripted transitions.
pub(crate) fn arcade(active: &Project, nav: Navigation, live: Live) -> Result<(crate::Arcade, Navigation)> {
    let stage = nav.stage.as_deref().ok_or("missing region stage")?;
    let mut game = crate::Arcade::start(active, stage, active.game.play.as_ref().ok_or("missing play contract")?)?;
    game.level.as_mut().ok_or("missing streamed level")?.stream = Some(live);
    Ok((game, nav))
}

/// What the main render pipeline draws for a streamed world: the shared
/// roots and no ground. The cell renderer draws ground, cells and far field.
pub fn shell(w: &Arc<World>, id: &str) -> Result<Project> {
    let p = &w.project;
    w.cell(id).ok_or_else(|| format!("unknown level {id}"))?;
    let mut entities = w.shared.iter().map(|&i| p.scene.entities[i].clone()).collect::<Vec<_>>();
    if let Some(index) = entities.iter().position(|e| e.components.camera.is_some()) {
        entities[..=index].rotate_right(1)
    }
    let mut game = p.game.clone();
    game.scene = id.into();
    let mut terrain = p.game.terrain().clone();
    terrain.form = crate::terrain::Landform::Void;
    terrain.paths.clear();
    terrain.surfaces = None;
    terrain.hydrology = None;
    terrain.water = crate::Water::Dry;
    game.terrain = Some(terrain);
    if let Some(play) = game.play.as_mut() {
        play.navigation = None;
    }
    Ok(Project {
        game,
        scene: crate::Scene { schema: p.scene.schema, scene: id.into(), entities, instances: Map::new(), prefabs: p.scene.prefabs.clone(), prefab_trees: p.scene.prefab_trees.clone(), recipes: Map::new() },
        documents: p.documents.clone(),
        assets: p.assets.clone(),
        kits: p.kits.clone(),
        scripts: p.scripts.clone(),
        routes: Map::new(),
        ui: Value::Null,
    })
}
