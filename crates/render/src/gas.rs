//! Animated, finite gas volumes. A recipe consumes one resident texture irrespective
//! of instance count. Only the interpolated poses and sampling windows move per view.
use super::*;
use std::collections::BTreeMap;
use world::gas::{Clip, Gas, Info};

type Row = [[f32; 4]; 18];
const DETAIL: u32 = 48;
/// A periodic displacement texture at three scales. The pattern is fixed to
/// the clip coordinates. Changing camera or cropped frame bounds never reseeds it.
fn eddies(d: &Device, q: &Queue) -> w::TextureView {
    let e = DETAIL;
    let mut seed = 0x63b084f1u32;
    let mut sample = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / (u32::MAX as f32) - 0.5
    };
    let mut data = vec![Vec4::ZERO; e.pow(3) as usize];
    for (n, weight) in [(8, 0.87), (18, 0.61), (38, 0.38)] {
        let sites: Vec<Vec4> = (0..n * n * n)
            .map(|_| vec4(sample(), sample(), sample(), sample()))
            .collect();
        let cell = |x, y, z| sites[(x % n + n * (y % n + n * (z % n))) as usize];
        let axes: Vec<_> = (0..e)
            .map(|v| {
                let a = v as f32 * n as f32 / e as f32;
                let t = a.fract();
                (a as u32, t * t * (3. - 2. * t))
            })
            .collect();
        let mut values = data.iter_mut();
        for &(z, c) in &axes {
            for &(y, b) in &axes {
                for &(x, a) in &axes {
                    let line = |y, z| cell(x, y, z).lerp(cell(x + 1, y, z), a);
                    let side = |z| line(y, z).lerp(line(y + 1, z), b);
                    *values.next().unwrap() += side(z).lerp(side(z + 1), c) * weight;
                }
            }
        }
    }
    let bytes: Vec<[u8; 4]> = data
        .iter()
        .map(|v| v.to_array().map(|x| ((x + 0.5) * 255.).round() as u8))
        .collect();
    let size = w::Extent3d {
        width: e,
        height: e,
        depth_or_array_layers: e,
    };
    let texture = d.create_texture(&w::TextureDescriptor {
        label: Some("gas detail"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: w::TextureDimension::D3,
        format: TextureFormat::Rgba8Unorm,
        usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    q.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(&bytes),
        w::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(4 * e),
            rows_per_image: Some(e),
        },
        size,
    );
    texture.create_view(&Default::default())
}

struct Source {
    id: String,
    gas: Gas,
    at: world::Transform,
    animated: bool,
    atlas: usize,
}
#[path = "gas_motion.rs"]
mod gas_motion;

