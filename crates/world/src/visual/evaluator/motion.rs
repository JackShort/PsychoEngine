use super::*;
use std::collections::BTreeSet;
#[path = "plant.rs"]
mod plant;
pub use plant::{Footprint,ToeContact};

/// Cubic samples have three records (in derivative, value, out derivative).
#[derive(Clone, Copy, Debug, Pod, Zeroable, Default)]
#[repr(C)]
pub struct Key {
    pub time: f32,
    pub value: [f32; 4],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Path {
    Translation,
    Rotation,
    Scale,
    /// First target in a packed group of up to four weight curves.
    Weights(u16),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Curve {
    Step,
    Linear,
    Cubic,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Channel {
    pub node: usize,
    pub path: Path,
    pub curve: Curve,
    pub first: u32,
    pub count: u32,
}
impl Channel {
    fn stride(&self) -> usize {
        if self.curve == Curve::Cubic { 3 } else { 1 }
    }
    fn records<'a>(&self, keys: &'a [Key]) -> Option<&'a [Key]> {
        let first = self.first as usize;
        let count = self.count as usize;
        keys.get(first..first.checked_add(count.checked_mul(self.stride())?)?)
    }
    fn validate(&self, keys: &[Key], length: f32) -> Result<(), String> {
        let samples = self
            .records(keys)
            .filter(|k| !k.is_empty())
            .ok_or("invalid animation range")?;
        let mut prev = -1.;
        for group in samples.chunks_exact(self.stride()) {
            let key = group[group.len() / 2];
            if !(0.0..=length).contains(&key.time)
                || key.time <= prev
                || group.iter().any(|k| k.time != key.time)
                || self.path == Path::Rotation && !Quat::from_array(key.value).is_normalized()
                || matches!(self.path, Path::Weights(_))
                    && (key.value.iter().any(|v| v.abs() > MORPH_LIMIT)
                        || group.iter().any(|k| k.value.iter().any(|v| v.abs() > 1e6)))
            {
                return Err("invalid animation time, key or rotation".into());
            }
            prev = key.time;
        }
        Ok(())
    }
    /// The value at `time`, for keys that [`Rig::validate`] accepted.
    pub fn sample(&self, keys: &[Key], time: f32) -> Vec4 {
        let keys = self.records(keys).expect("validated clip");
        let stride = self.stride();
        let middle = stride / 2;
        let get = |i: usize| Vec4::from_array(keys[i].value);
        // A binary search is seek-independent. Duplicate times of cubic
        // derivatives all fall on the same side of the partition.
        let end = keys.partition_point(|k| k.time <= time);
        if end == 0 {
            return get(middle);
        }
        let i = end - stride + middle;
        let a = get(i);
        if end == keys.len() || self.curve == Curve::Step {
            return a;
        }
        let j = end + middle;
        let b = get(j);
        let dt = keys[j].time - keys[i].time;
        let f = ((time - keys[i].time) / dt).clamp(0., 1.);
        if self.curve == Curve::Cubic {
            let f2 = f * f;
            let f3 = f2 * f;
            let value = a * (2. * f3 - 3. * f2 + 1.)
                + get(i + 1) * ((f3 - 2. * f2 + f) * dt)
                + b * (-2. * f3 + 3. * f2)
                + get(j - 1) * ((f3 - f2) * dt);
            if self.path == Path::Rotation {
                return value.normalize_or(a);
            }
            return value;
        }
        if self.path == Path::Rotation {
            return Vec4::from_array(
                Quat::from_array(a.to_array())
                    .slerp(Quat::from_array(b.to_array()), f)
                    .normalize()
                    .to_array(),
            );
        }
        a.lerp(b, f)
    }
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Clip {
    pub name: String,
    pub length: f32,
    pub channels: Vec<Channel>,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq)]
pub struct Local {
    pub translation: [f32; 3],
    pub rotation: [f32; 4],
    pub scale: [f32; 3],
}
impl Default for Local {
    fn default() -> Self {
        Self {
            translation: [0.; 3],
            rotation: [0., 0., 0., 1.],
            scale: [1.; 3],
        }
    }
}
impl Local {
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(
            Vec3::from_array(self.scale),
            Quat::from_array(self.rotation),
            Vec3::from_array(self.translation),
        )
    }
}
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Node {
    pub name: String,
    pub parent: Option<usize>,
    pub rest: Local,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matrix: Option<[f32; 16]>,
}
#[derive(Debug, Serialize, Deserialize)]
pub struct Skin {
    pub joints: Vec<usize>,
    pub inverse: Vec<[f32; 16]>,
}
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Rig {
    pub nodes: Vec<Node>,
    pub skins: Vec<Skin>,
    pub clips: Vec<Clip>,
    /// First word and word count of the [`packed`] tracks of each clip, or
    /// two zeros. Empty when every clip is made of exact keys only.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packed: Vec<[u32; 2]>,
    #[serde(default, skip_serializing_if = "MorphGroups::is_empty")]
    pub morphs: MorphGroups,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub expressions: Vec<ExpressionRule>,
}
#[derive(Default, Debug)]
pub struct Pose {
    pub(crate) local: Vec<Local>,
    pub footprints: Vec<Footprint>,
    scratch: Vec<Local>,
    mask: Vec<bool>,
    pub world: Vec<Mat4>,
    pub joints: Vec<Mat4>,
    pub starts: Vec<usize>,
    pub morphs: MorphWeights,
    scratch_morphs: MorphWeights,
    pub(super) inertial_cache: super::inertialize::InertialCache,
}
impl Rig {
    /// Where each node stands without any clip.
    pub fn rest(&self) -> Vec<Mat4> {
        let mut out: Vec<Mat4> = vec![];
        for n in &self.nodes {
            let own = n.matrix.map_or_else(|| n.rest.matrix(), |m| Mat4::from_cols_array(&m));
            let parent = n.parent.and_then(|i| out.get(i).copied()).unwrap_or(Mat4::IDENTITY);
            out.push(parent * own);
        }
        out
    }
    /// The nodes that a clip takes away from [`Self::rest`], with all below
    /// them. A game can still pose the others by name.
    pub fn moved_by_clips<'k>(&self, keys: impl Into<Keys<'k>>) -> Vec<bool> {
        let keys = keys.into();
        let mut out = vec![false; self.nodes.len()];
        for (index, clip) in self.clips.iter().enumerate() {
            for c in clip.channels.iter().filter(|c| !matches!(c.path, Path::Weights(_))) {
                let rest = self.rest_value(c.node, c.path);
                // The tangents of a cubic curve can lead away from equal keys.
                let stays = c.curve != Curve::Cubic
                    && c.records(keys.exact).is_some_and(|k| {
                        k.iter().all(|k| {
                            let v = Vec4::from_array(k.value);
                            v.abs_diff_eq(rest, 1e-5) || c.path == Path::Rotation && v.abs_diff_eq(-rest, 1e-5)
                        })
                    });
                out[c.node] |= !stays;
            }
            if let Some(block) = self.block(index, keys) {
                packed::read(block, clip.length, 0., |_, _| (), |node, path, _| {
                    out[node] |= !matches!(path, Path::Weights(_));
                });
            }
        }
        for i in 0..out.len() {
            out[i] |= self.nodes[i].parent.is_some_and(|p| out[p]);
        }
        out
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.is_empty() && self.skins.is_empty() && self.clips.is_empty()
    }
    pub fn joint_count(&self) -> usize {
        self.skins.iter().map(|s| s.joints.len()).sum()
    }
    pub fn validate<'k>(&self, keys: impl Into<Keys<'k>>) -> Result<(), String> {
        let keys = keys.into();
        self.validate_morphs()?;
        self.validate_expressions()?;
        if self.nodes.len() > MAX_NODES
            || self.skins.len() > MAX_NODES
            || self.clips.len() > MAX_CLIPS
            || self.joint_count() > MAX_PALETTE
        {
            return Err("rig exceeds node, skin, clip or joint budget".into());
        }
        for (i, node) in self.nodes.iter().enumerate() {
            if node.parent.is_some_and(|j| j >= i)
                || !Quat::from_array(node.rest.rotation).is_normalized()
                || !node.rest.matrix().is_finite()
                || node
                    .matrix
                    .is_some_and(|m| !Mat4::from_cols_array(&m).is_finite())
            {
                return Err("invalid model hierarchy".into());
            }
        }
        for skin in &self.skins {
            if skin.joints.is_empty()
                || skin.joints.len() != skin.inverse.len()
                || skin.joints.iter().any(|&j| j >= self.nodes.len())
                || skin
                    .inverse
                    .iter()
                    .any(|m| !Mat4::from_cols_array(m).is_finite())
            {
                return Err("invalid skin joints or inverse bind transforms".into());
            }
        }
        let groups = self
            .morphs
            .values()
            .map(|v| v.len().div_ceil(4))
            .sum::<usize>();
        let mut names = BTreeSet::new();
        let mut records = 0usize;
        if !self.packed.is_empty() && self.packed.len() != self.clips.len() {
            return Err("invalid packed clip count".into());
        }
        for (index, clip) in self.clips.iter().enumerate() {
            let block = match self.packed.get(index) {
                Some(&[first, count]) if count > 0 => {
                    let end = (first as usize).saturating_add(count as usize);
                    let words = keys.packed.get(first as usize..end).ok_or("invalid packed clip range")?;
                    packed::validate(words, clip.length)?
                }
                _ => vec![],
            };
            if !names.insert(&clip.name)
                || clip.name.is_empty()
                || clip.name.len() > crate::visual::MAX_CLIP_NAME
                || !(0.0..=86_400.).contains(&clip.length)
                || clip.channels.is_empty() && block.is_empty()
                || clip.channels.len() + block.len() > self.nodes.len() * 3 + groups
            {
                return Err("invalid clip name, length or channel count".into());
            }
            let mut targets = BTreeSet::new();
            for (node, path) in block.into_iter().chain(clip.channels.iter().map(|c| (c.node, c.path))) {
                let invalid = match path {
                    Path::Weights(first) => {
                        first % 4 != 0
                            || self
                                .morphs
                                .get(&node)
                                .is_none_or(|v| first as usize >= v.len())
                    }
                    _ => self
                        .nodes
                        .get(node)
                        .is_none_or(|node| node.matrix.is_some()),
                };
                if invalid || !targets.insert((node, path)) {
                    return Err(format!("invalid target in clip {}", clip.name));
                }
            }
            for ch in &clip.channels {
                records = records.saturating_add((ch.count as usize).saturating_mul(ch.stride()));
                // One rig serves every project. The build holds a scene to its own.
                if records > NATIVE_MAX_KEYS {
                    return Err("animation key budget exceeded".into());
                }
                ch.validate(keys.exact, clip.length)?;
            }
        }
        Ok(())
    }
    /// Use source names when unique. The #index form works for unnamed nodes,
    /// repeated exporter names and unambiguous automated targeting.
    pub fn node_index(&self, label: &str) -> Option<usize> {
        if let Some(i) = label
            .strip_prefix('#')
            .and_then(|s| s.parse::<usize>().ok())
        {
            return (i < self.nodes.len()).then_some(i);
        }
        let mut hits = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.name == label);
        let first = hits.next()?.0;
        hits.next().is_none().then_some(first)
    }
    pub fn clip_index(&self, label: &str) -> Option<usize> {
        self.clips.iter().position(|c| c.name == label)
    }

    /// Missing selection means bind pose. Time comes from simulation or the
    /// controller, independent of display refresh rate or previous seeks.
    pub fn sample<'k>(
        &self,
        keys: impl Into<Keys<'k>>,
        clip: Option<usize>,
        seconds: f32,
        looping: bool,
        out: &mut Pose,
    ) {
        let keys = keys.into();
        out.footprints.clear();
        self.locals(
            keys,
            clip,
            seconds,
            looping,
            &mut out.local,
            &mut out.morphs,
        );
        self.compose(out, 0);
        self.palette(out);
    }
    pub(super) fn locals(
        &self,
        keys: Keys<'_>,
        clip: Option<usize>,
        seconds: f32,
        looping: bool,
        local: &mut Vec<Local>,
        morphs: &mut MorphWeights,
    ) {
        local.clear();
        local.extend(self.nodes.iter().map(|node| node.rest));
        morphs.retain(|i, _| self.morphs.contains_key(i));
        for (&node, targets) in &self.morphs {
            let row = morphs.entry(node).or_default();
            row.clear();
            row.extend(targets.iter().map(|target| target.weight));
        }
        if let Some((index, clip)) = clip.and_then(|i| Some((i, self.clips.get(i)?))) {
            let t = clip.at(seconds, looping);
            let mut put = |node: usize, path, value: Vec4| {
                let local = &mut local[node];
                match path {
                    Path::Translation => local.translation = value.truncate().to_array(),
                    Path::Scale => local.scale = value.truncate().to_array(),
                    Path::Rotation => local.rotation = value.to_array(),
                    Path::Weights(first) => {
                        let out = morphs.get_mut(&node).expect("validated morph node");
                        for (w, v) in out[first as usize..].iter_mut().zip(value.to_array()) {
                            *w = v.clamp(-MORPH_LIMIT, MORPH_LIMIT);
                        }
                    }
                }
            };
            for channel in &clip.channels {
                put(channel.node, channel.path, channel.sample(keys.exact, t));
            }
            if let Some(block) = self.block(index, keys) {
                // The pose already starts at rest.
                packed::read(block, clip.length, t, |_, _| (), put);
            }
        }
    }
    /// What a track would hold at the rest pose.
    pub(super) fn rest_value(&self, node: usize, path: Path) -> Vec4 {
        let rest = &self.nodes[node].rest;
        match path {
            Path::Translation => Vec3::from_array(rest.translation).extend(0.),
            Path::Scale => Vec3::from_array(rest.scale).extend(0.),
            Path::Rotation => Vec4::from_array(rest.rotation),
            Path::Weights(first) => {
                let targets = &self.morphs[&node][first as usize..];
                Vec4::from_array(std::array::from_fn(|i| targets.get(i).map_or(0., |t| t.weight)))
            }
        }
    }
    pub(super) fn compose(&self, out: &mut Pose, first: usize) {
        out.world.truncate(first);
        for (node, local) in self.nodes[first..].iter().zip(&out.local[first..]) {
            let m = node
                .matrix
                .as_ref()
                .map_or_else(|| local.matrix(), Mat4::from_cols_array);
            let world = node.parent.map_or(m, |p| out.world[p] * m);
            out.world.push(world);
        }
    }
    fn palette(&self, out: &mut Pose) {
        out.joints.clear();
        out.starts.clear();
        for skin in &self.skins {
            out.starts.push(out.joints.len());
            out.joints.extend(
                skin.joints
                    .iter()
                    .zip(&skin.inverse)
                    .map(|(&i, m)| out.world[i] * Mat4::from_cols_array(m)),
            );
        }
    }
    pub fn clock(&self, clip: Option<usize>, seconds: f32, speed: f32, looping: bool) -> f32 {
        let start = if speed < 0. && !looping {
            clip.and_then(|i| self.clips.get(i))
                .map_or(0., |c| c.length)
        } else {
            0.
        };
        start + seconds * speed
    }
    /// Order is deterministic. Crossfade base poses first, overlay masked
    /// local tracks in declared order, then solve look and two-bone targets.
    pub fn controlled<'k>(&self, keys: impl Into<Keys<'k>>, sample: Playback<'_>, out: &mut Pose) -> PoseStats {
        self.controlled_staged(keys, sample, out, Default::default())
    }
    pub fn controlled_staged<'k>(&self, keys: impl Into<Keys<'k>>, sample: Playback<'_>, out: &mut Pose, blend: crate::visual::joints::Blend<'_>) -> PoseStats {
        let keys = keys.into();
        let Playback {
            clip,
            seconds,
            speed,
            looping,
            animation,
            model,
        } = sample;
        out.footprints.clear();
        let gait = animation.and_then(|a| a.locomotion.as_deref());
        let looping = gait.map_or(looping, |g| g.looping);
        let time = self.clock(clip, seconds, speed, looping);
        let mut stats = PoseStats::default();
        let fallback;
        let a = if let Some(a) = animation {
            a
        } else if blend.active() || !self.expressions.is_empty() {
            fallback = crate::visual::Animation::default();
            &fallback
        } else {
            self.sample(keys, clip, time, looping, out);
            return stats;
        };
        // Preserve chronological quaternion interpolation. Swap the two
        // sample buffers for each source, so an interruption never needs a
        // third skeleton or another set of morph channels.
        let append = |clip, time, repeat, weight: Option<f32>, out: &mut Pose, stats: &mut PoseStats| {
            if weight.is_some() {
                std::mem::swap(&mut out.local, &mut out.scratch);
                std::mem::swap(&mut out.morphs, &mut out.scratch_morphs);
            }
            self.locals(keys, clip, time, repeat, &mut out.local, &mut out.morphs);
            if let Some(w) = weight {
                for (from, to) in out.scratch.iter().zip(&mut out.local) {
                    *to = from.mix(*to, w);
                }
                for (node, to) in &mut out.morphs {
                    for (&from, dst) in out.scratch_morphs[node].iter().zip(to) {
                        *dst = from + (*dst - from) * w;
                    }
                }
                stats.fades += 1;
            }
        };
        // A graph resolves its states and fades to weighted clips on the
        // simulation tick. Fold them in order by running share, which is
        // a weighted mean for vectors and stays within two skeletons.
        let graph = a
            .graph
            .as_deref()
            .map(|g| g.samples.as_slice())
            .filter(|list| list.iter().any(|s| s.weight > 0. && s.seconds.is_finite()));
        let mut weight = None;
        if let Some(samples) = graph {
            let mut total = 0.;
            for s in samples.iter().take(crate::visual::graph::MAX_SAMPLES) {
                if !(s.weight > 0.) || !s.seconds.is_finite() {
                    continue;
                }
                let index = self.clip_index(&s.clip);
                if index.is_none() {
                    stats.missing_clips += 1;
                }
                let share = (total > 0.).then(|| s.weight / (total + s.weight));
                total += s.weight;
                append(index, s.seconds, s.looping, share, out, &mut stats);
            }
        } else if let Some(transition) = &a.transition {
            let ending = (transition, gait.map_or(looping, |g| g.previous_looping), transition.weight());
            for (source, repeat, w) in a.history.sources().iter()
                .map(|s| (&s.clip, s.looping.unwrap_or(sample.looping), s.weight()))
                .chain(std::iter::once(ending))
            {
                let old = source.clip.as_ref().and_then(|s| self.clip_index(s));
                if source.clip.is_some() && old.is_none() {
                    stats.missing_clips += 1;
                }
                append(old, self.clock(old, source.seconds, speed, repeat), repeat, weight, out, &mut stats);
                weight = Some(w);
            }
        }
        if graph.is_none() {
            append(clip, time, looping, weight, out, &mut stats);
        }
        // Apply single-pose velocity-preserving inertialization decay if active.
        let inertial = a
            .graph
            .as_deref()
            .and_then(|g| g.inertialize.as_deref())
            .or(a.inertialize.as_deref());
        if let Some(cut) = inertial {
            self.apply_inertialize(keys, cut, speed, gait.is_some() || sample.looping, out, &mut stats);
        }
        for layer in &a.layers {
            if layer.weight <= 0. {
                continue;
            }
            let Some(index) = self.clip_index(&layer.clip) else {
                stats.missing_clips += 1;
                continue;
            };
            if let Some(mask) = &layer.mask {
                let Some(root) = self.node_index(mask) else {
                    stats.unresolved += 1;
                    continue;
                };
                out.mask.clear();
                for (i, n) in self.nodes.iter().enumerate() {
                    out.mask
                        .push(i == root || n.parent.is_some_and(|j| out.mask[j]));
                }
            }
            let c = &self.clips[index];
            let time = layer.seconds
                + if layer.speed < 0. && !layer.looping {
                    c.length
                } else {
                    0.
                };
            let t = if layer.looping && c.length > 0. {
                time.rem_euclid(c.length)
            } else {
                time.clamp(0., c.length)
            };
            let Pose { mask, local, morphs, .. } = &mut *out;
            let inside = |node: usize| layer.mask.is_none() || mask[node];
            let mut lay = |node: usize, path, value: Vec4| {
                let rest = self.nodes[node].rest;
                let dst = &mut local[node];
                let weight = layer.weight;
                match path {
                    Path::Translation => {
                        let mut v = value.truncate();
                        let base = Vec3::from_array(dst.translation);
                        if layer.additive {
                            v += base - Vec3::from_array(rest.translation);
                        }
                        dst.translation = base.lerp(v, weight).to_array();
                    }
                    Path::Scale => {
                        let mut v = value.truncate();
                        let base = Vec3::from_array(dst.scale);
                        if layer.additive {
                            let rest = Vec3::from_array(rest.scale);
                            for i in 0..3 {
                                v[i] = if rest[i].abs() > 1e-8 {
                                    base[i] * v[i] / rest[i]
                                } else {
                                    base[i]
                                };
                            }
                        }
                        dst.scale = base.lerp(v, weight).to_array();
                    }
                    Path::Rotation => {
                        let base = Quat::from_array(dst.rotation);
                        let mut value = Quat::from_array(value.to_array());
                        if layer.additive {
                            value = (base * Quat::from_array(rest.rotation).conjugate() * value)
                                .normalize();
                        }
                        dst.rotation = base.slerp(value, weight).normalize().to_array();
                    }
                    Path::Weights(first) => {
                        let first = first as usize;
                        let targets = &self.morphs[&node];
                        let row = morphs
                            .get_mut(&node)
                            .expect("validated morph node");
                        for (i, (dst, v)) in
                            row[first..].iter_mut().zip(value.to_array()).enumerate()
                        {
                            let delta = if layer.additive {
                                v - targets[first + i].weight
                            } else {
                                v - *dst
                            };
                            *dst = (*dst + delta * weight).clamp(-MORPH_LIMIT, MORPH_LIMIT);
                        }
                    }
                }
            };
            for channel in c.channels.iter().filter(|c| inside(c.node)) {
                lay(channel.node, channel.path, channel.sample(keys.exact, t));
            }
            if let Some(block) = self.block(index, keys) {
                // One closure serves both kinds of track, one after the other.
                let lay = std::cell::RefCell::new(lay);
                packed::read(
                    block,
                    c.length,
                    t,
                    |node, path| {
                        if inside(node) {
                            lay.borrow_mut()(node, path, self.rest_value(node, path));
                        }
                    },
                    |node, path, value| {
                        if inside(node) {
                            lay.borrow_mut()(node, path, value);
                        }
                    },
                );
            }
            stats.layers += 1;
        }
        for m in &a.morphs {
            let dest = self.node_index(&m.node).and_then(|node| {
                let index = self.morph_index(node, &m.target)?;
                out.morphs.get_mut(&node)?.get_mut(index)
            });
            if let Some(dst) = dest {
                *dst = (*dst + (m.weight - *dst) * m.mix).clamp(-MORPH_LIMIT, MORPH_LIMIT);
                stats.morphs += 1;
            } else {
                stats.unresolved += 1
            }
        }
        self.apply_expressions(out, a.expressions.as_deref(), &mut stats);
        blend.apply(&mut out.local, false);
        self.compose(out, 0);
        if blend.base {
            self.palette(out);
            return stats;
        }
        if let Some(gait) = gait {
            self.plant(out, gait, model, &mut stats);
        }
        if !a.look.is_empty()
            || !a.ik.is_empty()
            || a.fbik.is_some()
            || !a.constraints.is_empty()
        {
            let inverse = model.inverse();
            for aim in &a.look {
                if aim.weight <= 0. {
                    continue;
                }
                let p = inverse.transform_point3(Vec3::from_array(aim.target));
                let success = self.node_index(&aim.node).is_some_and(|i| {
                    self.aim(out, i, Vec3::from_array(aim.axis), p, aim.weight, aim.limit)
                });
                if success {
                    stats.look += 1
                } else {
                    stats.unresolved += 1
                }
            }
            for chain in &a.ik {
                if chain.weight <= 0. {
                    continue;
                }
                if self.solve(out, chain, inverse).is_some() {
                    stats.ik += 1
                } else {
                    stats.unresolved += 1
                }
            }
            if let Some(fbik) = a.fbik.as_deref() {
                self.solve_fbik(out, fbik, inverse, &mut stats);
            }
            if !a.constraints.is_empty() {
                self.apply_constraints(out, &a.constraints, inverse, &mut stats);
            }
        }
        if blend.apply(&mut out.local, true) {
            self.compose(out, 0);
        }
        if let Some(ragdoll) = a.ragdoll.as_deref() {
            self.ragdoll(out, ragdoll, model, &mut stats);
        }
        if let Some(gait) = gait {
            self.measure_feet(out, gait, model);
        }
        self.palette(out);
        stats
    }

    /// Blend supplied world-space bones over the finished pose. Parents are
    /// visited before children, so each bone is expressed in the parent
    /// frame it will really have and one pass recomposes the skeleton.
    fn ragdoll(
        &self,
        out: &mut Pose,
        ragdoll: &crate::visual::ragdoll::Ragdoll,
        model: Mat4,
        stats: &mut PoseStats,
    ) {
        let weight = ragdoll.weight.clamp(0., 1.);
        if !(weight > 0.) || ragdoll.bones.is_empty() {
            return;
        }
        let mut order: Vec<(usize, usize)> = Vec::with_capacity(ragdoll.bones.len());
        for (k, bone) in ragdoll.bones.iter().enumerate() {
            match self.node_index(&bone.node) {
                Some(i) if self.nodes[i].matrix.is_none() && !order.iter().any(|o| o.0 == i) => {
                    order.push((i, k))
                }
                _ => stats.unresolved += 1,
            }
        }
        order.sort_unstable();
        let Some(&(first, _)) = order.first() else {
            return;
        };
        let inverse = model.inverse();
        let frame = inverse.to_scale_rotation_translation().1;
        let mut next = 0;
        out.world.truncate(first);
        for i in first..self.nodes.len() {
            let node = &self.nodes[i];
            let parent = node.parent.map_or(Mat4::IDENTITY, |p| out.world[p]);
            if order.get(next).is_some_and(|o| o.0 == i) {
                let bone = &ragdoll.bones[order[next].1];
                next += 1;
                let bw = (weight * ragdoll.bone_weight(&bone.node)).clamp(0., 1.);
                if bw > 0. {
                    let local = &mut out.local[i];
                    let space = parent.to_scale_rotation_translation().1;
                    let target = space.conjugate() * frame * Quat::from_array(bone.rotation);
                    local.rotation = Quat::from_array(local.rotation)
                        .slerp(target, bw)
                        .normalize()
                        .to_array();
                    if let Some(p) = bone.translation {
                        let p = parent
                            .inverse()
                            .transform_point3(inverse.transform_point3(Vec3::from_array(p)));
                        if p.is_finite() {
                            local.translation =
                                Vec3::from_array(local.translation).lerp(p, bw).to_array();
                        }
                    }
                    stats.ragdoll += 1;
                }
            }
            let m = node
                .matrix
                .as_ref()
                .map_or_else(|| out.local[i].matrix(), Mat4::from_cols_array);
            out.world.push(parent * m);
        }
    }

    /// Compute the shortest swing in parent space, preserving authored twist.
    fn aim(
        &self,
        out: &mut Pose,
        i: usize,
        axis: Vec3,
        target: Vec3,
        weight: f32,
        limit: f32,
    ) -> bool {
        let node = &self.nodes[i];
        if node.matrix.is_some() {
            return false;
        }
        let local = &out.local[i];
        let world = node.parent.map_or(Mat4::IDENTITY, |j| out.world[j]);
        let to = world.inverse().transform_point3(target) - Vec3::from_array(local.translation);
        let q = Quat::from_array(local.rotation);
        let from = q * (Vec3::from_array(local.scale) * axis);
        let (Some(from), Some(to)) = (from.try_normalize(), to.try_normalize()) else {
            return false;
        };
        let delta = Quat::from_rotation_arc(from, to);
        let angle = angle_from_dot(from.dot(to));
        if angle > 1e-6 {
            let fraction = weight * (limit / angle).min(1.);
            out.local[i].rotation = (Quat::IDENTITY.slerp(delta, fraction) * q)
                .normalize()
                .to_array();
            self.compose(out, i);
        }
        true
    }

    fn solve(&self, out: &mut Pose, chain: &crate::visual::Ik, inverse: Mat4) -> Option<()> {
        let i = self.node_index(&chain.root)?;
        let j = self.node_index(&chain.joint)?;
        let k = self.node_index(&chain.end)?;
        if self.nodes[j].parent != Some(i)
            || self.nodes[k].parent != Some(j)
            || [i, j, k].iter().any(|&n| self.nodes[n].matrix.is_some())
        {
            return None;
        }
        let point = |index: usize| out.world[index].w_axis.truncate();
        let (a, b, c) = (point(i), point(j), point(k));
        let len1 = a.distance(b);
        let len2 = b.distance(c);
        let goal = inverse.transform_point3(Vec3::from_array(chain.target));
        if !goal.is_finite() || !len1.is_finite() || !len2.is_finite() || len1.min(len2) < 1e-7 {
            return None;
        }
        let direction = (goal - a).normalize_or((c - a).normalize_or(Vec3::X));
        let reach = a
            .distance(goal)
            .clamp((len1 - len2).abs().max(1e-7), len1 + len2);
        let plane = |v: Vec3| v - direction * v.dot(direction);
        let pole = chain
            .pole
            .map_or(b, |p| inverse.transform_point3(Vec3::from_array(p)));
        let side = plane(pole - a)
            .normalize_or(plane(b - a).normalize_or(direction.any_orthonormal_vector()));
        let x = (len1 * len1 - len2 * len2 + reach * reach) / (2. * reach);
        let h = (len1 * len1 - x * x).max(0.).sqrt();
        let elbow = a + direction * x + side * h;
        let wrist = a + direction * reach;
        let saved = [out.local[i], out.local[j]];
        let first = Vec3::from_array(out.local[j].translation);
        let second = Vec3::from_array(out.local[k].translation);
        let solved =
            self.aim(out, i, first, elbow, 1., PI) && self.aim(out, j, second, wrist, 1., PI);
        if !solved || chain.weight < 1. {
            let w = if solved { chain.weight } else { 0. };
            out.local[i] = saved[0].mix(out.local[i], w);
            out.local[j] = saved[1].mix(out.local[j], w);
            self.compose(out, i);
        }
        solved.then_some(())
    }
}

