//! Pack animation clips for an export, a preview or a pinned model.
//!
//! The limit is a distance at the skin. Every joint has a box around all
//! vertices that it moves, in its own space. The difference between two
//! transforms is largest at a corner of a box, and a vertex with several
//! joints is never further off than the worst of them, so the corners bound
//! every vertex. Poses are compared through the whole chain of joints, at the
//! samples and between them. The model in the project keeps its exact keys,
//! because preparing it again would add a little error each time.
use super::*;
use serde_json::Value;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use world::parallel::par_map_indexed;
use world::visual::evaluator::packed::{Draft, MAX_BITS, Moving, SEGMENT};

pub const SETTING: &str = "clipPrecision";
/// The largest movement of the skin, in metres, that packing may cause.
pub const DEFAULT_ERROR: f32 = 1e-4;
/// Raise this with every change of the result, so no older one is reused.
const VERSION: u32 = 1;
/// Distance from a joint, in metres, at which it is tested if it moves no
/// vertices, if it does, and if it is a socket that carries something.
const BARE: f32 = 0.1;
const SKINNED: f32 = 0.02;
const SOCKET: f32 = 0.5;
/// The most a blend shape weight may be off. Wrinkles and expressions read it.
const WEIGHT_ERROR: f32 = 0.002;
/// Share of the limit that is left to blend shapes in a clip that moves them.
const SHAPES: f32 = 0.3;
const RATES: [f32; 9] = [24., 25., 30., 48., 50., 60., 90., 100., 120.];

/// The author's choice, `settings.clipPrecision`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Precision {
    /// Metres at the skin. Zero keeps every clip exact.
    pub error: f32,
    /// Clips that stay exact.
    pub exact: Vec<String>,
}
impl Default for Precision {
    fn default() -> Self {
        Self { error: DEFAULT_ERROR, exact: vec![] }
    }
}
impl Precision {
    /// `"exact"`, a distance in metres, or an object with `error` and `exact`
    /// clip names. A prepared model keeps its settings in `recipe`.
    pub fn read(settings: &Value) -> Result<Self, String> {
        let expected = "clipPrecision expects \"exact\", metres from 0.00001 to 0.1, or {error, exact:[clip names]}";
        let found = [Some(settings), settings.get("recipe")].into_iter().flatten().find_map(|v| v.get(SETTING));
        let Some(value) = found.filter(|v| !v.is_null()) else {
            return Ok(Self::default());
        };
        let error = |v: &Value| {
            let metres = v.as_f64().ok_or(expected)? as f32;
            (1e-5..=0.1).contains(&metres).then_some(metres).ok_or(expected)
        };
        let mut out = Self::default();
        match value {
            Value::String(s) if s == "exact" => out.error = 0.,
            Value::Number(_) => out.error = error(value)?,
            Value::Object(map) => {
                for (key, v) in map {
                    match key.as_str() {
                        "error" => out.error = error(v)?,
                        "exact" => out.exact = serde_json::from_value(v.clone()).map_err(|_| expected)?,
                        _ => return Err(expected.into()),
                    }
                }
            }
            _ => return Err(expected.into()),
        }
        Ok(out)
    }
    /// Refuse the name of a clip that the model does not have.
    pub fn check(&self, rig: &Rig) -> Result<(), String> {
        match self.exact.iter().find(|n| !rig.clips.iter().any(|c| c.name == **n)) {
            None => Ok(()),
            Some(name) => {
                let names: Vec<_> = rig.clips.iter().map(|c| c.name.as_str()).collect();
                Err(format!("{SETTING}.exact names no clip {name}. This model has {}", names.join(", ")))
            }
        }
    }
}

fn chain(nodes: &[Node], local: &[Local], base: Mat4, out: &mut Vec<Mat4>) {
    out.clear();
    for (n, l) in nodes.iter().zip(local) {
        let m = n.matrix.as_ref().map_or_else(|| l.matrix(), Mat4::from_cols_array);
        out.push(n.parent.map_or(base, |p| out[p]) * m);
    }
}
fn scale(m: &Mat4) -> f32 {
    [m.x_axis, m.y_axis, m.z_axis].iter().map(|v| v.truncate().length()).fold(0., f32::max)
}
fn put(local: &mut Local, path: Path, v: [f32; 4]) {
    match path {
        Path::Translation => local.translation = [v[0], v[1], v[2]],
        Path::Rotation => local.rotation = v,
        Path::Scale => local.scale = [v[0], v[1], v[2]],
        Path::Weights(_) => {}
    }
}
fn rest(rig: &Rig, node: usize, path: Path) -> [f32; 4] {
    let r = &rig.nodes[node].rest;
    match path {
        Path::Translation => [r.translation[0], r.translation[1], r.translation[2], 0.],
        Path::Rotation => r.rotation,
        Path::Scale => [r.scale[0], r.scale[1], r.scale[2], 0.],
        Path::Weights(first) => {
            let targets = &rig.morphs[&node];
            std::array::from_fn(|i| targets.get(first as usize + i).map_or(0., |t| t.weight))
        }
    }
}