struct Atlas {
    texture: w::TextureView,
    info: Info,
    stride: [u32; 2],
    occupied: Vec<Bounds>,
    motion: gas_motion::Motion,
}
#[derive(Clone, Copy)]
struct Bounds {
    lo: [u32; 3],
    hi: [u32; 3],
    // In xy, yz and zx, record the minimum and maximum sum and difference.
    diagonal: [[i32; 4]; 3],
}
impl Bounds {
    fn active(voxels: &[u8], e: u32) -> Self {
        let mut b = Self {
            lo: [e; 3],
            hi: [0; 3],
            diagonal: [[i32::MAX, i32::MIN, i32::MAX, i32::MIN]; 3],
        };
        for (i, c) in voxels.chunks_exact(4).enumerate() {
            // Sky attenuation alone cannot scatter or emit light.
            if c[0] | c[2] | c[3] == 0 {
                continue;
            }
            let k = i as u32;
            let cell = [k % e, k / e % e, k / e / e];
            for (j, v) in cell.into_iter().enumerate() {
                let a = v as i32;
                let other = cell[(j + 1) % 3] as i32;
                let d = &mut b.diagonal[j];
                d[0] = d[0].min(a + other);
                d[1] = d[1].max(a + other);
                d[2] = d[2].min(a - other);
                d[3] = d[3].max(a - other);
                b.lo[j] = b.lo[j].min(v);
                b.hi[j] = b.hi[j].max(v + 1);
            }
        }
        b
    }
    // Filtering reaches half a texel beyond the occupied faces. The wind
    // and close eddies move coordinates by at most 1.28 source texels in
    // gas.wgsl. Keep a margin of two before mapping either frame, including
    // outside its crop. Round only at the viewport, never to domain texels.
    fn mapped(self, crop: [f32; 4], edge: u32) -> Window {
        let n = edge as f32;
        if self.hi[0] == 0 {
            return Window {
                lo: Vec3::splat(n),
                hi: Vec3::ZERO,
                diagonal: [[2., 0., 1., -1.]; 3],
            };
        }
        let mut lo = Vec3::ZERO;
        let mut hi = Vec3::splat(n);
        for axis in 0..3 {
            let origin = crop[axis] * n;
            // The sampler clamps to each end cell. Keep the whole side if
            // that cell itself contains density, even for an unpadded clip.
            if self.lo[axis] > 0 {
                lo[axis] = (origin + (self.lo[axis] as f32 - 2.) * crop[3]).max(0.);
            }
            if self.hi[axis] < edge {
                hi[axis] = (origin + (self.hi[axis] as f32 + 2.) * crop[3]).min(n);
            }
        }
        let step = crop[3] / n;
        let diagonal = std::array::from_fn(|i| {
            let j = (i + 1) % 3;
            if self.lo[i] == 0 || self.lo[j] == 0 || self.hi[i] == edge || self.hi[j] == edge {
                return [0., 2., -1., 1.];
            }
            // Each cell centre is half a voxel above its index. Two axes
            // contribute 2 * (0.5 + 2) cells of displacement and filtering.
            let sum = crop[i] + crop[j] + step;
            let diff = crop[i] - crop[j];
            let [a, b, c, d] = self.diagonal[i];
            [
                sum + (a - 5) as f32 * step,
                sum + (b + 5) as f32 * step,
                diff + (c - 5) as f32 * step,
                diff + (d + 5) as f32 * step,
            ]
        });
        Window { lo, hi, diagonal }
    }
}

#[derive(Clone, Copy)]
struct Window {
    lo: Vec3,
    hi: Vec3,
    diagonal: [[f32; 4]; 3],
}
impl Window {
    fn planes(self, b: Self) -> [[f32; 4]; 3] {
        std::array::from_fn(|i| {
            let u = self.diagonal[i];
            let v = b.diagonal[i];
            [
                u[0].min(v[0]),
                u[1].max(v[1]),
                u[2].min(v[2]),
                u[3].max(v[3]),
            ]
        })
    }
    fn pair(self, b: Self) -> Option<(Vec3, Vec3)> {
        let lo = self.lo.min(b.lo);
        let hi = self.hi.max(b.hi);
        lo.cmplt(hi).all().then_some((lo, hi))
    }
}

fn shape(edge: u32, frames: u32, limit: u32) -> Result<[u32; 3], String> {
    let m = limit / edge;
    // Tightly packed near-cubes. Prefer fewer empty slots, then the shortest long side.
    (1..=m.min(frames))
        .flat_map(|x| {
            let n = frames.div_ceil(x);
            (1..=x.min(n)).filter_map(move |y| {
                let z = n.div_ceil(y);
                (z <= y).then_some([x, y, z])
            })
        })
        .min_by_key(|[x, y, z]| (x * y * z, *x, *y))
        .ok_or_else(|| "gas atlas exceeds 3D texture limit".into())
}
impl Atlas {
    fn offset(&self, i: u32) -> Vec3 {
        let [w, h] = self.stride;
        let e = self.info.edge;
        Vec3::from_array([i % w, i / w % h, i / (w * h)].map(|v| (v * e) as f32))
    }
    fn new(d: &Device, q: &Queue, clip: Clip, [x, y, z]: [u32; 3]) -> Self {
        let motion = gas_motion::Motion::fit(&clip);
        let info = clip.info;
        let e = info.edge;
        let texture = d.create_texture(&w::TextureDescriptor {
            label: Some("gas sequence"),
            size: w::Extent3d {
                width: x * e,
                height: y * e,
                depth_or_array_layers: z * e,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: w::TextureDimension::D3,
            format: TextureFormat::Rgba8Unorm,
            usage: w::TextureUsages::TEXTURE_BINDING | w::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let mut occupied = Vec::with_capacity(info.frames as usize);
        let mut encoded = Vec::with_capacity(4 * (e as usize).pow(3));
        // Preserve sub-byte texture filtering on hardware that rounds unorm8
        // interpolants back to a byte. Decode per frame before mixing in time.
        let to_root: [u8; 256] =
            std::array::from_fn(|i| ((i as f32 / 255.).sqrt() * 255.).round() as u8);
        for (k, frame) in clip
            .voxels
            .chunks_exact(4 * (e as usize).pow(3))
            .enumerate()
        {
            occupied.push(Bounds::active(frame, e));
            encoded.clear();
            encoded.extend(frame.iter().map(|&v| to_root[v as usize]));
            let i = k as u32;
            q.write_texture(
                w::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    aspect: w::TextureAspect::All,
                    origin: w::Origin3d {
                        x: i % x * e,
                        y: i / x % y * e,
                        z: i / (x * y) * e,
                    },
                },
                &encoded,
                w::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * e),
                    rows_per_image: Some(e),
                },
                w::Extent3d {
                    width: e,
                    height: e,
                    depth_or_array_layers: e,
                },
            );
        }
        Self {
            texture: texture.create_view(&Default::default()),
            info,
            stride: [x, y],
            occupied,
            motion,
        }
    }
}

