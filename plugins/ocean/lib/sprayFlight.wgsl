// Grid indices correspond to the nodes, not the corners of texture pixels.
// The ABI sampler is linear and periodic. Explicit LOD also works in vertices.
fn waves(p:vec2f)->vec4f {
    let halfTexel = vec2f(.5 / 128.);
    return textureSampleLevel(fftLong, oRepeat, p/192. + halfTexel, 0.)
         + textureSampleLevel(fftMid, oRepeat, p/48. + halfTexel, 0.)
         + textureSampleLevel(fftShort, oRepeat, p/8. + halfTexel, 0.);
}

// Grid nodes run from (-64, -64) to (63.5, 63.5) metres. The final 6 m
// absorb outgoing interactions and cross-fade corrections to the open FFT.
fn coastUV(p:vec2f)->vec2f { return (p + 64.25) / 128.; }
fn coastFade(p:vec2f)->f32 {
    let r = abs(p + .25);
    return 1. - smoothstep(57.5,63.75,max(r.x,r.y));
}
fn coastal(p:vec2f)->vec4f {
    return coastFade(p) * textureSampleLevel(coast,oClamp,coastUV(p),0.);
}
fn interaction(p:vec2f)->vec4f {
    return coastFade(p) * textureSampleLevel(wake,oClamp,coastUV(p),0.);
}
fn seafloor(p:vec2f)->f32 {
    let g = clamp((p + 64.) * 2., vec2f(0.),vec2f(255.));
    let i = min(vec2u(g),vec2u(254u));
    let a = g-vec2f(i);
    let j = i.y*256u + i.x;
    return mix(mix(bed[j],bed[j+1u],a.x),mix(bed[j+256u],bed[j+257u],a.x),a.y);
}

// Four independent fixed pools avoid atomically reserving slots or changing
// another emitter's random stream when a source is turned off. A workgroup
// serves a single pool and reduces its own observations before global writes.
var<workgroup> readings: array<atomic<u32>, 13>;

fn sprayHash(n: u32) -> u32 {
    let state = n * 747796405u + 2891336453u;
    let v = ((state >> ((state >> 28u) + 4u)) ^ state) * 277803737u;
    return (v >> 22u) ^ v;
}
fn sprayRand(n: u32) -> f32 {
    return f32(sprayHash(n) >> 8u) * (1. / 16777216.);
}
fn sprayLevel(p: vec2f) -> f32 {
    return sea[0].x + waves(p).x + coastal(p).x;
}
fn sprayWind() -> vec2f { return sea[1].xy * sea[0].z; }
fn sprayBearing() -> vec2f {
    let d = .015 * sprayWind() + sea[2].xy * sea[2].z + sea[3].xy * sea[3].z;
    return d / max(.001, length(d));
}
fn sprayEnergy(v: vec3f) -> u32 {
    return u32(round(50. * min(dot(v, v), 10000.)));
}

