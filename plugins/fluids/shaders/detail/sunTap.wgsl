// Fraction of sunlight left at a world point. Each texel is evaluated on its
// own before filtering, so an empty neighbour cannot shift the front depth.
fn sunThrough(r:u32,p:vec3f,blur:f32) -> f32 {
    let f=sunFrame(r);
    let x=p-f.c;
    let uv=vec2f(dot(x,f.u),dot(x,f.v))/(2.*f.radius)+.5;
    if (any(uv<vec2f(.004)) || any(uv>vec2f(.996))){return 1.;}
    let depth=f.radius-dot(x,oe.sun.xyz);
    if (depth<0.){return 1.;}
    let q=uv*256.-.5;
    var sum=0.;
    var total=0.;
    // oe:repeat 16 i
    let o=vec2f(f32(i&3u),f32(i>>2u))-1.;
    let at0=floor(q+.5*(blur-1.)*(o-.5))+o;
    let d=abs(at0-q)/(1.+blur);
    let w=max(0.,1.-d.x)*max(0.,1.-d.y);
    let t=textureLoad(sunmap,vec2i(clamp(at0,vec2f(0.),vec2f(255.)))+vec2i(i32(256u*r),0),0);
    let tau=min(t.z,max(0.,depth-t.x)*t.y);
    sum+=w*(.78*exp(-tau)+.22*exp(-.22*tau));
    total+=w;
    // oe:end
    return sum/max(1e-4,total);
}
