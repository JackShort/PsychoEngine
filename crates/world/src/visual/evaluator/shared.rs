//! Exact reuse within one evaluator pass on one rig. Neither clock ownership
//! nor control sampling is quantized. The simulation host and renderer keep
//! separate caches because one samples fixed ticks and the other interpolates.
use super::{Clip, Keys, Playback, Pose, PoseStats, Rig};
use crate::visual::joints::Blend;

/// The exact time passed to channel sampling. Only compare on the same rig.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClipTime {
    index: Option<usize>,
    time: u32,
}
impl Clip {
    pub(super) fn at(&self, seconds: f32, looping: bool) -> f32 {
        if looping && self.length > 0. {
            seconds.rem_euclid(self.length)
        } else {
            seconds.clamp(0., self.length)
        }
    }
}
impl ClipTime {
    fn resolve(rig: &Rig, sample: &Playback<'_>, layers: Blend<'_>) -> Option<Self> {
        // Rate advances the owner's clock, and fade only configures future
        // transitions. A live crossfade, target, procedural plant or either
        // joint layer needs its own evaluator and world matrix.
        if layers.active()
            || sample.animation.is_some_and(|a| {
                a.transition.is_some()
                    || a.inertialize.is_some()
                    || a.locomotion.is_some()
                    || a.graph.is_some()
                    || a.ragdoll.is_some()
                    || !a.look.is_empty()
                    || !a.ik.is_empty()
                    || a.fbik.is_some()
                    || !a.constraints.is_empty()
                    || !a.layers.is_empty()
                    || !a.morphs.is_empty()
                    || a.expressions.is_some()
            })
        {
            return None;
        }
        let time = if let Some(index) = sample.clip {
            let t = rig.clock(sample.clip, sample.seconds, sample.speed, sample.looping);
            rig.clips.get(index)?.at(t, sample.looping)
        } else {
            0.
        };
        time.is_finite().then_some(Self {
            index: sample.clip,
            time: time.to_bits(),
        })
    }
}
struct Entry {
    key: ClipTime,
    pose: Pose,
}
impl Pose {
    fn copy_sample(&mut self, src: &Self) {
        debug_assert!(src.footprints.is_empty());
        self.footprints.clear();
        self.local.clone_from(&src.local);
        self.world.clone_from(&src.world);
        self.joints.clone_from(&src.joints);
        self.starts.clone_from(&src.starts);
        self.morphs.clone_from(&src.morphs);
    }
}

/// A small reusable table owned by a single immutable model. Reset it before
/// every pass, including a repeated tick reached through seek or replay.
/// Distinct clocks above the allowance use the ordinary direct evaluator.
#[derive(Default)]
pub struct ClipSamples {
    limit: usize,
    used: usize,
    rows: Vec<Entry>,
}
impl ClipSamples {
    pub fn for_model(rig: &Rig, instances: usize, remaining: &mut usize) -> Self {
        if instances < 2 || rig.is_empty() {
            return Self::default();
        }
        let units = rig.nodes.len() + rig.joint_count() + rig.morph_count();
        let limit = (instances - 1).min(32).min(*remaining / units.max(1));
        *remaining -= limit * units;
        Self {
            limit,
            ..Default::default()
        }
    }

    pub fn reset(&mut self) {
        self.used = 0;
    }

