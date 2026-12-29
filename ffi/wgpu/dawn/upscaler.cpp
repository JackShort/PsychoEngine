#include "device.hpp"
#include <cmath>
#include <string>
using namespace pe;

namespace pe::upscaler_vendors {
U queryVendorFeatures(const Context &c);
U resolveProvider(const Context &c, U requestedKind);
std::shared_ptr<void> createVendorSession(const Context &c, const UpscalerResource &u, U provider);
bool dispatchVendorSession(Job &j, UpscalerResource &u, void *sessionPtr, const Texture &colorTex,
                           const Texture &depthTex, const Texture &motionTex, const Texture &exposureTex,
                           const Texture &outputTex, float jitterX, float jitterY, bool reset, float sharpness);
} // namespace pe::upscaler_vendors

namespace {

constexpr U kKindMetalFxSpatial = 1u;
constexpr U kKindMetalFxTemporal = 2u;
constexpr U kKindFsrSpatial = 3u;
constexpr U kKindFsr3Temporal = 4u;
constexpr U kKindDlss4 = 5u;
constexpr U kKindXess2 = 6u;

// Pass 1 (Spatial): High-quality 4x4 Lanczos-2 edge-preserving upscaler with anti-ringing clamp.
static const char *kLanczosEasuWgsl = R"(
struct UpscaleParams {
    dims: vec4u,      // inW, inH, outW, outH
    opts: vec4f,      // sharpness, jitterX, jitterY, mode
};
@group(0) @binding(0) var<uniform> p: UpscaleParams;
@group(0) @binding(1) var src_tex: texture_2d<f32>;
@group(0) @binding(2) var dst_tex: texture_storage_2d<rgba16float, write>;

fn safe_f32(x: f32) -> f32 {
    return select(0.0, clamp(x, 0.0, 65504.0), x >= 0.0 && x <= 65504.0);
}

fn safe_rgba(c: vec4f) -> vec4f {
    return vec4f(safe_f32(c.r), safe_f32(c.g), safe_f32(c.b), clamp(select(1.0, c.a, c.a == c.a), 0.0, 1.0));
}

fn lanczos2(x: f32) -> f32 {
    let ax = abs(x);
    if (ax < 1e-4) { return 1.0; }
    if (ax >= 2.0) { return 0.0; }
    let pix = 3.14159265359 * ax;
    return (sin(pix) / pix) * (sin(pix * 0.5) / (pix * 0.5));
}

@compute @workgroup_size(8, 8)
fn easu(@builtin(global_invocation_id) gid: vec3u) {
    if (gid.x >= p.dims.z || gid.y >= p.dims.w) { return; }
    let in_size = vec2f(f32(p.dims.x), f32(p.dims.y));
    let out_size = vec2f(f32(p.dims.z), f32(p.dims.w));
    let src_pos = (vec2f(gid.xy) + vec2f(0.5)) * (in_size / out_size) - vec2f(0.5);
    let base = vec2i(floor(src_pos));
    let frac = src_pos - floor(src_pos);
    let max_coord = vec2i(i32(p.dims.x) - 1, i32(p.dims.y) - 1);

    var acc = vec4f(0.0);
    var wsum = 0.0;
    var nmin = vec4f(1e9);
    var nmax = vec4f(-1e9);
    for (var dy = -1; dy <= 2; dy = dy + 1) {
        let wy = lanczos2(f32(dy) - frac.y);
        for (var dx = -1; dx <= 2; dx = dx + 1) {
            let wx = lanczos2(f32(dx) - frac.x);
            let coord = clamp(base + vec2i(dx, dy), vec2i(0), max_coord);
            let s = safe_rgba(textureLoad(src_tex, coord, 0));
            if (dx >= 0 && dx <= 1 && dy >= 0 && dy <= 1) {
                nmin = min(nmin, s);
                nmax = max(nmax, s);
            }
            let w = wx * wy;
            acc = acc + s * w;
            wsum = wsum + w;
        }
    }
    var out_c = select(nmin, acc / wsum, abs(wsum) > 1e-5);
    // Anti-ringing neighborhood clamp preserves crisp edges without Lanczos halos.
    out_c = clamp(out_c, nmin, nmax);
    textureStore(dst_tex, vec2i(gid.xy), out_c);
}
)";

// Pass 1 (Temporal): Full GPU FSR 3.1-Class Temporal Super Resolution compute shader.
// Features:
//  - Dilated 3x3 closest-depth (Reverse-Z) velocity lookup eliminating thin-edge ghosting
//  - Sub-pixel jitter-compensated Lanczos-2 upsampling in Karis/Reinhard HDR tonemapped space
//  - Catmull-Rom 5-tap sharpened reprojection of persistent RGBA16Float history
//  - 3x3 YCoCg variance clipping (mu +/- gamma * sigma) + luminance-change reactive weight
//    + disocclusion detection + hard reset flush
//  - Sub-pixel proximity weighted exponential temporal accumulation + lock confidence output
static const char *kFsr3TemporalDepthPrefix = R"(
@group(0) @binding(2) var depth_tex: texture_depth_2d;
fn load_depth(c: vec2i) -> f32 {
    return textureLoad(depth_tex, c, 0);
}
)";

static const char *kFsr3TemporalFloatPrefix = R"(
@group(0) @binding(2) var depth_tex: texture_2d<f32>;
fn load_depth(c: vec2i) -> f32 {
    return textureLoad(depth_tex, c, 0).x;
}
)";

