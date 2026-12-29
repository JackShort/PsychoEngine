// Streamed-world ground, structured cell visuals, imported models, HLOD
// quadrant clusters, stand-ins and GPU-instanced vegetation. Evaluates
// layered terrain materials in rebase-invariant world coordinates, analytic
// heightfield directional horizon self-shadowing, PBR-like sun specular and
// complementary 4x4 Bayer screen-door cross-fade.
// Match FoliageBend in global.wgsl.
struct FarBend {
    base: vec4f,
    turn: vec4f,
    size: vec4f,
    reach: vec4f,
}
struct U {
    clip: mat4x4f,
    previous: mat4x4f,
    eye: vec4f,
    sun: vec4f,
    direct: vec4f,
    aerial: vec4f,
    screen: vec4f,
    origin_cell: vec4i,
    world_phase: vec4f,
    bend: vec4u,
    bends: array<FarBend, 128>,
    // Sun cascades, as in global.wgsl: near, far, two distant, detail.
    sun_clip: array<mat4x4f, 5>,
    sun_pitch: vec4f, // texel size in metres of the first four
    sun_depth: vec4f, // metres spanned by clip depth
    sun_mid: vec4f,   // clip depth of the centre
    sun_more: vec4f,  // cascade count, detail cascade ready, its texel size
    // The sky to fade to: 2 in x for the one with clouds, the angle that it is
    // turned by in y, and what `sky_image` holds in w, as in global.wgsl.
    sky: vec4f,
    zenith: vec4f,
    gust: vec4f,  // how far the origin has moved, and the wind on plants
    clock: vec4f, // seconds now and in the last frame
    // The wide probe grid: where its first probe is and the step between them,
    // its centre and the step upward, its size and first record, and the slot
    // of the first probe with whether the grid may be read.
    grid: vec4f,
    grid_mid: vec4f,
    grid_size: vec4u,
    grid_slot: vec4u,
}
@group(1) @binding(0) var<uniform> u: U;
@group(1) @binding(1) var far_pair: texture_depth_2d_array;
@group(1) @binding(2) var far_distant: texture_depth_2d_array;
@group(1) @binding(3) var sun_filter: sampler_comparison;
@group(1) @binding(4) var far_sky: texture_2d<f32>;
@group(1) @binding(5) var far_wrap: sampler;
@group(1) @binding(6) var<storage, read> far_probes: array<array<vec4u, 4>>; // Probe in light.wgsl

struct V {
    @builtin(position) pos: vec4f,
    @location(0) p: vec3f,
    @location(1) n: vec3f,
    @location(2) c: vec3f,
    @location(3) old: vec4f,
    @location(4) mat: vec4f,
    @location(5) aux: vec4f,
    @location(6) surf: vec4f,
    // Bounce light, as in Fill. All zero without.
    @location(7) red: vec4f,
    @location(8) green: vec4f,
    @location(9) blue: vec4f,
    @location(10) balance: f32,
}
// Light from all around a point, for each colour the mean and what a normal
// adds to it, and probe_balance in light.wgsl.
struct Fill {
    red: vec4f,
    green: vec4f,
    blue: vec4f,
    balance: f32,
}
struct Pixel {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
}

const FAR_PI: f32 = 3.14159265;
const HALF_PI: f32 = 1.57079633;

fn srgb(c: vec3f) -> vec3f {
    return pow(max(c, vec3f(0.)), vec3f(2.2));
}

// ---- Shared with the path tracer, which finds these two lines by their text ----
// Periodic integer hash over a power-of-two torus of period `per` cells.
// Because every octave period divides WORLD_PERIOD_M (1024 m), floating-origin
// rebases leave every surface noise evaluation bit-for-bit invariant.
fn hash2p(ix: i32, iz: i32, per: i32) -> f32 {
    let mask = per - 1;
    let ux = u32(ix & mask);
    let uz = u32(iz & mask);
    var h = ux * 374761393u + uz * 668265263u + u32(per) * 1442695041u;
    h = (h ^ (h >> 13u)) * 1274126177u;
    h = h ^ (h >> 16u);
    return f32(h & 0x00ffffffu) * (1.0 / 16777216.0);
}

