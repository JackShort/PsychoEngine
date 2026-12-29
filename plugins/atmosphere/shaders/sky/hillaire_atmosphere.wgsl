// Sebastien Hillaire (EGSR 2020) "A Scalable and Production Ready Sky and Atmosphere
// Rendering Technique" — Real-Time 4-LUT Multi-Scattering Atmosphere Compute Shaders.
//
// 4 Compute Passes (100% portable WGSL, zero extensions, uniform workgroup barriers):
//   1. cs_transmittance_lut      (256x64   Rgba16Float) — optical depth to space
//   2. cs_multiscatter_lut       (32x32    Rgba16Float) — 64-dir isotropic infinite-order f_ms = 1/(1 - F_ms)
//   3. cs_sky_view_lut           (192x108  Rgba16Float) — non-linear horizon-concentrated sky radiance
//   4. cs_aerial_perspective_lut (32x32x32 packed as 32x1024 Rgba16Float) — frustum inscatter + transmittance
//
// Units: kilometres (km) internally for crisp f32 planetary sphere intersection precision.

const PI: f32 = 3.14159265358979323846;
const INV_PI: f32 = 0.31830988618379067154;
const INV_4PI: f32 = 0.07957747154594766788;
const GOLDEN_ANGLE: f32 = 2.39996322972865332223;

const TRANSMITTANCE_W: f32 = 256.0;
const TRANSMITTANCE_H: f32 = 64.0;
const MULTISCATTER_RES: f32 = 32.0;
const SKY_VIEW_W: f32 = 192.0;
const SKY_VIEW_H: f32 = 108.0;
const AERIAL_RES: u32 = 32u;

struct HillaireMediumUniform {
    radii_scales: vec4f,    // [bottom_radius_km, top_radius_km, rayleigh_scale_h_km, mie_scale_h_km]
    rayleigh_g: vec4f,      // [rayleigh_scat.rgb, mie_phase_g]
    mie_scat_oz_alt: vec4f, // [mie_scat.rgb, ozone_altitude_km]
    mie_ext_oz_w: vec4f,    // [mie_ext.rgb, ozone_width_km]
    ozone_ms: vec4f,        // [ozone_abs.rgb, multi_scattering_factor]
    ground_sun: vec4f,      // [ground_albedo.rgb, sun_angular_radius_rad]
}

struct HillaireViewUniform {
    sun_dir_alt: vec4f,      // [sun_dir.xyz, camera_alt_km]
    solar_aerial: vec4f,     // [solar_illuminance.rgb, aerial_max_dist_km]
    cam_forward_fovx: vec4f, // [forward.xyz, tan_half_fov_x]
    cam_right_fovy: vec4f,   // [right.xyz, tan_half_fov_y]
    cam_up_pad: vec4f,       // [up.xyz, 0.0]
    sun_basis_x_pad: vec4f,  // [sun_horiz.x, 0.0, sun_horiz.z, 0.0]
}

struct MediumSample {
    rayleigh_scat: vec3f,
    mie_scat: vec3f,
    scattering: vec3f,
    extinction: vec3f,
}

@group(0) @binding(0) var<uniform> medium: HillaireMediumUniform;
@group(0) @binding(1) var<uniform> view: HillaireViewUniform;
@group(0) @binding(2) var linearClamp: sampler;
@group(0) @binding(3) var transmittanceTex: texture_2d<f32>;
@group(0) @binding(4) var multiScatterTex: texture_2d<f32>;
@group(0) @binding(5) var transmittanceOut: texture_storage_2d<rgba16float, write>;
@group(0) @binding(6) var multiScatterOut: texture_storage_2d<rgba16float, write>;
@group(0) @binding(7) var skyViewOut: texture_storage_2d<rgba16float, write>;
@group(0) @binding(8) var aerialVolumeOut: texture_storage_2d<rgba16float, write>;

fn fromSubUvsToUnit(u: f32, res: f32) -> f32 {
    return clamp((u - 0.5 / res) * (res / (res - 1.0)), 0.0, 1.0);
}

fn safeSqrt(x: f32) -> f32 {
    return sqrt(max(0.0, x));
}

