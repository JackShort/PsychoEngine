// Two rows a particle: local position and life, then velocity and foam.
// Life 0 is a free slot. Active detailed regions partition the particle pool evenly.
struct Slot {r:u32,index:u32,room:u32,ok:bool}
fn poolTotal() -> u32 {
    let n = detailSlots();
    var configured = 0u;
    for (var r = 0u; r < n; r++) {
        configured = max(configured, u32(spec[80u * r + 79u].y));
    }
    let full = select(131072u, configured, configured > 0u);
    return select(full, max(256u, full / 4u), spare() == 1u);
}
fn poolRoom() -> u32 {
    let n = detailSlots();
    var share = 1u;
    for (var r = 0u; r < n; r++) {
        share = max(share, u32(spec[80u * r + 1u].w));
    }
    return max(1u, poolTotal() / share);
}
fn slotOf(i: u32) -> Slot {
    let n = detailSlots();
    let room = poolRoom();
    let r = i / room;
    let idx = i % room;
    let ok = r < n && spec[80u * r].y > 1.5;
    return Slot(min(r, n - 1u), idx, room, ok);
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
