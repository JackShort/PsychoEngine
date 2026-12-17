// Public storm channel v1. Only the committed guest supplies time and seeds.
fn compactProfile() -> bool { return (oe.ids.w & 4u) != 0u; }
fn viewport() -> vec2u { return select(vec2u(384,216),vec2u(192,108),compactProfile()); }
fn effect(flag:u32) -> bool { return (u32(storm[3].x) & flag) != 0u; }
fn layers() -> u32 { return min(u32(storm[3].w),select(2u,1u,compactProfile())); }
fn cloudEnabled(i:u32) -> bool {
    return effect(1u) && i<u32(storm[2].y) && u32(storm[132u+i*6u].w)<=layers();
}
fn flashes() -> f32 {
    var peak=0.;
    if (effect(8u)) {
        // oe:repeat 8 k
        if (k<u32(storm[2].w)){peak=max(peak,storm[213u+5u*k].w);}
        // oe:end
    }
    return peak;
}
fn primaryLight() -> vec3f { return oe.direct.rgb; }
fn ambientLight() -> vec3f {
    return vec3f(.065,.097,.159)*(.24+.76*oe.direct.w)*(.44+.56*max(.0,oe.sun.y))
        +vec3f(.28,.355,.456)*oe.direct.w;
}

fn hash32(x:u32) -> u32 {
    var n=(x^(x>>16u))*0x7feb352du;
    n=(n^(n>>15u))*0x846ca68bu;
    return n^(n>>16u);
}
fn rand1(x:u32) -> f32 { return f32(hash32(x)>>8u)*(1./16777216.); }
fn rand3(x:u32) -> vec3f { return vec3f(rand1(x),rand1(x+3517u),rand1(x+7231u)); }
fn unit(angle:f32) -> vec2f { return vec2f(cos(angle),sin(angle)); }

fn voxel(g:vec3u) -> vec3f {
    return (vec3f(vec3u(g.x%64u,g.y%40u,g.x/64u+8u*(g.y/40u)))+.5)/vec3f(64,40,64);
}
fn texel(g:vec3u) -> vec2u { return g.xy+vec2u(0u,g.z*320u); }
fn packedUV(i:u32,slice:u32,xy:vec2f) -> vec2f {
    let offset=vec2f(vec2u(64u*(slice%8u),40u*(slice/8u)+i*320u));
    return (offset+xy)/vec2f(512,2560);
}
// Trilinear lookup without a custom texture format or filtering across atlas tiles.
fn volume(t:texture_2d<f32>,i:u32,uvw:vec3f) -> vec4f {
    if (any(uvw<vec3f(0.)) || any(uvw>vec3f(1.))){return vec4f(0.);}
    let q=clamp(uvw*vec3f(64,40,64),vec3f(.5),vec3f(63.5,39.5,63.5));
    let z=q.z-.5;
    let a=u32(z);
    let b=min(63u,a+1u);
    return mix(textureSampleLevel(t,linearClamp,packedUV(i,a,q.xy),0.),
               textureSampleLevel(t,linearClamp,packedUV(i,b,q.xy),0.),fract(z));
}
fn broadening(k:u32) -> f32 {
    return 1.+storm[k+3u].x*select(.63,1.3,storm[k].y==1.);
}
fn cloudSize(k:u32) -> vec3f {
    let r=2.*broadening(k);
    return storm[k+2u].xyz*vec3f(r,1,r);
}
// Footprints span twice the lateral radii. Tower morphology depends on
// the authored parcel before its crown spreads. Thin layers keep their
// earlier turbulence exactly. Taller parcels use approximately equal noise
// periods in metres, clamped to stay within the fixed voxel budget.
fn riseFactor(k:u32) -> f32 {
    let radii=storm[k+2u].xyz;
    return smoothstep(.41,.9,.5*radii.y*inverseSqrt(max(.00000001,radii.x*radii.z)));
}
fn parcelRatio(k:u32) -> vec3f {
    let size=cloudSize(k);
    return clamp(size*inverseSqrt(max(.00000001,size.x*size.z)),vec3f(.55),vec3f(1.55));
}
// Rotate the dense core away from the lattice axes in feature space.
fn rollTower(p:vec3f,w:f32) -> vec3f {
    let turn=vec4f(-.28284271,.14142136,-.84852814,.42426407);
    let q=normalize(mix(vec4f(0.,0.,0.,1.),turn,w));
    return p+2.*cross(q.xyz,cross(q.xyz,p)+q.w*p);
}
fn cloudMin(k:u32) -> vec3f {return storm[k+1u].xyz-cloudSize(k)*vec3f(.5,0,.5);}

fn turbulence(p:vec3f) -> vec4f {
    let q=fract(p);
    let z=q.z*64.;
    let i=u32(z);
    let j=(i+1u)%64u;
    let sub=q.xy*63.+.5;
    let uv0=(vec2f(vec2u(i%8u,i/8u)*64u)+sub)/512.;
    let uv1=(vec2f(vec2u(j%8u,j/8u)*64u)+sub)/512.;
    return mix(textureSampleLevel(stormNoise3D,linearClamp,uv0,0.),
               textureSampleLevel(stormNoise3D,linearClamp,uv1,0.),fract(z));
}