/// What the joints and shapes of one model move.
struct Body<'a> {
    data: &'a Imported,
    base: Mat4,
    corners: Vec<[Vec3; 8]>,
    /// Every joint below a joint, itself first, in order.
    below: Vec<Vec<usize>>,
}
impl<'a> Body<'a> {
    /// The pieces of both levels: the stream, indices and shapes of each.
    fn pieces(data: &'a Imported) -> impl Iterator<Item = (&'a Piece, &'a Stream, &'a [u32], Option<&'a MorphSpan>)> {
        let coarse = data.model.pieces.iter().map(|p| {
            (p, &data.stream, &data.stream.indices[p.first as usize..][..p.count as usize], p.morph.as_ref())
        });
        let fine = data.model.detail.iter().flat_map(move |d| {
            data.model.pieces.iter().zip(&d.ranges).map(|(p, &[first, count])| {
                (p, &data.detail, &data.detail.indices[first as usize..][..count as usize], p.detail_morph.as_ref())
            })
        });
        coarse.chain(fine)
    }
    fn new(data: &'a Imported) -> Self {
        let rig = &data.model.rig;
        let base = data.model.correction.as_ref().map_or(Mat4::IDENTITY, Mat4::from_cols_array);
        let mut world = vec![];
        chain(&rig.nodes, &rig.nodes.iter().map(|n| n.rest).collect::<Vec<_>>(), base, &mut world);
        let mut boxes = vec![[Vec3::MAX, Vec3::MIN]; rig.nodes.len()];
        for (piece, stream, indices, shapes) in Self::pieces(data) {
            // A shape moves the vertices before their joints do.
            let grow = shapes.map_or(0., |s| s.scales.iter().copied().fold(0., f32::max) * 2.);
            let mut add = |node: usize, p: Vec3, grow: f32| {
                let [lo, hi] = &mut boxes[node];
                *lo = lo.min(p - grow);
                *hi = hi.max(p + grow);
            };
            if let Some(skin) = piece.skin.map(|i| &rig.skins[i]) {
                let inverse: Vec<_> = skin.inverse.iter().map(Mat4::from_cols_array).collect();
                let size: Vec<_> = inverse.iter().map(|m| scale(m) * grow).collect();
                for &i in indices {
                    let v = &stream.vertices[i as usize];
                    for (&j, _) in v.joints.iter().zip(&v.weights).filter(|(_, w)| **w > 0) {
                        let j = j as usize;
                        add(skin.joints[j], inverse[j].transform_point3(Vec3::from_array(v.pos)), size[j]);
                    }
                }
            } else if let Some(node) = piece.node {
                for &i in indices {
                    add(node, Vec3::from_array(stream.vertices[i as usize].pos), grow);
                }
            }
        }
        let corners = rig
            .nodes
            .iter()
            .zip(&boxes)
            .zip(&world)
            .map(|((node, &[lo, hi]), m)| {
                let reach = if node.name.starts_with("socket.") {
                    SOCKET
                } else if lo.x <= hi.x {
                    SKINNED
                } else {
                    BARE
                };
                let r = Vec3::splat(reach / scale(m).max(1e-6));
                let (lo, hi) = (lo.min(-r), hi.max(r));
                let side = |k: usize, i: usize| if k >> i & 1 > 0 { hi[i] } else { lo[i] };
                std::array::from_fn(|k| vec3(side(k, 0), side(k, 1), side(k, 2)))
            })
            .collect();
        let mut below: Vec<Vec<usize>> = (0..rig.nodes.len()).map(|i| vec![i]).collect();
        for i in (0..below.len()).rev() {
            if let Some(p) = rig.nodes[i].parent {
                let own = below[i].clone();
                below[p].extend(own);
            }
        }
        below.iter_mut().for_each(|v| v.sort_unstable());
        Self { data, base, corners, below }
    }
    /// How far the box of `node` is off between two poses.
    fn off(&self, node: usize, a: &Mat4, b: &Mat4) -> f32 {
        let d = *a - *b;
        self.corners[node].iter().map(|&c| d.transform_point3(c).length_squared()).fold(0., f32::max).sqrt()
    }
    /// The error that each weight of `node` may have so that all `moving`
    /// shapes together stay within `limit` metres at every vertex.
    fn shape_errors(&self, node: usize, moving: &[usize], limit: f32) -> BTreeMap<usize, f32> {
        let rig = &self.data.model.rig;
        let mut out: BTreeMap<usize, f32> = moving.iter().map(|&t| (t, WEIGHT_ERROR)).collect();
        for (piece, stream, _, shapes) in Self::pieces(self.data) {
            let Some(span) = shapes.filter(|_| piece.node == Some(node)) else { continue };
            let size = piece.skin.map_or_else(
                || scale(&self.base),
                |i| {
                    let mut world = vec![];
                    chain(&rig.nodes, &rig.nodes.iter().map(|n| n.rest).collect::<Vec<_>>(), self.base, &mut world);
                    let s = &rig.skins[i];
                    let bind = s.joints.iter().zip(&s.inverse).map(|(&j, m)| scale(&(world[j] * Mat4::from_cols_array(m))));
                    bind.fold(0., f32::max)
                },
            );
            let mut sum = vec![0f32; span.vertices as usize];
            let mut most = vec![];
            for &t in moving {
                let lengths: Vec<f32> = (0..span.vertices)
                    .map(|v| span.delta(stream, t, span.vertex + v).displacement(span.scales[t]).length() * size)
                    .collect();
                let max = lengths.iter().copied().fold(0., f32::max);
                if max > 0. {
                    sum.iter_mut().zip(&lengths).for_each(|(s, l)| *s += l / max);
                }
                most.push(max);
            }
            let together = sum.iter().copied().fold(1., f32::max);
            for (t, max) in moving.iter().zip(most) {
                if max > 0. {
                    let e = out.get_mut(t).unwrap();
                    *e = e.min(limit / together / max);
                }
            }
        }
        out
    }
}

