//! Share object-space samples, then share a GPU palette only when both
//! clocks match. Each actor still owns its world motion and visibility.
use super::*;
use std::collections::{HashMap, hash_map::Entry};
use std::hash::Hasher;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct PaletteKey {
    current: ClipTime,
    previous: ClipTime,
}

#[derive(Default)]
pub(super) struct Samples {
    pub(super) clips: ClipSamples,
    // Per-pass indices only. The serial loop already owns the sampled poses.
    owners: Vec<(usize, usize)>,
    palettes: HashMap<PaletteKey, usize>,
}
impl Samples {
    pub(super) fn new(rig: &Rig, count: usize, remaining: &mut usize) -> Self {
        Self {
            clips: ClipSamples::for_model(rig, count, remaining),
            owners: Vec::new(),
            palettes: HashMap::new(),
        }
    }
    pub(super) fn reset(&mut self) {
        self.clips.reset();
        self.owners.clear();
        self.palettes.clear();
    }
    /// Like ClipSamples::settle, but the serial walk leaves each evaluated
    /// pose in place for the rest of the picture. Remember its owner instead
    /// of copying all matrices even if no other actor uses this exact time.
    pub(super) fn settle_serial(
        &mut self,
        source: world::visual::evaluator::Source,
        out: &mut Pose,
        earlier_roots: &[Root],
        earlier_parts: &[Part],
    ) -> (Option<ClipTime>, bool) {
        use world::visual::evaluator::Source;
        match source {
            Source::Own => (None, false),
            Source::Keep(clock, slot) => {
                debug_assert_eq!(slot, self.owners.len());
                self.owners.push((earlier_roots.len(), earlier_parts.len()));
                (Some(clock), false)
            }
            Source::Read(clock, slot) => {
                let (root, part) = self.owners[slot];
                let owner = if root == earlier_roots.len() {
                    &earlier_parts[part]
                } else {
                    &earlier_roots[root].parts[part]
                };
                out.copy_sample(&owner.pose);
                (Some(clock), true)
            }
        }
    }
    /// Put the joints of a part among those of this frame. `clocks` are the times of its clip
    /// now and in the last frame. Returns where its joints begin.
    pub(super) fn upload(
        &mut self,
        clocks: [Option<ClipTime>; 2],
        current_joints: &[Mat4],
        previous_joints: &[Mat4],
        reset: bool,
        dst: &mut Vec<Joint>,
        stats: &mut Stats,
    ) -> usize {
        let first = dst.len();
        if current_joints.is_empty() {
            return first;
        }
        if let [Some(current), Some(previous)] = clocks {
            match self.palettes.entry(PaletteKey { current, previous }) {
                Entry::Occupied(entry) => {
                    stats.shared_palettes += 1;
                    return *entry.get();
                }
                Entry::Vacant(entry) => {
                    entry.insert(first);
                }
            }
        }
        let previous = if reset { current_joints } else { previous_joints };
        debug_assert_eq!(current_joints.len(), previous.len());
        dst.extend(
            current_joints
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
/// Folds what a piece casts its shadow with into one number, a word at a time.
/// Thousands of pieces do that every frame, and nothing outside chooses the
/// words, so it needs no protection against made-up collisions.
#[derive(Default)]
pub(crate) struct Fold(u64);
impl Fold {
    /// Go on from what another one has folded.
    pub fn after(stamp: u64) -> Self {
        Self(stamp)
    }
}
impl Hasher for Fold {
    fn write(&mut self, bytes: &[u8]) {
        let mut words = bytes.chunks_exact(8);
        for word in &mut words {
            self.write_u64(u64::from_le_bytes(word.try_into().unwrap()));
        }
        let rest = words.remainder();
        if !rest.is_empty() {
            let mut last = [0; 8];
            last[..rest.len()].copy_from_slice(rest);
            self.write_u64(u64::from_le_bytes(last));
        }
    }
    fn write_u8(&mut self, v: u8) {
        self.write_u64(u64::from(v));
    }
    fn write_u32(&mut self, v: u32) {
        self.write_u64(u64::from(v));
    }
    fn write_u64(&mut self, v: u64) {
        let wide = u128::from(self.0 ^ v ^ 0x9e37_79b9_7f4a_7c15) * 0xd6e8_feb8_6659_fd93_u128;
        self.0 = (wide as u64 ^ (wide >> 64) as u64).rotate_left(23);
    }
    fn write_i64(&mut self, v: i64) {
        self.write_u64(v as u64);
    }
    fn finish(&self) -> u64 {
        self.0
    }
}
/// One number for all matrices of a skin. A crowd has tens of thousands in a frame. So each
/// column has a lane of its own, and none waits for another.
fn matrices(joints: &[Mat4]) -> u64 {
    let mut lanes = [1u64, 2, 3, 4].map(|k| k.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    for joint in joints {
        let columns: [[u64; 2]; 4] = bytemuck::cast(*joint);
        for (lane, column) in lanes.iter_mut().zip(columns) {
            for word in column {
                *lane = (*lane ^ word).wrapping_mul(0xff51_afd7_ed55_8ccd);
                *lane ^= *lane >> 32;
            }
        }
    }
    let mut all = Fold::default();
    lanes.into_iter().for_each(|lane| all.write_u64(lane));
    all.finish()
}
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
            *stamp = matrices(joints);
        }
        *stamp
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_hashmap_deduplicates_beyond_64_distinct_clock_pairs() {
        let rig = Rig {
            nodes: vec![Node::default()],
            skins: vec![Skin {
                joints: vec![0],
                inverse: vec![Mat4::IDENTITY.to_cols_array()],
            }],
            clips: vec![Clip {
                name: "walk".into(),
                length: 20.0,
                channels: vec![],
            }],
            ..Default::default()
        };
        let mut remaining = 1024usize;
        let mut samples = Samples::new(&rig, 128, &mut remaining);
        let mut pose = Pose::default();
        let times: Vec<ClipTime> = (0..10)
            .map(|i| {
                let pb = Playback {
                    clip: Some(0),
                    seconds: i as f32,
                    speed: 1.0,
                    looping: true,
                    animation: None,
                    model: Mat4::IDENTITY,
                };
                let (_, key, _) = samples.clips.sample(
                    &rig,
                    &[],
                    pb,
                    &mut pose,
                    world::visual::joints::Blend::default(),
                );
                key.expect("expected ClipTime from ClipSamples")
            })
            .collect();

        let cur = [Mat4::IDENTITY];
        let prev = [Mat4::IDENTITY];
        let mut dst = Vec::new();
        let mut stats = Stats::default();
        let mut first_offsets = Vec::new();
        for &prev_t in &times {
            for &cur_t in &times {
                let off = samples.upload(
                    [Some(cur_t), Some(prev_t)],
                    &cur,
                    &prev,
                    false,
                    &mut dst,
                    &mut stats,
                );
                first_offsets.push(off);
            }
        }
        assert_eq!(dst.len(), 100);
        assert_eq!(stats.shared_palettes, 0);

        let mut idx = 0usize;
        for &prev_t in &times {
            for &cur_t in &times {
                let off = samples.upload(
                    [Some(cur_t), Some(prev_t)],
                    &cur,
                    &prev,
                    false,
                    &mut dst,
                    &mut stats,
                );
                assert_eq!(off, first_offsets[idx], "pair {idx} must reuse cached palette offset");
                idx += 1;
            }
        }
        assert_eq!(dst.len(), 100);
        assert_eq!(stats.shared_palettes, 100);
    }
}