static const char *kFsr3TemporalBodyWgsl = R"(
struct Fsr3Params {
    dims: vec4u,   // inW, inH, outW, outH
    opts: vec4f,   // sharpness, jitterX, jitterY, reset (0 or 1)
    extra: vec4f,  // frameIndex, colorMode, motionScaleX, motionScaleY
};
@group(0) @binding(0) var<uniform> p: Fsr3Params;
@group(0) @binding(1) var color_tex: texture_2d<f32>;
// @binding(2) depth_tex is supplied by prefix (texture_depth_2d or texture_2d<f32>)
@group(0) @binding(3) var motion_tex: texture_2d<f32>;
@group(0) @binding(4) var history_prev: texture_2d<f32>;
@group(0) @binding(5) var lock_prev: texture_2d<f32>;
@group(0) @binding(6) var linear_samp: sampler;
@group(0) @binding(7) var history_out: texture_storage_2d<rgba16float, write>;
@group(0) @binding(8) var lock_out: texture_storage_2d<r32float, write>;
@group(0) @binding(9) var mid_out: texture_storage_2d<rgba16float, write>;

fn safe_f32(x: f32) -> f32 {
    return select(0.0, clamp(x, 0.0, 65504.0), x >= 0.0 && x <= 65504.0);
}

fn safe_rgb(c: vec3f) -> vec3f {
    return vec3f(safe_f32(c.r), safe_f32(c.g), safe_f32(c.b));
}

fn safe_mv(v: vec2f) -> vec2f {
    let x = select(0.0, clamp(v.x, -8192.0, 8192.0), v.x >= -8192.0 && v.x <= 8192.0);
    let y = select(0.0, clamp(v.y, -8192.0, 8192.0), v.y >= -8192.0 && v.y <= 8192.0);
    return vec2f(x, y);
}

fn luma_rec709(c: vec3f) -> f32 {
    return dot(c, vec3f(0.2126, 0.7152, 0.0722));
}

// Karis / Reinhard reversible HDR tonemap to prevent specular firefly flicker during accumulation.
fn tonemap_hdr(c: vec3f) -> vec3f {
    return c / (1.0 + luma_rec709(c));
}

fn inv_tonemap_hdr(c: vec3f) -> vec3f {
    let denom = max(1.0 - luma_rec709(c), 1e-4);
    return clamp(c / denom, vec3f(0.0), vec3f(65504.0));
}

fn rgb_to_ycocg(rgb: vec3f) -> vec3f {
    let y  =  0.25 * rgb.r + 0.5 * rgb.g + 0.25 * rgb.b;
    let co =  0.50 * rgb.r - 0.5 * rgb.b;
    let cg = -0.25 * rgb.r + 0.5 * rgb.g - 0.25 * rgb.b;
    return vec3f(y, co, cg);
}

fn ycocg_to_rgb(ycocg: vec3f) -> vec3f {
    let tmp = ycocg.x - ycocg.z;
    let r = tmp + ycocg.y;
    let g = ycocg.x + ycocg.z;
    let b = tmp - ycocg.y;
    return max(vec3f(r, g, b), vec3f(0.0));
}

fn lanczos2(x: f32) -> f32 {
    let ax = abs(x);
    if (ax < 1e-4) { return 1.0; }
    if (ax >= 2.0) { return 0.0; }
    let pix = 3.14159265359 * ax;
    return (sin(pix) / pix) * (sin(pix * 0.5) / (pix * 0.5));
}

// Ray-AABB variance clip in YCoCg space (preserves chroma while removing ghosting).
fn clip_ycocg_aabb(box_min: vec3f, box_max: vec3f, hist: vec3f) -> vec3f {
    let center = 0.5 * (box_max + box_min);
    let extents = max(0.5 * (box_max - box_min), vec3f(1e-4));
    let offset = hist - center;
    let ts = abs(offset / extents);
    let max_t = max(ts.x, max(ts.y, ts.z));
    if (max_t > 1.0) {
        return center + offset / max_t;
    }
    return hist;
}

// Catmull-Rom 5-tap sharpened reprojection of persistent RGBA16Float history texture.
fn sample_history_catmull_rom(sample_pos: vec2f, out_size: vec2f) -> vec4f {
    let inv_size = vec2f(1.0) / out_size;
    let uv_min = vec2f(0.5) * inv_size;
    let uv_max = vec2f(1.0) - uv_min;

    let tc1 = floor(sample_pos - vec2f(0.5)) + vec2f(0.5);
    let f = sample_pos - tc1;
    let f2 = f * f;
    let f3 = f2 * f;

    let w0 = f2 - 0.5 * (f3 + f);
    let w1 = 1.5 * f3 - 2.5 * f2 + vec2f(1.0);
    let w3 = 0.5 * (f3 - f2);
    let w2 = vec2f(1.0) - w0 - w1 - w3;

    let w12 = w1 + w2;
    let offset12 = w2 / max(w12, vec2f(1e-5));

    let tc0  = clamp((tc1 - vec2f(1.0)) * inv_size, uv_min, uv_max);
    let tc3  = clamp((tc1 + vec2f(2.0)) * inv_size, uv_min, uv_max);
    let tc12 = clamp((tc1 + offset12) * inv_size, uv_min, uv_max);

    let s0 = textureSampleLevel(history_prev, linear_samp, vec2f(tc12.x, tc0.y), 0.0);
    let s1 = textureSampleLevel(history_prev, linear_samp, vec2f(tc0.x,  tc12.y), 0.0);
    let s2 = textureSampleLevel(history_prev, linear_samp, vec2f(tc12.x, tc12.y), 0.0);
    let s3 = textureSampleLevel(history_prev, linear_samp, vec2f(tc3.x,  tc12.y), 0.0);
    let s4 = textureSampleLevel(history_prev, linear_samp, vec2f(tc12.x, tc3.y), 0.0);

    let cw0 = w12.x * w0.y;
    let cw1 = w0.x  * w12.y;
    let cw2 = w12.x * w12.y;
    let cw3 = w3.x  * w12.y;
    let cw4 = w12.x * w3.y;
    let csum = cw0 + cw1 + cw2 + cw3 + cw4;
    let res = (s0 * cw0 + s1 * cw1 + s2 * cw2 + s3 * cw3 + s4 * cw4) / max(csum, 1e-5);
    return vec4f(safe_rgb(res.rgb), clamp(select(0.0, res.a, res.a == res.a), 0.0, 16.0));
}