pub(crate) struct Volumes {
    sources: Vec<Source>,
    atlases: Vec<Atlas>,
    detail: w::TextureView,
    buffer: Buffer,
    scene: RenderPipeline,
    layer: RenderPipeline,
    items: Vec<(usize, f32, Row)>,
    rows: Vec<Row>,
    pub(crate) bytes: usize,
}

fn rectangle(clip: Mat4, cube: Mat4) -> Option<[f32; 4]> {
    let m = clip * cube;
    let mut lo = Vec2::splat(f32::INFINITY);
    let mut hi = Vec2::splat(f32::NEG_INFINITY);
    // Clip edges crossing the eye plane instead of promoting every plume at
    // the camera's side to a full-screen draw. Keep a margin for lens jitter.
    let points: [Vec4; 8] = std::array::from_fn(|k| {
        m * vec4(
            (k & 1) as f32,
            ((k >> 1) & 1) as f32,
            ((k >> 2) & 1) as f32,
            1.,
        )
    });
    let mut add = |p: Vec4| {
        let q = p.truncate().truncate() / p.w.max(1e-5);
        lo = lo.min(q);
        hi = hi.max(q);
    };
    for (j, &p) in points.iter().enumerate() {
        if p.w <= 1e-5 {
            continue;
        }
        add(p);
        for axis in [1, 2, 4] {
            let b = points[j ^ axis];
            if b.w <= 1e-5 {
                add(p.lerp(b, (p.w - 1e-5) / (p.w - b.w)));
            }
        }
    }
    lo = (lo - Vec2::splat(0.01)).max(Vec2::splat(-1.02));
    hi = (hi + Vec2::splat(0.01)).min(Vec2::splat(1.02));
    (lo.x < hi.x && lo.y < hi.y).then_some([lo.x, lo.y, hi.x, hi.y])
}

