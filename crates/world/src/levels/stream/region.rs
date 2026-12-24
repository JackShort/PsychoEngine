//! The authoritative projection of a live set: shared roots plus every live
//! cell in one frame, one ground patch and one stage. The stage is a pure
//! function of the stream record, so an incremental update, a background build
//! and a fresh build produce the exact same simulation.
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

/// Pure cached state of the last built region on a `World`, enabling
/// incremental stage, terrain, and navigation updates without full rebuilds.
pub(super) struct CachedRegion {
    pub origin: Cell,
    pub span: u32,
    pub nav: Navigation,
}

/// Cells per edge of a patch centred on `origin` that covers `cells` on `origin`'s stratum.
fn span(origin: Cell, cells: &[Cell]) -> u32 {
    let r = cells
        .iter()
        .filter(|c| c[1] == origin[1])
        .map(|c| c[0].abs_diff(origin[0]).max(c[2].abs_diff(origin[2])))
        .max()
        .unwrap_or(0);
    2 * r + 1
}

/// The ground of a patch, which goes on past it wherever the origin is: a shared body can be
/// anywhere.
fn ground(w: &Arc<World>, origin: Cell, span: u32) -> Result<crate::Terrain> {
    let mut ground = w.ground(origin, span)?;
    if let Some(patch) = &mut ground.cell_patch {
        patch.beyond.0 = Some(Arc::downgrade(w));
    }
    Ok(ground)
}

/// True when any cell-owned entity requires full `Stage::from_project` / `Navigation::cook`
/// subsystem reconstruction (legacy colliders, NPCs, ragdolls, extensions, or animated clips).
fn needs_full_stage(p: &Project, entities: &[crate::Entity], shared_count: usize) -> bool {
    let play = p.game.play.as_ref();
    if play.is_some_and(|v| v.npc.is_some() || !v.physics.ragdolls.is_empty()) {
        return true;
    }
    let has_anim = play.is_some_and(|v| !v.animation.is_empty());
    entities[shared_count..].iter().any(|e| {
        let c = &e.components;
        c.collider.is_some()
            || !c.plugin_data.is_empty()
            || c.ragdoll.is_some()
            || c.policy.is_some()
            || c.spot.is_some()
            || (has_anim && c.visual.as_ref().is_some_and(|v| v.clip.is_some() || v.kind == "model"))
    })
}

fn collect_entities(w: &World, live: &Live) -> Result<(Vec<crate::Entity>, usize)> {
    let p = &w.project;
    let size = w.size();
    let cells = live.cells();
    let skip = live.absent.iter().cloned().collect::<Set<_>>();
    let mut entities = w
        .shared
        .iter()
        .map(|&i| {
            let mut e = p.scene.entities[i].clone();
            // Only a pose moves along when the frame origin moves, so shared scenery needs one too.
            if w.scenery.contains(&i) {
                e.components.driver = Some(crate::Driver { receive: Some(false), ..Default::default() });
            }
            e
        })
        .collect::<Vec<_>>();
    if let Some(index) = entities.iter().position(|e| e.components.camera.is_some()) {
        entities[..=index].rotate_right(1)
    }
    let shared_count = entities.len();
    for &c in &cells {
        let content = w.content(c)?;
        entities.extend(content.placed(live.origin, size, &skip));
    }
    for id in &live.visitors {
        let home = w.home(id).ok_or_else(|| format!("visitor {id} has no home cell"))?;
        let content = w.content(home)?;
        let &(i, end) = content
            .trees
            .iter()
            .find(|&&(i, _)| content.entities[i].id == *id)
            .ok_or("visitor missing from its cell")?;
        for (k, e) in content.entities[i..end].iter().enumerate() {
            let mut e = e.clone();
            if k == 0 {
                e.components.transform.translation = [0., e.components.transform.translation[1], 0.];
            }
            entities.push(e)
        }
    }
    Ok((entities, shared_count))
}

fn make_project(
    w: &World,
    entities: Vec<crate::Entity>,
    terrain: crate::Terrain,
    initial: Option<&str>,
) -> Result<(Project, Option<crate::navigation::walk::Config>)> {
    let p = &w.project;
    let mut game = p.game.clone();
    let play = game.play.as_mut().ok_or("levels require game.play")?;
    play.levels = None;
    let navigation = play.navigation.take();
    if let Some(name) = initial {
        let d = w.levels.scenes.get(name).cloned().unwrap_or_default();
        play.state = layout::opening_state_for_budgets(play, &d, &p.budgets())?;
    }
    let shared_ids = entities.iter().map(|e| e.id.as_str()).collect::<Set<_>>();
    play.physics
        .joints
        .retain(|j| shared_ids.contains(j.a.as_str()) && shared_ids.contains(j.b.as_str()));
    game.terrain = Some(terrain);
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
            places: Default::default(),
        },
        documents: p.documents.clone(),
        assets: p.assets.clone(),
        material_functions: p.material_functions.clone(),
        materials: p.materials.clone(),
        material_instances: p.material_instances.clone(),
        kits: p.kits.clone(),
        scripts: p.scripts.clone(),
        routes: Map::new(),
        ui: Value::Null,
    };
    Ok((project, navigation))
}