fn pnoise(xz: vec2f, cell_m: f32, per_cells: i32) -> f32 {
    let q = xz / cell_m;
    let f = floor(q);
    let t = q - f;
    let s = t * t * (3.0 - 2.0 * t);
    let ix = i32(f.x);
    let iz = i32(f.y);
    let a = hash2p(ix, iz, per_cells);
    let b = hash2p(ix + 1, iz, per_cells);
    let c = hash2p(ix, iz + 1, per_cells);
    let d = hash2p(ix + 1, iz + 1, per_cells);
    return mix(mix(a, b, s.x), mix(c, d, s.x), s.y);
}

// What the ground is made of, before any light reaches it.
struct FarGround {
    n: vec3f,
    albedo: vec3f,
    roughness: f32,
}
// Layered rebase-invariant terrain materials and micro-normals. `wxz` is in
// wrapped world metres, `wy` in metres above the world's origin, `curv` as
// normal8_curv() in far_field.rs packs it, and `d` the distance to the eye.
fn far_ground(wxz: vec2f, wy: f32, curv: f32, d: f32, normal: vec3f, albedo: vec3f) -> FarGround {
    var n = normal;
    let n_macro = pnoise(wxz, 32.0, 32);
    let n_med = pnoise(wxz, 8.0, 128);
    let n_fine = pnoise(wxz, 2.0, 512);
    let fbm = n_macro * 0.50 + n_med * 0.32 + n_fine * 0.18;

    // Distance-faded micro-normal variation so close ground has rich detail without horizon shimmer.
    let micro_fade = exp(-d * 0.022);
    if micro_fade > 0.02 {
        let eps = 0.35;
        let h0 = pnoise(wxz, 0.5, 2048);
        let hx = pnoise(wxz + vec2f(eps, 0.0), 0.5, 2048);
        let hz = pnoise(wxz + vec2f(0.0, eps), 0.5, 2048);
        let grad = vec2f(hx - h0, hz - h0) * (0.28 * micro_fade);
        n = normalize(vec3f(n.x - grad.x, n.y, n.z - grad.y));
    }

    // 1) Meadow / turf base modulated subtly in linear space (preserves green meadow chroma).
    let meadow_tint = mix(vec3f(0.88, 0.94, 0.84), vec3f(1.08, 1.08, 0.96), fbm);
    var surf = albedo * meadow_tint;

    // 2) Valley sediment / shoreline dirt in low elevations or concave crevices.
    let low_mask = smoothstep(-0.10, -1.15, wy - (n_macro - 0.5) * 0.5);
    let valley_mask = clamp(-curv * 0.85, 0.0, 0.45);
    let dirt_w = clamp(max(low_mask * 0.65, valley_mask * (0.5 + 0.5 * n_med)), 0.0, 0.72);
    let dirt_col = mix(vec3f(0.15, 0.115, 0.072), vec3f(0.24, 0.19, 0.125), n_fine);
    surf = mix(surf, dirt_col, dirt_w);

    // 3) Stratified rock on steep slopes.
    let slope = 1.0 - clamp(n.y, 0.0, 1.0);
    let rock_w = smoothstep(0.14, 0.40, slope + (n_med - 0.5) * 0.10);
    let strata = 0.5 + 0.5 * sin(wy * 4.8 + n_med * 3.4);
    let rock_col = mix(vec3f(0.17, 0.165, 0.155), vec3f(0.26, 0.23, 0.195), strata * 0.7 + n_fine * 0.3);
    surf = mix(surf, rock_col, rock_w);

    return FarGround(n, surf, mix(mix(0.86, 0.92, dirt_w), 0.68, rock_w));
}
// ---- End of what is shared ----

fn bayer4(px: vec2u) -> f32 {
    let x = px.x & 3u;
    let y = px.y & 3u;
    let idx = y * 4u + x;
    var m = 0.0;
    switch idx {
        case 0u: { m = 0.0; }
        case 1u: { m = 8.0; }
        case 2u: { m = 2.0; }
        case 3u: { m = 10.0; }
        case 4u: { m = 12.0; }
        case 5u: { m = 4.0; }
        case 6u: { m = 14.0; }
        case 7u: { m = 6.0; }
        case 8u: { m = 3.0; }
        case 9u: { m = 11.0; }
        case 10u: { m = 1.0; }
        case 11u: { m = 9.0; }
        case 12u: { m = 15.0; }
        case 13u: { m = 7.0; }
        case 14u: { m = 13.0; }
        default: { m = 5.0; }
    }
    return (m + 0.5) * (1.0 / 16.0);
}

