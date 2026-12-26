// Count covered pixels on the post-cull, posed scene. Only eight words per
// subject cross the GPU boundary. Never modify the game's own depth history.
@group(0) @binding(1) var ids: texture_2d<f32>;
@group(0) @binding(2) var zbuffer: texture_depth_2d;
@group(0) @binding(3) var<storage,read> probes: array<vec4u>;
@group(0) @binding(4) var<storage,read_write> answers: array<atomic<u32>>;
@compute @workgroup_size(8,8)
fn count_pixels(@builtin(global_invocation_id) inv:vec3u){
    let size=textureDimensions(ids);
    let p=inv.xy;
    if any(p>=size){return;}
    let channels=vec3u(round(textureLoad(ids,p,0).rgb*255.0));
    let tag=channels.x|(channels.y<<8u)|(channels.z<<16u);
    for(var i=0u;i<arrayLength(&probes);i++){
        let q=probes[i];
        let start=i*8u;
        if tag==q.x{
            atomicAdd(&answers[start],1u);
            atomicMax(&answers[start+1u],size.x-p.x);
            atomicMax(&answers[start+2u],size.y-p.y);
            atomicMax(&answers[start+3u],p.x+1u);
            atomicMax(&answers[start+4u],p.y+1u);
        }
        if all(p==q.yz){
            atomicStore(&answers[start+5u],tag);
            atomicStore(&answers[start+6u],bitcast<u32>(textureLoad(zbuffer,p,0)));
            atomicStore(&answers[start+7u],1u);
        }
    }
}
