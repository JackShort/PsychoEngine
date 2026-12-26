// Draws the pictures of one model, all in one instanced call for each of its
// pieces, and makes their smaller levels.
struct Piece {
    place: mat4x4f,
    // For normals. The last of the first column is its share of `look.sway.w`.
    turn: mat4x4f,
    color: vec4f,  // and roughness
    // Layer, first loaded level, alpha test (0 for none), texture repeat.
    map: vec4f,
}
@group(0) @binding(0) var<uniform> look: Look;
@group(0) @binding(1) var<uniform> piece: Piece;
@group(0) @binding(2) var colors: texture_2d_array<f32>;
@group(0) @binding(3) var repeated: sampler;

struct V {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) n: vec3f,
    @location(2) color: vec4f,
    @location(3) near: f32,
    @location(4) bend: f32,
}
struct Views {
    // The square root of colour times cover, and the cover.
    @location(0) color: vec4f,
    // Normal across and up the picture, nearness and matter, times cover.
    // Matter is 1 for a leaf, and .45 of the roughness for the rest.
    @location(1) shape: vec4f,
    // How far wind moves it, times cover, and the cover.
    @location(2) weight: vec2f,
}
@vertex fn model(
    @builtin(vertex_index) corner: u32,
    @builtin(instance_index) view: u32,
) -> V {
    let vertex = model_vertex(corner);
    let at = vec2u(view % FRAMES, view / FRAMES);
    let d = frame_dir(at);
    let right = frame_right(d);
    let up = cross(d, right);
    let q = (piece.place * vec4f(vertex.pos, 1.)).xyz - look.centre.xyz;
    let half = frame_half(look.size, d);
    let n = normalize((piece.turn * vec4f(vertex.norm.xyz, 0.)).xyz + vec3f(1e-20));
    let spot = vec2f(dot(q, right), dot(q, up)) / half * vec2f(.5, -.5) + .5;
    let atlas = (vec2f(at) + spot) / f32(FRAMES);
    var v: V;
    v.near = dot(q, d) / look.centre.w * .5 + .5;
    v.pos = vec4f(atlas * vec2f(2., -2.) + vec2f(-1., 1.), v.near, 1.);
    v.uv = vertex.uv * piece.map.w;
    v.n = vec3f(dot(n, right), dot(n, up), dot(n, d));
    v.color = vertex.color;
    v.bend = max(vertex.norm.w, 0.) * piece.turn[0].w;
    return v;
}
@fragment fn paint(v: V) -> Views {
    var base = v.color.rgb * v.color.rgb * piece.color.rgb;
    let dx = dpdx(v.uv);
    let dy = dpdy(v.uv);
    if piece.map.x >= 0. {
        let edge = vec2f(textureDimensions(colors));
        let span = max(length(dx * edge), length(dy * edge));
        let lod = max(piece.map.y, log2(max(span, 1e-3)) - .5);
        let t = textureSampleLevel(colors, repeated, v.uv, i32(piece.map.x), lod);
        if piece.map.z > 0. && t.a * v.color.a < piece.map.z {
            discard;
        }
        base *= t.rgb * t.rgb;
    }
    // Both faces show, and each turns to the picture.
    var n = normalize(v.n + vec3f(0., 0., 1e-6));
    if n.z < 0. {
        n = -n;
    }
    var o: Views;
    o.color = vec4f(sqrt(clamp(base, vec3f(0.), vec3f(1.))), 1.);
    o.shape = vec4f(n.xy * .5 + .5, v.near, select(piece.color.w * .45, 1., piece.map.z > 0.));
    o.weight = vec2f(v.bend, 1.);
    return o;
}

@group(0) @binding(0) var finer: texture_2d<f32>;
@vertex fn whole(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    return vec4f(f32(i & 1u) * 4. - 1., f32(i >> 1u) * 4. - 1., 0., 1.);
}
fn quarter(at: vec4f, k: u32) -> vec4f {
    return textureLoad(finer, vec2u(at.xy) * 2u + vec2u(k & 1u, k >> 1u), 0);
}
@fragment fn halve(@builtin(position) at: vec4f) -> @location(0) vec4f {
    return (quarter(at, 0u) + quarter(at, 1u) + quarter(at, 2u) + quarter(at, 3u)) * .25;
}
@fragment fn halve_color(@builtin(position) at: vec4f) -> @location(0) vec4f {
    var sum = vec4f(0.);
    for (var k = 0u; k < 4u; k++) {
        let c = quarter(at, k);
        sum += vec4f(c.rgb * c.rgb, c.a);
    }
    return vec4f(sqrt(sum.rgb * .25), sum.a * .25);
}
