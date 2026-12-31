// Fixed slots and committed trajectories keep cuts, seeking and additional
// offline samples independent of display rate. A sprite is three vec4f:
// centre/type, tangent/half-width, half-length/opacity/lifetime phase/jitter.
@group(1) @binding(0) var<storage, read> storm: array<vec4f>;
@group(1) @binding(1) var<storage, read> stormTravel: array<vec4f>;
@group(1) @binding(2) var background: texture_2d<f32>;
@group(1) @binding(3) var zbuffer: texture_depth_2d;
@group(1) @binding(4) var<storage, read_write> stormStats: array<atomic<u32>, 32>;
@group(1) @binding(5) var<storage, read_write> stormSprites: array<vec4f>;

fn writeSprite(slot: u32, p: vec3f, kind: u32, axis: vec3f, r: f32, h: f32, a: f32, u: f32, j: f32) {
    let b = slot * 3u;
    stormSprites[b] = vec4f(p, f32(kind));
    stormSprites[b + 1u] = vec4f(axis, r);
    stormSprites[b + 2u] = vec4f(h, clamp(a, 0.0, 1.0), u, j);
}

// The lattice of drops stands in the world, whose origin can move.
fn wrapToCamera(base: vec3f, span: vec3f) -> vec3f {
    let p = base + (f.origin.xyz - span * round(f.origin.xyz / span));
    return f.eye.xyz + span * (fract((p - f.eye.xyz) / span + 0.5) - 0.5);
}

// Advect each cohort using committed integrals. A moving front follows its
// current shape for intensity, but samples its centre at birth for travel.
// Sorted table indices may change. Simulation keys elapsed travel by region ID.
fn integratedFall(anchor: vec3f, offset: u32, kind: u32) -> vec4f {
    let reg_base = regionOffset();
    var d = stormTravel[offset + kind];
    var flow = vec3f(0.0);
    var response = storm[reg_base + 12u][kind];
    let travel_regions = arrayLength(&stormTravel) / 16u;
    let count = min(u32(storm[2].x), select(0u, travel_regions - 1u, travel_regions > 0u));
    for (var i = 0u; i < count; i++) {
        let k = reg_base + 13u + i * 13u;
        let j = 16u * (i + 1u) + offset;
        let fixed = storm[k + 1u].xyz + (anchor - stormTravel[j + 3u].xyz);
        let a = inward(k, fixed);
        if (a > 0.0) {
            let own = storm[k + 12u].w > 0.5;
            if ((u32(storm[k].z) & 7684u) != 0u || own) {
                d = mix(d, stormTravel[j + kind], a);
            }
            if (own) {
                response = mix(response, storm[k + 12u][kind], a);
            }
            let travel = stormTravel[j + 4u].xy;
            if (any(travel != vec2f(0.0))) {
                flow += a * radialField(k, fixed, vec4f(0.0, travel, storm[k + 6u].w));
            }
        }
    }
    return d + vec4f(flow * response, 0.0);
}

// Which species fall anywhere, over all regions. A species with no share leaves
// its slots to the ones that do fall, so plain rain fills every slot.
fn fallingKind(slot: u32) -> u32 {
    let reg_base = regionOffset();
    var share = storm[reg_base + 8u].xyz;
    for (var i = 0u; i < u32(storm[2].x); i++) {
        let k = reg_base + 13u + i * 13u;
        let own = (vec3u(u32(storm[k].z)) & vec3u(16u, 32u, 256u)) != vec3u(0u);
        share = max(share, select(vec3f(0.0), storm[k + 8u].xyz, own));
    }
    let own = slot % 3u;
    if (share[own] > 0.0) {
        return own;
    }
    // Birth groups take turns, so both others get a part when both fall.
    let first = (own + 1u + (slot / 18u) % 2u) % 3u;
    if (share[first] > 0.0) {
        return first;
    }
    return 3u - own - first;
}

