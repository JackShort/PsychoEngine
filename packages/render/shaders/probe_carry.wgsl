// What surfaces read of the light probes, beside what the rays found. A record keeps the
// place of its probe in its first three words: see Probe in light.wgsl.
struct Record{pos:vec4u,light:array<vec4u,3>}
@group(0) @binding(0) var<storage,read_write> field:array<Record>;
@group(0) @binding(1) var<storage,read_write> next_field:array<Record>;
// Move both along when a streamed world moves its origin.
@group(0) @binding(2) var<uniform> by:vec4f;
fn carried(pos:vec4u)->vec4u{return vec4u(bitcast<vec3u>(bitcast<vec3f>(pos.xyz)+by.xyz),pos.w);}
@compute @workgroup_size(64) fn carry_probes(@builtin(global_invocation_id) id:vec3u){
    if id.x>=arrayLength(&field){return;}
    field[id.x].pos=carried(field[id.x].pos);
    next_field[id.x].pos=carried(next_field[id.x].pos);
}
// A probe lights everything around it, and an update of a few rays may change it a lot. Shown
// at once, a third of the picture would turn brighter or darker from one frame to the next. So
// its light moves towards what the rays found, and a probe that something solid swallows or
// sets free fades. How much of a probe has faded lies
// in what surfaces read of it: see probe_there in light.wgsl.
//
// What the rays found changes in steps. Light that moved towards it by a share of what is left
// would go its longest way right after each step, and one would see it start in jerks. So a
// second light, halfway, moves towards what the rays found and the shown one after that: it
// gathers speed, slows down again and never goes past what the rays found.
struct Glide{
    levels:array<vec4f,3>, // the level's first record, and the metres from which on a probe is another cell's
    way:vec4f,             // share of the way that light goes, the part that fades, records of cells, the time in terms of a step's
}
@group(0) @binding(3) var<uniform> glide:Glide;
// Six words of light as in a record, then halves: its mean times its balance, and how much of
// the probe is there
struct Halfway{light:array<u32,6>,more:vec2u}
@group(0) @binding(4) var<storage,read_write> halfway:array<Halfway>;
const SAME_PLACE:f32=.18;
fn light_word(p:Record,k:u32)->u32{return p.light[k>>2u][k&3u];}
// Where the light between the two and the shown light stand, seen from what the rays found, after
// this frame's time.
fn left_of(between:vec2f,shown:vec2f)->array<vec2f,2>{
    let left=1.-glide.way.x;
    return array<vec2f,2>(between*left,(shown+between*glide.way.w)*left);
}
// What stands `left` away from `end`, as a half float holds it. The last steps of the way are
// smaller than half floats can take, and cards cut the rest off. So each goes further by the least
// that one can hold, up to the end, or light would stop short of it for good.
fn half_towards(end:vec2f,left:vec2f)->u32{
    let at=end+left;
    let least=bitcast<vec2f>(bitcast<vec2u>(at)&vec2u(0x7f800000u))*(1./1024.);
    return pack2x16float(at-clamp(left,-least,least));
}
fn more_of(high:vec3f,there:f32)->vec2u{return vec2u(pack2x16float(high.xy),pack2x16float(vec2f(high.z,there)));}
// Shows all of the light that the rays found, for a probe that is there in part.
fn arrive(i:u32,goal:Record,there:f32){
    var at:Halfway;
    for(var k=0u;k<6u;k++){at.light[k]=light_word(goal,k);}
    let balance=found_balance(goal.pos.w);
    at.more=more_of(mean_light(goal)*balance,there);
    halfway[i]=at;
    field[i]=shown(goal,there,balance);
}
fn mean_light(p:Record)->f32{
    return luma(vec3f(unpack2x16float(p.light[0].x),unpack2x16float(p.light[0].y).x));
}
// As the rays wrote it: see probe_pack_pos in probes.wgsl.
fn found_balance(w:u32)->vec3f{
    return vec3f(bitcast<vec3i>(vec3u(w<<20u,w<<10u,w))>>vec3u(22u))*(1./511.);
}
// As surfaces read it: see Probe, probe_there and probe_balance in light.wgsl.
fn shown_balance(w:u32)->vec3f{
    return vec3f(bitcast<vec3i>(vec3u(w<<18u,w<<9u,w))>>vec3u(23u))*(1./255.);
}
fn luma(c:vec3f)->f32{return dot(c,vec3f(.2126,.7152,.0722));}
fn there_bits(there:f32)->u32{return select(0u,1u|(u32(round((1.-there)*15.))<<1u),there>0.);}
fn shown(goal:Record,there:f32,balance:vec3f)->Record{
    var out=goal;
    let exact=clamp(balance,vec3f(-1.),vec3f(1.));
    // Rounded towards what the rays found, or the last small steps would lead nowhere.
    let end=found_balance(goal.pos.w)*255.;
    let at=exact*255.;
    let whole=select(select(floor(at),ceil(at),end>at),round(end),abs(end-at)<vec3f(1.));
    let b=bitcast<vec3u>(vec3i(whole))&vec3u(511u);
    out.pos.w=there_bits(there)|(b.x<<5u)|(b.y<<14u)|(b.z<<23u);
    // The slopes make up for the rounding at the darker end of each axis, as in update_probes.
    let off=shown_balance(out.pos.w)-exact;
    let r1=unpack2x16float(goal.light[0].y);let x1=unpack2x16float(goal.light[0].w);let y1=unpack2x16float(goal.light[1].y);
    let mean=vec3f(unpack2x16float(goal.light[0].x),r1.x);
    var x=vec3f(unpack2x16float(goal.light[0].z),x1.x);
    var y=vec3f(unpack2x16float(goal.light[1].x),y1.x);
    var z=vec3f(r1.y,x1.y,y1.y);
    x+=mean*(off.x*sign(luma(x)));y+=mean*(off.y*sign(luma(y)));z+=mean*(off.z*sign(luma(z)));
    out.light[0]=vec4u(goal.light[0].x,pack2x16float(vec2f(mean.z,z.x)),pack2x16float(x.xy),pack2x16float(vec2f(x.z,z.y)));
    out.light[1].x=pack2x16float(y.xy);out.light[1].y=pack2x16float(vec2f(y.z,z.z));
    // The signs of the distances hold something for the rays only.
    out.light[1]&=vec4u(~0u,~0u,0x7fff7fffu,0x7fff7fffu);
    out.light[2]&=vec4u(0x7fff7fffu);
    return out;
}
@compute @workgroup_size(64) fn glide_probes(@builtin(global_invocation_id) id:vec3u){
    let i=id.x;
    if i>=arrayLength(&field){return;}
    let goal=next_field[i];
    let stands=(goal.pos.w&1u)!=0u;
    // The light past the grid follows slowly as it is.
    if i>=u32(glide.way.z){field[i]=shown(goal,select(0.,1.,stands),found_balance(goal.pos.w));return;}
    if glide.way.x>=1.{arrive(i,goal,select(0.,1.,stands));return;}
    let old=field[i];
    let level=glide.levels[select(select(0u,1u,i>=u32(glide.levels[1].x)),2u,i>=u32(glide.levels[2].x))];
    let away=distance(bitcast<vec3f>(goal.pos.xyz),bitcast<vec3f>(old.pos.xyz));
    // A record without a place waits for its first rays, and the old one is another cell's.
    let kept=(old.pos.w&1u)!=0u&&goal.pos.w!=0u&&away<level.y;
    var between=halfway[i];
    let more=vec4f(unpack2x16float(between.more.x),unpack2x16float(between.more.y));
    let there=select(0.,more.w,kept);
    if stands&&there>0.&&away<SAME_PLACE{
        var words:array<u32,6>;
        for(var k=0u;k<6u;k++){
            let end=unpack2x16float(light_word(goal,k));
            let left=left_of(unpack2x16float(between.light[k])-end,unpack2x16float(light_word(old,k))-end);
            between.light[k]=half_towards(end,left[0]);
            words[k]=half_towards(end,left[1]);
        }
        var out=goal;
        out.light[0]=vec4u(words[0],words[1],words[2],words[3]);
        out.light[1].x=words[4];out.light[1].y=words[5];
        // The balance is a share of the mean, so mix the light and divide after.
        let end=mean_light(goal)*found_balance(goal.pos.w);
        let next=more.xyz-end;
        let past=mean_light(old)*shown_balance(old.pos.w)-end;
        let left=1.-glide.way.x;
        let now=min(1.,there+glide.way.y);
        between.more=vec2u(half_towards(end.xy,next.xy*left),half_towards(vec2f(end.z,now),vec2f(next.z*left,0.)));
        halfway[i]=between;
        field[i]=shown(out,now,(end+(past+next*glide.way.w)*left)/max(1e-6,mean_light(out)));
        return;
    }
    // It went, or stands elsewhere in its cell: first the old one fades, then the new one comes.
    if there>glide.way.y{
        let now=there-glide.way.y;
        halfway[i].more=more_of(more.xyz,now);
        field[i].pos.w=(old.pos.w&0xffffffe0u)|there_bits(now);
        return;
    }
    arrive(i,goal,select(0.,glide.way.y,stands));
}
