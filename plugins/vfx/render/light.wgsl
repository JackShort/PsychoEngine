// Screen-space illumination of visible opaque surfaces. The source color is
// scene linear, and width is the full support diameter. These lights do not
// enter core shadow, transparency, reflection or irradiance passes.
struct LightPoint {
    @builtin(position) clip:vec4f,
    @location(0) @interpolate(flat) emitter:vec4f,
    @location(1) @interpolate(flat) color:vec4f,
    @location(2) uv:vec2f,
}

@vertex fn vs_main(@builtin(vertex_index) v:u32, @builtin(instance_index) lane:u32) -> LightPoint {
    var out:LightPoint;
    out.clip = vec4f(2.,2.,2.,1.);
    if (lane >= select(16u, 8u, (oe.ids.w & 4u) != 0u)) { return out; }
    let i = indices[oe_params.x + lane];
    if (i >= oe_params.x) { return out; }
    let p = dots[i];
    let center = posed[i].xyz;
    let radius = p.data.x * .5;
    let clip = oe.clip * vec4f(center,1.);
    let corners = array<vec2f,6>(vec2f(-1.,-1.),vec2f(1.,-1.),vec2f(1.,1.),
                                 vec2f(-1.,-1.),vec2f(1.,1.),vec2f(-1.,1.));
    let uv = corners[v];
    // Enclose oblique spheres on a perspective film. Bound screen area by
    // the quality profile to cap the worst case.
    let perspective = clip.w / max(.01,clip.w - radius);
    let expansion = perspective * (1. + max(abs(clip.x),abs(clip.y)) / clip.w);
    let cap = select(.86, .65, (oe.ids.w & 4u) != 0u) * oe.screen.y;
    let span = min(cap, footprints[i].z * expansion);
    let xy = clip.xy + uv * span * oe.screen.zw * clip.w;
    out.clip = vec4f(xy,clip.zw);
    out.uv = uv;
    out.emitter = vec4f(center,radius);
    out.color = p.color;
    return out;
}

@fragment fn fs_main(f:LightPoint) -> OESurface {
    let pixel = vec2i(f.clip.xy);
    let bg = textureLoad(background,pixel,0);
    let world = oe.eye.xyz + oe_ray(f.clip.xy * oe.screen.zw) * bg.a;
    let normal = oe_scene_normal(textureLoad(shade,pixel,0));
    let toLight = f.emitter.xyz - world;
    let d2 = max(1e-6,dot(toLight,toLight));
    let distance2 = d2 / max(1e-8,f.emitter.w * f.emitter.w);
    let ndl = max(0.,dot(normal,toLight * inverseSqrt(d2)));
    let horizon = 1. - smoothstep(.73,1.,length(f.uv));
    let cutoff = max(0., 1. - distance2);
    let atten = cutoff * cutoff / (1. + 9. * distance2) * horizon;
    let response = sqrt(max(vec3f(0.),bg.rgb)) * .62 + vec3f(.12);
    let rgb = response * ndl * atten * f.color.rgb * oe_aerial_transmittance(oe.eye.xyz,world);
    var out = oe_surface(rgb,world,world,.7);
    out.color.a = clamp(f.color.a,0.,1.);
    return out;
}
