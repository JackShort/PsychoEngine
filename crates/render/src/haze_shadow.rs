//! Soft shadows of see-through pieces.
//!
//! A shadow map holds one depth per texel, so smoke can only enter it as grain, drawn again for
//! every cascade and filtered back into grey. A `shadowOnly` piece with a translucent material
//! goes into a map of its own instead: one square turned to the sun that gathers how much light
//! its layers take, their mean depth and how far they spread around it. One bilinear tap then
//! tells every place how much of the smoke lies between it and the sun, so a plume shades the
//! ground, what stands in it and its own far side, and not what is above.
//!
//! The map shares a texture with the shadow of the clouds, which the same programs read at the
//! same place. It exists from the first such piece on.
use glam::{Vec3, Vec4, vec4};
use wgpu::{self as w, Device, TextureUsages as T};

use crate::cascades::{self, Frustum};
use crate::gpu::{HDR, Image};
use crate::lighting::Frame;

/// Widths of the square in metres. The first that holds what the camera looks at is taken.
const WIDTHS: [f32; 5] = [96., 192., 384., 768., 1536.];
/// Depths are kept in this many metres, so that their squares fit half floats.
const UNIT: f32 = 64.;
/// Metres over which even a flat card counts as a cloud.
const SOFT: f32 = 0.75;

/// Where the map stands this frame.
#[derive(Clone, Copy)]
pub(crate) struct View {
    rows: [Vec4; 3],
    pub frustum: Frustum,
    pub width: f32,
}
impl View {
    /// Around `center`, for an eye `far` metres from what it looks at.
    pub fn new(center: Vec3, sun: Vec3, far: f32, side: u32) -> Self {
        let wanted = far * 2.5;
        let width = WIDTHS.into_iter().find(|&w| w >= wanted).unwrap_or(WIDTHS[WIDTHS.len() - 1]);
        let reach = cascades::reach(width);
        let clip = cascades::matrix(center, sun, width, side, reach);
        let [x, y, z] = [0, 1, 2].map(|i| clip.row(i));
        // From clip space to the share of the square, and to metres behind its centre.
        let metres = z.truncate().length().recip();
        let depth = z.truncate() * metres;
        Self {
            rows: [x * 0.5 + vec4(0., 0., 0., 0.5), y * -0.5 + vec4(0., 0., 0., 0.5), depth.extend(-depth.dot(center)) / UNIT],
            frustum: Frustum::from_clip(clip),
            width,
        }
    }
}

/// The map, left of the clouds in their common texture.
pub(crate) struct HazeShadow {
    pub side: u32,
    pub view: Option<View>,
    atlas: Option<Image>,
    /// Texels along an edge of the clouds' own map.
    clouds: u32,
}
impl HazeShadow {
    pub fn new(compact: bool) -> Self {
        Self { side: if compact { 512 } else { 1024 }, view: None, atlas: None, clouds: 0 }
    }
    /// What the programs that read the clouds' shadow bind, once there is smoke.
    pub fn image(&self) -> Option<&Image> {
        self.atlas.as_ref()
    }
    pub fn bytes(&self) -> usize {
        self.atlas.as_ref().map_or(0, |a| a.bytes)
    }
    /// Tell the frame where to look. Returns whether the texture is new and must be bound.
    pub fn prepare(&mut self, d: &Device, f: &mut Frame, drawn: bool, clouds: u32) -> bool {
        let view = self.view.filter(|_| drawn);
        let new = view.is_some() && (self.atlas.is_none() || self.clouds != clouds);
        if new {
            let height = self.side.max(clouds);
            self.atlas = Some(Image::with_usage(d, "soft shadow", self.side + clouds, height, HDR, T::COPY_DST));
            self.clouds = clouds;
        }
        [f.haze_u, f.haze_v, f.haze_z] = view.map_or([Vec4::ZERO; 3], |v| v.rows);
        f.haze_ctrl = if self.atlas.is_some() {
            vec4(view.is_some() as u32 as f32, self.side as f32, self.clouds as f32, SOFT / UNIT)
        } else {
            Vec4::ZERO
        };
        new
    }
    /// Start the pass that gathers the layers.
    pub fn begin<'e>(&self, e: &'e mut w::CommandEncoder) -> Option<w::RenderPass<'e>> {
        let atlas = self.atlas.as_ref()?;
        let mut pass = e.begin_render_pass(&w::RenderPassDescriptor {
            label: Some("soft shadows"),
            color_attachments: &[Some(w::RenderPassColorAttachment {
                view: &atlas.view,
                depth_slice: None,
                resolve_target: None,
                ops: w::Operations { load: w::LoadOp::Clear(w::Color::TRANSPARENT), store: w::StoreOp::Store },
            })],
            ..Default::default()
        });
        let side = self.side as f32;
        pass.set_viewport(0., 0., side, side, 0., 1.);
        pass.set_scissor_rect(0, 0, self.side, self.side);
        Some(pass)
    }
    /// Put this frame's shadow of the clouds next to it.
    pub fn take_clouds(&self, e: &mut w::CommandEncoder, clouds: &Image) {
        let Some(atlas) = self.atlas.as_ref().filter(|_| clouds.width == self.clouds) else { return };
        let mut to = atlas.texture.as_image_copy();
        to.origin.x = self.side;
        e.copy_texture_to_texture(clouds.texture.as_image_copy(), to, w::Extent3d { width: clouds.width, height: clouds.height, depth_or_array_layers: 1 });
    }
}
