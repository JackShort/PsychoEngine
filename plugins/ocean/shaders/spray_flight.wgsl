// 4-pool (12,288) ocean spray emission (crest, rock, bow, stern) and closed-form ballistic flight.
// Linked with common.wgsl. Dispatch: [192, 1, 1], workgroup_size(64, 1, 1).

@group(0) @binding(0) var<uniform> ocean: OceanUniform;
@group(0) @binding(1) var<storage, read> sea: array<vec4f>;
@group(0) @binding(2) var fftLong: texture_2d<f32>;
@group(0) @binding(3) var fftMid: texture_2d<f32>;
@group(0) @binding(4) var fftShort: texture_2d<f32>;
@group(0) @binding(5) var oRepeat: sampler;
@group(0) @binding(6) var<storage, read> bed: array<f32>;
@group(0) @binding(7) var coast: texture_2d<f32>;
@group(0) @binding(8) var wake: texture_2d<f32>;
@group(0) @binding(9) var oClamp: sampler;
@group(0) @binding(10) var<storage, read_write> counters: array<atomic<u32>, 64>;
@group(0) @binding(11) var<storage, read_write> drops: array<SprayDrop>;

var<workgroup> readings: array<atomic<u32>, 13>;

fn spraySeafloor(p: vec2f) -> f32 {
    let g = clamp((p - sea[7].xy + 64.0) * 2.0, vec2f(0.0), vec2f(255.0));
    let i = min(vec2u(g), vec2u(254u));
    let a = g - vec2f(i);
    let j = i.y * 256u + i.x;
    return mix(mix(bed[j], bed[j + 1u], a.x), mix(bed[j + 256u], bed[j + 257u], a.x), a.y);
}

fn sprayHash(n: u32) -> u32 {
    let state = n * 747796405u + 2891336453u;
    let v = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (v >> 22u) ^ v;
}

fn sprayRand(n: u32) -> f32 {
    return f32(sprayHash(n) >> 8u) * (1.0 / 16777216.0);
}

fn sprayLevel(p: vec2f) -> f32 {
    return sea[0].x
        + wavesSample(fftLong, fftMid, fftShort, oRepeat, p).x
        + coastalSample(coast, oClamp, p - sea[7].xy).x;
}

fn sprayWind() -> vec2f {
    return sea[1].xy * sea[0].z;
}

fn sprayBearing() -> vec2f {
    let d = 0.015 * sprayWind() + sea[2].xy * sea[2].z + sea[3].xy * sea[3].z;
    return d / max(0.001, length(d));
}

fn sprayEnergy(v: vec3f) -> u32 {
    return u32(round(50.0 * min(dot(v, v), 10000.0)));
}