impl Local {
    pub(super) fn mix(self, to: Self, w: f32) -> Self {
        let blend =
            |a: [f32; 3], b: [f32; 3]| Vec3::from_array(a).lerp(Vec3::from_array(b), w).to_array();
        Self {
            translation: blend(self.translation, to.translation),
            scale: blend(self.scale, to.scale),
            rotation: Quat::from_array(self.rotation)
                .slerp(Quat::from_array(to.rotation), w)
                .normalize()
                .to_array(),
        }
    }
}
pub struct Playback<'a> {
    pub clip: Option<usize>,
    pub seconds: f32,
    pub speed: f32,
    pub looping: bool,
    pub animation: Option<&'a crate::visual::Animation>,
    pub model: Mat4,
}
#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub struct PoseStats {
    pub plants: usize,
    pub pelvis_drop: f32,
    pub morphs: usize,
    pub expressions: usize,
    pub fades: usize,
    pub layers: usize,
    pub look: usize,
    pub ik: usize,
    pub fbik: usize,
    pub constraints: usize,
    pub inertialized: usize,
    pub unresolved: usize,
    pub missing_clips: usize,
    /// Bones driven by a supplied physics pose.
    pub ragdoll: usize,
}

/// Minimum active actor poses before engaging parallel rig evaluation.
const ANIM_PARALLEL_THRESHOLD: usize = if cfg!(debug_assertions) { 4 } else { 12 };

