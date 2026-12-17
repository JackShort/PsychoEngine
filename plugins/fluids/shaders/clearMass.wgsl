@compute @workgroup_size(8,8,4)
fn cs_main(@builtin(global_invocation_id) i:vec3u){
    let b=i.z/64u*848u;
    if (enabled(b) && flow[b].y>=4.){atomicStore(&kernels[volumeIndex(i)],0u);}
}
