//! Exact reuse within one evaluator pass on one rig. Neither clock ownership
//! nor control sampling is quantized. The simulation host and renderer keep
//! separate caches because one samples fixed ticks and the other interpolates.
use super::{Clip, Key, Playback, Pose, PoseStats, Rig};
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

    pub fn sample(
        &mut self,
        rig: &Rig,
        keys: &[Key],
        sample: Playback<'_>,
        out: &mut Pose,
        layers: Blend<'_>,
    ) -> (PoseStats, Option<ClipTime>, bool) {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::visual::{
        Animation,
        evaluator::{Channel, Curve, Local, Node, Path},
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
