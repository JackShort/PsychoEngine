// Periodic 3D value noise and cellular distance. Generated once at load.
// Each z slice has duplicate edge texels so linear XY filtering wraps cleanly.
@group(0) @binding(0) var stormNoise3D: texture_storage_2d<rgba8unorm, write>;

fn lattice(c: vec3i, n: i32) -> u32 {
    let q = vec3u(c & vec3i(n - 1));
    return q.x + 17u * q.y + 587u * q.z;
}

fn value3(p: vec3f, n: i32) -> f32 {
    let x = p * f32(n);
    let c = vec3i(floor(x));
    let t = fract(x);
    let a = t * t * (3.0 - 2.0 * t);
    let z0 = mix(
        mix(rand1(lattice(c, n)), rand1(lattice(c + vec3i(1, 0, 0), n)), a.x),
        mix(rand1(lattice(c + vec3i(0, 1, 0), n)), rand1(lattice(c + vec3i(1, 1, 0), n)), a.x),
        a.y,
    );
    let z1 = mix(
        mix(rand1(lattice(c + vec3i(0, 0, 1), n)), rand1(lattice(c + vec3i(1, 0, 1), n)), a.x),
        mix(rand1(lattice(c + vec3i(0, 1, 1), n)), rand1(lattice(c + vec3i(1, 1, 1), n)), a.x),
        a.y,
    );
    return mix(z0, z1, a.z);
}

fn cellular(p: vec3f) -> f32 {
    let x = 8.0 * p;
    let c = vec3i(floor(x));
    var d = 3.0;
    for (var i = 0u; i < 27u; i++) {
        let ii = i32(i);
        let delta = vec3i(ii % 3 - 1, (ii / 3) % 3 - 1, ii / 9 - 1);
        let offset = 0.11 + 0.78 * rand3(71u + lattice(c + delta, 8));
        let v = vec3f(delta) + offset - fract(x);
        d = min(d, dot(v, v));
    }
    return clamp(1.0 - sqrt(d), 0.0, 1.0);
}

@compute @workgroup_size(8, 8, 1)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let cell = vec3f(vec2f(gid.xy % 64u) / 63.0, f32(gid.x / 64u + 8u * (gid.y / 64u)) / 64.0);
    let a = value3(cell, 4);
    let b = value3(cell, 8);
    let c = value3(cell, 16);
    let d = value3(cell, 32);
    textureStore(
        stormNoise3D,
        gid.xy,
        vec4f(0.49 * a + 0.27 * b + 0.16 * c + 0.08 * d, cellular(cell), b, 0.68 * c + 0.32 * d),
    );
}