fn emitSpray(index: u32, source: u32, dt: f32) {
    if ((u32(sea[4].y) & (16u << source)) == 0u || dt <= 0.0) { return; }
    let hulls = u32(sea[5].x);
    let rocks = u32(sea[5].z);
    let hull_off = u32(sea[6].x);
    let rock_off = u32(sea[6].z);
    if ((source == 1u && rocks == 0u) || (source >= 2u && hulls == 0u)) { return; }
    if ((ocean.ids.w & 4u) != 0u && (index & 1u) != 0u) { return; }

    let stepKey = u32(sea[4].x) + 65537u * ocean.ids.x;
    let cluster = sprayHash(stepKey + index / 8u);
    let slot = sprayHash(stepKey ^ (index * 3571u));
    let rand = vec4f(sprayRand(slot), sprayRand(slot + 1u), sprayRand(slot + 2u), sprayRand(slot + 3u));
    let gate = select(rand.x, sprayRand(cluster), source == 0u);
    let hz = array<f32, 4>(19.0, 8.4, 4.0, 3.1)[source];
    let chance = 1.0 - exp(-hz * dt);
    if (gate >= chance) { return; }

    let a = sprayRand(cluster + 1u);
    let b = sprayRand(cluster + 2u);
    let scatter = vec2f(rand.y, rand.z) * 2.0 - 1.0;
    let bearing = sprayBearing();
    let current = sea[1].zw;
    var p = vec2f(0.0);
    var outward = vec2f(0.0);
    var floorY = 0.0;
    var rockTop = 0.0;
    var immersion = 0.0;
    var contact = 1.0;
    var translation = vec3f(0.0);
    var forward = vec2f(0.0);
    var strength = 1.0;
    if (source == 0u) {
        var focus = ocean.eye.xz;
        if (hulls > 0u) {
            let vessel = sea[hull_off + 4u * (cluster % hulls)].xz;
            if (distance(ocean.eye.xz, vessel) < 45.0) { focus = vessel; }
        }
        let angle = 6.2831853 * a;
        p = focus + (2.0 + 47.0 * b) * vec2f(cos(angle), sin(angle)) + scatter * 0.21;
    } else if (source == 1u) {
        let rock = sea[rock_off + cluster % max(1u, rocks)];
        if (rock.z <= 0.001) { return; }
        let angle = 6.2831853 * a + 0.14 * scatter.x;
        outward = vec2f(cos(angle), sin(angle));
        rockTop = rock.w;
        let rim = sprayLevel(rock.xy + rock.z * outward);
        let relative = (rock.w - rim) / max(0.12, rock.w - sea[0].x);
        let ratio = clamp(sqrt(max(0.0, relative)), 0.24, 1.15);
        p = rock.xy + outward * (ratio * rock.z + 0.025 + 0.11 * rand.z);
    } else {
        let base = hull_off + 4u * (cluster % max(1u, hulls));
        let hull = sea[base];
        let motion = sea[base + 1u];
        let heading = sea[base + 2u];
        let up = sea[base + 3u];
        if (up.w <= 0.0 || up.y < 0.16 || heading.w <= 0.0) { return; }
        let right = cross(heading.xyz, up.xyz);
        let side = select(-1.0, 1.0, a > 0.5);
        outward = right.xz * side;
        forward = heading.xz;
        translation = motion.xyz;
        strength = up.w;
        let along = select(0.62 + 0.355 * b + 0.023 * scatter.x, -1.0 - 0.018 * rand.y, source == 3u);
        let centre = hull.xyz + heading.xyz * (along * hull.w);
        let taper = 1.0 - along * along;
        let beam = select(0.07 + 0.99 * taper + 0.086 * rand.z, 0.22 + 0.60 * b + 0.076 * scatter.y, source == 3u);
        let station = centre + right * (side * motion.w * beam);
        let localY = (sprayLevel(station.xz) - station.y) / up.y;
        let flare = clamp(1.0 + 0.32 * localY / heading.w, 0.67, 1.06);
        let cut = centre + right * (side * motion.w * beam * flare);
        p = cut.xz + up.xz * localY;
        floorY = cut.y;
        immersion = heading.w * up.y;
    }

    let wave = wavesSample(fftLong, fftMid, fftShort, oRepeat, p);
    let near = p - sea[7].xy;
    let shore = coastalSample(coast, oClamp, near);
    let coupled = interactionSample(wake, oClamp, near);
    let waterY = sea[0].x + wave.x + shore.x;
    let bedY = spraySeafloor(p);
    if (waterY <= bedY + 0.006) { return; }
    let vertical = clamp(wave.y + coupled.y, -4.0, 4.0);
    let jet = sprayRand(slot + 4u);
    let pulse = 0.55 + 0.45 * sprayRand(cluster + 3u);
    var intensity = 0.0;
    var planar = current;
    var lift = 0.0;
    if (source == 0u) {
        let steep = length(wave.zw) + 0.048 * max(0.0, wave.y);
        let offshore = smoothstep(0.125, 0.34, steep) * smoothstep(0.015, 0.27, wave.x);
        let outside = smoothstep(57.5, 63.75, max(abs(near.x + 0.25), abs(near.y + 0.25)));
        intensity = max(shore.y, outside * offshore);
        intensity *= 0.48 + 0.52 * smoothstep(-0.32, 1.2, vertical);
        if (intensity < 0.035) { return; }
        planar += bearing * (0.55 + 1.6 * intensity) - wave.zw * 1.2 + scatter * 0.78;
        lift = 0.64 + (1.1 + jet) * intensity + 0.64 * max(0.0, vertical);
    } else if (source == 1u) {
        let crest = max(0.0, vertical) + 1.9 * shore.y;
        let incidence = max(0.0, -dot(current + bearing * crest, outward));
        let climb = max(0.0, -dot(bearing, outward)) * crest;
        contact = smoothstep(0.01, 0.24, rockTop - waterY);
        intensity = contact * smoothstep(0.23, 3.7, incidence * 0.58 + climb);
        planar = current * 0.15 + outward * (0.84 + 2.9 * intensity * pulse) + scatter;
        lift = 0.78 + (2.3 + 3.4 * jet) * intensity * pulse + max(0.0, vertical) * 0.52;
    } else {
        let relative = translation.xz - current;
        let rise = clamp(vertical + dot(relative, wave.zw) - translation.y, -4.0, 5.0);
        let through = dot(relative, forward);
        let speed = min(15.0, length(relative));
        contact = smoothstep(0.0, 0.22, 1.0 - abs(waterY - floorY) / max(0.001, immersion));
        let slam = max(0.0, rise);
        let head = max(0.0, through);
        if (source == 2u) {
            intensity = (0.48 + 0.52 * smoothstep(-0.75, 2.2, rise))
                      * smoothstep(0.18, 6.4, 0.32 * speed + 0.68 * head + 1.24 * slam);
            planar = mix(current, translation.xz, 0.42 + 0.34 * jet)
                   + outward * (0.48 + speed * (0.21 + 0.41 * rand.w) + 0.52 * slam);
            lift = 0.56 + (0.19 + 0.43 * jet) * speed * pulse + 0.58 * slam;
        } else {
            intensity = smoothstep(0.25, 7.2, speed + 0.62 * slam);
            planar = mix(current, translation.xz, 0.21) - 0.24 * through * forward
                   + outward * (0.27 + speed * (0.12 + 0.18 * rand.w));
            lift = 0.44 + (0.09 + 0.26 * jet) * speed * pulse + 0.46 * slam;
        }
        planar += scatter * 0.51;
        lift += 0.34 * translation.y;
        intensity *= contact * strength;
    }
    intensity = min(1.0, intensity);
    if (gate >= chance * intensity) { return; }

    let mist = sprayRand(slot + 5u) < (0.13 + 0.15 * intensity);
    let seed = sprayRand(slot + 6u);
    let life = select(0.38 + 0.73 * seed, 0.74 + 0.95 * seed, mist);
    let start = vec3f(p.x, waterY, p.y);
    let velocity = vec3f(planar.x, clamp(lift, 0.34, 8.7), planar.y);
    drops[index].positionAge = vec4f(start, 0.0);
    drops[index].velocityLife = vec4f(velocity, life);
    drops[index].color = vec4f(start, f32(ocean.ids.x));
    drops[index].data = vec4f(f32(source), f32(mist), seed, intensity);
    atomicAdd(&readings[0], 1u);
    atomicMax(&readings[8], index + 1u);
    atomicAdd(&readings[11], sprayEnergy(velocity));
}

