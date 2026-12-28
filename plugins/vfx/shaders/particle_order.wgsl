// particle_gather.wgsl puts the original slot of each visible sheet sprite into ranks.
// Sort those slots from the farthest to the nearest. Ties follow the slot as before:
// analytic and stateful sheets occupy increasing ranges, even with other sprites between.

// A bitonic network that puts the smaller of two entries first in every step. So the places past the last
// particle count as entries that are larger than all others, and a pair that reaches there is
// already in order.
struct Simulated{pos:vec4f,color:vec4f,shape:vec4f}
@group(0) @binding(2) var<storage,read> sprites:array<Simulated>;
// The start of the ordinary sprite draw is the number of visible sheet sprites.
@group(0) @binding(14) var<storage,read> stretches:array<vec2u>;
// Distance, farthest first, and the particle's original slot.
@group(0) @binding(11) var<storage,read_write> ranks:array<vec2u>;
// Entries in one merged stretch, and how far apart the two of a pair are.
@group(0) @binding(12) var<uniform> merge:vec4u;
@group(0) @binding(13) var<storage,read_write> drawn:array<Simulated>;
const LANES:u32=256u;
// Entries that one workgroup holds: 16 KB. A power of two. Mirrors `STRETCH` in emission.rs.
const STRETCH:u32=2048u;
const NONE:vec2u=vec2u(0xffffffffu);
var<workgroup> held:array<vec2u,STRETCH>;
fn behind(a:vec2u,b:vec2u)->bool{return a.x>b.x||(a.x==b.x&&a.y>b.y);}
// Puts the pairs of `held` in order, from those `widest` apart to neighbours. The first step of a
// `block` compares it with its own mirror image.
fn exchange(lane:u32,size:u32,block:u32,widest:u32){
    for(var gap=widest;gap>0u;gap=gap>>1u){
        workgroupBarrier();
        for(var n=lane;n<(size>>1u);n+=LANES){
            let start=(n/gap)*2u*gap;
            let lo=start+n%gap;
            let hi=select(lo+gap,start+2u*gap-1u-n%gap,gap==(block>>1u));
            let a=held[lo];
            let b=held[hi];
            if behind(a,b){held[lo]=b;held[hi]=a;}
        }
    }
}
@compute @workgroup_size(256)
fn rank(@builtin(local_invocation_index) lane:u32,@builtin(workgroup_id) group:vec3u){
    let first=group.x*STRETCH;
    let count=stretches[0].x;
    if first>=count{return;}
    let here=min(count-first,STRETCH);
    var size=2u;
    while size<here{size=size<<1u;}
    for(var n=lane;n<size;n+=LANES){
        var entry=NONE;
        if n<here{
            let slot=ranks[first+n].y;
            let at=sprites[slot];
            entry=vec2u(0x7f800000u-min(bitcast<u32>(distance(at.pos.xyz,f.eye.xyz)),0x7f800000u),slot);
        }
        held[n]=entry;
    }
    for(var block=2u;block<=size;block=block<<1u){exchange(lane,size,block,block>>1u);}
    workgroupBarrier();
    for(var n=lane;n<here;n+=LANES){ranks[first+n]=held[n];}
}
// One step of a merge whose pairs lie in different stretches.
@compute @workgroup_size(256)
fn merge_far(@builtin(global_invocation_id) id:vec3u){
    let count=stretches[0].x;
    if count<=(merge.x>>1u){return;}
    let gap=merge.y;
    let start=(id.x/gap)*2u*gap;
    let lo=start+id.x%gap;
    let hi=select(lo+gap,start+2u*gap-1u-id.x%gap,gap==(merge.x>>1u));
    if hi>=count{return;}
    let a=ranks[lo];
    let b=ranks[hi];
    if behind(a,b){ranks[lo]=b;ranks[hi]=a;}
}
// The rest of a merge, once the pairs lie within one stretch.
@compute @workgroup_size(256)
fn merge_near(@builtin(local_invocation_index) lane:u32,@builtin(workgroup_id) group:vec3u){
    let first=group.x*STRETCH;
    let count=stretches[0].x;
    if first>=count||count<=(merge.x>>1u){return;}
    let here=min(count-first,STRETCH);
    for(var n=lane;n<STRETCH;n+=LANES){
        var entry=NONE;
        if n<here{entry=ranks[first+n];}
        held[n]=entry;
    }
    exchange(lane,STRETCH,0u,STRETCH>>1u);
    workgroupBarrier();
    for(var n=lane;n<here;n+=LANES){ranks[first+n]=held[n];}
}
@compute @workgroup_size(256)
fn write_order(@builtin(global_invocation_id) id:vec3u){
    if id.x>=stretches[0].x{return;}
    drawn[id.x]=sprites[ranks[id.x].y];
}
