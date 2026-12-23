// Light from the scene's lamps on streamed ground and its models: the lamps,
// clusters and shadows of the surfaces near the camera (sources.wgsl).
fn far_lamps(p:vec3f,n:vec3f,gn:vec3f,eye:vec3f,diffuse:vec3f,f0:vec3f,a2:f32)->vec3f{
    let list=lamp_list(p);
    var color=vec3f(0.);
    var sum=0.;
    for(var i=0u;i<list.count;i++){
        // 16: proxies stand in for traced triangles, as for dim light.
        let lit=lamp_sample_at(lamp_at(list,i),p,n,gn,16u,sum);
        if lit.cosine<=0.{continue;}
        let light=lit.radiance*lit.cosine;
        sum+=luma(light);
        color+=light*(diffuse*(1./PI)+far_gloss(n,eye,lit.wi,f0,a2));
    }
    return color;
}
