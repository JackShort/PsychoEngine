//! Exact per-exposure attachments and actor controls. The registry is built
//! from the same sealed model slots, corrections and channel keys as the
//! WebGPU player. No source model files or editor state are consulted.
use super::*;
use glam::{Mat4, Vec3};
use std::collections::{BTreeMap, BTreeSet};
use timeline::{Actor, Shot, Track};
use world::{
    Presentation,
    plugins::simulation::key,
    visual::{self, evaluator, film, joints::History, placement},
};

mod controls;
pub(super) use controls::PoseTrack;

fn primary() -> String {
    "Visual".into()
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub(super) struct Attachment {
    #[serde(default = "primary")]
    part: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    node: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    socket: Option<String>,
}
impl Attachment {
    pub fn check(&self) -> Result<()> {
        let names = [&self.node, &self.role, &self.socket];
        ensure!(
            names.into_iter().flatten().count() == 1
                && names
                    .into_iter()
                    .flatten()
                    .all(|n| !n.is_empty() && n.len() <= 256),
            "rig requires exactly one node, role or socket"
        );
        ensure!(self.part.len() <= 320, "oversized Visual part address");
        Ok(())
    }
}

type Address = (String, String);
struct Part {
    anchor: placement::Anchor,
    local: Mat4,
    speed: f32,
    looping: bool,
    clip: Option<usize>,
    slot: usize,
    roles: BTreeMap<String, usize>,
}
struct Target {
    address: Address,
    node: usize,
    offset: Vec3,
    annotation: Value,
}
struct Exposure {
    current: Option<Presentation>,
    previous: Option<Presentation>,
    enabled: bool,
    history: History,
}

#[derive(Default)]
pub(super) struct Catalog {
    parts: BTreeMap<Address, Part>,
    keys: Vec<evaluator::Key>,
    models: Vec<art::visual::Model>,
    targets: BTreeMap<String, Target>,
    history: BTreeMap<String, Vec<Exposure>>,
    seconds_per_frame: f64,
}
pub(super) fn needed(seq: &Sequence) -> bool {
    seq.bindings.values().any(|b| b.rig.is_some())
        || seq
            .shots
            .iter()
            .any(|s| s.actors.values().any(|a| a.pose.is_some()))
}
#[derive(Clone, Copy)]
pub(super) struct Source<'a> {
    pub meta: &'a Path,
    pub authored: &'a Project,
}

