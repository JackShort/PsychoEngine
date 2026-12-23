// Models of cells that are not live. Each is one upright card that shows the
// pictures of its model from the three nearest directions, moved by their
// depth so that they agree with each other.
@group(0) @binding(4) var far_sky: texture_2d<f32>;
@group(0) @binding(5) var far_wrap: sampler;
struct Stand {
    @location(0) at: vec3f, // from the centre of its cell
    // Its row in `cells`, and in the top bit whether its model stands too.
    @location(1) cell: u32,
    @location(2) scale: vec3f,
    @location(3) turn: vec4f, // quaternion
}
struct Cell {
    centre: vec3f,
    fade: f32, // how much of its stands to show
    // How much of the light its models take on each metre of its way, and how
    // high they reach.
    crowd: f32,
    top: f32,
    // How near the eye must be for the models to take over, as a part of the
    // distance at which a picture has one texel per pixel.
    near: f32,
    spare: f32,
}
@group(1) @binding(0) var<storage, read> cells: array<Cell>;
@group(2) @binding(0) var<uniform> look: Look;
@group(2) @binding(1) var view_colors: texture_2d<f32>;
@group(2) @binding(2) var view_shapes: texture_2d<f32>;
@group(2) @binding(3) var smooth_views: sampler;

struct S {
    @builtin(position) pos: vec4f,
    @location(0) p: vec3f, // on the card, in the model's frame
    @location(1) @interpolate(flat) eye: vec3f, // the same frame
    @location(2) @interpolate(flat) root: vec3f,
    @location(3) @interpolate(flat) weights: vec4f, // and the level to read
    @location(4) @interpolate(flat) frames: vec3u,
    @location(5) @interpolate(flat) turn: vec4f,
    @location(6) @interpolate(flat) scale: vec4f, // and how much to show
    @location(7) @interpolate(flat) shelter: vec2f, // `crowd` and `top`
}
fn stand_card(s: Stand, corner: u32) -> S {
    let cell = cells[s.cell & 0x7fffffffu];
    let q = normalize(s.turn);
    let root = cell.centre + s.at;
    var v: S;
    v.turn = q;
    v.root = root;
    v.shelter = vec2f(cell.crowd, cell.top);
    v.eye = rotate(vec4f(-q.xyz, q.w), u.eye.xyz - root) / s.scale - look.centre.xyz;
    let away = length(v.eye);
    let d = v.eye / max(away, 1e-4);
    let metres = distance(u.eye.xyz, root + rotate(q, look.centre.xyz * s.scale));
    // Texels of a picture for each pixel of the view.
    let pixels = .5 * u.screen.y * length(vec3f(u.clip[0].y, u.clip[1].y, u.clip[2].y));
    let texels = look.size.z * metres / (2. * look.size.y * max(s.scale.y, .001) * max(pixels, 1.));
    var fade = cell.fade;
    if s.cell >= 0x80000000u {
        fade *= smoothstep(cell.near * .86, cell.near * .98, texels);
    }
    v.scale = vec4f(s.scale, fade);
    let reach = look.centre.w;
    let grow = away / sqrt(max(away * away - reach * reach, away * away * .4));
    let half = frame_half(look.size, d) * grow;
    let right = frame_right(d);
    let spot = vec2f(f32(corner & 1u) * 2. - 1., f32(corner >> 1u) * 2. - 1.);
    v.p = right * spot.x * half.x + cross(d, right) * spot.y * half.y;
    // The three corners around the eye's direction on the grid.
    let up = normalize(vec3f(d.x, max(d.y, 0.), d.z) + vec3f(0., 1e-5, 0.));
    let t = up.xz / (abs(up.x) + up.y + abs(up.z));
    let g = (vec2f(t.x + t.y, t.x - t.y) * .5 + .5) * f32(FRAMES - 1u);
    let base = min(vec2u(max(g, vec2f(0.))), vec2u(FRAMES - 2u));
    let f = clamp(g - vec2f(base), vec2f(0.), vec2f(1.));
    let side = select(vec2u(0u, 1u), vec2u(1u, 0u), f.x > f.y);
    let index = vec2u(1u, FRAMES);
    v.frames = vec3u(dot(base, index), dot(base + side, index), dot(base + vec2u(1u), index));
    v.weights = vec4f(1. - max(f.x, f.y), abs(f.x - f.y), min(f.x, f.y), clamp(log2(max(texels, 1e-3)), 0., 5.));
    v.pos = u.clip * vec4f(root + rotate(q, (v.p + look.centre.xyz) * s.scale), 1.);
    // Smaller than a pixel, or not there: no triangle.
    if fade <= .001 || texels > look.size.z {
        v.pos = vec4f(0., 0., -1., 1.);
    }
    return v;
}
@vertex fn stand(s: Stand, @builtin(vertex_index) corner: u32) -> S {
    return stand_card(s, corner);
}
@vertex fn stand_horizon(s: Stand, @builtin(vertex_index) corner: u32) -> S {
    var v = stand_card(s, corner);
    // Only what the far plane can cut.
    let inside = u.screen.w > 0. && distance(v.root, u.eye.xyz) < u.screen.w * .8 - look.centre.w * s.scale.y;
    if v.pos.w <= 0. || inside {
        v.pos = vec4f(0., 0., -1., 1.);
        return v;
    }
    var b: V;
    b.pos = v.pos;
    b.p = v.root;
    v.pos = behind(b).pos;
    return v;
}

