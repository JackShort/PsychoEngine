//! View-aligned grid of accumulated radiance and transmittance, stored in
//! logarithmic distance. All projections use the jittered frame matrices.
use super::*;
pub(super) struct Grid {
    pub view: w::TextureView,
    pub size: [u32; 3],
    pub bytes: usize,
}
impl Grid {
    pub fn new(d: &Device, project: &world::Project, compact: bool) -> Self {
        let volumes = project
            .game
            .environment
            .atmosphere
            .as_ref()
            .is_some_and(|a| !a.volumes.is_empty());
        let [width, height, depth] = if !volumes {
            [1, 1, 1]
        } else if compact {
            [72, 40, 32]
        } else {
            [120, 72, 48]
        };
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some("local volumetric lighting"),
            size: w::Extent3d {
                width,
                height,
                depth_or_array_layers: depth,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D3,
            format: HDR,
            usage: w::TextureUsages::STORAGE_BINDING | w::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
            texture_binding_view_dimension:None,
        });
        Self {
            view: texture.create_view(&Default::default()),
            size: [width, height, depth],
            bytes: (width * height * depth * 8) as usize,
        }
    }
    pub fn bind(&self, d: &Device, p: &ComputePipeline, u: &Buffer, t: &Transport,local:&local_shadow::Atlas,filter:&w::Sampler) -> BindGroup {
        group(
            d,
            p,
            &[
                buf(0, u),
                buf(13, &t.acceleration),
                buf(28, &t.lights),
                buf(29, &t.cluster_words),
                tex(30, &self.view),
                tex(33,&local.image.view),
                sample(34,filter),
            ],
        )
    }
    pub fn setup(&self, f: &mut Frame) {
        if f.air_counts[0] == 0
            || f.air_counts[1] == 0
            || f.aux.x < 0.
            || f.settings[2] != 0
            || self.size[2] < 2
        {
            return;
        }
        let mut extent = 0f32;
        for cell in &f.air[..f.air_counts[0] as usize] {
            extent = extent.max(
                cell.center.truncate().distance(f.eye.truncate())
                    + cell.radius.truncate().max_element(),
            );
        }
        f.air_counts[2] = extent.ceil() as u32;
        f.air_counts[3] = 1
    }
    pub fn report(&self, f: &Frame, timer: Option<&crate::timing::Timer>) -> Value {
        let active = f.air_counts[3] != 0;
        let timing = if let Some((frame, ms)) =
            timer.filter(|_| active).and_then(|c| c.extension(5))
        {
            json!({"frame":frame,"gpuMs":ms,"source":"timestamp-query"})
        } else {
            json!({"gpuMs":null,"reason":if active{"No completed device timestamp or below resolution"}else{"No lighting grid dispatched"}})
        };
        json!({"dimensions":self.size,"bytes":self.bytes,"active":active,"reachMeters":f.air_counts[2],
                "sources":f.air_counts[1],"timing":timing})
    }
}