@compute @workgroup_size(8, 8)
fn fsr3_temporal_accumulate(@builtin(global_invocation_id) gid: vec3u) {
    if (gid.x >= p.dims.z || gid.y >= p.dims.w) { return; }

    let in_size = vec2f(f32(p.dims.x), f32(p.dims.y));
    let out_size = vec2f(f32(p.dims.z), f32(p.dims.w));
    let max_in = vec2i(i32(p.dims.x) - 1, i32(p.dims.y) - 1);
    let max_out = vec2i(i32(p.dims.z) - 1, i32(p.dims.w) - 1);
    let scale_out_to_in = in_size / out_size;
    let scale_in_to_out = out_size / in_size;

    // 1. Sub-pixel jitter-compensated coordinate in input space
    let jitter = vec2f(p.opts.y, p.opts.z);
    let unjittered_src = (vec2f(gid.xy) + vec2f(0.5)) * scale_out_to_in - vec2f(0.5);
    let src_pos = unjittered_src + jitter;
    let center_in = clamp(vec2i(round(src_pos)), vec2i(0), max_in);

    // 2. Dilated 3x3 closest-depth velocity lookup (Reverse-Z: max depth == closest foreground)
    var best_coord = center_in;
    var best_depth = -1.0;
    var min_depth = 2.0;
    for (var dy = -1; dy <= 1; dy = dy + 1) {
        for (var dx = -1; dx <= 1; dx = dx + 1) {
            let c = clamp(center_in + vec2i(dx, dy), vec2i(0), max_in);
            let d = load_depth(c);
            let fd = select(0.0, d, d == d);
            if (fd > best_depth) {
                best_depth = fd;
                best_coord = c;
            }
            min_depth = min(min_depth, fd);
        }
    }
    let depth_edge = abs(best_depth - min_depth);
    let mv_in = safe_mv(textureLoad(motion_tex, best_coord, 0).xy) * vec2f(p.extra.z, p.extra.w);
    let mv_out = mv_in * scale_in_to_out;
    let prev_pos_out = vec2f(gid.xy) + vec2f(0.5) + mv_out;

    // 3. Sub-pixel jitter-compensated 4x4 Lanczos-2 upsampling in Karis/Reinhard tonemapped HDR space
    let base = vec2i(floor(src_pos));
    let frac = src_pos - floor(src_pos);
    var acc_tm = vec3f(0.0);
    var acc_a = 0.0;
    var wsum = 0.0;
    var nmin_tm = vec3f(1e9);
    var nmax_tm = vec3f(-1e9);
    for (var dy = -1; dy <= 2; dy = dy + 1) {
        let wy = lanczos2(f32(dy) - frac.y);
        for (var dx = -1; dx <= 2; dx = dx + 1) {
            let wx = lanczos2(f32(dx) - frac.x);
            let coord = clamp(base + vec2i(dx, dy), vec2i(0), max_in);
            let raw = textureLoad(color_tex, coord, 0);
            let tm = tonemap_hdr(safe_rgb(raw.rgb));
            if (dx >= 0 && dx <= 1 && dy >= 0 && dy <= 1) {
                nmin_tm = min(nmin_tm, tm);
                nmax_tm = max(nmax_tm, tm);
            }
            let w = wx * wy;
            acc_tm = acc_tm + tm * w;
            acc_a = acc_a + clamp(select(1.0, raw.a, raw.a == raw.a), 0.0, 1.0) * w;
            wsum = wsum + w;
        }
    }
    var cur_tm = select(nmin_tm, acc_tm / wsum, abs(wsum) > 1e-5);
    cur_tm = clamp(cur_tm, nmin_tm, nmax_tm);
    let cur_alpha = select(1.0, clamp(acc_a / wsum, 0.0, 1.0), abs(wsum) > 1e-5);

    // Sub-pixel proximity of current jittered input texel to this output pixel
    // (1.0 on exact sample alignment, decaying rapidly when halfway between input texels).
    let sub_delta = src_pos - round(src_pos);
    let sub_dist2 = dot(sub_delta, sub_delta);
    let sample_prox = exp(-10.0 * sub_dist2);

    // 4. 3x3 YCoCg neighborhood moments (mu, sigma) in tonemapped HDR space
    var m1 = vec3f(0.0);
    var m2 = vec3f(0.0);
    for (var dy = -1; dy <= 1; dy = dy + 1) {
        for (var dx = -1; dx <= 1; dx = dx + 1) {
            let c = clamp(center_in + vec2i(dx, dy), vec2i(0), max_in);
            let s_tm = tonemap_hdr(safe_rgb(textureLoad(color_tex, c, 0).rgb));
            let s_yc = rgb_to_ycocg(s_tm);
            m1 = m1 + s_yc;
            m2 = m2 + s_yc * s_yc;
        }
    }
    let mu = m1 / 9.0;
    let sigma = sqrt(max(m2 / 9.0 - mu * mu, vec3f(0.0)));
    let cur_yc = rgb_to_ycocg(cur_tm);

    // 5. Reprojection bounds check, reset flush, variance clipping & reactive disocclusion
    let in_bounds = prev_pos_out.x >= 0.0 && prev_pos_out.y >= 0.0
                 && prev_pos_out.x <= out_size.x && prev_pos_out.y <= out_size.y;
    let is_reset = (p.opts.w > 0.5) || !in_bounds;

    var accum_tm = cur_tm;
    var new_samples = 0.04 + 0.96 * sample_prox;
    var new_lock = 0.35 * sample_prox;

    if (!is_reset) {
        let hist_raw = sample_history_catmull_rom(prev_pos_out, out_size);
        let hist_tm = tonemap_hdr(hist_raw.rgb);
        let hist_yc = rgb_to_ycocg(hist_tm);
        let prev_samples = clamp(hist_raw.a, 0.0, 12.0);
        let prev_lock_raw = textureLoad(lock_prev, clamp(vec2i(floor(prev_pos_out)), vec2i(0), max_out), 0).r;
        let prev_lock = clamp(select(0.0, prev_lock_raw, prev_lock_raw == prev_lock_raw), 0.0, 1.0);

        let motion_mag = length(mv_out);
        let lum_cur = max(cur_yc.x, 1e-4);
        let lum_hist = max(hist_yc.x, 1e-4);
        let lum_diff = abs(lum_cur - lum_hist) / max(lum_cur, lum_hist);

        // Excess outside tight 3x3 variance envelope indicates disocclusion or abrupt lighting change
        let box_ext_tight = max(1.25 * sigma, vec3f(0.015));
        let box_excess = max(abs(hist_yc - mu) - box_ext_tight, vec3f(0.0));
        let excess_mag = length(box_excess);

        // Gate luminance-change reactivity by sub-pixel sample proximity so off-center interpolation
        // on static sub-pixel edges preserves converged high-resolution detail while true temporal
        // lighting changes, motion, and variance-box violations react immediately.
        let reactive = clamp(
            smoothstep(0.15, 0.55, lum_diff) * sample_prox * 0.75
          + smoothstep(0.04, 0.25, excess_mag) * 0.90
          + smoothstep(0.50, 6.00, motion_mag) * 0.35,
            0.0, 1.0
        );
        let disoccluded = (excess_mag > 0.22 && (motion_mag > 0.25 || depth_edge > 0.015))
                       || (excess_mag > 0.35);

        // Adaptive variance clip width: tight (1.0) on motion/disocclusion to eliminate ghosting,
        // wider (2.0) on static converged regions so sub-pixel super-resolution detail survives!
        let gamma = mix(2.0, 1.0, max(reactive, select(0.0, 1.0, disoccluded)));
        let clip_min = mu - gamma * sigma;
        let clip_max = mu + gamma * sigma;
        let hist_clipped_yc = clip_ycocg_aabb(clip_min, clip_max, hist_yc);
        let hist_clipped_tm = ycocg_to_rgb(hist_clipped_yc);

        let prev_eff = select(prev_samples * (1.0 - 0.85 * reactive), 0.0, disoccluded);
        let cur_w = max(0.02, sample_prox) + 0.75 * reactive;
        let alpha = clamp(cur_w / max(prev_eff + cur_w, 1e-4), 0.015, 1.0);

        accum_tm = mix(hist_clipped_tm, cur_tm, alpha);
        new_samples = min(prev_eff + cur_w, 12.0);
        new_lock = select(clamp(prev_lock * (1.0 - 0.65 * reactive) + 0.25 * sample_prox, 0.0, 1.0), 0.15, disoccluded);
    }

    let accum_rgb = inv_tonemap_hdr(accum_tm);
    textureStore(history_out, vec2i(gid.xy), vec4f(accum_rgb, new_samples));
    textureStore(lock_out, vec2i(gid.xy), vec4f(new_lock, 0.0, 0.0, 1.0));
    textureStore(mid_out, vec2i(gid.xy), vec4f(accum_rgb, cur_alpha));
}
)";

