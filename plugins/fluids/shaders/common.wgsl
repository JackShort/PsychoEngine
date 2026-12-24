fn compact() -> bool { return (fu.ids.w & 6u) == 4u; }
fn coarseSlots() -> u32 { return max(2u, fu.ids.z); }
fn flowStride() -> u32 { return max(848u, fu.extra.x); }
fn flowBase(layer: u32) -> u32 { return layer * flowStride(); }
fn parcelOffset(b: u32) -> u32 {
    let p = u32(flow[b + 15u].y);
    return select(656u, p, p >= 16u);
}
fn windowSize() -> vec2u { return select(vec2u(512u, 288u), vec2u(256u, 144u), compact()); }
// Row 15 hands a region to the detailed passes, which draw it instead.
fn enabled(b: u32) -> bool {
    if (b + 15u >= arrayLength(&flow)) { return false; }
    return flow[b].x > 0.0 && flow[b].z != 2.0 && flow[b + 15u].x == 0.0;
}
fn toPixel(i: vec3u) -> vec2u { return i.xy + 64u * vec2u(i.z % 8u, i.z / 8u); }
fn toLayerPixel(i: vec3u, dims: vec2u) -> vec2u {
    let layer = i.z / 64u;
    let slice = i.z % 64u;
    let rows_per_col = max(1u, dims.y / 512u);
    let col = layer / rows_per_col;
    let row = layer % rows_per_col;
    return vec2u(col * 512u + (slice % 8u) * 64u + i.x, row * 512u + (slice / 8u) * 64u + i.y);
}
fn layerTileOrigin(layer: u32, dims: vec2u) -> vec2u {
    let rows_per_col = max(1u, dims.y / 288u);
    return vec2u((layer / rows_per_col) * 512u, (layer % rows_per_col) * 288u);
}
fn volumeIndex(i: vec3u) -> u32 { return i.x + 64u * (i.y + 64u * i.z); }
fn rotate(q: vec4f, v: vec3f) -> vec3f { return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v); }
fn invQuat(q: vec4f) -> vec4f { return vec4f(-q.xyz, q.w); }
fn world(b: u32, p: vec3f) -> vec3f {
    return flow[b + 1u].xyz + rotate(flow[b + 4u], p - flow[b + 2u].xyz * 0.5);
}
fn localPoint(b: u32, p: vec3f) -> vec3f {
    return rotate(invQuat(flow[b + 4u]), p - flow[b + 1u].xyz) + flow[b + 2u].xyz * 0.5;
}