fn place_terrain(p: vec3f, c: vec4f, n: vec4f, h: vec4f) -> V {
    var v: V;
    v.pos = u.clip * vec4f(p, 1.);
    v.old = u.previous * vec4f(p, 1.);
    v.p = p;
    v.n = n.xyz;
    v.c = srgb(c.rgb);
    v.mat = vec4f(0.84, 0.0, 0.0, 1.0);
    v.aux = h;
    v.surf = vec4f(0.0, n.w, c.a, 0.0);
    return v;
}

@vertex fn terrain(
    @location(0) p: vec3f,
    @location(1) c: vec4f,
    @location(2) n: vec4f,
    @location(3) h: vec4f,
) -> V {
    return place_terrain(p, c, n, h);
}

// Geometry past the far plane keeps its screen position. Its depth moves to
// a thin positive band just above 0 (sky) in Reverse-Z, behind everything
// inside the far plane, ordered by distance so hills still hide stand-ins.
// screen.z is the farthest drawn distance; screen.w is the camera far plane.
fn behind(v: V) -> V {
    var o = v;
    let start = max(1., select(400., u.screen.w * 0.82, u.screen.w > 0.));
    let t = clamp((distance(u.eye.xyz, v.p) - start) / max(1., u.screen.z - start), 0., 1.);
    o.pos.z = o.pos.w * exp2(-24. - 12. * t);
    return o;
}

@vertex fn terrain_horizon(
    @location(0) p: vec3f,
    @location(1) c: vec4f,
    @location(2) n: vec4f,
    @location(3) h: vec4f,
) -> V {
    return behind(place_terrain(p, c, n, h));
}

fn rotate(q: vec4f, v: vec3f) -> vec3f {
    let t = 2. * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}

// Foliage bend volumes. Match foliage_press in main.wgsl. A tuft's weight is
// the square of its height above the root, the share the sway uses.
fn bend_local(d:vec3f,turn:vec4f)->vec3f{
    let t=-2.*cross(turn.xyz,d);
    return d+turn.w*t-cross(turn.xyz,t);
}
// Match bend_stir in main.wgsl.
fn bend_stir(p:vec3f)->f32{
    if u.bend.z==0u{return 0.;}
    let near=p-u.bends[select(64u,0u,u.bend.x>0u)].base.xyz;
    if dot(near,near)>bitcast<f32>(u.bend.w){return 0.;}
    var most=0.;
    let cur=min(u.bend.x,64u);
    let prev=min(u.bend.y,64u);
    for(var i=0u;i<cur;i++){
        let b=u.bends[i];
        let heat=b.reach.w;
        if heat<=most{continue;}
        let d=p-b.base.xyz;
        if dot(d,d)>2.*b.reach.x+.2451{continue;}
        let q=bend_local(d,b.turn);
        let gap=length(max(vec3f(abs(q.x)-b.size.x,max(q.y-b.size.y,-q.y),abs(q.z)-b.size.z),vec3f(0.)));
        most=max(most,heat*(1.-smoothstep(b.size.w,b.size.w+.35,gap)));
    }
    for(var i=0u;i<prev;i++){
        let b=u.bends[64u+i];
        let heat=b.reach.w;
        if heat<=most{continue;}
        let d=p-b.base.xyz;
        if dot(d,d)>2.*b.reach.x+.2451{continue;}
        let q=bend_local(d,b.turn);
        let gap=length(max(vec3f(abs(q.x)-b.size.x,max(q.y-b.size.y,-q.y),abs(q.z)-b.size.z),vec3f(0.)));
        most=max(most,heat*(1.-smoothstep(b.size.w,b.size.w+.35,gap)));
    }
    return most;
}
fn bend_up(q:vec4f)->vec3f{
    return vec3f(2.*(q.x*q.y-q.w*q.z),1.-2.*(q.x*q.x+q.z*q.z),2.*(q.y*q.z+q.w*q.x));
}
// Positive clearance keeps the original straight press. A negative
// value instead gives the lateral sweep, with no drop below the sole.
// Evaluate each sweep at the original swayed point. Blending by pressure
// prevents overlapping release samples from flattening the stem repeatedly.
fn foliage_press(at:vec3f,weight:f32,first:u32,count:u32)->vec3f{
    var p=at;
    var sweep=vec3f(0.);
    var total=0.;
    for(var i=0u;i<min(count,64u);i++){
        let b=u.bends[first+i];
        let outward=b.reach.z<0.;
        let d=select(p,at,outward)-b.base.xyz;
        if dot(d,d)>b.reach.x{continue;}
        let q=bend_local(d,b.turn);
        let drop=q.y+max(0.,b.reach.z);
        if drop<=0.{continue;}
        let outside=max(vec3f(abs(q.x)-b.size.x,q.y-b.size.y,abs(q.z)-b.size.z),vec3f(0.));
        if dot(outside,outside)>=b.size.w*b.size.w{continue;}
        let press=b.base.w*(1.-smoothstep(0.,b.size.w,length(outside)))*min(1.,weight*b.reach.y);
        let up=bend_up(b.turn);
        let distance=drop*press;
        if !outward{p-=up*distance;continue;}
        let radial=d-up*q.y;
        // A rounded centre prevents a leaf from snapping through 180
        // degrees as the foot passes. Tips yield more than the lower stem.
        let soft=.32*min(b.size.x,b.size.z);
        let side=radial*inverseSqrt(dot(radial,radial)+soft*soft);
        let curve=(-b.reach.z)*(.43+.57*sqrt(weight));
        let influence=distance*distance;
        sweep+=(side*curve-up)*(distance*influence);
        total+=influence;
    }
    if total>0.{p+=sweep/total;}
    return p;
}

