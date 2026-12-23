// Up to four moving boxes or balls in region space, metres. Negative inside.
struct Solid { d: f32, n: vec3f, v: vec3f }
fn turn(q: vec4f, v: vec3f) -> vec3f { return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v); }
fn boxAt(half: vec3f, p: vec3f) -> vec4f {
    let q = abs(p) - half;
    let o = max(q, vec3f(0.0));
    let far = length(o);
    let top = max(q.x, max(q.y, q.z));
    let s = select(vec3f(-1.0), vec3f(1.0), p >= vec3f(0.0));
    let axis = select(select(vec3f(0.0, 0.0, 1.0), vec3f(0.0, 1.0, 0.0), q.y >= q.z), vec3f(1.0, 0.0, 0.0), q.x >= max(q.y, q.z));
    let n = select(axis, o / max(far, 1e-6), far > 1e-6);
    return vec4f(n * s, select(top, far, far > 1e-6));
}
fn solidAt(r: u32, p: vec3f) -> Solid {
    var out = Solid(1e3, vec3f(0.0, 1.0, 0.0), vec3f(0.0));
    for (var j = 0u; j < 4u; j++) {
        let b = 80u * r + 37u + 5u * j;
        let head = spec[b];
        if (head.w > 0.5) {
            let q = spec[b + 2u];
            let x = p - head.xyz;
            var hit = vec4f(normalize(x + vec3f(0.0, 1e-6, 0.0)), length(x) - spec[b + 1u].x);
            if (head.w != 2.0) {
                let y = turn(vec4f(-q.xyz, q.w), x);
                hit = boxAt(spec[b + 1u].xyz, y);
                hit = vec4f(turn(q, hit.xyz), hit.w);
            }
            if (hit.w < out.d) {
                out = Solid(hit.w, hit.xyz, spec[b + 3u].xyz + cross(spec[b + 4u].xyz, x));
            }
        }
    }
    return out;
}
fn sourceAt(r: u32, j: u32, p: vec3f) -> f32 {
    let b = 80u * r + 17u + 5u * j;
    let q = spec[b + 2u];
    return boxAt(spec[b + 1u].xyz, turn(vec4f(-q.xyz, q.w), p - spec[b].xyz)).w;
}