// Keep grouping, slot consumption and fit order identical to Visual::Planner.
// This traversal is also used by authored-geometry clearance queries.
pub(super) struct Instance<'a> {
    pub entity: &'a str,
    pub path: String,
    pub anchor: &'a placement::Anchor,
    pub visual: &'a world::Visual,
    pub slot: usize,
    pub local: Mat4,
    pub opacity: f32,
}
pub(super) fn instances(
    p: &Project,
    models: &art::visual::Catalog,
    mut visitor: impl FnMut(Instance<'_>) -> Result<()>,
) -> Result<()> {
    #[allow(clippy::too_many_arguments)]
    fn descend(
        entity: &str,
        v: &world::Visual,
        path: String,
        parent: Mat4,
        opacity: f32,
        anchor: &placement::Anchor,
        models: &art::visual::Catalog,
        cursor: &mut std::slice::Iter<'_, u32>,
        visitor: &mut impl FnMut(Instance<'_>) -> Result<()>,
    ) -> Result<()> {
        let local = placement::local(parent, v);
        let opacity = if path == "Visual" || v.visible {
            opacity * v.opacity
        } else {
            0.
        };
        if v.kind != "group" {
            let slot = *cursor.next().context("missing sealed Visual slot")? as usize;
            let model = models
                .models
                .get(slot)
                .context("unknown sealed Visual slot")?;
            ensure!(
                model.source == v.asset.as_deref().unwrap_or(&v.kind),
                "Visual identity differs from sealed model for {entity} {path}"
            );
            let fit = placement::fit(local, v.size, model.correction.as_ref());
            ensure!(fit.is_finite(), "nonfinite model placement");
            visitor(Instance {
                entity,
                path: path.clone(),
                anchor,
                visual: v,
                slot,
                local: fit,
                opacity,
            })?;
        }
        for (i, child) in v.parts.iter().enumerate() {
            descend(
                entity,
                child,
                format!("{path}.parts.{i}"),
                local,
                opacity,
                anchor,
                models,
                cursor,
                visitor,
            )?;
        }
        Ok(())
    }
    let mut cursor = models.slots.iter();
    for e in &p.scene.entities {
        if let Some(v) = &e.components.visual {
            let root = placement::Anchor::new(p, e).map_err(anyhow::Error::msg)?;
            descend(
                &e.id,
                v,
                primary(),
                Mat4::IDENTITY,
                1.,
                &root,
                models,
                &mut cursor,
                &mut visitor,
            )?;
        }
    }
    ensure!(cursor.next().is_none(), "unused sealed Visual slot");
    Ok(())
}

pub(super) fn foundation(
    meta: &Path,
    scene: &art::scene::Manifest,
) -> Result<art::scene::Geometry> {
    let page = scene
        .pages
        .iter()
        .find(|p| p.id == 0)
        .context("missing foundation geometry")?;
    let file = project::local(
        meta.parent().context("missing scene folder")?,
        "scenery/foundation.mesh",
    )?;
    let data = art::scene::Geometry::decode(page, &fs::read(file)?).map_err(anyhow::Error::msg)?;
    scene
        .visuals
        .validate(&data.visuals)
        .map_err(anyhow::Error::msg)?;
    Ok(data)
}

impl Catalog {
    pub fn new(p: &Project, seq: &Sequence, source: Option<Source<'_>>) -> Result<Self> {
        if !needed(seq) {
            return Ok(Self::default());
        }
        let source = source.context("bind rig controls to a sealed build using build")?;
        let scene: art::scene::Manifest = project::json_file(source.meta)?;
        let keys = foundation(source.meta, &scene)?.visuals.keys;
        let mut want = BTreeSet::new();
        for b in seq.bindings.values() {
            if let Some(r) = &b.rig {
                want.insert((b.entity.clone(), r.part.clone()));
            }
        }
        for shot in &seq.shots {
            for (id, a) in &shot.actors {
                if let Some(track) = &a.pose {
                    want.insert((id.clone(), track.part.clone()));
                }
            }
        }
        let mut parts = BTreeMap::new();
        let mut rig_count = BTreeMap::<String, usize>::new();
        instances(p, &scene.visuals, |v| {
            let model = &scene.visuals.models[v.slot];
            if !model.rig.is_empty() {
                *rig_count.entry(v.entity.into()).or_default() += 1;
            }
            let address = (v.entity.to_owned(), v.path);
            if !want.contains(&address) {
                return Ok(());
            }
            ensure!(
                !model.rig.is_empty() && v.opacity > 0.,
                "attachment requires an articulated visible Visual on {} {}",
                address.0,
                address.1
            );
            let asset = p
                .assets
                .get(&model.source)
                .context("rig has no sealed model")?;
            let original = source
                .authored
                .assets
                .get(&model.source)
                .context("missing model in pinned revision")?;
            ensure!(
                asset.digest == original.digest,
                "pinned rig metadata differs from model {}",
                model.source
            );
            let roles = original.settings["character"]["skeleton"]
                .get("roles")
                .cloned()
                .map(serde_json::from_value)
                .transpose()?
                .unwrap_or_default();
            let clip = v
                .visual
                .clip
                .as_ref()
                .map(|label| {
                    model.rig.clip_index(label).with_context(|| {
                        format!("model {} lacks Visual clip {label}", model.source)
                    })
                })
                .transpose()?;
            parts.insert(
                address,
                Part {
                    anchor: v.anchor.clone(),
                    slot: v.slot,
                    local: v.local,
                    speed: v.visual.speed,
                    looping: v.visual.looping,
                    clip,
                    roles,
                },
            );
            Ok(())
        })?;
        for (id, path) in &want {
            ensure!(
                parts.contains_key(&(id.clone(), path.clone())),
                "no articulated part at {id} {path}"
            );
        }
        let mut bank = Self {
            parts,
            keys,
            models: scene.visuals.models,
            seconds_per_frame: seq.fps[1] as f64 / seq.fps[0] as f64,
            ..Default::default()
        };
        for (id, b) in &seq.bindings {
            let Some(a) = &b.rig else { continue };
            let address = (b.entity.clone(), a.part.clone());
            let part = &bank.parts[&address];
            let model = &bank.models[part.slot];
            let node = if let Some(role) = &a.role {
                *part
                    .roles
                    .get(role)
                    .filter(|i| **i < model.rig.nodes.len())
                    .with_context(|| format!("binding {id} has unresolved prepared role {role}"))?
            } else {
                let label = a
                    .node
                    .clone()
                    .unwrap_or_else(|| format!("socket.{}", a.socket.as_deref().unwrap()));
                model.rig.node_index(&label).with_context(|| {
                    format!("binding {id} has unknown or ambiguous rig node {label}")
                })?
            };
            bank.history.entry(b.entity.clone()).or_default();
            let annotation = json!({"asset":model.source,"part":a.part,"node":model.rig.nodes[node].name,
                "index":node,"role":a.role,"socket":a.socket,"controller":part.anchor.controller,
                "localOffset":b.offset});
            bank.targets.insert(
                id.clone(),
                Target {
                    address,
                    node,
                    offset: glam::DVec3::from(b.offset).as_vec3(),
                    annotation,
                },
            );
        }
        for s in &seq.shots {
            for (id, a) in &s.actors {
                if let Some(track) = &a.pose {
                    let part = &bank.parts[&(id.clone(), track.part.clone())];
                    ensure!(
                        part.anchor.controller.as_ref() == Some(id),
                        "actor pose {id} must be controlled by its own Driver or Body"
                    );
                    if track.has_animation() {
                        ensure!(
                            track.part == "Visual" && rig_count[id] == 1,
                            "clip layers, IK, look and morph controls need one primary rig on {id}. Use addressed joint tracks for nested rigs"
                        );
                    }
                    if let Some(clip) = &a.clip {
                        ensure!(
                            bank.models[part.slot].rig.clip_index(clip).is_some(),
                            "unknown base clip {clip} on {id}"
                        );
                    }
                    track
                        .resolve(part, &bank.models[part.slot].rig)
                        .with_context(|| format!("actor {id} shot {}", s.id))?;
                }
            }
        }
        Ok(bank)
    }

    pub fn commit(&mut self, state: &world::State, bytes: &mut usize) -> Result<()> {
        for (entity, frames) in &mut self.history {
            let actor = self
                .parts
                .range((entity.clone(), String::new())..)
                .next()
                .filter(|((id, _), _)| id == entity)
                .context("missing actor placement")?
                .1;
            let mut exposure = Exposure {
                current: None,
                previous: None,
                enabled: true,
                history: History::default(),
            };
            if let Some(host) = state.host() {
                if let Some(id) = &actor.anchor.controller {
                    exposure.current = host.poses.get(id).cloned();
                    exposure.previous = host.previous.get(id).cloned();
                    exposure.enabled = host.physics.pose(id).is_none_or(|b| b.enabled);
                }
                exposure.history = host.joint_layers.actor(key(entity));
            }
            *bytes += std::mem::size_of::<Exposure>();
            for p in [&exposure.current, &exposure.previous]
                .into_iter()
                .flatten()
            {
                if let Some(a) = &p.animation {
                    *bytes += serde_json::to_vec(a)?.len() * 2;
                }
            }
            if !exposure.history.is_empty() {
                *bytes += serde_json::to_vec(&exposure.history)?.len() * 2;
            }
            ensure!(
                *bytes <= 96 * 1024 * 1024,
                "actor binding history exceeds 96 MiB, shorten the take"
            );
            frames.push(exposure);
        }
        Ok(())
    }
    pub fn annotation(&self, id: &str) -> Option<&Value> {
        self.targets.get(id).map(|t| &t.annotation)
    }

    pub fn actor(&self, id: &str, layer: &Actor, shot: &Shot, frame: f64) -> Result<Value> {
        use super::clock::bounded;
        use glam::DQuat;
        let mut pose = json!({});
        if let Some(clip) = &layer.clip {
            pose["clip"] = json!(clip);
        }
        for (key, curve) in &layer.tracks {
            let v = curve.value(frame);
            pose[key] = match key.as_str() {
                "rotation" => json!(DQuat::from_array(v.to_array()).normalize().to_array()),
                "translation" | "scale" | "tint" => {
                    let (lo, hi) = match key.as_str() {
                        "scale" => (0.0001, 1000.),
                        "tint" => (0., 64.),
                        _ => (-10000., 10000.),
                    };
                    for x in v.truncate().to_array() {
                        bounded(key, x, lo, hi)?;
                    }
                    json!(v.truncate().to_array())
                }
                _ => json!(bounded(
                    key,
                    v.x,
                    0.,
                    match key.as_str() {
                        "opacity" => 1.,
                        "emission" => 10000.,
                        _ => 1e6,
                    }
                )?),
            }
        }

        if let Some(track) = &layer.pose {
            let part = &self.parts[&(id.to_owned(), track.part.clone())];
            let elapsed = (frame - f64::from(shot.range[0])).max(0.) * self.seconds_per_frame;
            let controls = track.sample(part, &self.models[part.slot], frame, elapsed)?;
            controls.validate().map_err(anyhow::Error::msg)?;
            pose["pose"] = serde_json::to_value(controls)?;
        }
        Ok(pose)
    }

    pub fn anchor(
        &self,
        id: &str,
        tick: u32,
        ordinal: usize,
        alpha: f32,
        shot: &Shot,
        frame: f64,
    ) -> Result<Option<clock::Pose>> {
        let Some(t) = self.targets.get(id) else {
            return Ok(None);
        };
        let (entity, path) = &t.address;
        let part = &self.parts[&t.address];
        let model = &self.models[part.slot];
        let sample = self.history[entity]
            .get(ordinal)
            .context("rig sample outside take")?;
        let controller = part.anchor.controller.as_deref();
        let direct = controller == Some(entity.as_str());
        let driven = sample.current.is_some();
        let mut presentation = match &sample.current {
            Some(value) => value.sample(sample.previous.as_ref().unwrap_or(value), alpha),
            None => Presentation {
                visible: part.anchor.visible,
                seconds: (tick as f32 - (1. - alpha)).max(0.) / world::HZ as f32,
                ..Default::default()
            },
        };
        let mut overlay = None;
        if let Some(name) = controller
            && let Some(actor) = shot.actors.get(name)
        {
            let layer = self.actor(name, actor, shot, frame)?;
            let (posed, edit) = film::project(&presentation, &layer).map_err(anyhow::Error::msg)?;
            presentation = posed;
            if let Some(edit) = edit
                && !edit.joints.is_empty()
            {
                let mut staged = sample.history.clone();
                staged.direct(name, &edit);
                overlay = Some(staged);
            }
        }
        ensure!(
            presentation.visible
                && presentation.opacity > 0.
                && sample.enabled
                && (direct || part.anchor.visible),
            "binding {id} is hidden at tick {tick}"
        );
        let parent = if driven {
            placement::driven(&presentation, part.anchor.relative)
        } else {
            part.anchor.fallback
        };
        let world = parent * part.local;
        let (clip, animation, looping, missing) = placement::select(
            &model.rig,
            &presentation,
            direct,
            driven,
            path == "Visual",
            part.clip,
            part.looping,
        );
        let playback = evaluator::Playback {
            model: world,
            animation,
            clip,
            seconds: presentation.seconds,
            speed: part.speed,
            looping,
        };
        let blend = overlay.as_ref().unwrap_or(&sample.history).blend(
            key(entity),
            key(path),
            key(&model.source),
            alpha,
        );
        let mut out = evaluator::Pose::default();
        let stats = model
            .rig
            .controlled_staged(&self.keys, playback, &mut out, blend);
        ensure!(
            !missing && stats.missing_clips == 0,
            "binding {id} has a missing animation clip at tick {tick}"
        );
        let m = world * out.world[t.node];
        ensure!(
            m.is_finite() && m.determinant().abs() > 1e-18,
            "singular attachment transform for {id}"
        );
        let mut anchor = clock::Pose::matrix(m);
        anchor.at = m.transform_point3(t.offset).as_dvec3();
        ensure!(
            anchor.at.is_finite() && anchor.q.is_finite(),
            "nonfinite attachment transform for {id}"
        );
        Ok(Some(anchor))
    }
}