/// A clip whose tracks are sorted out, but whose bits are not chosen.
struct Plan {
    draft: Draft,
    /// Channels that stay as they are.
    exact: Vec<usize>,
    /// How far a joint reaches, for the first guess.
    lever: Vec<f32>,
    /// Limit in metres for the joints.
    limit: f32,
    /// Bits of the weight tracks, zero for others.
    fixed: Vec<u8>,
}
fn grid(k: usize, steps: usize, length: f32) -> f32 {
    k as f32 / steps as f32 * length
}
/// Do even samples follow this channel closely enough to try?
fn fits(c: &Channel, keys: &[Key], steps: usize, length: f32, lever: f32, limit: f32) -> bool {
    let own = &keys[c.first as usize..][..c.count as usize];
    own.iter().all(|k| {
        let at = k.time / length * steps as f32;
        if (at - at.round()).abs() < 0.02 {
            return true;
        }
        let a = (at.floor() as usize).min(steps - 1);
        let [x, y] = [a, a + 1].map(|i| c.sample(keys, grid(i, steps, length)));
        let y = if x.dot(y) < 0. && c.path == Path::Rotation { -y } else { y };
        let v = Vec4::from_array(k.value);
        let v = if x.dot(v) < 0. && c.path == Path::Rotation { -v } else { v };
        (x.lerp(y, at - a as f32) - v).length() * lever <= limit * 0.25
    })
}
/// Rough bytes of a moving track, against 20 for each exact key.
fn bytes(steps: usize) -> usize {
    8 + steps * 4 + steps.div_ceil(SEGMENT) * 10
}