fn sampleMedium(h_km: f32) -> MediumSample {
    let h = max(0.0, h_km);
    let r_dens = exp(-h / max(0.01, medium.radii_scales.z));
    let m_dens = exp(-h / max(0.01, medium.radii_scales.w));
    let oz_dens = max(0.0, 1.0 - abs(h - medium.mie_scat_oz_alt.w) / max(0.01, medium.mie_ext_oz_w.w));

    let r_scat = medium.rayleigh_g.xyz * r_dens;
    let m_scat = medium.mie_scat_oz_alt.xyz * m_dens;
    let m_ext = medium.mie_ext_oz_w.xyz * m_dens;
    let o_abs = medium.ozone_ms.xyz * oz_dens;

    var s: MediumSample;
    s.rayleigh_scat = r_scat;
    s.mie_scat = m_scat;
    s.scattering = r_scat + m_scat;
    s.extinction = r_scat + m_ext + o_abs;
    return s;
}

fn rayleighPhase(cos_theta: f32) -> f32 {
    return 3.0 * (1.0 + cos_theta * cos_theta) / (16.0 * PI);
}

fn hgPhase(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = max(1.0 + g2 - 2.0 * g * cos_theta, 1.0e-4);
    return (1.0 - g2) / (4.0 * PI * denom * sqrt(denom));
}

// Cancellation-free distance to exit the atmosphere top sphere from inside/on boundary (r <= rt).
fn rayDistToTop(r: f32, mu: f32, rt: f32) -> f32 {
    let b = r * mu;
    let neg_c = max(0.0, (rt - r) * (rt + r));
    let s = sqrt(b * b + neg_c);
    if (b < 0.0) {
        return s - b;
    }
    return neg_c / max(s + b, 1.0e-5);
}

fn rayDistToTopVec(o: vec3f, d: vec3f, rt: f32) -> f32 {
    let r = length(o);
    let mu = dot(o, d) / max(r, 1.0e-5);
    return rayDistToTop(r, mu, rt);
}

// Cancellation-free distance to hit the planet ground sphere from outside/on boundary (r >= rb).
fn rayDistToGroundVec(o: vec3f, d: vec3f, rb: f32) -> f32 {
    let b = dot(o, d);
    if (b >= 0.0) {
        return -1.0;
    }
    let r = length(o);
    let c = max(0.0, (r - rb) * (r + rb));
    let disc = b * b - c;
    if (disc < 0.0) {
        return -1.0;
    }
    let s = sqrt(disc);
    return c / max(-b + s, 1.0e-5);
}

fn transmittanceUvToRMu(uv: vec2f) -> vec2f {
    let rb = medium.radii_scales.x;
    let rt = medium.radii_scales.y;
    let h_max = safeSqrt((rt - rb) * (rt + rb));
    let x_mu = fromSubUvsToUnit(uv.x, TRANSMITTANCE_W);
    let x_r = fromSubUvsToUnit(uv.y, TRANSMITTANCE_H);
    let rho = h_max * x_r;
    let r = safeSqrt(rho * rho + rb * rb);
    let d_min = rt - r;
    let d_max = rho + h_max;
    let d = d_min + x_mu * (d_max - d_min);
    var mu = 1.0;
    if (d > 1.0e-5) {
        mu = clamp((h_max * h_max - rho * rho - d * d) / (2.0 * r * d), -1.0, 1.0);
    }
    return vec2f(r, mu);
}

fn rMuToTransmittanceUv(r: f32, mu: f32) -> vec2f {
    let rb = medium.radii_scales.x;
    let rt = medium.radii_scales.y;
    let h_max = safeSqrt((rt - rb) * (rt + rb));
    let rc = clamp(r, rb, rt);
    let rho = safeSqrt((rc - rb) * (rc + rb));
    let x_r = clamp(rho / max(h_max, 1.0e-5), 0.0, 1.0);
    let d_min = rt - rc;
    let d_max = rho + h_max;
    let d = rayDistToTop(rc, mu, rt);
    let x_mu = clamp((d - d_min) / max(d_max - d_min, 1.0e-5), 0.0, 1.0);
    return vec2f(
        (0.5 + x_mu * (TRANSMITTANCE_W - 1.0)) / TRANSMITTANCE_W,
        (0.5 + x_r * (TRANSMITTANCE_H - 1.0)) / TRANSMITTANCE_H,
    );
}

