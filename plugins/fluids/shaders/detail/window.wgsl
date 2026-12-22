// March only the part of the screen a region can cover. The low-resolution
// buffer then spends all of its texels on the effect.
fn windowOf(r:u32) -> vec4f {
    let b=80u*r;
    let q=spec[b+2u];
    var lo=vec2f(1.);
    var hi=vec2f(0.);
    var behind=false;
    // oe:repeat 8 i
    let s=vec3f(f32(i&1u),f32((i>>1u)&1u),f32(i>>2u))-.5;
    let p=oe.clip*vec4f(spec[b+1u].xyz+turn(q,s*spec[b+3u].xyz),1.);
    if (p.w<.02){behind=true;}
    let uv=oe_uv(p);
    lo=min(lo,uv);
    hi=max(hi,uv);
    // oe:end
    if (behind){return vec4f(0.,0.,1.,1.);}
    lo=clamp(lo-.006,vec2f(0.),vec2f(1.));
    hi=clamp(hi+.006,vec2f(0.),vec2f(1.));
    return vec4f(lo,max(hi,lo+.001));
}
fn regionPoint(r:u32,p:vec3f) -> vec3f {
    let b=80u*r;
    let q=spec[b+2u];
    return turn(vec4f(-q.xyz,q.w),p-spec[b+1u].xyz)+.5*spec[b+3u].xyz;
}
fn raySize() -> vec2u {return select(vec2u(512u,288u),vec2u(320u,180u),spare()==1u);}