// Emit clusters rather than unrelated points. The packet controls position
// and onset. Each lane has its own jitter, velocity, droplet size and life.
fn emitSpray(index: u32, source: u32, dt: f32) {
    if ((u32(sea[4].y) & (16u << source)) == 0u || dt <= 0.) { return; }
    let hulls = min(4u, u32(sea[5].x));
    let rocks = min(8u, u32(sea[5].z));
    if ((source == 1u && rocks == 0u) || (source >= 2u && hulls == 0u)) { return; }
    if ((oe.ids.w & 4u) != 0u && (index & 1u) != 0u) { return; }

    let stepKey = u32(sea[4].x) + 65537u * oe.ids.x;
    let cluster = sprayHash(stepKey + index / 8u);
    let slot = sprayHash(stepKey ^ (index * 3571u));
    let rand = vec4f(sprayRand(slot), sprayRand(slot+1u), sprayRand(slot+2u), sprayRand(slot+3u));
    let gate = select(rand.x, sprayRand(cluster), source == 0u);
    // Reject most idle lanes before fetching the spectral and coast textures.
    let hz = array(19., 8.4, 4., 3.1)[source];
    let chance = 1. - exp(-hz * dt);
    if (gate >= chance) { return; }

    let a = sprayRand(cluster+1u);
    let b = sprayRand(cluster+2u);
    let scatter = vec2f(rand.y, rand.z) * 2. - 1.;
    let bearing = sprayBearing();
    let current = sea[1].zw;
    var p = vec2f();
    var outward = vec2f();
    var floorY = 0.;
    var rockTop = 0.;
    var immersion = 0.;
    var contact = 1.;
    var translation = vec3f();
    var forward = vec2f();
    var strength = 1.;
    if (source == 0u) {
        // Concentrate finite tracers near the moving vessel, or near the
        // observer when no vessel is close. Existing drops stay in world space.
        var focus = oe.eye.xz;
        if (hulls > 0u) {
            let vessel = sea[6u + 4u * (cluster % hulls)].xz;
            if (distance(oe.eye.xz, vessel) < 45.) { focus = vessel; }
        }
        let angle = 6.2831853 * a;
        p = focus + (2. + 47. * b) * vec2f(cos(angle), sin(angle)) + scatter * .21;
    } else if (source == 1u) {
        let rock = sea[30u + cluster % max(1u, rocks)];
        if (rock.z <= .001) { return; }
        let angle = 6.2831853 * a + .14 * scatter.x;
        outward = vec2f(cos(angle), sin(angle));
        rockTop = rock.w;
        // The rock cap is parabolic inside the still-water contour and
        // tapers into submerged terrain outside it. Refine at the moving lip.
        let rim = sprayLevel(rock.xy + rock.z * outward);
        let relative = (rock.w - rim) / max(.12, rock.w - sea[0].x);
        let ratio = clamp(sqrt(max(0., relative)), .24, 1.15);
        p = rock.xy + outward * (ratio * rock.z + .025 + .11 * rand.z);
    } else {
        let base = 6u + 4u * (cluster % max(1u, hulls));
        let hull = sea[base];
        let motion = sea[base+1u];
        let heading = sea[base+2u];
        let up = sea[base+3u];
        if (up.w <= 0. || up.y < .16 || heading.w <= 0.) { return; }
        let right = cross(heading.xyz, up.xyz);
        let side = select(-1., 1., a > .5);
        outward = right.xz * side;
        forward = heading.xz;
        translation = motion.xyz;
        strength = up.w;
        // A generic tapered entry and a transom, in the hull's pitched and
        // rolled local frame. The waterline controls immersion and beam.
        let along = select(.62 + .355 * b + .023 * scatter.x,
                            -1. - .018 * rand.y, source == 3u);
        let centre = hull.xyz + heading.xyz * (along * hull.w);
        let taper = 1. - along * along;
        let beam = select(.07 + .99 * taper + .086 * rand.z,
                          .22 + .60 * b + .076 * scatter.y, source == 3u);
        let station = centre + right * (side * motion.w * beam);
        let localY = (sprayLevel(station.xz) - station.y) / up.y;
        let flare = clamp(1. + .32 * localY / heading.w, .67, 1.06);
        let cut = centre + right * (side * motion.w * beam * flare);
        p = cut.xz + up.xz * localY;
        floorY = cut.y;
        immersion = heading.w * up.y;
    }

    let wave = waves(p);
    let shore = coastal(p);
    let coupled = interaction(p);
    let waterY = sea[0].x + wave.x + shore.x;
    let bedY = seafloor(p);
    if (waterY <= bedY + .006) { return; }
    let vertical = clamp(wave.y + coupled.y, -4., 4.);
    let jet = sprayRand(slot+4u);
    let pulse = .55 + .45 * sprayRand(cluster+3u);
    var intensity = 0.;
    var planar = current;
    var lift = 0.;
    if (source == 0u) {
        // Use the actual breaking front. Outside the near-field solver the
        // same rising-steep-face criterion is evaluated on the offshore FFT.
        let steep = length(wave.zw) + .048 * max(0., wave.y);
        let offshore = smoothstep(.125, .34, steep) * smoothstep(.015, .27, wave.x);
        let outside = smoothstep(57.5, 63.75, max(abs(p.x+.25), abs(p.y+.25)));
        intensity = max(shore.y, outside * offshore);
        intensity *= .48 + .52 * smoothstep(-.32, 1.2, vertical);
        if (intensity < .035) { return; }
        planar += bearing * (.55 + 1.6 * intensity) - wave.zw * 1.2 + scatter * .78;
        lift = .64 + (1.1 + jet) * intensity + .64 * max(0., vertical);
    } else if (source == 1u) {
        // Only the windward or rising face of an emergent rock can shed a
        // plume. A submerged rock or dry terrain produces no droplets.
        let crest = max(0., vertical) + 1.9 * shore.y;
        let incidence = max(0., -dot(current + bearing * crest, outward));
        let climb = max(0., -dot(bearing, outward)) * crest;
        contact = smoothstep(.01, .24, rockTop - waterY);
        intensity = contact * smoothstep(.23, 3.7, incidence * .58 + climb);
        planar = current * .15 + outward * (.84 + 2.9 * intensity * pulse) + scatter;
        lift = .78 + (2.3 + 3.4 * jet) * intensity * pulse + max(0., vertical) * .52;
    } else {
        let relative = translation.xz - current;
        let rise = clamp(vertical + dot(relative, wave.zw) - translation.y, -4., 5.);
        let through = dot(relative, forward);
        let speed = min(15., length(relative));
        contact = smoothstep(0., .22, 1. - abs(waterY - floorY) / max(.001, immersion));
        let slam = max(0., rise);
        let head = max(0., through);
        if (source == 2u) {
            intensity = (.48 + .52 * smoothstep(-.75, 2.2, rise))
                      * smoothstep(.18, 6.4, .32 * speed + .68 * head + 1.24 * slam);
            planar = mix(current, translation.xz, .42 + .34 * jet)
                   + outward * (.48 + speed * (.21 + .41 * rand.w) + .52 * slam);
            lift = .56 + (.19 + .43 * jet) * speed * pulse + .58 * slam;
        } else {
            intensity = smoothstep(.25, 7.2, speed + .62 * slam);
            planar = mix(current, translation.xz, .21) - .24 * through * forward
                   + outward * (.27 + speed * (.12 + .18 * rand.w));
            lift = .44 + (.09 + .26 * jet) * speed * pulse + .46 * slam;
        }
        planar += scatter * .51;
        lift += .34 * translation.y;
        intensity *= contact * strength;
    }
    intensity = min(1., intensity);
    if (gate >= chance * intensity) { return; }

    let mist = sprayRand(slot+5u) < (.13 + .15 * intensity);
    let seed = sprayRand(slot+6u);
    let life = select(.38 + .73 * seed, .74 + .95 * seed, mist);
    let start = vec3f(p.x, waterY, p.y);
    let velocity = vec3f(planar.x, clamp(lift, .34, 8.7), planar.y);
    drops[index].positionAge = vec4f(start, 0.);
    drops[index].velocityLife = vec4f(velocity, life);
    drops[index].color = vec4f(start, f32(oe.ids.x));
    drops[index].data = vec4f(f32(source), f32(mist), seed, intensity);
    atomicAdd(&readings[0], 1u);
    atomicMax(&readings[8], index+1u);
    atomicAdd(&readings[11], sprayEnergy(velocity));
}