// Instances carry centre + surface mode, quaternion, half extents + 24-bit
// sRGB colour, and PBR material attributes (roughness, metallic, emission,
// signed cross-fade/opacity).
// The light that a live surface past the probe grids gets: that of the probes at
// the edge of the wide one. Match grid_edge in light.wgsl.
fn far_fill(p: vec3f) -> Fill {
    var o: Fill;
    if u.grid_slot.w == 0u {
        return o;
    }
    let size = u.grid_size.xyz;
    let step = vec3f(u.grid.w, u.grid_mid.w, u.grid.w);
    let half = (.5 * (vec3f(size) - 1.) - vec3f(1., .75, 1.)) * step;
    let out = p - u.grid_mid.xyz;
    let fit = half / max(abs(out), vec3f(.001));
    let back = min(1., min(fit.x, min(fit.y, fit.z))) - step.x / max(.001, length(out));
    for (var i = 0u; i < 2u; i++) {
        let at = u.grid_mid.xyz + select(clamp(out, -half, half), out * max(0., back), i > 0u);
        let b = clamp((at - u.grid.xyz) / step, vec3f(0.), vec3f(size) - 1.001);
        let low = vec3u(floor(b));
        let share = fract(b);
        var sum = 0.;
        var bright = 0.;
        for (var j = 0u; j < 8u; j++) {
            let k = (vec3u(j) & vec3u(1u, 2u, 4u)) != vec3u(0u);
            let c = low + select(vec3u(0u), vec3u(1u), k) + u.grid_slot.xyz;
            let slot = select(c, c - size, c >= size);
            let probe = far_probes[u.grid_size.w + slot.x + size.x * (slot.z + slot.y * size.z)];
            if (probe[0].w & 1u) == 0u {
                continue;
            }
            let t = select(1. - share, share, k);
            let w = t.x * t.y * t.z;
            let m0 = unpack2x16float(probe[1].x);
            let m1 = unpack2x16float(probe[1].y);
            let x0 = unpack2x16float(probe[1].z);
            let x1 = unpack2x16float(probe[1].w);
            let y0 = unpack2x16float(probe[2].x);
            let y1 = unpack2x16float(probe[2].y);
            o.red += vec4f(m0.x, x0.x, y0.x, m1.y) * w;
            o.green += vec4f(m0.y, x0.y, y0.y, x1.y) * w;
            o.blue += vec4f(m1.x, x1.x, y1.x, y1.y) * w;
            let y = dot(vec3f(m0, m1.x), vec3f(.2126, .7152, .0722)) * w;
            o.balance += f32(bitcast<i32>(probe[0].w) >> 20u) * (1. / 2047.) * y;
            bright += y;
            sum += w;
        }
        if sum > .001 {
            return Fill(o.red / sum, o.green / sum, o.blue / sum, o.balance / max(bright, 1e-6));
        }
        o = Fill();
    }
    return o;
}
fn fill_light(f: Fill, n: vec3f) -> vec3f {
    // As in grid_dir (light.wgsl).
    let about = vec4f(1. + f.balance * (1.875 * n.y * n.y - .625 * dot(n, n)), n);
    return max(vec3f(0.), vec3f(dot(f.red, about), dot(f.green, about), dot(f.blue, about)));
}
fn shape(p: vec3f, n: vec3f, centre: vec4f, q: vec4f, half: vec4f, mat: vec4f) -> V {
    let bits = u32(half.w);
    let c = vec3f(f32((bits >> 16u) & 255u), f32((bits >> 8u) & 255u), f32(bits & 255u)) / 255.;
    var local = p * half.xyz;
    let mode = centre.w;
    var blade_h = 0.0;
    if mode > 1.5 {
        // Vegetation tuft: rebase-invariant gentle wind sway anchored at base (p.y == 0).
        blade_h = clamp(p.y, 0.0, 1.0);
        let w = centre.xz + u.world_phase.xz;
        let k = 0.5399612; // exact 88 * 2*PI / 1024 rad/m
        let phase = w.x * k + w.y * (k * 0.75) + u.world_phase.w * 2.15;
        let sway = sin(phase) * 0.09 * blade_h * blade_h;
        local.x += sway;
        local.z += cos(phase * 0.85) * 0.06 * blade_h * blade_h;
    }
    let swayed = centre.xyz + rotate(q, local);
    var world = swayed;
    var before = swayed;
    if mode > 1.5 && (u.bend.x | u.bend.y) != 0u {
        world = foliage_press(swayed, blade_h * blade_h, 0u, u.bend.x);
        before = foliage_press(swayed, blade_h * blade_h, 64u, u.bend.y);
    }
    let normal = rotate(q, normalize(n / max(half.xyz, vec3f(0.001))));
    var v: V;
    v.pos = u.clip * vec4f(world, 1.);
    v.old = u.previous * vec4f(before, 1.);
    v.p = world;
    v.n = normal;
    v.c = srgb(c);
    v.mat = mat;
    v.aux = vec4f(mode, blade_h, 1.0, 0.0);
    // surf.x: 1.0 = visual/model, 2.0 = HLOD cluster, 3.0 = vegetation
    v.surf = vec4f(mode + 1.0, blade_h, 1.0, 0.0);
    if mode < 1.5 {
        let fill = far_fill(world);
        v.red = fill.red;
        v.green = fill.green;
        v.blue = fill.blue;
        v.balance = fill.balance;
    }
    return v;
}