fn advanceSpray(index: u32, source: u32) {
    let dt = ocean.clock.y;
    if (any(ocean.moved.xyz != vec3f(0.0))) {
        drops[index].positionAge += vec4f(ocean.moved.xyz, 0.0);
        drops[index].color += vec4f(ocean.moved.xyz, 0.0);
    }
    let prev = drops[index];
    if (prev.velocityLife.w > 0.0) {
        let mist = prev.data.y > 0.5;
        let seed = prev.data.z;
        let drag = select(0.19 + 0.49 * (1.0 - seed), 3.8 + 2.7 * (1.0 - seed), mist);
        let spin = 6.2831853 * seed + prev.positionAge.w * 4.2;
        let air = sprayWind() * (0.36 + 0.18 * seed)
                + select(vec2f(0.0), 0.66 * vec2f(cos(spin), sin(spin)), mist);
        let updraft = select(0.0, 0.86 + 0.84 * prev.data.w, mist);
        let terminal = vec3f(air.x, updraft - 9.81 / drag, air.y);
        let stepS = min(dt, prev.velocityLife.w - prev.positionAge.w);
        let decay = exp(-drag * stepS);
        let dv = prev.velocityLife.xyz - terminal;
        let pos = prev.positionAge.xyz + terminal * stepS + dv * ((1.0 - decay) / drag);
        let age = prev.positionAge.w + stepS;
        let velocity = terminal + dv * decay;
        let hit = pos.y <= max(sprayLevel(pos.xz), spraySeafloor(pos.xz));
        let ended = prev.positionAge.w + dt >= prev.velocityLife.w;
        drops[index].positionAge = vec4f(pos, age);
        drops[index].velocityLife = vec4f(velocity, select(prev.velocityLife.w, 0.0, ended || hit));
        if (hit || ended) {
            atomicAdd(&readings[select(2u, 3u, hit)], 1u);
            atomicAdd(&readings[12], u32(round(age * 1000.0)));
        }
    }
    if (drops[index].velocityLife.w <= 0.0) { emitSpray(index, source, dt); }

    let live = drops[index];
    if (live.velocityLife.w <= 0.0) { return; }
    atomicAdd(&readings[1], 1u);
    atomicAdd(&readings[4], sprayEnergy(live.velocityLife.xyz));
    atomicMax(&readings[5], u32(round(live.positionAge.w * 1000.0)));
    atomicMax(&readings[6], u32(max(0.0, live.positionAge.y - live.color.y) * 1000.0));
    atomicAdd(&readings[7], u32(live.data.y));
    atomicMax(&readings[9], index + 1u);
    atomicAdd(&readings[10], u32(distance(live.positionAge.xz, live.color.xz) * 1000.0));
}

@compute @workgroup_size(64, 1, 1)
fn cs_main(
    @builtin(global_invocation_id) gid: vec3u,
    @builtin(local_invocation_index) lane: u32,
) {
    let source = u32(gid.x >= ocean.params.x) + u32(gid.x >= ocean.params.y) + u32(gid.x >= ocean.params.z);
    if (lane < 13u) { atomicStore(&readings[lane], 0u); }
    workgroupBarrier();
    if (gid.x < ocean.params.w) {
        advanceSpray(gid.x, source);
    }
    workgroupBarrier();
    if (lane < 13u) {
        let j = source * 16u + lane;
        let value = atomicLoad(&readings[lane]);
        if (value != 0u) {
            if (lane == 5u || lane == 6u || lane == 8u || lane == 9u) {
                atomicMax(&counters[j], value);
            } else {
                atomicAdd(&counters[j], value);
            }
            if (lane == 0u) { atomicAdd(&counters[j + 13u], value); }
            if (lane == 2u || lane == 3u) { atomicAdd(&counters[j + 12u], value); }
        }
    }
}
