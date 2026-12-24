fn liquidNormal(layer: u32, u: vec3f, size: vec3f, ray: vec3f) -> vec3f {
    let h = 0.74 / 64.0;
    let x = vec3f(h, 0.0, 0.0);
    let y = vec3f(0.0, h, 0.0);
    let z = vec3f(0.0, 0.0, h);
    let grad = vec3f(
        atlas(lit, layer, u + x).x - atlas(lit, layer, u - x).x,
        atlas(lit, layer, u + y).x - atlas(lit, layer, u - y).x,
        atlas(lit, layer, u + z).x - atlas(lit, layer, u - z).x,
    ) / size;
    let n = rotate(flow[flowBase(layer) + 4u], grad);
    return select(-ray, normalize(n), dot(n, n) > 1e-10);
}

fn interfaceNormal(layer: u32, ray: vec3f, point: vec3f, sample0: vec4f) -> vec3f {
    let b = flowBase(layer);
    let p = localPoint(b, point);
    let size = flow[b + 2u].xyz;
    let u = p / size;
    let absorption = flow[b + 6u];
    var n = liquidNormal(layer, u, size, ray);
    let time = flow[b + 8u].w / 60.0;
    let waves = vec3f(sin(76.0 * p.z - 46.0 * p.x + 4.0 * time), 0.0, cos(69.0 * p.x + 42.0 * p.z + 2.5 * time));
    n = normalize(n + 0.011 * waves);
    if (flow[b].y >= 4.0 && absorption.w < 0.05) {
        let exposed = smoothstep(0.018, 0.11, p.y - flow[b + 8u].x) * smoothstep(0.14, 0.39, sample0.z);
        let radius = vec3f(73.0, 43.0, 71.0) * p;
        let wavelet = sin(radius.yzx + radius.zxy * 0.53 - time * vec3f(2.7, 7.3, 5.1)
            + 0.82 * sin(radius * 1.52 + time * 4.9));
        n = normalize(n + 0.086 * exposed * rotate(flow[b + 4u], wavelet));
    }
    if (dot(n, ray) > 0.0) { n = -n; }
    return n;
}
