// Full-resolution liquid surface: refine the hit, then shade refraction,
// absorption, reflection, foam and thick opaque mud from one material.
fn slopeAt(g: Grid, x: vec3f, h: f32) -> vec3f {
    let e = vec3f(h, 0.0, 0.0);
    return vec3f(
        surfaceAt(g, x - e.xyy) - surfaceAt(g, x + e.xyy),
        surfaceAt(g, x - e.yxy) - surfaceAt(g, x + e.yxy),
        surfaceAt(g, x - e.yyx) - surfaceAt(g, x + e.yyx),
    ) / g.d;
}

fn sceneAt(uv: vec2f) -> vec4f {
    let px = clamp(vec2i(uv * f.screen.xy), vec2i(0), vec2i(f.screen.xy) - 1);
    return textureLoad(scene, px, 0);
}

fn mirrorAt(p: vec3f, ray: vec3f, sky: vec3f, reach: f32) -> vec3f {
    var color = sky;
    var seen = false;
    for (var i = 0u; i < 14u; i++) {
        if (!seen) {
            let k = (f32(i) + 1.0) / 14.0;
            let q = p + ray * reach * k * k;
            let clip = f.clip * vec4f(q, 1.0);
            let uv = uv_for(clip);
            if (clip.w > 0.01 && all(uv > vec2f(0.01)) && all(uv < vec2f(0.99))) {
                let hit = sceneAt(uv);
                let gap = distance(q, f.eye.xyz) - hit.w;
                if (gap > 0.0 && gap < 0.35 * reach * k + 0.1) {
                    let edge = smoothstep(0.0, 0.12, min(min(uv.x, uv.y), min(1.0 - uv.x, 1.0 - uv.y)));
                    color = mix(sky, hit.rgb, edge);
                    seen = true;
                }
            }
        }
    }
    return color;
}

fn step01(x: f32) -> f32 { return smoothstep(0.02, 0.2, x); }
fn fresnelAt(f0: f32, c: f32) -> f32 { return f0 + (1.0 - f0) * pow(1.0 - c, 5.0); }

fn sunThroughLiquid(g: Grid, p: vec3f, q: vec4f, unit: f32) -> f32 {
    let l = turn(vec4f(-q.xyz, q.w), f.sun.xyz);
    var shade = 0.0;
    for (var i = 0u; i < 5u; i++) {
        let k = (f32(i) + 1.3) * 1.6 * unit;
        shade += smoothstep(0.35, 0.75, surfaceAt(g, (p + k * l) / g.d));
    }
    return exp(-0.7 * shade);
}

