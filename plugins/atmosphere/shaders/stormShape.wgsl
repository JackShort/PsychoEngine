// Broad footprint mirrors field.rs. Fine cellular erosion and non-rigid
// deformation live in feature coordinates. Neither depends on the camera.
@group(1) @binding(0) var<storage, read> storm: array<vec4f, 256>;
@group(1) @binding(1) var<storage, read> stormCache: array<vec4f, 40>;
@group(1) @binding(2) var stormNoise3D: texture_2d<f32>;
@group(1) @binding(3) var linearClamp: sampler;
@group(1) @binding(4) var stormShape3D: texture_storage_2d<rgba8unorm, write>;

fn wave(x: f32) -> f32 {
    return 2.0 * smoothstep(0.0, 1.0, abs(2.0 * fract(x) - 1.0)) - 1.0;
}

// Connected updrafts. A rising core overlaps smaller thermal cells,
// then spreads laterally beneath the authored cap. Evaluate once per
// refreshed voxel. Jitter and deformation remain locked to this cloud.
fn mergeCells(a: f32, b: f32) -> f32 {
    let r = max(0.32 - abs(a - b), 0.0);
    return max(a, b) + r * r * 0.78125;
}

// Parameters are uniform within each 8 x 8 tile. Stage eight ellipsoids
// cooperatively to avoid repeating seed hashing and trigonometry per voxel.
var<workgroup> lobe: array<vec4f, 8>;
var<workgroup> stretch: array<f32, 8>;

fn turret(l: u32, seed: u32, cap: f32) {
    let a = rand3(seed + 919u + 37u * l);
    let z = 0.236 + 0.069 * f32(l) + 0.09 * (a.z - 0.5);
    let fan = 1.0 + 0.84 * cap * smoothstep(0.5, 0.79, z);
    let centre = unit(f32(l) * 2.399963 + 5.0 * rand1(seed) + 0.39 * (a.x - 0.5)) * (0.344 + 0.21 * a.y) * fan;
    lobe[l] = vec4f(centre, z, 1.0 / ((0.306 + 0.156 * a.x) * fan));
    stretch[l] = 1.0 / (0.173 + 0.061 * a.y);
}

fn towers(xz: vec2f, h: f32, cap: f32, warp: vec3f) -> f32 {
    let spread = smoothstep(0.49, 0.79, h) * cap;
    let x = xz + warp.xz * 0.83;
    let height = h + 0.37 * warp.y;
    let waist = 0.45 + 0.07 * wave(height + 0.46) + spread * 0.49;
    let stem = vec3f(x / waist, (height - 0.48) / 0.42);
    var plume = 1.0 - dot(stem, stem);
    // A vertically staggered ring of eight turrets joined to the core.
    for (var l = 0u; l < 8u; l++) {
        let cell = lobe[l];
        let p = vec3f((x - cell.xy) * cell.w, (height - cell.z) * stretch[l]);
        plume = mergeCells(plume, 1.0 - dot(p, p));
    }
    return plume;
}

