// Common depth-aware reconstruction for the base and additive passes.
// Keep both a near jet and far reservoir at a partially covered edge.
struct Gather {
    front: f32, total: f32, rgba: vec4f, scatter: vec4f, nearSum: vec3f, farSum: vec3f,
}

fn gatherFlow(layer: u32, uv: vec2f, stop: f32) -> Gather {
    var cell: Gather;
    cell.front = 60000.0;
    let b = flowBase(layer);
    if (!enabled(b)) { return cell; }
    let size = vec2f(windowSize());
    let tex = clamp(uv * size - 0.5, vec2f(0.0), size - 1.0);
    let base = vec2i(floor(tex)) + vec2i(layerTileOrigin(layer, textureDimensions(ranges)));
    let q = fract(tex);
    let gas = flow[b].y < 3.0;
    let tolerance = clamp(1.45 * stop / size.y, 0.005, 0.055);
    var rgba = vec4f(0.0);
    var scatter = vec4f(0.0);
    var front = 60000.0;
    var total = 0.0;
    var valid = 0.0;
    var taps = array<vec4f, 4>();
    var weights = vec4f(0.0);
    for (var i = 0u; i < 4u; i++) {
        let off = vec2i(i32(i & 1u), i32(i >> 1u));
        let xy = base + off;
        let m = textureLoad(ranges, xy, 0);
        let w = select(1.0 - q, q, off > vec2i(0));
        let delta = (m.y - stop) / max(0.04, 0.067 * stop);
        let weight = w.x * w.y / (1.0 + min(1e8, delta * delta));
        if (m.x < stop + tolerance || m.x >= 59990.0) {
            total += weight;
            if (gas) {
                let col = textureLoad(radiance, xy, 0);
                rgba += weight * col;
                scatter += weight * textureLoad(scattering, xy, 0);
                if (col.a > 0.001) { front = min(front, m.x); }
            } else if (m.w > 0.0 && m.x < 59990.0 && weight > 0.0) {
                valid += weight;
                taps[i] = m;
                weights[i] = weight;
                if (weight > 0.003) { front = min(front, m.x); }
            }
        }
    }
    if (gas) {
        cell.total = max(total, 0.001);
        cell.scatter = scatter;
        cell.rgba = rgba / cell.total;
        cell.front = front;
        return cell;
    }
    if (valid < 0.00001) { return cell; }
    var nearSum = vec3f(0.0);
    var farSum = vec3f(0.0);
    for (var j = 0u; j < 4u; j++) {
        let m = taps[j];
        let k = weights[j];
        let distance = max(m.x, 0.0001);
        let w = vec3f(k, k / distance, k * m.w);
        if (m.x < front + max(0.037, 9.0 * front / size.y)) { nearSum += w; }
        else { farSum += w; }
    }
    cell.total = max(total, 0.001);
    cell.nearSum = nearSum;
    cell.farSum = farSum;
    cell.rgba.a = valid / cell.total;
    if (nearSum.x > 0.0) { front = nearSum.x / nearSum.y; }
    if (farSum.x > 0.0) { front = min(front, farSum.x / farSum.y); }
    cell.front = front;
    return cell;
}
