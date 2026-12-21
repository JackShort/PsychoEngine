//! Select immutable neighboring solids by physical shape bounds. Selection is
//! independent of the camera and visual stand-in budget. Over-capacity levels
//! fail before activation rather than dropping geometry near a moving actor.
use super::*;
use crate::{Body, BodyKind, Physics, Shape};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct Collision {
    pub tags: Vec<String>,
    #[serde(default = "margin")]
    pub margin: f32,
    #[serde(default = "limit")]
    pub limit: usize,
    #[serde(default = "max_triangles")]
    pub max_triangles: usize,
    #[serde(default = "max_vertices")]
    pub max_vertices: usize,
}
fn margin() -> f32 {
    2.
}
fn limit() -> usize {
    128
}
fn max_triangles() -> usize {
    32768
}
fn max_vertices() -> usize {
    65536
}

#[derive(Debug, Clone)]
struct Bound {
    index: usize,
    rotation: [f32; 4],
    extents: [[f64; 3]; 2],
    triangles: usize,
    vertices: usize,
}
#[derive(Debug, Clone)]
struct Nearby {
    shape: Bound,
    owner: String,
    at: [f32; 3],
}
#[derive(Clone, Default, Debug)]
pub(super) struct SolidDirectory {
    local: Map<String, Vec<Bound>>,
    nearby: Map<String, Vec<Nearby>>,
}
impl SolidDirectory {
    pub(super) fn new(p: &Project, g: &Grid, owners: &Map<String, Option<String>>) -> Result<Self> {
        let mut out = Self::default();
        let Some(spec) = &g.collision else {
            return Ok(out);
        };
        if !(1..=32).contains(&spec.tags.len())
            || spec.tags.iter().any(|s| !label(s))
            || !(1..=256).contains(&spec.limit)
            || !(1..=131072).contains(&spec.max_triangles)
            || !(3..=262144).contains(&spec.max_vertices)
            || !(0.0..=g.size as f32).contains(&spec.margin)
        {
            return Err("cells.collision needs 1–32 tags, margin 0–size m, limit 1–256, maxTriangles 1–131072 and maxVertices 3–262144".into());
        }
        if p.game
            .play
            .as_ref()
            .is_some_and(|play| play.physics.plane.is_some())
        {
            return Err("cells.collision requires a 3D world".into());
        }
        let half = g.size as f32 * 0.5;
        for (index, e) in p.scene.entities.iter().enumerate() {
            if !e.tags.iter().any(|tag| spec.tags.contains(tag)) {
                continue;
            }
            let x = &e.components;
            let Some(owner) = owners[&e.id].as_deref() else {
                return Err(format!(
                    "cells.collision cannot select shared root {}",
                    e.id
                ));
            };
            let body = x
                .body
                .as_ref()
                .filter(|b| b.kind == BodyKind::Static && !b.sensor && b.enabled);
            let Some(body) = body.filter(|_| {
                e.parent.is_none()
                    && x.driver.is_none()
                    && x.player.is_none()
                    && x.formation.is_none()
                    && !x.visual.as_ref().is_some_and(moving)
            }) else {
                return Err(format!(
                    "cells.collision {} requires an enabled static solid root without a Driver, formation, player or animated Visual",
                    e.id
                ));
            };
            let tr = &x.transform;
            // Both tiled patches must sample the same lattice under this
            // terrain-relative pivot, including when the shape overhangs it.
            if g.terrain.is_some()
                && (tr.translation[0].abs() > half || tr.translation[2].abs() > half)
            {
                return Err(format!(
                    "cells.collision {}: tiled solid pivot must lie inside {owner}",
                    e.id
                ));
            }
            let rotation = glam::Quat::from_array(tr.rotation).normalize().to_array();
            let extents = body
                .shape
                .cell_extents(rotation)
                .map_err(|err| format!("cells.collision {}: {err}", e.id))?;
            let (triangles, vertices) = match &body.shape {
                Shape::Compound {..} => {
                    let (nv,nt)=body.shape.indexed_counts();
                    (nt,nv)
                }
                Shape::Convex {vertices,triangles} | Shape::Mesh {
                    triangles,
                    vertices,
                } => (triangles.len(), vertices.len()),
                _ => (0, 0),
            };
            out.local.entry(owner.to_owned()).or_default().push(Bound {
                index,
                rotation,
                extents,
                triangles,
                vertices,
            });
        }
        let edge = f64::from(half) + f64::from(spec.margin);
        for (level, origin) in &g.origins {
            let mut triangles = 0;
            let mut count = 0;
            let mut vertices = 0;
            for owner in g.neighbors(level) {
                if g.origins[owner][1] != origin[1] {
                    continue;
                }
                let Some(bodies) = out.local.get(owner) else {
                    continue;
                };
                for shape in bodies {
                    let e = &p.scene.entities[shape.index];
                    let at = g
                        .rebase(owner, level, e.components.transform.translation)
                        .map_err(|err| format!("cells.collision {}: {err}", e.id))?;
                    let [low, high] = shape.extents;
                    if [0, 2].into_iter().any(|i| {
                        f64::from(at[i]) + high[i] < -edge || f64::from(at[i]) + low[i] > edge
                    }) {
                        continue;
                    }
                    count += 1;
                    triangles += shape.triangles;
                    vertices += shape.vertices;
                    if count > spec.limit
                        || triangles > spec.max_triangles
                        || vertices > spec.max_vertices
                    {
                        return Err(format!(
                            "cells.collision on {level} exceeds its budget at {} ({count}/{} bodies, {triangles}/{} triangles, {vertices}/{} vertices)",
                            e.id, spec.limit, spec.max_triangles, spec.max_vertices
                        ));
                    }
                    out.nearby.entry(level.clone()).or_default().push(Nearby {
                        shape: shape.clone(),
                        owner: owner.to_owned(),
                        at,
                    });
                }
            }
            if count != 0 {
                let active = p
                    .scene
                    .entities
                    .iter()
                    .filter(|e| {
                        e.components.body.is_some()
                            && owners[&e.id].as_deref().is_none_or(|name| name == level)
                    })
                    .count();
                let body_limit = p.budgets().world.bodies;
                if active + count > body_limit {
                    return Err(format!(
                        "cells.collision on {level} exceeds the physics body limit ({body_limit})"
                    ));
                }
            }
        }
        Ok(out)
    }
}