fn fall(slot: u32, seed: u32, t: f32) {
    let kind = fallingKind(slot);
    let a = rand3(seed);
    let noise = rand3(seed + 17u);
    // Eighteen lanes cover three species, three birth times and two
    // quality parities. Compact retains one complete set (even slots).
    let pair = slot / 18u;
    let pitch = select(42.0, 24.0, pair < 343u);
    let span = vec3f(pitch, pitch * 0.77, pitch);
    let cohort = (slot / 3u) % 3u;
    let offset = 1u + 5u * cohort;
    let clock = (u32(stormTravel[0].y) + 15u * cohort) % 45u;
    let life = f32(clock) / 15.0;
    let envelope = smoothstep(0.0, 1.0, life) * (1.0 - smoothstep(2.0, 3.0, life));
    if (envelope <= 0.0) {
        return;
    }
    let generation = hash32(u32(stormTravel[offset + 3u].w));
    let index = pair % 343u;
    let grid = vec3u(index % 7u, (index / 7u) % 7u, index / 49u);
    let lane = slot % 18u + 18u * (pair / 343u);
    let rotation = rand3(hash32(lane + u32(storm[1].w) * 37u) + generation);
    let jitter = rand3(seed + generation + 932u);
    let base = fract((vec3f(grid) + jitter) / 7.0 + rotation) * span;
    let anchor = wrapToCamera(base, span);
    let motion = integratedFall(anchor, offset, kind);
    var position = base + motion.xyz - vec3f(0.0, motion.w * (0.88 + 0.24 * a.z), 0.0);
    if (kind == 1u) {
        let flutter = unit(3.42 * t + noise.x * 6.28);
        position += vec3f(flutter.x, 0.47 * flutter.y, flutter.y) * (0.16 + 0.16 * noise.z);
    }
    let p = wrapToCamera(position, span);
    let cell = fieldAt(p);
    let amount = cell.precip[kind];
    if (amount <= noise.y || amount <= 0.0) {
        return;
    }
    if (surfaceAt(p).w > 0.5) {
        atomicAdd(&stormStats[6u + kind], 1u);
        return;
    }
    let dist = length(p - f.eye.xyz);
    let fade = smoothstep(0.2, 1.9, dist) * (1.0 - smoothstep(pitch * 0.39, pitch * 0.54, dist));
    let edge = abs((p - f.eye.xyz) / span);
    let boundary = 1.0 - smoothstep(0.405, 0.499, max(edge.x, max(edge.y, edge.z)));
    let gain = select(1.0, 1.28, compactProfile()) * fade * boundary * 1.45;
    if (gain < 0.001) {
        return;
    }
    let speed = cell.speed[kind] * (0.88 + 0.24 * a.z);
    let flow = cell.wind * cell.response[kind] - vec3f(0.0, speed, 0.0);
    let radius = 0.5 * cell.sizes[kind] * (0.66 + 0.6 * a.y);
    let phase = fract(4.0 * noise.z + t * 0.96);
    var lengthwise = radius;
    var alpha = 0.86;
    var tangent = vec3f(0.0);
    if (kind == 0u) {
        tangent = flow;
        lengthwise = max(radius, 0.014 * length(flow));
        alpha = 0.41;
    } else if (kind == 1u) {
        lengthwise *= 0.56 + 0.41 * abs(cos(6.283 * phase));
    } else {
        lengthwise = max(radius, 0.002 * length(flow));
        tangent = flow;
    }
    let opacity = envelope * min(1.0, gain * alpha);
    writeSprite(slot, p, kind, tangent, radius, lengthwise, opacity, phase, noise.z);
    atomicAdd(&stormStats[kind], 1u);
}