impl Volumes {
    pub(crate) fn new(
        d: &Device,
        q: &Queue,
        p: &world::Project,
        packed: BTreeMap<String, Vec<u8>>,
    ) -> Result<Option<Self>, String> {
        let mut sources = Vec::new();
        let mut ids = BTreeMap::new();
        for e in &p.scene.entities {
            if let Some(gas) = &e.components.gas {
                gas.check(p)?;
                let index = ids.len();
                let atlas = *ids.entry(gas.asset.clone()).or_insert(index);
                sources.push(Source {
                    id: e.id.clone(),
                    gas: gas.clone(),
                    at: e.components.transform.clone(),
                    animated: e.components.driver.is_some(),
                    atlas,
                });
            }
        }
        if sources.is_empty() {
            return Ok(None);
        }
        let len = sources.len() * std::mem::size_of::<Row>();
        if len > d.limits().max_storage_buffer_binding_size as usize {
            return Err("too many gas instances".into());
        }
        let mut ordered = ids.into_iter().collect::<Vec<_>>();
        ordered.sort_by_key(|a| a.1);
        let mut atlases = Vec::new();
        let mut bytes = 0;
        for (key, _) in ordered {
            let file = packed
                .get(&key)
                .ok_or_else(|| format!("gas clip {key} absent from foundation"))?;
            let info = Clip::header(file)?;
            let dims = shape(info.edge, info.frames, d.limits().max_texture_dimension_3d)?;
            bytes += dims.iter().product::<u32>() as usize * (info.edge as usize).pow(3) * 4;
            if bytes > 96 << 20 {
                return Err("gas atlases exceed 96 MiB per scene".into());
            }
            atlases.push(Atlas::new(d, q, Clip::decode(file)?, dims));
        }
        let buffer = empty(
            d,
            "gas poses",
            w::BufferUsages::STORAGE | w::BufferUsages::COPY_DST,
            len,
        );
        let module = shader(d, "animated gas", include_str!("shaders/gas.wgsl"), true);
        let scene = raster(d, &module, "gas_vertex", Some("gas_scene"), &[HDR], false);
        let layer = raster(
            d,
            &module,
            "gas_vertex_layer",
            Some("gas_layer"),
            &[HDR, TextureFormat::R8Unorm],
            false,
        );
        Ok(Some(Self {
            sources,
            atlases,
            buffer,
            scene,
            layer,
            items: Vec::new(),
            rows: Vec::new(),
            detail: eddies(d, q),
            bytes: bytes + len + DETAIL.pow(3) as usize * 4,
        }))
    }
    pub(super) fn report(&self) -> serde_json::Value {
        let area = self
            .rows
            .iter()
            .map(|r| (r[0][2] - r[0][0]) * (r[0][3] - r[0][1]) * 0.25)
            .sum::<f32>();
        serde_json::json!({"clips":self.atlases.len(),"actors":self.sources.len(),"visible":self.items.len(),"boundsScreens":area,"bytes":self.bytes})
    }
    pub(super) fn active(&self) -> bool {
        !self.items.is_empty()
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare(
        &mut self,
        q: &Queue,
        state: &world::State,
        view: View,
        origin: Vec3,
        clock: f32,
        alpha: f32,
        shown: bool,
    ) {
        self.items.clear();
        self.rows.clear();
        if !shown {
            return;
        }
        for src in &self.sources {
            let mut t = clock;
            let mut tint = Vec3::ONE;
            let mut opacity = 1.;
            let mut emission = 1.;
            let mut sort = 0.;
            let (position, rotation, scale) = if src.animated {
                let Some(pose) = state.root_presentation(&src.id, alpha) else {
                    continue;
                };
                if !pose.visible || pose.opacity <= 0. {
                    continue;
                }
                if src.gas.actor_clock {
                    t = pose.seconds;
                }
                tint = Vec3::from_array(pose.tint);
                opacity = pose.opacity;
                emission = pose.emission.max(0.);
                sort = pose.sort_offset;
                (
                    Vec3::from_array(pose.translation),
                    pose.rotation,
                    pose.scale,
                )
            } else {
                (
                    Vec3::from_array(src.at.translation) + origin,
                    src.at.rotation,
                    src.at.scale,
                )
            };
            let atlas = &self.atlases[src.atlas];
            let info = &atlas.info;
            let Some((a, b, blend, fade)) = info.sample(&src.gas, t) else {
                continue;
            };
            let frame = |i: u32| {
                let [x, y, z, side] = info
                    .crops
                    .get(i as usize)
                    .copied()
                    .unwrap_or([0., 0., 0., 1.]);
                let span = atlas.occupied[i as usize].mapped([x, y, z, side], info.edge);
                let shift = vec3(x, y, z) * -(info.edge as f32 / side);
                (span, shift.extend(1. / side).to_array())
            };
            let (aa, source_a) = frame(a);
            let (bb, source_b) = frame(b);
            let Some((lo, hi)) = aa.pair(bb) else {
                continue;
            };
            let scale = Vec3::from_array(scale);
            if !scale.is_finite() || scale.abs().min_element() < 1e-5 || fade * opacity <= 0. {
                continue;
            }
            let n = info.edge as f32;
            let at =
                Mat4::from_scale_rotation_translation(scale, Quat::from_array(rotation), position);
            // Keep the world-to-texture transform constant across crops.
            let grid = at
                * Mat4::from_scale_rotation_translation(
                    Vec3::splat(info.extent),
                    Quat::IDENTITY,
                    Vec3::from_array(info.origin),
                );
            let crop = Mat4::from_scale_rotation_translation((hi - lo) / n, Quat::IDENTITY, lo / n);
            let Some(rect) = rectangle(view.clip, grid * crop) else {
                continue;
            };
            let inv = grid.inverse();
            if !inv.is_finite() {
                continue;
            }
            // Use the authored anchor for alpha ordering. The occupied sample
            // bounds can jump even when both camera and effect stand still.
            let center = position;
            let per_m = scale.abs().max_element().recip();
            let strength = src.gas.fire * emission;
            let power = info.emission * strength * per_m;
            let density = info.extinction * src.gas.density * per_m;
            let warm = tint * vec3(1., 0.22, 0.035) * power;
            let hot = tint * vec3(1., 0.72, 0.42) * power;
            let albedo = tint * Vec3::from_array(info.smoke);
            let thermal = info.heat.is_some();
            let quality = if view.compact {
                [1.14, src.gas.turbulence, 1., 3.]
            } else {
                [1.48, src.gas.turbulence, 1., 4.]
            };
            let local = t * src.gas.speed + src.gas.offset;
            let [drift_x, drift_y, drift_z, base] = atlas.motion.phase(local);
            let [xy, yz, zx] = aa.planes(bb);
            let row = [
                rect,
                inv.row(0).to_array(),
                inv.row(1).to_array(),
                inv.row(2).to_array(),
                atlas.offset(a).extend(n).to_array(),
                atlas.offset(b).extend(blend).to_array(),
                albedo.extend(opacity * fade).to_array(),
                (if thermal { tint * strength } else { warm })
                    .extend(density)
                    .to_array(),
                hot.extend(8. * src.gas.density).to_array(),
                quality,
                (lo / n).extend(drift_y).to_array(),
                [
                    if thermal { 1. } else { 0. },
                    info.emission * src.gas.density * per_m,
                    drift_x,
                    drift_z,
                ],
                (hi / n).extend(base).to_array(),
                source_a,
                source_b,
                xy,
                yz,
                zx,
            ];
            self.items
                .push((src.atlas, center.distance(view.eye) + sort, row));
        }
        if self.items.is_empty() {
            return;
        }
        self.items.sort_by(|a, b| b.1.total_cmp(&a.1));
        self.rows.extend(self.items.iter().map(|a| a.2));
        q.write_buffer(&self.buffer, 0, bytemuck::cast_slice(&self.rows));
    }
}

pub(super) struct Draw<'a> {
    volumes: &'a Volumes,
    pipe: &'a RenderPipeline,
    groups: Vec<Option<BindGroup>>,
}
impl Draw<'_> {
    pub(super) fn record(&self, pass: &mut w::RenderPass<'_>) {
        pass.set_pipeline(self.pipe);
        let mut start = 0;
        for same in self.volumes.items.chunk_by(|a, b| a.0 == b.0) {
            let index = same[0].0;
            pass.set_bind_group(0, self.groups[index].as_ref().unwrap(), &[]);
            let end = start + same.len() as u32;
            pass.draw(0..6, start..end);
            start = end;
        }
    }
}