fn advanceSpray(index: u32, source: u32) {
    let dt = oe.clock.y;
    let prev = drops[index];
    if (prev.velocityLife.w > 0.) {
        // Closed-form linear drag with gravity for arbitrary elapsed ticks.
        // Small droplets entrain in a turbulent, wind-driven plume. Larger
        // drops retain the boat or wave velocity longer and fall ballistically.
        let mist = prev.data.y > .5;
        let seed = prev.data.z;
        let drag = select(.19 + .49 * (1. - seed), 3.8 + 2.7 * (1. - seed), mist);
        let spin = 6.2831853 * seed + prev.positionAge.w * 4.2;
        let air = sprayWind() * (.36 + .18 * seed)
                + select(vec2f(), .66 * vec2f(cos(spin), sin(spin)), mist);
        let updraft = select(0., .86 + .84 * prev.data.w, mist);
        let terminal = vec3f(air.x, updraft - 9.81 / drag, air.y);
        let stepS = min(dt, prev.velocityLife.w - prev.positionAge.w);
        let decay = exp(-drag * stepS);
        let dv = prev.velocityLife.xyz - terminal;
        let pos = prev.positionAge.xyz + terminal * stepS + dv * ((1. - decay) / drag);
        let age = prev.positionAge.w + stepS;
        let velocity = terminal + dv * decay;
        let hit = pos.y <= max(sprayLevel(pos.xz), seafloor(pos.xz));
        let ended = prev.positionAge.w + dt >= prev.velocityLife.w;
        drops[index].positionAge = vec4f(pos, age);
        drops[index].velocityLife = vec4f(velocity, select(prev.velocityLife.w, 0., ended || hit));
        if (hit || ended) {
            atomicAdd(&readings[select(2u,3u,hit)], 1u);
            atomicAdd(&readings[12], u32(round(age * 1000.)));
        }
    }
    if (drops[index].velocityLife.w <= 0.) { emitSpray(index, source, dt); }

    let live = drops[index];
    if (live.velocityLife.w <= 0.) { return; }
    atomicAdd(&readings[1], 1u);
    atomicAdd(&readings[4], sprayEnergy(live.velocityLife.xyz));
    atomicMax(&readings[5], u32(round(live.positionAge.w * 1000.)));
    atomicMax(&readings[6], u32(max(0., live.positionAge.y - live.color.y) * 1000.));
    atomicAdd(&readings[7], u32(live.data.y));
    atomicMax(&readings[9], index+1u);
    atomicAdd(&readings[10], u32(distance(live.positionAge.xz, live.color.xz) * 1000.));
}

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) gid: vec3u,
           @builtin(local_invocation_index) lane: u32) {
    let source = u32(gid.x >= oe_params.x) + u32(gid.x >= oe_params.y) + u32(gid.x >= oe_params.z);
    if (lane < 13u) { atomicStore(&readings[lane], 0u); }
    workgroupBarrier();
    advanceSpray(gid.x, source);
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
