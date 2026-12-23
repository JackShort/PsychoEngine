// The committed liquid field supplies surface drift. Horizontal interpolation
// uses four grid taps on the nearest layer, even on a one-layer shallow bed.
fn localDrift(b: u32, u: vec3f) -> vec2f {
    let count = vec3u(flow[b + 3u].xyz);
    let pos = clamp(u * vec3f(count) - 0.5, vec3f(0.0), vec3f(count) - 1.0);
    let index = vec3u(pos + vec3f(0.0, 0.5, 0.0));
    let blend = fract(pos.xz);
    var velocity = vec2f(0.0);
    for (var i = 0u; i < 4u; i++) {
        let off = vec3u(i & 1u, 0u, i >> 1u);
        let near = min(index + off, count - 1u);
        let cell = near.x + count.x * (near.y + near.z * count.y);
        let w = select(1.0 - blend, blend, off.xz > vec2u(0u));
        velocity += flow[b + 16u + 2u * cell].xz * (w.x * w.y);
    }
    return velocity;
}

// Difference between the two nearest warped thermal islands. Crack width
// follows local strain and falls away over a cooled, rough rind.
fn rind(p: vec2f, seed: f32, vigor: f32, thickness: f32) -> vec3f {
    let fp = vec3f(p.x, seed, p.y);
    let ridges = fractal(fp * 4.2);
    let minor = noise3(fp.zxy * 18.0 + 2.31 * ridges);
    let grit = noise3(fp * 49.0 - 0.48);
    let a = p * vec2f(3.7, 4.09) + 1.57 * vec2f(ridges, noise3(fp * 4.4 + 23.0))
        + 0.32 * vec2f(minor, noise3(fp.yzx * 16.0)) + 0.077 * grit;
    let tile0 = floor(a);
    let q = fract(a);
    var pair = vec2f(8.0);
    for (var i = 0u; i < 9u; i++) {
        let off = vec2f(f32(i % 3u), f32(i / 3u)) - 1.0;
        let cell = vec3f(tile0 + off, seed);
        let jitter = vec2f(hash3(cell), hash3(cell + 99.0));
        let d = q - off - 0.13 - 0.74 * jitter;
        let metric = dot(d, d);
        pair = vec2f(min(pair.x, metric), max(pair.x, min(pair.y, metric)));
    }
    let gap = sqrt(pair.y) - sqrt(pair.x);
    let exposure = saturate(-0.18 + 0.32 * vigor + 0.66 * ridges + 0.14 * minor + 0.39 * thickness);
    let strain = smoothstep(0.24, 0.69, ridges * 0.62 + 0.14 * minor + 0.36 * vigor + 0.25 * thickness);
    let core = 1.0 - smoothstep(0.012, 0.018 + 0.245 * exposure * strain, gap);
    let margin = 1.0 - smoothstep(0.015, 0.048 + 0.45 * exposure, gap);
    let grain = pow(saturate(0.53 * minor + 0.47 * grit), 3.0);
    let edge = 1.0 - smoothstep(0.0, 0.024 + 0.042 * exposure, abs(minor - 0.4 - 0.13 * ridges));
    let thermal = clamp(
        0.084 * grain + 0.049 * exposure + 0.28 * margin + 0.69 * core + 0.24 * edge * margin + 0.22 * strain * strain * margin,
        0.0,
        1.3,
    );
    return vec3f(thermal, grain, ridges);
}

fn incandescent(b: u32, p: vec3f, u: vec3f, t: f32, sample0: vec4f, tint: vec3f) -> vec3f {
    let velocity = localDrift(b, u);
    let speed = length(velocity);
    let drift = velocity / max(1.0, speed * 0.8);
    let a = fract(t * 0.695) - 0.5;
    let c = fract(t * 0.695 + 0.5) - 0.5;
    let seed = fract(flow[b + 2u].w * 0.0017) * 12.0;
    let vigor = smoothstep(0.08, 1.46, speed);
    let thickness = smoothstep(0.002, 0.065, sample0.w);
    let film = p.xz + vec2f(-0.62, 0.44) * p.y;
    let first = rind(film - 1.44 * a * drift, seed, vigor, thickness);
    let second = rind(film - 1.44 * c * drift, seed + 3.17, vigor, thickness);
    let phase = smoothstep(0.025, 0.975, abs(a) * 2.0);
    let body = mix(first, second, phase);
    let source = body.x * vec3f(1.1, 0.017, 0.003) + pow(body.x, 3.0) * vec3f(2.19, 1.05, 0.26);
    let glass = vec3f(0.016, 0.012, 0.014) * (0.47 + body.y * 2.0 + 0.35 * body.z);
    return (source * vec3f(0.55 + 0.45 * tint.x, 0.17 + 2.9 * tint.y, 0.15 + 1.22 * tint.z) + glass) * (0.57 + 0.43 * thickness);
}

// Search the opaque scene along the reflected direction. Reject occluder
// discontinuities, hits behind the eye and out-of-viewport rays.
fn localReflection(origin: vec3f, dir: vec3f, hit: f32, base: vec3f, rough: f32) -> vec3f {
    var bracket = vec4f(0.0);
    let step = max(0.028, 0.011 * hit);
    var d = step;
    var jump = step;
    var last = -1.0;
    var prevDist = 0.0;
    var seek = true;
    for (var i = 0u; i < 10u; i++) {
        if (seek) {
            let p = origin + d * dir;
            let clip = f.clip * vec4f(p, 1.0);
            let uv = uv_for(clip);
            if (clip.w <= 0.01 || any(uv <= vec2f(0.0)) || any(uv >= vec2f(1.0))) {
                seek = false;
            } else {
                let tap = opaque(uv);
                let delta = length(p - f.eye.xyz) / max(0.001, tap.w) - 1.0;
                if (delta >= 0.0 && last < 0.0) {
                    bracket = vec4f(prevDist, d, last, delta);
                    seek = false;
                }
                last = delta;
            }
            prevDist = d;
            jump *= 1.54;
            d += jump;
        }
    }
    if (bracket.y <= 0.0) { return base; }
    var color = base;
    for (var j = 0u; j < 2u; j++) {
        let fraction = saturate(-bracket.z / max(0.00001, bracket.w - bracket.z));
        let t = mix(bracket.x, bracket.y, fraction);
        let point = origin + t * dir;
        let v = uv_for(f.clip * vec4f(point, 1.0));
        let projected = opaque(v);
        let delta = length(point - f.eye.xyz) / max(0.001, projected.w) - 1.0;
        let edge = min(min(v.x, v.y), min(1.0 - v.x, 1.0 - v.y));
        let crossing = smoothstep(step * 0.30, step * 1.2, t);
        let confidence = crossing * smoothstep(0.005, 0.082, edge) * (1.0 - smoothstep(0.01, 0.054, abs(delta)));
        color = mix(base, projected.rgb, 0.91 * confidence * (1.0 - rough * 0.8));
        if (delta < 0.0) {
            bracket = vec4f(t, bracket.y, delta, bracket.w);
        } else {
            bracket = vec4f(bracket.x, t, bracket.z, delta);
        }
    }
    return color;
}
