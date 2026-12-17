//! Alias the exact light bins, occluders, shadow images and comparison sampler
//! that the opaque pass just consumed. Only the public metadata is repacked.
use super::*;
use abi::illumination::{FRAME_BYTES, Input, PROXY_VISITS};

#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
#[repr(C)]
struct Metadata {
    near: Mat4,
    far: Mat4,
    pitch: Vec4,
    counts: [u32; 4],
    slots: [[u32; 4]; 16],
    clip: [Mat4; 12],
    shadow_pitch: Vec4,
}
const _: () = assert!(std::mem::size_of::<Metadata>() as u64 == FRAME_BYTES);

pub(super) struct Scene {
    uniform: Buffer,
    counts: [u32; 4],
    pub(super) mapped: bool,
}
impl Scene {
    pub(super) fn new(d: &Device) -> Self {
        Self {
            uniform: empty(
                d,
                "plugin scene lighting",
                B::UNIFORM | B::COPY_DST,
                FRAME_BYTES as usize,
            ),
            counts: [0; 4],
            mapped: false,
        }
    }
    pub(super) fn upload(&mut self, q: &Queue, f: &Frame, r: &Persistent) {
        self.mapped = r.local.plan.entries.iter().any(|v| v.valid);
        self.counts = [f.counts[1], f.counts[2], f.settings[0], 0];
        let data = Metadata {
            near: f.sun_near,
            far: f.sun_far,
            pitch: vec4(f.grade.z, f.grade.w, 0., 0.),
            counts: self.counts,
            slots: f.shadow_slots,
            clip: f.shadow_clip,
            shadow_pitch: f.shadow_pitch,
        };
        q.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&data));
    }
    pub(super) fn report(&self) -> Value {
        json!({"version":1,"bytes":FRAME_BYTES,"localSources":self.counts[1],
               "proxyNodes":self.counts[0],"proxyVisitLimit":PROXY_VISITS,
               "localShadowMaps":self.mapped,"sunFilterTaps":if self.counts[2]==0{4}else{1}})
    }
    pub(super) fn bind<'a>(
        &'a self,
        input: Input,
        index: u32,
        r: &'a Persistent,
        p: &'a Programs,
    ) -> w::BindGroupEntry<'a> {
        match input {
            Input::Frame => buf(index, &self.uniform),
            Input::Filter => sample(index, &p.shadow_filter),
            Input::Near => tex(index, &r.shadow[0].view),
            Input::Far => tex(index, &r.shadow[1].view),
            Input::Sources => buf(index, &r.transport.lights),
            Input::Tiles => buf(index, &r.transport.tiles),
            Input::Occluders => buf(index, &r.transport.acceleration),
            Input::Atlas => tex(index, &r.local.image.view),
        }
    }
}
pub(super) fn entry(input: Input) -> Ty {
    match input {
        Input::Frame | Input::Sources | Input::Tiles => buffer(w::BufferBindingType::Uniform),
        Input::Filter => Ty::Sampler(w::SamplerBindingType::Comparison),
        Input::Near | Input::Far => sampled(w::TextureSampleType::Depth),
        Input::Occluders => buffer(w::BufferBindingType::Storage { read_only: true }),
        Input::Atlas => Ty::Texture {
            sample_type: w::TextureSampleType::Depth,
            view_dimension: w::TextureViewDimension::D2Array,
            multisampled: false,
        },
    }
}
