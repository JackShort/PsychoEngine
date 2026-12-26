//! Deterministic CPU skeletal evaluation for physics ragdolls, animated hit
//! regions, and direct gameplay bone/socket queries. Any actor whose model
//! carries a pose binding (`plugin.animation.bind`) is evaluated with the same
//! clip, graph, layer, look, IK, FBIK, constraint, and ragdoll evaluator as
//! presentation (less plugin joint writes).
use super::hit_region::{self, ActorRegions, BoneTransform, PosedHitRegion};
use super::{FrameQueries, Hit, Physics, PhysicsQuery, QueryFilter, Shape};
use crate::visual::evaluator::{Playback, Pose, Rig, Tracks};
use crate::visual::{joints::Blend, placement};
use crate::{Entity, Presentation, Project, Result, Stage, Terrain, valid_id};
use glam::{DMat3, DQuat, Mat4, Quat, Vec3};
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::sync::Arc;

/// One linked ragdoll actor's model, checked when the stage is built.
pub(crate) struct Model {
    asset: Arc<BoundAsset>,
    anchor: placement::Anchor,
    direct: bool,
    fit: Mat4,
    clip: Option<usize>,
    looping: bool,
    speed: f32,
    /// The rig node of each link part, in link order.
    nodes: Vec<usize>,
}

impl std::fmt::Debug for Model {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Model")
            .field("rigNodes", &self.asset.rig.nodes.len())
            .field("anchor", &self.anchor)
            .field("fit", &self.fit)
            .field("nodes", &self.nodes)
            .finish()
    }
}

pub(crate) type Models = BTreeMap<String, Arc<Model>>;

/// Models that were read once for all their placements.
pub(crate) type Bound = BTreeMap<String, Arc<BoundAsset>>;

/// Models for the linked ragdoll actors that have a pose binding. The assets come from
/// `source`. `bound` keeps what was read for [`Catalog::prepare`].
pub(crate) fn prepare(source: &Project, p: &Project, cast: &crate::arcade::Cast, bound: &mut Bound) -> Result<Models> {
    let mut models = Models::new();
    let Some(play) = p.game.play.as_ref() else {
        return Ok(models);
    };
    let mut total = 0;
    for link in &play.physics.ragdolls {
        let fail = |e: String| format!("ragdolls.{}: {e}", link.actor);
        let Some(entity) = cast.find(&link.actor) else {
            continue;
        };
        let Some(visual) = entity.components.visual.as_ref() else {
            continue;
        };
        let Some(id) = visual.asset.as_deref() else {
            continue;
        };
        let loaded = load_bound_asset(source, id, bound, &mut total);
        let Some(asset) = loaded.map_err(|e| fail(format!("model {id}: {e}")))? else {
            continue;
        };
        let rig = &asset.rig;
        let anchor = placement::Anchor::new(p, entity).map_err(fail)?;
        let direct = anchor.controller.as_deref() == Some(entity.id.as_str());
        let fit = placement::fit(
            placement::local(Mat4::IDENTITY, visual),
            visual.size,
            asset.correction.as_ref(),
        );
        if !fit.is_finite() {
            return Err(fail(format!("model {id} has a nonfinite placement")));
        }
        let clip = match visual.clip.as_deref() {
            Some(name) => Some(
                rig.clips
                    .iter()
                    .position(|c| c.name == name)
                    .ok_or_else(|| fail(format!("model {id} has no clip {name}")))?,
            ),
            None => None,
        };
        let nodes = link
            .parts
            .iter()
            .map(|part| {
                rig.node_index(&part.node)
                    .ok_or_else(|| fail(format!("model {id} has no node {}", part.node)))
            })
            .collect::<Result<Vec<_>>>()?;
        let model = Model {
            asset,
            anchor,
            direct,
            fit,
            clip,
            looping: visual.looping,
            speed: visual.speed,
            nodes,
        };
        models.insert(link.actor.clone(), Arc::new(model));
    }
    Ok(models)
}