/// The scene path renders into the composed image and must never read it.
/// The detached path instead uses it to reconstruct the front of a transparent surface.
#[allow(clippy::too_many_arguments)]
pub(super) fn draw<'a>(
    d: &Device,
    p: &Programs,
    r: &'a Persistent,
    depth: &Image,
    water: &Image,
    veil: &Image,
    layer: bool,
) -> Option<Draw<'a>> {
    let volumes = r.world.gas.as_ref().filter(|g| g.active())?;
    let pipe = if layer {
        &volumes.layer
    } else {
        &volumes.scene
    };
    let mut groups = Vec::with_capacity(volumes.atlases.len());
    groups.resize_with(volumes.atlases.len(), || None);
    for &(index, _, _) in &volumes.items {
        if groups[index].is_some() {
            continue;
        }
        let mut entries = vec![
            buf(0, &r.uniform),
            buf(1, &volumes.buffer),
            tex(2, &depth.view),
            tex(3, &volumes.atlases[index].texture),
            sample(4, &p.sampler),
            tex(6, &veil.view),
            tex(7, &volumes.detail),
            buf(13, &r.transport.acceleration),
            tex(22, r.dome.reflection_view(r.clouds.sky_coupled())),
            sample(23, &p.tile),
            buf(28, &r.transport.lights),
            buf(29, &r.transport.cluster_words),
            tex(31, &r.medium.view),
            tex(33, &r.local.image.view),
            sample(34, &p.shadow_filter),
            tex(39, &r.shadow.view),
            buf(44, &r.local.book),
            tex(45, &r.local.profiles.view),
            buf(46, &r.local.tables),
            tex(47, r.sky_shadow_view()),
        ];
        if layer {
            entries.push(tex(5, &water.view))
        }
        groups[index] = Some(group(d, pipe, &entries));
    }
    Some(Draw {
        volumes,
        pipe,
        groups,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn gas_cropped_windows_include_both_interpolation_rims() {
        let mut a = vec![0; 4 * 8 * 8 * 8];
        let entire = [0., 0., 0., 1.];
        let empty = Bounds::active(&a, 8).mapped(entire, 8);
        assert!(empty.pair(empty).is_none());
        a[4 * (5 + 8 * 6 + 8 * 8 * 4) + 3] = 255;
        let f = Bounds::active(&a, 8).mapped(entire, 8);
        assert_eq!(empty.pair(f), Some((vec3(3., 4., 2.), vec3(8., 8., 7.))));
        a[4 * (2 + 8 * 6 + 8 * 8 * 4)] = 1;
        assert_eq!(
            f.pair(Bounds::active(&a, 8).mapped(entire, 8)),
            Some((vec3(0., 4., 2.), vec3(8., 8., 7.)))
        );
    }
    #[test]
    fn gas_fractional_windows_cover_displaced_filter_taps() {
        let mut data = vec![0; 4 * 8 * 8 * 8];
        data[4 * (5 + 8 * 6 + 64 * 4) + 2] = 1;
        let a = Bounds::active(&data, 8).mapped([0.125, 0.125, 0., 0.5], 8);
        assert_eq!(a.lo, vec3(2.5, 3., 1.));
        assert_eq!(a.hi, vec3(5., 5.5, 3.5));
        data.fill(0);
        data[4 * (1 + 8 + 64) + 3] = 1;
        let b = Bounds::active(&data, 8).mapped([0.25, 0.25, 0.25, 0.25], 8);
        assert_eq!(b.lo, Vec3::splat(1.75));
        assert_eq!(b.hi, Vec3::splat(3.));
        assert_eq!(a.pair(b), Some((vec3(1.75, 1.75, 1.), a.hi)));
        assert_eq!(a.pair(b), b.pair(a));
        assert_eq!(a.diagonal[0], [0.6875, 1.3125, -0.375, 0.25]);
        assert_eq!(a.planes(b)[0], [0.4375, 1.3125, -0.375, 0.25]);
        assert_eq!(a.planes(b), b.planes(a));
        let empty = Bounds::active(&[], 8).mapped([0., 0., 0., 1.], 8);
        assert_eq!(empty.planes(a), a.diagonal);
        // A nonempty clamped rim can contribute all the way to the clip edge.
        data[0] = 1;
        *data.last_mut().unwrap() = 1;
        let c = Bounds::active(&data, 8).mapped([0.25, 0.25, 0.25, 0.25], 8);
        assert_eq!(c.pair(c), Some((Vec3::ZERO, Vec3::splat(8.))));
        assert_eq!(c.planes(c), [[0., 2., -1., 1.]; 3]);
    }
    #[test]
    fn gas_inside_and_outside() {
        let clip = Mat4::perspective_rh(1., 1., 0.1, 100.);
        assert_eq!(
            rectangle(clip, Mat4::from_translation(Vec3::splat(-0.5))),
            Some([-1.02, -1.02, 1.02, 1.02])
        );
        assert!(rectangle(clip, Mat4::from_translation(Vec3::Z)).is_none());
        assert!(rectangle(clip, Mat4::from_translation(vec3(120., 0., -2.))).is_none());
        let rect = rectangle(clip, Mat4::from_translation(vec3(0., 0., -10.))).unwrap();
        assert!(rect[2] < 0.25 && rect[3] > 0.2);
    }
    #[test]
    fn gas_memory_layout() {
        assert_eq!(std::mem::size_of::<Row>(), 288);
        assert_eq!(shape(32, 32, 256), Ok([4, 4, 2]));
        assert_eq!(shape(48, 64, 256), Ok([4; 3]));
        assert!(shape(48, 64, 160).is_err());
    }
}
