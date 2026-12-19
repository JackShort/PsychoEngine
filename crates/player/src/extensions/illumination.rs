//! Alias the exact light bins, occluders, shadow images and comparison sampler
//! that the opaque pass just consumed. Only the public metadata is repacked.
use super::*;
use abi::illumination::{ATMOSPHERE_BYTES, FRAME_BYTES, Input, PROXY_VISITS};
use world::climate::field::{Field, Receiver};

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
    air: Option<Buffer>,
    size_mask: [u32; 4],
    counts: [u32; 4],
    pub(super) mapped: bool,
}
impl Scene {
    pub(super) fn new(d: &Device, atmosphere: bool) -> Self {
        Self {
            uniform: empty(
                d,
                "plugin scene lighting",
                B::UNIFORM | B::COPY_DST,
                FRAME_BYTES as usize,
            ),
            air: atmosphere.then(|| {
                empty(
                    d,
                    "plugin atmosphere",
                    B::UNIFORM | B::COPY_DST,
                    ATMOSPHERE_BYTES as usize,
                )
            }),
            size_mask: [0; 4],
            counts: [0; 4],
            mapped: false,
        }
    }
    pub(super) fn has_atmosphere(&self) -> bool {
        self.air.is_some()
    }
    pub(super) fn atmosphere(
        &mut self,
        q: &Queue,
        field: Option<Field<'_>>,
        weather: [f32; 4],
        source: [f32; 4],
    ) {
        let Some(air) = &self.air else { return };
        self.size_mask = field.map_or([0; 4], |grid| {
            let h = grid.header();
            [h.size[0], h.size[1], h.size[2], h.mask]
        });
        let data = Receiver::new(field, weather, source);
        q.write_buffer(air, 0, bytemuck::bytes_of(&data));
    }
    pub(super) fn upload(&mut self, q: &Queue, f: &Frame, r: &Persistent) {
        self.mapped = r.local.plan.legacy.iter().any(Option::is_some);
        // Extensions read the first 64 lamps through the fixed grid.
        let lamps = f.counts[2].min(crate::lighting::clusters::TILE_LAMPS as u32);
        self.counts = [f.counts[1], lamps, f.settings[0], 0];
        let data = Metadata {
            near: f.sun_near,
            far: f.sun_far,
            pitch: vec4(f.grade.z, f.grade.w, f.domain.x, f.domain.y),
            counts: self.counts,
            slots: std::array::from_fn(|i| f.shadow_slots[0][i]),
            clip: f.shadow_clip,
            shadow_pitch: f.shadow_pitch,
        };
        q.write_buffer(&self.uniform, 0, bytemuck::bytes_of(&data));
    }
    pub(super) fn report(&self) -> Value {
        let mut report = json!({"version":1,"bytes":FRAME_BYTES,"localSources":self.counts[1],
               "proxyNodes":self.counts[0],"proxyVisitLimit":PROXY_VISITS,
               "localShadowMaps":self.mapped,"sunFilterTaps":if self.counts[2]==0{4}else{1}});
        if self.has_atmosphere() {
            report["bytes"] = json!(FRAME_BYTES + ATMOSPHERE_BYTES);
            report["atmosphere"] = json!({"version":1,"bytes":ATMOSPHERE_BYTES,"active":self.size_mask[3]!=0,"size":self.size_mask[..3],"mask":self.size_mask[3]});
        }
        report
    }
    pub(super) fn bind<'a>(
        &'a self,
        input: Input,
        index: u32,
        r: &'a Persistent,
        p: &'a Programs,
    ) -> w::BindGroupEntry<'a> {
        match input {
            Input::Atmosphere => buf(
                index,
                self.air.as_ref().expect("declared atmosphere binding"),
            ),
            Input::Frame => buf(index, &self.uniform),
            Input::Filter => sample(index, &p.shadow_filter),
            Input::Near => tex(index, &r.shadow[0].view),
            Input::Far => tex(index, &r.shadow[1].view),
            Input::Sources => buf(index, &r.transport.lights),
            Input::Tiles => buf(index, &r.transport.tiles),
            Input::Occluders => buf(index, &r.transport.acceleration),
            Input::Atlas => tex(index, &r.local.legacy.view),
        }
    }
}
pub(super) fn entry(input: Input) -> Ty {
    match input {
        Input::Atmosphere | Input::Frame | Input::Sources | Input::Tiles => {
            buffer(w::BufferBindingType::Uniform)
        }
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