@compute @workgroup_size(8, 8, 1)
fn cs_main(@builtin(global_invocation_id) gid: vec3u, @builtin(local_invocation_index) lane: u32) {
    let k = 132u + 6u * gid.z;
    let refresh = cloudEnabled(gid.z) && !sameShape(gid.z);
    if (lane < 8u && refresh && storm[k].y == 4.0 && riseFactor(k) > 0.0) {
        turret(lane, u32(storm[k].z), storm[k + 3u].x);
    }
    workgroupBarrier();
    if (!refresh) {
        return;
    }
    let uvw = voxel(gid);
    let shape = u32(storm[k].y);
    let seed = storm[k].z;
    let s = seed / 16777216.0;
    let cover = storm[k + 1u].w;
    let settings = storm[k + 3u];
    let edge = max(0.006, settings.z);
    let erosion = settings.y;
    let h = uvw.y;
    let xz = (2.0 * uvw.xz - 1.0) * broadening(k);
    let u = xz.x;
    let v = xz.y;
    let drift = settings.w * wave(s + 0.033 * storm[3].z);
    let wave_f = wave(s + u * 1.5 + 0.23 * v + drift * 0.24);
    let wave_g = wave(2.0 * s - u * 0.42 + 1.7 * v);
    var coverage = cover;
    if (storm[k + 5u].x > 0.5 && cover > 0.0) {
        coverage = smoothstep(-0.5 * edge, 0.5 * edge, cover - 0.5 + 0.32 * wave_f + 0.24 * wave_g);
    }
    let p = 2.0 * h - 1.0;
    var footprint = 1.0 - dot(xz, xz);
    var profile = 0.5;
    if (shape == 1u) {
        footprint = 1.0 - max(abs(u), abs(v));
        profile = 0.0;
    } else if (shape == 3u) {
        footprint += 0.15 * wave(1.35 * u + 1.8 * v + s);
        profile = 1.0;
    } else if (shape == 4u) {
        footprint = 1.0 - dot(xz, xz) * 1.55;
        profile = 0.55;
    }
    let age = storm[3].z * settings.w;
    let rise = riseFactor(k);
    var domain = uvw * vec3f(1.18, 0.65, 1.18);
    if (rise > 0.0) {
        let rate = mix(vec3f(1.18, 0.65, 1.18), parcelRatio(k) * 1.35, rise);
        domain = rollTower((uvw - 0.5) * rate, rise) + vec3f(0.59, 0.325, 0.59);
    }
    let q = domain + rand3(u32(seed));
    let swell = turbulence(q * 0.54 + vec3f(0.005, -0.009, 0.011) * age);
    let warp = 0.154 * (swell.zyw - 0.5);
    let billow = turbulence(q + warp + vec3f(0.011, -0.02, 0.014) * age);
    let curl = turbulence(q * 2.35 - warp * 1.51 + vec3f(-0.016, -0.038, 0.011) * age);
    let cell_field = 0.45 * billow.y + 0.32 * swell.y + 0.23 * curl.y;
    let rough = 1.5 * (swell.x - 0.5) + 0.66 * (billow.x - 0.5) + 1.21 * (cell_field - 0.5);
    let anvil = settings.x * smoothstep(0.58, 0.90, h) * 1.45;
    var r = footprint + anvil + 0.09 * (wave_f + wave_g) * erosion - p * p * profile;
    if (shape == 4u && rise > 0.0) {
        let core = towers(xz, h, settings.x, warp);
        r = mix(r, core, rise);
    }
    let billows = 0.75 * (swell.x - 0.5) + 1.12 * (billow.y - 0.5) + 0.84 * (curl.y - 0.5) + 0.56 * (billow.x - 0.5);
    let distortion = erosion * mix(rough + 0.24 * (curl.w - 0.5), billows * 1.08, rise);
    let horizontal = smoothstep(0.0, edge, r + distortion);
    // Uneven condensation base and undercut billows. Vertical offsets
    // are inward, preserving the authored lower altitude as a hard bound.
    let base = erosion * mix(
        0.48 + 0.24 * (wave_g + wave_f) + 0.51 * (swell.y - 0.5),
        0.20 + 0.086 * (wave_g + wave_f) + 0.17 * (swell.y - 0.5),
        rise,
    );
    let bottom = smoothstep(0.0, edge, h - max(0.0, base - (0.94 - 0.68 * rise) * distortion));
    let top = smoothstep(0.0, edge, 1.0 - h - max(0.0, (0.29 - 0.135 * rise) * erosion - distortion * (0.89 - 0.43 * rise)));
    let envelope = min(min(h, 1.0 - h), 0.5 - max(abs(uvw.x - 0.5), abs(uvw.z - 0.5)));
    let occupancy = horizontal * bottom * top * smoothstep(0.0, 0.056, envelope);
    let detail = 0.5 + 0.26 * wave_f + 0.14 * wave_g + 0.10 * wave(4.0 * h - 2.15 * v + u + s + drift);
    let erosionGain = clamp(1.0 - erosion * detail, 0.0, 1.0);
    let bands = 2.8 * rough + 2.1 * (curl.y - 0.5);
    let filaments = clamp(1.0 + erosion * mix(bands, 4.6 * billows + 1.9 * (curl.x - 0.5), rise), 0.03, 1.74);
    var density = occupancy * coverage * erosionGain * filaments;
    if (rise > 0.0) {
        // Moist thermal cells condense around their cores. Drier channels
        // let shafts of directional light through without adding view samples.
        let vapour = 0.44 * swell.z + 0.31 * billow.x + 0.25 * curl.x;
        let wet = smoothstep(0.324, 0.59, vapour);
        density *= clamp(1.0 + rise * erosion * 2.75 * (wet - 0.414), 0.056, 1.71);
    }
    textureStore(stormShape3D, texel(gid), vec4f(density, cell_field, occupancy, curl.w));
}
