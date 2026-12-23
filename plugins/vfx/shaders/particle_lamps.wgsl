// Lamps on particles whose emitter sets `sceneLight`. Linked into particles.wgsl only for a
// scene that has one, so other scenes neither bind the lamps nor pay for them.
fn dust_lamps(p:vec3f)->vec3f{
    if f.counts.z==0u{return vec3f(0.);}
    var total=vec3f(0.);
    let list=lamp_list(p);
    for(var i=0u;i<list.count;i++){
        // Lit from any side, like a fibre, with one plain shadow lookup and no triangle walk.
        let lamp=lamp_sample(lamp_at(list,i),p,vec3f(0.),vec3f(0.),1u|8u|16u);
        total+=lamp.radiance*dust_response(p,lamp.wi);
    }
    return total;
}
