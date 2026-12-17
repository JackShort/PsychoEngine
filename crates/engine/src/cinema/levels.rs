//! Resolve one presentation per visited level. Project-wide catalog order
//! is not render order. A committed transition can rotate the first camera,
//! renumber local objects, change terrain and bring in scenery from neighbors.
use super::*;
use clock::{Pose, Subject};
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Track {
    pub scenes: Vec<Scene>,
    frames: Vec<Key>,
    changes: Vec<Change>,
    moving_samples: usize,
    rig_bytes: usize,
}

#[derive(Clone, Copy)]
struct Key {
    scene: usize,
    ordinal: usize,
    entered: u32,
}

#[derive(Clone, Serialize)]
pub(super) struct Change {
    pub level: String,
    pub tick: u32,
}

pub(super) struct Scene {
    projection: Option<Project>,
    pub rigs: acting::Catalog,
    pub shapes: BTreeMap<String, framing::Shape>,
    pub obstacles: clearance::Moving,
    pub light_count: usize,
    subjects: BTreeMap<String, Subject>,
    recorded: usize,
}

pub(super) struct Layout<'a> {
    pub source: &'a Project,
    pub seq: &'a Sequence,
    pub models: Option<acting::Source<'a>>,
    pub bindings: BTreeMap<String, framing::Binding>,
    pub clearance: bool,
    pub ticks: u32,
}

impl Scene {
    pub fn project<'a>(&'a self, source: &'a Project) -> &'a Project {
        self.projection.as_ref().unwrap_or(source)
    }
    pub fn id(&self) -> Option<&str> {
        self.projection.as_ref().map(|p| p.scene.scene.as_str())
    }
    fn path(source: &Project, meta: &Path, id: &str) -> Result<PathBuf> {
        let config = world::levels::config(source).context("missing film level catalog")?;
        let base = crate::levels::prefix(config, id);
        project::local(
            meta.parent().context("missing scene folder")?,
            &format!("{base}scenery.json"),
        )
    }
    pub fn meta(&self, source: &Project, meta: &Path) -> Result<PathBuf> {
        match self.id() {
            Some(id) => Self::path(source, meta, id),
            None => Ok(meta.to_path_buf()),
        }
    }
    fn new(layout: &Layout<'_>, run: &world::Run) -> Result<Self> {
        let mut projection = run
            .active_level()
            .map(|v| run.level_presentation(&v.id).map_err(anyhow::Error::msg))
            .transpose()?;
        let p = projection.as_ref().unwrap_or(layout.source);
        let local = |entity: &str| p.by_id(entity).is_some();
        let rigs = if projection.is_none() || !acting::needed(layout.seq) {
            acting::Catalog::new(p, layout.seq, layout.models)?
        } else {
            let mut scope = layout.seq.clone();
            scope.bindings.retain(|_, b| local(&b.entity));
            for shot in &mut scope.shots {
                shot.actors.retain(|entity, _| local(entity));
            }
            let source = layout
                .models
                .context("level rig controls require a sealed build")?;
            let meta = Self::path(layout.source, source.meta, &p.scene.scene)?;
            acting::Catalog::new(
                p,
                &scope,
                Some(acting::Source {
                    meta: &meta,
                    authored: source.authored,
                }),
            )?
        };
        let mut shapes = BTreeMap::new();
        let mut subjects = BTreeMap::new();
        for (id, b) in &layout.bindings {
            if projection.is_some() && !local(&b.entity) {
                continue;
            }
            let subject = Subject::resolve(p, &run.state, &b.entity)?;
            shapes.insert(
                id.clone(),
                framing::Shape::resolve(p, &run.state, &subject, b)?,
            );
            subjects.insert(id.clone(), subject);
        }
        let light_count = p
            .scene
            .entities
            .iter()
            .filter(|e| e.components.light.is_some())
            .count();
        let obstacles = clearance::Moving::new(
            p,
            &run.state,
            if projection.is_some() {
                0
            } else {
                layout.ticks
            },
            layout.clearance,
        )?;
        // Diagnostics only need placement, components, environment and ground.
        // Keep the presence of the scripted host, never its code or state.
        if let Some(p) = &mut projection {
            p.game.play = Some(Default::default());
            p.game.gpu = None;
            p.game.package_lock.clear();
            p.assets.clear();
            p.documents.clear();
            p.kits.clear();
            p.scripts.clear();
        }
        Ok(Self {
            projection,
            rigs,
            subjects,
            shapes,
            obstacles,
            light_count,
            recorded: 0,
        })
    }
}

impl Track {
    pub fn commit(
        &mut self,
        layout: &Layout<'_>,
        run: &world::Run,
        poses: &mut BTreeMap<String, Vec<Option<Pose>>>,
    ) -> Result<()> {
        let s = &run.state;
        let level = run.active_level();
        let id = level.map(|v| v.id.as_str());
        let entered = level.map_or(0, |v| v.entered);
        let index = match self.scenes.iter().position(|scene| scene.id() == id) {
            Some(i) => i,
            None => {
                let i = self.scenes.len();
                self.scenes.push(Scene::new(layout, run)?);
                i
            }
        };
        let scene = &mut self.scenes[index];
        if let Some(level) = id
            && entered == s.tick
        {
            self.changes.push(Change {
                level: level.to_owned(),
                tick: entered,
            });
        }
        let key = Key {
            scene: index,
            ordinal: scene.recorded,
            entered,
        };
        ensure!(
            s.tick as usize == self.frames.len(),
            "incomplete film history"
        );
        self.frames.push(key);
        scene.recorded += 1;
        self.moving_samples += scene.obstacles.count();
        ensure!(
            self.moving_samples <= 4_000_000,
            "moving clearance checks exceed 96 MB, use a shorter take"
        );
        let p = scene.projection.as_ref().unwrap_or(layout.source);
        scene.rigs.commit(s, &mut self.rig_bytes)?;
        scene.obstacles.key(p, s);
        for (binding, history) in poses {
            history.push(
                scene
                    .subjects
                    .get(binding)
                    .and_then(|subject| subject.pose(p, s)),
            );
        }
        Ok(())
    }
    pub fn scene(&self, tick: u32) -> &Scene {
        &self.scenes[self.index(tick)]
    }
    pub fn index(&self, tick: u32) -> usize {
        self.frames[tick as usize].scene
    }
    pub fn ordinal(&self, tick: u32) -> usize {
        self.frames[tick as usize].ordinal
    }
    pub fn changes(&self) -> &[Change] {
        &self.changes
    }
    pub fn entry(&self, tick: u32) -> Option<Change> {
        let key = self.frames[tick as usize];
        Some(Change {
            level: self.scenes[key.scene].id()?.to_owned(),
            tick: key.entered,
        })
    }
    pub fn continuous(&self, a: u32, b: u32) -> bool {
        self.frames[a as usize].entered == self.frames[b as usize].entered
    }
    pub fn alpha(&self, raw: f64) -> f64 {
        if self.continuous(raw.floor() as u32, raw.ceil() as u32) {
            1. - (raw.ceil() - raw)
        } else {
            1.
        }
    }
    pub fn local_time(&self, camera: &clock::Camera) -> f64 {
        if camera.entry.is_none() {
            camera.raw
        } else {
            self.ordinal(camera.tick) as f64 - (1. - camera.alpha)
        }
    }
}
