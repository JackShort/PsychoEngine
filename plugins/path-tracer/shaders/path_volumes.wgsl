// Smoke and fire that plugins hold, for the path tracer. path_tracer/volumes.rs
// puts the plugins' own WGSL in front and writes the three functions that ask
// them: pt_plume_count, pt_plume_next and pt_plume_at. See docs/path-tracer.md
// for what a plugin gives.
//
// Every volume is a process of its own: the first of several independent free
// flights is the free flight of their sum, and what crosses all of them is the
// product. Meetings are drawn at the rate of a bound and kept in proportion to
// the density there (Woodcock et al. 1965; Novak et al. 2014).

// A stretch of a ray where a volume takes at most `most` of the light a metre.
// Something in it glows if `step` is above 0: then its glow and what it absorbs
// are read every `step` metres. Where nothing is left, `end` is not past `start`.
struct TracedSpan{start:f32,end:f32,most:f32,step:f32}
// `extinction` a metre, the share of it that scatters, what each colour loses
// besides, and light given off a metre. The bound of the stretch must hold for
// the first and the third together.
struct TracedPoint{extinction:f32,albedo:vec3f,absorption:vec3f,glow:vec3f}

const PT_PLUMES:u32=8u;
struct PathPlume{t:f32,albedo:vec3f,kept:vec3f,glow:vec3f,found:bool} // kept: what each colour has left on the way
fn pt_plumes_kept()->u32{return min(pt_plume_count(),PT_PLUMES);}
// The next meeting of a ray with volume `k` past the start of `span`, which
// moves on to the stretch it lies in. PT_FAR if there is none before `range`.
fn pt_plume_step(k:u32,o:vec3f,d:vec3f,range:f32,span:ptr<function,TracedSpan>)->f32{
    var s=*span;
    for(var i=0u;i<4096u;i++){
        let t=pt_plume_meet(s.start,s);
        if t<s.end{s.start=t;*span=s;return t;}
        let past=s.end;
        s=pt_plume_next(k,o,d,past,range);
        if s.end<=max(s.start,past){break;}
    }
    return PT_FAR;
}
fn pt_plume_meet(start:f32,s:TracedSpan)->f32{
    if s.most<=0.{return PT_FAR;}
    let t=start-log(max(1.-pt_coin(),1e-9))/s.most;
    return select(PT_FAR,t,t<s.end);
}
// One volume on the way of a ray. A stretch with a step is cut into equal parts,
// and each is read at one place of its own by chance. That gives its glow, and
// what it absorbs all along. The meetings, which also find what scatters, only
// make up for the difference between the reading and the volume, so the mean
// is right and a flame has hardly any noise (residual ratio tracking, Novak et
// al. 2014).
const PT_READS:f32=64.;
struct PathWalk{
    span:TracedSpan,
    meet:f32,           // the next meeting
    read:f32,           // where the part shines from
    begin:f32,end:f32,  // of the part
    part:f32,parts:f32,
    absorption:vec3f,glow:vec3f, // of the part, a metre
}
fn pt_walk_next(walk:PathWalk)->f32{return min(walk.meet,min(walk.read,walk.end));}
// Goes on to the next part, or the next stretch. `end` is PT_FAR after the last.
// `fine` is 1 for parts of the length asked for, and less for longer ones.
fn pt_walk_on(k:u32,o:vec3f,d:vec3f,range:f32,straight:bool,fine:f32,old:PathWalk)->PathWalk{
    var walk=old;
    walk.read=PT_FAR;walk.absorption=vec3f(0.);walk.glow=vec3f(0.);
    if walk.part>=walk.parts{
        let past=walk.span.end;
        var s=pt_plume_next(k,o,d,past,range);
        s.end=min(s.end,range);
        walk.meet=PT_FAR;walk.end=PT_FAR;
        if s.end<=max(s.start,past){return walk;}
        walk.span=s;
        walk.meet=pt_plume_meet(s.start,s);
        walk.part=0.;walk.parts=1.;
        if s.step>0.{walk.parts=clamp(ceil(fine*(s.end-s.start)/s.step),1.,PT_READS);}
    }
    walk.begin=mix(walk.span.start,walk.span.end,walk.part/walk.parts);
    walk.part+=1.;
    walk.end=mix(walk.span.start,walk.span.end,walk.part/walk.parts);
    if walk.span.step>0.{
        walk.read=min(mix(walk.begin,walk.end,pt_coin()),walk.end);
        let at=pt_plume_at(k,o+d*walk.read,straight);
        walk.absorption=at.absorption;
        walk.glow=at.glow*(walk.end-walk.begin);
    }
    return walk;
}
// How far a ray gets before a volume scatters it, and what light it passed on
// the way. `haze` is how far the ray came so far if the air between it and the
// camera is to be counted, else negative.
fn pt_plumes(o:vec3f,d:vec3f,least:f32,range:f32,straight:bool,haze:f32)->PathPlume{
    var out=PathPlume(range,vec3f(1.),vec3f(1.),vec3f(0.),false);
    let count=pt_plumes_kept();
    if count==0u{return out;}
    // What the picture shows itself is worth more readings than its light.
    let fine=select(.2,1.,haze>=0.);
    var walks:array<PathWalk,PT_PLUMES>;
    for(var k=0u;k<count;k++){
        walks[k]=pt_walk_on(k,o,d,range,straight,fine,PathWalk(TracedSpan(least,least,0.,0.),PT_FAR,PT_FAR,least,least,0.,0.,vec3f(0.),vec3f(0.)));
    }
    var last=least;
    for(var i=0u;i<16384u;i++){
        var k=0u;var t=PT_FAR;var absorbs=vec3f(0.);
        for(var j=0u;j<count;j++){
            let next=pt_walk_next(walks[j]);
            if next<t{k=j;t=next;}
        }
        if t>=PT_FAR{break;}
        for(var j=0u;j<count;j++){
            absorbs+=walks[j].absorption*max(0.,t-max(last,walks[j].begin));
        }
        out.kept*=exp(-absorbs);
        last=t;
        let walk=walks[k];
        if t==walk.read{
            var glow=out.kept*walk.glow;
            if haze>=0.{glow*=aerial_perspective(f.eye.xyz,o+d*t,haze+t).through;}
            out.glow+=glow;
            walks[k].read=PT_FAR;
        }else if t==walk.meet{
            let at=pt_plume_at(k,o+d*t,straight);
            let scatters=at.extinction/walk.span.most;
            if pt_coin()<scatters{
                out.t=t;out.albedo=at.albedo;out.found=true;
                return out;
            }
            out.kept*=max(vec3f(0.),1.-scatters-(at.absorption-walk.absorption)/walk.span.most)/max(1.-scatters,1e-6);
            walks[k].meet=pt_plume_meet(t,walk.span);
        }else{
            walks[k]=pt_walk_on(k,o,d,range,straight,fine,walk);
        }
    }
    return out;
}
// The share of light that crosses every volume from `o` to o + range d.
fn pt_plumes_open(o:vec3f,d:vec3f,range:f32)->vec3f{
    var left=vec3f(1.);
    let count=pt_plumes_kept();
    for(var k=0u;k<count;k++){
        var s=TracedSpan(0.,0.,0.,0.);
        for(var i=0u;i<8192u;i++){
            let t=pt_plume_step(k,o,d,range,&s);
            if t>=range{break;}
            let at=pt_plume_at(k,o+d*t,false);
            left*=max(vec3f(0.),1.-(at.extinction+at.absorption)/s.most);
            if pt_most(left)<.02{
                if pt_coin()<.5{return vec3f(0.);}
                left*=2.;
            }
        }
    }
    return left;
}
// Whether light met along this ray may come from the fire itself. A plugin
// whose fire also lights the scene with a lamp leaves it out after a matte
// bounce, where that lamp stands for it.
const PT_SHARP=100.;
fn pt_plumes_straight(direct:bool,density:f32)->bool{return direct||density<=0.||density>PT_SHARP;}
// Sun and one lamp for smoke at `p` on a ray along `d`.
fn pt_plume_lit(p:vec3f,d:vec3f,weight:vec3f){
    let sun=sunlight()*cloud_shadow(p);
    pt_ask(p,f.sun.xyz,PT_FAR,vec2f(0.),false,weight*sun*pt_phase(dot(d,f.sun.xyz)));
    let lamp=pt_ask_lamp(p);
    pt_ask(p,lamp.wi,lamp.dist,vec2f(0.),true,weight*lamp.e*pt_phase(dot(d,lamp.wi)));
}