impl Model {
    /// World-space pose of each linked node, in link order, as the model is
    /// shown with these presentations at this tick.
    pub(crate) fn bones<'a>(
        &self,
        pose: impl FnOnce(&str) -> Option<&'a Presentation>,
        tick: u32,
    ) -> Result<Vec<super::ragdoll::BonePose>> {
        let source = self.anchor.controller.as_ref().and_then(|id| pose(id));
        let fallback = Presentation {
            visible: self.anchor.visible,
            seconds: tick as f32 / crate::HZ as f32,
            ..Default::default()
        };
        let state = &*staged(source.unwrap_or(&fallback));
        let parent = match source {
            Some(_) => placement::driven(state, self.anchor.relative),
            None => self.anchor.fallback,
        };
        let model = parent * self.fit;
        let (clip, animation, looping, _) = placement::select(
            &self.asset.rig,
            state,
            self.direct,
            source.is_some(),
            true,
            self.clip,
            self.looping,
        );
        let mut pose = Pose::default();
        let playback = Playback {
            clip,
            animation,
            looping,
            seconds: state.seconds,
            speed: self.speed,
            model,
        };
        self.asset.rig.controlled_staged(&self.asset.keys, playback, &mut pose, Blend::default().staged(state));
        self.nodes
            .iter()
            .map(|&n| {
                let world =
                    model * *pose.world.get(n).ok_or("the animated pose lacks a linked node")?;
                let (_, rotation, translation) = world.to_scale_rotation_translation();
                if !world.is_finite() || !rotation.is_finite() {
                    return Err("the animated pose of a linked node is not finite".into());
                }
                Ok((translation.to_array(), rotation.normalize().to_array()))
            })
            .collect()
    }
}

/// The actor as it is shown, with the pose of a running sequence.
fn staged(state: &Presentation) -> Cow<'_, Presentation> {
    if state.staged.is_some() { Cow::Owned(state.shown()) } else { Cow::Borrowed(state) }
}

/// Decoded pose binding shared across all scene actors referencing the same model asset.
pub(crate) struct BoundAsset {
    pub(crate) rig: Rig,
    keys: Tracks,
    correction: Option<[f32; 16]>,
    sockets: Vec<bool>,
}

/// One scene actor with a bound single-rig model, ready for deterministic bone evaluation.
struct ActorModel {
    asset: Arc<BoundAsset>,
    anchor: placement::Anchor,
    direct: bool,
    fit: Mat4,
    clip: Option<usize>,
    looping: bool,
    speed: f32,
    part_visible: bool,
}

impl std::fmt::Debug for ActorModel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActorModel")
            .field("rigNodes", &self.asset.rig.nodes.len())
            .field("anchor", &self.anchor)
            .field("fit", &self.fit)
            .field("clip", &self.clip)
            .field("looping", &self.looping)
            .field("speed", &self.speed)
            .field("partVisible", &self.part_visible)
            .finish()
    }
}

#[derive(Clone, Debug)]
enum HitRegionSource {
    /// Bound skeletal rig: each entry in `nodes` matches `Link::regions` in order.
    Rig {
        actor: Arc<ActorModel>,
        nodes: Vec<usize>,
    },
    /// Actor without a pose binding; all regions use `bone: "root"` under its world transform.
    Root { anchor: placement::Anchor },
}

impl HitRegionSource {
    fn anchor_visible(&self) -> bool {
        match self {
            Self::Rig { actor, .. } => actor.part_visible && actor.anchor.visible,
            Self::Root { anchor } => anchor.visible,
        }
    }
}

/// Stage-level catalog of bound animated actors and hit-region bindings.
#[derive(Clone, Default)]
pub(crate) struct Catalog {
    assets: BTreeMap<String, Arc<BoundAsset>>,
    actors: BTreeMap<String, Arc<ActorModel>>,
    hit_regions: BTreeMap<String, HitRegionSource>,
}

impl std::fmt::Debug for Catalog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Without the assets: a streamed world also keeps those that it doesn't show at the moment.
        f.debug_struct("AnimatedCatalog")
            .field("actors", &self.actors)
            .field("hitRegions", &self.hit_regions)
            .finish()
    }
}

struct EvaluatedPose {
    /// The actor's own placement, before its model is fitted to it.
    actor: Mat4,
    world: Vec<Mat4>,
    visible: bool,
}

/// Per-tick cache of evaluated actor skeletons and posed hit regions.
/// Shared across queries within one tick so firing many rays evaluates each
/// animated skeleton once. Never serialized into checkpoints.
#[derive(Default)]
pub(crate) struct PoseCache {
    poses: RefCell<BTreeMap<(String, u32, u16), Arc<EvaluatedPose>>>,
    regions: RefCell<BTreeMap<(String, u32, u16), Arc<Vec<PosedHitRegion>>>>,
    #[cfg(test)]
    evals: std::cell::Cell<usize>,
}

const FULL_SUBTICK: u16 = 1000;