fn sampleTransmittanceLut(r: f32, mu: f32) -> vec3f {
    let uv = rMuToTransmittanceUv(r, mu);
    return textureSampleLevel(transmittanceTex, linearClamp, uv, 0.0).rgb;
}

fn sampleMultiScatterLut(r: f32, cos_sun_zenith: f32) -> vec3f {
    let rb = medium.radii_scales.x;
    let rt = medium.radii_scales.y;
    let u_unit = clamp(cos_sun_zenith * 0.5 + 0.5, 0.0, 1.0);
    let v_unit = clamp((r - rb) / max(rt - rb, 1.0e-4), 0.0, 1.0);
    let uv = vec2f(
        (0.5 + u_unit * (MULTISCATTER_RES - 1.0)) / MULTISCATTER_RES,
        (0.5 + v_unit * (MULTISCATTER_RES - 1.0)) / MULTISCATTER_RES,
    );
    return textureSampleLevel(multiScatterTex, linearClamp, uv, 0.0).rgb;
}

// Energy-conserving analytical step scatter integral: (s - s * exp(-ext * dt)) / ext
fn stepScatterIntegral(s: vec3f, ext: vec3f, tr: vec3f, dt: f32) -> vec3f {
    let tau = ext * dt;
    let small = tau < vec3f(1.0e-4);
    let exact = (s - s * tr) / max(ext, vec3f(1.0e-7));
    let taylor = s * dt * (vec3f(1.0) - 0.5 * tau);
    return select(exact, taylor, small);
}

// ============================================================================
// Pass 1: Transmittance LUT (256 x 64)
// ============================================================================

@compute @workgroup_size(8, 8, 1)
fn cs_transmittance_lut(@builtin(global_invocation_id) gid: vec3u) {
    if (gid.x >= 256u || gid.y >= 64u) {
        return;
    }
    let uv = (vec2f(gid.xy) + 0.5) / vec2f(TRANSMITTANCE_W, TRANSMITTANCE_H);
    let r_mu = transmittanceUvToRMu(uv);
    let r = r_mu.x;
    let mu = r_mu.y;
    let rb = medium.radii_scales.x;
    let rt = medium.radii_scales.y;

    let t_top = rayDistToTop(r, mu, rt);
    if (t_top <= 1.0e-5) {
        textureStore(transmittanceOut, gid.xy, vec4f(1.0));
        return;
    }
    let sin_t = safeSqrt(1.0 - mu * mu);
    let origin = vec3f(0.0, r, 0.0);
    let dir = vec3f(sin_t, mu, 0.0);
    let steps = 40u;
    let dt = t_top / f32(steps);
    var optical_depth = vec3f(0.0);
    for (var i = 0u; i < steps; i++) {
        let t = (f32(i) + 0.5) * dt;
        let p = origin + dir * t;
        let h = max(0.0, length(p) - rb);
        optical_depth += sampleMedium(h).extinction * dt;
    }
    let transmittance = exp(-optical_depth);
    textureStore(transmittanceOut, gid.xy, vec4f(clamp(transmittance, vec3f(0.0), vec3f(1.0)), 1.0));
}

// ============================================================================
// Pass 2: Isotropic Multiple-Scattering LUT (32 x 32, 64-dir workgroup reduction)
// ============================================================================

var<workgroup> shared_l2: array<vec3f, 64>;
var<workgroup> shared_fms: array<vec3f, 64>;

