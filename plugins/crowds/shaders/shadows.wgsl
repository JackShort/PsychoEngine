// Ground contact and projected directional shadow quads for grounded crowd figures
// (`RenderStage::Opaque`, alpha-blended, depth test without depth write).
// Linked against core `@group(0)` (`f: Frame`) via `render::plugin::link_shader(..., false)`.

struct CrowdUniform {
    clock: vec4f,
    lod: vec4f,
    flags: vec4u,
    counts: vec4u,
}

@group(1) @binding(0) var<uniform> crowd: CrowdUniform;
@group(1) @binding(1) var<storage, read> records: array<vec4f>;

struct Shade {
    @builtin(position) p: vec4f,
    @location(0) at: vec2f,
    @location(1) fade: f32,
}

struct CrowdFragOut {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
}

@vertex
fn vs_main(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> Shade {
    var out: Shade;
    let total = min(u32(records[0].x), crowd.counts.x);
    if (ii >= total) {
        out.p = vec4f(4.0, 4.0, 4.0, 1.0);
        return out;
    }
    let k = ii * 4u + 1u;
    let root = records[k];
    if (root.w == 3.0 || root.w == 4.0) {
        out.p = vec4f(4.0, 4.0, 4.0, 1.0);
        return out;
    }
    let scale = records[k + 2u].w;
    let anchor = root.xyz - records[k + 3u].xyz * (1.0 - crowd.clock.w)
        + vec3f(0.0, -0.886 * scale, 0.0);
    var quad = array<vec2f, 6>(
        vec2f(-1.0, -1.0),
        vec2f(1.0, -1.0),
        vec2f(1.0, 1.0),
        vec2f(1.0, 1.0),
        vec2f(-1.0, 1.0),
        vec2f(-1.0, -1.0),
    );
    let xy = quad[vi % 6u];
    let long_cast = vi >= 6u;
    let mask = clamp((f.sun.y - 0.08) * 2.0, 0.0, 1.0);
    let direction = -normalize(f.sun.xz + vec2f(1e-5, 0.0));
    let offset = select(0.0, 0.59, long_cast);
    let width = select(0.48, 0.33, long_cast);
    let dx = direction * (xy.x * select(0.49, 0.99, long_cast) + offset)
        + vec2f(-direction.y, direction.x) * width * xy.y;
    out.p = f.clip * vec4f(anchor + vec3f(dx.x, 0.0, dx.y) * scale, 1.0);
    out.at = xy;
    out.fade = select(0.62, mask * 0.34, long_cast);
    return out;
}

@fragment
fn fs_main(a: Shade) -> CrowdFragOut {
    var o: CrowdFragOut;
    let alpha = (1.0 - smoothstep(0.05, 1.0, dot(a.at, a.at))) * a.fade;
    o.color = vec4f(0.027, 0.019, 0.024, alpha);
    o.motion = vec4f(0.0);
    return o;
}
