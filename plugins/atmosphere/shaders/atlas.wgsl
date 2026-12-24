fn voxel(g: vec3u) -> vec3f {
    return (vec3f(vec3u(g.x % 64u, g.y % 40u, g.x / 64u + 8u * (g.y / 40u))) + 0.5) / vec3f(64.0, 40.0, 64.0);
}

fn cloudTileOrigin(i: u32) -> vec2u {
    return vec2u((i / 8u) * 512u, (i % 8u) * 320u);
}

fn texel(g: vec3u) -> vec2u {
    return g.xy + cloudTileOrigin(g.z);
}

fn packedUV(i: u32, slice: u32, xy: vec2f, atlas_dims: vec2f) -> vec2f {
    let origin = cloudTileOrigin(i);
    let offset = vec2f(origin + vec2u(64u * (slice % 8u), 40u * (slice / 8u)));
    return (offset + xy) / atlas_dims;
}

// Trilinear lookup without a custom texture format or filtering across atlas tiles.
fn volume(t: texture_2d<f32>, i: u32, uvw: vec3f) -> vec4f {
    if (any(uvw < vec3f(0.0)) || any(uvw > vec3f(1.0))) {
        return vec4f(0.0);
    }
    let q = clamp(uvw * vec3f(64.0, 40.0, 64.0), vec3f(0.5), vec3f(63.5, 39.5, 63.5));
    let z = q.z - 0.5;
    let a = u32(z);
    let b = min(63u, a + 1u);
    let dims = vec2f(textureDimensions(t));
    return mix(
        textureSampleLevel(t, linearClamp, packedUV(i, a, q.xy, dims), 0.0),
        textureSampleLevel(t, linearClamp, packedUV(i, b, q.xy, dims), 0.0),
        fract(z),
    );
}

fn broadening(k: u32) -> f32 {
    return 1.0 + storm[k + 3u].x * select(0.63, 1.3, storm[k].y == 1.0);
}

fn cloudSize(k: u32) -> vec3f {
    let r = 2.0 * broadening(k);
    return storm[k + 2u].xyz * vec3f(r, 1.0, r);
}

// Footprints span twice the lateral radii. Tower morphology depends on
// the authored parcel before its crown spreads. Thin layers keep their
// earlier turbulence exactly. Taller parcels use approximately equal noise
// periods in metres, clamped to stay within the fixed voxel budget.
fn riseFactor(k: u32) -> f32 {
    let radii = storm[k + 2u].xyz;
    return smoothstep(0.41, 0.9, 0.5 * radii.y * inverseSqrt(max(0.00000001, radii.x * radii.z)));
}

fn parcelRatio(k: u32) -> vec3f {
    let size = cloudSize(k);
    return clamp(size * inverseSqrt(max(0.00000001, size.x * size.z)), vec3f(0.55), vec3f(1.55));
}

// Rotate the dense core away from the lattice axes in feature space.
fn rollTower(p: vec3f, w: f32) -> vec3f {
    let turn = vec4f(-0.28284271, 0.14142136, -0.84852814, 0.42426407);
    let q = normalize(mix(vec4f(0.0, 0.0, 0.0, 1.0), turn, w));
    return p + 2.0 * cross(q.xyz, cross(q.xyz, p) + q.w * p);
}

fn cloudMin(k: u32) -> vec3f {
    return storm[k + 1u].xyz - cloudSize(k) * vec3f(0.5, 0.0, 0.5);
}