@compute @workgroup_size(64, 1, 1)
fn cs_multiscatter_lut(
    @builtin(workgroup_id) wid: vec3u,
    @builtin(local_invocation_index) tid: u32,
) {
    let rb = medium.radii_scales.x;
    let rt = medium.radii_scales.y;
    let u_unit = f32(wid.x) / (MULTISCATTER_RES - 1.0);
    let v_unit = f32(wid.y) / (MULTISCATTER_RES - 1.0);
    let cos_sun = clamp(u_unit * 2.0 - 1.0, -1.0, 1.0);
    let sin_sun = safeSqrt(1.0 - cos_sun * cos_sun);
    let sun_dir = vec3f(sin_sun, cos_sun, 0.0);
    let r = clamp(rb + v_unit * (rt - rb), rb + 0.001, rt - 0.001);
    let origin = vec3f(0.0, r, 0.0);

    // Uniform 64-point Fibonacci sphere direction for this thread
    let y = 1.0 - 2.0 * (f32(tid) + 0.5) / 64.0;
    let rad = safeSqrt(1.0 - y * y);
    let phi = f32(tid) * GOLDEN_ANGLE;
    let dir = vec3f(cos(phi) * rad, y, sin(phi) * rad);

    let t_top = rayDistToTopVec(origin, dir, rt);
    let t_ground = rayDistToGroundVec(origin, dir, rb);
    let hits_ground = t_ground >= 0.0 && t_ground < t_top;
    let t_max = select(t_top, t_ground, hits_ground);

    let steps = 20u;
    let dt = t_max / f32(steps);
    var throughput = vec3f(1.0);
    var l_ray = vec3f(0.0);
    var f_ray = vec3f(0.0);

    for (var i = 0u; i < steps; i++) {
        let t = (f32(i) + 0.5) * dt;
        let p = origin + dir * t;
        let pr = length(p);
        let h = max(0.0, pr - rb);
        let m = sampleMedium(h);
        let tr = exp(-m.extinction * dt);
        let sint = stepScatterIntegral(m.scattering, m.extinction, tr, dt);

        f_ray += throughput * sint;

        let up = p / max(pr, 1.0e-5);
        let mu_s = dot(up, sun_dir);
        let sun_vis = select(1.0, 0.0, rayDistToGroundVec(p, sun_dir, rb) >= 0.0);
        let t_sun = sampleTransmittanceLut(pr, mu_s);
        l_ray += throughput * sint * t_sun * (INV_4PI * sun_vis);

        throughput *= tr;
    }

    if (hits_ground && t_max > 0.0) {
        let pg = origin + dir * t_max;
        let ng = normalize(pg);
        let ndl = max(0.0, dot(ng, sun_dir));
        let t_sun_g = sampleTransmittanceLut(rb, ndl);
        l_ray += throughput * t_sun_g * (medium.ground_sun.xyz * INV_PI * ndl);
    }

    shared_l2[tid] = l_ray * (1.0 / 64.0);
    shared_fms[tid] = f_ray * (1.0 / 64.0);
    workgroupBarrier();

    for (var stride = 32u; stride > 0u; stride >>= 1u) {
        if (tid < stride) {
            shared_l2[tid] += shared_l2[tid + stride];
            shared_fms[tid] += shared_fms[tid + stride];
        }
        workgroupBarrier();
    }

    if (tid == 0u) {
        let l_2nd = max(shared_l2[0], vec3f(0.0));
        let f_ms = clamp(shared_fms[0], vec3f(0.0), vec3f(0.99));
        let psi_ms = l_2nd / (vec3f(1.0) - f_ms);
        textureStore(multiScatterOut, wid.xy, vec4f(min(psi_ms, vec3f(65000.0)), 1.0));
    }
}

// ============================================================================
// Pass 3: Sky-View LUT (192 x 108, non-linear horizon-concentrated latitude)
// ============================================================================