fn subtick_key(subtick: Option<f32>) -> Result<(f32, u16)> {
    match subtick {
        None => Ok((1.0, FULL_SUBTICK)),
        Some(s) if s.is_finite() && (0.0..=1.0).contains(&s) => {
            let q = (s * 1000.0).round() as u16;
            Ok((q as f32 / 1000.0, q))
        }
        Some(_) => Err("subtick fraction must be a finite number in 0..1".into()),
    }
}

impl PoseCache {
    #[cfg(test)]
    pub(crate) fn evaluations(&self) -> usize {
        self.evals.get()
    }
}

fn transform_mat(t: [f32; 3], q: [f32; 4], s: [f32; 3]) -> Mat4 {
    Mat4::from_scale_rotation_translation(
        Vec3::from_array(s),
        Quat::from_array(q).normalize(),
        Vec3::from_array(t),
    )
}

fn anchor_from_entities(
    cast: &crate::arcade::Cast,
    terrain: &Terrain,
    entity: &Entity,
) -> Result<placement::Anchor> {
    let mut relative = Mat4::IDENTITY;
    let mut controller = None;
    let mut ancestors = Vec::new();
    let mut visited = std::collections::BTreeSet::new();
    visited.insert(entity.id.as_str());
    let mut current = entity;
    loop {
        let c = &current.components;
        if controller.is_none() && (c.driver.is_some() || c.body.is_some()) {
            controller = Some(current.id.clone());
        }
        let t = &c.transform;
        let mut pos = t.translation;
        if current.parent.is_none() {
            pos[1] += terrain.height(pos[0], pos[2]);
        }
        let local = transform_mat(pos, t.rotation, t.scale);
        ancestors.push(local);
        let Some(parent) = current.parent.as_deref() else {
            break;
        };
        if !visited.insert(parent) {
            return Err(format!("visual parent cycle detected at {parent}"));
        }
        if controller.is_none() {
            relative = local * relative;
        }
        current = cast.find(parent).ok_or("missing visual parent")?;
    }
    let fallback = ancestors.into_iter().rev().reduce(|a, b| a * b).unwrap();
    if !fallback.is_finite() || !relative.is_finite() {
        return Err("nonfinite model parent".into());
    }
    Ok(placement::Anchor {
        controller,
        relative,
        fallback,
        visible: entity.components.visual.as_ref().is_none_or(|v| v.visible),
    })
}

fn load_bound_asset(
    project: &Project,
    id: &str,
    cache: &mut Bound,
    total: &mut usize,
) -> Result<Option<Arc<BoundAsset>>> {
    if let Some(existing) = cache.get(id) {
        return Ok(Some(existing.clone()));
    }
    let Some(source) = project.assets.get(id) else {
        return Ok(None);
    };
    if source
        .settings
        .get(crate::visual::bones::asset::FIELD)
        .is_none()
    {
        return Ok(None);
    }
    let (rig, keys, correction) =
        crate::visual::bones::binding(source, total)?;
    let sockets = rig
        .nodes
        .iter()
        .map(|n| n.matrix.is_some() && n.parent.is_some() && n.name.starts_with("socket."))
        .collect();
    let bound = Arc::new(BoundAsset {
        rig,
        keys,
        correction,
        sockets,
    });
    cache.insert(id.to_owned(), bound.clone());
    Ok(Some(bound))
}

impl Catalog {
    /// The bones of the model of an actor, if it has a pose binding.
    pub(crate) fn rig(&self, id: &str) -> Option<&Rig> {
        self.actors.get(id).map(|a| &a.asset.rig)
    }
    /// The models that were read so far.
    pub(crate) fn assets(&self) -> Bound {
        self.assets.clone()
    }

