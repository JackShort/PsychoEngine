//! Stable attachment sampling for simulation. A prepared read-only catalog
//! belongs to a stage. Shared core palettes keep two captures at most.
use super::*;
use crate::visual::{
    evaluator::{ClipSamples, Local, Playback, Pose},
    joints::{self, Blend},
    placement,
};
use crate::{Presentation, Project, Visual};
use glam::Mat4;
use wire::key;

pub mod actors;
pub mod asset;
mod read;
mod write;
pub(super) use write::{Write, solve};
#[cfg(test)]
mod tests;
pub const MAX_SAMPLED_NODES: usize = 1_048_576;
pub const MAX_SAMPLE_WORK: usize = 64 * 1024 * 1024;

pub fn required(p: &Project) -> bool {
    p.game
        .host()
        .into_iter()
        .flat_map(|v| v.plugins.values())
        .any(|plugin| {
            plugin.manifest.imports.iter().any(|k| {
                matches!(
                    k.as_str(),
                    "psy_v2.bone" | "psy_v2.joint_read" | "psy_v2.joint_write"
                )
            })
        })
}

#[derive(Default)]
pub(crate) struct Catalog {
    pub(crate) slots: Vec<crate::visual::ensemble::Slot>,
    palettes: Vec<[actors::Memo; 2]>,
    actors: Map<u32, Actor>,
    models: Map<u32, Option<asset::Data>>,
    repeats: Map<u32, usize>,
}

struct Actor {
    anchor: placement::Anchor,
    direct: bool,
    parts: Map<u32, Option<Part>>,
}

struct Part {
    asset: u32,
    slot: Option<usize>,
    local: Mat4,
    clip: Option<usize>,
    speed: f32,
    looping: bool,
    primary: bool,
    visible: bool,
}

struct Builder<'a> {
    project: &'a Project,
    catalog: Catalog,
    assets: Map<u32, &'a str>,
    bytes: usize,
}
impl<'a> Builder<'a> {
    fn load(&mut self, id: &'a str) -> Result<u32> {
        let hash = key(id);
        if let Some(old) = self.assets.insert(hash, id) {
            if old != id {
                return Err(format!("animation asset key collision: {old} and {id}"));
            }
            return Ok(hash);
        }
        let source = self
            .project
            .assets
            .get(id)
            .ok_or_else(|| format!("missing animation asset {id}"))?;
        let data = source
            .settings
            .get(asset::FIELD)
            .map(|_| asset::Data::load(source, &mut self.bytes))
            .transpose()
            .map_err(|e| format!("asset {id}: {e}"))?;
        self.catalog.models.insert(hash, data);
        Ok(hash)
    }
    fn visit(
        &mut self,
        actor: &mut Actor,
        v: &'a Visual,
        parent: Mat4,
        path: &str,
        visible: bool,
    ) -> Result<()> {
        let local = placement::local(parent, v);
        let primary = path == "Visual";
        let visible = visible && (primary || v.visible) && v.opacity > 0.;
        let part = if let Some(id) = v.asset.as_deref() {
            let asset = self.load(id)?;
            let model = self.catalog.models[&asset].as_ref();
            let fit = placement::fit(local, v.size, model.and_then(|m| m.correction.as_ref()));
            if !fit.is_finite() {
                return Err(format!("nonfinite animated placement {path}"));
            }
            let clip = match (v.clip.as_deref(), model) {
                (Some(name), Some(m)) => Some(
                    m.rig
                        .clips
                        .iter()
                        .position(|c| c.name == name)
                        .ok_or_else(|| format!("missing {path} clip {name}"))?,
                ),
                _ => None,
            };
            Some(Part {
                asset,
                slot: None,
                local: fit,
                clip,
                primary,
                visible,
                speed: v.speed,
                looping: v.looping,
            })
        } else {
            None
        };
        if actor.parts.insert(key(path), part).is_some() {
            return Err(format!("animation part key collision at {path}"));
        }
        for (i, child) in v.parts.iter().enumerate() {
            self.visit(actor, child, local, &format!("{path}.parts.{i}"), visible)?;
        }
        Ok(())
    }
}

