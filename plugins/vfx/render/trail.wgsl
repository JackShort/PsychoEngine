// Segments share Hermite tangents at knots. The X coordinate accumulates
// world-space length from the last break. Y crosses the strip from -1 to 1.
struct TrailPoint {
    @builtin(position) clip:vec4f,
    @location(0) center:vec3f,
    @location(1) color:vec4f,
    @location(2) uv:vec2f,
    @location(3) @interpolate(flat) flags:u32,
}

fn tangent(i:u32) -> vec3f {
    let adj = neighbors[i];
    let p = posed[i].xyz;
    var prev = p;
    var next = p;
    if (adj.x < oe_params.x) { prev = posed[adj.x].xyz; }
    if (adj.y < oe_params.x) { next = posed[adj.y].xyz; }
    if (adj.x >= oe_params.x || adj.y >= oe_params.x) { return next - prev; }
    // Bound the tangent by the shorter chord at abrupt speed changes.
    let left = distance(prev,p);
    let right = distance(next,p);
    return (next - prev) * min(left,right) / max(1e-6,left + right);
}

@vertex fn vs_main(@builtin(vertex_index) v:u32, @builtin(instance_index) lane:u32) -> TrailPoint {
    var out:TrailPoint;
    out.clip = vec4f(2., 2., 2., 1.);
    var i = lane;
    if (oe_params.w != 0u) {
        i = sampleSlots[lane] - 1u;
        if (i >= oe_params.x) { return out; }
    }
    let j = neighbors[i].y;
    if (j >= oe_params.x) { return out; }
    let a = dots[i];
    let b = dots[j];
    let flags = bitcast<u32>(a.data.z);
    if ((flags & 64u) != oe_params.z || max(a.color.a,b.color.a) <= 0.) { return out; }
    let pa = posed[i].xyz;
    let pb = posed[j].xyz;
    let chord = pb - pa;
    if (dot(chord,chord) < 1e-12) { return out; }
    let ta = tangent(i);
    let tb = tangent(j);
    let corners = array<vec2f,6>(vec2f(0.,-1.), vec2f(1.,-1.), vec2f(1.,1.),
                                 vec2f(0.,-1.), vec2f(1.,1.), vec2f(0.,1.));
    let uv = corners[v % 6u];
    let t = (f32(v / 6u) + uv.x) / 3.;
    let u = 1. - t;
    let c = mix(pa,pb,t * t * (3. - 2. * t)) + t * u * (ta * u - tb * t);
    let dir = 6. * t * u * chord + u * (1. - 3. * t) * ta + t * (3. * t - 2.) * tb;
    var side = cross(oe.eye.xyz - c,dir);
    if (dot(side,side) < 1e-10) {
        side = vec3f(oe.clip[0].x,oe.clip[1].x,oe.clip[2].x);
    }
    let left = select(1.,smoothstep(0.,1.,t),neighbors[i].x >= oe_params.x);
    let right = select(1.,smoothstep(0.,1.,u),neighbors[j].y >= oe_params.x);
    let taper = left * right;
    let width = .5 * mix(a.data.x,b.data.x,t) * (.05 + .95 * taper);
    out.center = c + normalize(side) * uv.y * width;
    out.clip = oe.clip * vec4f(out.center,1.);
    out.color = mix(a.color,b.color,t);
    out.color.a *= taper;
    out.uv = vec2f(mix(bitcast<f32>(spans[i].y),bitcast<f32>(spans[j].y),t),uv.y);
    out.flags = flags;
    return out;
}

@fragment fn fs_main(f:TrailPoint) -> OESurface {
    let phase = f.uv.x * 18. + sin(f.uv.x * 7.) * .75;
    let d = abs(f.uv.y);
    let core = exp2(-16. * d * d);
    let fibers = .88 + .12 * sin(phase + 15. * d);
    let haze = (1. - smoothstep(.08,1.,d)) * fibers;
    let attenuation = oe_aerial_transmittance(oe.eye.xyz, f.center);
    let gain = select(.18 + .44 * max(oe.direct.w, oe.sun.w * .6), 1.,
                      (f.flags & 128u) != 0u);
    let rgb = f.color.rgb * (.79 + .86 * core) * gain * attenuation;
    var result = oe_surface(rgb,f.center,f.center,.9);
    result.color.a = clamp(f.color.a * (.63 * haze + .36 * core),0.,1.);
    if (oe_params.w != 0u) { result.color = vec4f(0.,0.,0.,result.color.a); }
    return result;
}
