fn compact() -> bool { return (fu.ids.w & 6u) == 4u; }
fn windowSize() -> vec2u { return select(vec2u(512u, 288u), vec2u(256u, 144u), compact()); }
// Row 15 hands a region to the detailed passes, which draw it instead.
fn enabled(b: u32) -> bool { return flow[b].x > 0.0 && flow[b].z != 2.0 && flow[b + 15u].x == 0.0; }
fn toPixel(i: vec3u) -> vec2u { return i.xy + 64u * vec2u(i.z % 8u, i.z / 8u); }
fn volumeIndex(i: vec3u) -> u32 { return i.x + 64u * (i.y + 64u * i.z); }
fn rotate(q: vec4f, v: vec3f) -> vec3f { return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v); }
fn invQuat(q: vec4f) -> vec4f { return vec4f(-q.xyz, q.w); }
fn world(b: u32, p: vec3f) -> vec3f {
    return flow[b + 1u].xyz + rotate(flow[b + 4u], p - flow[b + 2u].xyz * 0.5);
}
fn localPoint(b: u32, p: vec3f) -> vec3f {
    return rotate(invQuat(flow[b + 4u]), p - flow[b + 1u].xyz) + flow[b + 2u].xyz * 0.5;
}