@vertex fn proxy(
    @location(0) p: vec3f,
    @location(1) n: vec3f,
    @location(2) centre: vec4f,
    @location(3) q: vec4f,
    @location(4) half: vec4f,
    @location(5) mat: vec4f,
) -> V {
    return shape(p, n, centre, q, half, mat);
}

@vertex fn proxy_horizon(
    @location(0) p: vec3f,
    @location(1) n: vec3f,
    @location(2) centre: vec4f,
    @location(3) q: vec4f,
    @location(4) half: vec4f,
    @location(5) mat: vec4f,
) -> V {
    return behind(shape(p, n, centre, q, half, mat));
}

fn terrain_horizon_shadow(h: vec4f, sun: vec3f) -> vec2f {
    // h = (+X, -X, +Z, -Z) horizon angles normalized to [0, 1] -> [0, PI/2].
    let wx = max(sun.x, 0.0);
    let wnx = max(-sun.x, 0.0);
    let wz = max(sun.z, 0.0);
    let wnz = max(-sun.z, 0.0);
    let wsum = max(wx + wnx + wz + wnz, 1e-4);
    let dir_h = (h.x * wx + h.y * wnx + h.z * wz + h.w * wnz) / wsum;
    let horizon_rad = dir_h * HALF_PI;
    let sun_elev = asin(clamp(sun.y, 0.0, 1.0));
    let sun_vis = smoothstep(horizon_rad - 0.08, horizon_rad + 0.14, sun_elev);
    let avg_h = (h.x + h.y + h.z + h.w) * 0.25;
    let sky_ao = clamp(1.0 - 0.48 * avg_h, 0.48, 1.0);
    return vec2f(sun_vis, sky_ao);
}

