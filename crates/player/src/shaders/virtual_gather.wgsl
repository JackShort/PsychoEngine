// Read a share of the tile feedback the coverage test wrote and set one bit
// per requested tile. One pixel in each 2 by 2 block per frame, a different
// one each frame, so four frames cover the screen.
@group(0) @binding(0) var feedback:texture_2d<u32>;
@group(0) @binding(1) var<storage,read_write> wanted:array<atomic<u32>>;
const MATERIAL_COUNT=248u;
struct VirtualTable{ layer:array<vec4u,MATERIAL_COUNT> }
@group(0) @binding(2) var<uniform> vt_table:VirtualTable;
// Frame, stride, words in `wanted`, unused.
@group(0) @binding(3) var<uniform> step:vec4u;
@compute @workgroup_size(8,8)
fn gather(@builtin(global_invocation_id) id:vec3u){
    let size=textureDimensions(feedback);
    let s=step.y;
    let phase=step.x%(s*s);
    let p=id.xy*s+vec2u(phase%s,phase/s);
    if p.x>=size.x||p.y>=size.y{ return; }
    let code=textureLoad(feedback,p,0).x;
    if code==0u{ return; }
    let slot=(code>>24u)-1u;
    if slot>=MATERIAL_COUNT{ return; }
    let info=vt_table.layer[slot];
    let level=(code>>20u)&15u;
    let x=code&1023u;
    let y=(code>>10u)&1023u;
    let t0=info.y/128u;
    let count=t0>>level;
    if info.y==0u||level>=info.w||x>=count||y>=count{ return; }
    var offset=0u;
    for(var k=0u;k<level;k++){ let t=t0>>k; offset+=t*t; }
    let bit=info.z+offset+y*count+x;
    let word=bit>>5u;
    let mask=1u<<(bit&31u);
    if word<step.z&&(atomicLoad(&wanted[word])&mask)==0u{ atomicOr(&wanted[word],mask); }
}