impl Catalog {
    pub(super) fn prepare(p: &Project) -> Result<Option<Arc<Self>>> {
        if !required(p) {
            return Ok(None);
        }
        let mut builder = Builder {
            project: p,
            catalog: Self::default(),
            assets: Map::new(),
            bytes: 0,
        };
        for e in &p.scene.entities {
            let Some(v) = &e.components.visual else {
                continue;
            };
            let anchor = placement::Anchor::new(p, e)?;
            let direct = anchor.controller.as_deref() == Some(e.id.as_str());
            let mut actor = Actor {
                anchor,
                direct,
                parts: Map::new(),
            };
            builder
                .visit(&mut actor, v, Mat4::IDENTITY, "Visual", true)
                .map_err(|e2| format!("{}: {e2}", e.id))?;
            for part in actor.parts.values().flatten() {
                *builder.catalog.repeats.entry(part.asset).or_default() += 1;
            }
            if builder.catalog.actors.insert(key(&e.id), actor).is_some() {
                return Err(format!("animation entity key collision at {}", e.id));
            }
        }
        builder.register_ensemble()?;
        Ok(Some(Arc::new(builder.catalog)))
    }
}

/// A model's checked pose binding outside any plugin dispatch: its rig,
/// animation keys and correction. A linked physics ragdoll starts from the
/// pose this evaluates. Ensemble actors are not models and are refused.
pub(crate) fn binding(
    source: &crate::Asset,
    total: &mut usize,
) -> Result<(crate::visual::evaluator::Rig, Vec<crate::visual::evaluator::Key>, Option<[f32; 16]>)> {
    if source.format == "actor" {
        return Err("an ensemble actor has no single rig".into());
    }
    let data = asset::Data::load(source, total)?;
    Ok((data.rig, data.keys, data.correction))
}

pub(crate) fn ensemble(stage: &crate::Stage) -> Option<&Catalog> {
    stage.plugins.as_ref().ok()?.1.animation.as_deref()
}
type Presentations = Map<String, Presentation>;
struct Sample {
    actor: Option<actors::Palette>,
    nodes: Vec<Mat4>,
    locals: Vec<Local>,
    visible: bool,
}
struct Pair {
    current: Sample,
    previous: Sample,
}
#[derive(Default)]
pub(super) struct Cache {
    samples: Map<(u32, u32, u32), Pair>,
    // These only live for one guest dispatch. Budgets still charge every
    // actor and both ticks, independent of how many clocks match.
    reused: Map<u32, ClipSamples>,
    reserved: usize,
    nodes: usize,
    work: usize,
}

#[allow(clippy::too_many_arguments)]
fn sample(
    view: guest::View<'_>,
    previous: bool,
    frame: Option<&joints::Frame>,
    actor: &Actor,
    part: &Part,
    data: &asset::Data,
    tick: u32,
    blend: Blend<'_>,
    shared: Option<&mut ClipSamples>,
) -> Result<Sample> {
    if let Some(rig) = &data.actor {
        return actors::sample(view, previous, part, rig, blend, frame);
    }
    let poses = if previous { view.previous } else { view.poses };
    let source = actor
        .anchor
        .controller
        .as_ref()
        .and_then(|id| poses.get(id));
    let driven = source.is_some();
    let fallback = Presentation {
        visible: actor.anchor.visible,
        seconds: tick as f32 / crate::HZ as f32,
        ..Default::default()
    };
    let state = source.unwrap_or(&fallback);
    let parent = if driven {
        placement::driven(state, actor.anchor.relative)
    } else {
        actor.anchor.fallback
    };
    let model = parent * part.local;
    let (clip, animation, looping, _) = placement::select(
        &data.rig,
        state,
        actor.direct,
        driven,
        part.primary,
        part.clip,
        part.looping,
    );
    let mut pose = Pose::default();
    let playback = Playback {
        clip,
        animation,
        looping,
        seconds: state.seconds,
        speed: part.speed,
        model,
    };
    if let Some(cache) = shared {
        cache.sample(&data.rig, &data.keys, playback, &mut pose, blend);
    } else {
        data.rig.controlled_staged(&data.keys, playback, &mut pose, blend);
    }
    let mut nodes = pose.world;
    for m in &mut nodes {
        *m = model * *m;
        if !m.is_finite() {
            return Err("animated transform produced a nonfinite bone matrix".into());
        }
    }
    let visible = part.visible
        && state.visible
        && (actor.direct || actor.anchor.visible)
        && state.opacity > 0.;
    Ok(Sample {
        actor: None,
        nodes,
        locals: pose.local,
        visible,
    })
}