// Sun visibility from the cascades the scene drew. The choice of cascade and
// the blend across borders follow umbra in light.wgsl, with a fixed filter.
fn far_side(i: u32) -> f32 {
    if i < 2u {
        return f32(textureDimensions(far_pair).x);
    }
    return f32(textureDimensions(far_distant).x);
}
fn far_edge(i: u32, p: vec3f) -> f32 {
    let c = u.sun_clip[i] * vec4f(p, 1.);
    if u.sun_more.x <= 2. || i == 4u {
        return max(abs(c.x), abs(c.y));
    }
    let half = .5 * u.sun_pitch[i] * far_side(i);
    return length(vec3f(c.xy * half, (c.z - u.sun_mid[i]) * u.sun_depth[i])) / half;
}
fn sun_tap(i: u32, p: vec3f, n: vec3f, sun: vec3f) -> f32 {
    var pitch = u.sun_more.z;
    if i < 4u {
        pitch = u.sun_pitch[i];
    }
    let q = p + n * (.68 - .44 * max(dot(n, sun), 0.)) * pitch + sun * pitch * .34;
    let c = u.sun_clip[i] * vec4f(q, 1.);
    let uv = c.xy * vec2f(.5, -.5) + .5;
    if any(uv < vec2f(.002)) || any(uv > vec2f(.998)) || c.z < 0. || c.z > 1. {
        return 1.;
    }
    // At least two centimetres wide, so the detail cascade stays soft.
    let reach = max(1.6, .02 / pitch) / far_side(i);
    var lit = 0.;
    for (var k = 0u; k < 8u; k++) {
        let a = f32(k) * 2.39996323;
        let at = uv + sqrt((f32(k) + .5) / 8.) * reach * vec2f(cos(a), sin(a));
        if i < 2u {
            lit += textureSampleCompareLevel(far_pair, sun_filter, at, i32(i), c.z);
        } else {
            lit += textureSampleCompareLevel(far_distant, sun_filter, at, i32(i) - 2, c.z);
        }
    }
    return lit / 8.;
}
fn sun_walk(p: vec3f, n: vec3f, sun: vec3f) -> f32 {
    let count = u32(u.sun_more.x);
    if count == 0u {
        return 1.;
    }
    var i = 0u;
    var edge = 0.;
    for (; i < count; i++) {
        edge = far_edge(i, p);
        if edge < .985 || i + 1u == count {
            break;
        }
    }
    if edge >= .985 {
        return 1.;
    }
    let a = sun_tap(i, p, n, sun);
    if edge <= .88 {
        return a;
    }
    var next = 1.;
    if i + 1u < count {
        next = sun_tap(i + 1u, p, n, sun);
    }
    return mix(a, next, smoothstep(.88, .985, edge));
}
// How surely the cascades hold everything that shades a point: 1 up to where
// the widest of them fades out.
fn far_known(p: vec3f) -> f32 {
    let count = u32(u.sun_more.x);
    if count == 0u {
        return 0.;
    }
    return 1. - smoothstep(.88, .985, far_edge(count - 1u, p));
}
fn far_umbra(p: vec3f, n: vec3f, sun: vec3f) -> f32 {
    if u.sun_more.y > 0. {
        let edge = far_edge(4u, p);
        if edge < .985 {
            let a = sun_tap(4u, p, n, sun);
            if edge <= .88 {
                return a;
            }
            return mix(a, sun_walk(p, n, sun), smoothstep(.88, .985, edge));
        }
    }
    return sun_walk(p, n, sun);
}

