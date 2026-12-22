// Subtract the pressure gradient. Liquid keeps staggered faces and clears
// its accumulators for the next splat. Gas averages both faces of a cell.
fn wide(m:u32,axis:u32) -> f32 {return f32((m>>(8u*axis))&255u)*(1./255.);}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u){
    let w=id.x+32u*id.y;
    let s=siteOf(w/2u,l+vec3u(0u,0u,4u*(w&1u)));
    if (!s.ok){return;}
    let g=s.g;
    let gas=g.kind==1u;
    if (gas && oe_params.x==0u){return;}
    let i=cellIndex(g,s.c);
    let c=vec3i(s.c);
    let px=texelOf(g,s.c);
    let own=mask[i];
    let kind=(own>>24u)&3u;
    let p=select(0.,press[i],kind==1u);
    var v=vec3f(0.);
    var q=vec4f(0.);
    if (gas){
        let raw=textureLoad(vc,px,0);
        v=raw.xyz;
        q=textureLoad(sc,px,0);
    }
    // oe:repeat 3 k
    let e=vec3i(i32(k==0u),i32(k==1u),i32(k==2u));
    let a0=wide(own,k);
    var p0=0.;
    var near=0u;
    if (c[k]>0){
        let j=cellIndex(g,vec3u(c-e));
        near=(mask[j]>>24u)&3u;
        p0=select(0.,press[j],near==1u);
    }
    if (gas){
        var a1=select(0.,1.,((g.open>>(2u*k+1u))&1u)!=0u);
        var p1=0.;
        if (c[k]+1<i32(g.n[k])){
            let j=cellIndex(g,vec3u(c+e));
            a1=wide(mask[j],k);
            p1=select(0.,press[j],((mask[j]>>24u)&3u)==1u);
        }
        if (kind==1u){
            v[k]-=.5*(a0*(p-p0)+a1*(p1-p))/g.d[k];
            // No flow through a closed wall touching this cell.
            if (a0<.01 && c[k]==0){v[k]=max(v[k],0.);}
            if (a1<.01 && c[k]+1==i32(g.n[k])){v[k]=min(v[k],0.);}
        }
    }else{
        var u=bitcast<f32>(atomicLoad(&cells[7u*i+2u*k]));
        if (kind==1u || near==1u){u-=(p-p0)/g.d[k];}
        if (a0<.01){
            u=0.;
            if (c[k]>0){u=solidAt(g.r,(vec3f(c)+.5-.5*vec3f(e))*g.d).v[k];}
        }
        // Faces without liquid carry a sentinel that particles skip.
        v[k]=select(9999.,u,kind==1u || near==1u || a0<.01);
        atomicStore(&cells[7u*i+2u*k],0u);
        atomicStore(&cells[7u*i+2u*k+1u],0u);
    }
    // oe:end
    if (!gas){atomicStore(&cells[7u*i+6u],0u);}
    let top=2.*spec[80u*g.r+16u].w;
    v=select(clamp(v,vec3f(-top),vec3f(top)),v,v==vec3f(9999.));
    textureStore(va,px,vec4f(v,f32(kind)));
    if (gas){textureStore(sa,px,q);}
}
