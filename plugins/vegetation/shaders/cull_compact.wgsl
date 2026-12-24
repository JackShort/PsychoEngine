// GPU frustum + distance culling, wind sway, swept-disk trampling, core FoliageBend
// depression, and atomic instance compaction for `pe-vegetation`.
// Linked with core `@group(0)` (`f: Frame`) via `render::link_shader(..., false)`.

struct VegDrawIndirectAtomic {
    vertex_count: u32,
    instance_count: atomic<u32>,
    first_vertex: u32,
    first_instance: u32,
}

@group(1) @binding(0) var<uniform> veg: VegUniform;
@group(1) @binding(1) var<storage, read> sources: array<VegSourceInstance>;
@group(1) @binding(2) var<storage, read> bends: array<VegBendSource>;
@group(1) @binding(3) var<storage, read_write> visible: array<VegVisibleInstance>;
@group(1) @binding(4) var<storage, read_write> indirect: VegDrawIndirectAtomic;

fn veg_quat_inv_rotate(q: vec4f, v: vec3f) -> vec3f {
    let qi = vec4f(-q.xyz, q.w);
    let t = 2.0 * cross(qi.xyz, v);
    return v + qi.w * t + cross(qi.xyz, t);
}

// Evaluate core `f.bends` (`FoliageBend` volumes in `global.wgsl`) for compatibility
// with engine BendVolume actors alongside plugin swept-disk trampling.
fn veg_core_bends(root: vec3f, start_idx: u32, count: u32) -> vec2f {
    var acc = vec2f(0.0, 0.0);
    let safe_count = min(count, 64u);
    for (var i = 0u; i < safe_count; i++) {
        let row = f.bends[start_idx + i];
        let press = row.base.w;
        if press <= 1e-4 {
            continue;
        }
        let rel = root - row.base.xyz;
        if dot(rel, rel) > row.reach.x {
            continue;
        }
        let local = veg_quat_inv_rotate(row.turn, rel);
        let edge = max(row.size.w, 0.05);
        let q = abs(local.xz) - row.size.xz;
        let out_dist = length(max(q, vec2f(0.0)));
        let weight = veg_sat(1.0 - out_dist / edge) * veg_sat(press);
        if weight > 0.0 {
            let push_dir = select(vec2f(0.0, 1.0), normalize(rel.xz), length(rel.xz) > 1e-4);
            acc += push_dir * (weight * 0.85);
        }
    }
    return acc;
}

@compute @workgroup_size(64)
fn cs_main(
    @builtin(global_invocation_id) gid: vec3u,
    @builtin(num_workgroups) nwg: vec3u,
) {
    let total_sources = min(veg.counts.x, arrayLength(&sources));
    let max_visible = min(veg.counts.z, arrayLength(&visible));
    let bend_count = min(veg.counts.y, arrayLength(&bends));
    let stride = max(nwg.x * 64u, 1u);

    for (var idx = gid.x; idx < total_sources; idx += stride) {
        let src = sources[idx];
        let base_scale = src.params.w;
        if base_scale <= 0.01 || src.pos_height.w <= 0.01 {
            continue;
        }

        let root = src.pos_height.xyz;
        let to_cam = root - f.eye.xyz;
        let dist = length(to_cam);
        let max_dist = max(veg.tuning.w, 2.0);
        if dist > max_dist {
            continue;
        }

        // Distance fade over outer 18% of cull range for smooth LOD disappearance.
        let lod_fade = 1.0 - smoothstep(max_dist * 0.82, max_dist, dist);
        let eff_height = src.pos_height.w * base_scale * lod_fade;
        if eff_height <= 0.01 {
            continue;
        }

        // Frustum culling with conservative bounding-sphere margin for wind & height.
        let center = root + vec3f(0.0, eff_height * 0.5, 0.0);
        let clip = f.clip * vec4f(center, 1.0);
        let margin = max(eff_height, 1.25) * 1.4;
        if clip.w <= -margin {
            continue;
        }
        let lim = abs(clip.w) + margin;
        if abs(clip.x) > lim || abs(clip.y) > lim {
            continue;
        }

        let variation = src.params.x;
        let stiffness = src.params.y;

        // Current and previous wind displacements (matching for accurate motion vectors).
        var bend_now = veg_wind_offset(
            root,
            veg.wind_curr.xyz,
            veg.wind_curr.w,
            stiffness,
            veg.tuning.y,
            veg.tuning.z,
            variation,
            veg.tip_albedo.w,
            veg.lag.xy,
        );
        var bend_prev = veg_wind_offset(
            root,
            veg.wind_prev.xyz,
            veg.wind_prev.w,
            stiffness,
            veg.tuning.y,
            veg.tuning.z,
            variation,
            veg.tip_albedo.w,
            veg.lag.xy,
        );

        // Swept-disk trampling contacts (dynamic storage buffer count).
        var best_trample = vec2f(0.0, 0.0);
        var best_len = 0.0;
        for (var bi = 0u; bi < bend_count; bi++) {
            let b = bends[bi];
            let delta = veg_trample_bend(root.xz, b.segment, b.params);
            let d_len = length(delta);
            if d_len > best_len {
                best_len = d_len;
                best_trample = delta;
            }
        }
        bend_now += best_trample;
        bend_prev += best_trample;

        // Core BendVolume integration for both current and previous frames.
        bend_now += veg_core_bends(root, 0u, f.bend.x);
        bend_prev += veg_core_bends(root, 64u, f.bend.y);

        // Clamp total horizontal deflection to preserve stem length realism.
        let now_len = length(bend_now);
        if now_len > 1.35 {
            bend_now = bend_now * (1.35 / now_len);
        }
        let prev_len = length(bend_prev);
        if prev_len > 1.35 {
            bend_prev = bend_prev * (1.35 / prev_len);
        }

        let slot = atomicAdd(&indirect.instance_count, 1u);
        if slot >= max_visible {
            continue;
        }

        let coated = veg_coating(src.tint_width.rgb, veg.climate.x, veg.climate.y);
        visible[slot] = VegVisibleInstance(
            vec4f(root, eff_height),
            src.normal_yaw,
            vec4f(coated, src.tint_width.w),
            vec4f(bend_now, bend_prev),
        );
    }
}
