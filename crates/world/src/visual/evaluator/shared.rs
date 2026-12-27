//! Exact reuse within one evaluator pass on one rig. Neither clock ownership
//! nor control sampling is quantized. The simulation host and renderer keep
//! separate caches because one samples fixed ticks and the other interpolates.
use super::{Clip, Keys, Playback, Pose, PoseStats, Rig};
use crate::visual::joints::Blend;

/// The exact time passed to channel sampling. Only compare on the same rig.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
impl Pose {
    /// Copy an exact, shareable clip sample from another actor on the same
    /// rig. The source must be the earlier pose from a matching Source::Keep.
    pub fn copy_sample(&mut self, src: &Self) {
        debug_assert!(src.footprints.is_empty());
        self.footprints.clear();
        self.local.clone_from(&src.local);
        self.world.clone_from(&src.world);
        self.joints.clone_from(&src.joints);
        self.starts.clone_from(&src.starts);
        self.morphs.clone_from(&src.morphs);
    }
}

/// Where an actor's pose comes from. See [`ClipSamples::plan`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Its own evaluation, which nobody else can use.
    Own,
    /// Its own evaluation, kept in this row for others.
    Keep(ClipTime, usize),
    /// The row that an earlier actor left.
    Read(ClipTime, usize),
}
impl Source {
    pub fn evaluates(self) -> bool {
        !matches!(self, Self::Read(..))
    }
}

/// A small reusable table owned by a single immutable model. Reset it before
/// every pass, including a repeated tick reached through seek or replay.
/// Distinct clocks above the allowance use the ordinary direct evaluator.
#[derive(Default)]
pub struct ClipSamples {
    limit: usize,
    // Matching a clock need only touch compact keys. Serial renderers that
    // remember existing pose owners never allocate duplicate pose rows.
    keys: Vec<ClipTime>,
    rows: Vec<Pose>,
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
        self.keys.clear();
    }

    pub fn sample<'k>(
        &mut self,
        rig: &Rig,
        keys: impl Into<Keys<'k>>,
        sample: Playback<'_>,
        out: &mut Pose,
        layers: Blend<'_>,
    ) -> (PoseStats, Option<ClipTime>, bool) {
        let source = self.plan(rig, &sample, layers);
        let stats = if source.evaluates() {
            rig.controlled_staged(keys, sample, out, layers)
        } else {
            PoseStats::default()
        };
        let (key, reused) = self.settle(source, out);
        (stats, key, reused)
    }

    /// The first half of [`Self::sample`], without the work: where the pose
    /// comes from. Plan all actors first, evaluate them in any order and on any
    /// thread, then `settle` them in the order of the plans. That does what
    /// `sample` does for one after the other.
    pub fn plan(&mut self, rig: &Rig, sample: &Playback<'_>, layers: Blend<'_>) -> Source {
        if self.limit == 0 {
            return Source::Own;
        }
        let Some(key) = ClipTime::resolve(rig, sample, layers) else {
            return Source::Own;
        };
        if let Some(row) = self.keys.iter().position(|&k| k == key) {
            return Source::Read(key, row);
        }
        if self.keys.len() == self.limit {
            return Source::Own;
        }
        let row = self.keys.len();
        self.keys.push(key);
        Source::Keep(key, row)
    }

    /// Leave a pose for the actors that read it, or read one. Returns the
    /// clock that two equal palettes share, and whether the pose was reused.
    pub fn settle(&mut self, source: Source, out: &mut Pose) -> (Option<ClipTime>, bool) {
        match source {
            Source::Own => (None, false),
            Source::Keep(key, row) => {
                if self.rows.len() <= row {
                    self.rows.resize_with(row + 1, Pose::default);
                }
                self.rows[row].copy_sample(out);
                (Some(key), false)
            }
            Source::Read(key, row) => {
                out.copy_sample(&self.rows[row]);
                (Some(key), true)
            }
        }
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

        let plans: Vec<Source> =
            playbacks.iter().zip(layers).map(|(p, &blend)| self.plan(rig, p, blend)).collect();
        let own: Vec<usize> = (0..len).filter(|&i| plans[i].evaluates()).collect();
        // The poses of the caller move over, so that their buffers persist.
        let mut poses: Vec<Pose> = own.iter().map(|&i| std::mem::take(&mut out[i])).collect();
        let items: Vec<(Playback<'_>, Blend<'_>)> = own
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
        let evaluated = rig.evaluate_batch_staged(keys, &items, &mut poses);
        let mut stats = vec![PoseStats::default(); len];
        for ((&i, pose), stat) in own.iter().zip(poses).zip(evaluated) {
            out[i] = pose;
            stats[i] = stat;
        }
        plans
            .into_iter()
            .zip(stats)
            .zip(out)
            .map(|((source, stats), pose)| {
                let (key, reused) = self.settle(source, pose);
                (stats, key, reused)
            })
            .collect()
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