fn scatter(point:vec3f,ray:vec3f,step:f32) -> vec4f {
    var sigma=0.;
    var irradiance=vec3f(0.);
    let mu=dot(ray,oe.sun.xyz);
    let phase=.149+.023*inverseSqrt(max(.002,1.64-1.6*mu))/max(.002,1.64-1.6*mu);
    let beam=primaryLight()*phase;
    let soft=ambientLight();
    // oe:repeat 8 i
    if (cloudEnabled(i)) {
        let k=132u+6u*i;
        let uvw=(point-cloudMin(k))/cloudSize(k);
        if (all(uvw>=vec3f(0.)) && all(uvw<=vec3f(1.))) {
            let drift=storm[k+3u].w*storm[3].z*vec3f(.023,-.013,.017);
            let rise=riseFactor(k);
            var domain=uvw*vec3f(2.7,1.13,2.7);
            var displacement=vec3f(.096,.255,.096);
            if (rise>0.) {
                let ratio=parcelRatio(k);
                let rate=mix(vec3f(2.7,1.13,2.7),ratio*3.35,rise);
                domain=rollTower((uvw-.5)*rate,rise)+vec3f(1.35,.565,1.35);
                displacement=mix(displacement,.087/ratio,rise);
            }
            domain=domain+drift+storm[k].z/16777216.;
            let roughness=storm[k+3u].y;
            var noise=turbulence(domain);
            if (!compactProfile()) {
                let thin=turbulence(2.38*domain+(noise.yzw-.5)*.31);
                noise+=.46*(thin-.5);
            }
            let flow=roughness*(noise.zxy-.5)*displacement;
            let m=volume(stormLight3D,i,uvw+flow);
            if (m.x>0.) {
                let crust=clamp(roughness*(1.+rise*.46)*(1.84*(noise.y-.5)+1.74*(noise.x-.5)),-.6-.16*rise,.6+.16*rise);
                let density=m.x*storm[k+2u].w*(1.+crust);
                sigma+=density;
                let incident=clamp(m.y*(1.-.25*crust),0.,1.);
                let ambient=m.z*(1.-.23*crust);
                irradiance+=density*(beam*incident+soft*ambient);
            }
        }
    }
    // oe:end
    if (sigma>0.) {
        let optical=sigma*step;
        let aerial=oe_aerial_transmittance(oe.eye.xyz,point);
        let light=irradiance/sigma+vec3f(.31,.43,.82)*flashes();
        let rgb=mix(soft*1.13,light,aerial);
        return vec4f(rgb*(1.-exp(-optical)),optical);
    }
    return vec4f(0.);
}
// Parallel Beer-Lambert integration front to back. Adjacent lanes march
// successive segments of the same ray. No history to drag across cuts.
var<workgroup> segments:array<vec4f,128>;
@compute @workgroup_size(64,2,1)
fn cs_main(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_id) local:vec3u) {
    let pix=vec2u(group.x*2u+local.y,group.y);
    let lane=local.x;
    let ix=64u*local.y+lane;
    let size=viewport();
    if (group.x*2u>=size.x || group.y>=size.y){return;}
    let plan=textureLoad(stormPlan,pix,0);
    let ray=oe_ray((vec2f(pix)+.5)/vec2f(size));
    var result=vec4f(0.);
    let samples=select(64u,32u,compactProfile());
    if (lane<samples && plan.y>plan.x) {
        let jitter=.50+.12*(rand1(pix.x+pix.y*384u)-.5);
        let spans=textureLoad(stormLayers,pix,0);
        let split=spans.w>spans.z;
        let count=select(samples,samples/2u,split);
        let bounds=select(spans.xy,spans.zw,lane>=count);
        let step=(bounds.y-bounds.x)/f32(count);
        let distance=bounds.x+(f32(lane%count)+jitter)*step;
        let point=oe.eye.xyz+ray*distance;
        result=scatter(point,ray,step);
    }
    segments[ix]=result;
    workgroupBarrier();
    // oe:repeat 6 s
    let stride=1u<<s;
    if (lane%(stride*2u)==0u) {
        let nearPart=segments[ix];
        let farPart=segments[ix+stride];
        segments[ix]=vec4f(nearPart.rgb+exp(-nearPart.w)*farPart.rgb,nearPart.w+farPart.w);
    }
    workgroupBarrier();
    // oe:end
    if (lane==0u && all(pix<size)) {
        let total=segments[ix];
        let t=exp(-total.w);
        textureStore(stormRadiance,pix,vec4f(total.xyz,t));
        textureStore(stormMetrics,pix,vec4f(min(60000.,total.w),t,plan.w,plan.z));
    }
}