impl Plan {
    fn new(body: &Body<'_>, index: usize, error: f32) -> Option<Self> {
        let rig = &body.data.model.rig;
        let keys = &body.data.stream.keys;
        let clip = &rig.clips[index];
        let own = |c: &Channel| {
            let stride = if c.curve == Curve::Cubic { 3 } else { 1 };
            &keys[c.first as usize..][..c.count as usize * stride]
        };
        let still = |c: &Channel| {
            let own = own(c);
            if c.curve != Curve::Cubic {
                return own.iter().all(|k| k.value == own[0].value);
            }
            c.count == 1
                || own.chunks_exact(3).all(|k| k[1].value == own[1].value && k[0].value == [0.; 4] && k[2].value == [0.; 4])
        };
        // The reach of each joint, from a few poses along the clip.
        let mut lever = vec![0f32; rig.nodes.len()];
        let (mut local, mut world) = (vec![], vec![]);
        for k in 0..=12 {
            local.clear();
            local.extend(rig.nodes.iter().map(|n| n.rest));
            for c in clip.channels.iter().filter(|c| !matches!(c.path, Path::Weights(_))) {
                put(&mut local[c.node], c.path, c.sample(keys, clip.length * k as f32 / 12.).to_array());
            }
            chain(&rig.nodes, &local, body.base, &mut world);
            for (node, reach) in lever.iter_mut().enumerate() {
                let from = world[node].w_axis.truncate();
                for &n in &body.below[node] {
                    for &c in &body.corners[n] {
                        *reach = reach.max(world[n].transform_point3(c).distance(from));
                    }
                }
            }
        }
        // Metres at the skin for a change of one in a component.
        let weigh = |node: usize, path: Path| match path {
            Path::Rotation => 2. * lever[node],
            Path::Scale => lever[node] / Vec3::from_array(rig.nodes[node].rest.scale).abs().min_element().max(1e-3),
            Path::Translation => rig.nodes[node].parent.map_or(scale(&body.base), |p| scale(&world[p])),
            Path::Weights(_) => 1.,
        };
        let mut plan = Self { draft: Draft::default(), exact: vec![], lever: lever.clone(), limit: error, fixed: vec![] };
        let mut moving = vec![];
        for (i, c) in clip.channels.iter().enumerate() {
            if still(c) {
                plan.keep_still(rig, c.node, c.path, c.sample(keys, 0.).to_array());
            } else if c.curve == Curve::Linear && clip.length > 0. {
                moving.push(i);
            } else {
                plan.exact.push(i);
            }
        }
        // The step count that leaves the least data. Tracks it does not suit
        // stay exact.
        let mut choices: Vec<usize> = RATES
            .iter()
            .map(|r| r * clip.length)
            .filter(|n| (n - n.round()).abs() < 0.02 && *n > 0.5 && *n < 8e6)
            .map(|n| n.round() as usize)
            .collect();
        let mut counts = BTreeMap::<usize, usize>::new();
        for &i in &moving {
            *counts.entry(clip.channels[i].count as usize - 1).or_default() += 1;
        }
        let mut counts: Vec<_> = counts.into_iter().map(|(n, uses)| (uses, n)).collect();
        counts.sort_unstable_by(|a, b| b.cmp(a));
        choices.extend(counts.iter().take(4).map(|c| c.1));
        choices.sort_unstable();
        choices.dedup();
        let mut best: Option<(usize, usize, Vec<bool>)> = None;
        for steps in choices {
            let mut total = 0;
            let suits: Vec<bool> = moving
                .iter()
                .map(|&i| {
                    let c = &clip.channels[i];
                    let raw = c.count as usize * size_of::<Key>();
                    let lever = weigh(c.node, c.path);
                    let fit = bytes(steps) < raw && fits(c, keys, steps, clip.length, lever, error);
                    total += if fit { bytes(steps) } else { raw };
                    fit
                })
                .collect();
            if best.as_ref().is_none_or(|b| total < b.0) {
                best = Some((total, steps, suits));
            }
        }
        let (steps, suits) = best.map_or((0, vec![false; moving.len()]), |b| (b.1, b.2));
        plan.draft.steps = steps;
        for (&i, fit) in moving.iter().zip(suits) {
            let c = &clip.channels[i];
            if !fit {
                plan.exact.push(i);
                continue;
            }
            let samples: Vec<_> = (0..=steps).map(|k| c.sample(keys, grid(k, steps, clip.length)).to_array()).collect();
            // Noise far below the limit is no movement.
            if !matches!(c.path, Path::Weights(_)) {
                let middle = samples[steps / 2];
                let far = |v: &[f32; 4]| (Vec4::from_array(*v) - Vec4::from_array(middle)).length();
                if samples.iter().map(far).fold(0., f32::max) * weigh(c.node, c.path) <= error * 0.1 {
                    plan.keep_still(rig, c.node, c.path, middle);
                    continue;
                }
            }
            plan.draft.moving.push(Moving::new(c.node, c.path, samples));
        }
        plan.exact.sort_unstable();
        plan.draft.sort();
        plan.settle_shapes(body, error);
        // A block counts its tracks in 16 bits.
        let fits = [plan.draft.rest.len(), plan.draft.still.len(), plan.draft.moving.len()].iter().all(|&n| n < 1 << 16);
        (fits && plan.exact.len() < clip.channels.len()).then_some(plan)
    }
    fn keep_still(&mut self, rig: &Rig, node: usize, path: Path, value: [f32; 4]) {
        if value == rest(rig, node, path) {
            self.draft.rest.push((node, path));
        } else {
            self.draft.still.push((node, path, value));
        }
    }
    /// Shapes do not depend on the chain, so their bits follow directly.
    fn settle_shapes(&mut self, body: &Body<'_>, error: f32) {
        let mut shapes = BTreeMap::<usize, Vec<usize>>::new();
        for m in &self.draft.moving {
            if let Path::Weights(first) = m.path {
                let count = body.data.model.rig.morphs[&m.node].len();
                shapes.entry(m.node).or_default().extend((first as usize..count).take(4));
            }
        }
        if !shapes.is_empty() {
            self.limit = error * (1. - SHAPES);
        }
        let errors: BTreeMap<_, _> =
            shapes.iter().map(|(&n, list)| (n, body.shape_errors(n, list, error * SHAPES))).collect();
        self.fixed = self.draft.moving.iter().map(|m| {
            let Path::Weights(first) = m.path else { return 0 };
            (0..4)
                .filter_map(|i| {
                    let e = errors[&m.node].get(&(first as usize + i))?;
                    let (lo, hi) = m.samples.iter().fold((f32::MAX, f32::MIN), |(a, b), v| (a.min(v[i]), b.max(v[i])));
                    Some(((hi - lo) / (2. * e) + 1.).log2().ceil() as u8)
                })
                .max()
                .unwrap_or(0)
                .min(MAX_BITS)
        }).collect();
    }