fn integrateAtmosphereRay(
    origin: vec3f,
    dir: vec3f,
    sun_dir: vec3f,
    t_max_limit: f32,
    steps: u32,
    include_ground: bool,
) -> vec4f {
    let rb = medium.radii_scales.x;
    let rt = medium.radii_scales.y;
    let t_top = rayDistToTopVec(origin, dir, rt);
    if (t_top <= 1.0e-5) {
        return vec4f(0.0, 0.0, 0.0, 1.0);
    }
    let t_ground = rayDistToGroundVec(origin, dir, rb);
    let hits_ground = t_ground >= 0.0 && t_ground < t_top;
    var t_max = select(t_top, t_ground, hits_ground);
    let clipped_to_scene = t_max_limit > 0.0 && t_max_limit < t_max;
    if (clipped_to_scene) {
        t_max = t_max_limit;
    }

    let cos_theta = dot(dir, sun_dir);
    let p_r = rayleighPhase(cos_theta);
    let p_m = hgPhase(cos_theta, medium.rayleigh_g.w);
    let ms_gain = medium.ozone_ms.w;

    var throughput = vec3f(1.0);
    var inscatter = vec3f(0.0);
    var t_prev = 0.0;
    let inv_steps = 1.0 / f32(steps);

    for (var i = 0u; i < steps; i++) {
        let u1 = f32(i + 1u) * inv_steps;
        let t_next = t_max * mix(u1, u1 * u1, 0.35);
        let dt = max(t_next - t_prev, 1.0e-5);
        let t_mid = 0.5 * (t_prev + t_next);
        t_prev = t_next;

        let p = origin + dir * t_mid;
        let pr = length(p);
        let h = max(0.0, pr - rb);
        let m = sampleMedium(h);
        let tr = exp(-m.extinction * dt);

        let up = p / max(pr, 1.0e-5);
        let mu_s = dot(up, sun_dir);
        let sun_vis = select(1.0, 0.0, rayDistToGroundVec(p, sun_dir, rb) >= 0.0);
        let t_sun = sampleTransmittanceLut(pr, mu_s);
        let psi_ms = sampleMultiScatterLut(pr, mu_s);

        let single_s = (m.rayleigh_scat * p_r + m.mie_scat * p_m) * (t_sun * sun_vis);
        let multi_s = m.scattering * (psi_ms * ms_gain);
        let sint = stepScatterIntegral(single_s + multi_s, m.extinction, tr, dt);

        inscatter += throughput * sint;
        throughput *= tr;
    }

    if (include_ground && hits_ground && !clipped_to_scene) {
        let pg = origin + dir * t_max;
        let ng = normalize(pg);
        let ndl = max(0.0, dot(ng, sun_dir));
        let t_sun_g = sampleTransmittanceLut(rb, ndl);
        let psi_g = sampleMultiScatterLut(rb, ndl);
        let g_bounce = (t_sun_g * ndl + psi_g * ms_gain) * (medium.ground_sun.xyz * INV_PI);
        inscatter += throughput * g_bounce;
    }

    let rad = clamp(inscatter * view.solar_aerial.xyz, vec3f(0.0), vec3f(65000.0));
    let mean_t = clamp(dot(throughput, vec3f(0.2126, 0.7152, 0.0722)), 0.0, 1.0);
    return vec4f(rad, mean_t);
}

@compute @workgroup_size(8, 8, 1)
fn cs_sky_view_lut(@builtin(global_invocation_id) gid: vec3u) {
    if (gid.x >= 192u || gid.y >= 108u) {
        return;
    }
    let rb = medium.radii_scales.x;
    let rt = medium.radii_scales.y;
    let alt_km = clamp(view.sun_dir_alt.w, 0.001, (rt - rb) - 0.001);
    let r = rb + alt_km;
    let origin = vec3f(0.0, r, 0.0);

    let uv = (vec2f(gid.xy) + 0.5) / vec2f(SKY_VIEW_W, SKY_VIEW_H);
    let phi = uv.x * 2.0 * PI;
    let dip = acos(clamp(rb / r, 0.0, 1.0));
    var lat: f32;
    if (uv.y < 0.5) {
        let c = 1.0 - 2.0 * uv.y;
        lat = -dip - c * c * (0.5 * PI - dip);
    } else {
        let c = 2.0 * uv.y - 1.0;
        lat = -dip + c * c * (0.5 * PI + dip);
    }

    let cos_l = cos(lat);
    let sin_l = sin(lat);
    let sun_dir = normalize(view.sun_dir_alt.xyz);
    let sun_x = normalize(vec3f(view.sun_basis_x_pad.x, 0.0, view.sun_basis_x_pad.z));
    let sun_z = cross(vec3f(0.0, 1.0, 0.0), sun_x);
    let dir = normalize(sun_x * (cos_l * cos(phi)) + vec3f(0.0, sin_l, 0.0) + sun_z * (cos_l * sin(phi)));

    let res = integrateAtmosphereRay(origin, dir, sun_dir, -1.0, 32u, true);
    textureStore(skyViewOut, gid.xy, res);
}

