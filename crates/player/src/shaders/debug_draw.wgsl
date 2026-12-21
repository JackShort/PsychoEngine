// Presentation-only debug primitives on the finished display image.
// Every mark is one instanced quad sized in pixels: a line, a point or one
// glyph of a label. The pass writes colour only. It reads scene depth to hide
// marks behind geometry and never writes depth or any scene target.
struct Scene {
    clip: mat4x4f,
    viewport: vec2f,
    depthOffset: vec2f,
    srgb: f32,
    pad0: f32,
    pad1: f32,
    pad2: f32,
}
struct Mark {
    a: vec4f,
    b: vec4f,
    color: vec4f,
    data: vec4u,
}
@group(0) @binding(0) var<uniform> scene: Scene;
@group(0) @binding(1) var<storage, read> marks: array<Mark>;
@group(0) @binding(2) var sceneDepth: texture_depth_2d;

const LINE = 0u;
const POINT = 1u;
const XRAY = 256u;
// A glyph's advance box in font cells: 5 by 7 lit cells with half a cell of margin.
const ADVANCE = vec2f(6., 8.);

struct Vary {
    @builtin(position) p: vec4f,
    // Line: pixels along and across the stroke. Point: pixels from the centre.
    // Glyph: font cells from the top left of the advance box. Stored times
    // clip w and multiplied by the fragment's 1/w, which cancels perspective
    // without the optional linear interpolation mode.
    @location(0) local: vec2f,
    // Line: length and half width in pixels. Point: radius in pixels.
    @location(1) @interpolate(flat) size: vec2f,
    @location(2) @interpolate(flat) color: vec4f,
    @location(3) @interpolate(flat) data: vec4u,
}

fn culled(m: Mark) -> Vary {
    return Vary(vec4f(0., 0., -1., 1.), vec2f(0.), vec2f(0.), m.color, m.data);
}

@vertex fn debugVertex(@builtin(vertex_index) vertex: u32, @builtin(instance_index) index: u32) -> Vary {
    let m = marks[index];
    let corner = array<vec2f, 6>(vec2f(0., 0.), vec2f(1., 0.), vec2f(0., 1.), vec2f(0., 1.), vec2f(1., 0.), vec2f(1., 1.))[vertex];
    let kind = m.data.x & 255u;
    if kind == LINE {
        var a = scene.clip * vec4f(m.a.xyz, 1.);
        var b = scene.clip * vec4f(m.b.xyz, 1.);
        let na = a.w - a.z;
        let nb = b.w - b.z;
        if na <= 0. && nb <= 0. {
            return culled(m);
        }
        // Clip to the Reverse-Z near plane (z == w) so an end behind the camera cannot flip.
        if na < 0. { a = mix(a, b, clamp(-na / max(.000001, nb - na), 0., 1.)); }
        if nb < 0. { b = mix(b, a, clamp(-nb / max(.000001, na - nb), 0., 1.)); }
        let delta = (b.xy / b.w - a.xy / a.w) * scene.viewport * .5;
        let extent = length(delta);
        let tangent = select(vec2f(1., 0.), delta / max(.00001, extent), extent > .00001);
        let axis = vec2f(-tangent.y, tangent.x);
        let end = corner.x > .5;
        let radius = m.a.w;
        // One pixel of skirt carries the antialiased edge and the round caps.
        let offset = (corner * 2. - 1.) * (radius + 1.);
        var p = select(a, b, end);
        p = vec4f(p.xy + (tangent * offset.x + axis * offset.y) * 2. * p.w / scene.viewport, p.zw);
        return Vary(p, (offset + vec2f(select(0., extent, end), 0.)) * p.w, vec2f(extent, radius), m.color, m.data);
    }
    let anchor = scene.clip * vec4f(m.a.xyz, 1.);
    if anchor.w - anchor.z < 0. || anchor.w <= 0. {
        return culled(m);
    }
    var pixels: vec2f;
    var local: vec2f;
    if kind == POINT {
        pixels = (corner * 2. - 1.) * (m.a.w + 1.);
        local = pixels;
    } else {
        local = corner * ADVANCE;
        pixels = (m.b.xy + local) * m.a.w;
    }
    // Pixel offsets grow down the screen. Clip space grows up.
    let p = vec4f(anchor.xy + vec2f(pixels.x, -pixels.y) * 2. * anchor.w / scene.viewport, anchor.zw);
    return Vary(p, local * p.w, vec2f(m.a.w, 0.), m.color, m.data);
}

@fragment fn debugFragment(v: Vary) -> @location(0) vec4f {
    let kind = v.data.x & 255u;
    let local = v.local * v.p.w;
    var rgb = v.color.rgb;
    var alpha = 1.;
    if kind == LINE {
        let spine = vec2f(clamp(local.x, 0., v.size.x), 0.);
        alpha = 1. - smoothstep(-.6, .6, length(local - spine) - v.size.y);
    } else if kind == POINT {
        alpha = 1. - smoothstep(-.6, .6, length(local) - v.size.x);
    } else {
        let cell = vec2i(floor(local - .5));
        var lit = false;
        if cell.x >= 0 && cell.x < 5 && cell.y >= 0 && cell.y < 7 {
            let bit = u32(cell.y * 5 + cell.x);
            let word = select(v.data.z, v.data.y, bit < 32u);
            lit = ((word >> (bit & 31u)) & 1u) == 1u;
        }
        // Unlit cells form a dark plate so a label reads over any scene.
        if !lit {
            rgb = vec3f(0.);
            alpha = .55;
        }
    }
    alpha *= v.color.a;
    if alpha < .01 {
        discard;
    }
    if (v.data.x & XRAY) == 0u {
        // Scene depth is at internal resolution and carries this frame's jitter.
        let dims = vec2i(textureDimensions(sceneDepth));
        let at = clamp(vec2i((v.p.xy / scene.viewport + scene.depthOffset) * vec2f(dims)), vec2i(0), dims - 1);
        let z = textureLoad(sceneDepth, at, 0);
        if v.p.z < z - max(.000001, .003 * z) {
            discard;
        }
    }
    if scene.srgb > 0. {
        rgb = select(rgb / 12.92, pow((rgb + .055) / 1.055, vec3f(2.4)), rgb > vec3f(.04045)) * scene.srgb;
    }
    return vec4f(rgb, alpha);
}
