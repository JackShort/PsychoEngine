//! Share object-space samples, then share a GPU palette only when both
//! clocks match. Each actor still owns its world motion and visibility.
use super::*;
use std::hash::Hasher;

struct Pair {
    current: ClipTime,
    previous: ClipTime,
    offset: usize,
}
#[derive(Default)]
pub(super) struct Samples {
    pub(super) clips: ClipSamples,
    palettes: Vec<Pair>,
}
impl Samples {
    pub(super) fn new(rig: &Rig, count: usize, remaining: &mut usize) -> Self {
        Self {
            clips: ClipSamples::for_model(rig, count, remaining),
            palettes: Vec::new(),
        }
    }
    pub(super) fn reset(&mut self) {
        self.clips.reset();
        self.palettes.clear();
    }
    pub(super) fn upload(
        &mut self,
        part: &mut Part,
        key: Option<ClipTime>,
        reset: bool,
        dst: &mut Vec<Joint>,
        stats: &mut Stats,
    ) -> usize {
        let last = if reset { key } else { part.clock };
        part.clock = key;
        let first = dst.len();
        if part.pose.joints.is_empty() {
            return first;
        }
        stats.logical_joints += part.pose.joints.len();
        if let (Some(current), Some(previous)) = (key, last) {
            if let Some(p) = self
                .palettes
                .iter()
                .find(|p| p.current == current && p.previous == previous)
            {
                stats.shared_palettes += 1;
                return p.offset;
            }
            // An actor can move from one shared phase to a different one.
            // Keep lookups bounded even for a full cross-product of pairs.
            if self.palettes.len() < 64 {
                self.palettes.push(Pair {
                    current,
                    previous,
                    offset: first,
                })
            }
        }
        let previous = if reset {
            &part.pose.joints
        } else {
            &part.previous_joints
        };
        debug_assert_eq!(part.pose.joints.len(), previous.len());
        dst.extend(
            part.pose
                .joints
                .iter()
                .zip(previous)
                .map(|(&current, &previous)| Joint { current, previous }),
        );
        first
    }
}
/// A skin can span many mesh pieces. Hash its full matrices once at this
/// frame's palette offset. Never put that transient offset into the hash.
#[derive(Default)]
pub(super) struct Stamps(Vec<u64>);
impl Stamps {
    pub(super) fn clear(&mut self) {
        self.0.clear()
    }
    pub(super) fn skin(&mut self, offset: usize, joints: &[Mat4]) -> u64 {
        if self.0.len() <= offset {
            self.0.resize(offset + 1, 0);
        }
        let stamp = &mut self.0[offset];
        if *stamp == 0 {
            let mut hash = std::collections::hash_map::DefaultHasher::new();
            hash.write(bytemuck::cast_slice(joints));
            *stamp = hash.finish();
        }
        *stamp
    }
}
