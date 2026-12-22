fn compact() -> bool {return (oe.ids.w & 6u)==4u;}
fn windowSize() -> vec2u {return select(vec2u(512,288),vec2u(256,144),compact());}
// Row 15 hands a region to the detailed passes, which draw it instead.
fn enabled(b:u32) -> bool {return flow[b].x>0. && flow[b].z!=2. && flow[b+15u].x==0.;}
fn toPixel(i:vec3u) -> vec2u {return i.xy+64u*vec2u(i.z%8u,i.z/8u);}
fn volumeIndex(i:vec3u) -> u32 {return i.x+64u*(i.y+64u*i.z);}
fn rotate(q:vec4f,v:vec3f) -> vec3f {return v+2.*cross(q.xyz,cross(q.xyz,v)+q.w*v);}
fn inverse(q:vec4f) -> vec4f {return vec4f(-q.xyz,q.w);}
fn world(b:u32,p:vec3f) -> vec3f {
    return flow[b+1u].xyz+rotate(flow[b+4u],p-flow[b+2u].xyz*.5);
}
fn localPoint(b:u32,p:vec3f) -> vec3f {
    return rotate(inverse(flow[b+4u]),p-flow[b+1u].xyz)+flow[b+2u].xyz*.5;
}

// Linear X and Y inside each 64 x 64 slice. Interpolate Z explicitly.
// Centres are half a texel from tile boundaries even at u,v,w = 0 or 1.
fn atlas(source:texture_2d<f32>,layer:u32,u:vec3f) -> vec4f {
    let q=clamp(u*64.-.5,vec3f(0.),vec3f(63.));
    let a=u32(q.z)+layer*64u;
    let b=min(a+1u,layer*64u+63u);
    let left=vec2f(toPixel(vec3u(0,0,a)))+q.xy+.5;
    let right=vec2f(toPixel(vec3u(0,0,b)))+q.xy+.5;
    let inv=vec2f(1./512.,1./1024.);
    let l=textureSampleLevel(source,linearClamp,left*inv,0.);
    let r=textureSampleLevel(source,linearClamp,right*inv,0.);
    return mix(l,r,fract(q.z));
}

fn liquidNormal(layer:u32,u:vec3f,size:vec3f,ray:vec3f) -> vec3f {
    let h=.74/64.;
    let x=vec3f(h,0,0);
    let y=vec3f(0,h,0);
    let z=vec3f(0,0,h);
    let grad=vec3f(
        atlas(lit,layer,u+x).x-atlas(lit,layer,u-x).x,
        atlas(lit,layer,u+y).x-atlas(lit,layer,u-y).x,
        atlas(lit,layer,u+z).x-atlas(lit,layer,u-z).x
    )/size;
    let n=rotate(flow[848u*layer+4u],grad);
    return select(-ray,normalize(n),dot(n,n)>1e-10);
}

fn interfaceNormal(layer:u32,ray:vec3f,point:vec3f,sample0:vec4f) -> vec3f {
    let b=layer*848u;
    let p=localPoint(b,point);
    let size=flow[b+2u].xyz;
    let u=p/size;
    let absorption=flow[b+6u];
    var n=liquidNormal(layer,u,size,ray);
    let time=flow[b+8u].w/60.;
    let waves=vec3f(sin(76.*p.z-46.*p.x+4.*time),0.,cos(69.*p.x+42.*p.z+2.5*time));
    n=normalize(n+.011*waves);
    if (flow[b].y>=4. && absorption.w<.05){
        // Small ripples in the free jet. Keep the pool normal intact and
        // use the local splat support as the envelope of the disturbance.
        let exposed=smoothstep(.018,.11,p.y-flow[b+8u].x)*smoothstep(.14,.39,sample0.z);
        let radius=vec3f(73.,43.,71.)*p;
        let wavelet=sin(radius.yzx+radius.zxy*.53-time*vec3f(2.7,7.3,5.1)
                      +.82*sin(radius*1.52+time*4.9));
        n=normalize(n+.086*exposed*rotate(flow[b+4u],wavelet));
    }
    if (dot(n,ray)>0.){n=-n;}
    return n;
}

// Common depth-aware reconstruction for the base and additive passes.
// Keep both a near jet and far reservoir at a partially covered edge.
struct Gather {
    front:f32, total:f32, rgba:vec4f, scatter:vec4f, nearSum:vec3f, farSum:vec3f
}
fn gatherFlow(layer:u32,uv:vec2f,stop:f32) -> Gather {
    var cell:Gather;
    cell.front=60000.;
    let b=layer*848u;
    if (!enabled(b)){return cell;}
    let size=vec2f(windowSize());
    let tex=clamp(uv*size-.5,vec2f(0.),size-1.);
    let base=vec2i(floor(tex))+vec2i(0,i32(layer*288u));
    let q=fract(tex);
    let gas=flow[b].y<3.;
    // Permit sub-pixel motion across the same slope, but do not bleed
    // a distant surface over an unrelated foreground occluder.
    let tolerance=clamp(1.45*stop/size.y,.005,.055);
    var rgba=vec4f(0.);
    var scatter=vec4f(0.);
    var front=60000.;
    var total=0.;
    var valid=0.;
    var taps=array<vec4f,4>();
    var weights=vec4f(0.);
    // oe:repeat 4 i
    let off=vec2i(i32(i&1u),i32(i>>1u));
    let xy=base+off;
    let m=textureLoad(ranges,xy,0);
    let w=select(1.-q,q,off>vec2i(0));
    let delta=(m.y-stop)/max(.04,.067*stop);
    let weight=w.x*w.y/(1.+min(1e8,delta*delta));
    if (m.x<stop+tolerance || m.x>=59990.){
        total+=weight;
        if (gas){
            let col=textureLoad(radiance,xy,0);
            rgba+=weight*col;
            scatter+=weight*textureLoad(scattering,xy,0);
            if (col.a>.001){front=min(front,m.x);}
        }else if(m.w>0. && m.x<59990. && weight>0.){
            valid+=weight;
            taps[i]=m;
            weights[i]=weight;
            if (weight>.003){front=min(front,m.x);}
        }
    }
    // oe:end
    if (gas){
        cell.total=max(total,.001);
        cell.scatter=scatter;
        cell.rgba=rgba/cell.total;
        cell.front=front;
        return cell;
    }
    if (valid<.00001){return cell;}
    // A jet in front of a reservoir can straddle one coarse pixel.
    // Reconstruct each surface separately and feather only its silhouette.
    var nearSum=vec3f(0.);
    var farSum=vec3f(0.);
    // oe:repeat 4 j
    let m=taps[j];
    let k=weights[j];
    let distance=max(m.x,.0001);
    let w=vec3f(k,k/distance,k*m.w);
    if (m.x<front+max(.037,9.*front/size.y)){nearSum+=w;}
    else {farSum+=w;}
    // oe:end
    cell.total=max(total,.001);
    cell.nearSum=nearSum;
    cell.farSum=farSum;
    cell.rgba.a=valid/cell.total;
    if (nearSum.x>0.) {front=nearSum.x/nearSum.y;}
    if (farSum.x>0.) {front=min(front,farSum.x/farSum.y);}
    cell.front=front;
    return cell;
}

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