    /// Prepare bound animated actors and hit-region bindings for the scene of `p`, with the
    /// assets of `project` that aren't in `assets` yet.
    pub(crate) fn prepare(
        project: &Project,
        p: &Project,
        cast: &crate::arcade::Cast,
        mut assets: Bound,
    ) -> Result<Self> {
        let entities = &p.scene.entities;
        let terrain = p.game.terrain();
        let mut actors = BTreeMap::new();
        let mut hit_regions = BTreeMap::new();
        let mut total = 0usize;

        // 1. Strictly prepare every configured hit-region link whose actor is in this entity set.
        let links: &[hit_region::Link] = project
            .game
            .play
            .as_ref()
            .map_or(&[], |play| play.physics.hit_regions.as_slice());
        let mut linked_actors = std::collections::BTreeSet::new();
        for link in links {
            linked_actors.insert(link.actor.as_str());
            let fail = |e: String| format!("hitRegions.{}: {e}", link.actor);
            let Some(entity) = cast.find(&link.actor) else {
                continue;
            };
            let bound_visual = entity
                .components
                .visual
                .as_ref()
                .and_then(|v| v.asset.as_deref().map(|id| (v, id)));
            let loaded = match bound_visual {
                Some((visual, id)) => match load_bound_asset(project, id, &mut assets, &mut total) {
                    Ok(Some(asset)) => Some((visual, id, asset)),
                    Ok(None) => None,
                    Err(e) => return Err(fail(format!("model {id}: {e}"))),
                },
                None => None,
            };
            if let Some((visual, id, asset)) = loaded {
                let anchor = anchor_from_entities(cast, terrain, entity).map_err(&fail)?;
                let direct = anchor.controller.as_deref() == Some(entity.id.as_str());
                let fit = placement::fit(
                    placement::local(Mat4::IDENTITY, visual),
                    visual.size,
                    asset.correction.as_ref(),
                );
                if !fit.is_finite() {
                    return Err(fail(format!("model {id} has a nonfinite placement")));
                }
                let clip = match visual.clip.as_deref() {
                    Some(name) => Some(
                        asset
                            .rig
                            .clips
                            .iter()
                            .position(|c| c.name == name)
                            .ok_or_else(|| fail(format!("model {id} has no clip {name}")))?,
                    ),
                    None => None,
                };
                let nodes = link
                    .regions
                    .iter()
                    .map(|r| {
                        asset
                            .rig
                            .node_index(&r.bone)
                            .ok_or_else(|| fail(format!("model {id} has no bone {}", r.bone)))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let actor_model = Arc::new(ActorModel {
                    asset,
                    anchor,
                    direct,
                    fit,
                    clip,
                    looping: visual.looping,
                    speed: visual.speed,
                    part_visible: visual.opacity > 0.,
                });
                actors.insert(link.actor.clone(), actor_model.clone());
                hit_regions.insert(
                    link.actor.clone(),
                    HitRegionSource::Rig {
                        actor: actor_model,
                        nodes,
                    },
                );
            } else {
                // Unbound actor: allow root-mounted hit regions with `bone == "root"`.
                for region in &link.regions {
                    if region.bone != "root" {
                        return Err(fail(format!(
                            "bone {:?} requires a pose binding (run plugin.animation.bind on the actor's model, or import or replace it with rebind: true) or use bone \"root\"",
                            region.bone
                        )));
                    }
                }
                let anchor = anchor_from_entities(cast, terrain, entity).map_err(&fail)?;
                hit_regions.insert(link.actor.clone(), HitRegionSource::Root { anchor });
            }
        }

        // 2. Prepare all other scene actors carrying a valid single-rig pose binding
        //    so `{ type: "bone", actor, bone }` works on any bound animated actor.
        for entity in entities {
            if linked_actors.contains(entity.id.as_str()) {
                continue;
            }
            let Some(visual) = entity.components.visual.as_ref() else {
                continue;
            };
            let Some(id) = visual.asset.as_deref() else {
                continue;
            };
            let Some(source) = project.assets.get(id) else {
                continue;
            };
            if source
                .settings
                .get(crate::visual::bones::asset::FIELD)
                .is_none()
            {
                continue;
            }
            let Ok(Some(asset)) = load_bound_asset(project, id, &mut assets, &mut total) else {
                continue;
            };
            let Ok(anchor) = anchor_from_entities(cast, terrain, entity) else {
                continue;
            };
            let direct = anchor.controller.as_deref() == Some(entity.id.as_str());
            let fit = placement::fit(
                placement::local(Mat4::IDENTITY, visual),
                visual.size,
                asset.correction.as_ref(),
            );
            if !fit.is_finite() {
                continue;
            }
            let clip = visual
                .clip
                .as_deref()
                .and_then(|name| asset.rig.clips.iter().position(|c| c.name == name));
            actors.insert(
                entity.id.clone(),
                Arc::new(ActorModel {
                    asset,
                    anchor,
                    direct,
                    fit,
                    clip,
                    looping: visual.looping,
                    speed: visual.speed,
                    part_visible: visual.opacity > 0.,
                }),
            );
        }

        Ok(Self {
            assets,
            actors,
            hit_regions,
        })
    }

    fn eval_actor(
        actor_id: &str,
        model: &ActorModel,
        poses: &BTreeMap<String, Presentation>,
        previous: Option<&crate::Patched<Presentation>>,
        tick: u32,
        subtick: (f32, u16),
        cache: &PoseCache,
    ) -> Result<Arc<EvaluatedPose>> {
        let (alpha, key) = subtick;
        if let Some(hit) = cache
            .poses
            .borrow()
            .get(&(actor_id.to_owned(), tick, key))
            .cloned()
        {
            return Ok(hit);
        }
        let source = model
            .anchor
            .controller
            .as_ref()
            .and_then(|id| poses.get(id).map(|cur| (id.as_str(), cur)));
        let driven = source.is_some();
        let blended = source.and_then(|(id, cur)| {
            (alpha < 1.0).then(|| {
                let prev = previous.and_then(|m| m.get(id)).unwrap_or(cur);
                cur.sample(prev, alpha)
            })
        });
        let fallback = Presentation {
            visible: model.anchor.visible,
            seconds: (tick as f32 - (1.0 - alpha)).max(0.0) / crate::HZ as f32,
            ..Default::default()
        };
        let state = blended
            .as_ref()
            .or_else(|| source.map(|(_, cur)| cur))
            .unwrap_or(&fallback);
        let state = &*staged(state);
        let parent = if driven {
            placement::driven(state, model.anchor.relative)
        } else {
            model.anchor.fallback
        };
        let model_mat = parent * model.fit;
        let (clip, animation, looping, _) = placement::select(
            &model.asset.rig,
            state,
            model.direct,
            driven,
            true,
            model.clip,
            model.looping,
        );
        let mut pose = Pose::default();
        let playback = Playback {
            clip,
            animation,
            looping,
            seconds: state.seconds,
            speed: model.speed,
            model: model_mat,
        };
        model
            .asset
            .rig
            .controlled_staged(&model.asset.keys, playback, &mut pose, Blend::default().staged(state));
        #[cfg(test)]
        cache.evals.set(cache.evals.get() + 1);
        let mut world = pose.world;
        for m in &mut world {
            *m = model_mat * *m;
            if !m.is_finite() {
                return Err("animated transform produced a nonfinite bone matrix".into());
            }
        }
        let visible = model.part_visible
            && state.visible
            && (model.direct || model.anchor.visible)
            && state.opacity > 0.;
        let evaluated = Arc::new(EvaluatedPose {
            actor: parent,
            world,
            visible,
        });
        cache
            .poses
            .borrow_mut()
            .insert((actor_id.to_owned(), tick, key), evaluated.clone());
        Ok(evaluated)
    }

    /// World-space transform of a single rig bone or socket on any bound actor.
    pub(crate) fn bone_world(
        &self,
        physics: &Physics,
        poses: &BTreeMap<String, Presentation>,
        tick: u32,
        cache: &PoseCache,
        actor_id: &str,
        bone_name: &str,
    ) -> Result<Option<BoneTransform>> {
        if !valid_id(actor_id) {
            return Err(format!("bone query requires a valid actor ID, got {actor_id:?}"));
        }
        if !hit_region::valid_bone_name(bone_name) {
            return Err(format!(
                "bone query requires a non-empty bone name up to {} bytes",
                hit_region::MAX_BONE_LEN
            ));
        }
        let Some(model) = self.actors.get(actor_id) else {
            return Ok(None);
        };
        let Some(node_idx) = model.asset.rig.node_index(bone_name) else {
            return Ok(None);
        };
        let evaluated = Self::eval_actor(actor_id, model, poses, None, tick, (1.0, FULL_SUBTICK), cache)?;
        let world = *evaluated
            .world
            .get(node_idx)
            .ok_or("the animated pose lacks the requested bone")?;
        let (translation, rotation) = world_pose(world)?;
        let matrix = world.to_cols_array().map(super::zero);
        let body_enabled = model
            .anchor
            .controller
            .as_deref()
            .and_then(|id| physics.pose(id))
            .is_none_or(|p| p.enabled);
        let visible = evaluated.visible && body_enabled;
        let socket = model.asset.sockets.get(node_idx).copied().unwrap_or(false);
        Ok(Some(BoneTransform {
            translation,
            rotation,
            matrix,
            visible,
            socket,
        }))
    }

    /// Evaluate and cache all world-space hit regions for one linked actor at `tick`
    /// (and optional intra-tick `subtick` fraction).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn actor_hit_regions_at(
        &self,
        physics: &Physics,
        poses: &BTreeMap<String, Presentation>,
        previous: Option<&crate::Patched<Presentation>>,
        tick: u32,
        subtick: (f32, u16),
        cache: &PoseCache,
        link: &hit_region::Link,
    ) -> Result<Option<Arc<Vec<PosedHitRegion>>>> {
        let (alpha, key) = subtick;
        if let Some(hit) = cache
            .regions
            .borrow()
            .get(&(link.actor.clone(), tick, key))
            .cloned()
        {
            return Ok(Some(hit));
        }
        let Some(source) = self.hit_regions.get(&link.actor) else {
            return Ok(None);
        };
        let body_surface = physics
            .body(&link.actor)
            .and_then(|b| b.surface.as_deref());
        let mut out = Vec::with_capacity(link.regions.len());
        match source {
            HitRegionSource::Rig { actor, nodes } => {
                let evaluated = Self::eval_actor(&link.actor, actor, poses, previous, tick, subtick, cache)?;
                for (region, &node_idx) in link.regions.iter().zip(nodes) {
                    let world = *evaluated
                        .world
                        .get(node_idx)
                        .ok_or("the animated pose lacks a linked hit-region bone")?;
                    let (translation, rotation, shape) =
                        pose_region(region, evaluated.actor, world)?;
                    out.push(PosedHitRegion {
                        name: region.name.clone(),
                        bone: region.bone.clone(),
                        surface: region
                            .surface
                            .as_deref()
                            .or(link.surface.as_deref())
                            .or(body_surface)
                            .map(str::to_owned),
                        layer: region.layer.unwrap_or(link.layer),
                        translation,
                        rotation,
                        shape,
                    });
                }
            }
            HitRegionSource::Root { anchor } => {
                let state = anchor.controller.as_ref().and_then(|id| {
                    poses.get(id).map(|cur| {
                        if alpha < 1.0 {
                            let prev = previous.and_then(|m| m.get(id)).unwrap_or(cur);
                            std::borrow::Cow::Owned(cur.sample(prev, alpha))
                        } else {
                            std::borrow::Cow::Borrowed(cur)
                        }
                    })
                });
                let parent = match state.as_deref() {
                    Some(p) => placement::driven(p, anchor.relative),
                    None => anchor.fallback,
                };
                for region in &link.regions {
                    let (translation, rotation, shape) = pose_region(region, parent, parent)?;
                    out.push(PosedHitRegion {
                        name: region.name.clone(),
                        bone: region.bone.clone(),
                        surface: region
                            .surface
                            .as_deref()
                            .or(link.surface.as_deref())
                            .or(body_surface)
                            .map(str::to_owned),
                        layer: region.layer.unwrap_or(link.layer),
                        translation,
                        rotation,
                        shape,
                    });
                }
            }
        }
        let shared = Arc::new(out);
        cache
            .regions
            .borrow_mut()
            .insert((link.actor.clone(), tick, key), shared.clone());
        Ok(Some(shared))
    }

    pub(crate) fn actor_hit_regions(
        &self,
        physics: &Physics,
        poses: &BTreeMap<String, Presentation>,
        tick: u32,
        cache: &PoseCache,
        link: &hit_region::Link,
    ) -> Result<Option<Arc<Vec<PosedHitRegion>>>> {
        self.actor_hit_regions_at(physics, poses, None, tick, (1.0, FULL_SUBTICK), cache, link)
    }

    /// Collect posed hit regions for every active (visible, enabled, non-ignored,
    /// mask-matching) linked actor for a physical query.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn active_hit_regions(
        &self,
        physics: &Physics,
        poses: &BTreeMap<String, Presentation>,
        previous: Option<&crate::Patched<Presentation>>,
        tick: u32,
        subtick: (f32, u16),
        cache: &PoseCache,
        filter: &QueryFilter,
    ) -> Result<Vec<ActorRegions>> {
        if !filter.hit_regions || filter.layer == 0 || physics.config().hit_regions.is_empty() {
            return Ok(Vec::new());
        }
        let mut active = Vec::new();
        for link in &physics.config().hit_regions {
            if filter.ignore.as_deref() == Some(link.actor.as_str()) {
                continue;
            }
            if physics.pose(&link.actor).is_some_and(|p| !p.enabled) {
                continue;
            }
            let visible = match poses.get(&link.actor) {
                Some(p) => p.visible,
                None => self
                    .hit_regions
                    .get(&link.actor)
                    .is_some_and(HitRegionSource::anchor_visible),
            };
            if !visible {
                continue;
            }
            if !link
                .regions
                .iter()
                .any(|r| r.layer.unwrap_or(link.layer) & filter.mask != 0)
            {
                continue;
            }
            if let Some(regions) =
                self.actor_hit_regions_at(physics, poses, previous, tick, subtick, cache, link)?
            {
                active.push(ActorRegions {
                    actor: link.actor.clone(),
                    replace_body: link.replace_body,
                    regions,
                });
            }
        }
        Ok(active)
    }
}