fn impact(slot: u32, t: f32, impact_start: u32) {
    let idx = slot - impact_start;
    let i = idx / 256u;
    if (i >= u32(storm[2].z)) {
        return;
    }
    let k = surfaceOffset() + 4u * i;
    let kind = (idx % 256u) % 3u;
    let seed = hash32((idx % 256u) ^ hash32(u32(storm[k].w)) ^ u32(storm[1].w));
    let cycle = t * select(2.95, 3.98, kind == 0u) + rand1(seed);
    let phase = fract(cycle);
    let rng = seed + hash32(u32(floor(cycle)));
    let a = rand3(rng);
    let q = storm[k + 2u];
    let radii = storm[k + 1u].xyz;
    var local = (a.xy - 0.5) * 2.0 * radii.xz;
    if (idx % 256u >= 96u && any(radii.xz > vec2f(12.0))) {
        let eye = localPoint(q, f.eye.xyz - storm[k].xyz).xz;
        let halfSpan = min(vec2f(12.0), radii.xz);
        let anchor = clamp(eye, halfSpan - radii.xz, radii.xz - halfSpan);
        let extent = 2.0 * halfSpan;
        local = anchor + extent * (fract(a.xy - anchor / extent) - 0.5);
    }
    var p = storm[k].xyz + rotateBy(q, vec3f(local.x, 0.0, local.y));
    let cell = fieldAt(p);
    if (cell.precip[kind] * cell.sizes.w <= a.z) {
        return;
    }
    if (surfaceAt(p).w > 0.5) {
        if (i < 8u) {
            atomicAdd(&stormStats[20u + i], 1u);
        }
        return;
    }
    atomicAdd(&stormStats[3u + kind], 1u);
    if (i < 8u) {
        atomicAdd(&stormStats[12u + i], 1u);
    }
    let n = rotateBy(q, vec3f(0.0, 1.0, 0.0));
    let clip = f.clip * vec4f(p, 1.0);
    if (clip.w <= 0.0) {
        return;
    }
    let uv = uv_for(clip);
    if (any(uv < vec2f(0.0)) || any(uv >= vec2f(1.0))) {
        return;
    }
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let px = min(vec2u(uv * f.screen.xy), max(vec2u(1u), vec2u(f.screen.xy)) - vec2u(1u));
    let depth = textureLoad(zbuffer, px, 0);
    let range = textureLoad(background, px, 0).w;
    if (depth <= 0.0 || range <= 0.0) {
        return;
    }
    // Fit only visible terrain to an authored receiver, rejecting occluders
    // outside its bounds and never projecting through an occupied shelter.
    let hit = f.eye.xyz + normalize(camera_ray((vec2f(px) + 0.5) * inv_screen)) * range;
    let coord = localPoint(q, hit - storm[k].xyz);
    if (any(abs(coord) > radii) || surfaceAt(hit).w > 0.5) {
        return;
    }
    if (radii.y > 0.5) {
        p = hit;
    }
    atomicAdd(&stormStats[28u + kind], 1u);
    let scatter = rand3(rng + 313u);
    let splash = cell.speed.w;
    let size = cell.sizes[kind];
    let speed = cell.speed[kind];
    let lateral = rotateBy(q, vec3f(scatter.x - 0.5, 0.0, scatter.y - 0.5)) * phase * size * splash;
    let gain = sqrt(max(0.001, speed * 0.125));
    let h = 4.0 * phase * (1.0 - phase) * splash * gain;
    let alpha = (1.0 - phase) * (0.3 + 0.7 * splash);
    if (kind == 0u && splash > 0.0 && scatter.z < 0.63) {
        let r = size * (1.0 + phase * 4.75 * splash) * gain;
        writeSprite(slot, p + n * 0.018, 3u, n, r, r, alpha * 0.76, phase, scatter.y);
    } else {
        let height = select(select(0.064, 0.029, kind == 1u), 0.21, kind == 2u);
        let pos = p + n * (0.015 + h * height) + lateral * 4.0;
        let r = size * select(0.43, 1.3, kind == 1u);
        let tangent = select(vec3f(0.0), n, kind == 0u);
        let halfHeight = r * select(1.0, 2.8, kind == 0u);
        writeSprite(slot, pos, 4u + kind, tangent, r, halfHeight, alpha, phase, scatter.y);
    }
}

fn advect(slot: u32, t: f32, tracer_start: u32) {
    let idx = slot - tracer_start;
    let i = idx / 256u;
    let travel_regions = arrayLength(&stormTravel) / 16u;
    if (i >= u32(storm[2].x) || i + 1u >= travel_regions) {
        return;
    }
    let k = regionOffset() + 13u + 13u * i;
    let flow_field = storm[k + 6u];
    let speed = length(flow_field.yz);
    if (speed < 0.02) {
        return;
    }
    let axis = storm[k + 7u].xyz;
    let side = normalize(cross(axis, select(vec3f(0.0, 1.0, 0.0), vec3f(1.0, 0.0, 0.0), abs(axis.y) > 0.9)));
    let front = cross(axis, side);
    let seed = hash32((idx % 256u) ^ u32(storm[k + 2u].w));
    let a = rand3(seed);
    let b = rand3(seed + 977u);
    let radius = flow_field.w;
    let span = dot(abs(localPoint(storm[k + 3u], axis)), storm[k + 2u].xyz);
    let h = 16u * (i + 1u);
    let life = fract(stormTravel[h].z + a.x);
    let u = clamp(0.07 + 0.67 * a.y + 0.22 * stormTravel[h].w * (life - 0.5), 0.03, 0.92);
    let r = radius * u;
    let band = min(5u, u32(6.0 * a.y));
    let phase = stormTravel[h + 5u + 5u * (band / 2u)][2u + (band & 1u)];
    let theta = 6.2831853 * (a.z + phase);
    let xz = unit(theta);
    let pos = storm[k + 1u].xyz + (xz.x * side + xz.y * front) * r + axis * span * (life * 2.0 - 1.0);
    let fade = inward(k, pos) * smoothstep(0.0, 0.13, life) * (1.0 - smoothstep(0.68, 1.0, life));
    let alpha = fade * smoothstep(0.0, 15.0, speed);
    if (alpha < 0.001 || surfaceAt(pos).w > 0.5) {
        return;
    }
    let debris = b.z < 0.26;
    let scale = radius * (0.032 + 0.095 * b.x);
    let size = select(vec2f(scale, 0.68 * scale), vec2f(0.031, 0.079), debris);
    let spin = fract(t * (0.21 + 0.22 * b.z) + a.z);
    writeSprite(slot, pos, select(7u, 8u, debris), vec3f(0.0), size.x, size.y, alpha * select(0.46, 0.97, debris), spin, b.x);
    atomicAdd(&stormStats[9], 1u);
}