// Pass 2 (render target output): AMD FidelityFX RCAS contrast-adaptive sharpening (HDR-safe).
static const char *kRcasPresentWgsl = R"(
struct UpscaleParams {
    dims: vec4u,
    opts: vec4f,
};
@group(0) @binding(0) var<uniform> p: UpscaleParams;
@group(0) @binding(1) var mid_tex: texture_2d<f32>;

@vertex fn vs(@builtin(vertex_index) vi: u32) -> @builtin(position) vec4f {
    let uv = vec2f(f32((vi << 1u) & 2u), f32(vi & 2u));
    return vec4f(uv * 2.0 - vec2f(1.0), 0.0, 1.0);
}

fn safe_f32(x: f32) -> f32 {
    return select(0.0, clamp(x, 0.0, 65504.0), x >= 0.0 && x <= 65504.0);
}

fn safe_rgb(c: vec3f) -> vec3f {
    return vec3f(safe_f32(c.r), safe_f32(c.g), safe_f32(c.b));
}

fn rcas_luma(c: vec3f) -> f32 {
    return 0.5 * c.g + 0.25 * (c.r + c.b);
}

@fragment fn fs(@builtin(position) pos: vec4f) -> @location(0) vec4f {
    let coord = vec2i(pos.xy);
    let max_c = vec2i(i32(p.dims.z) - 1, i32(p.dims.w) - 1);
    let e_raw = textureLoad(mid_tex, clamp(coord, vec2i(0), max_c), 0);
    let e_rgb = safe_rgb(e_raw.rgb);
    let e_a = clamp(select(1.0, e_raw.a, e_raw.a == e_raw.a), 0.0, 1.0);
    let b = safe_rgb(textureLoad(mid_tex, clamp(coord + vec2i(0, -1), vec2i(0), max_c), 0).rgb);
    let d = safe_rgb(textureLoad(mid_tex, clamp(coord + vec2i(-1, 0), vec2i(0), max_c), 0).rgb);
    let f = safe_rgb(textureLoad(mid_tex, clamp(coord + vec2i(1, 0), vec2i(0), max_c), 0).rgb);
    let h = safe_rgb(textureLoad(mid_tex, clamp(coord + vec2i(0, 1), vec2i(0), max_c), 0).rgb);

    let lb = rcas_luma(b);
    let ld = rcas_luma(d);
    let le = rcas_luma(e_rgb);
    let lf = rcas_luma(f);
    let lh = rcas_luma(h);
    let mn = min(min(lb, ld), min(lf, lh));
    let mx = max(max(lb, ld), max(lf, lh));
    let mn_e = min(mn, le);
    let mx_e = max(mx, le);
    // HDR-safe RCAS lobe clamp (peak = max(1.0, mx_e) guarantees denominator <= -1e-4, never 0).
    let peak = max(1.0, mx_e);
    let hit_min = mn_e / max(4.0 * mx, 1e-4);
    let hit_max = (peak - mx_e) / min(4.0 * mn - 4.0 * peak, -1e-4);
    let lobe_rgb = max(-hit_min, hit_max);
    let sharp = clamp(p.opts.x, 0.0, 1.0);
    let lobe = max(-0.1875, min(lobe_rgb, 0.0)) * sharp;
    let rcp = 1.0 / (4.0 * lobe + 1.0);
    let rgb = clamp((lobe * (b + d + f + h) + e_rgb) * rcp, vec3f(0.0), vec3f(65504.0));
    return vec4f(rgb, e_a);
}
)";