// ============================================================================
// Pass 4: 32x32x32 Aerial Perspective Volume LUT (packed as 32 x 1024 Rgba16Float)
// ============================================================================

@compute @workgroup_size(8, 8, 1)
fn cs_aerial_perspective_lut(@builtin(global_invocation_id) gid: vec3u) {
    if (gid.x >= AERIAL_RES || gid.y >= AERIAL_RES) {
        return;
    }
    let rb = medium.radii_scales.x;
    let rt = medium.radii_scales.y;
    let alt_km = clamp(view.sun_dir_alt.w, 0.001, (rt - rb) - 0.001);
    let r = rb + alt_km;
    let origin = vec3f(0.0, r, 0.0);

    let ndc = (vec2f(gid.xy) + 0.5) / f32(AERIAL_RES) * 2.0 - 1.0;
    let fwd = normalize(view.cam_forward_fovx.xyz);
    let right = normalize(view.cam_right_fovy.xyz);
    let up = normalize(view.cam_up_pad.xyz);
    let dir = normalize(fwd + right * (ndc.x * view.cam_forward_fovx.w) + up * (-ndc.y * view.cam_right_fovy.w));

    let sun_dir = normalize(view.sun_dir_alt.xyz);
    let max_dist_km = max(0.5, view.solar_aerial.w);
    let t_top = rayDistToTopVec(origin, dir, rt);
    let t_ground = rayDistToGroundVec(origin, dir, rb);
    var ray_limit = min(max_dist_km, t_top);
    if (t_ground >= 0.0 && t_ground < ray_limit) {
        ray_limit = t_ground;
    }

    let cos_theta = dot(dir, sun_dir);
    let p_r = rayleighPhase(cos_theta);
    let p_m = hgPhase(cos_theta, medium.rayleigh_g.w);
    let ms_gain = medium.ozone_ms.w;

    var throughput = vec3f(1.0);
    var inscatter = vec3f(0.0);
    var t_prev = 0.0;

    for (var z = 0u; z < AERIAL_RES; z++) {
        let wz = f32(z + 1u) / f32(AERIAL_RES);
        let t_slice = min(max_dist_km * wz * wz, ray_limit);
        let dt_total = max(0.0, t_slice - t_prev);
        if (dt_total > 1.0e-6) {
            let sub = 2u;
            let dt = dt_total / f32(sub);
            for (var s = 0u; s < sub; s++) {
                let t_mid = t_prev + (f32(s) + 0.5) * dt;
                let p = origin + dir * t_mid;
                let pr = length(p);
                let h = max(0.0, pr - rb);
                let m = sampleMedium(h);
                let tr = exp(-m.extinction * dt);

                let up_n = p / max(pr, 1.0e-5);
                let mu_s = dot(up_n, sun_dir);
                let sun_vis = select(1.0, 0.0, rayDistToGroundVec(p, sun_dir, rb) >= 0.0);
                let t_sun = sampleTransmittanceLut(pr, mu_s);
                let psi_ms = sampleMultiScatterLut(pr, mu_s);

                let single_s = (m.rayleigh_scat * p_r + m.mie_scat * p_m) * (t_sun * sun_vis);
                let multi_s = m.scattering * (psi_ms * ms_gain);
                let sint = stepScatterIntegral(single_s + multi_s, m.extinction, tr, dt);

                inscatter += throughput * sint;
                throughput *= tr;
            }
            t_prev = t_slice;
        }
        let rad = clamp(inscatter * view.solar_aerial.xyz, vec3f(0.0), vec3f(65000.0));
        let mean_t = clamp(dot(throughput, vec3f(0.2126, 0.7152, 0.0722)), 0.0, 1.0);
        // Pack 3D (x, y, z) into 2D atlas (x, z * 32 + y) of size 32 x 1024
        textureStore(aerialVolumeOut, vec2u(gid.x, z * AERIAL_RES + gid.y), vec4f(rad, mean_t));
    }
}
