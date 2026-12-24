// Particles that play a sheet cover one another, so they are drawn from the farthest to the
// nearest. `rank` notes how far away those of all emitters are and sorts them in stretches,
// `merge_far` and `merge_near` join the stretches, however many there are, and `write_order` copies
// the particles in that order behind the sprites they came from, which the draw then leaves out.
//
// A bitonic network that puts the smaller of two entries first in every step. So the places past the last
// particle count as entries that are larger than all others, and a pair that reaches there is
// already in order.
struct Simulated{pos:vec4f,color:vec4f,shape:vec4f}
@group(0) @binding(2) var<storage,read_write> sprites:array<Simulated>;
// Stretches of unsorted sprites: the first, how many, and the place of its first in the count over all.
@group(0) @binding(10) var<storage,read> runs:array<vec4u>;
// Distance, farthest first, and the particle's place in that count.
@group(0) @binding(11) var<storage,read_write> ranks:array<vec2u>;
// Entries in one merged stretch, and how far apart the two of a pair are.
@group(0) @binding(12) var<uniform> merge:vec4u;
const LANES:u32=256u;
// Entries that one workgroup holds: 16 KB. A power of two. Mirrors `STRETCH` in emission.rs.
const STRETCH:u32=2048u;
const NONE:vec2u=vec2u(0xffffffffu);
var<workgroup> held:array<vec2u,STRETCH>;
fn behind(a:vec2u,b:vec2u)->bool{return a.x>b.x||(a.x==b.x&&a.y>b.y);}
// The sprite at a place in the count over all runs.
fn sprite_at(place:u32)->u32{
    var low=0u;
    var high=sheets.head.z;
    while high-low>1u{
        let middle=(low+high)/2u;
        if runs[middle].z<=place{low=middle;}else{high=middle;}
    }
    return runs[low].x+place-runs[low].z;
}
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
    let here=min(sheets.head.y-min(sheets.head.y,first),STRETCH);
    var size=2u;
    while size<here{size=size<<1u;}
    for(var n=lane;n<size;n+=LANES){
        var entry=NONE;
        if n<here{
            let at=sprites[sprite_at(first+n)];
            if at.pos.w>0.&&at.color.w>0.{
                entry=vec2u(0x7f800000u-min(bitcast<u32>(distance(at.pos.xyz,f.eye.xyz)),0x7f800000u),first+n);
            }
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
    let gap=merge.y;
    let start=(id.x/gap)*2u*gap;
    let lo=start+id.x%gap;
    let hi=select(lo+gap,start+2u*gap-1u-id.x%gap,gap==(merge.x>>1u));
    if hi>=sheets.head.y{return;}
    let a=ranks[lo];
    let b=ranks[hi];
    if behind(a,b){ranks[lo]=b;ranks[hi]=a;}
}
// The rest of a merge, once the pairs lie within one stretch.
@compute @workgroup_size(256)
fn merge_near(@builtin(local_invocation_index) lane:u32,@builtin(workgroup_id) group:vec3u){
    let first=group.x*STRETCH;
    let here=min(sheets.head.y-min(sheets.head.y,first),STRETCH);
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
    if id.x>=sheets.head.y{return;}
    let entry=ranks[id.x];
    var out=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
    if entry.x!=NONE.x{out=sprites[sprite_at(entry.y)];}
    sprites[sheets.head.x+id.x]=out;
}
