// Short light-space cone quadrature, evaluated only at occupied voxels.
// The direct and sky paths remain separate until the view integral.
@group(1) @binding(0) var<storage, read> storm: array<vec4f>;
@group(1) @binding(1) var<storage, read> stormCache: array<vec4f>;
@group(1) @binding(2) var stormShape3D: texture_2d<f32>;
@group(1) @binding(3) var linearClamp: sampler;
@group(1) @binding(4) var stormLight3D: texture_storage_2d<rgba8unorm, write>;

@compute @workgroup_size(8, 8, 1)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    if (!cloudEnabled(gid.z) || sameLight(gid.z)) {
        return;
    }
    let k = cloudOffset() + 6u * gid.z;
    let uvw = voxel(gid);
    let mat = textureLoad(stormShape3D, texel(gid), 0);
    var incident = 1.0;
    var skylight = 1.0;
    if (mat.x > 0.0) {
        let size = cloudSize(k);
        let dir = f.sun.xyz / size;
        let step_m = 0.052 / max(0.000001, length(dir));
        let delta = step_m * dir;
        let rho = mat.x * 0.4
            + volume(stormShape3D, gid.z, uvw + delta).x * 1.2
            + volume(stormShape3D, gid.z, uvw + delta * 2.55).x * 1.86
            + volume(stormShape3D, gid.z, uvw + delta * 5.08).x * 3.1
            + volume(stormShape3D, gid.z, uvw + delta * 9.15).x * 4.6;
        // At high optical thickness a cone sees gaps between dense parcels.
        // Average unresolved path extinction for lighting only. The camera
        // integral and receiver shadows still use the full authored density.
        let sigma = storm[k + 2u].w;
        let path = sigma * inverseSqrt(1.0 + sigma * sigma * 9.0);
        let tau = rho * step_m * path;
        // Broad lobe models light returning after multiple scattering events.
        incident = 0.74 * exp(-tau) + 0.26 * exp(-tau * 0.21);
        let overhead = mat.x * 0.38 + volume(stormShape3D, gid.z, uvw + vec3f(0.0, 0.15, 0.0)).x;
        let visibility = exp(-overhead * size.y * 0.44 * path);
        skylight = 0.085 + 0.36 * uvw.y + 0.48 * visibility + 0.075 * mat.y;
        let rise = riseFactor(k);
        if (rise > 0.0) {
            // Limit the broad return from the deep core. The underside sees
            // less sky and the sun-facing turrets retain their bright rims.
            let forward = 0.89 * exp(-tau * 1.32) + 0.11 * exp(-tau * 0.29);
            incident = mix(incident, forward, rise);
            skylight *= 1.0 - rise * 0.43 * (1.0 - uvw.y * visibility);
        }
    }
    textureStore(stormLight3D, texel(gid), vec4f(mat.x, incident, skylight, mat.w));
}
