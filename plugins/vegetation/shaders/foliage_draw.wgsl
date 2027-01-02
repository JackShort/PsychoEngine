// Opaque instanced foliage draw pass (`RenderStage::Opaque`) for `pe-vegetation`.
// Linked with core `@group(0)` (`f: Frame`, `umbra`, `cloud_shadow`, `lamp_list`,
// `local_light`, `sky_light`, `indirect`, `aerial_transmittance`, `uv_for`, `camera_ray`)
// via `render::link_shader(..., true)`.

@group(1) @binding(0) var<uniform> veg: VegUniform;
@group(1) @binding(1) var<storage, read> visible: array<VegVisibleInstance>;
@group(1) @binding(2) var self_shadow_map: texture_depth_2d;
@group(1) @binding(3) var self_shadow_cmp: sampler_comparison;

struct VegVertOut {
    @builtin(position) pos: vec4f,
    @location(0) world_pos: vec3f,
    @location(1) normal: vec3f,
    @location(2) color: vec3f,
    @location(3) uv_frac: vec2f,
    @location(4) curr_clip: vec4f,
    @location(5) prev_clip: vec4f,
}

struct VegFragOut {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
}

@vertex
fn vs_main(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) iid: u32,
) -> VegVertOut {
    let inst = visible[iid];
    let curr = veg_blade_vertex(
        vid,
        inst,
        inst.bend_curr.xy,
        veg.wind_curr.w,
        veg.tuning.y,
        veg.tuning.z,
        veg.lag.z,
    );
    let prev = veg_blade_vertex(
        vid,
        inst,
        inst.bend_curr.zw,
        veg.wind_prev.w,
        veg.tuning.y,
        veg.tuning.z,
        veg.lag.z,
    );

    let curr_clip = f.clip * vec4f(curr.pos, 1.0);
    let prev_clip = f.previous * vec4f(prev.pos, 1.0);

    var out: VegVertOut;
    out.pos = curr_clip;
    out.world_pos = curr.pos;
    out.normal = curr.normal;
    out.color = inst.tint_width.rgb;
    out.uv_frac = vec2f(curr.blade_u, curr.height_frac);
    out.curr_clip = curr_clip;
    out.prev_clip = prev_clip;
    return out;
}

fn veg_self_shadow(world_pos: vec3f) -> f32 {
    if veg.flags.x == 0u {
        return 1.0;
    }
    let sc = f.sun_near * vec4f(world_pos, 1.0);
    if sc.w <= 1e-5 {
        return 1.0;
    }
    let suv = uv_for(sc);
    let depth = sc.z / sc.w;
    let inside = suv.x > 0.01 && suv.x < 0.99 && suv.y > 0.01 && suv.y < 0.99
        && depth > 0.001 && depth < 0.999;
    let vis = textureSampleCompareLevel(
        self_shadow_map,
        self_shadow_cmp,
        clamp(suv, vec2f(0.01), vec2f(0.99)),
        depth + 0.0015,
    );
    return select(1.0, mix(0.45, 1.0, vis), inside);
}

@fragment
fn fs_main(
    in: VegVertOut,
    @builtin(front_facing) front_facing: bool,
) -> VegFragOut {
    let inv_screen = 1.0 / max(f.screen.xy, vec2f(1.0));
    let screen_uv = in.pos.xy * inv_screen;
    let view_ray = normalize(camera_ray(screen_uv));
    let to_eye = f.eye.xyz - in.world_pos;
    let dist = length(to_eye);
    let v = to_eye / max(dist, 1e-5);

    let n_base = normalize(in.normal);
    // A blade is thin: seen from behind it leans the other way, but never looks down into the ground.
    let n = select(vec3f(-n_base.x, n_base.y, -n_base.z), n_base, front_facing);

    // Base-to-tip linear albedo gradient with subtle midrib crease and root ambient occlusion.
    let tip_frac = veg_sat(in.uv_frac.y);
    let tip_coated = veg_coating(veg.tip_albedo.rgb, veg.climate.x, veg.climate.y);
    let rib = 1.0 - 0.14 * abs(in.uv_frac.x * 2.0 - 1.0);
    let root_ao = mix(0.48, 1.0, sqrt(tip_frac));
    let albedo = mix(in.color, tip_coated * in.color * 1.45, tip_frac * 0.72) * rib;

    // Core directional sunlight + 5-cascade shadow + volumetric cloud shadow + self-shadow.
    let l = normalize(f.sun.xyz);
    let ndl = max(dot(n, l), 0.0);
    let wrap_ndl = veg_sat((dot(n, l) + 0.35) / 1.35);
    let sun_vis = umbra(in.world_pos, n, true, in.pos.xy)
        * cloud_shadow(in.world_pos)
        * veg_self_shadow(in.world_pos);
    let sun_rgb = sunlight() * sun_vis;

    // Backlit foliage subsurface translucency.
    let back_scatter = pow(veg_sat(dot(v, -l)), 3.0) * veg.climate.w * (0.35 + 0.65 * tip_frac);
    let direct_diffuse = albedo * (wrap_ndl * 0.85 + back_scatter * 0.75) * sun_rgb * 0.318309886;

    // Subtle specular sheen (stronger when rain-wet).
    let h_vec = normalize(l + v);
    let spec_pow = mix(22.0, 64.0, veg_sat(veg.climate.x));
    let spec_gain = mix(0.04, 0.22, veg_sat(veg.climate.x)) * ndl;
    let spec = vec3f(pow(max(dot(n, h_vec), 0.0), spec_pow) * spec_gain) * sun_rgb;

    // Sky hemisphere + core DDGI indirect diffuse.
    let sky_diff = (sky_light(n) * 0.26 + indirect(in.world_pos, n) * 0.32) * albedo * root_ao;
    var lit = direct_diffuse + spec + sky_diff;

    // Core clustered local lights (real WGSL for-loop).
    if f.counts.z > 0u {
        let list = lamp_list(in.world_pos);
        for (var i = 0u; i < list.count; i++) {
            let inc = local_light(lamp_at(list, i), in.world_pos, n, n);
            let local_wrap = max(inc.cosine, 0.18 * veg.climate.w);
            lit += albedo * inc.radiance * local_wrap * 0.318309886;
        }
    }

    // Core aerial perspective transmittance toward sky horizon.
    let final_rgb = atmosphere(in.world_pos, lit, view_ray, dist);

    let curr_uv = uv_for(in.curr_clip);
    let prev_uv = uv_for(in.prev_clip);
    let motion = curr_uv - prev_uv;

    var out: VegFragOut;
    out.color = vec4f(max(final_rgb, vec3f(0.0)), 1.0);
    out.motion = vec4f(motion, 0.0, 0.0);
    return out;
}
