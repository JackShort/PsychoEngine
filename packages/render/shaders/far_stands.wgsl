// Models of cells that are not live. Each is one upright card that shows the
// pictures of its model from the three nearest directions, moved by their
// depth so that they agree with each other.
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
@group(2) @binding(0) var<storage, read> cells: array<Cell>;
@group(3) @binding(0) var<uniform> look: Look;
@group(3) @binding(1) var view_colors: texture_2d<f32>;
@group(3) @binding(2) var view_shapes: texture_2d<f32>;
@group(3) @binding(3) var smooth_views: sampler;
@group(3) @binding(4) var view_weights: texture_2d<f32>;

struct S {
    @builtin(position) pos: vec4f,
    @location(0) p: vec3f, // on the card, in the model's frame
    @location(1) @interpolate(flat) eye: vec3f, // the same frame
    @location(2) @interpolate(flat) root: vec3f,
    @location(3) @interpolate(flat) weights: vec4f, // and the level to read
    @location(4) @interpolate(flat) frames: vec3u,
    @location(5) @interpolate(flat) turn: vec4f,
    @location(6) @interpolate(flat) scale: vec4f, // and how much to show
    // `crowd` and `top`, and metres that the wind moves what bends most.
    @location(7) @interpolate(flat) shelter: vec3f,
    @location(8) @interpolate(flat) gust: vec4f, // now and in the last frame
    // Bounce light at its middle, as in Fill.
    @location(9) @interpolate(flat) red: vec4f,
    @location(10) @interpolate(flat) green: vec4f,
    @location(11) @interpolate(flat) blue: vec4f,
    @location(12) @interpolate(flat) balance: vec3f,
}
// Match origin_phase in global.wgsl.
fn far_phase(k: vec3f, turns: f32) -> f32 {
    let phase = dot(u.gust.xyz, k);
    let period = turns * 6.28318531;
    return phase - period * round(phase / period);
}
// The wind on a live plant with the same root, as in model_wind in main.wgsl,
// without the flutter of single leaves. How far it leans along the wind, and
// the phase in which it swings across.
fn stand_gust(root: vec3f, t: f32) -> vec2f {
    let way = vec2f(.9325048, .3611576);
    let phase = root.x * .27 + root.z * .19;
    let front = dot(root.xz, way) * .09;
    let lag = far_phase(vec3f(.27, 0., .19), 10.);
    let front_lag = far_phase(vec3f(way.x, 0., way.y) * .09, 10.);
    let a = t * look.size.w;
    let primary = sin(a * 1.45 - front + phase - (lag - front_lag)) + .42 * sin(a * 2.73 - front * 1.6 + phase * 1.7 - (lag * 1.7 - front_lag * 1.6));
    return vec2f(.35 + .65 * primary, a * 1.91 + phase * 2.3 - (lag * 2.3 + far_phase(vec3f(0., .25, 0.), 1.)));
}
fn stand_lean(gust: vec2f, height: f32, reach: f32) -> vec3f {
    let xz = (vec2f(.9325048, .3611576) * gust.x + vec2f(-.3611576, .9325048) * (.35 * sin(gust.y + height * .25))) * reach;
    return vec3f(xz.x, -.18 * length(xz), xz.y);
}
fn stand_card(s: Stand, corner: u32) -> S {
    let cell = cells[s.cell & 0x7fffffffu];
    let q = normalize(s.turn);
    let root = cell.centre + s.at;
    var v: S;
    v.turn = q;
    v.root = root;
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
    // Sway that moves nothing by a pixel is left out.
    let sway = look.sway.w * u.gust.w;
    let most = 1.32 * abs(sway);
    v.shelter = vec3f(cell.crowd, cell.top, sway * smoothstep(.5, 1., most * pixels / metres));
    let frame = frame_half(look.size, d);
    var half = frame * grow;
    if v.shelter.z != 0. {
        let start = root + rotate(q, look.sway.xyz * s.scale);
        v.gust = vec4f(stand_gust(start, u.clock.x), stand_gust(start, u.clock.y));
        half += most / max(min(s.scale.x, min(s.scale.y, s.scale.z)), .001);
    }
    let right = frame_right(d);
    let spot = vec2f(f32(corner & 1u) * 2. - 1., f32(corner >> 1u) * 2. - 1.);
    let flat = right * spot.x * half.x + cross(d, right) * spot.y * half.y;
    // The card leans back from the near end of the model's foot to the far end
    // of its top. Upright, it would sink into the ground in front of its
    // middle, which then hides the lower part of what is nearer. Only its
    // depth changes: every corner stays on its line to the eye.
    let lean = max(0., look.size.x * length(d.xz) - look.size.y * d.y) * spot.y * half.y / frame.y;
    v.p = v.eye + (flat - v.eye) * (away / max(away - lean, away * .1));
    // The three corners around the eye's direction on the grid.
    let around = frames_around(d);
    v.frames = around.frames;
    v.weights = vec4f(around.weights, clamp(log2(max(texels, 1e-3)), 0., 5.));
    v.pos = u.clip * vec4f(root + rotate(q, (v.p + look.centre.xyz) * s.scale), 1.);
    // Smaller than a pixel, or not there: no triangle.
    if fade <= .001 || texels > look.size.z {
        v.pos = vec4f(0., 0., -1., 1.);
        return v;
    }
    let fill = far_fill(root + rotate(q, look.centre.xyz * s.scale));
    v.red = fill.red;
    v.green = fill.green;
    v.blue = fill.blue;
    v.balance = fill.balance;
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
// How much of the sway reaches what shows in a picture.
fn bends(eye: vec3f, ray: vec3f, frame: u32) -> f32 {
    let at = vec2u(frame % FRAMES, frame / FRAMES);
    let d = frame_dir(at);
    let right = frame_right(d);
    let q = eye - ray * (dot(eye, d) / min(dot(ray, d), -.2));
    let inset = vec2f(.5 * f32(FRAMES) / f32(textureDimensions(view_weights).x));
    let spot = clamp(vec2f(dot(q, right), dot(q, cross(d, right))) / frame_half(look.size, d) * vec2f(.5, -.5) + .5, inset, vec2f(1.) - inset);
    let w = textureSampleLevel(view_weights, smooth_views, (vec2f(at) + spot) / f32(FRAMES), 0.);
    return w.x / max(w.y, .004);
}
// How far a point of a model lies behind what shows around it in a picture,
// in parts of its reach.
fn behind_leaves(p: vec3f, frame: u32, lod: f32) -> f32 {
    let at = vec2u(frame % FRAMES, frame / FRAMES);
    let d = frame_dir(at);
    let right = frame_right(d);
    let inset = vec2f(.5 * exp2(lod) / look.size.z);
    let spot = clamp(vec2f(dot(p, right), dot(p, cross(d, right))) / frame_half(look.size, d) * vec2f(.5, -.5) + .5, inset, vec2f(1.) - inset);
    let uv = (vec2f(at) + spot) / f32(FRAMES);
    let c = textureSampleLevel(view_colors, smooth_views, uv, lod).a;
    if c <= .05 {
        return 0.;
    }
    return clamp(textureSampleLevel(view_shapes, smooth_views, uv, max(lod - 1., 0.)).z / c, 0., 1.) * 2. - 1. - dot(p, d) / look.centre.w;
}
// How much of the sun and of the sky the leaves of a crown let through to a
// point in it. The pictures from around the sun show how far it lies behind
// the first leaf there. In a gap between leaves it lies behind what is around
// it as the eye sees it.
fn own_shade(p: vec3f, sun: vec3f, facing: u32, lod: f32) -> vec2f {
    let around = frames_around(sun);
    var lit = 0.;
    for (var k = 0u; k < 3u; k++) {
        if around.weights[k] >= .02 {
            lit += around.weights[k] * exp(-20. * max(behind_leaves(p, around.frames[k], lod) - .015, 0.));
        }
    }
    let gap = max(behind_leaves(p, facing, min(lod + 2.5, 5.)), 0.);
    return vec2f(lit, mix(.45, 1., exp(-6. * gap)));
}
// The light that a live model gets in main.wgsl, without what cannot be seen
// from afar. `leaf` is how much of the surface is foliage, `roof` what the
// models around it hold back from above, and `own` what its own leaves let
// through of the sun and of the sky.
fn light_stand(v: V, albedo: vec3f, rough: f32, leaf: f32, roof: f32, own: vec2f) -> Pixel {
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
    // Past the cascades, as dark as the models of the cell make it on average.
    let known = far_known(v.p);
    let shade = min(far_umbra(v.p, n * mix(1., clamp(ndl * 5., -1., 1.), leaf), L), mix(exp(-roof / max(L.y, .2)), 1., known));
    let sun = u.direct.rgb * shade * own.x;
    let open = mix(1., exp(-roof), .7) * own.y;
    let f0 = vec3f(.04);
    let around = far_around(Fill(v.red, v.green, v.blue, v.balance), v.p, n * mix(1., .44 / 1.56, leaf), n, eye, f0, rough);
    let bounce = around.diffuse * (vec3f(1.) + vec3f(.52, .56, .43) * leaf) * open;
    let a = max(rough * rough, .006);
    var c = albedo * (sun * lambert * .31831 + bounce);
    c += (far_gloss(n, eye, L, f0, a * a) * sun * max(ndl, 0.) + around.mirror * open) * mix(1., .244, leaf);
    c += far_lamps(v.p, n, n, eye, albedo, f0, a * a);
    return pixel(v, mix(far_horizon(-eye), c, far_air(v.p, d)));
}
@fragment fn shade_stand(v: S) -> Pixel {
    if v.scale.w < .999 && bayer4(vec2u(v.pos.xy)) >= v.scale.w {
        discard;
    }
    let ray = normalize(v.p - v.eye);
    let main = select(select(v.frames.z, v.frames.y, v.weights.y >= v.weights.z), v.frames.x, v.weights.x >= max(v.weights.y, v.weights.z));
    var eye = v.eye;
    var moved = vec3f(0.);
    var before = vec3f(0.);
    if v.shelter.z != 0. {
        // What the wind has moved here, the pictures show where it rests.
        let height = v.root.y + rotate(v.turn, (v.p + look.centre.xyz) * v.scale.xyz).y;
        let reach = v.shelter.z * bends(v.eye, ray, main);
        moved = stand_lean(v.gust.xy, height, reach);
        before = stand_lean(v.gust.zw, height, reach);
        eye -= rotate(vec4f(-v.turn.xyz, v.turn.w), moved) / v.scale.xyz;
    }
    var color = vec4f(0.);
    var rough = 0.;
    var n = vec3f(0.);
    var p = vec3f(0.);
    for (var k = 0u; k < 3u; k++) {
        let w = v.weights[k];
        if w < .02 {
            continue;
        }
        let s = seen(eye, ray, v.frames[k], v.weights.w);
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
    g.red = v.red;
    g.green = v.green;
    g.blue = v.blue;
    g.balance = v.balance;
    let rest = v.root + rotate(v.turn, (p / color.a + look.centre.xyz) * v.scale.xyz);
    g.p = rest + moved;
    g.n = normalize(rotate(v.turn, normalize(n / v.scale.xyz + vec3f(1e-9))));
    g.old = u.previous * vec4f(rest + before, 1.);
    let matter = rough / color.a;
    let leaf = clamp((matter - .45) / .55, 0., 1.);
    var own = vec2f(1.);
    if leaf > .02 {
        let sun = normalize(rotate(vec4f(-v.turn.xyz, v.turn.w), sun_way()) / v.scale.xyz);
        own = mix(own, own_shade(p / color.a, sun, main, v.weights.w), leaf);
    }
    return light_stand(g, color.rgb / color.a, mix(clamp(matter / .45, .05, 1.), .62, leaf), leaf, v.shelter.x * max(0., v.shelter.y - g.p.y + v.root.y), own);
}
