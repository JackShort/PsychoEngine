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

// Field kind 9. Inputs in world metres, angular acceleration in rad/s^2.
// Its gameplay counterpart lives in Layer::field.
fn fieldAcceleration(b:u32,p:vec3f) -> vec3f {
    let center=flow[b+10u];
    let scale=flow[b+11u];
    let axis=flow[b+12u];
    if (axis.w<.5){return vec3f(0.);}
    let r=p-center.xyz;
    let q=r/scale.xyz;
    let r2=dot(q,q);
    let gain=max(0.,1.-r2)/(1.+scale.w*r2);
    return cross(axis.xyz,r)*(center.w*gain);
}

// Four repeatable probes per visible layer, including the actual WGSL field.
@compute @workgroup_size(4,1,1)
fn cs_main(@builtin(workgroup_id) group:vec3u,@builtin(local_invocation_index) j:u32) {
    let layer=group.x;
    let b=848u*layer;
    let i=layer*16u+j*4u;
    diagnostics[i]=vec4f(0.);
    diagnostics[i+1u]=vec4f(0.);
    diagnostics[i+2u]=vec4f(0.);
    diagnostics[i+3u]=vec4f(0.);
    if (!enabled(b)){return;}
    let n=vec3u(flow[b+3u].xyz);
    let size=flow[b+2u].xyz;
    let x=n.x/4u+(j&1u)*(n.x/2u);
    let z=n.z/4u+(j>>1u)*(n.z/2u);
    let k=b+16u+2u*(x+n.x*(n.y/2u+n.y*z));
    let raw=flow[k];
    let detail=flow[k+1u];
    var u=(vec3f(f32(x),f32(n.y/2u),f32(z))+.5)/vec3f(n);
    if (flow[b].y==3.){u.y=(detail.z+raw.w)/size.y;}
    if (flow[b].y>=4. && flow[b+8u].z>0.){u.y=flow[b+8u].x/size.y;}
    var pos=world(b,u*size);
    if (flow[b+12u].w>.5){
        let offset=array(vec3f(0.),vec3f(.41,0.,0.),vec3f(-.41,0.,0.),vec3f(0.,.22,.46))[j];
        pos=flow[b+10u].xyz+flow[b+11u].xyz*offset;
        u=localPoint(b,pos)/size;
    }
    diagnostics[i]=vec4f(pos,flow[b+8u].w);
    diagnostics[i+1u]=vec4f(fieldAcceleration(b,pos),flow[b].x);
    diagnostics[i+2u]=atlas(lit,layer,u);
    diagnostics[i+3u]=vec4f(raw.w,detail.x,f32(oe.ids.y),f32(oe.ids.w));
}
