//! The near and far sun cascades: two layers of one depth texture. Every
//! pass that shades the sun binds the pair as one array (binding 39 in the
//! forward and probe passes, 8 in image formation) where it bound two maps.
//! The cascade draws and plugin passes still see each layer as an image of
//! its own: `pair[0]` is the near cascade and `pair[1]` the far one.
use crate::gpu::{DEPTH, Image};
use wgpu as w;

#[derive(Clone)]
struct StaticLayer {
    texture: w::Texture,
    view: w::TextureView,
    bytes: usize,
}

#[derive(Clone)]
pub struct SunPair {
    layers: [Image; 2],
    /// Lazily allocated static depth backup per layer, created only when a
    /// stationary cascade overlays dynamic casters over cached static depth.
    static_cache: [Option<StaticLayer>; 2],
    /// Both layers, as the shaders read them.
    pub view: w::TextureView,
}
impl SunPair {
    pub fn new(d: &w::Device, side: u32) -> Self {
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some("sun cascades"),
            size: w::Extent3d { width: side, height: side, depth_or_array_layers: 2 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: DEPTH,
            usage: w::TextureUsages::TEXTURE_BINDING
                | w::TextureUsages::RENDER_ATTACHMENT
                | w::TextureUsages::COPY_SRC
                | w::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&w::TextureViewDescriptor { dimension: Some(w::TextureViewDimension::D2Array), ..Default::default() });
        let layer = |name: &'static str, layer: u32| Image {
            view: texture.create_view(&w::TextureViewDescriptor {
                label: Some(name),
                dimension: Some(w::TextureViewDimension::D2),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            }),
            texture: texture.clone(),
            bytes: (side * side * 4) as usize,
            name,
            width: side,
            height: side,
        };
        Self { layers: [layer("near sun", 0), layer("far sun", 1)], static_cache: [None, None], view }
    }
    pub fn ensure_static(&mut self, d: &w::Device, level: usize) {
        if self.static_cache[level].is_some() {
            return;
        }
        let side = self.layers[level].width;
        let label = if level == 0 { "near sun static cache" } else { "far sun static cache" };
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some(label),
            size: w::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D2,
            format: DEPTH,
            usage: w::TextureUsages::RENDER_ATTACHMENT | w::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = texture.create_view(&Default::default());
        self.static_cache[level] = Some(StaticLayer { texture, view, bytes: (side * side * 4) as usize });
    }
    pub fn static_view(&self, level: usize) -> Option<&w::TextureView> {
        self.static_cache[level].as_ref().map(|s| &s.view)
    }
    pub fn copy_static_to_live(&self, e: &mut w::CommandEncoder, level: usize) {
        let Some(src) = &self.static_cache[level] else { return };
        let side = self.layers[level].width;
        e.copy_texture_to_texture(
            w::TexelCopyTextureInfo {
                texture: &src.texture,
                mip_level: 0,
                origin: w::Origin3d::ZERO,
                aspect: w::TextureAspect::All,
            },
            w::TexelCopyTextureInfo {
                texture: &self.layers[level].texture,
                mip_level: 0,
                origin: w::Origin3d { x: 0, y: 0, z: level as u32 },
                aspect: w::TextureAspect::All,
            },
            w::Extent3d { width: side, height: side, depth_or_array_layers: 1 },
        );
    }
    pub fn static_bytes(&self) -> usize {
        self.static_cache.iter().flatten().map(|s| s.bytes).sum()
    }
    pub fn iter(&self) -> std::slice::Iter<'_, Image> {
        self.layers.iter()
    }
}
impl std::ops::Index<usize> for SunPair {
    type Output = Image;
    fn index(&self, i: usize) -> &Image {
        &self.layers[i]
    }
}
