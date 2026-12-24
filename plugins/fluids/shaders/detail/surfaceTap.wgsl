// Smooth surface field at x, in coarse cells. One half marks the interface.
fn surfaceAt(g:Grid,x:vec3f) -> f32 {
    let n=2u*g.n;
    let q=clamp(2.*x-.5,vec3f(0.),vec3f(n)-1.);
    let a=min(u32(q.z),n.z-2u);
    let k=a/4u;
    let lane=a&3u;
    let inv=1./vec2f(textureDimensions(sheet));
    let base=vec2f(vec2u((k%g.columns)*n.x,g.row+(k/g.columns)*n.y));
    let s=textureSampleLevel(sheet,linearClamp,(base+q.xy+.5)*inv,0.);
    var hi=s[min(3u,lane+1u)];
    if (lane==3u){
        let m=k+1u;
        let next=vec2f(vec2u((m%g.columns)*n.x,g.row+(m/g.columns)*n.y));
        hi=textureSampleLevel(sheet,linearClamp,(next+q.xy+.5)*inv,0.).x;
    }
    return mix(s[lane],hi,q.z-f32(a));
}
