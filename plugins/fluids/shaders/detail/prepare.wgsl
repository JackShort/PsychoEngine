// Classify cells and face openings. For liquid also turn the accumulated
// momentum into velocities, then add gravity, fields and cohesion.
fn bedAt(g:Grid,p:vec3f) -> f32 {
    if (spec[80u*g.r+16u].z<.5){return -1e3;}
    let q=clamp(p.xz/spec[80u*g.r+3u].xz,vec2f(0.),vec2f(1.))*31.;
    let a=min(vec2u(q),vec2u(30u));
    let f=q-vec2f(a);
    let i=1024u*g.r+a.x+32u*a.y;
    return mix(mix(ground[i],ground[i+1u],f.x),mix(ground[i+32u],ground[i+33u],f.x),f.y);
}
fn gapAt(g:Grid,x:vec3f) -> f32 {
    let p=x*g.d;
    var d=solidAt(g.r,p).d;
    if (g.kind==2u){d=min(d,p.y-bedAt(g,p));}
    return d;
}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u){
    let w=id.x+32u*id.y;
    let s=siteOf(w/2u,l+vec3u(0u,0u,4u*(w&1u)));
    if (!s.ok){return;}
    let g=s.g;
    let gas=g.kind==1u;
    if (gas && oe_params.x!=0u){return;}
    let i=cellIndex(g,s.c);
    let x=vec3f(s.c)+.5;
    let blocked=gapAt(g,x)<0.;
    var word=0u;
    // oe:repeat 3 k
    let e=vec3f(f32(k==0u),f32(k==1u),f32(k==2u));
    var open=1.;
    if (s.c[k]==0u){open=select(0.,1.,((g.open>>(2u*k))&1u)!=0u);}
    else{
        open=clamp(.5+gapAt(g,x-.5*e)/g.d[k],0.,1.);
        if (blocked || gapAt(g,x-e)<0.){open=0.;}
    }
    word|=u32(open*255.+.5)<<(8u*k);
    // oe:end
    if (gas){
        mask[i]=word|(select(1u,2u,blocked)<<24u);
        return;
    }
    let tag=atomicLoad(&cells[7u*i+6u]);
    let count=f32(tag>>16u);
    mask[i]=word|(select(select(0u,1u,count>0.),2u,blocked)<<24u);
    let b=80u*g.r;
    let state=ctl[96u*g.r];
    let dt=.5*state.z;
    let px=texelOf(g,s.c);
    let p=x*g.d;
    var old=vec3f(0.);
    var valid=vec3f(0.);
    // oe:repeat 3 k
    let weight=f32(atomicLoad(&cells[7u*i+2u*k+1u]))*(1./65536.);
    if (weight>.002){
        old[k]=f32(bitcast<i32>(atomicLoad(&cells[7u*i+2u*k])))*(1./65536.)/weight;
        valid[k]=1.;
    }
    // oe:end
    let foam=f32(tag&65535u)/(255.*max(1.,count));
    textureStore(vb,px,vec4f(old,count));
    textureStore(sb,px,vec4f(foam,count,length(old),0.));
    let push=fieldsAt(g.r,p,old,ctl[96u*g.r+4u].z);
    let wind=spec[b+7u];
    var force=spec[b+6u].xyz+push.force;
    if (wind.w>.5){force+=.2*(wind.xyz-old);}
    let guide=guideAt(g,x);
    let pull=(1.-exp(-spec[b+6u].w*dt))*smoothstep(.0,.3,length(old));
    var fresh=(old+dt*force+pull*guide.xyz)/(1.+dt*spec[b+15u].w);
    // oe:repeat 3 k
    atomicStore(&cells[7u*i+2u*k],bitcast<u32>(select(0.,fresh[k],valid[k]>0.)));
    atomicStore(&cells[7u*i+2u*k+1u],bitcast<u32>(select(1e9,fresh[k],valid[k]>0.)));
    // oe:end
}