#[cfg(test)]
thread_local! {
    /// Batch pose evaluation passes this thread dispatched in parallel.
    pub(crate) static EVAL_SPLITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn eval_splits() -> usize {
    EVAL_SPLITS.with(std::cell::Cell::get)
}

/// One actor's read-only rig evaluation inputs for deterministic batch pose
/// evaluation across native threads (or serial on `wasm32`).
pub struct PoseJob<'a> {
    pub rig: &'a Rig,
    pub keys: Keys<'a>,
    pub playback: Playback<'a>,
    pub blend: crate::visual::joints::Blend<'a>,
}

/// Evaluate independent actor poses in parallel on native when `jobs.len()`
/// meets the parallel threshold, writing each actor into its own disjoint
/// [`Pose`] slot and returning [`PoseStats`] in exact canonical index order.
pub fn evaluate_poses(jobs: &[PoseJob<'_>], poses: &mut [Pose]) -> Vec<PoseStats> {
    assert_eq!(
        jobs.len(),
        poses.len(),
        "evaluate_poses requires matching jobs and poses lengths"
    );
    let len = jobs.len();
    if len == 0 {
        return Vec::new();
    }
    let mut stats = vec![PoseStats::default(); len];
    if len >= ANIM_PARALLEL_THRESHOLD && crate::parallel::configured_threads() > 1 {
        #[cfg(test)]
        EVAL_SPLITS.with(|n| n.set(n.get() + 1));

        let mut outputs: Vec<(&mut Pose, &mut PoseStats)> =
            poses.iter_mut().zip(stats.iter_mut()).collect();
        crate::parallel::par_for_each_mut_chunks(
            &mut outputs,
            ANIM_PARALLEL_THRESHOLD,
            2,
            |start, chunk| {
                for (offset, (pose, stat)) in chunk.iter_mut().enumerate() {
                    let job = &jobs[start + offset];
                    **stat = job.rig.controlled_staged(
                        job.keys,
                        Playback {
                            clip: job.playback.clip,
                            seconds: job.playback.seconds,
                            speed: job.playback.speed,
                            looping: job.playback.looping,
                            animation: job.playback.animation,
                            model: job.playback.model,
                        },
                        pose,
                        job.blend,
                    );
                }
            },
        );
        return stats;
    }
    for ((job, pose), stat) in jobs.iter().zip(poses.iter_mut()).zip(stats.iter_mut()) {
        *stat = job.rig.controlled_staged(
            job.keys,
            Playback {
                clip: job.playback.clip,
                seconds: job.playback.seconds,
                speed: job.playback.speed,
                looping: job.playback.looping,
                animation: job.playback.animation,
                model: job.playback.model,
            },
            pose,
            job.blend,
        );
    }
    stats
}

impl Rig {
    /// Evaluate a batch of independent actors sharing this rig in deterministic
    /// canonical index order (parallel on native when above threshold).
    pub fn evaluate_batch<'k>(
        &self,
        keys: impl Into<Keys<'k>>,
        playbacks: &[Playback<'_>],
        poses: &mut [Pose],
    ) -> Vec<PoseStats> {
        let keys = keys.into();
        let jobs: Vec<PoseJob<'_>> = playbacks
            .iter()
            .map(|p| PoseJob {
                rig: self,
                keys,
                playback: Playback {
                    clip: p.clip,
                    seconds: p.seconds,
                    speed: p.speed,
                    looping: p.looping,
                    animation: p.animation,
                    model: p.model,
                },
                blend: Default::default(),
            })
            .collect();
        evaluate_poses(&jobs, poses)
    }

    /// Evaluate a batch of independent actors sharing this rig with per-actor
    /// staged joint blends, in deterministic canonical index order.
    pub fn evaluate_batch_staged<'k>(
        &self,
        keys: impl Into<Keys<'k>>,
        items: &[(Playback<'_>, crate::visual::joints::Blend<'_>)],
        poses: &mut [Pose],
    ) -> Vec<PoseStats> {
        let keys = keys.into();
        let jobs: Vec<PoseJob<'_>> = items
            .iter()
            .map(|(p, blend)| PoseJob {
                rig: self,
                keys,
                playback: Playback {
                    clip: p.clip,
                    seconds: p.seconds,
                    speed: p.speed,
                    looping: p.looping,
                    animation: p.animation,
                    model: p.model,
                },
                blend: *blend,
            })
            .collect();
        evaluate_poses(&jobs, poses)
    }
}