fn clearance_only(p: &Project, terrain: &crate::Terrain) -> Option<Arc<crate::navigation::Clearance>> {
    // Only bake 2D Clearance when legacy 2D path/sight queries can read it
    // (SDK legacy path queries, or projects without 3D walk nav).
    let play = p.game.play.as_ref();
    if play.is_some_and(|v| v.navigation.is_some() && v.sdk.is_none()) {
        return None;
    }
    let mut game = p.game.clone();
    game.play = None;
    game.terrain = Some(terrain.clone());
    let dummy = Project {
        game,
        scene: crate::Scene {
            schema: p.scene.schema,
            scene: p.game.scene.clone(),
            entities: vec![],
            instances: Map::new(),
            prefabs: Map::new(),
            prefab_trees: Map::new(),
            recipes: Map::new(),
            places: Default::default(),
        },
        documents: Map::new(),
        assets: Map::new(),
        material_functions: Map::new(),
        materials: Map::new(),
        material_instances: Map::new(),
        kits: Map::new(),
        scripts: Map::new(),
        routes: Map::new(),
        ui: Value::Null,
    };
    Navigation::cook(&dummy).ground
}

impl Region {
    /// Projected project and stage for a stream record. `initial` names the
    /// level whose opening state a new runtime starts with.
    /// When `initial` is `None` and a prior region is cached on `w`, updates
    /// stage, terrain, and joined navigation incrementally while producing
    /// bit-identical simulation state to `build_fresh`.
    pub fn build(w: &Arc<World>, live: &Live, initial: Option<&str>) -> Result<(Project, Navigation)> {
        if initial.is_none()
            && let Some(built) = Self::build_incremental(w, live)?
        {
            return Ok(built);
        }
        Self::build_fresh(w, live, initial)
    }

    /// Full from-scratch build of the projected region, used on initial open,
    /// cold cache misses, and parity tests.
    pub fn build_fresh(w: &Arc<World>, live: &Live, initial: Option<&str>) -> Result<(Project, Navigation)> {
        let started = now_ms();
        let cells = live.cells();
        let (entities, shared_count) = collect_entities(w, live)?;
        let members = entities.len();
        let span = span(live.origin, &cells);
        let n = w.tiles.segments;
        if span * n + 3 > 4097 {
            return Err(format!(
                "a live region of {span} cells per edge exceeds the 4097-sample ground patch. Lower cells.stream release or cells.terrain.segments"
            ));
        }
        let terrain = ground(w, live.origin, span)?;
        let cell_extras = needs_full_stage(&w.project, &entities, shared_count);
        let (project, navigation) = make_project(w, entities, terrain, initial)?;
        let mut nav = if !cell_extras && w.project.game.play.as_ref().is_some_and(|v| v.navigation.is_some() && v.sdk.is_none()) {
            // Skip unused 2D Clearance::bake in 3D play.navigation streamed worlds.
            Navigation {
                stage: Some(Arc::new(crate::Stage::from_project(&project))),
                ground: None,
                solids: vec![],
                sensors: vec![],
            }
        } else {
            Navigation::cook(&project)
        };
        let walk = match &navigation {
            Some(config) => content::assemble_with_terrain(w, live, config, Some(project.game.terrain()))?,
            None => None,
        };
        let stage = nav.stage.as_mut().ok_or("streaming requires a gameplay stage")?;
        let stage = Arc::make_mut(stage);
        stage.walk = Ok(walk);
        let key = live.key();
        let stats = json!({
            "cells": cells.len(),
            "entities": project.scene.entities.len(),
            "actors": stage.actors.len(),
            "span": span,
            "groundSamples": (span * n + 3).pow(2),
            "incremental": false,
            "buildMs": now_ms() - started
        });
        let region = Arc::new(Region { world: w.clone(), origin: live.origin, cells, key, span, stats });
        stage.level = Some(region.context(members)?);
        if !cell_extras {
            *w.region_cache.lock().unwrap() = Some(CachedRegion {
                origin: live.origin,
                span,
                nav: nav.clone(),
            });
        }
        Ok((project, nav))
    }