struct Fsr3TemporalState {
    Texture historyTex[2];
    TextureView historyView[2];
    // Core WebGPU storage-compatible 1-channel float temporal lock / disocclusion mask (R32Float).
    Texture lockTex[2];
    TextureView lockView[2];
    ComputePipeline pipeDepth;
    ComputePipeline pipeFloat;
    U ping = 0u;
    U frameIndex = 0u;
    bool hasHistory = false;
    std::shared_ptr<void> vendorSession;
};

struct Fsr3Params {
    U dims[4];
    float opts[4];
    float extra[4];
};
static_assert(sizeof(Fsr3Params) == 48);

bool isDepthTextureFormat(TextureFormat fmt) {
    switch (fmt) {
    case TextureFormat::Depth16Unorm:
    case TextureFormat::Depth24Plus:
    case TextureFormat::Depth24PlusStencil8:
    case TextureFormat::Depth32Float:
    case TextureFormat::Depth32FloatStencil8:
        return true;
    default:
        return false;
    }
}

bool ensureRcasPresentPipeline(Context &c, TextureFormat outFmt) {
    if (!c.upscalePresentPipe || c.upscalePresentFmt != outFmt) {
        ShaderSourceWGSL src{};
        src.code = kRcasPresentWgsl;
        ShaderModuleDescriptor smd{};
        smd.nextInChain = &src;
        smd.label = "pe_upscale_rcas";
        auto sm = c.device.CreateShaderModule(&smd);
        ColorTargetState target{};
        target.format = outFmt;
        target.writeMask = ColorWriteMask::All;
        FragmentState fs{};
        fs.module = sm;
        fs.entryPoint = "fs";
        fs.targetCount = 1;
        fs.targets = &target;
        RenderPipelineDescriptor rpd{};
        rpd.label = "pe_upscale_rcas";
        rpd.vertex.module = sm;
        rpd.vertex.entryPoint = "vs";
        rpd.primitive.topology = PrimitiveTopology::TriangleList;
        rpd.fragment = &fs;
        c.upscalePresentPipe = c.device.CreateRenderPipeline(&rpd);
        c.upscalePresentFmt = outFmt;
        if (!c.upscalePresentPipe)
            return false;
    }
    return true;
}

bool ensureSpatialPipelines(Context &c, TextureFormat outFmt) {
    if (!c.upscaleEasuPipe) {
        ShaderSourceWGSL src{};
        src.code = kLanczosEasuWgsl;
        ShaderModuleDescriptor smd{};
        smd.nextInChain = &src;
        smd.label = "pe_upscale_lanczos2";
        auto sm = c.device.CreateShaderModule(&smd);
        ComputePipelineDescriptor cpd{};
        cpd.label = "pe_upscale_lanczos2";
        cpd.compute.module = sm;
        cpd.compute.entryPoint = "easu";
        c.upscaleEasuPipe = c.device.CreateComputePipeline(&cpd);
        if (!c.upscaleEasuPipe)
            return false;
    }
    return ensureRcasPresentPipeline(c, outFmt);
}

bool ensureSharedTargets(Context &c, UpscalerResource &u) {
    if (!u.midTex) {
        TextureDescriptor td{};
        td.label = "pe_upscale_mid";
        td.size = {u.outW, u.outH, 1};
        td.format = TextureFormat::RGBA16Float;
        td.usage = TextureUsage::StorageBinding | TextureUsage::TextureBinding;
        u.midTex = c.device.CreateTexture(&td);
        if (!u.midTex)
            return false;
        u.midView = u.midTex.CreateView();
    }
    if (!u.paramBuf) {
        BufferDescriptor bd{};
        bd.label = "pe_upscale_params";
        bd.size = sizeof(Fsr3Params);
        bd.usage = BufferUsage::Uniform | BufferUsage::CopyDst;
        u.paramBuf = c.device.CreateBuffer(&bd);
        if (!u.paramBuf)
            return false;
    }
    return true;
}

