//! The near and far sun cascades: two layers of one depth texture. Every
//! pass that shades the sun binds the pair as one array (binding 39 in the
//! forward and probe passes, 8 in image formation) where it bound two maps.
//! The cascade draws and plugin passes still see each layer as an image of
//! its own: `pair[0]` is the near cascade and `pair[1]` the far one.
use crate::gpu::{DEPTH, Image};
use wgpu as w;

#[derive(Clone)]
pub struct SunPair {
    layers: [Image; 2],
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
        Self { layers: [layer("near sun", 0), layer("far sun", 1)], view }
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