fn knot(node: u32, seed: u32) -> vec3f {
    let fraction = f32(node) / 64.0;
    let broad = 0.113 * unit(6.28 * rand1(seed) + 4.8 * fraction) + 0.059 * unit(17.0 * fraction);
    let jitter = (rand3(node + seed).xy - 0.5) * 0.052;
    let v = (broad + jitter) * smoothstep(0.0, 0.16, fraction);
    return vec3f(v.x, fraction, v.y);
}

fn discharge(slot: u32, bolt_start: u32) {
    let idx = slot - bolt_start;
    let i = idx / 128u;
    if (i >= u32(storm[2].w)) {
        return;
    }
    let k = eventOffset() + 5u * i;
    let charge = storm[k + 1u];
    if (charge.w <= 0.0001) {
        return;
    }
    let m = idx % 128u;
    let seed = u32(storm[k + 3u].x);
    var near_p = knot(m, seed);
    var far_p = knot(m + 1u, seed);
    var gain = 1.0;
    if (m >= 64u) {
        let branch = (m - 64u) / 8u;
        let n = m % 8u;
        let joint = knot(61u - 6u * branch, seed);
        // Same identifier returned by branch({id, index}) on CPU.
        let branchId = max(1u, hash32(u32(storm[k + 4u].x) ^ branch) & 16777215u);
        let direction = unit(2.4 * f32(branch) + rand1(branchId) * 6.283);
        let stride = vec3f(direction.x, -0.93, direction.y) * 0.023;
        let a = rand3(branchId + n) - 0.5;
        let b = rand3(branchId + n + 1u) - 0.5;
        near_p = joint + stride * f32(n) + select(a * 0.021, vec3f(0.0), n == 0u);
        far_p = joint + stride * f32(n + 1u) + b * 0.021;
        gain = 0.76 - 0.064 * f32(n);
    }
    let center = storm[k].xyz + charge.z * (near_p + far_p) * 0.5;
    let axis = (far_p - near_p) * charge.z;
    let thickness = max(0.023, charge.z * 0.0042) * gain;
    writeSprite(slot, center, 9u, axis, thickness, 1.1 * 0.5 * length(axis) + 0.22 * thickness, charge.w * gain, 0.0, gain);
    if (m == 0u) {
        atomicAdd(&stormStats[10], 1u);
    }
}

@compute @workgroup_size(64, 1, 1)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let slot = gid.x;
    let precip_end = select(12288u, u32(storm[7].x), storm[7].x > 0.0);
    let impact_end = select(14336u, u32(storm[7].y), storm[7].y > 0.0);
    let tracer_end = select(16384u, u32(storm[7].z), storm[7].z > 0.0);
    let sprite_limit = min(
        select(17408u, u32(storm[7].w), storm[7].w > 0.0),
        arrayLength(&stormSprites) / 3u,
    );
    if (slot >= sprite_limit) {
        return;
    }
    stormSprites[3u * slot] = vec4f(0.0);
    stormSprites[3u * slot + 1u] = vec4f(0.0);
    stormSprites[3u * slot + 2u] = vec4f(0.0);
    let t = storm[3].z;
    if (slot < tracer_end && compactProfile() && (slot & 1u) != 0u) {
        return;
    }
    if (slot < precip_end) {
        if (effect(2u)) {
            fall(slot, hash32(slot + u32(storm[1].w) * 17u), t);
        }
    } else if (slot < impact_end) {
        if (effect(32u)) {
            impact(slot, t, precip_end);
        }
    } else if (slot < tracer_end) {
        if (effect(16u)) {
            advect(slot, t, impact_end);
        }
    } else if (effect(8u)) {
        discharge(slot, tracer_end);
    }
}
