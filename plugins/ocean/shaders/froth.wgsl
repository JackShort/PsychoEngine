// Seamless bubble microstructure and advected noise. Generate once per device.
fn hashCell(p: vec2i, period:i32) -> vec2f {
    let c = vec2u((p + period) % vec2i(period));
    var q = (c.x*0xab9631dfu + c.y*0x350ab721u) ^ 0xb6303affu;
    q = (q ^ (q >> 16u)) * 0x45d9f3bu;
    q = (q ^ (q >> 16u)) * 0x45d9f3bu;
    q ^= q >> 16u;
    return vec2f(f32(q & 65535u),f32(q >> 16u))/65535.;
}
fn field(uv:vec2f, scale:i32) -> vec2f {
    let x = uv*f32(scale);
    let i = vec2i(floor(x));
    let u = fract(x);
    let t = u*u*(3. - 2.*u);
    return mix(mix(hashCell(i,scale),hashCell(i+vec2i(1,0),scale),t.x),
               mix(hashCell(i+vec2i(0,1),scale),hashCell(i+vec2i(1,1),scale),t.x),t.y);
}
@compute @workgroup_size(8,8)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let uv = (vec2f(gid.xy)+.5)/256.;
    let coarse = field(uv,4);
    let a = field(uv,8);
    let b = field(uv,16);
    let c = field(uv,32);
    let d = field(uv,64);
    let e = field(uv,128);
    let fbm = coarse*.26+a*.23+b*.18+c*.14+d*.11+e*.08;
    let x = fract(uv + .032*(b-.5) + .006*(d-.5))*30.;
    let base = vec2i(floor(x));
    let local = fract(x);
    var first = 8.;
    var second = 8.;
    // oe:repeat 9 i
    let stepCell = vec2i(i32(i%3u)-1,i32(i/3u)-1);
    let centroid = hashCell(base+stepCell,30)*.86+.07;
    let delta = local-vec2f(stepCell)-centroid;
    let distance2 = dot(delta,delta);
    second = min(second,max(distance2,first));
    first = min(first,distance2);
    // oe:end
    let rim = 1. - smoothstep(.02,.21,sqrt(second)-sqrt(first));
    textureStore(tile,gid.xy,vec4f(fbm,rim,e.x));
}