    fn build_incremental(w: &Arc<World>, live: &Live) -> Result<Option<(Project, Navigation)>> {
        let prev = {
            let guard = w.region_cache.lock().unwrap();
            let Some(cached) = guard.as_ref() else {
                return Ok(None);
            };
            (cached.origin, cached.span, cached.nav.clone())
        };
        let started = now_ms();
        let cells = live.cells();
        let (entities, shared_count) = collect_entities(w, live)?;
        if needs_full_stage(&w.project, &entities, shared_count) {
            return Ok(None);
        }
        let members = entities.len();
        let span = span(live.origin, &cells);
        let n = w.tiles.segments;
        if span * n + 3 > 4097 {
            return Err(format!(
                "a live region of {span} cells per edge exceeds the 4097-sample ground patch. Lower cells.stream release or cells.terrain.segments"
            ));
        }
        let (prev_origin, prev_span, mut nav) = prev;
        let same_patch = prev_origin == live.origin && prev_span == span;
        let terrain = if same_patch {
            nav.stage
                .as_ref()
                .ok_or("streaming requires a gameplay stage")?
                .terrain
                .clone()
        } else {
            ground(w, live.origin, span)?
        };
        let ground = if same_patch {
            nav.ground.clone()
        } else {
            clearance_only(&w.project, &terrain)
        };
        let play_nav = w
            .project
            .game
            .play
            .as_ref()
            .and_then(|p| p.navigation.as_ref());
        let prev_walk = nav
            .stage
            .as_ref()
            .and_then(|s| s.walk.as_ref().ok())
            .and_then(|w| w.as_deref());
        let walk = match (play_nav, prev_walk) {
            (Some(config), Some(prev_mesh)) => {
                content::update_with_terrain(prev_mesh, w, live, config, Some(&terrain))?
            }
            (Some(config), None) => {
                content::assemble_with_terrain(w, live, config, Some(&terrain))?
            }
            (None, _) => None,
        };
        nav.ground = ground;
        let stage = nav.stage.as_mut().ok_or("streaming requires a gameplay stage")?;
        let stage = Arc::make_mut(stage);
        stage.update_stream(&w.project, &entities, terrain.clone(), Ok(walk));
        let key = live.key();
        let stats = json!({
            "cells": cells.len(),
            "entities": entities.len(),
            "actors": stage.actors.len(),
            "span": span,
            "groundSamples": (span * n + 3).pow(2),
            "incremental": true,
            "buildMs": now_ms() - started
        });
        let region = Arc::new(Region { world: w.clone(), origin: live.origin, cells, key, span, stats });
        stage.level = Some(region.context(members)?);
        *w.region_cache.lock().unwrap() = Some(CachedRegion {
            origin: live.origin,
            span,
            nav: nav.clone(),
        });
        let (project, _) = make_project(w, entities, terrain, None)?;
        Ok(Some((project, nav)))
    }

    fn context(self: &Arc<Self>, members: usize) -> Result<Context> {
        let w = &self.world;
        let p = &w.project;
        let c = &w.levels;
        let tracks = w
            .grid
            .tracks
            .iter()
            .map(|(id, t)| (id.clone(), w.owners[&t.entity].clone().unwrap_or_default()))
            .collect();
        Ok(Context {
            cells: Some(cells::Plan { grid: w.grid.clone(), origin: self.origin, neighbors: vec![], owners: tracks }),
            members,
            id: w.name(self.origin),
            world: p.game.id.clone(),
            names: c.scenes.keys().cloned().collect(),
            shared: c.shared.iter().cloned().collect(),
            references: c
                .references
                .iter()
                .map(|id| (id.clone(), w.owners.get(id).cloned().flatten()))
                .collect(),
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
    // The named cell's own opening state, as in a world without streaming. An
    // implicit cell has none and opens with the project's.
    let (project, nav) = Region::build(world, &live, Some(&world.name(origin)))?;
    Ok((project, nav, live))
}

/// A fresh runtime for an opened region, used by scripted transitions.
pub(crate) fn arcade_with_seed(
    active: &Project,
    nav: Navigation,
    live: Live,
    seed: u32,
) -> Result<(crate::Arcade, Navigation)> {
    let stage = nav.stage.as_deref().ok_or("missing region stage")?;
    let mut game = crate::Arcade::start_with_seed(
        active,
        stage,
        active.game.play.as_ref().ok_or("missing play contract")?,
        seed,
    )?;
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
    terrain.water = crate::Water::Dry;
    game.terrain = Some(terrain);
    if let Some(play) = game.play.as_mut() {
        play.navigation = None;
    }
    Ok(Project {
        game,
        scene: crate::Scene {
            schema: p.scene.schema,
            scene: id.into(),
            entities,
            instances: Map::new(),
            prefabs: p.scene.prefabs.clone(),
            prefab_trees: p.scene.prefab_trees.clone(),
            recipes: Map::new(),
            places: Default::default(),
        },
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