fn world_pose(world: Mat4) -> Result<([f32; 3], [f32; 4])> {
    if !world.is_finite() {
        return Err("the animated pose of a linked node is not finite".into());
    }
    let (_, rotation, translation) = world.to_scale_rotation_translation();
    if !rotation.is_finite() || rotation.length_squared() <= 1e-8 || !translation.is_finite() {
        return Err("the animated pose of a linked node is not finite".into());
    }
    Ok((
        translation.to_array().map(super::zero),
        rotation.normalize().to_array().map(super::zero),
    ))
}

fn compose_region_pose(
    bone_translation: [f32; 3],
    bone_rotation: [f32; 4],
    offset: [f32; 3],
    rotation: [f32; 4],
) -> ([f32; 3], [f32; 4]) {
    let bp = super::vec(bone_translation);
    let bq = super::quat(bone_rotation);
    let p = bp + bq * super::vec(offset);
    let q = (bq * super::quat(rotation)).normalize();
    (
        super::arr(p),
        q.to_array().map(|x| super::zero(x as f32)),
    )
}

/// World-space centre, rotation and shape of one region on a posed bone.
///
/// With `inherit_scale`, the offset, the shape's axes and the lengths along them
/// go through the actor's full scale, so they stay on the drawn skeleton. A radius
/// cannot become an ellipse. It takes the largest of the actor's three axis
/// scales, which covers the drawn shape and does not change with the pose.
fn pose_region(
    region: &hit_region::Region,
    actor: Mat4,
    bone: Mat4,
) -> Result<([f32; 3], [f32; 4], Shape)> {
    let (origin, turn) = world_pose(bone)?;
    if !region.inherit_scale {
        let (translation, rotation) =
            compose_region_pose(origin, turn, region.offset, region.rotation);
        return Ok((translation, rotation, region.shape.clone()));
    }
    // Shape limits, so an extreme scale still poses a valid shape.
    let size = |x: f64| x.clamp(0.001, 1000.) as f32;
    let actor = actor.as_dmat4();
    // The bone's rotation before the actor's scale, free of any model units.
    let (_, rest, _) = (actor.inverse() * bone.as_dmat4()).to_scale_rotation_translation();
    let actor = DMat3::from_mat4(actor);
    let bone = actor * DMat3::from_quat(rest.normalize());
    let axes = bone * DMat3::from_quat(super::quat(region.rotation));
    let [x, y, z] = [axes.x_axis, axes.y_axis, axes.z_axis];
    // Uneven scale can skew the axes. Local Y stays exact for capsules.
    let up = y.normalize();
    let side = x.reject_from_normalized(up).normalize();
    let frame = DMat3::from_cols(side, up, side.cross(up));
    let widest = (actor.x_axis.length())
        .max(actor.y_axis.length())
        .max(actor.z_axis.length());
    let round = |r: f32| size(f64::from(r) * widest);
    let shape = match &region.shape {
        Shape::Sphere { radius } => Shape::Sphere {
            radius: round(*radius),
        },
        Shape::Capsule {
            radius,
            half_height,
        } => Shape::Capsule {
            radius: round(*radius),
            half_height: (f64::from(*half_height) * y.length()).min(1000.) as f32,
        },
        Shape::Box { half_extents: h } => Shape::Box {
            half_extents: [
                size(f64::from(h[0]) * x.length()),
                size(f64::from(h[1]) * y.length()),
                size(f64::from(h[2]) * z.length()),
            ],
        },
        Shape::Cylinder {
            radius,
            half_height,
            center,
            axis,
        } => {
            let local = frame.transpose() * axes;
            let along = local * super::vec(*axis);
            Shape::Cylinder {
                radius: round(*radius),
                half_height: size(f64::from(*half_height) * along.length()),
                center: super::arr(local * super::vec(*center)).map(|x| x.clamp(-1000., 1000.)),
                axis: super::arr(along.normalize()),
            }
        }
        other => other.clone(),
    };
    let translation = super::arr(super::vec(origin) + bone * super::vec(region.offset));
    let rotation = DQuat::from_mat3(&frame).normalize();
    if !Vec3::from_array(translation).is_finite() || !rotation.is_finite() {
        return Err("the scaled pose of a hit region is not finite".into());
    }
    Ok((
        translation,
        rotation.to_array().map(|x| super::zero(x as f32)),
        shape,
    ))
}

