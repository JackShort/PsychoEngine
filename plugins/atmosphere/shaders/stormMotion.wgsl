// Fixed slots and committed trajectories keep cuts, seeking and additional
// offline samples independent of display rate. A sprite is three vec4f:
// centre/type, tangent/half-width, half-length/opacity/lifetime phase/jitter.
fn writeSprite(slot:u32,p:vec3f,kind:u32,axis:vec3f,r:f32,h:f32,a:f32,u:f32,j:f32) {
    let b=slot*3u;
    stormSprites[b]=vec4f(p,f32(kind));
    stormSprites[b+1u]=vec4f(axis,r);
    stormSprites[b+2u]=vec4f(h,clamp(a,0.,1.),u,j);
}
fn wrapToCamera(p:vec3f,span:vec3f) -> vec3f {
    return oe.eye.xyz+span*(fract((p-oe.eye.xyz)/span+.5)-.5);
}
// Advect each cohort using committed integrals. A moving front follows its
// current shape for intensity, but samples its centre at birth for travel.
// Sorted table indices may change. The guest keys elapsed travel by region ID.
fn integratedFall(anchor:vec3f,offset:u32,kind:u32) -> vec4f {
    var d=stormTravel[offset+kind];
    var flow=vec3f(0.);
    var response=storm[24][kind];
    // oe:repeat 8 i
    if(i<u32(storm[2].x)){
        let k=25u+i*13u;
        let j=16u*(i+1u)+offset;
        let fixed=storm[k+1u].xyz+(anchor-stormTravel[j+3u].xyz);
        let a=inward(k,fixed);
        if(a>0.){
            let own=storm[k+12u].w>.5;
            if((u32(storm[k].z)&7684u)!=0u || own){
                d=mix(d,stormTravel[j+kind],a);
            }
            if(own){response=mix(response,storm[k+12u][kind],a);}
            let travel=stormTravel[j+4u].xy;
            if(any(travel!=vec2f(0.))){
                flow+=a*radialField(k,fixed,vec4f(0.,travel,storm[k+6u].w));
            }
        }
    }
    // oe:end
    return d+vec4f(flow*response,0.);
}
fn fall(slot:u32,seed:u32,t:f32) {
    let kind=slot%3u;
    let a=rand3(seed);
    let noise=rand3(seed+17u);
    // Eighteen lanes cover three species, three birth times and two
    // quality parities. Compact retains one complete set (even slots).
    // Each lane samples two 7^3 volumes. Only the last far cells can be
    // empty at the static slot budget. The whole lattice shifts on birth.
    let pair=slot/18u;
    let pitch=select(42.,24.,pair<343u);
    let span=vec3f(pitch,pitch*.77,pitch);
    // Three staggered generations overlap. The two cubic fades complement
    // one another, so a new seed never appears at nonzero opacity.
    let cohort=(slot/3u)%3u;
    let offset=1u+5u*cohort;
    let clock=(u32(stormTravel[0].y)+15u*cohort)%45u;
    let life=f32(clock)/15.;
    let envelope=smoothstep(0.,1.,life)*(1.-smoothstep(2.,3.,life));
    if(envelope<=0.){return;}
    let generation=hash32(u32(stormTravel[offset+3u].w));
    let index=pair%343u;
    let grid=vec3u(index%7u,(index/7u)%7u,index/49u);
    let lane=slot%18u+18u*(pair/343u);
    let rotation=rand3(hash32(lane+u32(storm[1].w)*37u)+generation);
    let jitter=rand3(seed+generation+932u);
    let base=fract((vec3f(grid)+jitter)/7.+rotation)*span;
    let anchor=wrapToCamera(base,span);
    let motion=integratedFall(anchor,offset,kind);
    var position=base+motion.xyz-vec3f(0.,motion.w*(.88+.24*a.z),0.);
    if (kind==1u) {
        let flutter=unit(3.42*t+noise.x*6.28);
        position+=vec3f(flutter.x,.47*flutter.y,flutter.y)*(.16+.16*noise.z);
    }
    let p=wrapToCamera(position,span);
    let cell=fieldAt(p);
    let amount=cell.precip[kind];
    if (amount<=noise.y || amount<=0.) { return; }
    if (surfaceAt(p).w>.5) {
        atomicAdd(&stormStats[6u+kind],1u);
        return;
    }
    let distance=length(p-oe.eye.xyz);
    let fade=smoothstep(.2,1.9,distance)*(1.-smoothstep(pitch*.39,pitch*.54,distance));
    let edge=abs((p-oe.eye.xyz)/span);
    let boundary=1.-smoothstep(.405,.499,max(edge.x,max(edge.y,edge.z)));
    let gain=select(1.,1.28,compactProfile())*fade*boundary*1.45;
    if (gain<.001) { return; }
    let speed=cell.speed[kind]*(.88+.24*a.z);
    let flow=cell.wind*cell.response[kind]-vec3f(0,speed,0);
    let radius=.5*cell.sizes[kind]*(.66+.6*a.y);
    let phase=fract(4.*noise.z+t*.96);
    var lengthwise=radius;
    var alpha=.86;
    var tangent=vec3f(0.);
    if (kind==0u) {
        tangent=flow;
        lengthwise=max(radius,.014*length(flow));
        alpha=.41;
    } else if (kind==1u) {
        lengthwise*=.56+.41*abs(cos(6.283*phase));
    } else {
        lengthwise=max(radius,.002*length(flow));
        tangent=flow;
    }
    // Limit peak opacity before fading. Clamping after the crossfade
    // overweights half-faded snow and produces a 4 Hz brightness pulse.
    let opacity=envelope*min(1.,gain*alpha);
    writeSprite(slot,p,kind,tangent,radius,lengthwise,opacity,phase,noise.z);
    atomicAdd(&stormStats[kind],1u);
}
fn impact(slot:u32,t:f32) {
    let idx=slot-12288u;
    let i=idx/256u;
    if (i>=u32(storm[2].z)){return;}
    let k=180u+4u*i;
    let kind=(idx%256u)%3u;
    let seed=hash32((idx%256u)^hash32(u32(storm[k].w))^u32(storm[1].w));
    let cycle=t*select(2.95,3.98,kind==0u)+rand1(seed);
    let phase=fract(cycle);
    let rng=seed+hash32(u32(floor(cycle)));
    let a=rand3(rng);
    let q=storm[k+2u];
    let radii=storm[k+1u].xyz;
    var local=(a.xy-.5)*2.*radii.xz;
    if (idx%256u>=96u && any(radii.xz>vec2f(12.))) {
        // The near stratum wraps in receiver space, so drops already within
        // reach do not slide across a large receiver when the camera moves.
        let eye=localPoint(q,oe.eye.xyz-storm[k].xyz).xz;
        let halfSpan=min(vec2f(12.),radii.xz);
        let anchor=clamp(eye,halfSpan-radii.xz,radii.xz-halfSpan);
        let extent=2.*halfSpan;
        local=anchor+extent*(fract(a.xy-anchor/extent)-.5);
    }
    var p=storm[k].xyz+rotateBy(q,vec3f(local.x,0.,local.y));
    let cell=fieldAt(p);
    if (cell.precip[kind]*cell.sizes.w<=a.z) {return;}
    if (surfaceAt(p).w>.5) {
        atomicAdd(&stormStats[20u+i],1u);
        return;
    }
    atomicAdd(&stormStats[3u+kind],1u);
    atomicAdd(&stormStats[12u+i],1u);
    let n=rotateBy(q,vec3f(0,1,0));
    let clip=oe.clip*vec4f(p,1.);
    if (clip.w<=0.){return;}
    let uv=oe_uv(clip);
    if (any(uv<vec2f(0.)) || any(uv>=vec2f(1.))){return;}
    let px=vec2u(uv*oe.screen.xy);
    let depth=textureLoad(zbuffer,px,0);
    let range=textureLoad(background,px,0).w;
    if (depth<=0. || range<=0.) {return;}
    // Fit only visible terrain to an authored receiver, rejecting occluders
    // outside its bounds and never projecting through an occupied shelter.
    let hit=oe.eye.xyz+oe_ray((vec2f(px)+.5)*oe.screen.zw)*range;
    let coord=localPoint(q,hit-storm[k].xyz);
    if (any(abs(coord)>radii) || surfaceAt(hit).w>.5){return;}
    if (radii.y>.5){p=hit;}
    atomicAdd(&stormStats[28u+kind],1u);
    let scatter=rand3(rng+313u);
    let splash=cell.speed.w;
    let size=cell.sizes[kind];
    let speed=cell.speed[kind];
    let lateral=rotateBy(q,vec3f(scatter.x-.5,0.,scatter.y-.5))*phase*size*splash;
    let gain=sqrt(max(.001,speed*.125));
    let h=4.*phase*(1.-phase)*splash*gain;
    let alpha=(1.-phase)*(.3+.7*splash);
    if (kind==0u && splash>0. && scatter.z<.63) {
        let r=size*(1.+phase*4.75*splash)*gain;
        writeSprite(slot,p+n*.018,3u,n,r,r,alpha*.76,phase,scatter.y);
    } else {
        let height=select(select(.064,.029,kind==1u),.21,kind==2u);
        let pos=p+n*(.015+h*height)+lateral*4.;
        let r=size*select(.43,1.3,kind==1u);
        let tangent=select(vec3f(0.),n,kind==0u);
        let halfHeight=r*select(1.,2.8,kind==0u);
        writeSprite(slot,pos,4u+kind,tangent,r,halfHeight,alpha,phase,scatter.y);
    }
}
fn advect(slot:u32,t:f32) {
    let idx=slot-14336u;
    let i=idx/256u;
    if (i>=u32(storm[2].x)){return;}
    let k=25u+13u*i;
    let field=storm[k+6u];
    let speed=length(field.yz);
    if (speed<.02){return;}
    let axis=storm[k+7u].xyz;
    let side=normalize(cross(axis,select(vec3f(0,1,0),vec3f(1,0,0),abs(axis.y)>.9)));
    let front=cross(axis,side);
    let seed=hash32((idx%256u)^u32(storm[k+2u].w));
    let a=rand3(seed);
    let b=rand3(seed+977u);
    let radius=field.w;
    let span=dot(abs(localPoint(storm[k+3u],axis)),storm[k+2u].xyz);
    let h=16u*(i+1u);
    let life=fract(stormTravel[h].z+a.x);
    let u=clamp(.07+.67*a.y+.22*stormTravel[h].w*(life-.5),.03,.92);
    let r=radius*u;
    let band=min(5u,u32(6.*a.y));
    let phase=stormTravel[h+5u+5u*(band/2u)][2u+(band&1u)];
    let theta=6.2831853*(a.z+phase);
    let xz=unit(theta);
    let pos=storm[k+1u].xyz+(xz.x*side+xz.y*front)*r+axis*span*(life*2.-1.);
    let fade=inward(k,pos)*smoothstep(0.,.13,life)*(1.-smoothstep(.68,1.,life));
    let alpha=fade*smoothstep(0.,15.,speed);
    if (alpha<.001 || surfaceAt(pos).w>.5){return;}
    let debris=b.z<.26;
    let scale=radius*(.032+.095*b.x);
    let size=select(vec2f(scale,.68*scale),vec2f(.031,.079),debris);
    let spin=fract(t*(.21+.22*b.z)+a.z);
    writeSprite(slot,pos,select(7u,8u,debris),vec3f(0.),size.x,size.y,
                alpha*select(.46,.97,debris),spin,b.x);
    atomicAdd(&stormStats[9],1u);
}
fn knot(node:u32,seed:u32) -> vec3f {
    let fraction=f32(node)/64.;
    let broad=.113*unit(6.28*rand1(seed)+4.8*fraction)+.059*unit(17.*fraction);
    let jitter=(rand3(node+seed).xy-.5)*.052;
    let v=(broad+jitter)*smoothstep(0.,.16,fraction);
    return vec3f(v.x,fraction,v.y);
}
fn discharge(slot:u32) {
    let idx=slot-16384u;
    let i=idx/128u;
    if (i>=u32(storm[2].w)){return;}
    let k=212u+5u*i;
    let charge=storm[k+1u];
    if (charge.w<=.0001){return;}
    let m=idx%128u;
    let seed=u32(storm[k+3u].x);
    var near=knot(m,seed);
    var far=knot(m+1u,seed);
    var gain=1.;
    if (m>=64u) {
        let branch=(m-64u)/8u;
        let n=m%8u;
        let joint=knot(61u-6u*branch,seed);
        // Same identifier returned by branch({id,index}) in the CPU guest.
        let branchId=max(1u,hash32(u32(storm[k+4u].x)^branch)&16777215u);
        let direction=unit(2.4*f32(branch)+rand1(branchId)*6.283);
        let stride=vec3f(direction.x,-.93,direction.y)*.023;
        let a=rand3(branchId+n)-.5;
        let b=rand3(branchId+n+1u)-.5;
        near=joint+stride*f32(n)+select(a*.021,vec3f(0.),n==0u);
        far=joint+stride*f32(n+1u)+b*.021;
        gain=.76-.064*f32(n);
    }
    let center=storm[k].xyz+charge.z*(near+far)*.5;
    let axis=(far-near)*charge.z;
    let thickness=max(.023,charge.z*.0042)*gain;
    writeSprite(slot,center,9u,axis,thickness,1.1*.5*length(axis)+.22*thickness,
                charge.w*gain,0.,gain);
    if (m==0u){atomicAdd(&stormStats[10],1u);}
}
@compute @workgroup_size(64,1,1)
fn cs_main(@builtin(global_invocation_id) gid:vec3u) {
    let slot=gid.x;
    stormSprites[3u*slot]=vec4f(0.);
    stormSprites[3u*slot+1u]=vec4f(0.);
    stormSprites[3u*slot+2u]=vec4f(0.);
    let t=storm[3].z;
    if (slot<16384u && compactProfile() && (slot&1u)!=0u){return;}
    if (slot<12288u) {
        if (effect(2u)){fall(slot,hash32(slot+u32(storm[1].w)*17u),t);}
    } else if (slot<14336u) {
        if (effect(32u)){impact(slot,t);}
    } else if (slot<16384u) {
        if (effect(16u)){advect(slot,t);}
    } else if (effect(8u)) {
        discharge(slot);
    }
}
