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
/// Air as near as this counts wherever the camera looks, in metres.
const NEARBY: f32 = 320.;
/// A distance rounded down to one of `parts` steps between powers of two, or up if `parts` is
/// negative. Never finer than a metre.
fn coarser(d: f32, parts: f32) -> f32 {
    let step = (d.max(1.).log2().floor().exp2() / parts.abs()).max(1.);
    if parts < 0. { (d / step).ceil() * step } else { (d / step).floor() * step }
}
/// The second group of `inject_medium`: with an image of nothing, and with the farthest depth of
/// every 64 by 64 pixels.
pub fn bind_behind(d: &Device, p: &ComputePipeline, wide: &w::TextureView) -> [BindGroup; 2] {
    let none = Image::new(d, "nothing in front of the air", 1, 1, w::TextureFormat::R32Float);
    [&none.view, wide].map(|v| {
        d.create_bind_group(&w::BindGroupDescriptor {
            label: Some("what hides the air"),
            layout: &p.get_bind_group_layout(1),
            entries: &[tex(0, v)],
        })
    })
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
        let near = if f.settings[0] != 0 { 96f32 } else { 144f32 };
        let mut span = (f32::MAX, 0f32);
        if has_fog_shafts {
            // Shafts show where the sun's maps lie, which is about the point the camera looks at,
            // and around lamps.
            let ahead = f.eye.truncate().distance(f.view.truncate()) - near;
            let start = if f.air_reach.w < near { 0. } else { ahead.max(0.) };
            span = (start, near + ahead.clamp(0., near * 0.5) + (ahead - near * 0.5).max(0.));
        }
        let planes = crate::lighting::frustum_planes(f.clip);
        for cell in &f.air[..f.air_counts[0] as usize] {
            let (center, radii) = (cell.center.truncate(), cell.radius.truncate());
            let away = (f.eye.truncate() - center).abs();
            let from = (away - radii).max(Vec3::ZERO).length();
            // A bank far off counts only while the camera sees it, so that it takes nothing from
            // the others.
            let seen = || planes.is_none_or(|p| p.iter().all(|p| p.truncate().dot(center) + p.w >= -p.truncate().abs().dot(radii)));
            if from < NEARBY || seen() {
                span = (span.0.min(from), span.1.max(away.length() + radii.max_element()));
            }
        }
        if span.1 <= 0. {
            return;
        }
        // In steps, because a grid that changes blurs its history.
        let start = coarser(span.0, 8.).min(16384.);
        f.air_reach.x = start;
        f.air_counts[2] = coarser(span.1.min(f.clip_planes.y.max(NEARBY)), -16.).clamp(start + 8., 32768.) as u32;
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
                "startMeters":f.air_reach.x,"reachMeters":f.air_counts[2],"sources":f.air_counts[1],"timing":timing})
    }
}