impl Rig {
    /// An already-running controller can hold numeric node addresses, masked
    /// joints, clip names and local time. Keep those meanings through a swap.
    /// Rest transforms also define the reference pose of additive layers.
    pub fn compatible_rest(&self, next: &Self) -> Result<(), String> {
        if self.morphs != next.morphs {
            return Err("morph target names, nodes or rest weights changed".into());
        }
        if self.expressions != next.expressions {
            return Err("expression rules changed".into());
        }
        if self.nodes.len() != next.nodes.len() || self.skins.len() != next.skins.len() {
            return Err(format!(
                "rig has {} nodes and {} skins, replacement has {} nodes and {} skins",
                self.nodes.len(),
                self.skins.len(),
                next.nodes.len(),
                next.skins.len()
            ));
        }
        for (i, (a, b)) in self.nodes.iter().zip(&next.nodes).enumerate() {
            if a.name != b.name || a.parent != b.parent {
                return Err(format!(
                    "node #{i} ({}) has a different name or parent",
                    a.name
                ));
            }
            let rest = |n: &Node| {
                n.matrix
                    .as_ref()
                    .map_or_else(|| n.rest.matrix(), Mat4::from_cols_array)
            };
            if a.matrix.is_some() != b.matrix.is_some() || !rest(a).abs_diff_eq(rest(b), 1e-5) {
                return Err(format!("rest transform changed for node #{i} ({})", a.name));
            }
        }
        for (i, (a, b)) in self.skins.iter().zip(&next.skins).enumerate() {
            if a.joints != b.joints || a.inverse.len() != b.inverse.len() {
                return Err(format!("joint palette changed for skin {i}"));
            }
            for (j, (x, y)) in a.inverse.iter().zip(&b.inverse).enumerate() {
                if !Mat4::from_cols_array(x).abs_diff_eq(Mat4::from_cols_array(y), 1e-5) {
                    return Err(format!("inverse bind changed for skin {i}, joint {j}"));
                }
            }
        }
        Ok(())
    }
    pub fn compatible_clocks(&self, next: &Self) -> Result<(), String> {
        if self.clips.len() != next.clips.len() {
            return Err("clip set changed".into());
        }
        for a in &self.clips {
            let i = next
                .clip_index(&a.name)
                .ok_or_else(|| format!("missing clip {}", a.name))?;
            if a.length != next.clips[i].length {
                return Err(format!("duration changed for clip {}", a.name));
            }
        }
        Ok(())
    }
}
