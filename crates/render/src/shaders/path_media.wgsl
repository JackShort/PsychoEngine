// The path tracer's air: clouds and mist that a project places, and what an
// even haze scatters toward the camera. Linked after the densities of
// air.wgsl. Free flights and shadows are drawn by null collisions, which
// average to the exact answer for uneven density (Woodcock et al. 1965;
// Novak et al. 2014).
struct PathMist{t:f32,albedo:vec3f,found:bool}
// The stretch of a ray inside any volume, and the most density it can have.
fn pt_mist_span(o:vec3f,d:vec3f,least:f32,range:f32)->vec3f{
    var span=vec3f(PT_FAR,0.,0.);
    for(var i=0u;i<f.air_counts.x;i++){
        let cell=f.air[i];
        let at=(o-cell.center.xyz)/cell.radius.xyz;
        let u=d/cell.radius.xyz;
        let a=dot(u,u);let b=dot(at,u);
        let q=b*b-a*(dot(at,at)-1.);
        if q<=0.{continue;}
        let near=max(least,(-b-sqrt(q))/a);
        let to=min(range,(-b+sqrt(q))/a);
        if to<=near{continue;}
        span=vec3f(min(span.x,near),max(span.y,to),span.z+cell.radius.w);
    }
    return span;
}
fn pt_mist_at(p:vec3f)->vec4f{
    var sum=vec4f(0.);
    for(var i=0u;i<f.air_counts.x;i++){
        let sigma=air_density(f.air[i],p);
        sum+=sigma*vec4f(f.air[i].albedo.xyz,1.);
    }
    return vec4f(sum.rgb/max(sum.w,1e-9),sum.w);
}
// Where a ray next meets a droplet, if before `range`.
fn pt_mist(o:vec3f,d:vec3f,least:f32,range:f32)->PathMist{
    var out=PathMist(range,vec3f(1.),false);
    let span=pt_mist_span(o,d,least,range);
    if span.z<=0.{return out;}
    var t=span.x;
    for(var k=0u;k<4096u;k++){
        t-=log(max(1.-pt_coin(),1e-9))/span.z;
        if t>=span.y{break;}
        let here=pt_mist_at(o+d*t);
        if pt_coin()*span.z<here.w{return PathMist(t,here.rgb,true);}
    }
    return out;
}
// The share of light that crosses the volumes.
fn pt_mist_open(o:vec3f,d:vec3f,range:f32)->f32{
    let span=pt_mist_span(o,d,0.,range);
    if span.z<=0.{return 1.;}
    var t=span.x;var left=1.;
    for(var k=0u;k<4096u;k++){
        t-=log(max(1.-pt_coin(),1e-9))/span.z;
        if t>=span.y{break;}
        left*=1.-pt_mist_at(o+d*t).w/span.z;
        if left<.02{
            if pt_coin()<.5{return 0.;}
            left*=2.;
        }
    }
    return left;
}
// Two lobes, forward and back: the real-time volumes' phase function.
const PT_AHEAD=.52;const PT_BEHIND=-.18;const PT_BACK=.29;
fn pt_phase(c:f32)->f32{return mix(medium_phase(c,PT_AHEAD),medium_phase(c,PT_BEHIND),PT_BACK);}
fn pt_phase_draw(d:vec3f)->vec3f{
    let u=pt_random();
    let g=select(PT_AHEAD,PT_BEHIND,pt_coin()<PT_BACK);
    let k=(1.-g*g)/(1.-g+2.*g*u.x);
    let c=clamp((1.+g*g-k*k)/(2.*g),-1.,1.);
    let s=sqrt(max(0.,1.-c*c));
    return normalize(pt_basis(d)*vec3f(s*cos(TAU*u.y),s*sin(TAU*u.y),c));
}
// Sun and one lamp for a droplet at `p` on a ray along `d`. A lamp has its
// own strength in the air, so only asking finds it there: a ray that leaves
// the droplet and meets the lamp's shape adds nothing.
fn pt_mist_lit(p:vec3f,d:vec3f,lamps:bool,weight:vec3f){
    let c=dot(d,f.sun.xyz);
    // cloud_shadow() already holds what the volumes take from the sun.
    let sun=sunlight()*cloud_shadow(p);
    pt_ask(p,f.sun.xyz,PT_FAR,vec2f(0.),false,weight*sun*pt_phase(c));
    if lamps{pt_lamp_glow(pt_ask_lamp(p),p,d,weight);}
}
fn pt_lamp_glow(lamp:PathLamp,p:vec3f,d:vec3f,weight:vec3f){
    if pt_most(lamp.e)<=0.||lamp.haze<=0.{return;}
    pt_ask(p,lamp.wi,lamp.dist,vec2f(0.),true,weight*lamp.e*(medium_phase(dot(d,lamp.wi),.28)*lamp.haze));
}
// Lamps in the air between the camera and `range`: one lamp, and the point
// of the ray by the angle it takes up seen from that lamp, so that points
// near a lamp do not flare (Kulla and Fajardo 2012).
fn pt_air_lamps(o:vec3f,d:vec3f,least:f32,range:f32,weight:vec3f){
    let haze=sat((f.aerial.w+.5*f.aerial.x)*510.)>.01;
    if f.counts.z==0u||(!haze&&f.air_counts.x==0u){return;}
    let end=min(range,f32(max(f.air_counts.z,4u)));
    var total=0.;var kept=0u;var chosen=0.;
    var span=vec4f(0.); // the angles at both ends, nearest distance and its place
    for(var i=0u;i<f.counts.z;i++){
        let light=lights[i];
        if light.color_watts.w<=0.||light.cone.y<=0.{continue;}
        let c=light.pos_radius.xyz-o;
        let along=dot(c,d);
        let away2=max(dot(c,c)-along*along,0.);
        let half2=sq(light.pos_radius.w)-away2;
        if half2<=0.{continue;}
        let half=sqrt(half2);
        let a=max(least,along-half);let b=min(end,along+half);
        if b<=a{continue;}
        let away=max(sqrt(away2),.01);
        let low=atan((a-along)/away);let high=atan((b-along)/away);
        let w=luma(light.color_watts.xyz)*light.color_watts.w*light.cone.y*(high-low)/away;
        if w<=0.{continue;}
        total+=w;
        if pt_coin()*total<w{kept=i;chosen=w;span=vec4f(low,high,away,along);}
    }
    if chosen<=0.{return;}
    let u=pt_random();let q=pt_random();
    let lean=tan(mix(span.x,span.y,u.x));
    let t=clamp(span.w+span.z*lean,least,end);
    let density=1./((span.y-span.x)*span.z*(1.+lean*lean));
    let p=o+d*t;
    var sigma=vec3f(0.);var thick=0.;
    if haze{
        thick=f.aerial.x*exp(-max(0.,p.y-f.aerial.z)/max(.001,f.aerial.y))+f.aerial.w;
        if thick<=.00002{thick=0.;}
        sigma=vec3f(thick*2.6);
    }
    for(var i=0u;i<f.air_counts.x;i++){sigma+=air_density(f.air[i],p)*f.air[i].albedo.xyz;}
    if pt_most(sigma)<=0.{return;}
    pt_lamp_glow(pt_from_lamp(kept,chosen/total,p,q),p,d,weight*sigma*(exp(-thick*t)*pt_mist_open(o,d,t)/density));
}
// Even haze between the camera and `range`: shafts of sun, one point of the
// ray a sample. Its extinction and its light
// from the sky are part of the aerial perspective. Strengths and phases are
// those of inject_medium in air.wgsl.
fn pt_haze(o:vec3f,d:vec3f,range:f32,weight:vec3f){
    if f.air_counts.w==0u||sat((f.aerial.w+.5*f.aerial.x)*510.)<=.01{return;}
    let most=log(1.+min(range,f32(max(f.air_counts.z,4u))));
    let t=exp(pt_coin()*most)-1.;
    let p=o+d*t;
    let sigma=f.aerial.x*exp(-max(0.,p.y-f.aerial.z)/max(.001,f.aerial.y))+f.aerial.w;
    if sigma<=.00002{return;}
    let mu=dot(d,f.sun.xyz);
    let sun=sunlight()*cloud_shadow(p);
    if pt_most(sun)>0.{
        let phase=mix(medium_phase(mu,.72),medium_phase(mu,-.22),.18);
        let share=phase*(smoothstep(.08,.68,mu)*.52+.065)*sigma*(1.+t)*most*exp(-sigma*t);
        pt_ask(p,f.sun.xyz,PT_FAR,vec2f(0.),false,weight*sun*share);
    }
}
