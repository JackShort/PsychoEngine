fn hash32(x:u32) -> u32 {
    var n=(x^(x>>16u))*0x7feb352du;
    n=(n^(n>>15u))*0x846ca68bu;
    return n^(n>>16u);
}
fn rand1(x:u32) -> f32 { return f32(hash32(x)>>8u)*(1./16777216.); }
fn rand3(x:u32) -> vec3f { return vec3f(rand1(x),rand1(x+3517u),rand1(x+7231u)); }
fn unit(angle:f32) -> vec2f { return vec2f(cos(angle),sin(angle)); }

// Periodic 3D value noise and cellular distance. Generated once at load.
// Each z slice has duplicate edge texels so linear XY filtering wraps cleanly.
fn lattice(c:vec3i,n:i32) -> u32 {
    let q=vec3u(c & vec3i(n-1));
    return q.x+17u*q.y+587u*q.z;
}
fn value3(p:vec3f,n:i32) -> f32 {
    let x=p*f32(n);
    let c=vec3i(floor(x));
    let t=fract(x);
    let a=t*t*(3.-2.*t);
    let z0=mix(mix(rand1(lattice(c,n)),rand1(lattice(c+vec3i(1,0,0),n)),a.x),
               mix(rand1(lattice(c+vec3i(0,1,0),n)),rand1(lattice(c+vec3i(1,1,0),n)),a.x),a.y);
    let z1=mix(mix(rand1(lattice(c+vec3i(0,0,1),n)),rand1(lattice(c+vec3i(1,0,1),n)),a.x),
               mix(rand1(lattice(c+vec3i(0,1,1),n)),rand1(lattice(c+vec3i(1,1,1),n)),a.x),a.y);
    return mix(z0,z1,a.z);
}
fn cellular(p:vec3f) -> f32 {
    let x=8.*p;
    let c=vec3i(floor(x));
    var d=3.;
    // oe:repeat 27 i
    let delta=vec3i(i32(i)%3-1,i32(i)/3%3-1,i32(i)/9-1);
    let offset=.11+.78*rand3(71u+lattice(c+delta,8));
    let v=vec3f(delta)+offset-fract(x);
    d=min(d,dot(v,v));
    // oe:end
    return clamp(1.-sqrt(d),0.,1.);
}
@compute @workgroup_size(8,8,1)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let cell=vec3f(vec2f(gid.xy%64u)/63.,f32(gid.x/64u+8u*(gid.y/64u))/64.);
    let a=value3(cell,4);
    let b=value3(cell,8);
    let c=value3(cell,16);
    let d=value3(cell,32);
    textureStore(stormNoise3D,gid.xy,vec4f(.49*a+.27*b+.16*c+.08*d,cellular(cell),b,.68*c+.32*d));
}
