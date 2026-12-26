// The draw takes only the particles that are there. An emitter holds a place for each particle it may ever
// have at once, and most of those are empty at any time. `tally` counts the taken ones in stretches,
// `place` adds the stretches up, and `gather` copies the particles together. They stay in the order of their places,
// behind those that play a sheet, which `write_order` has brought along from the farthest to the nearest.
struct Simulated{pos:vec4f,color:vec4f,shape:vec4f}
@group(0) @binding(2) var<storage,read> sprites:array<Simulated>;
@group(0) @binding(11) var<storage,read> ranks:array<vec2u>;
@group(0) @binding(13) var<storage,read_write> drawn:array<Simulated>;
// Of every stretch: how many are taken, and where the first of them goes.
@group(0) @binding(14) var<storage,read_write> stretches:array<vec2u>;
// Of the draw: corners, particles, and the first of both.
@group(0) @binding(15) var<storage,read_write> arguments:array<u32,4>;
const LANES:u32=256u;
// Mirrors `STRETCH` in gather.rs. Four places a lane, 32 a word of `taken`.
const STRETCH:u32=1024u;
const EACH:u32=4u;
var<workgroup> taken:array<atomic<u32>,32>;
fn is_taken(n:u32)->bool{
    return sprites[n].pos.w>0.&&sprites[n].color.w>0.&&u32(sprites[n].shape.x)<(1u<<SHEET_SHIFT);
}
// Which of the four places of a lane are taken, one bit each.
fn look(group:u32,lane:u32)->u32{
    var own=0u;
    for(var k=0u;k<EACH;k++){
        let n=group*STRETCH+lane*EACH+k;
        if n<sheets.head.w&&is_taken(n){own|=1u<<k;}
    }
    return own;
}
@compute @workgroup_size(256)
fn tally(@builtin(local_invocation_index) lane:u32,@builtin(workgroup_id) group:vec3u){
    let own=look(group.x,lane);
    if own!=0u{atomicAdd(&taken[0],countOneBits(own));}
    workgroupBarrier();
    if lane==0u{stretches[group.x]=vec2u(atomicLoad(&taken[0]),0u);}
}
var<workgroup> sums:array<u32,LANES>;
var<workgroup> sheet_count:u32;
@compute @workgroup_size(256)
fn place(@builtin(local_invocation_index) lane:u32){
    let count=(sheets.head.w+STRETCH-1u)/STRETCH;
    let each=(count+LANES-1u)/LANES;
    let end=min(count,(lane+1u)*each);
    var own=0u;
    for(var n=lane*each;n<end;n++){own+=stretches[n].x;}
    sums[lane]=own;
    if lane==0u{
        // Those that play a sheet but are not there stand last in the order.
        var low=0u;
        var high=sheets.head.y;
        while low<high{
            let middle=(low+high)/2u;
            if ranks[middle].x==0xffffffffu{high=middle;}else{low=middle+1u;}
        }
        sheet_count=low;
    }
    workgroupBarrier();
    var next=sheet_count;
    for(var n=0u;n<lane;n++){next+=sums[n];}
    for(var n=lane*each;n<end;n++){
        stretches[n].y=next;
        next+=stretches[n].x;
    }
    if lane==LANES-1u{arguments=array<u32,4>(6u,next,0u,0u);}
}
@compute @workgroup_size(256)
fn gather(@builtin(local_invocation_index) lane:u32,@builtin(workgroup_id) group:vec3u){
    let own=look(group.x,lane);
    let word=lane*EACH/32u;
    let bit=lane*EACH%32u;
    if own!=0u{atomicOr(&taken[word],own<<bit);}
    workgroupBarrier();
    if own==0u{return;}
    var to=stretches[group.x].y+countOneBits(atomicLoad(&taken[word])&((1u<<bit)-1u));
    for(var w=0u;w<word;w++){to+=countOneBits(atomicLoad(&taken[w]));}
    for(var k=0u;k<EACH;k++){
        if (own&(1u<<k))==0u{continue;}
        drawn[to]=sprites[group.x*STRETCH+lane*EACH+k];
        to++;
    }
}
