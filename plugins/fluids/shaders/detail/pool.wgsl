// Two rows a particle: local position and life, then velocity and foam.
// Life 0 is a free slot. Two regions sharing the pool take half each.
struct Slot {r:u32,index:u32,room:u32,ok:bool}
fn poolTotal() -> u32 {
    let configured=u32(max(spec[79].y,spec[159].y));
    let full=select(131072u,configured,configured>0u);
    return select(full,max(256u,full/4u),spare()==1u);
}
fn poolRoom() -> u32 {
    let share=max(1u,u32(max(spec[1].w,spec[81].w)));
    return poolTotal()/share;
}
fn slotOf(i:u32) -> Slot {
    let room=poolRoom();
    let both=max(spec[1].w,spec[81].w)>1.5;
    var out=Slot(select(0u,1u,spec[80].y>.5),i,room,i<room);
    if (both){out=Slot(min(1u,i/room),i%room,room,i<2u*room);}
    out.ok=out.ok && spec[80u*out.r].y>1.5;
    return out;
}
fn mixBits(v:u32) -> u32 {
    let s=v*747796405u+2891336453u;
    let w=((s>>((s>>28u)+4u))^s)*277803737u;
    return (w>>22u)^w;
}
fn random3(seed:u32) -> vec3f {
    let a=mixBits(seed);
    let b=mixBits(a+1u);
    let c=mixBits(b+1u);
    return vec3f(vec3u(a,b,c)>>vec3u(8u))/16777216.;
}
// Randomness from a particle's own state, not from its slot, so a replay does
// not depend on where the particle happens to be stored.
fn grainOf(p:vec3f) -> u32 {
    let b=bitcast<vec3u>(p);
    return mixBits(b.x^mixBits(b.y^mixBits(b.z)));
}