    pub fn sample<'k>(
        &mut self,
        rig: &Rig,
        keys: impl Into<Keys<'k>>,
        sample: Playback<'_>,
        out: &mut Pose,
        layers: Blend<'_>,
    ) -> (PoseStats, Option<ClipTime>, bool) {
        let keys = keys.into();
        if self.limit > 0
            && let Some(key) = ClipTime::resolve(rig, &sample, layers)
        {
            if let Some(row) = self.rows[..self.used].iter().find(|v| v.key == key) {
                out.copy_sample(&row.pose);
                return (PoseStats::default(), Some(key), true);
            }
            if self.used < self.limit {
                let stats = rig.controlled_staged(keys, sample, out, layers);
                if self.used == self.rows.len() {
                    self.rows.push(Entry {
                        key,
                        pose: Pose::default(),
                    });
                }
                let row = &mut self.rows[self.used];
                row.key = key;
                row.pose.copy_sample(out);
                self.used += 1;
                return (stats, Some(key), false);
            }
        }
        (
            rig.controlled_staged(keys, sample, out, layers),
            None,
            false,
        )
    }

    /// Deterministic batch version of [`Self::sample`].
    ///
    /// Assigns exact cache reuse and cache population slots in canonical index
    /// order so every pose, `reused` flag, and cache table slot matches calling
    /// [`Self::sample`] serially, while evaluating all unique and controlled
    /// poses in parallel on native when above threshold.
    pub fn sample_batch<'k>(
        &mut self,
        rig: &Rig,
        keys: impl Into<Keys<'k>>,
        playbacks: &[Playback<'_>],
        layers: &[Blend<'_>],
        out: &mut [Pose],
    ) -> Vec<(PoseStats, Option<ClipTime>, bool)> {
        let keys = keys.into();
        assert_eq!(playbacks.len(), layers.len());
        assert_eq!(playbacks.len(), out.len());
        let len = playbacks.len();
        if len == 0 {
            return Vec::new();
        }
        let threshold = if cfg!(debug_assertions) { 4 } else { 12 };
        if len < threshold || crate::parallel::configured_threads() <= 1 {
            return playbacks
                .iter()
                .zip(layers.iter())
                .zip(out.iter_mut())
                .map(|((p, &blend), pose)| {
                    self.sample(
                        rig,
                        keys,
                        Playback {
                            clip: p.clip,
                            seconds: p.seconds,
                            speed: p.speed,
                            looping: p.looping,
                            animation: p.animation,
                            model: p.model,
                        },
                        pose,
                        blend,
                    )
                })
                .collect();
        }

        #[derive(Clone, Copy)]
        enum Plan {
            Hit(usize, ClipTime),
            Populate(usize, ClipTime),
            Direct,
        }

        // Phase 1: Assign cache slots in exact canonical index order.
        let mut planned_keys: Vec<ClipTime> = self.rows[..self.used].iter().map(|r| r.key).collect();
        let mut plans = Vec::with_capacity(len);
        let mut eval_indices = Vec::with_capacity(len);
        for i in 0..len {
            let plan = if self.limit > 0
                && let Some(key) = ClipTime::resolve(rig, &playbacks[i], layers[i])
            {
                if let Some(row_idx) = planned_keys.iter().position(|&k| k == key) {
                    Plan::Hit(row_idx, key)
                } else if planned_keys.len() < self.limit {
                    let row_idx = planned_keys.len();
                    planned_keys.push(key);
                    eval_indices.push(i);
                    Plan::Populate(row_idx, key)
                } else {
                    eval_indices.push(i);
                    Plan::Direct
                }
            } else {
                eval_indices.push(i);
                Plan::Direct
            };
            plans.push(plan);
        }

        // Phase 2: Evaluate all non-reused poses in parallel into disjoint slots.
        let mut eval_poses: Vec<Pose> = eval_indices.iter().map(|_| Pose::default()).collect();
        // Swap caller-owned buffers in so inertialization caches and scratch allocations persist.
        for (&actor_idx, temp) in eval_indices.iter().zip(eval_poses.iter_mut()) {
            std::mem::swap(&mut out[actor_idx], temp);
        }
        let eval_items: Vec<(Playback<'_>, Blend<'_>)> = eval_indices
            .iter()
            .map(|&i| {
                let p = &playbacks[i];
                (
                    Playback {
                        clip: p.clip,
                        seconds: p.seconds,
                        speed: p.speed,
                        looping: p.looping,
                        animation: p.animation,
                        model: p.model,
                    },
                    layers[i],
                )
            })
            .collect();
        let eval_stats = rig.evaluate_batch_staged(keys, &eval_items, &mut eval_poses);
        let mut actor_stats = vec![PoseStats::default(); len];
        for ((&actor_idx, temp), stat) in eval_indices
            .iter()
            .zip(eval_poses.into_iter())
            .zip(eval_stats)
        {
            out[actor_idx] = temp;
            actor_stats[actor_idx] = stat;
        }

        // Phase 3: Commit newly populated cache entries & fill reused outputs in canonical order.
        let mut results = Vec::with_capacity(len);
        for (i, plan) in plans.into_iter().enumerate() {
            match plan {
                Plan::Populate(row_idx, key) => {
                    debug_assert_eq!(row_idx, self.used);
                    if self.used == self.rows.len() {
                        self.rows.push(Entry {
                            key,
                            pose: Pose::default(),
                        });
                    }
                    let row = &mut self.rows[self.used];
                    row.key = key;
                    row.pose.copy_sample(&out[i]);
                    self.used += 1;
                    results.push((actor_stats[i], Some(key), false));
                }
                Plan::Hit(row_idx, key) => {
                    out[i].copy_sample(&self.rows[row_idx].pose);
                    results.push((PoseStats::default(), Some(key), true));
                }
                Plan::Direct => {
                    results.push((actor_stats[i], None, false));
                }
            }
        }
        results
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::visual::{
        Animation,
        evaluator::{Channel, Curve, Key, Local, Node, Path},
        joints,
    };
    use glam::Mat4;

    #[test]
    fn sampling_preserves_subframes_and_delegates_independent_writes() {
        let rig = Rig {
            nodes: vec![Node::default()],
            clips: vec![Clip {
                name: "move".into(),
                length: 1.,
                channels: vec![Channel {
                    node: 0,
                    path: Path::Translation,
                    curve: Curve::Linear,
                    first: 0,
                    count: 2,
                }],
            }],
            ..Default::default()
        };
        let frames = [
            Key::default(),
            Key {
                time: 1.,
                value: [1., 0., 0., 0.],
            },
        ];
        let mut pose = Pose::default();
        let mut budget = 3;
        let mut samples = ClipSamples::for_model(&rig, 10, &mut budget);
        assert_eq!(budget, 0);
        let clock = |seconds| Playback {
            clip: Some(0),
            seconds,
            speed: 1.,
            looping: true,
            animation: None,
            model: Mat4::IDENTITY,
        };
        let mut read = |seconds| {
            let (_, key, reused) =
                samples.sample(&rig, &frames, clock(seconds), &mut pose, Blend::default());
            assert_eq!(pose.world[0].w_axis.x, seconds.rem_euclid(1.));
            (key, reused)
        };
        let (first, used) = read(0.25);
        assert!(!used);
        assert_eq!(read(1.25), (first, true));
        assert_eq!(read(-0.75), (first, true));
        assert_ne!(read(f32::from_bits(0.25f32.to_bits() + 1)).0, first);
        assert!(read(0.5).0.is_some());
        assert_eq!(read(0.75), (None, false));
        let tuning = Animation {
            rate: -1.,
            ..Default::default()
        };
        let replay = Playback {
            animation: Some(&tuning),
            ..clock(0.25)
        };
        assert!(
            samples
                .sample(&rig, &frames, replay, &mut pose, Blend::default())
                .2
        );
        let mut writes = joints::Layers::default();
        let target = Local {
            translation: [6., 0., 0.],
            ..Default::default()
        };
        writes.after.insert(
            0,
            joints::Influence {
                owner: 7,
                target,
                weights: [1., 1., 1.],
            },
        );
        let blend = Blend::exact(Some(&writes), false);
        let (_, key, used) = samples.sample(&rig, &frames, clock(0.25), &mut pose, blend);
        assert!(key.is_none() && !used);
        assert_eq!(pose.world[0].w_axis.x, 6.);
        samples.reset();
        assert!(
            !samples
                .sample(&rig, &frames, clock(0.25), &mut pose, Blend::default())
                .2
        );
        assert_eq!(pose.world[0].w_axis.x, 0.25);
    }
}
