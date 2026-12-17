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
