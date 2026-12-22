//! Temporal view-aligned 3D froxel grid for volumetric fog, sun shafts and
//! local-light scattering, stored in logarithmic distance.
//! Two-stage compute: (1) inject_medium evaluates density, sun CSM shadows,
//! local lamps and temporal reprojection into double-buffered scatter grids;
//! (2) integrate_medium accumulates front-to-back radiance & transmittance.
use super::*;
pub(super) struct Grid {
    pub scatter: [w::TextureView; 2],
    pub view: w::TextureView,
    pub size: [u32; 3],
    pub bytes: usize,
}
impl Grid {
    /// `size` is the tier's froxel grid: width, height and depth slices.
    pub fn new(d: &Device, _project: &world::Project, size: [u32; 3]) -> Self {
        let [width, height, depth] = size;
        let make = |label: &'static str| {
            d.create_texture(&w::TextureDescriptor {
                label: Some(label),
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
                texture_binding_view_dimension: None,
            })
            .create_view(&Default::default())
        };
        let scatter = [make("froxel scatter A"), make("froxel scatter B")];
        let view = make("local volumetric lighting");
        Self {
            scatter,
            view,
            size: [width, height, depth],
            bytes: (width * height * depth * 8 * 3) as usize,
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn bind_inject(
        &self,
        d: &Device,
        p: &ComputePipeline,
        u: &Buffer,
        t: &Transport,
        shadow: &crate::sun_pair::SunPair,
        local: &local_shadow::Atlas,
        cloud_shadow: &w::TextureView,
        filter: &w::Sampler,
        sampler: &w::Sampler,
        repeat: &w::Sampler,
    ) -> [BindGroup; 2] {
        std::array::from_fn(|i| {
            group(
                d,
                p,
                &[
                    buf(0, u),
                    sample(4, sampler),
                    tex(8, &shadow.view),
                    buf(13, &t.acceleration),
                    sample(23, repeat),
                    buf(28, &t.lights),
                    buf(29, &t.cluster_words),
                    tex(30, &self.scatter[i]),
                    tex(32, &self.scatter[1 - i]),
                    tex(33, &local.image.view),
                    buf(44, &local.book),
                    tex(45, &local.profiles.view),
                    buf(46, &local.tables),
                    tex(47, cloud_shadow),
                    sample(34, filter),
                ],
            )
        })
    }
    pub fn bind_integrate(&self, d: &Device, p: &ComputePipeline, u: &Buffer) -> [BindGroup; 2] {
        std::array::from_fn(|i| {
            group(
                d,
                p,
                &[
                    buf(0, u),
                    tex(30, &self.view),
                    tex(32, &self.scatter[i]),
                ],
            )
        })
    }
    pub fn setup(&self, f: &mut Frame) {
        if f.aux.x < 0. || f.settings[2] != 0 || self.size[2] < 2 {
            return;
        }
        let has_volumes = f.air_counts[0] > 0;
        let haze = ((f.aerial.w + 0.5 * f.aerial.x) * 510.).clamp(0., 1.);
        let has_fog_shafts = haze > 0.01 && (f.sun.w > 0.01 || f.counts[2] > 0);
        if !has_volumes && !has_fog_shafts {
            return;
        }
        let mut extent = if has_fog_shafts {
            if f.settings[0] != 0 { 96f32 } else { 144f32 }
        } else {
            0f32
        };
        for cell in &f.air[..f.air_counts[0] as usize] {
            extent = extent.max(
                cell.center.truncate().distance(f.eye.truncate())
                    + cell.radius.truncate().max_element(),
            );
        }
        f.air_counts[2] = extent.clamp(8., 320.).ceil() as u32;
        f.air_counts[3] = 1;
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
        json!({"dimensions":self.size,"bytes":self.bytes,"active":active,"temporal":true,
                "reachMeters":f.air_counts[2],"sources":f.air_counts[1],"timing":timing})
    }
}
