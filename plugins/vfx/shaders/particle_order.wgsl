// Particles that play a sheet cover one another, so they are drawn from the farthest to the
// nearest. One workgroup sorts those of all emitters and writes them, in order, behind the
// sprites they came from, which the draw then leaves out.
struct Simulated{pos:vec4f,color:vec4f,shape:vec4f}
@group(0) @binding(2) var<storage,read_write> sprites:array<Simulated>;
const LANES:u32=256u;
// Mirrors world::particles::MAX_SHEET_PARTICLES. A power of two.
const MOST:u32=4096u;
const PLACE_BITS:u32=12u;
const NONE:u32=0xffffffffu;
// Distance, farthest first, above the bits of the particle's place in the count.
var<workgroup> keys:array<u32,MOST>;
@compute @workgroup_size(256)
fn order_sheets(@builtin(local_invocation_index) lane:u32){
    let total=min(sheets.head.y,MOST);
    var size=2u;
    while size<total{size=size<<1u;}
    for(var n=lane;n<size;n+=LANES){keys[n]=NONE;}
    workgroupBarrier();
    for(var r=0u;r<sheets.head.z;r++){
        let run=sheets.runs[r];
        for(var k=(lane+LANES-run.z%LANES)%LANES;k<run.y;k+=LANES){
            let place=run.z+k;
            if place>=MOST{break;}
            let at=sprites[run.x+k];
            if at.pos.w>0.&&at.color.w>0.{
                let far=bitcast<u32>(distance(at.pos.xyz,f.eye.xyz))>>11u;
                keys[place]=((0xfffffu-clamp(far,1u,0xfffffu))<<PLACE_BITS)|place;
            }
        }
    }
    // Bitonic sort. Each merge first compares a block with its own mirror image.
    for(var block=2u;block<=size;block=block<<1u){
        for(var gap=block>>1u;gap>0u;gap=gap>>1u){
            workgroupBarrier();
            for(var n=lane;n<(size>>1u);n+=LANES){
                let start=(n/gap)*2u*gap;
                let lo=start+n%gap;
                let hi=select(lo+gap,start+2u*gap-1u-n%gap,gap==(block>>1u));
                let a=keys[lo];
                let b=keys[hi];
                if a>b{keys[lo]=b;keys[hi]=a;}
            }
        }
    }
    workgroupBarrier();
    for(var n=lane;n<total;n+=LANES){
        let key=keys[n];
        var out=Simulated(vec4f(0.),vec4f(0.),vec4f(0.));
        if key!=NONE{
            let place=key&(MOST-1u);
            for(var r=0u;r<sheets.head.z;r++){
                let run=sheets.runs[r];
                if place>=run.z&&place<run.z+run.y{out=sprites[run.x+place-run.z];break;}
            }
        }
        sprites[sheets.head.x+n]=out;
    }
}