    /// Choose the bits of one segment. `limit` is in metres.
    fn solve(&self, body: &Body<'_>, clip: &Clip, segment: usize, limit: f32) -> Vec<u8> {
        let rig = &body.data.model.rig;
        let keys = &body.data.stream.keys;
        let range = self.draft.range(segment);
        let moving = &self.draft.moving;
        // Exact poses, and the same with the still tracks already replaced.
        let mut exact = vec![];
        let mut local = vec![];
        for k in range.clone() {
            let mut pose: Vec<Local> = rig.nodes.iter().map(|n| n.rest).collect();
            for c in clip.channels.iter().filter(|c| !matches!(c.path, Path::Weights(_))) {
                put(&mut pose[c.node], c.path, c.sample(keys, grid(k, self.draft.steps, clip.length)).to_array());
            }
            let mut world = vec![];
            chain(&rig.nodes, &pose, body.base, &mut world);
            exact.push(world);
            for &(node, path, value) in &self.draft.still {
                put(&mut pose[node], path, value);
            }
            local.push(pose);
        }
        let joints: Vec<usize> = (0..moving.len()).filter(|&t| !matches!(moving[t].path, Path::Weights(_))).collect();
        let mut counts = self.fixed.clone();
        if joints.is_empty() {
            return counts;
        }
        let span: Vec<f32> = moving
            .iter()
            .map(|m| {
                (0..3)
                    .map(|i| {
                        let v = m.samples[range.clone()].iter().map(|v| v[i]);
                        v.clone().fold(f32::MIN, f32::max) - v.fold(f32::MAX, f32::min)
                    })
                    .fold(0., f32::max)
            })
            .collect();
        let reach = |t: usize| match moving[t].path {
            Path::Rotation => 2. * self.lever[moving[t].node],
            Path::Scale => self.lever[moving[t].node],
            _ => 1.,
        };
        let evaluate = |counts: &[u8], local: &mut [Vec<Local>], world: &mut [Vec<Mat4>]| -> Vec<f32> {
            for &t in &joints {
                let got = moving[t].quantize(range.clone(), counts[t]);
                for (pose, v) in local.iter_mut().zip(got.values) {
                    put(&mut pose[moving[t].node], moving[t].path, v);
                }
            }
            let mut worst = vec![0f32; rig.nodes.len()];
            for ((pose, world), exact) in local.iter().zip(world.iter_mut()).zip(&exact) {
                chain(&rig.nodes, pose, body.base, world);
                for (n, w) in worst.iter_mut().enumerate() {
                    *w = w.max(body.off(n, &world[n], &exact[n]));
                }
            }
            worst
        };
        let mut world = vec![vec![]; local.len()];
        let mut share = vec![limit * 0.5; moving.len()];
        let mut best: Option<(u32, Vec<u8>)> = None;
        for round in 0..14 {
            for &t in &joints {
                let steps = span[t] * reach(t).max(1e-4) / share[t];
                counts[t] = if steps <= 1. { 0 } else { ((steps + 1.).log2().ceil() as u8).min(MAX_BITS) };
            }
            let worst = evaluate(&counts, &mut local, &mut world);
            let sum = joints.iter().map(|&t| counts[t] as u32).sum();
            if worst.iter().all(|&w| w <= limit) && best.as_ref().is_none_or(|b| sum < b.0) {
                best = Some((sum, counts.clone()));
            }
            if round >= 8 && best.is_some() {
                break;
            }
            for &t in &joints {
                let most = body.below[moving[t].node].iter().map(|&n| worst[n]).fold(1e-9, f32::max);
                share[t] *= (limit * 0.9 / most).clamp(0.5, 1.4);
            }
        }
        let Some((_, mut counts)) = best else {
            // The check of the finished clip decides.
            joints.iter().for_each(|&t| counts[t] = MAX_BITS);
            return counts;
        };
        // Take single bits away while the limit holds, the leaves first.
        evaluate(&counts, &mut local, &mut world);
        let mut order = joints;
        order.sort_by_key(|&t| body.below[moving[t].node].len());
        for t in order {
            let (node, path) = (moving[t].node, moving[t].path);
            let below = &body.below[node];
            while counts[t] > 0 {
                let got = moving[t].quantize(range.clone(), counts[t] - 1).values;
                let before: Vec<_> = local.iter().map(|p| p[node]).collect();
                let kept: Vec<Vec<Mat4>> = world.iter().map(|w| below.iter().map(|&n| w[n]).collect()).collect();
                let holds = (0..local.len()).all(|f| {
                    put(&mut local[f][node], path, got[f]);
                    below.iter().all(|&n| {
                        let own = &rig.nodes[n];
                        let m = own.matrix.as_ref().map_or_else(|| local[f][n].matrix(), Mat4::from_cols_array);
                        world[f][n] = own.parent.map_or(body.base, |p| world[f][p]) * m;
                        body.off(n, &world[f][n], &exact[f][n]) <= limit
                    })
                });
                if holds {
                    counts[t] -= 1;
                    continue;
                }
                for f in 0..local.len() {
                    local[f][node] = before[f];
                    for (&n, m) in below.iter().zip(&kept[f]) {
                        world[f][n] = *m;
                    }
                }
                break;
            }
        }
        counts
    }
}