bool ensureFsr3TemporalResources(Context &c, UpscalerResource &u, Fsr3TemporalState &st, bool depthIsDepthFmt,
                                 TextureFormat outFmt) {
    if (!ensureSharedTargets(c, u))
        return false;
    if (!ensureRcasPresentPipeline(c, outFmt))
        return false;
    if (!c.upscaleLinearSampler) {
        SamplerDescriptor sd{};
        sd.label = "pe_upscale_linear";
        sd.addressModeU = AddressMode::ClampToEdge;
        sd.addressModeV = AddressMode::ClampToEdge;
        sd.addressModeW = AddressMode::ClampToEdge;
        sd.magFilter = FilterMode::Linear;
        sd.minFilter = FilterMode::Linear;
        sd.mipmapFilter = MipmapFilterMode::Nearest;
        c.upscaleLinearSampler = c.device.CreateSampler(&sd);
        if (!c.upscaleLinearSampler)
            return false;
    }
    for (int i = 0; i < 2; ++i) {
        if (!st.historyTex[i]) {
            TextureDescriptor td{};
            td.label = i == 0 ? "pe_fsr3_history_a" : "pe_fsr3_history_b";
            td.size = {u.outW, u.outH, 1};
            td.format = TextureFormat::RGBA16Float;
            td.usage = TextureUsage::StorageBinding | TextureUsage::TextureBinding;
            st.historyTex[i] = c.device.CreateTexture(&td);
            if (!st.historyTex[i])
                return false;
            st.historyView[i] = st.historyTex[i].CreateView();
        }
        if (!st.lockTex[i]) {
            TextureDescriptor td{};
            td.label = i == 0 ? "pe_fsr3_lock_a" : "pe_fsr3_lock_b";
            td.size = {u.outW, u.outH, 1};
            td.format = TextureFormat::R32Float;
            td.usage = TextureUsage::StorageBinding | TextureUsage::TextureBinding;
            st.lockTex[i] = c.device.CreateTexture(&td);
            if (!st.lockTex[i])
                return false;
            st.lockView[i] = st.lockTex[i].CreateView();
        }
    }
    ComputePipeline &pipe = depthIsDepthFmt ? st.pipeDepth : st.pipeFloat;
    if (!pipe) {
        std::string wgsl;
        wgsl.reserve(7168);
        wgsl.append(depthIsDepthFmt ? kFsr3TemporalDepthPrefix : kFsr3TemporalFloatPrefix);
        wgsl.append(kFsr3TemporalBodyWgsl);
        ShaderSourceWGSL src{};
        src.code = wgsl.c_str();
        ShaderModuleDescriptor smd{};
        smd.nextInChain = &src;
        smd.label = depthIsDepthFmt ? "pe_fsr3_temporal_depth" : "pe_fsr3_temporal_float";
        auto sm = c.device.CreateShaderModule(&smd);
        ComputePipelineDescriptor cpd{};
        cpd.label = smd.label;
        cpd.compute.module = sm;
        cpd.compute.entryPoint = "fsr3_temporal_accumulate";
        pipe = c.device.CreateComputePipeline(&cpd);
        if (!pipe)
            return false;
    }
    return true;
}

int encodeRcasPresent(Job &j, UpscalerResource &u, const Texture &outputTex, TextureFormat outFmt) {
    auto &c = j.c;
    auto &enc = j.commands();
    const bool directRT = (outputTex.GetUsage() & TextureUsage::RenderAttachment) != TextureUsage::None;
    Texture renderTarget = outputTex;
    if (!directRT) {
        TextureDescriptor td{};
        td.label = "pe_upscale_rt_stage";
        td.size = {u.outW, u.outH, 1};
        td.format = outFmt;
        td.usage = TextureUsage::RenderAttachment | TextureUsage::CopySrc;
        renderTarget = c.device.CreateTexture(&td);
        if (!renderTarget)
            return j.fail("could not allocate upscaler staging render target");
    }
    {
        auto dstView = renderTarget.CreateView();
        BindGroupEntry entries[2]{};
        entries[0].binding = 0;
        entries[0].buffer = u.paramBuf;
        entries[0].size = 32; // UpscaleParams: dims (vec4u) + opts (vec4f)
        entries[1].binding = 1;
        entries[1].textureView = u.midView;
        BindGroupDescriptor bgd{};
        bgd.layout = c.upscalePresentPipe.GetBindGroupLayout(0);
        bgd.entryCount = 2;
        bgd.entries = entries;
        auto bg = c.device.CreateBindGroup(&bgd);

        RenderPassColorAttachment ca{};
        ca.view = dstView;
        ca.loadOp = LoadOp::Clear;
        ca.storeOp = StoreOp::Store;
        RenderPassDescriptor rpd{};
        rpd.label = "upscale_rcas";
        rpd.colorAttachmentCount = 1;
        rpd.colorAttachments = &ca;
        auto pass = enc.BeginRenderPass(&rpd);
        pass.SetPipeline(c.upscalePresentPipe);
        pass.SetBindGroup(0, bg);
        pass.Draw(3, 1, 0, 0);
        pass.End();
    }
    if (!directRT) {
        TexelCopyTextureInfo s{}, d{};
        s.texture = renderTarget;
        d.texture = outputTex;
        Extent3D ext{u.outW, u.outH, 1};
        enc.CopyTextureToTexture(&s, &d, &ext);
    }
    return 0;
}

int dispatchComputeSpatial(Job &j, UpscalerResource &u, const Texture &colorTex, const Texture &outputTex,
                           float jitterX, float jitterY, float sharpness) {
    auto &c = j.c;
    const TextureFormat outFmt = outputTex.GetFormat();
    if (!ensureSpatialPipelines(c, outFmt))
        return j.fail("could not compile GPU Lanczos+RCAS upscaler pipelines");
    if (!ensureSharedTargets(c, u))
        return j.fail("could not allocate spatial upscaler resources");

    Fsr3Params params{
        {u.inW, u.inH, u.outW, u.outH},
        {sharpness, jitterX, jitterY, float(u.mode)},
        {0.0f, float(u.mode), 1.0f, 1.0f},
    };
    c.queue.WriteBuffer(u.paramBuf, 0, &params, sizeof(params));

    const auto t0 = std::chrono::steady_clock::now();
    auto &enc = j.commands();

    // Pass 1: Lanczos-2 anti-ringing upscale
    {
        auto srcView = colorTex.CreateView();
        BindGroupEntry entries[3]{};
        entries[0].binding = 0;
        entries[0].buffer = u.paramBuf;
        entries[0].size = 32;
        entries[1].binding = 1;
        entries[1].textureView = srcView;
        entries[2].binding = 2;
        entries[2].textureView = u.midView;
        BindGroupDescriptor bgd{};
        bgd.layout = c.upscaleEasuPipe.GetBindGroupLayout(0);
        bgd.entryCount = 3;
        bgd.entries = entries;
        auto bg = c.device.CreateBindGroup(&bgd);
        ComputePassDescriptor cpd{};
        cpd.label = "upscale_lanczos2";
        auto pass = enc.BeginComputePass(&cpd);
        pass.SetPipeline(c.upscaleEasuPipe);
        pass.SetBindGroup(0, bg);
        pass.DispatchWorkgroups((u.outW + 7u) / 8u, (u.outH + 7u) / 8u, 1u);
        pass.End();
    }

    // Pass 2: RCAS sharpening into outputTex
    if (int rc = encodeRcasPresent(j, u, outputTex, outFmt); rc != 0)
        return rc;

    u.lastGpuNs = std::max<Q>(1u, nanos(t0));
    ++u.dispatches;
    return 0;
}

