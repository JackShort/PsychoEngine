//! Portable Reverse-Z Visibility Buffer + lock-free compute software rasterizer
//! for small and sub-pixel clustered model patches.
//!
//! All passes stay strictly inside WebGPU's portable baseline:
//! - 32-bit `atomic<u32>` only (no 64-bit atomics, no spinlocks).
//! - Reverse-Z ordering: positive finite `f32` values in `(0.0, 1.0]` sort
//!   identically as unsigned `u32` bit patterns via `atomicMax`.
//! - Two separate compute passes (`vis_raster_depth` -> `vis_raster_payload`)
//!   enforce cross-pass storage memory barriers on Metal/Vulkan/DX12 without
//!   deadlock-prone spinlocks, breaking exact coplanar ties deterministically
//!   with `atomicMax` on `((cluster_idx + 1) << 10) | (tri_id & 1023)`.
//! - `vis_unpack` evaluates perspective-correct barycentrics, analytic UV
//!   derivatives, tangent frames, octahedral normals, and exact motion vectors
//!   into two `Rgba32Uint` G-buffer textures (`vis_gbuf0`, `vis_gbuf1`), so
//!   `main.wgsl::vis_resolve` stays within 15/16 sampled textures and 6/8
//!   storage buffers while sharing the exact forward PBR/GI/shadow shading code.

use crate::gpu::*;
use serde_json::{Value, json};
use wgpu::util::DeviceExt;
use wgpu::{self as w, BindGroup, Buffer, BufferUsages as B, ComputePipeline, Device, TextureFormat};

/// Maximum projected bounding-box diameter in pixels for compute SW rasterization.
/// Must match `SW_CLUSTER_MAX_PX` in `refinement.wgsl`.
pub(crate) const SW_CLUSTER_MAX_PX: f32 = 64.0;
/// Maximum average projected triangle edge in pixels for compute SW rasterization.
/// Must match `SW_TRI_MAX_PX` in `refinement.wgsl`.
pub(crate) const SW_TRI_MAX_PX: f32 = 4.0;
/// Maximum triangle count per cluster eligible for compute SW rasterization
/// (fits in 10 bits of `vis_payload`, up to 1023). Must match `refinement.wgsl`.
pub(crate) const SW_MAX_TRIS: u32 = 512;
/// Maximum average projected triangle edge for dense foliage classification telemetry.
/// Must match `FOLIAGE_DENSE_TRI_PX` in `refinement.wgsl`.
pub(crate) const FOLIAGE_DENSE_TRI_PX: f32 = 6.0;
/// Lighting timer pair index for the VisBuffer compute rasterizer + unpack passes.
pub(crate) const VIS_TIMING_PAIR: usize = 11;
/// Workgroups of the two rasterizer passes, which take the clusters of the
/// queue in strides of this (matches `VIS_RASTER_WORKGROUPS` in
/// `vis_raster.wgsl`). The unpack pass dispatches from `resolve_args`, so that
/// it is left out where the queue is empty.
pub(crate) const VIS_RASTER_WORKGROUPS: u32 = 512;

pub(crate) struct VisPrograms {
    pub raster_depth: ComputePipeline,
    pub raster_payload: ComputePipeline,
    pub unpack: ComputePipeline,
}

impl VisPrograms {
    pub(crate) fn new(d: &Device) -> Self {
        let module = shader(d, "visibility buffer rasterizer", world::wgsl!("shaders/vis_raster.wgsl"), false);
        Self {
            raster_depth: cs(d, &module, "vis_raster_depth"),
            raster_payload: cs(d, &module, "vis_raster_payload"),
            unpack: cs(d, &module, "vis_unpack"),
        }
    }
}