/// A rig that holds one finished clip, to test it as the player reads it.
fn trial(rig: &Rig, index: usize, plan: &Plan, words: &[u32]) -> Rig {
    let clip = &rig.clips[index];
    let channels = plan.exact.iter().map(|&i| {
        let c = &clip.channels[i];
        Channel { node: c.node, path: c.path, curve: c.curve, first: c.first, count: c.count }
    });
    let nodes = rig.nodes.iter().map(|n| Node { name: String::new(), parent: n.parent, rest: n.rest, matrix: n.matrix });
    Rig {
        nodes: nodes.collect(),
        clips: vec![Clip { name: clip.name.clone(), length: clip.length, channels: channels.collect() }],
        packed: vec![[0, words.len() as u32]],
        morphs: rig.morphs.clone(),
        ..Default::default()
    }
}
/// The largest error of a segment at and between its samples and at the keys.
fn measure(body: &Body<'_>, index: usize, plan: &Plan, trial: &Rig, words: &[u32], segment: usize) -> f32 {
    let rig = &body.data.model.rig;
    let keys = &body.data.stream.keys;
    let clip = &rig.clips[index];
    let mut times = vec![];
    if plan.draft.segments() == 0 {
        // Still tracks and exact ones only.
        times.extend((0..=12).map(|k| clip.length * k as f32 / 12.));
    } else {
        let range = plan.draft.range(segment);
        let half = 0.5 / plan.draft.steps as f32 * clip.length;
        times.extend(range.clone().flat_map(|k| [0., half].map(|h| grid(k, plan.draft.steps, clip.length) + h)));
        times.pop();
        let (from, to) = (times[0], times[times.len() - 1]);
        for c in clip.channels.iter().filter(|c| c.curve == Curve::Linear) {
            let own = &keys[c.first as usize..][..c.count as usize];
            let first = own.partition_point(|k| k.time < from);
            times.extend(own[first..].iter().map(|k| k.time).take_while(|t| *t <= to));
        }
        times.sort_unstable_by(f32::total_cmp);
        times.dedup_by(|b, a| *b - *a < half * 0.04);
    }
    let (mut a, mut b) = (Pose::default(), Pose::default());
    let source = Keys { exact: keys, packed: words };
    let mut worst = 0f32;
    for t in times {
        rig.sample(keys, Some(index), t, false, &mut a);
        trial.sample(source, Some(0), t, false, &mut b);
        for (n, (x, y)) in a.world.iter().zip(&b.world).enumerate() {
            worst = worst.max(body.off(n, &(body.base * *x), &(body.base * *y)));
        }
        for (node, from) in &a.morphs {
            // A wrong weight must not pass as a small distance.
            let far = from.iter().zip(&b.morphs[node]).map(|(x, y)| (x - y).abs()).fold(0., f32::max);
            if far > WEIGHT_ERROR * 1.5 {
                return f32::MAX;
            }
        }
    }
    worst
}

