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

// Cache solar visibility in the gas volume. The direct irradiance term is
// attenuated here once per sample, independent of the camera's extinction.
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(global_invocation_id) i:vec3u){
    let layer=i.z/64u;
    let b=848u*layer;
    if (!enabled(b)){return;}
    let pixel=toPixel(i);
    var sample0=textureLoad(fields,pixel,0);
    if (flow[b].y<3. && sample0.x>.00001){
        let u=(vec3f(i%64u)+.5)/64.;
        let invSize=1./flow[b+2u].xyz;
        let toward=rotate(inverse(flow[b+4u]),oe.sun.xyz)*invSize;
        let speed=max(.00001,length(toward));
        let du=toward/(10.*speed);
        var shadow=0.;
        // oe:repeat 8 j
        let v=u+du*(.52+f32(j));
        if (all(v>vec3f(0.)) && all(v<vec3f(1.))){
            let tap=atlas(fields,layer,v);
            shadow+=tap.x*flow[b+5u].w+10.*tap.w;
        }
        // oe:end
        sample0.z=exp(-shadow/(10.*speed));
    }
    textureStore(lit,pixel,sample0);
}