int dispatchFsr3Temporal(Job &j, UpscalerResource &u, Fsr3TemporalState &st, const Texture &colorTex,
                         const Texture &depthTex, const Texture &motionTex, const Texture &outputTex,
                         float jitterX, float jitterY, bool reset, float sharpness) {
    if (!depthTex || !motionTex)
        return dispatchComputeSpatial(j, u, colorTex, outputTex, jitterX, jitterY, sharpness);

    auto &c = j.c;
    const TextureFormat outFmt = outputTex.GetFormat();
    const bool depthIsDepth = isDepthTextureFormat(depthTex.GetFormat());
    if (!ensureFsr3TemporalResources(c, u, st, depthIsDepth, outFmt))
        return j.fail("could not compile or allocate GPU FSR 3.1 Temporal upscaler resources");

    const bool effectiveReset = reset || !st.hasHistory;
    if (effectiveReset)
        st.frameIndex = 0u;

    // Upload per-dispatch uniform parameters via staging copy on the command encoder so multiple
    // back-to-back dispatches inside one command buffer each see their own jitter & reset flags!
    Fsr3Params params{
        {u.inW, u.inH, u.outW, u.outH},
        {sharpness, jitterX, jitterY, effectiveReset ? 1.0f : 0.0f},
        {float(st.frameIndex), float(u.mode), 1.0f, 1.0f},
    };
    BufferDescriptor stageBd{};
    stageBd.label = "pe_fsr3_param_stage";
    stageBd.size = sizeof(Fsr3Params);
    stageBd.usage = BufferUsage::CopySrc | BufferUsage::CopyDst;
    auto stageBuf = c.device.CreateBuffer(&stageBd);
    if (!stageBuf)
        return j.fail("could not allocate FSR 3.1 parameter staging buffer");
    c.queue.WriteBuffer(stageBuf, 0, &params, sizeof(params));

    const auto t0 = std::chrono::steady_clock::now();
    auto &enc = j.commands();
    enc.CopyBufferToBuffer(stageBuf, 0, u.paramBuf, 0, sizeof(Fsr3Params));

    const U curIdx = st.ping & 1u;
    const U prevIdx = curIdx ^ 1u;

    // Pass 1: GPU FSR 3.1 Temporal Accumulation compute
    {
        auto colorView = colorTex.CreateView();
        TextureView depthView;
        if (depthIsDepth) {
            TextureViewDescriptor dvd{};
            dvd.aspect = TextureAspect::DepthOnly;
            depthView = depthTex.CreateView(&dvd);
        } else {
            depthView = depthTex.CreateView();
        }
        auto motionView = motionTex.CreateView();

        ComputePipeline &pipe = depthIsDepth ? st.pipeDepth : st.pipeFloat;
        BindGroupEntry entries[10]{};
        entries[0].binding = 0;
        entries[0].buffer = u.paramBuf;
        entries[0].size = sizeof(Fsr3Params);
        entries[1].binding = 1;
        entries[1].textureView = colorView;
        entries[2].binding = 2;
        entries[2].textureView = depthView;
        entries[3].binding = 3;
        entries[3].textureView = motionView;
        entries[4].binding = 4;
        entries[4].textureView = st.historyView[prevIdx];
        entries[5].binding = 5;
        entries[5].textureView = st.lockView[prevIdx];
        entries[6].binding = 6;
        entries[6].sampler = c.upscaleLinearSampler;
        entries[7].binding = 7;
        entries[7].textureView = st.historyView[curIdx];
        entries[8].binding = 8;
        entries[8].textureView = st.lockView[curIdx];
        entries[9].binding = 9;
        entries[9].textureView = u.midView;

        BindGroupDescriptor bgd{};
        bgd.layout = pipe.GetBindGroupLayout(0);
        bgd.entryCount = 10;
        bgd.entries = entries;
        auto bg = c.device.CreateBindGroup(&bgd);

        ComputePassDescriptor cpd{};
        cpd.label = "fsr3_temporal_accumulate";
        auto pass = enc.BeginComputePass(&cpd);
        pass.SetPipeline(pipe);
        pass.SetBindGroup(0, bg);
        pass.DispatchWorkgroups((u.outW + 7u) / 8u, (u.outH + 7u) / 8u, 1u);
        pass.End();
    }

    // Pass 2: AMD RCAS contrast-adaptive sharpening into outputTex
    if (int rc = encodeRcasPresent(j, u, outputTex, outFmt); rc != 0)
        return rc;

    st.ping = prevIdx;
    st.hasHistory = true;
    ++st.frameIndex;
    u.lastGpuNs = std::max<Q>(1u, nanos(t0));
    ++u.dispatches;
    return 0;
}

} // namespace