/// What packing did to a model.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub clips: usize,
    pub packed_clips: usize,
    pub bytes_before: usize,
    pub bytes: usize,
    /// The largest measured distance at the skin, in metres.
    pub error: f32,
}
#[derive(Default)]
struct Finished {
    /// Channels that stay, for every clip, and its block.
    clips: Vec<Option<(Vec<usize>, Vec<u32>)>>,
    error: f32,
}
/// Previews cook the same models again and again.
static DONE: Mutex<Vec<(String, Arc<Finished>)>> = Mutex::new(vec![]);
const DONE_WORDS: usize = 16 * 1024 * 1024;

fn finish(data: &Imported, precision: &Precision) -> Finished {
    let body = Body::new(data);
    let rig = &data.model.rig;
    let plans = par_map_indexed(&rig.clips, 1, |i, c| {
        (!precision.exact.contains(&c.name)).then(|| Plan::new(&body, i, precision.error)).flatten()
    });
    let mut jobs: Vec<(usize, usize, f32)> = plans
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some((i, p.as_ref()?)))
        .flat_map(|(i, p)| (0..p.draft.segments()).map(move |s| (i, s, 0.97)))
        .collect();
    let mut counts: Vec<Vec<u8>> = plans
        .iter()
        .map(|p| p.as_ref().map_or(vec![], |p| vec![0; p.draft.segments() * p.draft.moving.len()]))
        .collect();
    let mut out = Finished { clips: rig.clips.iter().map(|_| None).collect(), error: 0. };
    let mut open: Vec<usize> = (0..plans.len()).filter(|&i| plans[i].is_some()).collect();
    // Between two samples the error can be a little larger. Tighten the
    // segments where it is, and give up on a clip that never holds.
    for _ in 0..5 {
        let solved = par_map_indexed(&jobs, 1, |_, &(i, s, share)| {
            let plan = plans[i].as_ref().unwrap();
            plan.solve(&body, &rig.clips[i], s, plan.limit * share)
        });
        for (&(i, s, _), own) in jobs.iter().zip(solved) {
            counts[i][s * own.len()..][..own.len()].copy_from_slice(&own);
        }
        let blocks = par_map_indexed(&open, 1, |_, &i| {
            let plan = plans[i].as_ref().unwrap();
            let words = plan.draft.write(&counts[i]);
            (trial(rig, i, plan, &words), words)
        });
        let checks: Vec<(usize, usize)> = open
            .iter()
            .enumerate()
            .flat_map(|(at, &i)| (0..plans[i].as_ref().unwrap().draft.segments().max(1)).map(move |s| (at, s)))
            .collect();
        let worst = par_map_indexed(&checks, 1, |_, &(at, s)| {
            let i = open[at];
            measure(&body, i, plans[i].as_ref().unwrap(), &blocks[at].0, &blocks[at].1, s)
        });
        let mut again = vec![];
        for (&(at, s), &worst) in checks.iter().zip(&worst) {
            let i = open[at];
            let limit = plans[i].as_ref().unwrap().limit;
            if worst > limit {
                let share = jobs.iter().find(|j| j.0 == i && j.1 == s).map_or(0.97, |j| j.2);
                again.push((i, s, share * (limit / worst).clamp(0.5, 0.97)));
            }
        }
        let mut left = vec![];
        for (at, (&i, (_, words))) in open.iter().zip(blocks).enumerate() {
            let plan = plans[i].as_ref().unwrap();
            if again.iter().any(|j| j.0 == i) {
                // Without samples there is nothing to tighten.
                if plan.draft.segments() > 0 {
                    left.push(i);
                }
                continue;
            }
            let own = checks.iter().zip(&worst).filter(|(c, _)| c.0 == at).map(|(_, w)| *w);
            out.error = own.fold(out.error, f32::max);
            let channels = &rig.clips[i].channels;
            let before = channels.iter().map(records).sum::<usize>();
            let kept = plan.exact.iter().map(|&c| records(&channels[c])).sum::<usize>();
            if words.len() * 4 + kept * size_of::<Key>() < before * size_of::<Key>() {
                out.clips[i] = Some((plan.exact.clone(), words));
            }
        }
        open = left;
        jobs = again.into_iter().filter(|j| open.contains(&j.0)).collect();
        if open.is_empty() {
            break;
        }
    }
    out
}
fn records(c: &Channel) -> usize {
    c.count as usize * if c.curve == Curve::Cubic { 3 } else { 1 }
}

