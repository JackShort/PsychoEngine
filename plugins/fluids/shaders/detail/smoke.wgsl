// Local optical properties of burning gas and its own light.
fn gasStep(m0:March,g:Grid,x:vec3f,world:vec3f,t:f32,step:f32,sky:vec3f) -> March {
    var m=m0;
    let q=mix(smoothTap(sa,g,x),tap(sa,g,x),.4);
    if (max(q.x,max(q.y*.5,q.w))<.003){return m;}
    let b=80u*g.r;
    let glowing=spec[b+14u].w;
    let sigma=spec[b+13u].w*q.x;
    let heat=clamp(q.y,0.,1.35);
    // Hot soot and the reaction front radiate. Cold smoke only scatters.
    let burning=smoothstep(.22,.75,heat)*(.25*min(q.x,1.5)+q.w+.25*heat);
    let absorb=sigma+burning*spec[b+13u].w;
    let tau=absorb*step;
    let keep=exp(-tau);
    let near=glowAt(g,x);
    let above=glowAt(g,x+vec3f(0.,12.,0.));
    let size=g.d.y;
    let shade=exp(-spec[b+13u].w*size*(5.*near.y+9.*above.y));
    let albedo=spec[b+13u].rgb*spec[b+15u].z;
    // In-scattered flame light: emission per metre over 4 pi, plus a few bounces.
    let fire=blackbody(.85,spec[b+10u].z)*glowing*spec[b+13u].w*near.x*.16;
    var source=albedo*sigma*(sky*(.18+.82*shade)+fire);
    source+=glowing*burning*spec[b+13u].w*blackbody(heat,spec[b+10u].z);
    let weight=m.through*(1.-keep);
    m.color+=weight*source/max(1e-5,absorb);
    let lit=sunThrough(g.r,world,1.);
    m.sun+=weight*lit*sigma/max(1e-5,absorb);
    m.mean+=weight*t;
    m.square+=weight*t*t;
    if (weight>.0015){m.front=min(m.front,t);}
    m.through*=keep;
    return m;
}
