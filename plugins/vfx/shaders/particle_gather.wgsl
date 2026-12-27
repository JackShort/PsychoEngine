// Compact visible sprites before sorting. The sheet draw occupies the first places,
// followed by the others in slot order. Each stretch counts both kinds, then place
// replaces its counts with the two starting offsets for gather.
struct Simulated{pos:vec4f,color:vec4f,shape:vec4f}
@group(0) @binding(2) var<storage,read> sprites:array<Simulated>;
@group(0) @binding(11) var<storage,read_write> ranks:array<vec2u>;
@group(0) @binding(13) var<storage,read_write> drawn:array<Simulated>;
// x = ordinary sprites, y = sheets. The first ordinary position is also the sheet count.
@group(0) @binding(14) var<storage,read_write> stretches:array<vec2u>;
@group(0) @binding(15) var<storage,read_write> arguments:array<u32,5>;
const LANES:u32=256u;
// Mirrors STRETCH in gather.rs. Four places a lane, 32 a word of each mask.
const STRETCH:u32=1024u;
const EACH:u32=4u;
const WORDS:u32=32u;
var<workgroup> taken:array<atomic<u32>,64>;
fn look(group:u32,lane:u32)->vec2u{
    var own=vec2u(0u);
    for(var k=0u;k<EACH;k++){
        let n=group*STRETCH+lane*EACH+k;
        if n>=sheets.head.w{break;}
        if sprites[n].pos.w>0.&&sprites[n].color.w>0.{
            if u32(sprites[n].shape.x)<(1u<<SHEET_SHIFT){own.x|=1u<<k;}
            else{own.y|=1u<<k;}
        }
    }
    return own;
}
@compute @workgroup_size(256)
fn tally(@builtin(local_invocation_index) lane:u32,@builtin(workgroup_id) group:vec3u){
    let own=look(group.x,lane);
    if own.x!=0u{atomicAdd(&taken[0],countOneBits(own.x));}
    if own.y!=0u{atomicAdd(&taken[1],countOneBits(own.y));}
    workgroupBarrier();
    if lane==0u{stretches[group.x]=vec2u(atomicLoad(&taken[0]),atomicLoad(&taken[1]));}
}
var<workgroup> sums:array<vec2u,LANES>;
var<workgroup> sheet_count:u32;
@compute @workgroup_size(256)
fn place(@builtin(local_invocation_index) lane:u32){
    let count=(sheets.head.w+STRETCH-1u)/STRETCH;
    let each=(count+LANES-1u)/LANES;
    let end=min(count,(lane+1u)*each);
    var own=vec2u(0u);
    for(var n=lane*each;n<end;n++){own+=stretches[n];}
    sums[lane]=own;
    workgroupBarrier();
    var prefix=vec2u(0u);
    for(var n=0u;n<lane;n++){prefix+=sums[n];}
    if lane==LANES-1u{
        let total=prefix+own;
        sheet_count=min(total.y,sheets.head.y);
        arguments=array<u32,5>(6u,total.x+sheet_count,0u,0u,0u);
    }
    workgroupBarrier();
    var next=prefix+vec2u(sheet_count,0u);
    for(var n=lane*each;n<end;n++){
        let size=stretches[n];
        stretches[n]=next;
        next+=size;
    }
}
fn preceding(base:u32,word:u32,bit:u32)->u32{
    var count=countOneBits(atomicLoad(&taken[base+word])&((1u<<bit)-1u));
    for(var w=0u;w<word;w++){count+=countOneBits(atomicLoad(&taken[base+w]));}
    return count;
}
@compute @workgroup_size(256)
fn gather(@builtin(local_invocation_index) lane:u32,@builtin(workgroup_id) group:vec3u){
    let own=look(group.x,lane);
    let word=lane*EACH/32u;
    let bit=lane*EACH%32u;
    if own.x!=0u{atomicOr(&taken[word],own.x<<bit);}
    if own.y!=0u{atomicOr(&taken[WORDS+word],own.y<<bit);}
    workgroupBarrier();
    if (own.x|own.y)==0u{return;}
    var to=stretches[group.x];
    if own.x!=0u{to.x+=preceding(0u,word,bit);}
    if own.y!=0u{to.y+=preceding(WORDS,word,bit);}
    for(var k=0u;k<EACH;k++){
        let slot=group.x*STRETCH+lane*EACH+k;
        if (own.x&(1u<<k))!=0u{
            drawn[to.x]=sprites[slot];
            to.x++;
        }
        if (own.y&(1u<<k))!=0u&&to.y<sheets.head.y{
            ranks[to.y]=vec2u(0u,slot);
            to.y++;
        }
    }
}