DRIVER(create_upscaler, U id, U kind, U inW, U inH, U outW, U outH, U colorFmt, U depthFmt, U motionFmt,
       U mode) {
    JOB;
    if (!inW || !inH || outW < inW || outH < inH || colorFmt == 255u)
        return j.fail("invalid upscaler dimensions or color format");
    if (outW > c.limits.maxTextureDimension2D || outH > c.limits.maxTextureDimension2D)
        return j.fail("upscaler output exceeds maxTextureDimension2D");

    // Advertise cross-vendor upscaler features (always includes FEAT_UPSCALE_FSR3 when device is ready).
    c.info.features |= upscaler_vendors::queryVendorFeatures(c);

    auto u = std::make_shared<UpscalerResource>();
    u->id = id;
    u->requestedKind = kind;
    u->inW = inW;
    u->inH = inH;
    u->outW = outW;
    u->outH = outH;
    u->colorFmt = colorFmt;
    u->depthFmt = depthFmt;
    u->motionFmt = motionFmt;
    u->mode = mode;

    const U resolved = upscaler_vendors::resolveProvider(c, kind);

    // 1. Native Apple Silicon MetalFX Spatial (1) or Temporal (2)
    if (resolved == kKindMetalFxSpatial || resolved == kKindMetalFxTemporal) {
        std::string nativeErr;
        // surface_apple.mm checks u.requestedKind == 2u to distinguish Temporal vs Spatial.
        u->requestedKind = resolved;
        const bool ok = platform::createNativeUpscaler(c, *u, nativeErr);
        u->requestedKind = kind;
        if (ok) {
            c.storeSlot(id, std::move(u));
            return 0;
        }
        // Format or platform unsupported by MetalFX: fall back cleanly to GPU FSR 3.1 Temporal or Spatial.
        if (resolved == kKindMetalFxSpatial) {
            u->activeProvider = kKindFsrSpatial;
            c.storeSlot(id, std::move(u));
            return 0;
        }
    }

    // 2. Spatial Lanczos-2 + RCAS (3)
    if (resolved == kKindFsrSpatial) {
        u->activeProvider = kKindFsrSpatial;
        c.storeSlot(id, std::move(u));
        return 0;
    }

    // 3. Temporal cross-vendor path: DLSS 4 (5), XeSS 2 (6), or GPU FSR 3.1 Temporal (4)
    auto st = std::make_shared<Fsr3TemporalState>();
    if (resolved == kKindDlss4 || resolved == kKindXess2 || resolved == kKindFsr3Temporal) {
        st->vendorSession = upscaler_vendors::createVendorSession(c, *u, resolved);
    }
    u->activeProvider = (resolved == kKindDlss4 || resolved == kKindXess2) ? resolved : kKindFsr3Temporal;
    u->nativeState = std::move(st);
    c.storeSlot(id, std::move(u));
    return 0;
}

DRIVER(dispatch_upscaler, U id, U colorTexId, U depthTexId, U motionTexId, U exposureTexId, U outputTexId,
       float jitterX, float jitterY, U reset, float sharpness) {
    JOB;
    if (j.render || j.compute)
        return j.fail("OP_DISPATCH_UPSCALER must be recorded outside render/compute passes");
    auto *upPtr = c.getRef<std::shared_ptr<UpscalerResource>>(id);
    if (!upPtr || !*upPtr)
        return 1;
    auto &u = **upPtr;
    auto colorTex = c.get<Texture>(colorTexId);
    auto outputTex = c.get<Texture>(outputTexId);
    if (!colorTex || !outputTex)
        return 1;
    if (colorTex.GetWidth() != u.inW || colorTex.GetHeight() != u.inH)
        return j.fail("upscaler input texture dimensions do not match UpscalerDesc");
    if (outputTex.GetWidth() != u.outW || outputTex.GetHeight() != u.outH)
        return j.fail("upscaler output texture dimensions do not match UpscalerDesc");

    Texture depthTex = depthTexId ? c.get<Texture>(depthTexId) : Texture(nullptr);
    Texture motionTex = motionTexId ? c.get<Texture>(motionTexId) : Texture(nullptr);
    Texture exposureTex = exposureTexId ? c.get<Texture>(exposureTexId) : Texture(nullptr);
    if ((depthTexId && !depthTex) || (motionTexId && !motionTex) || (exposureTexId && !exposureTex))
        return 1;

    // Native Apple MetalFX Spatial (1) or Temporal (2)
    if ((u.activeProvider == kKindMetalFxSpatial || u.activeProvider == kKindMetalFxTemporal) && u.nativeState) {
        return platform::dispatchNativeUpscaler(j, u, colorTex, depthTex, motionTex, exposureTex, outputTex,
                                                jitterX, jitterY, reset != 0, sharpness);
    }

    // GPU FSR 3.1 Temporal (4) or dynamic vendor SDK (DLSS 4 = 5, XeSS 2 = 6) with seamless GPU FSR 3.1 fallback
    if ((u.activeProvider == kKindFsr3Temporal || u.activeProvider == kKindDlss4 ||
         u.activeProvider == kKindXess2) &&
        u.nativeState) {
        auto st = std::static_pointer_cast<Fsr3TemporalState>(u.nativeState);
        if (st->vendorSession &&
            upscaler_vendors::dispatchVendorSession(j, u, st->vendorSession.get(), colorTex, depthTex,
                                                    motionTex, exposureTex, outputTex, jitterX, jitterY,
                                                    reset != 0, sharpness)) {
            return 0;
        }
        return dispatchFsr3Temporal(j, u, *st, colorTex, depthTex, motionTex, outputTex, jitterX, jitterY,
                                    reset != 0, sharpness);
    }

    // Spatial Lanczos-2 + RCAS (3)
    return dispatchComputeSpatial(j, u, colorTex, outputTex, jitterX, jitterY, sharpness);
}

DRIVER(destroy_upscaler, U id) {
    JOB;
    c.eraseSlot(id);
    return 0;
}

extern "C" PE_WGPU_EXPORT int pe_wgpu_dawn_upscaler_stats(Q ctxId, U id, U *outProvider, Q *outLastGpuNs,
                                                          U *outDispatches) {
    auto c = find(ctxId);
    if (!c)
        return -1;
    std::lock_guard guard(c->lock);
    auto *slot = c->findSlot(id);
    if (!slot)
        return -2;
    auto *up = std::get_if<std::shared_ptr<UpscalerResource>>(slot);
    if (!up || !*up)
        return -2;
    if (outProvider)
        *outProvider = (*up)->activeProvider;
    if (outLastGpuNs)
        *outLastGpuNs = (*up)->lastGpuNs;
    if (outDispatches)
        *outDispatches = (*up)->dispatches;
    return 0;
}