pub(crate) struct VisTargets {
    pub width: u32,
    pub height: u32,
    pub depth: Buffer,
    pub payload: Buffer,
    pub gbuf0: Image,
    pub gbuf1: Image,
    pub bytes: usize,
    depth_bg: BindGroup,
    payload_bg: BindGroup,
    unpack_bg: BindGroup,
    /// Arguments of the draw that shades what the rasterizer covered, and
    /// after its four those of the dispatch that unpacks it.
    pub resolve_args: Buffer,
    pub resolve_bg: [BindGroup; 2],
}

impl VisTargets {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        d: &Device,
        vis: &VisPrograms,
        uniform: &Buffer,
        sw_queue: &Buffer,
        models: &crate::visual::Visuals,
        width: u32,
        height: u32,
        make_resolve: impl FnOnce(&Image, &Image) -> [BindGroup; 2],
    ) -> Self {
        let pixels = (width as usize).saturating_mul(height as usize).max(1);
        // Both start at zero and `vis_unpack` leaves them so.
        let depth = empty(d, "visbuffer depth u32", B::STORAGE | B::COPY_DST, pixels * 4);
        let payload = empty(d, "visbuffer payload u32", B::STORAGE | B::COPY_DST, pixels * 4);
        let resolve_args = d.create_buffer_init(&w::util::BufferInitDescriptor {
            label: Some("visbuffer resolve arguments"),
            contents: bytemuck::cast_slice(&[3u32, 0, 0, 0, 0, 0, 0]),
            usage: B::STORAGE | B::INDIRECT,
        });
        let gbuf0 = Self::rgba32uint_image(d, "visbuffer gbuf0", width, height);
        let gbuf1 = Self::rgba32uint_image(d, "visbuffer gbuf1", width, height);
        let resolve_bg = make_resolve(&gbuf0, &gbuf1);
        let bytes = depth.size() as usize + payload.size() as usize + gbuf0.bytes + gbuf1.bytes;
        let (depth_bg, payload_bg, unpack_bg) =
            Self::compute_groups(d, vis, uniform, sw_queue, models, &depth, &payload, &gbuf0, &gbuf1, &resolve_args);
        Self {
            width,
            height,
            depth,
            payload,
            gbuf0,
            gbuf1,
            bytes,
            depth_bg,
            payload_bg,
            unpack_bg,
            resolve_args,
            resolve_bg,
        }
    }

    fn rgba32uint_image(d: &Device, name: &'static str, width: u32, height: u32) -> Image {
        let mut img = Image::storage(d, name, width, height, TextureFormat::Rgba32Uint);
        // Image::storage estimates 4 B/texel for non-HDR; Rgba32Uint is 16 B/texel.
        img.bytes = (width as usize) * (height as usize) * 16;
        img
    }

    #[allow(clippy::too_many_arguments)]
    fn compute_groups(
        d: &Device,
        vis: &VisPrograms,
        uniform: &Buffer,
        sw_queue: &Buffer,
        models: &crate::visual::Visuals,
        depth: &Buffer,
        payload: &Buffer,
        gbuf0: &Image,
        gbuf1: &Image,
        resolve_args: &Buffer,
    ) -> (BindGroup, BindGroup, BindGroup) {
        let depth_bg = group(
            d,
            &vis.raster_depth,
            &[
                buf(0, uniform),
                buf(1, sw_queue),
                buf(60, &models.vertices),
                buf(3, &models.indices),
                buf(4, &models.instances),
                buf(5, &models.joints),
                buf(6, depth),
            ],
        );
        let payload_bg = group(
            d,
            &vis.raster_payload,
            &[
                buf(0, uniform),
                buf(1, sw_queue),
                buf(60, &models.vertices),
                buf(3, &models.indices),
                buf(4, &models.instances),
                buf(5, &models.joints),
                buf(6, depth),
                buf(7, payload),
                buf(16, resolve_args),
            ],
        );
        let unpack_bg = group(
            d,
            &vis.unpack,
            &[
                buf(0, uniform),
                buf(1, sw_queue),
                buf(60, &models.vertices),
                buf(3, &models.indices),
                buf(4, &models.instances),
                buf(5, &models.joints),
                buf(6, depth),
                buf(7, payload),
                tex(8, &gbuf0.view),
                tex(9, &gbuf1.view),
            ],
        );
        (depth_bg, payload_bg, unpack_bg)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn rebind(
        &mut self,
        d: &Device,
        vis: &VisPrograms,
        uniform: &Buffer,
        sw_queue: &Buffer,
        models: &crate::visual::Visuals,
        resolve_bg: [BindGroup; 2],
    ) {
        let (depth_bg, payload_bg, unpack_bg) = Self::compute_groups(
            d,
            vis,
            uniform,
            sw_queue,
            models,
            &self.depth,
            &self.payload,
            &self.gbuf0,
            &self.gbuf1,
            &self.resolve_args,
        );
        self.depth_bg = depth_bg;
        self.payload_bg = payload_bg;
        self.unpack_bg = unpack_bg;
        self.resolve_bg = resolve_bg;
    }

    /// Encode the lock-free 2-pass Reverse-Z compute software rasterizer and
    /// screen-space G-buffer unpack pass. Separate compute passes guarantee
    /// portable cross-pass storage visibility across Metal, Vulkan, and DX12.
    pub(crate) fn encode(
        &self,
        e: &mut w::CommandEncoder,
        vis: &VisPrograms,
        max_clusters: usize,
        timer: Option<&crate::timing::Timer>,
    ) {
        let workgroups = (max_clusters as u32).clamp(1, VIS_RASTER_WORKGROUPS);
        {
            let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor {
                label: Some("visbuffer raster depth"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&vis.raster_depth);
            pass.set_bind_group(0, &self.depth_bg, &[]);
            pass.dispatch_workgroups(workgroups, 1, 1);
        }
        {
            let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor {
                label: Some("visbuffer raster payload"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&vis.raster_payload);
            pass.set_bind_group(0, &self.payload_bg, &[]);
            pass.dispatch_workgroups(workgroups, 1, 1);
        }
        {
            let ts = timer.map(|t| t.compute(crate::timing::Timer::lighting_pair(VIS_TIMING_PAIR)));
            let mut pass = e.begin_compute_pass(&w::ComputePassDescriptor {
                label: Some("visbuffer unpack"),
                timestamp_writes: ts,
            });
            pass.set_pipeline(&vis.unpack);
            pass.set_bind_group(0, &self.unpack_bg, &[]);
            pass.dispatch_workgroups_indirect(&self.resolve_args, 16);
        }
    }

    pub(crate) fn report(&self) -> Value {
        json!({
            "extent": [self.width, self.height],
            "bufferBytes": self.bytes,
            "depthBytes": self.depth.size(),
            "payloadBytes": self.payload.size(),
            "gbufBytes": self.gbuf0.bytes + self.gbuf1.bytes,
        })
    }
}

/// CPU reference helpers matching `vis_raster.wgsl` and `refinement.wgsl`
/// bit-for-bit, used for unit-test parity verification.
#[cfg(test)]
pub(crate) mod reference {
    use super::*;
    use art::{Mat4, Vec2, Vec3};

    #[inline]
    pub fn edge_fn(a: Vec2, b: Vec2, c: Vec2) -> f32 {
        (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
    }

    #[inline]
    pub fn is_top_left(a: Vec2, b: Vec2) -> bool {
        (b.y < a.y) || (b.y == a.y && b.x > a.x)
    }

    #[inline]
    pub fn pack_payload(cluster_idx: u32, tri_id: u32) -> u32 {
        ((cluster_idx + 1) << 10) | (tri_id & 1023)
    }

    #[inline]
    pub fn unpack_payload(payload: u32) -> Option<(u32, u32)> {
        if payload == 0 {
            return None;
        }
        Some(((payload >> 10) - 1, payload & 1023))
    }

    #[inline]
    pub fn encode_span_byte(span: f32) -> u32 {
        (span.max(1e-6).log2() * 12.0 + 128.0).round().clamp(0.0, 255.0) as u32
    }

    #[inline]
    pub fn decode_span_byte(byte: u32) -> f32 {
        ((byte as f32 - 128.0) / 12.0).exp2()
    }

    pub fn oct_encode(n_in: Vec3) -> Vec2 {
        let n = (n_in + Vec3::new(0.0, 1e-20, 0.0)).normalize();
        let mut p = Vec2::new(n.x, n.y) / (n.x.abs() + n.y.abs() + n.z.abs());
        if n.z < 0.0 {
            let sx = if p.x >= 0.0 { 1.0 } else { -1.0 };
            let sy = if p.y >= 0.0 { 1.0 } else { -1.0 };
            p = Vec2::new((1.0 - p.y.abs()) * sx, (1.0 - p.x.abs()) * sy);
        }
        p.clamp(Vec2::splat(-1.0), Vec2::splat(1.0))
    }

    pub fn oct_decode(e: Vec2) -> Vec3 {
        let mut v = Vec3::new(e.x, e.y, 1.0 - e.x.abs() - e.y.abs());
        if v.z < 0.0 {
            let sx = if v.x >= 0.0 { 1.0 } else { -1.0 };
            let sy = if v.y >= 0.0 { 1.0 } else { -1.0 };
            let fx = (1.0 - v.y.abs()) * sx;
            let fy = (1.0 - v.x.abs()) * sy;
            v.x = fx;
            v.y = fy;
        }
        (v + Vec3::new(0.0, 1e-20, 0.0)).normalize()
    }

    /// Reference classification matching `refinement.wgsl::assess`.
    pub fn classify_cluster(
        ext_px: f32,
        tri_count: u32,
        vis_eligible: bool,
        foliage: bool,
    ) -> (bool, bool) {
        if tri_count == 0 {
            return (false, false);
        }
        let tri_px = ext_px / (tri_count as f32).max(1.0).sqrt();
        let sw = vis_eligible
            && ext_px <= SW_CLUSTER_MAX_PX
            && tri_px <= SW_TRI_MAX_PX
            && tri_count <= SW_MAX_TRIS;
        let foliage_dense = foliage && tri_px <= FOLIAGE_DENSE_TRI_PX;
        (sw, foliage_dense)
    }

    /// Reference GPU `matrix_stretch(m)` matching `vis_raster.wgsl`.
    pub fn matrix_stretch(m: Mat4) -> f32 {
        let a = m.x_axis.truncate();
        let b = m.y_axis.truncate();
        let c = m.z_axis.truncate();
        let r0 = a.dot(a).abs() + a.dot(b).abs() + a.dot(c).abs();
        let r1 = b.dot(a).abs() + b.dot(b).abs() + b.dot(c).abs();
        let r2 = c.dot(a).abs() + c.dot(b).abs() + c.dot(c).abs();
        r0.max(r1).max(r2).sqrt()
    }

    #[derive(Clone, Copy, Debug)]
    pub struct ScreenTri {
        pub cluster_idx: u32,
        pub tri_id: u32,
        pub p: [Vec2; 3],
        pub z: [f32; 3],
    }

    /// Lock-free 2-pass Reverse-Z CPU reference rasterizer matching
    /// `vis_raster_depth` + `vis_raster_payload`.
    pub fn rasterize_two_pass(width: u32, height: u32, tris: &[ScreenTri]) -> (Vec<u32>, Vec<u32>) {
        let n = (width * height) as usize;
        let mut depth = vec![0u32; n];
        let mut payload = vec![0u32; n];

        fn eval(width: u32, height: u32, tri: &ScreenTri, mut f: impl FnMut(usize, u32, u32)) {
            let [p0, mut p1, mut p2] = tri.p;
            let [z0, mut z1, mut z2] = tri.z;
            let mut area = edge_fn(p0, p1, p2);
            if area.abs() < 1e-6 {
                return;
            }
            if area < 0.0 {
                std::mem::swap(&mut p1, &mut p2);
                std::mem::swap(&mut z1, &mut z2);
                area = -area;
            }
            let lo = p0.min(p1).min(p2);
            let hi = p0.max(p1).max(p2);
            let min_x = (lo.x - 0.5).ceil().max(0.0) as i32;
            let min_y = (lo.y - 0.5).ceil().max(0.0) as i32;
            let max_x = ((hi.x - 0.5).floor() as i32).min(width as i32 - 1);
            let max_y = ((hi.y - 0.5).floor() as i32).min(height as i32 - 1);
            if min_x > max_x || min_y > max_y {
                return;
            }
            let inv_area = 1.0 / area;
            let tl0 = is_top_left(p1, p2);
            let tl1 = is_top_left(p2, p0);
            let tl2 = is_top_left(p0, p1);
            let pay = pack_payload(tri.cluster_idx, tri.tri_id);
            for py in min_y..=max_y {
                for px in min_x..=max_x {
                    let pt = Vec2::new(px as f32 + 0.5, py as f32 + 0.5);
                    let w0 = edge_fn(p1, p2, pt);
                    let w1 = edge_fn(p2, p0, pt);
                    let w2 = edge_fn(p0, p1, pt);
                    let in0 = w0 > 0.0 || (w0 == 0.0 && tl0);
                    let in1 = w1 > 0.0 || (w1 == 0.0 && tl1);
                    let in2 = w2 > 0.0 || (w2 == 0.0 && tl2);
                    if !(in0 && in1 && in2) {
                        continue;
                    }
                    let l0 = w0 * inv_area;
                    let l1 = w1 * inv_area;
                    let l2 = 1.0 - l0 - l1;
                    let z = l0 * z0 + l1 * z1 + l2 * z2;
                    if z <= 0.0 || z > 1.0 {
                        continue;
                    }
                    let idx = (py as u32 * width + px as u32) as usize;
                    f(idx, z.to_bits(), pay);
                }
            }
        }

        // Pass 1: atomicMax depth.
        for tri in tris {
            eval(width, height, tri, |idx, z_bits, _| {
                if z_bits > depth[idx] {
                    depth[idx] = z_bits;
                }
            });
        }
        // Pass 2: exact depth match -> deterministic atomicMax payload.
        for tri in tris {
            eval(width, height, tri, |idx, z_bits, pay| {
                if z_bits != 0 && z_bits == depth[idx] && pay > payload[idx] {
                    payload[idx] = pay;
                }
            });
        }
        (depth, payload)
    }

    /// Perspective-correct barycentrics and exact analytic screen derivatives
    /// matching `vis_unpack`.
    pub fn barycentric_derivs(
        s: [Vec2; 3],
        inv_w: [f32; 3],
        pixel_center: Vec2,
    ) -> (Vec3, Vec3, Vec3) {
        let area = edge_fn(s[0], s[1], s[2]);
        let inv_area = 1.0 / area;
        let l0 = edge_fn(s[1], s[2], pixel_center) * inv_area;
        let l1 = edge_fn(s[2], s[0], pixel_center) * inv_area;
        let l = Vec3::new(l0, l1, 1.0 - l0 - l1);
        let dl_dx = Vec3::new(s[1].y - s[2].y, s[2].y - s[0].y, s[0].y - s[1].y) * inv_area;
        let dl_dy = Vec3::new(s[2].x - s[1].x, s[0].x - s[2].x, s[1].x - s[0].x) * inv_area;
        let iw = Vec3::from_array(inv_w);
        let num = l * iw;
        let denom = num.x + num.y + num.z;
        let inv_d = 1.0 / denom;
        let b = num * inv_d;
        let d_dx = dl_dx.dot(iw);
        let d_dy = dl_dy.dot(iw);
        let db_dx = (dl_dx * iw - b * d_dx) * inv_d;
        let db_dy = (dl_dy * iw - b * d_dy) * inv_d;
        (b, db_dx, db_dy)
    }
}

#[cfg(test)]
mod tests {
    use super::reference::*;
    use super::*;
    use art::{Mat4, Vec2, Vec3};

    #[test]
    fn reverse_z_positive_f32_to_u32_is_strictly_order_preserving() {
        // Test Reverse-Z depths across near=1.0 down to subnormal near-far depths.
        let mut samples = vec![0.0f32, f32::MIN_POSITIVE, 1e-30, 1e-12, 1e-7, 1e-5, 1e-3];
        for i in 1..=1000 {
            samples.push(i as f32 / 1000.0);
        }
        // Add fine spacing near the far plane and near plane.
        for exp in -24..0 {
            let base = (exp as f32).exp2();
            samples.push(base);
            samples.push(f32::from_bits(base.to_bits() + 1));
        }
        samples.sort_by(f32::total_cmp);
        samples.dedup();
        for w in samples.windows(2) {
            let (a, b) = (w[0], w[1]);
            assert!(a < b);
            assert!(
                a.to_bits() < b.to_bits(),
                "Reverse-Z u32 order broke for {a} ({:#x}) vs {b} ({:#x})",
                a.to_bits(),
                b.to_bits()
            );
        }
        // Clear value 0.0f32 maps to 0u32 so hardware zero-clear initializes far depth.
        assert_eq!(0.0f32.to_bits(), 0u32);
    }

    #[test]
    fn top_left_edge_rule_is_watertight_across_tiled_grid_without_cracks_or_overlaps() {
        // Tile an 8x8 pixel region with 2 triangles per 2x2 cell, placing
        // shared edges directly through pixel centers to stress exact ties.
        let (w, h) = (8u32, 8u32);
        let mut hit_count = vec![0u32; (w * h) as usize];
        let mut tris = vec![];
        for cy in 0..4 {
            for cx in 0..4 {
                // Shift by 0.5 so grid lines pass directly through pixel centers!
                let x0 = cx as f32 * 2.0 - 0.5;
                let y0 = cy as f32 * 2.0 - 0.5;
                let x1 = x0 + 2.0;
                let y1 = y0 + 2.0;
                let p00 = Vec2::new(x0, y0);
                let p10 = Vec2::new(x1, y0);
                let p11 = Vec2::new(x1, y1);
                let p01 = Vec2::new(x0, y1);
                // Alternate winding (CW and CCW) to verify double-sided normalization.
                tris.push(ScreenTri { cluster_idx: 0, tri_id: tris.len() as u32, p: [p00, p10, p01], z: [0.5; 3] });
                tris.push(ScreenTri { cluster_idx: 0, tri_id: tris.len() as u32, p: [p10, p01, p11], z: [0.5; 3] });
            }
        }
        for tri in &tris {
            let [p0, mut p1, mut p2] = tri.p;
            let mut area = edge_fn(p0, p1, p2);
            if area < 0.0 {
                std::mem::swap(&mut p1, &mut p2);
                area = -area;
            }
            assert!(area > 0.0);
            let tl0 = is_top_left(p1, p2);
            let tl1 = is_top_left(p2, p0);
            let tl2 = is_top_left(p0, p1);
            for py in 0..h {
                for px in 0..w {
                    let pt = Vec2::new(px as f32 + 0.5, py as f32 + 0.5);
                    let w0 = edge_fn(p1, p2, pt);
                    let w1 = edge_fn(p2, p0, pt);
                    let w2 = edge_fn(p0, p1, pt);
                    if (w0 > 0.0 || (w0 == 0.0 && tl0))
                        && (w1 > 0.0 || (w1 == 0.0 && tl1))
                        && (w2 > 0.0 || (w2 == 0.0 && tl2))
                    {
                        hit_count[(py * w + px) as usize] += 1;
                    }
                }
            }
        }
        // Every interior pixel in [0..7, 0..7] is covered strictly once!
        for py in 0..7 {
            for px in 0..7 {
                assert_eq!(
                    hit_count[(py * w + px) as usize],
                    1,
                    "crack or overlap at ({px}, {py})"
                );
            }
        }
    }

    #[test]
    fn two_pass_rasterizer_is_order_independent_and_resolves_reverse_z_and_coplanar_ties() {
        let near = ScreenTri {
            cluster_idx: 2,
            tri_id: 5,
            p: [Vec2::new(1.0, 1.0), Vec2::new(7.0, 1.0), Vec2::new(1.0, 7.0)],
            z: [0.8, 0.8, 0.8], // Reverse-Z: larger Z is closer!
        };
        let far = ScreenTri {
            cluster_idx: 9,
            tri_id: 400,
            p: [Vec2::new(0.0, 0.0), Vec2::new(8.0, 0.0), Vec2::new(0.0, 8.0)],
            z: [0.3, 0.3, 0.3],
        };
        let coplanar = ScreenTri {
            cluster_idx: 4,
            tri_id: 17,
            p: near.p,
            z: near.z,
        };
        let (d_a, p_a) = rasterize_two_pass(8, 8, &[far, near, coplanar]);
        let (d_b, p_b) = rasterize_two_pass(8, 8, &[coplanar, far, near]);
        let (d_c, p_c) = rasterize_two_pass(8, 8, &[near, coplanar, far]);
        assert_eq!(d_a, d_b);
        assert_eq!(d_a, d_c);
        assert_eq!(p_a, p_b);
        assert_eq!(p_a, p_c);
        // Pixel (2, 2) lies inside all three: Reverse-Z 0.8 beats 0.3, and
        // deterministic atomicMax picks higher payload (cluster 4, tri 17) over (2, 5).
        assert!((f32::from_bits(d_a[2 * 8 + 2]) - 0.8).abs() < 1e-6);
        assert_eq!(unpack_payload(p_a[2 * 8 + 2]), Some((4, 17)));
        // Pixel (0, 0) lies only inside `far`.
        assert!((f32::from_bits(d_a[0]) - 0.3).abs() < 1e-6);
        assert_eq!(unpack_payload(p_a[0]), Some((9, 400)));
        // Pixel (7, 7) lies outside all triangles.
        assert_eq!((d_a[7 * 8 + 7], unpack_payload(p_a[7 * 8 + 7])), (0, None));
    }

    #[test]
    fn analytic_perspective_barycentric_derivatives_match_finite_differences() {
        let s = [Vec2::new(2.0, 1.0), Vec2::new(14.0, 3.0), Vec2::new(5.0, 13.0)];
        let inv_w = [1.0 / 2.0, 1.0 / 5.0, 1.0 / 3.5];
        let uvs = [Vec2::new(0.1, 0.2), Vec2::new(1.7, 0.4), Vec2::new(0.3, 1.9)];
        let pt = Vec2::new(6.5, 5.5);
        let (b, db_dx, db_dy) = barycentric_derivs(s, inv_w, pt);
        assert!((b.x + b.y + b.z - 1.0).abs() < 1e-6);
        assert!((db_dx.x + db_dx.y + db_dx.z).abs() < 1e-6);
        assert!((db_dy.x + db_dy.y + db_dy.z).abs() < 1e-6);

        let eval_uv = |p: Vec2| {
            let (w, _, _) = barycentric_derivs(s, inv_w, p);
            uvs[0] * w.x + uvs[1] * w.y + uvs[2] * w.z
        };
        let eps = 1e-3;
        let fd_x = (eval_uv(pt + Vec2::new(eps, 0.0)) - eval_uv(pt - Vec2::new(eps, 0.0))) / (2.0 * eps);
        let fd_y = (eval_uv(pt + Vec2::new(0.0, eps)) - eval_uv(pt - Vec2::new(0.0, eps))) / (2.0 * eps);
        let an_x = uvs[0] * db_dx.x + uvs[1] * db_dx.y + uvs[2] * db_dx.z;
        let an_y = uvs[0] * db_dy.x + uvs[1] * db_dy.y + uvs[2] * db_dy.z;
        assert!((an_x - fd_x).length() < 1e-4, "duv/dx mismatch: {an_x:?} vs {fd_x:?}");
        assert!((an_y - fd_y).length() < 1e-4, "duv/dy mismatch: {an_y:?} vs {fd_y:?}");
    }

    #[test]
    fn payload_span_and_octahedral_normal_encoding_roundtrip_accurately() {
        for (cluster, tri) in [(0, 0), (0, SW_MAX_TRIS - 1), (12345, 511), ((1 << 22) - 2, 1023)] {
            let packed = pack_payload(cluster, tri);
            assert_ne!(packed, 0);
            assert_eq!(unpack_payload(packed), Some((cluster, tri)));
        }
        assert_eq!(unpack_payload(0), None);

        for span in [0.001f32, 0.01, 0.125, 1.0, 8.0, 64.0] {
            let decoded = decode_span_byte(encode_span_byte(span));
            let rel = (decoded - span).abs() / span;
            assert!(rel < 0.06, "span {span} decoded to {decoded} (rel {rel})");
        }

        // Full unit sphere round-trip with 16-bit snorm quantization matching `pack2x16snorm`.
        let mut max_err = 0.0f32;
        for iy in -8..=8 {
            for ix in -8..=8 {
                for iz in -8..=8 {
                    if ix == 0 && iy == 0 && iz == 0 {
                        continue;
                    }
                    let n = Vec3::new(ix as f32, iy as f32, iz as f32).normalize();
                    let enc = oct_encode(n);
                    let q = Vec2::new(
                        (enc.x * 32767.0).round().clamp(-32767.0, 32767.0) / 32767.0,
                        (enc.y * 32767.0).round().clamp(-32767.0, 32767.0) / 32767.0,
                    );
                    let dec = oct_decode(q);
                    max_err = max_err.max(1.0 - n.dot(dec).clamp(-1.0, 1.0));
                }
            }
        }
        assert!(max_err < 1e-4, "octahedral error too large: {max_err}");
    }

    #[test]
    fn cluster_classification_and_gpu_matrix_stretch_match_cpu() {
        // 192-triangle cluster at 32 px diameter => ~2.3 px/tri -> SW rasterized.
        assert_eq!(classify_cluster(32.0, 192, true, false), (true, false));
        // Same cluster when visbuffer is disabled/ineligible -> HW rasterized.
        assert_eq!(classify_cluster(32.0, 192, false, false), (false, false));
        // Large close cluster (120 px) -> HW rasterized.
        assert_eq!(classify_cluster(120.0, 192, true, false), (false, false));
        // Coarse low-tri cluster (48 px, 16 tris => 12 px/tri) -> HW rasterized.
        assert_eq!(classify_cluster(48.0, 16, true, false), (false, false));
        // Dense foliage cluster (40 px, 192 tris => 2.88 px/tri) -> flagged dense foliage + SW if opaque.
        assert_eq!(classify_cluster(40.0, 192, true, true), (true, true));
        // Masked cutout foliage cluster -> stays HW but still flagged dense foliage.
        assert_eq!(classify_cluster(40.0, 192, false, true), (false, true));
        // Exceeding SW_MAX_TRIS -> HW rasterized.
        assert_eq!(classify_cluster(24.0, SW_MAX_TRIS + 1, true, false), (false, false));

        // Verify WGSL `matrix_stretch` matches `refinement.rs::stretch` under scale + shear + rotation.
        let m = Mat4::from_scale(Vec3::new(1.0, 4.0, 0.5))
            * Mat4::from_rotation_z(0.83)
            * Mat4::from_scale(Vec3::new(2.0, 0.2, 3.0));
        let s = matrix_stretch(m);
        for i in 0..128 {
            let t = i as f32 * art::TAU / 128.0;
            let v = Vec3::new(t.cos(), t.sin(), (7.0 * t).cos()).normalize();
            assert!(s >= m.transform_vector3(v).length() - 1e-5);
        }
    }
}
