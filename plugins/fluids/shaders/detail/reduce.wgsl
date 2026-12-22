// Per-brick means. Lane 2 is the committed velocity minus the detailed one,
// lane 3 holds emission, mean smoke, peak contents and mean flame heat.
var<workgroup> flowSum:array<vec4f,256>;
var<workgroup> stuff:array<vec4f,256>;
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u,@builtin(local_invocation_index) lane:u32){
    let brick=id.x+32u*id.y;
    let s=siteOf(brick,l);
    var a=vec4f(0.);
    var b=vec4f(0.);
    let gas=s.g.kind==1u;
    if (s.ok){
        // oe:repeat 2 j
        let px=texelOf(s.g,s.c+vec3u(0u,0u,4u*j));
        let v=textureLoad(va,px,0);
        if (v.w<1.5 && (gas || v.w>.5) && all(v.xyz<vec3f(9000.))){a+=vec4f(v.xyz,1.);}
        if (gas){
            let q=textureLoad(sa,px,0);
            let heat=saturate(q.y);
            let fire=heat*heat*heat*saturate(q.x*1.5+q.w);
            b=vec4f(b.x+fire,b.y+q.x,max(b.z,max(q.x,max(q.y,q.w))),b.w+heat);
        }
        // oe:end
    }
    flowSum[lane]=a;
    stuff[lane]=b;
    workgroupBarrier();
    // oe:repeat 8 t
    let stride=1u<<t;
    if (lane%(2u*stride)==0u){
        flowSum[lane]+=flowSum[lane+stride];
        let n=stuff[lane];
        let f=stuff[lane+stride];
        stuff[lane]=vec4f(n.xy+f.xy,max(n.z,f.z),n.w+f.w);
    }
    workgroupBarrier();
    // oe:end
    if (lane!=0u || !s.ok){return;}
    let g=s.g;
    let u=(vec3f(s.c)+4.)/vec3f(g.n);
    let coarse=coarseAt(g.r,u);
    let total=flowSum[0];
    var guide=vec4f(0.);
    if (total.w>0.){
        guide=vec4f(coarse.v-total.xyz/total.w,0.);
        if (gas){
            let mean=stuff[0].y/512.;
            guide.w=clamp((coarse.d-mean)/max(.05,max(mean,coarse.d)),-1.,1.);
        }else{
            guide.y=0.;
            if (coarse.d<.002){guide=vec4f(0.);}
            // A depth layer only knows the flow below its own surface. Jets
            // and splashes above it stay free.
            if (spec[80u*g.r+3u].w<3.5 && u.y*spec[80u*g.r+3u].y>coarse.bed+1.3*coarse.d+4.*g.d.y){guide=vec4f(0.);}
        }
    }
    bricks[4u*brick+2u]=clamp(guide,vec4f(-20.),vec4f(20.));
    bricks[4u*brick+3u]=stuff[0]*vec4f(1./512.,1./512.,1.,1./512.);
}