impl Imported {
    /// Draw the clips that the simulation reads, if the asset is pinned to
    /// this model. An old pin holds exact keys, and they stay. Says whether
    /// there was such a pin.
    pub fn adopt_pin(&mut self, asset: &world::Asset, rig_id: &str) -> Result<bool, String> {
        use world::visual::bones::asset::{Data, FIELD};
        let pin = &asset.settings[FIELD];
        if pin["sourceDigest"] != asset.digest || pin["meshId"] != self.model.mesh_id || pin["rigId"] != rig_id {
            return Ok(false);
        }
        if pin["version"] != 1 {
            let data = Data::load(asset, &mut 0)?;
            self.model.rig = data.rig;
            self.stream.keys = data.tracks.exact;
            self.stream.packed = data.tracks.packed;
        }
        Ok(true)
    }
    /// Replace exact keys by packed tracks where that is smaller and the skin
    /// stays within the chosen distance. Take identities such as
    /// [`Imported::mesh_id`] before, because they name the exact keys.
    pub fn pack_clips(&mut self, precision: &Precision) -> Result<Report, String> {
        let size = |s: &Stream| s.keys.len() * size_of::<Key>() + s.packed.len() * 4;
        let before = size(&self.stream);
        let mut report = Report {
            clips: self.model.rig.clips.len(),
            bytes_before: before,
            bytes: before,
            ..Default::default()
        };
        if precision.error <= 0. || self.stream.keys.is_empty() || !self.model.rig.packed.is_empty() {
            return Ok(report);
        }
        precision.check(&self.model.rig)?;
        let key = world::fingerprint(&("clips", VERSION, self.mesh_id(), precision));
        let known = DONE.lock().unwrap().iter().find(|d| d.0 == key).map(|d| d.1.clone());
        let done = known.unwrap_or_else(|| {
            let done = Arc::new(finish(self, precision));
            let words = |f: &Finished| f.clips.iter().flatten().map(|c| c.1.len()).sum::<usize>();
            let mut list = DONE.lock().unwrap();
            list.push((key, done.clone()));
            while list.len() > 1 && list.iter().map(|d| words(&d.1)).sum::<usize>() > DONE_WORDS {
                list.remove(0);
            }
            done
        });
        if done.clips.iter().all(Option::is_none) {
            return Ok(report);
        }
        let old = std::mem::take(&mut self.stream.keys);
        let rig = &mut self.model.rig;
        for (clip, done) in rig.clips.iter_mut().zip(&done.clips) {
            let mut span = [0; 2];
            if let Some((kept, words)) = done {
                let mut i = 0;
                clip.channels.retain(|_| {
                    i += 1;
                    kept.contains(&(i - 1))
                });
                span = [self.stream.packed.len() as u32, words.len() as u32];
                self.stream.packed.extend(words);
                report.packed_clips += 1;
            }
            rig.packed.push(span);
            for c in &mut clip.channels {
                let own = &old[c.first as usize..][..records(c)];
                c.first = self.stream.keys.len() as u32;
                self.stream.keys.extend_from_slice(own);
            }
        }
        rig.validate(self.stream.tracks())?;
        report.bytes = size(&self.stream);
        report.error = done.error;
        Ok(report)
    }
}

#[cfg(test)]
#[path = "clips_tests.rs"]
mod tests;