/// The model of an entity, as [`Catalog::rig`] has it while the game runs. `models` keeps what was read.
pub(crate) fn find_model(p: &Project, id: &str, models: &mut Bound) -> Result<Arc<BoundAsset>> {
    let visual = p.by_id(id).and_then(|e| e.components.visual.as_ref());
    let model = match visual.and_then(|v| v.asset.as_deref()) {
        Some(asset) => load_bound_asset(p, asset, models, &mut 0)?,
        None => None,
    };
    model.ok_or_else(|| {
        format!("{id} has no model with bones (run plugin.animation.bind on its model, or import or replace it with rebind: true)")
    })
}
/// Whether [`query_bone`] can find this bone while the game runs.
pub(crate) fn find_bone(p: &Project, id: &str, bone: &str, models: &mut Bound) -> Result<()> {
    let model = find_model(p, id, models)?;
    let known = hit_region::valid_bone_name(bone) && model.rig.node_index(bone).is_some();
    if known { Ok(()) } else { Err(format!("the model of {id} has no bone {bone}")) }
}

/// Shared entry point for `{ type: "bone", actor, bone }` across SDK, world queries, and host tools.
pub(crate) fn query_bone(
    stage: &Stage,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
    tick: u32,
    cache: &PoseCache,
    actor: &str,
    bone: &str,
) -> Result<Option<BoneTransform>> {
    let catalog = stage.animated_models.as_ref().map_err(Clone::clone)?;
    catalog.bone_world(physics, poses, tick, cache, actor, bone)
}

