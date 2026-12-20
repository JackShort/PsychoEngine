//! Serializable animation playback. Simulation owns clip clocks, transitions,
//! marker crossings and root displacement. The renderer samples this state.
use crate::{Presentation, Project, Result};
use glam::{Quat, Vec3};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

#[path = "locomotion.rs"]
mod locomotion;
pub use locomotion::*;
#[path = "fades.rs"]
mod fades;
pub use fades::FadeHistory;
#[path = "graph.rs"]
pub mod graph;
#[path = "ragdoll.rs"]
pub mod ragdoll;

/// Allows signed, exaggerated expressions while bounding malformed input.
pub const MORPH_LIMIT: f32 = 32.;

/// Optional per-node corrective expression applied after animation layers.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MorphControl {
    pub node: String,
    pub target: String,
    pub weight: f32,
    #[serde(default = "full_mix")]
    pub mix: f32,
}
fn full_mix() -> f32 {
    1.
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Layer {
    pub clip: String,
    pub seconds: f32,
    pub speed: f32,
    pub looping: bool,
    pub weight: f32,
    pub additive: bool,
    pub mask: Option<String>,
}
impl Default for Layer {
    fn default() -> Self {
        Self {
            clip: String::new(),
            seconds: 0.,
            speed: 1.,
            looping: true,
            weight: 1.,
            additive: false,
            mask: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Look {
    pub node: String,
    pub axis: [f32; 3],
    pub target: [f32; 3],
    pub weight: f32,
    pub limit: f32,
}
impl Default for Look {
    fn default() -> Self {
        Self {
            node: String::new(),
            axis: [0., 0., 1.],
            target: [0.; 3],
            weight: 1.,
            limit: std::f32::consts::PI,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Ik {
    pub root: String,
    pub joint: String,
    pub end: String,
    pub target: [f32; 3],
    pub pole: Option<[f32; 3]>,
    pub weight: f32,
}
impl Default for Ik {
    fn default() -> Self {
        Self {
            root: String::new(),
            joint: String::new(),
            end: String::new(),
            target: [0.; 3],
            pole: None,
            weight: 1.,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Transition {
    pub clip: Option<String>,
    pub seconds: f32,
    pub rate: f32,
    pub elapsed: f32,
    pub duration: f32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct Animation {
    pub fade: f32,
    pub rate: f32,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub layers: Vec<Layer>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub look: Vec<Look>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub ik: Vec<Ik>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub morphs: Vec<MorphControl>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locomotion: Option<Box<Locomotion>>,
    /// An authored state machine that owns the base pose in place of `clip`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub graph: Option<Box<graph::Machine>>,
    /// A physics pose blended over everything else. See `ragdoll.rs`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ragdoll: Option<Box<ragdoll::Ragdoll>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transition: Option<Transition>,
    #[serde(skip_serializing_if = "FadeHistory::is_empty")]
    pub history: FadeHistory,
}
impl Default for Animation {
    fn default() -> Self {
        Self {
            fade: 0.,
            rate: 1.,
            layers: vec![],
            look: vec![],
            ik: vec![],
            morphs: vec![],
            locomotion: None,
            graph: None,
            ragdoll: None,
            transition: None,
            history: FadeHistory::default(),
        }
    }
}
#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct AnimationChange {
    pub fade: Option<f32>,
    pub rate: Option<f32>,
    pub layers: Option<Vec<LayerInput>>,
    pub look: Option<Vec<Look>>,
    pub ik: Option<Vec<Ik>>,
    pub morphs: Option<Vec<MorphControl>>,
    pub locomotion: Option<LocomotionRequest>,
    pub graph: Option<graph::Request>,
    pub ragdoll: Option<ragdoll::Request>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Marker {
    pub name: String,
    pub time: f32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MotionClip {
    pub seconds: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<Marker>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub root: Vec<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locomotion: Option<GaitTrack>,
}
pub type Motion = BTreeMap<String, MotionClip>;

/// Omitted local time preserves the current clock of the same layer, even
/// when an agent updates its mask or weight on every simulation tick.
#[derive(Debug, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct LayerInput {
    pub clip: String,
    pub seconds: Option<f32>,
    pub speed: f32,
    pub looping: bool,
    pub weight: f32,
    pub additive: bool,
    pub mask: Option<String>,
}
impl Default for LayerInput {
    fn default() -> Self {
        Self {
            clip: String::new(),
            seconds: None,
            speed: 1.,
            looping: true,
            weight: 1.,
            additive: false,
            mask: None,
        }
    }
}

fn valid_name(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 256
}
fn valid_point(p: &[f32; 3]) -> bool {
    p.iter().all(|v| v.abs() <= 100_000.)
}
fn unit(v: f32) -> bool {
    (0.0..=1.).contains(&v)
}

impl Animation {
    fn apply(&mut self, changes: AnimationChange) -> Result<()> {
        if let Some(rate) = changes.rate {
            self.rate = rate
        }
        if let Some(fade) = changes.fade {
            self.fade = fade
        }
        if let Some(look) = changes.look {
            self.look = look
        }
        if let Some(ik) = changes.ik {
            self.ik = ik
        }
        if let Some(morphs) = changes.morphs {
            self.morphs = morphs
        }
        if let Some(request) = changes.locomotion {
            request.validate()?;
            if request.enabled {
                self.locomotion.get_or_insert_with(Default::default).request = request;
            } else if self.locomotion.take().is_some() && changes.rate.is_none() {
                self.rate = 1.;
            }
        }
        if let Some(request) = changes.graph {
            request.apply(&mut self.graph)?;
        }
        if self.graph.is_some() && self.locomotion.is_some() {
            return Err(
                "animation.graph and animation.locomotion both own the base pose. Disable one before enabling the other"
                    .into(),
            );
        }
        // After the graph request, so a get-up state wins over `enter`.
        if let Some(request) = changes.ragdoll {
            request.apply(&mut self.ragdoll, &mut self.graph)?;
        }
        if let Some(layers) = changes.layers {
            self.layers = layers
                .into_iter()
                .enumerate()
                .map(|(i, l)| {
                    let old = self.layers.get(i).filter(|old| old.clip == l.clip);
                    Layer {
                        seconds: l.seconds.unwrap_or_else(|| old.map_or(0., |s| s.seconds)),
                        clip: l.clip,
                        speed: l.speed,
                        looping: l.looping,
                        weight: l.weight,
                        additive: l.additive,
                        mask: l.mask,
                    }
                })
                .collect();
        }
        if !(0.0..=32.).contains(&self.rate) || !(0.0..=60.).contains(&self.fade) {
            return Err(
                "animation requires a playback rate from 0 to 32 and a fade up to 60 seconds"
                    .into(),
            );
        }
        if self.layers.len() > 8 || self.look.len() > 8 || self.ik.len() > 8 {
            return Err(
                "animation budget is 8 layers, 8 look targets and 8 two-bone IK chains".into(),
            );
        }
        if self.morphs.len() > 128 {
            return Err("animation budget is 128 morph controls".into());
        }
        let mut changed = std::collections::BTreeSet::new();
        for control in &self.morphs {
            if !valid_name(&control.node)
                || !valid_name(&control.target)
                || !unit(control.mix)
                || !(-MORPH_LIMIT..=MORPH_LIMIT).contains(&control.weight)
                || !changed.insert((&control.node, &control.target))
            {
                return Err(
                    "morphs need unique node and target names, a weight in -32..32 and mix in 0..1"
                        .into(),
                );
            }
        }
        for layer in &self.layers {
            if !valid_name(&layer.clip)
                || layer.mask.as_ref().is_some_and(|n| !valid_name(n))
                || !(-1e6..=1e6).contains(&layer.seconds)
                || !(-32.0..=32.).contains(&layer.speed)
                || !unit(layer.weight)
            {
                return Err("invalid layer name, weight, time, speed or mask".into());
            }
        }
        for aim in &self.look {
            if !valid_name(&aim.node)
                || !valid_point(&aim.axis)
                || Vec3::from_array(aim.axis).length_squared() < 1e-12
                || !valid_point(&aim.target)
                || !unit(aim.weight)
                || !(0.0..=std::f32::consts::PI).contains(&aim.limit)
            {
                return Err("look requires a node, a local nonzero axis, a world target, weight 0..1 and a limit up to PI radians".into());
            }
        }
        for chain in &self.ik {
            if ![&chain.root, &chain.joint, &chain.end]
                .into_iter()
                .all(|s| valid_name(s))
                || chain.root == chain.joint
                || chain.joint == chain.end
                || chain.root == chain.end
                || !valid_point(&chain.target)
                || chain.pole.as_ref().is_some_and(|v| !valid_point(v))
                || !unit(chain.weight)
            {
                return Err("IK requires distinct root, joint and end names, a world target, an optional pole and weight 0..1".into());
            }
        }
        Ok(())
    }
}
impl Transition {
    pub fn weight(&self) -> f32 {
        let t = (self.elapsed / self.duration.max(1e-8)).clamp(0., 1.);
        t * t * (3. - 2. * t)
    }
}

pub fn interpolate(current: &Presentation, old: &Presentation, t: f32) -> Option<Animation> {
    let mut pose = current.animation.clone()?;
    pose.subframe(current, old, t);
    if let Some(machine) = pose.graph.as_deref_mut() {
        let before = old.animation.as_ref().and_then(|a| a.graph.as_deref());
        machine.subframe(before, t);
    }
    if let Some(ragdoll) = pose.ragdoll.as_deref_mut() {
        ragdoll.subframe(old.animation.as_ref().and_then(|a| a.ragdoll.as_deref()), t);
    }
    let Some(last) = &old.animation else {
        return Some(pose);
    };
    let mix = |a: f32, b: f32| a + (b - a) * t;
    let xyz =
        |a: [f32; 3], b: [f32; 3]| Vec3::from_array(a).lerp(Vec3::from_array(b), t).to_array();
    for (a, b) in last.layers.iter().zip(&mut pose.layers) {
        if a.clip == b.clip && a.mask == b.mask {
            b.seconds = mix(a.seconds, b.seconds);
            b.weight = mix(a.weight, b.weight);
        }
    }
    for b in &mut pose.morphs {
        if let Some(a) = last
            .morphs
            .iter()
            .find(|a| a.node == b.node && a.target == b.target)
        {
            b.weight = mix(a.weight, b.weight);
            b.mix = mix(a.mix, b.mix);
        }
    }
    for (a, b) in last.look.iter().zip(&mut pose.look) {
        if a.node == b.node {
            b.target = xyz(a.target, b.target);
            b.weight = mix(a.weight, b.weight);
        }
    }
    for (a, b) in last.ik.iter().zip(&mut pose.ik) {
        if a.root == b.root && a.joint == b.joint && a.end == b.end {
            b.target = xyz(a.target, b.target);
            b.weight = mix(a.weight, b.weight);
            if let (Some(p), Some(q)) = (a.pole, b.pole) {
                b.pole = Some(xyz(p, q));
            }
        }
    }
    if let (Some(a), Some(b)) = (&last.locomotion, &mut pose.locomotion) {
        b.interpolate(a, t)
    }
    Some(pose)
}
/// Preserve exact integral tick boundaries through single-precision storage.
/// A fractional cursor or variable rate still advances from its explicit time.
fn advance(value: f32, rate: f32) -> f32 {
    if rate == 0. {
        return value;
    }
    let ticks = value as f64 * crate::HZ as f64;
    let nearest = ticks.round();
    let origin = if (nearest - ticks).abs() <= ticks.abs() * f32::EPSILON as f64 {
        nearest
    } else {
        ticks
    };
    ((origin + rate as f64) / crate::HZ as f64) as f32
}
impl Presentation {
    pub fn animate(
        &mut self,
        clip: Option<String>,
        seconds: Option<f32>,
        change: Option<AnimationChange>,
    ) -> Result<()> {
        let rate = self.animation.as_ref().map_or(1., |a| a.rate);
        if let Some(c) = change {
            let mut animation = self.animation.clone().unwrap_or_default();
            animation.apply(c)?;
            self.animation = Some(animation);
        }
        if let Some(v) = clip {
            let clip = (!v.is_empty()).then_some(v);
            if clip != self.clip {
                if let Some(a) = &mut self.animation {
                    let previous_looping = a.locomotion.as_ref().map(|g| g.previous_looping);
                    if let Some(gait) = a.locomotion.as_mut() {
                        gait.previous_looping = gait.looping;
                        gait.decision = None;
                    }
                    let next = (a.fade > 0.).then(|| Transition {
                        clip: self.clip.clone(),
                        seconds: self.seconds,
                        rate,
                        elapsed: 0.,
                        duration: a.fade,
                    });
                    a.history.replace(&mut a.transition, next, previous_looping);
                }
                self.seconds = 0.;
                self.clip = clip;
            }
        }
        if let Some(v) = seconds {
            // A scripted indexed action can restart in place. Skipping
            // backwards over an interval must not reverse its movement or
            // play every crossed contact marker a second time.
            if let Some(gait) = self.animation.as_mut().and_then(|a| a.locomotion.as_mut()) {
                gait.jumped = true;
                gait.decision = None;
            }
            self.seconds = v
        }
        Ok(())
    }
    pub fn advance_animation(&mut self) {
        let rate = self.animation.as_ref().map_or(1., |a| a.rate);
        self.seconds = advance(self.seconds, rate);
        if let Some(a) = &mut self.animation {
            if let Some(gait) = a.locomotion.as_mut() {
                gait.jumped = false;
            }
            if let Some(t) = &mut a.transition {
                t.step();
                if t.elapsed >= t.duration {
                    a.transition = None;
                }
            }
            a.history.step(a.transition.is_some());
            if a.ragdoll.as_deref_mut().is_some_and(|r| !r.step()) {
                a.ragdoll = None;
            }
            for layer in &mut a.layers {
                layer.seconds = advance(layer.seconds, layer.speed);
            }
        }
    }
}

pub fn validate_motion(tracks: &Motion) -> Result<()> {
    let mut samples = 0usize;
    if tracks.len() > 256 {
        return Err("at most 256 motion clips".into());
    }
    locomotion::validate_tracks(tracks)?;
    for (key, track) in tracks {
        let n = track.root.len();
        samples += n;
        if !valid_name(key)
            || !(0.0..=86_400.).contains(&track.seconds)
            || track.markers.len() > 256
            || track
                .markers
                .iter()
                .any(|m| !crate::valid_id(&m.name) || !(0.0..=track.seconds).contains(&m.time))
            || n == 1
            || n > 4097
            || samples > 65_536
            || track.root.iter().any(|p| !valid_point(p))
            || n > 0 && (track.seconds <= 0. || track.root[0] != [0.; 3])
        {
            return Err(format!(
                "invalid motion metadata or sample budget for {key}"
            ));
        }
    }
    Ok(())
}

#[derive(Debug, Clone)]
struct Binding {
    asset: String,
    offset: Vec3,
    scale: Vec3,
    rotation: Quat,
    speed: f32,
    looping: bool,
}
#[derive(Debug, Clone, Default)]
pub struct Timelines {
    clips: BTreeMap<String, Motion>,
    indexes: BTreeMap<String, std::sync::Arc<MotionIndex>>,
    graphs: BTreeMap<String, std::sync::Arc<graph::Compiled>>,
    actors: BTreeMap<String, Binding>,
    invalid: Option<String>,
}
impl Timelines {
    pub fn new(p: &Project) -> Self {
        let mut result = Self::default();
        result.compile_graphs(p);
        for e in &p.scene.entities {
            let Some(v) = &e.components.visual else {
                continue;
            };
            let Some(id) = &v.asset else { continue };
            let Some(value) = p.assets.get(id).and_then(|a| a.settings.get("motion")) else {
                continue;
            };
            if !result.clips.contains_key(id) {
                match serde_json::from_value::<Motion>(value.clone()) {
                    Ok(mut tracks) if validate_motion(&tracks).is_ok() => {
                        if let Ok(index) = MotionIndex::new(&tracks) {
                            result
                                .indexes
                                .insert(id.clone(), std::sync::Arc::new(index));
                            // The runtime clock only needs duration, markers
                            // and root displacement. Keep the indexed poses
                            // once per asset, including across stage clones.
                            for clip in tracks.values_mut() {
                                clip.locomotion = None;
                            }
                        }
                        result.clips.insert(id.clone(), tracks);
                    }
                    _ => {
                        result.invalid = Some(format!("invalid motion metadata on {id}"));
                        break;
                    }
                }
            }
            result.actors.insert(
                e.id.clone(),
                Binding {
                    asset: id.clone(),
                    offset: Vec3::from_array(v.translation),
                    scale: Vec3::from_array(v.scale) * Vec3::from_array(v.size),
                    rotation: Quat::from_array(v.rotation).normalize(),
                    speed: v.speed,
                    looping: v.looping,
                },
            );
        }
        result
    }
    pub fn decorate(
        &self,
        id: &str,
        actor: &mut Value,
        old: Option<&Presentation>,
        pose: &Presentation,
    ) -> Result<()> {
        if let Some(error) = &self.invalid {
            return Err(error.clone());
        }
        // Gameplay reads the blend. The bones stay out of its frame.
        if let Some(view) = actor
            .pointer_mut("/animation/ragdoll")
            .and_then(Value::as_object_mut)
        {
            view.remove("bones");
            view.remove("nodeRegions");
        }
        let Some(binding) = self.actors.get(id) else {
            return Ok(());
        };
        let tracks = &self.clips[&binding.asset];
        let old = old.unwrap_or(pose);
        if let Some(machine) = pose
            .animation
            .as_ref()
            .and_then(|a| a.graph.as_deref())
            .filter(|m| !m.state.is_empty())
        {
            // A frozen actor repeats its cursor. Report each step once.
            let stepped = old.animation.as_ref().and_then(|a| a.graph.as_deref()) != Some(machine);
            let moved = if stepped {
                Vec3::from_array(machine.root)
            } else {
                Vec3::ZERO
            };
            let local = binding.rotation * (binding.scale * moved);
            let world = Quat::from_array(pose.rotation) * (Vec3::from_array(pose.scale) * local);
            let duration = pose
                .clip
                .as_ref()
                .and_then(|k| tracks.get(k))
                .map_or(0., |c| c.seconds);
            actor["clipTime"] = json!(pose.seconds);
            actor["clipDuration"] = json!(duration);
            actor["clipEnded"] = json!(machine.ended);
            actor["rootDelta"] = json!(world.to_array());
            let fired: Vec<&str> = machine
                .events
                .iter()
                .filter(|_| stepped)
                .map(|e| e.name.as_str())
                .collect();
            actor["markers"] = json!(fired);
            if !stepped
                && let Some(view) = actor
                    .pointer_mut("/animation/graph")
                    .and_then(Value::as_object_mut)
            {
                view.remove("events");
                view.remove("root");
            }
            return Ok(());
        }
        let mut displacement = Vec3::ZERO;
        let mut events = vec![];
        let mut elapsed = 0.;
        let mut duration = 0.;
        let mut ended = false;
        let gait = pose
            .animation
            .as_ref()
            .and_then(|a| a.locomotion.as_deref());
        let jumped = gait.is_some_and(|g| g.jumped);
        let changed = old.clip != pose.clip || jumped;
        if let Some(c) = pose.clip.as_ref().and_then(|k| tracks.get(k)) {
            let looping = gait.map_or(binding.looping, |g| g.looping);
            let start = binding.clock(
                c,
                if jumped {
                    pose.seconds
                } else if changed {
                    0.
                } else {
                    old.seconds
                },
            );
            let end = binding.clock(c, pose.seconds);
            duration = c.seconds;
            elapsed = c.time(end, looping);
            ended = !looping
                && if binding.speed < 0. {
                    end <= 0.
                } else {
                    end >= duration
                };
            displacement = c.delta(start, end, looping);
            let entered = changed
                && (!jumped
                    || start == 0. && (old.clip != pose.clip || old.seconds != pose.seconds));
            events = c.crossings(start, end, looping, entered);
        }
        if let Some((a, t)) = pose.animation.as_ref().and_then(|a| Some((a, a.transition.as_ref()?))) {
            let mut previous = Vec3::ZERO;
            if let Some(c) = t.clip.as_ref().and_then(|k| tracks.get(k)) {
                let then = if changed {
                    old.seconds
                } else {
                    old.animation
                        .as_ref()
                        .and_then(|a| a.transition.as_ref())
                        .map_or(t.seconds, |s| s.seconds)
                };
                previous = c.delta(
                    binding.clock(c, then),
                    binding.clock(c, t.seconds),
                    gait.map_or(binding.looping, |g| g.previous_looping),
                );
            }
            // Use matching recorded clocks, including paused and restored
            // actors. Only the active destination contributes markers.
            let previous = a.history.carry(previous, |source| {
                let to = &source.clip;
                let c = tracks.get(to.clip.as_ref()?)?;
                let old = old.animation.as_ref()?;
                let from = old.history.sources().iter().map(|s| &s.clip)
                    .chain(old.transition.as_ref())
                    .find(|p| p.clip == to.clip && p.rate == to.rate
                        && (p.seconds == to.seconds || advance(p.seconds, p.rate) == to.seconds))?;
                Some(c.delta(
                    binding.clock(c, from.seconds),
                    binding.clock(c, to.seconds),
                    source.looping.unwrap_or(binding.looping),
                ))
            }, Vec3::lerp);
            displacement = previous.lerp(displacement, t.weight());
        }
        let local = binding.rotation * (binding.scale * displacement);
        let world = Quat::from_array(pose.rotation) * (Vec3::from_array(pose.scale) * local);
        actor["clipTime"] = json!(elapsed);
        actor["clipDuration"] = json!(duration);
        actor["clipEnded"] = json!(ended);
        actor["rootDelta"] = json!(world.to_array());
        actor["markers"] = json!(events);
        Ok(())
    }
}
impl Binding {
    fn clock(&self, c: &MotionClip, seconds: f32) -> f32 {
        let start = if self.speed < 0. && !self.looping {
            c.seconds
        } else {
            0.
        };
        start + seconds * self.speed
    }
}
impl MotionClip {
    fn time(&self, t: f32, looping: bool) -> f32 {
        if looping && self.seconds > 0. {
            t.rem_euclid(self.seconds)
        } else {
            t.clamp(0., self.seconds)
        }
    }
    fn root_at(&self, t: f32, looping: bool) -> Vec3 {
        if self.root.len() < 2 || self.seconds <= 0. {
            return Vec3::ZERO;
        }
        let end = self.root.len() - 1;
        let index = (self.time(t, looping) / self.seconds) * end as f32;
        let i = (index.floor() as usize).min(end - 1);
        let p = Vec3::from_array(self.root[i]).lerp(
            Vec3::from_array(self.root[i + 1]),
            (index - i as f32).clamp(0., 1.),
        );
        if looping {
            p + Vec3::from_array(self.root[end]) * (t / self.seconds).floor()
        } else {
            p
        }
    }
    fn delta(&self, from: f32, to: f32, looping: bool) -> Vec3 {
        self.root_at(to, looping) - self.root_at(from, looping)
    }
    fn crossings(&self, from: f32, to: f32, looping: bool, entered: bool) -> Vec<&str> {
        let repeated = looping && self.seconds > 0.;
        let clamp = |t: f32| if repeated { t } else { self.time(t, false) };
        let a = clamp(from) as f64;
        let b = clamp(to) as f64;
        let reverse = b < a;
        let period = self.seconds as f64;
        let mut events = Vec::new();
        for m in &self.markers {
            let t = m.time as f64;
            if entered && t == a {
                events.push((t, m.name.as_str()));
            }
            if a == b {
                continue;
            }
            if !repeated {
                if a < t && t <= b || b <= t && t < a {
                    events.push((t, m.name.as_str()));
                }
                continue;
            }
            // Half-open intervals in playback direction prevent duplicate
            // footfalls on exact tick boundaries and across loop seams.
            let cycle = if reverse {
                ((a - t) / period).ceil() - 1.
            } else {
                ((a - t) / period).floor() + 1.
            };
            for i in 0..64 {
                let at = t + (cycle + if reverse { -(i as f64) } else { i as f64 }) * period;
                if (!reverse && at > b) || (reverse && at < b) {
                    break;
                }
                events.push((at, m.name.as_str()));
            }
        }
        events.sort_by(|x, y| {
            if reverse {
                y.0.total_cmp(&x.0)
            } else {
                x.0.total_cmp(&y.0)
            }
        });
        events.into_iter().take(64).map(|(_, name)| name).collect()
    }
}

/// Only inputs that can alter the scripted simulation belong in replay IDs.
/// Existing poses without motion tracks keep their original clip identifier.
pub fn signature(project: &Project, visual: Option<&super::Visual>) -> Option<String> {
    let v = visual?;
    let motion = v
        .asset
        .as_ref()
        .and_then(|id| project.assets.get(id))
        .and_then(|asset| asset.settings.get("motion"));
    if v.visible && motion.is_none() {
        return v.clip.clone();
    }
    if motion
        .and_then(Value::as_object)
        .is_some_and(|m| m.values().any(|c| c.get("locomotion").is_some()))
    {
        return Some(crate::fingerprint(&(
            &v.clip,
            v.visible,
            v.speed,
            v.looping,
            v.size,
            v.scale,
            v.rotation,
            v.translation,
            motion,
        )));
    }
    Some(crate::fingerprint(&(
        &v.clip, v.visible, v.speed, v.looping, v.size, v.scale, v.rotation, motion,
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn command(v: Value) -> AnimationChange {
        serde_json::from_value(v).unwrap()
    }
    #[test]
    fn clocks_fades_and_independent_layer_time_are_replayable() {
        let mut pose = Presentation {
            clip: Some("move".into()),
            ..Default::default()
        };
        for _ in 0..3600 {
            pose.advance_animation();
        }
        assert_eq!(pose.seconds, 60.);
        pose.animate(
            Some("rest".into()),
            None,
            Some(command(json!({
                "fade":0.5,"rate":0.5,"layers":[{"clip":"wave","speed":2.0}],
                "look":[{"node":"head","target":[1,2,3]}],
                "morphs":[{"node":"face","target":"smile","weight":0.2}]
            }))),
        )
        .unwrap();
        assert_eq!(pose.seconds, 0.);
        for _ in 0..15 {
            pose.advance_animation();
        }
        let a = pose.animation.as_ref().unwrap();
        let from = a.transition.as_ref().unwrap();
        assert_eq!(from.clip.as_deref(), Some("move"));
        assert_eq!(from.seconds, 60.25);
        assert_eq!(from.weight(), 0.5);
        assert_eq!(a.layers[0].seconds, 0.5);
        assert_eq!(pose.seconds, 0.125);
        let old = pose.clone();
        pose.animate(
            None,
            None,
            Some(command(json!({
                "rate":0,"layers":[{"clip":"wave","weight":0.3}],
                "look":[{"node":"head","target":[3,2,3]}],
                "morphs":[{"node":"face","target":"smile","weight":0.8,"mix":0.5}]
            }))),
        )
        .unwrap();
        let mixed = pose.sample(&old, 0.5).animation.unwrap();
        assert_eq!(mixed.look[0].target, [2., 2., 3.]);
        assert_eq!((mixed.morphs[0].weight, mixed.morphs[0].mix), (0.5, 0.75));
        assert_eq!(mixed.layers[0].seconds, 0.5);
        assert!((mixed.layers[0].weight - 0.65).abs() < 1e-5);
        for _ in 0..15 {
            pose.advance_animation();
        }
        assert!(pose.animation.as_ref().unwrap().transition.is_none());
        assert_eq!(pose.seconds, 0.125);
        let before = pose.clone();
        for invalid in [
            json!({"layers":[{"clip":"bad","weight":-1}]}),
            json!({"look":[{"node":"neck","axis":[0,0,0]}]}),
            json!({"ik":[{"root":"arm","joint":"arm","end":"hand"}]}),
            json!({"rate":-2}),
            json!({"morphs":[{"node":"face","target":"blink","weight":33}]}),
            json!({"morphs":[{"node":"face","target":"blink","weight":1,"mix":2}]}),
            json!({"morphs":[{"node":"face","target":"blink","weight":1},{"node":"face","target":"blink","weight":0}]}),
        ] {
            assert!(pose.animate(None, None, Some(command(invalid))).is_err());
            assert_eq!(before, pose);
        }
    }
    fn motion() -> MotionClip {
        MotionClip {
            seconds: 1.,
            markers: vec![
                Marker {
                    name: "left".into(),
                    time: 0.25,
                },
                Marker {
                    name: "right".into(),
                    time: 0.75,
                },
            ],
            root: vec![[0., 0., 0.], [2., 0., 0.], [3., 0., 0.]],
            locomotion: None,
        }
    }
    #[test]
    fn marker_edges_and_wrapped_root_displacement() {
        let c = motion();
        assert_eq!(c.crossings(0., 0.25, true, false), ["left"]);
        assert!(c.crossings(0.25, 0.5, true, false).is_empty());
        assert_eq!(
            c.crossings(0.5, 1.85, true, false),
            ["right", "left", "right"]
        );
        assert_eq!(
            c.crossings(0.5, -0.75, true, false),
            ["left", "right", "left"]
        );
        assert!(c.crossings(0.85, 2.25, false, false).is_empty());
        assert!(c.delta(0.75, 1.25, true).abs_diff_eq(Vec3::X * 1.5, 1e-6));
        assert!(
            c.delta(0., -0.25, true)
                .abs_diff_eq(Vec3::NEG_X * 0.5, 1e-6)
        );
        assert_eq!(c.delta(1., 1.25, false), Vec3::ZERO);
        assert_eq!(c.crossings(0., 1000., true, false).len(), 64);
    }
    #[test]
    fn motion_is_visible_in_psychoscript_and_survives_seek_and_restore() {
        let mut p = crate::fixtures::example();
        p.game.armies.clear();
        p.game.play = Some(crate::Play::default());
        p.game.terrain = Some(crate::Terrain::default());
        p.kits.clear();
        p.game.requirements.clear();
        p.scene=serde_json::from_value(json!({"schema":1,"scene":p.game.scene,"entities":[
            {"id":"camera","name":"Opening","components":{"Transform":{"translation":[0,4,7]},"Camera":{"target":[0,0,0],"fov":45}}},
            {"id":"actor","name":"Actor","components":{"Driver":{},"Visual":{"kind":"model","asset":"rig","clip":"move","scale":[2,1,1]}}}
        ]})).unwrap();
        p.assets.insert(
            "rig".into(),
            serde_json::from_value(
                json!({"format":"model","source":"rig.model","license":"Test","digest":"test",
            "settings":{"motion":{"move":motion()}}}),
            )
            .unwrap(),
        );
        let src = r#"function step(f){
            const pose=f.actors.actor
            const count=(f.state.count||0)+pose.markers.length
            const x=(f.state.x||0)+pose.rootDelta[0]
            return {state:{count,x},actors:{actor:{translation:[x,0,0],animation:{look:[{node:"head",target:[0,1,5]}]}}}}
        } return {step}"#;
        p.scripts.insert(p.game.rules.clone(), src.into());
        let mut run = crate::Run::new(&p, &crate::cook_rules(src).unwrap(), 119, 0).unwrap();
        run.advance(62).unwrap();
        let saved = run.recording();
        run.advance(59).unwrap();
        let frame = run.state.play.as_ref().unwrap();
        assert_eq!(frame.state["count"], 4);
        assert!((frame.poses["actor"].translation[0] - 12.).abs() < 1e-5);
        let digest = run.state.digest();
        run.seek(25).unwrap();
        run.advance(96).unwrap();
        assert_eq!(run.state.digest(), digest);
        run.restore(&saved).unwrap();
        run.advance(59).unwrap();
        assert_eq!(run.state.digest(), digest);
    }
}