fn liquidDetail(r: u32, uv: vec2f, stop: f32, window: vec4f, px: vec2f) -> Detailed {
    let none = Detailed(vec4f(0.0), 60000.0, 60000.0);
    if (any(uv < window.xy) || any(uv > window.zw)) { return none; }
    let size = vec2f(raySize());
    let tex = clamp((uv - window.xy) / (window.zw - window.xy) * size - 0.5, vec2f(0.0), size - 1.0);
    let base = vec2i(floor(tex));
    let fr = fract(tex);
    var front = 60000.0;
    var last = 0.0;
    var path = 0.0;
    var back = 0.0;
    var foam = 0.0;
    var total = 0.0;
    let tile = vec2i(detailTileOrigin(r, textureDimensions(ranges)));
    for (var i = 0u; i < 16u; i++) {
        let o = vec2i(i32(i & 3u), i32(i >> 2u)) - 1;
        let xy = clamp(base + o, vec2i(0), vec2i(size) - 1) + tile;
        let m = textureLoad(ranges, xy, 0);
        if (m.x < 59000.0) {
            front = min(front, m.x);
            last = max(last, m.x);
            let d = abs(vec2f(o) - fr);
            let w = max(0.0, 1.5 - d.x) * max(0.0, 1.5 - d.y) + 1e-4;
            path += w * m.z;
            back += w * m.w;
            foam += w * textureLoad(radiance, xy, 0).x;
            total += w;
        }
    }
    if (total <= 0.0) { return none; }
    path /= total;
    back /= total;
    foam /= total;
    let g = gridOf(r);
    let b = 80u * r;
    let ray = fluid_ray(uv);
    let turnQ = spec[b + 2u];
    let eye = regionPoint(r, f.eye.xyz);
    let dir = turn(vec4f(-turnQ.xyz, turnQ.w), ray);
    let unit = min(g.d.x, min(g.d.y, g.d.z));
    let start = max(0.01, front - 1.2 * unit);
    let step = clamp((last - front + 2.4 * unit) / 16.0, 0.22 * unit, 1.4 * unit);
    var t = start;
    var before = surfaceAt(g, (eye + t * dir) / g.d);
    var peak = before;
    var at0 = t;
    var found = before >= 0.5;
    for (var i = 0u; i < 16u; i++) {
        if (!found) {
            let next = t + step;
            let v = surfaceAt(g, (eye + next * dir) / g.d);
            if (v > peak) { peak = v; at0 = next; }
            if (v >= 0.5) {
                found = true;
                var lo = t;
                var hi = next;
                t = mix(lo, hi, clamp((0.5 - before) / max(0.001, v - before), 0.0, 1.0));
                let w = surfaceAt(g, (eye + t * dir) / g.d);
                if (w < 0.5) { lo = t; } else { hi = t; }
                t = mix(lo, hi, 0.5);
            } else {
                t = next;
                before = v;
            }
        }
    }
    var cover = 1.0;
    if (!found) {
        cover = smoothstep(0.34, 0.5, peak);
        t = at0;
        path = min(path, unit);
    }
    if (cover <= 0.004 || t > stop + 0.02) { return none; }
    let worldPos = f.eye.xyz + ray * t;
    let x = (eye + t * dir) / g.d;
    var n = slopeAt(g, x, 0.55) + 1.4 * slopeAt(g, x, 1.15);
    n = n / max(1e-5, length(n));
    if (dot(n, dir) > 0.0) { n = normalize(n - 1.02 * dir * dot(n, dir)); }
    n = turn(turnQ, n);
    let tint = spec[b + 13u].rgb;
    let murk = spec[b + 13u].w;
    let absorb = spec[b + 14u].rgb;
    let look = spec[b + 15u];
    let mu = saturate(-dot(n, ray));
    let f0 = pow((look.x - 1.0) / (look.x + 1.0), 2.0);
    let fresnel = f0 + (1.0 - f0) * pow(1.0 - mu, 5.0) * (1.0 - 0.6 * look.y);
    let lit = fluid_shadow(worldPos + 0.02 * n, n, px);
    let self0 = 0.35 + 0.65 * sunThroughLiquid(g, eye + t * dir, turnQ, unit);
    let sun = max(vec3f(0.0), f.direct.rgb) * lit * self0;
    let ndl = max(0.0, dot(n, f.sun.xyz));
    let sky = fluid_sky(normalize(n + vec3f(0.0, 0.6, 0.0)), 5.0);
    let ambient = sky * (0.45 + 0.55 * n.y * 0.5 + 0.275);
    let wrap = max(0.0, (dot(n, f.sun.xyz) + 0.35) / 1.35);
    let body = tint * (ambient * 0.9 + sun * 0.31831 * mix(wrap, ndl, look.y));
    let bent = refract(ray, n, 1.0 / max(1.0001, look.x));
    let depth = min(path, max(0.02, stop - t));
    let goal = uv_for(f.clip * vec4f(worldPos + bent * min(depth, 1.2), 1.0));
    let shift = clamp(goal - uv, vec2f(-0.09), vec2f(0.09));
    var behind = sceneAt(uv + shift);
    if (behind.w < t) { behind = sceneAt(uv); }
    let clear = exp(-path * (absorb + murk));
    var color = behind.rgb * clear + body * (1.0 - clear);
    let bounce = reflect(ray, n);
    var mirror = fluid_sky(bounce, look.y * 5.0);
    if (look.y < 0.45) { mirror = mirrorAt(worldPos + 0.02 * n, bounce, mirror, 4.0 + 0.5 * t); }
    let gloss = max(0.03, look.y * look.y);
    let h = normalize(f.sun.xyz - ray);
    let nh = max(0.0, dot(n, h));
    let k = nh * nh * (gloss * gloss - 1.0) + 1.0;
    let sparkle = min(60.0, gloss * gloss / (3.14159 * k * k)) * 0.25 * ndl * fresnelAt(f0, max(0.0, dot(h, f.sun.xyz)));
    color = mix(color, mirror, fresnel) + sun * sparkle;
    let grain = noise3(worldPos * 38.0) * 0.55 + noise3(worldPos * 91.0) * 0.45;
    let froth = smoothstep(0.18, 0.85, foam * 1.35 + 0.4 * (grain - 0.5) * step01(foam));
    color = mix(color, vec3f(0.86, 0.9, 0.92) * (ambient + sun * 0.31831 * (0.35 + 0.65 * ndl)), froth * 0.92);
    return Detailed(vec4f(color * cover, cover), t, t);
}