/// Shared entry point for `{ type: "hitRegions", actor }` across SDK, world queries, and host tools.
pub(crate) fn query_hit_regions(
    stage: &Stage,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
    tick: u32,
    cache: &PoseCache,
    actor: &str,
) -> Result<Vec<PosedHitRegion>> {
    if !valid_id(actor) {
        return Err(format!(
            "hitRegions query requires a valid actor ID, got {actor:?}"
        ));
    }
    let catalog = stage.animated_models.as_ref().map_err(Clone::clone)?;
    let Some(link) = physics
        .config()
        .hit_regions
        .iter()
        .find(|l| l.actor == actor)
    else {
        return Ok(Vec::new());
    };
    Ok(catalog
        .actor_hit_regions(physics, poses, tick, cache, link)?
        .map_or_else(Vec::new, |r| (*r).clone()))
}

/// Shared entry point for ray/sweep/overlap physics queries with optional animated hit regions.
#[cfg(test)]
pub(crate) fn query_physics(
    stage: &Stage,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
    tick: u32,
    frame_cache: &FrameQueries,
    pose_cache: &PoseCache,
    query: &PhysicsQuery,
) -> Result<Vec<Hit>> {
    query_physics_at(stage, physics, poses, None, tick, frame_cache, pose_cache, query)
}

