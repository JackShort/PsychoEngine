// The shadows of distant models. Each is drawn into a sun cascade as one card
// that shows how the sun sees it, from the pictures of the three nearest
// directions.
struct Cast {
    clip: mat4x4f,
    sun: vec4f, // the way to it, and metres of a texel of the map
}
// Match far_stands.wgsl.
struct Stand {
    @location(0) at: vec3f,
    @location(1) cell: u32,
    @location(2) scale: vec3f,
    @location(3) turn: vec4f,
}
struct Cell {
    centre: vec3f,
    fade: f32,
    shelter: vec4f,
}
@group(0) @binding(0) var<uniform> sunlight: Cast;
@group(1) @binding(0) var<storage, read> cells: array<Cell>;
@group(2) @binding(0) var<uniform> look: Look;
@group(2) @binding(1) var view_colors: texture_2d<f32>;
@group(2) @binding(2) var view_shapes: texture_2d<f32>;
@group(2) @binding(3) var smooth_views: sampler;

struct S {
    @builtin(position) pos: vec4f,
    // The place in each of the three pictures, and how far that moves for a
    // surface that lies in front of the middle of the model.
    @location(0) spots: vec4f,
    @location(1) spot: vec2f,
    @location(2) @interpolate(flat) shifts: vec4f,
    @location(3) @interpolate(flat) shift: vec2f,
    // The weight of two of them, the level to read, and which three they are.
    @location(4) @interpolate(flat) mixed: vec4f,
}
fn rotate(q: vec4f, v: vec3f) -> vec3f {
    let t = 2. * cross(q.xyz, v);
    return v + q.w * t + cross(q.xyz, t);
}
// Where a point of the card lies in a picture, and how far that moves for a
// surface at the front of the model.
fn place(frame: u32, p: vec3f, sun: vec3f) -> vec4f {
    let d = frame_dir(vec2u(frame % FRAMES, frame / FRAMES));
    let right = frame_right(d);
    let up = cross(d, right);
    let scale = vec2f(.5, -.5) / frame_half(look.size, d);
    let slope = max(dot(sun, d), .2);
    let q = p - sun * (dot(p, d) / slope);
    return vec4f(vec2f(dot(q, right), dot(q, up)) * scale + .5, vec2f(dot(sun, right), dot(sun, up)) * scale * (look.centre.w / slope));
}
@vertex fn cast_stand(s: Stand, @builtin(vertex_index) corner: u32) -> S {
    let cell = cells[s.cell & 0x7fffffffu];
    var v: S;
    v.pos = vec4f(0., 0., -1., 1.);
    let texel = sunlight.sun.w / max(s.scale.y, .001);
    // Until its card has faded in or once it begins to fade out, the model
    // itself casts. So does one that stands past the live cells. What is
    // smaller than a texel casts nothing.
    if s.cell >= 0x80000000u || cell.fade < .999 || 2. * max(look.size.x, look.size.y) < texel {
        return v;
    }
    let q = normalize(s.turn);
    let d = normalize(rotate(vec4f(-q.xyz, q.w), sunlight.sun.xyz) / s.scale);
    let right = frame_right(d);
    let half = frame_half(look.size, d);
    let level = length(d.xz);
    // The card is folded across, so that it lies behind the model as the sun
    // sees it, and no model shades itself: along its far side, and below that
    // along its foot. The foot rises towards the far side, or the ground right
    // beside a model and up a slope would show no shadow.
    let far = .7 * look.size.x;
    let rise = min(max(.3 * look.size.x, 2. * texel), 1.5 * look.size.y);
    let front = vec2f(far * d.y + look.size.y * level, look.size.y * d.y - far * level) * -1.;
    let fold = vec2f(far * d.y + (rise - look.size.y) * level, (rise - look.size.y) * d.y - far * level);
    // Up the card, and towards the sun.
    var spot = fold;
    if corner < 2u {
        spot = mix(front, fold, (-half.y - front.x) / (fold.x - front.x));
    } else if corner > 3u {
        spot = vec2f(half.y, fold.y + (half.y - fold.x) * d.y / max(level, .5 * d.y));
    }
    let p = right * (f32(corner & 1u) * 2. - 1.) * half.x + cross(d, right) * spot.x;
    v.pos = sunlight.clip * vec4f(cell.centre + s.at + rotate(q, (p + d * spot.y + look.centre.xyz) * s.scale), 1.);
    // What stands nearer to the sun than the map begins still casts into it.
    v.pos.z = max(v.pos.z, 0.);
    // The three corners around the sun's direction on the grid, as in
    // stand_card.
    let above = normalize(vec3f(d.x, max(d.y, 0.), d.z) + vec3f(0., 1e-5, 0.));
    let t = above.xz / (abs(above.x) + above.y + abs(above.z));
    let g = (vec2f(t.x + t.y, t.x - t.y) * .5 + .5) * f32(FRAMES - 1u);
    let base = min(vec2u(max(g, vec2f(0.))), vec2u(FRAMES - 2u));
    let f = clamp(g - vec2f(base), vec2f(0.), vec2f(1.));
    let side = select(vec2u(0u, 1u), vec2u(1u, 0u), f.x > f.y);
    let index = vec2u(1u, FRAMES);
    let frames = vec3u(dot(base, index), dot(base + side, index), dot(base + vec2u(1u), index));
    let level_read = clamp(log2(max(look.size.z * texel / (2. * look.size.y), 1e-3)), 0., 5.);
    v.mixed = vec4f(1. - max(f.x, f.y), abs(f.x - f.y), level_read, f32(frames.x + FRAMES * FRAMES * (frames.y + FRAMES * FRAMES * frames.z)));
    let one = place(frames.x, p, d);
    let two = place(frames.y, p, d);
    let three = place(frames.z, p, d);
    v.spots = vec4f(one.xy, two.xy);
    v.spot = three.xy;
    v.shifts = vec4f(one.zw, two.zw);
    v.shift = three.zw;
    return v;
}
// How much of a picture is covered where a ray to the sun meets the model, as
// `seen` finds it in far_stands.wgsl. A texel of a wide cascade is larger than
// what the second look would move.
fn covered(frame: u32, spot: vec2f, shift: vec2f, lod: f32) -> f32 {
    let at = vec2f(vec2u(frame % FRAMES, frame / FRAMES));
    let inset = vec2f(.5 * exp2(lod) / look.size.z);
    let uv = (at + clamp(spot, inset, vec2f(1.) - inset)) / f32(FRAMES);
    let c = textureSampleLevel(view_colors, smooth_views, uv, lod).a;
    if lod > 1.2 || c <= .05 {
        return c;
    }
    let s = textureSampleLevel(view_shapes, smooth_views, uv, max(lod - 1., 0.));
    let moved = spot + shift * (clamp(s.z / c, 0., 1.) * 2. - 1.);
    return textureSampleLevel(view_colors, smooth_views, (at + clamp(moved, inset, vec2f(1.) - inset)) / f32(FRAMES), lod).a;
}
@fragment fn cast_cover(v: S) {
    let all = u32(v.mixed.w);
    let count = FRAMES * FRAMES;
    let last = 1. - v.mixed.x - v.mixed.y;
    var c = 0.;
    if v.mixed.x >= .02 {
        c += covered(all % count, v.spots.xy, v.shifts.xy, v.mixed.z) * v.mixed.x;
    }
    if v.mixed.y >= .02 {
        c += covered(all / count % count, v.spots.zw, v.shifts.zw, v.mixed.z) * v.mixed.y;
    }
    if last >= .02 {
        c += covered(all / (count * count), v.spot, v.shift, v.mixed.z) * last;
    }
    if c < .5 {
        discard;
    }
}