// The sky that distance fades to. Match horizon in global.wgsl.
fn far_horizon(v: vec3f) -> vec3f {
    let size = vec2f(textureDimensions(far_sky, 0));
    let around = .5 + atan2(v.z, v.x + .000001) * .159154943;
    let down = acos(clamp(v.y, -1., 1.)) * .318309886;
    if u.sky.w > 1.5 {
        let edge = 1. / 2048.;
        let c = textureSampleLevel(far_sky, far_wrap, vec2f(around + u.sky.y / 6.28318531, clamp(down, edge, 1. - edge)), 0.).rgb;
        return (exp2(c * 15.) - 1.) * (1. / 512.) * u.zenith.rgb;
    }
    if u.sky.w > .5 {
        return u.zenith.rgb;
    }
    if u.sky.x > 1.5 {
        let edge = .5 / max(1., size.y);
        return textureSampleLevel(far_sky, far_wrap, vec2f(around, clamp(down, edge, 1. - edge)), 0.).rgb;
    }
    let t = vec2f((1. - dot(v, u.sun.xyz)) * .5, v.y);
    let uv = (.5 + sqrt(clamp(t, vec2f(0.), vec2f(1.))) * (size - 1.)) / size;
    return textureSampleLevel(far_sky, far_wrap, uv, 0.).rgb;
}
// Match aerial_transmittance in global.wgsl.
fn far_air(p: vec3f, d: f32) -> f32 {
    let h = max(vec2f(0.), vec2f(u.eye.y, p.y) - u.aerial.z) / max(.001, u.aerial.y);
    let span = abs(h.y - h.x);
    let density = exp(-min(h.x, h.y)) * select(1. - span * .5, (1. - exp(-span)) / max(.0001, span), span > .001);
    return exp(-d * (u.aerial.x * density + u.aerial.w));
}
// The light around a distant model as it mirrors it. The part of the lobe is after Karis 2014.
fn far_mirror(fill: Fill, n: vec3f, eye: vec3f, f0: vec3f, rough: f32) -> vec3f {
    let r = rough * vec4f(-1., -.0275, -.572, .022) + vec4f(1., .0425, 1.04, -.04);
    let nv = max(abs(dot(n, eye)), .02);
    let ab = vec2f(-1.04, 1.04) * (min(r.x * r.x, exp2(-9.28 * nv)) * r.x + r.y) + r.zw;
    return (f0 * ab.x + ab.y) * fill_light(fill, reflect(-eye, n));
}

// Highlight of light from `L`, for a squared lobe width `a2`.
fn far_gloss(n: vec3f, eye: vec3f, L: vec3f, f0: vec3f, a2: f32) -> vec3f {
    let ndl = max(dot(n, L), 0.0);
    let ndv = max(dot(n, eye), 0.001);
    let H = normalize(L + eye);
    let ndh = max(dot(n, H), 0.0);
    let hdv = max(dot(H, eye), 0.0);
    let fresnel = f0 + (vec3f(1.0) - f0) * pow(1.0 - hdv, 5.0);
    let denom = ndh * ndh * (a2 - 1.0) + 1.0;
    let ndf = a2 / max(FAR_PI * denom * denom, 1e-4);
    let vis = 0.25 / max(ndl * ndv + 0.12, 0.12);
    return min(fresnel * (ndf * vis), vec3f(4.0));
}

// A lit point: its own surface, before any light reaches it.
struct Matter {
    n: vec3f,
    albedo: vec3f,
    roughness: f32,
    metallic: f32,
    emission: f32,
    // What is left of the sun and of the sky's light.
    shadow: f32,
    ao: f32,
    translucency: f32,
}

@fragment fn shade(v: V) -> Pixel {
    // Complementary 4x4 Bayer screen-door cross-fade & alpha cutout.
    let fade = v.mat.w;
    if abs(fade) < 0.999 {
        if abs(fade) <= 0.001 {
            discard;
        }
        let b = bayer4(vec2u(v.pos.xy));
        if fade >= 0.0 {
            if b >= fade {
                discard;
            }
        } else {
            if b < 1.0 + fade {
                discard;
            }
        }
    }

    let L = sun_way();
    let d = distance(u.eye.xyz, v.p);

    var n = normalize(select(vec3f(0., 1., 0.), v.n, dot(v.n, v.n) > 1e-6));
    var albedo = v.c;
    var roughness = clamp(v.mat.x, 0.05, 1.0);
    var metallic = clamp(v.mat.y, 0.0, 1.0);
    var emission = max(v.mat.z, 0.0);
    var shadow = 1.0;
    var ao = clamp(v.surf.z, 0.35, 1.0);
    var translucency = 0.0;

    if v.surf.x < 0.5 {
        // The ground's own material, and horizon self-shadowing.
        let wxz = v.p.xz + u.world_phase.xz;
        let wy = v.p.y + f32(u.origin_cell.y * u.origin_cell.w);
        let curv = v.surf.y;

        let ground = far_ground(wxz, wy, curv, d, n, albedo);
        n = ground.n;
        albedo = ground.albedo;
        roughness = ground.roughness;

        let hs = terrain_horizon_shadow(v.aux, L);
        shadow = hs.x;
        let curv_ao = clamp(1.0 + curv * 0.24, 0.72, 1.08);
        ao = clamp(ao * hs.y * curv_ao, 0.42, 1.08);
    } else if v.surf.x > 2.5 {
        // GPU-instanced vegetation tufts: root-to-tip AO & backlit translucency.
        let tip = clamp(v.surf.y, 0.0, 1.0);
        albedo = albedo * mix(0.74, 1.12, tip);
        ao = mix(0.62, 1.02, tip);
        roughness = 0.84;
        translucency = 0.28 * (0.4 + 0.6 * tip);
    } else if v.surf.x > 1.5 {
        // HLOD quadrant cluster: gently softened roughness & grounding.
        roughness = max(roughness, 0.76);
        ao = 0.94;
    }
    return light(v, Matter(n, albedo, roughness, metallic, emission, shadow, ao, translucency));
}

