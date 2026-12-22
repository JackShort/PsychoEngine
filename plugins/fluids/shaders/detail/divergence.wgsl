// Net outflow of every fluid cell. Gas averages cell velocities to faces,
// liquid reads its staggered faces. Moving solids push through closed parts.
fn maskAt(g:Grid,c:vec3i) -> u32 {return mask[cellIndex(g,vec3u(c))];}
fn wallSpeed(g:Grid,face:vec3f,axis:u32) -> f32 {return solidAt(g.r,face*g.d).v[axis];}
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(workgroup_id) id:vec3u,@builtin(local_invocation_id) l:vec3u){
    let w=id.x+32u*id.y;
    let s=siteOf(w/2u,l+vec3u(0u,0u,4u*(w&1u)));
    if (!s.ok){return;}
    let g=s.g;
    let gas=g.kind==1u;
    let state=ctl[96u*g.r];
    if (gas && oe_params.x!=0u){return;}
    let i=cellIndex(g,s.c);
    let c=vec3i(s.c);
    if (state.y>.5){rhs[i]=0.;press[i]=0.;return;}
    let own=mask[i];
    if (kindOf(own)!=1u){rhs[i]=0.;press[i]=0.;return;}
    var flux=0.;
    let px=texelOf(g,s.c);
    var here=vec4f(0.);
    if (gas){here=textureLoad(vc,px,0);}
    // oe:repeat 3 k
    let e=vec3i(i32(k==0u),i32(k==1u),i32(k==2u));
    let first=c[k]==0;
    let final0=c[k]+1==i32(g.n[k]);
    let a0=openLow(g,own,c,k);
    var u0=here[k];
    var u1=here[k];
    var a1=select(0.,1.,((g.open>>(2u*k+1u))&1u)!=0u);
    if (!gas){
        u0=bitcast<f32>(atomicLoad(&cells[7u*i+2u*k]));
        u1=u0;
    }
    if (!first && gas){u0=.5*(u0+textureLoad(vc,texelOf(g,vec3u(c-e)),0)[k]);}
    if (!final0){
        let j=cellIndex(g,vec3u(c+e));
        a1=openLow(g,mask[j],c+e,k);
        if (gas){u1=.5*(u1+textureLoad(vc,texelOf(g,vec3u(c+e)),0)[k]);}
        else {u1=bitcast<f32>(atomicLoad(&cells[7u*j+2u*k]));}
    }
    var wall0=0.;
    var wall1=0.;
    if (a0<.999 && !first){wall0=wallSpeed(g,vec3f(c)+.5-.5*vec3f(e),k);}
    if (a1<.999 && !final0){wall1=wallSpeed(g,vec3f(c)+.5+.5*vec3f(e),k);}
    flux+=(mix(wall1,u1,a1)-mix(wall0,u0,a0))/g.d[k];
    // oe:end
    var source=0.;
    if (gas){source=here.w;}
    else{
        // Particles crowd or thin out over time. A bounded source term
        // spreads them back to eight a cell without a visible impulse.
        var sum=2.*f32(atomicLoad(&cells[7u*i+6u])>>16u);
        let mine=.5*sum;
        // oe:repeat 6 j
        let o=vec3i(select(0,i32(j&1u)*2-1,j<2u),select(0,i32(j&1u)*2-1,(j>>1u)==1u),select(0,i32(j&1u)*2-1,(j>>1u)==2u));
        var count=mine;
        if (holds(g,c+o)){
            let k=cellIndex(g,vec3u(c+o));
            if (kindOf(mask[k])!=2u){count=f32(atomicLoad(&cells[7u*k+6u])>>16u);}
        }
        sum+=count;
        // oe:end
        let crowd=sum/64.-1.;
        source=clamp(crowd*.18/max(.004,.5*state.z),-2.,14.);
        if (crowd<0. && sum<44.){source=0.;}
    }
    rhs[i]=flux-source;
}