/// Shared entry point for ray/sweep/overlap physics queries with optional animated
/// hit regions and deterministic intra-tick (`filter.subtick`) pose interpolation.
#[allow(clippy::too_many_arguments)]
pub(crate) fn query_physics_at(
    stage: &Stage,
    physics: &Physics,
    poses: &BTreeMap<String, Presentation>,
    previous: Option<&crate::Patched<Presentation>>,
    tick: u32,
    frame_cache: &FrameQueries,
    pose_cache: &PoseCache,
    query: &PhysicsQuery,
) -> Result<Vec<Hit>> {
    let filter = query.filter();
    let subtick = subtick_key(filter.subtick)?;
    let use_subtick = subtick.1 < FULL_SUBTICK && previous.is_some();
    if !filter.hit_regions || physics.config().hit_regions.is_empty() {
        return if let (true, Some(prev)) = (use_subtick, previous) {
            physics.query_subtick(&stage.terrain, query, f64::from(subtick.0), prev, None)
        } else {
            frame_cache.cast(physics, &stage.terrain, query)
        };
    }
    let catalog = stage.animated_models.as_ref().map_err(Clone::clone)?;
    let active = catalog.active_hit_regions(
        physics,
        poses,
        previous,
        tick,
        subtick,
        pose_cache,
        filter,
    )?;
    if let (true, Some(prev)) = (use_subtick, previous) {
        physics.query_subtick(&stage.terrain, query, f64::from(subtick.0), prev, Some(&active))
    } else {
        frame_cache.cast_with_hit_regions(physics, &stage.terrain, query, &active)
    }
}
