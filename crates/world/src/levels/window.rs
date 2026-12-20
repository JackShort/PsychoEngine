//! Local presentation and ground windows. The source directory names owners,
//! never runtime objects. Neighbor scenery is appended to a render-only
//! projection so no stand-in can become a body, interactive ID or script host.
use super::*;
use cells::{Cell, Grid};

mod collision;
pub use collision::{Collision,Solids};
mod tiles;
pub use tiles::{Patch, Tiles};
pub(crate) use tiles::{noise, rgb};
mod segment;
pub use segment::{Segment, Trace};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Visibility {
    /// A root matching any one of these tags selects its complete static tree.
    pub tags: Vec<String>,
    #[serde(default = "default_limit")]
    pub limit: usize,
}
fn default_limit() -> usize {
    256
}

#[derive(Clone, Debug, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Standins {
    pub roots: usize,
    pub entities: usize,
    pub skipped_dynamic: usize,
    pub skipped_limit: usize,
    /// Up to 64 selected roots and their authoritative levels.
    pub sample: Map<String, String>,
}
#[derive(Clone, Debug)]
struct Group {
    root: usize,
    tree: Vec<usize>,
    dynamic: bool,
}
#[derive(Clone, Debug, Default)]
pub(super) struct Directory {
    by_cell: Map<Cell, String>,
    scenery: Map<String, Vec<Group>>,
    solids: collision::SolidDirectory,
}
fn moving(v: &crate::Visual) -> bool {
    v.clip.is_some() || v.parts.iter().any(moving)
}

impl Directory {
    pub(super) fn new(
        p: &Project,
        c: &Config,
        g: &Grid,
        owners: &Map<String, Option<String>>,
    ) -> Result<Self> {
        let mut directory = Self {
            by_cell: g.origins.iter().map(|(k, &v)| (v, k.clone())).collect(),
            scenery: Map::new(),
            solids: collision::SolidDirectory::new(p,g,owners)?,
        };
        if let Some(tiles) = g.terrain {
            tiles.validate(p, c, g)?;
        }
        let Some(spec) = &g.visibility else {
            return Ok(directory);
        };
        if !(1..=1024).contains(&spec.limit)
            || !(1..=32).contains(&spec.tags.len())
            || spec.tags.iter().any(|s| !label(s))
        {
            return Err(
                "cells.visibility requires 1–32 valid tags and an entity limit of 1–1024".into(),
            );
        }
        let mut children = Map::<&str, Vec<usize>>::new();
        for (i, e) in p.scene.entities.iter().enumerate() {
            if let Some(id) = e.parent.as_deref() {
                children.entry(id).or_default().push(i);
            }
        }
        for (root, e) in p.scene.entities.iter().enumerate() {
            if e.parent.is_some() || !e.tags.iter().any(|tag| spec.tags.contains(tag)) {
                continue;
            }
            let Some(id) = &owners[&e.id] else { continue };
            let mut group = Group {
                root,
                tree: vec![root],
                dynamic: false,
            };
            let mut next = 0;
            let mut visible = false;
            while let Some(&i) = group.tree.get(next) {
                let child = &p.scene.entities[i];
                let x = &child.components;
                visible |= x.visual.as_ref().is_some_and(|v| v.visible) || x.prop.is_some();
                group.dynamic |= x.driver.is_some()
                    || x.formation.is_some()
                    || x.player.is_some()
                    || x.body
                        .as_ref()
                        .is_some_and(|body| body.kind != crate::BodyKind::Static)
                    || x.visual.as_ref().is_some_and(moving);
                if let Some(kids) = children.get(child.id.as_str()) {
                    group.tree.extend_from_slice(kids);
                }
                next += 1;
            }
            if visible {
                directory.scenery.entry(id.clone()).or_default().push(group);
            }
        }
        Ok(directory)
    }
    fn name(&self, cell: Cell) -> Option<&str> {
        self.by_cell.get(&cell).map(String::as_str)
    }
}
fn source<'a>(p: &'a Project, c: &'a Config, id: &str) -> &'a Terrain {
    c.scenes[id]
        .terrain
        .as_ref()
        .unwrap_or_else(|| p.game.terrain())
}

impl Layout {
    pub fn presentation(&self, p: &Project, c: &Config, name: &str) -> Result<Project> {
        let mut active = self.project(p, c, name)?;
        self.append_scenery(p, c, &mut active)?;
        Ok(active)
    }
    /// Supply the fresh authoritative projection produced by `project`. This
    /// consumes no simulation storage and does not mutate the source catalog.
    pub fn append_scenery(
        &self,
        p: &Project,
        c: &Config,
        active: &mut Project,
    ) -> Result<Standins> {
        let mut report = Standins::default();
        let (Some(grid), Some(directory)) = (&c.cells, &self.directory) else {
            return Ok(report);
        };
        let Some(spec) = &grid.visibility else {
            return Ok(report);
        };
        let name = &active.scene.scene;
        let ground = active.game.terrain();
        let mut candidates = Vec::new();
        for owner in grid.neighbors(name) {
            // Tiled worlds have independent strata. An upper or lower
            // stratum's ground surface is absent from this horizontal patch.
            if grid.terrain.is_some() && grid.origins[owner][1] != grid.origins[name][1] {
                continue;
            }
            let Some(groups) = directory.scenery.get(owner) else {
                continue;
            };
            for group in groups {
                if group.dynamic {
                    report.skipped_dynamic += 1;
                    continue;
                }
                let e = &p.scene.entities[group.root];
                let original = e.components.transform.translation;
                let mut local = grid
                    .rebase(owner, name, original)
                    .map_err(|err| format!("stand-in {}: {err}", e.id))?;
                if grid.terrain.is_none() {
                    local[1] += source(p, c, owner).height(original[0], original[2])
                        - ground.height(local[0], local[2])
                }
                let dist = local.iter().map(|&x| f64::from(x).powi(2)).sum::<f64>();
                candidates.push((dist, &e.id, owner, group, local));
            }
        }
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(b.1)));
        for (_, id, owner, group, local) in candidates {
            if group.tree.len() > spec.limit - report.entities {
                report.skipped_limit += 1;
                continue;
            }
            report.entities += group.tree.len();
            report.roots += 1;
            if report.sample.len() < 64 {
                report.sample.insert(id.clone(), owner.to_owned());
            }
            for &i in &group.tree {
                let e = &p.scene.entities[i];
                let mut transform = e.components.transform.clone();
                if i == group.root {
                    transform.translation = local;
                }
                active.scene.entities.push(crate::Entity {
                    id: e.id.clone(),
                    parent: e.parent.clone(),
                    name: e.name.clone(),
                    tags: vec![],
                    components: crate::Components {
                        transform,
                        visual: e.components.visual.clone(),
                        prop: e.components.prop.clone(),
                        ..Default::default()
                    },
                });
            }
        }
        Ok(report)
    }
}
