//! Phase 3 decoupled thin G-buffer (`2 × Rgba32Uint` = 32 B/sample) targets
//! for deferred opaque and masked programmable custom Master Materials.
//!
//! Targets are allocated lazily on first frame with deferred custom draws
//! (0 bytes VRAM otherwise) and are never aliased with `visbuffer::VisTargets`,
//! so Visibility Buffer SW-rasterized clusters and deferred custom materials
//! coexist cleanly inside `Pass::Forward`.

use wgpu as w;

/// Exact 32 B/sample (`2 × 16 B`) thin G-buffer attachment layout staying
/// strictly inside WebGPU's portable 32-byte color-target sample budget.
pub const CUSTOM_GBUF_FORMATS: [w::TextureFormat; 2] = [
    w::TextureFormat::Rgba32Uint,
    w::TextureFormat::Rgba32Uint,
];

/// Where layers that lie on surfaces gather: colour, normal, and roughness with
/// metal and wetness, all in one array texture, then emitted light.
pub const LAYER_FORMATS: [w::TextureFormat; 4] = [
    w::TextureFormat::Rgba8UnormSrgb,
    w::TextureFormat::Rgba8Unorm,
    w::TextureFormat::Rgba8Unorm,
    w::TextureFormat::Rgba16Float,
];
/// What a pixel of them takes.
const LAYER_BYTES: usize = 20;

/// The gathered layers of a view. `custom_resolve` lays them over the surface
/// below before it is lit.
pub struct SurfaceLayers {
    attached: [w::TextureView; 4],
    pub view: w::TextureView,
    pub glow: w::TextureView,
    pub bytes: usize,
}
impl SurfaceLayers {
    /// One texel by one stands in for a view that has no layers. The shader
    /// tells it by its size.
    pub fn new(d: &w::Device, width: u32, height: u32) -> Self {
        let make = |label, layers, format, view_formats: &[w::TextureFormat]| {
            d.create_texture(&w::TextureDescriptor {
                label: Some(label),
                size: w::Extent3d { width, height, depth_or_array_layers: layers },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format,
                usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::TEXTURE_BINDING,
                view_formats,
                texture_binding_view_dimension: None,
            })
        };
        let told = make("surface layers", 3, LAYER_FORMATS[1], &LAYER_FORMATS[..1]);
        let glow = make("glow of surface layers", 1, LAYER_FORMATS[3], &[]);
        let one = |k: usize| {
            told.create_view(&w::TextureViewDescriptor {
                format: Some(LAYER_FORMATS[k]),
                dimension: Some(w::TextureViewDimension::D2),
                base_array_layer: k as u32,
                array_layer_count: Some(1),
                ..Default::default()
            })
        };
        Self {
            attached: [one(0), one(1), one(2), glow.create_view(&Default::default())],
            view: told.create_view(&w::TextureViewDescriptor { dimension: Some(w::TextureViewDimension::D2Array), ..Default::default() }),
            glow: glow.create_view(&Default::default()),
            bytes: width as usize * height as usize * LAYER_BYTES,
        }
    }
    pub fn color_attachments(&self) -> [Option<w::RenderPassColorAttachment<'_>>; 4] {
        // Nothing gathered yet: all of the surface shows through.
        self.attached.each_ref().map(|view| {
            Some(w::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: w::Operations { load: w::LoadOp::Clear(w::Color { r: 0., g: 0., b: 0., a: 1. }), store: w::StoreOp::Store },
            })
        })
    }
}

/// Per-view (or per-RTT-slot) lazy thin G-buffer textures and per-probe-parity
/// `custom_resolve` bind groups.
pub struct CustomGbufTargets {
    pub size: (u32, u32),
    #[allow(dead_code)]
    pub gbuf0: w::Texture,
    #[allow(dead_code)]
    pub gbuf1: w::Texture,
    pub gbuf0_view: w::TextureView,
    pub gbuf1_view: w::TextureView,
    /// Of the two images above. `memory` also counts the layers.
    pub bytes: usize,
    /// Whether layers gather here, and where.
    pub layered: bool,
    pub layers: SurfaceLayers,
    pub resolve_groups: Vec<w::BindGroup>,
    pub vm_resolve_groups: Vec<w::BindGroup>,
}

