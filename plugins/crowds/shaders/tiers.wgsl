// Presentation-only LOD hysteresis compute pass (`RenderStage::PreCompute`) for `pe-crowds`.
// Linked against core `@group(0)` (`f: Frame`) via `render::plugin::link_shader(..., false)`.
// Stable member identity indexes `levels`, never the compact draw index.

struct CrowdUniform {
    clock: vec4f,
    lod: vec4f,
    flags: vec4u,
    counts: vec4u,
}

@group(1) @binding(0) var<uniform> crowd: CrowdUniform;
@group(1) @binding(1) var<storage, read> records: array<vec4f>;
@group(1) @binding(2) var<storage, read_write> levels: array<vec4f>;

@compute @workgroup_size(64, 1, 1)
fn cs_main(@builtin(global_invocation_id) gid: vec3u) {
    let i = gid.x;
    let total = min(u32(records[0].x), crowd.counts.x);
    if (i >= total) {
        return;
    }
    let k = i * 4u + 1u;
    let raw_id = u32(max(records[k + 3u].w, 1.0));
    let cap = max(crowd.flags.z, 1u);
    let member = min(raw_id - 1u, cap - 1u);
    let current = levels[member];
    let scaled_distance = length(records[k].xyz - f.eye.xyz) / max(0.02, records[k + 2u].w);

    let flag_bits = crowd.flags.x;
    let gpu_frame = crowd.flags.y;
    let offline = (flag_bits & 2u) != 0u;
    let compact = (flag_bits & 4u) != 0u || f.settings.x != 0u;
    let startup = (flag_bits & 1u) != 0u
        || f.settings.y != 0u
        || current.x == 0.0
        || current.z + 1.0 < f32(gpu_frame);
    let enter = select(crowd.lod.x, crowd.lod.y, compact);
    let leave = enter + crowd.lod.z;

    // Offline frames always use full procedural detail; realtime maintains
    // hysteresis and updates one of eight cohorts per frame.
    var tier = current.x;
    if (offline) {
        tier = 1.0;
    } else if (startup) {
        tier = select(1.0, 2.0, scaled_distance > enter + crowd.lod.z * 0.5);
    } else if (member % 8u == gpu_frame % 8u) {
        if (scaled_distance > leave) {
            tier = 2.0;
        }
        if (scaled_distance < enter) {
            tier = 1.0;
        }
    }
    levels[member] = vec4f(tier, scaled_distance, f32(gpu_frame), f32(member + 1u));
}
