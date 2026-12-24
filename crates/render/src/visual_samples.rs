//! Share object-space samples, then share a GPU palette only when both
//! clocks match. Each actor still owns its world motion and visibility.
use super::*;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};

#[derive(Clone, Copy, PartialEq, Eq)]
struct PaletteKey {
    current: ClipTime,
    previous: ClipTime,
}
impl Hash for PaletteKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        struct HashWriter<'a, H: Hasher>(&'a mut H);
        impl<H: Hasher> std::fmt::Write for HashWriter<'_, H> {
            fn write_str(&mut self, s: &str) -> std::fmt::Result {
                self.0.write(s.as_bytes());
                Ok(())
            }
        }
        use std::fmt::Write;
        let _ = write!(HashWriter(state), "{:?}|{:?}", self.current, self.previous);
    }
}

#[derive(Default)]
pub(super) struct Samples {
    pub(super) clips: ClipSamples,
    palettes: HashMap<PaletteKey, usize>,
}
impl Samples {
    pub(super) fn new(rig: &Rig, count: usize, remaining: &mut usize) -> Self {
        Self {
            clips: ClipSamples::for_model(rig, count, remaining),
            palettes: HashMap::new(),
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
        self.upload_slice(
            &mut part.clock,
            &part.pose.joints,
            &part.previous_joints,
            key,
            reset,
            dst,
            stats,
        )
    }
    #[allow(clippy::too_many_arguments)]
    fn upload_slice(
        &mut self,
        clock: &mut Option<ClipTime>,
        current_joints: &[Mat4],
        previous_joints: &[Mat4],
        key: Option<ClipTime>,
        reset: bool,
        dst: &mut Vec<Joint>,
        stats: &mut Stats,
    ) -> usize {
        let last = if reset { key } else { *clock };
        *clock = key;
        let first = dst.len();
        if current_joints.is_empty() {
            return first;
        }
        stats.logical_joints += current_joints.len();
        if let (Some(current), Some(previous)) = (key, last) {
            let pair = PaletteKey { current, previous };
            if let Some(&offset) = self.palettes.get(&pair) {
                stats.shared_palettes += 1;
                return offset;
            }
            self.palettes.insert(pair, first);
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
pub(super) struct Fold(u64);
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
            let mut hash = Fold::default();
            hash.write(bytemuck::cast_slice(joints));
            *stamp = hash.finish();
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
                let mut clock = Some(prev_t);
                let off = samples.upload_slice(
                    &mut clock,
                    &cur,
                    &prev,
                    Some(cur_t),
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
                let mut clock = Some(prev_t);
                let off = samples.upload_slice(
                    &mut clock,
                    &cur,
                    &prev,
                    Some(cur_t),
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
