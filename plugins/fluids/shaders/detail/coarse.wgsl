// The committed solver's state at a normalized point of its region.
struct Coarse {v:vec3f,d:f32,heat:f32,bed:f32,solid:f32}
fn coarseAt(r:u32,u:vec3f) -> Coarse {
    let b=848u*r;
    let count=vec3u(flow[b+3u].xyz);
    let p=clamp(u*vec3f(count)-.5,vec3f(0.),vec3f(count)-1.);
    let g=vec3u(p);
    let w=fract(p);
    var raw=vec4f(0.);
    var more=vec4f(0.);
    // oe:repeat 8 j
    let corner=vec3u(j&1u,(j>>1u)&1u,j>>2u);
    let q=min(g+corner,count-1u);
    let weight=select(1.-w,w,corner>vec3u(0u));
    let k=weight.x*weight.y*weight.z;
    let i=b+16u+2u*(q.x+count.x*(q.y+count.y*q.z));
    raw+=k*flow[i];
    let t=flow[i+1u];
    more+=k*vec4f(t.xyz,min(1.,t.w));
    // oe:end
    return Coarse(raw.xyz,raw.w,more.x,more.z,more.w);
}