fn work(poses: &Presentations, actor: &Actor, data: &asset::Data) -> usize {
    let layers = actor
        .anchor
        .controller
        .as_ref()
        .and_then(|id| poses.get(id))
        .and_then(|p| p.animation.as_ref())
        .map_or(0, |a| {
            usize::from(a.transition.is_some())
                + a.history.len()
                + a.layers.len()
                + a.look.len()
                + 2 * a.ik.len()
                + 4 * usize::from(a.locomotion.is_some())
        });
    data.cost.saturating_mul(1 + layers)
}

/// Include static and nested model placements too. A plugin can observe a
/// non-driven prop or the child of a driven root. Omit unrelated assets.
pub(super) fn bind(p: &Project, base: String) -> String {
    if !required(p) {
        return base;
    }
    fn collect<'a>(v: &'a Visual, ids: &mut Set<&'a str>) {
        if let Some(id) = v.asset.as_deref() {
            ids.insert(id);
        }
        for child in &v.parts {
            collect(child, ids);
        }
    }
    let mut ids = Set::new();
    ids.extend(
        p.assets
            .iter()
            .filter(|(_, a)| a.format == "actor" && a.settings.get(asset::FIELD).is_some())
            .map(|(id, _)| id.as_str()),
    );
    let rows = p
        .scene
        .entities
        .iter()
        .map(|e| {
            if let Some(v) = &e.components.visual {
                collect(v, &mut ids)
            }
            (
                &e.id,
                &e.parent,
                &e.components.transform,
                &e.components.visual,
            )
        })
        .collect::<Vec<_>>();
    let pins = ids
        .iter()
        .map(|&id| {
            let source = p.assets.get(id);
            let binding = source.and_then(|a| a.settings.get(asset::FIELD));
            (
                id,
                source.map(|a| &a.digest),
                binding.map(|b| (&b["meshId"], &b["rigId"])),
            )
        })
        .collect::<Vec<_>>();
    crate::fingerprint(&("pose-v1", base, rows, pins))
}

#[cfg(any(feature = "compiler", test))]
impl crate::Arcade {
    /// Read-only host diagnostics. Resolve stable IDs through this stage's
    /// catalog. Rows are capped independently of the guest state budget.
    pub fn joint_controls(&self, stage: &crate::Stage) -> Value {
        const LIMIT: usize = 64;
        let mut rows = Vec::new();
        let mut count = 0usize;
        let mut placements = 0usize;
        let plan = stage.plugins.as_ref().ok().map(|p| &p.1);
        for (entity, parts) in &self.joint_layers.current {
            for (part, edits) in parts {
                placements += 1;
                count += edits.before.len() + edits.after.len();
                if rows.len() >= LIMIT {
                    continue;
                }
                let asset = edits.asset;
                let model = plan.and_then(|p| p.animation.as_ref()?.models.get(&asset)?.as_ref());
                let actor = plan.and_then(|p| p.symbols.get(entity));
                let mesh = blake3::Hash::from_bytes(std::array::from_fn(|i| {
                    edits.mesh[i / 4].to_le_bytes()[i % 4]
                }))
                .to_hex();
                for (when, controls) in [("beforeIK", &edits.before), ("afterIK", &edits.after)] {
                    for (node, influence) in controls.iter().take(LIMIT - rows.len()) {
                        let name = model
                            .and_then(|m| m.rig.nodes.get(*node as usize))
                            .map(|n| &n.name);
                        let owner = plan
                            .and_then(|p| p.programs.keys().find(|s| key(s) == influence.owner));
                        rows.push(json!({
                            "entity":actor,"entityKey":entity,"partKey":part,"assetKey":asset,
                            "meshId":mesh.as_str(),"node":node,"name":name,
                            "sourceTick":edits.tick,"stage":when,"owner":owner,"ownerKey":influence.owner,
                            "target":influence.target,"weights":influence.weights
                        }));
                    }
                }
            }
        }
        json!({"count":count,"placements":placements,"omitted":count-rows.len(),"rows":rows})
    }
}