struct Seen {
    color: vec4f, // times cover
    shape: vec4f,
    n: vec3f,     // times cover, in the model's frame
    p: vec3f,     // times cover
}
fn seen(eye: vec3f, ray: vec3f, frame: u32, lod: f32) -> Seen {
    let at = vec2u(frame % FRAMES, frame / FRAMES);
    let d = frame_dir(at);
    let right = frame_right(d);
    let up = cross(d, right);
    let half = frame_half(look.size, d);
    let slope = min(dot(ray, d), -.2);
    let inset = vec2f(.5 * exp2(lod) / look.size.z);
    var q = eye - ray * (dot(eye, d) / slope);
    var uv = vec2f(0.);
    // Depth moves nothing by a pixel in the smallest pictures.
    let steps = select(2, 1, lod > 3.);
    for (var k = 1; k <= steps; k++) {
        let spot = clamp(vec2f(dot(q, right), dot(q, up)) / half * vec2f(.5, -.5) + .5, inset, vec2f(1.) - inset);
        uv = (vec2f(at) + spot) / f32(FRAMES);
        if k == steps {
            break;
        }
        let c = textureSampleLevel(view_colors, smooth_views, uv, lod).a;
        if c > .05 {
            let s = textureSampleLevel(view_shapes, smooth_views, uv, max(lod - 1., 0.));
            let near = clamp(s.z / c, 0., 1.) * 2. - 1.;
            q += ray * (near * look.centre.w / slope);
        }
    }
    var o: Seen;
    o.color = textureSampleLevel(view_colors, smooth_views, uv, lod);
    if o.color.a <= 0. {
        return o;
    }
    o.shape = textureSampleLevel(view_shapes, smooth_views, uv, max(lod - 1., 0.));
    let c = max(o.color.a, 1e-4);
    let xy = clamp(o.shape.xy / c, vec2f(0.), vec2f(1.)) * 2. - 1.;
    let n = right * xy.x + up * xy.y + d * sqrt(max(.02, 1. - dot(xy, xy)));
    o.n = n * o.color.a;
    o.color = vec4f(o.color.rgb * o.color.rgb, o.color.a);
    o.p = q * o.color.a;
    return o;
}
// Match environment_diffuse in global.wgsl.
fn stand_sky(n: vec3f) -> vec3f {
    if u.sky.x < .5 {
        return u.ambient.rgb * mix(.22, 1., clamp(.5 + .5 * n.y, 0., 1.));
    }
    let turn = select(u.sky.y, 0., u.sky.x > 1.5);
    let m = vec3f(cos(turn) * n.x - sin(turn) * n.z, n.y, sin(turn) * n.x + cos(turn) * n.z);
    let a = u.sky_diffuse[0].rgb + u.sky_diffuse[1].rgb * m.x + u.sky_diffuse[2].rgb * m.y + u.sky_diffuse[3].rgb * m.z;
    let b = u.sky_diffuse[4].rgb * (m.x * m.y) + u.sky_diffuse[5].rgb * (m.y * m.z) + u.sky_diffuse[6].rgb * (m.z * m.x);
    let c = u.sky_diffuse[7].rgb * (3. * m.y * m.y - 1.) + u.sky_diffuse[8].rgb * (m.x * m.x - m.z * m.z);
    return max(vec3f(0.), a + b + c) * select(u.ambient.rgb, vec3f(u.sky.z), u.sky.x > 1.5);
}
// The sky that distance fades to. Match horizon in global.wgsl.
fn stand_horizon_sky(v: vec3f) -> vec3f {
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
fn stand_air(p: vec3f, d: f32) -> f32 {
    let h = max(vec2f(0.), vec2f(u.eye.y, p.y) - u.aerial.z) / max(.001, u.aerial.y);
    let span = abs(h.y - h.x);
    let density = exp(-min(h.x, h.y)) * select(1. - span * .5, (1. - exp(-span)) / max(.0001, span), span > .001);
    return exp(-d * (u.aerial.x * density + u.aerial.w));
}
// The light that a live model gets in main.wgsl, without what cannot be seen
// from afar. `leaf` is how much of the surface is foliage, and `roof` what the
// models around it hold back from above.
fn light_stand(v: V, albedo: vec3f, rough: f32, leaf: f32, roof: f32) -> Pixel {
    let L = sun_way();
    let away = u.eye.xyz - v.p;
    let d = length(away);
    let eye = away / max(d, 1e-4);
    let n = v.n;
    let ndl = dot(n, L);
    let ndv = dot(n, eye);
    let front = clamp((.19 + ndl) / 1.19, 0., 1.);
    let back = clamp((.19 - ndl) / 1.19, 0., 1.);
    let forward = pow(clamp(.5 - .5 * dot(L, eye), 0., 1.), 4.);
    let through = vec3f(.96, 1., .64) * (.52 + .47 * forward);
    let facing = smoothstep(-.49, .49, ndv);
    let leafy = vec3f(mix(back, front, facing)) + through * mix(front, back, facing);
    let lambert = mix(vec3f(max(ndl, 0.)), leafy, leaf);
    // Real shadows reach here only from models that stand near the eye.
    let shade = min(far_umbra(v.p, n * mix(1., clamp(ndl * 5., -1., 1.), leaf), L), exp(-roof / max(L.y, .2)));
    let sun = u.direct.rgb * shade;
    let open = mix(1., exp(-roof), .7);
    let bounce = stand_sky(n * mix(1., .44 / 1.56, leaf)) * (vec3f(1.) + vec3f(.52, .56, .43) * leaf) * open;
    let f0 = vec3f(.04);
    let a = max(rough * rough, .006);
    // Environment part of the lobe, after Karis 2014.
    let r = rough * vec4f(-1., -.0275, -.572, .022) + vec4f(1., .0425, 1.04, -.04);
    let nv = max(abs(ndv), .02);
    let ab = vec2f(-1.04, 1.04) * (min(r.x * r.x, exp2(-9.28 * nv)) * r.x + r.y) + r.zw;
    var c = albedo * (sun * lambert * .31831 + bounce);
    c += (far_gloss(n, eye, L, f0, a * a) * sun * max(ndl, 0.) + (f0 * ab.x + ab.y) * stand_sky(reflect(-eye, n)) * open) * mix(1., .244, leaf);
    c += far_lamps(v.p, n, n, eye, albedo, f0, a * a);
    return pixel(v, mix(stand_horizon_sky(-eye), c, stand_air(v.p, d)));
}
@fragment fn shade_stand(v: S) -> Pixel {
    if v.scale.w < .999 && bayer4(vec2u(v.pos.xy)) >= v.scale.w {
        discard;
    }
    let ray = normalize(v.p - v.eye);
    var color = vec4f(0.);
    var rough = 0.;
    var n = vec3f(0.);
    var p = vec3f(0.);
    for (var k = 0u; k < 3u; k++) {
        let w = v.weights[k];
        if w < .02 {
            continue;
        }
        let s = seen(v.eye, ray, v.frames[k], v.weights.w);
        color += s.color * w;
        rough += s.shape.w * w;
        n += s.n * w;
        p += s.p * w;
    }
    // Smaller levels blur thin branches below half cover.
    if color.a < mix(.36, .28, min(1., v.weights.w * .5)) {
        discard;
    }
    var g: V;
    g.pos = v.pos;
    g.p = v.root + rotate(v.turn, (p / color.a + look.centre.xyz) * v.scale.xyz);
    g.n = normalize(rotate(v.turn, normalize(n / v.scale.xyz + vec3f(1e-9))));
    g.old = u.previous * vec4f(g.p, 1.);
    let matter = rough / color.a;
    let leaf = clamp((matter - .45) / .55, 0., 1.);
    return light_stand(g, color.rgb / color.a, mix(clamp(matter / .45, .05, 1.), .62, leaf), leaf, v.shelter.x * max(0., v.shelter.y - g.p.y + v.root.y));
}