/// Computed from trusted level projections. Never deserialized as an actor,
/// exposed as an SDK handle or emitted in a visual asset package.
#[derive(Clone, Default, Debug, PartialEq, Serialize)]
pub struct Solids {
    local: Map<String, String>,
    nearby: Map<String, Placement>,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Placement {
    owner: String,
    at: [f32; 3],
    rotation: [f32; 4],
    bounds: [[f64; 3]; 2],
    body: Body,
}
impl SolidDirectory {
    pub(super) fn project(&self, p: &Project, c: &Config, level: &str, ground: &Terrain) -> Solids {
        let mut out = Solids::default();
        for source in self.local.get(level).into_iter().flatten() {
            let id = &p.scene.entities[source.index].id;
            out.local.insert(id.clone(), level.to_owned());
        }
        for item in self.nearby.get(level).into_iter().flatten() {
            let e = &p.scene.entities[item.shape.index];
            let mut at = item.at;
            let [x, _, z] = e.components.transform.translation;
            at[1] += if ground.cell_patch.is_some() {
                ground.height(at[0], at[2])
            } else {
                source(p, c, &item.owner).height(x, z)
            };
            let bounds = item
                .shape
                .extents
                .map(|v| std::array::from_fn(|i| v[i] + f64::from(at[i])));
            out.nearby.insert(
                e.id.clone(),
                Placement {
                    owner: item.owner.clone(),
                    at,
                    rotation: item.shape.rotation,
                    bounds,
                    body: e.components.body.as_ref().unwrap().clone(),
                },
            );
        }
        out
    }
}
impl Layout {
    pub(in crate::levels) fn project_solids(
        &self,
        p: &Project,
        c: &Config,
        level: &str,
        ground: &Terrain,
    ) -> Solids {
        self.directory
            .as_ref()
            .map(|d| d.solids.project(p, c, level, ground))
            .unwrap_or_default()
    }
}
impl Solids {
    pub(crate) fn physical_ids(&self) -> impl Iterator<Item = &String> {
        self.nearby.keys()
    }
    pub(crate) fn install(&self, physics: &mut Physics) -> Result<()> {
        for (id, owner) in &self.local {
            physics.bind_cell(id, owner)?
        }
        for (id, item) in &self.nearby {
            physics.insert(id, &item.body, item.at, item.rotation)?;
            physics.bind_cell(id, &item.owner)?;
        }
        Ok(())
    }
    pub fn report(&self) -> Value {
        let mut sample = vec![];
        let mut triangles = 0;
        let mut vertices = 0;
        for (id, item) in &self.nearby {
            let name = match &item.body.shape {
                Shape::Compound {..} => {
                    let (nv,nt)=item.body.shape.indexed_counts();
                    vertices+=nv;
                    triangles+=nt;
                    "compound"
                }
                Shape::Convex {vertices:v,triangles:t} => {
                    vertices += v.len();
                    triangles += t.len();
                    "convex"
                }
                Shape::Mesh {
                    vertices: v,
                    triangles: t,
                } => {
                    vertices += v.len();
                    triangles += t.len();
                    "mesh"
                }
                Shape::Box { .. } => "box",
                Shape::Capsule { .. } => "capsule",
                Shape::Sphere { .. } => "sphere",
                Shape::Cylinder { .. } => "cylinder",
                Shape::Cone { .. } => "cone",
            };
            if sample.len() < 64 {
                sample.push(json!({"id":id,"owner":item.owner,"shape":name,"translation":item.at,
                    "rotation":item.rotation,"bounds":item.bounds,"layer":item.body.layer,"mask":item.body.mask}));
            }
        }
        json!({"local":self.local.len(),"borrowed":self.nearby.len(),"triangles":triangles,
            "vertices":vertices,"meshBytes":vertices*12+triangles*6,
            "revision":crate::fingerprint(self),"sample":sample})
    }
}

impl Physics {
    pub(in crate::levels) fn transfer_solids(
        &mut self,
        old: &Self,
        grid: &Grid,
        from: &str,
        to: &str,
        request: &Request,
    ) -> Result<()> {
        if grid.collision.is_none()
            || cells::distance(grid.origins[from], grid.origins[to]) != 1
            || grid.origins[from][1] != grid.origins[to][1]
        {
            return Ok(());
        }
        let carried = request
            .carry
            .entities
            .iter()
            .filter(|id| !request.place.contains_key(*id))
            .map(String::as_str)
            .collect::<Set<_>>();
        if !carried.is_empty() {
            self.inherit_cell_contacts(old, &carried, |v| grid.rebase(from, to, v))?;
        }
        Ok(())
    }
}
