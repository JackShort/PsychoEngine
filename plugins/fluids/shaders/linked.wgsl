// Core-linked (@group(0) Frame + lighting) helpers shared by translucent fluid passes.
struct FluidOut {
    @location(0) color: vec4f,
    @location(1) motion: vec4f,
}

fn fluid_screen_inv() -> vec2f {
    return 1.0 / max(f.screen.xy, vec2f(1.0));
}

fn fluid_ray(uv: vec2f) -> vec3f {
    return normalize(camera_ray(uv));
}

fn fluid_sky(dir: vec3f, lod: f32) -> vec3f {
    if (oe_has(oe_sky_image) && f.sky.x > 0.5) {
        return panorama(dir, clamp(lod, 0.0, 6.0)) * f.sky.z;
    }
    return sky_light(dir);
}

fn fluid_shadow(p: vec3f, n: vec3f, px: vec2f) -> f32 {
    return umbra(p, n, true, px) * cloud_shadow(p);
}

fn fluid_surface(rgb: vec3f, position: vec3f, prior: vec3f, reactivity: f32) -> FluidOut {
    let delta = uv_for(f.clip * vec4f(position, 1.0)) - uv_for(f.previous * vec4f(prior, 1.0));
    return FluidOut(
        vec4f(clamp(rgb, vec3f(0.0), vec3f(65000.0)), distance(position, f.eye.xyz)),
        vec4f(delta, clamp(reactivity, 0.0, 1.0), 0.0),
    );
}
