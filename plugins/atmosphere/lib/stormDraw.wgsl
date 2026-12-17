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

// Depth tested instanced precipitation, splash crowns, flow tracers and arcs.
// All attributes come from this presentation's stormMotion dispatch.
struct Vertex {
    @builtin(position) clip:vec4f,
    @location(0) local:vec2f,
    @location(1) @interpolate(flat) tint:vec4f,
    @location(2) @interpolate(flat) info:vec4f,
    @location(3) @interpolate(flat) extra:vec2f,
}
@vertex fn vs_main(@builtin(vertex_index) v:u32,@builtin(instance_index) slot:u32) -> Vertex {
    var out:Vertex;
    out.clip=vec4f(3.,3.,0.,1.);
    let b=3u*slot;
    let sprite=stormSprites[b+2u];
    if (sprite.y<=.0001){return out;}
    let center=stormSprites[b];
    let kind=u32(center.w);
    let tangent=stormSprites[b+1u];
    let delta=center.xyz-oe.eye.xyz;
    let dist=length(delta);
    if (dist<.055 || tangent.w<=.00001){return out;}
    let local=array(vec2f(-1,-1),vec2f(1,-1),vec2f(1,1),vec2f(-1,-1),vec2f(1,1),vec2f(-1,1))[v];
    let right=normalize(vec3f(oe.clip[0].x,oe.clip[1].x,oe.clip[2].x));
    let up=normalize(vec3f(oe.clip[0].y,oe.clip[1].y,oe.clip[2].y));
    let spin=6.283*sprite.z;
    var axisX=right*cos(spin)+up*sin(spin);
    var axisY=up*cos(spin)-right*sin(spin);
    if (dot(tangent.xyz,tangent.xyz)>.00001) {
        let axis=normalize(tangent.xyz);
        if (kind==3u) {
            axisX=normalize(cross(axis,select(vec3f(1,0,0),vec3f(0,0,1),abs(axis.x)>.9)));
            axisY=cross(axisX,axis);
        } else {
            let across=cross(axis,delta);
            axisY=axis;
            axisX=across*inverseSqrt(max(.0000001,dot(across,across)));
        }
    }
    let width=clamp(tangent.w,dist*.00068,dist*select(.072,.013,kind<3u));
    let lengthwise=min(sprite.x,dist*select(.14,.08,kind<3u));
    let point=center.xyz+axisX*width*local.x+axisY*lengthwise*local.y;
    let clip=oe.clip*vec4f(point,1.);
    let xy=vec2i(clamp(oe_uv(clip)*vec2f(viewport()),vec2f(0.),vec2f(viewport())-1.));
    let cloud=textureLoad(stormMetrics,xy,0);
    // Use the physical centre for the whole billboard. A drop can scatter
    // lamps above and below it. Ground impacts use the upper hemisphere.
    let n=vec3f(0.,1.,0.);
    var light=ambientLight()*(1.-cloud.z*.46);
    if (kind<9u) {
        let beam=oe_shadow_visibility(center.xyz,n);
        light+=.17*primaryLight()*beam*(1.-cloud.z*.46);
        // oe:repeat 4 j
        var lamp=oe_local_light(center.xyz,n,j);
        if (kind<3u && lamp.source!=0u && lamp.cosine<=0.) {
            lamp=oe_local_light(center.xyz,-n,j);
        }
        if (lamp.complete && lamp.cosine>0.) {
            let forward=max(0.,dot(delta/dist,lamp.wi));
            light+=lamp.radiance*(.07957747+.15*pow(forward,6.));
        }
        // oe:end
    }
    var color=vec3f(.72,.84,1.)*(.12+light);
    var opacity=sprite.y*min(1.,tangent.w/width);
    if (kind==0u) {color*=1.34;}
    if (kind==1u || kind==5u){color=vec3f(.86,.92,1.)*(.14+1.28*light);}
    if (kind==7u){color=vec3f(.56,.54,.5)*light;}
    if (kind==8u){color=vec3f(.21,.126,.065)*light;}
    if (kind==9u){color=vec3f(7.2,10.6,15.2);}
    let transmission=oe_aerial_transmittance(oe.eye.xyz,center.xyz);
    let spans=textureLoad(stormLayers,xy,0);
    let lengths=max(spans.yw-spans.xz,vec2f(0.));
    let path=clamp(vec2f(dist)-spans.xz,vec2f(0.),lengths);
    let fraction=(path.x+path.y)/max(.001,lengths.x+lengths.y);
    let fade=exp(-min(16.,cloud.x)*fraction);
    out.clip=clip;
    out.local=local;
    out.tint=vec4f(color,opacity*fade*transmission);
    out.info=vec4f(dist,width,center.w,sprite.w);
    out.extra=vec2f(sprite.z,cloud.w);
    return out;
}
@fragment fn fs_main(v:Vertex) -> OESurface {
    let kind=u32(v.info.z);
    let q=v.local;
    let rr=dot(q,q);
    var rgb=v.tint.rgb;
    var shape=1.-smoothstep(.23,1.,rr);
    if (kind==0u || kind==4u) {
        let glint=1.-smoothstep(.02,.43,abs(q.x));
        shape=(1.-smoothstep(.2,1.,rr))*(.37+.63*glint)*(.73+.27*q.y);
    } else if (kind==3u) {
        let r=length(q);
        let rim=abs(r-.74);
        shape=1.-smoothstep(.04,.23,rim);
    } else if (kind==5u || kind==7u) {
        let coord=(q+v.info.w)*.06+v.extra.x*.004;
        let n=textureSampleLevel(stormNoise3D,tile,coord,0.);
        shape*=clamp(.53+.97*(n.x-.46)+.81*(n.y-.37),.03,1.);
        rgb*=.68+.57*n.z;
    } else if (kind==8u) {
        shape=1.-smoothstep(.6,1.,max(abs(q.x),abs(q.y)));
    } else if (kind==9u) {
        shape=exp(-5.6*abs(q.x))*(1.-smoothstep(.88,1.,abs(q.y)));
    }
    let behind=v.extra.y;
    let fade=select(smoothstep(-.018,max(.03,v.info.y*.74),behind-v.info.x),1.,
                    behind<=0. || kind==3u || kind==9u);
    return OESurface(vec4f(rgb,v.tint.a*shape*fade),vec4f(0.));
}
