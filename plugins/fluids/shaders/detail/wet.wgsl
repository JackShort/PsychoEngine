// First hit, filled length and exit of a ray through the liquid field.
struct Wet { front: f32, back: f32, path: f32, peak: f32, foam: f32, cover: f32 }
fn wetRay(g: Grid, eye: vec3f, dir: vec3f, near: f32, far: f32) -> Wet {
    var out = Wet(60000.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    if (far <= near) { return out; }
    let step = (far - near) / 112.0;
    var last = 0.0;
    for (var i = 0u; i < 56u; i++) {
        let t = near + (2.0 * f32(i) + 0.5) * step;
        let a = surfaceAt(g, (eye + t * dir) / g.d);
        let b = surfaceAt(g, (eye + (t + step) * dir) / g.d);
        if (out.cover == 0.0 && max(a, b) >= 0.5) {
            let early = a >= 0.5;
            let lo = select(a, last, early);
            let hi = select(b, a, early);
            out.front = max(near, select(t + step, t, early) - step * (hi - 0.5) / max(0.001, hi - lo));
            out.cover = 1.0;
            out.foam = tap(sb, g, (eye + (out.front + 0.4 * g.d.y) * dir) / g.d).x;
        }
        out.path += step * (smoothstep(0.3, 0.7, a) + smoothstep(0.3, 0.7, b));
        if (max(a, b) >= 0.5) { out.back = t + step; }
        out.peak = max(out.peak, max(a, b));
        last = b;
    }
    return out;
}
