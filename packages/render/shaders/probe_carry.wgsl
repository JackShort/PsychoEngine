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
// sets free fades. In what surfaces read, the bits of `probe_enclosed` tell how much of the
// probe has faded: see probe_there in light.wgsl.
struct Glide{
    levels:array<vec4f,3>, // the level's first record, and the metres from which on a probe is another cell's
    way:vec4f,             // share of the way that light goes, the part that fades, records of cells
}
@group(0) @binding(3) var<uniform> glide:Glide;
const SAME_PLACE:f32=.18;
fn glided(old:vec4u,goal:vec4u)->vec4u{
    var out:vec4u;
    for(var i=0u;i<4u;i++){out[i]=pack2x16float(mix(unpack2x16float(old[i]),unpack2x16float(goal[i]),glide.way.x));}
    return out;
}
fn mean_light(p:Record)->f32{
    return dot(vec3f(unpack2x16float(p.light[0].x),unpack2x16float(p.light[0].y).x),vec3f(.2126,.7152,.0722));
}
fn balance(p:Record)->f32{return f32(bitcast<i32>(p.pos.w)>>20u);}
fn shown(p:Record,there:f32)->Record{
    var out=p;
    out.pos.w=(p.pos.w&0xfffff800u)|select(0u,1u|(u32(round((1.-there)*1023.))<<1u),there>0.);
    return out;
}
@compute @workgroup_size(64) fn glide_probes(@builtin(global_invocation_id) id:vec3u){
    let i=id.x;
    if i>=arrayLength(&field){return;}
    let goal=next_field[i];
    // The light past the grid follows slowly as it is.
    if i>=u32(glide.way.z){field[i]=goal;return;}
    let stands=(goal.pos.w&1u)!=0u;
    if glide.way.x>=1.{field[i]=shown(goal,select(0.,1.,stands));return;}
    let old=field[i];
    let level=glide.levels[select(select(0u,1u,i>=u32(glide.levels[1].x)),2u,i>=u32(glide.levels[2].x))];
    let away=distance(bitcast<vec3f>(goal.pos.xyz),bitcast<vec3f>(old.pos.xyz));
    // A record without a place waits for its first rays, and the old one is another cell's.
    let kept=(old.pos.w&1u)!=0u&&goal.pos.w!=0u&&away<level.y;
    let there=select(0.,1.-f32((old.pos.w>>1u)&1023u)*(1./1023.),kept);
    if stands&&there>0.&&away<SAME_PLACE{
        var out=shown(goal,min(1.,there+glide.way.y));
        out.light[0]=glided(old.light[0],goal.light[0]);
        out.light[1]=vec4u(glided(old.light[1],goal.light[1]).xy,goal.light[1].zw);
        // The balance is a share of the mean, so mix the light and divide after.
        let high=mix(mean_light(old)*balance(old),mean_light(goal)*balance(goal),glide.way.x);
        let most=clamp(high/max(1e-6,mean_light(out)),-1023.,2047.);
        out.pos.w=(out.pos.w&0xfffffu)|(bitcast<u32>(i32(round(most)))<<20u);
        field[i]=out;
        return;
    }
    // It went, or stands elsewhere in its cell: first the old one fades, then the new one comes.
    if there>glide.way.y{field[i]=shown(old,there-glide.way.y);return;}
    field[i]=shown(goal,select(0.,glide.way.y,stands));
}
