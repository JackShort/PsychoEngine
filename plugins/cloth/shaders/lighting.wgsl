// Native cloth lighting & surface output helpers linked against PsychoEngine's
// core @group(0) frame, clustered local lamps, 5-cascade shadows, cloud shadows,
// sky dome, and aerial transmittance.

struct ClothUniform {
    clock: vec4f,   // (time_seconds, dt, tick, alpha)
    ids: vec4u,     // (panel_count, sheet_count, garment_count, flags: bit0=reset)
    params: vec4u,  // (scatter_slots, draw_range_count, emblem_count, curve_count)
    eye: vec4f,     // (eye.xyz, 0)
    extra: vec4u,   // (scatter_slot_stride, 0, 0, 0)
}

struct ClothSurfaceOut {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
}

fn cloth_unit(x: vec3f) -> vec3f {
    return x * inverseSqrt(max(1e-13, dot(x, x)));
}

// Evaluate clustered local light irradiance in fragment stage using real WGSL loop.
fn cloth_local(pos: vec3f, raw: vec3f) -> vec3f {
    let sq = dot(raw, raw);
    if (sq < 1e-12 || f.counts.z == 0u) {
        return vec3f(0.0);
    }
    let face = select(-raw, raw, dot(raw, f.eye.xyz - pos) >= 0.0);
    let n = face * inverseSqrt(sq);
    var linear = vec3f(0.0);
    let list = lamp_list(pos);
    for (var i = 0u; i < list.count; i++) {
        let pt = local_light(lamp_at(list, i), pos, n, n);
        if (pt.cosine > 0.0) {
            linear += pt.radiance * pt.cosine;
        }
    }
    return linear * 0.318309886;
}

// Two-sided thin-sheet directional sunlight shadow & cloud shadow visibility.
fn cloth_sun(pos: vec3f, n: vec3f, frag_xy: vec2f) -> f32 {
    if (dot(n, n) < 1e-12) {
        return 1.0;
    }
    let toward = select(-n, n, dot(n, f.sun.xyz) >= 0.0);
    return umbra(pos, normalize(toward), true, frag_xy) * cloud_shadow(pos);
}

// Sky hemisphere diffuse irradiance blended cleanly with core sky_light().
fn cloth_ambient(n: vec3f) -> vec3f {
    let fallback = mix(vec3f(0.19, 0.137, 0.105), vec3f(0.32, 0.40, 0.52), clamp(n.y * 0.49 + 0.50, 0.0, 1.0))
        * clamp(f.direct.w, 0.16, 1.6);
    let sky = sky_light(n) * 0.318309886;
    let use_sky = any(f.direct > vec4f(0.0)) || f.sky.x > 0.5;
    return select(fallback, max(sky, fallback * 0.35), use_sky);
}

// Encode HDR linear color (with aerial perspective and distance in alpha) and motion vector.
fn cloth_surface(rgb: vec3f, position: vec3f, prior: vec3f, reactivity: f32) -> ClothSurfaceOut {
    let dist = distance(position, f.eye.xyz);
    let trans = aerial_transmittance(f.eye.xyz, position, dist);
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let _pixel_step = inv_screen;
    let delta = uv_for(f.clip * vec4f(position, 1.0)) - uv_for(f.previous * vec4f(prior, 1.0));
    return ClothSurfaceOut(
        vec4f(clamp(rgb * trans, vec3f(0.0), vec3f(65000.0)), dist),
        vec4f(delta, clamp(reactivity, 0.0, 1.0), 0.0),
    );
}
