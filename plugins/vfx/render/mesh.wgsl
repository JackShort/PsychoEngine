// Fitted, instanced two-LOD project geometry. The shared immutable bank
// starts with linear material RGB / roughness, then both triangle streams.
struct Facet {
    @builtin(position) clip:vec4f,
    @location(0) point:vec3f,
    @location(1) old:vec3f,
    @location(2) @interpolate(flat) normal:vec3f,
    @location(3) @interpolate(flat) color:vec4f,
    @location(4) @interpolate(flat) material:vec2f,
    @location(5) bary:vec3f,
}

fn localBasis(v:vec3f,flags:u32,seed:f32,angle:f32) -> mat3x3f {
    var up = vec3f(0.,1.,0.);
    if ((flags & 256u) != 0u && dot(v,v) > .0001) { up = normalize(v); }
    else if ((flags & 1024u) == 0u) {
        up = normalize(vec3f(.58 * sin(seed * 9.),1.,.58 * cos(seed * 7.)));
    }
    let helper = select(vec3f(0.,0.,1.),vec3f(1.,0.,0.),abs(up.z) > .91);
    let a = normalize(cross(up,helper));
    let b = cross(a,up);
    let right = a * cos(angle) + b * sin(angle);
    return mat3x3f(right,up,cross(right,up));
}

@vertex fn vs_main(@builtin(vertex_index) v:u32, @builtin(instance_index) lane:u32) -> Facet {
    var out:Facet;
    out.clip = vec4f(2.,2.,2.,1.);
    let i = indices[lane];
    if (i >= oe_params.x) { return out; }
    let p = dots[i];
    let flags = bitcast<u32>(p.data.z);
    if ((flags & 2u) == 0u) { return out; }
    let extent = footprints[i].zw;
    let coarse = max(extent.x,extent.y) < select(16.,24.,(oe.ids.w & 4u) != 0u);
    var counts = oe_params.zw;
    var base = 1u + select(0u,oe_params.z,coarse);
    if (oe_params.z == 0u) {
        let layoutInfo = geometry[1];
        counts = vec2u(layoutInfo.xy);
        base = 2u + select(0u,u32(layoutInfo.z),coarse);
    }
    if (v >= select(counts.x,counts.y,coarse)) { return out; }
    let tri = base + 3u * (v / 3u);
    let scale = p.data.x * vec3f(1.,p.data.y,1.);
    let a = geometry[tri].xyz * scale;
    let b = geometry[tri+1u].xyz * scale;
    let c = geometry[tri+2u].xyz * scale;
    let n = cross(b - a,c - a);
    if (dot(n,n) <= 1e-26) { return out; }
    let seed = f32(bitcast<u32>(p.data.w) & 65535u) / 65536.;
    let angular = (seed - .5) * 4.8;
    let pose = posed[i];
    let moving = select(1., 0., (flags & (1u<<28u)) != 0u);
    let age = p.positionAge.w - moving * (1. - oe.clock.w) / 60.;
    let angle = pose.w + seed * 6.2831853 + age * angular;
    let velocity = p.velocityLife.xyz;
    let basis = localBasis(velocity,flags,seed,angle);
    let local = geometry[base + v].xyz * scale;
    let offset = basis * local;
    let material = geometry[0];
    out.point = pose.xyz + offset;
    out.old = out.point - moving * (velocity + angular * cross(offset,basis[1])) / 60.;
    out.clip = oe.clip * vec4f(out.point,1.);
    out.normal = basis * normalize(n);
    out.color = vec4f(material.rgb * p.color.rgb * (.82 + .31 * seed),p.color.a);
    out.material = vec2f(material.w,select(0.,1., (flags & 128u) != 0u));
    let basisCorners = array<vec3f,3>(vec3f(1.,0.,0.),vec3f(0.,1.,0.),vec3f(0.,0.,1.));
    out.bary = basisCorners[v % 3u];
    return out;
}

@fragment fn fs_main(f:Facet) -> OESurface {
    let q = f.bary / max(fwidth(f.bary),vec3f(.0001));
    // Stable screen-door fade preserves single-layer depth writes.
    let pixel = vec2u(f.clip.xy);
    let dither = ((pixel.x & 1u) ^ (pixel.y & 1u)) * 8u + (pixel.y & 1u) * 4u
               + (((pixel.x >> 1u) ^ (pixel.y >> 1u)) & 1u) * 2u + ((pixel.y >> 1u) & 1u);
    if (f.color.a * 16. < f32(dither) + .5) { discard; }
    let view = normalize(oe.eye.xyz - f.point);
    let n = select(-f.normal,f.normal,dot(view,f.normal) > 0.);
    let lambert = max(0.,dot(n,oe.sun.xyz));
    let spec = max(0.,dot(reflect(-view,n),oe.sun.xyz));
    let ndv = max(0.,dot(view,n));
    let glossy = 1. - f.material.x;
    let fresnel = .05 + .95 * pow(1. - min(ndv,1.),5.);
    let seam = 1. - smoothstep(.1,.9,min(min(q.x,q.y),q.z));
    let day = smoothstep(-.08,.2,oe.sun.y);
    let sun = select(vec3f(oe.sun.w * day),oe.direct.rgb,any(oe.direct > vec4f(0.))) *
              oe_shadow_visibility(f.point,n);
    var localDiffuse = vec3f(0.);
    var localSpecular = vec3f(0.);
    let mirror = reflect(-view,n);
    // oe:repeat 8 slot
    let light = oe_local_light(f.point,n,slot);
    if (light.cosine > 0.) {
        localDiffuse += light.radiance * light.cosine;
        localSpecular += light.radiance * pow(max(0.,dot(mirror,light.wi)),8. + 90. * glossy);
    }
    // oe:end
    let sky = oe.tint.rgb * (.12 + .4 * max(day,oe.direct.w));
    let ambience = mix(vec3f(.07,.1,.16),sky,.51 + .37 * n.y);
    let base = f.color.rgb * (ambience + .29 * (sun * lambert + localDiffuse));
    let coating = glossy * (fresnel * sky + sun * pow(spec,8. + 90. * glossy) + localSpecular);
    let emission = f.material.y * f.color.rgb * (.26 + .79 * seam + 1.12 * fresnel);
    let color = (base + coating + emission) * oe_aerial_transmittance(oe.eye.xyz,f.point);
    return oe_surface(color,f.point,f.old,.66);
}
