// Resolve light per exposed liquid hit or per volume centroid. Using
// instances keeps the eight scene lights shared across both regions,
// including pixels that see both a jet and the more distant reservoir.
struct LightVertex {
    @builtin(position) clip:vec4f,
    @location(0) @interpolate(flat) index:u32
}
@vertex fn vs_main(@builtin(vertex_index) i:u32,@builtin(instance_index) index:u32) -> LightVertex {
    let layer=index>>1u;
    let b=848u*layer;
    let hidden=!enabled(b) || ((index&1u)!=0u && flow[b].y<3.);
    let q=vec4f(array(vec2f(-1,-1),vec2f(3,-1),vec2f(-1,3))[i],0.,1.);
    return LightVertex(select(q,vec4f(2.,2.,1.,1.),hidden),index);
}
@fragment fn fs_main(v:LightVertex) -> OESurface {
    let layer=v.index>>1u;
    let b=848u*layer;
    let uv=v.clip.xy*oe.screen.zw;
    let stop=min(60000.,textureLoad(scene,vec2i(v.clip.xy),0).w);
    let cell=gatherFlow(layer,uv,stop);
    if (cell.total==0. || cell.rgba.a<.0003) {discard;}
    let gas=flow[b].y<3.;
    let hit=select(cell.nearSum,cell.farSum,(v.index&1u)!=0u);
    if ((gas && cell.scatter.w<.0003) || (!gas && hit.x<.00001)) {discard;}
    let other=gatherFlow(layer^1u,uv,stop);
    let behind=other.front<cell.front || (other.front==cell.front && layer==1u);
    let cover=select(1.,1.-other.rgba.a,behind);
    if (cover<.0003) {discard;}
    let ray=oe_ray(uv);
    let tint=flow[b+5u];
    let gloss=flow[b+7u];
    let absorb=flow[b+6u];
    let size=flow[b+2u].xyz;
    var distance=hit.x/max(hit.y,.000000001);
    var weight=hit.x/cell.total;
    if (gas) {
        distance=clamp(cell.scatter.y/cell.scatter.w,.001,max(.001,stop));
        weight=cell.scatter.w/cell.total;
    }
    let point=oe.eye.xyz+ray*distance;
    let origin=localPoint(b,point);
    var n=-ray;
    var diffuse=vec3f();
    var mirror=0.;
    if (!gas) {
        let m=atlas(lit,layer,origin/size);
        n=interfaceNormal(layer,ray,point,m);
        let mu=saturate(-dot(n,ray));
        let f0=(gloss.x-1.)/(gloss.x+1.);
        let f=f0*f0+(1.-f0*f0)*pow(1.-mu,5.);
        let rim=max(0.,.14*(1.-gloss.y)-f);
        let glitter=m.z*.029*select(0.,1.,flow[b].y>=4.);
        let blend=clamp(f+rim+glitter,0.,.91);
        let opacity=exp(-(hit.z/hit.x)*(absorb.xyz+.48*tint.w));
        let foam=.89*saturate(m.y);
        let metal=mix(tint.xyz*(1.-opacity),vec3f(.88,.95,1.1),foam);
        diffuse=.24*metal*(1.-blend)*(1.-smoothstep(.32,1.7,absorb.w));
        mirror=blend*mix(3.8,.77,gloss.y);
    }
    let r=reflect(ray,n);
    let power=mix(520.,18.,gloss.y);
    var total=vec3f();
    // oe:repeat 8 i
    let lamp=oe_local_light(point,n,i);
    if (lamp.source>0u && any(lamp.radiance>vec3f())) {
        if (gas) {
            // Single-scattering phase function replaces a surface cosine.
            // Approximate in-volume extinction with the midpoint density.
            let delta=rotate(inverse(flow[b+4u]),lamp.wi);
            let edge=select(vec3f(),size,delta>vec3f());
            let span=(edge-origin)/select(delta,vec3f(.00001),abs(delta)<vec3f(.00001));
            let len=clamp(min(span.x,min(span.y,span.z)),0.,length(lamp.position-point));
            let m=atlas(lit,layer,(origin+.5*delta*len)/size).x;
            let beam=exp(-max(0.,m*len*tint.w));
            let phase=.65+.58*pow(max(dot(ray,lamp.wi),0.),5.);
            total+=tint.xyz*gloss.z*lamp.radiance*(.31*phase*beam);
        } else {
            let spec=mirror*pow(max(0.,dot(r,lamp.wi)),power);
            total+=lamp.radiance*lamp.cosine*(diffuse+spec);
        }
    }
    // oe:end
    return OESurface(vec4f(cover*weight*total,1.),vec4f());
}