impl CustomGbufTargets {
    fn create_layer(d: &w::Device, label: &'static str, width: u32, height: u32) -> (w::Texture, w::TextureView) {
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some(label),
            size: w::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: w::TextureFormat::Rgba32Uint,
            usage: w::TextureUsages::RENDER_ATTACHMENT
                | w::TextureUsages::TEXTURE_BINDING
                | if cfg!(test) {
                    w::TextureUsages::COPY_SRC
                } else {
                    w::TextureUsages::empty()
                },
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        (texture, view)
    }

    pub fn new(
        d: &w::Device,
        width: u32,
        height: u32,
        layered: bool,
        make_resolve: impl FnOnce(&w::TextureView, &w::TextureView, &SurfaceLayers) -> Vec<w::BindGroup>,
        make_vm_resolve: impl FnOnce(&w::TextureView, &w::TextureView, &SurfaceLayers) -> Vec<w::BindGroup>,
    ) -> Self {
        let (gbuf0, gbuf0_view) = Self::create_layer(d, "custom material gbuf0", width, height);
        let (gbuf1, gbuf1_view) = Self::create_layer(d, "custom material gbuf1", width, height);
        let extent = if layered { (width, height) } else { (1, 1) };
        let layers = SurfaceLayers::new(d, extent.0, extent.1);
        let resolve_groups = make_resolve(&gbuf0_view, &gbuf1_view, &layers);
        let vm_resolve_groups = make_vm_resolve(&gbuf0_view, &gbuf1_view, &layers);
        let bytes = (width as usize).saturating_mul(height as usize).saturating_mul(32);
        Self {
            size: (width, height),
            gbuf0,
            gbuf1,
            gbuf0_view,
            gbuf1_view,
            bytes,
            layered,
            layers,
            resolve_groups,
            vm_resolve_groups,
        }
    }

    /// Whether these serve a view of this size, with layers if it has any.
    /// Once made, layers stay: a view that has none for a while clears them.
    pub fn serves(&self, size: (u32, u32), layered: bool) -> bool {
        self.size == size && (self.layered || !layered)
    }
    pub fn memory(&self) -> usize {
        self.bytes + if self.layered { self.layers.bytes } else { 0 }
    }

    pub fn rebuild_resolve_groups(
        &mut self,
        make_resolve: impl FnOnce(&w::TextureView, &w::TextureView, &SurfaceLayers) -> Vec<w::BindGroup>,
        make_vm_resolve: impl FnOnce(&w::TextureView, &w::TextureView, &SurfaceLayers) -> Vec<w::BindGroup>,
    ) {
        self.resolve_groups = make_resolve(&self.gbuf0_view, &self.gbuf1_view, &self.layers);
        self.vm_resolve_groups = make_vm_resolve(&self.gbuf0_view, &self.gbuf1_view, &self.layers);
    }

    pub fn rebuild_vm_resolve_groups(
        &mut self,
        make_vm_resolve: impl FnOnce(&w::TextureView, &w::TextureView, &SurfaceLayers) -> Vec<w::BindGroup>,
    ) {
        self.vm_resolve_groups = make_vm_resolve(&self.gbuf0_view, &self.gbuf1_view, &self.layers);
    }

    /// With `go_on` over what they hold.
    pub fn color_attachments(&self, go_on: bool) -> [Option<w::RenderPassColorAttachment<'_>>; 2] {
        let load = if go_on { w::LoadOp::Load } else { w::LoadOp::Clear(w::Color::TRANSPARENT) };
        let own = |view| {
            Some(w::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: w::Operations { load, store: w::StoreOp::Store },
            })
        };
        [own(&self.gbuf0_view), own(&self.gbuf1_view)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_gbuf_formats_fit_exact_32_byte_portable_sample_budget() {
        let cost = crate::render::opaque::format_cost(&CUSTOM_GBUF_FORMATS);
        assert_eq!(cost, 32, "2 x Rgba32Uint must cost exactly 32 B/sample");
        assert!(cost <= crate::render::opaque::SAMPLE_BYTES);
        assert!(crate::render::opaque::format_cost(&LAYER_FORMATS) <= crate::render::opaque::SAMPLE_BYTES);
    }
}
