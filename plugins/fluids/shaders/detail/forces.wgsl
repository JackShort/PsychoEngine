// The committed solver's local force fields, evaluated on the fine grid.
// Kinds 7 and 8 return heat and density rates. See Layer::isolated.
struct Push {force:vec3f,heat:f32,density:f32}
fn wander(x:vec3f,t:f32) -> vec3f {
    let p=x+vec3f(0.,-t,0.);
    return vec3f(noise(p+3.1),noise(p.yzx+17.7),noise(p.zxy+31.3))*2.-1.;
}
fn fieldsAt(r:u32,p:vec3f,v:vec3f,time:f32) -> Push {
    var out=Push(vec3f(0.),0.,0.);
    let b=80u*r;
    let turnQ=spec[b+2u];
    let world=spec[b+1u].xyz+turn(turnQ,p-.5*spec[b+3u].xyz);
    let moving=turn(turnQ,v);
    // oe:repeat 4 j
    let f=b+57u+4u*j;
    let head=spec[f];
    if (head.w>.5){
        let half=spec[f+1u];
        let axis=spec[f+2u];
        let vector=spec[f+3u];
        let x=world-head.xyz;
        let z=x/half.xyz;
        let r2=dot(z,z);
        if (r2<1.){
            let k=half.w*(1.-r2)/(1.+axis.w*r2);
            let kind=u32(head.w);
            let swirl=cross(axis.xyz,x);
            var effect=k*swirl;
            if (kind==1u){effect=k*(vector.xyz-moving);}
            if (kind==2u){effect=k*normalize(x+vec3f(0.,1e-6,0.));}
            if (kind==3u){effect=swirl*(k/max(.05,length(swirl)));}
            if (kind==4u){effect=k*wander(world*4.,time*2.);}
            if (kind==5u){effect=k*vector.xyz;}
            if (kind==6u){effect=-k*moving;}
            let replace=vector.w==2.;
            if (kind==7u){out.heat=select(out.heat+k,k,replace);}
            else if (kind==8u){out.density=select(out.density+k,k,replace);}
            else {out.force=select(out.force+effect,effect,replace);}
        }
    }
    // oe:end
    out.force=turn(vec4f(-turnQ.xyz,turnQ.w),out.force);
    return out;
}
// Slow correction towards the committed velocity, one vector per brick.
fn guideAt(g:Grid,x:vec3f) -> vec4f {
    let m=g.n/8u;
    let q=clamp(x/8.-.5,vec3f(0.),vec3f(m)-1.);
    let a=vec3u(q);
    let w=fract(q);
    var sum=vec4f(0.);
    // oe:repeat 8 j
    let o=vec3u(j&1u,(j>>1u)&1u,j>>2u);
    let c=min(a+o,m-1u);
    let k=select(1.-w,w,o>vec3u(0u));
    sum+=k.x*k.y*k.z*bricks[4u*(g.base+c.x+m.x*(c.y+m.y*c.z))+2u];
    // oe:end
    return sum;
}
