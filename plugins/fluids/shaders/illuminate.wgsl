// Cache solar visibility in the gas volume. The direct irradiance term is
// attenuated here once per sample, independent of the camera's extinction.
@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(global_invocation_id) i:vec3u){
    let layer=i.z/64u;
    let b=848u*layer;
    if (!enabled(b)){return;}
    let pixel=toPixel(i);
    var sample0=textureLoad(fields,pixel,0);
    if (flow[b].y<3. && sample0.x>.00001){
        let u=(vec3f(i%64u)+.5)/64.;
        let invSize=1./flow[b+2u].xyz;
        let toward=rotate(inverse(flow[b+4u]),oe.sun.xyz)*invSize;
        let speed=max(.00001,length(toward));
        let du=toward/(10.*speed);
        var shadow=0.;
        // oe:repeat 8 j
        let v=u+du*(.52+f32(j));
        if (all(v>vec3f(0.)) && all(v<vec3f(1.))){
            let tap=atlas(fields,layer,v);
            shadow+=tap.x*flow[b+5u].w+10.*tap.w;
        }
        // oe:end
        sample0.z=exp(-shadow/(10.*speed));
    }
    textureStore(lit,pixel,sample0);
}