fn sun_way() -> vec3f {
    return normalize(select(vec3f(0.3, 0.9, 0.2), u.sun.xyz, dot(u.sun.xyz, u.sun.xyz) > 1e-6));
}
fn light(v: V, m: Matter) -> Pixel {
    let L = sun_way();
    let to_eye = u.eye.xyz - v.p;
    let d = length(to_eye);
    let Vdir = to_eye / max(d, 1e-4);
    let n = m.n;
    let albedo = m.albedo;
    let roughness = m.roughness;
    let metallic = m.metallic;
    let emission = m.emission;
    let ao = m.ao;
    let translucency = m.translucency;
    var shadow = m.shadow;

    if shadow > 0.0 && (dot(n, L) > 0.0 || translucency > 0.0) {
        shadow *= far_umbra(v.p, normalize(select(vec3f(0., 1., 0.), v.n, dot(v.n, v.n) > 1e-6)), L);
    }

    let ndl = max(dot(n, L), 0.0);
    let ndv = max(dot(n, Vdir), 0.001);
    let H = normalize(L + Vdir);
    let ndh = max(dot(n, H), 0.0);
    let hdv = max(dot(H, Vdir), 0.0);

    // Matte light and the highlight of the sun, then bounce and sky light.
    let f0 = mix(vec3f(0.04), albedo, metallic);
    let fresnel = f0 + (vec3f(1.0) - f0) * pow(1.0 - hdv, 5.0);
    let a = max(roughness * roughness, 0.006);
    let a2 = a * a;
    let denom = ndh * ndh * (a2 - 1.0) + 1.0;
    let ndf = a2 / max(FAR_PI * denom * denom, 1e-4);
    // Shadowing and masking of the facets as in pt_ggx (path_trace.wgsl).
    let vis = 0.5 / max(ndl * sqrt(a2 + (1.0 - a2) * ndv * ndv) + ndv * sqrt(a2 + (1.0 - a2) * ndl * ndl), 1e-4);
    let spec = min(fresnel * (ndf * vis), vec3f(4.0));

    let direct_diff = albedo * (1.0 - metallic) * u.direct.rgb * (ndl / FAR_PI * shadow);
    let direct_spec = spec * u.direct.rgb * (ndl * shadow);
    let backlit = albedo * u.direct.rgb * (pow(max(dot(-Vdir, L), 0.0), 3.0) * translucency * shadow);

    let around = far_around(Fill(v.red, v.green, v.blue, v.balance), v.p, n, n, Vdir, f0, roughness);
    let ambient_term = (albedo * (1.0 - metallic) * around.diffuse + around.mirror) * ao;
    let emissive_term = max(albedo, vec3f(0.15)) * emission;

    var c = direct_diff + direct_spec + backlit + ambient_term + emissive_term;
    c += far_lamps(v.p, n, normalize(select(vec3f(0., 1., 0.), v.n, dot(v.n, v.n) > 1e-6)), Vdir, albedo * (1.0 - metallic), f0, a2);

    return pixel(v, mix(far_horizon(-Vdir), c, far_air(v.p, d)));
}
fn pixel(v: V, c: vec3f) -> Pixel {
    var o: Pixel;
    o.color = vec4f(min(c, vec3f(36.)), 1.);
    let uv = v.old.xy / max(v.old.w, 0.000001) * vec2f(.5, -.5) + .5;
    o.motion = vec4f(v.pos.xy / u.screen.xy - uv, bend_stir(v.p), 0.);
    return o;
}
