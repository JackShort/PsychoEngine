// Sun-aligned Beer shadow map, one 256x256 tile per region.
struct SunFrame { c: vec3f, radius: f32, u: vec3f, v: vec3f }
fn sunFrame(r: u32) -> SunFrame {
    let b = 80u * r;
    let l = fu.sun.xyz;
    let side = normalize(cross(l, select(vec3f(0.0, 1.0, 0.0), vec3f(1.0, 0.0, 0.0), abs(l.y) > 0.93)));
    return SunFrame(spec[b + 1u].xyz, 0.5 * length(spec[b + 3u].xyz) * 1.02, side, cross(side, l));
}
