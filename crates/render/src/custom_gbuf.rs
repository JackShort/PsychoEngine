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
    pub bytes: usize,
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
        make_resolve: impl FnOnce(&w::TextureView, &w::TextureView) -> Vec<w::BindGroup>,
        make_vm_resolve: impl FnOnce(&w::TextureView, &w::TextureView) -> Vec<w::BindGroup>,
    ) -> Self {
        let (gbuf0, gbuf0_view) = Self::create_layer(d, "custom material gbuf0", width, height);
        let (gbuf1, gbuf1_view) = Self::create_layer(d, "custom material gbuf1", width, height);
        let resolve_groups = make_resolve(&gbuf0_view, &gbuf1_view);
        let vm_resolve_groups = make_vm_resolve(&gbuf0_view, &gbuf1_view);
        let bytes = (width as usize).saturating_mul(height as usize).saturating_mul(32);
        Self {
            size: (width, height),
            gbuf0,
            gbuf1,
            gbuf0_view,
            gbuf1_view,
            bytes,
            resolve_groups,
            vm_resolve_groups,
        }
    }

    pub fn rebuild_resolve_groups(
        &mut self,
        make_resolve: impl FnOnce(&w::TextureView, &w::TextureView) -> Vec<w::BindGroup>,
        make_vm_resolve: impl FnOnce(&w::TextureView, &w::TextureView) -> Vec<w::BindGroup>,
    ) {
        self.resolve_groups = make_resolve(&self.gbuf0_view, &self.gbuf1_view);
        self.vm_resolve_groups = make_vm_resolve(&self.gbuf0_view, &self.gbuf1_view);
    }

    pub fn rebuild_vm_resolve_groups(
        &mut self,
        make_vm_resolve: impl FnOnce(&w::TextureView, &w::TextureView) -> Vec<w::BindGroup>,
    ) {
        self.vm_resolve_groups = make_vm_resolve(&self.gbuf0_view, &self.gbuf1_view);
    }

    pub fn color_attachments(&self) -> [Option<w::RenderPassColorAttachment<'_>>; 2] {
        let clear = |view| {
            Some(w::RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: w::Operations {
                    load: w::LoadOp::Clear(w::Color::TRANSPARENT),
                    store: w::StoreOp::Store,
                },
            })
        };
        [clear(&self.gbuf0_view), clear(&self.gbuf1_view)]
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
    }
}
