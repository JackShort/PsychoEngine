//! ACT1 animation frames are shared between the host, the player and the asset cooker.
use super::*;
use bytemuck::{Pod, Zeroable};
pub const LEVELS: usize = 3;
pub const PALETTE: usize = 32;
#[derive(Clone, Copy, Default, Debug, Pod, Zeroable)]
#[repr(C)]
pub struct Key {
    pub rotation: [f32; 4],
    pub translation: [f32; 3],
}
impl Key {
    pub fn new(m: Mat4) -> Self {
        let (_, q, t) = m.to_scale_rotation_translation();
        Self {
            rotation: q.normalize().to_array(),
            translation: t.to_array(),
        }
    }
    pub fn mix(self, next: Self, f: f32) -> Self {
        let q = Quat::from_array(self.rotation).lerp(Quat::from_array(next.rotation), f);
        let t = Vec3::from_array(self.translation).lerp(Vec3::from_array(next.translation), f);
        Self {
            rotation: q.to_array(),
            translation: t.to_array(),
        }
    }
    pub fn matrix(self) -> Mat4 {
        Mat4::from_rotation_translation(
            Quat::from_array(self.rotation),
            Vec3::from_array(self.translation),
        )
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipInfo {
    pub name: String,
    pub length: f32,
    pub samples: usize,
    pub stride: f32,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Info {
    pub kind: String,
    pub names: Vec<String>,
    pub rest: Vec<[f32; 3]>,
    pub clips: Vec<ClipInfo>,
    pub vertices: [usize; LEVELS],
    pub indices: [usize; LEVELS],
}
#[derive(Clone)]
pub struct Animation {
    pub info: Info,
    pub clips: Vec<Vec<Key>>,
}
/// One filter footprint shared by every joint sampled at a clip phase.
#[derive(Clone, Copy)]
pub(super) struct Frames<'a> {
    first: &'a [Key],
    next: &'a [Key],
    weight: f32,
}
impl Frames<'_> {
    #[inline]
    pub(super) fn sample(self, index: usize) -> Key {
        self.first[index].mix(self.next[index], self.weight)
    }
}
impl Animation {
    pub(super) fn frames(&self, clip: usize, t: f32) -> Frames<'_> {
        let info = &self.info.clips[clip];
        let phase = t.rem_euclid(1.) * info.samples as f32;
        let j = phase.floor() as usize % info.samples;
        let stride = self.info.names.len();
        let frame = |n: usize| &self.clips[clip][n * stride..(n + 1) * stride];
        Frames {
            first: frame(j),
            next: frame((j + 1) % info.samples),
            weight: phase.fract(),
        }
    }
    pub fn sample(&self, clip: usize, t: f32, joint: usize) -> Key {
        self.frames(clip, t).sample(joint)
    }
    pub fn rest(&self, i: usize) -> Vec3 {
        Vec3::from_array(self.info.rest[i])
    }
}
